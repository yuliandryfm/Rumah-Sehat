//! Handler backoffice invoice B2B: `POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`
//! (pembatalan + invoice pengganti oleh Keuangan, US-1909 AC2; CR-047 Paket 5a) dan `GET /backoffice/v1/corporate-invoices`
//! (daftar invoice lintas perusahaan untuk halaman Keuangan, TD-441; CR-047 Paket 5b). Kebijakan `policy::finance_invoices` (realm `admin`,
//! sub-peran Keuangan; lainnya `403`, realm lain `401`, oleh middleware). CR-055: `GET /backoffice/v1/overdue-invoice-summary`
//! (kartu Beranda staf) dengan kebijakan `policy::overdue_invoice_summary` (Keuangan atau Super Admin). Respons `no-store`.

use super::dto::{
    BackofficeInvoiceListEnvelope, BackofficeInvoiceListParams, BackofficeInvoiceSummaryDto,
    InvoiceReplacementDto, InvoiceReplacementEnvelope, InvoiceReplacementRequest,
    OverdueInvoiceSummaryDto, OverdueInvoiceSummaryEnvelope,
};
use super::{payment, read, replace};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::Json;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use std::collections::HashMap;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::finance_invoices(), routes!(list_invoices))
        .routes(policy::finance_invoices(), routes!(replace_invoice))
        .routes(policy::overdue_invoice_summary(), routes!(overdue_summary))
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

/// Daftar invoice B2B semua perusahaan untuk Keuangan, terbaru dulu (TD-441), dapat disaring menurut status yang
/// dilihat (`status`, CR-055; mis. `overdue` untuk semua invoice lewat jatuh tempo): nomor, perusahaan (nama salinan saat
/// terbit), paket, status UP-80 (Terbit yang melewati jatuh tempo tampil Lewat jatuh tempo), tanggal, total, dan nomor
/// invoice yang digantikan. Tanpa NPWP, alamat, rekening, dan peserta.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-invoices",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_list_backoffice",
    security(("bearer" = [])),
    params(BackofficeInvoiceListParams),
    responses(
        (status = 200, description = "Daftar invoice.", body = BackofficeInvoiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor, limit, atau status).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_invoices(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<BackofficeInvoiceListParams>, QueryRejection>,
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
        let (items, meta) = read::list_all(
            state.pool(),
            state.clock(),
            cursor,
            p.limit,
            p.status.map(Into::into),
        )
        .await?;
        let ids: Vec<Uuid> = items.iter().map(|v| v.id).collect();
        let totals: HashMap<Uuid, (i64, i64)> = payment::invoice_payments(state.pool(), &ids)
            .await?
            .into_iter()
            .map(|r| (r.b2b_invoice_id, (r.effective_idr, r.pending_idr)))
            .collect();
        let items = items
            .into_iter()
            .map(|v| {
                let t = totals.get(&v.id).copied().unwrap_or((0, 0));
                BackofficeInvoiceSummaryDto::from_view(v, t)
            })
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
        (status = 409, description = "3005: invoice tidak dapat dibatalkan pada status ini (sudah Dibatalkan atau Lunas) atau sedang diubah bersamaan. 3124: penagihan korporat belum aktif. 3125: perusahaan sudah dihapus; invoice lama tetap berlaku. 3145: invoice masih punya alokasi pembayaran (menunggu atau Berlaku); balik alokasinya dulu.", body = ErrorEnvelope, content_type = "application/json"),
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

/// Ringkasan invoice B2B lewat jatuh tempo semua perusahaan untuk Beranda staf (CR-055): jumlah, total, dan paling
/// banyak 5 invoice yang paling lama lewat (nomor, perusahaan, jatuh tempo, total, hari lewat). Lewat jatuh tempo =
/// belum lunas dan jatuh tempo sebelum hari ini WIB; jatuh tempo hari ini belum lewat. Daftar lengkap untuk Keuangan:
/// `GET /backoffice/v1/corporate-invoices?status=overdue`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/overdue-invoice-summary",
    tag = "corporate-invoices",
    operation_id = "overdue_invoice_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Ringkasan invoice lewat jatuh tempo.", body = OverdueInvoiceSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn overdue_summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
) -> Response {
    let r = async {
        let v = read::overdue_summary(state.pool(), state.clock()).await?;
        OverdueInvoiceSummaryDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}
