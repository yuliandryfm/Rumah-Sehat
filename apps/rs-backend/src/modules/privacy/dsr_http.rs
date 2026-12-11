//! Handler permintaan hak subjek data sisi pasien (`/patient/v1/data-subject-requests`, US-1602). Setiap rute
//! berkebijakan (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum handler.
//! Handler hanya mengurai DTO, memanggil satu fungsi service, dan memetakan hasil ke envelope ADR-034. Respons
//! tidak boleh disimpan cache (memuat keterangan pemohon).

use super::dsr_dto::{
    DsrDetailDto, DsrDetailEnvelope, DsrListEnvelope, DsrPageParams, DsrSubmitRequest,
    DsrSubmittedEnvelope, DsrSummaryDto,
};
use super::dsr_service::{self as svc, Ctx, SubmitInput};
use super::error::RequestError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::data_subject_request(),
            routes!(patient_list, patient_submit),
        )
        .routes(policy::data_subject_request(), routes!(patient_detail))
}

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa keterangan, ID subjek, atau nomor permintaan di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "data_subject_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error<E>(_: E) -> RequestError {
    RequestError::Internal("data_subject_request_dto")
}

/// Dependensi use case; tanpa pemasangan `AppState::with_data_subject_requests` endpoint `503` (bukan tanpa
/// enkripsi).
fn ctx(state: &AppState) -> Result<Ctx<'_>, RequestError> {
    let keyring = state
        .data_subject_request_keyring()
        .ok_or(RequestError::Unavailable)?;
    Ok(Ctx {
        pool: state.pool(),
        clock: state.clock(),
        keyring,
    })
}

fn body_error(e: &JsonRejection) -> RequestError {
    match e {
        e if crate::http_support::json_body_too_large(e) => RequestError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => RequestError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan (dapat memuat potongan keterangan).
        JsonRejection::JsonDataError(_) => RequestError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RequestError::BadRequest,
    }
}

fn query_error() -> RequestError {
    RequestError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Mengajukan permintaan hak subjek data untuk diri sendiri atau anggota keluarga (US-1602 AC1). Wajib didahului
/// autentikasi ulang dengan password: token dengan `auth_time` lebih tua dari 5 menit atau tanpa `auth_time` dijawab
/// `401` `2008` tanpa efek. Permintaan berstatus "Diterima"; batas waktunya 3 x 24 jam (US-1603 AC1, AC4).
#[utoipa::path(
    post,
    path = "/patient/v1/data-subject-requests",
    tag = "data-subject-request",
    operation_id = "data_subject_request_create",
    security(("bearer" = [])),
    request_body(content = DsrSubmitRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Permintaan diterima; status Diterima dan batas waktu dikembalikan.", body = DsrSubmittedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun nonaktif, atau perlu autentikasi ulang (2008).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien, atau penerima layanan tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Jenis, penerima layanan, atau keterangan tidak valid (keterangan paling banyak 2000 karakter).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_submit(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<DsrSubmitRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let care_recipient_id = tri!(
        &state,
        cid,
        Uuid::parse_str(&req.care_recipient_id).map_err(|_| {
            RequestError::Validation(vec![FieldError::new(
                "care_recipient_id",
                "invalid_format",
                "ID penerima layanan tidak valid",
            )])
        })
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::submit(
            &c,
            &principal,
            SubmitInput {
                request_type: req.request_type,
                care_recipient_id,
                detail: req.detail.as_deref(),
            },
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        DsrSummaryDto::from_submitted(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::created(dto).with_correlation_id(cid)).into_response())
}

/// Permintaan hak subjek data milik pemanggil, terbaru lebih dulu (US-1602 AC2).
#[utoipa::path(
    get,
    path = "/patient/v1/data-subject-requests",
    tag = "data-subject-request",
    operation_id = "data_subject_request_list",
    security(("bearer" = [])),
    params(DsrPageParams),
    responses(
        (status = 200, description = "Daftar permintaan milik pemanggil.", body = DsrListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<DsrPageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let after = tri!(
        &state,
        cid,
        p.cursor
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|_| RequestError::Validation(vec![FieldError::new(
                "cursor",
                "invalid_format",
                "Cursor tidak valid",
            )]))
    );
    let c = tri!(&state, cid, ctx(&state));
    let (items, meta) = tri!(
        &state,
        cid,
        svc::list_own(&c, &principal, after, p.limit).await
    );
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(DsrSummaryDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(dto_error)
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Detail permintaan milik pemanggil beserta tahap penanganannya (US-1602 AC2). Permintaan milik pasien lain
/// dijawab 404 (KU-03).
#[utoipa::path(
    get,
    path = "/patient/v1/data-subject-requests/{request_id}",
    tag = "data-subject-request",
    operation_id = "data_subject_request_get",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "Detail permintaan.", body = DsrDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn patient_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| RequestError::NotFound)
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::own_request(&c, &principal, id).await);
    let dto = tri!(&state, cid, DsrDetailDto::from_view(v).map_err(dto_error));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
