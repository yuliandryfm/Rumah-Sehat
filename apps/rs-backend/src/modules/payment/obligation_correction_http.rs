//! Handler dan DTO Back Office koreksi kewajiban rekanan (TD-2740; keputusan owner P1/P2 2026-12-28). Pembalikan
//! langsung, pengajuan, dan kewajiban pengganti hanya Keuangan; keputusan hanya Super Admin; daftar pengajuan Keuangan
//! dan Super Admin. Respons `no-store` (data keuangan). Permintaan menolak field tidak dikenal. Alasan pengajuan hanya
//! keluar di daftar pengajuan dan tidak pernah dicatat di log.

use super::error::RefundFinanceError as E;
use super::obligation_correction::{
    self as service, Decision, ReissueOutcome, RequestItem, RequestOutcome, ReversalOutcome,
};
use super::policy;
use super::refund_finance as finance;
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
use foundation::{CorrelationId, Sensitive, Uuid};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::refund_finance(),
            routes!(reverse_partner_obligation),
        )
        .routes(
            policy::refund_finance(),
            routes!(request_partner_obligation_reversal),
        )
        .routes(
            policy::obligation_reversal_requests(),
            routes!(list_partner_obligation_reversal_requests),
        )
        .routes(
            policy::obligation_reversal_decision(),
            routes!(decide_partner_obligation_reversal),
        )
        .routes(
            policy::refund_finance(),
            routes!(reissue_partner_obligation),
        )
}

// ---------------------------------------------------------------- DTO

/// Hasil pembalikan kewajiban rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationReversalDto {
    partner_obligation_id: String,
    /// Baris pembalik (entri koreksi, ADR-004).
    reversal_partner_obligation_id: String,
    /// `true` bila kewajiban sudah dibalik sebelumnya (tanpa efek).
    replayed: bool,
}

impl From<ReversalOutcome> for PartnerObligationReversalDto {
    fn from(o: ReversalOutcome) -> Self {
        Self {
            partner_obligation_id: o.partner_obligation_id.hyphenated().to_string(),
            reversal_partner_obligation_id: o
                .reversal_partner_obligation_id
                .hyphenated()
                .to_string(),
            replayed: o.replayed,
        }
    }
}

/// Pengajuan pembalikan kewajiban rekanan Selesai.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerObligationReversalCreateRequest {
    /// Alasan pembalikan, 1-1.000 karakter. Disimpan terenkripsi; dibaca Keuangan dan Super Admin.
    #[schema(
        min_length = 1,
        max_length = 1000,
        example = "Rekanan mengembalikan dana ke rekening yang salah"
    )]
    reason: String,
}

/// Hasil pengajuan atau keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationReversalRequestResultDto {
    reversal_request_id: String,
    partner_obligation_id: String,
    /// `pending_approval` (menunggu Super Admin), `approved`, atau `rejected`.
    #[schema(example = "pending_approval")]
    status: String,
    /// Baris pembalik yang ditulis bersama persetujuan; kosong selain `approved`.
    reversal_partner_obligation_id: Option<String>,
}

impl From<RequestOutcome> for PartnerObligationReversalRequestResultDto {
    fn from(o: RequestOutcome) -> Self {
        Self {
            reversal_request_id: o.id.hyphenated().to_string(),
            partner_obligation_id: o.partner_obligation_id.hyphenated().to_string(),
            status: o.status.as_str().to_owned(),
            reversal_partner_obligation_id: o
                .reversal_partner_obligation_id
                .map(|v| v.hyphenated().to_string()),
        }
    }
}

/// Parameter halaman pengajuan.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ReversalRequestParams {
    /// `pending_approval` (bawaan), `approved`, atau `rejected`.
    #[param(max_length = 20, example = "pending_approval")]
    status: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    limit: Option<i64>,
}

/// Pesanan asal kewajiban (tanpa data pasien atau penerima layanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReversalOrderDto {
    order_id: String,
    /// Nomor pesanan `RS-YYMMDD-XXXXXX`.
    #[schema(example = "RS-270301-7K2M9Q")]
    order_number: String,
    /// Nama tampilan rekanan pelaksana.
    partner_name: String,
}

/// Satu pengajuan pembalikan kewajiban rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationReversalRequestItemDto {
    reversal_request_id: String,
    /// `pending_approval`, `approved`, atau `rejected`.
    #[schema(example = "pending_approval")]
    status: String,
    #[schema(format = DateTime)]
    requested_at: String,
    /// Akun Keuangan pengaju.
    requested_by: String,
    /// Akun pengguna yang membuka daftar adalah pengaju (tidak dapat memutuskan).
    requested_by_me: bool,
    partner_obligation_id: String,
    refund_id: String,
    partner_id: String,
    /// Kelompok penanggung (AB-34).
    #[schema(example = "patient_cancellation")]
    liability_group: String,
    /// Nominal kewajiban yang akan dibalik (Rupiah).
    amount_idr: i64,
    /// Alasan pengaju; kosong bila kunci datanya sudah dimusnahkan (retensi).
    reason: Option<String>,
    /// Super Admin pemutus; kosong bila belum diputuskan.
    decided_by: Option<String>,
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    order: ReversalOrderDto,
}

fn ts(t: OffsetDateTime) -> Result<String, E> {
    t.format(&Rfc3339)
        .map_err(|_| E::Internal("timestamp_format"))
}

impl PartnerObligationReversalRequestItemDto {
    fn new(i: RequestItem, me: Uuid) -> Result<Self, E> {
        Ok(Self {
            reversal_request_id: i.id.hyphenated().to_string(),
            status: i.status.as_str().to_owned(),
            requested_at: ts(i.created_at)?,
            requested_by: i.requested_by.hyphenated().to_string(),
            requested_by_me: i.requested_by == me,
            partner_obligation_id: i.partner_obligation_id.hyphenated().to_string(),
            refund_id: i.refund_id.hyphenated().to_string(),
            partner_id: i.partner_id.hyphenated().to_string(),
            liability_group: i.liability_group,
            amount_idr: i.amount_idr,
            reason: i.reason.map(Sensitive::into_inner),
            decided_by: i.decided_by.map(|v| v.hyphenated().to_string()),
            decided_at: i.decided_at.map(ts).transpose()?,
            order: ReversalOrderDto {
                order_id: i.order.order_id.hyphenated().to_string(),
                order_number: i.order.order_number,
                partner_name: i.order.partner_name,
            },
        })
    }
}

/// Keputusan Super Admin.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerObligationReversalDecisionRequest {
    /// `approve` (kewajiban dibalik) atau `reject`.
    #[schema(example = "approve")]
    decision: String,
}

/// Penerbitan kewajiban pengganti.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerObligationReissueRequest {
    /// Nominal kewajiban pengganti (Rupiah); paling banyak nominal refund dan, untuk pembatalan pasien, harga rekanan
    /// yang terkunci.
    #[schema(minimum = 1, maximum = 999_999_999_999_i64, example = 100_000)]
    amount_idr: i64,
}

/// Kewajiban pengganti.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerObligationReissueResultDto {
    /// Kewajiban pengganti.
    partner_obligation_id: String,
    /// Kewajiban yang dibalik dan digantikan.
    reissues_partner_obligation_id: String,
    amount_idr: i64,
    /// `open` (Terbuka) saat terbit.
    #[schema(example = "open")]
    status: String,
    /// `true` bila pengganti dengan nominal sama sudah diterbitkan sebelumnya (tanpa efek).
    replayed: bool,
}

impl From<ReissueOutcome> for PartnerObligationReissueResultDto {
    fn from(o: ReissueOutcome) -> Self {
        Self {
            partner_obligation_id: o.partner_obligation_id.hyphenated().to_string(),
            reissues_partner_obligation_id: o
                .reissues_partner_obligation_id
                .hyphenated()
                .to_string(),
            amount_idr: o.amount_idr,
            status: o.status.as_str().to_owned(),
            replayed: o.replayed,
        }
    }
}

envelope_schema!(
    /// Respons pembalikan kewajiban rekanan.
    PartnerObligationReversalEnvelope {
        data: PartnerObligationReversalDto
    }
);
envelope_schema!(
    /// Respons pengajuan atau keputusan pembalikan kewajiban rekanan.
    PartnerObligationReversalRequestResultEnvelope {
        data: PartnerObligationReversalRequestResultDto
    }
);
envelope_schema!(
    /// Respons satu halaman pengajuan pembalikan kewajiban rekanan.
    PartnerObligationReversalRequestPageEnvelope {
        page: PartnerObligationReversalRequestItemDto,
        PartnerObligationReversalRequestPageData
    }
);
envelope_schema!(
    /// Respons kewajiban pengganti.
    PartnerObligationReissueResultEnvelope {
        data: PartnerObligationReissueResultDto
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
        tracing::error!(error = *what, "obligation_correction_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, data: T) -> Response {
    no_store(ApiSuccess(Success::ok(data).with_correlation_id(cid)).into_response())
}

fn created<T: Serialize>(cid: CorrelationId, data: T) -> Response {
    no_store(ApiSuccess(Success::created(data).with_correlation_id(cid)).into_response())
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

const R401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

// ---------------------------------------------------------------- handler

/// Membalik kewajiban rekanan "Terbuka" (entri pembalik, ADR-004; TD-2740); E-08. Kewajiban "Selesai" harus diajukan
/// dan disetujui Super Admin (`3233`). Kewajiban yang sudah dibalik = jawaban sama tanpa efek (`replayed`). Tanpa badan
/// permintaan.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal",
    tag = "payment-refund",
    operation_id = "partner_obligation_reverse",
    security(("bearer" = [])),
    params(("partner_obligation_id" = String, Path, description = "ID kewajiban rekanan (UUID).")),
    responses(
        (status = 200, description = "Kewajiban dibalik (atau sudah dibalik sebelumnya).", body = PartnerObligationReversalEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Kewajiban tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3233: kewajiban sudah Selesai, ajukan pembalikan. 3005: konflik status.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reverse_partner_obligation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        service::reverse_open(state.pool(), state.clock(), &principal, id).await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PartnerObligationReversalDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengajukan pembalikan kewajiban rekanan "Selesai" dengan alasan (keputusan owner P1); diputuskan Super Admin lain.
/// E-08 tanpa isi alasan. Status kewajiban belum berubah.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal-requests",
    tag = "payment-refund",
    operation_id = "partner_obligation_reversal_request",
    security(("bearer" = [])),
    params(("partner_obligation_id" = String, Path, description = "ID kewajiban rekanan (UUID).")),
    request_body(content = PartnerObligationReversalCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Pengajuan tersimpan, menunggu Super Admin.", body = PartnerObligationReversalRequestResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Kewajiban tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: kewajiban belum Selesai (balik langsung) atau sudah dibalik. 3234: masih ada pengajuan yang menunggu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 1.000 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn request_partner_obligation_reversal(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerObligationReversalCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let reason = service::reason(&Sensitive::new(req.reason))?;
        let keys = state.obligation_correction_keyring();
        service::request_reversal(
            state.pool(),
            state.clock(),
            keys.as_ref(),
            &principal,
            id,
            reason,
        )
        .await
    }
    .await;
    match r {
        Ok(o) => created(cid, PartnerObligationReversalRequestResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Pengajuan pembalikan kewajiban rekanan berstatus `status` (bawaan menunggu keputusan), paling lama dulu, beserta
/// alasan pengaju, berpaginasi cursor (Keuangan dan Super Admin).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-obligation-reversal-requests",
    tag = "payment-refund",
    operation_id = "partner_obligation_reversal_request_list",
    security(("bearer" = [])),
    params(ReversalRequestParams),
    responses(
        (status = 200, description = "Satu halaman pengajuan.", body = PartnerObligationReversalRequestPageEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: parameter tidak valid (status, cursor, atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_partner_obligation_reversal_requests(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<ReversalRequestParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| {
            E::Validation(vec![FieldError::new(
                "$query",
                "invalid_format",
                "Parameter tidak valid",
            )])
        })?;
        let status = service::request_status(q.status.as_deref())?;
        let after = q.cursor.as_deref().map(finance::parse_cursor).transpose()?;
        let limit = finance::page_size(q.limit)?;
        let keys = state.obligation_correction_keyring();
        let p = service::requests(
            state.pool(),
            keys.as_ref(),
            &principal,
            status,
            after,
            limit,
        )
        .await?;
        let meta = Meta {
            next_cursor: p.next.map(finance::cursor),
            has_more: p.next.is_some(),
        };
        let me = principal.account_id();
        let items = p
            .items
            .into_iter()
            .map(|i| PartnerObligationReversalRequestItemDto::new(i, me))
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

/// Keputusan Super Admin atas pengajuan pembalikan (keputusan owner P1): `approve` membalik kewajiban di transaksi yang
/// sama (E-08 keputusan dan pembalikan), `reject` hanya mencatat keputusan (E-08). Pengaju tidak dapat memutuskan
/// pengajuannya sendiri.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-obligation-reversal-requests/{reversal_request_id}/decision",
    tag = "payment-refund",
    operation_id = "partner_obligation_reversal_decide",
    security(("bearer" = [])),
    params(("reversal_request_id" = String, Path, description = "ID pengajuan pembalikan (UUID).")),
    request_body(content = PartnerObligationReversalDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tersimpan.", body = PartnerObligationReversalRequestResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Super Admin.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Pengajuan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3235: Anda pengajunya. 3204: pengajuan sudah diputuskan. 3005: kewajiban sudah dibalik lewat jalur lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: keputusan bukan approve atau reject.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn decide_partner_obligation_reversal(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerObligationReversalDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let decision = Decision::parse(&req.decision)?;
        service::decide(state.pool(), state.clock(), &principal, id, decision).await
    }
    .await;
    match r {
        Ok(o) => ok(cid, PartnerObligationReversalRequestResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menerbitkan kewajiban pengganti satu kali atas kewajiban rekanan yang sudah dibalik (keputusan owner P2); pengganti
/// merujuk kewajiban lama dan lahir "Terbuka"; E-08. Kiriman ulang dengan nominal sama = tanpa efek (`replayed`).
#[utoipa::path(
    post,
    path = "/backoffice/v1/partner-obligations/{partner_obligation_id}/reissue",
    tag = "payment-refund",
    operation_id = "partner_obligation_reissue",
    security(("bearer" = [])),
    params(("partner_obligation_id" = String, Path, description = "ID kewajiban rekanan yang sudah dibalik (UUID).")),
    request_body(content = PartnerObligationReissueRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Kewajiban pengganti terbit Terbuka.", body = PartnerObligationReissueResultEnvelope, content_type = "application/json"),
        (status = 200, description = "Pengganti dengan nominal sama sudah terbit sebelumnya (tanpa efek).", body = PartnerObligationReissueResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = R401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Kewajiban tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3236: kewajiban belum dibalik, kewajiban itu sendiri pengganti (penerbitan ulang hanya sekali), atau sudah punya pengganti dengan nominal lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Badan permintaan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Badan bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: nominal di luar batas, atau melebihi nominal refund atau harga rekanan terkunci.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn reissue_partner_obligation(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerObligationReissueRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let amount = service::amount(req.amount_idr)?;
        service::reissue(state.pool(), state.clock(), &principal, id, amount).await
    }
    .await;
    match r {
        Ok(o) if o.replayed => ok(cid, PartnerObligationReissueResultDto::from(o)),
        Ok(o) => created(cid, PartnerObligationReissueResultDto::from(o)),
        Err(e) => fail(&state, cid, e),
    }
}
