//! Email aplikasi "Anda sudah punya akun" untuk `rs-backend worker` (F1-T50; US-101 AC3, ADR-030 butir 7, ADR-026
//! butir 7). Email aktivasi/verifikasi bukan di sini: dikirim Keycloak atas perintah worker IdP
//! (`idp_send_activation`, ADR-030).
//!
//! Job [`JOB_EXISTS_NOTICE`] membawa hanya ID akun (DD A19.4); email dibaca dari `account` saat dikirim dan tidak
//! pernah ditulis ke log. Handler idempoten dan menolak email yang bukan bentuk ternormalisasi (gagal-tertutup).
//! Email aplikasi lewat penyedia langsung (SES v2 atau SMTP kotak surat, CR-059), tidak lewat relay Keycloak.
//!
//! Ubah email pasien (F1-T57, US-105 AC4b, AC4d, AC4e): job [`JOB_EMAIL_CHANGE_LINK`] (token tautan dibuat di sini,
//! hanya SHA-256 yang disimpan, token hanya di fragmen URL), [`JOB_EMAIL_TAKEN_NOTICE`] (pemegang alamat), dan
//! [`JOB_EMAIL_CHANGED_NOTICE`] (email lama, dengan kontak Layanan Pelanggan). Teks ketiganya draf yang menunggu
//! persetujuan copy `[TIDAK DIKETAHUI]`.

use super::email::normalize_email;
use super::email_change::{
    JOB_EMAIL_CHANGE_LINK, JOB_EMAIL_CHANGE_PENDING_NOTICE, JOB_EMAIL_CHANGED_NOTICE,
    JOB_EMAIL_TAKEN_NOTICE, TOKEN_BYTES,
};
use super::email_change_repo;
use super::idp_domain::factor_reset_link_fresh;
use super::idp_repo;
use super::patient_factor_reset::{JOB_FACTOR_RESET_LINK, JOB_FACTOR_RESET_NOTICE};
use super::patient_factor_reset_repo;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use foundation::{Clock, Sensitive, Uuid, new_id};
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

/// Pengirim email aplikasi ke satu alamat. Produksi: [`ProviderNoticeSender`]; test memakai tiruan.
pub trait NoticeSender: Send + Sync {
    /// Mengirim email "Anda sudah punya akun" ke `to` (alamat yang sudah divalidasi).
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a>;

    /// Mengirim email teks biasa `subject` + `body` (baris dipisah `\n`, ASCII) ke `to`. Badan dapat memuat tautan
    /// bertoken: tidak pernah ke log.
    fn send_text<'a>(
        &'a self,
        to: &'a str,
        subject: &'static str,
        body: &'a Sensitive<String>,
    ) -> NoticeFuture<'a>;
}

/// URL dasar tautan ubah email `EMAIL_CHANGE_LINK_URL` (F1-T57): halaman App Links/Universal Links (KEPUTUSAN-267,
/// KEPUTUSAN-1530; di desktop hanya menampilkan "buka di ponsel"). Tautan = URL dasar + `#t=<token>`, token hanya di
/// fragmen sehingga tidak masuk log server web. `https://` wajib di luar `local`; aturan sama dengan URL halaman batal
/// pemulihan akses (`CORPORATE_RECOVERY_CANCEL_URL`).
#[derive(Clone, PartialEq, Eq)]
pub struct EmailChangeLinkUrl(String);

/// URL tautan ubah email tidak sah (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidEmailChangeLinkUrl;

impl EmailChangeLinkUrl {
    /// Panjang maksimal.
    pub const MAX_LEN: usize = 200;

    /// Memvalidasi URL dasar: `https://` (`http://` hanya bila `allow_http`), host tidak kosong tanpa `@`, ASCII
    /// tercetak tanpa query, fragmen, kutip, atau karakter yang dapat memecah teks email.
    pub fn parse(url: &str, allow_http: bool) -> Result<Self, InvalidEmailChangeLinkUrl> {
        let rest = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => r,
            (None, Some(r)) if allow_http => r,
            _ => return Err(InvalidEmailChangeLinkUrl),
        };
        let host = rest.split('/').next().unwrap_or("");
        let ok = url.len() <= Self::MAX_LEN
            && !host.is_empty()
            && !host.contains('@')
            && url.bytes().all(|b| {
                b.is_ascii_graphic()
                    && !matches!(
                        b,
                        b'"' | b'\'' | b'<' | b'>' | b'\\' | b'`' | b'?' | b'#' | b';' | b'%'
                    )
            });
        if ok {
            Ok(Self(url.to_owned()))
        } else {
            Err(InvalidEmailChangeLinkUrl)
        }
    }

    fn link(&self, token: &str) -> String {
        format!("{}#t={token}", self.0)
    }
}

impl std::fmt::Debug for EmailChangeLinkUrl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EmailChangeLinkUrl(..)")
    }
}

/// Kontak Layanan Pelanggan untuk email "email akun diganti" (`NOTICE_SUPPORT_CONTACT`), ASCII tercetak 1-120 karakter.
#[derive(Clone, PartialEq, Eq)]
pub struct SupportText(String);

impl SupportText {
    /// `None` bila kosong, lebih dari 120 karakter, atau bukan ASCII tercetak (email aplikasi 7bit).
    pub fn parse(text: &str) -> Option<Self> {
        let t = text.trim();
        let ok =
            !t.is_empty() && t.len() <= 120 && t.bytes().all(|b| b == b' ' || b.is_ascii_graphic());
        ok.then(|| Self(t.to_owned()))
    }
}

impl std::fmt::Debug for SupportText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SupportText(..)")
    }
}

/// Subjek email tautan ubah email.
pub const CHANGE_LINK_SUBJECT: &str = "Konfirmasi email baru akun Ruang Sehat";
/// Subjek pemberitahuan alamat sudah terdaftar (AC4e).
pub const EMAIL_TAKEN_SUBJECT: &str = "Alamat email ini sudah terdaftar di Ruang Sehat";
/// Subjek pemberitahuan ke email lama (AC4d).
pub const EMAIL_CHANGED_SUBJECT: &str = "Email akun Ruang Sehat Anda telah diganti";
/// Subjek pemberitahuan "akan diganti" ke email akun saat tautan ditukar (AC4f).
pub const EMAIL_CHANGE_PENDING_SUBJECT: &str = "Email akun Ruang Sehat Anda akan diganti";

/// Alamat tersamar untuk pemberitahuan: huruf pertama bagian lokal, `***`, lalu domain utuh (`b***@contoh.com`).
/// Bentuk di luar `lokal@domain` = `***`.
pub fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) if !domain.is_empty() => match local.chars().next() {
            Some(c) => format!("{c}***@{domain}"),
            None => "***".to_string(),
        },
        _ => "***".to_string(),
    }
}

/// Badan pemberitahuan "akan diganti" (AC4f; draf copy) ke email akun sekarang, dengan alamat baru tersamar dan
/// kontak Layanan Pelanggan. Tanpa tautan atau token.
pub fn email_change_pending_body(masked_new: &str, support: &SupportText) -> Sensitive<String> {
    let first = format!(
        "Email untuk masuk ke akun Ruang Sehat Anda akan diganti ke {masked_new}. Perubahan diproses"
    );
    Sensitive::new(
        [
            "Halo,",
            "",
            first.as_str(),
            "dalam beberapa menit; sesudahnya email ini tidak lagi dipakai untuk masuk atau menerima",
            "pemberitahuan akun.",
            "",
            "Bila Anda yang memintanya, abaikan email ini. Bila bukan Anda, segera hubungi Layanan Pelanggan",
            "Ruang Sehat:",
            support.0.as_str(),
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
}

/// Badan email tautan (draf copy `[TIDAK DIKETAHUI]`). Tautan hanya bertahan di memori.
pub fn change_link_body(link: &str) -> Sensitive<String> {
    Sensitive::new(
        [
            "Halo,",
            "",
            "Ada permintaan mengganti email akun Ruang Sehat ke alamat ini. Untuk menyetujuinya, buka tautan",
            "berikut di ponsel yang terpasang aplikasi Ruang Sehat, lalu masuk dengan akun Anda:",
            "",
            link,
            "",
            "Tautan berlaku 24 jam dan hanya dapat dipakai sekali. Sampai tautan dibuka, email lama tetap",
            "dipakai untuk masuk dan menerima pemberitahuan.",
            "",
            "Bila Anda tidak meminta perubahan ini, abaikan email ini. Email akun tidak akan berubah.",
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
}

/// Badan pemberitahuan alamat sudah terdaftar (AC4e; draf copy). Tanpa tautan dan tanpa data akun lain.
pub fn email_taken_body() -> Sensitive<String> {
    Sensitive::new(
        [
            "Halo,",
            "",
            "Ada permintaan mengganti email sebuah akun Ruang Sehat ke alamat ini. Alamat ini sudah dipakai",
            "akun Ruang Sehat, sehingga permintaan itu tidak diproses dan akun Anda tidak berubah.",
            "",
            "Bila Anda tidak mengenali permintaan ini, abaikan email ini.",
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
}

/// Badan pemberitahuan ke email lama (AC4d; draf copy) dengan kontak Layanan Pelanggan. Alamat baru tidak disebut.
pub fn email_changed_body(support: &SupportText) -> Sensitive<String> {
    Sensitive::new(
        [
            "Halo,",
            "",
            "Email untuk masuk ke akun Ruang Sehat Anda baru saja diganti ke alamat lain, dan sesi di perangkat",
            "lain sudah diakhiri. Mulai sekarang email ini tidak lagi dipakai untuk masuk atau menerima",
            "pemberitahuan akun.",
            "",
            "Bila Anda yang menggantinya, abaikan email ini. Bila bukan Anda, segera hubungi Layanan Pelanggan",
            "Ruang Sehat:",
            support.0.as_str(),
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
}

/// Subjek tautan konfirmasi atur ulang faktor kedua pasien (US-207 AC5).
pub const FACTOR_RESET_LINK_SUBJECT: &str =
    "Konfirmasi atur ulang verifikasi WhatsApp akun Ruang Sehat";
/// Subjek pemberitahuan sesudah faktor kedua pasien diatur ulang (US-207 AC5).
pub const FACTOR_RESET_NOTICE_SUBJECT: &str =
    "Verifikasi WhatsApp akun Ruang Sehat Anda telah diatur ulang";

/// Badan tautan konfirmasi atur ulang faktor kedua (US-207 AC5; draf copy `[TIDAK DIKETAHUI]`). Tautan hanya bertahan
/// di memori.
pub fn factor_reset_link_body(link: &str) -> Sensitive<String> {
    Sensitive::new(
        [
            "Halo,",
            "",
            "Layanan Pelanggan Ruang Sehat menerima permintaan mengatur ulang verifikasi WhatsApp akun Anda,",
            "misalnya karena nomor WhatsApp dan kode pemulihan Anda hilang. Untuk melanjutkan, buka tautan",
            "berikut di ponsel yang terpasang aplikasi Ruang Sehat:",
            "",
            link,
            "",
            "Tautan berlaku 60 menit dan hanya dapat dipakai sekali. Sesudah tautan dibuka, Anda menerima email",
            "kedua untuk memasukkan password akun dan mendaftarkan nomor WhatsApp baru. Sampai tautan dibuka,",
            "nomor WhatsApp lama tetap dipakai untuk masuk.",
            "",
            "Petugas Ruang Sehat tidak pernah meminta password, kode WhatsApp, atau kode pemulihan Anda.",
            "Bila Anda tidak meminta ini, abaikan email ini. Akun Anda tidak akan berubah.",
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
}

/// Badan pemberitahuan sesudah reset berlaku (US-207 AC5; draf copy) dengan kontak Layanan Pelanggan.
pub fn factor_reset_notice_body(support: &SupportText) -> Sensitive<String> {
    Sensitive::new(
        [
            "Halo,",
            "",
            "Verifikasi WhatsApp akun Ruang Sehat Anda baru saja diatur ulang atas permintaan yang Anda",
            "konfirmasi lewat email. Nomor WhatsApp lama dan kode pemulihan tidak berlaku lagi, dan semua sesi",
            "di perangkat Anda sudah diakhiri. Daftarkan nomor WhatsApp baru lewat tautan di email terpisah",
            "dari Ruang Sehat (berlaku 24 jam); Anda akan diminta memasukkan password akun lebih dulu.",
            "",
            "Bila bukan Anda yang meminta ini, segera hubungi Layanan Pelanggan Ruang Sehat:",
            support.0.as_str(),
            "",
            "Ruang Sehat",
        ]
        .join("\n"),
    )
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
    text_message(
        from,
        to,
        date_rfc2822,
        EXISTS_SUBJECT,
        &EXISTS_BODY.join("\n"),
    )
}

/// Pesan MIME teks biasa (7bit, CRLF) dengan subjek dan badan apa adanya. Header dan badan wajib ASCII; badan tanpa
/// `\r` (baris dipisah `\n`, diubah ke CRLF di sini). Selain itu `None`.
pub fn text_message(
    from: &str,
    to: &str,
    date_rfc2822: &str,
    subject: &str,
    body: &str,
) -> Option<Vec<u8>> {
    let header_ok = |s: &str| s.is_ascii() && !s.contains(['\r', '\n']);
    if !(header_ok(from) && header_ok(to) && header_ok(date_rfc2822) && header_ok(subject))
        || !body.is_ascii()
        || body.contains('\r')
    {
        return None;
    }
    let mut m = String::new();
    m.push_str(&format!("From: {from}\r\n"));
    m.push_str(&format!("To: <{to}>\r\n"));
    m.push_str(&format!("Subject: {subject}\r\n"));
    m.push_str(&format!("Date: {date_rfc2822}\r\n"));
    m.push_str("MIME-Version: 1.0\r\n");
    m.push_str("Content-Type: text/plain; charset=UTF-8\r\n");
    m.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    for line in body.split('\n') {
        m.push_str(line);
        m.push_str("\r\n");
    }
    Some(m.into_bytes())
}

/// Pengirim lewat penyedia email yang dipilih konfigurasi (`EMAIL_PROVIDER`): SES v2 atau SMTP kotak surat (CR-059).
pub struct ProviderNoticeSender {
    sender: email_relay::ProviderSender,
    from_header: String,
    from_address: String,
    clock: Arc<dyn Clock>,
}

impl ProviderNoticeSender {
    /// `from_address` = alamat pengirim (terverifikasi SES / kotak surat SMTP); `from_header` = nilai header `From`.
    pub fn new(
        sender: email_relay::ProviderSender,
        from_address: String,
        from_header: String,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            sender,
            from_header,
            from_address,
            clock,
        }
    }
}

impl ProviderNoticeSender {
    async fn send_message(
        &self,
        to: &str,
        subject: &str,
        body: &str,
        sent_log: &'static str,
    ) -> Result<(), NoticeError> {
        let now = self.clock.now();
        let date = now
            .format(&time::format_description::well_known::Rfc2822)
            .map_err(|_| NoticeError::Permanent)?;
        let raw = text_message(&self.from_header, to, &date, subject, body)
            .ok_or(NoticeError::Permanent)?;
        let email = email_relay::OutboundMessage {
            from: self.from_address.clone(),
            to: to.to_string(),
            raw,
        };
        match email_relay::MailSender::send(&self.sender, &email).await {
            email_relay::SendOutcome::Accepted(id) => {
                tracing::info!(
                    message_id = id.as_str(),
                    provider = self.sender.label(),
                    "{}",
                    sent_log
                );
                Ok(())
            }
            email_relay::SendOutcome::Temporary { .. } => Err(NoticeError::Temporary),
            email_relay::SendOutcome::Permanent { .. } => Err(NoticeError::Permanent),
        }
    }
}

impl NoticeSender for ProviderNoticeSender {
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a> {
        Box::pin(async move {
            self.send_message(
                to,
                EXISTS_SUBJECT,
                &EXISTS_BODY.join("\n"),
                "account_exists_notice_sent",
            )
            .await
        })
    }

    fn send_text<'a>(
        &'a self,
        to: &'a str,
        subject: &'static str,
        body: &'a Sensitive<String>,
    ) -> NoticeFuture<'a> {
        Box::pin(async move {
            self.send_message(to, subject, body.expose(), "app_notice_sent")
                .await
        })
    }
}

/// Pengaturan email ubah email pasien di pekerja email aplikasi. Jenis job yang konfigurasinya tidak ada TIDAK diambil
/// (job tetap antre, gagal-tertutup): tautan butuh [`EmailChangeLinkUrl`], pemberitahuan email lama butuh kontak.
#[derive(Debug, Clone, Default)]
pub struct EmailChangeNoticeSettings {
    /// `EMAIL_CHANGE_LINK_URL`.
    pub link_url: Option<EmailChangeLinkUrl>,
    /// `NOTICE_SUPPORT_CONTACT` (ASCII).
    pub support: Option<SupportText>,
    /// `PATIENT_FACTOR_RESET_LINK_URL` (US-207 AC5): URL dasar tautan konfirmasi atur ulang faktor kedua pasien
    /// (`<url>#t=<token>`), aturan sama dengan `EMAIL_CHANGE_LINK_URL`. Tidak diisi = job tautan tidak diambil.
    pub factor_reset_link_url: Option<EmailChangeLinkUrl>,
}

/// Handler job email aplikasi.
pub struct NoticeJobs {
    pool: PgPool,
    notices: Arc<dyn NoticeSender>,
    clock: Arc<dyn Clock>,
    email_change: EmailChangeNoticeSettings,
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
            email_change: EmailChangeNoticeSettings::default(),
        }
    }

    /// Memasang pengaturan email ubah email pasien (F1-T57).
    pub fn with_email_change(mut self, settings: EmailChangeNoticeSettings) -> Self {
        self.email_change = settings;
        self
    }

    /// Jenis job yang ditangani: "sudah punya akun" dan "alamat sudah terdaftar" selalu; tautan ubah email dan
    /// pemberitahuan email lama hanya bila konfigurasinya ada.
    pub fn job_types(&self) -> Result<Vec<JobType>, JobError> {
        let mut types = vec![
            JobType::new(JOB_EXISTS_NOTICE)?,
            JobType::new(JOB_EMAIL_TAKEN_NOTICE)?,
        ];
        if self.email_change.link_url.is_some() {
            types.push(JobType::new(JOB_EMAIL_CHANGE_LINK)?);
        }
        if self.email_change.support.is_some() {
            types.push(JobType::new(JOB_EMAIL_CHANGED_NOTICE)?);
            types.push(JobType::new(JOB_EMAIL_CHANGE_PENDING_NOTICE)?);
            types.push(JobType::new(JOB_FACTOR_RESET_NOTICE)?);
        }
        if self.email_change.factor_reset_link_url.is_some() {
            types.push(JobType::new(JOB_FACTOR_RESET_LINK)?);
        }
        Ok(types)
    }

    /// Menjalankan satu job.
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let Ok(payload) = job.payload() else {
            return fail("invalid_payload");
        };
        if payload.len() != 1 {
            return fail("invalid_payload");
        }
        match job.job_type().as_str() {
            JOB_EXISTS_NOTICE => self.account_exists(payload.id("account_id")).await,
            JOB_EMAIL_TAKEN_NOTICE => self.email_taken(payload.id("account_id")).await,
            JOB_EMAIL_CHANGE_LINK => self.change_link(payload.id("request_id")).await,
            JOB_EMAIL_CHANGED_NOTICE => {
                let last_attempt = job.attempt() >= job.max_attempts();
                self.email_changed(payload.id("confirmation_id"), last_attempt)
                    .await
            }
            JOB_EMAIL_CHANGE_PENDING_NOTICE => {
                self.email_change_pending(payload.id("confirmation_id"))
                    .await
            }
            JOB_FACTOR_RESET_LINK => self.factor_reset_link(payload.id("request_id")).await,
            JOB_FACTOR_RESET_NOTICE => {
                self.factor_reset_notice(payload.id("confirmation_id"))
                    .await
            }
            _ => fail("invalid_payload"),
        }
    }

    /// US-101 AC3: "Anda sudah punya akun".
    async fn account_exists(&self, account_id: Option<Uuid>) -> JobOutcome {
        let Some(account_id) = account_id else {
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
        sent(self.notices.send_account_exists(&email).await)
    }

    /// AC4e: "alamat ini sudah terdaftar" ke pemegang alamat (akun pasien hidup; alamat dibaca dari `account`).
    async fn email_taken(&self, account_id: Option<Uuid>) -> JobOutcome {
        let Some(account_id) = account_id else {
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
        let body = email_taken_body();
        sent(
            self.notices
                .send_text(&email, EMAIL_TAKEN_SUBJECT, &body)
                .await,
        )
    }

    /// AC4b: token baru (CSPRNG 32 byte, hanya SHA-256 disimpan) dan tautan ke alamat baru. Pengajuan yang sudah tidak
    /// berlaku (bukan tautan, digantikan, ditukar, kedaluwarsa, akun tidak aktif) = selesai tanpa email. Percobaan
    /// ulang sesudah token tersimpan membuat token baru; token lama tetap terikat pengajuan yang sama dan batasnya.
    async fn change_link(&self, request_id: Option<Uuid>) -> JobOutcome {
        let (Some(request_id), Some(url)) = (request_id, self.email_change.link_url.as_ref())
        else {
            return fail("invalid_payload");
        };
        let new_email =
            match email_change_repo::link_target(&self.pool, request_id, self.clock.now()).await {
                Ok(Some(email_change_repo::LinkTarget {
                    new_email: Some(e),
                    sendable: true,
                })) => e,
                Ok(_) => {
                    tracing::info!(request_id = %request_id, "email_change_link_skipped");
                    return JobOutcome::Succeeded;
                }
                Err(_) => return retry("database"),
            };
        if normalize_email(&new_email).as_deref() != Some(new_email.as_str()) {
            return fail("invalid_address");
        }
        let mut buf = vec![0u8; TOKEN_BYTES];
        let filled = crypto::fill_random(&mut buf);
        // Vec dipindah ke wadah yang di-zeroize saat dibuang, juga bila pengisian gagal.
        let raw = crypto::secret_bytes(buf);
        if filled.is_err() {
            return retry("rng");
        }
        let token = Sensitive::new(URL_SAFE_NO_PAD.encode(raw.expose()));
        drop(raw);
        let hash = crypto::sha256(token.expose().as_bytes());
        if email_change_repo::insert_token(&self.pool, new_id(), request_id, &hash)
            .await
            .is_err()
        {
            return retry("database");
        }
        let body = change_link_body(&url.link(token.expose()));
        drop(token);
        sent(
            self.notices
                .send_text(&new_email, CHANGE_LINK_SUBJECT, &body)
                .await,
        )
    }

    /// AC4f: "email akun akan diganti" ke email akun sekarang (dibaca dari baris akun saat dikirim). Bila email akun
    /// sudah alamat baru (worker lebih dulu), pemberitahuan sesudah perubahan yang menjangkau email lama; job ini
    /// selesai tanpa email supaya alamat baru tidak menerima pemberitahuan ini.
    async fn email_change_pending(&self, confirmation_id: Option<Uuid>) -> JobOutcome {
        let (Some(confirmation_id), Some(support)) =
            (confirmation_id, self.email_change.support.as_ref())
        else {
            return fail("invalid_payload");
        };
        let target =
            match email_change_repo::pending_notice_target(&self.pool, confirmation_id).await {
                Ok(Some(t)) => t,
                Ok(None) => return JobOutcome::Succeeded,
                Err(_) => return retry("database"),
            };
        let Some(new_email) = target.new_email else {
            return fail("invalid_payload");
        };
        let Some(current) =
            normalize_email(&target.account_email).filter(|e| *e == target.account_email)
        else {
            return fail("invalid_address");
        };
        if current == new_email {
            return JobOutcome::Succeeded;
        }
        let body = email_change_pending_body(&mask_email(&new_email), support);
        sent(
            self.notices
                .send_text(&current, EMAIL_CHANGE_PENDING_SUBJECT, &body)
                .await,
        )
    }

    /// AC4d: pemberitahuan ke email lama yang disimpan worker IdP di transaksi hasil. Begitu job selesai (terkirim,
    /// gagal permanen, atau gagal di percobaan terakhir), alamat lama dihapus (review DBA US-105 B1 b); gagal hapus
    /// diserahkan ke penyapu umur pakai 96 jam di worker IdP.
    async fn email_changed(&self, confirmation_id: Option<Uuid>, last_attempt: bool) -> JobOutcome {
        let out = self.send_email_changed(confirmation_id).await;
        let finished = match &out {
            JobOutcome::Retry(_) => last_attempt,
            _ => true,
        };
        if let (true, Some(id)) = (finished, confirmation_id)
            && email_change_repo::delete_notice(&self.pool, id)
                .await
                .is_err()
        {
            tracing::warn!("identity_email_change_notice_cleanup_failed");
        }
        out
    }

    async fn send_email_changed(&self, confirmation_id: Option<Uuid>) -> JobOutcome {
        let (Some(confirmation_id), Some(support)) =
            (confirmation_id, self.email_change.support.as_ref())
        else {
            return fail("invalid_payload");
        };
        let email = match email_change_repo::notice_address(&self.pool, confirmation_id).await {
            Ok(Some(e)) => e,
            Ok(None) => return fail("notice_missing"),
            Err(_) => return retry("database"),
        };
        if normalize_email(&email).as_deref() != Some(email.as_str()) {
            return fail("invalid_address");
        }
        let body = email_changed_body(support);
        sent(
            self.notices
                .send_text(&email, EMAIL_CHANGED_SUBJECT, &body)
                .await,
        )
    }
}

impl NoticeJobs {
    /// US-207 AC5: token baru (CSPRNG 32 byte, hanya SHA-256 disimpan) dan tautan konfirmasi ke email akun (dibaca dari
    /// baris akun saat dikirim). Pengajuan yang sudah tidak berlaku (digantikan, dibuka, kedaluwarsa, akun tidak aktif)
    /// = selesai tanpa email.
    async fn factor_reset_link(&self, request_id: Option<Uuid>) -> JobOutcome {
        let (Some(request_id), Some(url)) =
            (request_id, self.email_change.factor_reset_link_url.as_ref())
        else {
            return fail("invalid_payload");
        };
        let email = match patient_factor_reset_repo::link_target(&self.pool, request_id).await {
            Ok(Some(t))
                if t.sendable && factor_reset_link_fresh(t.requested_at, self.clock.now()) =>
            {
                t.email
            }
            Ok(_) => {
                tracing::info!(request_id = %request_id, "factor_reset_link_skipped");
                return JobOutcome::Succeeded;
            }
            Err(_) => return retry("database"),
        };
        if normalize_email(&email).as_deref() != Some(email.as_str()) {
            return fail("invalid_address");
        }
        let mut buf = vec![0u8; super::patient_factor_reset::TOKEN_BYTES];
        let filled = crypto::fill_random(&mut buf);
        let raw = crypto::secret_bytes(buf);
        if filled.is_err() {
            return retry("rng");
        }
        let token = Sensitive::new(URL_SAFE_NO_PAD.encode(raw.expose()));
        drop(raw);
        let hash = crypto::sha256(token.expose().as_bytes());
        if patient_factor_reset_repo::insert_token(&self.pool, new_id(), request_id, &hash)
            .await
            .is_err()
        {
            return retry("database");
        }
        let body = factor_reset_link_body(&url.link(token.expose()));
        drop(token);
        sent(
            self.notices
                .send_text(&email, FACTOR_RESET_LINK_SUBJECT, &body)
                .await,
        )
    }

    /// US-207 AC5: pemberitahuan sesudah reset berlaku (nomor dihapus, semua sesi diakhiri) ke email akun, dengan kontak
    /// Layanan Pelanggan. Tanpa tautan atau token.
    async fn factor_reset_notice(&self, confirmation_id: Option<Uuid>) -> JobOutcome {
        let (Some(confirmation_id), Some(support)) =
            (confirmation_id, self.email_change.support.as_ref())
        else {
            return fail("invalid_payload");
        };
        let email =
            match patient_factor_reset_repo::notice_address(&self.pool, confirmation_id).await {
                Ok(Some(e)) => e,
                Ok(None) => return JobOutcome::Succeeded,
                Err(_) => return retry("database"),
            };
        if normalize_email(&email).as_deref() != Some(email.as_str()) {
            return fail("invalid_address");
        }
        let body = factor_reset_notice_body(support);
        sent(
            self.notices
                .send_text(&email, FACTOR_RESET_NOTICE_SUBJECT, &body)
                .await,
        )
    }
}

fn sent(r: Result<(), NoticeError>) -> JobOutcome {
    match r {
        Ok(()) => JobOutcome::Succeeded,
        Err(NoticeError::Temporary) => retry("ses_temporary"),
        Err(NoticeError::Permanent) => fail("ses_rejected"),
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
        jobs.job_types(),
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

    // trace: F1-T57: jenis job email ubah email kode sah; pengaturan bawaan kosong (gagal-tertutup).
    #[test]
    fn email_change_job_types_are_valid_codes() {
        let s = EmailChangeNoticeSettings::default();
        assert!(s.link_url.is_none() && s.support.is_none());
        for t in [
            JOB_EXISTS_NOTICE,
            JOB_EMAIL_TAKEN_NOTICE,
            JOB_EMAIL_CHANGE_LINK,
            JOB_EMAIL_CHANGED_NOTICE,
            JOB_EMAIL_CHANGE_PENDING_NOTICE,
        ] {
            assert!(JobType::new(t).is_ok(), "{t}");
        }
        assert_eq!(mask_email("baru@contoh.com"), "b***@contoh.com");
        for bad in ["", "@contoh.com", "tanpa-at", "a@"] {
            assert_eq!(mask_email(bad), "***", "{bad}");
        }
    }

    // trace: US-105 AC4b: URL dasar tautan tanpa query/fragmen; tautan = URL + `#t=<token>`.
    #[test]
    fn email_change_link_url_rules() {
        let u = EmailChangeLinkUrl::parse("https://ruangsehat.example/ubah-email", false).unwrap();
        assert_eq!(u.link("abc"), "https://ruangsehat.example/ubah-email#t=abc");
        for bad in [
            "http://ruangsehat.example/x",
            "https://ruangsehat.example/x?t=1",
            "https://ruangsehat.example/x#t=",
            "https://user@ruangsehat.example/x",
            "https:///x",
            "https://ruangsehat.example/x y",
        ] {
            assert!(EmailChangeLinkUrl::parse(bad, false).is_err(), "{bad}");
        }
        assert!(EmailChangeLinkUrl::parse("http://localhost:3000/x", true).is_ok());
        assert!(format!("{u:?}").contains(".."));
    }

    // trace: US-105 AC4d, AC4e: badan email ASCII 7bit, pemberitahuan tanpa tautan; kontak wajib ASCII.
    #[test]
    fn email_change_bodies_are_ascii_and_notices_have_no_link() {
        let support = SupportText::parse("WhatsApp 0800-000-000").unwrap();
        for (subject, body) in [
            (EMAIL_TAKEN_SUBJECT, email_taken_body()),
            (EMAIL_CHANGED_SUBJECT, email_changed_body(&support)),
        ] {
            let m = text_message(
                "a@example.com",
                "b@example.com",
                "d",
                subject,
                body.expose(),
            )
            .unwrap();
            let text = String::from_utf8(m).unwrap();
            assert!(text.is_ascii());
            assert!(!text.contains("http"));
            assert!(!text.contains("#t="));
        }
        assert!(
            email_changed_body(&support)
                .expose()
                .contains("0800-000-000")
        );
        let link = change_link_body("https://x.example/u#t=TOKEN");
        assert!(link.expose().contains("https://x.example/u#t=TOKEN"));
        assert!(!format!("{link:?}").contains("TOKEN"));
        assert!(SupportText::parse("").is_none());
        assert!(SupportText::parse("Layanan\r\nBcc: x").is_none());
        assert!(SupportText::parse("Layanan Pelanggan \u{2014}").is_none());
        assert!(text_message("a@example.com", "b@example.com", "d", "s", "x\r\nBcc: y").is_none());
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
