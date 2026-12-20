//! Handler perbaikan data subjek oleh Petugas PDP (US-1603 AC5): `GET` dan `PUT`
//! `/backoffice/v1/data-subject-requests/{request_id}/subject-profile`. Kebijakan `policy::privacy_officer` (hanya
//! sub-peran Petugas PDP; aplikasi "Aplikasi Pasien" lewat tag `data-subject-request`, CR-063). Respons memuat data
//! pribadi dan tidak boleh disimpan cache.

use super::dsr_correction_dto::{
    DsrCorrectionDto, DsrCorrectionEnvelope, DsrCorrectionRequest, DsrSubjectProfileDto,
    DsrSubjectProfileEnvelope,
};
use super::dsr_correction_service as svc;
use super::dsr_dto::DtoError;
use super::dsr_service::Ctx;
use super::error::RequestError;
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
    PolicyRouter::new().routes(
        policy::privacy_officer(),
        routes!(subject_profile, correct_subject_profile),
    )
}

fn fail(state: &AppState, cid: CorrelationId, e: RequestError) -> Response {
    // Hanya nama bagian: tanpa data diri, nomor permintaan, atau ID subjek di log.
    if let RequestError::Internal(what) = &e {
        tracing::error!(error = *what, "data_subject_correction_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error(_: DtoError) -> RequestError {
    RequestError::Internal("data_subject_correction_dto")
}

/// Dependensi use case; tanpa pemasangan `AppState::with_data_subject_requests` endpoint `503`.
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
        // Teks galat serde tidak diteruskan (dapat memuat potongan data diri).
        JsonRejection::JsonDataError(_) => RequestError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => RequestError::BadRequest,
    }
}

/// ID di path yang bukan UUID = tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, RequestError> {
    Uuid::parse_str(raw).map_err(|_| RequestError::NotFound)
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Data diri subjek permintaan perbaikan yang sedang Diproses (nama, tanggal lahir, jenis kelamin, status identitas),
/// untuk diperiksa sebelum diperbaiki (US-1603 AC5). Pembukaannya dicatat di audit trail (E-05) sebelum data dibaca.
#[utoipa::path(
    get,
    path = "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_subject_profile",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    responses(
        (status = 200, description = "Data diri subjek.", body = DsrSubjectProfileEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP atau tanpa aplikasi Aplikasi Pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Permintaan bukan perbaikan yang sedang Diproses, atau data subjek sudah terhapus (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn subject_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::subject_profile(&c, &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        DsrSubjectProfileDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Memperbaiki nama, tanggal lahir, dan jenis kelamin subjek permintaan perbaikan yang sedang Diproses (US-1603 AC5;
/// penggantian penuh). Perbaikan nama atau tanggal lahir saat identitas Disetujui mengembalikan status identitas ke
/// "Menunggu verifikasi" (US-105 AC3). Perubahan tercatat di audit trail (E-10, E-13). Isian yang sama dengan data
/// tersimpan tidak mengubah apa pun (`changed_fields` kosong). NIK tidak diperbaiki lewat sini.
#[utoipa::path(
    put,
    path = "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    tag = "data-subject-request",
    operation_id = "data_subject_request_staff_correct_subject_profile",
    security(("bearer" = [])),
    params(("request_id" = String, Path, description = "ID permintaan (UUID).")),
    request_body(content = DsrCorrectionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Perbaikan tersimpan (atau tanpa perubahan).", body = DsrCorrectionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Petugas PDP atau tanpa aplikasi Aplikasi Pasien, atau token CSRF tidak sah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Permintaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "Permintaan bukan perbaikan yang sedang Diproses, atau data subjek sudah terhapus (3005).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak sah: nama, tanggal lahir (termasuk usia minimum pemilik akun, atau perpindahan kelompok usia anggota keluarga `age_group_changed`), atau jenis kelamin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn correct_subject_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DsrCorrectionRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::correct(&c, &principal, id, req.into_input()).await
    );
    let dto = tri!(
        &state,
        cid,
        DsrCorrectionDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
