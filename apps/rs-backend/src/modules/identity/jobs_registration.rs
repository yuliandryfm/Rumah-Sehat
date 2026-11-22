//! Job pendaftaran pasien (F1-T50, F1-T51) untuk `rs-backend worker`, lewat antrean `platform-jobs` (ADR-007):
//!
//! - [`JOB_SEND_VERIFICATION`]: meminta Keycloak mengirim email verifikasi (tautan 24 jam) ke user baru, dicoba
//!   ulang dengan jeda membesar bila Keycloak atau relay/SES gagal (US-101 AC1, AC1c).
//! - [`JOB_DELETE_ORPHAN`]: kompensasi yang tertunda; menghapus user Keycloak berdasarkan ID **hanya bila** tidak
//!   ada akun aplikasi yang memetakan ID itu (transaksi pendaftaran memang batal), diulang sampai berhasil, setiap
//!   kegagalan ke security log (US-101 AC1b).
//! - [`JOB_RECONCILE_REGISTRATION`]: dijadwalkan sebelum Keycloak dipanggil, jatuh tempo
//!   [`super::registration::RECONCILE_DELAY`] kemudian. Mencari user Keycloak lewat atribut ID permintaan
//!   pendaftaran; user tanpa akun aplikasi dihapus berdasarkan ID-nya (jawaban `create_user` hilang atau proses
//!   berhenti sebelum transaksi), user yang dipetakan akun dibiarkan, tidak ditemukan = selesai. Galat Keycloak
//!   atau database diulang sampai berhasil (US-101 AC1b).
//! - [`JOB_EXISTS_NOTICE`]: email "Anda sudah punya akun" ke alamat akun yang sudah terdaftar (US-101 AC3), dikirim
//!   langsung lewat adaptor SES (ADR-026 butir 7: email aplikasi tidak lewat relay Keycloak).
//!
//! Payload hanya berisi ID (DD A19.4); email dibaca dari `account` saat dikirim. Semua handler idempoten:
//! hapus user yang sudah tidak ada = berhasil; email verifikasi ganda tidak mengubah status akun.

use super::registrar::{RegistrarClient, SendOutcome};
use super::repo;
use foundation::{Clock, Uuid};
use observability::security::{self, IdpCompensation};
use platform_jobs::{
    Backoff, ClaimedJob, ErrorCode, JobError, JobOutcome, JobPayload, JobType, MaxAttempts, NewJob,
    WorkerConfig, WorkerId, run_batch,
};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Jenis job: kirim email verifikasi.
pub const JOB_SEND_VERIFICATION: &str = "identity_send_verification_email";
/// Jenis job: hapus user Keycloak tanpa akun aplikasi (kompensasi tertunda).
pub const JOB_DELETE_ORPHAN: &str = "identity_delete_orphan_idp_user";
/// Jenis job: rekonsiliasi user Keycloak per permintaan pendaftaran.
pub const JOB_RECONCILE_REGISTRATION: &str = "identity_reconcile_registration_idp_user";
/// Jenis job: email "Anda sudah punya akun".
pub const JOB_EXISTS_NOTICE: &str = "identity_account_exists_notice";

/// Percobaan maksimal kirim email verifikasi (pasien tetap dapat meminta kirim ulang, AC2b).
const VERIFICATION_ATTEMPTS: i16 = 12;
/// Percobaan maksimal kompensasi ("diulang sampai berhasil": batas atas kolom `max_attempts`).
const COMPENSATION_ATTEMPTS: i16 = i16::MAX;
/// Percobaan maksimal email "sudah punya akun".
const NOTICE_ATTEMPTS: i16 = 6;

fn id_payload(pairs: &[(&str, Uuid)]) -> Result<JobPayload, JobError> {
    pairs
        .iter()
        .try_fold(JobPayload::new(), |p, (k, v)| p.with_id(k, *v))
}

/// Job kirim email verifikasi untuk user Keycloak `kc_id` milik akun `account_id`, jatuh tempo `now`.
pub(super) fn verification_job(
    kc_id: Uuid,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<NewJob, JobError> {
    Ok(NewJob::new(
        JobType::new(JOB_SEND_VERIFICATION)?,
        id_payload(&[("idp_user_id", kc_id), ("account_id", account_id)])?,
        now,
        MaxAttempts::new(VERIFICATION_ATTEMPTS)?,
    ))
}

/// Menjadwalkan email verifikasi di luar transaksi (kirim ulang, F1-T51).
pub(super) async fn enqueue_verification(
    pool: &PgPool,
    kc_id: Uuid,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), JobError> {
    platform_jobs::enqueue(pool, &verification_job(kc_id, account_id, now)?).await?;
    Ok(())
}

/// Menjadwalkan email "Anda sudah punya akun" untuk akun `account_id`.
pub(super) async fn enqueue_exists_notice(
    pool: &PgPool,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), JobError> {
    let job = NewJob::new(
        JobType::new(JOB_EXISTS_NOTICE)?,
        id_payload(&[("account_id", account_id)])?,
        now,
        MaxAttempts::new(NOTICE_ATTEMPTS)?,
    );
    platform_jobs::enqueue(pool, &job).await?;
    Ok(())
}

fn reconcile_job(registration_id: Uuid, run_at: OffsetDateTime) -> Result<NewJob, JobError> {
    Ok(NewJob::new(
        JobType::new(JOB_RECONCILE_REGISTRATION)?,
        id_payload(&[("registration_id", registration_id)])?,
        run_at,
        MaxAttempts::new(COMPENSATION_ATTEMPTS)?,
    )
    .dedupe_key(platform_jobs::DedupeKey::for_entity(
        JOB_RECONCILE_REGISTRATION,
        registration_id,
    )?))
}

/// Menjadwalkan rekonsiliasi permintaan pendaftaran `registration_id` pada `run_at`.
pub(super) async fn enqueue_reconcile(
    pool: &PgPool,
    registration_id: Uuid,
    run_at: OffsetDateTime,
) -> Result<(), JobError> {
    platform_jobs::enqueue(pool, &reconcile_job(registration_id, run_at)?).await?;
    Ok(())
}

fn orphan_job(kc_id: Uuid, now: OffsetDateTime) -> Result<NewJob, JobError> {
    Ok(NewJob::new(
        JobType::new(JOB_DELETE_ORPHAN)?,
        id_payload(&[("idp_user_id", kc_id)])?,
        now,
        MaxAttempts::new(COMPENSATION_ATTEMPTS)?,
    )
    .dedupe_key(platform_jobs::DedupeKey::for_entity(
        JOB_DELETE_ORPHAN,
        kc_id,
    )?))
}

/// Menyerahkan kompensasi user `kc_id` ke job. Bila antrean (PostgreSQL) juga tidak dapat ditulis, kompensasi
/// dicoba ulang di latar belakang proses ini (jeda membesar sampai 5 menit) sampai job tersimpan atau user
/// terhapus; setiap kegagalan ke security log.
pub(super) async fn enqueue_delete_orphan(
    pool: &PgPool,
    client: Arc<RegistrarClient>,
    clock: Arc<dyn Clock>,
    kc_id: Uuid,
) {
    let try_enqueue = move |pool: PgPool, now: OffsetDateTime| async move {
        match orphan_job(kc_id, now) {
            Ok(job) => platform_jobs::enqueue(&pool, &job).await.is_ok(),
            Err(_) => false,
        }
    };
    if try_enqueue(pool.clone(), clock.now()).await {
        return;
    }
    security::idp_user_compensation(IdpCompensation::Retrying);
    let pool = pool.clone();
    tokio::spawn(async move {
        let mut delay = Duration::from_secs(1);
        loop {
            tokio::time::sleep(delay).await;
            if delete_if_orphan(&pool, &client, clock.as_ref(), kc_id)
                .await
                .is_settled()
                || try_enqueue(pool.clone(), clock.now()).await
            {
                break;
            }
            security::idp_user_compensation(IdpCompensation::Retrying);
            delay = (delay * 2).min(Duration::from_secs(300));
        }
    });
}

/// Hasil [`delete_if_orphan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OrphanCheck {
    /// User dipetakan akun aplikasi aktif: tidak dihapus.
    Owned,
    /// User tanpa akun sudah terhapus (atau memang sudah tidak ada).
    Deleted,
    /// Penghapusan di Keycloak gagal.
    DeleteFailed,
    /// Database tidak dapat dibaca.
    DatabaseUnavailable,
}

impl OrphanCheck {
    fn is_settled(self) -> bool {
        matches!(self, Self::Owned | Self::Deleted)
    }
}

/// Menghapus user Keycloak `kc_id` hanya bila tidak ada akun aplikasi yang memetakannya.
async fn delete_if_orphan(
    pool: &PgPool,
    client: &RegistrarClient,
    clock: &dyn Clock,
    kc_id: Uuid,
) -> OrphanCheck {
    match repo::patient_account_by_subject(pool, &kc_id.to_string()).await {
        Ok(Some(_)) => OrphanCheck::Owned,
        Ok(None) => match client.delete_user(kc_id, clock).await {
            Ok(()) => {
                security::idp_user_compensation(IdpCompensation::Completed);
                OrphanCheck::Deleted
            }
            Err(e) => {
                tracing::warn!(error = %e, "compensation_delete_failed");
                OrphanCheck::DeleteFailed
            }
        },
        Err(_) => OrphanCheck::DatabaseUnavailable,
    }
}

/// Kegagalan pengiriman email aplikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeError {
    /// Dapat dicoba ulang (jaringan, SES 429/5xx).
    Temporary,
    /// Ditolak permanen (SES 4xx, alamat tidak sah).
    Permanent,
}

/// Future pengiriman email.
pub type NoticeFuture<'a> = Pin<Box<dyn Future<Output = Result<(), NoticeError>> + Send + 'a>>;

/// Pengirim email "Anda sudah punya akun" ke satu alamat. Produksi: [`SesNoticeSender`]; test memakai tiruan.
pub trait NoticeSender: Send + Sync {
    /// Mengirim email ke `to` (alamat yang sudah divalidasi).
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a>;
}

/// Isi email "Anda sudah punya akun" (UP-73 opsi B). Teks final menunggu persetujuan copy `[TIDAK DIKETAHUI]`;
/// tanpa tautan, sehingga tidak ada token di email aplikasi ini (ADR-026 butir 7).
pub const EXISTS_SUBJECT: &str = "Akun Ruang Sehat Anda sudah terdaftar";
/// Badan email (ASCII, baris CRLF disusun saat pesan dibentuk).
pub const EXISTS_BODY: &[&str] = &[
    "Halo,",
    "",
    "Ada permintaan pendaftaran akun Ruang Sehat dengan alamat email ini. Alamat ini sudah terdaftar,",
    "sehingga tidak ada akun baru yang dibuat dan akun Anda tidak berubah.",
    "",
    "Bila Anda yang mendaftar, silakan masuk di aplikasi Ruang Sehat dengan email ini. Bila lupa",
    "password, gunakan \"Lupa password\" di halaman masuk.",
    "",
    "Bila bukan Anda, abaikan email ini.",
    "",
    "Ruang Sehat",
];

/// Pesan MIME teks biasa (7bit, CRLF) untuk SES `SendEmail` Raw.
pub fn exists_message(from: &str, to: &str, date_rfc2822: &str) -> Option<Vec<u8>> {
    let header_ok = |s: &str| s.is_ascii() && !s.contains(['\r', '\n']);
    if !(header_ok(from) && header_ok(to) && header_ok(date_rfc2822)) {
        return None;
    }
    let mut m = String::new();
    m.push_str(&format!("From: {from}\r\n"));
    m.push_str(&format!("To: <{to}>\r\n"));
    m.push_str(&format!("Subject: {EXISTS_SUBJECT}\r\n"));
    m.push_str(&format!("Date: {date_rfc2822}\r\n"));
    m.push_str("MIME-Version: 1.0\r\n");
    m.push_str("Content-Type: text/plain; charset=UTF-8\r\n");
    m.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    for line in EXISTS_BODY {
        m.push_str(line);
        m.push_str("\r\n");
    }
    Some(m.into_bytes())
}

/// Pengirim lewat adaptor SES v2 (crate `ses`).
pub struct SesNoticeSender {
    client: ses::SesClient,
    from_header: String,
    from_address: String,
    clock: Arc<dyn Clock>,
}

impl SesNoticeSender {
    /// `from_address` = alamat pengirim terverifikasi SES; `from_header` = nilai header `From`.
    pub fn new(
        client: ses::SesClient,
        from_address: String,
        from_header: String,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            client,
            from_header,
            from_address,
            clock,
        }
    }
}

impl NoticeSender for SesNoticeSender {
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a> {
        Box::pin(async move {
            let now = self.clock.now();
            let date = now
                .format(&time::format_description::well_known::Rfc2822)
                .map_err(|_| NoticeError::Permanent)?;
            let raw = exists_message(&self.from_header, to, &date).ok_or(NoticeError::Permanent)?;
            let email = ses::RawEmail {
                from: &self.from_address,
                to,
                raw: &raw,
            };
            match self.client.send_raw(&email, now).await {
                Ok(id) => {
                    tracing::info!(message_id = id.as_str(), "account_exists_notice_sent");
                    Ok(())
                }
                Err(e) if e.is_temporary() => Err(NoticeError::Temporary),
                Err(_) => Err(NoticeError::Permanent),
            }
        })
    }
}

/// Dependensi handler job pendaftaran.
pub struct RegistrationJobs {
    pool: PgPool,
    client: Arc<RegistrarClient>,
    notices: Arc<dyn NoticeSender>,
    clock: Arc<dyn Clock>,
    verify_client_id: String,
}

fn code(s: &str) -> JobOutcome {
    match ErrorCode::new(s) {
        Ok(c) => JobOutcome::Retry(c),
        Err(_) => JobOutcome::Succeeded,
    }
}

fn fail(s: &str) -> JobOutcome {
    match ErrorCode::new(s) {
        Ok(c) => JobOutcome::Fail(c),
        Err(_) => JobOutcome::Succeeded,
    }
}

impl RegistrationJobs {
    /// Handler dengan klien Admin REST, pengirim email, dan klien OIDC tautan verifikasi.
    pub fn new(
        pool: PgPool,
        client: Arc<RegistrarClient>,
        notices: Arc<dyn NoticeSender>,
        clock: Arc<dyn Clock>,
        verify_client_id: String,
    ) -> Self {
        Self {
            pool,
            client,
            notices,
            clock,
            verify_client_id,
        }
    }

    /// Jenis job yang ditangani.
    pub fn job_types() -> Result<Vec<JobType>, JobError> {
        [
            JOB_SEND_VERIFICATION,
            JOB_DELETE_ORPHAN,
            JOB_RECONCILE_REGISTRATION,
            JOB_EXISTS_NOTICE,
        ]
        .iter()
        .map(|t| JobType::new(t))
        .collect()
    }

    /// Menjalankan satu job.
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail("invalid_payload");
        };
        match job.job_type().as_str() {
            JOB_SEND_VERIFICATION => self.send_verification(&payload).await,
            JOB_DELETE_ORPHAN => self.delete_orphan(&payload, job.attempt()).await,
            JOB_RECONCILE_REGISTRATION => self.reconcile(&payload, job.attempt()).await,
            JOB_EXISTS_NOTICE => self.exists_notice(&payload).await,
            _ => fail("unknown_job_type"),
        }
    }

    async fn send_verification(&self, p: &JobPayload) -> JobOutcome {
        let (Some(kc_id), Some(account_id)) = (p.id("idp_user_id"), p.id("account_id")) else {
            return fail("invalid_payload");
        };
        match repo::patient_account_email(&self.pool, account_id).await {
            Ok(Some(_)) => {}
            Ok(None) => return JobOutcome::Succeeded, // akun tidak ada lagi: tidak ada yang dikirim
            Err(_) => return code("database"),
        }
        match self
            .client
            .send_verify_email(
                kc_id,
                &self.verify_client_id,
                super::registration::VERIFY_LINK_LIFESPAN,
                self.clock.as_ref(),
            )
            .await
        {
            Ok(SendOutcome::Sent) => JobOutcome::Succeeded,
            Ok(SendOutcome::Rejected) => fail("keycloak_rejected"),
            Err(e) => {
                tracing::warn!(error = %e, "verification_email_send_failed");
                code("keycloak_unavailable")
            }
        }
    }

    async fn delete_orphan(&self, p: &JobPayload, attempt: i16) -> JobOutcome {
        let Some(kc_id) = p.id("idp_user_id") else {
            return fail("invalid_payload");
        };
        match delete_if_orphan(&self.pool, &self.client, self.clock.as_ref(), kc_id).await {
            OrphanCheck::Owned => {
                tracing::warn!("compensation_skipped_account_exists");
                JobOutcome::Succeeded
            }
            OrphanCheck::Deleted => JobOutcome::Succeeded,
            OrphanCheck::DeleteFailed => {
                security::idp_user_compensation(IdpCompensation::Retrying);
                tracing::warn!(attempt = attempt, "compensation_job_retry");
                code("keycloak_unavailable")
            }
            OrphanCheck::DatabaseUnavailable => code("database"),
        }
    }

    async fn reconcile(&self, p: &JobPayload, attempt: i16) -> JobOutcome {
        let Some(registration_id) = p.id("registration_id") else {
            return fail("invalid_payload");
        };
        let found = match self
            .client
            .find_user_by_registration_id(registration_id, self.clock.as_ref())
            .await
        {
            Ok(f) => f,
            Err(e) => {
                tracing::warn!(error = %e, attempt = attempt, "reconcile_lookup_failed");
                return code("keycloak_unavailable");
            }
        };
        let Some(kc_id) = found else {
            return JobOutcome::Succeeded; // permintaan tidak membuat user (email terdaftar, ditolak, atau gagal)
        };
        match delete_if_orphan(&self.pool, &self.client, self.clock.as_ref(), kc_id).await {
            // Jalur normal: pendaftaran berhasil dan akunnya ada.
            OrphanCheck::Owned => JobOutcome::Succeeded,
            OrphanCheck::Deleted => {
                tracing::warn!("reconcile_orphan_deleted");
                JobOutcome::Succeeded
            }
            OrphanCheck::DeleteFailed => {
                security::idp_user_compensation(IdpCompensation::Retrying);
                tracing::warn!(attempt = attempt, "reconcile_delete_retry");
                code("keycloak_unavailable")
            }
            OrphanCheck::DatabaseUnavailable => code("database"),
        }
    }

    async fn exists_notice(&self, p: &JobPayload) -> JobOutcome {
        let Some(account_id) = p.id("account_id") else {
            return fail("invalid_payload");
        };
        let email = match repo::patient_account_email(&self.pool, account_id).await {
            Ok(Some(e)) => e,
            Ok(None) => return JobOutcome::Succeeded,
            Err(_) => return code("database"),
        };
        if super::registration::normalize_email(&email).as_deref() != Some(email.as_str()) {
            return fail("invalid_address");
        }
        match self.notices.send_account_exists(&email).await {
            Ok(()) => JobOutcome::Succeeded,
            Err(NoticeError::Temporary) => code("ses_temporary"),
            Err(NoticeError::Permanent) => fail("ses_rejected"),
        }
    }
}

/// Pengaturan putaran pekerja job pendaftaran.
#[derive(Debug, Clone)]
pub struct RegistrationJobSettings {
    /// Jeda antar-putaran saat antrean kosong.
    pub poll_interval: Duration,
    /// Masa sewa job.
    pub lease: time::Duration,
    /// Jeda dasar dan maksimal percobaan ulang.
    pub backoff: (time::Duration, time::Duration),
}

/// Perulangan pekerja job pendaftaran sampai proses berhenti. Galat putaran hanya dicatat; putaran
/// berikutnya mencoba lagi.
pub async fn run_registration_jobs(jobs: Arc<RegistrationJobs>, settings: RegistrationJobSettings) {
    let cfg = match (
        WorkerId::new("worker"),
        RegistrationJobs::job_types(),
        Backoff::new(settings.backoff.0, settings.backoff.1),
    ) {
        (Ok(w), Ok(t), Ok(b)) => match WorkerConfig::new(w, t, 10, settings.lease, b) {
            Ok(c) => c,
            Err(_) => {
                tracing::error!("registration_jobs_config_invalid");
                return;
            }
        },
        _ => {
            tracing::error!("registration_jobs_config_invalid");
            return;
        }
    };
    loop {
        let j = Arc::clone(&jobs);
        let report = run_batch(&jobs.pool, &cfg, jobs.clock.as_ref(), move |job| {
            let j = Arc::clone(&j);
            async move { j.handle(job).await }
        })
        .await;
        match report {
            Ok(r) if r.claimed > 0 => continue,
            Ok(_) => {}
            Err(_) => tracing::warn!("registration_jobs_round_failed"),
        }
        tokio::time::sleep(settings.poll_interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_types_are_valid_codes() {
        assert_eq!(RegistrationJobs::job_types().unwrap().len(), 4);
        let id = Uuid::from_u128(7);
        let j = verification_job(id, id, OffsetDateTime::UNIX_EPOCH).unwrap();
        assert!(format!("{j:?}").contains(JOB_SEND_VERIFICATION));
        assert!(orphan_job(id, OffsetDateTime::UNIX_EPOCH).is_ok());
        assert!(reconcile_job(id, OffsetDateTime::UNIX_EPOCH).is_ok());
    }

    // trace: US-101 AC3
    #[test]
    fn exists_message_is_plain_ascii_without_link_or_header_injection() {
        let m = exists_message(
            "Ruang Sehat <noreply@example.com>",
            "pasien@example.com",
            "Sat, 21 Nov 2026 00:00:00 +0000",
        )
        .unwrap();
        let text = String::from_utf8(m).unwrap();
        assert!(text.is_ascii());
        assert!(text.contains("To: <pasien@example.com>\r\n"));
        assert!(!text.contains("http"));
        assert!(text.contains("Lupa password"));
        assert!(
            exists_message("a@example.com", "x@example.com\r\nBcc: y@example.com", "d").is_none()
        );
    }
}
