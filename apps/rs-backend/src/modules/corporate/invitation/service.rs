//! Use case undangan sisi HR (US-1908 AC1b, AC6-AC8) dan helper bersama (jalur tulis status, job kirim, peta galat).
//!
//! - Status undangan per peserta pesanan dibaca bersama daftar peserta beku (`order/participants.rs`). HR hanya
//!   melihat status, waktu kirim, dan batas berlaku; tidak pernah akun pasien, email akun, atau penerima layanan (AC8).
//! - Kirim ulang (`POST .../participants/{id}/invitation-resends`), SATU transaksi `in_audited_tx`: pesanan milik
//!   perusahaan lain = `404` (KU-03, dicatat security log); pengaturan tidak lengkap = `503`; pesanan tidak memenuhi
//!   syarat kirim (PT-63), peserta tanpa email, undangan sudah diterima, atau masih antre = `409` `3139`; batas laju per
//!   peserta pesanan dan per perusahaan per 24 jam (kunci advisory 1902) = `429` `3138`. Peserta yang baris snapshot-nya
//!   sudah dihapus atau dianonimkan = `404` `3001` yang sama dengan peserta di luar snapshot, tanpa undangan, job, atau
//!   audit (TD-2120, KEPUTUSAN-3106). Lolos: undangan terbuka
//!   dibatalkan (alasan `superseded_by_resend`), undangan baru `queued` dengan `created_by` HR, job kirim, dan E-18.
//!   Token lama tidak berlaku lagi karena undangannya `cancelled` (AC5).

use super::audit::{self as inv_audit, StatusEvent};
use super::domain::{
    ActorKind, HrInvitationStatus, InvitationRules, InvitationSettings, InvitationStatus,
    RESEND_WINDOW,
};
use super::repo::{self, InvitationStatusStore, NewInvitation, RepoError};
use crate::modules::corporate::error::CorporateError;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, Source, SourceComponent,
    in_audited_tx,
};
use authz::{CorporateClientStatus, CorporateScope, corporate_object};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use observability::security;
use platform_jobs::{DedupeKey, JobPayload, JobType, MaxAttempts, NewJob, enqueue};
use sqlx::{PgConnection, PgPool};
use status_flow::{Step, TransitionError};
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pola rute kirim ulang (security log; bukan URL berisi ID).
pub(super) const RESEND_ROUTE: &str = "/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends";

/// Jenis job kirim email undangan (satu per undangan).
pub(in crate::modules::corporate) const SEND_JOB_TYPE: &str = "corporate_invitation_send";
pub(super) const SEND_JOB_KEY: &str = "invitation_id";
const SEND_DEDUPE_PURPOSE: &str = "corp_inv_send";
/// Percobaan kirim sebelum `send_failed` (AC7 "dicoba ulang"; angka teknis, usulan).
pub(super) const SEND_MAX_ATTEMPTS: i16 = 5;

/// Kode alasan riwayat status.
pub(super) const REASON_SUPERSEDED: &str = "superseded_by_resend";
pub(super) const REASON_ORDER_NOT_ELIGIBLE: &str = "order_not_eligible";
pub(super) const REASON_EXPIRED_BEFORE_SEND: &str = "expired_before_send";
pub(super) const REASON_DELIVERY_FAILED: &str = "delivery_failed";
/// Baris snapshot peserta dihapus atau dianonimkan sebelum undangan terkirim (TD-2120).
pub(super) const REASON_PARTICIPANT_REMOVED: &str = "participant_removed";

pub(super) fn repo_error(e: RepoError) -> CorporateError {
    match e {
        RepoError::NotFound => CorporateError::NotFound,
        RepoError::Corrupt => {
            tracing::error!(error = "corrupt", "corporate_invitation_row_invalid");
            CorporateError::Internal("corporate_invitation_row_invalid")
        }
        RepoError::Database | RepoError::Unique(_) => CorporateError::Database,
    }
}

/// Peta galat jalur tulis status undangan. `NotAllowed`/`Contended` = konflik status yang dipetakan pemanggil.
pub(super) enum FlowError {
    Conflict,
    Corporate(CorporateError),
}

impl From<CorporateError> for FlowError {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

/// Satu transisi status undangan di transaksi pemanggil.
#[allow(clippy::too_many_arguments)]
pub(super) async fn transition(
    conn: &mut PgConnection,
    invitation_id: Uuid,
    client_id: Uuid,
    to: InvitationStatus,
    actor: ActorKind,
    actor_account_id: Option<Uuid>,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
) -> Result<Step<InvitationStatus>, FlowError> {
    let mut store = InvitationStatusStore {
        conn,
        invitation_id,
        corporate_client_id: client_id,
        event_id: new_id(),
        actor,
        actor_account_id,
        reason_code,
        correlation_id,
    };
    status_flow::transition(&mut store, &InvitationRules { actor }, to)
        .await
        .map_err(|e| match e {
            TransitionError::NotAllowed { .. } | TransitionError::Contended => FlowError::Conflict,
            TransitionError::ProjectionMismatch => {
                security::status_projection_mismatch("corporate_invitation", invitation_id);
                FlowError::Corporate(CorporateError::Internal("status_projection_mismatch"))
            }
            TransitionError::VersionOverflow => {
                FlowError::Corporate(CorporateError::Internal("version_overflow"))
            }
            TransitionError::Store(RepoError::Unique(Some(repo::UQ_LIVE))) => FlowError::Conflict,
            TransitionError::Store(e) => FlowError::Corporate(repo_error(e)),
        })
}

/// Menjadwalkan job kirim email undangan `invitation_id` di transaksi pemanggil.
pub(super) async fn enqueue_send(
    conn: &mut PgConnection,
    invitation_id: Uuid,
    run_at: OffsetDateTime,
) -> Result<(), CorporateError> {
    let queue = |_| CorporateError::Internal("queue");
    let job = NewJob::new(
        JobType::new(SEND_JOB_TYPE).map_err(queue)?,
        JobPayload::new()
            .with_id(SEND_JOB_KEY, invitation_id)
            .map_err(queue)?,
        run_at,
        MaxAttempts::new(SEND_MAX_ATTEMPTS).map_err(queue)?,
    )
    .dedupe_key(DedupeKey::for_entity(SEND_DEDUPE_PURPOSE, invitation_id).map_err(queue)?);
    enqueue(&mut *conn, &job).await.map_err(queue)?;
    Ok(())
}

/// Undangan baru `queued` (versi 1) di transaksi pemanggil.
pub(super) async fn create_queued(
    conn: &mut PgConnection,
    n: &NewInvitation,
    actor: ActorKind,
    correlation_id: CorrelationId,
) -> Result<Step<InvitationStatus>, FlowError> {
    repo::insert_invitation(&mut *conn, n)
        .await
        .map_err(|e| FlowError::Corporate(repo_error(e)))?;
    transition(
        &mut *conn,
        n.id,
        n.corporate_client_id,
        InvitationStatus::Queued,
        actor,
        n.created_by,
        None,
        correlation_id,
    )
    .await
}

fn hr_actor(scope: &CorporateScope) -> Result<Actor, CorporateError> {
    let principal = scope.principal();
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

// ------------------------------------------------------------------ status untuk HR

/// Status undangan satu peserta untuk HR (AC6-AC8). Tanpa data akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) struct HrInvitationView {
    pub(in crate::modules::corporate) status: HrInvitationStatus,
    /// Waktu undangan terbaru dibuat (antre/terkirim); `None` bila belum ada undangan.
    pub(in crate::modules::corporate) invited_at: Option<OffsetDateTime>,
    /// Batas berlaku undangan terbaru.
    pub(in crate::modules::corporate) expires_at: Option<OffsetDateTime>,
    /// Kirim ulang dapat diminta sekarang (status, email, syarat pesanan, pengaturan aktif). Batas laju diperiksa saat
    /// diminta.
    pub(in crate::modules::corporate) resend_available: bool,
}

/// Status undangan peserta `participants` (`(ID peserta, beremail)`) pesanan `order_id` milik `client_id`. Pemanggil
/// sudah memeriksa kepemilikan pesanan.
pub(in crate::modules::corporate) async fn hr_views(
    pool: &PgPool,
    now: OffsetDateTime,
    settings: &InvitationSettings,
    client_id: Uuid,
    order_id: Uuid,
    participants: &[(Uuid, bool)],
) -> Result<HashMap<Uuid, HrInvitationView>, CorporateError> {
    let ids: Vec<Uuid> = participants.iter().map(|(id, _)| *id).collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = repo::latest_for_participants(pool, client_id, order_id, &ids)
        .await
        .map_err(repo_error)?;
    let mut latest: HashMap<Uuid, (InvitationStatus, OffsetDateTime, OffsetDateTime)> =
        HashMap::with_capacity(rows.len());
    for r in rows {
        let s = InvitationStatus::parse(&r.status).ok_or_else(|| repo_error(RepoError::Corrupt))?;
        latest.insert(r.corporate_participant_id, (s, r.expires_at, r.created_at));
    }
    let order_status = repo::order_status(pool, client_id, order_id)
        .await
        .map_err(repo_error)?
        .unwrap_or_default();
    let resend_on =
        settings.resend_limits().is_some() && settings.send_after().eligible(&order_status);
    Ok(participants
        .iter()
        .map(|(id, has_email)| {
            let l = latest.get(id).copied();
            let status = HrInvitationStatus::derive(*has_email, l.map(|(s, e, _)| (s, e)), now);
            (
                *id,
                HrInvitationView {
                    status,
                    invited_at: l.map(|(_, _, c)| c),
                    expires_at: l.map(|(_, e, _)| e),
                    resend_available: resend_on && status.resendable(),
                },
            )
        })
        .collect())
}

// ------------------------------------------------------------------ kirim ulang

/// Galat di dalam transaksi kirim ulang.
enum ResendFail {
    Corporate(CorporateError),
}

impl From<CorporateError> for ResendFail {
    fn from(e: CorporateError) -> Self {
        Self::Corporate(e)
    }
}

impl From<FlowError> for ResendFail {
    fn from(e: FlowError) -> Self {
        match e {
            FlowError::Conflict => Self::Corporate(CorporateError::InvitationNotResendable),
            FlowError::Corporate(c) => Self::Corporate(c),
        }
    }
}

/// Kirim ulang undangan peserta `participant_id` pesanan `order_id` milik perusahaan pemanggil. Lihat dokumentasi
/// modul. Mengembalikan status undangan baru untuk HR.
pub(in crate::modules::corporate) async fn resend(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &InvitationSettings,
    scope: &CorporateScope,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<HrInvitationView, CorporateError> {
    if scope.client_status() != CorporateClientStatus::Active {
        return Err(CorporateError::Forbidden);
    }
    let ip = scope.principal().client_ip().ok_or_else(|| {
        tracing::error!(route = RESEND_ROUTE, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    let owner = repo::order_owner(pool, order_id)
        .await
        .map_err(repo_error)?;
    let client_id = corporate_object(scope, RESEND_ROUTE, owner, |c| *c)
        .map_err(|_| CorporateError::NotFound)?;
    // Pengaturan tidak lengkap (PB-24, batas laju belum diputuskan) = fitur tidak aktif, gagal-tertutup.
    let Some((per_participant, per_company)) = settings.resend_limits() else {
        tracing::warn!(
            route = RESEND_ROUTE,
            "corporate_invitation_resend_unconfigured"
        );
        return Err(CorporateError::Database);
    };
    let validity = settings
        .validity()
        .ok_or(CorporateError::Internal("validity"))?;
    let send_after = settings.send_after();
    let account_id = scope.account_id();
    let correlation_id = scope.principal().correlation_id();
    let actor = hr_actor(scope)?;
    let context = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    );
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            // Kunci perusahaan lebih dulu (hitungan batas laju), lalu pesanan (FOR SHARE), lalu undangan peserta.
            repo::lock_company_resends(&mut *conn, client_id)
                .await
                .map_err(repo_error)?;
            let order_status = repo::order_status_for_share(&mut *conn, client_id, order_id)
                .await
                .map_err(repo_error)?
                .ok_or(CorporateError::NotFound)?;
            // Peserta di luar snapshot pesanan, atau yang barisnya sudah dihapus atau dianonimkan (TD-2120) = tidak ada
            // (KU-03), bukan 3139: jawaban sama persis, tanpa petunjuk keberadaan.
            let email = repo::snapshot_email(&mut *conn, client_id, order_id, participant_id)
                .await
                .map_err(repo_error)?
                .ok_or(CorporateError::NotFound)?;
            if !send_after.eligible(&order_status) || email.is_none() {
                return Err(CorporateError::InvitationNotResendable.into());
            }
            let open =
                repo::open_invitations_for_update(&mut *conn, client_id, order_id, participant_id)
                    .await
                    .map_err(repo_error)?;
            let latest = repo::latest_status(&mut *conn, client_id, order_id, participant_id)
                .await
                .map_err(repo_error)?
                .map(|(s, e)| {
                    InvitationStatus::parse(&s)
                        .map(|s| (s, e))
                        .ok_or_else(|| repo_error(RepoError::Corrupt))
                })
                .transpose()?;
            if !HrInvitationStatus::derive(true, latest, now).resendable() {
                return Err(CorporateError::InvitationNotResendable.into());
            }
            let (n_participant, n_company) = repo::count_resends(
                &mut *conn,
                client_id,
                order_id,
                participant_id,
                now - RESEND_WINDOW,
            )
            .await
            .map_err(repo_error)?;
            if n_participant >= i64::from(per_participant) || n_company >= i64::from(per_company) {
                return Err(CorporateError::InvitationResendLimited.into());
            }
            let mut events: Vec<AuditEvent> = Vec::with_capacity(open.len() + 1);
            for old in open {
                let step = transition(
                    &mut *conn,
                    old,
                    client_id,
                    InvitationStatus::Cancelled,
                    ActorKind::CorporateAdmin,
                    Some(account_id),
                    Some(REASON_SUPERSEDED),
                    correlation_id,
                )
                .await?;
                events.push(inv_audit::status_event(StatusEvent {
                    code: EventCode::E18,
                    action: inv_audit::ACTION_CANCELLED,
                    actor: actor.clone(),
                    context: &context,
                    client_id,
                    invitation_id: old,
                    participant_id,
                    version: step.version,
                    from: step.from,
                    to: step.to,
                    reason_code: Some(REASON_SUPERSEDED),
                    care_recipient_id: None,
                })?);
            }
            let new = NewInvitation {
                id: new_id(),
                created_at: now,
                created_by: Some(account_id),
                corporate_client_id: client_id,
                corporate_order_id: order_id,
                corporate_participant_id: participant_id,
                expires_at: now + validity,
            };
            let step =
                create_queued(&mut *conn, &new, ActorKind::CorporateAdmin, correlation_id).await?;
            enqueue_send(&mut *conn, new.id, now).await?;
            events.push(inv_audit::status_event(StatusEvent {
                code: EventCode::E18,
                action: inv_audit::ACTION_RESENT,
                actor,
                context: &context,
                client_id,
                invitation_id: new.id,
                participant_id,
                version: step.version,
                from: None,
                to: InvitationStatus::Queued,
                reason_code: None,
                care_recipient_id: None,
            })?);
            Ok((new.id, events))
        })
    })
    .await;
    match result {
        Ok(invitation_id) => {
            tracing::info!(corporate_invitation_id = %invitation_id, "corporate_invitation_resent");
            Ok(HrInvitationView {
                status: HrInvitationStatus::Queued,
                invited_at: Some(now),
                expires_at: Some(now + validity),
                resend_available: false,
            })
        }
        Err(AuditedTxError::Work(ResendFail::Corporate(e))) => {
            if matches!(e, CorporateError::InvitationResendLimited) {
                security::rate_limited(Some(account_id), RESEND_ROUTE);
            }
            Err(e)
        }
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        // Kiriman ulang serentak untuk peserta yang sama: yang kalah melihat undangan baru masih antre.
        Err(AuditedTxError::Database {
            sqlstate: Some(ref s),
        }) if s == "23505" => Err(CorporateError::InvitationNotResendable),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}
