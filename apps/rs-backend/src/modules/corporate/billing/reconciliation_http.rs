//! Handler backoffice rekonsiliasi harian pembayaran korporat (US-1924): daftar putaran, jalankan sekarang, dan detail
//! temuan. Kebijakan `policy::finance_invoices` (realm `admin`, sub-peran Keuangan; lainnya `403`, realm lain `401`,
//! oleh middleware). Respons `no-store`.

use super::reconciliation::{self as svc, RUN_ROUTE};
use super::reconciliation_dto::{
    ReconciliationRunCreatedEnvelope, ReconciliationRunDetailDto, ReconciliationRunDetailEnvelope,
    ReconciliationRunDto, ReconciliationRunListEnvelope,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::Success;
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::finance_invoices(), routes!(list_runs, start_run))
        .routes(policy::finance_invoices(), routes!(run_detail))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(
            error = *what,
            route = RUN_ROUTE,
            "corporate_reconciliation_request_failed"
        );
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Putaran rekonsiliasi pembayaran korporat terbaru dulu (paling banyak 60): tanggal bisnis, jenis putaran, jumlah
/// percobaan dan tangkapan yang diperiksa, serta jumlah temuan `warning` dan `high` (US-1924 AC1).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-payment-reconciliations",
    tag = "corporate-invoices",
    operation_id = "corporate_payment_reconciliation_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar putaran.", body = ReconciliationRunListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_runs(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
) -> Response {
    let r = async {
        svc::list(state.pool())
            .await?
            .iter()
            .map(ReconciliationRunDto::from_row)
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menjalankan rekonsiliasi sekarang untuk hari ini WIB (US-1924 AC1, AC2, AC4): cek status ke payment gateway untuk
/// percobaan yang belum final, mencatat dana yang ditemukan tanpa notifikasi lewat jalur pelunasan yang sama dengan
/// notifikasi (idempoten, tanpa pelunasan ganda), dan membandingkan biaya aktual dengan tarif terkunci untuk tangkapan
/// hari ini tanpa mengubah tagihan HR atau bagian klinik. Job harian menjalankan hal yang sama untuk kemarin WIB.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-payment-reconciliations",
    tag = "corporate-invoices",
    operation_id = "corporate_payment_reconciliation_run",
    security(("bearer" = [])),
    responses(
        (status = 201, description = "Putaran tercatat beserta temuannya.", body = ReconciliationRunCreatedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3151: pembayaran lewat payment gateway belum dikonfigurasi; tidak ada yang diperiksa.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn start_run(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let s = svc::manual(
            state.pool(),
            state.clock(),
            state.corporate_payments(),
            &principal,
        )
        .await?;
        let (run, items) = svc::detail(state.pool(), s.id).await?;
        ReconciliationRunDetailDto::new(&run, items)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail satu putaran rekonsiliasi: ringkasan dan semua temuan, tingkat tertinggi dulu (US-1924 AC1, AC2, AC4).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-payment-reconciliations/{reconciliation_run_id}",
    tag = "corporate-invoices",
    operation_id = "corporate_payment_reconciliation_detail",
    security(("bearer" = [])),
    params(("reconciliation_run_id" = String, Path, description = "ID putaran (UUID).")),
    responses(
        (status = 200, description = "Detail putaran.", body = ReconciliationRunDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Putaran tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn run_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let (run, items) = svc::detail(state.pool(), id).await?;
        ReconciliationRunDetailDto::new(&run, items)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
