//! Kanal notifikasi tenaga kesehatan (US-1003 AC1 bagian tenaga kesehatan, TD-1003): email dan notifikasi di dalam
//! aplikasi (CR-007) untuk akun realm `nakes`.
//!
//! Satu titik masuk untuk modul bisnis: [`notify_practitioner`], dipanggil di transaksi yang menerapkan kejadiannya
//! (pola [`super::service::notify_patient`]). Penerima = akun tenaga kesehatan (`account_type = 'health_worker'`, realm
//! `nakes`); akun jenis lain ditolak gagal-tertutup ([`PractitionerNotifyError::NotPractitioner`]) sehingga kejadian
//! tenaga kesehatan tidak pernah masuk kotak notifikasi pasien atau admin. Kanal:
//!
//! - **di dalam aplikasi**: baris `app.in_app_notification` (tabel kotak notifikasi yang sama dengan pasien, A15.1)
//!   dengan kode kejadian berawalan `practitioner_`; dibaca lewat `/practitioner/v1/notifications` (berkas `http`).
//! - **email**: job antrean [`JOB_PRACTITIONER_EMAIL`] terpisah (tautan ke aplikasi tenaga kesehatan,
//!   `NOTICE_PRACTITIONER_APP_LINK`; pekerja tidak berjalan tanpa tautan itu, pola KEPUTUSAN-1292). Payload hanya kode
//!   kejadian dan ID akun; alamat dibaca saat kirim dan penerima diperiksa ulang (akun tenaga kesehatan aktif).
//!
//! Kejadian terpasang: keputusan verifikasi tenaga kesehatan oleh Verifikator (US-203 AC1/AC3, dipanggil modul
//! `practitioner`). Kejadian sesi konsultasi baru (US-304 AC2, ADR-038 butir 11, `[USER]` KEPUTUSAN-2026) dipanggil
//! penerima pembayaran pasien (modul `payment`) di transaksi konfirmasi; entitas = `patient_order.id` pesanan
//! konsultasi.
//!
//! Isi tanpa data kesehatan, nama pasien, keluhan, kode alasan, atau nomor STR/SIP (AB-73, API-05, M-10): rincian
//! dibaca di aplikasi setelah login. Tidak mencatat audit (PRD US-1003 "Audit: tidak ada aksi sensitif"); tidak pernah
//! menulis ID akun, alamat, atau ID entitas ke application log.

use super::domain::{KEY_ACCOUNT, KEY_EVENT};
use super::mail::{MailError, MailSender};
use super::recipient::{DirectoryError, PractitionerRecipientDirectory};
use super::repo::{self, NewInApp};
use super::service::MAX_ATTEMPTS;
use crate::modules::identity::api as identity_api;
use email_template::{Branding, Notification, Recipient, catalog, render};
use foundation::{Clock, Uuid, new_id};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, DedupeKey, EnqueueOutcome, ErrorCode, JobError, JobOutcome,
    JobPayload, JobType, MaxAttempts, NewJob, WorkerConfig, WorkerId, run_batch, sweep_expired,
};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;

/// Jenis job: email notifikasi tenaga kesehatan (US-1003, TD-1003). Antrean terpisah dari email pasien, HR, dan admin
/// karena tautannya ke aplikasi tenaga kesehatan.
pub const JOB_PRACTITIONER_EMAIL: &str = "notification_practitioner_email";

/// Kejadian yang memicu notifikasi tenaga kesehatan (daftar tertutup). Setiap kejadian: email dan di dalam aplikasi
/// (US-1003 AC1 "email dan notifikasi di dalam aplikasi").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PractitionerNotificationEvent {
    /// Verifikator menyetujui pengajuan verifikasi (US-203 AC1 "akun menjadi aktif"). Entitas = baris keputusan
    /// `health_worker_verification_decision`.
    VerificationApproved,
    /// Verifikator menolak pengajuan verifikasi (US-203 AC3 "diberi tahu alasannya dan dapat memperbaiki pengajuan").
    /// Entitas = baris keputusan; alasan dibaca di `GET /practitioner/v1/me/verification`, tidak di notifikasi.
    VerificationRejected,
    /// Sesi konsultasi dengan tenaga kesehatan ini terkonfirmasi sebelum jam mulainya (US-304 AC2, US-1003 AC1 "pesanan
    /// konsultasi baru"). Entitas = `patient_order.id` pesanan konsultasi.
    ConsultationBooked,
    /// Sesi konsultasi terkonfirmasi pada atau sesudah jam mulainya: pasien sudah menunggu (`[USER]` KEPUTUSAN-2026,
    /// ADR-038 butir 11, dikirim segera di transaksi konfirmasi). Entitas = `patient_order.id`.
    ConsultationBookedStarted,
}

impl PractitionerNotificationEvent {
    /// Semua kejadian.
    pub const ALL: [Self; 4] = [
        Self::VerificationApproved,
        Self::VerificationRejected,
        Self::ConsultationBooked,
        Self::ConsultationBookedStarted,
    ];

    /// Kode tetap di payload, kunci deduplikasi, dan kolom `event_type`/`template_code` kotak notifikasi.
    pub fn code(self) -> &'static str {
        match self {
            Self::VerificationApproved => "practitioner_verification_approved",
            Self::VerificationRejected => "practitioner_verification_rejected",
            Self::ConsultationBooked => "practitioner_consultation_booked",
            Self::ConsultationBookedStarted => "practitioner_consultation_booked_started",
        }
    }

    /// Kejadian untuk `code`; `None` bila tidak dikenal (termasuk kode kejadian pasien, HR, dan admin).
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.code() == code)
    }

    /// Jenis entitas tujuan saat notifikasi diketuk (`target_type`); ID-nya = entitas kejadian.
    pub(super) fn target_type(self) -> &'static str {
        match self {
            Self::VerificationApproved | Self::VerificationRejected => {
                "health_worker_verification_decision"
            }
            Self::ConsultationBooked | Self::ConsultationBookedStarted => "consultation_booking",
        }
    }

    /// Templat email (teks DRAF).
    pub(super) fn template(self) -> Notification {
        match self {
            Self::VerificationApproved => catalog::practitioner_verification_decision(true),
            Self::VerificationRejected => catalog::practitioner_verification_decision(false),
            Self::ConsultationBooked => catalog::practitioner_consultation_booked(false),
            Self::ConsultationBookedStarted => catalog::practitioner_consultation_booked(true),
        }
    }
}

/// Galat pemberitahuan tenaga kesehatan (tanpa isi). Pemanggil membatalkan transaksinya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PractitionerNotifyError {
    /// Penerima bukan akun tenaga kesehatan (tidak ada, jenis lain, terhapus, atau dianonimkan): galat pemanggil.
    NotPractitioner,
    /// Jenis akun penerima tidak dapat dibaca.
    Recipient,
    /// Job email tidak dapat ditulis.
    Queue,
    /// Notifikasi di dalam aplikasi tidak dapat ditulis.
    Store,
}

fn practitioner_job(
    event: PractitionerNotificationEvent,
    account_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<NewJob, JobError> {
    let payload = JobPayload::new()
        .with_code(KEY_EVENT, event.code())?
        .with_id(KEY_ACCOUNT, account_id)?;
    let key = format!(
        "{JOB_PRACTITIONER_EMAIL}:{}:{}:{}",
        event.code(),
        subject_id.hyphenated(),
        account_id.hyphenated()
    );
    Ok(NewJob::new(
        JobType::new(JOB_PRACTITIONER_EMAIL)?,
        payload,
        clock.now(),
        MaxAttempts::new(MAX_ATTEMPTS)?,
    )
    .dedupe_key(DedupeKey::parse(&key)?))
}

/// Memberi tahu tenaga kesehatan akun `account_id` atas `event` di transaksi pemanggil, lewat email (dijadwalkan) dan
/// notifikasi di dalam aplikasi (tersedia saat transaksi pemanggil commit). Keduanya tersimpan atau batal bersama
/// perubahan bisnisnya; kanal ditulis terpisah sehingga kegagalan kirim email kemudian tidak menghapus notifikasi di
/// dalam aplikasi (pola US-1001 AC3).
///
/// `subject_id` = entitas kejadian ([`PractitionerNotificationEvent`]): kunci deduplikasi email per kejadian, entitas,
/// dan akun (job yang masih antre/berjalan tidak digandakan, KEPUTUSAN-714) dan tujuan ketuk notifikasi. Panggil hanya
/// dari transisi yang benar-benar diterapkan; notifikasi di dalam aplikasi tidak dideduplikasi.
///
/// Akun yang bukan tenaga kesehatan = [`PractitionerNotifyError::NotPractitioner`] tanpa menulis apa pun. Akun tenaga
/// kesehatan yang belum aktif tetap mendapat notifikasi di dalam aplikasi (terbaca setelah aktivasi); emailnya dicek
/// ulang saat kirim dan tidak dikirim bila akun tidak aktif.
pub async fn notify_practitioner(
    tx: &mut PgConnection,
    event: PractitionerNotificationEvent,
    account_id: Uuid,
    subject_id: Uuid,
    clock: &dyn Clock,
) -> Result<(), PractitionerNotifyError> {
    let is_practitioner = identity_api::is_health_worker_account(&mut *tx, account_id)
        .await
        .map_err(|_| PractitionerNotifyError::Recipient)?;
    if !is_practitioner {
        return Err(PractitionerNotifyError::NotPractitioner);
    }
    let job = practitioner_job(event, account_id, subject_id, clock)
        .map_err(|_| PractitionerNotifyError::Queue)?;
    match platform_jobs::enqueue(&mut *tx, &job).await {
        Ok(EnqueueOutcome::Enqueued(_) | EnqueueOutcome::Duplicate) => {}
        Err(_) => return Err(PractitionerNotifyError::Queue),
    }
    repo::insert_in_app(
        &mut *tx,
        &NewInApp {
            id: new_id(),
            created_at: clock.now(),
            recipient_account_id: account_id,
            event_type: event.code(),
            template_code: event.code(),
            target_type: event.target_type(),
            target_id: subject_id,
        },
    )
    .await
    .map_err(|_| PractitionerNotifyError::Store)
}

/// Konfigurasi pekerja email tenaga kesehatan: nilai sama dengan pekerja email pasien (KEPUTUSAN-715), hanya jenis
/// [`JOB_PRACTITIONER_EMAIL`].
pub fn practitioner_worker_config() -> Result<WorkerConfig, JobError> {
    WorkerConfig::new(
        WorkerId::new("notification_practitioner_worker")?,
        vec![JobType::new(JOB_PRACTITIONER_EMAIL)?],
        1,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(30), time::Duration::minutes(30))?,
    )
}

fn fail(code: &str) -> JobOutcome {
    JobOutcome::Fail(ErrorCode::or_invalid(code))
}

fn retry(code: &str) -> JobOutcome {
    JobOutcome::Retry(ErrorCode::or_invalid(code))
}

/// Pekerja email tenaga kesehatan. `branding.app_link` = aplikasi tenaga kesehatan (`NOTICE_PRACTITIONER_APP_LINK`).
pub struct PractitionerNotificationJobs {
    pool: PgPool,
    directory: Arc<dyn PractitionerRecipientDirectory>,
    sender: Arc<dyn MailSender>,
    branding: Branding,
    clock: Arc<dyn Clock>,
    config: WorkerConfig,
}

impl PractitionerNotificationJobs {
    /// Pekerja dengan direktori penerima tenaga kesehatan, pengirim, dan merek email aplikasi tenaga kesehatan.
    pub fn new(
        pool: PgPool,
        directory: Arc<dyn PractitionerRecipientDirectory>,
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

    /// Menjalankan satu job. Payload wajib persis kode kejadian dan ID akun. Penerima diperiksa ulang saat kirim: akun
    /// yang tidak lagi tenaga kesehatan aktif = `recipient_unavailable` tanpa kiriman dan tanpa diulang.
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
        let Some(event) = PractitionerNotificationEvent::parse(code) else {
            return fail("unknown_event");
        };
        let to = match self.directory.email(account_id).await {
            Ok(Some(to)) => to,
            Ok(None) => return fail("recipient_unavailable"),
            Err(DirectoryError) => return retry("recipient_lookup"),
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
                "notification_practitioner_jobs_lease_expired"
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
                Err(_) => tracing::warn!("notification_practitioner_jobs_round_failed"),
            }
            tokio::time::sleep(poll_interval).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::admin::{AdminNotificationEvent, JOB_ADMIN_EMAIL};
    use super::super::domain::{
        CorporateNotificationEvent, JOB_CORPORATE_EMAIL, JOB_EMAIL, NotificationEvent,
    };
    use super::*;

    // trace: TD-1003 (kode tenaga kesehatan tidak pernah tertukar dengan antrean/kotak lain)
    #[test]
    fn practitioner_codes_roundtrip_and_never_overlap_other_audiences() {
        for e in PractitionerNotificationEvent::ALL {
            assert_eq!(PractitionerNotificationEvent::parse(e.code()), Some(e));
            assert!(e.code().starts_with("practitioner_") && e.code().len() <= 64);
            assert_eq!(NotificationEvent::parse(e.code()), None);
            assert_eq!(CorporateNotificationEvent::parse(e.code()), None);
            assert_eq!(AdminNotificationEvent::parse(e.code()), None);
        }
        for e in NotificationEvent::ALL {
            assert_eq!(PractitionerNotificationEvent::parse(e.code()), None);
        }
        for e in CorporateNotificationEvent::ALL {
            assert_eq!(PractitionerNotificationEvent::parse(e.code()), None);
        }
        for e in AdminNotificationEvent::ALL {
            assert_eq!(PractitionerNotificationEvent::parse(e.code()), None);
        }
        for bad in [
            "",
            "practitioner",
            "PRACTITIONER_VERIFICATION_REJECTED",
            "practitioner_verification_rejected ",
        ] {
            assert_eq!(PractitionerNotificationEvent::parse(bad), None);
        }
        for q in [JOB_EMAIL, JOB_CORPORATE_EMAIL, JOB_ADMIN_EMAIL] {
            assert_ne!(JOB_PRACTITIONER_EMAIL, q);
        }
    }

    // trace: US-203 AC1/AC3 (keputusan verifikasi), US-304 AC2 + KEPUTUSAN-2026 (sesi baru; varian pasien menunggu)
    #[test]
    fn each_event_has_its_own_template_and_target() {
        let e = PractitionerNotificationEvent::VerificationRejected;
        assert_eq!(
            e.template(),
            catalog::practitioner_verification_decision(false)
        );
        assert_eq!(e.target_type(), "health_worker_verification_decision");
        assert_eq!(
            PractitionerNotificationEvent::VerificationApproved.template(),
            catalog::practitioner_verification_decision(true)
        );
        assert_eq!(
            PractitionerNotificationEvent::ConsultationBooked.template(),
            catalog::practitioner_consultation_booked(false)
        );
        assert_eq!(
            PractitionerNotificationEvent::ConsultationBookedStarted.template(),
            catalog::practitioner_consultation_booked(true)
        );
        for e in [
            PractitionerNotificationEvent::ConsultationBooked,
            PractitionerNotificationEvent::ConsultationBookedStarted,
        ] {
            assert_eq!(e.target_type(), "consultation_booking");
        }
        for e in PractitionerNotificationEvent::ALL {
            let t = e.target_type();
            assert!(!t.is_empty() && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'));
            assert_eq!(
                e.template().button_label(),
                catalog::PRACTITIONER_BUTTON_LABEL
            );
        }
    }
}
