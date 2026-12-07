//! Ubah email pasien (F1-T57; PRD US-105 AC4, AC4a–AC4e; KEPUTUSAN-187, -192, -195, -198, -200, -1530; ADR-030
//! amandemen 2026-12-07, **Diusulkan**). Proses `api` tidak memanggil Keycloak (ADR-030 butir 1): email Keycloak diganti
//! worker IdP dari niat `update_email` yang dicatat saat token ditukar.
//!
//! Alur:
//! 1. [`submit_email_change`] (`POST /patient/v1/email-change-requests`): `auth_time` ≤ 5 menit (`401` `2008`, AC4a),
//!    email baru valid dan berbeda dari email sekarang (`422`). Dalam satu transaksi berkunci baris akun: pengajuan
//!    (jam server), E-04 `email_change_requested`, dan job email. Alamat bebas = job tautan (kuota 1/60 detik dan
//!    5/60 menit per akun pemohon, diam); alamat dipakai akun pasien lain = pengajuan `address_taken` dan job
//!    pemberitahuan ke pemegang alamat (kuota "sudah punya akun" per alamat tujuan, KEPUTUSAN-192), dengan respons
//!    yang sama (AC4e, UP-73 butir 7). Pengajuan baru membuat tautan lama tidak berlaku (AC4b).
//! 2. Pekerja email membuat token 32 byte (hanya SHA-256 yang disimpan) dan mengirim `<EMAIL_CHANGE_LINK_URL>#t=<token>`
//!    ke alamat baru ([`super::notice`]).
//! 3. [`confirm_email_change`] (`POST /patient/v1/email-change-confirmations`): pasien yang sedang masuk menukar token.
//!    Token harus milik akun pemanggil, dari pengajuan terakhir berjenis tautan, belum 24 jam, dan belum ditukar; selain
//!    itu `409` `3130` seragam (AC4c) dan E-04 hasil gagal. Sah = niat `update_email` + job, konfirmasi (sekali pakai,
//!    `UNIQUE (request_id)`), dan E-04 `email_change_confirmed` dalam satu transaksi.
//! 4. Worker IdP (`idp_update_email`) memeriksa bukti event `LOGIN` Keycloak, mengganti email dan username, mengakhiri
//!    sesi lain, mengganti `account.email`, dan menjadwalkan pemberitahuan ke email lama (AC4d).
//! 5. [`email_change_status`] (`GET /patient/v1/email-change-requests/latest`): keadaan pengajuan terakhir, termasuk
//!    `failed` bila alamat keburu dipakai akun lain di antara pengajuan dan penukaran (sub-butir 2 KEPUTUSAN-1530).
//!
//! Tidak ada email, token, atau hash token di log, audit, atau muatan job (ADR-005).

use super::domain::IdpRealm;
use super::email::{matches_email_pattern, normalize_email};
use super::email_change_repo::{self as repo, Delivery};
use super::error::EmailChangeError;
use super::idp_domain::{IdpJobKind, IntentPurpose, wa_recovery_cooling_off};
use super::idp_repo::{self, RepoError};
use super::idp_service::{IntentActor, IntentRequest, record_intent};
use super::quota::{EmailQuota, NoticeKind};
use crate::modules::corporate::api as corporate;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, ObjectPolicy, ObjectRef,
    Outcome, Source, SourceComponent, in_audited_tx,
};
use authz::Principal;
use envelope::FieldError;
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, Uuid, new_id};
use platform_jobs::{JobPayload, JobType, MaxAttempts, NewJob};
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Job email tautan ubah email ke alamat baru (muatan: ID pengajuan saja).
pub const JOB_EMAIL_CHANGE_LINK: &str = "identity_email_change_link";
/// Job pemberitahuan "alamat ini sudah terdaftar" ke pemegang alamat (muatan: ID akun pemegang saja, AC4e).
pub const JOB_EMAIL_TAKEN_NOTICE: &str = "identity_email_taken_notice";
/// Job pemberitahuan "email akun diganti" ke email lama (muatan: ID konfirmasi saja, AC4d).
pub const JOB_EMAIL_CHANGED_NOTICE: &str = "identity_email_changed_notice";
/// Job pemberitahuan "email akun akan diganti" ke email akun saat token ditukar, sebelum PUT worker (keputusan
/// pemilik 2026-12-07 15:49 UTC "A", merevisi KEPUTUSAN-200). Muatan: ID konfirmasi saja; alamat penerima dibaca dari
/// baris akun saat dikirim, alamat baru hanya tersamar.
pub const JOB_EMAIL_CHANGE_PENDING_NOTICE: &str = "identity_email_change_pending_notice";
/// Panjang token tautan: 32 byte acak, base64url tanpa padding.
pub const TOKEN_BYTES: usize = 32;
/// Panjang token dalam karakter.
pub const TOKEN_CHARS: usize = 43;
/// Klien Keycloak aplikasi pasien; event `LOGIN`-nya bukti A4 worker.
pub const PATIENT_APP_CLIENT: &str = "rs-pasien-mobile";

const JOB_ATTEMPTS: i16 = 6;
const REQUESTED_ACTION: &str = "email_change_requested";
const CONFIRMED_ACTION: &str = "email_change_confirmed";
const CONFIRM_REFUSED_ACTION: &str = "email_change_confirm_refused";
const LINK_INVALID_REASON: &str = "link_invalid";
const FAILED_AUDIT_ATTEMPTS: u8 = 3;

/// Objek E-04: akun pemanggil, tanpa field (email tidak dicatat).
static ACCOUNT_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical("account", &[]);

/// Dependensi per permintaan.
#[derive(Clone, Copy)]
pub struct EmailChangeDeps<'a> {
    /// Pool role aplikasi.
    pub pool: &'a PgPool,
    /// Jam server.
    pub clock: &'a dyn Clock,
    /// ID korelasi permintaan.
    pub correlation_id: CorrelationId,
    /// Alamat peer peminta (wajib untuk audit "Sumber").
    pub client_ip: Option<IpAddr>,
    /// Kuota email (Valkey); `None` = tidak ada email dikirim (gagal-tertutup, diam).
    pub quota: Option<&'a EmailQuota>,
}

impl fmt::Debug for EmailChangeDeps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailChangeDeps").finish_non_exhaustive()
    }
}

/// Keadaan pengajuan terakhir untuk layar status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailChangeState {
    /// Belum pernah mengajukan.
    None,
    /// Menunggu tautan dibuka (alamat terpakai juga tampil begini, AC4e).
    AwaitingConfirmation,
    /// Lewat 24 jam tanpa ditukar.
    Expired,
    /// Tautan ditukar, worker sedang mengganti email.
    Processing,
    /// Email sudah berganti.
    Completed,
    /// Tidak berganti (mis. alamat keburu dipakai akun lain); ajukan ulang.
    Failed,
}

impl EmailChangeState {
    /// Kode API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AwaitingConfirmation => "awaiting_confirmation",
            Self::Expired => "expired",
            Self::Processing => "processing",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// Keadaan dan batas waktu tautan pengajuan terakhir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmailChangeStatusView {
    /// Keadaan.
    pub state: EmailChangeState,
    /// Batas tautan berlaku (hanya untuk `awaiting_confirmation`).
    pub expires_at: Option<OffsetDateTime>,
}

fn unavailable(stage: &'static str) -> EmailChangeError {
    tracing::error!(stage, "email_change_failed");
    EmailChangeError::Unavailable
}

fn email_field(code: &str, message: &str) -> EmailChangeError {
    EmailChangeError::Validation(vec![FieldError::new("new_email", code, message)])
}

fn audit_ctx(deps: &EmailChangeDeps<'_>) -> Result<AuditContext, EmailChangeError> {
    let ip = deps
        .client_ip
        .ok_or_else(|| unavailable("client_ip_missing"))?;
    Ok(AuditContext::new(
        deps.correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    ))
}

fn patient_event(
    account_id: Uuid,
    action: &str,
    outcome: Outcome,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    let code = |s: &str| Code::new(s).map_err(|_| Work::Stage("audit_code"));
    Ok(AuditEvent::new(
        EventCode::E04,
        code(action)?,
        Actor::account(account_id, code("patient")?, Vec::new()),
        ObjectRef::with_uuid(&ACCOUNT_OBJECT, account_id),
    )
    .outcome(outcome)
    .context(ctx))
}

/// Galat di dalam transaksi.
#[derive(Debug)]
enum Work {
    NotActive,
    SameEmail,
    LinkInvalid(&'static str),
    Stage(&'static str),
}

impl From<RepoError> for Work {
    fn from(_: RepoError) -> Self {
        Self::Stage("database")
    }
}

fn job(kind: &str, key: &str, id: Uuid, now: OffsetDateTime) -> Result<NewJob, Work> {
    let bad = |_| Work::Stage("job");
    Ok(NewJob::new(
        JobType::new(kind).map_err(bad)?,
        JobPayload::new().with_id(key, id).map_err(bad)?,
        now,
        MaxAttempts::new(JOB_ATTEMPTS).map_err(bad)?,
    ))
}

/// AC4, AC4a, AC4b, AC4e: mengajukan email baru. `Ok(())` sama untuk alamat bebas dan alamat terpakai.
pub async fn submit_email_change(
    deps: &EmailChangeDeps<'_>,
    principal: &Principal,
    raw_email: &Sensitive<String>,
) -> Result<(), EmailChangeError> {
    let now = deps.clock.now();
    // AC4a: autentikasi ulang lebih dulu (aplikasi meminta masuk ulang sebelum email baru diketik, KEPUTUSAN-1530).
    corporate::require_recent_authentication(principal, now)
        .map_err(|_| EmailChangeError::ReauthRequired)?;
    let ctx = audit_ctx(deps)?;
    let raw = raw_email.expose();
    let new_email = match (matches_email_pattern(raw), normalize_email(raw)) {
        (true, Some(e)) => e,
        _ => return Err(email_field("invalid_format", "Format email tidak valid")),
    };
    let me = principal.account_id();
    // Pemegang alamat dibaca sebelum transaksi (kuota Valkey tidak boleh di dalam transaksi). Balapan dengan pendaftaran
    // ditutup worker (pagar akun hidup lain + 409 Keycloak).
    let holder = idp_repo::live_patient_account_by_email(deps.pool, &new_email)
        .await
        .map_err(|_| unavailable("holder_lookup"))?
        .map(|h| h.account_id)
        .filter(|h| *h != me);
    let delivery = if holder.is_some() {
        Delivery::AddressTaken
    } else {
        Delivery::Link
    };
    let request_id = new_id();
    // Kuota diambil sesudah validasi; habis atau Valkey mati = tanpa email, respons tetap sama.
    let send = match (deps.quota, holder) {
        (None, _) => None,
        (Some(q), Some(h)) => q.take(NoticeKind::AccountExists, h).await.then_some((
            JOB_EMAIL_TAKEN_NOTICE,
            "account_id",
            h,
        )),
        (Some(q), None) => q.take(NoticeKind::EmailChangeLink, me).await.then_some((
            JOB_EMAIL_CHANGE_LINK,
            "request_id",
            request_id,
        )),
    };
    let correlation = deps.correlation_id.as_uuid();
    let tx_ctx = ctx.clone();
    let tx_email = new_email.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            let current = repo::lock_active_patient(conn, me)
                .await?
                .ok_or(Work::NotActive)?;
            if normalize_email(&current).as_deref() == Some(tx_email.as_str()) {
                return Err(Work::SameEmail);
            }
            let stored = (delivery == Delivery::Link).then_some(tx_email.as_str());
            repo::insert_request(conn, request_id, me, stored, delivery, correlation).await?;
            if let Some((kind, key, id)) = send {
                platform_jobs::enqueue(&mut *conn, &job(kind, key, id, now)?)
                    .await
                    .map_err(|_| Work::Stage("enqueue"))?;
            }
            let event = patient_event(me, REQUESTED_ACTION, Outcome::success(), &tx_ctx)?;
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(AuditedTxError::Work(Work::SameEmail)) => Err(email_field(
            "same_as_current",
            "Email baru sama dengan email akun sekarang",
        )),
        // Akun berubah tidak aktif di antara middleware dan transaksi: sama dengan penolakan middleware.
        Err(AuditedTxError::Work(Work::NotActive)) => Err(unavailable("account_not_active")),
        Err(AuditedTxError::Work(Work::Stage(stage))) => Err(unavailable(stage)),
        Err(_) => Err(unavailable("submit")),
    }
}

/// Keadaan masa tenang pemulihan nomor WhatsApp akun `account_id` (US-105 AC4g): waktu perubahan email terakhir yang
/// diterapkan dan `now()` database.
pub async fn email_change_applied_at(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<(Option<OffsetDateTime>, OffsetDateTime), EmailChangeError> {
    let mut conn = pool.acquire().await.map_err(|_| unavailable("cool_off"))?;
    repo::email_change_applied_at(&mut conn, account_id)
        .await
        .map_err(|_| unavailable("cool_off"))
}

/// US-105 AC4g: pemulihan nomor WhatsApp lewat tautan email untuk akun `account_id` ditolak (`true`) selama 72 jam
/// sejak email akun berganti, menurut jam server database. Wajib dipanggil jalur yang memulai pemulihan nomor pasien
/// (B48-T7, US-207 AC5) sebelum niat reset dicatat; jawabannya seragam dan mengarahkan ke Layanan Pelanggan.
pub async fn wa_recovery_blocked_by_email_change(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<bool, EmailChangeError> {
    let (applied_at, db_now) = email_change_applied_at(pool, account_id).await?;
    Ok(wa_recovery_cooling_off(applied_at, db_now))
}

/// Bentuk token yang mungkin sah (base64url 43 karakter).
fn token_shape_ok(raw: &str) -> bool {
    raw.len() == TOKEN_CHARS
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// AC4c, AC4d: menukar token tautan oleh pemilik akun yang sedang masuk.
pub async fn confirm_email_change(
    deps: &EmailChangeDeps<'_>,
    principal: &Principal,
    token: &Sensitive<String>,
) -> Result<(), EmailChangeError> {
    let ctx = audit_ctx(deps)?;
    let me = principal.account_id();
    if !token_shape_ok(token.expose()) {
        refuse(deps, me, &ctx, "malformed").await;
        return Err(EmailChangeError::LinkInvalid);
    }
    let hash = crypto::sha256(token.expose().as_bytes());
    // ID sesi yang menukar token dipertahankan worker; bentuk di luar pola = semua sesi diakhiri (gagal-aman).
    let keep_session = principal
        .auth()
        .session_id()
        .filter(|s| super::keycloak::valid_user_id(s))
        .map(str::to_owned);
    let now = deps.clock.now();
    let correlation_id = deps.correlation_id;
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            repo::lock_active_patient(conn, me)
                .await?
                .ok_or(Work::NotActive)?;
            let target = repo::token_target(conn, &hash, now)
                .await?
                .ok_or(Work::LinkInvalid("unknown"))?;
            if target.account_id != me {
                return Err(Work::LinkInvalid("foreign_account"));
            }
            let why = if target.delivery != Delivery::Link.as_str() {
                Some("not_link")
            } else if target.used {
                Some("used")
            } else if !target.latest {
                Some("superseded")
            } else if !target.fresh {
                Some("expired")
            } else {
                None
            };
            if let Some(w) = why {
                return Err(Work::LinkInvalid(w));
            }
            let clock = FixedClock::new(now);
            let intent_id = record_intent(
                conn,
                &IntentRequest {
                    account_id: me,
                    realm: IdpRealm::Pasien,
                    kind: IdpJobKind::UpdateEmail,
                    purpose: IntentPurpose::EmailChange,
                    origin_intent_id: None,
                    actor: IntentActor {
                        actor_type: "patient",
                        account_id: Some(me),
                    },
                    correlation_id,
                },
                &clock,
            )
            .await
            .map_err(|_| Work::Stage("intent"))?;
            let confirmation_id = new_id();
            repo::insert_confirmation(
                conn,
                confirmation_id,
                target.request_id,
                me,
                intent_id,
                keep_session.as_deref(),
                correlation_id.as_uuid(),
            )
            .await
            .map_err(|e| match e {
                // Penukaran serentak token yang sama: yang kalah melihat tautan sudah dipakai.
                RepoError::Database(Some(c)) if c == "23505" => Work::LinkInvalid("used"),
                _ => Work::Stage("confirmation"),
            })?;
            // Pemberitahuan ke email akun sekarang sebelum worker mengganti email (transaksi yang sama).
            platform_jobs::enqueue(
                &mut *conn,
                &job(
                    JOB_EMAIL_CHANGE_PENDING_NOTICE,
                    "confirmation_id",
                    confirmation_id,
                    now,
                )?,
            )
            .await
            .map_err(|_| Work::Stage("enqueue"))?;
            let event = patient_event(me, CONFIRMED_ACTION, Outcome::success(), &tx_ctx)?;
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(AuditedTxError::Work(Work::LinkInvalid(why))) => {
            refuse(deps, me, &ctx, why).await;
            Err(EmailChangeError::LinkInvalid)
        }
        Err(AuditedTxError::Work(Work::NotActive)) => Err(unavailable("account_not_active")),
        Err(AuditedTxError::Work(Work::Stage(stage))) => Err(unavailable(stage)),
        Err(_) => Err(unavailable("confirm")),
    }
}

/// Penolakan penukaran: security log dengan sebab internal (tanpa token) dan E-04 hasil gagal di transaksi sendiri.
/// Token milik akun lain ditandai `security_relevant`.
async fn refuse(deps: &EmailChangeDeps<'_>, me: Uuid, ctx: &AuditContext, why: &'static str) {
    tracing::warn!(
        account_id = %me,
        reason = why,
        security_relevant = why == "foreign_account",
        "email_change_link_refused"
    );
    let built = Code::new(LINK_INVALID_REASON)
        .map_err(|_| Work::Stage("audit_code"))
        .and_then(|r| patient_event(me, CONFIRM_REFUSED_ACTION, Outcome::failure(r), ctx));
    let Ok(event) = built else {
        tracing::error!("email_change_refusal_audit_not_built");
        return;
    };
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(deps.pool, deps.clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("email_change_refusal_audit_not_written"),
        }
    }
}

/// Keadaan pengajuan terakhir akun pemanggil (sub-butir 2 KEPUTUSAN-1530: `failed` = ajukan ulang).
pub async fn email_change_status(
    deps: &EmailChangeDeps<'_>,
    principal: &Principal,
) -> Result<EmailChangeStatusView, EmailChangeError> {
    let now = deps.clock.now();
    let latest = repo::latest_change(deps.pool, principal.account_id(), now)
        .await
        .map_err(|_| unavailable("status"))?;
    Ok(status_view(latest.as_ref()))
}

fn status_view(latest: Option<&repo::LatestChange>) -> EmailChangeStatusView {
    let Some(l) = latest else {
        return EmailChangeStatusView {
            state: EmailChangeState::None,
            expires_at: None,
        };
    };
    let state = match (l.confirmed, l.intent_status.as_deref(), l.fresh) {
        (true, Some("succeeded"), _) => EmailChangeState::Completed,
        (true, Some("rejected" | "failed"), _) => EmailChangeState::Failed,
        (true, _, _) => EmailChangeState::Processing,
        (false, _, true) => EmailChangeState::AwaitingConfirmation,
        (false, _, false) => EmailChangeState::Expired,
    };
    EmailChangeStatusView {
        state,
        expires_at: (state == EmailChangeState::AwaitingConfirmation)
            .then(|| l.requested_at + repo::LINK_VALIDITY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const T: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);

    fn latest(confirmed: bool, status: Option<&str>, fresh: bool) -> repo::LatestChange {
        repo::LatestChange {
            requested_at: T,
            fresh,
            confirmed,
            intent_status: status.map(str::to_owned),
        }
    }

    // trace: US-105 AC4c, KEPUTUSAN-1530 sub-butir 2 (status pengajuan terakhir)
    #[test]
    fn status_maps_request_confirmation_and_intent() {
        assert_eq!(status_view(None).state, EmailChangeState::None);
        let s = |c, st, f| status_view(Some(&latest(c, st, f)));
        assert_eq!(
            s(false, None, true),
            EmailChangeStatusView {
                state: EmailChangeState::AwaitingConfirmation,
                expires_at: Some(T + time::Duration::hours(24)),
            }
        );
        assert_eq!(s(false, None, false).state, EmailChangeState::Expired);
        assert_eq!(s(false, None, false).expires_at, None);
        assert_eq!(
            s(true, Some("pending"), true).state,
            EmailChangeState::Processing
        );
        assert_eq!(s(true, None, false).state, EmailChangeState::Processing);
        assert_eq!(
            s(true, Some("succeeded"), false).state,
            EmailChangeState::Completed
        );
        assert_eq!(
            s(true, Some("rejected"), true).state,
            EmailChangeState::Failed
        );
        assert_eq!(
            s(true, Some("failed"), true).state,
            EmailChangeState::Failed
        );
    }

    // trace: US-105 AC4c: bentuk token di luar base64url 43 karakter ditolak sebelum database.
    #[test]
    fn token_shape_is_base64url_43() {
        assert!(token_shape_ok(&"A".repeat(43)));
        assert!(token_shape_ok(&format!("{}-_", "a".repeat(41))));
        assert!(!token_shape_ok(&"A".repeat(42)));
        assert!(!token_shape_ok(&"A".repeat(44)));
        assert!(!token_shape_ok(&format!("{}=", "A".repeat(42))));
        assert!(!token_shape_ok(&format!("{}+", "A".repeat(42))));
        assert!(!token_shape_ok(""));
    }
}
