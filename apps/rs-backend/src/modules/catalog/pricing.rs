//! Tarif pajak PB-21 modul `catalog` tanpa I/O (EN-24; T1 harga dan margin, ADR-015): aturan bertipe dari satu baris
//! `tax_rate` (DD A6.8) yang diisi Keuangan, tanpa nilai bawaan (KEPUTUSAN-680).
//!
//! Penghitungan pajak sengaja TIDAK ada: jenis pajak, tarif, cara pembulatan, dan arti dasar hitung `[TIDAK DIKETAHUI]`
//! (sisa PT-28; KEPUTUSAN-669, KEPUTUSAN-684).

use foundation::Uuid;
use time::OffsetDateTime;

/// Tarif paling tinggi dalam basis poin (batas teknis sementara, KEPUTUSAN-680, KEPUTUSAN-681).
const RATE_BP_MAX: i32 = 10_000;

/// Kode cara pembulatan (`tax_rate.rounding_mode`). Himpunan nilainya pilihan teknis sementara (KEPUTUSAN-680); cara
/// pembulatan pajak `[TIDAK DIKETAHUI]` (sisa PT-28) dan tidak diterapkan di sini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxRounding {
    /// Kode `half_up`.
    HalfUp,
    /// Kode `floor`.
    Floor,
    /// Kode `ceiling`.
    Ceiling,
}

impl TaxRounding {
    /// Kode di database (CHECK `ck_tax_rate_rounding_mode`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HalfUp => "half_up",
            Self::Floor => "floor",
            Self::Ceiling => "ceiling",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "half_up" => Some(Self::HalfUp),
            "floor" => Some(Self::Floor),
            "ceiling" => Some(Self::Ceiling),
            _ => None,
        }
    }
}

/// Kode dasar hitung (`tax_rate.calculation_basis`). Himpunan nilainya pilihan teknis sementara (KEPUTUSAN-680); arti
/// kedua kode `[TIDAK DIKETAHUI]` (sisa PT-28) dan tidak diterapkan di sini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaxBasis {
    /// Kode `per_unit`.
    PerUnit,
    /// Kode `per_order`.
    PerOrder,
}

impl TaxBasis {
    /// Kode di database (CHECK `ck_tax_rate_calculation_basis`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PerUnit => "per_unit",
            Self::PerOrder => "per_order",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "per_unit" => Some(Self::PerUnit),
            "per_order" => Some(Self::PerOrder),
            _ => None,
        }
    }
}

/// Aturan pajak yang berlaku: tarif, pembulatan, dan dasar hitung dari satu baris `tax_rate`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TaxRule {
    rate_bp: i32,
    rounding: TaxRounding,
    basis: TaxBasis,
}

impl TaxRule {
    /// Aturan dengan tarif 0..=10000 basis poin; di luar itu `None` (ditolak, tidak dipotong).
    pub fn new(rate_bp: i32, rounding: TaxRounding, basis: TaxBasis) -> Option<Self> {
        (0..=RATE_BP_MAX).contains(&rate_bp).then_some(Self {
            rate_bp,
            rounding,
            basis,
        })
    }

    /// Dari kolom `tax_rate`; kombinasi di luar CHECK database = `None` (gagal-tertutup).
    pub fn from_columns(
        rate_bp: i32,
        rounding_mode: &str,
        calculation_basis: &str,
    ) -> Option<Self> {
        Self::new(
            rate_bp,
            TaxRounding::parse(rounding_mode)?,
            TaxBasis::parse(calculation_basis)?,
        )
    }

    /// Tarif dalam basis poin.
    pub const fn rate_bp(self) -> i32 {
        self.rate_bp
    }

    /// Cara pembulatan.
    pub const fn rounding(self) -> TaxRounding {
        self.rounding
    }

    /// Dasar hitung.
    pub const fn basis(self) -> TaxBasis {
        self.basis
    }
}

/// Tarif pajak PB-21 yang berlaku pada suatu instan (satu baris `tax_rate`, DD A6.8). Penyalinan ke
/// harga terkunci menunggu sisa PT-28 (KEPUTUSAN-669, TD-123).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveTaxRate {
    /// ID baris `tax_rate`.
    pub id: Uuid,
    /// Kode jenis pajak (jurnal dan laporan).
    pub tax_code: String,
    /// Label baris pajak di ringkasan harga.
    pub display_label: String,
    /// Tarif, pembulatan, dan dasar hitung.
    pub rule: TaxRule,
    /// Mulai berlaku.
    pub effective_from: OffsetDateTime,
}

#[cfg(test)]
mod tests {
    use super::*;

    // Tarif di test ini nilai sintetis, bukan tarif pajak sungguhan (sisa PT-28).
    fn rule(bp: i32, rounding: TaxRounding, basis: TaxBasis) -> TaxRule {
        TaxRule::new(bp, rounding, basis).unwrap()
    }

    #[test]
    fn rule_columns_must_match_the_database_check() {
        assert_eq!(
            TaxRule::from_columns(1_100, "half_up", "per_order"),
            Some(rule(1_100, TaxRounding::HalfUp, TaxBasis::PerOrder))
        );
        let r = rule(0, TaxRounding::Floor, TaxBasis::PerUnit);
        assert_eq!(
            (r.rate_bp(), r.rounding(), r.basis()),
            (0, TaxRounding::Floor, TaxBasis::PerUnit)
        );
        for (bp, mode, basis) in [
            (-1, "half_up", "per_order"),
            (10_001, "half_up", "per_order"),
            (100, "HALF_UP", "per_order"),
            (100, "bankers", "per_order"),
            (100, "half_up", "per_line"),
            (100, "", ""),
        ] {
            assert_eq!(
                TaxRule::from_columns(bp, mode, basis),
                None,
                "{bp} {mode} {basis}"
            );
        }
        for m in [
            TaxRounding::HalfUp,
            TaxRounding::Floor,
            TaxRounding::Ceiling,
        ] {
            assert_eq!(TaxRounding::parse(m.as_str()), Some(m));
        }
        for b in [TaxBasis::PerUnit, TaxBasis::PerOrder] {
            assert_eq!(TaxBasis::parse(b.as_str()), Some(b));
        }
    }
}
