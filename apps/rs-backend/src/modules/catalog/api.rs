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
pub use super::partner_slot::{PartnerSlotView, REMOVED_BY_PARTNER, SlotSyncCounts, SlotUpsert};
pub use super::patient_booking::{
    BookingPartnerType, OfferUnitPrice, PartnerCard, PartnerIntegration, RegistrationOffer,
};
pub use super::payment_target::{CorporatePaymentTarget, InvoiceIssuer, SettlementAccount};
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

pub use super::consultation_clinic::ConsultationClinic;
pub use super::consultation_price::ConsultationPrice;

/// Tanda PPN tarif konsultasi profesi `profession` (kode `health_worker.profession`) di koneksi atau transaksi pemanggil
/// (US-304, KEPUTUSAN-2025). `Ok(None)` = belum ditandai Keuangan; hanya `Exempt` yang dapat dipesan dan dibayar.
pub async fn consultation_tax_treatment(
    conn: &mut PgConnection,
    profession: &str,
) -> Result<Option<TaxTreatment>, CatalogError> {
    super::consultation_price::consultation_tax_treatment(conn, profession).await
}

/// Kode profesi yang tarif konsultasinya bertanda `Exempt` (satu-satunya tanda yang dapat dipesan dan dibayar,
/// KEPUTUSAN-2287), untuk menyaring pencarian tenaga kesehatan pasien (US-303 AC1, TD-1204). Hanya baca.
pub async fn bookable_consultation_professions(pool: &PgPool) -> Result<Vec<String>, CatalogError> {
    super::consultation_price::bookable_consultation_professions(pool).await
}

/// Harga bayar konsultasi untuk tarif `fee_idr` di klinik penaung `clinic_id` (tarif + margin efektif klinik, AB-11a;
/// ADR-038 butir 4). `Ok(None)` bila klinik tidak lagi tampil untuk pasien atau tanpa margin berlaku (tidak dapat
/// dipesan atau dibayar). Hanya baca.
pub async fn consultation_price(
    conn: &mut PgConnection,
    clinic_id: Uuid,
    fee_idr: i64,
) -> Result<Option<ConsultationPrice>, CatalogError> {
    super::consultation_price::consultation_price(conn, clinic_id, fee_idr).await
}

/// Klinik penaung yang dapat tampil di pencarian tenaga kesehatan oleh pasien (US-303 AC1-AC2): klinik aktif dan
/// terintegrasi dengan margin berlaku (US-205 AC2, AB-54), urut ID. Harga bayar konsultasi dihitung lewat
/// [`ConsultationClinic::patient_price_idr`]; margin tidak pernah keluar (AB-13). Hanya baca.
pub async fn consultation_clinics(pool: &PgPool) -> Result<Vec<ConsultationClinic>, CatalogError> {
    super::consultation_clinic::consultation_clinics(pool).await
}

/// Klinik penaung uji dengan margin persen (basis poin) untuk test unit modul lain.
#[cfg(test)]
pub fn consultation_clinic_for_test(
    id: Uuid,
    display_name: &str,
    percent_bp: i32,
) -> ConsultationClinic {
    super::consultation_clinic::for_test(id, display_name, percent_bp)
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

/// Mengunci baris rekanan pemanggil untuk satu pesan sinkron Partner Integration API (US-1402) dan mengembalikan zona
/// waktunya (AB-40). `None` = rekanan tidak ada atau terhapus lunak. Di transaksi pemanggil.
pub async fn lock_partner_for_sync(
    conn: &mut PgConnection,
    scope: &authz::PartnerScope,
) -> Result<Option<String>, CatalogError> {
    super::partner_slot::lock_partner_for_sync(conn, scope).await
}

/// Perubahan slot dari rekanan (US-1402 AC1, DD A7.4): simpan `upserts`, hapus lunak `removals` yang aktif. Di
/// transaksi pemanggil setelah [`lock_partner_for_sync`]; masukan sudah divalidasi pemanggil.
pub async fn apply_slot_changes(
    conn: &mut PgConnection,
    scope: &authz::PartnerScope,
    time_zone: &str,
    synced_at: OffsetDateTime,
    upserts: &[SlotUpsert],
    removals: &[String],
) -> Result<SlotSyncCounts, CatalogError> {
    super::partner_slot::apply_slot_changes(conn, scope, time_zone, synced_at, upserts, removals)
        .await
}

/// Snapshot slot satu layanan rekanan (ADR-014 butir 6): simpan `slots`, hapus lunak slot aktif layanan itu yang tidak
/// dikirim. Di transaksi pemanggil setelah [`lock_partner_for_sync`].
pub async fn replace_service_slots(
    conn: &mut PgConnection,
    scope: &authz::PartnerScope,
    time_zone: &str,
    synced_at: OffsetDateTime,
    service_external_id: &str,
    slots: &[SlotUpsert],
) -> Result<SlotSyncCounts, CatalogError> {
    super::partner_slot::replace_service_slots(
        conn,
        scope,
        time_zone,
        synced_at,
        service_external_id,
        slots,
    )
    .await
}

/// ID layanan di `service_external_ids` yang bukan ID pilihan layanan klinik/lab Ruang Sehat milik rekanan pemanggil
/// (KEPUTUSAN-2061; slotnya tidak tampil ke pasien). Unik, urut naik. Di transaksi pemanggil.
pub async fn unmapped_slot_services(
    conn: &mut PgConnection,
    scope: &authz::PartnerScope,
    service_external_ids: &[String],
) -> Result<Vec<String>, CatalogError> {
    super::partner_slot::unmapped_service_ids(conn, scope, service_external_ids).await
}

/// Rekanan `partner_id` boleh memakai Partner Integration API (dibaca di setiap permintaan klien integrasi, tanpa cache).
pub async fn partner_accepts_integration(
    pool: &PgPool,
    partner_id: Uuid,
) -> Result<bool, CatalogError> {
    super::partner_slot::partner_accepts_integration(pool, partner_id).await
}

/// Slot aktif `external_id` milik rekanan pemanggil (`None` untuk slot rekanan lain, terhapus, atau tidak ada).
pub async fn own_partner_slot(
    pool: &PgPool,
    scope: &authz::PartnerScope,
    external_id: &str,
) -> Result<Option<PartnerSlotView>, CatalogError> {
    super::partner_slot::own_slot(pool, scope, external_id).await
}

/// US-402: pilihan layanan `offer_id` yang tampil ke pasien (syarat US-401/US-601) beserta harga bayar satu orang
/// (KEPUTUSAN-1766, tanpa PPN) dan perlakuan PPN-nya (`RegistrationOffer::bookable`, KEPUTUSAN-2062). `None` = tidak
/// ada atau tidak tampil (pemanggil menjawab `3001`).
pub async fn registration_offer(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<Option<RegistrationOffer>, CatalogError> {
    super::patient_booking::registration_offer(pool, offer_id).await
}

/// US-802 slice 2: perlakuan PPN jenis layanan pilihan `offer_id`; `None` = belum ditandai (tidak dapat dibayar,
/// KEPUTUSAN-1140).
pub async fn offer_tax_treatment(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<Option<TaxTreatment>, CatalogError> {
    super::patient_booking::offer_tax_treatment(pool, offer_id).await
}

/// US-402 (AB-15): harga bayar satu orang dari harga rekanan terbaru `unit_partner_price_idr` dengan margin `base`.
pub fn quote_with_partner_price(
    base: &OfferUnitPrice,
    unit_partner_price_idr: i64,
) -> Option<OfferUnitPrice> {
    super::patient_booking::quote_with_partner_price(base, unit_partner_price_idr)
}

/// US-402: slot aktif `external_id` milik rekanan `partner_id` untuk pilihan layanan `offer_id` (keduanya dari pilihan
/// layanan, bukan masukan pasien; KEPUTUSAN-2061). Slot layanan lain = `None`.
pub async fn booking_slot(
    pool: &PgPool,
    partner_id: Uuid,
    offer_id: Uuid,
    external_id: &str,
) -> Result<Option<PartnerSlotView>, CatalogError> {
    super::patient_booking::booking_slot(pool, partner_id, offer_id, external_id).await
}

/// US-403/US-406: nama dan alamat rekanan `ids`, termasuk yang terhapus lunak atau tidak aktif.
pub async fn partner_cards(pool: &PgPool, ids: &[Uuid]) -> Result<Vec<PartnerCard>, CatalogError> {
    super::patient_booking::partner_cards(pool, ids).await
}

/// Status integrasi rekanan `ids` (`partner.integration_status`) untuk penanda pesanan korporat di backoffice: rekanan
/// tanpa status `active` tidak menerima penerusan pesanan otomatis. Termasuk rekanan terhapus lunak atau tidak aktif.
pub async fn partner_integrations(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<PartnerIntegration>, CatalogError> {
    super::patient_booking::partner_integrations(pool, ids).await
}

/// Kesiapan rekanan `partner_id` untuk pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3, US-1921 AC8):
/// rekening settlement Aktif beserta ID settlement DOKU, penanda perjanjian korporat yang berlaku, dan apakah perlakuan
/// PPN biaya layanan pembayaran sudah diisi (ADR-036 butir 2, 4, 9; TD-646). Satu pernyataan pada `conn`; tidak menulis
/// apa pun.
pub async fn corporate_payment_target(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<CorporatePaymentTarget, CatalogError> {
    super::payment_target::corporate_payment_target(conn, partner_id)
        .await
        .map_err(|_| CatalogError::Database)
}

/// Zona waktu rekanan pelaksana (nama IANA, AB-40) untuk jadwal pesanan korporat (US-1911 AC1), dibaca di transaksi
/// pemanggil tanpa kunci baris. `None` = rekanan tidak ada.
pub async fn partner_time_zone(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<String>, CatalogError> {
    super::patient_booking::partner_time_zone(conn, partner_id).await
}

/// Identitas klinik penerbit invoice korporat (CR-057 Paket 4A, US-1909 AC1, ADR-036 butir 3): nama badan, alamat, dan
/// NPWP profil pajak `tax_profile_id` yang dikunci pesanan, dibaca di transaksi pemanggil. `None` = rekanan tidak ada.
pub async fn corporate_invoice_issuer(
    conn: &mut PgConnection,
    partner_id: Uuid,
    tax_profile_id: Option<Uuid>,
) -> Result<Option<InvoiceIssuer>, CatalogError> {
    super::payment_target::corporate_invoice_issuer(conn, partner_id, tax_profile_id)
        .await
        .map_err(|_| CatalogError::Database)
}

pub use super::integration_status::{
    IntegratedPartnerCounts, IntegrationStatusChange, PartnerIntegrationRow,
};

/// US-1405: semua rekanan tidak terhapus untuk pemantauan integrasi (nama tampil lalu ID).
pub async fn partner_integration_rows(
    pool: &PgPool,
) -> Result<Vec<PartnerIntegrationRow>, CatalogError> {
    super::integration_status::rows(pool).await
}

/// US-1405: satu rekanan tidak terhapus; `lock` = kunci baris (FOR UPDATE) di transaksi pemanggil.
pub async fn partner_integration_row(
    conn: &mut PgConnection,
    partner_id: Uuid,
    lock: bool,
) -> Result<Option<PartnerIntegrationRow>, CatalogError> {
    super::integration_status::row(conn, partner_id, lock).await
}

/// US-1405: mengubah status integrasi bila status sekarang masih `change.from` (`false` = tidak ada perubahan). Aturan
/// transisi, otorisasi, dan audit E-10 milik pemanggil (modul `integration_gateway`).
pub async fn set_partner_integration_status(
    conn: &mut PgConnection,
    change: &IntegrationStatusChange<'_>,
) -> Result<bool, CatalogError> {
    super::integration_status::apply(conn, change).await
}

/// US-1405: rekanan tidak terhapus berstatus integrasi `status` beserta waktu perubahannya, terlama dulu.
pub async fn partners_in_integration_status(
    pool: &PgPool,
    status: &str,
) -> Result<Vec<(Uuid, OffsetDateTime)>, CatalogError> {
    super::integration_status::in_status(pool, status).await
}

/// US-1405 AC3 (KPI-03/KPI-04, AB-64): jumlah klinik dan lab terintegrasi; `scope` hanya untuk test.
pub async fn integrated_partner_counts(
    pool: &PgPool,
    scope: Option<&[Uuid]>,
) -> Result<IntegratedPartnerCounts, CatalogError> {
    super::integration_status::integrated_counts(pool, scope).await
}
