//! Email aplikasi "Anda sudah punya akun" untuk `rs-backend worker` (F1-T50; US-101 AC3, ADR-030 butir 7, ADR-026
//! butir 7). Email aktivasi/verifikasi bukan di sini: dikirim Keycloak atas perintah worker IdP
//! (`idp_send_activation`, ADR-030).
//!
//! Job [`JOB_EXISTS_NOTICE`] membawa hanya ID akun (DD A19.4); email dibaca dari `account` saat dikirim dan tidak
//! pernah ditulis ke log. Handler idempoten dan menolak email yang bukan bentuk ternormalisasi (gagal-tertutup).
//! Email aplikasi lewat adaptor SES v2 langsung, tidak lewat relay Keycloak.

use super::email::normalize_email;
use super::idp_repo;
use foundation::{Clock, Uuid};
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

/// Jenis job: email "Anda sudah punya akun".
pub const JOB_EXISTS_NOTICE: &str = "identity_account_exists_notice";

/// Percobaan maksimal email "sudah punya akun".
const NOTICE_ATTEMPTS: i16 = 6;

/// Menjadwalkan email "Anda sudah punya akun" untuk akun `account_id` (muatan: ID akun saja).
pub(super) async fn enqueue_exists_notice(
    pool: &PgPool,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), JobError> {
    let job = NewJob::new(
        JobType::new(JOB_EXISTS_NOTICE)?,
        JobPayload::new().with_id("account_id", account_id)?,
        now,
        MaxAttempts::new(NOTICE_ATTEMPTS)?,
    );
    platform_jobs::enqueue(pool, &job).await?;
    Ok(())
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

/// Handler job email aplikasi.
pub struct NoticeJobs {
    pool: PgPool,
    notices: Arc<dyn NoticeSender>,
    clock: Arc<dyn Clock>,
}

fn retry(s: &str) -> JobOutcome {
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

impl NoticeJobs {
    /// Handler dengan pengirim email.
    pub fn new(pool: PgPool, notices: Arc<dyn NoticeSender>, clock: Arc<dyn Clock>) -> Self {
        Self {
            pool,
            notices,
            clock,
        }
    }

    /// Jenis job yang ditangani.
    pub fn job_types() -> Result<Vec<JobType>, JobError> {
        Ok(vec![JobType::new(JOB_EXISTS_NOTICE)?])
    }

    /// Menjalankan satu job.
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail("invalid_payload");
        };
        if job.job_type().as_str() != JOB_EXISTS_NOTICE || payload.len() != 1 {
            return fail("invalid_payload");
        }
        let Some(account_id) = payload.id("account_id") else {
            return fail("invalid_payload");
        };
        let email = match idp_repo::live_patient_email(&self.pool, account_id).await {
            Ok(Some(e)) => e,
            Ok(None) => return JobOutcome::Succeeded,
            Err(_) => return retry("database"),
        };
        if normalize_email(&email).as_deref() != Some(email.as_str()) {
            return fail("invalid_address");
        }
        match self.notices.send_account_exists(&email).await {
            Ok(()) => JobOutcome::Succeeded,
            Err(NoticeError::Temporary) => retry("ses_temporary"),
            Err(NoticeError::Permanent) => fail("ses_rejected"),
        }
    }
}

/// Pengaturan putaran pekerja email aplikasi.
#[derive(Debug, Clone)]
pub struct NoticeJobSettings {
    /// Jeda antar-putaran saat antrean kosong.
    pub poll_interval: Duration,
    /// Masa sewa job.
    pub lease: time::Duration,
    /// Jeda dasar dan maksimal percobaan ulang.
    pub backoff: (time::Duration, time::Duration),
}

/// Perulangan pekerja email aplikasi sampai proses berhenti. Galat putaran hanya dicatat.
pub async fn run_notice_jobs(jobs: Arc<NoticeJobs>, settings: NoticeJobSettings) {
    let cfg = match (
        WorkerId::new("notice_worker"),
        NoticeJobs::job_types(),
        Backoff::new(settings.backoff.0, settings.backoff.1),
    ) {
        (Ok(w), Ok(t), Ok(b)) => match WorkerConfig::new(w, t, 10, settings.lease, b) {
            Ok(c) => c,
            Err(_) => {
                tracing::error!("notice_jobs_config_invalid");
                return;
            }
        },
        _ => {
            tracing::error!("notice_jobs_config_invalid");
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
            Err(_) => tracing::warn!("notice_jobs_round_failed"),
        }
        tokio::time::sleep(settings.poll_interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn job_type_is_a_valid_code() {
        assert_eq!(NoticeJobs::job_types().unwrap().len(), 1);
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
