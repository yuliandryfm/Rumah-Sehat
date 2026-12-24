//! Handler jadwal pesanan korporat (US-1911):
//! - `PUT /backoffice/v1/corporate-orders/{corporate_order_id}/schedule` (realm `admin`, kebijakan
//!   `policy::order_scheduler`): penetapan jadwal setelah invoice lunas (AC1, AC2). Lihat `schedule.rs`.
//! - `POST /backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes` (realm `admin`, kebijakan
//!   `policy::order_scheduler`): perubahan jadwal pesanan Terjadwal (KEPUTUSAN-1791). Lihat `schedule_change.rs`.
//! - `GET /patient/v1/corporate-services` (realm `pasien`, kebijakan `policy::patient_corporate_services`): layanan
//!   korporat yang ditautkan peserta beserta jadwalnya (AC3). Lihat `patient_services.rs`.
//!
//! - `GET /backoffice/v1/corporate-orders` dan `GET /backoffice/v1/corporate-orders/{corporate_order_id}` (realm `admin`,
//!   kebijakan `policy::order_desk`): daftar dan detail pesanan lintas perusahaan untuk layar penjadwalan, dengan
//!   penanda klinik tanpa integrasi aktif (TD-740(f)). Lihat `backoffice.rs`.
//!
//! Respons `no-store`.

use super::dto::{
    BackofficeCorporateOrderDetailDto, BackofficeCorporateOrderDetailEnvelope,
    BackofficeCorporateOrderListEnvelope, BackofficeCorporateOrderListParams,
    BackofficeCorporateOrderSummaryDto, CorporateOrderRescheduleRequest,
    CorporateOrderScheduleRequest, CorporateOrderScheduledDto, CorporateOrderScheduledEnvelope,
    PatientCorporateServiceDto, PatientCorporateServiceListEnvelope,
    PatientCorporateServiceListParams,
};
use super::schedule_change::{self, RescheduleInput};
use super::{backoffice, patient_services, schedule, service};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa_axum::routes;

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::order_desk(), routes!(list_backoffice_orders))
        .routes(policy::order_desk(), routes!(backoffice_order))
        .routes(policy::order_scheduler(), routes!(set_schedule))
        .routes(policy::order_scheduler(), routes!(change_schedule))
}

pub(super) fn patient_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        policy::patient_corporate_services(),
        routes!(list_patient_services),
    )
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_order_schedule_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn invalid_starts_at() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "starts_at",
        "invalid_format",
        "Waktu mulai wajib diisi dalam format tanggal dan jam RFC 3339 dengan zona waktu",
    )])
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => invalid_starts_at(),
        _ => CorporateError::BadRequest,
    }
}

/// Menetapkan jadwal pelaksanaan pesanan korporat yang invoicenya sudah Lunas (US-1911 AC1, AC2; AB-83): pesanan menjadi
/// Terjadwal dan HR serta peserta tertaut melihat tanggal, jam dalam zona waktu rekanan pelaksana (AB-40), dan lokasi.
/// Pihak dan cara konfirmasi rekanan `[TIDAK DIKETAHUI]` (PT-63): admin mencatat jadwal yang sudah dikonfirmasi klinik.
/// Satu penetapan jadwal per pesanan; perubahan sesudahnya lewat `POST .../schedule-changes` (KEPUTUSAN-1791).
#[utoipa::path(
    put,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_schedule_set",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID).")),
    request_body(content = CorporateOrderScheduleRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Jadwal tersimpan; pesanan Terjadwal.", body = CorporateOrderScheduledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3175: pesanan belum lunas (AB-83). 3005: pesanan tidak dapat dijadwalkan pada status ini (sudah Terjadwal, Dibatalkan, atau Selesai) atau sedang diubah bersamaan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Waktu mulai tidak valid, tidak setelah saat ini, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_schedule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CorporateOrderScheduleRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let starts_at =
            OffsetDateTime::parse(&req.starts_at, &Rfc3339).map_err(|_| invalid_starts_at())?;
        let view = schedule::set(state.pool(), state.clock(), &principal, id, starts_at).await?;
        CorporateOrderScheduledDto::new(id, view)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

fn change_body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$body",
            "invalid_format",
            "Isian wajib: starts_at (RFC 3339 dengan zona waktu), reason_code (clinic_declined atau company_request), dan expected_revision (bilangan bulat)",
        )]),
        _ => CorporateError::BadRequest,
    }
}

/// Mengubah jadwal pesanan korporat Terjadwal setelah klinik menolak atau perusahaan meminta jadwal ulang, sesudah
/// Layanan Pelanggan menghubungi HR dan klinik (`[USER]` KEPUTUSAN-1791). Status tetap Terjadwal; perubahan dicatat
/// sebagai revisi jadwal baru, diteruskan ke klinik yang terintegrasi, HR aktif menerima email, dan peserta tertaut
/// menerima notifikasi. HR melihat "Jadwal diubah" tanpa sebab. Lokasi tidak berubah. Bila layanan tidak dapat
/// dilaksanakan sama sekali, Keuangan menutup pesanan secara manual (US-1925), bukan lewat endpoint ini.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_schedule_change",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID).")),
    request_body(content = CorporateOrderRescheduleRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Jadwal berlaku sesudah perubahan (atau sesudah perubahan yang sama, bila permintaan dikirim ulang).", body = CorporateOrderScheduledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pesanan tidak berstatus Terjadwal, atau jadwal sudah diubah orang lain (revisi tidak sesuai; muat ulang). 3175: invoice berlaku tidak Lunas (AB-83). 3157: pesanan punya pengajuan penutupan manual yang menunggu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Waktu mulai tidak valid, tidak setelah saat ini, atau sama dengan jadwal berlaku; sebab tidak dikenal; revisi negatif; atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn change_schedule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CorporateOrderRescheduleRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, change_body_error(&e)),
    };
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let starts_at =
            OffsetDateTime::parse(&req.starts_at, &Rfc3339).map_err(|_| invalid_starts_at())?;
        let input = RescheduleInput {
            starts_at,
            reason: req.reason_code.into(),
            expected_revision: req.expected_revision,
        };
        let view =
            schedule_change::reschedule(state.pool(), state.clock(), &principal, id, input).await?;
        CorporateOrderScheduledDto::new(id, view)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

fn query_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn parse_cursor(raw: Option<&str>) -> Result<Option<QueueCursor>, CorporateError> {
    match raw.map(QueueCursor::parse) {
        None => Ok(None),
        Some(Some(c)) => Ok(Some(c)),
        Some(None) => Err(CorporateError::Validation(vec![FieldError::new(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        )])),
    }
}

/// Pesanan korporat semua perusahaan untuk Layanan Pelanggan, terbaru dulu, dapat disaring menurut status terkini
/// (`status=paid_awaiting_schedule` = antrean penjadwalan). Setiap pesanan membawa status integrasi klinik pelaksana:
/// `partner_integration.forwarded_automatically = false` berarti pesanan tidak diteruskan otomatis ke sistem klinik
/// (integrasi klinik tidak Aktif). `forwarding_issue` terisi bila pesan terakhir ke sistem klinik gagal terus 30 menit
/// atau dihentikan: perlu tindak lanjut manual. Tanpa harga, invoice, dan data peserta.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-orders",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_list_backoffice",
    security(("bearer" = [])),
    params(BackofficeCorporateOrderListParams),
    responses(
        (status = 200, description = "Daftar pesanan korporat.", body = BackofficeCorporateOrderListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (status, `q` bukan nomor pesanan, cursor, atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_backoffice_orders(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<BackofficeCorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        let cursor = parse_cursor(p.cursor.as_deref())?;
        let number = service::parse_order_number_query(p.q.as_deref())?;
        let (items, meta) = backoffice::list(
            state.pool(),
            state.clock().now(),
            p.status.map(Into::into),
            number.as_deref(),
            cursor,
            p.limit,
        )
        .await?;
        let items = items
            .into_iter()
            .map(BackofficeCorporateOrderSummaryDto::from_view)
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

/// Detail pesanan korporat untuk Layanan Pelanggan: ringkasan dengan status integrasi klinik pelaksana, zona waktu
/// klinik untuk isian jadwal (AB-40), jadwal bila ada, dan linimasa status.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-orders/{corporate_order_id}",
    tag = "corporate-order-schedule",
    operation_id = "corporate_order_detail_backoffice",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan korporat (UUID).")),
    responses(
        (status = 200, description = "Detail pesanan korporat.", body = BackofficeCorporateOrderDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn backoffice_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        BackofficeCorporateOrderDetailDto::from_view(
            backoffice::detail(state.pool(), state.clock().now(), id).await?,
        )
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Layanan korporat yang Anda tautkan lewat undangan perusahaan, penautan terbaru dulu (US-1911 AC3): perusahaan,
/// paket, rekanan, status pesanan, dan jadwal (tanggal, jam dalam zona waktu `time_zone`, lokasi) bila sudah
/// dijadwalkan. Tanpa harga dan data peserta lain.
#[utoipa::path(
    get,
    path = "/patient/v1/corporate-services",
    tag = "corporate-service",
    operation_id = "patient_corporate_service_list",
    security(("bearer" = [])),
    params(PatientCorporateServiceListParams),
    responses(
        (status = 200, description = "Daftar layanan korporat Anda.", body = PatientCorporateServiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan akun pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_patient_services(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PatientCorporateServiceListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        let cursor = parse_cursor(p.cursor.as_deref())?;
        let (items, meta) =
            patient_services::list(state.pool(), principal.account_id(), cursor, p.limit).await?;
        let items = items
            .into_iter()
            .map(PatientCorporateServiceDto::from_view)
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
