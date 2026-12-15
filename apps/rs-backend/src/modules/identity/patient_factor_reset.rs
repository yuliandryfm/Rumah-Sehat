//! Atur ulang faktor kedua (nomor WhatsApp) pasien yang dimulai Layanan Pelanggan (US-207 AC5, CR-018; KEPUTUSAN-204
//! butir 2; KEPUTUSAN-665 `[USER]` Q48-3 = A; CR-048 B48-T7; usulan amandemen ADR-030 2026-12-14b, **Diusulkan**).
//!
//! Alur (proses `api` tidak memanggil Keycloak, ADR-030 butir 1):
//! 1. [`FactorResets::start`] (`POST /backoffice/v1/patient-accounts/{account_id}/factor-resets`): hanya Layanan
//!    Pelanggan (kebijakan rute + sub-peran dibaca ulang di transaksi, M-13; Super Admin `403`, KU-03). Akun pasien
//!    aktif yang terikat pengguna Keycloak; email akun tidak berganti dalam 72 jam (US-105 AC4g, `409` `3149`);
//!    tidak ada reset yang sedang diproses worker (`409` `3005`); paling banyak 3 pengajuan per akun per 24 jam
//!    (`429` `1006`). Satu transaksi beraudit: pengajuan (alasan wajib, jam server), job email tautan, E-04
//!    `patient_factor_reset_requested` dengan aktor Layanan Pelanggan dan nama field alasan. **Belum ada efek pada
//!    faktor kedua**: nomor lama tetap berlaku.
//! 2. Pekerja email ([`super::notice`]) membuat token 32 byte (hanya SHA-256 disimpan) dan mengirim
//!    `<PATIENT_FACTOR_RESET_LINK_URL>#t=<token>` ke email akun (dibaca dari baris akun, bukan dari kanal tempat
//!    permintaan diajukan atau dari muatan job).
//! 3. [`confirm`] (`POST /patient/v1/factor-reset-confirmations`, tanpa login): token milik pengajuan terakhir akun,
//!    belum 60 menit sejak pengajuan, belum dipakai, akun pasien aktif, dan masa tenang ubah email tidak berlaku;
//!    selain itu `409` `3148` seragam tanpa efek (E-04 hasil gagal bila token dikenal). Sah = konfirmasi (sekali
//!    pakai, `UNIQUE (request_id)`), niat `reset_wa_factor` tujuan `patient_factor_reset`, dan E-04
//!    `patient_factor_reset_confirmed` dalam satu transaksi.
//! 4. Worker IdP menjalankan `idp_reset_wa_factor` (nomor dan kode pemulihan dihapus, `rs_wa_reset_pending`, semua sesi
//!    dicabut dan di-logout), menjadwalkan email pemberitahuan berisi kontak Layanan Pelanggan, lalu
//!    `idp_send_wa_reenroll`: Keycloak mengirim tautan `rs-wa-enroll` ke email akun. Sesi tautan itu **mewajibkan
//!    password saat ini** sebelum nomor baru diketik dan diverifikasi pasien sendiri (`EnrollMode::RECOVERY`, ADR-032
//!    butir 7.3); petugas tidak pernah melihat atau menetapkan password, nomor, atau kode pemulihan.
//!
//! Tidak ada email, token, hash token, alasan, atau nomor di log, audit, atau muatan job (ADR-005).

use super::admin_domain::normalize_reason;
use super::admin_service::AdminActor;
use super::domain::IdpRealm;
use super::email_change::wa_recovery_blocked_by_email_change;
use super::idp_domain::{
    FACTOR_RESET_LINK_VALIDITY, IdpJobKind, IntentPurpose, factor_reset_link_fresh,
};
use super::idp_repo::RepoError;
use super::idp_service::{IntentActor, IntentRequest, record_intent};
use super::patient_account_repo as accounts_repo;
use super::patient_factor_reset_repo::{self as repo, LatestReset};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use envelope::{ApiError, FieldError, ResponseCode, codes};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use platform_jobs::{JobPayload, JobType, MaxAttempts, NewJob};
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Sub-peran yang boleh memulai atur ulang faktor kedua pasien (PRD US-207 AC5: hanya Layanan Pelanggan).
pub const FACTOR_RESET_INITIATORS: [&str; 1] = ["customer_service"];

/// Job email tautan konfirmasi ke email akun (muatan: ID pengajuan saja).
pub const JOB_FACTOR_RESET_LINK: &str = "identity_factor_reset_link";
/// Job email pemberitahuan sesudah reset berlaku, dengan kontak Layanan Pelanggan (muatan: ID konfirmasi saja).
pub const JOB_FACTOR_RESET_NOTICE: &str = "identity_factor_reset_notice";
/// Pengajuan paling banyak per akun per 24 jam (jam server database). Usulan teknis: mencegah petugas atau `api` yang
/// diretas membanjiri email pasien; reset sah jarang terjadi.
pub const MAX_REQUESTS_PER_DAY: i64 = 3;
/// Panjang token tautan: 32 byte acak, base64url tanpa padding.
pub const TOKEN_BYTES: usize = 32;
/// Panjang token dalam karakter.
pub const TOKEN_CHARS: usize = 43;

const START_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/factor-resets";
const JOB_ATTEMPTS: i16 = 6;
/// Aksi E-04 (pengajuan oleh Layanan Pelanggan).
pub const REQUESTED_ACTION: &str = "patient_factor_reset_requested";
/// Aksi E-04 (tautan dibuka; reset dijadwalkan ke worker IdP).
pub const CONFIRMED_ACTION: &str = "patient_factor_reset_confirmed";
/// Aksi E-04 hasil gagal (tautan tidak berlaku).
pub const CONFIRM_REFUSED_ACTION: &str = "patient_factor_reset_confirm_refused";
const LINK_INVALID_REASON: &str = "link_invalid";
const FAILED_AUDIT_ATTEMPTS: u8 = 3;

/// Objek E-04: akun pasien. Alasan petugas hanya nama field (dapat memuat data pribadi); ID pengajuan sebagai nilai
/// supaya auditor dapat menelusuri baris pengajuan.
static FACTOR_RESET_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("account_type"),
        FieldRule::value("factor_reset_request_id"),
        FieldRule::name_only("factor_reset_reason"),
        FieldRule::value("idp_intent_id"),
    ],
);

/// Aturan yang dilanggar saat memulai (arti bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactorResetRule {
    /// Pelaku bukan Layanan Pelanggan aktif (dibaca ulang dari database).
    ActorNotAllowed,
    /// Akun tidak aktif, sudah dianonimkan, atau belum terikat pengguna Keycloak.
    TargetNotActive,
    /// Reset sebelumnya masih diproses worker IdP.
    ResetInProgress,
    /// Email akun berganti kurang dari 72 jam lalu (US-105 AC4g).
    EmailRecentlyChanged,
    /// Lebih dari [`MAX_REQUESTS_PER_DAY`] pengajuan dalam 24 jam.
    TooManyRequests,
}

impl FactorResetRule {
    /// Kode alasan tertutup untuk log.
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::ActorNotAllowed => "actor_not_allowed",
            Self::TargetNotActive => "target_not_active",
            Self::ResetInProgress => "reset_in_progress",
            Self::EmailRecentlyChanged => "email_recently_changed",
            Self::TooManyRequests => "too_many_requests",
        }
    }
}

/// Galat use case atur ulang faktor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FactorResetError {
    /// Aturan dilanggar (`403`, `409`, atau `429`).
    Rule(FactorResetRule),
    /// Akun pasien tidak ada (`404`).
    NotFound,
    /// Isian tidak valid (`422`).
    Invalid(Vec<FieldError>),
    /// Badan tidak dapat dibaca (`400`).
    BadRequest,
    /// Badan bukan JSON (`415`).
    UnsupportedMediaType,
    /// Badan terlalu besar (`413`).
    PayloadTooLarge,
    /// Tautan tidak berlaku (`409` `3148`).
    LinkInvalid,
    /// Batas laju per IP (`429` `1006`).
    RateLimited,
    /// Database tidak tersedia (`503`).
    Unavailable,
    /// Pencatatan audit gagal; aksi dibatalkan (`500`).
    Audit,
}

impl fmt::Display for FactorResetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule(r) => write!(f, "aturan atur ulang faktor dilanggar: {}", r.reason_code()),
            Self::NotFound => f.write_str("akun pasien tidak ditemukan"),
            Self::Invalid(_) => f.write_str("isian tidak valid"),
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::LinkInvalid => f.write_str("tautan tidak berlaku"),
            Self::RateLimited => f.write_str("terlalu banyak permintaan"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Audit => f.write_str("pencatatan audit gagal"),
        }
    }
}

impl std::error::Error for FactorResetError {}

impl FactorResetError {
    /// Kode tetap untuk log.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Rule(r) => r.reason_code(),
            Self::NotFound => "not_found",
            Self::Invalid(_) => "invalid",
            Self::BadRequest => "bad_request",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::PayloadTooLarge => "payload_too_large",
            Self::LinkInvalid => "link_invalid",
            Self::RateLimited => "rate_limited",
            Self::Unavailable => "unavailable",
            Self::Audit => "audit",
        }
    }
}

impl ApiError for FactorResetError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Rule(FactorResetRule::ActorNotAllowed) => codes::FORBIDDEN,
            Self::Rule(FactorResetRule::TargetNotActive | FactorResetRule::ResetInProgress) => {
                codes::STATUS_CONFLICT
            }
            Self::Rule(FactorResetRule::EmailRecentlyChanged) => {
                codes::PATIENT_FACTOR_RESET_EMAIL_RECENTLY_CHANGED
            }
            Self::Rule(FactorResetRule::TooManyRequests) | Self::RateLimited => codes::RATE_LIMITED,
            Self::NotFound => codes::NOT_FOUND,
            Self::Invalid(_) => codes::INVALID,
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::LinkInvalid => codes::PATIENT_FACTOR_RESET_LINK_INVALID,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Audit => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Invalid(e) => e,
            _ => &[],
        }
    }
}

/// Keadaan atur ulang faktor terakhir untuk layar Akun pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FactorResetState {
    /// Belum pernah dimulai.
    None,
    /// Tautan konfirmasi dikirim ke email akun dan belum dibuka; nomor lama tetap berlaku.
    AwaitingConfirmation,
    /// Tautan tidak dibuka dalam 60 menit; tidak ada yang berubah.
    Expired,
    /// Tautan dibuka; worker sedang mengatur ulang faktor atau mengirim tautan pendaftaran nomor baru.
    Processing,
    /// Faktor diatur ulang, semua sesi diakhiri, dan tautan pendaftaran nomor baru terkirim ke email akun.
    Completed,
    /// Worker menolak atau gagal; mulai ulang bila pasien masih membutuhkannya.
    Failed,
}

impl FactorResetState {
    /// Kode API.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AwaitingConfirmation => "awaiting_confirmation",
            Self::Expired => "expired",
            Self::Processing => "processing",
            Self::Completed => "completed",
            Self::Failed => "failed",
        }
    }
}

/// Keadaan dan batas waktu atur ulang terakhir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FactorResetView {
    /// Keadaan.
    pub state: FactorResetState,
    /// Waktu pengajuan terakhir (`None` bila belum pernah).
    pub requested_at: Option<OffsetDateTime>,
    /// Batas tautan berlaku (hanya untuk [`FactorResetState::AwaitingConfirmation`]).
    pub expires_at: Option<OffsetDateTime>,
}

/// Keadaan dari pengajuan terakhir (tanpa I/O).
pub fn view_of(latest: Option<&LatestReset>, now: OffsetDateTime) -> FactorResetView {
    let Some(l) = latest else {
        return FactorResetView {
            state: FactorResetState::None,
            requested_at: None,
            expires_at: None,
        };
    };
    let terminal_bad = |s: Option<&str>| matches!(s, Some("rejected" | "failed"));
    let state = if !l.confirmed {
        if factor_reset_link_fresh(l.requested_at, now) {
            FactorResetState::AwaitingConfirmation
        } else {
            FactorResetState::Expired
        }
    } else if terminal_bad(l.reset_status.as_deref()) || terminal_bad(l.reenroll_status.as_deref())
    {
        FactorResetState::Failed
    } else if l.reset_status.as_deref() == Some("succeeded")
        && l.reenroll_status.as_deref() == Some("succeeded")
    {
        FactorResetState::Completed
    } else {
        FactorResetState::Processing
    };
    FactorResetView {
        state,
        requested_at: Some(l.requested_at),
        expires_at: (state == FactorResetState::AwaitingConfirmation)
            .then(|| l.requested_at + FACTOR_RESET_LINK_VALIDITY),
    }
}

/// Hasil pengajuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Started {
    /// ID pengajuan.
    pub request_id: Uuid,
    /// Batas tautan berlaku (jam server pengajuan + 60 menit).
    pub expires_at: OffsetDateTime,
}

enum Work {
    Rule(FactorResetRule),
    NotFound,
    LinkInvalid(&'static str),
    Db,
    Audit,
}

impl From<sqlx::Error> for Work {
    fn from(_: sqlx::Error) -> Self {
        Self::Db
    }
}

impl From<RepoError> for Work {
    fn from(_: RepoError) -> Self {
        Self::Db
    }
}

fn code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Audit)
}

fn job(kind: &str, key: &str, id: Uuid, now: OffsetDateTime) -> Result<NewJob, Work> {
    let bad = |_| Work::Db;
    Ok(NewJob::new(
        JobType::new(kind).map_err(bad)?,
        JobPayload::new().with_id(key, id).map_err(bad)?,
        now,
        MaxAttempts::new(JOB_ATTEMPTS).map_err(bad)?,
    ))
}

fn invalid_reason() -> FactorResetError {
    FactorResetError::Invalid(vec![FieldError::new(
        "reason",
        "invalid",
        "Alasan wajib diisi, maksimal 500 karakter",
    )])
}

/// Use case atur ulang faktor kedua pasien untuk backoffice.
pub struct FactorResets<'a> {
    pool: &'a PgPool,
    clock: &'a dyn Clock,
}

impl<'a> FactorResets<'a> {
    /// Use case dengan pool role aplikasi dan jam server.
    pub fn new(pool: &'a PgPool, clock: &'a dyn Clock) -> Self {
        Self { pool, clock }
    }

    /// US-207 AC5: Layanan Pelanggan memulai atur ulang faktor kedua akun pasien `target` dengan alasan.
    pub async fn start(
        &self,
        actor: &AdminActor,
        target: Uuid,
        reason: &str,
    ) -> Result<Started, FactorResetError> {
        let reason = normalize_reason(reason).ok_or_else(invalid_reason)?;
        let actor_id = actor.account_id;
        // Masa tenang sesudah ubah email (US-105 AC4g, ADR-030 amandemen 2026-12-07): dibaca sebelum transaksi; diperiksa
        // lagi saat tautan dibuka, sebelum niat reset dicatat.
        let blocked = wa_recovery_blocked_by_email_change(self.pool, target)
            .await
            .map_err(|_| FactorResetError::Unavailable)?;
        let now = self.clock.now();
        let correlation_id: CorrelationId = actor.correlation_id;
        let ctx: AuditContext = actor.context.clone();
        let request_id = new_id();
        let result = in_audited_tx(self.pool, self.clock, move |conn| {
            Box::pin(async move {
                // Hak pelaku dibaca ulang di transaksi (M-13): sub-peran yang baru dicabut tidak lolos lewat cache.
                if !accounts_repo::actor_allowed(conn, actor_id, &FACTOR_RESET_INITIATORS).await? {
                    return Err(Work::Rule(FactorResetRule::ActorNotAllowed));
                }
                let roles = accounts_repo::actor_roles(conn, actor_id)
                    .await?
                    .iter()
                    .map(|r| code(r))
                    .collect::<Result<Vec<_>, _>>()?;
                let locked = repo::lock_patient(conn, target)
                    .await?
                    .ok_or(Work::NotFound)?;
                if locked.status != "active" || locked.anonymized || !locked.bound {
                    return Err(Work::Rule(FactorResetRule::TargetNotActive));
                }
                if blocked {
                    return Err(Work::Rule(FactorResetRule::EmailRecentlyChanged));
                }
                if repo::reset_in_progress(conn, target).await? {
                    return Err(Work::Rule(FactorResetRule::ResetInProgress));
                }
                if repo::requests_last_day(conn, target).await? >= MAX_REQUESTS_PER_DAY {
                    return Err(Work::Rule(FactorResetRule::TooManyRequests));
                }
                let requested_at = repo::insert_request(
                    conn,
                    request_id,
                    target,
                    actor_id,
                    &reason,
                    correlation_id.as_uuid(),
                )
                .await?;
                platform_jobs::enqueue(
                    &mut *conn,
                    &job(JOB_FACTOR_RESET_LINK, "request_id", request_id, now)?,
                )
                .await
                .map_err(|_| Work::Db)?;
                let e = AuditEvent::new(
                    EventCode::E04,
                    code(REQUESTED_ACTION)?,
                    Actor::account(actor_id, code("rs_admin")?, roles),
                    ObjectRef::with_uuid(&FACTOR_RESET_POLICY, target),
                )
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "account_type",
                    None,
                    Some(Value::code("patient").map_err(|_| Work::Audit)?),
                ))
                .change(FieldChange::new(
                    "factor_reset_request_id",
                    None,
                    Some(Value::Uuid(request_id)),
                ))
                .change(FieldChange::changed("factor_reset_reason"));
                Ok((requested_at, vec![e]))
            })
        })
        .await;
        match result {
            Ok(requested_at) => Ok(Started {
                request_id,
                expires_at: requested_at + FACTOR_RESET_LINK_VALIDITY,
            }),
            Err(AuditedTxError::Work(Work::Rule(FactorResetRule::ActorNotAllowed))) => {
                security::access_denied(Some(actor_id), START_ROUTE, AccessDenial::RoleNotAllowed);
                Err(FactorResetError::Rule(FactorResetRule::ActorNotAllowed))
            }
            Err(AuditedTxError::Work(Work::Rule(r))) => Err(FactorResetError::Rule(r)),
            Err(AuditedTxError::Work(Work::NotFound)) => Err(FactorResetError::NotFound),
            Err(AuditedTxError::Work(Work::Audit) | AuditedTxError::Audit(_)) => {
                Err(FactorResetError::Audit)
            }
            Err(_) => Err(FactorResetError::Unavailable),
        }
    }

    /// Keadaan atur ulang terakhir akun pasien `target` (dibaca untuk layar Akun pasien; tanpa audit).
    pub async fn latest(&self, target: Uuid) -> Result<FactorResetView, FactorResetError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| FactorResetError::Unavailable)?;
        let latest = repo::latest_reset(&mut conn, target)
            .await
            .map_err(|_| FactorResetError::Unavailable)?;
        Ok(view_of(latest.as_ref(), self.clock.now()))
    }
}

/// Dependensi pembukaan tautan per permintaan.
#[derive(Clone, Copy)]
pub struct ConfirmDeps<'a> {
    /// Pool role aplikasi.
    pub pool: &'a PgPool,
    /// Jam server.
    pub clock: &'a dyn Clock,
    /// ID korelasi permintaan.
    pub correlation_id: CorrelationId,
    /// Alamat peer peminta (wajib untuk audit "Sumber").
    pub client_ip: Option<IpAddr>,
}

impl fmt::Debug for ConfirmDeps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConfirmDeps").finish_non_exhaustive()
    }
}

/// Bentuk token yang mungkin sah (base64url 43 karakter).
fn token_shape_ok(raw: &str) -> bool {
    raw.len() == TOKEN_CHARS
        && raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn link_event(
    account_id: Uuid,
    action: &str,
    outcome: Outcome,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    // Pemegang tautan tidak masuk (tidak ada sesi): aktor sistem, sumber aplikasi pasien beserta IP (pola pembatalan
    // pemulihan akses HR lewat token, A32-T13).
    Ok(AuditEvent::new(
        EventCode::E04,
        code(action)?,
        Actor::system(),
        ObjectRef::with_uuid(&FACTOR_RESET_POLICY, account_id),
    )
    .outcome(outcome)
    .context(ctx)
    .change(FieldChange::new(
        "account_type",
        None,
        Some(Value::code("patient").map_err(|_| Work::Audit)?),
    )))
}

/// US-207 AC5: pemegang tautan membuka tautan konfirmasi. Reset baru dijadwalkan di sini; sebelumnya nomor lama tetap
/// berlaku. Tautan tidak sah = `LinkInvalid` tanpa efek.
pub async fn confirm(
    deps: &ConfirmDeps<'_>,
    token: &Sensitive<String>,
) -> Result<(), FactorResetError> {
    let ip = deps.client_ip.ok_or_else(|| {
        tracing::error!("client_ip_missing");
        FactorResetError::Unavailable
    })?;
    let ctx = AuditContext::new(
        deps.correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    if !token_shape_ok(token.expose()) {
        refuse(deps, None, &ctx, "malformed").await;
        return Err(FactorResetError::LinkInvalid);
    }
    let hash = crypto::sha256(token.expose().as_bytes());
    // Akun pemilik token dibaca dulu supaya masa tenang ubah email (pool, di luar transaksi) dapat diperiksa; keadaan
    // token dibaca ulang di transaksi berkunci akun.
    let owner = {
        let mut conn = deps
            .pool
            .acquire()
            .await
            .map_err(|_| FactorResetError::Unavailable)?;
        repo::token_target(&mut conn, &hash)
            .await
            .map_err(|_| FactorResetError::Unavailable)?
            .map(|t| t.account_id)
    };
    let Some(owner) = owner else {
        refuse(deps, None, &ctx, "unknown").await;
        return Err(FactorResetError::LinkInvalid);
    };
    let blocked = wa_recovery_blocked_by_email_change(deps.pool, owner)
        .await
        .map_err(|_| FactorResetError::Unavailable)?;
    let now = deps.clock.now();
    let correlation_id = deps.correlation_id;
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_patient(conn, owner)
                .await?
                .ok_or(Work::LinkInvalid("account_gone"))?;
            let target = repo::token_target(conn, &hash)
                .await?
                .ok_or(Work::LinkInvalid("unknown"))?;
            let why = if target.account_id != owner {
                Some("owner_changed")
            } else if target.used {
                Some("used")
            } else if !target.latest {
                Some("superseded")
            } else if !factor_reset_link_fresh(target.requested_at, now) {
                Some("expired")
            } else if locked.status != "active" || locked.anonymized || !locked.bound {
                Some("account_not_active")
            } else if blocked {
                Some("email_recently_changed")
            } else {
                None
            };
            if let Some(w) = why {
                return Err(Work::LinkInvalid(w));
            }
            let clock = FixedClock::new(now);
            let intent_id = record_intent(
                conn,
                &IntentRequest {
                    account_id: owner,
                    realm: IdpRealm::Pasien,
                    kind: IdpJobKind::ResetWaFactor,
                    purpose: IntentPurpose::PatientFactorReset,
                    origin_intent_id: None,
                    actor: IntentActor::SYSTEM,
                    correlation_id,
                },
                &clock,
            )
            .await
            .map_err(|_| Work::Db)?;
            repo::insert_confirmation(
                conn,
                new_id(),
                target.request_id,
                owner,
                intent_id,
                correlation_id.as_uuid(),
            )
            .await
            .map_err(|e| match e {
                // Pembukaan serentak token yang sama: yang kalah melihat tautan sudah dipakai.
                RepoError::Database(Some(c)) if c == "23505" => Work::LinkInvalid("used"),
                _ => Work::Db,
            })?;
            let e = link_event(owner, CONFIRMED_ACTION, Outcome::success(), &tx_ctx)?
                .change(FieldChange::new(
                    "factor_reset_request_id",
                    None,
                    Some(Value::Uuid(target.request_id)),
                ))
                .change(FieldChange::new(
                    "idp_intent_id",
                    None,
                    Some(Value::Uuid(intent_id)),
                ));
            Ok(((), vec![e]))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(AuditedTxError::Work(Work::LinkInvalid(why))) => {
            refuse(deps, Some(owner), &ctx, why).await;
            Err(FactorResetError::LinkInvalid)
        }
        Err(AuditedTxError::Work(Work::Audit) | AuditedTxError::Audit(_)) => {
            Err(FactorResetError::Audit)
        }
        Err(_) => Err(FactorResetError::Unavailable),
    }
}

/// Penolakan pembukaan tautan: security log dengan sebab internal (tanpa token) dan, bila pemilik token dikenal, E-04
/// hasil gagal di transaksi sendiri.
async fn refuse(
    deps: &ConfirmDeps<'_>,
    owner: Option<Uuid>,
    ctx: &AuditContext,
    why: &'static str,
) {
    tracing::warn!(
        account_id = owner.map(|o| o.to_string()),
        reason = why,
        security_relevant = matches!(why, "used" | "superseded" | "unknown"),
        "patient_factor_reset_link_refused"
    );
    let Some(owner) = owner else {
        return;
    };
    let built = Code::new(LINK_INVALID_REASON)
        .map_err(|_| Work::Audit)
        .and_then(|r| link_event(owner, CONFIRM_REFUSED_ACTION, Outcome::failure(r), ctx));
    let Ok(event) = built else {
        tracing::error!("patient_factor_reset_refusal_audit_not_built");
        return;
    };
    for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
        let ev = event.clone();
        let result = in_audited_tx(deps.pool, deps.clock, move |_conn| {
            Box::pin(async move { Ok::<_, Infallible>(((), vec![ev])) })
        })
        .await;
        match result {
            Ok(()) => return,
            Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
            Err(_) => tracing::error!("patient_factor_reset_refusal_audit_not_written"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(confirmed: bool, reset: Option<&str>, reenroll: Option<&str>) -> LatestReset {
        LatestReset {
            requested_at: OffsetDateTime::UNIX_EPOCH,
            confirmed,
            reset_status: reset.map(str::to_string),
            reenroll_status: reenroll.map(str::to_string),
        }
    }

    // trace: US-207 AC5 (keadaan untuk Layanan Pelanggan: menunggu tautan 60 menit, kedaluwarsa tanpa efek, diproses,
    // selesai = tautan pendaftaran nomor baru terkirim; NEG: worker menolak atau gagal = failed)
    #[test]
    fn view_follows_link_and_worker_progress() {
        let t0 = OffsetDateTime::UNIX_EPOCH;
        assert_eq!(view_of(None, t0).state, FactorResetState::None);
        let v = view_of(
            Some(&latest(false, None, None)),
            t0 + time::Duration::minutes(10),
        );
        assert_eq!(v.state, FactorResetState::AwaitingConfirmation);
        assert_eq!(v.expires_at, Some(t0 + time::Duration::minutes(60)));
        let v = view_of(
            Some(&latest(false, None, None)),
            t0 + time::Duration::minutes(60),
        );
        assert_eq!(v.state, FactorResetState::Expired);
        assert_eq!(v.expires_at, None);
        assert_eq!(
            view_of(Some(&latest(true, Some("pending"), None)), t0).state,
            FactorResetState::Processing
        );
        assert_eq!(
            view_of(Some(&latest(true, Some("succeeded"), Some("pending"))), t0).state,
            FactorResetState::Processing
        );
        assert_eq!(
            view_of(
                Some(&latest(true, Some("succeeded"), Some("succeeded"))),
                t0
            )
            .state,
            FactorResetState::Completed
        );
        for (r, n) in [
            (Some("rejected"), None),
            (Some("failed"), None),
            (Some("succeeded"), Some("rejected")),
            (Some("succeeded"), Some("failed")),
        ] {
            assert_eq!(
                view_of(Some(&latest(true, r, n)), t0).state,
                FactorResetState::Failed,
                "{r:?} {n:?}"
            );
        }
    }

    #[test]
    fn token_shape_is_base64url_43() {
        assert!(token_shape_ok(&"a".repeat(43)));
        assert!(token_shape_ok(
            "q3Yd0p9m2bH7xT1cV8sK4nR6wE5aZ0jL2uF9gP3oQ1i"
        ));
        assert!(!token_shape_ok(&"a".repeat(42)));
        assert!(!token_shape_ok(&"a".repeat(44)));
        assert!(!token_shape_ok(&format!("{}=", "a".repeat(42))));
    }

    #[test]
    fn audit_policy_records_reason_name_only() {
        assert!(FACTOR_RESET_POLICY.validate().is_ok());
    }

    #[test]
    fn error_codes_map_to_registered_responses() {
        let rc = |e: FactorResetError| e.response_code().as_str().to_string();
        assert_eq!(
            rc(FactorResetError::Rule(FactorResetRule::ActorNotAllowed)),
            "2003"
        );
        assert_eq!(
            rc(FactorResetError::Rule(FactorResetRule::TargetNotActive)),
            "3005"
        );
        assert_eq!(
            rc(FactorResetError::Rule(FactorResetRule::ResetInProgress)),
            "3005"
        );
        assert_eq!(
            rc(FactorResetError::Rule(
                FactorResetRule::EmailRecentlyChanged
            )),
            "3149"
        );
        assert_eq!(
            rc(FactorResetError::Rule(FactorResetRule::TooManyRequests)),
            "1006"
        );
        assert_eq!(rc(FactorResetError::LinkInvalid), "3148");
    }
}
