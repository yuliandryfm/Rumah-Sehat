//! Handler invoice B2B untuk HR (CR-047 Paket 5b, US-1909 AC1, AC3-AC5): `GET /v1/corporate/invoices`,
//! `GET /v1/corporate/invoices/{b2b_invoice_id}`, dan `GET /v1/corporate/invoices/{b2b_invoice_id}/document` (PDF).
//! Kebijakan `policy::hr_orders` (HR perusahaan Aktif; perusahaan Menunggu verifikasi/Ditolak `403`, Nonaktif `401`,
//! token realm lain `401`, oleh middleware). Perusahaan selalu dari keanggotaan sesi. `{b2b_invoice_id}` menerima ID
//! (UUID) atau nomor invoice; bentuk lain, tidak ada, atau milik perusahaan lain = `404` `3001` (US-1909 AC4). Semua rute
//! terdaftar di harness isolasi `tests/corporate_isolation.rs` (H-18). Respons `no-store`.

use super::document;
use super::dto::{
    CorporateInvoiceDetailDto, CorporateInvoiceEnvelope, CorporateInvoiceListEnvelope,
    CorporateInvoiceSummaryDto, InvoiceListParams,
};
use super::read;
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
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_TYPE, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_orders(), routes!(list_invoices))
        .routes(policy::hr_orders(), routes!(get_invoice))
        .routes(policy::hr_orders(), routes!(download_invoice))
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_invoice_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Parameter kueri tidak sah.
fn query_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

/// Daftar invoice perusahaan Anda, terbaru dulu (KR-27): nomor, paket, status UP-80 (Terbit yang melewati jatuh tempo
/// tampil Lewat jatuh tempo), tanggal terbit, jatuh tempo, total, dan nomor invoice yang digantikan.
#[utoipa::path(
    get,
    path = "/v1/corporate/invoices",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_list",
    security(("bearer" = [])),
    params(InvoiceListParams),
    responses(
        (status = 200, description = "Daftar invoice perusahaan Anda.", body = CorporateInvoiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_invoices(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    params: Result<Query<InvoiceListParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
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
            read::list(state.pool(), state.clock(), &scope, cursor, p.limit).await?;
        let items = items
            .into_iter()
            .map(CorporateInvoiceSummaryDto::from_view)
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

/// Detail satu invoice perusahaan Anda dengan ID atau nomornya (US-1909 AC1, KR-28): klinik penerbit dan data perusahaan
/// salinan saat terbit, baris paket tanpa peserta, rincian harga klinik dan biaya platform Ruang Sehat, PPN per pihak,
/// total, jatuh tempo, dan rujukan invoice pengganti. Tanpa rekening tujuan: pembayaran hanya lewat menu Tagihan
/// (US-1909 AC7). Invoice
/// perusahaan lain dijawab sama dengan invoice yang tidak ada (US-1909 AC4).
#[utoipa::path(
    get,
    path = "/v1/corporate/invoices/{b2b_invoice_id}",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_get",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID) atau nomor invoice (IV-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Detail invoice.", body = CorporateInvoiceEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn get_invoice(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let v = read::detail(state.pool(), state.clock(), &scope, &raw).await?;
        CorporateInvoiceDetailDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Unduh invoice perusahaan Anda sebagai PDF (US-1909 AC3): isi sama dengan detail invoice, hanya data perusahaan Anda.
/// Unduhan tercatat E-12 sebelum berkas dikirim; invoice perusahaan lain atau tidak ada = `404` tanpa berkas dan tanpa
/// catatan unduhan.
#[utoipa::path(
    get,
    path = "/v1/corporate/invoices/{b2b_invoice_id}/document",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_document",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID) atau nomor invoice (IV-YYMMDD-XXXXXX).")),
    responses(
        (status = 200, description = "Berkas PDF invoice (lampiran, tanpa cache).", body = Vec<u8>, content_type = "application/pdf"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif (menunggu verifikasi atau ditolak).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk event E-12 gagal dicatat (tidak ada berkas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn download_invoice(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    Path(raw): Path<String>,
) -> Response {
    let file = match document::download(state.pool(), state.clock(), &scope, &raw).await {
        Ok(f) => f,
        Err(e) => return fail(&state, cid, e),
    };
    // Nama berkas hanya huruf, angka, dan tanda hubung dari nomor invoice; gagal membentuk header = galat, bukan berkas
    // tanpa nama.
    let Ok(disposition) =
        HeaderValue::from_str(&format!("attachment; filename=\"{}\"", file.filename))
    else {
        return fail(
            &state,
            cid,
            CorporateError::Internal("invoice_document_header"),
        );
    };
    let mut resp = Response::new(axum::body::Body::from(file.bytes));
    let h = resp.headers_mut();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/pdf"));
    h.insert(CONTENT_DISPOSITION, disposition);
    h.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    no_store(resp)
}
