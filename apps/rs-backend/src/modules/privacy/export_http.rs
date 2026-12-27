//! Handler salinan data pribadi sisi pasien (`/patient/v1/data-subject-requests/{request_id}/data-export`, US-1604).
//! Setiap rute berkebijakan (`policy.rs`); token, status akun, dan sesi ditegakkan middleware crate `authz` sebelum
//! handler. Handler hanya mengurai DTO, memanggil satu fungsi service, dan memetakan hasil ke envelope ADR-034.
//! Respons tidak boleh disimpan cache (URL unduh rahasia).

use super::export_dto::{
    DataExportAvailabilityDto, DataExportAvailabilityEnvelope, DataExportDownloadDto,
    DataExportDownloadEnvelope, DataExportDownloadRequest,
};
use super::export_service::{self as svc, Ctx, ExportError};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::data_export(), routes!(export_availability))
        .routes(policy::data_export(), routes!(export_download_url))
}

fn fail(state: &AppState, cid: CorrelationId, e: ExportError) -> Response {
    // Hanya nama bagian: tanpa isi salinan, URL, ID subjek, atau nomor permintaan di log.
    if let ExportError::Internal(what) = &e {
        tracing::error!(error = *what, "data_export_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn ctx(state: &AppState) -> Ctx<'_> {
    Ctx {
        pool: state.pool(),
        clock: state.clock(),
        storage: state.files(),
        identity: state.identity(),
        // Keyring DEK yang sama dengan permintaan hak subjek data (satu keyring proses, `cli.rs`); dipakai membuka
        // keterangan riwayat status pesanan (TD-2361) dan keluhan awal konsultasi (TD-2360) di salinan.
        keyring: state.data_subject_request_keyring(),
    }
}

fn body_error(e: &JsonRejection) -> ExportError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ExportError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ExportError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) | JsonRejection::JsonSyntaxError(_) => {
            ExportError::Validation(vec![FieldError::new(
                "format",
                "invalid_format",
                "Format salinan tidak dikenal",
            )])
        }
        _ => ExportError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Badan permintaan tidak dapat dibaca",
        )]),
    }
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Keadaan salinan data pribadi untuk satu permintaan milik pemanggil (US-1604 AC2): belum berlaku untuk jenis
/// permintaan ini, belum siap, dapat diunduh sampai batas 7 hari, atau masa unduh lewat. Tanpa autentikasi ulang
/// (tidak membuka isi data).
#[utoipa::path(
    get,
    path = "/patient/v1/data-subject-requests/{request_id}/data-export",
    tag = "data-subject-request",
    operation_id = "data_subject_request_data_export_get",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "Keadaan salinan data pribadi.", body = DataExportAvailabilityEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn export_availability(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    // ID yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| ExportError::NotFound)
    );
    let v = tri!(
        &state,
        cid,
        svc::availability(&ctx(&state), &principal, id).await
    );
    let dto = tri!(
        &state,
        cid,
        DataExportAvailabilityDto::from_view(v).map_err(|_| ExportError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// URL unduh berumur pendek (5 menit) untuk berkas salinan data pribadi (US-1604 AC1, AC2). Wajib didahului
/// autentikasi ulang dengan password: token dengan `auth_time` lebih tua dari 5 menit atau tanpa `auth_time` dijawab
/// `401` `2008` tanpa efek. Unduhan pertama membuat berkas salinan; setiap unduhan dicatat E-12 sebelum URL terbit.
#[utoipa::path(
    post,
    path = "/patient/v1/data-subject-requests/{request_id}/data-export/download-url",
    tag = "data-subject-request",
    operation_id = "data_subject_request_data_export_download_url_create",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    request_body(content = DataExportDownloadRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "URL unduh berumur pendek dan batas akhir masa unduh.", body = DataExportDownloadEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun nonaktif, atau perlu autentikasi ulang (2008).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: salinan tidak tersedia (jenis permintaan bukan akses/portabilitas, belum Selesai, atau masa unduh 7 hari lewat).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Format tidak dikenal atau badan JSON tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa URL).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn export_download_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DataExportDownloadRequest>, JsonRejection>,
) -> Response {
    let id = tri!(
        &state,
        cid,
        Uuid::parse_str(&raw).map_err(|_| ExportError::NotFound)
    );
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let v = tri!(
        &state,
        cid,
        svc::download_url(&ctx(&state), &principal, id, req.format.into()).await
    );
    let dto = tri!(
        &state,
        cid,
        DataExportDownloadDto::from_view(v).map_err(|_| ExportError::Internal("dto"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
