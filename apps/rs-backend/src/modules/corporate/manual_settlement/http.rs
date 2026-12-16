//! Handler backoffice catatan penyelesaian kasus khusus dan penutupan manual pesanan (US-1925). Semua rute hanya
//! Keuangan (`policy::finance_manual_settlement`); sub-peran lain `403` (tercatat oleh middleware), realm lain `401`.
//! Respons `no-store`. Slot unggah bukti memakai `POST /backoffice/v1/bank-transfer-proof-upload-slots` (Keuangan).

use super::closure::{self, ClosureDeps, NewClosureInput};
use super::dto::{
    ManualClosureCreateRequest, ManualClosureDetailDto, ManualClosureDetailEnvelope,
    ManualClosureDto, ManualClosureListEnvelope, ManualClosureResultDto,
    ManualClosureResultEnvelope, ManualSettlementCaseDto, ManualSettlementCaseListEnvelope,
    ManualSettlementDecisionRequest, ManualSettlementNoteCreateRequest,
    ManualSettlementNoteDetailDto, ManualSettlementNoteDetailEnvelope, ManualSettlementNoteDto,
    ManualSettlementNoteListEnvelope, ManualSettlementNoteResultDto,
    ManualSettlementNoteResultEnvelope, ManualSettlementReversalRequest,
};
use super::note::{self, CaseKind, Counterparty, NewNoteInput, NoteDeps, ReversalInput};
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::documents_http::{DocumentUrlDto, DocumentUrlEnvelope};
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
use foundation::{CorrelationId, Sensitive, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::finance_manual_settlement(), routes!(cases))
        .routes(
            policy::finance_manual_settlement(),
            routes!(list_notes, record_note),
        )
        .routes(policy::finance_manual_settlement(), routes!(note_detail))
        .routes(policy::finance_manual_settlement(), routes!(note_decision))
        .routes(policy::finance_manual_settlement(), routes!(note_reversal))
        .routes(policy::finance_manual_settlement(), routes!(note_evidence))
        .routes(
            policy::finance_manual_settlement(),
            routes!(list_closures, request_closure),
        )
        .routes(policy::finance_manual_settlement(), routes!(closure_detail))
        .routes(
            policy::finance_manual_settlement(),
            routes!(closure_decision),
        )
}

fn note_deps(state: &AppState) -> NoteDeps<'_> {
    NoteDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        files: state.files(),
        keyring: state.manual_settlement_keyring(),
    }
}

fn closure_deps(state: &AppState) -> ClosureDeps<'_> {
    ClosureDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        keyring: state.manual_settlement_keyring(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "manual_settlement_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn created<T: serde::Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
}

fn list<T: serde::Serialize>(cid: CorrelationId, items: Vec<T>) -> Response {
    no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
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

fn path_id(raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| CorporateError::NotFound)
}

// ===== Antrean kasus dan catatan =====

/// Antrean kasus Keuangan: penerimaan dana payment gateway yang tidak melunasi invoice otomatis (nominal berbeda, dana
/// ganda, dana sesudah batal, invoice sudah dibayar transfer manual), terbaru dulu, paling banyak 100 (US-1925 AC1,
/// US-1922 AC4).
#[utoipa::path(
    get,
    path = "/backoffice/v1/manual-settlement-cases",
    tag = "manual-settlement",
    operation_id = "manual_settlement_case_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Antrean kasus.", body = ManualSettlementCaseListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cases(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        note::cases(state.pool(), &principal)
            .await?
            .into_iter()
            .map(ManualSettlementCaseDto::new)
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(items) => list(cid, items),
        Err(e) => fail(&state, cid, e),
    }
}

/// Daftar catatan penyelesaian terbaru dulu, paling banyak 100 (tanpa ringkasan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/manual-settlement-notes",
    tag = "manual-settlement",
    operation_id = "manual_settlement_note_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar catatan.", body = ManualSettlementNoteListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_notes(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let me = principal.account_id();
    let r = async {
        note::list(state.pool(), &principal)
            .await?
            .into_iter()
            .map(|n| ManualSettlementNoteDto::new(n, me))
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(items) => list(cid, items),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mencatat penyelesaian kasus khusus yang dikerjakan di luar aplikasi beserta bukti (US-1925 AC1): menunggu
/// persetujuan orang kedua. Status invoice dan pesanan tidak berubah; aplikasi tidak memindahkan uang.
#[utoipa::path(
    post,
    path = "/backoffice/v1/manual-settlement-notes",
    tag = "manual-settlement",
    operation_id = "manual_settlement_note_record",
    security(("bearer" = [])),
    request_body(content = ManualSettlementNoteCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Catatan tersimpan, menunggu persetujuan.", body = ManualSettlementNoteResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Slot unggah bukti tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan atau berkas melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json, atau isi berkas bukan JPG/PNG/PDF yang aman.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field), termasuk nomor invoice atau kasus antrean tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn record_note(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ManualSettlementNoteCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = NewNoteInput {
        case_kind: CaseKind::from(req.case_kind).as_str().to_owned(),
        invoice_number: req.invoice_number,
        b2b_payment_receipt_id: req.b2b_payment_receipt_id,
        amount_idr: req.amount_idr,
        counterparty_kind: Counterparty::from(req.counterparty_kind)
            .as_str()
            .to_owned(),
        summary: Sensitive::new(req.summary),
        upload_slot_id: req.upload_slot_id,
    };
    match note::record(&note_deps(&state), &principal, input).await {
        Ok(o) => created(cid, ManualSettlementNoteResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail catatan beserta ringkasan penyelesaian (hanya Keuangan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/manual-settlement-notes/{note_id}",
    tag = "manual-settlement",
    operation_id = "manual_settlement_note_detail",
    security(("bearer" = [])),
    params(("note_id" = String, Path, description = "ID catatan (UUID).")),
    responses(
        (status = 200, description = "Detail catatan.", body = ManualSettlementNoteDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Catatan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn note_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let d = note::detail(&note_deps(&state), &principal, id).await?;
        ManualSettlementNoteDetailDto::new(d, principal.account_id())
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan orang kedua atas catatan yang menunggu (US-1925 AC2). Pencatat tidak boleh memutuskan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/manual-settlement-notes/{note_id}/decision",
    tag = "manual-settlement",
    operation_id = "manual_settlement_note_decide",
    security(("bearer" = [])),
    params(("note_id" = String, Path, description = "ID catatan (UUID).")),
    request_body(content = ManualSettlementDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tercatat.", body = ManualSettlementNoteResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Catatan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: catatan sudah diputuskan. 3147: Anda pencatat catatan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn note_decision(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ManualSettlementDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        note::decide(&note_deps(&state), &principal, id, req.decision.into()).await
    }
    .await;
    match r {
        Ok(o) => ok(cid, ManualSettlementNoteResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Catatan pembalik atas catatan asal yang disetujui (US-1925 AC4, ADR-004): menyalin kasus asal dan merujuknya;
/// menunggu persetujuan orang kedua.
#[utoipa::path(
    post,
    path = "/backoffice/v1/manual-settlement-notes/{note_id}/reversal",
    tag = "manual-settlement",
    operation_id = "manual_settlement_note_reverse",
    security(("bearer" = [])),
    params(("note_id" = String, Path, description = "ID catatan asal (UUID).")),
    request_body(content = ManualSettlementReversalRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pembalik tersimpan, menunggu persetujuan.", body = ManualSettlementNoteResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Catatan atau slot unggah tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: catatan asal belum disetujui, sudah punya pembalik hidup, atau sendiri pembalik.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan atau berkas melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json, atau isi berkas bukan JPG/PNG/PDF yang aman.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (per field).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn note_reversal(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ManualSettlementReversalRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        note::reverse(
            &note_deps(&state),
            &principal,
            id,
            ReversalInput {
                summary: Sensitive::new(req.summary),
                upload_slot_id: req.upload_slot_id,
            },
        )
        .await
    }
    .await;
    match r {
        Ok(o) => created(cid, ManualSettlementNoteResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh bukti penyelesaian berumur pendek, hanya Keuangan (US-1925 AC3, ADR-018). Pembukaan dicatat (E-05)
/// sebelum URL terbit; URL adalah rahasia.
#[utoipa::path(
    post,
    path = "/backoffice/v1/manual-settlement-notes/{note_id}/evidence-download-url",
    tag = "manual-settlement",
    operation_id = "manual_settlement_evidence_download_url",
    security(("bearer" = [])),
    params(("note_id" = String, Path, description = "ID catatan (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = DocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Catatan atau berkas tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn note_evidence(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t = note::evidence_url(&note_deps(&state), &principal, id).await?;
        DocumentUrlDto::from_ticket(t).map_err(|_| CorporateError::Internal("download_dto"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

// ===== Penutupan manual =====

/// Daftar pengajuan penutupan manual terbaru dulu, paling banyak 100 (tanpa alasan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-order-manual-closures",
    tag = "manual-settlement",
    operation_id = "corporate_order_manual_closure_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar pengajuan.", body = ManualClosureListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_closures(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let me = principal.account_id();
    let r = async {
        closure::list(state.pool(), &principal)
            .await?
            .into_iter()
            .map(|c| ManualClosureDto::new(c, me))
            .collect::<Result<Vec<_>, _>>()
    }
    .await;
    match r {
        Ok(items) => list(cid, items),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengajukan penutupan manual pesanan "Lunas, menunggu jadwal" atau "Terjadwal" yang kasusnya sudah diselesaikan di
/// luar aplikasi (US-1925 AC5, AC7, AC8): menunggu persetujuan orang kedua; status pesanan belum berubah.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-order-manual-closures",
    tag = "manual-settlement",
    operation_id = "corporate_order_manual_closure_request",
    security(("bearer" = [])),
    request_body(content = ManualClosureCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pengajuan tersimpan, menunggu persetujuan.", body = ManualClosureResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3156: pesanan tidak berstatus Lunas, menunggu jadwal atau Terjadwal. 3157: pesanan sudah punya pengajuan yang menunggu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 1.000 karakter, nomor invoice atau catatan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn request_closure(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ManualClosureCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = NewClosureInput {
        invoice_number: req.invoice_number,
        reason: Sensitive::new(req.reason),
        manual_settlement_note_id: req.manual_settlement_note_id,
    };
    match closure::request(&closure_deps(&state), &principal, input).await {
        Ok(o) => created(cid, ManualClosureResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Detail pengajuan penutupan beserta alasannya (hanya Keuangan).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-order-manual-closures/{closure_id}",
    tag = "manual-settlement",
    operation_id = "corporate_order_manual_closure_detail",
    security(("bearer" = [])),
    params(("closure_id" = String, Path, description = "ID pengajuan (UUID).")),
    responses(
        (status = 200, description = "Detail pengajuan.", body = ManualClosureDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn closure_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let d = closure::detail(&closure_deps(&state), &principal, id).await?;
        ManualClosureDetailDto::new(d, principal.account_id())
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan orang kedua atas pengajuan penutupan (US-1925 AC6, AC7, AC8). Menyetujui menutup pesanan "Ditutup manual"
/// dalam satu transaksi beraudit, memberi tahu klinik pelaksana, dan menjadwalkan email ke HR tanpa nominal; invoice
/// tetap Lunas.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-order-manual-closures/{closure_id}/decision",
    tag = "manual-settlement",
    operation_id = "corporate_order_manual_closure_decide",
    security(("bearer" = [])),
    params(("closure_id" = String, Path, description = "ID pengajuan (UUID).")),
    request_body(content = ManualSettlementDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tercatat.", body = ManualClosureResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pengajuan sudah diputuskan. 3147: Anda pengaju. 3156: status pesanan berubah sejak diajukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn closure_decision(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<ManualSettlementDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        closure::decide(&closure_deps(&state), &principal, id, req.decision.into()).await
    }
    .await;
    match r {
        Ok(o) => ok(cid, ManualClosureResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}
