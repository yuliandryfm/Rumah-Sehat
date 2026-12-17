//! Handler dan DTO Back Office tarif biaya layanan pembayaran segmen korporat (CR-057 Paket 1C, US-1927) dan segmen
//! pasien (TD-749(g), AB-12, KEPUTUSAN-1802). Hanya Keuangan (`policy::payment_method_fees`); sub-peran lain `403`,
//! realm lain `401`. Respons `no-store` (data keuangan). Permintaan menolak field tidak dikenal; semua nilai biaya per
//! invoice atau pesanan dihitung server (ADR-036 butir 12). Dua jalur terpisah per segmen agar pembebanan yang sah
//! untuk segmen itu terlihat di kontrak (`payer` hanya korporat, `patient` hanya pasien).

use super::error::FeeSettingError;
use super::fee::{ChargedTo, FeeFormula, FeeInput, FeeSegment, MethodFee, fee_terms};
use super::fee_service::{self as service, FeeSaved};
use super::policy;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use authz::{PolicyRouter, Principal};
use axum::Extension;
use axum::extract::rejection::JsonRejection;
use axum::extract::{Json, State};
use axum::http::HeaderValue;
use axum::http::header::CACHE_CONTROL;
use axum::response::{IntoResponse, Response};
use envelope::{FieldError, Success};
use foundation::CorrelationId;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;
use utoipa_axum::routes;

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .routes(
            policy::payment_method_fees(),
            routes!(list_corporate_fees, set_corporate_fee),
        )
        .routes(
            policy::payment_method_fees(),
            routes!(list_patient_fees, set_patient_fee),
        )
}

// ---------------------------------------------------------------- DTO

/// Jenis tarif (DD A6.4 `fee_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentFeeTypeDto {
    /// Tanpa biaya.
    None,
    /// Nominal tetap per transaksi (`fixed_idr`).
    Fixed,
    /// Persen dari dasar (`percent_bp`): total invoice (korporat) atau harga layanan (pasien).
    Percent,
    /// Nominal tetap ditambah persen.
    FixedPlusPercent,
}

impl PaymentFeeTypeDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Fixed => "fixed",
            Self::Percent => "percent",
            Self::FixedPlusPercent => "fixed_plus_percent",
        }
    }

    const fn from_formula(f: FeeFormula) -> Self {
        match f {
            FeeFormula::None => Self::None,
            FeeFormula::Fixed { .. } => Self::Fixed,
            FeeFormula::Percent { .. } => Self::Percent,
            FeeFormula::FixedPlusPercent { .. } => Self::FixedPlusPercent,
        }
    }
}

/// Pihak yang menanggung biaya metode di segmen korporat: `payer` = ditambahkan ke tagihan HR (non-QRIS),
/// `partner_share` = dipotong dari bagian klinik (hanya QRIS, US-1927 AC2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateChargedToDto {
    /// HR (pembayar invoice).
    Payer,
    /// Bagian klinik.
    PartnerShare,
}

impl CorporateChargedToDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Payer => "payer",
            Self::PartnerShare => "partner_share",
        }
    }
}

/// Pihak yang menanggung biaya metode di segmen pasien (AB-12, KEPUTUSAN-1802): `patient` = ditambahkan ke total
/// yang dibayar pasien (non-QRIS), `partner_share` = dipotong dari bagian rekanan (hanya QRIS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientChargedToDto {
    /// Pasien (ditambahkan ke total).
    Patient,
    /// Bagian rekanan (MDR QRIS).
    PartnerShare,
}

impl PatientChargedToDto {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::PartnerShare => "partner_share",
        }
    }
}

/// Tarif baru satu metode segmen pasien (TD-749(g), AB-12).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientPaymentMethodFeeRequest {
    /// Kode metode DOKU Checkout (huruf besar, angka, garis bawah), misalnya `QRIS` atau `VIRTUAL_ACCOUNT_BCA`.
    #[schema(example = "VIRTUAL_ACCOUNT_BCA", max_length = 64)]
    method_code: String,
    /// Nama metode yang tampil ke pasien.
    #[schema(example = "Virtual account BCA", max_length = 100)]
    display_name: String,
    fee_type: PaymentFeeTypeDto,
    /// Rupiah per transaksi; wajib untuk `fixed` dan `fixed_plus_percent`, selain itu harus kosong.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 999_999_999_999_i64)]
    fixed_idr: Option<i64>,
    /// Basis poin (100 = 1%) dari harga layanan; wajib untuk `percent` dan `fixed_plus_percent`, selain itu kosong.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 10000)]
    percent_bp: Option<i32>,
    charged_to: PatientChargedToDto,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    effective_from: Option<String>,
}

/// Satu tarif segmen pasien (berlaku atau mendatang).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPaymentMethodFeeDto {
    payment_method_fee_id: String,
    method_code: String,
    display_name: String,
    fee_type: PaymentFeeTypeDto,
    /// Kosong bila jenis tarif tanpa komponen tetap.
    fixed_idr: Option<i64>,
    /// Kosong bila jenis tarif tanpa komponen persen.
    percent_bp: Option<i32>,
    charged_to: PatientChargedToDto,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl PatientPaymentMethodFeeDto {
    fn from_fee(f: MethodFee) -> Result<Option<Self>, time::error::Format> {
        let charged_to = match f.charged_to {
            ChargedTo::Patient => PatientChargedToDto::Patient,
            ChargedTo::PartnerShare => PatientChargedToDto::PartnerShare,
            // Segmen pasien tidak pernah `payer` (CHECK); baris seperti itu tidak ditampilkan.
            ChargedTo::Payer => return Ok(None),
        };
        let (_, fixed_idr, percent_bp) = f.formula.parts();
        Ok(Some(Self {
            payment_method_fee_id: f.id.hyphenated().to_string(),
            method_code: f.method_code,
            display_name: f.display_name,
            fee_type: PaymentFeeTypeDto::from_formula(f.formula),
            fixed_idr,
            percent_bp,
            charged_to,
            effective_from: f.effective_from.format(&Rfc3339)?,
        }))
    }
}

/// Tarif baru satu metode segmen korporat (US-1927 AC1).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporatePaymentMethodFeeRequest {
    /// Kode metode DOKU Checkout: `QRIS`, `CREDIT_CARD`, atau `VIRTUAL_ACCOUNT_<BANK>`.
    #[schema(example = "VIRTUAL_ACCOUNT_BCA", max_length = 64)]
    method_code: String,
    /// Nama metode yang tampil ke HR.
    #[schema(example = "Virtual account BCA", max_length = 100)]
    display_name: String,
    fee_type: PaymentFeeTypeDto,
    /// Rupiah per transaksi; wajib untuk `fixed` dan `fixed_plus_percent`, selain itu harus kosong.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 999_999_999_999_i64)]
    fixed_idr: Option<i64>,
    /// Basis poin (100 = 1%) dari total invoice; wajib untuk `percent` dan `fixed_plus_percent`, selain itu kosong.
    #[serde(default)]
    #[schema(minimum = 0, maximum = 10000)]
    percent_bp: Option<i32>,
    charged_to: CorporateChargedToDto,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    effective_from: Option<String>,
}

/// Satu tarif segmen korporat (berlaku atau mendatang).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentMethodFeeDto {
    payment_method_fee_id: String,
    method_code: String,
    display_name: String,
    fee_type: PaymentFeeTypeDto,
    /// Kosong bila jenis tarif tanpa komponen tetap.
    fixed_idr: Option<i64>,
    /// Kosong bila jenis tarif tanpa komponen persen.
    percent_bp: Option<i32>,
    charged_to: CorporateChargedToDto,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl PaymentMethodFeeDto {
    fn from_fee(f: MethodFee) -> Result<Option<Self>, time::error::Format> {
        let charged_to = match f.charged_to {
            ChargedTo::Payer => CorporateChargedToDto::Payer,
            ChargedTo::PartnerShare => CorporateChargedToDto::PartnerShare,
            // Segmen korporat tidak pernah `patient` (CHECK); baris seperti itu tidak ditampilkan.
            ChargedTo::Patient => return Ok(None),
        };
        let (_, fixed_idr, percent_bp) = f.formula.parts();
        Ok(Some(Self {
            payment_method_fee_id: f.id.hyphenated().to_string(),
            method_code: f.method_code,
            display_name: f.display_name,
            fee_type: PaymentFeeTypeDto::from_formula(f.formula),
            fixed_idr,
            percent_bp,
            charged_to,
            effective_from: f.effective_from.format(&Rfc3339)?,
        }))
    }
}

/// Tarif yang baru disimpan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentMethodFeeSavedDto {
    payment_method_fee_id: String,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl PaymentMethodFeeSavedDto {
    fn from_saved(s: FeeSaved) -> Result<Self, time::error::Format> {
        Ok(Self {
            payment_method_fee_id: s.id.hyphenated().to_string(),
            effective_from: s.effective_from.format(&Rfc3339)?,
        })
    }
}

envelope_schema!(
    /// Respons daftar tarif biaya layanan pembayaran korporat.
    PaymentMethodFeeListEnvelope {
        items: PaymentMethodFeeDto,
        PaymentMethodFeeList
    }
);
envelope_schema!(
    /// Respons daftar tarif biaya layanan pembayaran segmen pasien.
    PatientPaymentMethodFeeListEnvelope {
        items: PatientPaymentMethodFeeDto,
        PatientPaymentMethodFeeList
    }
);
envelope_schema!(
    /// Respons tarif yang baru disimpan.
    PaymentMethodFeeSavedEnvelope {
        data: PaymentMethodFeeSavedDto,
        created
    }
);

// ---------------------------------------------------------------- pembantu

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: FeeSettingError) -> Response {
    if let FeeSettingError::Internal(what) = &e {
        tracing::error!(error = *what, "payment_fee_request_failed");
    }
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

fn body_error(e: &JsonRejection) -> FeeSettingError {
    match e {
        e if crate::http_support::json_body_too_large(e) => FeeSettingError::PayloadTooLarge,
        JsonRejection::MissingJsonContentType(_) => FeeSettingError::UnsupportedMediaType,
        JsonRejection::JsonDataError(_) => FeeSettingError::Validation(vec![FieldError::new(
            "$",
            "invalid_format",
            "Isian tidak lengkap, bertipe salah, atau tidak dikenal",
        )]),
        _ => FeeSettingError::BadRequest,
    }
}

fn dto_error(_: time::error::Format) -> FeeSettingError {
    FeeSettingError::Internal("timestamp_format")
}

/// Waktu mulai berlaku: kosong = segera; diisi wajib setelah sekarang (tanpa tanggal lampau, pola US-1926 AC1).
pub(super) fn effective_from_input(
    raw: Option<&str>,
    now: OffsetDateTime,
) -> Result<Option<OffsetDateTime>, FeeSettingError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let t = OffsetDateTime::parse(raw, &Rfc3339).map_err(|_| {
        FeeSettingError::Validation(vec![FieldError::new(
            "effective_from",
            "invalid_format",
            "Tanggal mulai berlaku tidak valid",
        )])
    })?;
    if t <= now {
        return Err(FeeSettingError::Validation(vec![FieldError::new(
            "effective_from",
            "not_in_future",
            "Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera",
        )]));
    }
    Ok(Some(t))
}

const READ_401: &str = "Belum login, token tidak sah, atau akun nonaktif.";

/// Validasi isian untuk segmen, waktu berlaku, lalu simpan (bersama kedua segmen).
async fn save(
    state: &AppState,
    principal: &Principal,
    segment: FeeSegment,
    input: FeeInput<'_>,
    effective_from: Option<&str>,
) -> Result<PaymentMethodFeeSavedDto, FeeSettingError> {
    let terms = fee_terms(segment, input).map_err(FeeSettingError::Validation)?;
    let from = effective_from_input(effective_from, state.clock().now())?;
    let s = service::set_fee(state.pool(), state.clock(), principal, segment, terms, from).await?;
    PaymentMethodFeeSavedDto::from_saved(s).map_err(dto_error)
}

// ---------------------------------------------------------------- handler

/// Tarif biaya layanan pembayaran segmen korporat yang berlaku dan yang mendatang, per metode (US-1927). Metode tanpa
/// tarif berlaku tidak ditawarkan ke HR (AC3).
#[utoipa::path(
    get,
    path = "/backoffice/v1/corporate-payment-method-fees",
    tag = "payment-fee",
    operation_id = "corporate_payment_method_fees_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Tarif berlaku dan mendatang.", body = PaymentMethodFeeListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_corporate_fees(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let fees = service::fees(state.pool(), &principal, FeeSegment::Corporate).await?;
        let mut out = Vec::with_capacity(fees.len());
        for f in fees {
            if let Some(d) = PaymentMethodFeeDto::from_fee(f).map_err(dto_error)? {
                out.push(d);
            }
        }
        Ok::<_, FeeSettingError>(out)
    }
    .await;
    match r {
        Ok(items) => {
            no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyimpan tarif satu metode segmen korporat, berlaku segera atau tanggal mendatang (US-1927 AC1); E-14 dengan nilai
/// lama dan baru. QRIS hanya dapat dibebankan ke bagian klinik (AC2, `1001`); metode non-QRIS ke pembayar.
#[utoipa::path(
    post,
    path = "/backoffice/v1/corporate-payment-method-fees",
    tag = "payment-fee",
    operation_id = "corporate_payment_method_fee_set",
    security(("bearer" = [])),
    request_body(content = CorporatePaymentMethodFeeRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tarif tersimpan.", body = PaymentMethodFeeSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan tarif lain untuk metode yang sama.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (kode metode, komponen tarif, QRIS dibebankan ke pembayar, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_corporate_fee(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<CorporatePaymentMethodFeeRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = FeeInput {
        method_code: &req.method_code,
        display_name: &req.display_name,
        fee_type: req.fee_type.as_str(),
        fixed_idr: req.fixed_idr,
        percent_bp: req.percent_bp,
        charged_to: req.charged_to.as_str(),
    };
    let r = save(
        &state,
        &principal,
        FeeSegment::Corporate,
        input,
        req.effective_from.as_deref(),
    )
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

/// Tarif biaya layanan pembayaran segmen pasien yang berlaku dan yang mendatang, per metode (TD-749(g), AB-12). Metode
/// tanpa tarif berlaku tidak ditawarkan ke pasien (KEPUTUSAN-1802).
#[utoipa::path(
    get,
    path = "/backoffice/v1/patient-payment-method-fees",
    tag = "payment-fee",
    operation_id = "patient_payment_method_fees_list",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "Tarif berlaku dan mendatang.", body = PatientPaymentMethodFeeListEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn list_patient_fees(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
) -> Response {
    let r = async {
        let fees = service::fees(state.pool(), &principal, FeeSegment::Patient).await?;
        let mut out = Vec::with_capacity(fees.len());
        for f in fees {
            if let Some(d) = PatientPaymentMethodFeeDto::from_fee(f).map_err(dto_error)? {
                out.push(d);
            }
        }
        Ok::<_, FeeSettingError>(out)
    }
    .await;
    match r {
        Ok(items) => {
            no_store(ApiSuccess(Success::list(items).with_correlation_id(cid)).into_response())
        }
        Err(e) => fail(&state, cid, e),
    }
}

/// Menyimpan tarif satu metode segmen pasien, berlaku segera atau tanggal mendatang (TD-749(g)); E-14 dengan nilai lama
/// dan baru. QRIS hanya dapat dipotong dari bagian rekanan (pasien Rp0, AB-12 `[SRC-24]`); metode lain ditambahkan ke
/// total pasien (`1001` bila tidak sesuai). Pembayaran yang sudah dibuat tetap memakai tarif terkuncinya.
#[utoipa::path(
    post,
    path = "/backoffice/v1/patient-payment-method-fees",
    tag = "payment-fee",
    operation_id = "patient_payment_method_fee_set",
    security(("bearer" = [])),
    request_body(content = PatientPaymentMethodFeeRequest, content_type = "application/json"),
    responses(
        (status = 201, description = "Tarif tersimpan.", body = PaymentMethodFeeSavedEnvelope, content_type = "application/json"),
        (status = 400, description = "Badan permintaan tidak dapat dibaca.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = READ_401, body = ErrorEnvelope, content_type = "application/json"),
        (status = 403, description = "Bukan Keuangan.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3005: waktu berlaku bentrok dengan tarif lain untuk metode yang sama.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan permintaan terlalu besar.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 415, description = "1004: Content-Type bukan application/json.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 422, description = "1001: isian tidak valid (kode metode, komponen tarif, QRIS dibebankan ke pasien, metode lain dipotong dari bagian rekanan, tanggal lampau).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "Layanan tidak tersedia.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn set_patient_fee(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    principal: Principal,
    body: Result<Json<PatientPaymentMethodFeeRequest>, JsonRejection>,
) -> Response {
    let Json(req) = match body {
        Ok(b) => b,
        Err(e) => return fail(&state, cid, body_error(&e)),
    };
    let input = FeeInput {
        method_code: &req.method_code,
        display_name: &req.display_name,
        fee_type: req.fee_type.as_str(),
        fixed_idr: req.fixed_idr,
        percent_bp: req.percent_bp,
        charged_to: req.charged_to.as_str(),
    };
    let r = save(
        &state,
        &principal,
        FeeSegment::Patient,
        input,
        req.effective_from.as_deref(),
    )
    .await;
    match r {
        Ok(d) => no_store(ApiSuccess(Success::created(d).with_correlation_id(cid)).into_response()),
        Err(e) => fail(&state, cid, e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1927 AC1 (berlaku segera atau tanggal mendatang, tanpa tanggal lampau)
    #[test]
    fn effective_from_is_now_or_future_only() {
        let now = time::macros::datetime!(2026-12-10 05:00 UTC);
        assert!(effective_from_input(None, now).unwrap().is_none());
        assert!(effective_from_input(Some("  "), now).unwrap().is_none());
        assert!(
            effective_from_input(Some("2026-12-11T00:00:00+07:00"), now)
                .unwrap()
                .is_some()
        );
        for bad in ["2026-12-10T05:00:00Z", "2020-01-01T00:00:00Z", "2026-12-11"] {
            assert!(matches!(
                effective_from_input(Some(bad), now),
                Err(FeeSettingError::Validation(_))
            ));
        }
    }

    #[test]
    fn dto_codes_match_domain() {
        for f in [
            FeeFormula::None,
            FeeFormula::Fixed { fixed_idr: 1 },
            FeeFormula::Percent { percent_bp: 1 },
            FeeFormula::FixedPlusPercent {
                fixed_idr: 1,
                percent_bp: 1,
            },
        ] {
            assert_eq!(PaymentFeeTypeDto::from_formula(f).as_str(), f.parts().0);
        }
        assert_eq!(
            CorporateChargedToDto::Payer.as_str(),
            ChargedTo::Payer.as_str()
        );
        assert_eq!(
            CorporateChargedToDto::PartnerShare.as_str(),
            ChargedTo::PartnerShare.as_str()
        );
        assert_eq!(
            PatientChargedToDto::Patient.as_str(),
            ChargedTo::Patient.as_str()
        );
        assert_eq!(
            PatientChargedToDto::PartnerShare.as_str(),
            ChargedTo::PartnerShare.as_str()
        );
    }
}
