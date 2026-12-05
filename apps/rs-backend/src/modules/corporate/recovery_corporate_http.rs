//! Handler pemulihan akses HR di member area HR (A32-T13b; rancangan §3.4; ADR-032 butir 7.3):
//! `GET /v1/corporate/access-recovery-requests`, `POST .../{request_id}/peer-responses` (wajib autentikasi ulang,
//! `401` `2008`), dan `POST .../{request_id}/cancel`. Kebijakan `policy::hr_recovery` (HR perusahaan Aktif);
//! perusahaan selalu dari keanggotaan sesi. ID bukan UUID, tidak ada, atau milik perusahaan lain = `404` `3001`.
//! Setiap rute terdaftar di harness isolasi `tests/corporate_isolation.rs` (H-18). Flag
//! `CORPORATE_RECOVERY_ENABLED` tidak menutup rute ini (KEPUTUSAN-914): permintaan yang ada tetap dapat dijawab
//! dan dibatalkan.

use super::policy;
use super::recovery_corporate::{
    self as corporate, HrCtx, HrRecoveryList, OwnRequestView, PeerAnswer, PeerRequestView,
};
use super::recovery_service::RecoveryError;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_recovery(), routes!(list_recovery_requests))
        .routes(policy::hr_recovery(), routes!(respond_recovery_request))
        .routes(policy::hr_recovery(), routes!(cancel_recovery_request))
}

fn ctx<'a>(state: &'a AppState, addr: &ClientAddr) -> Result<HrCtx<'a>, RecoveryError> {
    let services = state
        .corporate_recovery()
        .ok_or(RecoveryError::Unavailable)?;
    Ok(HrCtx {
        pool: state.pool(),
        clock: state.clock(),
        timings: services.timings,
        client_ip: addr.0,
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

fn fail(state: &AppState, cid: CorrelationId, e: RecoveryError) -> Response {
    if let RecoveryError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_recovery_hr_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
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

/// Permintaan terbuka HR lain di perusahaan Anda: menunggu jawaban Anda, atau sudah Anda konfirmasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PeerRecoveryRequestDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    request_id: String,
    /// Identitas akun pemohon dari data akun: nama akun, atau email tersamar (`b***@domain`). Bukan isian
    /// formulir pemohon.
    requester: String,
    #[schema(format = DateTime)]
    created_at: String,
    /// Status permintaan. Konfirmasi hanya diterima saat `new` atau `awaiting_verification`; penolakan dan
    /// pembatalan diterima di keempat status.
    status: OwnRecoveryStatusDto,
}

/// Status permintaan pemulihan terbuka (milik Anda atau milik HR lain di perusahaan Anda). Nama skema
/// dipertahankan demi kompatibilitas kontrak (KEPUTUSAN-1070).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum OwnRecoveryStatusDto {
    /// Baru, belum diambil Layanan Pelanggan.
    New,
    /// Sedang diverifikasi Layanan Pelanggan.
    AwaitingVerification,
    /// Terverifikasi, menunggu persetujuan Verifikator.
    Verified,
    /// Disetujui; dieksekusi sesudah masa tunggu.
    Approved,
}

/// Permintaan terbuka milik Anda (dapat dibatalkan bila Anda tidak mengajukannya atau sudah menemukan ponsel).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct OwnRecoveryRequestDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    request_id: String,
    status: OwnRecoveryStatusDto,
    #[schema(format = DateTime)]
    created_at: String,
}

/// Daftar permintaan pemulihan akses terbuka di perusahaan Anda.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrRecoveryListDto {
    awaiting_my_response: Vec<PeerRecoveryRequestDto>,
    my_open_requests: Vec<OwnRecoveryRequestDto>,
    /// Permintaan terbuka HR lain yang sudah Anda konfirmasi. Anda masih dapat membatalkannya selama permintaan
    /// belum selesai, termasuk selama masa tunggu.
    confirmed_by_me: Vec<PeerRecoveryRequestDto>,
}

/// Status terbuka untuk respons; status final tidak pernah ada di daftar terbuka.
fn open_status(
    s: super::recovery_domain::RecoveryStatus,
) -> Result<OwnRecoveryStatusDto, RecoveryError> {
    use super::recovery_domain::RecoveryStatus as S;
    match s {
        S::New => Ok(OwnRecoveryStatusDto::New),
        S::AwaitingVerification => Ok(OwnRecoveryStatusDto::AwaitingVerification),
        S::Verified => Ok(OwnRecoveryStatusDto::Verified),
        S::Approved => Ok(OwnRecoveryStatusDto::Approved),
        _ => Err(RecoveryError::Internal("closed_in_open_list")),
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar pemulihan akses HR.
    HrRecoveryListEnvelope {
        data: HrRecoveryListDto
    }
);

impl HrRecoveryListDto {
    fn from_view(v: HrRecoveryList) -> Result<Self, RecoveryError> {
        let peer = |p: PeerRequestView| {
            Ok::<_, RecoveryError>(PeerRecoveryRequestDto {
                request_id: p.request_id.hyphenated().to_string(),
                requester: p.requester_display,
                created_at: ts(p.created_at)?,
                status: open_status(p.status)?,
            })
        };
        let own = |o: OwnRequestView| {
            Ok::<_, RecoveryError>(OwnRecoveryRequestDto {
                request_id: o.request_id.hyphenated().to_string(),
                status: open_status(o.status)?,
                created_at: ts(o.created_at)?,
            })
        };
        Ok(Self {
            awaiting_my_response: v
                .awaiting_my_response
                .into_iter()
                .map(peer)
                .collect::<Result<_, _>>()?,
            my_open_requests: v
                .my_open_requests
                .into_iter()
                .map(own)
                .collect::<Result<_, _>>()?,
            confirmed_by_me: v
                .confirmed_by_me
                .into_iter()
                .map(peer)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Jawaban rekan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PeerAnswerDto {
    /// Benar, permintaan ini diajukan rekan saya.
    Confirm,
    /// Bukan, saya tidak mengenali permintaan ini (permintaan langsung dihentikan).
    Reject,
}

/// Isian jawaban rekan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PeerResponseRequest {
    response: PeerAnswerDto,
}

/// Hasil aksi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HrRecoveryActionDto {
    #[schema(example = "recorded")]
    status: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons aksi HR atas permintaan pemulihan akses.
    HrRecoveryActionEnvelope {
        data: HrRecoveryActionDto
    }
);

/// Permintaan pemulihan akses terbuka di perusahaan Anda: milik HR lain yang belum Anda jawab, milik Anda
/// sendiri, dan milik HR lain yang sudah Anda konfirmasi (dapat Anda batalkan).
#[utoipa::path(
    get,
    path = "/v1/corporate/access-recovery-requests",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Permintaan terbuka di perusahaan pemanggil.", body = HrRecoveryListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif, atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_recovery_requests(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    scope: CorporateScope,
) -> Response {
    let r = match ctx(&state, &addr) {
        Ok(c) => corporate::list_for_hr(&c, &scope)
            .await
            .and_then(HrRecoveryListDto::from_view),
        Err(e) => Err(e),
    };
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Jawaban rekan HR atas permintaan pemulihan akses HR lain di perusahaan yang sama. Wajib login ulang dalam
/// 5 menit terakhir.
#[utoipa::path(
    post,
    path = "/v1/corporate/access-recovery-requests/{request_id}/peer-responses",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_peer_respond",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    request_body(content = PeerResponseRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Jawaban tercatat; penolakan menghentikan permintaan.", body = HrRecoveryActionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2008: autentikasi ulang diperlukan (login dalam 5 menit terakhir); atau belum login, sesi dicabut, akun/perusahaan nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: permintaan tidak ada, milik perusahaan lain, atau milik Anda sendiri.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan sudah selesai atau sudah Anda jawab. 3005 juga untuk konfirmasi sesudah permintaan terverifikasi. 3117 (hanya konfirmasi): Anda tidak dapat menjadi saksi untuk permintaan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn respond_recovery_request(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    scope: CorporateScope,
    Path(raw): Path<String>,
    body: Result<Json<PeerResponseRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let c = ctx(&state, &addr)?;
        let id = request_id(&raw)?;
        let answer = body
            .map_err(|e| body_error(&e))
            .map(|Json(req)| match req.response {
                PeerAnswerDto::Confirm => PeerAnswer::Confirm,
                PeerAnswerDto::Reject => PeerAnswer::Reject,
            });
        corporate::respond_as_peer(&c, &scope, id, answer).await
    }
    .await;
    match r {
        Ok(()) => no_store(
            ApiSuccess(
                Success::ok(HrRecoveryActionDto { status: "recorded" }).with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Pembatalan permintaan pemulihan akses oleh pemilik (sesi sendiri) atau HR rekan di perusahaan yang sama.
#[utoipa::path(
    post,
    path = "/v1/corporate/access-recovery-requests/{request_id}/cancel",
    tag = "corporate-access-recovery",
    operation_id = "corporate_access_recovery_hr_cancel",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan pemulihan (UUID).")),
    responses(
        (status = 200, description = "Permintaan dibatalkan.", body = HrRecoveryActionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: permintaan tidak ada atau milik perusahaan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: permintaan sudah selesai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_recovery_request(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let c = ctx(&state, &addr)?;
        let id = request_id(&raw)?;
        corporate::cancel_by_session(&c, &scope, id).await
    }
    .await;
    match r {
        Ok(()) => no_store(
            ApiSuccess(
                Success::ok(HrRecoveryActionDto {
                    status: "cancelled",
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}
