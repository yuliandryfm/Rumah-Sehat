//! Handler Back Office pengaturan keuangan rekanan dan pajak (CR-057 Paket 1, US-1923, US-1926, KEPUTUSAN-1641).
//! Kebijakan rute di `policy`: baca = Keuangan atau Verifikator; tulis rekening, perjanjian, dan profil pajak klinik =
//! Keuangan; keputusan rekening = Verifikator; pengaturan pajak Ruang Sehat = Keuangan. Sub-peran lain `403`
//! (tercatat middleware), realm lain `401`. Semua respons `no-store` (data keuangan dan pajak).

use super::domain::TaxTreatment;
use super::error::CatalogError;
use super::finance::{
    self, AccountDecision, FeeKind, FinanceDeps, RejectReason, account_input, decision_input,
    effective_from_input, margin_input, partner_fee_input, tax_profile_input,
};
use super::finance_dto::{
    CorporateAgreementRequest, EffectiveSavedDto, EffectiveSavedEnvelope, FeeKindDto,
    FeeTreatmentRequest, MarginRuleRequest, PartnerDocumentSlotRequest, PartnerDocumentUrlDto,
    PartnerDocumentUrlEnvelope, PartnerFeeRuleRequest, PartnerFinanceDetailDto,
    PartnerFinanceDetailEnvelope, PartnerFinanceListEnvelope, PartnerFinanceSummaryDto,
    PartnerUploadSlotDto, PartnerUploadSlotEnvelope, SettlementAccountCreateRequest,
    SettlementAccountCreatedDto, SettlementAccountCreatedEnvelope, SettlementDecisionDto,
    SettlementDecisionRequest, SettlementDecisionResultDto, SettlementDecisionResultEnvelope,
    SettlementRejectReasonDto, TaxProfileRequest, TaxSettingsDto, TaxSettingsEnvelope,
};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::ErrorEnvelope;
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, Path, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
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
        .routes(
            policy::partner_finance_write(),
            routes!(set_partner_fee_rule),
        )
        .routes(
            policy::partner_finance_write(),
            routes!(set_partner_tax_profile),
        )
        .routes(policy::tax_settings(), routes!(tax_settings))
        .routes(policy::tax_settings(), routes!(set_platform_tax_profile))
        .routes(policy::tax_settings(), routes!(set_fee_treatment))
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
        PartnerFinanceDetailDto::from_view(v, principal.account_id(), state.clock().now())
            .map_err(dto_error)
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
