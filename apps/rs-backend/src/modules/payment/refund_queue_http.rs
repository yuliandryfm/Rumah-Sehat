//! Handler dan DTO Back Office antrean dana pasien yang perlu dikembalikan secara manual (TD-1205, TD-749(c) bagian
//! manual; US-806 RF-12/RF-13/RF-14). Hanya Keuangan (`policy::refund_queue`); sub-peran lain `403`, realm lain `401`.
//! Respons `no-store` (data keuangan). Daftar hanya membaca; pembuatan refund (`POST .../refund`) beraudit E-08.

use super::error::RefundQueueError as E;
use super::policy;
use super::refund_queue::{self as service, QueueItem, ReceiptRefundOutcome, RefundCase};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Meta, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::refund_queue(), routes!(list_refund_queue))
        .routes(policy::refund_queue(), routes!(create_receipt_refund))
}

// ---------------------------------------------------------------- DTO

/// Kasus refund (PRD §3.5): `rf_12` pembayaran ganda, `rf_13` dana sesudah pesanan kedaluwarsa tanpa slot/stok,
/// `rf_14` nominal berbeda dari total pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub(super) enum RefundCaseDto {
    /// RF-12: pembayaran ganda.
    #[serde(rename = "rf_12")]
    Rf12,
    /// RF-13: dana sesudah pesanan kedaluwarsa, slot/stok tidak tersedia.
    #[serde(rename = "rf_13")]
    Rf13,
    /// RF-14: nominal berbeda dari total pesanan.
    #[serde(rename = "rf_14")]
    Rf14,
}

impl RefundCaseDto {
    const fn from_case(c: RefundCase) -> Self {
        match c {
            RefundCase::Rf12 => Self::Rf12,
            RefundCase::Rf13 => Self::Rf13,
            RefundCase::Rf14 => Self::Rf14,
        }
    }
}

/// Parameter halaman antrean.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct RefundQueueParams {
    /// Hanya satu kasus: `rf_12`, `rf_13`, atau `rf_14`. Kosong = semua.
    #[param(max_length = 8, example = "rf_14")]
    refund_case: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Pesanan asal dana (tanpa data pasien atau penerima layanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundQueueOrderDto {
    order_id: String,
    /// Nomor pesanan `RS-YYMMDD-XXXXXX`.
    #[schema(example = "RS-270301-7K2M9Q")]
    order_number: String,
    /// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`).
    #[schema(example = "clinic_registration")]
    order_kind: String,
    /// Status pesanan kini (kode PRD §3.6).
    #[schema(example = "expired")]
    status: String,
    /// Nama tampilan rekanan pelaksana.
    partner_name: String,
}

/// Satu dana pasien yang perlu dikembalikan. Nominal yang dikembalikan = seluruh `amount_received_idr` (PRD §3.5).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundQueueItemDto {
    payment_receipt_id: String,
    refund_case: RefundCaseDto,
    /// Waktu dana dicatat Ruang Sehat (urutan antrean).
    #[schema(format = DateTime)]
    recorded_at: String,
    /// Waktu dana dibenarkan cek status payment gateway.
    #[schema(format = DateTime)]
    received_at: String,
    /// Dana yang diterima (Rupiah) = nominal yang dikembalikan.
    amount_received_idr: i64,
    /// Total percobaan pembayaran yang dibayar (Rupiah); berbeda dari dana yang diterima pada `rf_14`.
    expected_amount_idr: i64,
    /// Penyedia: `doku` atau `doku_simulation` (bukan dana sungguhan).
    #[schema(example = "doku")]
    gateway_provider: String,
    /// Referensi pembayaran di dasbor payment gateway (`PP-YYMMDD-XXXXXX`, nomor invoice DOKU).
    #[schema(example = "PP-270301-4H8T2W")]
    gateway_order_ref: String,
    /// ID transaksi penyedia bila ada.
    gateway_transaction_ref: Option<String>,
    /// Kode metode DOKU Checkout, misalnya `QRIS`.
    #[schema(example = "QRIS")]
    payment_method_code: String,
    order: RefundQueueOrderDto,
    /// Refund atas dana ini bila sudah dibuat (otomatis untuk `rf_12`/`rf_13`, oleh Keuangan atau otomatis sesudah PB-16
    /// untuk `rf_14`); `null` = belum ada refund.
    refund: Option<RefundQueueRefundDto>,
}

/// Refund atas satu dana di antrean.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundQueueRefundDto {
    refund_id: String,
    /// Status refund: `processing` (Diproses), `succeeded` (Berhasil), `failed` (Gagal), `needs_review` (Perlu dicek).
    #[schema(example = "processing")]
    status: String,
}

/// Refund yang dibuat (atau sudah ada) atas satu dana.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReceiptRefundDto {
    refund_id: String,
    refund_case: RefundCaseDto,
    /// Status refund kini (lihat `RefundQueueRefundDto.status`).
    #[schema(example = "processing")]
    status: String,
    /// Nominal refund (Rupiah) = seluruh dana yang diterima.
    amount_idr: i64,
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// `true` bila refund sudah ada sebelum permintaan ini (dibuat otomatis atau kiriman ulang); tanpa efek.
    replayed: bool,
}

impl ReceiptRefundDto {
    fn new(o: ReceiptRefundOutcome) -> Result<Self, E> {
        Ok(Self {
            refund_id: o.refund_id.hyphenated().to_string(),
            refund_case: RefundCaseDto::from_case(o.refund_case),
            status: o.status.as_str().to_owned(),
            amount_idr: o.amount_idr,
            status_changed_at: o
                .status_changed_at
                .format(&Rfc3339)
                .map_err(|_| E::Internal("timestamp_format"))?,
            replayed: o.replayed,
        })
    }
}

impl RefundQueueItemDto {
    fn from_item(i: QueueItem) -> Result<Self, time::error::Format> {
        Ok(Self {
            payment_receipt_id: i.payment_receipt_id.hyphenated().to_string(),
            refund_case: RefundCaseDto::from_case(i.refund_case),
            recorded_at: i.recorded_at.format(&Rfc3339)?,
            received_at: i.received_at.format(&Rfc3339)?,
            amount_received_idr: i.amount_received_idr,
            expected_amount_idr: i.expected_amount_idr,
            gateway_provider: i.gateway_provider,
            gateway_order_ref: i.gateway_order_ref,
            gateway_transaction_ref: i.gateway_transaction_ref,
            payment_method_code: i.payment_method_code,
            order: RefundQueueOrderDto {
                order_id: i.order.order_id.hyphenated().to_string(),
                order_number: i.order.order_number,
                order_kind: i.order.order_kind,
                status: i.order.status,
                partner_name: i.order.partner_name,
            },
            refund: i.refund.map(|(id, status)| RefundQueueRefundDto {
                refund_id: id.hyphenated().to_string(),
                status: status.as_str().to_owned(),
            }),
        })
    }
}

envelope_schema!(
    /// Respons satu halaman antrean dana pasien yang perlu dikembalikan.
    RefundQueueEnvelope {
        page: RefundQueueItemDto,
        RefundQueueData
    }
);

envelope_schema!(
    /// Respons refund atas satu dana pasien.
    ReceiptRefundEnvelope {
        data: ReceiptRefundDto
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
        tracing::error!(error = *what, "patient_refund_queue_request_failed");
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

const READ_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

// ---------------------------------------------------------------- handler

/// Dana pasien yang masuk tetapi tidak menjadi pembayaran pesanan (RF-12, RF-13, RF-14), terbaru dulu, berpaginasi
/// cursor (TD-1205), masing-masing dengan refund-nya bila sudah dibuat (US-806). RF-12/RF-13 di-refund otomatis; RF-14
/// menunggu Keuangan dalam PB-16 (`POST .../{payment_receipt_id}/refund`) atau dibuat otomatis sesudahnya.
#[utoipa::path(
    get,
    path = "/backoffice/v1/patient-refund-queue",
    tag = "payment-refund",
    operation_id = "patient_refund_queue_list",
    security(("bearer" = [])),
    params(RefundQueueParams),
    responses(
        (status = 200, description = "Satu halaman antrean.", body = RefundQueueEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (kasus, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_refund_queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<RefundQueueParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let case = service::case_filter(q.refund_case.as_deref())?;
        let after = q.cursor.as_deref().map(service::parse_cursor).transpose()?;
        let limit = service::page_size(q.limit)?;
        let p = service::queue(state.pool(), &principal, case, after, limit).await?;
        let meta = Meta {
            next_cursor: p.next.map(service::cursor),
            has_more: p.next.is_some(),
        };
        let items = p
            .items
            .into_iter()
            .map(RefundQueueItemDto::from_item)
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

/// Keuangan membuat refund seluruh dana atas satu dana pasien di antrean (RF-14 nominal berbeda dalam PB-16, US-802 AC3;
/// juga RF-12/RF-13 yang belum punya refund). Kasus diturunkan dari penilaian dana. Refund lahir "Diproses" (E-08),
/// pasien diberi tahu, dan pekerja refund mengeksekusinya. Dana yang sudah punya refund = refund itu dengan
/// `replayed: true` tanpa efek. Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-refund-queue/{payment_receipt_id}/refund",
    tag = "payment-refund",
    operation_id = "patient_refund_queue_refund_create",
    security(("bearer" = [])),
    params(("payment_receipt_id" = String, Path, description = "ID penerimaan dana (UUID) dari antrean.")),
    responses(
        (status = 200, description = "Refund dibuat (atau sudah ada sebelumnya, `replayed`).", body = ReceiptRefundEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: dana tidak ada di antrean (tidak dikenal atau sudah menjadi pembayaran pesanan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_receipt_refund(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = Uuid::parse_str(&raw).map_err(|_| E::NotFound)?;
        let o = service::create_refund(state.pool(), state.clock(), &principal, id).await?;
        ReceiptRefundDto::new(o)
    }
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-1205 (kode kasus di API sama dengan DD A14.1 `refund_case`)
    #[test]
    fn case_codes_serialize_like_the_domain() {
        for c in RefundCase::ALL {
            assert_eq!(
                serde_json::to_value(RefundCaseDto::from_case(c)).unwrap(),
                serde_json::Value::from(c.code())
            );
        }
    }
}
