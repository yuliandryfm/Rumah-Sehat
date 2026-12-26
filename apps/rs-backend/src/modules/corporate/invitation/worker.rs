//! Proses `worker` undangan peserta (US-1908 AC1, AC7). Dua pekerjaan per putaran:
//!
//! - **Dispatcher**: peserta beku pesanan yang memenuhi syarat kirim (`CORPORATE_INVITATION_SEND_AFTER`, bawaan sesudah
//!   lunas; PT-63), beremail, dan belum punya undangan selain yang dibatalkan, dibuatkan undangan `queued` (pelaku
//!   sistem) + job kirim + E-18, satu transaksi per pesanan dengan pesanan dikunci `FOR SHARE` dan status diperiksa
//!   ulang. Pemindaian berkala dipilih agar jalur pelunasan dan konfirmasi pesanan (T1 penagihan) tidak diubah; jeda
//!   kirim = interval putaran. Dua instans serentak dijaga indeks unik undangan hidup per peserta pesanan
//!   (`uqp_corp_inv_state_live`): yang kalah membatalkan transaksinya dan pesanan itu diambil lagi putaran berikutnya.
//! - **Pengirim** (job `corporate_invitation_send`, satu per undangan): undangan bukan `queued` = selesai tanpa kirim;
//!   pesanan tidak lagi memenuhi syarat = `cancelled` (`order_not_eligible`); baris snapshot peserta sudah dihapus atau
//!   dianonimkan = `cancelled` (`participant_removed`, TD-2120; dispatcher juga melewati baris itu); lewat batas berlaku
//!   sebelum terkirim =
//!   `send_failed` (`expired_before_send`). Selain itu token baru (32 byte acak, hanya hash SHA-256 yang disimpan)
//!   dicatat di transaksinya sendiri, email dikirim ke email snapshot, lalu `sent` + E-18. Gagal sementara = dicoba
//!   ulang dengan backoff sampai percobaan habis, lalu `send_failed` + E-18 (AC7). Ditolak permanen = langsung
//!   `send_failed`. Token yang tercatat tetapi emailnya gagal tidak pernah diketahui siapa pun.
//!
//! Pengiriman mati (gagal-tertutup, undangan tidak dibuat) bila masa berlaku tautan (PB-24), URL tautan, atau kontak
//! Layanan Pelanggan tidak dikonfigurasi.

use super::audit::{self as inv_audit, StatusEvent};
use super::domain::{
    ActorKind, INVITATION_SUBJECT, InvitationLinkUrl, InvitationSettings, InvitationStatus,
    InvitationSupportContact, TOKEN_BYTES, invitation_body,
};
use super::repo::{self, NewInvitation};
use super::service::{
    FlowError, REASON_DELIVERY_FAILED, REASON_EXPIRED_BEFORE_SEND, REASON_ORDER_NOT_ELIGIBLE,
    REASON_PARTICIPANT_REMOVED, SEND_JOB_KEY, SEND_JOB_TYPE, create_queued, enqueue_send,
    repo_error, transition,
};
use crate::modules::corporate::error::CorporateError;
use crate::modules::identity::api::{NoticeError, NoticeSender};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, EventCode, Source, SourceComponent,
    in_audited_tx,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use crypto::{fill_random, secret_bytes, sha256};
use foundation::{Clock, CorrelationId, Sensitive, Uuid, new_id};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobType, WorkerConfig,
    WorkerId, run_batch, sweep_expired,
};
use sqlx::PgPool;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

/// Peserta yang dipindai dispatcher per putaran (angka teknis).
const DISPATCH_BATCH: i64 = 200;
const ERROR_SEND_TEMPORARY: &str = "invitation_send_temporary";
const ERROR_SEND_FAILED: &str = "invitation_send_failed";
const ERROR_STATE: &str = "invitation_state";

/// Pengaturan pekerja undangan (semua wajib; tanpa salah satunya pekerja tidak dirakit).
#[derive(Clone)]
pub struct InvitationWorkerSettings {
    pub(super) settings: InvitationSettings,
    pub(super) validity: time::Duration,
    pub(super) link_url: InvitationLinkUrl,
    pub(super) support: InvitationSupportContact,
    /// Jeda antar-putaran.
    pub interval: Duration,
}

impl std::fmt::Debug for InvitationWorkerSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InvitationWorkerSettings")
            .field("settings", &self.settings)
            .field("interval", &self.interval)
            .finish_non_exhaustive()
    }
}

impl InvitationWorkerSettings {
    /// `None` bila masa berlaku tautan (PB-24), URL tautan, atau kontak tidak diisi (pengiriman tidak aktif).
    pub fn new(
        settings: InvitationSettings,
        link_url: Option<InvitationLinkUrl>,
        support: Option<InvitationSupportContact>,
    ) -> Option<Self> {
        Some(Self {
            validity: settings.validity()?,
            settings,
            link_url: link_url?,
            support: support?,
            interval: Duration::from_secs(30),
        })
    }
}

/// Ringkasan satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InvitationRoundReport {
    /// Undangan baru dari dispatcher.
    pub queued: usize,
    /// Hasil pekerja job kirim.
    pub send: BatchReport,
}

fn worker_config() -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("corporate_invitation_worker")?,
        vec![JobType::new(SEND_JOB_TYPE)?],
        20,
        time::Duration::minutes(2),
        Backoff::new(time::Duration::minutes(1), time::Duration::minutes(30))?,
    )
}

fn worker_context(correlation_id: CorrelationId) -> AuditContext {
    AuditContext::new(correlation_id, Source::component(SourceComponent::Worker))
}

fn tx_error<E>(e: &AuditedTxError<E>) -> &'static str {
    match e {
        AuditedTxError::Work(_) => "work",
        AuditedTxError::Audit(_) => "audit",
        AuditedTxError::Database { .. } => "database",
    }
}

/// Satu putaran: dispatcher lalu pengirim.
pub async fn invitation_round(
    pool: &PgPool,
    clock: &dyn Clock,
    sender: &dyn NoticeSender,
    s: &InvitationWorkerSettings,
) -> Result<InvitationRoundReport, CorporateError> {
    let queued = dispatch(pool, clock, s).await?;
    let cfg = worker_config().map_err(|_| CorporateError::Internal("queue"))?;
    sweep_expired(pool, cfg.job_types(), clock)
        .await
        .map_err(|_| CorporateError::Internal("queue"))?;
    let send = run_batch(pool, &cfg, clock, |job| async move {
        send_job(pool, clock, sender, s, &job).await
    })
    .await
    .map_err(|_| CorporateError::Internal("queue"))?;
    Ok(InvitationRoundReport { queued, send })
}

/// Menjalankan pekerja undangan selamanya (proses `worker`).
pub async fn run_invitation_worker(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    sender: Arc<dyn NoticeSender>,
    settings: InvitationWorkerSettings,
) {
    tracing::info!("corporate_invitation_worker_starting");
    loop {
        match invitation_round(&pool, clock.as_ref(), sender.as_ref(), &settings).await {
            Ok(r) if r.queued > 0 || r.send.claimed > 0 => {
                tracing::info!(
                    queued = r.queued,
                    claimed = r.send.claimed,
                    succeeded = r.send.succeeded,
                    failed = r.send.failed,
                    "corporate_invitation_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "corporate_invitation_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

/// Dispatcher. Mengembalikan jumlah undangan baru.
async fn dispatch(
    pool: &PgPool,
    clock: &dyn Clock,
    s: &InvitationWorkerSettings,
) -> Result<usize, CorporateError> {
    let statuses: Vec<String> = s
        .settings
        .send_after()
        .statuses()
        .iter()
        .map(|v| (*v).to_owned())
        .collect();
    let rows = repo::dispatch_candidates(pool, &statuses, DISPATCH_BATCH)
        .await
        .map_err(repo_error)?;
    let mut by_order: BTreeMap<(Uuid, Uuid), Vec<Uuid>> = BTreeMap::new();
    for r in rows {
        by_order
            .entry((r.corporate_order_id, r.corporate_client_id))
            .or_default()
            .push(r.corporate_participant_id);
    }
    let mut queued = 0;
    for ((order_id, client_id), participants) in by_order {
        match dispatch_order(pool, clock, s, order_id, client_id, participants).await {
            Ok(n) => queued += n,
            Err(e) => {
                tracing::warn!(corporate_order_id = %order_id, error = e, "corporate_invitation_dispatch_failed")
            }
        }
    }
    Ok(queued)
}

async fn dispatch_order(
    pool: &PgPool,
    clock: &dyn Clock,
    s: &InvitationWorkerSettings,
    order_id: Uuid,
    client_id: Uuid,
    participants: Vec<Uuid>,
) -> Result<usize, &'static str> {
    let send_after = s.settings.send_after();
    let validity = s.validity;
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let context = worker_context(correlation_id);
    let r = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let status = repo::order_status_for_share(&mut *conn, client_id, order_id)
                .await
                .map_err(repo_error)?;
            if !status.is_some_and(|st| send_after.eligible(&st)) {
                // Tanpa event audit, transaksi dibatalkan.
                return Err(FlowError::Conflict);
            }
            let mut events: Vec<AuditEvent> = Vec::with_capacity(participants.len());
            for participant_id in participants {
                let n = NewInvitation {
                    id: new_id(),
                    created_at: now,
                    created_by: None,
                    corporate_client_id: client_id,
                    corporate_order_id: order_id,
                    corporate_participant_id: participant_id,
                    expires_at: now + validity,
                };
                let step = create_queued(&mut *conn, &n, ActorKind::System, correlation_id).await?;
                enqueue_send(&mut *conn, n.id, now).await?;
                events.push(inv_audit::status_event(StatusEvent {
                    code: EventCode::E18,
                    action: inv_audit::ACTION_QUEUED,
                    actor: Actor::system(),
                    context: &context,
                    client_id,
                    invitation_id: n.id,
                    participant_id,
                    version: step.version,
                    from: None,
                    to: InvitationStatus::Queued,
                    reason_code: None,
                    care_recipient_id: None,
                })?);
            }
            let n = events.len();
            Ok((n, events))
        })
    })
    .await;
    match r {
        Ok(n) => Ok(n),
        Err(AuditedTxError::Work(FlowError::Conflict)) => Ok(0),
        Err(e) => Err(tx_error(&e)),
    }
}

/// Satu transisi sistem + E-18 di transaksinya sendiri. `Ok(false)` = status sudah berubah (tanpa efek).
#[allow(clippy::too_many_arguments)]
async fn system_transition(
    pool: &PgPool,
    clock: &dyn Clock,
    invitation_id: Uuid,
    client_id: Uuid,
    participant_id: Uuid,
    to: InvitationStatus,
    action: &'static str,
    reason: Option<&'static str>,
) -> Result<bool, &'static str> {
    let correlation_id = CorrelationId::new();
    let context = worker_context(correlation_id);
    let r = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let step = transition(
                &mut *conn,
                invitation_id,
                client_id,
                to,
                ActorKind::System,
                None,
                reason,
                correlation_id,
            )
            .await?;
            let ev = inv_audit::status_event(StatusEvent {
                code: EventCode::E18,
                action,
                actor: Actor::system(),
                context: &context,
                client_id,
                invitation_id,
                participant_id,
                version: step.version,
                from: step.from,
                to,
                reason_code: reason,
                care_recipient_id: None,
            })?;
            Ok(((), vec![ev]))
        })
    })
    .await;
    match r {
        Ok(()) => Ok(true),
        Err(AuditedTxError::Work(FlowError::Conflict)) => Ok(false),
        Err(e) => Err(tx_error(&e)),
    }
}

fn code(s: &str) -> JobOutcome {
    JobOutcome::Fail(ErrorCode::or_invalid(s))
}

/// Token baru: (token di memori, hash). Galat = tanpa isi.
fn new_token() -> Result<(Sensitive<String>, [u8; 32]), ()> {
    let mut buf = vec![0u8; TOKEN_BYTES];
    let filled = fill_random(&mut buf);
    let raw = secret_bytes(buf);
    filled.map_err(|_| ())?;
    let token = URL_SAFE_NO_PAD.encode(raw.expose());
    drop(raw);
    let hash = sha256(token.as_bytes());
    Ok((Sensitive::new(token), hash))
}

async fn send_job(
    pool: &PgPool,
    clock: &dyn Clock,
    sender: &dyn NoticeSender,
    s: &InvitationWorkerSettings,
    job: &ClaimedJob,
) -> JobOutcome {
    let Some(invitation_id) = job.payload().ok().and_then(|p| p.id(SEND_JOB_KEY)) else {
        return code(ErrorCode::INVALID_PAYLOAD);
    };
    let facts = match repo::send_facts(pool, invitation_id).await {
        Ok(Some(f)) => f,
        Ok(None) => return code(ERROR_STATE),
        Err(_) => return JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY)),
    };
    let Some(status) = InvitationStatus::parse(&facts.status) else {
        return code(ERROR_STATE);
    };
    if status != InvitationStatus::Queued {
        return JobOutcome::Succeeded;
    }
    let (client_id, participant_id) = (facts.corporate_client_id, facts.corporate_participant_id);
    let finish = |r: Result<bool, &'static str>| match r {
        Ok(_) => JobOutcome::Succeeded,
        Err(_) => JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY)),
    };
    if !s.settings.send_after().eligible(&facts.order_status) {
        let r = system_transition(
            pool,
            clock,
            invitation_id,
            client_id,
            participant_id,
            InvitationStatus::Cancelled,
            inv_audit::ACTION_CANCELLED,
            Some(REASON_ORDER_NOT_ELIGIBLE),
        )
        .await;
        return finish(r);
    }
    if facts.participant_removed {
        // TD-2120: undangan yang antre sebelum baris snapshot dihapus atau dianonimkan tidak pernah dikirim.
        let r = system_transition(
            pool,
            clock,
            invitation_id,
            client_id,
            participant_id,
            InvitationStatus::Cancelled,
            inv_audit::ACTION_CANCELLED,
            Some(REASON_PARTICIPANT_REMOVED),
        )
        .await;
        return finish(r);
    }
    let now = clock.now();
    let Some(email) = facts.email.filter(|_| facts.expires_at > now) else {
        let r = system_transition(
            pool,
            clock,
            invitation_id,
            client_id,
            participant_id,
            InvitationStatus::SendFailed,
            inv_audit::ACTION_SEND_FAILED,
            Some(REASON_EXPIRED_BEFORE_SEND),
        )
        .await;
        return finish(r);
    };
    let Ok((token, hash)) = new_token() else {
        return JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY));
    };
    // Hash tercatat sebelum email dikirim: tautan yang sampai ke peserta selalu dapat ditukar.
    let mut conn = match pool.acquire().await {
        Ok(c) => c,
        Err(_) => return JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY)),
    };
    if repo::insert_token(&mut conn, new_id(), invitation_id, client_id, &hash, now)
        .await
        .is_err()
    {
        return JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY));
    }
    drop(conn);
    let body = Sensitive::new(invitation_body(
        &s.link_url.link(token.expose()),
        facts.expires_at,
        &s.support,
    ));
    drop(token);
    let sent = sender.send_text(&email, INVITATION_SUBJECT, &body).await;
    drop(body);
    let last_attempt = job.attempt() >= job.max_attempts();
    match sent {
        Ok(()) => {
            let r = system_transition(
                pool,
                clock,
                invitation_id,
                client_id,
                participant_id,
                InvitationStatus::Sent,
                inv_audit::ACTION_SENT,
                None,
            )
            .await;
            // Email sudah terkirim: galat pencatatan dicoba ulang (status masih `queued` sehingga email dapat
            // terkirim dua kali dengan token berbeda; keduanya sah sampai salah satunya dijawab).
            finish(r)
        }
        Err(NoticeError::Temporary) if !last_attempt => {
            JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY))
        }
        Err(_) => {
            let r = system_transition(
                pool,
                clock,
                invitation_id,
                client_id,
                participant_id,
                InvitationStatus::SendFailed,
                inv_audit::ACTION_SEND_FAILED,
                Some(REASON_DELIVERY_FAILED),
            )
            .await;
            match r {
                Ok(_) => JobOutcome::Fail(ErrorCode::or_invalid(ERROR_SEND_FAILED)),
                Err(_) => JobOutcome::Retry(ErrorCode::or_invalid(ERROR_SEND_TEMPORARY)),
            }
        }
    }
}
