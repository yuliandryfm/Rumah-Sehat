//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi dan modul lain.
//!
//! EN-24 (CR-013): tarif pajak berlaku dibaca hanya lewat [`effective_tax_rate`]; tidak ada tarif di kode
//! (KEPUTUSAN-680) dan tidak ada penghitungan pajak sampai sisa PT-28 terjawab (KEPUTUSAN-684). Tanpa tarif berlaku
//! ringkasan harga wajib ditolak (KEPUTUSAN-682).

use super::service;
use sqlx::PgPool;
use time::OffsetDateTime;

pub use super::domain::PackageKind;
pub use super::error::{
    CatalogError, PRICE_CHANGED_CONCURRENTLY, SERVICE_CODE_TAKEN, SERVICE_TYPE_IN_USE,
};
pub use super::pricing::{EffectiveTaxRate, TaxBasis, TaxRounding, TaxRule};

/// Tarif pajak PB-21 yang berlaku pada instan `at` (DD A6.8, pola berlaku-mulai §0.8). `Ok(None)` = Keuangan belum
/// mengatur tarif yang berlaku pada instan itu; pemanggil gagal-tertutup (KEPUTUSAN-682). Database tidak tersedia =
/// [`CatalogError::Database`]; baris di luar CHECK = [`CatalogError::Internal`].
///
/// Fungsi ini memakai koneksi sendiri; mesin harga (US-801) wajib membaca harga, margin, dan tarif lewat satu koneksi
/// bersama dalam satu snapshot, dengan `at` diambil sekali dari jam database (TD-123).
pub async fn effective_tax_rate(
    pool: &PgPool,
    at: OffsetDateTime,
) -> Result<Option<EffectiveTaxRate>, CatalogError> {
    let mut conn = pool.acquire().await?;
    service::effective_tax_rate(&mut conn, at).await
}
