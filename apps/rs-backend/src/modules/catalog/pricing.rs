//! Tarif PPN PB-21 modul `catalog` tanpa I/O (EN-24; T1 harga dan margin, ADR-015): satu baris `tax_rate` (DD A6.8)
//! yang diisi Keuangan, tanpa nilai bawaan (KEPUTUSAN-673).
//!
//! Penghitungan pajak sengaja TIDAK ada di EN-24 (task terpisah, KEPUTUSAN-738). Tanpa tarif berlaku = galat
//! [`TaxRateError::NotSet`], tidak pernah 0% (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).

use super::error::CatalogError;
use foundation::Uuid;
use std::fmt;
use time::OffsetDateTime;

/// Tarif paling tinggi dalam basis poin (batas teknis, KEPUTUSAN-681).
const RATE_BP_MAX: i32 = 10_000;

/// Satu-satunya kode pajak (CHECK `ck_tax_rate_tax_code`, KEPUTUSAN-738).
const TAX_CODE_PPN: &str = "ppn";

/// Tarif PPN PB-21 yang berlaku pada suatu instan (satu baris `tax_rate`, DD A6.8). Penyalinan ke harga terkunci tertahan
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
}
