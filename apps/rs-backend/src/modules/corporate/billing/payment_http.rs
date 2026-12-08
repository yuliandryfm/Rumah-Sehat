//! Handler backoffice mutasi bank dan pelunasan invoice B2B (US-1910). Kebijakan rute: mencatat, mengalokasikan,
//! meminta pembalik, membaca, dan membuka bukti = Keuangan (`policy::finance_payments`); memutuskan dan antrean
//! persetujuan = Keuangan atau Super Admin (`policy::finance_payment_approvals`, AC6, KEPUTUSAN-1543). Sub-peran lain
//! `403` (tercatat oleh middleware), realm lain `401`. Respons `no-store`.

use super::domain::wib_date;
use super::payment::{self, NewEntryInput, PaymentDeps};
use super::payment_dto::{
    AllocatableInvoiceDto, AllocatableInvoiceListEnvelope, AllocatableInvoiceParams,
    BankStatementEntryCreateRequest, BankStatementEntryDetailDto, BankStatementEntryDetailEnvelope,
    BankStatementEntryDto, BankStatementEntryListEnvelope, BankStatementListParams,
    BankStatementSettingsDto, BankStatementSettingsEnvelope, BankStatementSummaryDto,
    BankStatementSummaryEnvelope, FinanceApprovalDto, FinanceApprovalListEnvelope,
    FinanceInvoiceDetailDto, FinanceInvoiceDetailEnvelope, PaymentAllocationCreateRequest,
    PaymentAllocationCreatedDto, PaymentAllocationCreatedEnvelope, PaymentAllocationDecisionDto,
    PaymentAllocationDecisionEnvelope, PaymentDecisionRequest, PaymentRecordResultDto,
    PaymentRecordResultEnvelope, PaymentReversalRequest, parse_date,
};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::documents_http::{
    CorporateUploadSlotDto, CorporateUploadSlotEnvelope, DocumentSlotRequest, DocumentUrlDto,
    DocumentUrlEnvelope,
};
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
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::finance_payments(), routes!(settings))
        .routes(policy::finance_payments(), routes!(summary))
        .routes(policy::finance_payments(), routes!(proof_slot))
        .routes(
            policy::finance_payments(),
            routes!(list_entries, record_entry),
        )
        .routes(policy::finance_payments(), routes!(entry_detail))
        .routes(policy::finance_payments(), routes!(proof_download))
        .routes(policy::finance_payments(), routes!(entry_reversal))
        .routes(policy::finance_payments(), routes!(allocate))
        .routes(policy::finance_payments(), routes!(allocation_reversal))
        .routes(policy::finance_payments(), routes!(allocatable_invoices))
        .routes(policy::finance_payments(), routes!(finance_invoice))
        .routes(policy::finance_payment_approvals(), routes!(entry_decision))
        .routes(
            policy::finance_payment_approvals(),
            routes!(allocation_decision),
        )
        .routes(policy::finance_payment_approvals(), routes!(approvals))
}

fn deps(state: &AppState) -> PaymentDeps<'_> {
    PaymentDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        files: state.files(),
        billing: state.corporate_billing(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "bank_payment_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn created<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
}

fn body_error(e: &JsonRejection) -> CorporateError {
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

fn query_error() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn path_id(raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| CorporateError::NotFound)
}

/// Rekening tujuan aktif untuk formulir catat mutasi (4 digit terakhir; KEPUTUSAN-1544).
#[utoipa::path(
    get,
    path = "/backoffice/v1/bank-statement-settings",
    tag = "bank-payments",
    operation_id = "bank_statement_settings",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Rekening tujuan aktif.", body = BankStatementSettingsEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn settings(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
) -> Response {
    ok(
        cid,
        BankStatementSettingsDto::new(payment::destination(state.corporate_billing())),
    )
}

/// Ringkasan kartu atas daftar mutasi: menunggu keputusan, sisa belum dialokasikan, perlu tindak lanjut.
#[utoipa::path(
    get,
    path = "/backoffice/v1/bank-statement-summary",
    tag = "bank-payments",
    operation_id = "bank_statement_summary",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Ringkasan mutasi.", body = BankStatementSummaryEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn summary(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
) -> Response {
    match payment::list_entries(state.pool(), None, None, None, Some(1)).await {
        Ok((_, _, stats)) => ok(cid, BankStatementSummaryDto::from(stats)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah bukti transfer (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; isi diperiksa saat mutasi dicatat).
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-transfer-proof-upload-slots",
    tag = "bank-payments",
    operation_id = "bank_transfer_proof_upload_slot",
    security(("bearer" = [])),
    request_body(content = DocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah.", body = CorporateUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn proof_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<DocumentSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let (content_type, size_bytes) = req.into_parts();
    let r = async {
        let t =
            payment::create_proof_slot(&deps(&state), &principal, content_type, size_bytes).await?;
        CorporateUploadSlotDto::from_ticket(t)
            .map_err(|_| CorporateError::Internal("upload_slot_dto"))
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Daftar mutasi bank terbaru dulu, dengan penanda alokasi (US-1910 AC3).
#[utoipa::path(
    get,
    path = "/backoffice/v1/bank-statement-entries",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_list",
    security(("bearer" = [])),
    params(BankStatementListParams),
    responses(
        (status = 200, description = "Daftar mutasi.", body = BankStatementEntryListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_entries(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<BankStatementListParams>, QueryRejection>,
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
        if p.q.as_deref().is_some_and(|q| q.chars().count() > 100) {
            return Err(CorporateError::Validation(vec![FieldError::new(
                "q",
                "too_long",
                "Kata kunci maksimal 100 karakter",
            )]));
        }
        let (rows, meta, _) = payment::list_entries(
            state.pool(),
            p.status.map(Into::into),
            p.q.as_deref(),
            cursor,
            p.limit,
        )
        .await?;
        let me = principal.account_id();
        let items = rows
            .into_iter()
            .map(|r| BankStatementEntryDto::new(r, me))
            .collect::<Result<Vec<_>, _>>()?;
        Ok((items, meta))
    }
    .await;
    match r {
        Ok((items, meta)) => no_store(
            ApiSuccess(Success::page(items, meta).with_correlation_id(cid)).into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencatat satu mutasi masuk dari rekening koran beserta bukti transfer (US-1910 AC1): menunggu persetujuan orang
/// kedua. Rekening tujuan = rekening penagihan aktif.
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-statement-entries",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_record",
    security(("bearer" = [])),
    request_body(content = BankStatementEntryCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Mutasi tercatat, menunggu persetujuan.", body = PaymentRecordResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Slot unggah bukti tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3124: penagihan korporat belum aktif. 3140: mutasi dengan rekening tujuan, tanggal valuta, dan referensi yang sama sudah tercatat.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan atau berkas melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json, atau isi berkas bukan JPG/PNG/PDF yang aman.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn record_entry(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<BankStatementEntryCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = NewEntryInput {
        value_date: parse_date(req.value_date.trim()),
        bank_reference: req.bank_reference,
        amount_idr: req.amount_idr,
        payer_name: req.payer_name,
        payer_account_last4: req.payer_account_last4,
        transfer_note: req.transfer_note,
        upload_slot_id: Uuid::parse_str(req.upload_slot_id.trim()).ok(),
    };
    match payment::record_entry(&deps(&state), &principal, input).await {
        Ok(o) => created(cid, PaymentRecordResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail mutasi: data, riwayat status, dan alokasinya.
#[utoipa::path(
    get,
    path = "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_detail",
    security(("bearer" = [])),
    params(("bank_statement_entry_id" = String, Path, description = "ID mutasi (UUID).")),
    responses(
        (status = 200, description = "Detail mutasi.", body = BankStatementEntryDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mutasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn entry_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let d = payment::entry_detail(state.pool(), id).await?;
        BankStatementEntryDetailDto::new(d, principal.account_id())
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh bukti transfer berumur pendek, hanya Keuangan (US-1910 AC8). Pembukaan dicatat (E-05) sebelum URL
/// terbit; URL adalah rahasia.
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/proof-download-url",
    tag = "bank-payments",
    operation_id = "bank_transfer_proof_download_url",
    security(("bearer" = [])),
    params(("bank_statement_entry_id" = String, Path, description = "ID mutasi (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = DocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mutasi atau berkas tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn proof_download(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t = payment::proof_download_url(&deps(&state), &principal, id).await?;
        DocumentUrlDto::from_ticket(t).map_err(|_| CorporateError::Internal("download_dto"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan orang kedua atas mutasi yang menunggu (pencatatan atau pembalik; US-1910 AC6, AC7). Penyetuju tidak
/// boleh pengaju langkah itu.
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/decision",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_decide",
    security(("bearer" = [])),
    params(("bank_statement_entry_id" = String, Path, description = "ID mutasi (UUID).")),
    request_body(content = PaymentDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tercatat.", body = PaymentRecordResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mutasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: mutasi tidak menunggu keputusan atau diubah bersamaan. 3145: pembalik disetujui padahal masih ada alokasi hidup. 3147: Anda pengaju langkah ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan penolakan wajib, atau persetujuan tanpa `statement_checked = true`.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn entry_decision(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PaymentDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        payment::decide_entry(
            &deps(&state),
            &principal,
            id,
            req.decision.into(),
            req.statement_checked,
            req.reason_code.map(Into::into),
            req.reviewed(),
        )
        .await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PaymentRecordResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Meminta pembalik mutasi Berlaku tanpa alokasi hidup (US-1910 AC5); menunggu persetujuan orang kedua.
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/reversal",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_request_reversal",
    security(("bearer" = [])),
    params(("bank_statement_entry_id" = String, Path, description = "ID mutasi (UUID).")),
    request_body(content = PaymentReversalRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pembalik menunggu persetujuan.", body = PaymentRecordResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mutasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: mutasi tidak Berlaku. 3145: masih ada alokasi yang belum dibalik.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn entry_reversal(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PaymentReversalRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        payment::request_entry_reversal(&deps(&state), &principal, id, req.reason_code.into()).await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PaymentRecordResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengalokasikan mutasi Berlaku ke satu atau beberapa invoice Terbit (US-1910 AC1a, AC3). Per invoice tidak melebihi
/// sisa tagihannya (Q2 = b; kelebihan tetap di mutasi), total tidak melebihi sisa mutasi. Pengirim yang tampak dari
/// perusahaan lain wajib dikonfirmasi (Q5 = A). Menunggu persetujuan orang kedua.
#[utoipa::path(
    post,
    path = "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/allocations",
    tag = "bank-payments",
    operation_id = "bank_statement_entry_allocate",
    security(("bearer" = [])),
    params(("bank_statement_entry_id" = String, Path, description = "ID mutasi (UUID).")),
    request_body(content = PaymentAllocationCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Alokasi tercatat (atau kiriman ulang yang sama), menunggu persetujuan.", body = PaymentAllocationCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Mutasi atau invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: mutasi belum Berlaku. 3006: `client_request_id` sudah dipakai dengan isi berbeda. 3141: total melebihi sisa mutasi. 3142: nominal melebihi sisa tagihan invoice. 3143: invoice Lunas atau Dibatalkan. 3146: alokasi lintas perusahaan belum dikonfirmasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn allocate(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PaymentAllocationCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let request_id = Uuid::parse_str(req.client_request_id.trim()).map_err(|_| {
            CorporateError::Validation(vec![FieldError::new(
                "client_request_id",
                "invalid_format",
                "Kunci permintaan tidak valid",
            )])
        })?;
        let lines = req.lines().map_err(CorporateError::Validation)?;
        payment::allocate(
            &deps(&state),
            &principal,
            id,
            request_id,
            lines,
            req.cross_company_acknowledged,
        )
        .await
    }
    .await;
    match r {
        Ok(o) => created(cid, PaymentAllocationCreatedDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan orang kedua atas alokasi atau pembalik alokasi yang menunggu (US-1910 AC2, AC6, AC7). Alokasi yang
/// melunasi invoice membuat invoice Lunas dan pesanan "Lunas, menunggu jadwal"; pembalik atas invoice Lunas hanya
/// selama pesanan belum terjadwal (Q3 = A) dan mengembalikan invoice ke Terbit serta pesanan ke Menunggu pembayaran.
#[utoipa::path(
    post,
    path = "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/decision",
    tag = "bank-payments",
    operation_id = "payment_allocation_decide",
    security(("bearer" = [])),
    params(("b2b_payment_allocation_id" = String, Path, description = "ID alokasi (UUID).")),
    request_body(content = PaymentDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tercatat.", body = PaymentAllocationDecisionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Alokasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: alokasi tidak menunggu keputusan atau diubah bersamaan. 3144: pesanan sudah terjadwal atau dilayani. 3147: Anda pengaju langkah ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan penolakan wajib.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn allocation_decision(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PaymentDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        payment::decide_allocation(
            &deps(&state),
            &principal,
            id,
            req.decision.into(),
            req.reason_code.map(Into::into),
            req.reviewed(),
        )
        .await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PaymentAllocationDecisionDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Meminta pembalik alokasi Berlaku (US-1910 AC5). Invoice Lunas hanya selama pesanan "Lunas, menunggu jadwal" (Q3 =
/// A).
#[utoipa::path(
    post,
    path = "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/reversal",
    tag = "bank-payments",
    operation_id = "payment_allocation_request_reversal",
    security(("bearer" = [])),
    params(("b2b_payment_allocation_id" = String, Path, description = "ID alokasi (UUID).")),
    request_body(content = PaymentReversalRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Pembalik menunggu persetujuan.", body = PaymentRecordResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Alokasi tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: alokasi tidak Berlaku. 3144: pesanan sudah terjadwal atau dilayani.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Alasan tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn allocation_reversal(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PaymentReversalRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        payment::request_allocation_reversal(&deps(&state), &principal, id, req.reason_code.into())
            .await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PaymentRecordResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Antrean persetujuan orang kedua (mutasi, alokasi, pembalik), terlama dulu (US-1910 AC6).
#[utoipa::path(
    get,
    path = "/backoffice/v1/finance-approvals",
    tag = "bank-payments",
    operation_id = "finance_approval_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Antrean persetujuan.", body = FinanceApprovalListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn approvals(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let me = principal.account_id();
        payment::pending(state.pool())
            .await?
            .into_iter()
            .map(|r| FinanceApprovalDto::new(r, me))
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(items) => {
            no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Invoice Terbit yang dapat menerima alokasi, dicari dari nomor invoice atau nama perusahaan (paling banyak 20).
#[utoipa::path(
    get,
    path = "/backoffice/v1/allocatable-invoices",
    tag = "bank-payments",
    operation_id = "allocatable_invoice_list",
    security(("bearer" = [])),
    params(AllocatableInvoiceParams),
    responses(
        (status = 200, description = "Invoice terbuka.", body = AllocatableInvoiceListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn allocatable_invoices(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    params: Result<Query<AllocatableInvoiceParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        if p.q.as_deref().is_some_and(|q| q.chars().count() > 100) {
            return Err(CorporateError::Validation(vec![FieldError::new(
                "q",
                "too_long",
                "Kata kunci maksimal 100 karakter",
            )]));
        }
        payment::open_invoices(state.pool(), p.q.as_deref())
            .await?
            .into_iter()
            .map(AllocatableInvoiceDto::new)
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(items) => {
            no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail invoice untuk Keuangan: status, pembayaran Berlaku dan menunggu, penanda dibayar sebagian (AC3), dan
/// alokasinya. Tanpa NPWP dan alamat.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-invoices/{b2b_invoice_id}",
    tag = "corporate-invoices",
    operation_id = "corporate_invoice_finance_detail",
    security(("bearer" = [])),
    params(("b2b_invoice_id" = String, Path, description = "ID invoice (UUID).")),
    responses(
        (status = 200, description = "Detail invoice.", body = FinanceInvoiceDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Invoice tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn finance_invoice(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let d = payment::finance_invoice(state.pool(), id).await?;
        FinanceInvoiceDetailDto::new(d, principal.account_id(), wib_date(state.clock().now()))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
