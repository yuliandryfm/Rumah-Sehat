//! Handler job email notifikasi dan perulangan pekerja (US-1001 AC1, AC3).
//!
//! Penyerahan bersifat minimal sekali: pekerja yang mati setelah SES menerima tetapi sebelum job ditandai selesai
//! akan mengirim ulang setelah sewa habis (KEPUTUSAN-715). Kegagalan akhir tercatat sebagai job `failed` dengan kode
//! di `last_error`; log `job_failed` hanya untuk hasil handler, sedangkan job yang habis lewat penyapu sewa dicatat
//! sebagai jumlah (`notification_jobs_lease_expired`). Keduanya tanpa alamat.

use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, KEY_ACCOUNT, KEY_CORPORATE_CLIENT,
    KEY_EVENT, NotificationEvent,
};
use super::mail::{MailError, MailSender};
use super::recipient::{CorporateRecipientDirectory, RecipientDirectory};
use email_template::{Branding, Recipient, render};
use foundation::Clock;
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobType, WorkerConfig,
    WorkerId, run_batch, sweep_expired,
};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

/// Konfigurasi pekerja (KEPUTUSAN-715). Satu job per pengambilan: satu pengiriman (`SES_TIMEOUT_MS` maksimum 9000) jauh di bawah
/// sewa 60 detik, sehingga sewa tidak habis selagi job lain di batch yang sama masih dikirim.
pub fn worker_config() -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("notification_worker")?,
        vec![JobType::new(JOB_EMAIL)?],
        1,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(30), time::Duration::minutes(30))?,
    )
}

/// Pekerja email notifikasi.
pub struct NotificationJobs {
    pool: PgPool,
    directory: Arc<dyn RecipientDirectory>,
    sender: Arc<dyn MailSender>,
    branding: Branding,
    clock: Arc<dyn Clock>,
    config: WorkerConfig,
}

fn fail(code: &str) -> JobOutcome {
    JobOutcome::Fail(ErrorCode::or_invalid(code))
}

fn retry(code: &str) -> JobOutcome {
    JobOutcome::Retry(ErrorCode::or_invalid(code))
}

impl NotificationJobs {
    /// Pekerja dengan direktori penerima, pengirim, dan merek email dari konfigurasi.
    pub fn new(
        pool: PgPool,
        directory: Arc<dyn RecipientDirectory>,
        sender: Arc<dyn MailSender>,
        branding: Branding,
        clock: Arc<dyn Clock>,
        config: WorkerConfig,
    ) -> Self {
        Self {
            pool,
            directory,
            sender,
            branding,
            clock,
            config,
        }
    }

    /// Menjalankan satu job. Payload wajib persis kode kejadian dan ID akun.
    pub async fn handle(&self, job: &ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let (Some(code), Some(account_id), 2) = (
            payload.code(KEY_EVENT),
            payload.id(KEY_ACCOUNT),
            payload.len(),
        ) else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        // Kejadian tanpa kanal email (matriks EP-10) tidak pernah dijadwalkan ke antrean ini; bila ada, tidak dikirim.
        let Some(template) = NotificationEvent::parse(code).and_then(NotificationEvent::template)
        else {
            return fail("unknown_event");
        };
        let to = match self.directory.email(account_id).await {
            Ok(Some(to)) => to,
            // Akun terhapus, belum aktif, dinonaktifkan, atau bukan pasien: tidak dikirim, tercatat, tidak diulang.
            Ok(None) => return fail("recipient_unavailable"),
            Err(_) => return retry("recipient_lookup"),
        };
        let mail = render(&template, &Recipient::anonymous(), &self.branding);
        match self.sender.send(&to, &mail).await {
            Ok(()) => JobOutcome::Succeeded,
            Err(MailError::Temporary) => retry("mail_temporary"),
            Err(MailError::Permanent) => fail("mail_rejected"),
        }
    }

    /// Satu putaran: sapu sewa habis, lalu ambil dan jalankan job jatuh tempo.
    pub async fn round(&self) -> Result<BatchReport, JobError> {
        let clock = self.clock.as_ref();
        let swept = sweep_expired(&self.pool, self.config.job_types(), clock).await?;
        if swept.failed > 0 {
            tracing::error!(jobs = swept.failed, "notification_jobs_lease_expired");
        }
        run_batch(&self.pool, &self.config, clock, |job| async move {
            self.handle(&job).await
        })
        .await
    }

    /// Perulangan sampai proses berhenti; galat putaran hanya dicatat.
    pub async fn run(&self, poll_interval: Duration) {
        loop {
            match self.round().await {
                Ok(r) if r.claimed > 0 => continue,
                Ok(_) => {}
                Err(_) => tracing::warn!("notification_jobs_round_failed"),
            }
            tokio::time::sleep(poll_interval).await;
        }
    }
}

/// Konfigurasi pekerja email HR korporat: nilai sama dengan [`worker_config`] (KEPUTUSAN-715), hanya jenis
/// [`JOB_CORPORATE_EMAIL`].
pub fn corporate_worker_config() -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("notification_corporate_worker")?,
        vec![JobType::new(JOB_CORPORATE_EMAIL)?],
        1,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(30), time::Duration::minutes(30))?,
    )
}

/// Pekerja email HR korporat (CR-047 Paket 4). `branding.app_link` = member area web korporat
/// (`NOTICE_CORPORATE_APP_LINK`), bukan tautan aplikasi pasien.
pub struct CorporateNotificationJobs {
    pool: PgPool,
    directory: Arc<dyn CorporateRecipientDirectory>,
    sender: Arc<dyn MailSender>,
    branding: Branding,
    clock: Arc<dyn Clock>,
    config: WorkerConfig,
}

impl CorporateNotificationJobs {
    /// Pekerja dengan direktori penerima HR, pengirim, dan merek email korporat dari konfigurasi.
    pub fn new(
        pool: PgPool,
        directory: Arc<dyn CorporateRecipientDirectory>,
        sender: Arc<dyn MailSender>,
        branding: Branding,
        clock: Arc<dyn Clock>,
        config: WorkerConfig,
    ) -> Self {
        Self {
            pool,
            directory,
            sender,
            branding,
            clock,
            config,
        }
    }

    /// Menjalankan satu job. Payload wajib persis kode kejadian, ID akun, dan ID perusahaan. Penerima diperiksa ulang
    /// saat kirim; akun yang tidak lagi memenuhi syarat = `recipient_unavailable` tanpa diulang.
    pub async fn handle(&self, job: &ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let (Some(code), Some(account_id), Some(client_id), 3) = (
            payload.code(KEY_EVENT),
            payload.id(KEY_ACCOUNT),
            payload.id(KEY_CORPORATE_CLIENT),
            payload.len(),
        ) else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let Some(event) = CorporateNotificationEvent::parse(code) else {
            return fail("unknown_event");
        };
        let to = match self.directory.email(account_id, client_id).await {
            Ok(Some(to)) => to,
            Ok(None) => return fail("recipient_unavailable"),
            Err(_) => return retry("recipient_lookup"),
        };
        let mail = render(&event.template(), &Recipient::anonymous(), &self.branding);
        match self.sender.send(&to, &mail).await {
            Ok(()) => JobOutcome::Succeeded,
            Err(MailError::Temporary) => retry("mail_temporary"),
            Err(MailError::Permanent) => fail("mail_rejected"),
        }
    }

    /// Satu putaran: sapu sewa habis, lalu ambil dan jalankan job jatuh tempo.
    pub async fn round(&self) -> Result<BatchReport, JobError> {
        let clock = self.clock.as_ref();
        let swept = sweep_expired(&self.pool, self.config.job_types(), clock).await?;
        if swept.failed > 0 {
            tracing::error!(
                jobs = swept.failed,
                "notification_corporate_jobs_lease_expired"
            );
        }
        run_batch(&self.pool, &self.config, clock, |job| async move {
            self.handle(&job).await
        })
        .await
    }

    /// Perulangan sampai proses berhenti; galat putaran hanya dicatat.
    pub async fn run(&self, poll_interval: Duration) {
        loop {
            match self.round().await {
                Ok(r) if r.claimed > 0 => continue,
                Ok(_) => {}
                Err(_) => tracing::warn!("notification_corporate_jobs_round_failed"),
            }
            tokio::time::sleep(poll_interval).await;
        }
    }
}
