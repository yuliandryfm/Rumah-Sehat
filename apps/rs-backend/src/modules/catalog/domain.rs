//! Aturan murni modul `catalog` tanpa I/O (CR-047 C8, US-1905): validasi master jenis layanan dan harga
//! rekanan, penghitungan harga ke HR (AB-10, AB-11a, AB-80), harga per peserta (KEPUTUSAN-736, mengganti KEPUTUSAN-575), dan kapasitas paket (KEPUTUSAN-576).

use envelope::FieldError;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Harga rekanan paling tinggi (Rupiah); batas yang sama dengan CHECK di database dan nilai Rupiah di audit.
pub(super) const PRICE_MAX_IDR: i64 = 999_999_999_999;
/// Batas basis poin margin persen (100%), sama dengan CHECK `ck_margin_rule_percent_bp`.
const PERCENT_BP_SCALE: i128 = 10_000;
/// Jumlah digit seluruhnya yang boleh ada di kode jenis layanan (sama dengan `audit::CODE_MAX_DIGITS`, supaya kode
/// dapat dicatat sebagai nilai audit).
const CODE_MAX_DIGITS: usize = 4;

/// Jenis paket korporat (DD A20 `corporate_package.package_kind`; kode sama dengan CHECK
/// `ck_service_type_package_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PackageKind {
    /// Vaksinasi massal.
    MassVaccination,
    /// MCU massal.
    MassMcu,
    /// Pemeriksaan lab massal.
    MassLab,
}

impl PackageKind {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MassVaccination => "mass_vaccination",
            Self::MassMcu => "mass_mcu",
            Self::MassLab => "mass_lab",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "mass_vaccination" => Some(Self::MassVaccination),
            "mass_mcu" => Some(Self::MassMcu),
            "mass_lab" => Some(Self::MassLab),
            _ => None,
        }
    }
}

/// Perlakuan PPN satu jenis layanan (`service_type.tax_treatment`, CHECK `ck_service_type_tax_treatment`), diatur
/// Keuangan (`[KEPUTUSAN-674]`). Kolom kosong (belum ditandai) tidak punya varian di sini: layanan itu tidak dapat
/// dipesan (`[KEPUTUSAN-1140]`, keputusan D2). "Bebas PPN" berbeda dari tarif 0% (TD-120).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TaxTreatment {
    /// Kena PPN: masuk dasar PPN pesanan.
    Taxable,
    /// Bebas PPN: tidak masuk dasar PPN.
    Exempt,
}

impl TaxTreatment {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Taxable => "taxable",
            Self::Exempt => "exempt",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "taxable" => Some(Self::Taxable),
            "exempt" => Some(Self::Exempt),
            _ => None,
        }
    }
}

/// Margin berlaku satu rekanan (`margin_rule`, DD A6.1). Margin = persentase dari harga rekanan (CR-024).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Margin {
    /// Persen dalam basis poin (0..=10000).
    PercentBp(i32),
    /// Nominal Rupiah per peserta (KEPUTUSAN-736).
    FixedIdr(i64),
}

impl Margin {
    /// Dari kolom `margin_rule`; kombinasi yang tidak sah (di luar CHECK database) = `None` dan ditolak.
    pub(super) fn from_columns(
        margin_type: &str,
        percent_bp: Option<i32>,
        fixed_idr: Option<i64>,
    ) -> Option<Self> {
        match (margin_type, percent_bp, fixed_idr) {
            ("percent", Some(bp), None) if (0..=10_000).contains(&bp) => Some(Self::PercentBp(bp)),
            ("fixed", None, Some(v)) if (0..=PRICE_MAX_IDR).contains(&v) => Some(Self::FixedIdr(v)),
            _ => None,
        }
    }
}

/// Harga satu satuan untuk HR = harga rekanan + margin (AB-10, AB-80). Margin persen dibulatkan ke Rupiah penuh
/// terdekat, setengah ke atas (AB-11a); margin nominal berlaku per peserta (KEPUTUSAN-736). Aritmetika bilangan bulat; `None`
/// bila harga di luar batas atau hasil melewati batas Rupiah (baris itu tidak ditampilkan, gagal-tertutup).
pub(super) fn retail_unit_price_idr(partner_price_idr: i64, margin: Margin) -> Option<i64> {
    if !(0..=PRICE_MAX_IDR).contains(&partner_price_idr) {
        return None;
    }
    let margin_idr: i128 = match margin {
        Margin::PercentBp(bp) => {
            if !(0..=10_000).contains(&bp) {
                return None;
            }
            (i128::from(partner_price_idr) * i128::from(bp) + PERCENT_BP_SCALE / 2)
                / PERCENT_BP_SCALE
        }
        Margin::FixedIdr(v) => {
            if !(0..=PRICE_MAX_IDR).contains(&v) {
                return None;
            }
            i128::from(v)
        }
    };
    let total = i128::from(partner_price_idr) + margin_idr;
    i64::try_from(total).ok().filter(|t| *t <= PRICE_MAX_IDR)
}

fn invalid(field: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(field, code, message)
}

/// Kode jenis layanan: huruf kecil, digit, dan `_`; diawali huruf; 1-64 karakter; paling banyak 4 digit.
pub(super) fn service_code(raw: &str) -> Result<String, FieldError> {
    let ok_shape = !raw.is_empty()
        && raw.len() <= 64
        && raw.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && raw
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    let digits = raw.chars().filter(char::is_ascii_digit).count();
    if ok_shape && digits <= CODE_MAX_DIGITS {
        Ok(raw.to_string())
    } else {
        Err(invalid(
            "code",
            "invalid_format",
            "Kode: huruf kecil, angka, dan garis bawah; diawali huruf; paling banyak 64 karakter dan 4 angka",
        ))
    }
}

/// Nama jenis layanan: 1-200 karakter setelah dipangkas.
pub(super) fn service_name(raw: &str) -> Result<String, FieldError> {
    let v = raw.trim();
    let n = v.chars().count();
    if (1..=200).contains(&n) {
        Ok(v.to_string())
    } else {
        Err(invalid(
            "name",
            "length",
            "Nama harus 1 sampai 200 karakter",
        ))
    }
}

/// Deskripsi: kosong dianggap tidak ada; paling banyak 2000 karakter.
pub(super) fn service_description(raw: Option<&str>) -> Result<Option<String>, FieldError> {
    let Some(v) = raw.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if v.chars().count() <= 2000 {
        Ok(Some(v.to_string()))
    } else {
        Err(invalid(
            "description",
            "length",
            "Deskripsi paling banyak 2000 karakter",
        ))
    }
}

/// Harga rekanan per peserta (KEPUTUSAN-736): bilangan bulat 0..=999.999.999.999 (Rupiah).
pub(super) fn price_idr(raw: i64) -> Result<i64, FieldError> {
    if (0..=PRICE_MAX_IDR).contains(&raw) {
        Ok(raw)
    } else {
        Err(invalid(
            "price_idr",
            "out_of_range",
            "Harga harus bilangan bulat Rupiah 0 sampai 999.999.999.999",
        ))
    }
}

/// Kapasitas paket (KEPUTUSAN-576): peserta minimum >= 1, maksimum >= minimum, keduanya paling banyak 100000
/// (sama dengan CHECK di database; batas atas wajar, bukan angka bisnis).
pub(super) const PARTICIPANTS_MAX: i32 = 100_000;

pub(super) fn participant_range(min: i32, max: i32) -> Result<(i32, i32), Vec<FieldError>> {
    let mut errors = Vec::new();
    if !(1..=PARTICIPANTS_MAX).contains(&min) {
        errors.push(invalid(
            "min_participants",
            "out_of_range",
            "Peserta minimum harus bilangan bulat 1 sampai 100.000",
        ));
    }
    if !(1..=PARTICIPANTS_MAX).contains(&max) {
        errors.push(invalid(
            "max_participants",
            "out_of_range",
            "Peserta maksimum harus bilangan bulat 1 sampai 100.000",
        ));
    } else if errors.is_empty() && max < min {
        errors.push(invalid(
            "max_participants",
            "less_than_min",
            "Peserta maksimum tidak boleh lebih kecil dari peserta minimum",
        ));
    }
    if errors.is_empty() {
        Ok((min, max))
    } else {
        Err(errors)
    }
}

/// Alasan hapus lunak: 1-500 karakter setelah dipangkas (ADR-003).
pub(super) fn delete_reason(raw: &str) -> Result<String, FieldError> {
    let v = raw.trim();
    let n = v.chars().count();
    if (1..=500).contains(&n) {
        Ok(v.to_string())
    } else {
        Err(invalid(
            "delete_reason",
            "length",
            "Alasan harus 1 sampai 500 karakter",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_margin_rounds_half_up_per_unit() {
        // 1% dari 150 = 1,5 -> 2 (setengah ke atas); 1% dari 149 = 1,49 -> 1.
        assert_eq!(
            retail_unit_price_idr(150, Margin::PercentBp(100)),
            Some(152)
        );
        assert_eq!(
            retail_unit_price_idr(149, Margin::PercentBp(100)),
            Some(150)
        );
        assert_eq!(
            retail_unit_price_idr(100_000, Margin::PercentBp(1_250)),
            Some(112_500)
        );
        assert_eq!(
            retail_unit_price_idr(100_000, Margin::PercentBp(0)),
            Some(100_000)
        );
        assert_eq!(retail_unit_price_idr(0, Margin::PercentBp(10_000)), Some(0));
    }

    #[test]
    fn fixed_margin_is_added_per_unit() {
        assert_eq!(
            retail_unit_price_idr(50_000, Margin::FixedIdr(7_500)),
            Some(57_500)
        );
        assert_eq!(
            retail_unit_price_idr(50_000, Margin::FixedIdr(0)),
            Some(50_000)
        );
    }

    #[test]
    fn out_of_range_inputs_are_rejected_not_clamped() {
        assert_eq!(retail_unit_price_idr(-1, Margin::FixedIdr(0)), None);
        assert_eq!(
            retail_unit_price_idr(PRICE_MAX_IDR + 1, Margin::FixedIdr(0)),
            None
        );
        assert_eq!(retail_unit_price_idr(100, Margin::PercentBp(10_001)), None);
        assert_eq!(retail_unit_price_idr(100, Margin::PercentBp(-1)), None);
        assert_eq!(retail_unit_price_idr(100, Margin::FixedIdr(-1)), None);
        // Hasil melewati batas Rupiah.
        assert_eq!(
            retail_unit_price_idr(PRICE_MAX_IDR, Margin::PercentBp(1)),
            None
        );
        assert_eq!(
            retail_unit_price_idr(PRICE_MAX_IDR, Margin::FixedIdr(1)),
            None
        );
        // Tepat di batas lolos.
        assert_eq!(
            retail_unit_price_idr(PRICE_MAX_IDR - 5, Margin::FixedIdr(5)),
            Some(PRICE_MAX_IDR)
        );
    }

    #[test]
    fn margin_columns_must_match_the_database_check() {
        assert_eq!(
            Margin::from_columns("percent", Some(500), None),
            Some(Margin::PercentBp(500))
        );
        assert_eq!(
            Margin::from_columns("fixed", None, Some(1_000)),
            Some(Margin::FixedIdr(1_000))
        );
        for bad in [
            Margin::from_columns("percent", None, None),
            Margin::from_columns("percent", Some(500), Some(1)),
            Margin::from_columns("fixed", Some(1), Some(1)),
            Margin::from_columns("percent", Some(10_001), None),
            Margin::from_columns("fixed", None, Some(-1)),
            Margin::from_columns("other", Some(1), None),
        ] {
            assert_eq!(bad, None);
        }
    }

    #[test]
    fn service_code_accepts_snake_case_with_few_digits() {
        assert_eq!(service_code("mcu_dasar").as_deref(), Ok("mcu_dasar"));
        assert_eq!(service_code("lab2").as_deref(), Ok("lab2"));
        for bad in [
            "",
            "Mcu",
            "1mcu",
            "mcu-dasar",
            "mcu dasar",
            "mcu_12345",
            &"a".repeat(65),
        ] {
            assert!(service_code(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn text_fields_are_trimmed_and_bounded() {
        assert_eq!(service_name("  Paket MCU  ").as_deref(), Ok("Paket MCU"));
        assert!(service_name("   ").is_err());
        assert!(service_name(&"x".repeat(201)).is_err());
        assert_eq!(service_description(Some("  ")), Ok(None));
        assert_eq!(service_description(None), Ok(None));
        assert!(service_description(Some(&"x".repeat(2001))).is_err());
        assert!(delete_reason(" ").is_err());
        assert!(delete_reason(&"x".repeat(501)).is_err());
        assert_eq!(delete_reason(" usang ").as_deref(), Ok("usang"));
    }

    #[test]
    fn participant_range_requires_min_one_and_max_not_below_min() {
        assert_eq!(participant_range(1, 1), Ok((1, 1)));
        assert_eq!(participant_range(10, 50), Ok((10, 50)));
        assert_eq!(
            participant_range(1, PARTICIPANTS_MAX),
            Ok((1, PARTICIPANTS_MAX))
        );
        for (min, max, field) in [
            (0, 10, "min_participants"),
            (-1, 10, "min_participants"),
            (10, 9, "max_participants"),
            (5, PARTICIPANTS_MAX + 1, "max_participants"),
            (
                PARTICIPANTS_MAX + 1,
                PARTICIPANTS_MAX + 1,
                "min_participants",
            ),
        ] {
            let e = participant_range(min, max).unwrap_err();
            assert!(e.iter().any(|f| f.field == field), "{min}-{max}: {e:?}");
        }
    }

    #[test]
    fn price_is_bounded() {
        assert_eq!(price_idr(0), Ok(0));
        assert_eq!(price_idr(PRICE_MAX_IDR), Ok(PRICE_MAX_IDR));
        assert!(price_idr(-1).is_err());
        assert!(price_idr(PRICE_MAX_IDR + 1).is_err());
    }

    #[test]
    fn tax_treatment_codes_match_database_check() {
        for t in [TaxTreatment::Taxable, TaxTreatment::Exempt] {
            assert_eq!(TaxTreatment::parse(t.as_str()), Some(t));
        }
        for bad in ["", "Taxable", "zero", "none", "null"] {
            assert_eq!(TaxTreatment::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn package_kind_codes_match_database_check() {
        for k in [
            PackageKind::MassVaccination,
            PackageKind::MassMcu,
            PackageKind::MassLab,
        ] {
            assert_eq!(PackageKind::parse(k.as_str()), Some(k));
        }
        assert_eq!(PackageKind::parse("Mass_Lab"), None);
        assert_eq!(PackageKind::parse(""), None);
    }
}
