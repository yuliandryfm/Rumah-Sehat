//! Use case pemulihan akses HR korporat lewat tiket, bagian publik (A32-T13a; ADR-032 butir 7.3 dan 12;
//! KEPUTUSAN-900–920): pengajuan tanpa login dan pembatalan "Bukan saya, batalkan" dengan token, ditambah
//! [`issue_cancel_token`] untuk penyusun email pemberitahuan (A32-T14). Aturan inti:
//!
//! - **Anti-enumerasi (KEPUTUSAN-915)**: jawaban pengajuan selalu sama (`Ok(())` → 202) untuk email tak dikenal,
//!   akun tidak memenuhi syarat, kuota habis, permintaan terbuka, dan galat sesudah percabangan. DEK dibuat lewat
//!   Transit SEBELUM pencarian akun, sehingga jalur "tidak dikenal" juga memanggil Transit; handler menahan semua
//!   jawaban (termasuk galat) sampai waktu minimum yang sama.
//! - **Flag (KEPUTUSAN-914)**: `CORPORATE_RECOVERY_ENABLED` mati = pengajuan baru `404` `3001` (fitur belum
//!   tersedia, bukan gangguan); pembatalan tetap aktif.
//! - **Kuota (rancangan R2.0)**: satu terbuka per akun (indeks unik), tiga per 30 hari per akun (tanpa
//!   `closed_abuse` dan pembatalan pemilik), tiga terbuka per perusahaan (dihitung sesudah kunci baris perusahaan).
//! - **Enkripsi (KEPUTUSAN-903)**: nama dan keterangan pemohon dienkripsi DEK wadah `corporate_access_recovery`
//!   milik permintaan, AAD = ID permintaan + konteks kolom.
//! - **Audit (ADR-005)**: E-04 tanpa email, nama, keterangan, token, atau hash token; hanya kode kanal dan alasan.
//! - **Token (ADR-032 butir 12.7)**: 256 bit acak, hanya SHA-256 disimpan, sekali pakai di DB; token tidak
//!   dikenal, bekas, kedaluwarsa, atau permintaan sudah final dijawab `NotFound` seragam (permintaan final: token
//!   tidak ditandai terpakai, transaksi dibatalkan).
//! - **Batas laju (KEPUTUSAN-936)**: pengajuan per sumber 10 dan global 60 per menit (risiko sisa: penyerang dapat
//!   menghabiskan anggaran global formulir publik; kanal petugas A32-T13b memakai pembatas sendiri). Pembatalan
//!   per sumber 20 per menit untuk semua permintaan, sedangkan anggaran global 120 per menit hanya dihitung dari
//!   token yang GAGAL, sehingga banjir token palsu tidak menolak pemilik yang memegang token sah.
//! - **Nama event log stabil (KEPUTUSAN-939, TD-240)**: [`LOG_PUBLIC_ERROR`], [`LOG_REFUSAL_AUDIT_FAILED`],
//!   [`LOG_CRYPTO_FAILED`], [`LOG_OWNER_CANCELLED`], ditambah `corporate_recovery_public_failed` (handler) dan
//!   `rate_limited` (security log) untuk aturan peringatan.

use super::recovery_domain::{
    ACCOUNT_WINDOW, Actor as FlowActor, Channel, NAME_MAX_CHARS, NOTE_MAX_CHARS, OPEN_PER_COMPANY,
    REQUESTS_PER_ACCOUNT_WINDOW, ReasonCode, RecoveryRules, RecoveryStatus, RecoveryTimings,
    normalize_text,
};
use super::recovery_repo::{
    self as repo, EventDetails, Evidence, NewRequest, RecoveryStatusStore, RepoError,
};
use crate::modules::identity::api::{corporate_hr_account_by_email, normalize_hr_email};
use crate::rate_limit::{RateBudget, RateLimiter};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, in_audited_tx,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use crypto::{
    Container, ContainerType, CryptoError, DataKeyring, EncryptionContext, NewDataKey, SecretBytes,
    fill_random, insert_data_key, secret_bytes, sha256,
};
use envelope::{ApiError, FieldError, ResponseCode, codes};
use foundation::{Clock, CorrelationId, Sensitive, Uuid, new_id};
use platform_jobs::{DedupeKey, JobPayload, JobType, MaxAttempts, NewJob, enqueue};
use sqlx::{PgConnection, PgPool};
use status_flow::TransitionError;
use std::fmt;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Jenis job pemberitahuan pemulihan (KEPUTUSAN-909); penanganannya milik A32-T14 (TD-242).
pub const NOTICE_JOB_TYPE: &str = "corporate_recovery_notice";
/// Kunci payload job pemberitahuan.
pub const NOTICE_KIND_KEY: &str = "kind";
pub const NOTICE_REQUEST_KEY: &str = "request_id";
const NOTICE_MAX_ATTEMPTS: i16 = 8;
const NOTICE_DEDUPE_PURPOSE: &str = "car_notice_created";
/// Kunci dedupe job eksekusi pemulihan (masa tunggu sejak persetujuan, KEPUTUSAN-908): satu job per permintaan,
/// dijadwalkan saat disetujui dan dibatalkan saat permintaan dibatalkan.
pub(super) const EXECUTE_DEDUPE_PURPOSE: &str = "car_execute";

/// Panjang token pembatalan (byte acak) dan bentuk base64url tanpa padding (43 karakter).
const TOKEN_BYTES: usize = 32;
pub(super) const TOKEN_CHARS: usize = 43;

/// Alasan riwayat status pembatalan oleh pemilik lewat token (tidak dihitung kuota).
pub(super) const OWNER_TOKEN_REASON: &str = "owner_token";

/// Nama event log (pesan `tracing`) yang dipakai aturan peringatan TD-240; jangan diganti tanpa memperbarui TD-240.
/// Galat sesudah percabangan akun pada pengajuan publik (jawaban tetap 202, rancangan R2.3).
pub const LOG_PUBLIC_ERROR: &str = "corporate_recovery_public_error";
/// E-04 penolakan pengajuan gagal ditulis sesudah percobaan ulang.
pub const LOG_REFUSAL_AUDIT_FAILED: &str = "corporate_recovery_refusal_audit_failed";
/// Transit/OpenBao gagal membuat DEK atau mengenkripsi (jawaban 503).
pub const LOG_CRYPTO_FAILED: &str = "corporate_recovery_crypto_failed";
/// Pemilik membatalkan lewat token "Bukan saya, batalkan" (rancangan F18: tanda selidiki).
pub const LOG_OWNER_CANCELLED: &str = "corporate_recovery_owner_cancelled";

const REQUEST_CREATED_ACTION: &str = "corporate_access_recovery_requested";
const REQUEST_REJECTED_ACTION: &str = "corporate_access_recovery_request_refused";
pub(super) const REQUEST_CANCELLED_ACTION: &str = "corporate_access_recovery_cancelled";

/// Objek event: satu permintaan pemulihan; hanya field kode (ADR-005).
pub(super) static REQUEST_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_access_recovery_request",
    &[
        FieldRule::value("channel"),
        FieldRule::value("reason_code"),
        FieldRule::value("response"),
        FieldRule::value("status"),
    ],
);
/// Objek event penolakan pengajuan publik: percobaan (ID acak baru), tanpa field.
static ATTEMPT_POLICY: ObjectPolicy =
    ObjectPolicy::non_clinical("corporate_access_recovery_attempt", &[]);

/// Dependensi pemulihan akses HR (dipasang lewat `AppState::with_corporate_recovery`; tanpa pemasangan endpoint
/// menjawab `503`).
pub struct CorporateRecoveryServices {
    pub(super) keyring: Arc<dyn DataKeyring>,
    pub(super) enabled: bool,
    pub(super) timings: RecoveryTimings,
    pub(super) submit_limiter: RateLimiter,
    /// Pembatalan: anggaran per sumber saja, dihitung untuk setiap permintaan.
    pub(super) cancel_limiter: RateLimiter,
    /// Pembatalan: anggaran global, hanya dihitung untuk token yang gagal (KEPUTUSAN-936).
    pub(super) cancel_failure_limiter: RateLimiter,
    /// Petugas backoffice: per akun staf, untuk pencatatan permintaan dan verifikasi (KEPUTUSAN-953).
    pub(super) staff_limiter: RateLimiter<Uuid>,
    pub(super) min_response: Duration,
}

/// Anggaran pembatalan bawaan: per sumber untuk semua permintaan, global untuk token gagal.
const CANCEL_BUDGET: RateBudget = RateBudget {
    per_source: 20,
    global: 120,
};

/// Anggaran petugas per akun staf (angka teknis, KEPUTUSAN-953).
const STAFF_BUDGET: RateBudget = RateBudget {
    per_source: 20,
    global: 300,
};

/// Memisahkan anggaran pembatalan: `per_source` berlaku untuk semua permintaan (tanpa anggaran global),
/// `global` hanya untuk token gagal (tanpa anggaran per sumber) (KEPUTUSAN-936).
fn cancel_limiters(budget: RateBudget) -> (RateLimiter, RateLimiter) {
    (
        RateLimiter::new(RateBudget {
            per_source: budget.per_source,
            global: u32::MAX,
        }),
        RateLimiter::new(RateBudget {
            per_source: u32::MAX,
            global: budget.global,
        }),
    )
}

impl CorporateRecoveryServices {
    /// `enabled` = flag `CORPORATE_RECOVERY_ENABLED`; `timings` sudah divalidasi batas bawahnya.
    pub fn new(keyring: Arc<dyn DataKeyring>, enabled: bool, timings: RecoveryTimings) -> Self {
        let (cancel_limiter, cancel_failure_limiter) = cancel_limiters(CANCEL_BUDGET);
        Self {
            keyring,
            enabled,
            timings,
            // Angka teknis keputusan implementasi (pola KEPUTUSAN-326), bukan angka PRD.
            submit_limiter: RateLimiter::new(RateBudget {
                per_source: 10,
                global: 60,
            }),
            cancel_limiter,
            cancel_failure_limiter,
            staff_limiter: RateLimiter::new(STAFF_BUDGET),
            min_response: Duration::from_millis(900),
        }
    }

    /// Mengganti batas laju dan waktu minimum (test). `cancel.per_source` berlaku untuk semua pembatalan,
    /// `cancel.global` hanya untuk token gagal.
    pub fn with_limits(
        mut self,
        submit: RateBudget,
        cancel: RateBudget,
        min_response: Duration,
    ) -> Self {
        let (cancel_limiter, cancel_failure_limiter) = cancel_limiters(cancel);
        self.submit_limiter = RateLimiter::new(submit);
        self.cancel_limiter = cancel_limiter;
        self.cancel_failure_limiter = cancel_failure_limiter;
        self.min_response = min_response;
        self
    }
}

impl fmt::Debug for CorporateRecoveryServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateRecoveryServices")
            .field("enabled", &self.enabled)
            .field("timings", &self.timings)
            .finish_non_exhaustive()
    }
}

/// Galat use case pemulihan. Tidak pernah memuat email, nama, catatan, atau token.
#[derive(Debug)]
pub enum RecoveryError {
    BadRequest,
    UnsupportedMediaType,
    PayloadTooLarge,
    /// Token tidak dikenal, bekas, kedaluwarsa, atau permintaan final (404 `3001`, seragam).
    NotFound,
    Validation(Vec<FieldError>),
    RateLimited,
    /// Permintaan sudah final atau aksi sudah dilakukan (409 `3005`).
    StatusConflict,
    /// Pemisahan tugas atau syarat saksi tidak terpenuhi (409 `3117`).
    SeparationOfDuties,
    /// J3 ditolak: nomor kantor dikoreksi dalam jendela blokir (409 `3118`).
    OfficePhoneRecentlyChanged,
    /// J3 ditolak: pemohon bukan pendaftar berkas perusahaan (409 `3119`).
    NotRegistrant,
    /// J3 ditolak: jendela konfirmasi rekan belum lewat dan masih ada HR aktif lain (409 `3120`).
    PeerConfirmationPending,
    /// Autentikasi terakhir tidak cukup baru (401 `2008`, KEPUTUSAN-910).
    ReauthRequired,
    /// Fitur belum dinyalakan atau dependensi tidak terpasang (503).
    Unavailable,
    Internal(&'static str),
}

impl fmt::Display for RecoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::StatusConflict => f.write_str("konflik status"),
            Self::SeparationOfDuties => f.write_str("pemisahan tugas"),
            Self::OfficePhoneRecentlyChanged => f.write_str("nomor kantor baru diubah"),
            Self::NotRegistrant => f.write_str("bukan pendaftar"),
            Self::PeerConfirmationPending => f.write_str("konfirmasi rekan ditunggu"),
            Self::ReauthRequired => f.write_str("autentikasi ulang diperlukan"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(w) => write!(f, "galat internal: {w}"),
        }
    }
}

impl std::error::Error for RecoveryError {}

impl ApiError for RecoveryError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::SeparationOfDuties => codes::RECOVERY_SEPARATION_OF_DUTIES,
            Self::OfficePhoneRecentlyChanged => codes::RECOVERY_OFFICE_PHONE_CHANGED,
            Self::NotRegistrant => codes::RECOVERY_NOT_REGISTRANT,
            Self::PeerConfirmationPending => codes::RECOVERY_PEER_CONFIRMATION_PENDING,
            Self::ReauthRequired => codes::REAUTHENTICATION_REQUIRED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(f) => f,
            _ => &[],
        }
    }
}

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) services: &'a CorporateRecoveryServices,
    pub(super) correlation_id: CorrelationId,
    pub(super) client_ip: Option<IpAddr>,
}

/// Isian pengajuan publik. Email, nama, dan catatan dibungkus [`Sensitive`].
pub(super) struct PublicSubmission {
    pub(super) email: Sensitive<String>,
    pub(super) requester_name: Sensitive<String>,
    pub(super) reason: ReasonCode,
    pub(super) note: Option<Sensitive<String>>,
}

impl fmt::Debug for PublicSubmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PublicSubmission").finish_non_exhaustive()
    }
}

pub(super) fn audit_code(v: &str) -> Result<Code, RecoveryError> {
    Code::new(v).map_err(|_| RecoveryError::Internal("audit_code"))
}

fn audit_context(ctx: &Ctx<'_>, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        ctx.correlation_id,
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    )
}

pub(super) fn repo_error(e: RepoError) -> RecoveryError {
    match e {
        RepoError::Unavailable => RecoveryError::Unavailable,
        RepoError::OpenRequestExists => RecoveryError::Internal("open_request_exists"),
        RepoError::PeerAlreadyResponded => RecoveryError::StatusConflict,
        RepoError::WitnessTenure | RepoError::SeparationOfDuties => {
            RecoveryError::SeparationOfDuties
        }
        RepoError::ApprovalExists => RecoveryError::StatusConflict,
        RepoError::ExecuteWaiting => RecoveryError::Internal("execute_waiting"),
        RepoError::Corrupt => RecoveryError::Internal("corrupt_row"),
        RepoError::Database => RecoveryError::Internal("database"),
    }
}

fn crypto_error(e: CryptoError) -> RecoveryError {
    tracing::warn!(error = %e, "{}", LOG_CRYPTO_FAILED);
    RecoveryError::Unavailable
}

pub(super) fn transition_error(e: TransitionError<RecoveryStatus, RepoError>) -> RecoveryError {
    match e {
        TransitionError::NotAllowed { .. } => RecoveryError::NotFound,
        TransitionError::Store(e) => repo_error(e),
        _ => RecoveryError::Internal("transition"),
    }
}

/// Galat transisi di jalur pengajuan: `23505` indeks satu-permintaan-terbuka (pengajuan bersamaan untuk akun yang
/// sama) adalah penolakan `open_request_exists`, bukan galat (review keamanan M-2, KEPUTUSAN-934).
fn submit_transition_error(e: TransitionError<RecoveryStatus, RepoError>) -> Work {
    match e {
        TransitionError::Store(RepoError::OpenRequestExists) => Work::Refused(Refusal::OpenRequest),
        other => Work::Failed(transition_error(other)),
    }
}

/// Alasan pengajuan publik tidak diproses; hanya untuk E-04 hasil gagal dan log (tidak pernah ke respons).
#[derive(Debug, Clone, Copy)]
enum Refusal {
    NotEligible,
    OpenRequest,
    AccountQuota,
    CompanyQuota,
}

impl Refusal {
    const fn code(self) -> &'static str {
        match self {
            Self::NotEligible => "not_eligible",
            Self::OpenRequest => "open_request_exists",
            Self::AccountQuota => "account_quota_exceeded",
            Self::CompanyQuota => "company_quota_exceeded",
        }
    }
}

enum Work {
    Refused(Refusal),
    Failed(RecoveryError),
}

impl From<RecoveryError> for Work {
    fn from(e: RecoveryError) -> Self {
        Self::Failed(e)
    }
}

impl From<RepoError> for Work {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::OpenRequestExists => Self::Refused(Refusal::OpenRequest),
            other => Self::Failed(repo_error(other)),
        }
    }
}

pub(super) async fn transition(
    conn: &mut PgConnection,
    request_id: Uuid,
    actor: FlowActor,
    details: EventDetails,
    to: RecoveryStatus,
) -> Result<(), TransitionError<RecoveryStatus, RepoError>> {
    let mut store = RecoveryStatusStore {
        conn,
        request_id,
        details,
    };
    status_flow::transition(&mut store, &RecoveryRules::new(actor), to).await?;
    Ok(())
}

pub(super) async fn enqueue_notice(
    conn: &mut PgConnection,
    kind: &str,
    request_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), RecoveryError> {
    let queue = |_| RecoveryError::Internal("queue");
    let job = NewJob::new(
        JobType::new(NOTICE_JOB_TYPE).map_err(queue)?,
        JobPayload::new()
            .with_code(NOTICE_KIND_KEY, kind)
            .map_err(queue)?
            .with_id(NOTICE_REQUEST_KEY, request_id)
            .map_err(queue)?,
        now,
        MaxAttempts::new(NOTICE_MAX_ATTEMPTS).map_err(queue)?,
    )
    .dedupe_key(DedupeKey::for_entity(NOTICE_DEDUPE_PURPOSE, request_id).map_err(queue)?);
    enqueue(&mut *conn, &job).await.map_err(queue)?;
    Ok(())
}

fn validate(input: &PublicSubmission) -> Result<(String, String, Option<String>), RecoveryError> {
    let mut errors = Vec::new();
    let email = normalize_hr_email(input.email.expose());
    if email.is_none() {
        errors.push(FieldError::new(
            "email",
            "invalid",
            "Email harus berupa alamat email yang sah",
        ));
    }
    let name = normalize_text(
        "requester_name",
        input.requester_name.expose(),
        NAME_MAX_CHARS,
        false,
    )
    .map_err(|e| errors.push(e))
    .ok();
    let note = match &input.note {
        Some(n) if !n.expose().trim().is_empty() => {
            normalize_text("note", n.expose(), NOTE_MAX_CHARS, true)
                .map(Some)
                .map_err(|e| errors.push(e))
                .ok()
                .flatten()
        }
        _ => None,
    };
    match (email, name) {
        (Some(email), Some(name)) if errors.is_empty() => Ok((email, name, note)),
        _ => Err(RecoveryError::Validation(errors)),
    }
}

/// Pengajuan publik (ADR-032 butir 7.3). Lihat dokumentasi modul untuk jawaban seragam.
pub(super) async fn submit_public(
    ctx: &Ctx<'_>,
    input: &PublicSubmission,
) -> Result<(), RecoveryError> {
    // Flag mati: fitur belum tersedia = 404 (bukan 503 yang berarti gangguan layanan), tanpa membaca isian.
    // Lapis kedua (review kode O3): handler sudah memeriksa flag sebelum batas laju; pemeriksaan di use case
    // menjaga pemanggil lain (mis. kanal petugas atau test) supaya tidak melewati flag.
    if !ctx.services.enabled {
        return Err(RecoveryError::NotFound);
    }
    let ip = ctx.client_ip.ok_or(RecoveryError::Internal("client_ip"))?;
    let (email, name, note) = validate(input)?;
    let email = secret_bytes(email.into_bytes());
    let name = secret_bytes(name.into_bytes());
    let note = note.map(|n| secret_bytes(n.into_bytes()));

    // DEK sebelum pencarian akun (KEPUTUSAN-915): jalur "tidak dikenal" memanggil Transit yang sama.
    let request_id = new_id();
    let (key_row, key) = ctx
        .services
        .keyring
        .create_data_key(Container::new(
            ContainerType::CorporateAccessRecovery,
            request_id,
        ))
        .await
        .map_err(crypto_error)?;
    let name_enc = key
        .seal(
            EncryptionContext::CAR_REQUEST_REQUESTER_NAME,
            request_id,
            name.expose(),
        )
        .map_err(crypto_error)?;
    let note_enc = match &note {
        Some(n) => Some(
            key.seal(EncryptionContext::CAR_REQUEST_NOTE, request_id, n.expose())
                .map_err(crypto_error)?,
        ),
        None => None,
    };
    drop((name, note));
    let data_key_id = key.id();
    drop(key);

    let audit_ctx = audit_context(ctx, ip);
    let email =
        std::str::from_utf8(email.expose()).map_err(|_| RecoveryError::Internal("email"))?;
    let result = submit_in_tx(
        ctx,
        email,
        request_id,
        key_row,
        data_key_id,
        (name_enc, note_enc),
        input.reason,
        &audit_ctx,
    )
    .await;
    match result {
        Ok(()) => {}
        Err(Work::Refused(r)) => record_refusal(ctx, &audit_ctx, r).await,
        // Galat sesudah percabangan tetap dijawab seragam (KEPUTUSAN-915); hanya nama bagian di log.
        Err(Work::Failed(e)) => tracing::error!(error = %e, "{}", LOG_PUBLIC_ERROR),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn submit_in_tx(
    ctx: &Ctx<'_>,
    email: &str,
    request_id: Uuid,
    key_row: NewDataKey,
    data_key_id: Uuid,
    (name_enc, note_enc): (Vec<u8>, Option<Vec<u8>>),
    reason: ReasonCode,
    audit_ctx: &AuditContext,
) -> Result<(), Work> {
    let Some(hr) = corporate_hr_account_by_email(ctx.pool, email)
        .await
        .map_err(|_| Work::Failed(RecoveryError::Unavailable))?
    else {
        return Err(Work::Refused(Refusal::NotEligible));
    };
    let now = ctx.clock.now();
    let since = now - ACCOUNT_WINDOW;
    let correlation_id = ctx.correlation_id;
    let audit_ctx = audit_ctx.clone();
    in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            // Kunci dulu, baru periksa (review DBA S2, KEPUTUSAN-934): keanggotaan FOR SHARE, lalu perusahaan
            // FOR NO KEY UPDATE yang menyerialkan pengajuan per perusahaan; status dibaca dari baris terkunci.
            let Some(m) = repo::lock_active_membership(conn, hr).await? else {
                return Err(Work::Refused(Refusal::NotEligible));
            };
            match repo::lock_client_status(conn, m.corporate_client_id).await? {
                Some(status) if status == "active" => {}
                _ => return Err(Work::Refused(Refusal::NotEligible)),
            }
            if repo::has_open_request(conn, hr).await? {
                return Err(Work::Refused(Refusal::OpenRequest));
            }
            if repo::counted_requests_since(conn, hr, since).await? >= REQUESTS_PER_ACCOUNT_WINDOW {
                return Err(Work::Refused(Refusal::AccountQuota));
            }
            if repo::open_count_for_client(conn, m.corporate_client_id).await? >= OPEN_PER_COMPANY {
                return Err(Work::Refused(Refusal::CompanyQuota));
            }
            insert_data_key(&mut *conn, &key_row)
                .await
                .map_err(|e| Work::Failed(crypto_error(e)))?;
            repo::insert_request(
                conn,
                &NewRequest {
                    id: request_id,
                    created_at: now,
                    created_by: None,
                    corporate_client_id: m.corporate_client_id,
                    hr_account_id: hr,
                    corporate_member_id: m.member_id,
                    channel: Channel::PublicForm.as_str(),
                    reason_code: reason.as_str(),
                    requester_name_enc: &name_enc,
                    note_enc: note_enc.as_deref(),
                    data_key_id,
                },
            )
            .await?;
            transition(
                conn,
                request_id,
                FlowActor::Anonymous,
                EventDetails {
                    event_id: new_id(),
                    actor: FlowActor::Anonymous,
                    actor_account_id: None,
                    reason_code: None,
                    correlation_id,
                    at: now,
                    hr_account_id: hr,
                    corporate_client_id: m.corporate_client_id,
                    evidence: Evidence::default(),
                },
                RecoveryStatus::New,
            )
            .await
            .map_err(submit_transition_error)?;
            enqueue_notice(conn, "request_created", request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                audit_code(REQUEST_CREATED_ACTION)?,
                AuditActor::system(),
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(m.corporate_client_id)
            .outcome(Outcome::success())
            .context(&audit_ctx)
            .change(audit::FieldChange::new(
                "channel",
                None,
                Some(audit::Value::Code(audit_code(
                    Channel::PublicForm.as_str(),
                )?)),
            ))
            .change(audit::FieldChange::new(
                "reason_code",
                None,
                Some(audit::Value::Code(audit_code(reason.as_str())?)),
            ));
            Ok(((), vec![event]))
        })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => Work::Failed(RecoveryError::Internal("audit")),
        AuditedTxError::Database { .. } => Work::Failed(RecoveryError::Unavailable),
    })
}

/// Jumlah percobaan menulis E-04 penolakan (review kode R5): satu percobaan ulang untuk galat sesaat (kehabisan
/// koneksi pool, putus koneksi). Jawaban tetap seragam apa pun hasilnya.
const REFUSAL_AUDIT_ATTEMPTS: usize = 2;

/// E-04 hasil gagal untuk pengajuan yang tidak diproses (objek = ID percobaan baru, tanpa email atau akun).
/// Kegagalan mencatat sesudah percobaan ulang hanya di log: jawaban tetap seragam.
async fn record_refusal(ctx: &Ctx<'_>, audit_ctx: &AuditContext, refusal: Refusal) {
    let attempt_id = new_id();
    let build = || {
        audit_code(REQUEST_REJECTED_ACTION).and_then(|action| {
            Ok(AuditEvent::new(
                EventCode::E04,
                action,
                AuditActor::system(),
                ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt_id),
            )
            .outcome(Outcome::failure(audit_code(refusal.code())?))
            .context(audit_ctx))
        })
    };
    for _ in 0..REFUSAL_AUDIT_ATTEMPTS {
        let Ok(event) = build() else {
            break;
        };
        let written = in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
            Box::pin(async move { Ok::<_, std::convert::Infallible>(((), vec![event])) })
        })
        .await;
        if written.is_ok() {
            return;
        }
    }
    tracing::error!(refusal = refusal.code(), "{}", LOG_REFUSAL_AUDIT_FAILED);
}

/// Token pembatalan mentah (base64url 43 karakter) untuk email; hanya hash yang disimpan.
pub struct CancelToken(SecretBytes);

impl CancelToken {
    /// Teks token untuk tautan email (fragmen URL, bukan path/query). Selalu ASCII base64url.
    pub fn expose(&self) -> &str {
        std::str::from_utf8(self.0.expose()).unwrap_or_default()
    }
}

impl fmt::Debug for CancelToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CancelToken(..)")
    }
}

/// Membuat token "Bukan saya, batalkan" untuk permintaan `request_id` di transaksi pemanggil (dipanggil penyusun
/// email A32-T14). Masa berlaku ditentukan pemanggil per jenis email (rancangan R2.11 F15).
pub async fn issue_cancel_token(
    conn: &mut PgConnection,
    request_id: Uuid,
    now: OffsetDateTime,
    expires_at: OffsetDateTime,
) -> Result<CancelToken, CancelTokenError> {
    if expires_at <= now {
        return Err(CancelTokenError);
    }
    let mut buf = vec![0u8; TOKEN_BYTES];
    let filled = fill_random(&mut buf);
    // Vec dipindah ke wadah yang di-zeroize saat dibuang, juga bila pengisian gagal.
    let raw = secret_bytes(buf);
    filled.map_err(|_| CancelTokenError)?;
    let token = secret_bytes(URL_SAFE_NO_PAD.encode(raw.expose()).into_bytes());
    drop(raw);
    let hash = sha256(token.expose());
    repo::insert_cancel_token(conn, new_id(), request_id, &hash, now, expires_at)
        .await
        .map_err(|_| CancelTokenError)?;
    Ok(CancelToken(token))
}

/// Galat pembuatan token (tanpa isi).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelTokenError;

/// Pembatalan oleh pemegang token (pemilik akun, lewat email). Token tidak valid dalam bentuk apa pun,
/// bekas, kedaluwarsa, atau permintaan sudah final = `NotFound` seragam.
pub(super) async fn cancel_with_token(
    ctx: &Ctx<'_>,
    token: &Sensitive<String>,
) -> Result<(), RecoveryError> {
    let ip = ctx.client_ip.ok_or(RecoveryError::Internal("client_ip"))?;
    let raw = token.expose();
    if raw.len() != TOKEN_CHARS
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(RecoveryError::NotFound);
    }
    let hash = sha256(raw.as_bytes());
    let now = ctx.clock.now();
    let correlation_id = ctx.correlation_id;
    let audit_ctx = audit_context(ctx, ip);
    let cancelled = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let request_id = repo::consume_cancel_token(conn, &hash, now)
                .await
                .map_err(repo_error)?
                .ok_or(RecoveryError::NotFound)?;
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_error)?
                .ok_or(RecoveryError::NotFound)?;
            let status = RecoveryStatus::parse(&state.status)
                .ok_or(RecoveryError::Internal("corrupt_row"))?;
            if !status.is_open() {
                // Galat membatalkan transaksi: token tidak ditandai terpakai (rancangan R2.10 butir 12).
                return Err(RecoveryError::NotFound);
            }
            transition(
                conn,
                request_id,
                FlowActor::Anonymous,
                EventDetails {
                    event_id: new_id(),
                    actor: FlowActor::Anonymous,
                    actor_account_id: None,
                    reason_code: Some(OWNER_TOKEN_REASON),
                    correlation_id,
                    at: now,
                    hr_account_id: state.hr_account_id,
                    corporate_client_id: state.corporate_client_id,
                    evidence: Evidence::default(),
                },
                RecoveryStatus::Cancelled,
            )
            .await
            .map_err(transition_error)?;
            cancel_execute_job(conn, request_id, now).await?;
            enqueue_cancel_notice(conn, request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                audit_code(REQUEST_CANCELLED_ACTION)?,
                AuditActor::system(),
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(state.corporate_client_id)
            .outcome(Outcome::success())
            .context(&audit_ctx)
            .change(audit::FieldChange::new(
                "status",
                Some(audit::Value::Code(audit_code(status.as_str())?)),
                Some(audit::Value::Code(audit_code(
                    RecoveryStatus::Cancelled.as_str(),
                )?)),
            ));
            Ok((request_id, vec![event]))
        })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => RecoveryError::Internal("audit"),
        AuditedTxError::Database { .. } => RecoveryError::Unavailable,
    })?;
    // Sinyal peringatan "pembatalan oleh pemilik" (rancangan F18, TD-240); hanya ID permintaan.
    tracing::info!(request_id = %cancelled, "{}", LOG_OWNER_CANCELLED);
    Ok(())
}

/// Membatalkan job eksekusi yang masih antre untuk permintaan yang dibatalkan (rancangan R9). Job yang sedang
/// berjalan tidak tersentuh di sini; handler eksekusi mengunci proyeksi dan berhenti tanpa efek bila status sudah
/// bukan `approved`.
pub(super) async fn cancel_execute_job(
    conn: &mut PgConnection,
    request_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), RecoveryError> {
    let queue = |_| RecoveryError::Internal("queue");
    let key = DedupeKey::for_entity(EXECUTE_DEDUPE_PURPOSE, request_id).map_err(queue)?;
    platform_jobs::cancel_queued(&mut *conn, &key, &foundation::FixedClock::new(now))
        .await
        .map_err(queue)?;
    Ok(())
}

pub(super) async fn enqueue_cancel_notice(
    conn: &mut PgConnection,
    request_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), RecoveryError> {
    enqueue_kind_notice(conn, "request_cancelled", request_id, now).await
}

/// Pemberitahuan jenis `kind` tanpa kunci dedupe (satu per transisi; hanya `request_created` yang berkunci).
pub(super) async fn enqueue_kind_notice(
    conn: &mut PgConnection,
    kind: &str,
    request_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), RecoveryError> {
    let queue = |_| RecoveryError::Internal("queue");
    let job = NewJob::new(
        JobType::new(NOTICE_JOB_TYPE).map_err(queue)?,
        JobPayload::new()
            .with_code(NOTICE_KIND_KEY, kind)
            .map_err(queue)?
            .with_id(NOTICE_REQUEST_KEY, request_id)
            .map_err(queue)?,
        now,
        MaxAttempts::new(NOTICE_MAX_ATTEMPTS).map_err(queue)?,
    );
    enqueue(&mut *conn, &job).await.map_err(queue)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: KEPUTUSAN-939, TD-240, review kode O2: nama event log adalah kontrak aturan peringatan; mengubahnya
    // wajib memperbarui aturan peringatan di task yang sama.
    #[test]
    fn log_event_names_are_stable() {
        assert_eq!(LOG_PUBLIC_ERROR, "corporate_recovery_public_error");
        assert_eq!(
            LOG_REFUSAL_AUDIT_FAILED,
            "corporate_recovery_refusal_audit_failed"
        );
        assert_eq!(LOG_CRYPTO_FAILED, "corporate_recovery_crypto_failed");
        assert_eq!(LOG_OWNER_CANCELLED, "corporate_recovery_owner_cancelled");
    }

    // trace: review keamanan 73186d5 L-1: hanya constraint yang dimaksud dipetakan ke kode bisnis; galat DB lain
    // tetap Internal (9001, dicatat), bukan 409 3005.
    #[test]
    fn only_intended_constraints_map_to_business_codes() {
        use super::super::recovery_repo::map_constraint;
        let code = |c: Option<&str>| repo_error(map_constraint(c)).response_code();
        assert_eq!(
            code(Some("uq_car_approval_request_id")),
            codes::STATUS_CONFLICT
        );
        assert_eq!(
            code(Some("ck_car_approval_two_person")),
            codes::RECOVERY_SEPARATION_OF_DUTIES
        );
        assert_eq!(
            code(Some("ck_car_verification_not_intake")),
            codes::RECOVERY_SEPARATION_OF_DUTIES
        );
        for other in [
            None,
            Some("fk_car_approval_verification"),
            Some("ck_car_approval_j3_registrant"),
            Some("fk_car_approval_proof_view_id_request_id_approved_by"),
            Some("uq_car_status_event_request_id_version"),
        ] {
            assert_eq!(code(other), codes::INTERNAL, "{other:?}");
        }
    }

    // trace: review keamanan N-2, KEPUTUSAN-934: 23505 indeks satu-terbuka di jalur pengajuan = penolakan.
    #[test]
    fn open_request_unique_violation_maps_to_a_refusal() {
        let e = TransitionError::Store(RepoError::OpenRequestExists);
        assert!(matches!(
            submit_transition_error(e),
            Work::Refused(Refusal::OpenRequest)
        ));
        assert!(matches!(
            submit_transition_error(TransitionError::Store(RepoError::Database)),
            Work::Failed(RecoveryError::Internal("database"))
        ));
    }
}
