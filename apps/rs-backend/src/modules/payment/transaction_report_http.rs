//! Handler dan DTO Back Office laporan transaksi pasien (US-811 AC1 dan AC3 bagian pasien). Daftar dan ringkasan:
//! Keuangan dan Super Admin (`policy::transaction_report`); ekspor CSV: hanya Keuangan (`policy::transaction_export`).
//! Sub-peran lain `403`, realm lain `401`. Respons `no-store` (data keuangan). Hanya membaca; ekspor mencatat E-12.

use super::error::TransactionReportError as E;
use super::policy;
use super::transaction_report::{self as service, RawFilter, Summary, Transaction};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Meta, Success};
use foundation::CorrelationId;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::transaction_report(), routes!(list_transactions))
        .routes(policy::transaction_report(), routes!(transaction_summary))
        .routes(policy::transaction_export(), routes!(export_transactions))
}

// ---------------------------------------------------------------- DTO

/// Filter laporan (daftar, ringkasan, dan ekspor memakai filter yang sama).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ReportFilterParams {
    /// Tanggal awal (WIB, termasuk), `YYYY-MM-DD`.
    #[param(max_length = 10, example = "2027-03-01")]
    from: Option<String>,
    /// Tanggal akhir (WIB, termasuk), `YYYY-MM-DD`; rentang paling panjang 366 hari.
    #[param(max_length = 10, example = "2027-03-31")]
    to: Option<String>,
    /// Rekanan pelaksana.
    #[param(max_length = 36)]
    partner_id: Option<String>,
    /// Jenis pesanan: `consultation`, `clinic_registration`, `lab_registration`, `home_visit`, atau `product`.
    #[param(max_length = 32, example = "clinic_registration")]
    order_kind: Option<String>,
    /// Status pesanan kini (kode PRD §3.6) yang dapat dicapai sesudah pembayaran, misalnya `confirmed` atau `completed`.
    #[param(max_length = 32, example = "completed")]
    status: Option<String>,
}

impl ReportFilterParams {
    fn raw(self) -> RawFilter {
        RawFilter {
            from: self.from,
            to: self.to,
            partner_id: self.partner_id,
            order_kind: self.order_kind,
            status: self.status,
        }
    }
}

/// Filter dan halaman laporan.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ReportPageParams {
    /// Tanggal awal (WIB, termasuk), `YYYY-MM-DD`.
    #[param(max_length = 10, example = "2027-03-01")]
    from: Option<String>,
    /// Tanggal akhir (WIB, termasuk), `YYYY-MM-DD`; rentang paling panjang 366 hari.
    #[param(max_length = 10, example = "2027-03-31")]
    to: Option<String>,
    /// Rekanan pelaksana.
    #[param(max_length = 36)]
    partner_id: Option<String>,
    /// Jenis pesanan: `consultation`, `clinic_registration`, `lab_registration`, `home_visit`, atau `product`.
    #[param(max_length = 32, example = "clinic_registration")]
    order_kind: Option<String>,
    /// Status pesanan kini (kode PRD §3.6) yang dapat dicapai sesudah pembayaran, misalnya `confirmed` atau `completed`.
    #[param(max_length = 32, example = "completed")]
    status: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Pesanan asal transaksi (tanpa data pasien atau penerima layanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TransactionOrderDto {
    order_id: String,
    /// Nomor pesanan `RS-YYMMDD-XXXXXX`.
    #[schema(example = "RS-270301-7K2M9Q")]
    order_number: String,
    /// Jenis pesanan.
    #[schema(example = "clinic_registration")]
    order_kind: String,
    /// Status pesanan kini (kode PRD §3.6).
    #[schema(example = "confirmed")]
    status: String,
    partner_id: String,
    /// Nama tampilan rekanan pelaksana.
    partner_name: String,
}

/// Satu transaksi pasien. Semua nominal Rupiah dari harga terkunci saat pembayaran (bukan laporan payment gateway).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TransactionDto {
    /// Waktu pembayaran mengonfirmasi pesanan (urutan daftar).
    #[schema(format = DateTime)]
    paid_at: String,
    /// Kode metode DOKU Checkout, misalnya `QRIS`.
    #[schema(example = "QRIS")]
    payment_method_code: String,
    /// Penyedia: `doku` atau `doku_simulation` (bukan dana sungguhan).
    #[schema(example = "doku")]
    gateway_provider: String,
    /// Harga rekanan sebelum margin.
    partner_price_idr: i64,
    /// Margin Ruang Sehat.
    margin_idr: i64,
    /// Ongkos kirim (Rp0 untuk pendaftaran dan konsultasi).
    shipping_fee_idr: i64,
    /// Biaya transaksi metode yang dibebankan ke pasien (Rp0 untuk QRIS).
    transaction_fee_idr: i64,
    /// MDR QRIS terkunci yang dipotong dari bagian rekanan; `null` untuk metode lain.
    #[schema(required)]
    mdr_idr: Option<i64>,
    /// Bagian rekanan = harga rekanan dikurangi MDR.
    partner_share_idr: i64,
    /// Total yang dibayar pasien.
    total_idr: i64,
    order: TransactionOrderDto,
}

impl TransactionDto {
    fn from_item(t: Transaction) -> Result<Self, time::error::Format> {
        let a = t.amounts;
        Ok(Self {
            paid_at: t.paid_at.format(&Rfc3339)?,
            payment_method_code: t.payment_method_code,
            gateway_provider: t.gateway_provider,
            partner_price_idr: a.partner_price_idr,
            margin_idr: a.margin_idr,
            shipping_fee_idr: a.shipping_fee_idr,
            transaction_fee_idr: a.transaction_fee_idr,
            mdr_idr: a.mdr_idr,
            partner_share_idr: a.partner_share_idr,
            total_idr: a.total_idr,
            order: TransactionOrderDto {
                order_id: t.order.order_id.hyphenated().to_string(),
                order_number: t.order.order_number,
                order_kind: t.order.order_kind,
                status: t.order.status,
                partner_id: t.order.partner_id.hyphenated().to_string(),
                partner_name: t.order.partner_name,
            },
        })
    }
}

/// Jumlah seluruh transaksi hasil filter (bukan hanya satu halaman).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TransactionSummaryDto {
    /// Banyak transaksi.
    transaction_count: i64,
    total_idr: i64,
    partner_price_idr: i64,
    margin_idr: i64,
    shipping_fee_idr: i64,
    transaction_fee_idr: i64,
    /// Jumlah MDR QRIS terkunci.
    mdr_idr: i64,
    partner_share_idr: i64,
}

impl TransactionSummaryDto {
    fn from_summary(s: Summary) -> Self {
        Self {
            transaction_count: s.transaction_count,
            total_idr: s.total_idr,
            partner_price_idr: s.partner_price_idr,
            margin_idr: s.margin_idr,
            shipping_fee_idr: s.shipping_fee_idr,
            transaction_fee_idr: s.transaction_fee_idr,
            mdr_idr: s.mdr_idr,
            partner_share_idr: s.partner_share_idr,
        }
    }
}

envelope_schema!(
    /// Respons satu halaman transaksi pasien.
    TransactionReportEnvelope {
        page: TransactionDto,
        TransactionReportData
    }
);

/// Hasil ekspor: isi berkas CSV dibungkus amplop JSON (ADR-034 butir 5: daftar endpoint berkas tidak bertambah tanpa
/// persetujuan pemilik); klien membentuk unduhan dari `csv` dengan nama `filename`.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TransactionExportDto {
    /// Nama berkas yang disarankan (`transaksi-pasien-YYYYMMDDTHHMMSSZ.csv`, waktu server UTC).
    #[schema(example = "transaksi-pasien-20270301T030000Z.csv")]
    filename: String,
    /// Isi CSV UTF-8 dengan BOM: satu baris judul lalu satu baris per transaksi; sel diawali karakter rumus dinetralkan.
    csv: String,
    /// Banyak transaksi di berkas.
    row_count: i64,
}

envelope_schema!(
    /// Respons ringkasan transaksi pasien.
    TransactionSummaryEnvelope {
        data: TransactionSummaryDto
    }
);

envelope_schema!(
    /// Respons ekspor CSV transaksi pasien.
    TransactionExportEnvelope {
        data: TransactionExportDto
    }
);

// ---------------------------------------------------------------- pembantu

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: E) -> Response {
    if let E::Internal(what) = &e {
        tracing::error!(error = *what, "patient_transaction_report_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn query_error() -> E {
    E::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

const READ_401: &str = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.";

// ---------------------------------------------------------------- handler

/// Transaksi pasien (pesanan yang dikonfirmasi pembayaran), terbaru dulu, berpaginasi cursor (US-811 AC1). Nominal dari
/// harga terkunci; pajak, refund, dan status pembagian payment gateway belum tersedia.
#[utoipa::path(
    get,
    path = "/backoffice/v1/patient-transactions",
    tag = "payment-report",
    operation_id = "patient_transactions_list",
    security(("bearer" = [])),
    params(ReportPageParams),
    responses(
        (status = 200, description = "Satu halaman transaksi.", body = TransactionReportEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (tanggal, rentang, rekanan, jenis, status, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk data transaksi tidak konsisten.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_transactions(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ReportPageParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let after = q.cursor.as_deref().map(service::parse_cursor).transpose()?;
        let limit = service::page_size(q.limit)?;
        let filter = service::parse_filter(&RawFilter {
            from: q.from,
            to: q.to,
            partner_id: q.partner_id,
            order_kind: q.order_kind,
            status: q.status,
        })?;
        let p = service::page(state.pool(), &principal, &filter, after, limit).await?;
        let meta = Meta {
            next_cursor: p.next.map(service::cursor),
            has_more: p.next.is_some(),
        };
        let items = p
            .items
            .into_iter()
            .map(TransactionDto::from_item)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| E::Internal("timestamp_format"))?;
        Ok::<_, E>((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => no_store(
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Jumlah seluruh transaksi hasil filter (US-811 AC1). Hasil lebih dari 5.000 transaksi = `422` (persempit filter).
#[utoipa::path(
    get,
    path = "/backoffice/v1/patient-transactions/summary",
    tag = "payment-report",
    operation_id = "patient_transactions_summary",
    security(("bearer" = [])),
    params(ReportFilterParams),
    responses(
        (status = 200, description = "Ringkasan.", body = TransactionSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid, atau hasil melebihi 5.000 transaksi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk data transaksi tidak konsisten.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn transaction_summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ReportFilterParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let filter = service::parse_filter(&q.raw())?;
        service::summary(state.pool(), &principal, &filter).await
    }
    .await;
    match r {
        Ok(s) => no_store(
            ApiSuccess(
                Success::ok(TransactionSummaryDto::from_summary(s)).with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Ekspor CSV hasil filter, khusus Keuangan (US-811 AC3). Event E-12 dicatat sebelum isi dikirim; hasil lebih dari
/// 5.000 transaksi = `422`; lebih dari 10 ekspor per menit per akun atau dua ekspor lain sedang berjalan = `429` (TD-1622).
/// Isi CSV ada di `data.csv` (amplop JSON, tanpa endpoint berkas baru).
#[utoipa::path(
    get,
    path = "/backoffice/v1/patient-transactions/export",
    tag = "payment-report",
    operation_id = "patient_transactions_export",
    security(("bearer" = [])),
    params(ReportFilterParams),
    responses(
        (status = 200, description = "Isi CSV hasil filter dalam amplop JSON (tanpa cache).", body = TransactionExportEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan (termasuk Super Admin).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid, atau hasil melebihi 5.000 transaksi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: lebih dari 10 ekspor per menit dari akun ini, atau dua ekspor lain sedang berjalan; tanpa isi dan tanpa event E-12.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk event E-12 gagal dicatat (tidak ada isi).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn export_transactions(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ReportFilterParams>, QueryRejection>,
) -> Response {
    let r = async {
        // Kebijakan peran dulu: non-Keuangan selalu 403 dan tidak memakai anggaran ekspor (review p21).
        service::authorize_export(&principal)?;
        // Batas ekspor (TD-1622) sebelum filter dan database: setiap permintaan ekspor Keuangan dihitung, slot dipegang
        // sampai berkas selesai disusun.
        let _slot = state
            .patient_transaction_export()
            .admit(&principal, service::ROUTE_EXPORT)?;
        let Query(q) = params.map_err(|_| query_error())?;
        let filter = service::parse_filter(&q.raw())?;
        service::export(state.pool(), state.clock(), &principal, &filter).await
    }
    .await;
    match r {
        Ok(file) => no_store(
            ApiSuccess(
                Success::ok(TransactionExportDto {
                    filename: file.filename,
                    csv: file.body,
                    row_count: file.rows,
                })
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}
