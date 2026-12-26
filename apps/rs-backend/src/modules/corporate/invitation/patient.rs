//! Jawaban peserta atas undangan (US-1908 AC2-AC6), realm `pasien` (kebijakan `Policy::patient()`). Token undangan
//! hanya ditukar SESUDAH login (AC2): token dikirim di badan permintaan, tidak pernah di URL atau log.
//!
//! Urutan pemeriksaan (gagal-tertutup):
//! 1. bentuk token salah, hash tidak dikenal, peserta tidak lagi terdaftar di pesanan (baris snapshot dihapus atau
//!    dianonimkan, TD-2182), undangan final (`accepted`, `declined`, `cancelled`), lewat batas berlaku, atau pesanan
//!    tidak lagi memenuhi syarat = `409` `3136` yang sama, tanpa nama perusahaan atau pesanan (AC5);
//! 2. email akun pasien (salinan terverifikasi di `app.account`, KEPUTUSAN-46) berbeda dari email undangan di snapshot
//!    pesanan, atau akun tanpa email = `409` `3137`, E-13 gagal, security log (AC4). Tanpa penautan;
//! 3. lolos: pratinjau menampilkan nama perusahaan dan layanan (AC2); menerima menautkan akun (jawaban `accepted` +
//!    penerima layanan pemilik akun, status `accepted`, E-13 + E-10; AC3); menolak mencatat `declined` tanpa alasan
//!    dan tanpa penautan (E-13; AC6).
//!
//! Penautan tidak pernah terjadi tanpa aksi peserta (AC2): hanya `accept` yang menulis jawaban `accepted`. Batas laju
//! per akun (in-process) membatasi percobaan menebak token (`1006`).

use super::audit::{self as inv_audit, StatusEvent};
use super::domain::{
    ActorKind, InvitationSettings, InvitationStatus, emails_match, token_shape_ok,
};
use super::repo::{self, NewResponse, RepoError, TokenFacts};
use super::service::{FlowError, repo_error, transition};
use crate::modules::corporate::error::CorporateError;
use crate::modules::identity::api::patient_notification_email;
use crate::modules::profile::api::{owner_care_recipient_of_patient, patient_id_of_account};
use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use audit::{
    Actor, AuditContext, AuditedTxError, Code, EventCode, Source, SourceComponent, in_audited_tx,
};
use authz::Principal;
use crypto::sha256;
use foundation::{Clock, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Pola rute (security log).
pub(super) const PREVIEW_ROUTE: &str = "/patient/v1/corporate-invitation-previews";
pub(super) const ACCEPT_ROUTE: &str = "/patient/v1/corporate-invitation-acceptances";
pub(super) const DECLINE_ROUTE: &str = "/patient/v1/corporate-invitation-declines";

/// Anggaran batas laju jawaban undangan per akun pasien per menit: 10 per akun, 600 seluruh akun. Peserta sah
/// membuka satu tautan sekali atau dua kali; anggaran ini membatasi penebakan token. Angka teknis, usulan.
pub const INVITATION_ANSWER_BUDGET: RateBudget = RateBudget {
    per_source: 10,
    global: 600,
};

const REASON_EMAIL_MISMATCH: &str = "email_mismatch";

/// Dependensi undangan di `AppState`: pengaturan dan pembatas laju jawaban peserta.
pub struct CorporateInvitations {
    pub(in crate::modules::corporate) settings: InvitationSettings,
    pub(super) limiter: RateLimiter<Uuid>,
}

impl CorporateInvitations {
    /// Dari pengaturan konfigurasi.
    pub fn new(settings: InvitationSettings) -> Self {
        Self {
            settings,
            limiter: RateLimiter::new(INVITATION_ANSWER_BUDGET),
        }
    }

    /// Tidak aktif (pengiriman dan kirim ulang mati; jawaban tetap diperiksa terhadap undangan yang ada).
    pub fn inactive() -> Self {
        Self::new(InvitationSettings::inactive())
    }

    /// Pengaturan.
    pub fn settings(&self) -> &InvitationSettings {
        &self.settings
    }
}

/// Isi pratinjau undangan yang sah untuk peserta.
pub(super) struct PreviewView {
    pub(super) company_name: String,
    pub(super) service_name: Option<String>,
    pub(super) expires_at: OffsetDateTime,
}

/// Jawaban peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Answer {
    Accept,
    Decline,
}

impl Answer {
    const fn status(self) -> InvitationStatus {
        match self {
            Self::Accept => InvitationStatus::Accepted,
            Self::Decline => InvitationStatus::Declined,
        }
    }

    const fn route_path(self) -> &'static str {
        match self {
            Self::Accept => ACCEPT_ROUTE,
            Self::Decline => DECLINE_ROUTE,
        }
    }
}

fn patient_actor(principal: &Principal) -> Result<Actor, CorporateError> {
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        Vec::new(),
    ))
}

fn context(principal: &Principal) -> AuditContext {
    let mut source = Source::component(SourceComponent::PatientApp);
    if let Some(ip) = principal.client_ip() {
        source = source.ip(ip);
    }
    AuditContext::new(principal.correlation_id(), source)
}

fn limit(deps: &CorporateInvitations, account_id: Uuid, route: &str) -> Result<(), CorporateError> {
    match deps.limiter.check(account_id) {
        Verdict::Allowed => Ok(()),
        Verdict::Limited { .. } => {
            security::rate_limited(Some(account_id), route);
            Err(CorporateError::RateLimited)
        }
    }
}

/// Undangan dari token sah yang masih dapat dijawab (langkah 1). Selain itu `3136` seragam.
fn usable(
    facts: Option<TokenFacts>,
    settings: &InvitationSettings,
    now: OffsetDateTime,
    route: &'static str,
) -> Result<(TokenFacts, InvitationStatus), CorporateError> {
    let refuse = |reason: &'static str| {
        // Tanpa token, hash, atau ID undangan di log (AC5: tidak membocorkan undangan).
        tracing::info!(route, reason, "corporate_invitation_refused");
        CorporateError::InvitationInvalid
    };
    let f = facts.ok_or_else(|| refuse("unknown_token"))?;
    // Peserta tidak lagi terdaftar di pesanan (baris snapshot dihapus atau dianonimkan; TD-2182, KEPUTUSAN-3263):
    // tautan yang sudah terkirim tidak berlaku. Diperiksa sebelum status dan email, sehingga tidak ada E-13 gagal,
    // security log email, atau `3137` (email snapshot yang dianonimkan tidak boleh membedakan jawaban).
    if f.participant_removed {
        return Err(refuse("participant_removed"));
    }
    let status =
        InvitationStatus::parse(&f.status).ok_or_else(|| repo_error(RepoError::Corrupt))?;
    if !status.is_open() {
        return Err(refuse("final"));
    }
    if f.expires_at <= now {
        return Err(refuse("expired"));
    }
    if !settings.send_after().eligible(&f.order_status) {
        return Err(refuse("order_not_eligible"));
    }
    Ok((f, status))
}

/// Hash token dari klien; bentuk salah = `3136` tanpa menyentuh database.
fn token_hash(token: &Sensitive<String>, route: &'static str) -> Result<[u8; 32], CorporateError> {
    let raw = token.expose();
    if !token_shape_ok(raw) {
        tracing::info!(route, reason = "malformed", "corporate_invitation_refused");
        return Err(CorporateError::InvitationInvalid);
    }
    Ok(sha256(raw.as_bytes()))
}

/// Penerima layanan pemilik akun (subjek data, dan sasaran penautan). `None` = akun belum punya data pasien.
async fn owner_recipient(pool: &PgPool, account_id: Uuid) -> Result<Option<Uuid>, CorporateError> {
    let Some(patient_id) = patient_id_of_account(pool, account_id)
        .await
        .map_err(|_| CorporateError::Database)?
    else {
        return Ok(None);
    };
    owner_care_recipient_of_patient(pool, patient_id)
        .await
        .map_err(|_| CorporateError::Database)
}

/// Email akun cocok dengan email undangan (langkah 2). Tidak cocok = E-13 gagal (transaksi sendiri), security log,
/// `3137`.
async fn require_email_match(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    facts: &TokenFacts,
    route: &'static str,
) -> Result<(), CorporateError> {
    let account_id = principal.account_id();
    let account_email = patient_notification_email(pool, account_id)
        .await
        .map_err(|_| CorporateError::Database)?;
    let matched = match (&facts.email, &account_email) {
        (Some(inv), Some(acc)) => emails_match(inv, acc.expose()),
        _ => false,
    };
    if matched {
        return Ok(());
    }
    security::access_denied(Some(account_id), route, AccessDenial::ForeignResourceId);
    let care_recipient_id = owner_recipient(pool, account_id).await?;
    let actor = patient_actor(principal)?;
    let ctx = context(principal);
    let (client_id, invitation_id, participant_id) = (
        facts.corporate_client_id,
        facts.invitation_id,
        facts.corporate_participant_id,
    );
    let recorded = in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move {
            let ev = inv_audit::refused_event(
                actor,
                &ctx,
                client_id,
                invitation_id,
                participant_id,
                care_recipient_id,
                REASON_EMAIL_MISMATCH,
            )?;
            Ok::<_, CorporateError>(((), vec![ev]))
        })
    })
    .await;
    match recorded {
        Ok(()) => Err(CorporateError::InvitationEmailMismatch),
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

/// Pratinjau undangan (AC2): nama perusahaan dan layanan hanya setelah token sah dan email cocok. Tanpa efek.
pub(super) async fn preview(
    pool: &PgPool,
    clock: &dyn Clock,
    deps: &CorporateInvitations,
    principal: &Principal,
    token: &Sensitive<String>,
) -> Result<PreviewView, CorporateError> {
    limit(deps, principal.account_id(), PREVIEW_ROUTE)?;
    let hash = token_hash(token, PREVIEW_ROUTE)?;
    let mut conn = pool.acquire().await.map_err(|_| CorporateError::Database)?;
    let facts = repo::token_facts(&mut conn, &hash)
        .await
        .map_err(repo_error)?;
    drop(conn);
    let (facts, _) = usable(facts, &deps.settings, clock.now(), PREVIEW_ROUTE)?;
    require_email_match(pool, clock, principal, &facts, PREVIEW_ROUTE).await?;
    Ok(PreviewView {
        company_name: facts.company_name,
        service_name: facts.service_name,
        expires_at: facts.expires_at,
    })
}

/// Menerima atau menolak undangan (AC3, AC6). Lihat dokumentasi modul.
pub(super) async fn answer(
    pool: &PgPool,
    clock: &dyn Clock,
    deps: &CorporateInvitations,
    principal: &Principal,
    token: &Sensitive<String>,
    answer: Answer,
) -> Result<(), CorporateError> {
    let route = answer.route_path();
    let account_id = principal.account_id();
    limit(deps, account_id, route)?;
    let hash = token_hash(token, route)?;
    // Pemeriksaan awal di luar transaksi (email akun dan penerima layanan dibaca modul lain lewat pool); diperiksa
    // ulang di transaksi sesudah undangan dikunci.
    let mut conn = pool.acquire().await.map_err(|_| CorporateError::Database)?;
    let facts = repo::token_facts(&mut conn, &hash)
        .await
        .map_err(repo_error)?;
    drop(conn);
    let (facts, _) = usable(facts, &deps.settings, clock.now(), route)?;
    require_email_match(pool, clock, principal, &facts, route).await?;
    let care_recipient_id = owner_recipient(pool, account_id).await?;
    // Menerima menautkan ke penerima layanan pemilik akun: akun tanpa data pasien belum dapat ditautkan.
    if answer == Answer::Accept && care_recipient_id.is_none() {
        return Err(CorporateError::NotFound);
    }
    let settings = deps.settings;
    let actor = patient_actor(principal)?;
    let ctx = context(principal);
    let correlation_id = principal.correlation_id();
    let now = clock.now();
    let to = answer.status();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            // Kunci pesanan (FOR SHARE) lalu periksa ulang token di transaksi: jawaban serentak, kirim ulang HR, atau
            // pembalik pelunasan yang menang lebih dulu membuat undangan ini tidak lagi dapat dijawab.
            repo::order_status_for_share(
                &mut *conn,
                facts.corporate_client_id,
                facts.corporate_order_id,
            )
            .await
            .map_err(repo_error)?;
            let again = repo::token_facts(&mut *conn, &hash)
                .await
                .map_err(repo_error)?;
            let (f, _) = usable(again, &settings, now, route)?;
            if f.invitation_id != facts.invitation_id {
                return Err(CorporateError::InvitationInvalid);
            }
            let step = transition(
                &mut *conn,
                f.invitation_id,
                f.corporate_client_id,
                to,
                ActorKind::Patient,
                Some(account_id),
                None,
                correlation_id,
            )
            .await
            .map_err(|e| match e {
                FlowError::Conflict => CorporateError::InvitationInvalid,
                FlowError::Corporate(c) => c,
            })?;
            let response_id = new_id();
            repo::insert_response(
                &mut *conn,
                &NewResponse {
                    id: response_id,
                    invitation_id: f.invitation_id,
                    corporate_client_id: f.corporate_client_id,
                    decision: to,
                    account_id,
                    care_recipient_id: if to == InvitationStatus::Accepted {
                        care_recipient_id
                    } else {
                        None
                    },
                },
            )
            .await
            .map_err(|e| match e {
                RepoError::Unique(_) => CorporateError::InvitationInvalid,
                other => repo_error(other),
            })?;
            let mut events = vec![inv_audit::status_event(StatusEvent {
                code: EventCode::E13,
                action: match answer {
                    Answer::Accept => inv_audit::ACTION_ACCEPTED,
                    Answer::Decline => inv_audit::ACTION_DECLINED,
                },
                actor: actor.clone(),
                context: &ctx,
                client_id: f.corporate_client_id,
                invitation_id: f.invitation_id,
                participant_id: f.corporate_participant_id,
                version: step.version,
                from: step.from,
                to,
                reason_code: None,
                care_recipient_id,
            })?];
            if let (Answer::Accept, Some(cr)) = (answer, care_recipient_id) {
                events.push(inv_audit::linked_event(
                    actor,
                    &ctx,
                    f.corporate_client_id,
                    response_id,
                    f.corporate_participant_id,
                    cr,
                )?);
            }
            Ok((f.invitation_id, events))
        })
    })
    .await;
    match result {
        Ok(invitation_id) => {
            tracing::info!(corporate_invitation_id = %invitation_id, answer = to.as_str(), "corporate_invitation_answered");
            Ok(())
        }
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        // Jawaban serentak atau penautan kedua peserta yang sama: yang kalah melihat undangan tidak berlaku.
        Err(AuditedTxError::Database {
            sqlstate: Some(ref s),
        }) if s == "23505" => Err(CorporateError::InvitationInvalid),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}
