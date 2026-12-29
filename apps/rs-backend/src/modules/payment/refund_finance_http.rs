//! Handler dan DTO Back Office tindak lanjut Keuangan atas refund pasien dan kewajiban rekanan (TD-1942; US-808 AC2,
//! AC4, AC5). Hanya Keuangan (`policy::refund_finance`); sub-peran lain `403`, realm lain `401`. Respons `no-store`
//! (data keuangan). Permintaan menolak field tidak dikenal. Tanpa data pasien atau penerima layanan.

use super::error::RefundFinanceError as E;
use super::policy;
use super::refund_domain::RefundStatus;
use super::refund_finance::{
    self as service, ActionItem, ManualTransfer, ObligationItem, ObligationOutcome, RefundOutcome,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Meta, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::refund_finance(), routes!(list_refund_actions))
        .routes(policy::refund_finance(), routes!(requeue_refund))
        .routes(policy::refund_finance(), routes!(record_manual_transfer))
        .routes(policy::refund_finance(), routes!(list_partner_obligations))
        .routes(policy::refund_finance(), routes!(settle_partner_obligation))
}

// ---------------------------------------------------------------- DTO

/// Parameter halaman antrean refund butuh tindakan.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct RefundActionParams {
    /// `failed` (Gagal) atau `needs_review` (Perlu dicek). Kosong = keduanya (antrean butuh tindakan).
    #[param(max_length = 16, example = "needs_review")]
    status: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Pesanan asal refund atau kewajiban (tanpa data pasien atau penerima layanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundFinanceOrderDto {
    order_id: String,
    /// Nomor pesanan `RS-YYMMDD-XXXXXX`.
    #[schema(example = "RS-270301-7K2M9Q")]
    order_number: String,
    /// Jenis pesanan (`consultation`, `clinic_registration`, `lab_registration`, `home_visit`, `product`).
    #[schema(example = "clinic_registration")]
    order_kind: String,
    /// Status pesanan kini (kode PRD §3.6).
    #[schema(example = "cancelled_by_patient")]
    status: String,
    /// Nama tampilan rekanan pelaksana.
    partner_name: String,
}

impl RefundFinanceOrderDto {
    fn new(o: crate::modules::ordering::api::FinanceOrderRef) -> Self {
        Self {
            order_id: o.order_id.hyphenated().to_string(),
            order_number: o.order_number,
            order_kind: o.order_kind,
            status: o.status,
            partner_name: o.partner_name,
        }
    }
}

/// Kewajiban rekanan yang melekat pada refund (AB-34).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundObligationBriefDto {
    partner_obligation_id: String,
    amount_idr: i64,
    /// `open` (Terbuka) atau `settled` (Selesai).
    #[schema(example = "open")]
    status: String,
}

/// Satu refund yang butuh tindakan Keuangan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundActionItemDto {
    refund_id: String,
    /// Kejadian refund (PRD §3.5), misalnya `rf_01` pembatalan pasien.
    #[schema(example = "rf_01")]
    refund_case: String,
    /// `failed` (Gagal, AB-32) atau `needs_review` (Perlu dicek, AB-35).
    #[schema(example = "needs_review")]
    status: String,
    /// Nominal yang dikembalikan ke pasien (Rupiah).
    amount_idr: i64,
    #[schema(format = DateTime)]
    created_at: String,
    /// Waktu status terakhir berubah.
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// Alasan perubahan status terakhir, misalnya `pb_19_elapsed` atau kode galat penyedia.
    reason_code: Option<String>,
    /// Refund pernah dikirim ke payment gateway.
    sent_to_provider: bool,
    /// Boleh diproses ulang (`POST .../requeue`): hanya Gagal.
    requeue_allowed: bool,
    /// Boleh dicatat sebagai transfer manual (`POST .../manual-transfer`): hanya Perlu dicek yang belum pernah dikirim
    /// ke payment gateway.
    manual_transfer_allowed: bool,
    /// Penyedia: `doku` atau `doku_simulation` (bukan dana sungguhan).
    #[schema(example = "doku")]
    gateway_provider: String,
    /// Referensi pembayaran asal di dasbor payment gateway (`PP-YYMMDD-XXXXXX`).
    #[schema(example = "PP-270301-4H8T2W")]
    gateway_order_ref: String,
    /// ID transaksi penyedia pembayaran asal bila ada.
    gateway_transaction_ref: Option<String>,
    /// Kode metode pembayaran asal, misalnya `QRIS`.
    #[schema(example = "QRIS")]
    payment_method_code: String,
    order: RefundFinanceOrderDto,
    /// Kewajiban rekanan refund ini; kosong bila tidak ada.
    partner_obligation: Option<RefundObligationBriefDto>,
}

fn ts(t: OffsetDateTime) -> Result<String, E> {
    t.format(&Rfc3339)
        .map_err(|_| E::Internal("timestamp_format"))
}

impl RefundActionItemDto {
    fn new(i: ActionItem) -> Result<Self, E> {
        Ok(Self {
            refund_id: i.refund_id.hyphenated().to_string(),
            requeue_allowed: i.requeue_allowed(),
            manual_transfer_allowed: i.manual_transfer_allowed(),
            refund_case: i.refund_case,
            status: i.status.as_str().to_owned(),
            amount_idr: i.amount_idr,
            created_at: ts(i.created_at)?,
            status_changed_at: ts(i.status_changed_at)?,
            reason_code: i.reason_code,
            sent_to_provider: i.sent_to_provider,
            gateway_provider: i.gateway_provider,
            gateway_order_ref: i.gateway_order_ref,
            gateway_transaction_ref: i.gateway_transaction_ref,
            payment_method_code: i.payment_method_code,
            order: RefundFinanceOrderDto::new(i.order),
            partner_obligation: i.obligation.map(|o| RefundObligationBriefDto {
                partner_obligation_id: o.id.hyphenated().to_string(),
                amount_idr: o.amount_idr,
                status: o.status.as_str().to_owned(),
            }),
        })
    }
}

/// Status refund sesudah aksi Keuangan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RefundFinanceResultDto {
    refund_id: String,
    /// `processing` (Diproses) sesudah proses ulang; `succeeded` (Berhasil) sesudah transfer manual.
    #[schema(example = "processing")]
    status: String,
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// `true` bila permintaan ini kiriman ulang atas aksi yang sudah berlaku (tanpa efek).
    replayed: bool,
}

impl RefundFinanceResultDto {
    fn new(o: RefundOutcome) -> Result<Self, E> {
        Ok(Self {
            refund_id: o.refund_id.hyphenated().to_string(),
            status: match o.status {
                RefundStatus::Processing => "processing",
                RefundStatus::Succeeded => "succeeded",
                RefundStatus::Failed => "failed",
                RefundStatus::NeedsReview => "needs_review",
            }
            .to_owned(),
            status_changed_at: ts(o.status_changed_at)?,
            replayed: o.replayed,
        })
    }
}

/// Pencatatan refund "Perlu dicek" yang sudah ditransfer manual oleh Keuangan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct RefundManualTransferRequest {
    /// Nomor referensi transfer dari bank atau dasbor pembayaran: kode tanpa spasi, 1-128 karakter, tanpa 10 angka
    /// atau lebih berturut-turut. Bukan nomor rekening.
    #[schema(example = "TRF-270305-0042", max_length = 128)]
    evidence_reference: String,
    /// Nominal yang ditransfer (Rupiah); harus sama dengan nominal refund.
    #[schema(minimum = 1, maximum = 999_999_999_999_i64)]
    transferred_amount_idr: i64,
}

/// Parameter halaman kewajiban rekanan.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PartnerObligationParams {
    /// `open` (Terbuka, bawaan) atau `settled` (Selesai), keduanya belum dibalik; `reversed` (Dibalik, calon kewajiban
    /// pengganti).
    #[param(max_length = 16, example = "open")]
    status: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Satu kewajiban pengembalian rekanan (AB-34).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationItemDto {
    partner_obligation_id: String,
    refund_id: String,
    /// Status refund kini: `processing`, `succeeded`, `failed`, atau `needs_review`.
    #[schema(example = "succeeded")]
    refund_status: String,
    partner_id: String,
    /// Kelompok penanggung (AB-34), misalnya `patient_cancellation`.
    #[schema(example = "patient_cancellation")]
    liability_group: String,
    /// Nominal yang wajib dikembalikan rekanan (Rupiah).
    amount_idr: i64,
    /// `open` (Terbuka) atau `settled` (Selesai).
    #[schema(example = "open")]
    status: String,
    #[schema(format = DateTime)]
    created_at: String,
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// Rujukan bukti pelunasan; hanya ada bila Selesai.
    evidence_reference: Option<String>,
    order: RefundFinanceOrderDto,
    /// Kewajiban yang digantikan bila kewajiban ini kewajiban pengganti.
    reissues_partner_obligation_id: Option<String>,
    /// Kewajiban sudah dibalik ("Dibalik"); hanya `true` pada saringan `reversed`.
    reversed: bool,
    /// Kewajiban pengganti yang sudah diterbitkan untuk kewajiban yang dibalik ini; kosong bila belum.
    replacement_partner_obligation_id: Option<String>,
}

impl PartnerObligationItemDto {
    fn new(i: ObligationItem) -> Result<Self, E> {
        Ok(Self {
            partner_obligation_id: i.id.hyphenated().to_string(),
            refund_id: i.refund_id.hyphenated().to_string(),
            refund_status: i.refund_status,
            partner_id: i.partner_id.hyphenated().to_string(),
            liability_group: i.liability_group,
            amount_idr: i.amount_idr,
            status: i.status.as_str().to_owned(),
            created_at: ts(i.created_at)?,
            status_changed_at: ts(i.status_changed_at)?,
            evidence_reference: i.evidence_reference,
            order: RefundFinanceOrderDto::new(i.order),
            reissues_partner_obligation_id: i
                .reissues_partner_obligation_id
                .map(|v| v.hyphenated().to_string()),
            reversed: i.reversed,
            replacement_partner_obligation_id: i
                .replacement_partner_obligation_id
                .map(|v| v.hyphenated().to_string()),
        })
    }
}

/// Penandaan kewajiban rekanan "Selesai".
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerObligationSettlementRequest {
    /// Rujukan bukti pelunasan oleh rekanan: kode tanpa spasi, 1-128 karakter, tanpa 10 angka atau lebih berturut-turut.
    /// Bukan nomor rekening.
    #[schema(example = "PLN-270310-0007", max_length = 128)]
    evidence_reference: String,
}

/// Status kewajiban sesudah penandaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationResultDto {
    partner_obligation_id: String,
    /// `settled` (Selesai).
    #[schema(example = "settled")]
    status: String,
    #[schema(format = DateTime)]
    status_changed_at: String,
    /// `true` bila permintaan ini kiriman ulang atas penandaan yang sudah berlaku (tanpa efek).
    replayed: bool,
}

impl PartnerObligationResultDto {
    fn new(o: ObligationOutcome) -> Result<Self, E> {
        Ok(Self {
            partner_obligation_id: o.partner_obligation_id.hyphenated().to_string(),
            status: o.status.as_str().to_owned(),
            status_changed_at: ts(o.status_changed_at)?,
            replayed: o.replayed,
        })
    }
}

envelope_schema!(
    /// Respons satu halaman refund yang butuh tindakan Keuangan.
    RefundActionPageEnvelope {
        page: RefundActionItemDto,
        RefundActionPageData
    }
);
envelope_schema!(
    /// Respons status refund sesudah aksi Keuangan.
    RefundFinanceResultEnvelope {
        data: RefundFinanceResultDto
    }
);
envelope_schema!(
    /// Respons satu halaman kewajiban rekanan.
    PartnerObligationPageEnvelope {
        page: PartnerObligationItemDto,
        PartnerObligationPageData
    }
);
envelope_schema!(
    /// Respons status kewajiban rekanan sesudah penandaan.
    PartnerObligationResultEnvelope {
        data: PartnerObligationResultDto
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
        tracing::error!(error = *what, "refund_finance_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, data: T) -> Response {
    no_store(ApiSuccess(Success::ok(data).with_correlation_id(cid)).into_response())
}

fn query_error() -> E {
    E::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn body_error(e: &JsonRejection) -> E {
    match e {
        e if crate::http_support::json_body_too_large(e) => E::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => E::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => E::Validation(vec![FieldError::new(
            "$body",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => E::BadRequest,
    }
}

fn path_id(raw: &str) -> Result<Uuid, E> {
    Uuid::parse_str(raw).map_err(|_| E::NotFound)
}

const READ_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

// ---------------------------------------------------------------- handler

/// Refund pasien yang butuh tindakan Keuangan: "Gagal" (AB-32, dapat diproses ulang) dan "Perlu dicek" (AB-35, PB-19
/// habis tanpa konfirmasi penyedia), paling lama dibuat dulu, berpaginasi cursor (TD-1942, US-808 AC2/AC4).
#[utoipa::path(
    get,
    path = "/backoffice/v1/refunds",
    tag = "payment-refund",
    operation_id = "refund_action_list",
    security(("bearer" = [])),
    params(RefundActionParams),
    responses(
        (status = 200, description = "Satu halaman antrean.", body = RefundActionPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (status, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_refund_actions(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<RefundActionParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let status = service::action_status(q.status.as_deref())?;
        let after = q.cursor.as_deref().map(service::parse_cursor).transpose()?;
        let limit = service::page_size(q.limit)?;
        let p = service::action_queue(state.pool(), &principal, status, after, limit).await?;
        let meta = Meta {
            next_cursor: p.next.map(service::cursor),
            has_more: p.next.is_some(),
        };
        let items = p
            .items
            .into_iter()
            .map(RefundActionItemDto::new)
            .collect::<Result<Vec<_>, _>>()?;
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

/// Memproses ulang refund "Gagal" (AB-32, US-808 AC2): status kembali "Diproses" dan pekerja refund mengirimnya lagi
/// dengan kunci idempotensi yang sama (ADR-015 butir 6); E-08. Kiriman ulang sesudah berhasil = jawaban sama tanpa
/// efek (`replayed`). Tanpa badan permintaan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/refunds/{refund_id}/requeue",
    tag = "payment-refund",
    operation_id = "refund_requeue",
    security(("bearer" = [])),
    params(("refund_id" = String, Path, description = "ID refund (UUID).")),
    responses(
        (status = 200, description = "Refund kembali Diproses (atau sudah diproses ulang sebelumnya).", body = RefundFinanceResultEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Refund tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: refund tidak berstatus Gagal (termasuk Perlu dicek, AB-35).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn requeue_refund(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let o = service::requeue(state.pool(), state.clock(), &principal, id).await?;
        RefundFinanceResultDto::new(o)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencatat refund "Perlu dicek" yang sudah ditransfer manual oleh Keuangan: status menjadi "Berhasil" dengan rujukan
/// bukti transfer, pasien diberi tahu, E-08 (TD-1942, KEPUTUSAN-2029). Hanya refund yang belum pernah dikirim ke
/// payment gateway (AB-35). Kiriman ulang dengan rujukan sama = tanpa efek (`replayed`).
#[utoipa::path(
    post,
    path = "/backoffice/v1/refunds/{refund_id}/manual-transfer",
    tag = "payment-refund",
    operation_id = "refund_manual_transfer_record",
    security(("bearer" = [])),
    params(("refund_id" = String, Path, description = "ID refund (UUID).")),
    request_body(content = RefundManualTransferRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Refund Berhasil (atau sudah dicatat sebelumnya dengan rujukan yang sama).", body = RefundFinanceResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Refund tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: refund tidak berstatus Perlu dicek. 3232: refund sudah pernah dikirim ke payment gateway.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: rujukan bukti tidak valid atau menyerupai nomor rekening, atau nominal transfer berbeda dari nominal refund.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn record_manual_transfer(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<RefundManualTransferRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let input = ManualTransfer {
            evidence_reference: service::evidence_reference(
                "evidence_reference",
                &req.evidence_reference,
            )?,
            transferred_amount_idr: req.transferred_amount_idr,
        };
        let o = service::record_manual_transfer(state.pool(), state.clock(), &principal, id, input)
            .await?;
        RefundFinanceResultDto::new(o)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Kewajiban pengembalian rekanan (AB-34) berstatus "Terbuka" (bawaan) atau "Selesai", paling lama dulu, berpaginasi
/// cursor (US-808 AC3, AC5).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-obligations",
    tag = "payment-refund",
    operation_id = "partner_obligation_list",
    security(("bearer" = [])),
    params(PartnerObligationParams),
    responses(
        (status = 200, description = "Satu halaman kewajiban rekanan.", body = PartnerObligationPageEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (status, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_partner_obligations(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<PartnerObligationParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let status = service::obligation_status(q.status.as_deref())?;
        let after = q.cursor.as_deref().map(service::parse_cursor).transpose()?;
        let limit = service::page_size(q.limit)?;
        let p = service::obligations(state.pool(), &principal, status, after, limit).await?;
        let meta = Meta {
            next_cursor: p.next.map(service::cursor),
            has_more: p.next.is_some(),
        };
        let items = p
            .items
            .into_iter()
            .map(PartnerObligationItemDto::new)
            .collect::<Result<Vec<_>, _>>()?;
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

/// Menandai kewajiban rekanan "Selesai" dengan rujukan bukti pelunasan (US-808 AC5, AB-35); E-08. Tanpa rujukan
/// ditolak. Kiriman ulang dengan rujukan sama = tanpa efek (`replayed`).
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-obligations/{partner_obligation_id}/settlement",
    tag = "payment-refund",
    operation_id = "partner_obligation_settle",
    security(("bearer" = [])),
    params(("partner_obligation_id" = String, Path, description = "ID kewajiban rekanan (UUID).")),
    request_body(content = PartnerObligationSettlementRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Kewajiban Selesai (atau sudah ditandai sebelumnya dengan rujukan yang sama).", body = PartnerObligationResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Kewajiban tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: kewajiban sudah Selesai dengan rujukan lain atau sudah dibalik.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: rujukan bukti kosong, tidak valid, atau menyerupai nomor rekening.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn settle_partner_obligation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerObligationSettlementRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let evidence = service::evidence_reference("evidence_reference", &req.evidence_reference)?;
        let o = service::settle_obligation(state.pool(), state.clock(), &principal, id, evidence)
            .await?;
        PartnerObligationResultDto::new(o)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
