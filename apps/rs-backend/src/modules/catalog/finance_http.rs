//! Handler Back Office pengaturan keuangan rekanan dan pajak (CR-057 Paket 1, US-1923, US-1926, KEPUTUSAN-1641).
//! Kebijakan rute di `policy`: baca = Keuangan atau Verifikator; tulis rekening, perjanjian, dan profil pajak klinik =
//! Keuangan; keputusan rekening = Verifikator; pengaturan pajak Ruang Sehat = Keuangan. Sub-peran lain `403`
//! (tercatat middleware), realm lain `401`. Semua respons `no-store` (data keuangan dan pajak).

use super::domain::TaxTreatment;
use super::error::CatalogError;
use super::finance::{
    self, AccountDecision, FeeKind, FinanceDeps, RejectReason, account_input, cancel_reason_input,
    decision_input, effective_from_input, history_cursor, margin_input, partner_fee_input,
    tax_profile_input, tax_rate_input,
};
use super::finance_dto::{
    CorporateAgreementRequest, EffectiveCancelRequest, EffectiveCancelledDto,
    EffectiveCancelledEnvelope, EffectiveSavedDto, EffectiveSavedEnvelope, FeeKindDto,
    FeeTreatmentRequest, HistoryPageParams, MarginRuleDto, MarginRuleListEnvelope,
    MarginRuleRequest, PartnerDocumentSlotRequest, PartnerDocumentUrlDto,
    PartnerDocumentUrlEnvelope, PartnerFeeRuleDto, PartnerFeeRuleListEnvelope,
    PartnerFeeRuleRequest, PartnerFinanceDetailDto, PartnerFinanceDetailEnvelope,
    PartnerFinanceListEnvelope, PartnerFinanceSummaryDto, PartnerUploadSlotDto,
    PartnerUploadSlotEnvelope, SettlementAccountCreateRequest, SettlementAccountCreatedDto,
    SettlementAccountCreatedEnvelope, SettlementDecisionDto, SettlementDecisionRequest,
    SettlementDecisionResultDto, SettlementDecisionResultEnvelope, SettlementRejectReasonDto,
    TaxProfileRequest, TaxRateDto, TaxRateListEnvelope, TaxRateRequest, TaxSettingsDto,
    TaxSettingsEnvelope,
};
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
use envelope::{FieldError, Meta, Success};
use foundation::{CorrelationId, Uuid};
use serde::Serialize;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::partner_finance_read(),
            routes!(list_partner_finance),
        )
        .routes(policy::partner_finance_read(), routes!(partner_finance))
        .routes(policy::partner_finance_write(), routes!(document_slot))
        .routes(policy::partner_finance_write(), routes!(create_account))
        .routes(policy::partner_finance_read(), routes!(document_download))
        .routes(policy::settlement_decision(), routes!(decide_account))
        .routes(policy::partner_finance_write(), routes!(set_agreement))
        .routes(policy::partner_finance_write(), routes!(set_margin_rule))
        .routes(policy::partner_finance_read(), routes!(margin_rule_history))
        .routes(policy::partner_finance_write(), routes!(cancel_margin_rule))
        .routes(
            policy::partner_finance_write(),
            routes!(set_partner_fee_rule),
        )
        .routes(
            policy::partner_finance_read(),
            routes!(partner_fee_rule_history),
        )
        .routes(
            policy::partner_finance_write(),
            routes!(cancel_partner_fee_rule),
        )
        .routes(
            policy::partner_finance_write(),
            routes!(set_partner_tax_profile),
        )
        .routes(policy::tax_settings(), routes!(tax_settings))
        .routes(policy::tax_settings(), routes!(set_platform_tax_profile))
        .routes(policy::tax_settings(), routes!(set_fee_treatment))
        // US-812 AC4: tarif PPN PB-21 hanya Keuangan (sama dengan pengaturan pajak lain).
        .routes(policy::tax_settings(), routes!(set_tax_rate))
        .routes(policy::tax_settings(), routes!(tax_rate_history))
        .routes(policy::tax_settings(), routes!(cancel_tax_rate))
}

fn deps(state: &AppState) -> FinanceDeps<'_> {
    FinanceDeps {
        pool: state.pool(),
        clock: state.shared_clock(),
        files: state.files(),
        keyring: state.partner_settlement_keyring(),
    }
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: CatalogError) -> Response {
    if let CatalogError::Internal(what) = &e {
        tracing::error!(error = *what, "partner_finance_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn ok<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::ok(d).with_correlation_id(cid)).into_response())
}

fn created<T: Serialize>(cid: CorrelationId, d: T) -> Response {
    no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response())
}

fn list<T: Serialize>(cid: CorrelationId, d: Vec<T>) -> Response {
    no_store(ApiSuccess(Success::list(d).with_correlation_id(cid)).into_response())
}

fn body_error(e: &JsonRejection) -> CatalogError {
    match e {
        e if crate::http_support::json_body_too_large(e) => CatalogError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => CatalogError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => CatalogError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => CatalogError::BadRequest,
    }
}

fn page<T: Serialize>(cid: CorrelationId, d: Vec<T>, meta: Meta) -> Response {
    no_store(ApiSuccess(Success::page(d, meta).with_correlation_id(cid)).into_response())
}

fn query_error() -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(
        "$query",
        "invalid_format",
        "Parameter tidak valid",
    )])
}

/// Halaman riwayat ke DTO; baris berjenis di luar CHECK database dilewati (tidak ditebak), cursor tetap dari baris
/// terakhir yang dibaca.
fn history_page<R, D>(
    p: finance::HistoryPage<R>,
    to_dto: fn(R) -> Option<Result<D, time::error::Format>>,
) -> Result<(Vec<D>, Meta), CatalogError> {
    let meta = Meta {
        next_cursor: p.next.map(|(at, id)| history_cursor(at, id)),
        has_more: p.next.is_some(),
    };
    let items = p
        .rows
        .into_iter()
        .filter_map(to_dto)
        .collect::<Result<Vec<_>, _>>()
        .map_err(dto_error)?;
    Ok((items, meta))
}

fn path_id(raw: &str) -> Result<Uuid, CatalogError> {
    Uuid::parse_str(raw).map_err(|_| CatalogError::NotFound)
}

fn dto_error(_: time::error::Format) -> CatalogError {
    CatalogError::Internal("timestamp_format")
}

const READ_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

/// Daftar rekanan dengan ringkasan rekening settlement, perjanjian korporat, dan status PKP (CR-057).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partner-finance",
    tag = "partner-finance",
    operation_id = "partner_finance_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Daftar rekanan.", body = PartnerFinanceListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_partner_finance(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    match finance::list_partner_finance(state.pool(), &principal).await {
        Ok(rows) => list(
            cid,
            rows.into_iter()
                .map(PartnerFinanceSummaryDto::from)
                .collect(),
        ),
        Err(e) => fail(&state, cid, e),
    }
}

/// Halaman keuangan satu rekanan: rekening settlement (tanpa nomor lengkap), penanda perjanjian korporat, profil pajak
/// (NPWP 4 digit terakhir).
#[utoipa::path(
    get,
    path = "/backoffice/v1/partners/{partner_id}/finance",
    tag = "partner-finance",
    operation_id = "partner_finance_detail",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    responses(
        (status = 200, description = "Keuangan rekanan.", body = PartnerFinanceDetailEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn partner_finance(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let v = finance::partner_finance(state.pool(), &principal, id).await?;
        PartnerFinanceDetailDto::from_view(v, principal.account_id()).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Slot unggah dokumen kepemilikan rekening settlement (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB; isi diperiksa saat
/// rekening disimpan).
#[utoipa::path(
    post,
    path = "/backoffice/v1/settlement-account-document-upload-slots",
    tag = "partner-finance",
    operation_id = "settlement_account_document_upload_slot",
    security(("bearer" = [])),
    request_body(content = PartnerDocumentSlotRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Slot unggah.", body = PartnerUploadSlotEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Ukuran yang dinyatakan melebihi batas.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "Terlalu banyak slot unggah dalam satu jam.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn document_slot(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<PartnerDocumentSlotRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let t = finance::create_document_slot(
            &deps(&state),
            &principal,
            req.content_type,
            req.size_bytes,
        )
        .await?;
        PartnerUploadSlotDto::from_ticket(t).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Memasukkan rekening settlement klinik (US-1923 AC1): Menunggu persetujuan, nomor dienkripsi, E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/settlement-accounts",
    tag = "partner-finance",
    operation_id = "settlement_account_create",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = SettlementAccountCreateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Rekening tersimpan, menunggu persetujuan.", body = SettlementAccountCreatedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan atau slot unggah tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: masih ada rekening menunggu persetujuan. 3158: ID settlement sudah dipakai rekanan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "Berkas terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "Jenis berkas tidak didukung.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan atau penyimpanan kunci tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn create_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<SettlementAccountCreateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let input = account_input(
            &req.bank_name,
            &req.account_holder_name,
            &req.account_number,
            &req.settlement_id,
            &req.upload_slot_id,
        )?;
        let c = finance::create_account(&deps(&state), &principal, partner_id, input).await?;
        SettlementAccountCreatedDto::new(c.id, c.created_at).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// URL unduh dokumen kepemilikan rekening (Keuangan atau Verifikator). E-05 dicatat sebelum URL terbit.
#[utoipa::path(
    post,
    path = "/backoffice/v1/settlement-accounts/{settlement_account_id}/document-download-url",
    tag = "partner-finance",
    operation_id = "settlement_account_document_download_url",
    security(("bearer" = [])),
    params(("settlement_account_id" = String, Path, description = "ID rekening (UUID).")),
    responses(
        (status = 200, description = "URL unduh berumur pendek.", body = PartnerDocumentUrlEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekening atau berkas tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn document_download(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
) -> Response {
    let r = async {
        let id = path_id(&raw)?;
        let t = finance::document_download_url(&deps(&state), &principal, id).await?;
        PartnerDocumentUrlDto::from_ticket(t).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Keputusan Verifikator atas rekening Menunggu persetujuan (US-1923 AC2-AC4). Persetujuan menggantikan rekening Aktif
/// sebelumnya; E-10.
#[utoipa::path(
    post,
    path = "/backoffice/v1/settlement-accounts/{settlement_account_id}/decision",
    tag = "partner-finance",
    operation_id = "settlement_account_decide",
    security(("bearer" = [])),
    params(("settlement_account_id" = String, Path, description = "ID rekening (UUID).")),
    request_body(content = SettlementDecisionRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Keputusan tersimpan.", body = SettlementDecisionResultEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekening tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: rekening sudah diputuskan. 3154: pemasuk rekening tidak dapat memutuskan. 3158: ID settlement sudah dipakai rekanan lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (centang verifikasi DOKU, kode alasan, alasan nama berbeda).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn decide_account(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<SettlementDecisionRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let id = path_id(&raw)?;
        let decision = match req.decision {
            SettlementDecisionDto::Approve => AccountDecision::Approve {
                gateway_verified_checked: req.gateway_verified_checked,
            },
            SettlementDecisionDto::Reject => AccountDecision::Reject {
                reason: req.reason_code.map(|r| match r {
                    SettlementRejectReasonDto::GatewayNotVerified => {
                        RejectReason::GatewayNotVerified
                    }
                    SettlementRejectReasonDto::DataMismatch => RejectReason::DataMismatch,
                    SettlementRejectReasonDto::DocumentInvalid => RejectReason::DocumentInvalid,
                    SettlementRejectReasonDto::Other => RejectReason::Other,
                }),
            },
        };
        let (decision, reason) = decision_input(decision, req.holder_mismatch_reason.as_deref())?;
        let status = finance::decide_account(
            state.pool(),
            state.clock(),
            &principal,
            id,
            decision,
            reason,
        )
        .await?;
        Ok::<_, CatalogError>(SettlementDecisionResultDto::new(id, status))
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Menandai perjanjian korporat klinik berlaku atau tidak (KEPUTUSAN-1641), berlaku-mulai; E-14.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/corporate-agreements",
    tag = "partner-finance",
    operation_id = "partner_corporate_agreement_set",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = CorporateAgreementRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Penanda tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan isian lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_agreement(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<CorporateAgreementRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_agreement(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            req.in_effect,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengatur margin rekanan (US-809 AC1, AC4), berlaku-mulai (segera atau tanggal mendatang); riwayat tetap; E-14.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/margin-rules",
    tag = "partner-finance",
    operation_id = "margin_rule_set",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = MarginRuleRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Margin tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku sama dengan margin lain rekanan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (nilai di luar batas, nilai tidak sesuai jenis, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_margin_rule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<MarginRuleRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let margin = margin_input(req.margin_type.code(), req.percent_bp, req.fixed_idr)?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_margin_rule(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            margin,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengatur biaya rekanan klinik atau lab (US-810 AC1), berlaku-mulai (segera atau tanggal mendatang); riwayat tetap;
/// E-14. Perhitungan tagihan bulanan (AC2) belum tersedia.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/partner-fee-rules",
    tag = "partner-finance",
    operation_id = "partner_fee_rule_set",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan klinik atau lab (UUID).")),
    request_body(content = PartnerFeeRuleRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Biaya rekanan tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku sama dengan biaya rekanan lain rekanan ini.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (rekanan bukan klinik atau lab, nominal di luar batas atau tidak sesuai jenis, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_partner_fee_rule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<PartnerFeeRuleRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let fee = partner_fee_input(req.fee_type.code(), req.amount_idr)?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_partner_fee_rule(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            fee,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Riwayat margin rekanan (US-809 AC1, TD-655): baris mendatang, berlaku, dan tergantikan; terbaru dulu, berpaginasi
/// cursor. Baris yang dibatalkan tidak termasuk. Keadaan baris menurut jam server database.
#[utoipa::path(
    get,
    path = "/backoffice/v1/partners/{partner_id}/margin-rules",
    tag = "partner-finance",
    operation_id = "margin_rule_history",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID)."), HistoryPageParams),
    responses(
        (status = 200, description = "Satu halaman riwayat margin.", body = MarginRuleListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn margin_rule_history(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    params: Result<Query<HistoryPageParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let partner_id = path_id(&raw)?;
        let p = finance::margin_history(
            state.pool(),
            &principal,
            partner_id,
            q.cursor.as_deref(),
            q.limit,
        )
        .await?;
        history_page(p, MarginRuleDto::from_history)
    }
    .await;
    match r {
        Ok((items, meta)) => page(cid, items, meta),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membatalkan margin mendatang yang belum berlaku (TD-674, DD §0.8 butir 2): hapus lunak dengan alasan; E-14 memuat
/// nilai yang dibatalkan. Margin yang sudah berlaku tidak dapat dibatalkan (AB-17); gantikan dengan margin baru.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/margin-rules/{margin_rule_id}/cancel",
    tag = "partner-finance",
    operation_id = "margin_rule_cancel",
    security(("bearer" = [])),
    params(
        ("partner_id" = String, Path, description = "ID rekanan (UUID)."),
        ("margin_rule_id" = String, Path, description = "ID baris margin (UUID).")
    ),
    request_body(content = EffectiveCancelRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Margin mendatang dibatalkan.", body = EffectiveCancelledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: rekanan atau baris margin tidak ada (atau milik rekanan lain).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: margin sudah berlaku atau sudah dibatalkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_margin_rule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_partner, raw_rule)): Path<(String, String)>,
    body: Result<Json<EffectiveCancelRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw_partner)?;
        let rule_id = path_id(&raw_rule)?;
        let reason = cancel_reason_input(&req.reason)?;
        finance::cancel_margin_rule(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            rule_id,
            reason,
        )
        .await
    }
    .await;
    match r {
        Ok(()) => ok(cid, EffectiveCancelledDto { cancelled: true }),
        Err(e) => fail(&state, cid, e),
    }
}

/// Riwayat biaya rekanan klinik atau lab (US-810 AC1, TD-655): terbaru dulu, berpaginasi cursor; baris yang dibatalkan
/// tidak termasuk. Rekanan selain klinik dan lab selalu kosong.
#[utoipa::path(
    get,
    path = "/backoffice/v1/partners/{partner_id}/partner-fee-rules",
    tag = "partner-finance",
    operation_id = "partner_fee_rule_history",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID)."), HistoryPageParams),
    responses(
        (status = 200, description = "Satu halaman riwayat biaya rekanan.", body = PartnerFeeRuleListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan atau Verifikator.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn partner_fee_rule_history(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    params: Result<Query<HistoryPageParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let partner_id = path_id(&raw)?;
        let p = finance::partner_fee_history(
            state.pool(),
            &principal,
            partner_id,
            q.cursor.as_deref(),
            q.limit,
        )
        .await?;
        history_page(p, PartnerFeeRuleDto::from_history)
    }
    .await;
    match r {
        Ok((items, meta)) => page(cid, items, meta),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membatalkan biaya rekanan mendatang yang belum berlaku (TD-674, US-810 AC1, DD §0.8 butir 2); E-14 memuat nilai yang
/// dibatalkan. Biaya yang sudah berlaku tidak dapat dibatalkan; gantikan dengan biaya baru.
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/partner-fee-rules/{partner_fee_rule_id}/cancel",
    tag = "partner-finance",
    operation_id = "partner_fee_rule_cancel",
    security(("bearer" = [])),
    params(
        ("partner_id" = String, Path, description = "ID rekanan klinik atau lab (UUID)."),
        ("partner_fee_rule_id" = String, Path, description = "ID baris biaya rekanan (UUID).")
    ),
    request_body(content = EffectiveCancelRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Biaya rekanan mendatang dibatalkan.", body = EffectiveCancelledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: rekanan atau baris biaya rekanan tidak ada (atau milik rekanan lain).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: biaya rekanan sudah berlaku atau sudah dibatalkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_partner_fee_rule(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path((raw_partner, raw_rule)): Path<(String, String)>,
    body: Result<Json<EffectiveCancelRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw_partner)?;
        let rule_id = path_id(&raw_rule)?;
        let reason = cancel_reason_input(&req.reason)?;
        finance::cancel_partner_fee_rule(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            rule_id,
            reason,
        )
        .await
    }
    .await;
    match r {
        Ok(()) => ok(cid, EffectiveCancelledDto { cancelled: true }),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengisi profil pajak klinik (US-1926 AC1), berlaku-mulai; E-14 (NPWP 4 digit terakhir).
#[utoipa::path(
    post,
    path = "/backoffice/v1/partners/{partner_id}/tax-profiles",
    tag = "partner-finance",
    operation_id = "partner_tax_profile_set",
    security(("bearer" = [])),
    params(("partner_id" = String, Path, description = "ID rekanan (UUID).")),
    request_body(content = TaxProfileRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Profil pajak tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "Rekanan tidak ditemukan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan isian lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (NPWP, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_partner_tax_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<TaxProfileRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let partner_id = path_id(&raw)?;
        let npwp = tax_profile_input(req.is_pkp, req.npwp.as_deref())?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_partner_tax_profile(
            state.pool(),
            state.clock(),
            &principal,
            partner_id,
            req.is_pkp,
            npwp,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Pengaturan pajak Ruang Sehat: profil pajak, perlakuan PPN jenis biaya, dan tarif PPN berlaku (hanya baca).
#[utoipa::path(
    get,
    path = "/backoffice/v1/tax-settings",
    tag = "partner-finance",
    operation_id = "tax_settings_get",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Pengaturan pajak.", body = TaxSettingsEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn tax_settings(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let v = finance::tax_settings(state.pool(), &principal).await?;
        TaxSettingsDto::from_view(v).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => ok(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengisi profil pajak Ruang Sehat (US-1926 AC1), berlaku-mulai; E-14 (NPWP 4 digit terakhir).
#[utoipa::path(
    post,
    path = "/backoffice/v1/platform-tax-profiles",
    tag = "partner-finance",
    operation_id = "platform_tax_profile_set",
    security(("bearer" = [])),
    request_body(content = TaxProfileRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Profil pajak tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan isian lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (NPWP, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_platform_tax_profile(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<TaxProfileRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let npwp = tax_profile_input(req.is_pkp, req.npwp.as_deref())?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_platform_tax_profile(
            state.pool(),
            state.clock(),
            &principal,
            req.is_pkp,
            npwp,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengisi perlakuan PPN satu jenis biaya (biaya platform atau biaya layanan pembayaran; US-1926 AC1); E-14.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-fee-tax-treatments",
    tag = "partner-finance",
    operation_id = "corporate_fee_tax_treatment_set",
    security(("bearer" = [])),
    request_body(content = FeeTreatmentRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Perlakuan tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan isian lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_fee_treatment(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<FeeTreatmentRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let kind = match req.fee_kind {
            FeeKindDto::PlatformFee => FeeKind::PlatformFee,
            FeeKindDto::PaymentFee => FeeKind::PaymentFee,
        };
        let treatment: TaxTreatment = req.tax_treatment;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s = finance::set_fee_treatment(
            state.pool(),
            state.clock(),
            &principal,
            kind,
            treatment,
            from,
        )
        .await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Mengatur tarif PPN PB-21 (US-812 AC4, CR-013): berlaku segera atau pada tanggal mendatang; riwayat tetap; E-14.
/// Tarif 0% wajib `confirm_zero_rate`. Pesanan yang harganya sudah terkunci memakai tarif saat dikunci (AB-17).
#[utoipa::path(
    post,
    path = "/backoffice/v1/tax-rates",
    tag = "partner-finance",
    operation_id = "tax_rate_set",
    security(("bearer" = [])),
    request_body(content = TaxRateRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tarif tersimpan.", body = EffectiveSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku sama dengan tarif lain.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Isian tidak valid (tarif di luar 0-100%, tarif 0% tanpa konfirmasi, tanggal lampau atau tanpa offset).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_tax_rate(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<TaxRateRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let rate_bp = tax_rate_input(req.rate_bp, req.confirm_zero_rate)?;
        let from = effective_from_input(req.effective_from.as_deref(), state.clock().now())?;
        let s =
            finance::set_tax_rate(state.pool(), state.clock(), &principal, rate_bp, from).await?;
        EffectiveSavedDto::from_saved(s).map_err(dto_error)
    }
    .await;
    match r {
        Ok(d) => created(cid, d),
        Err(e) => fail(&state, cid, e),
    }
}

/// Riwayat tarif PPN PB-21 (US-812 AC4): baris mendatang, berlaku, dan tergantikan; terbaru dulu, berpaginasi cursor.
/// Baris yang dibatalkan tidak termasuk. Keadaan baris menurut jam server database.
#[utoipa::path(
    get,
    path = "/backoffice/v1/tax-rates",
    tag = "partner-finance",
    operation_id = "tax_rate_history",
    security(("bearer" = [])),
    params(HistoryPageParams),
    responses(
        (status = 200, description = "Satu halaman riwayat tarif PPN.", body = TaxRateListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "Parameter tidak valid (cursor atau jumlah item).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn tax_rate_history(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    params: Result<Query<HistoryPageParams>, QueryRejection>,
) -> Response {
    let r = async {
        let Query(q) = params.map_err(|_| query_error())?;
        let p = finance::tax_rate_history(state.pool(), &principal, q.cursor.as_deref(), q.limit)
            .await?;
        history_page(p, TaxRateDto::from_history)
    }
    .await;
    match r {
        Ok((items, meta)) => page(cid, items, meta),
        Err(e) => fail(&state, cid, e),
    }
}

/// Membatalkan tarif PPN mendatang yang belum berlaku (US-812 AC4, DD §0.8 butir 2): hapus lunak satu arah dengan
/// alasan; E-14 memuat tarif yang dibatalkan. Tarif yang sudah berlaku tidak dapat dibatalkan (AB-17); gantikan dengan
/// tarif baru.
#[utoipa::path(
    post,
    path = "/backoffice/v1/tax-rates/{tax_rate_id}/cancel",
    tag = "partner-finance",
    operation_id = "tax_rate_cancel",
    security(("bearer" = [])),
    params(("tax_rate_id" = String, Path, description = "ID baris tarif PPN (UUID).")),
    request_body(content = EffectiveCancelRequest, content_type = "application/json"),
    responses(
        (status = 200, description = "Tarif mendatang dibatalkan.", body = EffectiveCancelledEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: baris tarif tidak ada.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: tarif sudah berlaku atau sudah dibatalkan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: alasan kosong atau lebih dari 500 karakter.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn cancel_tax_rate(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    Path(raw): Path<String>,
    body: Result<Json<EffectiveCancelRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let r = async {
        let rate_id = path_id(&raw)?;
        let reason = cancel_reason_input(&req.reason)?;
        finance::cancel_tax_rate(state.pool(), state.clock(), &principal, rate_id, reason).await
    }
    .await;
    match r {
        Ok(()) => ok(cid, EffectiveCancelledDto { cancelled: true }),
        Err(e) => fail(&state, cid, e),
    }
}
