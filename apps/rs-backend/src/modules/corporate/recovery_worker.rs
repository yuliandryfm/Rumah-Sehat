//! Proses `worker` pemulihan akses HR (A32-T13b bagian 3e; rancangan §4, R2.8, R3.1; KEPUTUSAN-908, -914, -917,
//! -942, -947, -966..-969). Tiga pekerjaan per putaran:
//!
//! - **Eksekusi** (job `corporate_recovery_execute`, satu per permintaan): satu transaksi `in_audited_tx` dengan urutan
//!   kunci tetap: proyeksi permintaan `FOR UPDATE` lebih dulu, lalu job (`complete` di transaksi yang sama). Status
//!   diperiksa ulang `approved` (pembatalan yang menang = job selesai tanpa efek). Flag mati = ditunda tanpa efek
//!   (R3.1). Masa tunggu dihitung dari jam server: `now() >= max(approval.created_at, flag enabled_at) + masa tunggu`;
//!   belum lewat = ditunda ke titik itu + jeda. Nilai flag tidak terbaca = ditunda (gagal-tertutup, R3.1 (c)).
//!   Prasyarat berubah (akun atau perusahaan tidak aktif, keanggotaan pemohon bukan lagi yang tercatat, saksi J1
//!   tidak aktif) = `approved -> cancelled` alasan `precondition_failed`, tanpa niat IdP dan tanpa percobaan ulang
//!   (R2.8). Email pemilik `request_created` dan `request_approved` belum tercatat terkirim = ditunda dengan log
//!   `owner_notice_unsent`, tanpa transisi (KEPUTUSAN-1025, A32-T14 B8a). Batas harian 5 eksekusi per 24 jam (kunci advisory transaksi, R2.8) tercapai = ditunda satu jam,
//!   peringatan. Lolos semua = `approved -> executed`, niat `reset_wa_factor` (`identity::api::record_wa_reset_intent`),
//!   tautan eksekusi permintaan <-> niat <-> persetujuan (`car_execution`, KEPUTUSAN-985), pemberitahuan, dan E-04 di
//!   transaksi yang sama (KEPUTUSAN-908). Worker IdP membaca tautan itu lewat [`recovery_execution_context`]
//!   (prasyarat DB murni, rancangan A32-T14 §3.2). Lantai DB `ck_car_state_execute_waiting`
//!   (KEPUTUSAN-942) yang tetap menolak = ditunda dengan `run_at` dari nilai DB, bukan galat.
//! - **Kedaluwarsa**: permintaan belum disetujui yang dibuat lebih dari masa kedaluwarsa (Clock) menjadi `expired`
//!   (pelaku `system`), satu transaksi per permintaan dengan `FOR UPDATE SKIP LOCKED`, pemberitahuan dan E-04.
//! - **Pembersihan token**: token pembatalan yang kedaluwarsa atau terpakai lebih dari 7 hari dihapus bertahap.
//!
//! Penyapu dan pembersihan tetap berjalan saat flag mati (R3.1: permintaan yang ada tetap dapat dihentikan). Selama
//! proses dengan flag hidup belum berhasil mencatat status flagnya di DB, eksekusi dilewati seluruhnya (baris flag
//! lama tidak dipercaya; review keamanan 07774a0 L-2, DBA butir 3, KEPUTUSAN-981). Pelaksana
//! reset faktor WhatsApp milik A32-T14; sampai itu penjaga start worker (KEPUTUSAN-960) menolak flag hidup, jadi jalur
//! eksekusi production saat ini hanya menunda. Nama event log stabil untuk aturan peringatan TD-240.

use super::recovery_domain::{Actor as FlowActor, RecoveryStatus, RecoveryTimings};
use super::recovery_notice_repo as notice_repo;
use super::recovery_repo::{self as repo, EventDetails, Evidence, RepoError};
use super::recovery_service::{
    REQUEST_CANCELLED_ACTION, REQUEST_POLICY, RecoveryError, audit_code, enqueue_cancel_notice,
    enqueue_kind_notice, transition, transition_error,
};
use super::recovery_staff::{EXECUTE_JOB_TYPE, EXECUTE_REQUEST_KEY};
use super::recovery_staff_repo as staff_repo;
use super::recovery_worker_repo::{self as worker_repo, ExecuteFacts};
use crate::modules::identity::api::{record_wa_reset_intent, recovery_accounts};
use audit::{
    Actor as AuditActor, AuditContext, AuditErrorKind, AuditEvent, AuditedTxError, EventCode,
    FieldChange, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobType, Lease,
    LeaseOutcome, WorkerConfig, WorkerId, complete, defer, run_batch, sweep_expired,
};
use sqlx::PgPool;
use status_flow::TransitionError;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Batas eksekusi pemulihan per 24 jam untuk realm `korporat` (rancangan §4.3 butir 2, R2.8; ADR-032 butir 7.3).
pub const DAILY_EXECUTION_LIMIT: i64 = 5;
/// Jeda tambahan sesudah masa tunggu sebelum job diambil lagi (menyerap selisih jam aplikasi-DB).
const WAIT_MARGIN: time::Duration = time::Duration::minutes(1);
/// Penundaan saat flag mati, nilai flag tidak terbaca, atau batas harian tercapai (rancangan §4.3 butir 2: +1 jam).
const RECHECK: time::Duration = time::Duration::hours(1);
/// Token pembatalan yang kedaluwarsa atau terpakai lebih lama dari ini dihapus (KEPUTUSAN-969).
const TOKEN_RETENTION: time::Duration = time::Duration::days(7);
const EXPIRED_ACTION: &str = "corporate_access_recovery_expired";
const EXECUTED_ACTION: &str = "corporate_access_recovery_executed";
const PRECONDITION_FAILED: &str = "precondition_failed";
const ERROR_FAILED: &str = "corporate_recovery_execute_failed";

/// Nama event log (kontrak aturan peringatan TD-240).
pub const LOG_EXECUTED: &str = "corporate_recovery_executed";
pub const LOG_DAILY_LIMIT: &str = "corporate_recovery_execute_daily_limit";
pub const LOG_PRECONDITION_FAILED: &str = "corporate_recovery_execute_precondition_failed";
pub const LOG_DEFERRED: &str = "corporate_recovery_execute_deferred";
pub const LOG_FAILED: &str = "corporate_recovery_execute_failed";
pub const LOG_EXPIRED: &str = "corporate_recovery_expired";
/// Eksekusi satu putaran dilewati karena status flag proses ini belum tercatat (KEPUTUSAN-981).
pub const LOG_EXECUTE_SKIPPED: &str = "corporate_recovery_execute_skipped";
/// Alasan eksekusi dilewati/ditunda saat nilai flag tidak dapat dipercaya (gagal-tertutup, R3.1 (c)).
const FLAG_STATE_UNKNOWN: &str = "flag_state_unknown";
/// Alasan eksekusi ditunda karena email pemilik `request_created`/`request_approved` belum tercatat terkirim (rancangan
/// A32-T14 §3.2, §4.1, §11.2; KEPUTUSAN-1025), dicatat dengan [`LOG_EXECUTE_SKIPPED`].
const OWNER_NOTICE_UNSENT: &str = "owner_notice_unsent";

/// Pengaturan pekerja pemulihan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryWorkerSettings {
    /// `CORPORATE_RECOVERY_ENABLED` proses ini (penjaga start KEPUTUSAN-960 sudah diterapkan saat memuat konfigurasi).
    pub enabled: bool,
    /// Nilai waktu yang sudah divalidasi batas bawahnya.
    pub timings: RecoveryTimings,
    /// Jeda antar-putaran.
    pub interval: Duration,
    /// Permintaan kedaluwarsa, job eksekusi, dan token maksimum per putaran.
    pub batch: u16,
}

impl RecoveryWorkerSettings {
    /// Bawaan: putaran tiap 60 detik, 20 butir per putaran.
    pub fn new(enabled: bool, timings: RecoveryTimings) -> Self {
        Self {
            enabled,
            timings,
            interval: Duration::from_secs(60),
            batch: 20,
        }
    }
}

/// Ringkasan satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecoveryRoundReport {
    /// Hasil pekerja job eksekusi.
    pub execute: BatchReport,
    /// Permintaan yang menjadi `expired`.
    pub expired: usize,
    /// Token pembatalan yang dihapus.
    pub tokens_purged: u64,
    /// Eksekusi dilewati karena status flag proses ini belum tercatat (`flag_state_unknown`, KEPUTUSAN-981).
    pub execute_skipped: bool,
}

/// Jenis galat pustaka audit sebagai teks statis untuk log (tanpa Debug objek; ADR-010 butir 1).
fn audit_kind_code(kind: AuditErrorKind) -> &'static str {
    match kind {
        AuditErrorKind::InvalidCode => "invalid_code",
        AuditErrorKind::MissingField => "missing_field",
        AuditErrorKind::ForbiddenField => "forbidden_field",
        AuditErrorKind::FieldNotAllowed => "field_not_allowed",
        AuditErrorKind::ValueNotAllowed => "value_not_allowed",
        AuditErrorKind::InvalidPolicy => "invalid_policy",
        AuditErrorKind::InvalidCombination => "invalid_combination",
        AuditErrorKind::InvalidValue => "invalid_value",
        AuditErrorKind::Serialization => "serialization",
        AuditErrorKind::Write => "write",
        AuditErrorKind::TransactionEscaped => "transaction_escaped",
    }
}

/// Rincian galat transaksi teraudit di luar galat aksi: `(error_kind, sqlstate)`, keduanya teks statis atau kode
/// SQLSTATE (tanpa pesan/DETAIL yang dapat memuat isi baris; review keamanan 07774a0 L-3, KEPUTUSAN-982).
fn tx_failure<E>(e: &AuditedTxError<E>) -> (&'static str, &str) {
    match e {
        AuditedTxError::Work(_) => ("work", "-"),
        AuditedTxError::Audit(a) => (audit_kind_code(a.kind()), "-"),
        AuditedTxError::Database { sqlstate } => ("database", sqlstate.as_deref().unwrap_or("-")),
    }
}

fn worker_config(batch: u16) -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("corporate_recovery_worker")?,
        vec![JobType::new(EXECUTE_JOB_TYPE)?],
        batch.clamp(1, platform_jobs::MAX_BATCH_SIZE),
        time::Duration::minutes(2),
        Backoff::new(time::Duration::minutes(1), time::Duration::hours(1))?,
    )
}

/// Mencatat status flag proses ini di baris tunggal `corporate_access_recovery_flag_state` (R3.1, KEPUTUSAN-968).
/// `enabled_at` diisi trigger jam server pada transisi mati->hidup; dikembalikan untuk log.
pub async fn record_recovery_flag_state(
    pool: &PgPool,
    enabled: bool,
) -> Result<Option<OffsetDateTime>, RecoveryError> {
    worker_repo::record_flag_state(pool, new_id(), enabled)
        .await
        .map_err(super::recovery_service::repo_error)
}

/// Pekerja pemulihan satu proses: mengingat apakah status flag proses ini sudah tercatat di DB (KEPUTUSAN-968, -981).
pub struct RecoveryWorker {
    settings: RecoveryWorkerSettings,
    cfg: WorkerConfig,
    flag_recorded: bool,
}

impl RecoveryWorker {
    /// Pekerja baru; status flag belum tercatat.
    pub fn new(settings: RecoveryWorkerSettings) -> Result<Self, RecoveryError> {
        let cfg = worker_config(settings.batch).map_err(|_| RecoveryError::Internal("queue"))?;
        Ok(Self {
            settings,
            cfg,
            flag_recorded: false,
        })
    }

    /// `true` bila status flag proses ini sudah berhasil dicatat.
    pub fn flag_recorded(&self) -> bool {
        self.flag_recorded
    }

    /// Satu putaran: bila status flag belum tercatat, catat dulu (gagal = peringatan, dicoba lagi putaran berikut);
    /// lalu sapu, kedaluwarsa, pembersihan token, dan eksekusi. Flag hidup yang belum tercatat = eksekusi dilewati
    /// (`flag_state_unknown`): baris flag lama dapat memuat `enabled_at` dari penyalaan sebelumnya sehingga masa tunggu
    /// sejak penyalaan ulang terlewati (review keamanan 07774a0 L-2). Flag mati tidak pernah mengeksekusi.
    pub async fn tick(
        &mut self,
        pool: &PgPool,
        clock: &dyn Clock,
    ) -> Result<RecoveryRoundReport, RecoveryError> {
        if !self.flag_recorded {
            match record_recovery_flag_state(pool, self.settings.enabled).await {
                Ok(_) => {
                    tracing::info!(
                        enabled = self.settings.enabled,
                        "corporate_recovery_flag_recorded"
                    );
                    self.flag_recorded = true;
                }
                Err(e) => tracing::warn!(error = %e, "corporate_recovery_flag_record_failed"),
            }
        }
        let execute = !self.settings.enabled || self.flag_recorded;
        recovery_round_with(pool, clock, &self.settings, &self.cfg, execute).await
    }
}

/// Perulangan pekerja: putaran setiap `interval` lewat [`RecoveryWorker::tick`].
pub async fn run_recovery_worker(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: RecoveryWorkerSettings,
) {
    let Ok(mut worker) = RecoveryWorker::new(settings) else {
        tracing::error!("corporate_recovery_worker_config_invalid");
        return;
    };
    loop {
        match worker.tick(&pool, clock.as_ref()).await {
            Ok(r) if r.expired > 0 || r.tokens_purged > 0 || r.execute.claimed > 0 => {
                tracing::info!(
                    expired = r.expired,
                    tokens_purged = r.tokens_purged,
                    claimed = r.execute.claimed,
                    succeeded = r.execute.succeeded,
                    requeued = r.execute.requeued,
                    failed = r.execute.failed,
                    "corporate_recovery_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "corporate_recovery_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

/// Satu putaran (dipakai test) dengan anggapan pemanggil sudah mencatat status flag (`record_recovery_flag_state`):
/// sapu sewa job eksekusi yang habis, kedaluwarsa, pembersihan token, lalu eksekusi.
pub async fn recovery_round(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &RecoveryWorkerSettings,
) -> Result<RecoveryRoundReport, RecoveryError> {
    let cfg = worker_config(settings.batch).map_err(|_| RecoveryError::Internal("queue"))?;
    recovery_round_with(pool, clock, settings, &cfg, true).await
}

async fn recovery_round_with(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &RecoveryWorkerSettings,
    cfg: &WorkerConfig,
    execute: bool,
) -> Result<RecoveryRoundReport, RecoveryError> {
    let queue = |_| RecoveryError::Internal("queue");
    sweep_expired(pool, cfg.job_types(), clock)
        .await
        .map_err(queue)?;
    let expired = expire_requests(pool, clock, settings).await?;
    let tokens_purged = worker_repo::purge_cancel_tokens(
        pool,
        clock.now() - TOKEN_RETENTION,
        i64::from(settings.batch),
    )
    .await
    .map_err(super::recovery_service::repo_error)?;
    if !execute {
        tracing::warn!(reason = FLAG_STATE_UNKNOWN, "{}", LOG_EXECUTE_SKIPPED);
        return Ok(RecoveryRoundReport {
            execute: BatchReport::default(),
            expired,
            tokens_purged,
            execute_skipped: true,
        });
    }
    let execute = run_batch(pool, cfg, clock, |job| async move {
        execute_job(pool, clock, settings, &job).await
    })
    .await
    .map_err(queue)?;
    Ok(RecoveryRoundReport {
        execute,
        expired,
        tokens_purged,
        execute_skipped: false,
    })
}

fn worker_context(correlation_id: CorrelationId) -> AuditContext {
    AuditContext::new(correlation_id, Source::component(SourceComponent::Worker))
}

fn status_change(from: RecoveryStatus, to: RecoveryStatus) -> Result<FieldChange, RecoveryError> {
    Ok(FieldChange::new(
        "status",
        Some(Value::Code(audit_code(from.as_str())?)),
        Some(Value::Code(audit_code(to.as_str())?)),
    ))
}

/// Penyapu kedaluwarsa (rancangan §4.1, R3.1: tetap berjalan saat flag mati).
async fn expire_requests(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &RecoveryWorkerSettings,
) -> Result<usize, RecoveryError> {
    let now = clock.now();
    let cutoff = now - settings.timings.expiry;
    let candidates = worker_repo::expiry_candidates(pool, cutoff, i64::from(settings.batch))
        .await
        .map_err(super::recovery_service::repo_error)?;
    let mut expired = 0;
    for request_id in candidates {
        let correlation_id = CorrelationId::new();
        let r = in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let Some(state) = worker_repo::lock_expirable(conn, request_id, cutoff)
                    .await
                    .map_err(super::recovery_service::repo_error)?
                else {
                    return Err(ExpiryStop::Skip);
                };
                let from = RecoveryStatus::parse(&state.status)
                    .ok_or(RecoveryError::Internal("corrupt_row"))?;
                transition(
                    conn,
                    request_id,
                    FlowActor::System,
                    EventDetails {
                        event_id: new_id(),
                        actor: FlowActor::System,
                        actor_account_id: None,
                        reason_code: None,
                        correlation_id,
                        at: now,
                        hr_account_id: state.hr_account_id,
                        corporate_client_id: state.corporate_client_id,
                        evidence: Evidence::default(),
                    },
                    RecoveryStatus::Expired,
                )
                .await
                .map_err(|e| ExpiryStop::Failed(transition_error(e)))?;
                enqueue_kind_notice(conn, "request_expired", request_id, now).await?;
                let event = AuditEvent::new(
                    EventCode::E04,
                    audit_code(EXPIRED_ACTION)?,
                    AuditActor::system(),
                    ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
                )
                .tenant(state.corporate_client_id)
                .outcome(Outcome::success())
                .context(&worker_context(correlation_id))
                .change(status_change(from, RecoveryStatus::Expired)?);
                Ok(((), vec![event]))
            })
        })
        .await;
        match r {
            Ok(()) => {
                expired += 1;
                tracing::info!(request_id = %request_id, "{}", LOG_EXPIRED);
            }
            // Sudah ditangani instans lain atau statusnya berubah.
            Err(AuditedTxError::Work(ExpiryStop::Skip)) => {}
            Err(AuditedTxError::Work(ExpiryStop::Failed(e))) => {
                tracing::warn!(request_id = %request_id, error = %e, "corporate_recovery_expiry_failed");
            }
            Err(other) => {
                let (error_kind, sqlstate) = tx_failure(&other);
                tracing::warn!(
                    request_id = %request_id,
                    error_kind,
                    sqlstate,
                    "corporate_recovery_expiry_failed"
                );
            }
        }
    }
    Ok(expired)
}

/// Hasil transaksi kedaluwarsa yang tidak di-commit.
#[derive(Debug)]
enum ExpiryStop {
    /// Sudah ditangani instans lain, sedang dikunci, atau statusnya berubah.
    Skip,
    /// Galat repositori atau transisi; dicatat sebagai peringatan dengan Display statis `RecoveryError` (ADR-010
    /// butir 1; review kode 07774a0 butir 5).
    Failed(RecoveryError),
}

impl From<RecoveryError> for ExpiryStop {
    fn from(e: RecoveryError) -> Self {
        Self::Failed(e)
    }
}

/// Hasil transaksi eksekusi yang di-commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Applied {
    Executed,
    PreconditionFailed(&'static str),
}

/// Hasil transaksi eksekusi yang tidak di-commit (transaksi dibatalkan; tindak lanjut job di luar transaksi).
#[derive(Debug)]
enum Stop {
    /// Status bukan `approved` (dibatalkan atau sudah final): job selesai tanpa efek.
    Noop,
    /// Ditunda ke `run_at` tanpa efek (`why` untuk log).
    Defer {
        run_at: OffsetDateTime,
        why: &'static str,
    },
    /// Sewa hilang saat menandai selesai.
    LeaseLost,
    /// Galat sementara: dicoba ulang dengan backoff.
    Failed(RecoveryError),
}

impl From<RecoveryError> for Stop {
    fn from(e: RecoveryError) -> Self {
        Self::Failed(e)
    }
}

/// Titik paling awal eksekusi boleh terjadi menurut jam server: `max(persetujuan, flag dinyalakan) + masa tunggu`
/// (R3.1). `None` = nilai flag tidak ada (gagal-tertutup).
fn execute_due(facts: &ExecuteFacts, waiting: Duration) -> Option<OffsetDateTime> {
    let enabled_at = facts.flag_enabled_at?;
    Some(facts.approval_created_at.max(enabled_at) + waiting)
}

/// Galat transisi eksekusi. Lantai DB masa tunggu (`ck_car_state_execute_waiting`, review DBA 16e605c butir 2) =
/// tunda ke `approval.created_at + masa tunggu + jeda` (nilai DB), bukan galat internal.
fn execute_transition_stop(
    e: TransitionError<RecoveryStatus, RepoError>,
    facts: &ExecuteFacts,
    waiting: Duration,
) -> Stop {
    match e {
        // Titik lantai sudah lewat menurut jam DB (masa tunggu DB lebih panjang dari konfigurasi) = periksa ulang
        // satu jam lagi, tidak berputar cepat.
        TransitionError::Store(RepoError::ExecuteWaiting) => {
            let floor = facts.approval_created_at + waiting + WAIT_MARGIN;
            Stop::Defer {
                run_at: if floor > facts.db_now {
                    floor
                } else {
                    facts.db_now + RECHECK
                },
                why: "db_waiting_floor",
            }
        }
        TransitionError::NotAllowed { .. } => Stop::Noop,
        other => Stop::Failed(super::recovery_service::transition_error(other)),
    }
}

/// Prasyarat eksekusi (R2.8). `Some(alasan log)` = gagal.
async fn precondition_failure(
    conn: &mut sqlx::PgConnection,
    facts: &ExecuteFacts,
) -> Result<Option<&'static str>, RecoveryError> {
    let repo_err = super::recovery_service::repo_error;
    let mut accounts = vec![facts.hr_account_id];
    accounts.extend(facts.peer_account_id);
    let found = recovery_accounts(conn, &accounts)
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let active = |id: Uuid| found.iter().any(|a| a.id == id && a.active);
    if !active(facts.hr_account_id) {
        return Ok(Some("requester_account_inactive"));
    }
    if worker_repo::client_status(conn, facts.corporate_client_id)
        .await
        .map_err(repo_err)?
        .as_deref()
        != Some("active")
    {
        return Ok(Some("company_inactive"));
    }
    // Keanggotaan pemohon yang tercatat masih aktif (dikunci FOR SHARE); keanggotaan baru (ID lain) tidak dihitung.
    let member = staff_repo::lock_member(conn, facts.corporate_member_id)
        .await
        .map_err(repo_err)?;
    if !member.is_some_and(|m| {
        m.account_id == facts.hr_account_id && m.corporate_client_id == facts.corporate_client_id
    }) {
        return Ok(Some("requester_membership_changed"));
    }
    if facts.route == "j1" {
        let (Some(peer_member), Some(peer_account)) = (facts.peer_member_id, facts.peer_account_id)
        else {
            return Ok(Some("witness_missing"));
        };
        let peer = staff_repo::lock_member(conn, peer_member)
            .await
            .map_err(repo_err)?;
        // Label per cabang (catatan A review kode, KEPUTUSAN-1021): keanggotaan saksi dan akun saksi dibedakan.
        if !peer.is_some_and(|m| {
            m.account_id == peer_account && m.corporate_client_id == facts.corporate_client_id
        }) {
            return Ok(Some("witness_membership_changed"));
        }
        if !active(peer_account) {
            return Ok(Some("witness_account_inactive"));
        }
    }
    Ok(None)
}

/// Handler job eksekusi (KEPUTUSAN-908, -917, -947; R2.8, R3.1).
async fn execute_job(
    pool: &PgPool,
    clock: &dyn Clock,
    settings: &RecoveryWorkerSettings,
    job: &ClaimedJob,
) -> JobOutcome {
    let Some(request_id) = job
        .payload()
        .ok()
        .filter(|p| p.len() == 1)
        .and_then(|p| p.id(EXECUTE_REQUEST_KEY))
    else {
        return JobOutcome::Fail(ErrorCode::or_invalid(ErrorCode::INVALID_PAYLOAD));
    };
    let lease = job.lease().clone();
    let enabled = settings.enabled;
    let waiting = settings.timings.waiting;
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let tx_lease = lease.clone();
    let r = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let repo_err = super::recovery_service::repo_error;
            // 1. Kunci proyeksi lebih dulu, lalu (di akhir) job: urutan sama dengan pembatalan (KEPUTUSAN-947).
            let Some(state) = repo::lock_state(conn, request_id).await.map_err(repo_err)? else {
                return Err(Stop::Noop);
            };
            if state.status != RecoveryStatus::Approved.as_str() {
                return Err(Stop::Noop);
            }
            // 2. Flag mati: tunda tanpa efek (R3.1).
            if !enabled {
                return Err(Stop::Defer {
                    run_at: now + RECHECK,
                    why: "flag_disabled",
                });
            }
            let facts = worker_repo::execute_facts(conn, request_id)
                .await
                .map_err(repo_err)?
                .ok_or(Stop::Failed(RecoveryError::Internal("corrupt_row")))?;
            // 3. Masa tunggu dari jam server sejak max(persetujuan, flag dinyalakan) (R3.1).
            let Some(due) = execute_due(&facts, waiting) else {
                return Err(Stop::Defer {
                    run_at: now + RECHECK,
                    why: FLAG_STATE_UNKNOWN,
                });
            };
            if facts.db_now < due {
                return Err(Stop::Defer {
                    run_at: due + WAIT_MARGIN,
                    why: "waiting",
                });
            }
            let context = worker_context(correlation_id);
            let details = |reason: Option<&'static str>| EventDetails {
                event_id: new_id(),
                actor: FlowActor::System,
                actor_account_id: None,
                reason_code: reason,
                correlation_id,
                at: now,
                hr_account_id: state.hr_account_id,
                corporate_client_id: state.corporate_client_id,
                evidence: Evidence::default(),
            };
            // 4. Prasyarat berubah: batal tanpa niat IdP dan tanpa percobaan ulang (R2.8).
            if let Some(why) = precondition_failure(conn, &facts).await? {
                transition(
                    conn,
                    request_id,
                    FlowActor::System,
                    details(Some(PRECONDITION_FAILED)),
                    RecoveryStatus::Cancelled,
                )
                .await
                .map_err(|e| execute_transition_stop(e, &facts, waiting))?;
                enqueue_cancel_notice(conn, request_id, now).await?;
                let event = AuditEvent::new(
                    EventCode::E04,
                    audit_code(REQUEST_CANCELLED_ACTION)?,
                    AuditActor::system(),
                    ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
                )
                .tenant(state.corporate_client_id)
                .outcome(Outcome::success())
                .context(&context)
                .change(FieldChange::new(
                    "reason_code",
                    None,
                    Some(Value::Code(audit_code(PRECONDITION_FAILED)?)),
                ))
                .change(status_change(
                    RecoveryStatus::Approved,
                    RecoveryStatus::Cancelled,
                )?);
                return finish(
                    conn,
                    &tx_lease,
                    now,
                    Applied::PreconditionFailed(why),
                    event,
                )
                .await;
            }
            // 4b. Email pemilik `request_created` dan `request_approved` wajib tercatat terkirim (KEPUTUSAN-1025): pemilik
            // harus sempat membatalkan. Belum = tunda tanpa transisi (gagal-tertutup).
            if !notice_repo::owner_notices_sent(conn, request_id, state.hr_account_id)
                .await
                .map_err(repo_err)?
            {
                return Err(Stop::Defer {
                    run_at: now + RECHECK,
                    why: OWNER_NOTICE_UNSENT,
                });
            }
            // 5. Batas harian (kunci advisory transaksi, lalu hitung): tercapai = tunda, tanpa transisi.
            let executed =
                worker_repo::lock_and_count_executed_since(conn, now - time::Duration::DAY)
                    .await
                    .map_err(repo_err)?;
            if executed >= DAILY_EXECUTION_LIMIT {
                return Err(Stop::Defer {
                    run_at: now + RECHECK,
                    why: "daily_limit",
                });
            }
            // 6. Eksekusi + niat reset faktor WhatsApp di transaksi yang sama (KEPUTUSAN-908).
            transition(
                conn,
                request_id,
                FlowActor::System,
                details(None),
                RecoveryStatus::Executed,
            )
            .await
            .map_err(|e| execute_transition_stop(e, &facts, waiting))?;
            let intent_id = record_wa_reset_intent(
                conn,
                state.hr_account_id,
                correlation_id,
                &foundation::FixedClock::new(now),
            )
            .await
            .map_err(|_| Stop::Failed(RecoveryError::Internal("wa_reset_intent")))?;
            // Tautan permintaan <-> niat <-> persetujuan di transaksi `executed` yang sama (KEPUTUSAN-985): worker
            // IdP hanya menjalankan niat yang tautannya ada (`recovery_execution_context`).
            worker_repo::insert_execution(
                conn,
                request_id,
                state.hr_account_id,
                intent_id,
                facts.approval_id,
            )
            .await
            .map_err(repo_err)?;
            enqueue_kind_notice(conn, "request_executed", request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                audit_code(EXECUTED_ACTION)?,
                AuditActor::system(),
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(state.corporate_client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(status_change(
                RecoveryStatus::Approved,
                RecoveryStatus::Executed,
            )?);
            finish(conn, &tx_lease, now, Applied::Executed, event).await
        })
    })
    .await;
    match r {
        Ok(Applied::Executed) => {
            tracing::info!(request_id = %request_id, "{}", LOG_EXECUTED);
            JobOutcome::Completed(LeaseOutcome::Applied)
        }
        Ok(Applied::PreconditionFailed(why)) => {
            tracing::warn!(request_id = %request_id, reason = why, "{}", LOG_PRECONDITION_FAILED);
            JobOutcome::Completed(LeaseOutcome::Applied)
        }
        Err(AuditedTxError::Work(Stop::Noop)) => JobOutcome::Succeeded,
        Err(AuditedTxError::Work(Stop::LeaseLost)) => {
            JobOutcome::Completed(LeaseOutcome::LeaseLost)
        }
        Err(AuditedTxError::Work(Stop::Defer { run_at, why })) => {
            defer_job(pool, clock, &lease, request_id, run_at, why).await
        }
        Err(AuditedTxError::Work(Stop::Failed(e))) => {
            tracing::warn!(request_id = %request_id, error = %e, "{}", LOG_FAILED);
            JobOutcome::Retry(ErrorCode::or_invalid(ERROR_FAILED))
        }
        Err(other) => {
            let (error_kind, sqlstate) = tx_failure(&other);
            tracing::warn!(request_id = %request_id, error_kind, sqlstate, "{}", LOG_FAILED);
            JobOutcome::Retry(ErrorCode::or_invalid(ERROR_FAILED))
        }
    }
}

/// Menandai job selesai di transaksi yang sama dengan transisinya; sewa hilang = transaksi dibatalkan.
async fn finish(
    conn: &mut sqlx::PgConnection,
    lease: &Lease,
    now: OffsetDateTime,
    applied: Applied,
    event: AuditEvent,
) -> Result<(Applied, Vec<AuditEvent>), Stop> {
    match complete(&mut *conn, lease, &foundation::FixedClock::new(now)).await {
        Ok(LeaseOutcome::Applied) => Ok((applied, vec![event])),
        Ok(LeaseOutcome::LeaseLost) => Err(Stop::LeaseLost),
        Err(_) => Err(Stop::Failed(RecoveryError::Internal("queue"))),
    }
}

async fn defer_job(
    pool: &PgPool,
    clock: &dyn Clock,
    lease: &Lease,
    request_id: Uuid,
    run_at: OffsetDateTime,
    why: &'static str,
) -> JobOutcome {
    // `defer` menuntut `run_at` di masa depan menurut Clock; nilai dari DB yang sudah lewat menurut Clock digeser.
    let run_at = run_at.max(clock.now() + time::Duration::SECOND);
    if why == "daily_limit" {
        tracing::warn!(request_id = %request_id, limit = DAILY_EXECUTION_LIMIT, "{}", LOG_DAILY_LIMIT);
    } else if why == OWNER_NOTICE_UNSENT {
        tracing::warn!(request_id = %request_id, reason = why, "{}", LOG_EXECUTE_SKIPPED);
    } else {
        tracing::info!(request_id = %request_id, reason = why, "{}", LOG_DEFERRED);
    }
    match defer(pool, lease, run_at, clock).await {
        Ok(o) => JobOutcome::Deferred(o),
        Err(_) => JobOutcome::Retry(ErrorCode::or_invalid(ERROR_FAILED)),
    }
}

/// Prasyarat DB niat reset faktor WhatsApp yang lulus (rancangan A32-T14 §3.2, KEPUTUSAN-985): niat terikat ke
/// satu permintaan `executed` lewat tautan eksekusi. Hanya ID dan waktu; tanpa email, nama, atau isian pemohon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryExecutionContext {
    /// Permintaan pemulihan yang dieksekusi.
    pub request_id: Uuid,
    /// Akun HR pemilik permintaan (= akun niat, FK komposit tautan).
    pub hr_account_id: Uuid,
    /// Perusahaan permintaan (tenant audit).
    pub corporate_client_id: Uuid,
    /// Persetujuan yang mendasari eksekusi.
    pub approval_id: Uuid,
    /// `car_execution.created_at` (jam server saat transisi `executed`): acuan batas umur KEPUTUSAN-1024.
    pub executed_at: OffsetDateTime,
    /// `now()` server saat dibaca.
    pub db_now: OffsetDateTime,
}

/// Galat baca konteks eksekusi (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryContextUnavailable;

/// Masa tunggu minimum sejak persetujuan yang diperiksa ulang worker IdP: batas bawah konfigurasi
/// (`RecoveryTimings::MINIMUM.waiting`, 24 jam, KEPUTUSAN-916/-920) yang juga lantai DB `ck_car_state_execute_waiting`
/// (KEPUTUSAN-942). Worker IdP tidak memegang konfigurasi pemulihan, jadi memakai lantai ini.
const CONTEXT_MIN_WAITING: time::Duration = time::Duration::hours(24);

/// Penilaian murni fakta tautan eksekusi (rancangan A32-T14 §3.2). `Err(alasan)` = prasyarat gagal; alasan statis
/// untuk test dan diagnosis, tanpa nilai. Waktu hanya dari jam server (`approval.created_at`, `car_execution.created_at`,
/// `now()`), tidak dari jam aplikasi.
fn evaluate_execution(
    row: &worker_repo::ExecutionRow,
    hr_account_active: bool,
) -> Result<(), &'static str> {
    if row.status != RecoveryStatus::Executed.as_str() {
        return Err("not_executed");
    }
    if row.state_approval_id != Some(row.approval_id) {
        return Err("approval_mismatch");
    }
    let earliest = row.approval_created_at + CONTEXT_MIN_WAITING;
    if row.executed_at < earliest || row.db_now < earliest {
        return Err("waiting_not_elapsed");
    }
    // Pemisahan peran dibaca ulang (review keamanan S-12): penyetuju, verifikator, pemilik akun, pencatat permintaan
    // (bila ada), dan HR rekan saksi J1 (bila ada) berbeda berpasangan. CHECK DB menegakkan sebagian pasangan; di sini
    // seluruhnya, termasuk verifikator vs pencatat dan rekan vs pelaku lain.
    let mut people = vec![row.approved_by, row.verified_by, row.hr_account_id];
    people.extend(row.request_created_by);
    people.extend(row.peer_account_id);
    for (i, a) in people.iter().enumerate() {
        if people.iter().skip(i + 1).any(|b| b == a) {
            return Err("roles_not_distinct");
        }
    }
    if !row.owner_notices_sent {
        return Err(OWNER_NOTICE_UNSENT);
    }
    if !row.member_active {
        return Err("member_inactive");
    }
    if row.client_status.as_deref() != Some("active") {
        return Err("company_inactive");
    }
    if !hr_account_active {
        return Err("account_inactive");
    }
    Ok(())
}

/// Prasyarat DB niat reset faktor WhatsApp `intent_id` untuk worker IdP (rancangan A32-T14 §3.2, KEPUTUSAN-985):
/// tautan eksekusi ada untuk niat ini; permintaan `executed` dengan persetujuan yang sama; persetujuan dibuat
/// minimal 24 jam sebelum eksekusi dan sebelum sekarang (jam server); pelaku berbeda berpasangan; akun HR aktif,
/// keanggotaan yang tercatat masih aktif, dan perusahaan aktif. `None` bila salah satu tidak terpenuhi (dipakai
/// handler worker IdP, rancangan §9 B5a, untuk menolak niat tanpa panggilan Keycloak). Hanya baca, di koneksi
/// pemanggil; pemanggil tidak boleh menahan transaksi terbuka selama panggilan Keycloak (KEPUTUSAN-125). Sejak B8a juga
/// "email pemilik `request_created` dan `request_approved` tercatat terkirim" (rancangan §3.2, KEPUTUSAN-1025).
pub async fn recovery_execution_context(
    conn: &mut sqlx::PgConnection,
    intent_id: Uuid,
) -> Result<Option<RecoveryExecutionContext>, RecoveryContextUnavailable> {
    let Some(row) = worker_repo::execution_row(conn, intent_id)
        .await
        .map_err(|_| RecoveryContextUnavailable)?
    else {
        return Ok(None);
    };
    let accounts = recovery_accounts(conn, &[row.hr_account_id])
        .await
        .map_err(|_| RecoveryContextUnavailable)?;
    let active = accounts
        .iter()
        .any(|a| a.id == row.hr_account_id && a.active && a.account_type == "corporate_admin");
    if evaluate_execution(&row, active).is_err() {
        return Ok(None);
    }
    Ok(Some(RecoveryExecutionContext {
        request_id: row.request_id,
        hr_account_id: row.hr_account_id,
        corporate_client_id: row.corporate_client_id,
        approval_id: row.approval_id,
        executed_at: row.executed_at,
        db_now: row.db_now,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn facts(
        approval: OffsetDateTime,
        enabled_at: Option<OffsetDateTime>,
        now: OffsetDateTime,
    ) -> ExecuteFacts {
        ExecuteFacts {
            approval_id: new_id(),
            approval_created_at: approval,
            hr_account_id: new_id(),
            corporate_client_id: new_id(),
            corporate_member_id: new_id(),
            route: "j1".to_owned(),
            peer_member_id: None,
            peer_account_id: None,
            flag_enabled_at: enabled_at,
            db_now: now,
        }
    }

    // trace: rancangan R3.1: eksekusi menunggu satu masa tunggu penuh sejak flag dinyalakan ulang; nilai flag tidak
    // terbaca = tidak dieksekusi (gagal-tertutup)
    #[test]
    fn due_is_waiting_after_the_later_of_approval_and_flag_enablement() {
        let day = Duration::from_secs(86_400);
        let a = datetime!(2027-03-01 10:00 UTC);
        let later = datetime!(2027-03-05 08:00 UTC);
        assert_eq!(
            execute_due(&facts(a, Some(a - time::Duration::DAY), a), day),
            Some(a + day)
        );
        assert_eq!(
            execute_due(&facts(a, Some(later), a), day),
            Some(later + day)
        );
        assert_eq!(execute_due(&facts(a, None, a), day), None);
    }

    // trace: review DBA 16e605c butir 2, 73186d5 butir lama 2: ck_car_state_execute_waiting = tunda dengan run_at dari
    // nilai DB, bukan galat internal
    #[test]
    fn db_waiting_floor_defers_from_db_values_instead_of_failing() {
        let a = datetime!(2027-03-01 10:00 UTC);
        let now = a + time::Duration::hours(23);
        let day = Duration::from_secs(86_400);
        match execute_transition_stop(
            TransitionError::Store(RepoError::ExecuteWaiting),
            &facts(a, Some(a), now),
            day,
        ) {
            Stop::Defer { run_at, why } => {
                assert_eq!(run_at, a + day + WAIT_MARGIN);
                assert_eq!(why, "db_waiting_floor");
            }
            other => panic!("harus ditunda: {other:?}"),
        }
        let late = a + time::Duration::hours(30);
        match execute_transition_stop(
            TransitionError::Store(RepoError::ExecuteWaiting),
            &facts(a, Some(a), late),
            day,
        ) {
            Stop::Defer { run_at, .. } => assert_eq!(run_at, late + RECHECK),
            other => panic!("harus ditunda: {other:?}"),
        }
        assert!(matches!(
            execute_transition_stop(
                TransitionError::Store(RepoError::Database),
                &facts(a, Some(a), now),
                day
            ),
            Stop::Failed(RecoveryError::Internal("database"))
        ));
    }

    // trace: review keamanan 07774a0 L-3, review kode butir 5, KEPUTUSAN-982: rincian galat transaksi teraudit di log
    // berupa kode statis snake_case dan SQLSTATE, tanpa Debug objek
    #[test]
    fn tx_failure_reports_static_kinds_and_sqlstate_only() {
        let db: AuditedTxError<Stop> = AuditedTxError::Database {
            sqlstate: Some("40001".to_owned()),
        };
        assert_eq!(tx_failure(&db), ("database", "40001"));
        let none: AuditedTxError<Stop> = AuditedTxError::Database { sqlstate: None };
        assert_eq!(tx_failure(&none), ("database", "-"));
        assert_eq!(tx_failure(&AuditedTxError::Work(Stop::Noop)), ("work", "-"));
        for kind in [
            AuditErrorKind::InvalidCode,
            AuditErrorKind::MissingField,
            AuditErrorKind::ForbiddenField,
            AuditErrorKind::FieldNotAllowed,
            AuditErrorKind::ValueNotAllowed,
            AuditErrorKind::InvalidPolicy,
            AuditErrorKind::InvalidCombination,
            AuditErrorKind::InvalidValue,
            AuditErrorKind::Serialization,
            AuditErrorKind::Write,
            AuditErrorKind::TransactionEscaped,
        ] {
            let c = audit_kind_code(kind);
            assert!(audit::Code::new(c).is_ok(), "{c}");
        }
    }

    #[test]
    fn log_event_names_and_limits_are_stable() {
        assert_eq!(DAILY_EXECUTION_LIMIT, 5, "rancangan §4.3 butir 2");
        assert_eq!(LOG_EXECUTED, "corporate_recovery_executed");
        assert_eq!(LOG_DAILY_LIMIT, "corporate_recovery_execute_daily_limit");
        assert_eq!(
            LOG_PRECONDITION_FAILED,
            "corporate_recovery_execute_precondition_failed"
        );
        assert_eq!(LOG_EXPIRED, "corporate_recovery_expired");
        assert_eq!(LOG_EXECUTE_SKIPPED, "corporate_recovery_execute_skipped");
        assert_eq!(FLAG_STATE_UNKNOWN, "flag_state_unknown");
        assert_eq!(OWNER_NOTICE_UNSENT, "owner_notice_unsent");
        for c in [
            EXPIRED_ACTION,
            EXECUTED_ACTION,
            PRECONDITION_FAILED,
            ERROR_FAILED,
        ] {
            assert!(audit::Code::new(c).is_ok(), "{c}");
        }
    }

    fn ready_row() -> worker_repo::ExecutionRow {
        let executed = datetime!(2027-03-02 10:05 UTC);
        let approval = executed - time::Duration::hours(25);
        let id = new_id();
        worker_repo::ExecutionRow {
            request_id: new_id(),
            hr_account_id: new_id(),
            approval_id: id,
            executed_at: executed,
            status: "executed".to_owned(),
            state_approval_id: Some(id),
            corporate_client_id: new_id(),
            request_created_by: Some(new_id()),
            approval_created_at: approval,
            approved_by: new_id(),
            verified_by: new_id(),
            peer_account_id: Some(new_id()),
            member_active: true,
            client_status: Some("active".to_owned()),
            owner_notices_sent: true,
            db_now: executed + time::Duration::hours(1),
        }
    }

    // trace: rancangan A32-T14 §3.2, §9 B3, review keamanan S-12 (NEGATIF, H): tautan eksekusi hanya lulus bila
    // permintaan `executed` dengan persetujuan yang sama, persetujuan >= masa tunggu sebelum eksekusi dan sebelum
    // sekarang (jam server), pelaku berbeda berpasangan, akun/keanggotaan/perusahaan aktif
    #[test]
    fn execution_context_requires_every_db_precondition() {
        assert_eq!(evaluate_execution(&ready_row(), true), Ok(()));
        // Formulir publik (tanpa pencatat) dan J3 (tanpa rekan) tetap lulus.
        let mut r = ready_row();
        r.request_created_by = None;
        r.peer_account_id = None;
        assert_eq!(evaluate_execution(&r, true), Ok(()));

        type Edit = Box<dyn Fn(&mut worker_repo::ExecutionRow)>;
        let cases: Vec<(&str, Edit, bool)> = vec![
            (
                "not_executed",
                Box::new(|r| r.status = "approved".to_owned()),
                true,
            ),
            (
                "not_executed",
                Box::new(|r| r.status = "cancelled".to_owned()),
                true,
            ),
            (
                "approval_mismatch",
                Box::new(|r| r.state_approval_id = Some(new_id())),
                true,
            ),
            (
                "approval_mismatch",
                Box::new(|r| r.state_approval_id = None),
                true,
            ),
            (
                "waiting_not_elapsed",
                Box::new(|r| r.approval_created_at = r.executed_at - time::Duration::hours(23)),
                true,
            ),
            (
                "waiting_not_elapsed",
                Box::new(|r| {
                    r.approval_created_at = r.db_now - time::Duration::hours(23);
                    r.executed_at = r.db_now - time::Duration::hours(30);
                }),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.verified_by = r.approved_by),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.request_created_by = Some(r.approved_by)),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.request_created_by = Some(r.verified_by)),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.approved_by = r.hr_account_id),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.verified_by = r.hr_account_id),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.peer_account_id = Some(r.verified_by)),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.peer_account_id = Some(r.hr_account_id)),
                true,
            ),
            // Review kode B3-B4 butir 2: tiga pasangan yang belum diuji.
            (
                "roles_not_distinct",
                Box::new(|r| r.request_created_by = Some(r.hr_account_id)),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.peer_account_id = Some(r.approved_by)),
                true,
            ),
            (
                "roles_not_distinct",
                Box::new(|r| r.peer_account_id = r.request_created_by),
                true,
            ),
            // B8a, KEPUTUSAN-1025: email pemilik belum tercatat terkirim.
            (
                "owner_notice_unsent",
                Box::new(|r| r.owner_notices_sent = false),
                true,
            ),
            (
                "member_inactive",
                Box::new(|r| r.member_active = false),
                true,
            ),
            (
                "company_inactive",
                Box::new(|r| r.client_status = Some("suspended".to_owned())),
                true,
            ),
            (
                "company_inactive",
                Box::new(|r| r.client_status = None),
                true,
            ),
            ("account_inactive", Box::new(|_| {}), false),
        ];
        for (want, edit, active) in cases {
            let mut r = ready_row();
            edit(&mut r);
            assert_eq!(evaluate_execution(&r, active), Err(want), "{want}");
        }
    }
}
