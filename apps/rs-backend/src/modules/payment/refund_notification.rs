//! Notifikasi pasien atas hasil refund (TD-1603, TD-1905). Modul kritis T1 (pembayaran).
//!
//! Saat refund menjadi "Berhasil" atau "Gagal" (ditampilkan "sedang ditangani", AB-32), pasien diberi tahu lewat
//! email dan kotak notifikasi (matriks EP-10, tanpa nominal atau data kesehatan). Notifikasi **tidak boleh
//! menggagalkan transisi refund** (TD-1905): bila jawaban final penyedia tidak tercatat karena notifikasi gagal,
//! refund yang sudah final di penyedia tampak "Diproses" sampai PB-19.
//!
//! Urutan di transaksi transisi ([`notify_or_defer_in_tx`]):
//! 1. notifikasi ditulis di savepoint (tersedia saat transisi commit, NFR-PERF-05);
//! 2. gagal → savepoint dibatalkan (email dan kotak notifikasi sama-sama batal, tanpa setengah terkirim), lalu job
//!    [`JOB_TYPE`] diantrekan di savepoint kedua (outbox: tersimpan bersama transisinya). Pekerja refund menjalankan
//!    job itu tiap putaran ([`retry_refund_notifications`]) dengan backoff; job yang habis percobaannya tinggal
//!    `failed` di antrean job (jejak untuk dikirim ulang);
//! 3. antrean juga gagal → transisi tetap commit; galat dicatat di log dan hasil `undelivered` tercatat di event
//!    audit transisinya (jejak tetap ada, tidak hilang diam-diam).
//!
//! Hasil penyampaian ([`Delivery`]) dicatat sebagai field `notification` di event audit transisi.

use super::refund_domain::RefundStatus;
use super::refund_repo::{self as repo, RefundStatusStore, StatusActor};
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::ordering::api as ordering;
use foundation::{Clock, CorrelationId, FixedClock, Uuid};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, DedupeKey, ErrorCode, JobError, JobOutcome, JobPayload,
    JobType, LeaseOutcome, MaxAttempts, NewJob, WorkerConfig, WorkerId, run_batch,
};
use sqlx::{Connection, PgConnection, PgPool};
use time::OffsetDateTime;

/// Jenis job notifikasi refund yang tertunda.
pub const JOB_TYPE: &str = "refund_outcome_notification";
/// Kunci payload ID refund.
const KEY_REFUND: &str = "refund_id";
/// Kunci payload versi status yang diberitahukan (kode `v<versi>`).
const KEY_VERSION: &str = "status_version";
/// Percobaan maksimal (sama dengan email notifikasi pasien, KEPUTUSAN-715). Angka teknis.
pub const MAX_ATTEMPTS: i16 = 6;
/// Kode galat job saat notifikasi masih gagal ditulis.
const RETRY_CODE: &str = "refund_notification_failed";

/// Hasil penyampaian notifikasi refund, dicatat di event audit transisi (`notification`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    /// Notifikasi ditulis di transaksi transisi.
    Sent,
    /// Pemilik pesanan tanpa akun (dihapus/dianonimkan): tanpa penerima.
    NoRecipient,
    /// Notifikasi gagal ditulis; job [`JOB_TYPE`] diantrekan untuk dikirim ulang.
    Deferred,
    /// Notifikasi dan antreannya gagal ditulis; hanya log dan event audit ini yang menjadi jejaknya.
    Undelivered,
}

impl Delivery {
    /// Kode di event audit.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Sent => "sent",
            Self::NoRecipient => "no_recipient",
            Self::Deferred => "deferred",
            Self::Undelivered => "undelivered",
        }
    }
}

/// Savepoint tidak dapat dibuka, di-commit, atau dibatalkan: transaksi pemanggil sudah rusak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct SavepointError;

/// Kejadian notifikasi untuk status `to`; `None` = status tanpa notifikasi.
fn event_of(to: RefundStatus) -> Option<NotificationEvent> {
    match to {
        RefundStatus::Succeeded => Some(NotificationEvent::RefundSucceeded),
        RefundStatus::Failed => Some(NotificationEvent::RefundFailed),
        RefundStatus::Processing | RefundStatus::NeedsReview => None,
    }
}

/// Menulis notifikasi `event` untuk pemilik pesanan `order_id` di `conn`. `Ok(false)` = tanpa penerima.
async fn notify_owner(
    conn: &mut PgConnection,
    order_id: Uuid,
    event: NotificationEvent,
    now: OffsetDateTime,
) -> Result<bool, &'static str> {
    let Some(account_id) = ordering::order_owner_account_in_tx(&mut *conn, order_id)
        .await
        .map_err(|_| "owner_lookup")?
    else {
        return Ok(false);
    };
    notify_patient(conn, event, account_id, order_id, &FixedClock::new(now))
        .await
        .map_err(|_| "notify_patient")?;
    Ok(true)
}

/// Job pengiriman ulang notifikasi status `to` versi `version` refund `refund_id`. Satu job per transisi (kunci
/// deduplikasi per refund dan versi).
fn retry_job(refund_id: Uuid, version: i32, now: OffsetDateTime) -> Result<NewJob, JobError> {
    Ok(NewJob::new(
        JobType::new(JOB_TYPE)?,
        JobPayload::new()
            .with_id(KEY_REFUND, refund_id)?
            .with_code(KEY_VERSION, &format!("v{version}"))?,
        now,
        MaxAttempts::new(MAX_ATTEMPTS)?,
    )
    .dedupe_key(DedupeKey::parse(&format!(
        "{JOB_TYPE}:{}:{version}",
        refund_id.hyphenated()
    ))?))
}

/// Memberi tahu pasien pemilik pesanan `order_id` bahwa refund `refund_id` menjadi `to` (versi status `version`), di
/// transaksi transisi `conn`, tanpa pernah menggagalkan transisinya (lihat dokumentasi modul). `None` = status tanpa
/// notifikasi. Galat hanya bila savepoint sendiri gagal (transaksi pemanggil sudah tidak dapat dipakai).
pub(super) async fn notify_or_defer_in_tx(
    conn: &mut PgConnection,
    refund_id: Uuid,
    order_id: Uuid,
    to: RefundStatus,
    version: i32,
    now: OffsetDateTime,
) -> Result<Option<Delivery>, SavepointError> {
    let Some(event) = event_of(to) else {
        return Ok(None);
    };
    let mut sp = conn.begin().await.map_err(|_| SavepointError)?;
    let stage = match notify_owner(&mut sp, order_id, event, now).await {
        Ok(sent) => {
            sp.commit().await.map_err(|_| SavepointError)?;
            return Ok(Some(if sent {
                Delivery::Sent
            } else {
                Delivery::NoRecipient
            }));
        }
        Err(stage) => {
            sp.rollback().await.map_err(|_| SavepointError)?;
            stage
        }
    };
    tracing::warn!(refund_id = %refund_id, stage, "refund_notification_deferred");
    let mut sp = conn.begin().await.map_err(|_| SavepointError)?;
    let queued = match retry_job(refund_id, version, now) {
        Ok(job) => platform_jobs::enqueue(&mut *sp, &job).await.is_ok(),
        Err(_) => false,
    };
    if queued {
        sp.commit().await.map_err(|_| SavepointError)?;
        Ok(Some(Delivery::Deferred))
    } else {
        sp.rollback().await.map_err(|_| SavepointError)?;
        tracing::error!(refund_id = %refund_id, version, "refund_notification_undelivered");
        Ok(Some(Delivery::Undelivered))
    }
}

/// Konfigurasi pekerja job [`JOB_TYPE`]: backoff 1 menit sampai 1 jam (angka teknis).
fn worker_config(batch: u16) -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("refund_notification_worker")?,
        vec![JobType::new(JOB_TYPE)?],
        batch.clamp(1, platform_jobs::MAX_BATCH_SIZE),
        time::Duration::minutes(2),
        Backoff::new(time::Duration::minutes(1), time::Duration::hours(1))?,
    )
}

fn version_of(code: &str) -> Option<i32> {
    code.strip_prefix('v')?.parse().ok().filter(|v| *v >= 1)
}

/// Menjalankan satu job notifikasi refund: bila refund masih di status dan versi yang diberitahukan, notifikasi
/// ditulis dan job diselesaikan di satu transaksi (tanpa kirim ganda); status yang sudah berubah = selesai tanpa
/// notifikasi (hasil lama tidak relevan lagi bagi pasien).
async fn process(pool: &PgPool, clock: &dyn Clock, job: ClaimedJob) -> JobOutcome {
    let retry = || JobOutcome::Retry(ErrorCode::or_invalid(RETRY_CODE));
    let invalid = || JobOutcome::Fail(ErrorCode::or_invalid(ErrorCode::INVALID_PAYLOAD));
    let Ok(payload) = job.payload() else {
        return invalid();
    };
    let (Some(refund_id), Some(version)) = (
        payload.id(KEY_REFUND),
        payload.code(KEY_VERSION).and_then(version_of),
    ) else {
        return invalid();
    };
    let Ok(mut tx) = pool.begin().await else {
        return retry();
    };
    let current = {
        let mut store = RefundStatusStore {
            conn: &mut tx,
            refund_id,
            actor: StatusActor::System,
            reason_code: None,
            correlation_id: CorrelationId::new(),
        };
        status_flow::StatusStore::current(&mut store).await
    };
    let event = match current {
        Ok(Some(c)) if c.version == version => event_of(c.status),
        Ok(_) => None,
        Err(_) => return retry(),
    };
    if let Some(event) = event {
        let order_id = match repo::refund_facts(&mut tx, refund_id).await {
            Ok(Some(f)) => f.patient_order_id,
            Ok(None) => return invalid(),
            Err(_) => return retry(),
        };
        if let Err(stage) = notify_owner(&mut tx, order_id, event, clock.now()).await {
            tracing::warn!(refund_id = %refund_id, stage, attempt = job.attempt(), "refund_notification_retry_failed");
            return retry();
        }
    } else {
        tracing::info!(refund_id = %refund_id, version, "refund_notification_superseded");
    }
    match platform_jobs::complete(&mut *tx, job.lease(), clock).await {
        Ok(LeaseOutcome::Applied) => match tx.commit().await {
            Ok(()) => JobOutcome::Completed(LeaseOutcome::Applied),
            Err(_) => retry(),
        },
        // Sewa hilang: pekerja lain memegang job ini; transaksi dibatalkan supaya tidak ada notifikasi ganda.
        Ok(LeaseOutcome::LeaseLost) => JobOutcome::Completed(LeaseOutcome::LeaseLost),
        Err(_) => retry(),
    }
}

/// Satu putaran pengiriman ulang notifikasi refund yang tertunda (paling banyak `batch` job) pada jam `clock`.
/// Dipanggil pekerja refund tiap putaran, dengan atau tanpa penyedia refund terpasang.
pub async fn retry_refund_notifications(
    pool: &PgPool,
    clock: &dyn Clock,
    batch: u16,
) -> Result<BatchReport, JobError> {
    let cfg = worker_config(batch)?;
    let report = run_batch(pool, &cfg, clock, move |job| process(pool, clock, job)).await?;
    log_failed_jobs(&report);
    Ok(report)
}

/// Peringatan job notifikasi refund yang menjadi `failed` di satu putaran (TD-2020; kontrak `docs/05-stack.md` §4.5):
/// percobaan habis atau payload tidak sah, sehingga pasien tidak menerima kabar hasil refund sampai dikirim ulang
/// manual. Satu log error per putaran dengan jumlahnya saja (tanpa ID refund atau data pasien); rincian per job ada di
/// log `job_failed` `platform_jobs` dan baris `app.job` berstatus `failed`.
fn log_failed_jobs(report: &BatchReport) {
    if report.failed > 0 {
        tracing::error!(
            failed = report.failed,
            job_type = JOB_TYPE,
            "refund_notification_job_failed"
        );
    }
}

/// Notifikasi pasien "refund dibuat" (TD-1801; pola KEPUTUSAN-2884: tujuan pesanan, tanpa nominal atau data
/// kesehatan, teks templat DRAF), ditulis di transaksi pembatalan (KEPUTUSAN-3002: belum ada efek di penyedia, jadi
/// gagal menulisnya membatalkan pembatalan). Pemilik tanpa akun (dihapus/dianonimkan) = tanpa penerima.
pub(super) async fn notify_created(
    conn: &mut PgConnection,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), ()> {
    let Some(account_id) = ordering::order_owner_account_in_tx(&mut *conn, order_id)
        .await
        .map_err(|_| ())?
    else {
        return Ok(());
    };
    notify_patient(
        conn,
        NotificationEvent::RefundCreated,
        account_id,
        order_id,
        &FixedClock::new(now),
    )
    .await
    .map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-1905 (hanya Berhasil dan Gagal diberitahukan; kode audit penyampaian stabil)
    #[test]
    fn only_final_outcomes_notify_and_delivery_codes_are_stable() {
        assert_eq!(
            event_of(RefundStatus::Succeeded),
            Some(NotificationEvent::RefundSucceeded)
        );
        assert_eq!(
            event_of(RefundStatus::Failed),
            Some(NotificationEvent::RefundFailed)
        );
        assert_eq!(event_of(RefundStatus::Processing), None);
        assert_eq!(event_of(RefundStatus::NeedsReview), None);
        let codes: Vec<&str> = [
            Delivery::Sent,
            Delivery::NoRecipient,
            Delivery::Deferred,
            Delivery::Undelivered,
        ]
        .iter()
        .map(|d| d.as_str())
        .collect();
        assert_eq!(codes, ["sent", "no_recipient", "deferred", "undelivered"]);
    }

    fn capture(report: &BatchReport) -> String {
        use observability::LogLevel;
        use observability::log::{Component, JsonLogLayer, LogSink, MemorySink};
        use std::sync::Arc;
        let app = MemorySink::default();
        let sec = MemorySink::default();
        let layer = JsonLogLayer::new(
            Component::Worker,
            LogLevel::Info,
            Arc::new(FixedClock::new(OffsetDateTime::UNIX_EPOCH)),
        )
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
        observability::log::with_default_for_test(layer, || log_failed_jobs(report));
        assert!(sec.text().trim().is_empty(), "{}", sec.text());
        app.text()
    }

    // trace: TD-2020 (satu log error per putaran bila ada job notifikasi refund yang menjadi `failed`; jumlah dan jenis
    // job saja, tanpa ID refund)
    #[test]
    fn failed_refund_notification_jobs_raise_one_error_line() {
        let text = capture(&BatchReport {
            claimed: 3,
            failed: 2,
            requeued: 1,
            ..BatchReport::default()
        });
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(
            text.contains("\"refund_notification_job_failed\""),
            "{text}"
        );
        assert!(text.contains("\"level\":\"error\""), "{text}");
        assert!(text.contains("\"failed\":2"), "{text}");
        assert!(
            text.contains("\"job_type\":\"refund_outcome_notification\""),
            "{text}"
        );
        assert!(!text.contains("refund_id"), "{text}");
    }

    // trace: TD-2020 (negatif: putaran tanpa job `failed` = tanpa peringatan, termasuk yang hanya dijadwalkan ulang)
    #[test]
    fn rounds_without_failed_jobs_stay_silent() {
        for report in [
            BatchReport::default(),
            BatchReport {
                claimed: 4,
                succeeded: 1,
                requeued: 2,
                lease_lost: 1,
                ..BatchReport::default()
            },
        ] {
            let text = capture(&report);
            assert!(text.trim().is_empty(), "{report:?}: {text}");
        }
    }

    // trace: TD-1905 (payload job hanya ID dan kode `v<versi>`; versi tidak sah ditolak)
    #[test]
    fn retry_job_is_valid_and_bad_versions_are_rejected() {
        assert!(retry_job(foundation::new_id(), 4, OffsetDateTime::UNIX_EPOCH).is_ok());
        assert!(worker_config(500).is_ok());
        assert_eq!(version_of("v4"), Some(4));
        for bad in ["4", "v0", "v-1", "vx", "v"] {
            assert_eq!(version_of(bad), None, "{bad}");
        }
    }
}
