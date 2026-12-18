//! Handler job email notifikasi dan perulangan pekerja (US-1001 AC1, AC3).
//!
//! Penyerahan bersifat minimal sekali: pekerja yang mati setelah SES menerima tetapi sebelum job ditandai selesai
//! akan mengirim ulang setelah sewa habis (KEPUTUSAN-715). Kegagalan akhir tercatat sebagai job `failed` dengan kode
//! di `last_error`; log `job_failed` hanya untuk hasil handler, sedangkan job yang habis lewat penyapu sewa dicatat
//! sebagai jumlah (`notification_jobs_lease_expired`). Keduanya tanpa alamat.
//!
//! Email "Pembayaran berhasil dan bukti bayar" (US-804 AC1) memuat bukti yang dibaca saat kirim lewat
//! [`PaymentReceiptSource`]: pesanan milik pasien penerima dan sudah dibayar. Bukti yang tidak ada =
//! `receipt_unavailable`, bukti yang tidak konsisten = `receipt_invalid` (keduanya final, tanpa kiriman), gagal baca =
//! dicoba ulang.
//!
//! Email penetapan jadwal pertama pesanan korporat (US-1911 AC1, KEPUTUSAN-1809) memuat waktu dalam zona lokasi (HR
//! juga nama layanan; peserta tanpa nama layanan, preseden US-1908) yang dibaca saat kirim dari `corporate::api`: penerima tidak lagi berhak atau
//! pesanan tidak lagi Terjadwal = `schedule_unavailable`, isi tidak sah = `schedule_invalid` (keduanya final, tanpa
//! kiriman), gagal baca = dicoba ulang.

use super::domain::{
    CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, KEY_ACCOUNT, KEY_CORPORATE_CLIENT,
    KEY_EVENT, KEY_SUBJECT, NotificationEvent,
};
use super::mail::{MailError, MailSender};
use super::receipt::{PaymentReceiptSource, email_receipt};
use super::recipient::{CorporateRecipientDirectory, RecipientDirectory};
use super::schedule::{ScheduleAudience, email_schedule};
use crate::modules::corporate::api as corporate_api;
use email_template::{Branding, Notification, Recipient, render};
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
    receipts: Arc<dyn PaymentReceiptSource>,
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
    /// Pekerja dengan direktori penerima, sumber bukti pembayaran, pengirim, dan merek email dari konfigurasi.
    pub fn new(
        pool: PgPool,
        directory: Arc<dyn RecipientDirectory>,
        receipts: Arc<dyn PaymentReceiptSource>,
        sender: Arc<dyn MailSender>,
        branding: Branding,
        clock: Arc<dyn Clock>,
        config: WorkerConfig,
    ) -> Self {
        Self {
            pool,
            directory,
            receipts,
            sender,
            branding,
            clock,
            config,
        }
    }

    /// Menjalankan satu job. Payload wajib persis kode kejadian dan ID akun, ditambah ID entitas hanya untuk kejadian
    /// yang isinya dibaca saat kirim (pembayaran berhasil).
    pub async fn handle(&self, job: &ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let (Some(code), Some(account_id), 2..=3) = (
            payload.code(KEY_EVENT),
            payload.id(KEY_ACCOUNT),
            payload.len(),
        ) else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        // Kejadian tanpa kanal email (matriks EP-10) tidak pernah dijadwalkan ke antrean ini; bila ada, tidak dikirim.
        let Some((event, template)) = NotificationEvent::parse(code)
            .and_then(|e| NotificationEvent::template(e).map(|t| (e, t)))
        else {
            return fail("unknown_event");
        };
        let subject = match (
            event.carries_subject(),
            payload.id(KEY_SUBJECT),
            payload.len(),
        ) {
            (true, Some(subject), 3) => Some(subject),
            (false, None, 2) => None,
            _ => return fail(ErrorCode::INVALID_PAYLOAD),
        };
        let to = match self.directory.email(account_id).await {
            Ok(Some(to)) => to,
            // Akun terhapus, belum aktif, dinonaktifkan, atau bukan pasien: tidak dikirim, tercatat, tidak diulang.
            Ok(None) => return fail("recipient_unavailable"),
            Err(_) => return retry("recipient_lookup"),
        };
        let template = match subject {
            None => template,
            Some(order_id) if event == NotificationEvent::CorporateServiceScheduled => {
                let notice = corporate_api::schedule_notice_for_participant(
                    &self.pool, account_id, order_id,
                )
                .await;
                match with_schedule(template, notice, ScheduleAudience::Participant) {
                    Ok(t) => t,
                    Err(outcome) => return outcome,
                }
            }
            Some(order_id) => match self.receipts.receipt(account_id, order_id).await {
                Ok(Some(facts)) => match email_receipt(&facts) {
                    Ok(receipt) => template.with_receipt(receipt),
                    Err(_) => return fail("receipt_invalid"),
                },
                // Pesanan bukan milik penerima, tidak ada, atau belum dibayar: email bukti tidak dikirim.
                Ok(None) => return fail("receipt_unavailable"),
                Err(_) => return retry("receipt_lookup"),
            },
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

/// Melampirkan blok jadwal hasil baca saat kirim (KEPUTUSAN-1809). `Err` = hasil job tanpa kiriman.
fn with_schedule(
    template: Notification,
    notice: Result<Option<corporate_api::CorporateScheduleNotice>, corporate_api::CorporateError>,
    audience: ScheduleAudience,
) -> Result<Notification, JobOutcome> {
    match notice {
        Ok(Some(n)) => match email_schedule(&n, audience) {
            Ok(s) => Ok(template.with_schedule(s)),
            Err(_) => Err(fail("schedule_invalid")),
        },
        // Penerima tidak lagi berhak (penautan atau perusahaan lain) atau pesanan tidak lagi Terjadwal.
        Ok(None) => Err(fail("schedule_unavailable")),
        Err(_) => Err(retry("schedule_lookup")),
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

    /// Menjalankan satu job. Payload wajib persis kode kejadian, ID akun, dan ID perusahaan, ditambah ID pesanan hanya
    /// untuk kejadian yang isinya dibaca saat kirim (jadwal pertama). Penerima diperiksa ulang saat kirim; akun yang
    /// tidak lagi memenuhi syarat = `recipient_unavailable` tanpa diulang.
    pub async fn handle(&self, job: &ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail(ErrorCode::INVALID_PAYLOAD);
        };
        let (Some(code), Some(account_id), Some(client_id), 3..=4) = (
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
        let subject = match (
            event.carries_subject(),
            payload.id(KEY_SUBJECT),
            payload.len(),
        ) {
            (true, Some(subject), 4) => Some(subject),
            (false, None, 3) => None,
            _ => return fail(ErrorCode::INVALID_PAYLOAD),
        };
        let to = match self.directory.email(account_id, client_id).await {
            Ok(Some(to)) => to,
            Ok(None) => return fail("recipient_unavailable"),
            Err(_) => return retry("recipient_lookup"),
        };
        let template = match subject {
            None => event.template(),
            Some(order_id) => {
                let notice =
                    corporate_api::schedule_notice_for_company(&self.pool, client_id, order_id)
                        .await;
                match with_schedule(event.template(), notice, ScheduleAudience::Hr) {
                    Ok(t) => t,
                    Err(outcome) => return outcome,
                }
            }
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
