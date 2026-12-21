//! Handler backoffice invoice B2B: `POST /backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement`
//! (pembatalan + invoice pengganti oleh Keuangan, US-1909 AC2; CR-047 Paket 5a) dan `GET /backoffice/v1/corporate-invoices`
//! (daftar invoice lintas perusahaan untuk halaman Keuangan, TD-441; CR-047 Paket 5b). Kebijakan `policy::finance_invoices` (realm `admin`,
//! sub-peran Keuangan; lainnya `403`, realm lain `401`, oleh middleware). CR-055: `GET /backoffice/v1/overdue-invoice-summary`
//! (kartu Beranda staf) dengan kebijakan `policy::overdue_invoice_summary` (Keuangan atau Super Admin). CR-057 Paket 4A
//! (US-1926 AC4-AC5): `POST .../{b2b_invoice_id}/tax-invoice-refs` dan `.../tax-invoice-refs/{tax_invoice_ref_id}/reversal`
//! (nomor faktur pajak klinik, kebijakan `policy::finance_invoices`). US-1916 AC1 (TD-643):
//! `GET /backoffice/v1/corporate-clients/{corporate_client_id}/invoices` (invoice satu perusahaan untuk panel Daftar
//! perusahaan, kebijakan `policy::verifier`). Respons `no-store`.

use super::dto::{
    BackofficeInvoiceListEnvelope, BackofficeInvoiceListParams, BackofficeInvoiceSummaryDto,
    CorporateInvoiceListEnvelope, CorporateInvoiceSummaryDto, InvoiceListParams,
    InvoiceReplacementDto, InvoiceReplacementEnvelope, InvoiceReplacementRequest,
    OverdueInvoiceSummaryDto, OverdueInvoiceSummaryEnvelope, TaxInvoiceRefCreateRequest,
    TaxInvoiceRefCreatedEnvelope, TaxInvoiceRefDto, TaxInvoiceRefReversedEnvelope,
};
use super::payment_dto::parse_date;
use super::tax_invoice_ref::{self, NewTaxInvoiceRef};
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
        .routes(policy::finance_invoices(), routes!(record_tax_invoice_ref))
        .routes(policy::finance_invoices(), routes!(reverse_tax_invoice_ref))
        .routes(policy::overdue_invoice_summary(), routes!(overdue_summary))
        .routes(policy::verifier(), routes!(list_company_invoices))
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
/// dan klinik penerbit disalin ulang (tanpa rekening tujuan); jatuh tempo dihitung dari tanggal terbit pengganti; HR menerima email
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
        (status = 409, description = "3005: invoice tidak dapat dibatalkan pada status ini (sudah Dibatalkan atau Lunas) atau sedang diubah bersamaan. 3125: perusahaan sudah dihapus; invoice lama tetap berlaku. 3145: invoice masih punya alokasi pembayaran (menunggu atau Berlaku); balik alokasinya dulu. 3152: invoice masih punya instruksi pembayaran aktif; tunggu sampai instruksi berakhir (US-1909 AC8).", body = ErrorEnvelope, content_type = "application/json"),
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

fn tax_body_error(e: &JsonRejection) -> CorporateError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CorporateError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CorporateError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CorporateError::Validation(vec![FieldError::new(
            "$body",
            "invalid_format",
            "Isian tidak valid atau ada isian yang tidak dikenal",
        )]),
        _ => CorporateError::BadRequest,
    }
}

/// Mencatat nomor faktur pajak yang diterbitkan klinik pelaksana di luar aplikasi atas invoice Lunas (US-1926 AC4).
/// Satu nomor berlaku per invoice; koreksi lewat pembalik lalu catat nomor baru. Tercatat E-08. Aplikasi tidak
/// menerbitkan faktur pajak DJP.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_tax_invoice_ref_record",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID).")),
    request_body(content = TaxInvoiceRefCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Nomor faktur pajak tercatat dan berlaku.", body = TaxInvoiceRefCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: invoice belum Lunas (US-1926 AC5). 3260: invoice sudah punya nomor faktur pajak yang berlaku.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Nomor atau tanggal faktur tidak valid, atau field tidak dikenal.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn record_tax_invoice_ref(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<TaxInvoiceRefCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, tax_body_error(&e)),
    };
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| CorporateError::NotFound)?;
        let v = tax_invoice_ref::record(
            state.pool(),
            state.clock(),
            &principal,
            id,
            NewTaxInvoiceRef {
                number: req.tax_invoice_number,
                date: parse_date(&req.tax_invoice_date),
            },
        )
        .await?;
        TaxInvoiceRefDto::new(v, principal.account_id())
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membalik nomor faktur pajak yang berlaku (koreksi, US-1926 AC4): baris asal tidak diubah, baris pembalik
/// ditambahkan (ADR-004). Nomor yang dibalik tidak lagi tampil ke HR. Tercatat E-08.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs/{tax_invoice_ref_id}/reversal",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_tax_invoice_ref_reverse",
    security(("bearer" = [])),
    params(
        ("b2b_invoice_id" = String, Path, description = "ID invoice (UUID)."),
        ("tax_invoice_ref_id" = String, Path, description = "ID nomor faktur pajak yang dibalik (UUID).")
    ),
    responses(
        (status = 201, description = "Nomor faktur pajak dibalik.", body = TaxInvoiceRefReversedEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice atau nomor faktur pajak tidak ditemukan di invoice itu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: nomor faktur pajak sudah dibalik.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reverse_tax_invoice_ref(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_invoice, raw_ref)): Path<(String, String)>,
) -> Response {
    let r = async {
        let invoice = Uuid::parse_str(&raw_invoice).map_err(|_| CorporateError::NotFound)?;
        let tax_ref = Uuid::parse_str(&raw_ref).map_err(|_| CorporateError::NotFound)?;
        let v = tax_invoice_ref::reverse(state.pool(), state.clock(), &principal, invoice, tax_ref)
            .await?;
        TaxInvoiceRefDto::new(v, principal.account_id())
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Invoice satu perusahaan untuk Verifikator, terbaru dulu (US-1916 AC1): nomor, paket, status (Terbit yang melewati
/// jatuh tempo tampil Lewat jatuh tempo), tanggal terbit, jatuh tempo, total, dan nomor invoice yang digantikan. Tanpa
/// NPWP, alamat, rekening, peserta, ringkasan, atau hasil. Perusahaan tidak ada, terhapus, atau ID rusak `404`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/invoices",
    tag = "corporate-verification",
    operation_id = "corporate_client_invoice_list",
    security(("bearer" = [])),
    params(
        ("corporate_client_id" = String, Path, description = "ID perusahaan (UUID)."),
        InvoiceListParams
    ),
    responses(
        (status = 200, description = "Invoice perusahaan.", body = CorporateInvoiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah (termasuk token HR realm korporat), sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada atau sudah dihapus.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau limit).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_company_invoices(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    Path(raw): Path<String>,
    params: Result<Query<InvoiceListParams>, QueryRejection>,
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
            read::list_for_company(state.pool(), state.clock(), client_id, cursor, p.limit).await?;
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
