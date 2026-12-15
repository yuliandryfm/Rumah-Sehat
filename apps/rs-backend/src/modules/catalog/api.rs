//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi dan modul lain.
//!
//! EN-24 (CR-013): tarif PPN berlaku dibaca hanya lewat [`effective_tax_rate`]; tidak ada tarif di kode
//! (KEPUTUSAN-673). Tanpa tarif berlaku pesanan wajib ditolak (KEPUTUSAN-673 butir 5, KEPUTUSAN-682).
//! CR-047 Paket 1: ringkasan harga pesanan korporat lewat [`corporate_quote`] (harga, margin, tanda PPN, dan tarif dari
//! satu snapshot dengan instan dari jam database, TD-123 R-3/R-4).

use super::service;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

pub use super::domain::{PackageKind, TaxTreatment};
pub use super::error::CatalogError;
pub use super::pricing::{
    CorporateQuote, CorporateQuoteError, EffectiveTaxRate, FeeTreatmentTerms, MarginSource,
    MarginTerms, PartyTax, PpnSplit, QuoteRejection, TaxProfileTerms, TaxRateError,
};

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
/// Fungsi ini memakai koneksi sendiri dan instan dari pemanggil; mesin harga memakai [`corporate_quote`], yang membaca
/// harga, margin, dan tarif dalam satu snapshot dengan instan dari jam database (TD-123).
pub async fn effective_tax_rate(
    pool: &PgPool,
    at: OffsetDateTime,
) -> Result<EffectiveTaxRate, TaxRateError> {
    let mut conn = pool.acquire().await?;
    service::effective_tax_rate(&mut conn, at).await
}

/// Ringkasan harga pesanan korporat untuk butir katalog `offer_id` dan `participants` peserta (US-1906 AC1,
/// KEPUTUSAN-736/737): dasar = maks(jumlah, minimal) × harga per peserta; PPN per pihak (klinik atas harga klinik,
/// Ruang Sehat atas margin, sesuai status PKP dan perlakuan yang berlaku; CR-057, ADR-036 butir 4), masing-masing
/// setengah ke atas (KEPUTUSAN-676). Satu pernyataan SQL pada `conn` (boleh di dalam transaksi
/// pemanggil), instan `at` dari `statement_timestamp()` database, tidak pernah dari masukan.
///
/// Galat: butir tidak tersedia = [`CorporateQuoteError::NotAvailable`]; jumlah tidak sah, melebihi maksimal, layanan
/// belum ditandai PPN, tarif belum diatur, atau pengaturan pajak pihak belum lengkap = [`CorporateQuoteError::Rejected`]; database/data rusak =
/// [`CorporateQuoteError::Catalog`]. Tidak menulis apa pun.
pub async fn corporate_quote(
    conn: &mut PgConnection,
    offer_id: Uuid,
    participants: i32,
) -> Result<CorporateQuote, CorporateQuoteError> {
    service::corporate_quote(conn, offer_id, participants).await
}

/// Klinik `partner_id` dapat dipilih sebagai klinik penaung tenaga kesehatan (US-202 AC1, AC4): rekanan belum terhapus,
/// berjenis klinik, dan aktif; syaratnya sama dengan daftar `GET /practitioner/v1/clinics`. `Ok(false)` untuk ID yang
/// tidak ada maupun klinik yang tidak aktif (pemanggil menjawab keduanya sama).
pub async fn selectable_clinic(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<bool, CatalogError> {
    super::clinic_directory::selectable_clinic(conn, partner_id).await
}

/// Klinik penaung untuk tampilan Verifikator tenaga kesehatan (US-203 AC1): nama tampilan, kota, dan apakah masih aktif.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClinicLabel {
    /// `partner.id`.
    pub id: Uuid,
    /// Nama tampilan rekanan.
    pub display_name: String,
    /// Kota rekanan.
    pub city_name: String,
    /// Masih dapat dipilih sebagai klinik penaung (belum terhapus, berjenis klinik, aktif; syarat [`selectable_clinic`]).
    pub selectable: bool,
}

/// Label klinik `partner_ids`, termasuk rekanan terhapus lunak atau tidak aktif (pengajuan tetap menunjuk kliniknya).
/// ID yang tidak ada tidak muncul di hasil. Hanya baca, tanpa harga atau kontak.
pub async fn clinic_labels(
    pool: &PgPool,
    partner_ids: &[Uuid],
) -> Result<Vec<ClinicLabel>, CatalogError> {
    super::clinic_directory::clinic_labels(pool, partner_ids).await
}
