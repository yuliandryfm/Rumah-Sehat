//! Handler klaim refund pasien (`/patient/v1/refund-claims`, `/patient/v1/refund-claim-eligibility/{order_id}`,
//! US-807 bagian 1; foto bukti `/patient/v1/refund-claim-evidence-upload-slots` dan
//! `/patient/v1/refund-claims/{claim_id}/evidence`, TD-2892). Setiap rute berkebijakan pasien (`policy.rs`); token, status akun, dan sesi ditegakkan middleware
//! `authz` sebelum handler. Handler hanya mengurai DTO, memanggil satu fungsi use case, dan memetakan hasil ke envelope
//! ADR-034. Respons berisi alasan klaim dan status pesanan tidak boleh disimpan cache.

use super::claim::{self as svc, Ctx, SubmitInput};
use super::claim_dto::{
    AddClaimEvidenceRequest, ClaimCreatedDto, ClaimCreatedEnvelope, ClaimDetailDto,
    ClaimDetailEnvelope, ClaimEligibilityDto, ClaimEligibilityEnvelope, ClaimEvidenceDto,
    ClaimEvidenceListEnvelope, ClaimEvidenceSlotDto, ClaimEvidenceSlotEnvelope,
    ClaimEvidenceSlotRequest, ClaimEvidenceUrlDto, ClaimEvidenceUrlEnvelope, ClaimListEnvelope,
    ClaimPageParams, ClaimSummaryDto, SubmitClaimRequest,
};
use super::claim_evidence as evidence;
use super::error::ClaimError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::patient(), routes!(claim_eligibility))
        .routes(policy::patient(), routes!(claim_list, claim_submit))
        .routes(policy::patient(), routes!(claim_detail))
        .routes(policy::patient(), routes!(claim_evidence_slot))
        .routes(policy::patient(), routes!(claim_evidence_add))
        .routes(policy::patient(), routes!(claim_evidence_url))
}

const EVIDENCE_SLOT_ROUTE: &str = "/patient/v1/refund-claim-evidence-upload-slots";
const EVIDENCE_ADD_ROUTE: &str = "/patient/v1/refund-claims/{claim_id}/evidence";
const EVIDENCE_URL_ROUTE: &str =
    "/patient/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url";

fn fail(state: &AppState, cid: CorrelationId, e: ClaimError) -> Response {
    // Hanya nama bagian: tanpa alasan klaim, ID pasien, atau nomor pesanan di log.
    if let ClaimError::Internal(what) = &e {
        tracing::error!(error = *what, "refund_claim_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn dto_error<E>(_: E) -> ClaimError {
    ClaimError::Internal("refund_claim_dto")
}

/// Dependensi use case; tanpa `AppState::with_refund_claims` endpoint klaim `503` (bukan menyimpan tanpa enkripsi).
fn ctx(state: &AppState) -> Result<Ctx<'_>, ClaimError> {
    Ok(Ctx {
        pool: state.pool(),
        clock: state.clock(),
        keyring: state
            .refund_claim_keyring()
            .ok_or(ClaimError::Unavailable)?,
        files: state.files(),
    })
}

/// ID di path yang bukan UUID = tidak ada (404, sama dengan milik orang lain, KU-03).
fn path_id(raw: &str) -> Result<Uuid, ClaimError> {
    Uuid::parse_str(raw).map_err(|_| ClaimError::NotFound)
}

fn body_error(e: &JsonRejection) -> ClaimError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ClaimError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ClaimError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan (dapat memuat potongan alasan klaim).
        JsonRejection::JsonDataError(_) => ClaimError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => ClaimError::BadRequest,
    }
}

fn query_error() -> ClaimError {
    ClaimError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

fn cursor(raw: Option<&str>) -> Result<Option<Uuid>, ClaimError> {
    raw.map(Uuid::parse_str).transpose().map_err(|_| {
        ClaimError::Validation(vec![FieldError::new(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        )])
    })
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Penanda klaim satu pesanan milik pemanggil (US-807 AC1): `available: false` = tombol klaim tidak ditampilkan
/// (di luar batas pengajuan, belum dibayar, sudah punya refund atau klaim, atau jenis pesanan belum didukung).
#[utoipa::path(
    get,
    path = "/patient/v1/refund-claim-eligibility/{order_id}",
    tag = "refund-claim",
    operation_id = "refund_claim_eligibility",
    security(("bearer" = [])),
    params(("order_id" = String, Path, description = "ID pesanan (UUID).")),
    responses(
        (status = 200, description = "Penanda klaim pesanan.", body = ClaimEligibilityEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien, atau pesanan tidak ada atau milik akun lain (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia, atau PB-15 belum punya nilai berlaku.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_eligibility(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::eligibility(&c, &principal, id).await);
    let dto = tri!(
        &state,
        cid,
        ClaimEligibilityDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Mengajukan klaim refund (US-807 AC1, AC2). Klaim berstatus "Diajukan" dan batas keputusan PB-05 dikembalikan.
/// Saat ini kasus RF-07 untuk pendaftaran klinik/lab yang sudah dibayar, dari jadwal mulai sampai PB-15 setelah jadwal
/// berakhir. Satu klaim per pesanan.
#[utoipa::path(
    post,
    path = "/patient/v1/refund-claims",
    tag = "refund-claim",
    operation_id = "refund_claim_create",
    security(("bearer" = [])),
    request_body(content = SubmitClaimRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Klaim diajukan; status Diajukan.", body = ClaimCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien, pesanan tidak ada atau milik akun lain (KU-03), atau slot foto bukti tidak dikenal, milik akun lain, kedaluwarsa, atau sudah dipakai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3237: pesanan tidak memenuhi syarat klaim atau di luar batas pengajuan. 3238: pesanan sudah punya klaim.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar, atau foto bukti melebihi 5 MiB.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON, atau isi foto bukti bukan JPG/PNG.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "ID pesanan bukan UUID, kasus klaim tidak dikenal, alasan tidak valid (1-2000 karakter), atau ID slot foto bukti tidak valid (lebih dari 5, berulang, bukan UUID; wajib untuk `rf_10`).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia, PB-15 atau PB-05 belum punya nilai berlaku, atau kalender hari kerja belum mencakup batas keputusan PB-05.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_submit(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<SubmitClaimRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let order_id = tri!(
        &state,
        cid,
        Uuid::parse_str(&req.patient_order_id).map_err(|_| {
            ClaimError::Validation(vec![FieldError::new(
                "patient_order_id",
                "invalid_format",
                "ID pesanan tidak valid",
            )])
        })
    );
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        svc::submit(
            &c,
            &principal,
            SubmitInput {
                order_id,
                claim_case: req.claim_case,
                description: &req.description,
                evidence_slots: &req.evidence_upload_slot_ids,
            },
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        ClaimCreatedDto::from_view(v).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::created(dto).with_correlation_id(cid)).into_response())
}

/// Klaim milik pemanggil, terbaru lebih dulu (US-807: status dan batas keputusan).
#[utoipa::path(
    get,
    path = "/patient/v1/refund-claims",
    tag = "refund-claim",
    operation_id = "refund_claim_list",
    security(("bearer" = [])),
    params(ClaimPageParams),
    responses(
        (status = 200, description = "Daftar klaim milik pemanggil.", body = ClaimListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ClaimPageParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let after = tri!(&state, cid, cursor(p.cursor.as_deref()));
    let c = tri!(&state, cid, ctx(&state));
    let (items, meta) = tri!(
        &state,
        cid,
        svc::list_own(&c, &principal, after, p.limit).await
    );
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(ClaimSummaryDto::from_view)
            .collect::<Result<Vec<_>, _>>()
            .map_err(dto_error)
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Detail klaim milik pemanggil beserta alasannya. Klaim milik pasien lain dijawab 404.
#[utoipa::path(
    get,
    path = "/patient/v1/refund-claims/{claim_id}",
    tag = "refund-claim",
    operation_id = "refund_claim_get",
    security(("bearer" = [])),
    params(("claim_id" = String, Path, description = "ID klaim (UUID).")),
    responses(
        (status = 200, description = "Detail klaim.", body = ClaimDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(&state, cid, svc::own_claim(&c, &principal, id).await);
    let dto = tri!(&state, cid, ClaimDetailDto::from_view(v).map_err(dto_error));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Slot unggah foto bukti klaim (US-807 AC1; ADR-018): URL bertanda tangan berumur pendek ke object storage. Foto baru
/// terlampir setelah ID slot disebut di pengajuan klaim atau di `POST /patient/v1/refund-claims/{claim_id}/evidence` (isi
/// diperiksa: JPG/PNG, metadata dibuang).
#[utoipa::path(
    post,
    path = "/patient/v1/refund-claim-evidence-upload-slots",
    tag = "refund-claim",
    operation_id = "refund_claim_evidence_upload_slot",
    security(("bearer" = [])),
    request_body(content = ClaimEvidenceSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah diterbitkan.", body = ClaimEvidenceSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Akun belum memiliki data pasien.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran melebihi 5 MiB, atau badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis bukan image/jpeg atau image/png, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Batas slot unggah foto bukti per jam tercapai (1006).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_evidence_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<ClaimEvidenceSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        evidence::create_slot(
            &c,
            &principal,
            EVIDENCE_SLOT_ROUTE,
            req.content_type,
            req.size_bytes
        )
        .await
    );
    let dto = tri!(
        &state,
        cid,
        ClaimEvidenceSlotDto::from_ticket(t).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::created(dto).with_correlation_id(cid)).into_response())
}

/// Melampirkan foto bukti ke klaim milik pemanggil yang masih Diajukan (US-807 AC1). Jawaban = seluruh foto bukti klaim.
#[utoipa::path(
    post,
    path = "/patient/v1/refund-claims/{claim_id}/evidence",
    tag = "refund-claim",
    operation_id = "refund_claim_evidence_add",
    security(("bearer" = [])),
    params(("claim_id" = String, Path, description = "ID klaim (UUID).")),
    request_body(content = AddClaimEvidenceRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Foto terlampir; seluruh foto bukti klaim.", body = ClaimEvidenceListEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim tidak ada atau bukan milik akun ini (KU-03), atau slot foto tidak dikenal, milik akun lain, kedaluwarsa, atau sudah dipakai.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3204: klaim sudah diputuskan; foto bukti tidak dapat ditambah.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Foto melebihi 5 MiB, atau badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Isi foto bukan JPG/PNG, atau badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "ID slot kosong, bukan UUID, berulang, atau total foto klaim melebihi 5.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_evidence_add(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<AddClaimEvidenceRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let v = tri!(
        &state,
        cid,
        evidence::add_evidence(
            &c,
            &principal,
            EVIDENCE_ADD_ROUTE,
            id,
            &req.evidence_upload_slot_ids
        )
        .await
    );
    let data = tri!(&state, cid, ClaimEvidenceDto::list(v).map_err(dto_error));
    no_store(ApiSuccess(Success::list(data).with_correlation_id(cid)).into_response())
}

/// URL unduh berumur pendek untuk satu foto bukti di klaim milik pemanggil (ADR-018 butir 3). Klaim pasien lain atau foto
/// yang bukan milik klaim itu dijawab 404 yang sama (KU-03).
#[utoipa::path(
    post,
    path = "/patient/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url",
    tag = "refund-claim",
    operation_id = "refund_claim_evidence_download_url",
    security(("bearer" = [])),
    params(
        ("claim_id" = String, Path, description = "ID klaim (UUID)."),
        ("evidence_id" = String, Path, description = "ID foto bukti (UUID) dari `evidence` detail klaim.")
    ),
    responses(
        (status = 200, description = "URL unduh diterbitkan.", body = ClaimEvidenceUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim atau foto tidak ada atau bukan milik akun ini (KU-03).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn claim_evidence_url(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_claim, raw_evidence)): Path<(String, String)>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw_claim));
    let ev = tri!(&state, cid, path_id(&raw_evidence));
    let c = tri!(&state, cid, ctx(&state));
    let t = tri!(
        &state,
        cid,
        evidence::patient_evidence_url(&c, &principal, EVIDENCE_URL_ROUTE, id, ev).await
    );
    let dto = tri!(
        &state,
        cid,
        ClaimEvidenceUrlDto::from_ticket(t).map_err(dto_error)
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
