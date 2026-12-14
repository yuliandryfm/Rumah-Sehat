//! DTO pengaturan keuangan rekanan dan pajak Back Office (CR-057 Paket 1). Nomor rekening hanya 4 digit terakhir;
//! NPWP yang tersimpan hanya 4 digit terakhir (data Terbatas DD A22). Permintaan menolak field tidak dikenal.

use super::domain::TaxTreatment;
use super::finance::{EffectiveSaved, PartnerFinance, TaxSettings};
use super::finance_repo::{
    AgreementRow, BankAccountRow, FeeTreatmentRow, MarginRuleHistoryRow, MarginRuleRow,
    PartnerFeeRuleHistoryRow, PartnerFeeRuleRow, PartnerFinanceRow, TaxProfileRow,
    TaxRateHistoryRow,
};
use crate::modules::platform::api::{DownloadTicket, UploadInstruction, UploadTicket};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

pub(super) type DtoError = time::error::Format;

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339)
}

fn opt_ts(t: Option<OffsetDateTime>) -> Result<Option<String>, DtoError> {
    t.map(ts).transpose()
}

fn id(u: foundation::Uuid) -> String {
    u.hyphenated().to_string()
}

// ---------------------------------------------------------------- permintaan

/// Rekening settlement baru (US-1923 AC1). Nomor rekening tidak pernah dikembalikan; hanya 4 digit terakhir.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SettlementAccountCreateRequest {
    #[schema(example = "Bank Contoh", max_length = 100)]
    pub(super) bank_name: String,
    #[schema(example = "PT Klinik Sehat Sentosa", max_length = 200)]
    pub(super) account_holder_name: String,
    /// 5-34 angka; spasi dan tanda hubung diabaikan.
    #[schema(example = "0001234567")]
    pub(super) account_number: String,
    /// ID settlement rekening di DOKU (`bank_account_settlement_id`).
    #[schema(example = "SETTLE-0001", max_length = 64)]
    pub(super) settlement_id: String,
    /// Slot unggah dokumen kepemilikan rekening yang berkasnya sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
}

// Nomor rekening tidak boleh tercetak di log (KEPUTUSAN-122).
impl fmt::Debug for SettlementAccountCreateRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SettlementAccountCreateRequest")
            .field("account_number", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// Keputusan Verifikator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettlementDecisionDto {
    Approve,
    Reject,
}

/// Alasan penolakan rekening (daftar tertutup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettlementRejectReasonDto {
    /// Status rekening di DOKU belum Verified.
    GatewayNotVerified,
    /// Data rekening tidak cocok dengan DOKU atau dokumen.
    DataMismatch,
    /// Dokumen kepemilikan tidak sah atau tidak terbaca.
    DocumentInvalid,
    /// Alasan lain.
    Other,
}

/// Keputusan atas rekening Menunggu persetujuan (US-1923 AC2-AC4).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SettlementDecisionRequest {
    pub(super) decision: SettlementDecisionDto,
    /// Wajib `true` untuk persetujuan: status rekening Verified di DOKU Back Office, 4 digit terakhir, dan nama pemilik
    /// sudah dicocokkan.
    #[serde(default)]
    pub(super) gateway_verified_checked: bool,
    /// Wajib saat menolak.
    #[serde(default)]
    pub(super) reason_code: Option<SettlementRejectReasonDto>,
    /// Wajib saat menyetujui rekening yang nama pemiliknya berbeda dari nama badan klinik (1-500 karakter).
    #[serde(default)]
    #[schema(max_length = 500)]
    pub(super) holder_mismatch_reason: Option<String>,
}

/// Penanda perjanjian korporat klinik (KEPUTUSAN-1641).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateAgreementRequest {
    pub(super) in_effect: bool,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

/// Jenis margin (US-809 AC1, DD A6.1 `margin_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum MarginTypeDto {
    /// Persentase dari harga rekanan.
    Percent,
    /// Nominal Rupiah per peserta.
    Fixed,
}

impl MarginTypeDto {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Fixed => "fixed",
        }
    }

    fn from_code(raw: &str) -> Option<Self> {
        match raw {
            "percent" => Some(Self::Percent),
            "fixed" => Some(Self::Fixed),
            _ => None,
        }
    }
}

/// Pengaturan margin rekanan (US-809 AC1). Isi tepat satu nilai sesuai jenisnya.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct MarginRuleRequest {
    pub(super) margin_type: MarginTypeDto,
    /// Persen dalam basis poin (0-10000 = 0-100%); hanya untuk `percent`.
    #[serde(default)]
    #[schema(example = 1500, minimum = 0, maximum = 10000)]
    pub(super) percent_bp: Option<i64>,
    /// Nominal Rupiah per peserta (0 atau lebih); hanya untuk `fixed`.
    #[serde(default)]
    #[schema(example = 25000, minimum = 0, maximum = 999_999_999_999_i64)]
    pub(super) fixed_idr: Option<i64>,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

/// Jenis biaya rekanan klinik dan lab (US-810 AC1, DD A6.2 `fee_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerFeeTypeDto {
    /// Tidak ada biaya rekanan.
    None,
    /// Langganan per bulan (Rupiah per bulan).
    MonthlySubscription,
    /// Per pendaftaran (Rupiah per pendaftaran).
    PerRegistration,
}

impl PartnerFeeTypeDto {
    pub(super) fn code(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::MonthlySubscription => "monthly_subscription",
            Self::PerRegistration => "per_registration",
        }
    }

    fn from_code(raw: &str) -> Option<Self> {
        match raw {
            "none" => Some(Self::None),
            "monthly_subscription" => Some(Self::MonthlySubscription),
            "per_registration" => Some(Self::PerRegistration),
            _ => None,
        }
    }
}

/// Pengaturan biaya rekanan klinik atau lab (US-810 AC1). `amount_idr` wajib untuk jenis berbayar dan dilarang untuk
/// `none`.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerFeeRuleRequest {
    pub(super) fee_type: PartnerFeeTypeDto,
    /// Rupiah per bulan (`monthly_subscription`) atau per pendaftaran (`per_registration`), 0 atau lebih.
    #[serde(default)]
    #[schema(example = 500000, minimum = 0, maximum = 999_999_999_999_i64)]
    pub(super) amount_idr: Option<i64>,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

/// Pengaturan tarif PPN PB-21 (US-812 AC4, CR-013): segera (tanpa `effective_from`) atau tanggal mendatang.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TaxRateRequest {
    /// Tarif dalam basis poin (0-10000 = 0-100%). Batas teknis; batas bisnis belum ditetapkan (sisa PT-28).
    #[schema(minimum = 0, maximum = 10000)]
    pub(super) rate_bp: i64,
    /// Wajib `true` bila `rate_bp` = 0 (konfirmasi eksplisit tarif 0%).
    #[serde(default)]
    pub(super) confirm_zero_rate: bool,
    /// Kosong = berlaku segera; diisi wajib RFC 3339 dengan offset dan setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

/// Pembatalan margin atau biaya rekanan mendatang yang belum berlaku (TD-674, DD §0.8 butir 2).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct EffectiveCancelRequest {
    /// Alasan pembatalan (1-500 karakter). Tidak dicatat isinya di audit (hanya nama field).
    #[schema(
        min_length = 1,
        max_length = 500,
        example = "Salah tanggal mulai berlaku"
    )]
    pub(super) reason: String,
}

/// Halaman riwayat margin atau biaya rekanan (TD-655).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct HistoryPageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(max_length = 80)]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Profil pajak (klinik atau Ruang Sehat; US-1926 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TaxProfileRequest {
    /// Pengusaha Kena Pajak.
    pub(super) is_pkp: bool,
    /// NPWP 16 angka; wajib bila PKP. Titik, tanda hubung, dan spasi diabaikan.
    #[serde(default)]
    #[schema(example = "0123456789012345")]
    pub(super) npwp: Option<String>,
    /// Kosong = berlaku segera; diisi wajib setelah sekarang.
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

impl fmt::Debug for TaxProfileRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaxProfileRequest")
            .field("is_pkp", &self.is_pkp)
            .field("npwp", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

/// Jenis biaya korporat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum FeeKindDto {
    /// Biaya platform Ruang Sehat (margin).
    PlatformFee,
    /// Biaya layanan pembayaran.
    PaymentFee,
}

/// Perlakuan PPN satu jenis biaya (US-1926 AC1).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct FeeTreatmentRequest {
    pub(super) fee_kind: FeeKindDto,
    pub(super) tax_treatment: TaxTreatment,
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(super) effective_from: Option<String>,
}

/// Slot unggah dokumen rekanan (kepemilikan rekening settlement atau izin usaha).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerDocumentSlotRequest {
    /// `image/jpeg`, `image/png`, atau `application/pdf` (isi diperiksa saat rekening atau pendaftaran rekanan disimpan).
    #[schema(example = "application/pdf")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte): maksimal 5.242.880 untuk foto dan 10.485.760 untuk PDF (NFR-SEC-08).
    #[schema(example = 204800, minimum = 1, maximum = 10485760)]
    pub(super) size_bytes: u64,
}

// ---------------------------------------------------------------- respons

/// Status persetujuan rekening.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SettlementStatusDto {
    PendingApproval,
    Active,
    Rejected,
    Superseded,
}

impl SettlementStatusDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "pending_approval" => Self::PendingApproval,
            "active" => Self::Active,
            "rejected" => Self::Rejected,
            "superseded" => Self::Superseded,
            _ => return None,
        })
    }
}

/// Satu rekanan di daftar keuangan rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerFinanceSummaryDto {
    partner_id: String,
    #[schema(example = "Klinik Sehat Sentosa")]
    display_name: String,
    #[schema(example = "PT Klinik Sehat Sentosa")]
    legal_name: String,
    #[schema(example = "clinic")]
    partner_type: String,
    city_name: String,
    #[schema(example = "active")]
    lifecycle_status: String,
    /// Rekening Aktif (bank dan 4 digit terakhir); kosong bila belum ada.
    active_bank_name: Option<String>,
    #[schema(example = "4567")]
    active_account_last4: Option<String>,
    has_pending_account: bool,
    /// Perjanjian korporat berlaku sekarang; kosong = belum pernah ditandai.
    agreement_in_effect: Option<bool>,
    /// Status PKP berlaku sekarang; kosong = profil pajak belum diisi.
    is_pkp: Option<bool>,
}

impl From<PartnerFinanceRow> for PartnerFinanceSummaryDto {
    fn from(r: PartnerFinanceRow) -> Self {
        Self {
            partner_id: id(r.id),
            display_name: r.display_name,
            legal_name: r.legal_name,
            partner_type: r.partner_type,
            city_name: r.city_name,
            lifecycle_status: r.lifecycle_status,
            active_bank_name: r.active_bank_name,
            active_account_last4: r.active_last4,
            has_pending_account: r.has_pending_account,
            agreement_in_effect: r.agreement_in_effect,
            is_pkp: r.is_pkp,
        }
    }
}

/// Satu rekening settlement (tanpa nomor lengkap).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SettlementAccountDto {
    settlement_account_id: String,
    status: SettlementStatusDto,
    bank_name: String,
    account_holder_name: String,
    #[schema(example = "4567")]
    account_last4: String,
    settlement_id: Option<String>,
    #[schema(format = DateTime)]
    entered_at: String,
    /// Pemanggil adalah pemasuk rekening ini (klien menyembunyikan keputusan; server tetap menolak `3154`).
    entered_by_me: bool,
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    reason_code: Option<SettlementRejectReasonDto>,
    holder_mismatch_reason: Option<String>,
}

fn reject_reason(v: &str) -> Option<SettlementRejectReasonDto> {
    Some(match v {
        "gateway_not_verified" => SettlementRejectReasonDto::GatewayNotVerified,
        "data_mismatch" => SettlementRejectReasonDto::DataMismatch,
        "document_invalid" => SettlementRejectReasonDto::DocumentInvalid,
        "other" => SettlementRejectReasonDto::Other,
        _ => return None,
    })
}

impl SettlementAccountDto {
    fn from_row(r: BankAccountRow, me: foundation::Uuid) -> Result<Self, DtoError> {
        Ok(Self {
            settlement_account_id: id(r.id),
            status: SettlementStatusDto::parse(&r.approval_status)
                .unwrap_or(SettlementStatusDto::Rejected),
            bank_name: r.bank_name,
            account_holder_name: r.account_holder_name,
            account_last4: r.account_number_last4,
            settlement_id: r.settlement_id,
            entered_at: ts(r.created_at)?,
            entered_by_me: r.created_by == me,
            decided_at: opt_ts(r.decided_at)?,
            reason_code: r.reason_code.as_deref().and_then(reject_reason),
            holder_mismatch_reason: r.holder_mismatch_reason,
        })
    }
}

/// Satu baris penanda perjanjian korporat (berlaku atau mendatang).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateAgreementDto {
    corporate_agreement_id: String,
    in_effect: bool,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl CorporateAgreementDto {
    fn from_row(r: AgreementRow) -> Result<Self, DtoError> {
        Ok(Self {
            corporate_agreement_id: id(r.id),
            in_effect: r.in_effect,
            effective_from: ts(r.effective_from)?,
        })
    }
}

/// Satu baris riwayat margin rekanan (US-809 AC1).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct MarginRuleDto {
    margin_rule_id: String,
    margin_type: MarginTypeDto,
    /// Basis poin bila `percent`.
    percent_bp: Option<i32>,
    /// Rupiah per peserta bila `fixed`.
    fixed_idr: Option<i64>,
    #[schema(format = DateTime)]
    effective_from: String,
    /// `scheduled` = belum berlaku; `in_effect` = berlaku sekarang; `superseded` = sudah tergantikan.
    state: MarginRuleStateDto,
}

/// Keadaan baris margin terhadap waktu server saat dibaca.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum MarginRuleStateDto {
    Scheduled,
    InEffect,
    Superseded,
}

fn rule_state(scheduled: bool, in_effect: bool) -> MarginRuleStateDto {
    if scheduled {
        MarginRuleStateDto::Scheduled
    } else if in_effect {
        MarginRuleStateDto::InEffect
    } else {
        MarginRuleStateDto::Superseded
    }
}

impl MarginRuleDto {
    /// Baris riwayat dengan keadaan menurut jam database. Jenis di luar CHECK database = data rusak (`None`, dilewati
    /// pemanggil, tidak ditebak).
    pub(super) fn from_history(r: MarginRuleHistoryRow) -> Option<Result<Self, DtoError>> {
        let margin_type = MarginTypeDto::from_code(&r.margin_type)?;
        Some(ts(r.effective_from).map(|effective_from| Self {
            margin_rule_id: id(r.id),
            margin_type,
            percent_bp: r.percent_bp,
            fixed_idr: r.fixed_idr,
            effective_from,
            state: rule_state(r.scheduled, r.in_effect),
        }))
    }

    /// Baris yang berlaku sekarang.
    fn from_current(r: MarginRuleRow) -> Option<Result<Self, DtoError>> {
        let margin_type = MarginTypeDto::from_code(&r.margin_type)?;
        Some(ts(r.effective_from).map(|effective_from| Self {
            margin_rule_id: id(r.id),
            margin_type,
            percent_bp: r.percent_bp,
            fixed_idr: r.fixed_idr,
            effective_from,
            state: MarginRuleStateDto::InEffect,
        }))
    }
}

/// Satu baris riwayat biaya rekanan (US-810 AC1).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerFeeRuleDto {
    partner_fee_rule_id: String,
    fee_type: PartnerFeeTypeDto,
    /// Rupiah per bulan atau per pendaftaran; kosong untuk `none`.
    amount_idr: Option<i64>,
    #[schema(format = DateTime)]
    effective_from: String,
    /// `scheduled` = belum berlaku; `in_effect` = berlaku sekarang; `superseded` = sudah tergantikan.
    state: MarginRuleStateDto,
}

impl PartnerFeeRuleDto {
    /// Baris riwayat dengan keadaan menurut jam database (aturan sama dengan [`MarginRuleDto::from_history`]).
    pub(super) fn from_history(r: PartnerFeeRuleHistoryRow) -> Option<Result<Self, DtoError>> {
        let fee_type = PartnerFeeTypeDto::from_code(&r.fee_type)?;
        Some(ts(r.effective_from).map(|effective_from| Self {
            partner_fee_rule_id: id(r.id),
            fee_type,
            amount_idr: r.amount_idr,
            effective_from,
            state: rule_state(r.scheduled, r.in_effect),
        }))
    }

    /// Baris yang berlaku sekarang.
    fn from_current(r: PartnerFeeRuleRow) -> Option<Result<Self, DtoError>> {
        let fee_type = PartnerFeeTypeDto::from_code(&r.fee_type)?;
        Some(ts(r.effective_from).map(|effective_from| Self {
            partner_fee_rule_id: id(r.id),
            fee_type,
            amount_idr: r.amount_idr,
            effective_from,
            state: MarginRuleStateDto::InEffect,
        }))
    }
}

/// Satu baris riwayat tarif PPN PB-21 (US-812 AC4).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TaxRateDto {
    tax_rate_id: String,
    #[schema(minimum = 0, maximum = 10000)]
    rate_bp: i32,
    #[schema(format = DateTime)]
    effective_from: String,
    /// `scheduled` = belum berlaku; `in_effect` = berlaku sekarang; `superseded` = sudah tergantikan.
    state: MarginRuleStateDto,
}

impl TaxRateDto {
    /// Baris riwayat dengan keadaan menurut jam database.
    pub(super) fn from_history(r: TaxRateHistoryRow) -> Option<Result<Self, DtoError>> {
        Some(ts(r.effective_from).map(|effective_from| Self {
            tax_rate_id: id(r.id),
            rate_bp: r.rate_bp,
            effective_from,
            state: rule_state(r.scheduled, r.in_effect),
        }))
    }
}

/// Satu baris profil pajak (berlaku atau mendatang). NPWP hanya 4 digit terakhir.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TaxProfileDto {
    tax_profile_id: String,
    is_pkp: bool,
    #[schema(example = "2345")]
    npwp_last4: Option<String>,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl TaxProfileDto {
    fn from_row(r: TaxProfileRow) -> Result<Self, DtoError> {
        Ok(Self {
            tax_profile_id: id(r.id),
            is_pkp: r.is_pkp,
            npwp_last4: r.npwp_last4,
            effective_from: ts(r.effective_from)?,
        })
    }
}

/// Halaman keuangan satu rekanan. Urutan tiap daftar: terbaru dulu; daftar berlaku-mulai memuat baris yang berlaku
/// sekarang dan baris mendatang.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerFinanceDetailDto {
    partner_id: String,
    display_name: String,
    /// Nama badan (acuan nama pemilik rekening dan penerbit invoice).
    legal_name: String,
    partner_type: String,
    lifecycle_status: String,
    settlement_accounts: Vec<SettlementAccountDto>,
    corporate_agreements: Vec<CorporateAgreementDto>,
    tax_profiles: Vec<TaxProfileDto>,
    /// Margin rekanan yang berlaku sekarang (US-809); `null` = belum ada, margin default dipakai. Riwayat lengkap:
    /// `GET .../margin-rules` (TD-655).
    current_margin_rule: Option<MarginRuleDto>,
    /// Margin default berlaku (basis poin, KEPUTUSAN-1311): dipakai bila tidak ada margin rekanan yang berlaku.
    default_margin_percent_bp: Option<i32>,
    /// Biaya rekanan yang berlaku sekarang (US-810); `null` = belum diatur (bukan "tidak ada biaya"). Hanya klinik dan
    /// lab yang dapat punya baris. Riwayat lengkap: `GET .../partner-fee-rules` (TD-655).
    current_partner_fee_rule: Option<PartnerFeeRuleDto>,
}

impl PartnerFinanceDetailDto {
    pub(super) fn from_view(v: PartnerFinance, me: foundation::Uuid) -> Result<Self, DtoError> {
        Ok(Self {
            partner_id: id(v.partner.id),
            display_name: v.partner.display_name,
            legal_name: v.partner.legal_name,
            partner_type: v.partner.partner_type,
            lifecycle_status: v.partner.lifecycle_status,
            settlement_accounts: v
                .accounts
                .into_iter()
                .map(|a| SettlementAccountDto::from_row(a, me))
                .collect::<Result<_, _>>()?,
            corporate_agreements: v
                .agreements
                .into_iter()
                .map(CorporateAgreementDto::from_row)
                .collect::<Result<_, _>>()?,
            tax_profiles: v
                .tax_profiles
                .into_iter()
                .map(TaxProfileDto::from_row)
                .collect::<Result<_, _>>()?,
            current_margin_rule: v
                .current_margin_rule
                .and_then(MarginRuleDto::from_current)
                .transpose()?,
            default_margin_percent_bp: v.default_margin_percent_bp,
            current_partner_fee_rule: v
                .current_partner_fee_rule
                .and_then(PartnerFeeRuleDto::from_current)
                .transpose()?,
        })
    }
}

/// Satu baris perlakuan PPN jenis biaya (berlaku atau mendatang).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FeeTreatmentDto {
    fee_treatment_id: String,
    fee_kind: FeeKindDto,
    tax_treatment: TaxTreatment,
    #[schema(format = DateTime)]
    effective_from: String,
}

/// Tarif PPN berlaku (ringkasan; pengaturan dan riwayat lewat `/backoffice/v1/tax-rates`, US-812 AC4).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TaxRateViewDto {
    #[schema(minimum = 0, maximum = 10000)]
    rate_bp: i32,
    #[schema(format = DateTime)]
    effective_from: String,
}

/// Pengaturan pajak Ruang Sehat. Daftar kosong = belum diisi (ringkasan pesanan korporat ditolak `3122`).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TaxSettingsDto {
    platform_tax_profiles: Vec<TaxProfileDto>,
    fee_treatments: Vec<FeeTreatmentDto>,
    /// Kosong = tarif PPN belum diatur.
    tax_rate: Option<TaxRateViewDto>,
}

impl TaxSettingsDto {
    pub(super) fn from_view(v: TaxSettings) -> Result<Self, DtoError> {
        let fee = |r: FeeTreatmentRow| -> Result<Option<FeeTreatmentDto>, DtoError> {
            let kind = match r.fee_kind.as_str() {
                "platform_fee" => FeeKindDto::PlatformFee,
                "payment_fee" => FeeKindDto::PaymentFee,
                _ => return Ok(None),
            };
            let Some(t) = TaxTreatment::parse(&r.tax_treatment) else {
                return Ok(None);
            };
            Ok(Some(FeeTreatmentDto {
                fee_treatment_id: id(r.id),
                fee_kind: kind,
                tax_treatment: t,
                effective_from: ts(r.effective_from)?,
            }))
        };
        Ok(Self {
            platform_tax_profiles: v
                .platform_profiles
                .into_iter()
                .map(TaxProfileDto::from_row)
                .collect::<Result<_, _>>()?,
            fee_treatments: v
                .fee_treatments
                .into_iter()
                .map(fee)
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect(),
            tax_rate: v
                .tax_rate
                .map(|(rate_bp, from)| {
                    Ok::<_, DtoError>(TaxRateViewDto {
                        rate_bp,
                        effective_from: ts(from)?,
                    })
                })
                .transpose()?,
        })
    }
}

/// Rekening yang baru dimasukkan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SettlementAccountCreatedDto {
    settlement_account_id: String,
    status: SettlementStatusDto,
    #[schema(format = DateTime)]
    entered_at: String,
}

impl SettlementAccountCreatedDto {
    pub(super) fn new(account_id: foundation::Uuid, at: OffsetDateTime) -> Result<Self, DtoError> {
        Ok(Self {
            settlement_account_id: id(account_id),
            status: SettlementStatusDto::PendingApproval,
            entered_at: ts(at)?,
        })
    }
}

/// Hasil keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SettlementDecisionResultDto {
    settlement_account_id: String,
    status: SettlementStatusDto,
}

impl SettlementDecisionResultDto {
    pub(super) fn new(account_id: foundation::Uuid, status: &str) -> Self {
        Self {
            settlement_account_id: id(account_id),
            status: SettlementStatusDto::parse(status).unwrap_or(SettlementStatusDto::Rejected),
        }
    }
}

/// Hasil pembatalan baris mendatang (TD-674).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct EffectiveCancelledDto {
    pub(super) cancelled: bool,
}

/// Baris berlaku-mulai yang baru disimpan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct EffectiveSavedDto {
    id: String,
    #[schema(format = DateTime)]
    effective_from: String,
}

impl EffectiveSavedDto {
    pub(super) fn from_saved(s: EffectiveSaved) -> Result<Self, DtoError> {
        Ok(Self {
            id: id(s.id),
            effective_from: ts(s.effective_from)?,
        })
    }
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian tanda tangan URL unggah: tanpa `Debug`.
#[derive(Serialize, ToSchema)]
pub(super) struct PartnerNameValueDto {
    name: String,
    value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// PUT berkas mentah ke `url` dengan semua `headers`.
    Put,
}

/// Slot unggah dokumen rekening. URL dan field adalah rahasia berumur pendek.
#[derive(Serialize, ToSchema)]
pub(super) struct PartnerUploadSlotDto {
    upload_slot_id: String,
    #[schema(format = DateTime)]
    expires_at: String,
    method: PartnerUploadMethodDto,
    url: String,
    fields: Vec<PartnerNameValueDto>,
    headers: Vec<PartnerNameValueDto>,
}

impl fmt::Debug for PartnerUploadSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerUploadSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<PartnerNameValueDto> {
    v.into_iter()
        .map(|(name, value)| PartnerNameValueDto { name, value })
        .collect()
}

impl PartnerUploadSlotDto {
    pub(super) fn from_ticket(t: UploadTicket) -> Result<Self, DtoError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => {
                (PartnerUploadMethodDto::Post, url, pairs(fields), Vec::new())
            }
            UploadInstruction::Put { url, headers } => {
                (PartnerUploadMethodDto::Put, url, Vec::new(), pairs(headers))
            }
        };
        Ok(Self {
            upload_slot_id: id(t.upload_slot_id),
            expires_at: ts(t.expires_at)?,
            method,
            url,
            fields,
            headers,
        })
    }
}

/// URL unduh dokumen rekening berumur pendek (ADR-018 butir 3). URL adalah rahasia.
#[derive(Serialize, ToSchema)]
pub(super) struct PartnerDocumentUrlDto {
    url: String,
    #[schema(format = DateTime)]
    expires_at: String,
    mime_type: String,
    size_bytes: i32,
}

impl fmt::Debug for PartnerDocumentUrlDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PartnerDocumentUrlDto")
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl PartnerDocumentUrlDto {
    pub(super) fn from_ticket(t: DownloadTicket) -> Result<Self, DtoError> {
        Ok(Self {
            url: t.url,
            expires_at: ts(t.expires_at)?,
            mime_type: t.mime_type,
            size_bytes: t.size_bytes,
        })
    }
}

envelope_schema!(
    /// Respons daftar keuangan rekanan.
    PartnerFinanceListEnvelope {
        items: PartnerFinanceSummaryDto,
        PartnerFinanceListData
    }
);
envelope_schema!(
    /// Respons halaman keuangan satu rekanan.
    PartnerFinanceDetailEnvelope {
        data: PartnerFinanceDetailDto
    }
);
envelope_schema!(
    /// Respons pengaturan pajak Ruang Sehat.
    TaxSettingsEnvelope {
        data: TaxSettingsDto
    }
);
envelope_schema!(
    /// Respons rekening yang baru dimasukkan.
    SettlementAccountCreatedEnvelope {
        data: SettlementAccountCreatedDto,
        created
    }
);
envelope_schema!(
    /// Respons keputusan rekening.
    SettlementDecisionResultEnvelope {
        data: SettlementDecisionResultDto
    }
);
envelope_schema!(
    /// Respons baris berlaku-mulai yang baru disimpan.
    EffectiveSavedEnvelope {
        data: EffectiveSavedDto,
        created
    }
);
envelope_schema!(
    /// Respons pembatalan margin atau biaya rekanan mendatang.
    EffectiveCancelledEnvelope {
        data: EffectiveCancelledDto
    }
);
envelope_schema!(
    /// Respons satu halaman riwayat margin rekanan.
    MarginRuleListEnvelope {
        page: MarginRuleDto,
        MarginRuleListData
    }
);
envelope_schema!(
    /// Respons satu halaman riwayat biaya rekanan.
    PartnerFeeRuleListEnvelope {
        page: PartnerFeeRuleDto,
        PartnerFeeRuleListData
    }
);
envelope_schema!(
    /// Respons satu halaman riwayat tarif PPN.
    TaxRateListEnvelope {
        page: TaxRateDto,
        TaxRateListData
    }
);
envelope_schema!(
    /// Respons slot unggah dokumen rekening.
    PartnerUploadSlotEnvelope {
        data: PartnerUploadSlotDto,
        created
    }
);
envelope_schema!(
    /// Respons URL unduh dokumen rekening.
    PartnerDocumentUrlEnvelope {
        data: PartnerDocumentUrlDto
    }
);

#[cfg(test)]
mod tests {
    use super::super::finance::{CANCEL_REASON_MAX_CHARS, HISTORY_DEFAULT_PAGE, HISTORY_MAX_PAGE};
    use super::*;

    // trace: TD-655, TD-674: batas yang tertulis di dokumentasi OpenAPI sama dengan batas use case
    #[test]
    fn documented_bounds_match_use_case_bounds() {
        assert_eq!(HISTORY_DEFAULT_PAGE, 20);
        assert_eq!(HISTORY_MAX_PAGE, 100);
        assert_eq!(CANCEL_REASON_MAX_CHARS, 500);
    }

    // trace: TD-655: keadaan baris riwayat dari penanda jam database
    #[test]
    fn rule_state_follows_database_flags() {
        assert_eq!(rule_state(true, false), MarginRuleStateDto::Scheduled);
        assert_eq!(rule_state(false, true), MarginRuleStateDto::InEffect);
        assert_eq!(rule_state(false, false), MarginRuleStateDto::Superseded);
    }
}
