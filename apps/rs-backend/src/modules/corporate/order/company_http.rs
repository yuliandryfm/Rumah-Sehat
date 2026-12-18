//! Handler pesanan satu perusahaan untuk panel detail Daftar perusahaan Verifikator (US-1916 AC1 "pesanan dan
//! invoice", TD-643): `GET /backoffice/v1/corporate-clients/{corporate_client_id}/orders`, kebijakan
//! `policy::verifier()` (realm `admin`, sub-peran Verifikator; sub-peran lain `403` AC3, token realm lain termasuk HR
//! `korporat` `401`, oleh middleware). Handler hanya mengurai path dan parameter, memanggil satu fungsi
//! `backoffice::list_for_company`, dan memetakan hasil ke envelope ADR-034. Respons `no-store`.
//!
//! Isi per pesanan sama dengan daftar pesanan HR (`CorporateOrderSummaryDto`): tanpa harga, alamat on-site, data
//! peserta, ringkasan, maupun hasil (AC1). Invoice perusahaan yang sama: `billing/http.rs`.

use super::backoffice;
use super::dto::{CorporateOrderListEnvelope, CorporateOrderListParams, CorporateOrderSummaryDto};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::PolicyRouter;
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::verifier(), routes!(list_company_orders))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// Pesanan satu perusahaan untuk Verifikator, terbaru dulu (US-1916 AC1): paket, klinik pelaksana, lokasi, jumlah
/// peserta, status, dan jadwal berlaku bila sudah dijadwalkan. Tanpa harga, alamat on-site, data peserta, ringkasan,
/// atau hasil. Perusahaan tidak ada, terhapus, atau ID rusak `404`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/orders",
    tag = "corporate-verification",
    operation_id = "corporate_client_order_list",
    security(("bearer" = [])),
    params(
        ("corporate_client_id" = String, Path, description = "ID perusahaan (UUID)."),
        CorporateOrderListParams
    ),
    responses(
        (status = 200, description = "Pesanan perusahaan.", body = CorporateOrderListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_company_orders(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
    params: Result<Query<CorporateOrderListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let client_id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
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
        let (items, meta) =
            backoffice::list_for_company(state.pool(), client_id, cursor, p.limit).await?;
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
        Err(e) => {
            if let CorporateError::Internal(what) = &e {
                tracing::error!(error = *what, "corporate_client_order_list_failed");
            }
            no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
        }
    }
}
