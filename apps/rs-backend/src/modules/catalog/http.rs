//! Handler modul `catalog`: backoffice (`/backoffice/v1`, KEPUTUSAN-120) untuk master jenis layanan, pilihan
//! layanan dan harga rekanan (CR-047 C8, KEPUTUSAN-547), dan katalog paket korporat untuk HR
//! (`/v1/corporate/catalog`, US-1905). Penegakan token, status akun, peran, dan status perusahaan oleh middleware
//! `authz` sebelum handler; handler hanya mengurai DTO, memanggil satu fungsi service, dan memetakan hasil ke
//! envelope ADR-034.

use super::dto::{
    CatalogEnvelope, CatalogItemDto, DeleteRequest, PartnerDto, PartnerListEnvelope,
    PartnerServiceDto, PartnerServiceEnvelope, PartnerServiceListEnvelope, PartnerServiceRequest,
    RemovedDto, RemovedEnvelope, ServiceTypeCreateRequest, ServiceTypeDto, ServiceTypeEnvelope,
    ServiceTypeListEnvelope, ServiceTypeUpdateRequest, TaxTreatmentRequest,
};
use super::error::CatalogError;
use super::policy;
use super::service::{self, Deps, PartnerServiceInput, ServiceTypeInput};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use utoipa_axum::routes;

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::service_master_read(), routes!(list_service_types))
        .routes(policy::service_master_write(), routes!(create_service_type))
        .routes(policy::service_master_write(), routes!(update_service_type))
        .routes(policy::service_master_write(), routes!(delete_service_type))
        .routes(
            policy::service_tax_treatment_write(),
            routes!(set_service_type_tax_treatment),
        )
        .routes(policy::partner_services(), routes!(list_partners))
        .routes(policy::partner_services(), routes!(list_partner_services))
        .routes(policy::partner_services(), routes!(set_partner_service))
        .routes(policy::partner_services(), routes!(remove_partner_service))
}

pub(super) fn corporate_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::hr_catalog(), routes!(corporate_catalog))
}

fn deps(state: &AppState) -> Deps<'_> {
    Deps {
        pool: state.pool(),
        clock: state.clock(),
    }
}

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "catalog_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn ok<T: Serialize>(cid: CorrelationId, data: T) -> Response {
    ApiSuccess(Success::ok(data).with_correlation_id(cid)).into_response()
}

/// Daftar tanpa paginasi.
fn list<T: Serialize>(cid: CorrelationId, data: Vec<T>) -> Response {
    ApiSuccess(Success::list(data).with_correlation_id(cid)).into_response()
}

/// Respons berisi harga dan data tarif: tidak boleh disimpan cache bersama atau peramban.
fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn format_error(_: time::error::Format) -> CatalogError {
    CatalogError::Internal("timestamp_format")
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

// ---------------------------------------------------------------- master jenis layanan

/// Daftar jenis layanan di master (belum terhapus).
#[utoipa::path(
    get,
    path = "/backoffice/v1/service-types",
    tag = "service-catalog",
    operation_id = "service_type_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar jenis layanan.", body = ServiceTypeListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan admin Ruang Sehat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_service_types(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
) -> Response {
    let r = service::list_service_types(&deps(&state))
        .await
        .and_then(|rows| {
            rows.into_iter()
                .map(|r| ServiceTypeDto::from_row(r).map_err(format_error))
                .collect::<Result<Vec<_>, _>>()
        });
    match r {
        Ok(d) => list(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menambah jenis layanan ke master. Hanya Super Admin (KEPUTUSAN-577). Dicatat E-14.
#[utoipa::path(
    post,
    path = "/backoffice/v1/service-types",
    tag = "service-catalog",
    operation_id = "service_type_create",
    security(("bearer" = [])),
    request_body(content = ServiceTypeCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Jenis layanan dibuat.", body = ServiceTypeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3501: kode jenis layanan sudah dipakai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (galat per isian).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_service_type(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ServiceTypeCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let input = ServiceTypeInput::new(&req.name, req.description.as_deref(), req.package_kind)?;
        let row = service::create_service_type(&deps(&state), &principal, &req.code, input).await?;
        ServiceTypeDto::from_row(row).map_err(format_error)
    }
    .await;
    match r {
        Ok(d) => ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response(),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengubah nama, deskripsi, atau jenis paket (kode tetap). Dicatat E-14 bila ada perubahan.
#[utoipa::path(
    put,
    path = "/backoffice/v1/service-types/{service_type_id}",
    tag = "service-catalog",
    operation_id = "service_type_update",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    request_body(content = ServiceTypeUpdateRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Jenis layanan diperbarui.", body = ServiceTypeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (galat per isian).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn update_service_type(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ServiceTypeUpdateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = parse_id(&raw)?;
        let input = ServiceTypeInput::new(&req.name, req.description.as_deref(), req.package_kind)?;
        let row = service::update_service_type(&deps(&state), &principal, id, input).await?;
        ServiceTypeDto::from_row(row).map_err(format_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menghapus jenis layanan (hapus lunak dengan alasan, ADR-003); pilihan layanan rekanan atas jenis ini hilang
/// dari katalog. Dicatat E-16.
#[utoipa::path(
    post,
    path = "/backoffice/v1/service-types/{service_type_id}/delete",
    tag = "service-catalog",
    operation_id = "service_type_delete",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    request_body(content = DeleteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Jenis layanan dihapus.", body = RemovedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin (hanya Super Admin yang mengelola master, KEPUTUSAN-577).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3503: jenis layanan masih dipilih rekanan; cabut pilihan layanan lebih dulu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn delete_service_type(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<DeleteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = parse_id(&raw)?;
        service::delete_service_type(&deps(&state), &principal, id, &req.delete_reason).await
    }
    .await;
    match r {
        Ok(()) => ok(cid, RemovedDto { removed: true }),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menandai jenis layanan kena atau bebas PPN (KEPUTUSAN-674, KEPUTUSAN-1140). Hanya sub-peran Keuangan
/// (KEPUTUSAN-1141). Nilai sama dengan yang tersimpan tidak mengubah apa pun; perubahan dicatat E-14.
#[utoipa::path(
    put,
    path = "/backoffice/v1/service-types/{service_type_id}/tax-treatment",
    tag = "service-catalog",
    operation_id = "service_type_tax_treatment_set",
    security(("bearer" = [])),
    params(("service_type_id" = String, Path, description = "ID jenis layanan (UUID).")),
    request_body(content = TaxTreatmentRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Tanda PPN tersimpan.", body = ServiceTypeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan (tanda PPN hanya diatur Keuangan, KEPUTUSAN-674).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Nilai bukan `taxable` atau `exempt`.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_service_type_tax_treatment(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<TaxTreatmentRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = parse_id(&raw)?;
        let row =
            service::set_tax_treatment(&deps(&state), &principal, id, req.tax_treatment).await?;
        ServiceTypeDto::from_row(row).map_err(format_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

// ---------------------------------------------------------------- rekanan memilih layanan dan harga

/// Daftar rekanan untuk dipilih staf. Besaran margin tidak ditampilkan.
#[utoipa::path(
    get,
    path = "/backoffice/v1/partners",
    tag = "service-catalog",
    operation_id = "partner_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar rekanan.", body = PartnerListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_partners(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
) -> Response {
    match service::list_partners(&deps(&state)).await {
        Ok(rows) => list(
            cid,
            rows.into_iter().map(PartnerDto::from).collect::<Vec<_>>(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Layanan yang dipilih satu rekanan beserta harga rekanan yang berlaku.
#[utoipa::path(
    get,
    path = "/backoffice/v1/partners/{partner_id}/services",
    tag = "service-catalog",
    operation_id = "partner_service_list",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Daftar layanan rekanan.", body = PartnerServiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_partner_services(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let partner_id = parse_id(&raw)?;
        let rows = service::list_partner_services(&deps(&state), partner_id).await?;
        rows.into_iter()
            .map(|r| PartnerServiceDto::from_row(r).map_err(format_error))
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(d) => no_store(list(cid, d)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Memilih jenis layanan untuk rekanan dan mengisi harga rekanan per peserta (KEPUTUSAN-736) saat onboarding (KEPUTUSAN-547).
/// Harga berbeda dari yang berlaku menambah riwayat harga baru yang berlaku segera; permintaan identik tidak
/// mengubah apa pun. Hanya Super Admin (KEPUTUSAN-578). Dicatat E-14.
#[utoipa::path(
    put,
    path = "/backoffice/v1/partners/{partner_id}/services/{service_type_id}",
    tag = "service-catalog",
    operation_id = "partner_service_set",
    security(("bearer" = [])),
    params(
        ("partner_id" = String, Path, description = "ID rekanan (UUID)."),
        ("service_type_id" = String, Path, description = "ID jenis layanan di master (UUID).")
    ),
    request_body(content = PartnerServiceRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pilihan layanan dan harga tersimpan.", body = PartnerServiceEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan atau jenis layanan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3502: harga berubah bersamaan dengan permintaan lain; muat ulang lalu ulangi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Harga di luar batas atau isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_partner_service(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_partner, raw_service)): Path<(String, String)>,
    body: Result<Json<PartnerServiceRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = parse_id(&raw_partner)?;
        let service_type_id = parse_id(&raw_service)?;
        let row = service::set_partner_service(
            &deps(&state),
            &principal,
            partner_id,
            service_type_id,
            PartnerServiceInput {
                price_idr: req.price_idr,
                min_participants: req.min_participants,
                max_participants: req.max_participants,
                onsite_available: req.onsite_available,
            },
        )
        .await?;
        PartnerServiceDto::from_row(row).map_err(format_error)
    }
    .await;
    match r {
        Ok(d) => no_store(ok(cid, d)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencabut pilihan layanan rekanan (hapus lunak dengan alasan, ADR-003); layanan itu hilang dari katalog.
/// Dicatat E-16.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/services/{service_type_id}/remove",
    tag = "service-catalog",
    operation_id = "partner_service_remove",
    security(("bearer" = [])),
    params(
        ("partner_id" = String, Path, description = "ID rekanan (UUID)."),
        ("service_type_id" = String, Path, description = "ID jenis layanan di master (UUID).")
    ),
    request_body(content = DeleteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pilihan layanan dicabut.", body = RemovedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan atau pilihan layanan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn remove_partner_service(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_partner, raw_service)): Path<(String, String)>,
    body: Result<Json<DeleteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = parse_id(&raw_partner)?;
        let service_type_id = parse_id(&raw_service)?;
        service::remove_partner_service(
            &deps(&state),
            &principal,
            partner_id,
            service_type_id,
            &req.delete_reason,
        )
        .await
    }
    .await;
    match r {
        Ok(()) => ok(cid, RemovedDto { removed: true }),
        Err(e) => fail(&state, cid, e),
    }
}

// ---------------------------------------------------------------- katalog korporat

/// Katalog paket korporat untuk HR perusahaan Aktif (US-1905). Paket per jenis dan rekanan pelaksana dengan isi
/// paket, lokasi, dan harga satu angka per peserta (KEPUTUSAN-736) yang dihitung server (AB-80); margin dan harga rekanan tidak
/// ada di respons (AB-13). Paket yang dihapus dan rekanan yang tidak aktif atau belum bermargin tidak tampil
/// (AC3, KU-04).
#[utoipa::path(
    get,
    path = "/v1/corporate/catalog",
    tag = "corporate-catalog",
    operation_id = "corporate_catalog_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Katalog paket korporat.", body = CatalogEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn corporate_catalog(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
) -> Response {
    match service::corporate_catalog(&deps(&state), &scope).await {
        Ok(items) => no_store(list(
            cid,
            items
                .into_iter()
                .map(CatalogItemDto::from)
                .collect::<Vec<_>>(),
        )),
        Err(e) => fail(&state, cid, e),
    }
}
