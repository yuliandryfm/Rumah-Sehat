//! Handler gambar paket per jenis layanan (KEPUTUSAN-1471, TD-580). Backoffice: slot unggah, pasang, lepas (Super
//! Admin, kebijakan `service_master_write`) dan pratinjau (admin yang dapat membaca master, `service_master_read`).
//! Korporat: isi gambar untuk kartu katalog HR perusahaan Aktif (`hr_catalog`). Isi gambar disajikan backend dari
//! bucket privat dengan `nosniff` dan CSP `sandbox` (pola gambar konten CMS, ADR-027 butir 5); semua respons
//! `no-store`.

use super::dto::{
    ServiceTypeDto, ServiceTypeEnvelope, ServiceTypeImageRequest, ServiceTypeImageSlotRequest,
};
use super::error::CatalogError;
use super::finance_dto::{PartnerUploadSlotDto, PartnerUploadSlotEnvelope};
use super::policy;
use super::service_type_image::{self, ImageDeps};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::platform::api::PublicFile;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use utoipa_axum::routes;

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::service_master_write(), routes!(image_upload_slot))
        .routes(policy::service_master_write(), routes!(set_image))
        .routes(policy::service_master_write(), routes!(remove_image))
        .routes(policy::service_master_read(), routes!(backoffice_image))
}

pub(super) fn corporate_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::hr_catalog(), routes!(corporate_image))
}

fn deps(state: &AppState) -> ImageDeps<'_> {
    ImageDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        files: state.files(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "service_type_image_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

/// ID di path yang bukan UUID = objek tidak ada (404, sama dengan objek yang tidak ada).
fn parse_id(raw: &str) -> Result<Uuid, CatalogError> {
    Uuid::parse_str(raw).map_err(|_| CatalogError::NotFound)
}

/// Galat pembacaan badan JSON. Teks galat serde tidak diteruskan (dapat memuat nilai masukan).
fn body_error(e: &JsonRejection) -> CatalogError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CatalogError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CatalogError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CatalogError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CatalogError::BadRequest,
    }
}

fn image_response(file: PublicFile) -> Response {
    let mut resp = (
        [
            (CONTENT_TYPE, HeaderValue::from_static(file.mime_type)),
            (CACHE_CONTROL, HeaderValue::from_static("no-store")),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
            (
                CONTENT_SECURITY_POLICY,
                HeaderValue::from_static("default-src 'none'; sandbox"),
            ),
        ],
        file.bytes,
    )
        .into_response();
    *resp.status_mut() = StatusCode::OK;
    resp
}

/// Slot unggah gambar paket satu jenis layanan: URL bertanda tangan berumur pendek ke object storage (ADR-018). Berkas
/// baru dipakai setelah dipasang (validasi isi JPG/PNG, ukuran, metadata dibuang).
#[utoipa::path(
    post,
    path = "/backoffice/v1/service-types/{service_type_id}/image-upload-slots",
    tag = "service-catalog",
    operation_id = "service_type_image_upload_slot",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    request_body(content = ServiceTypeImageSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = PartnerUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran melebihi 5 MiB, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg atau image/png, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn image_upload_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ServiceTypeImageSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = parse_id(&raw)?;
        let t = service_type_image::create_image_slot(
            &deps(&state),
            &principal,
            id,
            req.content_type,
            req.size_bytes,
        )
        .await?;
        PartnerUploadSlotDto::from_ticket(t).map_err(|_| CatalogError::Internal("timestamp_format"))
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Memasang gambar yang sudah diunggah ke jenis layanan, mengganti gambar lama (dihapus lunak). Berlaku untuk semua
/// rekanan yang menyediakan layanan itu (KEPUTUSAN-1471). Dicatat E-14.
#[utoipa::path(
    put,
    path = "/backoffice/v1/service-types/{service_type_id}/image",
    tag = "service-catalog",
    operation_id = "service_type_image_set",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    request_body(content = ServiceTypeImageRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Gambar dipasang.", body = ServiceTypeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus, atau slot tidak ada, kedaluwarsa, sudah dipakai, atau milik akun lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi 5 MiB, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Isi berkas bukan JPG/PNG yang sah, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid atau berkas belum diunggah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_image(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ServiceTypeImageRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = parse_id(&raw)?;
        // Slot yang bukan UUID diperlakukan seperti slot yang tidak ada (404), sama dengan gambar konten CMS.
        let slot = parse_id(req.upload_slot_id.trim())?;
        let row = service_type_image::set_image(&deps(&state), &principal, id, slot).await?;
        ServiceTypeDto::from_row(row).map_err(|_| CatalogError::Internal("timestamp_format"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Melepas gambar jenis layanan: kartu katalog kembali memakai ilustrasi bawaan. Jenis tanpa gambar = 200 tanpa
/// perubahan. Perubahan dicatat E-14.
#[utoipa::path(
    delete,
    path = "/backoffice/v1/service-types/{service_type_id}/image",
    tag = "service-catalog",
    operation_id = "service_type_image_remove",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    responses(
        (status = 200, description = "Gambar dilepas (atau memang belum ada).", body = ServiceTypeEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn remove_image(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = parse_id(&raw)?;
        let row = service_type_image::remove_image(&deps(&state), &principal, id).await?;
        ServiceTypeDto::from_row(row).map_err(|_| CatalogError::Internal("timestamp_format"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Isi gambar yang sedang dipakai satu jenis layanan, untuk pratinjau di Master jenis layanan.
#[utoipa::path(
    get,
    path = "/backoffice/v1/service-types/{service_type_id}/image",
    tag = "service-catalog",
    operation_id = "service_type_image_get",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    responses(
        (status = 200, description = "Isi gambar (JPG/PNG hasil kode ulang tanpa metadata).", content(("image/png"), ("image/jpeg"))),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun admin tanpa sub-peran atau tanpa akses aplikasi Umum.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada, terhapus, atau belum punya gambar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Object storage tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn backoffice_image(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = parse_id(&raw)?;
        service_type_image::backoffice_image(&deps(&state), id).await
    }
    .await;
    match r {
        Ok(file) => image_response(file),
        Err(e) => fail(&state, cid, e),
    }
}

/// Isi gambar paket untuk kartu katalog HR (KEPUTUSAN-1471). Hanya gambar yang sedang dipakai jenis paket korporat yang
/// belum terhapus; gambar lama, jenis terhapus, atau ID tebakan = 404 yang sama.
#[utoipa::path(
    get,
    path = "/v1/corporate/service-type-images/{image_id}",
    tag = "corporate-catalog",
    operation_id = "corporate_service_type_image",
    security(("bearer" = [])),
    params(("image_id" = String, Path, description = "ID gambar (UUID) dari `image_url` butir katalog.")),
    responses(
        (status = 200, description = "Isi gambar (JPG/PNG hasil kode ulang tanpa metadata).", content(("image/png"), ("image/jpeg"))),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Gambar tidak ada atau tidak dipakai jenis paket korporat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat tak terduga.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Object storage tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn corporate_image(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = parse_id(&raw)?;
        service_type_image::corporate_image(&deps(&state), &scope, id).await
    }
    .await;
    match r {
        Ok(file) => image_response(file),
        Err(e) => fail(&state, cid, e),
    }
}
