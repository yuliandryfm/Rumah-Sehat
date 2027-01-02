//! Handler dan DTO Back Office klaim refund pasien (`/backoffice/v1/refund-claims`, US-807 bagian 2: AC3-AC5, AB-33;
//! wireframe C03). Kebijakan Layanan Pelanggan dan Super Admin (`policy::refund_claim_review`); wewenang per klaim
//! (sebelum eskalasi Layanan Pelanggan, sesudahnya Super Admin) diperiksa di service. Respons `no-store` (alasan klaim,
//! keterangan penolakan, dan nominal). Permintaan menolak field tidak dikenal. Alasan klaim dan keterangan penolakan
//! tidak pernah dicatat di log.

use super::claim::Ctx;
use super::claim_decision::{
    self as svc, ClaimDetail, DecideInput, DecisionOutcome, QueueFilter, QueueItem,
};
use super::claim_domain::{ClaimCase, ClaimStatus, Decision};
use super::claim_dto::{
    ClaimEvidenceDto, ClaimEvidenceUrlDto, ClaimEvidenceUrlEnvelope, ClaimStatusDto,
};
use super::claim_evidence as evidence;
use super::error::ClaimError;
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::modules::platform::api as platform;
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::{JsonRejection, QueryRejection};
use axum::extract::{Json, Path, Query, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::{CorrelationId, Uuid};
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(policy::refund_claim_review(), routes!(admin_claim_list))
        .routes(policy::refund_claim_review(), routes!(admin_claim_detail))
        .routes(policy::refund_claim_review(), routes!(admin_claim_decide))
        .routes(
            policy::refund_claim_review(),
            routes!(admin_claim_rejection_reasons),
        )
        .routes(
            policy::refund_claim_review(),
            routes!(admin_claim_evidence_url),
        )
}

const EVIDENCE_URL_ROUTE: &str =
    "/backoffice/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url";

// ---------------------------------------------------------------- DTO

fn ts(t: OffsetDateTime) -> Result<String, ClaimError> {
    t.format(&Rfc3339)
        .map_err(|_| ClaimError::Internal("timestamp_format"))
}

/// Parameter antrean klaim.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct AdminClaimParams {
    /// `submitted` (bawaan), `approved`, atau `rejected`.
    #[param(max_length = 20, example = "submitted")]
    status: Option<String>,
    /// `true` = hanya klaim tereskalasi (melewati batas keputusan PB-05), `false` = hanya yang belum.
    escalated: Option<bool>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Pesanan klaim (tanpa data pasien atau penerima layanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminClaimOrderDto {
    order_id: String,
    /// Nomor pesanan `RS-YYMMDD-XXXXXX`.
    #[schema(example = "RS-270301-7K2M9Q")]
    order_number: String,
    /// Jenis pesanan (`clinic_registration`, `lab_registration`).
    order_kind: String,
    /// Kode status pesanan kini.
    order_status: String,
    /// Nama tampilan rekanan pelaksana.
    partner_name: String,
}

/// Satu klaim di antrean Back Office (tanpa alasan klaim).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminClaimItemDto {
    claim_id: String,
    claim_case: ClaimCase,
    status: ClaimStatusDto,
    #[schema(format = DateTime)]
    created_at: String,
    #[schema(format = DateTime)]
    status_since: String,
    /// Batas keputusan PB-05 (23.59.59 WIB hari kerja ke-N setelah hari pengajuan).
    #[schema(format = DateTime)]
    decision_due_at: String,
    /// Klaim Diajukan yang melewati batas keputusan: "Terlambat, eskalasi", hanya Super Admin yang dapat memutuskan.
    escalated: bool,
    /// Waktu job eskalasi menandai klaim; `null` bila belum ditandai.
    #[schema(required, format = DateTime)]
    escalated_at: Option<String>,
    order: AdminClaimOrderDto,
}

impl AdminClaimItemDto {
    fn new(i: QueueItem) -> Result<Self, ClaimError> {
        Ok(Self {
            claim_id: i.id.hyphenated().to_string(),
            claim_case: i.claim_case,
            status: i.status.into(),
            created_at: ts(i.created_at)?,
            status_since: ts(i.status_since)?,
            decision_due_at: ts(i.decision_due_at)?,
            escalated: i.escalated,
            escalated_at: i.escalated_at.map(ts).transpose()?,
            order: AdminClaimOrderDto {
                order_id: i.order.order_id.hyphenated().to_string(),
                order_number: i.order.order_number,
                order_kind: i.order.order_kind,
                order_status: i.order.status,
                partner_name: i.order.partner_name,
            },
        })
    }
}

/// Pratinjau refund bila klaim disetujui (nominal dihitung server dari harga terkunci).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminRefundPreviewDto {
    /// Nominal ke pasien (seluruh pembayaran, RF-07).
    amount_idr: i64,
    /// Kelompok penanggung (AB-34), saat ini `platform_cause`.
    #[schema(example = "platform_cause")]
    liability_group: String,
    /// Kewajiban rekanan yang akan dicatat (bagian yang diterimanya).
    partner_obligation_idr: i64,
}

/// Keputusan tersimpan.
#[derive(Serialize, ToSchema)]
pub(super) struct AdminClaimDecisionDto {
    /// Akun admin pemutus.
    #[schema(required)]
    decided_by: Option<String>,
    #[schema(format = DateTime)]
    decided_at: String,
    /// Kode alasan penolakan; `null` bila disetujui.
    #[schema(required)]
    reason_code: Option<String>,
    /// Keterangan penolakan; `null` bila disetujui atau kunci datanya sudah dimusnahkan.
    #[schema(required)]
    note: Option<String>,
}

impl fmt::Debug for AdminClaimDecisionDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminClaimDecisionDto")
            .field("decided_by", &self.decided_by)
            .field("reason_code", &self.reason_code)
            .finish_non_exhaustive()
    }
}

/// Detail klaim untuk Back Office. Membuka detail dicatat E-05.
#[derive(Serialize, ToSchema)]
pub(super) struct AdminClaimDetailDto {
    #[serde(flatten)]
    item: AdminClaimItemDto,
    /// Alasan klaim dari pasien; `null` bila kunci datanya sudah dimusnahkan.
    #[schema(required)]
    description: Option<String>,
    /// Pratinjau refund bila disetujui; `null` bila klaim sudah diputuskan atau pesanan sudah punya refund lain.
    #[schema(required)]
    refund_preview: Option<AdminRefundPreviewDto>,
    /// Pesanan sudah punya refund lain: klaim tidak dapat disetujui (`3241`), hanya dapat ditolak.
    order_refunded: bool,
    /// Keputusan; `null` selama Diajukan.
    #[schema(required)]
    decision: Option<AdminClaimDecisionDto>,
    /// Foto bukti dari pasien (URL unduh diminta per foto; membuka foto dicatat E-05).
    evidence: Vec<ClaimEvidenceDto>,
}

impl fmt::Debug for AdminClaimDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminClaimDetailDto")
            .field("item", &self.item)
            .field("refund_preview", &self.refund_preview)
            .finish_non_exhaustive()
    }
}

impl AdminClaimDetailDto {
    fn new(d: ClaimDetail) -> Result<Self, ClaimError> {
        Ok(Self {
            item: AdminClaimItemDto::new(d.item)?,
            description: d.description,
            refund_preview: d.refund_preview.map(|p| AdminRefundPreviewDto {
                amount_idr: p.amount_idr,
                liability_group: p.liability_group.to_owned(),
                partner_obligation_idr: p.partner_obligation_idr,
            }),
            order_refunded: d.order_refunded,
            decision: d
                .decision
                .map(|v| {
                    Ok::<_, ClaimError>(AdminClaimDecisionDto {
                        decided_by: v.decided_by.map(|id| id.hyphenated().to_string()),
                        decided_at: ts(v.decided_at)?,
                        reason_code: v.reason_code,
                        note: v.note,
                    })
                })
                .transpose()?,
            evidence: ClaimEvidenceDto::list(d.evidence)
                .map_err(|_| ClaimError::Internal("timestamp_format"))?,
        })
    }
}

/// Keputusan atas klaim (US-807 AC3, AC4).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AdminClaimDecisionRequest {
    /// `approve` (refund dibuat) atau `reject` (wajib `reason_code` dan `note`).
    decision: Decision,
    /// Kode alasan penolakan aktif (lihat `GET /backoffice/v1/refund-claim-rejection-reasons`); hanya untuk `reject`.
    #[schema(max_length = 64, example = "not_platform_failure")]
    reason_code: Option<String>,
    /// Keterangan penolakan yang dibaca pasien (1-2000 karakter setelah dipangkas); hanya untuk `reject`. Disimpan
    /// terenkripsi.
    #[schema(min_length = 1, max_length = 2000)]
    note: Option<String>,
}

impl fmt::Debug for AdminClaimDecisionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AdminClaimDecisionRequest")
            .field("decision", &self.decision)
            .field("reason_code", &self.reason_code)
            .finish_non_exhaustive()
    }
}

/// Hasil keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AdminClaimDecisionResultDto {
    claim_id: String,
    /// `approved` atau `rejected`.
    status: ClaimStatusDto,
    /// Refund yang dibuat; `null` bila ditolak.
    #[schema(required)]
    refund_id: Option<String>,
    /// Nominal refund ke pasien; `null` bila ditolak.
    #[schema(required)]
    refund_amount_idr: Option<i64>,
}

impl From<DecisionOutcome> for AdminClaimDecisionResultDto {
    fn from(o: DecisionOutcome) -> Self {
        Self {
            claim_id: o.claim_id.hyphenated().to_string(),
            status: o.status.into(),
            refund_id: o.refund_id.map(|id| id.hyphenated().to_string()),
            refund_amount_idr: o.refund_amount_idr,
        }
    }
}

/// Satu kode alasan penolakan klaim yang aktif.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClaimRejectionReasonDto {
    #[schema(example = "not_platform_failure")]
    code: String,
    label: String,
}

envelope_schema!(
    /// Bentuk dokumentasi respons antrean klaim Back Office.
    AdminClaimListEnvelope {
        page: AdminClaimItemDto,
        AdminClaimListPage
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail klaim Back Office.
    AdminClaimDetailEnvelope {
        data: AdminClaimDetailDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons keputusan klaim.
    AdminClaimDecisionEnvelope {
        data: AdminClaimDecisionResultDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar alasan penolakan klaim.
    ClaimRejectionReasonListEnvelope {
        items: ClaimRejectionReasonDto,
        ClaimRejectionReasonList
    }
);

// ---------------------------------------------------------------- handler

fn fail(state: &AppState, cid: CorrelationId, e: ClaimError) -> Response {
    // Hanya nama bagian: tanpa alasan klaim, keterangan, ID pasien, atau nomor pesanan di log.
    if let ClaimError::Internal(what) = &e {
        tracing::error!(error = *what, "refund_claim_admin_request_failed");
    }
    ApiFailure::new(e, cid, state.problem_type_base()).into_response()
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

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

/// ID di path yang bukan UUID = tidak ada (404).
fn path_id(raw: &str) -> Result<Uuid, ClaimError> {
    Uuid::parse_str(raw).map_err(|_| ClaimError::NotFound)
}

fn body_error(e: &JsonRejection) -> ClaimError {
    match e {
        e if crate::http_support::json_body_too_large(e) => ClaimError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => ClaimError::UnsupportedMediaType,
        // Teks galat serde tidak diteruskan (dapat memuat potongan keterangan).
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

fn filter(p: &AdminClaimParams) -> Result<(QueueFilter, Option<Uuid>), ClaimError> {
    let status = match p.status.as_deref() {
        None => ClaimStatus::Submitted,
        Some(v) => ClaimStatus::parse(v).ok_or_else(|| {
            ClaimError::Validation(vec![FieldError::new(
                "status",
                "invalid_value",
                "Status harus submitted, approved, atau rejected",
            )])
        })?,
    };
    let cursor = p
        .cursor
        .as_deref()
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| {
            ClaimError::Validation(vec![FieldError::new(
                "cursor",
                "invalid_format",
                "Cursor tidak valid",
            )])
        })?;
    Ok((
        QueueFilter {
            status,
            escalated: p.escalated,
        },
        cursor,
    ))
}

macro_rules! tri {
    ($state:expr, $cid:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return fail($state, $cid, e),
        }
    };
}

/// Antrean klaim refund (US-807 AC3-AC5): batas keputusan terdekat lebih dulu; klaim tereskalasi bertanda `escalated`.
#[utoipa::path(
    get,
    path = "/backoffice/v1/refund-claims",
    tag = "refund-claim-admin",
    operation_id = "backoffice_refund_claim_list",
    security(("bearer" = [])),
    params(AdminClaimParams),
    responses(
        (status = 200, description = "Antrean klaim.", body = AdminClaimListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_claim_list(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
    params: Result<Query<AdminClaimParams>, QueryRejection>,
) -> Response {
    let Query(p) = tri!(&state, cid, params.map_err(|_| query_error()));
    let (f, cursor) = tri!(&state, cid, filter(&p));
    let c = tri!(&state, cid, ctx(&state));
    let (items, meta) = tri!(&state, cid, svc::list_claims(&c, f, cursor, p.limit).await);
    let data = tri!(
        &state,
        cid,
        items
            .into_iter()
            .map(AdminClaimItemDto::new)
            .collect::<Result<Vec<_>, _>>()
    );
    no_store(ApiSuccess(Success::page(data, meta).with_correlation_id(cid)).into_response())
}

/// Detail klaim beserta alasan pasien dan pratinjau refund. Membuka detail dicatat E-05 sebelum alasan dibaca.
#[utoipa::path(
    get,
    path = "/backoffice/v1/refund-claims/{claim_id}",
    tag = "refund-claim-admin",
    operation_id = "backoffice_refund_claim_get",
    security(("bearer" = [])),
    params(("claim_id" = String, Path, description = "ID klaim (UUID).")),
    responses(
        (status = 200, description = "Detail klaim.", body = AdminClaimDetailEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_claim_detail(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let c = tri!(&state, cid, ctx(&state));
    let d = tri!(&state, cid, svc::claim_detail(&c, &principal, id).await);
    let dto = tri!(&state, cid, AdminClaimDetailDto::new(d));
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}

/// Menyetujui atau menolak klaim (US-807 AC3, AC4). Disetujui = refund RF-07 seluruh pembayaran dibuat dan pasien diberi
/// tahu; ditolak = wajib kode alasan dan keterangan, pasien diberi tahu. Sebelum batas keputusan PB-05 diputuskan
/// Layanan Pelanggan, sesudahnya hanya Super Admin (AB-33).
#[utoipa::path(
    post,
    path = "/backoffice/v1/refund-claims/{claim_id}/decision",
    tag = "refund-claim-admin",
    operation_id = "backoffice_refund_claim_decide",
    security(("bearer" = [])),
    params(("claim_id" = String, Path, description = "ID klaim (UUID).")),
    request_body(content = AdminClaimDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Klaim diputuskan.", body = AdminClaimDecisionEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3204: klaim sudah diputuskan. 3241: pesanan sudah punya refund lain (klaim hanya dapat ditolak). 3242: di luar wewenang pemutus (klaim tereskalasi hanya Super Admin; selainnya Layanan Pelanggan).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan JSON.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Keputusan tidak dikenal; penolakan tanpa kode alasan aktif atau keterangan; persetujuan dengan kode alasan atau keterangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_claim_decide(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<AdminClaimDecisionRequest>, JsonRejection>,
) -> Response {
    let id = tri!(&state, cid, path_id(&raw));
    let Json(req) = tri!(&state, cid, body.map_err(|e| body_error(&e)));
    let c = tri!(&state, cid, ctx(&state));
    let o = tri!(
        &state,
        cid,
        svc::decide(
            &c,
            &principal,
            id,
            DecideInput {
                decision: req.decision,
                reason_code: req.reason_code.as_deref(),
                note: req.note.as_deref(),
            },
        )
        .await
    );
    no_store(
        ApiSuccess(Success::ok(AdminClaimDecisionResultDto::from(o)).with_correlation_id(cid))
            .into_response(),
    )
}

/// Kode alasan penolakan klaim yang aktif (A6.7 konteks `claim_rejection`).
#[utoipa::path(
    get,
    path = "/backoffice/v1/refund-claim-rejection-reasons",
    tag = "refund-claim-admin",
    operation_id = "backoffice_refund_claim_rejection_reasons",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Kode alasan aktif.", body = ClaimRejectionReasonListEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_claim_rejection_reasons(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    _principal: Principal,
) -> Response {
    let mut conn = tri!(
        &state,
        cid,
        state
            .pool()
            .acquire()
            .await
            .map_err(|_| ClaimError::Unavailable)
    );
    let codes = tri!(
        &state,
        cid,
        platform::active_reason_codes(&mut conn, "claim_rejection")
            .await
            .map_err(|_| ClaimError::Unavailable)
    );
    drop(conn);
    let data: Vec<ClaimRejectionReasonDto> = codes
        .into_iter()
        .map(|c| ClaimRejectionReasonDto {
            code: c.code,
            label: c.label,
        })
        .collect();
    no_store(ApiSuccess(Success::list(data).with_correlation_id(cid)).into_response())
}

/// URL unduh berumur pendek untuk satu foto bukti klaim (US-807 "Audit: E-05 (membuka bukti)", ADR-018 butir 3). Akses
/// dicatat E-05 dengan subjek penerima layanan pesanan dan di-commit sebelum URL diterbitkan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url",
    tag = "refund-claim-admin",
    operation_id = "backoffice_refund_claim_evidence_download_url",
    security(("bearer" = [])),
    params(
        ("claim_id" = String, Path, description = "ID klaim (UUID)."),
        ("evidence_id" = String, Path, description = "ID foto bukti (UUID) dari `evidence` detail klaim.")
    ),
    responses(
        (status = 200, description = "URL unduh diterbitkan.", body = ClaimEvidenceUrlEnvelope, content_type = "application/json"),
        (status = 401, description = "Belum login, token tidak sah, sesi dicabut, atau akun nonaktif.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Layanan Pelanggan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Klaim atau foto tidak ada, atau foto bukan milik klaim itu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn admin_claim_evidence_url(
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
        evidence::staff_evidence_url(&c, &principal, EVIDENCE_URL_ROUTE, id, ev).await
    );
    let dto = tri!(
        &state,
        cid,
        ClaimEvidenceUrlDto::from_ticket(t).map_err(|_| ClaimError::Internal("timestamp_format"))
    );
    no_store(ApiSuccess(Success::ok(dto).with_correlation_id(cid)).into_response())
}
