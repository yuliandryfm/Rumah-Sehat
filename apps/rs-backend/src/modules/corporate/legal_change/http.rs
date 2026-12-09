//! Handler perubahan data legal dan penetapan Super Admin (CR-054 P2 Bagian B). Rute HR berkebijakan
//! `policy::hr_legal_change` (Super Admin HR perusahaan Aktif); rute backoffice `policy::verifier` (sub-peran
//! Verifikator). Handler hanya mengurai DTO, memanggil satu fungsi use case, dan memetakan hasil ke envelope ADR-034.
//! Semua respons `no-store`. Rute HR terdaftar di harness isolasi `tests/corporate_isolation.rs` (H-18).

use super::assign;
use super::dto::{
    CompanyLookupParams, CorporateClientRefDto, CorporateClientRefListEnvelope,
    CorporateHrMembersDto, CorporateHrMembersEnvelope, CorporateLegalChangeDto,
    CorporateLegalChangeEnvelope, CorporateLegalChangeRequestBody, LegalChangeDecisionDto,
    LegalChangeDecisionEnvelope, LegalChangeDetailDto, LegalChangeDetailEnvelope,
    LegalChangeQueueEnvelope, LegalChangeQueueItemDto, LegalChangeQueueParams,
    LegalChangeRejectRequest, SuperAdminAssignmentDto, SuperAdminAssignmentEnvelope,
    SuperAdminAssignmentRequest,
};
use super::hr;
use super::staff;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::corporate::documents_http::{
    CorporateUploadSlotDto, CorporateUploadSlotEnvelope, DocumentSlotRequest,
};
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::dto::{DocumentUrlDto, DocumentUrlEnvelope};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::policy;
use crate::openapi::ErrorEnvelope;
use authz::{CorporateScope, PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

const DETAIL_ROUTE: &str =
    "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}";
const APPROVE_ROUTE: &str =
    "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/approve";
const REJECT_ROUTE: &str =
    "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/reject";

pub(super) fn corporate_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::hr_legal_change(), routes!(hr_slot))
        .routes(policy::hr_legal_change(), routes!(hr_submit))
}

pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::verifier(), routes!(queue))
        .routes(policy::verifier(), routes!(detail))
        .routes(policy::verifier(), routes!(document_url))
        .routes(policy::verifier(), routes!(approve))
        .routes(policy::verifier(), routes!(reject))
        .routes(policy::verifier(), routes!(company_lookup))
        .routes(policy::verifier(), routes!(hr_members))
        .routes(policy::verifier(), routes!(evidence_slot))
        .routes(policy::verifier(), routes!(assign_super_admin))
}

fn fail(state: &AppState, cid: CorrelationId, e: CorporateError) -> Response {
    if let CorporateError::Internal(what) = &e {
        tracing::error!(error = *what, "corporate_legal_change_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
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
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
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

/// ID di path yang bukan UUID = tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, CorporateError> {
    Uuid::parse_str(raw).map_err(|_| CorporateError::NotFound)
}

fn slot_dto(
    t: crate::modules::platform::api::UploadTicket,
) -> Result<CorporateUploadSlotDto, CorporateError> {
    CorporateUploadSlotDto::from_ticket(t).map_err(|_| CorporateError::Internal("upload_slot_dto"))
}

// ===== HR =====

/// Slot unggah dokumen pendukung pengajuan perubahan data perusahaan (Super Admin HR perusahaan Aktif). JPG/PNG paling
/// besar 5.242.880 byte atau PDF paling besar 10.485.760 byte; isi diperiksa saat pengajuan dikirim.
#[utoipa::path(
    post,
    path = "/v1/corporate/company-profile/legal-change-upload-slots",
    tag = "corporate-company-profile",
    operation_id = "corporate_legal_change_upload_slot_create",
    security(("bearer" = [])),
    request_body(content = DocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = CorporateUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif, atau pemanggil bukan Super Admin HR (`2003`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran melebihi batas, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg, image/png, atau application/pdf, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Kuota slot unggah per akun terlampaui (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<DocumentSlotRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let (content_type, size_bytes) = req.into_parts();
        let t = hr::create_slot(
            state.pool(),
            state.clock(),
            state.files(),
            &scope,
            content_type,
            size_bytes,
        )
        .await?;
        slot_dto(t)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengajukan perubahan nama badan usaha, NIB, dan/atau NPWP perusahaan Anda beserta dokumen pendukung baru (Super Admin
/// HR perusahaan Aktif). Data diperiksa Verifikator Ruang Sehat; selama menunggu perusahaan tetap Aktif dan data lama
/// berlaku. Satu pengajuan terbuka per perusahaan. Invoice yang sudah terbit tidak berubah.
#[utoipa::path(
    post,
    path = "/v1/corporate/company-profile/legal-change-requests",
    tag = "corporate-company-profile",
    operation_id = "corporate_legal_change_request_create",
    security(("bearer" = [])),
    request_body(content = CorporateLegalChangeRequestBody, content_type = "application/json"),
    responses(
        (status = 201, description = "Pengajuan tercatat dan menunggu pemeriksaan.", body = CorporateLegalChangeEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, akun atau perusahaan nonaktif (`2004`), aktivasi akun belum selesai (`2007`), atau keanggotaan dicabut.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Perusahaan belum Aktif, atau pemanggil bukan Super Admin HR (`2003`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Slot unggah tidak ada, kedaluwarsa, sudah dipakai, atau milik akun lain (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3135: masih ada pengajuan perubahan data perusahaan yang menunggu pemeriksaan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi batas, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas menurut isinya bukan JPG, PNG, atau PDF aman, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, tanpa dokumen, atau sama dengan data tersimpan (`no_change`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_submit(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    scope: CorporateScope,
    body: Result<Json<CorporateLegalChangeRequestBody>, JsonRejection>,
) -> Response {
    let r = async {
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let v = hr::submit(
            state.pool(),
            state.clock(),
            state.files(),
            &scope,
            req.into_raw(),
        )
        .await?;
        CorporateLegalChangeDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

// ===== Backoffice: antrean dan keputusan =====

/// Antrean pengajuan perubahan nama badan usaha, NIB, dan NPWP yang menunggu pemeriksaan, terlama lebih dulu.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-legal-change-requests",
    tag = "corporate-verification",
    operation_id = "corporate_legal_change_queue",
    security(("bearer" = [])),
    params(LegalChangeQueueParams),
    responses(
        (status = 200, description = "Antrean.", body = LegalChangeQueueEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn queue(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    params: Result<Query<LegalChangeQueueParams>, QueryRejection>,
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
        let (items, meta) = staff::queue(state.pool(), cursor, p.limit).await?;
        let items = items
            .into_iter()
            .map(LegalChangeQueueItemDto::from_view)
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

/// Detail pengajuan: data lama dan data baru (NIB dan NPWP lengkap), dokumen, dan pengaju. Pembukaan dicatat E-05.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}",
    tag = "corporate-verification",
    operation_id = "corporate_legal_change_get",
    security(("bearer" = [])),
    params(("legal_change_request_id" = String, Path, description = "ID pengajuan (UUID).")),
    responses(
        (status = 200, description = "Detail pengajuan.", body = LegalChangeDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let v = staff::detail(state.pool(), state.clock(), &principal, DETAIL_ROUTE, id).await?;
        LegalChangeDetailDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh dokumen pendukung pengajuan berumur pendek (ADR-018 butir 3). E-05 tercatat sebelum URL terbit.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/documents/{document_kind}/download-url",
    tag = "corporate-verification",
    operation_id = "corporate_legal_change_document_url",
    security(("bearer" = [])),
    params(
        ("legal_change_request_id" = String, Path, description = "ID pengajuan (UUID)."),
        ("document_kind" = String, Path, description = "Jenis dokumen: nib, npwp, atau authority_proof.")
    ),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = DocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan, jenis dokumen, atau berkas tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa URL).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn document_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw, kind)): Path<(String, String)>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t = staff::document_url(
            state.pool(),
            state.clock(),
            state.files(),
            &principal,
            id,
            &kind,
        )
        .await?;
        DocumentUrlDto::from_ticket(t).map_err(|_| CorporateError::Internal("document_url_dto"))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyetujui pengajuan: nama badan usaha, NIB, dan/atau NPWP perusahaan diganti dan email dikirim ke semua HR aktif.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/approve",
    tag = "corporate-verification",
    operation_id = "corporate_legal_change_approve",
    security(("bearer" = [])),
    params(("legal_change_request_id" = String, Path, description = "ID pengajuan (UUID).")),
    responses(
        (status = 200, description = "Disetujui.", body = LegalChangeDecisionEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pengajuan sudah diputuskan atau perusahaan tidak lagi Aktif. 3116: NIB baru sudah dipakai perusahaan Aktif lain. 3117: email akun Anda sama dengan email akun HR pengaju (pemisahan tugas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn approve(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let v = staff::approve(state.pool(), state.clock(), &principal, APPROVE_ROUTE, id).await?;
        LegalChangeDecisionDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menolak pengajuan dengan kode alasan dari daftar alasan penolakan perusahaan; data perusahaan tidak berubah dan email
/// dikirim ke semua HR aktif.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/reject",
    tag = "corporate-verification",
    operation_id = "corporate_legal_change_reject",
    security(("bearer" = [])),
    params(("legal_change_request_id" = String, Path, description = "ID pengajuan (UUID).")),
    request_body(content = LegalChangeRejectRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Ditolak.", body = LegalChangeDecisionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: pengajuan sudah diputuskan. 3117: email akun Anda sama dengan email akun HR pengaju (pemisahan tugas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Kode alasan tidak ada di daftar atau tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reject(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<LegalChangeRejectRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let v = staff::reject(
            state.pool(),
            state.clock(),
            &principal,
            REJECT_ROUTE,
            id,
            &req.reason_code,
        )
        .await?;
        LegalChangeDecisionDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

// ===== Backoffice: penetapan Super Admin =====

/// Mencari perusahaan berdasarkan NIB persis (13 angka) untuk penetapan Super Admin HR.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-clients",
    tag = "corporate-verification",
    operation_id = "corporate_client_lookup",
    security(("bearer" = [])),
    params(CompanyLookupParams),
    responses(
        (status = 200, description = "Perusahaan hidup ber-NIB itu (paling banyak 10).", body = CorporateClientRefListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "NIB tidak tepat 13 angka.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn company_lookup(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    params: Result<Query<CompanyLookupParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(p) = params.map_err(|_| query_error())?;
        assign::lookup(state.pool(), &p.nib).await
    }
    .await;
    match r {
        Ok(v) => no_store(
            ApiSuccess(
                Success::list(
                    v.into_iter()
                        .map(CorporateClientRefDto::from_view)
                        .collect(),
                )
                .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Daftar HR perusahaan (nama atau email tersamar, peran, status akun) untuk penetapan Super Admin. Dicatat E-05.
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members",
    tag = "corporate-verification",
    operation_id = "corporate_client_hr_members",
    security(("bearer" = [])),
    params(("corporate_client_id" = String, Path, description = "ID perusahaan (UUID).")),
    responses(
        (status = 200, description = "Perusahaan dan HR-nya.", body = CorporateHrMembersEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (tanpa data).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn hr_members(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        assign::members(state.pool(), state.clock(), &principal, id).await
    }
    .await;
    match r {
        Ok(v) => ok(cid, CorporateHrMembersDto::from_view(v)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah berkas bukti kewenangan untuk penetapan Super Admin HR (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB).
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-super-admin-evidence-upload-slots",
    tag = "corporate-verification",
    operation_id = "corporate_super_admin_evidence_upload_slot",
    security(("bearer" = [])),
    request_body(content = DocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah.", body = CorporateUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn evidence_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<DocumentSlotRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let (content_type, size_bytes) = req.into_parts();
        let t = assign::create_slot(
            state.pool(),
            state.clock(),
            state.files(),
            &principal,
            content_type,
            size_bytes,
        )
        .await?;
        slot_dto(t)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menetapkan HR perusahaan sebagai Super Admin HR setelah Verifikator memeriksa bukti kewenangan (pemulihan akses, Q3).
/// Super Admin lama tidak diturunkan. Email dikirim ke semua HR aktif.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-clients/{corporate_client_id}/super-admin-assignments",
    tag = "corporate-verification",
    operation_id = "corporate_super_admin_assign",
    security(("bearer" = [])),
    params(("corporate_client_id" = String, Path, description = "ID perusahaan (UUID).")),
    request_body(content = SuperAdminAssignmentRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Super Admin HR ditetapkan.", body = SuperAdminAssignmentEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Akun tanpa sub-peran Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Perusahaan tidak ada, atau HR bukan anggota hidup perusahaan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: perusahaan tidak Aktif. 3117: email akun Anda sama dengan email akun HR yang ditetapkan (pemisahan tugas).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas melebihi batas, atau badan permintaan melebihi 2.097.152 byte (KEPUTUSAN-789).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas menurut isinya bukan JPG, PNG, atau PDF aman, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid, berkas bukti tidak ditemukan, HR sudah Super Admin, atau akun HR tidak aktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 500, description = "Galat internal, termasuk pencatatan audit gagal (aksi dibatalkan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn assign_super_admin(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<SuperAdminAssignmentRequest>, JsonRejection>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let Json(req) = body.map_err(|e| body_error(&e))?;
        let input = assign::validate(
            &req.corporate_member_id,
            req.reason_code.as_str(),
            &req.upload_slot_id,
        )?;
        let v = assign::assign(
            state.pool(),
            state.clock(),
            state.files(),
            &principal,
            id,
            input,
        )
        .await?;
        SuperAdminAssignmentDto::from_view(v)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}
