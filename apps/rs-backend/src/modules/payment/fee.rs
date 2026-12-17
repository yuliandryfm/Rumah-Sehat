//! Tarif biaya layanan pembayaran per metode dan perhitungannya untuk invoice korporat (CR-057 Paket 1C; T1 harga dan
//! pembayaran ADR-015, ADR-036 butir 1, 2, 5; US-1927; DD A6.4). Aturan murni tanpa I/O dan tanpa jam sistem
//! (coding-standards §1.2).
//!
//! - Rumus tarif ([`FeeFormula::amount`]): biaya = komponen tetap + pembulatan setengah ke atas (dasar × basis poin /
//!   10000) ke Rupiah penuh (pola KEPUTUSAN-673/676; ADR-036 butir 1 dan 5). Margin tidak dikenakan atas biaya metode
//!   (AB-11a).
//! - Pembebanan korporat ([`corporate_charge`]): metode non-QRIS dibebankan ke HR (`payer`) dan ditambahkan di atas
//!   nominal invoice yang tidak berubah (`invoice_amount + payer_fee = amount`, ADR-036 butir 5); QRIS selalu Rp0 bagi
//!   HR dan MDR terkonfigurasi = tarif QRIS × **total invoice** dipotong dari bagian klinik (`partner_share`,
//!   KEPUTUSAN-1622, KEPUTUSAN-1647, AB-12/AB-22 varian korporat, [SRC-24]).
//! - Bagian klinik ([`corporate_clinic_share`]) = harga klinik × jumlah ditagih + PPN bagian klinik − MDR QRIS
//!   terkonfigurasi (ADR-036 butir 1, KEPUTUSAN-1625).
//! - Penjaga split ([`clinic_share_fits`]): bagian klinik harus positif dan muat dalam perkiraan Net Settlement
//!   (nominal dibayar − biaya metode menurut tarif berlaku), karena split yang tidak muat tidak dijalankan DOKU dan
//!   seluruh dana jatuh ke rekening utama [SRC-1946] (ADR-036 butir 2).
//! - Validasi isian Keuangan ([`fee_terms`]): kode metode segmen korporat hanya VA, QRIS, kartu kredit (`[USER]` P3,
//!   KEPUTUSAN-1610); QRIS hanya `partner_share`, non-QRIS hanya `payer` (US-1927 AC2, `1001`). Segmen pasien
//!   (TD-749(g), AB-12, KEPUTUSAN-1802): kode metode DOKU apa pun yang berformat sah (daftar metode pasien
//!   `[TIDAK DIKETAHUI]` sampai PT-36, AB-25); QRIS hanya `partner_share`, non-QRIS hanya `patient`.
//!
//! Tarif dan daftar metode tidak pernah ada di kode: dibaca dari `payment_method_fee` yang diisi Keuangan. Metode tanpa
//! tarif berlaku untuk suatu segmen tidak ditawarkan (US-1927 AC3, KEPUTUSAN-1802); tidak ada nilai awal (PT-36).

use envelope::FieldError;
use foundation::{Idr, Uuid};
use time::OffsetDateTime;

/// Kode metode QRIS di DOKU Checkout (`payment.payment_method_types`) [SRC-1947].
pub const QRIS_METHOD_CODE: &str = "QRIS";
/// Kode metode kartu kredit di DOKU Checkout [SRC-1947].
pub const CREDIT_CARD_METHOD_CODE: &str = "CREDIT_CARD";
/// Awalan kode virtual account per bank di DOKU Checkout (contoh `VIRTUAL_ACCOUNT_BCA`) [SRC-1947].
pub const VIRTUAL_ACCOUNT_PREFIX: &str = "VIRTUAL_ACCOUNT_";
/// Batas atas komponen tetap (sama dengan batas nominal tabel uang, `ck_payment_method_fee_fixed_idr`).
pub const MAX_FIXED_IDR: i64 = 999_999_999_999;
/// Basis poin penuh (100%).
pub const FULL_BP: i32 = 10_000;
/// Panjang maksimum nama tampilan metode (`ck_payment_method_fee_display_name`).
pub const DISPLAY_NAME_MAX_CHARS: usize = 100;

/// Segmen pembayar tarif (`payment_method_fee.segment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeSegment {
    /// Invoice korporat (ADR-036 butir 5).
    Corporate,
    /// Pesanan pasien (AB-12, US-801 AC1; dibaca US-802 slice 2, diisi Keuangan di Back Office TD-749(g)).
    Patient,
}

impl FeeSegment {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Corporate => "corporate",
            Self::Patient => "patient",
        }
    }
}

/// Pihak yang menanggung biaya metode (`payment_method_fee.charged_to`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargedTo {
    /// Ditambahkan ke total pasien (segmen pasien, AB-12).
    Patient,
    /// Dipotong dari bagian rekanan/klinik (MDR QRIS, AB-12/AB-22).
    PartnerShare,
    /// Ditambahkan ke tagihan HR saat memilih metode (segmen korporat, ADR-036 butir 5).
    Payer,
}

impl ChargedTo {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::PartnerShare => "partner_share",
            Self::Payer => "payer",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (galat data).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "patient" => Some(Self::Patient),
            "partner_share" => Some(Self::PartnerShare),
            "payer" => Some(Self::Payer),
            _ => None,
        }
    }
}

/// Rumus tarif satu metode (`fee_type`, `fixed_idr`, `percent_bp`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeFormula {
    /// Tanpa biaya.
    None,
    /// Nominal tetap per transaksi.
    Fixed {
        /// Rupiah per transaksi.
        fixed_idr: i64,
    },
    /// Persen dari dasar.
    Percent {
        /// Basis poin (1 bp = 0,01%).
        percent_bp: i32,
    },
    /// Nominal tetap ditambah persen dari dasar.
    FixedPlusPercent {
        /// Rupiah per transaksi.
        fixed_idr: i64,
        /// Basis poin.
        percent_bp: i32,
    },
}

/// Galat perhitungan tarif.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeError {
    /// Dasar perhitungan bukan nominal positif.
    InvalidBase,
    /// Komponen di luar rentang tabel (data rusak).
    InvalidFormula,
    /// Hasil di luar rentang `i64`.
    Overflow,
}

impl FeeFormula {
    /// Rumus dari kolom database; kombinasi yang tidak sah (seharusnya ditolak `ck_payment_method_fee_components`) =
    /// `None`.
    pub fn from_parts(
        fee_type: &str,
        fixed_idr: Option<i64>,
        percent_bp: Option<i32>,
    ) -> Option<Self> {
        let f = match (fee_type, fixed_idr, percent_bp) {
            ("none", None, None) => Self::None,
            ("fixed", Some(fixed_idr), None) => Self::Fixed { fixed_idr },
            ("percent", None, Some(percent_bp)) => Self::Percent { percent_bp },
            ("fixed_plus_percent", Some(fixed_idr), Some(percent_bp)) => Self::FixedPlusPercent {
                fixed_idr,
                percent_bp,
            },
            _ => return None,
        };
        f.is_in_range().then_some(f)
    }

    /// Kolom database (`fee_type`, `fixed_idr`, `percent_bp`).
    pub const fn parts(self) -> (&'static str, Option<i64>, Option<i32>) {
        match self {
            Self::None => ("none", None, None),
            Self::Fixed { fixed_idr } => ("fixed", Some(fixed_idr), None),
            Self::Percent { percent_bp } => ("percent", None, Some(percent_bp)),
            Self::FixedPlusPercent {
                fixed_idr,
                percent_bp,
            } => ("fixed_plus_percent", Some(fixed_idr), Some(percent_bp)),
        }
    }

    fn is_in_range(self) -> bool {
        let (_, fixed, bp) = self.parts();
        fixed.is_none_or(|f| (0..=MAX_FIXED_IDR).contains(&f))
            && bp.is_none_or(|b| (0..=FULL_BP).contains(&b))
    }

    /// Biaya atas dasar `base` (nominal positif): komponen tetap + persen dibulatkan ke Rupiah penuh setengah ke atas.
    pub fn amount(self, base: Idr) -> Result<Idr, FeeError> {
        if base.get() <= 0 {
            return Err(FeeError::InvalidBase);
        }
        if !self.is_in_range() {
            return Err(FeeError::InvalidFormula);
        }
        let (_, fixed, bp) = self.parts();
        let percent_part = match bp {
            None => 0,
            Some(bp) => {
                // floor((dasar × bp + 5000) / 10000) dalam i128: tidak meluap untuk dasar i64 dan bp ≤ 10000.
                let v = (i128::from(base.get()) * i128::from(bp) + 5_000) / 10_000;
                i64::try_from(v).map_err(|_| FeeError::Overflow)?
            }
        };
        Idr::new(fixed.unwrap_or(0))
            .checked_add(Idr::new(percent_part))
            .map_err(|_| FeeError::Overflow)
    }
}

/// Satu tarif berlaku (baris `payment_method_fee`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MethodFee {
    /// `payment_method_fee.id` (dirujuk percobaan pembayaran Paket 3 sebagai tarif terkunci).
    pub id: Uuid,
    /// Kode metode penyedia (`payment.payment_method_types` DOKU) [SRC-1947].
    pub method_code: String,
    /// Nama tampilan metode untuk HR.
    pub display_name: String,
    /// Rumus tarif.
    pub formula: FeeFormula,
    /// Pihak yang menanggung.
    pub charged_to: ChargedTo,
    /// Mulai berlaku.
    pub effective_from: OffsetDateTime,
}

impl MethodFee {
    /// Metode QRIS.
    pub fn is_qris(&self) -> bool {
        self.method_code == QRIS_METHOD_CODE
    }
}

/// Biaya satu metode untuk satu invoice korporat, dihitung server (ADR-036 butir 1, 5, 12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateMethodCharge {
    /// Tarif yang dipakai (dikunci pada percobaan, US-1927 AC1).
    pub fee_id: Uuid,
    /// Kode metode.
    pub method_code: String,
    /// Nama tampilan metode.
    pub display_name: String,
    /// Nominal invoice (tidak berubah, `[USER]` P4).
    pub invoice_amount: Idr,
    /// Biaya layanan pembayaran yang ditambahkan ke tagihan HR (Rp0 untuk QRIS).
    pub payer_fee: Idr,
    /// MDR QRIS terkonfigurasi yang dipotong dari bagian klinik (Rp0 untuk non-QRIS).
    pub partner_share_deduction: Idr,
    /// Nominal yang dibayar HR = nominal invoice + biaya HR.
    pub amount: Idr,
}

/// Galat biaya korporat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorporateChargeError {
    /// Total invoice bukan nominal positif.
    InvalidInvoiceAmount,
    /// Tarif tidak sah untuk segmen korporat (QRIS dibebankan ke pembayar, non-QRIS dipotong dari klinik, atau segmen
    /// pasien). Seharusnya ditolak CHECK; metode diperlakukan tidak tersedia (gagal tertutup).
    Misconfigured,
    /// Luapan aritmetika.
    Overflow,
}

impl From<FeeError> for CorporateChargeError {
    fn from(e: FeeError) -> Self {
        match e {
            FeeError::InvalidBase => Self::InvalidInvoiceAmount,
            FeeError::InvalidFormula => Self::Misconfigured,
            FeeError::Overflow => Self::Overflow,
        }
    }
}

/// Biaya metode `fee` untuk invoice korporat bertotal `invoice_total` (ADR-036 butir 1 dan 5, US-1927 AC4):
/// non-QRIS → HR membayar `invoice_total + biaya` dan bagian klinik utuh; QRIS → HR membayar `invoice_total` dan MDR
/// = tarif × `invoice_total` dipotong dari bagian klinik (KEPUTUSAN-1647).
pub fn corporate_charge(
    fee: &MethodFee,
    invoice_total: Idr,
) -> Result<CorporateMethodCharge, CorporateChargeError> {
    if invoice_total.get() <= 0 {
        return Err(CorporateChargeError::InvalidInvoiceAmount);
    }
    let cost = fee.formula.amount(invoice_total)?;
    let (payer_fee, partner_share_deduction) = match (fee.is_qris(), fee.charged_to) {
        (true, ChargedTo::PartnerShare) => (Idr::ZERO, cost),
        (false, ChargedTo::Payer) => (cost, Idr::ZERO),
        _ => return Err(CorporateChargeError::Misconfigured),
    };
    let amount = invoice_total
        .checked_add(payer_fee)
        .map_err(|_| CorporateChargeError::Overflow)?;
    Ok(CorporateMethodCharge {
        fee_id: fee.id,
        method_code: fee.method_code.clone(),
        display_name: fee.display_name.clone(),
        invoice_amount: invoice_total,
        payer_fee,
        partner_share_deduction,
        amount,
    })
}

/// Biaya setiap metode bertarif untuk invoice korporat, urut nama tampilan. Tarif yang tidak sah untuk segmen korporat
/// dilewati (metode tidak ditawarkan, gagal tertutup, US-1927 AC3); total invoice tidak sah atau luapan = galat.
pub fn corporate_charges(
    fees: &[MethodFee],
    invoice_total: Idr,
) -> Result<Vec<CorporateMethodCharge>, CorporateChargeError> {
    let mut out = Vec::with_capacity(fees.len());
    for f in fees {
        match corporate_charge(f, invoice_total) {
            Ok(c) => out.push(c),
            Err(CorporateChargeError::Misconfigured) => {
                tracing::error!(fee_id = %f.id, "corporate_payment_fee_misconfigured");
            }
            Err(e) => return Err(e),
        }
    }
    out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    Ok(out)
}

/// Bagian klinik = harga klinik × jumlah ditagih (`partner_subtotal`) + PPN bagian klinik − MDR QRIS terkonfigurasi
/// (ADR-036 butir 1, AB-22 korporat). Nilai negatif = luapan logika (`Overflow`), tidak pernah dipotong diam-diam.
pub fn corporate_clinic_share(
    partner_subtotal: Idr,
    partner_tax: Idr,
    charge: &CorporateMethodCharge,
) -> Result<Idr, CorporateChargeError> {
    let share = partner_subtotal
        .checked_add(partner_tax)
        .and_then(|s| s.checked_sub(charge.partner_share_deduction))
        .map_err(|_| CorporateChargeError::Overflow)?;
    if share.get() < 0 {
        return Err(CorporateChargeError::Overflow);
    }
    Ok(share)
}

/// Penjaga split ADR-036 butir 2: bagian klinik positif dan tidak melebihi nominal dibayar dikurangi biaya metode
/// menurut tarif berlaku (perkiraan Net Settlement [SRC-1946]). `false` = pembayaran tidak dibuat (`3151`, Paket 3).
pub fn clinic_share_fits(clinic_share: Idr, charge: &CorporateMethodCharge) -> bool {
    let net = charge
        .amount
        .checked_sub(charge.payer_fee)
        .and_then(|n| n.checked_sub(charge.partner_share_deduction));
    match net {
        Ok(net) => clinic_share.get() > 0 && clinic_share <= net,
        Err(_) => false,
    }
}

// ---------------------------------------------------------------- pembebanan segmen pasien (AB-12)

/// Biaya satu metode untuk satu pesanan pasien (AB-12, US-801 AC1), dihitung server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatientMethodCharge {
    /// Tarif yang dipakai (dikunci pada harga terkunci, `order_price_lock.payment_method_fee_id`).
    pub fee_id: Uuid,
    /// Kode metode.
    pub method_code: String,
    /// Nama tampilan metode.
    pub display_name: String,
    /// Biaya transaksi yang ditambahkan ke total pasien (Rp0 untuk QRIS).
    pub transaction_fee: Idr,
    /// MDR QRIS terkonfigurasi yang dipotong dari bagian rekanan (`None` untuk non-QRIS).
    pub expected_mdr: Option<Idr>,
    /// Total yang dibayar pasien = harga layanan + biaya transaksi.
    pub total: Idr,
}

/// Biaya metode `fee` untuk pesanan pasien berharga layanan `service_total` (AB-12 [DOK]): non-QRIS → biaya
/// ditambahkan ke total pasien (`charged_to = patient`); QRIS → pasien Rp0 dan MDR = tarif × harga layanan dipotong dari
/// bagian rekanan (`charged_to = partner_share`, AB-22). Kombinasi lain = `Misconfigured` (metode tidak ditawarkan).
/// Pembebanan per metode non-QRIS yang berbeda (L-12) belum diputuskan; semua non-QRIS ke pasien sesuai AB-12.
pub fn patient_charge(
    fee: &MethodFee,
    service_total: Idr,
) -> Result<PatientMethodCharge, CorporateChargeError> {
    if service_total.get() <= 0 {
        return Err(CorporateChargeError::InvalidInvoiceAmount);
    }
    let cost = fee.formula.amount(service_total)?;
    let (transaction_fee, expected_mdr) = match (fee.is_qris(), fee.charged_to) {
        (true, ChargedTo::PartnerShare) => (Idr::ZERO, Some(cost)),
        (false, ChargedTo::Patient) => (cost, None),
        _ => return Err(CorporateChargeError::Misconfigured),
    };
    let total = service_total
        .checked_add(transaction_fee)
        .map_err(|_| CorporateChargeError::Overflow)?;
    Ok(PatientMethodCharge {
        fee_id: fee.id,
        method_code: fee.method_code.clone(),
        display_name: fee.display_name.clone(),
        transaction_fee,
        expected_mdr,
        total,
    })
}

/// Biaya setiap metode bertarif untuk pesanan pasien, urut nama tampilan. Tarif tidak sah dilewati (gagal tertutup).
pub fn patient_charges(
    fees: &[MethodFee],
    service_total: Idr,
) -> Result<Vec<PatientMethodCharge>, CorporateChargeError> {
    let mut out = Vec::with_capacity(fees.len());
    for f in fees {
        match patient_charge(f, service_total) {
            Ok(c) => out.push(c),
            Err(CorporateChargeError::Misconfigured) => {
                tracing::error!(fee_id = %f.id, "patient_payment_fee_misconfigured");
            }
            Err(e) => return Err(e),
        }
    }
    out.sort_by(|a, b| a.display_name.cmp(&b.display_name));
    Ok(out)
}

// ---------------------------------------------------------------- validasi isian Keuangan

/// Isian tarif satu segmen dari Back Office (belum divalidasi).
#[derive(Debug, Clone, Copy)]
pub struct FeeInput<'a> {
    /// Kode metode DOKU.
    pub method_code: &'a str,
    /// Nama tampilan.
    pub display_name: &'a str,
    /// `none`, `fixed`, `percent`, `fixed_plus_percent`.
    pub fee_type: &'a str,
    /// Komponen tetap (Rupiah).
    pub fixed_idr: Option<i64>,
    /// Komponen persen (basis poin).
    pub percent_bp: Option<i32>,
    /// Korporat `payer` atau `partner_share`; pasien `patient` atau `partner_share`.
    pub charged_to: &'a str,
}

/// Tarif yang sudah divalidasi untuk segmennya.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeeTerms {
    /// Kode metode (huruf besar).
    pub method_code: String,
    /// Nama tampilan yang dirapikan.
    pub display_name: String,
    /// Rumus.
    pub formula: FeeFormula,
    /// Pembebanan.
    pub charged_to: ChargedTo,
}

fn field(name: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(name, code, message)
}

/// Kode metode korporat yang diterima: QRIS, CREDIT_CARD, atau VIRTUAL_ACCOUNT_<BANK> (`[USER]` P3) dengan format kode
/// penyedia (`ck_payment_method_fee_method_code`, `ck_payment_method_fee_corporate_method`).
pub fn is_corporate_method_code(code: &str) -> bool {
    let family_ok = code == QRIS_METHOD_CODE
        || code == CREDIT_CARD_METHOD_CODE
        || code
            .strip_prefix(VIRTUAL_ACCOUNT_PREFIX)
            .is_some_and(|bank| !bank.is_empty());
    is_method_code_format(code) && family_ok
}

/// Format kode metode penyedia (`ck_payment_method_fee_method_code`: `^[A-Z][A-Z0-9_]{1,63}$`), juga syarat
/// `gateway::PaymentMethodCode`. Satu-satunya batas kode segmen pasien, yang daftar metodenya belum ditetapkan (AB-25,
/// PT-36).
pub fn is_method_code_format(code: &str) -> bool {
    (2..=64).contains(&code.len())
        && code.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
        && code
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Aturan isian per segmen: kode metode yang diterima, pembebanan non-QRIS, dan teks galatnya.
struct SegmentRules {
    method_ok: fn(&str) -> bool,
    method_message: &'static str,
    /// Pembebanan biaya metode selain QRIS (QRIS selalu `partner_share`).
    non_qris: ChargedTo,
    charged_to_message: &'static str,
    qris_message: &'static str,
    non_qris_message: &'static str,
}

const fn rules(segment: FeeSegment) -> SegmentRules {
    match segment {
        FeeSegment::Corporate => SegmentRules {
            method_ok: is_corporate_method_code,
            method_message: "Kode metode harus QRIS, CREDIT_CARD, atau VIRTUAL_ACCOUNT_<BANK> sesuai kode di DOKU",
            non_qris: ChargedTo::Payer,
            charged_to_message: "Pembebanan harus pembayar atau bagian klinik",
            // US-1927 AC2: MDR QRIS tidak boleh dibebankan ke pembayar [SRC-24].
            qris_message: "Biaya QRIS hanya dapat dipotong dari bagian klinik, tidak dibebankan ke pembayar",
            // ADR-036 butir 5: biaya metode non-QRIS korporat dibebankan ke HR.
            non_qris_message: "Biaya metode selain QRIS dibebankan ke pembayar",
        },
        FeeSegment::Patient => SegmentRules {
            method_ok: is_method_code_format,
            method_message: "Kode metode harus huruf besar, angka, atau garis bawah sesuai kode di DOKU, misalnya QRIS, CREDIT_CARD, VIRTUAL_ACCOUNT_BCA",
            non_qris: ChargedTo::Patient,
            charged_to_message: "Pembebanan harus pasien atau bagian rekanan",
            // AB-12, BR-044: pasien tidak dikenai biaya QRIS; MDR dipotong dari bagian rekanan [SRC-24].
            qris_message: "Biaya QRIS hanya dapat dipotong dari bagian rekanan, tidak dibebankan ke pasien",
            // AB-12, KEPUTUSAN-1802: biaya metode non-QRIS ditambahkan ke total pasien.
            non_qris_message: "Biaya metode selain QRIS ditambahkan ke total pasien",
        },
    }
}

/// Memvalidasi isian tarif satu segmen (korporat US-1927 AC1, AC2; pasien AB-12, TD-749(g)). Galat isian = `1001`
/// (422).
pub fn fee_terms(segment: FeeSegment, input: FeeInput<'_>) -> Result<FeeTerms, Vec<FieldError>> {
    let rules = rules(segment);
    let mut errors = Vec::new();
    let method_code = input.method_code.trim().to_string();
    let method_ok = (rules.method_ok)(&method_code);
    if !method_ok {
        errors.push(field("method_code", "invalid_format", rules.method_message));
    }
    let display_name = input
        .display_name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if display_name.is_empty() || display_name.chars().count() > DISPLAY_NAME_MAX_CHARS {
        errors.push(field(
            "display_name",
            "out_of_range",
            "Nama metode wajib diisi, paling banyak 100 karakter",
        ));
    }
    let fixed_ok = |v: i64| (0..=MAX_FIXED_IDR).contains(&v);
    let bp_ok = |v: i32| (0..=FULL_BP).contains(&v);
    let check_fixed =
        |required: bool, errors: &mut Vec<FieldError>| match (required, input.fixed_idr) {
            (true, None) => errors.push(field("fixed_idr", "required", "Biaya tetap wajib diisi")),
            (true, Some(v)) if !fixed_ok(v) => errors.push(field(
                "fixed_idr",
                "out_of_range",
                "Biaya tetap harus 0 sampai 999.999.999.999 rupiah",
            )),
            (false, Some(_)) => errors.push(field(
                "fixed_idr",
                "not_allowed",
                "Biaya tetap tidak dipakai untuk jenis tarif ini",
            )),
            _ => {}
        };
    let check_bp = |required: bool, errors: &mut Vec<FieldError>| match (required, input.percent_bp)
    {
        (true, None) => errors.push(field("percent_bp", "required", "Persentase wajib diisi")),
        (true, Some(v)) if !bp_ok(v) => errors.push(field(
            "percent_bp",
            "out_of_range",
            "Persentase harus 0 sampai 10000 basis poin (0% sampai 100%)",
        )),
        (false, Some(_)) => errors.push(field(
            "percent_bp",
            "not_allowed",
            "Persentase tidak dipakai untuk jenis tarif ini",
        )),
        _ => {}
    };
    let (needs_fixed, needs_bp) = match input.fee_type {
        "none" => (false, false),
        "fixed" => (true, false),
        "percent" => (false, true),
        "fixed_plus_percent" => (true, true),
        _ => {
            errors.push(field(
                "fee_type",
                "invalid_format",
                "Jenis tarif tidak dikenal",
            ));
            (input.fixed_idr.is_some(), input.percent_bp.is_some())
        }
    };
    check_fixed(needs_fixed, &mut errors);
    check_bp(needs_bp, &mut errors);
    let charged_to = match ChargedTo::parse(input.charged_to) {
        Some(c) if c == ChargedTo::PartnerShare || c == rules.non_qris => Some(c),
        _ => {
            errors.push(field(
                "charged_to",
                "invalid_format",
                rules.charged_to_message,
            ));
            None
        }
    };
    let is_qris = method_code == QRIS_METHOD_CODE;
    match charged_to {
        Some(c) if is_qris && c != ChargedTo::PartnerShare => {
            errors.push(field("charged_to", "not_allowed", rules.qris_message));
        }
        Some(ChargedTo::PartnerShare) if !is_qris && method_ok => {
            errors.push(field("charged_to", "not_allowed", rules.non_qris_message));
        }
        _ => {}
    }
    let formula = FeeFormula::from_parts(input.fee_type, input.fixed_idr, input.percent_bp);
    match (errors.is_empty(), formula, charged_to) {
        (true, Some(formula), Some(charged_to)) => Ok(FeeTerms {
            method_code,
            display_name,
            formula,
            charged_to,
        }),
        _ => Err(errors),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fee(code: &str, formula: FeeFormula, charged_to: ChargedTo) -> MethodFee {
        MethodFee {
            id: foundation::new_id(),
            method_code: code.to_string(),
            display_name: code.to_string(),
            formula,
            charged_to,
            effective_from: time::macros::datetime!(2026-12-10 00:00 UTC),
        }
    }

    fn input<'a>(
        method_code: &'a str,
        fee_type: &'a str,
        fixed_idr: Option<i64>,
        percent_bp: Option<i32>,
        charged_to: &'a str,
    ) -> FeeInput<'a> {
        FeeInput {
            method_code,
            display_name: " Metode  Uji ",
            fee_type,
            fixed_idr,
            percent_bp,
            charged_to,
        }
    }

    fn corporate_fee_terms(i: FeeInput<'_>) -> Result<FeeTerms, Vec<FieldError>> {
        fee_terms(FeeSegment::Corporate, i)
    }

    fn patient_fee_terms(i: FeeInput<'_>) -> Result<FeeTerms, Vec<FieldError>> {
        fee_terms(FeeSegment::Patient, i)
    }

    fn codes(r: Result<FeeTerms, Vec<FieldError>>) -> Vec<(String, String)> {
        r.unwrap_err()
            .into_iter()
            .map(|f| (f.field, f.code))
            .collect()
    }

    // trace: ADR-036 butir 5 (pembulatan setengah ke atas, komponen tetap + persen)
    #[test]
    fn formula_rounds_percent_half_up_and_adds_fixed() {
        let base = Idr::new(1_000_050);
        assert_eq!(FeeFormula::None.amount(base), Ok(Idr::ZERO));
        assert_eq!(
            FeeFormula::Fixed { fixed_idr: 4_000 }.amount(base),
            Ok(Idr::new(4_000))
        );
        // 1.000.050 × 0,7% = 7.000,35 → 7.000; 1.000.050 × 0,75% = 7.500,375 → 7.500.
        assert_eq!(
            FeeFormula::Percent { percent_bp: 70 }.amount(base),
            Ok(Idr::new(7_000))
        );
        assert_eq!(
            FeeFormula::Percent { percent_bp: 75 }.amount(base),
            Ok(Idr::new(7_500))
        );
        // Setengah persis dibulatkan ke atas: 1.000.100 × 0,05% = 500,05; 100 × 0,5% = 0,5 → 1.
        assert_eq!(
            FeeFormula::Percent { percent_bp: 50 }.amount(Idr::new(100)),
            Ok(Idr::new(1))
        );
        assert_eq!(
            FeeFormula::Percent { percent_bp: 49 }.amount(Idr::new(100)),
            Ok(Idr::new(0))
        );
        assert_eq!(
            FeeFormula::FixedPlusPercent {
                fixed_idr: 2_000,
                percent_bp: 290
            }
            .amount(Idr::new(1_000_000)),
            Ok(Idr::new(31_000))
        );
        // Dasar terbesar tidak meluap di perkalian (i128).
        assert_eq!(
            FeeFormula::Percent {
                percent_bp: FULL_BP
            }
            .amount(Idr::new(i64::MAX)),
            Ok(Idr::new(i64::MAX))
        );
    }

    // trace: ADR-036 butir 12 (luapan dan data rusak adalah galat, bukan pembulatan diam-diam)
    #[test]
    fn formula_rejects_non_positive_base_out_of_range_parts_and_overflow() {
        assert_eq!(
            FeeFormula::None.amount(Idr::ZERO),
            Err(FeeError::InvalidBase)
        );
        assert_eq!(
            FeeFormula::None.amount(Idr::new(-1)),
            Err(FeeError::InvalidBase)
        );
        assert_eq!(
            FeeFormula::Percent { percent_bp: 10_001 }.amount(Idr::new(10)),
            Err(FeeError::InvalidFormula)
        );
        assert_eq!(
            FeeFormula::Fixed { fixed_idr: -1 }.amount(Idr::new(10)),
            Err(FeeError::InvalidFormula)
        );
        assert_eq!(
            FeeFormula::FixedPlusPercent {
                fixed_idr: MAX_FIXED_IDR,
                percent_bp: FULL_BP
            }
            .amount(Idr::new(i64::MAX)),
            Err(FeeError::Overflow)
        );
    }

    #[test]
    fn formula_parts_round_trip_and_reject_inconsistent_columns() {
        for f in [
            FeeFormula::None,
            FeeFormula::Fixed { fixed_idr: 0 },
            FeeFormula::Percent { percent_bp: 0 },
            FeeFormula::FixedPlusPercent {
                fixed_idr: 1,
                percent_bp: 1,
            },
        ] {
            let (t, a, b) = f.parts();
            assert_eq!(FeeFormula::from_parts(t, a, b), Some(f));
        }
        assert_eq!(FeeFormula::from_parts("none", Some(0), None), None);
        assert_eq!(FeeFormula::from_parts("fixed", None, None), None);
        assert_eq!(FeeFormula::from_parts("percent", Some(1), Some(1)), None);
        assert_eq!(FeeFormula::from_parts("free", None, None), None);
        assert_eq!(FeeFormula::from_parts("percent", None, Some(10_001)), None);
    }

    // trace: US-1927 AC4 (QRIS: HR membayar total tanpa biaya, bagian klinik dikurangi MDR), KEPUTUSAN-1647 (dasar MDR =
    // total invoice), US-1921 AC1 (non-QRIS: biaya ditambahkan, nominal invoice tetap)
    #[test]
    fn corporate_charge_puts_qris_mdr_on_clinic_and_other_fees_on_payer() {
        let total = Idr::new(11_100_000);
        let qris = fee(
            QRIS_METHOD_CODE,
            FeeFormula::Percent { percent_bp: 70 },
            ChargedTo::PartnerShare,
        );
        let c = corporate_charge(&qris, total).unwrap();
        assert_eq!(c.payer_fee, Idr::ZERO);
        assert_eq!(c.amount, total);
        assert_eq!(c.invoice_amount, total);
        assert_eq!(c.partner_share_deduction, Idr::new(77_700));
        assert_eq!(c.fee_id, qris.id);

        let va = fee(
            "VIRTUAL_ACCOUNT_BCA",
            FeeFormula::Fixed { fixed_idr: 4_000 },
            ChargedTo::Payer,
        );
        let c = corporate_charge(&va, total).unwrap();
        assert_eq!(c.payer_fee, Idr::new(4_000));
        assert_eq!(c.partner_share_deduction, Idr::ZERO);
        assert_eq!(c.invoice_amount, total);
        assert_eq!(c.amount, Idr::new(11_104_000));
        assert_eq!(c.invoice_amount.checked_add(c.payer_fee), Ok(c.amount));
    }

    // trace: US-1927 AC2 (QRIS ke pembayar tidak sah), ADR-036 butir 5 (non-QRIS ke klinik tidak sah), butir 12
    #[test]
    fn corporate_charge_rejects_misconfigured_rows_and_bad_totals() {
        let total = Idr::new(1_000);
        let bad = [
            fee(QRIS_METHOD_CODE, FeeFormula::None, ChargedTo::Payer),
            fee("CREDIT_CARD", FeeFormula::None, ChargedTo::PartnerShare),
            fee("CREDIT_CARD", FeeFormula::None, ChargedTo::Patient),
            fee(
                QRIS_METHOD_CODE,
                FeeFormula::Percent { percent_bp: 20_000 },
                ChargedTo::PartnerShare,
            ),
        ];
        for f in &bad {
            assert_eq!(
                corporate_charge(f, total),
                Err(CorporateChargeError::Misconfigured),
                "{f:?}"
            );
        }
        let ok = fee("CREDIT_CARD", FeeFormula::None, ChargedTo::Payer);
        assert_eq!(
            corporate_charge(&ok, Idr::ZERO),
            Err(CorporateChargeError::InvalidInvoiceAmount)
        );
        let big = fee(
            "CREDIT_CARD",
            FeeFormula::Fixed {
                fixed_idr: MAX_FIXED_IDR,
            },
            ChargedTo::Payer,
        );
        assert_eq!(
            corporate_charge(&big, Idr::new(i64::MAX)),
            Err(CorporateChargeError::Overflow)
        );
        // Daftar: baris rusak dilewati (tidak ditawarkan), sisanya urut nama.
        let mut fees = bad.to_vec();
        fees.push(fee(
            "VIRTUAL_ACCOUNT_BRI",
            FeeFormula::None,
            ChargedTo::Payer,
        ));
        fees.push(ok);
        let list = corporate_charges(&fees, total).unwrap();
        assert_eq!(
            list.iter()
                .map(|c| c.method_code.as_str())
                .collect::<Vec<_>>(),
            ["CREDIT_CARD", "VIRTUAL_ACCOUNT_BRI"]
        );
        assert_eq!(corporate_charges(&[], total), Ok(vec![]));
    }

    // trace: ADR-036 butir 1 (bagian klinik) dan butir 2 (penjaga split gagal-tertutup)
    #[test]
    fn clinic_share_subtracts_qris_mdr_and_must_fit_net_settlement() {
        // Harga klinik 10 × 1.000.000, PPN klinik 1.100.000, total invoice 12.210.000 (margin dan PPN Ruang Sehat).
        let subtotal = Idr::new(10_000_000);
        let tax = Idr::new(1_100_000);
        let total = Idr::new(12_210_000);
        let qris = fee(
            QRIS_METHOD_CODE,
            FeeFormula::Percent { percent_bp: 70 },
            ChargedTo::PartnerShare,
        );
        let c = corporate_charge(&qris, total).unwrap();
        // MDR = 0,7% × 12.210.000 = 85.470.
        let share = corporate_clinic_share(subtotal, tax, &c).unwrap();
        assert_eq!(share, Idr::new(11_014_530));
        assert!(clinic_share_fits(share, &c));
        let va = fee(
            "VIRTUAL_ACCOUNT_BCA",
            FeeFormula::Fixed { fixed_idr: 4_000 },
            ChargedTo::Payer,
        );
        let c = corporate_charge(&va, total).unwrap();
        let share = corporate_clinic_share(subtotal, tax, &c).unwrap();
        assert_eq!(share, Idr::new(11_100_000));
        assert!(clinic_share_fits(share, &c));
        // Tidak muat: bagian klinik melebihi nominal dikurangi biaya metode, nol, atau negatif.
        assert!(!clinic_share_fits(Idr::new(12_210_001), &c));
        assert!(clinic_share_fits(Idr::new(12_210_000), &c));
        assert!(!clinic_share_fits(Idr::ZERO, &c));
        let c = corporate_charge(&qris, total).unwrap();
        assert!(!clinic_share_fits(Idr::new(12_210_000 - 85_470 + 1), &c));
        // MDR lebih besar dari bagian klinik = galat, tidak dipotong diam-diam ke nol.
        let mahal = fee(
            QRIS_METHOD_CODE,
            FeeFormula::Percent {
                percent_bp: FULL_BP,
            },
            ChargedTo::PartnerShare,
        );
        let c = corporate_charge(&mahal, total).unwrap();
        assert_eq!(
            corporate_clinic_share(subtotal, tax, &c),
            Err(CorporateChargeError::Overflow)
        );
    }

    // trace: US-1927 AC1 (isian tarif), AC2 (QRIS ke pembayar ditolak 1001), [USER] P3 (VA, QRIS, kartu kredit)
    #[test]
    fn corporate_fee_terms_validate_method_components_and_charged_to() {
        let ok = corporate_fee_terms(input(" QRIS ", "percent", None, Some(70), "partner_share"))
            .unwrap();
        assert_eq!(ok.method_code, "QRIS");
        assert_eq!(ok.display_name, "Metode Uji");
        assert_eq!(ok.formula, FeeFormula::Percent { percent_bp: 70 });
        assert_eq!(ok.charged_to, ChargedTo::PartnerShare);
        let ok = corporate_fee_terms(input(
            "VIRTUAL_ACCOUNT_BANK_MANDIRI",
            "fixed_plus_percent",
            Some(1),
            Some(1),
            "payer",
        ))
        .unwrap();
        assert_eq!(
            ok.formula,
            FeeFormula::FixedPlusPercent {
                fixed_idr: 1,
                percent_bp: 1
            }
        );
        assert!(corporate_fee_terms(input("CREDIT_CARD", "none", None, None, "payer")).is_ok());

        assert_eq!(
            codes(corporate_fee_terms(input(
                "QRIS",
                "percent",
                None,
                Some(70),
                "payer"
            ))),
            [("charged_to".into(), "not_allowed".into())]
        );
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "fixed",
                Some(1),
                None,
                "partner_share"
            ))),
            [("charged_to".into(), "not_allowed".into())]
        );
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "fixed",
                Some(1),
                None,
                "patient"
            ))),
            [("charged_to".into(), "invalid_format".into())]
        );
        for bad in [
            "OVO",
            "VIRTUAL_ACCOUNT_",
            "qris",
            "VIRTUAL ACCOUNT BCA",
            "",
            "Q",
        ] {
            assert_eq!(
                codes(corporate_fee_terms(input(bad, "none", None, None, "payer"))),
                [("method_code".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "fixed",
                None,
                Some(5),
                "payer"
            ))),
            [
                ("fixed_idr".into(), "required".into()),
                ("percent_bp".into(), "not_allowed".into())
            ]
        );
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "percent",
                Some(-1),
                Some(10_001),
                "payer"
            ))),
            [
                ("fixed_idr".into(), "not_allowed".into()),
                ("percent_bp".into(), "out_of_range".into())
            ]
        );
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "fixed",
                Some(MAX_FIXED_IDR + 1),
                None,
                "payer"
            ))),
            [("fixed_idr".into(), "out_of_range".into())]
        );
        assert_eq!(
            codes(corporate_fee_terms(input(
                "CREDIT_CARD",
                "gratis",
                None,
                None,
                "payer"
            ))),
            [("fee_type".into(), "invalid_format".into())]
        );
        let mut long = input("CREDIT_CARD", "none", None, None, "payer");
        let name = "a".repeat(101);
        long.display_name = &name;
        assert_eq!(
            codes(corporate_fee_terms(long)),
            [("display_name".into(), "out_of_range".into())]
        );
        long.display_name = "   ";
        assert_eq!(
            codes(corporate_fee_terms(long)),
            [("display_name".into(), "out_of_range".into())]
        );
    }

    // trace: TD-749(g), AB-12, BR-044, KEPUTUSAN-1802 (QRIS hanya dipotong dari bagian rekanan; non-QRIS ke pasien)
    #[test]
    fn patient_fee_terms_follow_ab12() {
        let ok =
            patient_fee_terms(input("QRIS", "percent", None, Some(70), "partner_share")).unwrap();
        assert_eq!(ok.charged_to, ChargedTo::PartnerShare);
        assert_eq!(ok.formula, FeeFormula::Percent { percent_bp: 70 });
        // Daftar metode pasien belum ditetapkan (AB-25): kode DOKU lain berformat sah diterima.
        for code in [
            "VIRTUAL_ACCOUNT_BCA",
            "CREDIT_CARD",
            "EMONEY_OVO",
            "OVO",
            "QR",
        ] {
            let ok = patient_fee_terms(input(code, "fixed", Some(4_000), None, "patient")).unwrap();
            assert_eq!(ok.method_code, code);
            assert_eq!(ok.charged_to, ChargedTo::Patient);
        }
        assert_eq!(
            codes(patient_fee_terms(input(
                "QRIS",
                "percent",
                None,
                Some(70),
                "patient"
            ))),
            [("charged_to".into(), "not_allowed".into())]
        );
        assert_eq!(
            codes(patient_fee_terms(input(
                "CREDIT_CARD",
                "fixed",
                Some(1),
                None,
                "partner_share"
            ))),
            [("charged_to".into(), "not_allowed".into())]
        );
        for wrong in ["payer", "hr", ""] {
            assert_eq!(
                codes(patient_fee_terms(input(
                    "CREDIT_CARD",
                    "none",
                    None,
                    None,
                    wrong
                ))),
                [("charged_to".into(), "invalid_format".into())],
                "{wrong}"
            );
        }
        for bad in ["", "Q", "qris", "VIRTUAL ACCOUNT BCA", "1QRIS", "_QRIS"] {
            assert_eq!(
                codes(patient_fee_terms(input(bad, "none", None, None, "patient"))),
                [("method_code".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        let long = "A".repeat(65);
        assert_eq!(
            codes(patient_fee_terms(input(
                &long, "none", None, None, "patient"
            ))),
            [("method_code".into(), "invalid_format".into())]
        );
        assert!(patient_fee_terms(input(&long[..64], "none", None, None, "patient")).is_ok());
    }

    // trace: US-801 AC1, AB-12 (QRIS Rp0 bagi pasien + MDR dari bagian rekanan; non-QRIS ditambahkan ke total)
    #[test]
    fn patient_charge_follows_ab12_and_rejects_misconfigured_rows() {
        let base = Idr::new(150_000);
        let va = fee(
            "VIRTUAL_ACCOUNT_BCA",
            FeeFormula::Fixed { fixed_idr: 4_000 },
            ChargedTo::Patient,
        );
        let c = patient_charge(&va, base).unwrap();
        assert_eq!(c.transaction_fee, Idr::new(4_000));
        assert_eq!(c.expected_mdr, None);
        assert_eq!(c.total, Idr::new(154_000));
        let qris = fee(
            QRIS_METHOD_CODE,
            FeeFormula::Percent { percent_bp: 70 },
            ChargedTo::PartnerShare,
        );
        let c = patient_charge(&qris, base).unwrap();
        assert_eq!(c.transaction_fee, Idr::ZERO);
        assert_eq!(c.expected_mdr, Some(Idr::new(1_050)));
        assert_eq!(c.total, base);
        for bad in [
            fee(QRIS_METHOD_CODE, FeeFormula::None, ChargedTo::Patient),
            fee("CREDIT_CARD", FeeFormula::None, ChargedTo::PartnerShare),
            fee("CREDIT_CARD", FeeFormula::None, ChargedTo::Payer),
        ] {
            assert_eq!(
                patient_charge(&bad, base),
                Err(CorporateChargeError::Misconfigured)
            );
        }
        assert_eq!(
            patient_charge(&va, Idr::ZERO),
            Err(CorporateChargeError::InvalidInvoiceAmount)
        );
        let all = patient_charges(
            &[qris, va, fee("QRIS", FeeFormula::None, ChargedTo::Patient)],
            base,
        )
        .unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(FeeSegment::Patient.as_str(), "patient");
    }

    #[test]
    fn codes_match_database_checks() {
        assert_eq!(FeeSegment::Corporate.as_str(), "corporate");
        for c in [
            ChargedTo::Patient,
            ChargedTo::PartnerShare,
            ChargedTo::Payer,
        ] {
            assert_eq!(ChargedTo::parse(c.as_str()), Some(c));
        }
        assert_eq!(ChargedTo::parse("hr"), None);
        assert!(is_corporate_method_code("VIRTUAL_ACCOUNT_BRI"));
        assert!(is_method_code_format("QR"));
        assert!(!is_method_code_format("Q"));
        assert!(!is_corporate_method_code(&format!(
            "VIRTUAL_ACCOUNT_{}",
            "A".repeat(49)
        )));
    }
}
