//! Handler pemulihan akses HR di backoffice (`/backoffice/v1/corporate-access-recovery-requests*`, realm `admin`;
//! A32-T13b bagian 3; rancangan §3.3, §3.5–§3.7; ADR-032 butir 7.3). Kebijakan per rute (`policy.rs`):
//! baca dan batal = Layanan Pelanggan atau Verifikator; catat, ambil, verifikasi = Layanan Pelanggan; bukti
//! kewenangan, setujui, tolak, tutup penyalahgunaan = Verifikator (`[USER]` Q-02 A). Sub-peran lain `403`, realm
//! lain `401` (middleware). Email akun HR selalu tersamar (KEPUTUSAN-911). ID bukan UUID atau tidak ada = `404`.
//! Respons `Cache-Control: no-store`.

use super::domain::QueueCursor;
use super::dto::{DocumentUrlDto, DocumentUrlEnvelope};
use super::policy;
use super::recovery_domain::{Channel, ReasonCode, RecoveryStatus};
use super::recovery_service::RecoveryError;
use super::recovery_staff::{
    self as staff, DetailView, QueueItemView, RejectReason, Route, SimpleAction, StaffCtx,
    StaffSubmission, VerificationInput,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Sensitive, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::recovery_staff(), routes!(recovery_queue))
        .routes(
            policy::recovery_customer_service(),
            routes!(recovery_record),
        )
        .routes(policy::recovery_staff(), routes!(recovery_detail))
        .routes(policy::recovery_customer_service(), routes!(recovery_claim))
        .routes(
            policy::recovery_customer_service(),
            routes!(recovery_verify),
        )
        .routes(policy::verifier(), routes!(recovery_proof_url))
        .routes(policy::verifier(), routes!(recovery_approve))
        .routes(policy::verifier(), routes!(recovery_reject))
        .routes(policy::verifier(), routes!(recovery_close_as_abuse))
        .routes(policy::recovery_staff(), routes!(recovery_cancel))
}

fn ctx(state: &AppState) -> Result<StaffCtx<'_>, RecoveryError> {
    Ok(StaffCtx {
        pool: state.pool(),
        clock: state.clock(),
        services: state
            .corporate_recovery()
            .ok_or(RecoveryError::Unavailable)?,
        files: state.files(),
    })
}

fn request_id(raw: &str) -> Result<Uuid, RecoveryError> {
    Uuid::parse_str(raw).map_err(|_| RecoveryError::NotFound)
}

fn ts(t: OffsetDateTime) -> Result<String, RecoveryError> {
    t.format(&Rfc3339)
        .map_err(|_| RecoveryError::Internal("timestamp"))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn fail(state: &AppState, cid: CorrelationId, e: RecoveryError) -> Response {
    if let RecoveryError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_recovery_staff_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn done(
    state: &AppState,
    cid: CorrelationId,
    r: Result<(), RecoveryError>,
    status: &'static str,
) -> Response {
    match r {
        Ok(()) => ok(cid, StaffActionDto { status }),
        Err(e) => fail(state, cid, e),
    }
}

fn body_error(e: &JsonRejection) -> RecoveryError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RecoveryError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RecoveryError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => RecoveryError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RecoveryError::BadRequest,
    }
}

fn body<T>(b: Result<Json<T>, JsonRejection>) -> Result<T, RecoveryError> {
    b.map(|Json(v)| v).map_err(|e| body_error(&e))
}

// --- DTO ----------------------------------------------------------------------------------------------------------

/// Status permintaan pemulihan.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RecoveryStatusDto {
    New,
    AwaitingVerification,
    Verified,
    Approved,
    Executed,
    Rejected,
    Cancelled,
    Expired,
    ClosedAbuse,
}

impl RecoveryStatusDto {
    const fn from_domain(s: RecoveryStatus) -> Self {
        match s {
            RecoveryStatus::New => Self::New,
            RecoveryStatus::AwaitingVerification => Self::AwaitingVerification,
            RecoveryStatus::Verified => Self::Verified,
            RecoveryStatus::Approved => Self::Approved,
            RecoveryStatus::Executed => Self::Executed,
            RecoveryStatus::Rejected => Self::Rejected,
            RecoveryStatus::Cancelled => Self::Cancelled,
            RecoveryStatus::Expired => Self::Expired,
            RecoveryStatus::ClosedAbuse => Self::ClosedAbuse,
        }
    }

    const fn to_domain(self) -> RecoveryStatus {
        match self {
            Self::New => RecoveryStatus::New,
            Self::AwaitingVerification => RecoveryStatus::AwaitingVerification,
            Self::Verified => RecoveryStatus::Verified,
            Self::Approved => RecoveryStatus::Approved,
            Self::Executed => RecoveryStatus::Executed,
            Self::Rejected => RecoveryStatus::Rejected,
            Self::Cancelled => RecoveryStatus::Cancelled,
            Self::Expired => RecoveryStatus::Expired,
            Self::ClosedAbuse => RecoveryStatus::ClosedAbuse,
        }
    }
}

/// Parameter antrean.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct RecoveryQueueParams {
    /// Saring menurut status (bawaan: semua).
    #[param(inline)]
    status: Option<RecoveryStatusDto>,
    /// `true` = hanya permintaan yang perlu diselidiki: kode alasan riwayat status terakhirnya penolakan rekan,
    /// pembatalan rekan, atau pembatalan pemilik (lewat tautan email atau member area). Dapat digabung dengan
    /// `status`; urutan dan cursor sama. Bawaan `false` (tanpa saringan).
    investigate: Option<bool>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Satu permintaan di antrean petugas (tanpa isian pemohon).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RecoveryQueueItemDto {
    request_id: String,
    status: RecoveryStatusDto,
    #[schema(example = "public_form")]
    channel: String,
    corporate_client_id: String,
    corporate_legal_name: String,
    /// Email akun HR tersamar (`b***@domain`).
    #[schema(example = "b***@contoh.co.id")]
    requester_email_masked: String,
    /// Kode alasan transisi terakhir (bila ada).
    last_reason_code: Option<String>,
    #[schema(format = DateTime)]
    created_at: String,
    #[schema(format = DateTime)]
    updated_at: String,
}

envelope_schema!(
    /// Bentuk dokumentasi respons antrean pemulihan akses HR.
    RecoveryQueueEnvelope {
        page: RecoveryQueueItemDto,
        RecoveryQueueData
    }
);

impl RecoveryQueueItemDto {
    fn from_view(v: QueueItemView) -> Result<Self, RecoveryError> {
        Ok(Self {
            request_id: v.request_id.hyphenated().to_string(),
            status: RecoveryStatusDto::from_domain(v.status),
            channel: v.channel,
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            corporate_legal_name: v.corporate_legal_name,
            requester_email_masked: v.requester_email_masked,
            last_reason_code: v.last_reason_code,
            created_at: ts(v.created_at)?,
            updated_at: ts(v.updated_at)?,
        })
    }
}

/// Isian pemohon apa adanya; BELUM DIVERIFIKASI, bukan identitas (rancangan R2.5).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct UnverifiedRequesterInputDto {
    /// Nama yang diketik pemohon (`null` bila kunci data sudah dimusnahkan).
    name: Option<String>,
    note: Option<String>,
}

/// Jawaban rekan HR (tanpa identitas rekan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PeerResponseDto {
    peer_response_id: String,
    #[schema(example = "confirm")]
    response: String,
    #[schema(format = DateTime)]
    created_at: String,
}

/// Verifikasi tercatat.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct VerificationDto {
    verification_id: String,
    #[schema(example = "j1")]
    route: String,
    #[schema(example = "confirmed")]
    outcome: String,
    /// Dicatat oleh akun pemanggil.
    verified_by_me: bool,
    /// Verifikasi yang menjadi dasar status `verified` (dan persetujuan).
    bound: bool,
    /// Nama penerima telepon balik (J3).
    contact_name: Option<String>,
    note: Option<String>,
    #[schema(format = DateTime)]
    created_at: String,
}

/// Riwayat status.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RecoveryHistoryDto {
    version: i32,
    from_status: Option<RecoveryStatusDto>,
    to_status: RecoveryStatusDto,
    reason_code: Option<String>,
    #[schema(example = "rs_admin")]
    actor_type: String,
    #[schema(format = DateTime)]
    created_at: String,
}

/// Detail permintaan untuk petugas.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RecoveryDetailDto {
    request_id: String,
    status: RecoveryStatusDto,
    channel: String,
    #[schema(example = "lost_number")]
    reason_code: String,
    #[schema(format = DateTime)]
    created_at: String,
    unverified_requester_input: UnverifiedRequesterInputDto,
    /// Identitas akun HR dari data akun: nama akun, atau email tersamar.
    account_display: String,
    #[schema(example = "b***@contoh.co.id")]
    account_email_masked: String,
    corporate_client_id: String,
    corporate_legal_name: String,
    /// Nomor telepon kantor dari berkas perusahaan, untuk telepon balik J3. Hanya untuk Layanan Pelanggan.
    office_phone: Option<String>,
    /// Jumlah HR aktif lain di perusahaan (dihitung apa adanya).
    other_active_hr: i64,
    /// Waktu paling awal J3 boleh dicatat.
    #[schema(format = DateTime)]
    j3_available_at: String,
    /// Nomor kantor dikoreksi dalam jendela blokir (J3 tidak dapat dipakai, `3118`).
    office_phone_recently_changed: bool,
    /// Pemohon adalah pendaftar berkas perusahaan (syarat J3, `3119`).
    requester_is_registrant: bool,
    /// Permintaan dicatat akun pemanggil (tidak boleh memverifikasi).
    recorded_by_me: bool,
    peer_responses: Vec<PeerResponseDto>,
    verifications: Vec<VerificationDto>,
    #[schema(format = DateTime)]
    approved_at: Option<String>,
    history: Vec<RecoveryHistoryDto>,
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail pemulihan akses HR.
    RecoveryDetailEnvelope {
        data: RecoveryDetailDto
    }
);

fn status_dto(s: &str) -> Result<RecoveryStatusDto, RecoveryError> {
    RecoveryStatus::parse(s)
        .map(RecoveryStatusDto::from_domain)
        .ok_or(RecoveryError::Internal("corrupt_row"))
}

fn reveal(v: Option<Sensitive<String>>) -> Option<String> {
    v.map(Sensitive::into_inner)
}

impl RecoveryDetailDto {
    fn from_view(v: DetailView) -> Result<Self, RecoveryError> {
        Ok(Self {
            request_id: v.request_id.hyphenated().to_string(),
            status: RecoveryStatusDto::from_domain(v.status),
            channel: v.channel,
            reason_code: v.reason_code,
            created_at: ts(v.created_at)?,
            unverified_requester_input: UnverifiedRequesterInputDto {
                name: reveal(v.requester_input_name),
                note: reveal(v.requester_input_note),
            },
            account_display: v.account_display,
            account_email_masked: v.account_email_masked,
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            corporate_legal_name: v.corporate_legal_name,
            office_phone: reveal(v.office_phone),
            other_active_hr: v.other_active_hr,
            j3_available_at: ts(v.j3_available_at)?,
            office_phone_recently_changed: v.office_phone_recently_changed,
            requester_is_registrant: v.requester_is_registrant,
            recorded_by_me: v.recorded_by_me,
            peer_responses: v
                .peers
                .into_iter()
                .map(|p| {
                    Ok(PeerResponseDto {
                        peer_response_id: p.id.hyphenated().to_string(),
                        response: p.response,
                        created_at: ts(p.created_at)?,
                    })
                })
                .collect::<Result<_, RecoveryError>>()?,
            verifications: v
                .verifications
                .into_iter()
                .map(|x| {
                    Ok(VerificationDto {
                        verification_id: x.id.hyphenated().to_string(),
                        route: x.route,
                        outcome: x.outcome,
                        verified_by_me: x.verified_by_me,
                        bound: x.bound,
                        contact_name: reveal(x.contact_name),
                        note: reveal(x.note),
                        created_at: ts(x.created_at)?,
                    })
                })
                .collect::<Result<_, RecoveryError>>()?,
            approved_at: v.approved_at.map(ts).transpose()?,
            history: v
                .history
                .into_iter()
                .map(|h| {
                    Ok(RecoveryHistoryDto {
                        version: h.version,
                        from_status: h.from_status.as_deref().map(status_dto).transpose()?,
                        to_status: status_dto(&h.to_status)?,
                        reason_code: h.reason_code,
                        actor_type: h.actor_type,
                        created_at: ts(h.created_at)?,
                    })
                })
                .collect::<Result<_, RecoveryError>>()?,
        })
    }
}

/// Kanal resmi tempat HR menghubungi Layanan Pelanggan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum StaffChannelDto {
    StaffPhone,
    StaffEmail,
}

/// Alasan pemulihan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum StaffReasonDto {
    LostNumber,
    ChangedNumber,
    Other,
}

/// Isian pencatatan permintaan oleh Layanan Pelanggan.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RecordRecoveryRequest {
    /// Email akun HR yang disebut penelepon.
    #[schema(example = "budi@contoh.co.id")]
    email: String,
    /// Nama penelepon apa adanya (belum diverifikasi).
    requester_name: String,
    reason_code: StaffReasonDto,
    channel: StaffChannelDto,
    note: Option<String>,
}

/// Rute verifikasi.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RouteDto {
    /// Konfirmasi rekan HR aktif.
    J1,
    /// Telepon balik ke nomor kantor (hanya pendaftar, tanpa HR aktif lain atau jendela rekan lewat).
    J3,
}

/// Hasil verifikasi.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum OutcomeDto {
    Confirmed,
    Failed,
}

/// Isian verifikasi oleh Layanan Pelanggan.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct VerifyRecoveryRequest {
    route: RouteDto,
    outcome: OutcomeDto,
    /// J1: ID jawaban rekan `confirm` untuk permintaan ini.
    peer_response_id: Option<String>,
    /// J3: nomor kantor dari berkas perusahaan sudah ditelepon.
    #[serde(default)]
    office_phone_called: bool,
    /// J3: penerima telepon membenarkan permintaan.
    #[serde(default)]
    requester_confirmed_in_person: bool,
    /// J3: nama penerima telepon.
    contact_name: Option<String>,
    note: Option<String>,
}

/// Isian persetujuan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ApproveRecoveryRequest {
    /// J3: nama pada bukti kewenangan cocok dengan penerima telepon balik (wajib `true` untuk J3).
    #[serde(default)]
    registrant_match: bool,
}

/// Alasan penolakan (daftar teknis sementara, KEPUTUSAN-957).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RejectReasonDto {
    VerificationFailed,
    IdentityMismatch,
    Duplicate,
    Other,
}

/// Isian penolakan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RejectRecoveryRequest {
    reason: RejectReasonDto,
}

/// Hasil aksi petugas.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StaffActionDto {
    #[schema(example = "recorded")]
    status: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons aksi petugas atas permintaan pemulihan akses HR.
    StaffActionEnvelope {
        data: StaffActionDto
    }
);

// --- Handler ------------------------------------------------------------------------------------------------------

/// Antrean permintaan pemulihan akses HR, terlama diperbarui lebih dulu. Email akun HR tersamar.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-access-recovery-requests",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_queue",
    security(("bearer" = [])),
    params(RecoveryQueueParams),
    responses(
        (status = 200, description = "Antrean.", body = RecoveryQueueEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    params: Result<Query<RecoveryQueueParams>, QueryRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let Query(p) = params.map_err(|_| {
            RecoveryError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let cursor = match p.cursor.as_deref().map(QueueCursor::parse) {
            None => None,
            Some(Some(c)) => Some(c),
            Some(None) => {
                return Err(RecoveryError::Validation(vec![FieldError::new(
                    "cursor",
                    "invalid_format",
                    "Cursor tidak valid",
                )]));
            }
        };
        let (items, meta) = staff::queue(
            &c,
            p.status.map(RecoveryStatusDto::to_domain),
            p.investigate.unwrap_or(false),
            cursor,
            p.limit,
        )
        .await?;
        let items = items
            .into_iter()
            .map(RecoveryQueueItemDto::from_view)
            .collect::<Result<Vec<_>, _>>()?;
        Ok((items, meta))
    }
    .await;
    match r {
        Ok((d, meta)) => {
            no_store(ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencatat permintaan dari telepon atau email resmi (Layanan Pelanggan). Jawaban seragam `202` apa pun keadaan
/// akun yang disebut (anti-enumerasi, KEPUTUSAN-904).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_record",
    security(("bearer" = [])),
    request_body(content = RecordRecoveryRequest, content_type = "application/json"),
    responses(
        (status = 202, description = "Diterima. Bila akun memenuhi syarat, permintaan tercatat dan muncul di antrean.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Fitur pemulihan akses belum dinyalakan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3117: email akun HR sama dengan email akun Anda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun Anda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_record(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    b: Result<Json<RecordRecoveryRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let req = body(b)?;
        let input = StaffSubmission {
            email: Sensitive::new(req.email),
            requester_name: Sensitive::new(req.requester_name),
            reason: match req.reason_code {
                StaffReasonDto::LostNumber => ReasonCode::LostNumber,
                StaffReasonDto::ChangedNumber => ReasonCode::ChangedNumber,
                StaffReasonDto::Other => ReasonCode::Other,
            },
            channel: match req.channel {
                StaffChannelDto::StaffPhone => Channel::StaffPhone,
                StaffChannelDto::StaffEmail => Channel::StaffEmail,
            },
            note: req.note.map(Sensitive::new),
        };
        staff::record(&c, &principal, &input).await
    }
    .await;
    match r {
        Ok(()) => no_store(
            ApiSuccess(
                Success::accepted(StaffActionDto { status: "accepted" }).with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail permintaan. Isian pemohon diberi label belum diverifikasi; membuka detail tercatat (E-05).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_get",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "Detail.", body = RecoveryDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        RecoveryDetailDto::from_view(staff::detail(&c, &principal, id).await?)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengambil permintaan baru untuk diverifikasi (Layanan Pelanggan).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/claim",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_claim",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "Permintaan menunggu verifikasi.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan bukan berstatus baru. 3117: email akun HR sama dengan email akun Anda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_claim(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        staff::simple_action(&c, &principal, id, SimpleAction::Claim).await
    }
    .await;
    done(&state, cid, r, "awaiting_verification")
}

/// Mencatat hasil verifikasi J1 (konfirmasi rekan) atau J3 (telepon balik) oleh Layanan Pelanggan. Hasil
/// `confirmed` memindahkan permintaan ke `verified`.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/verifications",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_verify",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    request_body(content = VerifyRecoveryRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Verifikasi tercatat.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan tidak menunggu verifikasi atau perusahaan tidak Aktif. 3117: Anda pencatat permintaan, email akun Anda sama dengan email akun HR, atau saksi J1 tidak lagi memenuhi syarat. 3118: nomor kantor baru diubah (J3). 3119: pemohon bukan pendaftar perusahaan (J3). 3120: konfirmasi rekan masih ditunggu (J3).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau kombinasi rute tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak permintaan dari akun Anda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_verify(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    b: Result<Json<VerifyRecoveryRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        let req = body(b)?;
        let peer_response_id = match req.peer_response_id.as_deref() {
            None => None,
            Some(s) => Some(Uuid::parse_str(s).map_err(|_| {
                RecoveryError::Validation(vec![FieldError::new(
                    "peer_response_id",
                    "invalid_format",
                    "Harus UUID",
                )])
            })?),
        };
        let input = VerificationInput {
            route: match req.route {
                RouteDto::J1 => Route::J1,
                RouteDto::J3 => Route::J3,
            },
            confirmed: matches!(req.outcome, OutcomeDto::Confirmed),
            peer_response_id,
            office_phone_called: req.office_phone_called,
            requester_confirmed_in_person: req.requester_confirmed_in_person,
            contact_name: req.contact_name.map(Sensitive::new),
            note: req.note.map(Sensitive::new),
        };
        staff::verify(&c, &principal, id, &input).await
    }
    .await;
    done(&state, cid, r, "recorded")
}

/// URL unduh bukti kewenangan pendaftar berumur pendek untuk persetujuan J3 (Verifikator). Pembukaan tercatat
/// (E-05) dan menjadi syarat persetujuan J3.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/authority-proof-url",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_authority_proof_url",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = DocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada, tidak diverifikasi lewat J3, atau perusahaan tidak punya bukti kewenangan aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan tidak berstatus terverifikasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_proof_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        let t = staff::proof_url(&c, &principal, id).await?;
        DocumentUrlDto::from_ticket(t).map_err(|_| RecoveryError::Internal("proof_url_dto"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyetujui permintaan terverifikasi (Verifikator, bukan pemverifikasi atau pencatat). Eksekusi dijadwalkan
/// sesudah masa tunggu.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/approve",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_approve",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    request_body(content = ApproveRecoveryRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Disetujui.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan tidak berstatus terverifikasi, sudah disetujui, atau perusahaan/keanggotaan berubah. 3117: Anda pemverifikasi, pencatat, atau terkait akun HR, atau saksi J1 tidak lagi memenuhi syarat. 3118: nomor kantor baru diubah (J3). 3119: pemohon bukan pendaftar perusahaan (J3).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "J3: bukti kewenangan belum Anda buka sesudah verifikasi, atau kecocokan nama belum dinyatakan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_approve(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    b: Result<Json<ApproveRecoveryRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        let req = body(b)?;
        staff::approve(&c, &principal, id, req.registrant_match).await
    }
    .await;
    done(&state, cid, r, "approved")
}

/// Menolak permintaan (Verifikator).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/reject",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_reject",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    request_body(content = RejectRecoveryRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ditolak.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan sudah disetujui atau selesai. 3117: email akun Anda sama dengan email akun HR.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_reject(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    b: Result<Json<RejectRecoveryRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        let reason = match body(b)?.reason {
            RejectReasonDto::VerificationFailed => RejectReason::VerificationFailed,
            RejectReasonDto::IdentityMismatch => RejectReason::IdentityMismatch,
            RejectReasonDto::Duplicate => RejectReason::Duplicate,
            RejectReasonDto::Other => RejectReason::Other,
        };
        staff::simple_action(&c, &principal, id, SimpleAction::Reject(reason)).await
    }
    .await;
    done(&state, cid, r, "rejected")
}

/// Menutup permintaan sebagai penyalahgunaan (Verifikator).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/close-as-abuse",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_close_as_abuse",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "Ditutup sebagai penyalahgunaan.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan sudah disetujui atau selesai. 3117: email akun Anda sama dengan email akun HR.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_close_as_abuse(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        staff::simple_action(&c, &principal, id, SimpleAction::CloseAsAbuse).await
    }
    .await;
    done(&state, cid, r, "closed_abuse")
}

/// Membatalkan permintaan terbuka (Layanan Pelanggan atau Verifikator), termasuk yang sudah disetujui sebelum
/// dieksekusi.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-access-recovery-requests/{request_id}/cancel",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_staff_cancel",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "Dibatalkan.", body = StaffActionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Layanan Pelanggan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan sudah selesai. 3117: email akun Anda sama dengan email akun HR.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn recovery_cancel(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state)?;
        let id = request_id(&raw)?;
        staff::simple_action(&c, &principal, id, SimpleAction::Cancel).await
    }
    .await;
    done(&state, cid, r, "cancelled")
}
