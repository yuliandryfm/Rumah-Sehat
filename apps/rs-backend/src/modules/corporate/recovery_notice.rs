//! Pemberitahuan email pemulihan akses HR, job `corporate_recovery_notice` (A32-T14 B8a, B8b; rancangan §4; review
//! keamanan S-6; KEPUTUSAN-994, -1025, -1240, -1241, -1242; TD-263). Alur satu job (tanpa transaksi terbuka selama
//! panggilan Keycloak atau SES, KEPUTUSAN-125):
//!
//! 1. **Muatan** wajib tepat `kind` (daftar tertutup [`NoticeKind`]) + `request_id`; selain itu job `failed` dengan
//!    security log ([`LOG_FAILED`] alasan `invalid_payload`).
//! 2. **Konsistensi**: riwayat status append-only permintaan wajib memuat transisi yang sesuai `kind`; selain itu job
//!    `failed` dengan security log alasan `kind_state_mismatch`.
//! 3. **Penerima** dihitung dari DB: pemilik akun selalu; HR aktif lain (akun `corporate_admin` aktif dengan keanggotaan
//!    aktif di perusahaan yang sama) hanya untuk `request_created`, `request_approved`, `request_executed`
//!    (KEPUTUSAN-994 sesudah koreksi, TD-263). Baris penerima dicatat `ON CONFLICT DO NOTHING`.
//! 4. **Pengiriman** per baris yang belum terkirim, pemilik lebih dulu: alamat dibaca dari Keycloak lewat pengikatan
//!    KEPUTUSAN-986 ([`BoundEmailReader`], satu anggaran panggilan per job), bukan dari `app.account.email`; token batal
//!    diterbitkan hanya untuk email pemilik `request_created` dan `request_approved` dengan masa berlaku per `kind`
//!    (KEPUTUSAN-1240); email diserahkan ke SES, lalu `sent_at` ditandai (at-least-once per penerima).
//! 5. **Hasil**: anggaran panggilan habis = job ditunda tanpa menghabiskan percobaan; kegagalan sementara (Keycloak, SES
//!    429/5xx, database) = `Retry`, penerima yang sudah terkirim tidak dikirim ulang; penolakan permanen = `failed`.
//!
//! Isi email (KEPUTUSAN-1241, -1242): teks biasa 7bit, header ASCII tanpa CR/LF; email ke HR lain tanpa tautan apa pun;
//! tanpa nomor, kode, password, kode pemulihan; isian pemohon (`requester_name_enc`, `note_enc`) tidak pernah dibuka.
//! Identitas rekan = nama akun dari DB atau email tersamar (KEPUTUSAN-919, -950). Teks adalah **draf netral** dari
//! ADR-032 butir 7.3 dan rancangan §10.1 UQ-1, menunggu persetujuan user (TD-390); production diblokir sampai itu.
//! Log hanya `kind`, jumlah, dan kode alasan; tanpa alamat, token, atau hash.

use super::recovery_corporate::mask_email;
use super::recovery_domain::{RecoveryStatus, RecoveryTimings};
use super::recovery_notice_repo::{self as notice_repo, NoticeFacts};
use super::recovery_service::{
    CancelToken, NOTICE_JOB_TYPE, NOTICE_KIND_KEY, NOTICE_REQUEST_KEY, issue_cancel_token,
};
use super::recovery_staff_repo as staff_repo;
use crate::modules::identity::api::{BoundEmailError, BoundEmailReader, recovery_accounts};
use foundation::{Clock, Sensitive, Uuid};
use platform_jobs::{
    Backoff, BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobPayload, JobType,
    WorkerConfig, WorkerId, defer, run_batch,
};
use sqlx::PgPool;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Nama event log (kontrak aturan peringatan TD-240, rancangan §11.2).
pub const LOG_SENT: &str = "corporate_recovery_notice_sent";
pub const LOG_FAILED: &str = "corporate_recovery_notice_failed";

/// Kelonggaran token batal email persetujuan sesudah masa tunggu (KEPUTUSAN-1240): `approval.created_at` + masa tunggu
/// + 48 jam.
pub const APPROVED_TOKEN_GRACE: time::Duration = time::Duration::hours(48);
/// Penundaan job saat anggaran panggilan Keycloak atau sisa sewa job habis.
const BUDGET_DEFER: time::Duration = time::Duration::seconds(5);

/// Jenis pemberitahuan pemulihan (daftar tertutup; sama dengan CHECK `ck_car_notice_delivery_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    /// Permintaan dibuat (`new`).
    Created,
    /// Disetujui Verifikator, masa tunggu dimulai (`approved`).
    Approved,
    /// Dieksekusi worker (`executed`).
    Executed,
    /// Ditolak (`rejected`).
    Rejected,
    /// Dibatalkan (`cancelled`).
    Cancelled,
    /// Kedaluwarsa (`expired`).
    Expired,
}

impl NoticeKind {
    /// Semua jenis.
    pub const ALL: [Self; 6] = [
        Self::Created,
        Self::Approved,
        Self::Executed,
        Self::Rejected,
        Self::Cancelled,
        Self::Expired,
    ];

    /// Nilai muatan job dan kolom `kind`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "request_created",
            Self::Approved => "request_approved",
            Self::Executed => "request_executed",
            Self::Rejected => "request_rejected",
            Self::Cancelled => "request_cancelled",
            Self::Expired => "request_expired",
        }
    }

    /// Jenis dari nilai muatan; `None` di luar daftar.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Status tujuan riwayat yang wajib ada untuk jenis ini (rancangan §4.3 butir 2).
    const fn status(self) -> RecoveryStatus {
        match self {
            Self::Created => RecoveryStatus::New,
            Self::Approved => RecoveryStatus::Approved,
            Self::Executed => RecoveryStatus::Executed,
            Self::Rejected => RecoveryStatus::Rejected,
            Self::Cancelled => RecoveryStatus::Cancelled,
            Self::Expired => RecoveryStatus::Expired,
        }
    }

    /// HR aktif lain ikut menerima (KEPUTUSAN-994 sesudah koreksi, TD-263): dibuat, disetujui, dieksekusi.
    pub const fn notifies_other_hr(self) -> bool {
        matches!(self, Self::Created | Self::Approved | Self::Executed)
    }

    /// Email pemilik memuat tautan "Bukan saya, batalkan" (rancangan §4.1): dibuat dan disetujui saja.
    pub const fn owner_cancel_link(self) -> bool {
        matches!(self, Self::Created | Self::Approved)
    }
}

/// Muatan job yang ditolak (kode statis untuk log dan `last_error`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidNoticePayload;

/// Muatan job: tepat `kind` (daftar tertutup) dan `request_id`; kunci tambahan atau nilai lain ditolak (rancangan §4.3
/// butir 1, H9).
pub fn parse_notice_payload(p: &JobPayload) -> Result<(NoticeKind, Uuid), InvalidNoticePayload> {
    if p.len() != 2 {
        return Err(InvalidNoticePayload);
    }
    let kind = p
        .code(NOTICE_KIND_KEY)
        .and_then(NoticeKind::parse)
        .ok_or(InvalidNoticePayload)?;
    let request = p.id(NOTICE_REQUEST_KEY).ok_or(InvalidNoticePayload)?;
    Ok((kind, request))
}

/// Masa berlaku token batal per jenis (KEPUTUSAN-1240): `request_created` sampai `request.created_at` + masa
/// kedaluwarsa permintaan; `request_approved` sampai `approval.created_at` + masa tunggu + 48 jam. Jenis lain dan
/// penerima selain pemilik tidak pernah mendapat token (`None`).
fn cancel_token_expiry(
    kind: NoticeKind,
    request_created_at: OffsetDateTime,
    approval_created_at: Option<OffsetDateTime>,
    timings: &RecoveryTimings,
) -> Option<OffsetDateTime> {
    match kind {
        NoticeKind::Created => request_created_at.checked_add(timings.expiry.try_into().ok()?),
        NoticeKind::Approved => approval_created_at?
            .checked_add(timings.waiting.try_into().ok()?)?
            .checked_add(APPROVED_TOKEN_GRACE),
        _ => None,
    }
}

/// URL dasar halaman batal `CORPORATE_RECOVERY_CANCEL_URL` (rancangan §4.3 butir 6; bentuk tautan KEPUTUSAN-1006:
/// `https://<host korporat>/bantuan-akses/batal#t=<token>`). Token hanya di fragmen. `https://` wajib di luar `local`.
#[derive(Clone, PartialEq, Eq)]
pub struct CancelUrl(String);

/// URL halaman batal tidak sah (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCancelUrl;

impl CancelUrl {
    /// Panjang maksimal.
    pub const MAX_LEN: usize = 200;

    /// Memvalidasi URL dasar: skema `https://` (`http://` hanya bila `allow_http`, yaitu `DEPLOY_ENV=local`), host tidak
    /// kosong tanpa `@`, ASCII tercetak tanpa query, fragmen, kutip, atau karakter yang dapat memecah teks email.
    pub fn parse(url: &str, allow_http: bool) -> Result<Self, InvalidCancelUrl> {
        let rest = match (url.strip_prefix("https://"), url.strip_prefix("http://")) {
            (Some(r), _) => r,
            (None, Some(r)) if allow_http => r,
            _ => return Err(InvalidCancelUrl),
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
            Err(InvalidCancelUrl)
        }
    }

    /// Tautan batal: URL dasar + `#t=<token>`.
    fn link(&self, token: &CancelToken) -> Sensitive<String> {
        Sensitive::new(format!("{}#t={}", self.0, token.expose()))
    }
}

impl fmt::Debug for CancelUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CancelUrl(..)")
    }
}

/// Penerima satu email.
#[derive(Clone, Copy)]
enum Audience<'a> {
    /// Pemilik akun yang dipulihkan.
    Owner,
    /// HR aktif lain di perusahaan yang sama; `colleague` = identitas pemilik yang aman ditampilkan.
    OtherHr { colleague: &'a str },
}

/// Satu email pemberitahuan yang sudah disusun. Isinya (termasuk tautan batal) tidak pernah ke `Debug` atau log.
pub struct RecoveryNoticeMessage {
    subject: &'static str,
    text: Sensitive<String>,
}

impl RecoveryNoticeMessage {
    /// Subjek (ASCII, konstanta).
    pub fn subject(&self) -> &str {
        self.subject
    }

    /// Badan teks biasa (ASCII, baris dipisah `\n`).
    pub fn text(&self) -> &str {
        self.text.expose()
    }
}

impl fmt::Debug for RecoveryNoticeMessage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryNoticeMessage(..)")
    }
}

/// Email tidak dapat disusun: tautan wajib tidak ada, tautan untuk penerima atau jenis yang tidak boleh, atau isi bukan
/// ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ComposeRefused;

/// Draf netral (KEPUTUSAN-1242, TD-390): subjek satu untuk semua jenis.
pub const NOTICE_SUBJECT: &str = "Pemulihan akses akun HR Ruang Sehat";
/// Peringatan penutup di setiap email (rancangan §10.1 UQ-1).
const NEVER_ASK: &str =
    "Petugas kami tidak akan pernah meminta kode, password, atau kode pemulihan Anda.";
/// Instruksi rekan (ADR-032 butir 7.3 J1).
const PEER_INSTRUCTION: [&str; 2] = [
    "Hubungi rekan Anda langsung lewat kanal yang Anda kenal (telepon atau pesan internal) dan",
    "pastikan ia sendiri yang mengajukan permintaan ini. Jangan konfirmasi hanya karena menerima email ini.",
];

/// Menyusun email per jenis dan penerima (draf netral, KEPUTUSAN-1242). Aturan tautan (rancangan §4.1, §4.2): pemilik
/// `request_created`/`request_approved` WAJIB bertautan; jenis lain dan HR lain DILARANG bertautan.
fn compose(
    kind: NoticeKind,
    audience: Audience<'_>,
    link: Option<&Sensitive<String>>,
) -> Result<RecoveryNoticeMessage, ComposeRefused> {
    let mut lines: Vec<String> = vec!["Halo,".to_owned(), String::new()];
    match audience {
        Audience::Owner => {
            if kind.owner_cancel_link() != link.is_some() {
                return Err(ComposeRefused);
            }
            let first = match kind {
                NoticeKind::Created => {
                    "Ada permintaan pemulihan akses untuk akun HR Ruang Sehat Anda."
                }
                NoticeKind::Approved => {
                    "Permintaan pemulihan akses untuk akun HR Ruang Sehat Anda telah disetujui dan akan dijalankan setelah masa tunggu berakhir."
                }
                NoticeKind::Executed => {
                    "Permintaan pemulihan akses untuk akun HR Ruang Sehat Anda telah dijalankan. Anda akan menerima email terpisah berisi tautan untuk mendaftarkan nomor WhatsApp baru."
                }
                NoticeKind::Rejected => {
                    "Permintaan pemulihan akses untuk akun HR Ruang Sehat Anda ditolak. Akun Anda tidak berubah."
                }
                NoticeKind::Cancelled => {
                    "Permintaan pemulihan akses untuk akun HR Ruang Sehat Anda dibatalkan. Akun Anda tidak berubah."
                }
                NoticeKind::Expired => {
                    "Permintaan pemulihan akses untuk akun HR Ruang Sehat Anda kedaluwarsa dan tidak diproses. Akun Anda tidak berubah."
                }
            };
            lines.push(first.to_owned());
            if let Some(link) = link {
                lines.push(String::new());
                lines.push(
                    "Bila bukan Anda yang mengajukan, buka tautan berikut untuk membatalkan:"
                        .to_owned(),
                );
                lines.push(link.expose().clone());
            }
        }
        Audience::OtherHr { colleague } => {
            if link.is_some() || !kind.notifies_other_hr() {
                return Err(ComposeRefused);
            }
            let first = match kind {
                NoticeKind::Created => {
                    format!(
                        "Ada permintaan pemulihan akses untuk akun HR rekan Anda di Ruang Sehat: {colleague}."
                    )
                }
                NoticeKind::Approved => format!(
                    "Permintaan pemulihan akses untuk akun HR rekan Anda di Ruang Sehat ({colleague}) telah disetujui dan akan dijalankan setelah masa tunggu berakhir."
                ),
                _ => format!(
                    "Permintaan pemulihan akses untuk akun HR rekan Anda di Ruang Sehat ({colleague}) telah dijalankan."
                ),
            };
            lines.push(first);
            if kind != NoticeKind::Executed {
                lines.push(String::new());
                lines.extend(PEER_INSTRUCTION.iter().map(|l| (*l).to_owned()));
            }
        }
    }
    lines.push(String::new());
    lines.push(NEVER_ASK.to_owned());
    lines.push(String::new());
    lines.push("Ruang Sehat".to_owned());
    let text = lines.join("\n");
    if !text.is_ascii() || text.contains('\r') {
        return Err(ComposeRefused);
    }
    Ok(RecoveryNoticeMessage {
        subject: NOTICE_SUBJECT,
        text: Sensitive::new(text),
    })
}

/// Identitas rekan yang aman untuk teks email ke HR lain (KEPUTUSAN-919, -950): nama akun bila hanya huruf ASCII, spasi,
/// `'`, `-`, `,`, dan titik yang diikuti spasi atau akhir (singkatan), 1-100 karakter; selain itu email tersamar
/// (`huruf pertama***@domain`) bila ASCII tercetak tanpa garis miring dan titik dua; selain itu `***`. Aturan ini
/// mencegah nama akun menjadi tautan atau skema URL di email yang dijanjikan tanpa tautan (rancangan §4.2).
fn colleague_display(full_name: Option<&str>, email: &str) -> String {
    let name = full_name
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let bytes = name.as_bytes();
    let name_ok = (1..=100).contains(&name.len())
        && bytes.iter().enumerate().all(|(i, b)| match b {
            b'.' => bytes.get(i + 1).is_none_or(|n| *n == b' '),
            _ => b.is_ascii_alphabetic() || matches!(b, b' ' | b'\'' | b'-' | b','),
        });
    if name_ok {
        return name;
    }
    let masked = mask_email(email);
    if masked.len() <= 120
        && masked
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'/' | b':' | b'<' | b'>' | b'"'))
    {
        masked
    } else {
        "***".to_owned()
    }
}

/// Pesan MIME teks biasa (7bit, CRLF) untuk SES `SendEmail` Raw; `None` bila header atau badan tidak aman.
pub fn notice_mime(
    from: &str,
    to: &str,
    date_rfc2822: &str,
    message: &RecoveryNoticeMessage,
) -> Option<Vec<u8>> {
    let header_ok = |s: &str| s.is_ascii() && !s.contains(['\r', '\n']);
    if !(header_ok(from) && header_ok(to) && header_ok(date_rfc2822) && header_ok(message.subject))
        || !message.text().is_ascii()
        || message.text().contains('\r')
    {
        return None;
    }
    let mut m = String::new();
    m.push_str(&format!("From: {from}\r\n"));
    m.push_str(&format!("To: <{to}>\r\n"));
    m.push_str(&format!("Subject: {}\r\n", message.subject));
    m.push_str(&format!("Date: {date_rfc2822}\r\n"));
    m.push_str("MIME-Version: 1.0\r\n");
    m.push_str("Content-Type: text/plain; charset=UTF-8\r\n");
    m.push_str("Content-Transfer-Encoding: 7bit\r\n\r\n");
    for line in message.text().split('\n') {
        m.push_str(line);
        m.push_str("\r\n");
    }
    Some(m.into_bytes())
}

/// Kegagalan penyerahan email pemberitahuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeMailError {
    /// Dapat dicoba ulang (jaringan, SES 429/5xx, kredensial).
    Temporary,
    /// Ditolak permanen (SES 4xx lain, alamat atau pesan tidak sah).
    Permanent,
}

/// Future pengiriman.
pub type NoticeMailFuture<'a> =
    Pin<Box<dyn Future<Output = Result<(), NoticeMailError>> + Send + 'a>>;

/// Penyerahan satu email pemberitahuan ke penyedia. Produksi: [`ProviderRecoveryNoticeMailer`]; test memakai tiruan.
pub trait RecoveryNoticeMailer: Send + Sync {
    /// Mengirim `message` ke `to`.
    fn send<'a>(
        &'a self,
        to: &'a Sensitive<String>,
        message: &'a RecoveryNoticeMessage,
    ) -> NoticeMailFuture<'a>;
}

/// Pengirim lewat penyedia email yang dipilih konfigurasi (`EMAIL_PROVIDER`): SES v2 (ADR-026 butir 7) atau SMTP
/// kotak surat (CR-059); pola `identity/notice.rs`.
pub struct ProviderRecoveryNoticeMailer {
    sender: email_relay::ProviderSender,
    from_address: String,
    from_header: String,
    clock: Arc<dyn Clock>,
}

impl ProviderRecoveryNoticeMailer {
    /// `from_address` = alamat pengirim (`NOTICE_EMAIL_FROM`); `from_header` = nilai header `From`.
    pub fn new(
        sender: email_relay::ProviderSender,
        from_address: String,
        from_header: String,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            sender,
            from_address,
            from_header,
            clock,
        }
    }
}

impl RecoveryNoticeMailer for ProviderRecoveryNoticeMailer {
    fn send<'a>(
        &'a self,
        to: &'a Sensitive<String>,
        message: &'a RecoveryNoticeMessage,
    ) -> NoticeMailFuture<'a> {
        Box::pin(async move {
            let now = self.clock.now();
            let date = now
                .format(&time::format_description::well_known::Rfc2822)
                .map_err(|_| NoticeMailError::Permanent)?;
            let raw = notice_mime(&self.from_header, to.expose(), &date, message)
                .ok_or(NoticeMailError::Permanent)?;
            let email = email_relay::OutboundMessage {
                from: self.from_address.clone(),
                to: to.expose().clone(),
                raw,
            };
            match email_relay::MailSender::send(&self.sender, &email).await {
                email_relay::SendOutcome::Accepted(_) => Ok(()),
                email_relay::SendOutcome::Temporary { .. } => Err(NoticeMailError::Temporary),
                email_relay::SendOutcome::Permanent { .. } => Err(NoticeMailError::Permanent),
            }
        })
    }
}

/// Pengaturan pekerja pemberitahuan pemulihan.
#[derive(Debug, Clone)]
pub struct RecoveryNoticeSettings {
    /// Nilai waktu pemulihan (masa berlaku token batal, KEPUTUSAN-1240).
    pub timings: RecoveryTimings,
    /// `CORPORATE_RECOVERY_CANCEL_URL`.
    pub cancel_url: CancelUrl,
    /// Jeda antar-putaran saat antrean kosong.
    pub poll_interval: Duration,
    /// Masa sewa job.
    pub lease: time::Duration,
    /// Jeda dasar dan maksimal percobaan ulang.
    pub backoff: (time::Duration, time::Duration),
}

impl RecoveryNoticeSettings {
    /// Bawaan: putaran 5 detik, sewa 5 menit (alamat Keycloak per penerima + SES), backoff 30 detik sampai 30 menit.
    pub fn new(timings: RecoveryTimings, cancel_url: CancelUrl) -> Self {
        Self {
            timings,
            cancel_url,
            poll_interval: Duration::from_secs(5),
            lease: time::Duration::minutes(5),
            backoff: (time::Duration::seconds(30), time::Duration::minutes(30)),
        }
    }
}

/// Handler job `corporate_recovery_notice`.
pub struct RecoveryNoticeJobs {
    pool: PgPool,
    mailer: Arc<dyn RecoveryNoticeMailer>,
    addresses: Arc<dyn BoundEmailReader>,
    clock: Arc<dyn Clock>,
    settings: RecoveryNoticeSettings,
    cfg: WorkerConfig,
}

impl fmt::Debug for RecoveryNoticeJobs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RecoveryNoticeJobs")
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

/// Ringkasan pengiriman satu job.
#[derive(Debug, Default)]
struct Tally {
    recipients: usize,
    sent: usize,
    temporary: usize,
    permanent: usize,
    owner_unsent: bool,
    budget: bool,
    reason: Option<&'static str>,
}

impl Tally {
    fn fail_temporary(&mut self, owner: bool, reason: &'static str) {
        self.temporary += 1;
        self.owner_unsent |= owner;
        self.reason.get_or_insert(reason);
    }

    fn fail_permanent(&mut self, owner: bool, reason: &'static str) {
        self.permanent += 1;
        self.owner_unsent |= owner;
        self.reason.get_or_insert(reason);
    }
}

fn job_code(s: &str) -> ErrorCode {
    ErrorCode::or_invalid(s)
}

/// Penolakan job yang relevan keamanan (muatan atau konsistensi): job `failed`, security log tanpa isi.
fn refuse(kind: Option<NoticeKind>, reason: &'static str) -> JobOutcome {
    tracing::warn!(
        kind = kind.map_or("-", NoticeKind::as_str),
        reason,
        security_relevant = true,
        "{}",
        LOG_FAILED
    );
    JobOutcome::Fail(job_code(reason))
}

impl RecoveryNoticeJobs {
    /// Handler dengan pengirim email dan pembaca alamat Keycloak.
    pub fn new(
        pool: PgPool,
        mailer: Arc<dyn RecoveryNoticeMailer>,
        addresses: Arc<dyn BoundEmailReader>,
        clock: Arc<dyn Clock>,
        settings: RecoveryNoticeSettings,
    ) -> Result<Self, JobError> {
        let cfg = WorkerConfig::new(
            WorkerId::new("corporate_recovery_notice_worker")?,
            Self::job_types()?,
            10,
            settings.lease,
            Backoff::new(settings.backoff.0, settings.backoff.1)?,
        )?;
        Ok(Self {
            pool,
            mailer,
            addresses,
            clock,
            settings,
            cfg,
        })
    }

    /// Jenis job yang ditangani.
    pub fn job_types() -> Result<Vec<JobType>, JobError> {
        Ok(vec![JobType::new(NOTICE_JOB_TYPE)?])
    }

    /// Satu putaran (dipakai test dan perulangan pekerja).
    pub async fn round(&self) -> Result<BatchReport, JobError> {
        run_batch(&self.pool, &self.cfg, self.clock.as_ref(), |job| {
            self.handle(job)
        })
        .await
    }

    /// Menjalankan satu job yang sudah diambil.
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        if job.job_type().as_str() != NOTICE_JOB_TYPE {
            return refuse(None, "invalid_payload");
        }
        let Ok(payload) = job.payload() else {
            return refuse(None, "invalid_payload");
        };
        let Ok((kind, request_id)) = parse_notice_payload(&payload) else {
            return refuse(None, "invalid_payload");
        };
        let facts =
            match notice_repo::notice_facts(&self.pool, request_id, kind.status().as_str()).await {
                Ok(Some(f)) if f.has_transition => f,
                Ok(_) => return refuse(Some(kind), "kind_state_mismatch"),
                Err(_) => return JobOutcome::Retry(job_code("database")),
            };
        let (recipients, colleague) = match self.recipients(kind, &facts).await {
            Ok(r) => r,
            Err(()) => return JobOutcome::Retry(job_code("database")),
        };
        if notice_repo::insert_recipients(&self.pool, request_id, kind.as_str(), &recipients)
            .await
            .is_err()
        {
            return JobOutcome::Retry(job_code("database"));
        }
        let pending =
            match notice_repo::pending_deliveries(&self.pool, request_id, kind.as_str()).await {
                Ok(p) => p,
                Err(_) => return JobOutcome::Retry(job_code("database")),
            };
        // Pemilik lebih dulu (prasyarat eksekusi), lalu HR lain yang masih termasuk penerima saat ini.
        let owner = facts.hr_account_id;
        let mut order: Vec<_> = pending
            .into_iter()
            .filter(|d| recipients.contains(&d.recipient_account_id))
            .collect();
        order.sort_by_key(|d| d.recipient_account_id != owner);
        let mut tally = Tally {
            recipients: recipients.len(),
            ..Tally::default()
        };
        let scope = self.addresses.for_job(Some(job.lease().locked_until()));
        for d in &order {
            let is_owner = d.recipient_account_id == owner;
            let to = match scope.email(d.recipient_account_id).await {
                Ok(e) => e,
                Err(BoundEmailError::CallBudget) => {
                    tally.budget = true;
                    break;
                }
                Err(BoundEmailError::Unavailable) => {
                    tally.fail_temporary(is_owner, "address_unavailable");
                    continue;
                }
                // Pengikatan gagal atau pengguna Keycloak tanpa email: dicoba ulang (rancangan §4.1); pemilik yang belum
                // terkirim menahan eksekusi (`owner_notice_unsent`).
                Err(BoundEmailError::NotBound | BoundEmailError::Missing) => {
                    tally.fail_temporary(is_owner, "address_not_bound");
                    continue;
                }
            };
            let audience = if is_owner {
                Audience::Owner
            } else {
                Audience::OtherHr {
                    colleague: &colleague,
                }
            };
            let link = if is_owner && kind.owner_cancel_link() {
                match self.cancel_link(kind, request_id, &facts).await {
                    Ok(l) => Some(l),
                    Err(LinkError::WindowClosed) => {
                        tally.fail_permanent(is_owner, "cancel_window_closed");
                        continue;
                    }
                    Err(LinkError::Database) => {
                        tally.fail_temporary(is_owner, "database");
                        continue;
                    }
                }
            } else {
                None
            };
            let Ok(message) = compose(kind, audience, link.as_ref()) else {
                tally.fail_permanent(is_owner, "compose_refused");
                continue;
            };
            match self.mailer.send(&to, &message).await {
                Ok(()) => {}
                Err(NoticeMailError::Temporary) => {
                    tally.fail_temporary(is_owner, "mail_temporary");
                    continue;
                }
                Err(NoticeMailError::Permanent) => {
                    tally.fail_permanent(is_owner, "mail_rejected");
                    continue;
                }
            }
            // Terkirim tetapi penanda gagal ditulis: dicoba ulang dan dapat terkirim dua kali (at-least-once).
            if notice_repo::mark_sent(&self.pool, d.id).await.is_err() {
                tally.fail_temporary(is_owner, "database");
                continue;
            }
            tally.sent += 1;
        }
        drop(scope);
        self.finish(&job, kind, request_id, &tally).await
    }

    async fn finish(
        &self,
        job: &ClaimedJob,
        kind: NoticeKind,
        request_id: Uuid,
        t: &Tally,
    ) -> JobOutcome {
        let unsent = t.temporary + t.permanent;
        if t.sent > 0 {
            tracing::info!(
                kind = kind.as_str(),
                request_id = %request_id,
                recipients = t.recipients,
                sent = t.sent,
                "{}",
                LOG_SENT
            );
        }
        if unsent > 0 {
            tracing::warn!(
                kind = kind.as_str(),
                request_id = %request_id,
                recipients = t.recipients,
                temporary = t.temporary,
                permanent = t.permanent,
                owner_unsent = t.owner_unsent,
                reason = t.reason.unwrap_or("-"),
                "{}",
                LOG_FAILED
            );
        }
        if t.budget {
            let run_at = self.clock.now() + BUDGET_DEFER;
            return match defer(&self.pool, job.lease(), run_at, self.clock.as_ref()).await {
                Ok(o) => JobOutcome::Deferred(o),
                Err(_) => JobOutcome::Retry(job_code("idp_call_budget")),
            };
        }
        if t.temporary > 0 {
            return JobOutcome::Retry(job_code(t.reason.unwrap_or("notice_temporary")));
        }
        if t.permanent > 0 {
            return JobOutcome::Fail(job_code(t.reason.unwrap_or("notice_rejected")));
        }
        JobOutcome::Succeeded
    }

    /// Penerima `kind` (rancangan §4.1, §4.3 butir 3): pemilik selalu; HR aktif lain (akun `corporate_admin` aktif dengan
    /// keanggotaan aktif perusahaan yang sama) hanya untuk jenis yang memberi tahu HR lain. Mengembalikan juga identitas
    /// pemilik untuk teks email HR lain.
    async fn recipients(
        &self,
        kind: NoticeKind,
        facts: &NoticeFacts,
    ) -> Result<(Vec<Uuid>, String), ()> {
        let owner = facts.hr_account_id;
        let mut conn = self.pool.acquire().await.map_err(|_| ())?;
        let mut ids = vec![owner];
        if kind.notifies_other_hr() {
            ids.extend(
                staff_repo::member_accounts(&mut conn, facts.corporate_client_id, owner)
                    .await
                    .map_err(|_| ())?,
            );
        }
        let accounts = recovery_accounts(&mut conn, &ids).await.map_err(|_| ())?;
        let colleague = accounts
            .iter()
            .find(|a| a.id == owner)
            .map(|a| {
                colleague_display(
                    a.full_name.as_ref().map(|n| n.expose().as_str()),
                    a.email.expose(),
                )
            })
            .unwrap_or_else(|| "***".to_owned());
        let mut recipients = vec![owner];
        recipients.extend(
            accounts
                .iter()
                .filter(|a| a.id != owner && a.active && a.account_type == "corporate_admin")
                .map(|a| a.id),
        );
        Ok((recipients, colleague))
    }

    /// Token batal untuk email pemilik (KEPUTUSAN-1240), diterbitkan di transaksi singkat sendiri sebelum dikirim.
    async fn cancel_link(
        &self,
        kind: NoticeKind,
        request_id: Uuid,
        facts: &NoticeFacts,
    ) -> Result<Sensitive<String>, LinkError> {
        let now = self.clock.now();
        let expires = cancel_token_expiry(
            kind,
            facts.request_created_at,
            facts.approval_created_at,
            &self.settings.timings,
        )
        .filter(|e| *e > now)
        .ok_or(LinkError::WindowClosed)?;
        let mut tx = self.pool.begin().await.map_err(|_| LinkError::Database)?;
        let token = issue_cancel_token(&mut tx, request_id, now, expires)
            .await
            .map_err(|_| LinkError::Database)?;
        tx.commit().await.map_err(|_| LinkError::Database)?;
        Ok(self.settings.cancel_url.link(&token))
    }

    /// Jeda antar-putaran saat antrean kosong.
    pub fn poll_interval(&self) -> Duration {
        self.settings.poll_interval
    }
}

/// Galat pembuatan tautan batal.
enum LinkError {
    /// Masa berlaku token per jenis sudah lewat (gagal-tertutup: email pemilik tidak dikirim tanpa tautan).
    WindowClosed,
    Database,
}

/// Perulangan pekerja pemberitahuan sampai proses berhenti. Galat putaran hanya dicatat.
pub async fn run_recovery_notice_jobs(jobs: Arc<RecoveryNoticeJobs>) {
    tracing::info!("corporate_recovery_notice_worker_starting");
    loop {
        match jobs.round().await {
            Ok(r) if r.claimed > 0 => continue,
            Ok(_) => {}
            Err(_) => tracing::warn!("corporate_recovery_notice_round_failed"),
        }
        tokio::time::sleep(jobs.poll_interval()).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn payload(pairs: &[(&str, &str)], id: Option<Uuid>) -> JobPayload {
        let mut p = JobPayload::new();
        for (k, v) in pairs {
            p = p.with_code(k, v).unwrap();
        }
        if let Some(id) = id {
            p = p.with_id(NOTICE_REQUEST_KEY, id).unwrap();
        }
        p
    }

    // trace: rancangan §4.3 butir 1, §9 B8a H9 (NEGATIF): muatan wajib tepat `kind` daftar tertutup + `request_id`
    #[test]
    fn payload_requires_exactly_a_known_kind_and_a_request_id() {
        let id = foundation::new_id();
        for k in NoticeKind::ALL {
            assert_eq!(
                parse_notice_payload(&payload(&[(NOTICE_KIND_KEY, k.as_str())], Some(id))),
                Ok((k, id))
            );
        }
        assert!(
            parse_notice_payload(&payload(&[(NOTICE_KIND_KEY, "request_hacked")], Some(id)))
                .is_err()
        );
        assert!(
            parse_notice_payload(&payload(
                &[(NOTICE_KIND_KEY, "request_closed_abuse")],
                Some(id)
            ))
            .is_err()
        );
        assert!(
            parse_notice_payload(&payload(&[(NOTICE_KIND_KEY, "request_created")], None)).is_err()
        );
        assert!(parse_notice_payload(&payload(&[], Some(id))).is_err());
        assert!(
            parse_notice_payload(&payload(
                &[(NOTICE_KIND_KEY, "request_created"), ("redirect", "x")],
                Some(id)
            ))
            .is_err(),
            "kunci tambahan"
        );
        let swapped = JobPayload::new()
            .with_id(NOTICE_KIND_KEY, id)
            .unwrap()
            .with_id(NOTICE_REQUEST_KEY, id)
            .unwrap();
        assert!(parse_notice_payload(&swapped).is_err(), "kind bukan kode");
    }

    // trace: KEPUTUSAN-994 (dikoreksi), TD-263, rancangan §4.1: HR lain menerima dibuat/disetujui/dieksekusi; tautan
    // batal hanya pemilik dibuat/disetujui; status riwayat per jenis
    #[test]
    fn kind_matrix_follows_the_corrected_recipient_decision() {
        let other: Vec<_> = NoticeKind::ALL
            .into_iter()
            .filter(|k| k.notifies_other_hr())
            .map(NoticeKind::as_str)
            .collect();
        assert_eq!(
            other,
            ["request_created", "request_approved", "request_executed"]
        );
        let linked: Vec<_> = NoticeKind::ALL
            .into_iter()
            .filter(|k| k.owner_cancel_link())
            .map(NoticeKind::as_str)
            .collect();
        assert_eq!(linked, ["request_created", "request_approved"]);
        let statuses: Vec<_> = NoticeKind::ALL
            .into_iter()
            .map(|k| k.status().as_str())
            .collect();
        assert_eq!(
            statuses,
            [
                "new",
                "approved",
                "executed",
                "rejected",
                "cancelled",
                "expired"
            ]
        );
    }

    // trace: KEPUTUSAN-1240 (NEGATIF): token per jenis; jenis lain tidak pernah mendapat token
    #[test]
    fn cancel_token_expiry_is_per_kind_and_refused_for_other_kinds() {
        let created = datetime!(2027-03-01 10:00 UTC);
        let approved = datetime!(2027-03-03 09:00 UTC);
        let t = RecoveryTimings::MINIMUM;
        assert_eq!(
            cancel_token_expiry(NoticeKind::Created, created, Some(approved), &t),
            Some(created + time::Duration::days(7))
        );
        assert_eq!(
            cancel_token_expiry(NoticeKind::Approved, created, Some(approved), &t),
            Some(approved + time::Duration::hours(24 + 48))
        );
        assert_eq!(
            cancel_token_expiry(NoticeKind::Approved, created, None, &t),
            None,
            "disetujui tanpa persetujuan"
        );
        for k in [
            NoticeKind::Executed,
            NoticeKind::Rejected,
            NoticeKind::Cancelled,
            NoticeKind::Expired,
        ] {
            assert_eq!(
                cancel_token_expiry(k, created, Some(approved), &t),
                None,
                "{}",
                k.as_str()
            );
        }
    }

    // trace: rancangan §4.3 butir 6, §9 B8b (NEGATIF): `http://` hanya di local; query/fragmen/kutip ditolak
    #[test]
    fn cancel_url_requires_https_outside_local_and_no_query_or_fragment() {
        let base = "https://korporat.example/bantuan-akses/batal";
        assert!(CancelUrl::parse(base, false).is_ok());
        assert!(CancelUrl::parse("http://localhost:3002/bantuan-akses/batal", true).is_ok());
        for bad in [
            "http://korporat.example/bantuan-akses/batal",
            "https://korporat.example/batal?x=1",
            "https://korporat.example/batal#t=a",
            "https://user@korporat.example/batal",
            "https:///batal",
            "https://korporat.example/ba tal",
            "https://korporat.example/\"batal",
            "javascript:alert(1)",
            "",
        ] {
            assert!(CancelUrl::parse(bad, false).is_err(), "{bad}");
        }
        assert!(CancelUrl::parse(&format!("{base}/{}", "a".repeat(200)), false).is_err());
        assert!(!format!("{:?}", CancelUrl::parse(base, false).unwrap()).contains("korporat"));
    }

    fn link() -> Sensitive<String> {
        Sensitive::new("https://korporat.example/bantuan-akses/batal#t=TOKENUJI".to_owned())
    }

    // trace: rancangan §4.1, §4.2, §9 B8b (NEGATIF): pemilik dibuat/disetujui wajib bertautan fragmen; jenis lain dan HR
    // lain tanpa tautan apa pun; teks ASCII tanpa kode/nomor/password
    #[test]
    fn compose_enforces_the_link_rules_and_plain_ascii() {
        for k in NoticeKind::ALL {
            let owner = if k.owner_cancel_link() {
                assert!(compose(k, Audience::Owner, None).is_err(), "{}", k.as_str());
                compose(k, Audience::Owner, Some(&link())).unwrap()
            } else {
                assert!(
                    compose(k, Audience::Owner, Some(&link())).is_err(),
                    "{}",
                    k.as_str()
                );
                compose(k, Audience::Owner, None).unwrap()
            };
            assert_eq!(owner.subject(), NOTICE_SUBJECT);
            assert!(owner.text().is_ascii());
            assert_eq!(
                owner.text().contains("#t=TOKENUJI"),
                k.owner_cancel_link(),
                "{}",
                k.as_str()
            );
            assert!(owner.text().contains(NEVER_ASK));
            let other = Audience::OtherHr {
                colleague: "Rina Wati",
            };
            assert!(
                compose(k, other, Some(&link())).is_err(),
                "HR lain bertautan"
            );
            match compose(k, other, None) {
                Ok(m) => {
                    assert!(k.notifies_other_hr(), "{}", k.as_str());
                    assert!(m.text().contains("Rina Wati"));
                    assert!(!m.text().contains("http"), "HR lain tanpa tautan");
                }
                Err(_) => assert!(!k.notifies_other_hr(), "{}", k.as_str()),
            }
            assert!(!format!("{owner:?}").contains("TOKENUJI"));
        }
    }

    // trace: KEPUTUSAN-919, -950, rancangan §4.2, §9 B8b (NEGATIF): identitas rekan dari akun DB tanpa tautan, skema URL,
    // atau CR/LF; selain itu email tersamar
    #[test]
    fn colleague_display_never_yields_links_or_header_breaks() {
        assert_eq!(
            colleague_display(Some("  Rina   Wati "), "rina@pt.example"),
            "Rina Wati"
        );
        assert_eq!(
            colleague_display(Some("Moh. Rizki"), "r@pt.example"),
            "Moh. Rizki"
        );
        assert_eq!(
            colleague_display(Some("Siti Nur'aini"), "s@pt.example"),
            "Siti Nur'aini"
        );
        for bad in [
            "evil.com",
            "Klik https://evil.example",
            "Rina\r\nBcc: x@evil.example",
            "José",
            "www.evil.example",
            "<a href=x>",
        ] {
            let shown = colleague_display(Some(bad), "rina@pt.example");
            assert_eq!(shown, "r***@pt.example", "{bad}");
        }
        assert_eq!(
            colleague_display(None, "rina@pt.example"),
            "r***@pt.example"
        );
        assert_eq!(colleague_display(None, "x@evil.example/https:"), "***");
    }

    // trace: KEPUTUSAN-1241 (NEGATIF): MIME teks biasa 7bit, tanpa injeksi header
    #[test]
    fn mime_is_plain_7bit_and_refuses_header_injection() {
        let m = compose(NoticeKind::Created, Audience::Owner, Some(&link())).unwrap();
        let raw = notice_mime(
            "Ruang Sehat <noreply@example.com>",
            "hr@pt.example",
            "Sat, 06 Dec 2026 00:00:00 +0000",
            &m,
        )
        .unwrap();
        let text = String::from_utf8(raw).unwrap();
        assert!(text.contains("To: <hr@pt.example>\r\n"));
        assert!(text.contains("Content-Transfer-Encoding: 7bit\r\n"));
        assert!(text.contains("#t=TOKENUJI\r\n"));
        assert!(
            notice_mime(
                "a@example.com",
                "x@example.com\r\nBcc: y@example.com",
                "d",
                &m
            )
            .is_none()
        );
    }

    #[test]
    fn log_names_and_job_codes_are_stable() {
        assert_eq!(LOG_SENT, "corporate_recovery_notice_sent");
        assert_eq!(LOG_FAILED, "corporate_recovery_notice_failed");
        for c in [
            "invalid_payload",
            "kind_state_mismatch",
            "database",
            "address_unavailable",
            "address_not_bound",
            "cancel_window_closed",
            "compose_refused",
            "mail_temporary",
            "mail_rejected",
            "idp_call_budget",
        ] {
            assert!(ErrorCode::new(c).is_ok(), "{c}");
        }
    }
}
