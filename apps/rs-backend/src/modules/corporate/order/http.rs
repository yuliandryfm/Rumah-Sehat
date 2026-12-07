//! Handler pesanan korporat untuk HR (CR-047 Paket 2 dan 3): `GET /v1/corporate/orders`,
//! `GET /v1/corporate/orders/{corporate_order_id}`, `POST /v1/corporate/order-quotes` (ringkasan), dan
//! `POST /v1/corporate/orders` (konfirmasi dengan harga terkunci). Kebijakan `policy::hr_orders` (HR perusahaan Aktif; perusahaan
//! Menunggu verifikasi/Ditolak `403`, Nonaktif `401` `2004`, token realm lain `401`, oleh middleware). Perusahaan selalu
//! dari keanggotaan sesi. ID bukan UUID, tidak ada, atau milik perusahaan lain = `404` `3001`. Semua rute terdaftar di
//! harness isolasi `tests/corporate_isolation.rs` (H-18). Respons `no-store` (data perusahaan).

use super::confirm::{self, ConfirmInput, ConfirmOutcome};
use super::dto::{
    CorporateOrderConfirmRequest, CorporateOrderCreatedEnvelope, CorporateOrderDetailDto,
    CorporateOrderEnvelope, CorporateOrderListEnvelope, CorporateOrderListParams,
    CorporateOrderQuoteDto, CorporateOrderQuoteEnvelope, CorporateOrderQuoteRequest,
    CorporateOrderSummaryDto,
};
use super::quote::RawOrderRequest;
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(list_orders))
        .routes(policy::hr_orders(), routes!(get_order))
        .routes(policy::hr_orders(), routes!(quote_order))
        .routes(policy::hr_orders(), routes!(confirm_order))
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_order_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Daftar pesanan perusahaan Anda, terbaru dulu (CR-047 Paket 2; status UP-80). Tanpa harga: harga terkunci ada di
/// detail pesanan.
#[utoipa::path(
    get,
    path = "/v1/corporate/orders",
    tag = "corporate-orders",
    operation_id = "corporate_order_list",
    security(("bearer" = [])),
    params(CorporateOrderListParams),
    responses(
        (status = 200, description = "Daftar pesanan perusahaan Anda.", body = CorporateOrderListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_orders(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    params: Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let cursor = match p.cursor.as_deref().map(QueueCursor::parse) {
            None => None,
            Some(Some(c)) => Some(c),
            Some(None) => {
                return Err(CorporateError::Validation(vec![FieldError::new(
                    "cursor",
                    "invalid_format",
                    "Cursor tidak valid",
                )]));
            }
        };
        let (items, meta) = service::list(state.pool(), &scope, cursor, p.limit).await?;
        let items = items
            .into_iter()
            .map(CorporateOrderSummaryDto::from_view)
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

/// Detail satu pesanan perusahaan Anda: ringkasan, harga terkunci saat konfirmasi, dan linimasa status. Pesanan perusahaan lain dijawab sama dengan
/// pesanan yang tidak ada (US-1904 AC3, KU-03).
#[utoipa::path(
    get,
    path = "/v1/corporate/orders/{corporate_order_id}",
    tag = "corporate-orders",
    operation_id = "corporate_order_get",
    security(("bearer" = [])),
    params(("corporate_order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Detail pesanan.", body = CorporateOrderEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pesanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = service::detail(state.pool(), state.clock(), &scope, id).await?;
        CorporateOrderDetailDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ringkasan pesanan sebelum konfirmasi (US-1906 AC1): harga per peserta, jumlah ditagih (minimal paket bila dipesan
/// kurang), PPN sebagai baris terpisah, dan total. Tidak menyimpan apa pun; harga dikunci saat konfirmasi.
#[utoipa::path(
    post,
    path = "/v1/corporate/order-quotes",
    tag = "corporate-orders",
    operation_id = "corporate_order_quote",
    security(("bearer" = [])),
    request_body(content = CorporateOrderQuoteRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ringkasan pesanan.", body = CorporateOrderQuoteEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Paket tidak ada atau tidak tersedia untuk perusahaan (termasuk paket yang belum siap dijual).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3121: jumlah peserta melebihi maksimal paket. 3122: tarif pajak belum diatur.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (paket, lokasi tidak tersedia untuk paket, alamat, jumlah peserta) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn quote_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateOrderQuoteRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let raw = RawOrderRequest {
        offer_id: &req.catalog_item_id,
        location_kind: req.location_kind.into(),
        onsite_address: req.onsite_address.as_deref(),
        participant_count: req.participant_count,
    };
    let r = async {
        let v = confirm::quote(state.pool(), &scope, &raw).await?;
        CorporateOrderQuoteDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Konfirmasi pesanan (US-1906 AC2-AC4): menghitung ulang ringkasan, membuat pesanan berstatus Menunggu pembayaran,
/// dan mengunci harganya dalam satu transaksi beraudit. Kiriman ulang dengan `quote_id` dan isian yang sama
/// mengembalikan pesanan yang sama (`200`, KU-05).
#[utoipa::path(
    post,
    path = "/v1/corporate/orders",
    tag = "corporate-orders",
    operation_id = "corporate_order_confirm",
    security(("bearer" = [])),
    request_body(content = CorporateOrderConfirmRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pesanan dibuat dengan harga terkunci.", body = CorporateOrderCreatedEnvelope, content_type = "application/json"),
        (status = 200, description = "Kiriman ulang: pesanan yang sudah dibuat dengan `quote_id` ini.", body = CorporateOrderEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Paket tidak ada atau tidak lagi tersedia untuk perusahaan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3121: jumlah peserta melebihi maksimal paket. 3122: tarif pajak belum diatur. 3123: harga, pajak, atau ketersediaan berubah sejak ringkasan; tinjau ringkasan terbaru. 3006: `quote_id` sudah dipakai dengan isian berbeda. 3005: status pesanan sedang diubah bersamaan; coba lagi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (rujukan atau versi ringkasan, paket, lokasi, alamat, jumlah peserta) atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn confirm_order(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateOrderConfirmRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = ConfirmInput {
        order: RawOrderRequest {
            offer_id: &req.catalog_item_id,
            location_kind: req.location_kind.into(),
            onsite_address: req.onsite_address.as_deref(),
            participant_count: req.participant_count,
        },
        quote_id: &req.quote_id,
        quote_version: &req.quote_version,
    };
    let r = async {
        let outcome = confirm::confirm(
            state.pool(),
            state.shared_clock(),
            state.corporate_billing(),
            &scope,
            &input,
        )
        .await?;
        let created = matches!(outcome, ConfirmOutcome::Created(_));
        let v = service::detail(state.pool(), state.clock(), &scope, outcome.order_id()).await?;
        Ok::<_, CorporateError>((created, CorporateOrderDetailDto::from_view(v)?))
    }
    .await;
    match r {
        Ok((true, d)) => {
            no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
        }
        Ok((false, d)) => {
            no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}
