//! Handler pesanan korporat untuk HR (CR-047 Paket 2): `GET /v1/corporate/orders` dan
//! `GET /v1/corporate/orders/{corporate_order_id}`. Kebijakan `policy::hr_orders` (HR perusahaan Aktif; perusahaan
//! Menunggu verifikasi/Ditolak `403`, Nonaktif `401` `2004`, token realm lain `401`, oleh middleware). Perusahaan selalu
//! dari keanggotaan sesi. ID bukan UUID, tidak ada, atau milik perusahaan lain = `404` `3001`. Kedua rute terdaftar di
//! harness isolasi `tests/corporate_isolation.rs` (H-18). Respons `no-store` (data perusahaan).

use super::dto::{
    CorporateOrderDetailDto, CorporateOrderEnvelope, CorporateOrderListEnvelope,
    CorporateOrderListParams, CorporateOrderSummaryDto,
};
use super::service;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(list_orders))
        .routes(policy::hr_orders(), routes!(get_order))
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

/// Daftar pesanan perusahaan Anda, terbaru dulu (CR-047 Paket 2; status UP-80). Tanpa harga: harga terkunci
/// ditambahkan saat alur konfirmasi pesanan tersedia.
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

/// Detail satu pesanan perusahaan Anda: ringkasan dan linimasa status. Pesanan perusahaan lain dijawab sama dengan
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
        let v = service::detail(state.pool(), &scope, id).await?;
        CorporateOrderDetailDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
