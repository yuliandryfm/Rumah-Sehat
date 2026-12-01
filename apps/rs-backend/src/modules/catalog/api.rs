//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi dan modul lain.
//!
//! EN-24 (CR-013): tarif PPN berlaku dibaca hanya lewat [`effective_tax_rate`]; tidak ada tarif di kode
//! (KEPUTUSAN-673) dan penghitungan pajak task terpisah (KEPUTUSAN-738). Tanpa tarif berlaku pesanan wajib ditolak
//! (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).

use super::service;
use sqlx::PgPool;
use time::OffsetDateTime;

pub use super::domain::PackageKind;
pub use super::error::{
    CatalogError, PRICE_CHANGED_CONCURRENTLY, SERVICE_CODE_TAKEN, SERVICE_TYPE_IN_USE,
};
pub use super::pricing::{EffectiveTaxRate, TaxRateError};

/// Tarif PPN PB-21 yang berlaku pada instan `at` (DD A6.8, pola berlaku-mulai §0.8). Belum diatur Keuangan =
/// [`TaxRateError::NotSet`] (gagal-tertutup, tidak pernah 0%, KEPUTUSAN-673 butir 5). Database tidak tersedia =
/// [`CatalogError::Database`]; baris di luar CHECK = [`CatalogError::Internal`], keduanya di [`TaxRateError::Catalog`].
///
/// Fungsi ini memakai koneksi sendiri; mesin harga (US-801) wajib membaca harga, margin, dan tarif lewat satu koneksi
/// bersama dalam satu snapshot (satu query atau REPEATABLE READ), dengan `at` diambil sekali dari jam database dan
/// dipakai untuk ketiganya (TD-123).
pub async fn effective_tax_rate(
    pool: &PgPool,
    at: OffsetDateTime,
) -> Result<EffectiveTaxRate, TaxRateError> {
    let mut conn = pool.acquire().await?;
    service::effective_tax_rate(&mut conn, at).await
}
