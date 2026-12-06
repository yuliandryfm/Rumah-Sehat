//! Handler backoffice invoice B2B (CR-047 Paket 5a): `POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`
//! (pembatalan + invoice pengganti oleh Keuangan, US-1909 AC2). Kebijakan `policy::finance_invoices` (realm `admin`,
//! sub-peran Keuangan; lainnya `403`, realm lain `401`, oleh middleware). Respons `no-store`.

use super::dto::{InvoiceReplacementDto, InvoiceReplacementEnvelope, InvoiceReplacementRequest};
use super::replace;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(policy::finance_invoices(), routes!(replace_invoice))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "b2b_invoice_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "reason_code",
            "invalid_format",
            "Pilih alasan pembatalan yang tersedia",
        )]),
        _ => CorporateError::BadRequest,
    }
}

/// Membatalkan invoice B2B dan menerbitkan invoice pengganti dalam satu transaksi (US-1909 AC2). Hanya invoice Terbit
/// atau Lewat jatuh tempo (tanpa alokasi pembayaran). Nominal pengganti dari harga terkunci yang sama; data perusahaan
/// dan rekening tujuan disalin ulang; jatuh tempo dihitung dari tanggal terbit pengganti; HR menerima email
/// pemberitahuan. Baris invoice lama tidak diubah.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_replace",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice yang dibatalkan (UUID).")),
    request_body(content = InvoiceReplacementRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Invoice lama dibatalkan dan invoice pengganti terbit.", body = InvoiceReplacementEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: invoice tidak dapat dibatalkan pada status ini (sudah Dibatalkan atau Lunas) atau sedang diubah bersamaan. 3124: penagihan korporat belum aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan pembatalan tidak valid atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn replace_invoice(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<InvoiceReplacementRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let out = replace::replace(
            state.pool(),
            state.shared_clock(),
            state.corporate_billing(),
            &principal,
            id,
            req.reason_code.into(),
        )
        .await?;
        InvoiceReplacementDto::new(out.cancelled_invoice_id, out.invoice)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
