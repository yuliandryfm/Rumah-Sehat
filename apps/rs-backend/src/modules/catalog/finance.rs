//! Pengaturan keuangan rekanan dan pajak di Back Office (CR-057 Paket 1; T1 harga/pajak dan rekening rekanan
//! ADR-015, ADR-036 butir 4 dan 12; berkas ADR-018; enkripsi ADR-013).
//!
//! **Rekening settlement klinik** (US-1923, DD A5.4/A5.5): Keuangan memasukkan bank, nama pemilik, nomor rekening, ID
//! settlement DOKU, dan dokumen kepemilikan; rekening berstatus Menunggu persetujuan, nomor dienkripsi DEK wadah
//! `partner_bank_account` dan hanya 4 digit terakhir yang terbuka. Verifikator lain memutuskan: pemasuk = pemutus
//! `3154` (lapis DB `ck_pba_decision_four_eyes`), persetujuan wajib centang status Verified di DOKU, nama pemilik yang
//! berbeda dari nama badan klinik wajib alasan (`1001`), penolakan wajib kode alasan. Persetujuan menggantikan rekening
//! Aktif sebelumnya di transaksi yang sama (satu Aktif per klinik, `uqp_partner_bank_account_partner_id_active`); ID
//! settlement yang dipakai rekening Aktif klinik lain `3158`. Audit E-10 tanpa nomor lengkap.
//!
//! **Perjanjian korporat** (KEPUTUSAN-1641): penanda berlaku-mulai per klinik, diisi Keuangan, E-14. Dipakai penjaga
//! pembayaran ADR-036 butir 2 (Paket berikutnya).
//!
//! **Margin dan biaya rekanan** (US-809, US-810 AC1): deret berlaku-mulai diisi Keuangan; riwayat berpaginasi cursor
//! terbaru dulu (TD-655); baris mendatang dapat dibatalkan Keuangan dengan alasan (hapus lunak, DD §0.8 butir 2,
//! TD-674), baris yang sudah berlaku tidak (`3005`).
//!
//! **Pajak** (US-1926 AC1): profil pajak klinik dan Ruang Sehat (status PKP, NPWP 16 angka wajib bila PKP) dan
//! perlakuan PPN jenis biaya (biaya platform, biaya layanan pembayaran), berlaku-mulai segera atau tanggal mendatang,
//! tidak lampau; E-14 dengan nilai lama dan baru, NPWP hanya 4 digit terakhir. Tanpa nilai awal: pengaturan yang belum
//! diisi menolak ringkasan pesanan `3122` (KEPUTUSAN-1628).
//!
//! **Tarif PPN PB-21** (US-812 AC4, CR-013): deret berlaku-mulai satu untuk seluruh platform, diisi Keuangan (segera atau
//! tanggal mendatang), riwayat berpaginasi, baris mendatang dapat dibatalkan dengan alasan. Penulis diserialkan kunci
//! tabel; waktu dari jam database sesudah kunci (TD-123 F-2/F-3); tarif 0% wajib konfirmasi; E-14 nilai lama dan baru.

use super::domain::{Margin, PRICE_MAX_IDR, TaxTreatment};
use super::error::CatalogError;
use super::finance_repo::{
    self as repo, AgreementRow, BankAccountRow, FeeTreatmentRow, HistoryPosition,
    MarginRuleHistoryRow, MarginRuleRow, NewBankAccount, NewDecision, PartnerFeeRuleHistoryRow,
    PartnerFeeRuleRow, PartnerFinanceRow, PartnerIdentityRow, TaxProfileRow, TaxRateHistoryRow,
};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, FileStorage,
    UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use crypto::{Container, ContainerType, DataKeyring, EncryptionContext, insert_data_key};
use foundation::{Clock, FixedClock, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::net::IpAddr;
use std::sync::Arc;
use time::OffsetDateTime;

/// Pola rute untuk security log (bukan URL berisi ID).
pub(super) const ACCOUNT_ROUTE: &str = "/backoffice/v1/partners/{partner_id}/settlement-accounts";
pub(super) const SLOT_ROUTE: &str = "/backoffice/v1/settlement-account-document-upload-slots";
pub(super) const DECISION_ROUTE: &str = "/backoffice/v1/settlement-accounts/{account_id}/decision";
pub(super) const DOCUMENT_ROUTE: &str =
    "/backoffice/v1/settlement-accounts/{account_id}/document-download-url";
const FINANCE_ROUTE: &str = "/backoffice/v1/partner-finance";
pub(super) const MARGIN_ROUTE: &str = "/backoffice/v1/partners/{partner_id}/margin-rules";
pub(super) const PARTNER_FEE_ROUTE: &str = "/backoffice/v1/partners/{partner_id}/partner-fee-rules";
pub(super) const MARGIN_CANCEL_ROUTE: &str =
    "/backoffice/v1/partners/{partner_id}/margin-rules/{margin_rule_id}/cancel";
pub(super) const PARTNER_FEE_CANCEL_ROUTE: &str =
    "/backoffice/v1/partners/{partner_id}/partner-fee-rules/{partner_fee_rule_id}/cancel";

/// Ukuran halaman riwayat margin dan biaya rekanan (TD-655): bawaan dan batas atas, sama dengan daftar Back Office
/// lain yang berpaginasi cursor (antrean keluhan US-1104).
pub(super) const HISTORY_DEFAULT_PAGE: i64 = 20;
pub(super) const HISTORY_MAX_PAGE: i64 = 100;
/// Batas alasan pembatalan (sama dengan CHECK `ck_margin_rule_reason_length` dan `ck_partner_fee_rule_reason_length`).
pub(super) const CANCEL_REASON_MAX_CHARS: usize = 500;
const TAX_ROUTE: &str = "/backoffice/v1/tax-settings";
pub(super) const TAX_RATE_ROUTE: &str = "/backoffice/v1/tax-rates";
pub(super) const TAX_RATE_CANCEL_ROUTE: &str = "/backoffice/v1/tax-rates/{tax_rate_id}/cancel";

/// Slot unggah dokumen rekening per akun per jam (angka teknis, pola slot bukti transfer US-1910).
const SLOTS_PER_WINDOW: i64 = 30;
const SLOT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);

/// Kebijakan audit rekening settlement (ADR-009 butir 7): nomor rekening hanya 4 digit terakhir; nama pemilik dan
/// alasan nama berbeda hanya nama field (teks bebas/data orang).
static ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_bank_account",
    &[
        FieldRule::value("partner_id"),
        FieldRule::name_only("bank_name"),
        FieldRule::name_only("account_holder_name"),
        FieldRule::last4("account_number"),
        FieldRule::name_only("settlement_id"),
        FieldRule::value("ownership_document_file_id"),
        FieldRule::value("approval_status"),
        FieldRule::value("gateway_verified_checked"),
        FieldRule::value("reason_code"),
        FieldRule::name_only("holder_mismatch_reason"),
    ],
);

static AGREEMENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_corporate_agreement",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("in_effect"),
        FieldRule::value("effective_from"),
    ],
);

/// Margin per rekanan (US-809, E-14): jenis, nilai, dan waktu berlaku dicatat apa adanya (bukan data pribadi). Alasan
/// pembatalan (TD-674) teks bebas: hanya namanya yang dicatat.
static MARGIN_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "margin_rule",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("margin_type"),
        FieldRule::value("percent_bp"),
        FieldRule::value("fixed_idr"),
        FieldRule::value("effective_from"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Biaya rekanan klinik dan lab (US-810, E-14): jenis, nilai, dan waktu berlaku dicatat apa adanya (bukan data pribadi).
/// Alasan pembatalan (TD-674) teks bebas: hanya namanya yang dicatat.
static PARTNER_FEE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_fee_rule",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("fee_type"),
        FieldRule::value("amount_idr"),
        FieldRule::value("effective_from"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

/// Tarif PPN PB-21 (US-812 AC4, E-14): tarif dan waktu berlaku dicatat apa adanya (bukan data pribadi); alasan
/// pembatalan teks bebas, hanya namanya.
static TAX_RATE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "tax_rate",
    &[
        FieldRule::value("rate_bp"),
        FieldRule::value("effective_from"),
        FieldRule::value("deleted_at"),
        FieldRule::name_only("delete_reason"),
    ],
);

static PARTNER_TAX_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_tax_profile",
    &[
        FieldRule::value("partner_id"),
        FieldRule::value("is_pkp"),
        FieldRule::last4("npwp"),
        FieldRule::value("effective_from"),
    ],
);

static PLATFORM_TAX_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "platform_tax_profile",
    &[
        FieldRule::value("is_pkp"),
        FieldRule::last4("npwp"),
        FieldRule::value("effective_from"),
    ],
);

static FEE_TREATMENT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_fee_tax_treatment",
    &[
        FieldRule::value("fee_kind"),
        FieldRule::value("tax_treatment"),
        FieldRule::value("effective_from"),
    ],
);

/// Dependensi use case keuangan rekanan.
pub(super) struct FinanceDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: &'a FileStorage,
    /// Keyring DEK; `None` = rekening tidak dapat disimpan (`503`, tidak pernah tanpa enkripsi).
    pub(super) keyring: Option<Arc<dyn DataKeyring>>,
}

// ---------------------------------------------------------------- validasi (fungsi murni)

/// Jenis biaya korporat yang perlakuan PPN-nya diatur Keuangan (DD A22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FeeKind {
    /// Biaya platform Ruang Sehat (margin).
    PlatformFee,
    /// Biaya layanan pembayaran (dipakai CR-057 Paket 2/Bagian C).
    PaymentFee,
}

impl FeeKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PlatformFee => "platform_fee",
            Self::PaymentFee => "payment_fee",
        }
    }
}

/// Kode alasan penolakan rekening (daftar tertutup, usulan paket ini).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RejectReason {
    /// Status di DOKU belum Verified.
    GatewayNotVerified,
    /// Data rekening tidak cocok dengan DOKU atau dokumen.
    DataMismatch,
    /// Dokumen kepemilikan tidak sah atau tidak terbaca.
    DocumentInvalid,
    /// Alasan lain.
    Other,
}

impl RejectReason {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::GatewayNotVerified => "gateway_not_verified",
            Self::DataMismatch => "data_mismatch",
            Self::DocumentInvalid => "document_invalid",
            Self::Other => "other",
        }
    }
}

/// Keputusan Verifikator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AccountDecision {
    Approve { gateway_verified_checked: bool },
    Reject { reason: Option<RejectReason> },
}

fn field(name: &str, code: &str, message: &str) -> envelope::FieldError {
    envelope::FieldError::new(name, code, message)
}

fn trimmed(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Isian rekening yang sudah dinormalkan.
#[derive(Debug)]
pub(super) struct AccountInput {
    pub(super) bank_name: String,
    pub(super) account_holder_name: String,
    pub(super) account_number: Sensitive<String>,
    pub(super) settlement_id: String,
    pub(super) upload_slot_id: Uuid,
}

/// Validasi isian rekening: nama bank 1-100 karakter, nama pemilik 1-200, nomor rekening 5-34 angka (spasi dan tanda
/// hubung diabaikan), ID settlement 1-64 karakter huruf/angka/`_.:-` (format resmi DOKU tidak dipublikasikan,
/// [SRC-1946]), slot unggah UUID.
pub(super) fn account_input(
    bank_name: &str,
    account_holder_name: &str,
    account_number: &str,
    settlement_id: &str,
    upload_slot_id: &str,
) -> Result<AccountInput, CatalogError> {
    let mut errors = Vec::new();
    let bank = trimmed(bank_name);
    if bank.is_empty() || bank.chars().count() > 100 {
        errors.push(field(
            "bank_name",
            "out_of_range",
            "Nama bank wajib diisi, paling banyak 100 karakter",
        ));
    }
    let holder = trimmed(account_holder_name);
    if holder.is_empty() || holder.chars().count() > 200 {
        errors.push(field(
            "account_holder_name",
            "out_of_range",
            "Nama pemilik rekening wajib diisi, paling banyak 200 karakter",
        ));
    }
    let digits: String = account_number
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .collect();
    if !(5..=34).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        errors.push(field(
            "account_number",
            "invalid_format",
            "Nomor rekening harus 5 sampai 34 angka",
        ));
    }
    let sid = settlement_id.trim().to_string();
    let sid_ok = (1..=64).contains(&sid.len())
        && sid
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'));
    if !sid_ok {
        errors.push(field(
            "settlement_id",
            "invalid_format",
            "ID settlement DOKU 1 sampai 64 karakter huruf, angka, atau _ . : -",
        ));
    }
    let slot = Uuid::parse_str(upload_slot_id.trim()).ok();
    if slot.is_none() {
        errors.push(field(
            "upload_slot_id",
            "invalid_format",
            "Dokumen kepemilikan rekening wajib diunggah",
        ));
    }
    match slot {
        Some(upload_slot_id) if errors.is_empty() => Ok(AccountInput {
            bank_name: bank,
            account_holder_name: holder,
            account_number: Sensitive::new(digits),
            settlement_id: sid,
            upload_slot_id,
        }),
        _ => Err(CatalogError::Validation(errors)),
    }
}

/// Empat digit terakhir nomor yang sudah divalidasi (minimal 5 angka).
fn last4(number: &str) -> String {
    let start = number.len().saturating_sub(4);
    number.get(start..).unwrap_or_default().to_string()
}

/// Nama dinormalkan untuk perbandingan pemilik rekening dengan nama badan (US-1923 AC4): huruf besar, tanda baca umum
/// dibuang, spasi dirapatkan. Perbandingan hanya menentukan wajib-tidaknya alasan; keputusan tetap Verifikator.
pub(super) fn same_holder(holder: &str, legal_name: &str) -> bool {
    fn norm(s: &str) -> String {
        s.chars()
            .map(|c| {
                if matches!(c, '.' | ',' | '\'' | '"' | '(' | ')') {
                    ' '
                } else {
                    c
                }
            })
            .collect::<String>()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_uppercase()
    }
    norm(holder) == norm(legal_name)
}

/// Validasi keputusan: persetujuan wajib centang verifikasi DOKU, penolakan wajib kode alasan; alasan nama berbeda
/// 1-500 karakter, wajib bila nama pemilik berbeda dari nama badan (diperiksa use case), tidak dipakai saat menolak.
pub(super) fn decision_input(
    decision: AccountDecision,
    holder_mismatch_reason: Option<&str>,
) -> Result<(AccountDecision, Option<String>), CatalogError> {
    let reason = holder_mismatch_reason
        .map(trimmed)
        .filter(|s| !s.is_empty());
    let mut errors = Vec::new();
    match decision {
        AccountDecision::Approve {
            gateway_verified_checked: false,
        } => errors.push(field(
            "gateway_verified_checked",
            "required",
            "Pastikan status rekening Verified di DOKU sebelum menyetujui",
        )),
        AccountDecision::Reject { reason: None } => {
            errors.push(field("reason_code", "required", "Pilih alasan penolakan"))
        }
        _ => {}
    }
    if let Some(r) = &reason
        && r.chars().count() > 500
    {
        errors.push(field(
            "holder_mismatch_reason",
            "out_of_range",
            "Alasan paling banyak 500 karakter",
        ));
    }
    if matches!(decision, AccountDecision::Reject { .. }) && reason.is_some() {
        errors.push(field(
            "holder_mismatch_reason",
            "not_allowed",
            "Alasan nama berbeda hanya untuk persetujuan",
        ));
    }
    if errors.is_empty() {
        Ok((decision, reason))
    } else {
        Err(CatalogError::Validation(errors))
    }
}

/// NPWP 16 angka (KEPUTUSAN-325); titik, tanda hubung, dan spasi diabaikan. Wajib bila PKP; boleh kosong bila bukan.
pub(super) fn tax_profile_input(
    is_pkp: bool,
    npwp: Option<&str>,
) -> Result<Option<Sensitive<String>>, CatalogError> {
    let digits = npwp
        .map(|n| {
            n.chars()
                .filter(|c| !matches!(c, '.' | '-' | ' '))
                .collect::<String>()
        })
        .filter(|n| !n.is_empty());
    match digits {
        None if is_pkp => Err(CatalogError::Validation(vec![field(
            "npwp",
            "required",
            "NPWP wajib diisi untuk Pengusaha Kena Pajak",
        )])),
        None => Ok(None),
        Some(d) if d.len() == 16 && d.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(Some(Sensitive::new(d)))
        }
        Some(_) => Err(CatalogError::Validation(vec![field(
            "npwp",
            "invalid_format",
            "NPWP harus 16 angka",
        )])),
    }
}

/// Waktu mulai berlaku: kosong = segera; diisi wajib setelah sekarang (tanpa tanggal lampau, US-1926 AC1).
pub(super) fn effective_from_input(
    raw: Option<&str>,
    now: OffsetDateTime,
) -> Result<Option<OffsetDateTime>, CatalogError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let invalid = || {
        CatalogError::Validation(vec![field(
            "effective_from",
            "invalid_format",
            "Tanggal mulai berlaku tidak valid",
        )])
    };
    let t = OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
        .map_err(|_| invalid())?;
    if t <= now {
        return Err(CatalogError::Validation(vec![field(
            "effective_from",
            "not_in_future",
            "Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera",
        )]));
    }
    Ok(Some(t))
}

/// Isian margin (US-809 AC1): persen 0-100 dalam basis poin (0-10000) atau nominal Rupiah 0 sampai batas Rupiah.
/// Nilai yang tidak sesuai jenisnya ditolak (bukan diabaikan) agar maksud Keuangan tidak tertebak.
pub(super) fn margin_input(
    margin_type: &str,
    percent_bp: Option<i64>,
    fixed_idr: Option<i64>,
) -> Result<Margin, CatalogError> {
    let bad = |name: &str, code: &str, message: &str| {
        CatalogError::Validation(vec![field(name, code, message)])
    };
    match (margin_type, percent_bp, fixed_idr) {
        ("percent", Some(bp), None) => i32::try_from(bp)
            .ok()
            .filter(|bp| (0..=10_000).contains(bp))
            .map(Margin::PercentBp)
            .ok_or_else(|| {
                bad(
                    "percent_bp",
                    "out_of_range",
                    "Margin persen harus 0 sampai 100% (0-10000 basis poin)",
                )
            }),
        ("fixed", None, Some(v)) if (0..=PRICE_MAX_IDR).contains(&v) => Ok(Margin::FixedIdr(v)),
        ("fixed", None, Some(_)) => Err(bad(
            "fixed_idr",
            "out_of_range",
            "Margin nominal harus Rp0 atau lebih dan tidak melebihi Rp999.999.999.999",
        )),
        ("percent", None, _) => Err(bad("percent_bp", "required", "Isi margin persen")),
        ("fixed", _, None) => Err(bad("fixed_idr", "required", "Isi margin nominal Rupiah")),
        ("percent", Some(_), Some(_)) => Err(bad(
            "fixed_idr",
            "not_allowed",
            "Margin persen tidak memakai nominal Rupiah",
        )),
        ("fixed", Some(_), Some(_)) => Err(bad(
            "percent_bp",
            "not_allowed",
            "Margin nominal tidak memakai persen",
        )),
        _ => Err(bad(
            "margin_type",
            "invalid",
            "Jenis margin harus persen atau nominal",
        )),
    }
}

/// Biaya rekanan (US-810 AC1, DD A6.2 `partner_fee_rule`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PartnerFee {
    /// Tidak ada biaya rekanan (dipilih Keuangan secara sadar; berbeda dari "belum diatur").
    None,
    /// Langganan per bulan, Rupiah per bulan.
    MonthlySubscription(i64),
    /// Per pendaftaran, Rupiah per pendaftaran.
    PerRegistration(i64),
}

impl PartnerFee {
    /// Kolom `fee_type` dan `amount_idr`.
    pub(super) fn columns(self) -> (&'static str, Option<i64>) {
        match self {
            Self::None => ("none", None),
            Self::MonthlySubscription(v) => ("monthly_subscription", Some(v)),
            Self::PerRegistration(v) => ("per_registration", Some(v)),
        }
    }
}

/// Jenis rekanan yang boleh punya biaya rekanan: klinik dan lab (US-810 AC1, BR-043).
pub(super) fn partner_fee_eligible(partner_type: &str) -> bool {
    matches!(partner_type, "clinic" | "lab")
}

/// Isian biaya rekanan (US-810 AC1): `none` tanpa nilai; jenis berbayar wajib nominal Rupiah 0 sampai batas Rupiah.
/// Nilai pada jenis `none` ditolak (bukan diabaikan) agar maksud Keuangan tidak tertebak.
pub(super) fn partner_fee_input(
    fee_type: &str,
    amount_idr: Option<i64>,
) -> Result<PartnerFee, CatalogError> {
    let bad = |name: &str, code: &str, message: &str| {
        CatalogError::Validation(vec![field(name, code, message)])
    };
    let paid = |v: Option<i64>| match v {
        Some(v) if (0..=PRICE_MAX_IDR).contains(&v) => Ok(v),
        Some(_) => Err(bad(
            "amount_idr",
            "out_of_range",
            "Biaya rekanan harus Rp0 atau lebih dan tidak melebihi Rp999.999.999.999",
        )),
        None => Err(bad("amount_idr", "required", "Isi nominal biaya rekanan")),
    };
    match fee_type {
        "none" if amount_idr.is_none() => Ok(PartnerFee::None),
        "none" => Err(bad(
            "amount_idr",
            "not_allowed",
            "Jenis tanpa biaya rekanan tidak memakai nominal",
        )),
        "monthly_subscription" => paid(amount_idr).map(PartnerFee::MonthlySubscription),
        "per_registration" => paid(amount_idr).map(PartnerFee::PerRegistration),
        _ => Err(bad(
            "fee_type",
            "invalid",
            "Jenis biaya rekanan harus tidak ada, langganan per bulan, atau per pendaftaran",
        )),
    }
}

// ---------------------------------------------------------------- penjaga dan audit

fn gate(principal: &Principal, roles: &[AdminSubRole], route: &str) -> Result<(), CatalogError> {
    if roles.iter().any(|r| principal.has_sub_role(*r)) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(CatalogError::Forbidden)
    }
}

fn client_ip(principal: &Principal) -> Result<IpAddr, CatalogError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        CatalogError::Internal("client_ip_missing")
    })
}

fn context(principal: &Principal) -> Result<AuditContext, CatalogError> {
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(client_ip(principal)?),
    ))
}

fn actor(principal: &Principal) -> Result<Actor, CatalogError> {
    let code = |v: &str| Code::new(v).map_err(|_| CatalogError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

fn code_value(v: &str) -> Result<Value, CatalogError> {
    Value::code(v).map_err(|_| CatalogError::Internal("audit_value"))
}

fn digits_value(v: Option<&str>) -> Option<Value> {
    v.map(|d| Value::digits(Sensitive::new(d.to_string())))
}

#[allow(clippy::too_many_arguments)] // satu titik pembuatan event; semua argumen wajib
fn event(
    code: EventCode,
    name: &str,
    actor: &Actor,
    policy: &'static ObjectPolicy,
    object_id: Uuid,
    tenant: Option<Uuid>,
    changes: Vec<FieldChange>,
    ctx: &AuditContext,
) -> Result<AuditEvent, CatalogError> {
    let action = Code::new(name).map_err(|_| CatalogError::Internal("audit_action"))?;
    let mut e = AuditEvent::new(
        code,
        action,
        actor.clone(),
        ObjectRef::with_uuid(policy, object_id),
    )
    .outcome(Outcome::success())
    .context(ctx);
    if let Some(t) = tenant {
        e = e.tenant(t);
    }
    for c in changes {
        e = e.change(c);
    }
    Ok(e)
}

fn audited<T>(r: Result<T, AuditedTxError<CatalogError>>) -> Result<T, CatalogError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(w) => w,
        AuditedTxError::Audit(_) => CatalogError::Internal("audit"),
        AuditedTxError::Database { .. } => CatalogError::Database,
    })
}

// ---------------------------------------------------------------- baca

/// Daftar rekanan beserta ringkasan rekening, perjanjian, dan status PKP.
pub(super) async fn list_partner_finance(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<PartnerFinanceRow>, CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::Verifier],
        FINANCE_ROUTE,
    )?;
    Ok(repo::list_partner_finance(pool).await?)
}

/// Halaman keuangan satu rekanan.
pub(super) struct PartnerFinance {
    pub(super) partner: PartnerIdentityRow,
    pub(super) accounts: Vec<BankAccountRow>,
    pub(super) agreements: Vec<AgreementRow>,
    pub(super) tax_profiles: Vec<TaxProfileRow>,
    /// Margin rekanan yang berlaku sekarang (US-809; `None` = belum ada, margin default dipakai). Riwayat lengkap
    /// berpaginasi di [`margin_history`] (TD-655).
    pub(super) current_margin_rule: Option<MarginRuleRow>,
    /// Margin default berlaku (KEPUTUSAN-1311), dipakai bila rekanan belum punya margin berlaku.
    pub(super) default_margin_percent_bp: Option<i32>,
    /// Biaya rekanan yang berlaku sekarang (US-810; `None` = belum diatur, KEPUTUSAN-1715). Riwayat lengkap
    /// berpaginasi di [`partner_fee_history`] (TD-655).
    pub(super) current_partner_fee_rule: Option<PartnerFeeRuleRow>,
}

pub(super) async fn partner_finance(
    pool: &PgPool,
    principal: &Principal,
    partner_id: Uuid,
) -> Result<PartnerFinance, CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::Verifier],
        FINANCE_ROUTE,
    )?;
    let mut conn = pool.acquire().await?;
    let partner = repo::partner_identity(&mut conn, partner_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    Ok(PartnerFinance {
        accounts: repo::bank_accounts(&mut conn, partner_id).await?,
        agreements: repo::agreements(&mut conn, partner_id).await?,
        tax_profiles: repo::partner_tax_profiles(&mut conn, partner_id).await?,
        current_margin_rule: repo::current_margin_rule(&mut conn, partner_id).await?,
        default_margin_percent_bp: repo::current_default_margin_bp(&mut conn).await?,
        current_partner_fee_rule: repo::current_partner_fee_rule(&mut conn, partner_id).await?,
        partner,
    })
}

/// Ukuran halaman riwayat: kosong = bawaan; di luar 1..=100 `422` pada `limit`.
pub(super) fn history_page_size(limit: Option<i64>) -> Result<i64, CatalogError> {
    match limit {
        None => Ok(HISTORY_DEFAULT_PAGE),
        Some(n) if (1..=HISTORY_MAX_PAGE).contains(&n) => Ok(n),
        Some(_) => Err(CatalogError::Validation(vec![field(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Cursor riwayat: `<mikrodetik unix effective_from>.<uuid>` dari baris terakhir halaman sebelumnya (opaque bagi
/// klien). Microdetik = presisi `timestamptz`, sehingga posisi kembali persis.
pub(super) fn history_cursor(effective_from: OffsetDateTime, id: Uuid) -> String {
    format!(
        "{}.{}",
        effective_from.unix_timestamp_nanos() / 1000,
        id.hyphenated()
    )
}

/// Membaca cursor riwayat; bentuk lain `422` pada `cursor`.
pub(super) fn parse_history_cursor(raw: &str) -> Result<HistoryPosition, CatalogError> {
    let bad = || {
        CatalogError::Validation(vec![field(
            "cursor",
            "invalid_format",
            "Cursor tidak valid",
        )])
    };
    let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
    let micros: i128 = micros.parse().map_err(|_| bad())?;
    let nanos = micros.checked_mul(1000).ok_or_else(bad)?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((at, id))
}

/// Satu halaman riwayat dan posisi halaman berikutnya (`None` = halaman terakhir).
pub(super) struct HistoryPage<R> {
    pub(super) rows: Vec<R>,
    pub(super) next: Option<HistoryPosition>,
}

fn page_of<R>(
    mut rows: Vec<R>,
    limit: i64,
    pos: fn(&R) -> HistoryPosition,
) -> Result<HistoryPage<R>, CatalogError> {
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next = if has_more { rows.last().map(pos) } else { None };
    Ok(HistoryPage { rows, next })
}

/// Rekanan ada (belum dihapus); `404` bila tidak.
async fn partner_exists(
    conn: &mut sqlx::PgConnection,
    partner_id: Uuid,
) -> Result<(), CatalogError> {
    repo::partner_identity(conn, partner_id)
        .await?
        .map(|_| ())
        .ok_or(CatalogError::NotFound)
}

/// Riwayat margin rekanan berpaginasi cursor, terbaru dulu (US-809 AC1, TD-655). Keuangan atau Verifikator
/// (KEPUTUSAN-1694).
pub(super) async fn margin_history(
    pool: &PgPool,
    principal: &Principal,
    partner_id: Uuid,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<HistoryPage<MarginRuleHistoryRow>, CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::Verifier],
        MARGIN_ROUTE,
    )?;
    let limit = history_page_size(limit)?;
    let after = cursor.map(parse_history_cursor).transpose()?;
    let mut conn = pool.acquire().await?;
    partner_exists(&mut conn, partner_id).await?;
    let rows =
        repo::margin_rule_page(&mut conn, partner_id, after, limit.saturating_add(1)).await?;
    page_of(rows, limit, |r| (r.effective_from, r.id))
}

/// Riwayat biaya rekanan berpaginasi cursor, terbaru dulu (US-810 AC1, TD-655). Keuangan atau Verifikator.
pub(super) async fn partner_fee_history(
    pool: &PgPool,
    principal: &Principal,
    partner_id: Uuid,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<HistoryPage<PartnerFeeRuleHistoryRow>, CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::Verifier],
        PARTNER_FEE_ROUTE,
    )?;
    let limit = history_page_size(limit)?;
    let after = cursor.map(parse_history_cursor).transpose()?;
    let mut conn = pool.acquire().await?;
    partner_exists(&mut conn, partner_id).await?;
    let rows =
        repo::partner_fee_rule_page(&mut conn, partner_id, after, limit.saturating_add(1)).await?;
    page_of(rows, limit, |r| (r.effective_from, r.id))
}

/// Pengaturan pajak Ruang Sehat.
pub(super) struct TaxSettings {
    pub(super) platform_profiles: Vec<TaxProfileRow>,
    pub(super) fee_treatments: Vec<FeeTreatmentRow>,
    pub(super) tax_rate: Option<(i32, OffsetDateTime)>,
}

pub(super) async fn tax_settings(
    pool: &PgPool,
    principal: &Principal,
) -> Result<TaxSettings, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_ROUTE)?;
    let mut conn = pool.acquire().await?;
    Ok(TaxSettings {
        platform_profiles: repo::platform_tax_profiles(&mut conn).await?,
        fee_treatments: repo::fee_treatments(&mut conn).await?,
        tax_rate: repo::current_tax_rate(&mut conn).await?,
    })
}

// ---------------------------------------------------------------- rekening settlement

/// Slot unggah dokumen kepemilikan rekening (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB, NFR-SEC-08).
pub(super) async fn create_document_slot(
    d: &FinanceDeps<'_>,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], SLOT_ROUTE)?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        d.pool,
        d.clock.as_ref(),
        account_id,
        UploadPurpose::PartnerBankDocument,
        SLOT_WINDOW,
    )
    .await
    .map_err(CatalogError::File)?;
    if recent >= SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), SLOT_ROUTE);
        return Err(CatalogError::RateLimited);
    }
    files::create_upload_slot(
        d.pool,
        d.clock.as_ref(),
        d.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::PartnerBankDocument,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CatalogError::File)
}

async fn discard(d: &FinanceDeps<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(d.clock.as_ref(), d.files, u)
                .await
                .is_err()
            {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("partner_bank_document_discard_failed");
            }
        }
        Err(_) => tracing::error!("partner_bank_document_upload_still_shared"),
    }
}

/// Rekening baru yang tersimpan.
pub(super) struct AccountCreated {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

/// Memasukkan rekening settlement klinik (US-1923 AC1). Satu rekening Menunggu per klinik (`3005`); ID settlement
/// yang dipakai rekening Aktif klinik lain `3158`. Berkas divalidasi di luar transaksi lalu dicatat di transaksi yang
/// sama dengan DEK, rekening, dan event E-10.
pub(super) async fn create_account(
    d: &FinanceDeps<'_>,
    principal: &Principal,
    partner_id: Uuid,
    input: AccountInput,
) -> Result<AccountCreated, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], ACCOUNT_ROUTE)?;
    let keyring = d.keyring.clone().ok_or(CatalogError::KeyringUnavailable)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let now = d.clock.now();
    // Pemeriksaan awal tanpa kunci supaya berkas tidak divalidasi untuk isian yang jelas ditolak; keputusan akhir di
    // indeks unik parsial di dalam transaksi.
    {
        let mut conn = d.pool.acquire().await?;
        repo::partner_identity(&mut conn, partner_id)
            .await?
            .ok_or(CatalogError::NotFound)?;
        if repo::settlement_id_active_elsewhere(&mut conn, partner_id, &input.settlement_id).await?
        {
            return Err(CatalogError::SettlementRefTaken);
        }
    }
    // Kunci data dibuat dan nomor disegel SEBELUM berkas divalidasi: bila OpenBao gagal, slot unggah belum dikonsumsi
    // dan tidak ada berkas tervalidasi yang tertinggal (review CR-057 Paket 1). Kunci baru tersimpan di transaksi.
    let id = new_id();
    let (key_row, key) = keyring
        .create_data_key(Container::new(ContainerType::PartnerBankAccount, id))
        .await
        .map_err(|_| CatalogError::KeyringUnavailable)?;
    let enc = key
        .seal(
            EncryptionContext::PARTNER_BANK_ACCOUNT_NUMBER,
            id,
            input.account_number.expose().as_bytes(),
        )
        .map_err(|_| CatalogError::Internal("seal_account_number"))?;
    let upload = Arc::new(
        files::validate_upload(
            d.pool,
            d.clock.as_ref(),
            d.files,
            account_id,
            input.upload_slot_id,
            UploadPurpose::PartnerBankDocument,
        )
        .await
        .map_err(|e| {
            CatalogError::File(match e {
                // Slot milik akun lain atau tidak ada: jawaban sama (KU-03).
                FileError::NotFound => FileError::NotFound,
                other => other,
            })
        })?,
    );
    let number_last4 = last4(input.account_number.expose());
    let tx_upload = Arc::clone(&upload);
    let data_key_id = key.id();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            if repo::lock_partner_legal_name(conn, partner_id)
                .await?
                .is_none()
            {
                return Err(CatalogError::NotFound);
            }
            if repo::settlement_id_active_elsewhere(conn, partner_id, &input.settlement_id).await? {
                return Err(CatalogError::SettlementRefTaken);
            }
            let file_id = files::record_stored_file(conn, clock, &tx_upload, None)
                .await
                .map_err(CatalogError::File)?;
            insert_data_key(conn, &key_row)
                .await
                .map_err(|_| CatalogError::Database)?;
            let created_at = repo::insert_account(
                conn,
                &NewBankAccount {
                    id,
                    created_by: account_id,
                    partner_id,
                    bank_name: &input.bank_name,
                    account_holder_name: &input.account_holder_name,
                    account_number_enc: &enc,
                    account_number_last4: &number_last4,
                    data_key_id,
                    settlement_id: &input.settlement_id,
                    ownership_document_file_id: file_id,
                },
            )
            .await?;
            let ev = event(
                EventCode::E10,
                "partner_bank_account_entered",
                &tx_actor,
                &ACCOUNT_POLICY,
                id,
                Some(partner_id),
                vec![
                    FieldChange::new("partner_id", None, Some(Value::Uuid(partner_id))),
                    FieldChange::changed("bank_name"),
                    FieldChange::changed("account_holder_name"),
                    FieldChange::new("account_number", None, digits_value(Some(&number_last4))),
                    FieldChange::changed("settlement_id"),
                    FieldChange::new(
                        "ownership_document_file_id",
                        None,
                        Some(Value::Uuid(file_id)),
                    ),
                    FieldChange::new(
                        "approval_status",
                        None,
                        Some(code_value("pending_approval")?),
                    ),
                ],
                &ctx,
            )?;
            Ok((AccountCreated { id, created_at }, vec![ev]))
        })
    })
    .await;
    match audited(result) {
        Ok(created) => {
            tracing::info!(partner_bank_account_id = %created.id, "partner_bank_account_entered");
            Ok(created)
        }
        Err(e) => {
            discard(d, upload).await;
            Err(e)
        }
    }
}

/// Memutuskan rekening (US-1923 AC2-AC4). Hanya rekening Menunggu persetujuan (`3005` bila sudah diputuskan);
/// pemasuk = pemutus `3154` dan tercatat di security log; nama pemilik berbeda dari nama badan tanpa alasan `1001`.
/// Persetujuan: rekening Aktif sebelumnya Digantikan lalu rekening ini Aktif, satu transaksi; dua persetujuan
/// bersamaan diputuskan kunci baris dan indeks unik (yang kalah `3005`).
pub(super) async fn decide_account(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    account_id: Uuid,
    decision: AccountDecision,
    holder_mismatch_reason: Option<String>,
) -> Result<&'static str, CatalogError> {
    gate(principal, &[AdminSubRole::Verifier], DECISION_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let acc = repo::lock_account(conn, account_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            if acc.approval_status != "pending_approval" {
                return Err(CatalogError::Conflict);
            }
            if acc.created_by == me {
                return Err(CatalogError::SettlementSelfDecision);
            }
            let legal_name = repo::lock_partner_legal_name(conn, acc.partner_id)
                .await?
                .ok_or(CatalogError::NotFound)?;
            let mut events = Vec::new();
            let (decision_code, status, reason_code, checked) = match decision {
                AccountDecision::Approve {
                    gateway_verified_checked,
                } => {
                    if !same_holder(&acc.account_holder_name, &legal_name)
                        && holder_mismatch_reason.is_none()
                    {
                        return Err(CatalogError::Validation(vec![field(
                            "holder_mismatch_reason",
                            "required",
                            "Nama pemilik rekening berbeda dari nama badan klinik. Tulis alasan persetujuan",
                        )]));
                    }
                    let sid = acc.settlement_id.as_deref().ok_or(CatalogError::Conflict)?;
                    if repo::settlement_id_active_elsewhere(conn, acc.partner_id, sid).await? {
                        return Err(CatalogError::SettlementRefTaken);
                    }
                    ("approved", "active", None, gateway_verified_checked)
                }
                AccountDecision::Reject { reason } => (
                    "rejected",
                    "rejected",
                    Some(reason.ok_or(CatalogError::Internal("reject_reason"))?.as_str()),
                    false,
                ),
            };
            let holder_reason = if decision_code == "approved" {
                holder_mismatch_reason.as_deref()
            } else {
                None
            };
            repo::insert_decision(
                conn,
                &NewDecision {
                    id: new_id(),
                    created_by: me,
                    account_id,
                    decision: decision_code,
                    reason_code,
                    entered_by: acc.created_by,
                    gateway_verified_checked: checked,
                    holder_mismatch_reason: holder_reason,
                },
            )
            .await?;
            if status == "active"
                && let Some(previous) = repo::lock_active_account(conn, acc.partner_id).await?
            {
                repo::set_account_status(conn, previous, "superseded", me).await?;
                events.push(event(
                    EventCode::E10,
                    "partner_bank_account_superseded",
                    &tx_actor,
                    &ACCOUNT_POLICY,
                    previous,
                    Some(acc.partner_id),
                    vec![FieldChange::new(
                        "approval_status",
                        Some(code_value("active")?),
                        Some(code_value("superseded")?),
                    )],
                    &ctx,
                )?);
            }
            repo::set_account_status(conn, account_id, status, me).await?;
            let mut changes = vec![FieldChange::new(
                "approval_status",
                Some(code_value("pending_approval")?),
                Some(code_value(status)?),
            )];
            if decision_code == "approved" {
                changes.push(FieldChange::new(
                    "gateway_verified_checked",
                    None,
                    Some(Value::Bool(checked)),
                ));
            }
            if let Some(rc) = reason_code {
                changes.push(FieldChange::new("reason_code", None, Some(code_value(rc)?)));
            }
            if holder_reason.is_some() {
                changes.push(FieldChange::changed("holder_mismatch_reason"));
            }
            events.push(event(
                EventCode::E10,
                if decision_code == "approved" {
                    "partner_bank_account_approved"
                } else {
                    "partner_bank_account_rejected"
                },
                &tx_actor,
                &ACCOUNT_POLICY,
                account_id,
                Some(acc.partner_id),
                changes,
                &ctx,
            )?);
            Ok((status, events))
        })
    })
    .await;
    match audited(result) {
        Ok(status) => {
            tracing::info!(partner_bank_account_id = %account_id, status, "partner_bank_account_decided");
            Ok(status)
        }
        Err(CatalogError::SettlementSelfDecision) => {
            security::access_denied(Some(me), DECISION_ROUTE, AccessDenial::RoleNotAllowed);
            Err(CatalogError::SettlementSelfDecision)
        }
        Err(e) => Err(e),
    }
}

/// URL unduh dokumen kepemilikan rekening untuk Keuangan atau Verifikator: E-05 (tenant = rekanan) di-commit sebelum
/// URL terbit; isi berkas tidak pernah dicatat.
pub(super) async fn document_download_url(
    d: &FinanceDeps<'_>,
    principal: &Principal,
    account_id: Uuid,
) -> Result<DownloadTicket, CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::Verifier],
        DOCUMENT_ROUTE,
    )?;
    let ctx = context(principal)?;
    let (partner_id, file_id) = repo::account_document(d.pool, account_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    files::issue_download_url(
        d.pool,
        d.clock.as_ref(),
        d.files,
        principal,
        &ctx,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::PartnerBankDocument,
            route: DOCUMENT_ROUTE,
            access: FileAccess::StaffPartner {
                roles: &[AdminSubRole::Finance, AdminSubRole::Verifier],
                partner_id,
            },
        },
    )
    .await
    .map_err(CatalogError::File)
}

// ---------------------------------------------------------------- deret berlaku-mulai (E-14)

/// Waktu berlaku baris baru dan ID-nya.
pub(super) struct EffectiveSaved {
    pub(super) id: Uuid,
    pub(super) effective_from: OffsetDateTime,
}

fn ts_value(t: Option<OffsetDateTime>) -> Option<Value> {
    t.map(Value::Timestamp)
}

/// Menandai perjanjian korporat klinik berlaku/tidak (KEPUTUSAN-1641). E-14 dengan nilai berlaku sebelumnya.
pub(super) async fn set_agreement(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    in_effect: bool,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], ACCOUNT_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                if repo::lock_partner_legal_name(conn, partner_id)
                    .await?
                    .is_none()
                {
                    return Err(CatalogError::NotFound);
                }
                let before = repo::current_agreement(conn, partner_id).await?;
                let id = new_id();
                let at =
                    repo::insert_agreement(conn, id, me, partner_id, in_effect, effective_from)
                        .await?;
                let ev = event(
                    EventCode::E14,
                    "partner_corporate_agreement_set",
                    &tx_actor,
                    &AGREEMENT_POLICY,
                    id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", None, Some(Value::Uuid(partner_id))),
                        FieldChange::new(
                            "in_effect",
                            before.map(Value::Bool),
                            Some(Value::Bool(in_effect)),
                        ),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

fn margin_columns(m: Margin) -> (&'static str, Option<i32>, Option<i64>) {
    match m {
        Margin::PercentBp(bp) => ("percent", Some(bp), None),
        Margin::FixedIdr(v) => ("fixed", None, Some(v)),
    }
}

fn margin_values(
    margin_type: &str,
    percent_bp: Option<i32>,
    fixed_idr: Option<i64>,
) -> Result<[Option<Value>; 3], CatalogError> {
    let code = Code::new(margin_type).map_err(|_| CatalogError::Internal("audit_margin_type"))?;
    Ok([
        Some(Value::Code(code)),
        percent_bp.map(|bp| Value::Int(i64::from(bp))),
        fixed_idr.map(|v| Value::Idr(foundation::Idr::new(v))),
    ])
}

/// Mengatur margin rekanan (US-809 AC1, AC4): baris berlaku-mulai baru (segera atau tanggal mendatang), baris lama
/// tetap sebagai riwayat. Hanya Keuangan. E-14 dengan margin berlaku sebelumnya. Pesanan yang harganya sudah terkunci
/// tidak berubah (AB-17, AB-81): harga dihitung dari margin yang berlaku saat dikunci.
pub(super) async fn set_margin_rule(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    margin: Margin,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], MARGIN_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let (kind, bp, idr) = margin_columns(margin);
    let after = margin_values(kind, bp, idr)?;
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                if repo::lock_partner_legal_name(conn, partner_id)
                    .await?
                    .is_none()
                {
                    return Err(CatalogError::NotFound);
                }
                let before = match repo::current_margin_rule(conn, partner_id).await? {
                    Some(b) => margin_values(&b.margin_type, b.percent_bp, b.fixed_idr)?,
                    None => [None, None, None],
                };
                let id = new_id();
                let at = repo::insert_margin_rule(
                    conn,
                    id,
                    me,
                    partner_id,
                    kind,
                    bp,
                    idr,
                    effective_from,
                )
                .await?;
                let [b_type, b_bp, b_idr] = before;
                let [a_type, a_bp, a_idr] = after;
                let ev = event(
                    EventCode::E14,
                    "margin_rule_set",
                    &tx_actor,
                    &MARGIN_POLICY,
                    id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", None, Some(Value::Uuid(partner_id))),
                        FieldChange::new("margin_type", b_type, a_type),
                        FieldChange::new("percent_bp", b_bp, a_bp),
                        FieldChange::new("fixed_idr", b_idr, a_idr),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

fn partner_fee_values(
    fee_type: &str,
    amount_idr: Option<i64>,
) -> Result<[Option<Value>; 2], CatalogError> {
    let code = Code::new(fee_type).map_err(|_| CatalogError::Internal("audit_fee_type"))?;
    Ok([
        Some(Value::Code(code)),
        amount_idr.map(|v| Value::Idr(foundation::Idr::new(v))),
    ])
}

/// Mengatur biaya rekanan klinik atau lab (US-810 AC1): baris berlaku-mulai baru (segera atau tanggal mendatang), baris
/// lama tetap sebagai riwayat. Hanya Keuangan; rekanan selain klinik dan lab `422`. E-14 dengan biaya berlaku
/// sebelumnya. Perhitungan tagihan bulanan (AC2) dan cara penagihan (AC3) belum dibangun.
pub(super) async fn set_partner_fee_rule(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    fee: PartnerFee,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], PARTNER_FEE_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let (kind, amount) = fee.columns();
    let after = partner_fee_values(kind, amount)?;
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let partner_type = repo::lock_partner_type(conn, partner_id)
                    .await?
                    .ok_or(CatalogError::NotFound)?;
                if !partner_fee_eligible(&partner_type) {
                    return Err(CatalogError::Validation(vec![field(
                        "partner_id",
                        "partner_type_not_eligible",
                        "Biaya rekanan hanya untuk klinik dan lab",
                    )]));
                }
                let before = match repo::current_partner_fee_rule(conn, partner_id).await? {
                    Some(b) => partner_fee_values(&b.fee_type, b.amount_idr)?,
                    None => [None, None],
                };
                let id = new_id();
                let at = repo::insert_partner_fee_rule(
                    conn,
                    id,
                    me,
                    partner_id,
                    kind,
                    amount,
                    effective_from,
                )
                .await?;
                let [b_type, b_amount] = before;
                let [a_type, a_amount] = after;
                let ev = event(
                    EventCode::E14,
                    "partner_fee_rule_set",
                    &tx_actor,
                    &PARTNER_FEE_POLICY,
                    id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", None, Some(Value::Uuid(partner_id))),
                        FieldChange::new("fee_type", b_type, a_type),
                        FieldChange::new("amount_idr", b_amount, a_amount),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

/// Alasan pembatalan baris mendatang (TD-674): dipangkas, 1-500 karakter (CHECK `*_reason_length`; `delete_reason` wajib
/// pada hapus lunak, CHECK `*_soft_delete`, ADR-003). Pola pembatalan parameter bisnis US-812.
pub(super) fn cancel_reason_input(raw: &str) -> Result<String, CatalogError> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > CANCEL_REASON_MAX_CHARS {
        return Err(CatalogError::Validation(vec![field(
            "reason",
            "invalid_length",
            "Isi alasan 1 sampai 500 karakter",
        )]));
    }
    Ok(t.to_string())
}

/// Galat penjaga baris berlaku (`fn_effective_row_lock`, 42501 `effective_row_locked`) saat membatalkan berarti baris
/// itu sudah berlaku menurut jam database: `409 3005`, bukan galat internal. Galat lain mengikuti pemetaan umum.
fn cancel_db_error(e: sqlx::Error) -> CatalogError {
    let locked = e.as_database_error().is_some_and(|d| {
        d.code().as_deref() == Some("42501") && d.message().starts_with("effective_row_locked")
    });
    if locked {
        CatalogError::Conflict
    } else {
        CatalogError::from(e)
    }
}

/// Kedudukan baris yang akan dibatalkan: tidak ada / milik rekanan lain `404`; sudah dibatalkan atau sudah berlaku
/// `409 3005` (baris berlaku dirujuk harga terkunci, DD §0.8 butir 2, AB-17).
fn cancellable<R>(t: Option<repo::CancelTarget<R>>) -> Result<R, CatalogError> {
    let t = t.ok_or(CatalogError::NotFound)?;
    if t.deleted || !t.pending {
        return Err(CatalogError::Conflict);
    }
    Ok(t.row)
}

/// Membatalkan margin mendatang yang belum berlaku (TD-674, DD §0.8 butir 2): hapus lunak dengan alasan. Hanya
/// Keuangan (US-809 AC4). Kedudukan diperiksa di bawah `FOR UPDATE` dengan jam database; pernyataan hapus lunak
/// mengulang syarat `effective_from > clock_timestamp()` dan trigger `fn_effective_row_lock` menjadi penjaga terakhir,
/// sehingga waktu berlaku yang lewat di tengah permintaan tetap `409`. E-14 memuat nilai yang dibatalkan.
pub(super) async fn cancel_margin_rule(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    rule_id: Uuid,
    reason: String,
) -> Result<(), CatalogError> {
    gate(principal, &[AdminSubRole::Finance], MARGIN_CANCEL_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                if repo::lock_partner_legal_name(conn, partner_id)
                    .await?
                    .is_none()
                {
                    return Err(CatalogError::NotFound);
                }
                let row = cancellable(
                    repo::lock_margin_rule_for_cancel(conn, partner_id, rule_id).await?,
                )?;
                let deleted_at = repo::cancel_margin_rule(conn, rule_id, me, &reason)
                    .await
                    .map_err(cancel_db_error)?
                    .ok_or(CatalogError::Conflict)?;
                let [b_type, b_bp, b_idr] =
                    margin_values(&row.margin_type, row.percent_bp, row.fixed_idr)?;
                let ev = event(
                    EventCode::E14,
                    "margin_rule_cancel",
                    &tx_actor,
                    &MARGIN_POLICY,
                    rule_id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", Some(Value::Uuid(partner_id)), None),
                        FieldChange::new("margin_type", b_type, None),
                        FieldChange::new("percent_bp", b_bp, None),
                        FieldChange::new("fixed_idr", b_idr, None),
                        FieldChange::new(
                            "effective_from",
                            ts_value(Some(row.effective_from)),
                            None,
                        ),
                        FieldChange::new("deleted_at", None, ts_value(Some(deleted_at))),
                        FieldChange::changed("delete_reason"),
                    ],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )
}

/// Membatalkan biaya rekanan mendatang yang belum berlaku (TD-674, US-810 AC1, DD §0.8 butir 2); aturan sama dengan
/// [`cancel_margin_rule`]. Hanya Keuangan.
pub(super) async fn cancel_partner_fee_rule(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    rule_id: Uuid,
    reason: String,
) -> Result<(), CatalogError> {
    gate(
        principal,
        &[AdminSubRole::Finance],
        PARTNER_FEE_CANCEL_ROUTE,
    )?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                if repo::lock_partner_type(conn, partner_id).await?.is_none() {
                    return Err(CatalogError::NotFound);
                }
                let row = cancellable(
                    repo::lock_partner_fee_rule_for_cancel(conn, partner_id, rule_id).await?,
                )?;
                let deleted_at = repo::cancel_partner_fee_rule(conn, rule_id, me, &reason)
                    .await
                    .map_err(cancel_db_error)?
                    .ok_or(CatalogError::Conflict)?;
                let [b_type, b_amount] = partner_fee_values(&row.fee_type, row.amount_idr)?;
                let ev = event(
                    EventCode::E14,
                    "partner_fee_rule_cancel",
                    &tx_actor,
                    &PARTNER_FEE_POLICY,
                    rule_id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", Some(Value::Uuid(partner_id)), None),
                        FieldChange::new("fee_type", b_type, None),
                        FieldChange::new("amount_idr", b_amount, None),
                        FieldChange::new(
                            "effective_from",
                            ts_value(Some(row.effective_from)),
                            None,
                        ),
                        FieldChange::new("deleted_at", None, ts_value(Some(deleted_at))),
                        FieldChange::changed("delete_reason"),
                    ],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )
}

/// Mengisi profil pajak klinik (US-1926 AC1). E-14 dengan nilai berlaku sebelumnya; NPWP hanya 4 digit terakhir.
#[allow(clippy::too_many_arguments)] // satu use case dengan isian yang sudah divalidasi
pub(super) async fn set_partner_tax_profile(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    partner_id: Uuid,
    is_pkp: bool,
    npwp: Option<Sensitive<String>>,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], ACCOUNT_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                if repo::lock_partner_legal_name(conn, partner_id)
                    .await?
                    .is_none()
                {
                    return Err(CatalogError::NotFound);
                }
                let before = repo::current_partner_tax_profile(conn, partner_id).await?;
                let id = new_id();
                let npwp_plain = npwp.as_ref().map(|n| n.expose().as_str());
                let at = repo::insert_partner_tax_profile(
                    conn,
                    id,
                    me,
                    partner_id,
                    is_pkp,
                    npwp_plain,
                    effective_from,
                )
                .await?;
                let after_last4 = npwp_plain.map(last4);
                let ev = event(
                    EventCode::E14,
                    "partner_tax_profile_set",
                    &tx_actor,
                    &PARTNER_TAX_POLICY,
                    id,
                    Some(partner_id),
                    vec![
                        FieldChange::new("partner_id", None, Some(Value::Uuid(partner_id))),
                        FieldChange::new(
                            "is_pkp",
                            before.as_ref().map(|b| Value::Bool(b.is_pkp)),
                            Some(Value::Bool(is_pkp)),
                        ),
                        FieldChange::new(
                            "npwp",
                            before
                                .as_ref()
                                .and_then(|b| digits_value(b.npwp_last4.as_deref())),
                            digits_value(after_last4.as_deref()),
                        ),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

/// Mengisi profil pajak Ruang Sehat (US-1926 AC1).
pub(super) async fn set_platform_tax_profile(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    is_pkp: bool,
    npwp: Option<Sensitive<String>>,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let before = repo::current_platform_tax_profile(conn).await?;
                let id = new_id();
                let npwp_plain = npwp.as_ref().map(|n| n.expose().as_str());
                let at = repo::insert_platform_tax_profile(
                    conn,
                    id,
                    me,
                    is_pkp,
                    npwp_plain,
                    effective_from,
                )
                .await?;
                let after_last4 = npwp_plain.map(last4);
                let ev = event(
                    EventCode::E14,
                    "platform_tax_profile_set",
                    &tx_actor,
                    &PLATFORM_TAX_POLICY,
                    id,
                    None,
                    vec![
                        FieldChange::new(
                            "is_pkp",
                            before.as_ref().map(|b| Value::Bool(b.is_pkp)),
                            Some(Value::Bool(is_pkp)),
                        ),
                        FieldChange::new(
                            "npwp",
                            before
                                .as_ref()
                                .and_then(|b| digits_value(b.npwp_last4.as_deref())),
                            digits_value(after_last4.as_deref()),
                        ),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

/// Mengisi perlakuan PPN satu jenis biaya (US-1926 AC1).
pub(super) async fn set_fee_treatment(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    fee_kind: FeeKind,
    treatment: TaxTreatment,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let before = repo::current_fee_treatment(conn, fee_kind.as_str()).await?;
                let id = new_id();
                let at = repo::insert_fee_treatment(
                    conn,
                    id,
                    me,
                    fee_kind.as_str(),
                    treatment.as_str(),
                    effective_from,
                )
                .await?;
                let ev = event(
                    EventCode::E14,
                    "corporate_fee_tax_treatment_set",
                    &tx_actor,
                    &FEE_TREATMENT_POLICY,
                    id,
                    None,
                    vec![
                        FieldChange::new("fee_kind", None, Some(code_value(fee_kind.as_str())?)),
                        FieldChange::new(
                            "tax_treatment",
                            before.as_deref().map(code_value).transpose()?,
                            Some(code_value(treatment.as_str())?),
                        ),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

// ---------------------------------------------------------------- tarif PPN PB-21 (US-812 AC4)

/// Isian tarif PPN (US-812 AC4, DD A6.8): basis poin 0-10000 (0-100%; batas teknis CHECK `ck_tax_rate_rate_bp`, batas
/// bisnis `[TIDAK DIKETAHUI]` sisa PT-28). Tarif 0% hanya diterima dengan konfirmasi eksplisit (TD-123 butir (8)),
/// supaya 0% tidak tersimpan karena salah ketik; tarif 0 yang tersimpan berbeda dari "belum diatur" (KEPUTUSAN-682).
pub(super) fn tax_rate_input(rate_bp: i64, confirm_zero_rate: bool) -> Result<i32, CatalogError> {
    let bp = i32::try_from(rate_bp)
        .ok()
        .filter(|v| (0..=10_000).contains(v))
        .ok_or_else(|| {
            CatalogError::Validation(vec![field(
                "rate_bp",
                "out_of_range",
                "Tarif harus 0% sampai 100%",
            )])
        })?;
    if bp == 0 && !confirm_zero_rate {
        return Err(CatalogError::Validation(vec![field(
            "confirm_zero_rate",
            "required",
            "Tarif 0% harus dikonfirmasi",
        )]));
    }
    Ok(bp)
}

/// Waktu berlaku yang sudah lampau menurut jam database sesudah kunci (`422`, sama dengan pemeriksaan jam aplikasi).
fn not_in_future() -> CatalogError {
    CatalogError::Validation(vec![field(
        "effective_from",
        "not_in_future",
        "Tanggal mulai berlaku tidak boleh lampau. Kosongkan untuk berlaku segera",
    )])
}

/// Mengatur tarif PPN PB-21 (US-812 AC4, CR-013): baris berlaku-mulai baru (segera atau tanggal mendatang), baris lama
/// tetap sebagai riwayat. Hanya Keuangan (rute + use case). Penulis diserialkan kunci deret; waktu "segera" =
/// `clock_timestamp()` sesudah kunci dan waktu mendatang diperiksa lagi terhadap jam database (TD-123 F-2/F-3); waktu
/// berlaku yang sudah dipakai tarif lain `409 3005` (K-5). E-14 dengan tarif yang berlaku tepat sebelumnya, di transaksi
/// yang sama. Pesanan yang harganya sudah terkunci tidak berubah (AB-17): harga terkunci menyimpan tarif yang berlaku saat
/// dikunci.
pub(super) async fn set_tax_rate(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    rate_bp: i32,
    effective_from: Option<OffsetDateTime>,
) -> Result<EffectiveSaved, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_RATE_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                repo::lock_tax_rate_series(conn).await?;
                if let Some(t) = effective_from {
                    if !repo::is_after_db_clock(conn, t).await? {
                        return Err(not_in_future());
                    }
                    if repo::tax_rate_exists_at(conn, t).await? {
                        return Err(CatalogError::Conflict);
                    }
                }
                let id = new_id();
                let at = repo::insert_tax_rate(conn, id, me, rate_bp, effective_from).await?;
                let before = repo::tax_rate_before(conn, at).await?;
                let ev = event(
                    EventCode::E14,
                    "tax_rate_set",
                    &tx_actor,
                    &TAX_RATE_POLICY,
                    id,
                    None,
                    vec![
                        FieldChange::new(
                            "rate_bp",
                            before.map(|b| Value::Int(i64::from(b))),
                            Some(Value::Int(i64::from(rate_bp))),
                        ),
                        FieldChange::new("effective_from", None, ts_value(Some(at))),
                    ],
                    &ctx,
                )?;
                Ok((
                    EffectiveSaved {
                        id,
                        effective_from: at,
                    },
                    vec![ev],
                ))
            })
        })
        .await,
    )
}

/// Riwayat tarif PPN berpaginasi cursor, terbaru dulu (US-812 AC4 "tersimpan dengan riwayat"). Hanya Keuangan, sama
/// dengan pengaturan pajak lain.
pub(super) async fn tax_rate_history(
    pool: &PgPool,
    principal: &Principal,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<HistoryPage<TaxRateHistoryRow>, CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_RATE_ROUTE)?;
    let limit = history_page_size(limit)?;
    let after = cursor.map(parse_history_cursor).transpose()?;
    let mut conn = pool.acquire().await?;
    let rows = repo::tax_rate_page(&mut conn, after, limit.saturating_add(1)).await?;
    page_of(rows, limit, |r| (r.effective_from, r.id))
}

/// Membatalkan tarif PPN mendatang yang belum berlaku (US-812 AC4, DD §0.8 butir 2, TD-123 K-2): hapus lunak satu arah
/// beraktor dengan alasan; pola [`cancel_margin_rule`]. Hanya Keuangan. ID tidak ada `404`; sudah berlaku atau sudah
/// dibatalkan `409 3005`. E-14 memuat tarif yang dibatalkan; alasan hanya nama field.
pub(super) async fn cancel_tax_rate(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    rate_id: Uuid,
    reason: String,
) -> Result<(), CatalogError> {
    gate(principal, &[AdminSubRole::Finance], TAX_RATE_CANCEL_ROUTE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    audited(
        in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                repo::lock_tax_rate_series(conn).await?;
                let row = cancellable(repo::lock_tax_rate_for_cancel(conn, rate_id).await?)?;
                let deleted_at = repo::cancel_tax_rate(conn, rate_id, me, &reason)
                    .await
                    .map_err(cancel_db_error)?
                    .ok_or(CatalogError::Conflict)?;
                let ev = event(
                    EventCode::E14,
                    "tax_rate_cancel",
                    &tx_actor,
                    &TAX_RATE_POLICY,
                    rate_id,
                    None,
                    vec![
                        FieldChange::new("rate_bp", Some(Value::Int(i64::from(row.rate_bp))), None),
                        FieldChange::new(
                            "effective_from",
                            ts_value(Some(row.effective_from)),
                            None,
                        ),
                        FieldChange::new("deleted_at", None, ts_value(Some(deleted_at))),
                        FieldChange::changed("delete_reason"),
                    ],
                    &ctx,
                )?;
                Ok(((), vec![ev]))
            })
        })
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(e: CatalogError) -> Vec<(String, String)> {
        match e {
            CatalogError::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other}"),
        }
    }

    // trace: US-812 AC4 (batas teknis 0-100%), TD-123 butir (8) (tarif 0 wajib konfirmasi eksplisit)
    #[test]
    fn tax_rate_input_bounds_and_zero_confirmation() {
        assert_eq!(tax_rate_input(1, false).unwrap(), 1);
        assert_eq!(tax_rate_input(10_000, false).unwrap(), 10_000);
        assert_eq!(tax_rate_input(0, true).unwrap(), 0);
        assert_eq!(
            codes(tax_rate_input(0, false).unwrap_err()),
            vec![("confirm_zero_rate".into(), "required".into())]
        );
        for bad in [-1, 10_001, i64::from(i32::MAX) + 1, i64::MIN] {
            assert_eq!(
                codes(tax_rate_input(bad, true).unwrap_err()),
                vec![("rate_bp".into(), "out_of_range".into())],
                "{bad}"
            );
        }
    }

    // trace: US-809 AC1 (persen 0-100, nominal Rp0 ke atas, nilai harus sesuai jenis)
    #[test]
    fn margin_input_accepts_bounds_and_rejects_mismatched_values() {
        assert_eq!(
            margin_input("percent", Some(0), None).unwrap(),
            Margin::PercentBp(0)
        );
        assert_eq!(
            margin_input("percent", Some(10_000), None).unwrap(),
            Margin::PercentBp(10_000)
        );
        assert_eq!(
            margin_input("fixed", None, Some(PRICE_MAX_IDR)).unwrap(),
            Margin::FixedIdr(PRICE_MAX_IDR)
        );
        let bad = [
            ("percent", Some(10_001), None, "percent_bp", "out_of_range"),
            ("percent", Some(-1), None, "percent_bp", "out_of_range"),
            (
                "percent",
                Some(i64::MAX),
                None,
                "percent_bp",
                "out_of_range",
            ),
            ("percent", None, None, "percent_bp", "required"),
            ("percent", Some(1), Some(1), "fixed_idr", "not_allowed"),
            ("fixed", None, Some(-1), "fixed_idr", "out_of_range"),
            (
                "fixed",
                None,
                Some(PRICE_MAX_IDR + 1),
                "fixed_idr",
                "out_of_range",
            ),
            ("fixed", None, None, "fixed_idr", "required"),
            ("fixed", Some(1), Some(1), "percent_bp", "not_allowed"),
            ("markup", Some(1), None, "margin_type", "invalid"),
        ];
        for (kind, bp, idr, f, c) in bad {
            assert_eq!(
                codes(margin_input(kind, bp, idr).unwrap_err()),
                [(f.to_string(), c.to_string())],
                "{kind} {bp:?} {idr:?}"
            );
        }
    }

    // trace: US-810 AC1 (jenis tidak ada/langganan/per pendaftaran; nilai Rp0 ke atas hanya untuk jenis berbayar)
    #[test]
    fn partner_fee_input_accepts_bounds_and_rejects_mismatched_values() {
        assert_eq!(partner_fee_input("none", None).unwrap(), PartnerFee::None);
        assert_eq!(
            partner_fee_input("monthly_subscription", Some(0)).unwrap(),
            PartnerFee::MonthlySubscription(0)
        );
        assert_eq!(
            partner_fee_input("per_registration", Some(PRICE_MAX_IDR)).unwrap(),
            PartnerFee::PerRegistration(PRICE_MAX_IDR)
        );
        let bad = [
            ("none", Some(0), "amount_idr", "not_allowed"),
            ("monthly_subscription", None, "amount_idr", "required"),
            ("per_registration", Some(-1), "amount_idr", "out_of_range"),
            (
                "monthly_subscription",
                Some(PRICE_MAX_IDR + 1),
                "amount_idr",
                "out_of_range",
            ),
            ("percent", Some(1), "fee_type", "invalid"),
            ("", None, "fee_type", "invalid"),
        ];
        for (kind, amount, f, c) in bad {
            assert_eq!(
                codes(partner_fee_input(kind, amount).unwrap_err()),
                [(f.to_string(), c.to_string())],
                "{kind} {amount:?}"
            );
        }
        assert_eq!(
            PartnerFee::MonthlySubscription(5).columns(),
            ("monthly_subscription", Some(5))
        );
        assert_eq!(PartnerFee::None.columns(), ("none", None));
    }

    // trace: US-810 AC1 (hanya klinik dan lab)
    #[test]
    fn partner_fee_only_for_clinic_and_lab() {
        assert!(partner_fee_eligible("clinic"));
        assert!(partner_fee_eligible("lab"));
        for t in [
            "pharmacy",
            "beauty_store",
            "medical_device_store",
            "Clinic",
            "",
        ] {
            assert!(!partner_fee_eligible(t), "{t}");
        }
    }

    // trace: US-1923 AC1 (bank, pemilik, nomor, ID settlement, dokumen wajib)
    #[test]
    fn account_input_is_validated_and_normalised() {
        let slot = new_id().to_string();
        let ok = account_input(
            "  Bank  Contoh ",
            " PT  Klinik ",
            "1234-5678 90",
            " SETTLE.01 ",
            &slot,
        )
        .unwrap();
        assert_eq!(ok.bank_name, "Bank Contoh");
        assert_eq!(ok.account_holder_name, "PT Klinik");
        assert_eq!(ok.account_number.expose(), "1234567890");
        assert_eq!(ok.settlement_id, "SETTLE.01");
        assert_eq!(last4(ok.account_number.expose()), "7890");
        let bad = account_input("", " ", "12a45", "dengan spasi", "bukan-uuid").unwrap_err();
        assert_eq!(
            codes(bad),
            [
                ("bank_name".into(), "out_of_range".into()),
                ("account_holder_name".into(), "out_of_range".into()),
                ("account_number".into(), "invalid_format".into()),
                ("settlement_id".into(), "invalid_format".into()),
                ("upload_slot_id".into(), "invalid_format".into()),
            ]
        );
        for n in ["1234", &"1".repeat(35)] {
            assert!(account_input("B", "P", n, "S", &slot).is_err(), "{n}");
        }
        assert!(account_input("B", "P", "12345", &"S".repeat(64), &slot).is_ok());
        assert!(account_input("B", "P", "12345", &"S".repeat(65), &slot).is_err());
    }

    // trace: US-1923 AC4 (nama pemilik berbeda dari nama badan)
    #[test]
    fn holder_name_comparison_ignores_case_spacing_and_punctuation() {
        assert!(same_holder("pt. klinik  sehat", "PT Klinik Sehat"));
        assert!(same_holder("PT KLINIK SEHAT", "PT. Klinik Sehat"));
        assert!(!same_holder("Yayasan Klinik Sehat", "PT Klinik Sehat"));
        assert!(!same_holder("PT Klinik Sehat Abadi", "PT Klinik Sehat"));
    }

    // trace: US-1923 AC2 (centang Verified DOKU), AC4 (alasan), penolakan wajib kode alasan
    #[test]
    fn decision_input_requires_check_reason_code_and_bounded_reason() {
        let ok = decision_input(
            AccountDecision::Approve {
                gateway_verified_checked: true,
            },
            Some("  Rekening yayasan  "),
        )
        .unwrap();
        assert_eq!(ok.1.as_deref(), Some("Rekening yayasan"));
        assert_eq!(
            codes(
                decision_input(
                    AccountDecision::Approve {
                        gateway_verified_checked: false
                    },
                    None
                )
                .unwrap_err()
            ),
            [("gateway_verified_checked".into(), "required".into())]
        );
        assert_eq!(
            codes(decision_input(AccountDecision::Reject { reason: None }, None).unwrap_err()),
            [("reason_code".into(), "required".into())]
        );
        assert_eq!(
            codes(
                decision_input(
                    AccountDecision::Reject {
                        reason: Some(RejectReason::Other)
                    },
                    Some("x")
                )
                .unwrap_err()
            ),
            [("holder_mismatch_reason".into(), "not_allowed".into())]
        );
        assert!(
            decision_input(
                AccountDecision::Approve {
                    gateway_verified_checked: true
                },
                Some(&"a".repeat(501))
            )
            .is_err()
        );
        // Alasan kosong setelah dirapikan = tanpa alasan.
        assert_eq!(
            decision_input(
                AccountDecision::Approve {
                    gateway_verified_checked: true
                },
                Some("   ")
            )
            .unwrap()
            .1,
            None
        );
    }

    // trace: US-1926 AC1 (NPWP wajib bila PKP, 16 angka; KEPUTUSAN-1628 tanpa nilai karangan)
    #[test]
    fn npwp_is_required_for_pkp_and_must_be_sixteen_digits() {
        assert_eq!(
            tax_profile_input(true, Some("01.234.567.8-901.2345"))
                .unwrap()
                .map(|n| n.expose().clone()),
            Some("0123456789012345".to_string())
        );
        assert!(tax_profile_input(false, None).unwrap().is_none());
        assert!(tax_profile_input(false, Some("  ")).unwrap().is_none());
        assert_eq!(
            codes(tax_profile_input(true, None).unwrap_err()),
            [("npwp".into(), "required".into())]
        );
        for bad in ["123", "01234567890123456", "0123456789012abc"] {
            assert_eq!(
                codes(tax_profile_input(false, Some(bad)).unwrap_err()),
                [("npwp".into(), "invalid_format".into())],
                "{bad}"
            );
        }
    }

    // trace: US-1926 AC1 (segera atau tanggal mendatang, tanpa tanggal lampau)
    #[test]
    fn effective_from_is_now_or_future_only() {
        let now = OffsetDateTime::parse(
            "2026-12-09T05:00:00Z",
            &time::format_description::well_known::Rfc3339,
        )
        .unwrap();
        assert_eq!(effective_from_input(None, now).unwrap(), None);
        assert_eq!(effective_from_input(Some(" "), now).unwrap(), None);
        assert!(
            effective_from_input(Some("2026-12-10T00:00:00+07:00"), now)
                .unwrap()
                .is_some()
        );
        assert_eq!(
            codes(effective_from_input(Some("2026-12-09T05:00:00Z"), now).unwrap_err()),
            [("effective_from".into(), "not_in_future".into())]
        );
        assert_eq!(
            codes(effective_from_input(Some("2026-12-01"), now).unwrap_err()),
            [("effective_from".into(), "invalid_format".into())]
        );
    }

    #[test]
    fn audit_policies_are_valid_and_fee_kind_codes_match_check() {
        for p in [
            &ACCOUNT_POLICY,
            &AGREEMENT_POLICY,
            &PARTNER_TAX_POLICY,
            &PLATFORM_TAX_POLICY,
            &FEE_TREATMENT_POLICY,
            &MARGIN_POLICY,
            &PARTNER_FEE_POLICY,
        ] {
            assert!(p.validate().is_ok(), "{}", p.object_type());
        }
        assert_eq!(FeeKind::PlatformFee.as_str(), "platform_fee");
        assert_eq!(FeeKind::PaymentFee.as_str(), "payment_fee");
    }

    // trace: TD-655 (riwayat berpaginasi cursor; ukuran halaman 1-100, bawaan 20)
    #[test]
    fn history_cursor_round_trips_and_page_size_is_bounded() {
        let at = time::macros::datetime!(2027-03-01 01:02:03.456789 UTC);
        let id = new_id();
        assert_eq!(
            parse_history_cursor(&history_cursor(at, id)).unwrap(),
            (at, id)
        );
        let nil = "00000000-0000-0000-0000-000000000000";
        for bad in [
            String::new(),
            "x".to_string(),
            "1.x".to_string(),
            format!("x.{nil}"),
            "1.2.3".to_string(),
            format!("{}.{nil}", "9".repeat(40)),
        ] {
            assert_eq!(
                codes(parse_history_cursor(&bad).unwrap_err()),
                [("cursor".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(history_page_size(None).unwrap(), HISTORY_DEFAULT_PAGE);
        assert_eq!(history_page_size(Some(1)).unwrap(), 1);
        assert_eq!(history_page_size(Some(100)).unwrap(), 100);
        for n in [0, -1, 101] {
            assert_eq!(
                codes(history_page_size(Some(n)).unwrap_err()),
                [("limit".into(), "out_of_range".into())]
            );
        }
        let row = |n: u128| (at, Uuid::from_u128(n));
        let page = page_of(vec![row(3), row(2), row(1)], 2, |r| *r).unwrap();
        assert_eq!((page.rows, page.next), (vec![row(3), row(2)], Some(row(2))));
        let last = page_of(vec![row(1)], 2, |r| *r).unwrap();
        assert_eq!((last.rows, last.next), (vec![row(1)], None));
    }

    // trace: TD-674 (alasan pembatalan wajib 1-500 karakter, sama dengan CHECK *_reason_length)
    #[test]
    fn cancel_reason_is_trimmed_and_bounded() {
        assert_eq!(
            cancel_reason_input("  salah tanggal ").unwrap(),
            "salah tanggal"
        );
        for bad in ["", "   ", &"x".repeat(501)] {
            assert_eq!(
                codes(cancel_reason_input(bad).unwrap_err()),
                [("reason".into(), "invalid_length".into())]
            );
        }
        assert!(cancel_reason_input(&"é".repeat(500)).is_ok());
    }

    // trace: TD-674 (sudah dibatalkan atau sudah berlaku = 409 3005; tidak ada = 404)
    #[test]
    fn cancellable_maps_state_to_not_found_or_conflict() {
        let t = |deleted, pending| {
            Some(repo::CancelTarget {
                row: 7_u8,
                deleted,
                pending,
            })
        };
        assert!(matches!(
            cancellable::<u8>(None),
            Err(CatalogError::NotFound)
        ));
        assert!(matches!(
            cancellable(t(true, true)),
            Err(CatalogError::Conflict)
        ));
        assert!(matches!(
            cancellable(t(false, false)),
            Err(CatalogError::Conflict)
        ));
        assert!(matches!(
            cancellable(t(true, false)),
            Err(CatalogError::Conflict)
        ));
        assert_eq!(cancellable(t(false, true)).unwrap(), 7);
    }
}
