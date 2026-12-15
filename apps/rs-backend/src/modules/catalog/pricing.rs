//! Tarif PPN PB-21 dan hitungan harga pesanan korporat modul `catalog` tanpa I/O (EN-24, CR-047 Paket 1; T1 harga dan
//! margin, ADR-015): satu baris `tax_rate` (DD A6.8) yang diisi Keuangan, tanpa nilai bawaan (KEPUTUSAN-673).
//!
//! Tanpa tarif berlaku = galat [`TaxRateError::NotSet`], tidak pernah 0% (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).
//! Hitungan PPN (KEPUTUSAN-738 urutan sesudah tanda kena/bebas per layanan):
//! - dasar PPN = total pesanan atas layanan kena PPN, tanpa ongkos kirim dan biaya lain (KEPUTUSAN-673 butir 2-3,
//!   KEPUTUSAN-776); untuk korporat dasar = maks(jumlah peserta, minimal) × harga per peserta (KEPUTUSAN-736,
//!   KEPUTUSAN-737);
//! - sejak CR-057 (ADR-036 butir 4, AB-81) PPN dihitung per pihak: klinik atas harga klinik bila klinik PKP dan
//!   layanan kena PPN, Ruang Sehat atas margin bila Ruang Sehat PKP dan biaya platform kena PPN; masing-masing
//!   dibulatkan ke rupiah terdekat, tepat setengah ke atas (KEPUTUSAN-676). Pengaturan pihak yang belum diisi
//!   menolak ringkasan (3122), tidak pernah 0% (KEPUTUSAN-1628);
//! - layanan bebas PPN tidak masuk dasar; layanan yang belum ditandai tidak dapat dipesan (KEPUTUSAN-674,
//!   KEPUTUSAN-1140).
//!
//! Fungsi ini hanya menghitung, tidak menyimpan. Kolom pajak di harga terkunci pesanan korporat disetujui user
//! (KEPUTUSAN-1145) dan dibuat di CR-047 Paket 3; harga terkunci pasien (A8) tetap tertahan (KEPUTUSAN-669, TD-123).

use super::domain::{self, Margin, PARTICIPANTS_MAX, PackageKind, TaxTreatment};
use super::error::CatalogError;
use foundation::Uuid;
use std::fmt;
use time::OffsetDateTime;

/// Penyebut basis poin (10000 bp = 100%).
const BP_SCALE: i128 = 10_000;

/// Tarif paling tinggi dalam basis poin (batas teknis, KEPUTUSAN-681).
const RATE_BP_MAX: i32 = 10_000;

/// Satu-satunya kode pajak (CHECK `ck_tax_rate_tax_code`, KEPUTUSAN-738).
const TAX_CODE_PPN: &str = "ppn";

/// Tarif PPN PB-21 yang berlaku pada suatu instan (satu baris `tax_rate`, DD A6.8). Penyalinan ke harga terkunci pesanan
/// korporat disetujui user (KEPUTUSAN-1145, dibuat di CR-047 Paket 3); harga terkunci pasien (A8) tetap tertahan
/// (KEPUTUSAN-669, TD-123).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveTaxRate {
    /// ID baris `tax_rate`.
    pub id: Uuid,
    /// Kode jenis pajak, selalu `ppn`.
    pub tax_code: String,
    /// Tarif dalam basis poin, 0..=10000. Tarif 0 yang diisi Keuangan berbeda dari tarif yang belum diatur.
    pub rate_bp: i32,
    /// Mulai berlaku.
    pub effective_from: OffsetDateTime,
}

impl EffectiveTaxRate {
    /// Dari kolom `tax_rate`; nilai di luar CHECK database = `None` (ditolak, tidak dipotong).
    pub(super) fn from_columns(
        id: Uuid,
        tax_code: String,
        rate_bp: i32,
        effective_from: OffsetDateTime,
    ) -> Option<Self> {
        (tax_code == TAX_CODE_PPN && (0..=RATE_BP_MAX).contains(&rate_bp)).then_some(Self {
            id,
            tax_code,
            rate_bp,
            effective_from,
        })
    }
}

/// Tarif berlaku tidak dapat diberikan. Tidak ada varian yang berarti "tanpa pajak".
#[derive(Debug)]
pub enum TaxRateError {
    /// Keuangan belum mengatur tarif yang berlaku; pesanan ditolak (KEPUTUSAN-673 butir 5). Kode respons milik US-801.
    NotSet,
    /// Database tidak tersedia atau baris di luar CHECK.
    Catalog(CatalogError),
}

impl fmt::Display for TaxRateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSet => f.write_str("tarif pajak belum diatur"),
            Self::Catalog(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for TaxRateError {}

impl From<sqlx::Error> for TaxRateError {
    fn from(e: sqlx::Error) -> Self {
        Self::Catalog(e.into())
    }
}

/// Baris "Pajak PPN" satu pesanan beserta pembagian per pihak (CR-057, ADR-036 butir 4, AB-81). Selalu
/// `partner_tax_idr + platform_tax_idr == tax_idr`, keduanya >= 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PpnSplit {
    /// Jumlah PPN kedua pihak.
    pub tax_idr: i64,
    /// PPN bagian klinik: atas harga klinik, bila klinik PKP dan layanan kena PPN; dibulatkan sendiri.
    pub partner_tax_idr: i64,
    /// PPN bagian Ruang Sehat: atas biaya platform (margin), bila Ruang Sehat PKP dan biaya platform kena PPN;
    /// dibulatkan sendiri.
    pub platform_tax_idr: i64,
}

/// `amount × rate_bp / 10000` dibulatkan ke rupiah terdekat, tepat setengah ke atas (KEPUTUSAN-676). `None` bila
/// masukan di luar batas (dasar negatif, tarif di luar 0..=10000): ditolak, tidak dipotong. Aritmetika i128 sehingga
/// tidak meluap untuk batas Rupiah mana pun.
pub(super) fn half_up_bp(amount: i64, rate_bp: i32) -> Option<i64> {
    if amount < 0 || !(0..=RATE_BP_MAX).contains(&rate_bp) {
        return None;
    }
    let v = (i128::from(amount) * i128::from(rate_bp) + BP_SCALE / 2) / BP_SCALE;
    i64::try_from(v).ok()
}

/// Status PKP satu pihak yang berlaku (profil pajak klinik atau Ruang Sehat, DD A22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxProfileTerms {
    /// Baris profil (`partner_tax_profile.id` atau `platform_tax_profile.id`), disalin ke kunci pajak pesanan.
    pub id: Uuid,
    /// Pengusaha Kena Pajak.
    pub is_pkp: bool,
}

/// Perlakuan PPN biaya platform yang berlaku (`corporate_fee_tax_treatment`, `fee_kind = platform_fee`, DD A22).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FeeTreatmentTerms {
    /// Baris `corporate_fee_tax_treatment.id`, disalin ke kunci pajak pesanan.
    pub id: Uuid,
    pub tax_treatment: TaxTreatment,
}

/// Syarat harga satu paket korporat yang dibaca dari satu snapshot database (TD-123 R-3/R-4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CorporateTerms {
    /// Harga rekanan per peserta (`partner_service_price.price_idr`, KEPUTUSAN-736).
    pub(super) partner_unit_price_idr: i64,
    /// Margin berlaku rekanan.
    pub(super) margin: Margin,
    /// Peserta minimal paket (KEPUTUSAN-576).
    pub(super) min_participants: i32,
    /// Peserta maksimal paket (KEPUTUSAN-576).
    pub(super) max_participants: i32,
    /// Tanda PPN jenis layanan (perlakuan layanan klinik); `None` = belum ditandai Keuangan.
    pub(super) tax_treatment: Option<TaxTreatment>,
    /// Tarif PPN berlaku; `None` = belum diatur Keuangan.
    pub(super) rate_bp: Option<i32>,
    /// Profil pajak klinik pelaksana yang berlaku; `None` = belum diisi Keuangan (CR-057).
    pub(super) partner_profile: Option<TaxProfileTerms>,
    /// Profil pajak Ruang Sehat yang berlaku; `None` = belum diisi Keuangan (CR-057).
    pub(super) platform_profile: Option<TaxProfileTerms>,
    /// Perlakuan PPN biaya platform yang berlaku; `None` = belum diisi Keuangan (CR-057).
    pub(super) platform_fee_treatment: Option<FeeTreatmentTerms>,
}

/// Pajak satu pihak hasil [`corporate_amounts`] (salinan kunci pajak pesanan, `corporate_order_tax_lock`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartyTax {
    /// Profil pajak yang dipakai (klinik atau Ruang Sehat).
    pub profile: TaxProfileTerms,
    /// Perlakuan PPN atas bagian pihak ini (layanan klinik atau biaya platform).
    pub tax_treatment: TaxTreatment,
    /// Dasar PPN pihak ini; 0 bila pihak bukan PKP atau bagiannya bebas PPN.
    pub tax_base_idr: i64,
    /// PPN pihak ini, dibulatkan sendiri.
    pub tax_idr: i64,
}

impl PartyTax {
    /// Bagian pihak ini dipungut PPN (PKP dan kena PPN). Tarif 0 tetap "dipungut" dengan nominal 0.
    pub fn applies(&self) -> bool {
        self.profile.is_pkp && self.tax_treatment == TaxTreatment::Taxable
    }

    fn compute(
        profile: TaxProfileTerms,
        tax_treatment: TaxTreatment,
        amount_idr: i64,
        rate_bp: i32,
    ) -> Option<Self> {
        let tax_base_idr = if profile.is_pkp && tax_treatment == TaxTreatment::Taxable {
            amount_idr
        } else {
            0
        };
        Some(Self {
            profile,
            tax_treatment,
            tax_base_idr,
            tax_idr: half_up_bp(tax_base_idr, rate_bp)?,
        })
    }
}

/// Rincian harga pesanan korporat hasil [`corporate_amounts`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CorporateAmounts {
    /// Jumlah peserta yang ditagih = maks(jumlah diminta, minimal) (KEPUTUSAN-737).
    pub(super) billed_participants: i32,
    /// Harga per peserta untuk HR = harga rekanan + margin per peserta (AB-11a, AB-80).
    pub(super) unit_price_idr: i64,
    /// Biaya platform Ruang Sehat per peserta = harga per peserta - harga klinik per peserta.
    pub(super) unit_margin_idr: i64,
    /// Dasar pesanan = jumlah ditagih × harga per peserta (sebelum PPN).
    pub(super) subtotal_idr: i64,
    /// Dasar PPN total = dasar klinik + dasar Ruang Sehat.
    pub(super) tax_base_idr: i64,
    /// Baris PPN dan pembagiannya per pihak.
    pub(super) ppn: PpnSplit,
    /// Total = dasar pesanan + PPN kedua pihak.
    pub(super) total_idr: i64,
    /// Ringkasan perlakuan untuk harga terkunci: `Taxable` bila ada dasar PPN, selain itu `Exempt`.
    pub(super) tax_treatment: TaxTreatment,
    /// Tarif PPN yang dipakai.
    pub(super) rate_bp: i32,
    /// Pajak bagian klinik.
    pub(super) partner: PartyTax,
    /// Pajak bagian Ruang Sehat.
    pub(super) platform: PartyTax,
}

/// Alasan ringkasan harga pesanan korporat tidak dapat dibuat. Tidak ada varian yang berarti "tanpa pajak".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteRejection {
    /// Jumlah peserta bukan bilangan 1..=100000.
    InvalidQuantity,
    /// Jumlah peserta melebihi maksimal paket: ditolak (user Q2 2026-12-06 = A, KEPUTUSAN-1143; dapat dilonggarkan
    /// kelak). Pesan untuk HR ("melebihi maksimal, hubungi kami") dipetakan di Paket 3 (TD-342).
    AboveMaximum,
    /// Jenis layanan belum ditandai kena/bebas PPN oleh Keuangan: tidak dapat dipesan (KEPUTUSAN-674, KEPUTUSAN-1140).
    TaxTreatmentNotSet,
    /// Tarif PPN belum diatur: pesanan ditolak, juga untuk layanan bebas PPN (KEPUTUSAN-673 butir 5, KEPUTUSAN-1142).
    TaxRateNotSet,
    /// Profil pajak klinik pelaksana, profil pajak Ruang Sehat, atau perlakuan PPN biaya platform belum diisi
    /// Keuangan: ditolak `3122`, PPN tidak pernah dihitung 0% (US-1906 AC1f, US-1926 AC3, KEPUTUSAN-1628).
    TaxSettingsNotSet,
    /// Data harga, margin, kapasitas, atau tarif di luar batas database (tidak seharusnya terjadi): galat internal.
    InvalidTerms,
}

/// Fungsi murni harga pesanan korporat: dasar = maks(jumlah, minimal) × harga per peserta; PPN per pihak (CR-057,
/// ADR-036 butir 4): klinik atas harga klinik × ditagih bila klinik PKP dan layanan kena PPN, Ruang Sehat atas margin ×
/// ditagih bila Ruang Sehat PKP dan biaya platform kena PPN, masing-masing dibulatkan setengah ke atas
/// (KEPUTUSAN-676). Urutan penolakan: jumlah tidak sah, melebihi maksimal, tanda PPN layanan belum ada, tarif belum
/// ada, pengaturan pajak pihak belum lengkap, data di luar batas.
pub(super) fn corporate_amounts(
    terms: &CorporateTerms,
    requested_participants: i32,
) -> Result<CorporateAmounts, QuoteRejection> {
    if !(1..=PARTICIPANTS_MAX).contains(&requested_participants) {
        return Err(QuoteRejection::InvalidQuantity);
    }
    let (min, max) = domain::participant_range(terms.min_participants, terms.max_participants)
        .map_err(|_| QuoteRejection::InvalidTerms)?;
    if requested_participants > max {
        return Err(QuoteRejection::AboveMaximum);
    }
    let service_treatment = terms
        .tax_treatment
        .ok_or(QuoteRejection::TaxTreatmentNotSet)?;
    let rate_bp = terms.rate_bp.ok_or(QuoteRejection::TaxRateNotSet)?;
    let (Some(partner_profile), Some(platform_profile), Some(fee)) = (
        terms.partner_profile,
        terms.platform_profile,
        terms.platform_fee_treatment,
    ) else {
        return Err(QuoteRejection::TaxSettingsNotSet);
    };
    if !(0..=RATE_BP_MAX).contains(&rate_bp) {
        return Err(QuoteRejection::InvalidTerms);
    }
    let unit_price_idr = domain::retail_unit_price_idr(terms.partner_unit_price_idr, terms.margin)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let unit_margin_idr = unit_price_idr
        .checked_sub(terms.partner_unit_price_idr)
        .filter(|m| *m >= 0)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let billed_participants = requested_participants.max(min);
    let billed = i64::from(billed_participants);
    let subtotal_idr = unit_price_idr
        .checked_mul(billed)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let partner_amount = terms
        .partner_unit_price_idr
        .checked_mul(billed)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let margin_amount = unit_margin_idr
        .checked_mul(billed)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let partner = PartyTax::compute(partner_profile, service_treatment, partner_amount, rate_bp)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let platform = PartyTax::compute(platform_profile, fee.tax_treatment, margin_amount, rate_bp)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let tax_base_idr = partner
        .tax_base_idr
        .checked_add(platform.tax_base_idr)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let tax_idr = partner
        .tax_idr
        .checked_add(platform.tax_idr)
        .ok_or(QuoteRejection::InvalidTerms)?;
    let total_idr = subtotal_idr
        .checked_add(tax_idr)
        .ok_or(QuoteRejection::InvalidTerms)?;
    Ok(CorporateAmounts {
        billed_participants,
        unit_price_idr,
        unit_margin_idr,
        subtotal_idr,
        tax_base_idr,
        ppn: PpnSplit {
            tax_idr,
            partner_tax_idr: partner.tax_idr,
            platform_tax_idr: platform.tax_idr,
        },
        total_idr,
        tax_treatment: if tax_base_idr > 0 {
            TaxTreatment::Taxable
        } else {
            TaxTreatment::Exempt
        },
        rate_bp,
        partner,
        platform,
    })
}

/// Ringkasan harga satu pesanan korporat (US-1906 AC1) dari satu snapshot database pada instan `at` (TD-123). Untuk
/// harga terkunci (Paket 3) ID baris harga, margin, tarif, dan pengaturan pajak per pihak ikut disertakan. Sejak CR-057
/// ringkasan HR merinci harga klinik dan biaya platform per peserta (pengecualian korporat AB-13, KEPUTUSAN-1624);
/// aturan margin (persen/nominal), ID baris, status PKP mentah, dan NPWP tidak pernah keluar ke respons HR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporateQuote {
    /// Instan snapshot, dari jam database (`statement_timestamp()`), bukan dari masukan.
    pub at: OffsetDateTime,
    /// Butir katalog (`partner_service_offer.id`).
    pub offer_id: Uuid,
    pub partner_id: Uuid,
    pub service_type_id: Uuid,
    /// Nama jenis layanan di master saat ringkasan (disalin ke harga terkunci, TD-353).
    pub service_name: String,
    /// Jenis paket korporat.
    pub package_kind: PackageKind,
    /// Nama tampilan rekanan saat ringkasan (disalin ke harga terkunci, TD-353).
    pub partner_name: String,
    /// Nama badan klinik pelaksana = penerbit invoice (US-1906 AC1 CR-057, KEPUTUSAN-1624, ADR-036 butir 3).
    pub issuer_name: String,
    /// Rekanan dapat melaksanakan di kantor perusahaan (on-site).
    pub onsite_available: bool,
    /// Baris `partner_service_price` yang berlaku pada `at`.
    pub partner_service_price_id: Uuid,
    /// Baris sumber margin yang berlaku pada `at`: `margin_rule` rekanan, atau margin default bila rekanan
    /// tidak punya `margin_rule` berlaku (KEPUTUSAN-1310).
    pub margin_source: MarginSource,
    /// Nilai margin baris itu (internal, AB-13; disalin ke harga terkunci, AB-81).
    pub margin: MarginTerms,
    /// Baris `tax_rate` yang berlaku pada `at` (selalu ada: tanpa tarif ringkasan ditolak).
    pub tax_rate_id: Uuid,
    pub tax_treatment: TaxTreatment,
    pub tax_rate_bp: i32,
    /// Jumlah peserta yang diminta HR.
    pub requested_participants: i32,
    /// Jumlah peserta yang ditagih = maks(diminta, minimal) (KEPUTUSAN-737).
    pub billed_participants: i32,
    pub min_participants: i32,
    pub max_participants: i32,
    /// Harga per peserta untuk HR (KEPUTUSAN-736).
    pub unit_price_idr: i64,
    /// Harga klinik per peserta. Sejak CR-057 tampil ke HR di ringkasan konfirmasi dan invoice (pengecualian korporat
    /// AB-13, KEPUTUSAN-1624), tidak di katalog.
    pub partner_unit_price_idr: i64,
    /// Biaya platform Ruang Sehat (margin) per peserta = harga per peserta - harga klinik (sama dengan invoice).
    pub unit_margin_idr: i64,
    /// Jumlah ditagih × harga per peserta.
    pub subtotal_idr: i64,
    /// Dasar PPN (0 bila bebas PPN).
    pub tax_base_idr: i64,
    /// Baris "Pajak PPN" dan pembagiannya.
    pub ppn: PpnSplit,
    /// Subtotal + PPN.
    pub total_idr: i64,
    /// Pajak bagian klinik (profil, perlakuan layanan, dasar, PPN), disalin ke kunci pajak pesanan.
    pub partner_tax: PartyTax,
    /// Pajak bagian Ruang Sehat (profil, perlakuan biaya platform, dasar, PPN), disalin ke kunci pajak pesanan.
    pub platform_tax: PartyTax,
    /// Baris perlakuan PPN biaya platform yang dipakai.
    pub platform_fee_treatment_id: Uuid,
}

/// Nilai satu aturan margin (salinan untuk harga terkunci pesanan korporat, AB-81). Internal: tidak pernah ke respons
/// HR (AB-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarginTerms {
    /// Persen dalam basis poin (0..=10000).
    PercentBp(i32),
    /// Nominal Rupiah per peserta (KEPUTUSAN-736).
    FixedIdr(i64),
}

impl From<Margin> for MarginTerms {
    fn from(m: Margin) -> Self {
        match m {
            Margin::PercentBp(bp) => Self::PercentBp(bp),
            Margin::FixedIdr(v) => Self::FixedIdr(v),
        }
    }
}

/// Baris sumber margin berlaku (KEPUTUSAN-1310, KEPUTUSAN-1312). Internal: tidak pernah ke respons HR atau pasien
/// (AB-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarginSource {
    /// `margin_rule.id` rekanan yang berlaku (US-809). Selalu menang atas default, termasuk nilai 0.
    Rule(Uuid),
    /// `default_margin.id` yang berlaku (DD A6.9): rekanan tanpa `margin_rule` berlaku, semua kanal (`[USER]`
    /// 2026-12-06 "gunakan margin default sebesar 5%", "1B 2A"). Selalu persen.
    Default(Uuid),
}

/// Kolom margin satu baris katalog/ringkasan: `margin_rule` berlaku rekanan (semua `None` bila tidak ada) dan margin
/// default berlaku (semua `None` bila tidak ada).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarginColumns<'a> {
    pub(super) rule_id: Option<Uuid>,
    pub(super) rule_type: Option<&'a str>,
    pub(super) rule_percent_bp: Option<i32>,
    pub(super) rule_fixed_idr: Option<i64>,
    pub(super) default_id: Option<Uuid>,
    pub(super) default_percent_bp: Option<i32>,
}

/// Margin berlaku satu rekanan untuk SEMUA kanal (KEPUTUSAN-1310, KEPUTUSAN-1311): `margin_rule` berlaku menang
/// (termasuk 0%); tanpa `margin_rule` berlaku dipakai margin default (persen, AB-11a). `None` bila keduanya tidak ada
/// (tidak tampil, gagal-tertutup seperti KEPUTUSAN-552) atau kolom di luar CHECK database. Aturan yang rusak tidak
/// pernah jatuh ke default (gagal-tertutup). Satu-satunya tempat urutan prioritas ini; jalur harga pasien wajib
/// memakainya: informasi biaya US-601 (`patient_price`, KEPUTUSAN-1766) sudah; harga terkunci A8 belum dibangun
/// (TD-431).
pub(super) fn effective_margin(c: &MarginColumns<'_>) -> Option<(MarginSource, Margin)> {
    match c.rule_id {
        Some(id) => {
            let m = Margin::from_columns(c.rule_type?, c.rule_percent_bp, c.rule_fixed_idr)?;
            Some((MarginSource::Rule(id), m))
        }
        None => {
            if c.rule_type.is_some() || c.rule_percent_bp.is_some() || c.rule_fixed_idr.is_some() {
                return None;
            }
            let id = c.default_id?;
            let m = Margin::from_columns("percent", c.default_percent_bp, None)?;
            Some((MarginSource::Default(id), m))
        }
    }
}

impl CorporateQuote {
    /// HR memesan kurang dari minimal sehingga tagihan memakai minimal (peringatan sebelum konfirmasi, KEPUTUSAN-737).
    pub fn billed_at_minimum(&self) -> bool {
        self.billed_participants > self.requested_participants
    }
}

/// Ringkasan harga pesanan korporat tidak dapat dibuat.
#[derive(Debug)]
pub enum CorporateQuoteError {
    /// Butir katalog tidak ada atau tidak memenuhi syarat tampil (dihapus, rekanan tidak aktif, tanpa harga atau
    /// margin berlaku: tanpa `margin_rule` maupun margin default, KEPUTUSAN-1310; bukan paket korporat;
    /// KEPUTUSAN-552).
    NotAvailable,
    /// Ditolak aturan harga (jumlah peserta, tanda PPN, tarif).
    Rejected(QuoteRejection),
    /// Database tidak tersedia atau data di luar batas (galat internal).
    Catalog(CatalogError),
}

impl fmt::Display for CorporateQuoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable => f.write_str("paket tidak tersedia"),
            Self::Rejected(r) => write!(f, "ringkasan harga ditolak: {r:?}"),
            Self::Catalog(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CorporateQuoteError {}

impl From<sqlx::Error> for CorporateQuoteError {
    fn from(e: sqlx::Error) -> Self {
        Self::Catalog(e.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    // Tarif di test ini nilai sintetis, bukan tarif pajak sungguhan.
    #[test]
    fn rate_columns_must_match_the_database_check() {
        let at = OffsetDateTime::UNIX_EPOCH;
        for bp in [0, 1, 7_777, 10_000] {
            let id = new_id();
            let got = EffectiveTaxRate::from_columns(id, "ppn".into(), bp, at).unwrap();
            assert_eq!(
                (
                    got.id,
                    got.tax_code.as_str(),
                    got.rate_bp,
                    got.effective_from
                ),
                (id, "ppn", bp, at)
            );
        }
        for (code, bp) in [
            ("ppn", -1),
            ("ppn", 10_001),
            ("ppn", i32::MIN),
            ("ppn", i32::MAX),
            ("PPN", 7_777),
            ("pph", 7_777),
            ("", 7_777),
        ] {
            assert_eq!(
                EffectiveTaxRate::from_columns(new_id(), code.into(), bp, at),
                None,
                "{code} {bp}"
            );
        }
    }

    // ------------------------------------------------------------ PPN (KEPUTUSAN-673, 676)
    // Tarif, status PKP, dan perlakuan di bawah ini sintetis (bukan data pajak sungguhan; diisi Keuangan).

    // trace: KEPUTUSAN-676 (rupiah terdekat, tepat setengah ke atas)
    #[test]
    fn ppn_rounds_to_nearest_rupiah_exactly_half_goes_up() {
        // 1 × 50% = 0,5 -> 1; 1 × 49,99% = 0,4999 -> 0.
        assert_eq!(half_up_bp(1, 5_000), Some(1));
        assert_eq!(half_up_bp(1, 4_999), Some(0));
        // 100 × 11,5% = 11,5 -> 12; 99 × 11,5% = 11,385 -> 11; 101 × 11,5% = 11,615 -> 12.
        assert_eq!(half_up_bp(100, 1_150), Some(12));
        assert_eq!(half_up_bp(99, 1_150), Some(11));
        assert_eq!(half_up_bp(101, 1_150), Some(12));
        // Tepat di bawah dan di atas setengah: 3 × 1666 bp = 0,4998 -> 0; 3 × 1667 bp = 0,5001 -> 1.
        assert_eq!(half_up_bp(3, 1_666), Some(0));
        assert_eq!(half_up_bp(3, 1_667), Some(1));
        // Tarif 0 = 0; tarif 100% = dasar; dasar 0 = 0.
        assert_eq!(half_up_bp(1_000_000, 0), Some(0));
        assert_eq!(half_up_bp(1_000_000, 10_000), Some(1_000_000));
        assert_eq!(half_up_bp(0, 7_777), Some(0));
    }

    #[test]
    fn ppn_rejects_out_of_range_inputs_instead_of_clamping() {
        for (base, bp) in [
            (100, -1),
            (100, 10_001),
            (100, i32::MIN),
            (100, i32::MAX),
            (-1, 1_000),
            (i64::MIN, 1_000),
        ] {
            assert_eq!(half_up_bp(base, bp), None, "{base} {bp}");
        }
    }

    #[test]
    fn ppn_does_not_overflow_at_the_largest_order() {
        let base = domain::PRICE_MAX_IDR * i64::from(PARTICIPANTS_MAX);
        assert_eq!(half_up_bp(base, 10_000), Some(base));
        assert_eq!(half_up_bp(i64::MAX, 10_000), Some(i64::MAX));
    }

    // ------------------------------------------------------------ harga pesanan korporat (KEPUTUSAN-736, 737; CR-057)

    fn profile(is_pkp: bool) -> Option<TaxProfileTerms> {
        Some(TaxProfileTerms {
            id: Uuid::nil(),
            is_pkp,
        })
    }

    fn fee(t: TaxTreatment) -> Option<FeeTreatmentTerms> {
        Some(FeeTreatmentTerms {
            id: Uuid::nil(),
            tax_treatment: t,
        })
    }

    /// Klinik PKP + layanan kena PPN, Ruang Sehat PKP + biaya platform kena PPN, tarif sintetis 10%.
    fn terms(partner_price: i64, margin_bp: i32) -> CorporateTerms {
        CorporateTerms {
            partner_unit_price_idr: partner_price,
            margin: Margin::PercentBp(margin_bp),
            min_participants: 10,
            max_participants: 50,
            tax_treatment: Some(TaxTreatment::Taxable),
            rate_bp: Some(1_000),
            partner_profile: profile(true),
            platform_profile: profile(true),
            platform_fee_treatment: fee(TaxTreatment::Taxable),
        }
    }

    // trace: KEPUTUSAN-736 (per peserta), KEPUTUSAN-737 (kurang dari minimal ditagih minimal), AB-11a, AB-81 CR-057
    #[test]
    fn corporate_base_is_max_of_quantity_and_minimum_times_unit_price() {
        // Harga klinik 100.000, margin 10% -> 110.000 per peserta, biaya platform 10.000.
        let t = terms(100_000, 1_000);
        for (qty, billed) in [(1, 10), (9, 10), (10, 10), (11, 11), (50, 50)] {
            let a = corporate_amounts(&t, qty).unwrap();
            let n = i64::from(billed);
            assert_eq!(a.billed_participants, billed, "{qty}");
            assert_eq!((a.unit_price_idr, a.unit_margin_idr), (110_000, 10_000));
            assert_eq!(a.subtotal_idr, 110_000 * n);
            assert_eq!(a.tax_base_idr, a.subtotal_idr);
            // 10%: klinik = 10.000 × ditagih; Ruang Sehat = 1.000 × ditagih.
            assert_eq!(a.partner.tax_base_idr, 100_000 * n);
            assert_eq!(a.platform.tax_base_idr, 10_000 * n);
            assert_eq!(a.ppn.partner_tax_idr, 10_000 * n);
            assert_eq!(a.ppn.platform_tax_idr, 1_000 * n);
            assert_eq!(a.ppn.tax_idr, 11_000 * n);
            assert_eq!(a.total_idr, a.subtotal_idr + a.ppn.tax_idr);
            assert_eq!((a.tax_treatment, a.rate_bp), (TaxTreatment::Taxable, 1_000));
        }
    }

    // trace: AB-11a (margin persen dibulatkan per peserta lalu dikalikan), KEPUTUSAN-676 (PPN per pihak per pesanan)
    #[test]
    fn margin_is_rounded_per_participant_and_each_party_ppn_once_per_order() {
        // Klinik 149, margin 1% = 1,49 -> 1: 150 per peserta; 10 peserta = 1.500.
        let mut t = terms(149, 100);
        t.rate_bp = Some(1_150);
        let a = corporate_amounts(&t, 10).unwrap();
        assert_eq!(
            (a.unit_price_idr, a.unit_margin_idr, a.subtotal_idr),
            (150, 1, 1_500)
        );
        // Klinik 1.490 × 11,5% = 171,35 -> 171; Ruang Sehat 10 × 11,5% = 1,15 -> 1 (dibulatkan sendiri).
        assert_eq!(
            a.ppn,
            PpnSplit {
                tax_idr: 172,
                partner_tax_idr: 171,
                platform_tax_idr: 1
            }
        );
        assert_eq!(a.total_idr, 1_672);
    }

    // trace: ADR-036 butir 4, AB-81 (PPN per pihak sesuai status PKP dan perlakuan), KEPUTUSAN-674, TD-120
    #[test]
    fn each_party_is_taxed_only_when_pkp_and_taxable() {
        let n = 12_i64;
        for (partner_pkp, service, platform_pkp, platform_fee, partner_tax, platform_tax) in [
            (
                true,
                TaxTreatment::Taxable,
                true,
                TaxTreatment::Taxable,
                10_000 * n,
                1_000 * n,
            ),
            (
                false,
                TaxTreatment::Taxable,
                true,
                TaxTreatment::Taxable,
                0,
                1_000 * n,
            ),
            (
                true,
                TaxTreatment::Exempt,
                true,
                TaxTreatment::Taxable,
                0,
                1_000 * n,
            ),
            (
                true,
                TaxTreatment::Taxable,
                false,
                TaxTreatment::Taxable,
                10_000 * n,
                0,
            ),
            (
                true,
                TaxTreatment::Taxable,
                true,
                TaxTreatment::Exempt,
                10_000 * n,
                0,
            ),
            (
                false,
                TaxTreatment::Exempt,
                false,
                TaxTreatment::Exempt,
                0,
                0,
            ),
        ] {
            let mut t = terms(100_000, 1_000);
            t.partner_profile = profile(partner_pkp);
            t.tax_treatment = Some(service);
            t.platform_profile = profile(platform_pkp);
            t.platform_fee_treatment = fee(platform_fee);
            let a = corporate_amounts(&t, 12).unwrap();
            let label = format!("{partner_pkp} {service:?} {platform_pkp} {platform_fee:?}");
            assert_eq!(a.ppn.partner_tax_idr, partner_tax, "{label}");
            assert_eq!(a.ppn.platform_tax_idr, platform_tax, "{label}");
            assert_eq!(a.ppn.tax_idr, partner_tax + platform_tax, "{label}");
            assert_eq!(
                a.partner.applies(),
                partner_pkp && service == TaxTreatment::Taxable
            );
            assert_eq!(
                a.platform.applies(),
                platform_pkp && platform_fee == TaxTreatment::Taxable
            );
            assert_eq!(a.partner.tax_treatment, service);
            assert_eq!(a.platform.tax_treatment, platform_fee);
            assert_eq!(
                a.tax_base_idr,
                a.partner.tax_base_idr + a.platform.tax_base_idr
            );
            assert_eq!(a.total_idr, 1_320_000 + a.ppn.tax_idr);
            assert_eq!(
                a.tax_treatment,
                if a.tax_base_idr > 0 {
                    TaxTreatment::Taxable
                } else {
                    TaxTreatment::Exempt
                }
            );
        }
        // Tarif 0 yang diisi Keuangan: dipungut dengan nominal 0, berbeda dari bebas PPN (TD-120).
        let mut zero = terms(100_000, 1_000);
        zero.rate_bp = Some(0);
        let z = corporate_amounts(&zero, 12).unwrap();
        assert_eq!(
            (z.tax_base_idr, z.ppn.tax_idr, z.total_idr),
            (1_320_000, 0, 1_320_000)
        );
        assert!(z.partner.applies() && z.platform.applies());
        assert_eq!(z.tax_treatment, TaxTreatment::Taxable);
    }

    // trace: KEPUTUSAN-674, KEPUTUSAN-1140, KEPUTUSAN-673 butir 5, KEPUTUSAN-682, KEPUTUSAN-1142, KEPUTUSAN-737/1143,
    // US-1906 AC1f, US-1926 AC3, KEPUTUSAN-1628 (pengaturan pajak belum lengkap ditolak, tidak pernah 0%)
    #[test]
    fn quote_is_refused_fail_closed_never_priced_without_tax() {
        let base = terms(100_000, 1_000);
        for qty in [0, -1, i32::MIN, PARTICIPANTS_MAX + 1, i32::MAX] {
            assert_eq!(
                corporate_amounts(&base, qty),
                Err(QuoteRejection::InvalidQuantity),
                "{qty}"
            );
        }
        assert_eq!(
            corporate_amounts(&base, 51),
            Err(QuoteRejection::AboveMaximum)
        );
        let mut unmarked = base;
        unmarked.tax_treatment = None;
        assert_eq!(
            corporate_amounts(&unmarked, 10),
            Err(QuoteRejection::TaxTreatmentNotSet)
        );
        let mut no_rate = base;
        no_rate.rate_bp = None;
        assert_eq!(
            corporate_amounts(&no_rate, 10),
            Err(QuoteRejection::TaxRateNotSet)
        );
        no_rate.tax_treatment = Some(TaxTreatment::Exempt);
        assert_eq!(
            corporate_amounts(&no_rate, 10),
            Err(QuoteRejection::TaxRateNotSet)
        );
        // Tanda PPN dinilai sebelum tarif.
        no_rate.tax_treatment = None;
        assert_eq!(
            corporate_amounts(&no_rate, 10),
            Err(QuoteRejection::TaxTreatmentNotSet)
        );
        // Satu saja pengaturan pihak yang kosong: ditolak, juga untuk layanan bebas PPN dan tarif 0.
        for service in [TaxTreatment::Taxable, TaxTreatment::Exempt] {
            for rate in [0, 1_000] {
                let mut t = base;
                t.tax_treatment = Some(service);
                t.rate_bp = Some(rate);
                for missing in 0..3 {
                    let mut m = t;
                    match missing {
                        0 => m.partner_profile = None,
                        1 => m.platform_profile = None,
                        _ => m.platform_fee_treatment = None,
                    }
                    assert_eq!(
                        corporate_amounts(&m, 10),
                        Err(QuoteRejection::TaxSettingsNotSet),
                        "{service:?} {rate} {missing}"
                    );
                }
            }
        }
        // Tarif dinilai sebelum pengaturan pihak.
        let mut none = base;
        none.rate_bp = None;
        none.partner_profile = None;
        assert_eq!(
            corporate_amounts(&none, 10),
            Err(QuoteRejection::TaxRateNotSet)
        );
    }

    #[test]
    fn terms_outside_database_checks_are_internal_errors() {
        let base = terms(100_000, 1_000);
        let cases: Vec<CorporateTerms> = vec![
            CorporateTerms {
                partner_unit_price_idr: -1,
                ..base
            },
            CorporateTerms {
                partner_unit_price_idr: domain::PRICE_MAX_IDR + 1,
                ..base
            },
            CorporateTerms {
                margin: Margin::PercentBp(10_001),
                ..base
            },
            CorporateTerms {
                min_participants: 0,
                ..base
            },
            CorporateTerms {
                min_participants: 60,
                ..base
            },
            CorporateTerms {
                max_participants: PARTICIPANTS_MAX + 1,
                ..base
            },
            CorporateTerms {
                rate_bp: Some(-1),
                ..base
            },
            CorporateTerms {
                rate_bp: Some(10_001),
                ..base
            },
        ];
        for t in cases {
            assert_eq!(
                corporate_amounts(&t, 10),
                Err(QuoteRejection::InvalidTerms),
                "{t:?}"
            );
        }
    }

    // ------------------------------------------------------------ margin default (KEPUTUSAN-1310, -1311)

    type RuleCols = (Uuid, &'static str, Option<i32>, Option<i64>);

    fn cols(
        rule: Option<RuleCols>,
        default: Option<(Uuid, Option<i32>)>,
    ) -> MarginColumns<'static> {
        MarginColumns {
            rule_id: rule.map(|r| r.0),
            rule_type: rule.map(|r| r.1),
            rule_percent_bp: rule.and_then(|r| r.2),
            rule_fixed_idr: rule.and_then(|r| r.3),
            default_id: default.map(|d| d.0),
            default_percent_bp: default.and_then(|d| d.1),
        }
    }

    // trace: KEPUTUSAN-1310, KEPUTUSAN-1311 (default hanya tanpa margin_rule berlaku; aturan menang termasuk 0%)
    #[test]
    fn effective_rule_wins_and_default_applies_only_without_one() {
        let (rule, default) = (new_id(), new_id());
        let d = Some((default, Some(500)));
        for (r, want) in [
            (
                (rule, "percent", Some(1_000), None),
                Margin::PercentBp(1_000),
            ),
            ((rule, "percent", Some(0), None), Margin::PercentBp(0)),
            ((rule, "fixed", None, Some(7)), Margin::FixedIdr(7)),
            ((rule, "fixed", None, Some(0)), Margin::FixedIdr(0)),
        ] {
            assert_eq!(
                effective_margin(&cols(Some(r), d)),
                Some((MarginSource::Rule(rule), want)),
                "{r:?}"
            );
            assert_eq!(
                effective_margin(&cols(Some(r), None)),
                Some((MarginSource::Rule(rule), want)),
                "{r:?}"
            );
        }
        for bp in [500, 0, 10_000] {
            assert_eq!(
                effective_margin(&cols(None, Some((default, Some(bp))))),
                Some((MarginSource::Default(default), Margin::PercentBp(bp)))
            );
        }
    }

    // trace: KEPUTUSAN-552 (tanpa margin gagal-tertutup), KEPUTUSAN-1310 (aturan rusak tidak jatuh ke default)
    #[test]
    fn no_margin_or_columns_outside_checks_are_refused_fail_closed() {
        let (rule, default) = (new_id(), new_id());
        let d = Some((default, Some(500)));
        assert_eq!(effective_margin(&cols(None, None)), None);
        // Aturan di luar CHECK: ditolak, tidak memakai default.
        for bad in [
            (rule, "percent", Some(10_001), None),
            (rule, "percent", Some(-1), None),
            (rule, "percent", None, None),
            (rule, "percent", Some(500), Some(1)),
            (rule, "fixed", None, Some(-1)),
            (rule, "tiered", Some(500), None),
        ] {
            assert_eq!(effective_margin(&cols(Some(bad), d)), None, "{bad:?}");
        }
        let mut no_type = cols(Some((rule, "percent", Some(500), None)), d);
        no_type.rule_type = None;
        assert_eq!(effective_margin(&no_type), None);
        // Kolom aturan tanpa ID aturan: tidak konsisten.
        let mut orphan = cols(None, d);
        orphan.rule_type = Some("percent");
        orphan.rule_percent_bp = Some(500);
        assert_eq!(effective_margin(&orphan), None);
        // Default di luar CHECK atau tanpa nilai.
        for bp in [Some(-1), Some(10_001), None] {
            assert_eq!(
                effective_margin(&cols(None, Some((default, bp)))),
                None,
                "{bp:?}"
            );
        }
        // Nilai default tanpa ID baris.
        let mut no_id = cols(None, None);
        no_id.default_percent_bp = Some(500);
        assert_eq!(effective_margin(&no_id), None);
    }

    // trace: AB-11a (margin persen default dibulatkan per peserta setengah ke atas), KEPUTUSAN-1311 (5%)
    #[test]
    fn default_five_percent_rounds_per_participant_half_up() {
        let mut t = terms(10_010, 500);
        // 10.010 × 5% = 500,5 -> 501; 10.009 × 5% = 500,45 -> 500; 10 × 5% = 0,5 -> 1; 9 × 5% = 0,45 -> 0.
        for (price, unit) in [(10_010, 10_511), (10_009, 10_509), (10, 11), (9, 9), (0, 0)] {
            t.partner_unit_price_idr = price;
            let a = corporate_amounts(&t, 10).unwrap();
            assert_eq!(a.unit_price_idr, unit, "{price}");
            assert_eq!(a.subtotal_idr, unit * 10, "{price}");
        }
    }

    #[test]
    fn largest_corporate_order_does_not_overflow() {
        let t = CorporateTerms {
            partner_unit_price_idr: domain::PRICE_MAX_IDR,
            margin: Margin::PercentBp(0),
            min_participants: 1,
            max_participants: PARTICIPANTS_MAX,
            tax_treatment: Some(TaxTreatment::Taxable),
            rate_bp: Some(10_000),
            partner_profile: profile(true),
            platform_profile: profile(true),
            platform_fee_treatment: fee(TaxTreatment::Taxable),
        };
        let a = corporate_amounts(&t, PARTICIPANTS_MAX).unwrap();
        let sub = domain::PRICE_MAX_IDR * i64::from(PARTICIPANTS_MAX);
        assert_eq!(
            (a.subtotal_idr, a.ppn.tax_idr, a.total_idr),
            (sub, sub, 2 * sub)
        );
    }
}
