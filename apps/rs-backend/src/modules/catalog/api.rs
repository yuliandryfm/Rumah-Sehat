//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi dan modul lain.
//!
//! EN-24 (CR-013): tarif PPN berlaku dibaca hanya lewat [`effective_tax_rate`]; tidak ada tarif di kode
//! (KEPUTUSAN-673) dan penghitungan pajak task terpisah (KEPUTUSAN-738). Tanpa tarif berlaku pesanan wajib ditolak
//! (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).

use super::service;
use sqlx::PgPool;
use time::OffsetDateTime;

pub use super::domain::PackageKind;
pub use super::error::CatalogError;
pub use super::pricing::{EffectiveTaxRate, TaxRateError};

/// Nama paket dan rekanan satu pilihan layanan (`partner_service_offer`) untuk tampilan pesanan korporat (CR-047
/// Paket 2, D3 KEPUTUSAN-1160). Tanpa harga dan margin (AB-13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferLabel {
    /// `partner_service_offer.id`.
    pub offer_id: foundation::Uuid,
    /// Nama jenis layanan di master (`service_type.name`).
    pub service_name: String,
    /// Jenis paket korporat; `None` bila jenis layanan kemudian dikeluarkan dari paket korporat.
    pub package_kind: Option<PackageKind>,
    /// Nama tampilan rekanan (`partner.display_name`).
    pub partner_name: String,
}

/// Nama pilihan layanan `offer_ids`, termasuk yang sudah dihapus lunak (pesanan tetap menunjuk pilihan layanan yang
/// dipesan); nama yang dikembalikan adalah nama saat ini.
/// ID yang tidak ada tidak muncul di hasil.
pub async fn offer_labels(
    pool: &PgPool,
    offer_ids: &[foundation::Uuid],
) -> Result<Vec<OfferLabel>, CatalogError> {
    service::offer_labels(pool, offer_ids).await
}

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
