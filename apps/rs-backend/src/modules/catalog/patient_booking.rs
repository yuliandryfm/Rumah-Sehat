//! Data katalog untuk pemesanan pendaftaran klinik/lab (US-402) oleh modul `ordering`, lewat `api`. Hanya baca tabel
//! milik modul ini (`partner`, `service_type`, `partner_service_offer`, `partner_service_price`, `margin_rule`,
//! `default_margin`, `partner_slot`). Modul kritis T1 (harga dan margin, ADR-015).
//!
//! - [`registration_offer`]: pilihan layanan dengan syarat tampil yang SAMA dengan informasi biaya US-601 dan pencarian
//!   US-401 (KEPUTUSAN-1745), beserta harga bayar satu orang menurut KEPUTUSAN-1766 (baris `partner_service_price`
//!   berlaku yang rentang pesertanya mencakup 1 orang + margin berlaku lewat [`pricing::effective_margin`] dan
//!   [`domain::retail_unit_price_idr`]). Tanpa PPN (KEPUTUSAN-669/TD-123 masih tertahan). Harga tidak tersedia = `price
//!   None` (gagal-tertutup).
//! - [`quote_with_partner_price`]: harga bayar satu orang dari harga rekanan lain (jawaban pemeriksaan sinkron AB-15)
//!   dengan margin yang sama, supaya pemanggil tidak menghitung margin sendiri.
//! - [`booking_slot`]: slot aktif rekanan (A7.4) untuk pemesanan pasien; kunci = `partner_id` dari pilihan layanan
//!   (bukan dari masukan) + ID pilihan layanan sebagai `service_external_id` (KEPUTUSAN-2061) + ID slot di sistem
//!   rekanan, sehingga slot layanan lain di rekanan yang sama tidak dapat dipesan.
//! - [`partner_cards`]: nama dan alamat rekanan untuk riwayat pesanan, termasuk rekanan yang kemudian terhapus atau
//!   tidak aktif (riwayat tetap menunjuk rekanannya).
//! - [`partner_integrations`]: status integrasi rekanan pelaksana pesanan korporat untuk penanda backoffice (pesanan ke
//!   klinik tanpa integrasi aktif tidak diteruskan otomatis, TD-740(f)).

use super::api::{MarginSource, MarginTerms};
use super::domain::{self, Margin, TaxTreatment};
use super::error::CatalogError;
use super::partner_slot::PartnerSlotView;
use super::pricing::{self, MarginColumns};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Jenis rekanan pemberi layanan pendaftaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookingPartnerType {
    /// Klinik.
    Clinic,
    /// Laboratorium.
    Lab,
}

/// Harga bayar satu orang beserta sumbernya (internal; harga rekanan dan margin tidak pernah ke respons, AB-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferUnitPrice {
    /// `partner_service_price.id` yang berlaku.
    pub partner_service_price_id: Uuid,
    /// Harga rekanan per orang.
    pub unit_partner_price_idr: i64,
    /// Sumber margin berlaku.
    pub margin_source: MarginSource,
    /// Nilai margin berlaku.
    pub margin: MarginTerms,
    /// Margin per orang setelah pembulatan (AB-11a).
    pub unit_margin_idr: i64,
    /// Harga bayar per orang (harga rekanan + margin), tanpa PPN.
    pub unit_price_idr: i64,
}

/// Pilihan layanan yang dapat dipesan pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationOffer {
    /// `partner_service_offer.id`.
    pub offer_id: Uuid,
    /// Nama layanan master.
    pub service_name: String,
    /// Rekanan pemilik pilihan layanan.
    pub partner_id: Uuid,
    /// Jenis rekanan.
    pub partner_type: BookingPartnerType,
    /// Harga bayar satu orang; `None` = harga sementara tidak tersedia.
    pub price: Option<OfferUnitPrice>,
    /// Perlakuan PPN jenis layanan; `None` = belum ditandai Keuangan atau kode tidak dikenal (KEPUTUSAN-1140).
    pub tax_treatment: Option<TaxTreatment>,
}

impl RegistrationOffer {
    /// Dapat dipesan sekarang (KEPUTUSAN-2062/2063), aturan yang sama dengan penanda `bookable` di katalog pasien
    /// (`patient_price::bookable`): harga tersedia dan "Bebas PPN". Pemesanan menolak selainnya sebelum slot ditahan.
    pub fn bookable(&self) -> bool {
        super::patient_price::bookable(
            self.tax_treatment.map(TaxTreatment::as_str),
            self.price.map(|p| p.unit_price_idr),
        )
    }
}

/// Nama dan alamat rekanan untuk tampilan pesanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerCard {
    /// `partner.id`.
    pub id: Uuid,
    /// Nama tampilan.
    pub display_name: String,
    /// Alamat.
    pub address_line: String,
    /// Kota.
    pub city_name: String,
    /// Provinsi.
    pub province_name: String,
}

struct OfferRow {
    offer_id: Uuid,
    service_name: String,
    partner_id: Uuid,
    partner_type: String,
    tax_treatment: Option<String>,
    partner_service_price_id: Option<Uuid>,
    partner_price_idr: Option<i64>,
    min_participants: Option<i32>,
    max_participants: Option<i32>,
    margin_rule_id: Option<Uuid>,
    margin_type: Option<String>,
    margin_percent_bp: Option<i32>,
    margin_fixed_idr: Option<i64>,
    default_margin_id: Option<Uuid>,
    default_margin_percent_bp: Option<i32>,
}

fn margin_terms(m: Margin) -> MarginTerms {
    MarginTerms::from(m)
}

fn unit_price(
    partner_service_price_id: Uuid,
    unit_partner_price_idr: i64,
    margin_source: MarginSource,
    margin: Margin,
) -> Option<OfferUnitPrice> {
    let unit_price_idr = domain::retail_unit_price_idr(unit_partner_price_idr, margin)?;
    Some(OfferUnitPrice {
        partner_service_price_id,
        unit_partner_price_idr,
        margin_source,
        margin: margin_terms(margin),
        unit_margin_idr: unit_price_idr.checked_sub(unit_partner_price_idr)?,
        unit_price_idr,
    })
}

/// Harga satu orang menurut KEPUTUSAN-1766 (sama dengan `patient_price::price_for_one_person`).
fn offer_price(r: &OfferRow) -> Option<OfferUnitPrice> {
    let price_id = r.partner_service_price_id?;
    let partner_price_idr = r.partner_price_idr?;
    let (min, max) = (r.min_participants?, r.max_participants?);
    if !(min..=max).contains(&1) {
        return None;
    }
    let (source, margin) = pricing::effective_margin(&MarginColumns {
        rule_id: r.margin_rule_id,
        rule_type: r.margin_type.as_deref(),
        rule_percent_bp: r.margin_percent_bp,
        rule_fixed_idr: r.margin_fixed_idr,
        default_id: r.default_margin_id,
        default_percent_bp: r.default_margin_percent_bp,
    })?;
    unit_price(price_id, partner_price_idr, source, margin)
}

/// Pilihan layanan `offer_id` bila tampil ke pasien (syarat US-401/US-601); selain itu `None`.
pub(super) async fn registration_offer(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<Option<RegistrationOffer>, CatalogError> {
    let row = sqlx::query_as!(
        OfferRow,
        r#"SELECT o.id AS offer_id, st.name AS service_name, p.id AS partner_id, p.partner_type, st.tax_treatment,
                  pr.id AS "partner_service_price_id?",
                  pr.price_idr AS "partner_price_idr?",
                  pr.min_participants AS "min_participants?",
                  pr.max_participants AS "max_participants?",
                  mr.id AS "margin_rule_id?",
                  mr.margin_type AS "margin_type?",
                  mr.percent_bp AS "margin_percent_bp?",
                  mr.fixed_idr AS "margin_fixed_idr?",
                  dm.id AS "default_margin_id?",
                  dm.percent_bp AS "default_margin_percent_bp?"
           FROM app.partner_service_offer o
           JOIN app.service_type st
                ON st.id = o.service_type_id AND st.deleted_at IS NULL AND st.package_kind IS NULL
           JOIN app.partner p
                ON p.id = o.partner_id AND p.deleted_at IS NULL AND p.lifecycle_status = 'active'
               AND p.integration_status = 'active' AND p.partner_type IN ('clinic', 'lab')
           LEFT JOIN LATERAL (
                SELECT x.id, x.price_idr, x.min_participants, x.max_participants FROM app.partner_service_price x
                 WHERE x.partner_service_offer_id = o.id AND x.deleted_at IS NULL AND x.effective_from <= now()
                 ORDER BY x.effective_from DESC LIMIT 1) pr ON true
           LEFT JOIN LATERAL (
                SELECT m.id, m.margin_type, m.percent_bp, m.fixed_idr FROM app.margin_rule m
                 WHERE m.partner_id = p.id AND m.deleted_at IS NULL AND m.effective_from <= now()
                 ORDER BY m.effective_from DESC LIMIT 1) mr ON true
           LEFT JOIN LATERAL (
                SELECT d.id, d.percent_bp FROM app.default_margin d
                 WHERE d.deleted_at IS NULL AND d.effective_from <= now()
                 ORDER BY d.effective_from DESC LIMIT 1) dm ON true
           WHERE o.id = $1 AND o.deleted_at IS NULL"#,
        offer_id,
    )
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let partner_type = match r.partner_type.as_str() {
        "clinic" => BookingPartnerType::Clinic,
        "lab" => BookingPartnerType::Lab,
        _ => return Err(CatalogError::Internal("partner_type_invalid")),
    };
    let price = offer_price(&r);
    Ok(Some(RegistrationOffer {
        offer_id: r.offer_id,
        service_name: r.service_name,
        partner_id: r.partner_id,
        partner_type,
        price,
        tax_treatment: r.tax_treatment.as_deref().and_then(TaxTreatment::parse),
    }))
}

/// Perlakuan PPN jenis layanan pilihan `offer_id` (`service_type.tax_treatment`, KEPUTUSAN-674). `None` = belum ditandai
/// Keuangan, kode tidak dikenal, atau pilihan tidak ada (layanan tidak dapat dipesan/dibayar, KEPUTUSAN-1140).
pub(super) async fn offer_tax_treatment(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<Option<TaxTreatment>, CatalogError> {
    let code = sqlx::query_scalar!(
        "SELECT st.tax_treatment FROM app.partner_service_offer o \
           JOIN app.service_type st ON st.id = o.service_type_id \
          WHERE o.id = $1",
        offer_id,
    )
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(code.as_deref().and_then(TaxTreatment::parse))
}

/// Harga bayar satu orang bila harga rekanan per orang = `unit_partner_price_idr` (jawaban pemeriksaan sinkron, AB-15)
/// dengan margin yang sama dengan `base`. `None` bila di luar batas Rupiah.
pub(super) fn quote_with_partner_price(
    base: &OfferUnitPrice,
    unit_partner_price_idr: i64,
) -> Option<OfferUnitPrice> {
    let margin = match base.margin {
        MarginTerms::PercentBp(bp) => Margin::PercentBp(bp),
        MarginTerms::FixedIdr(v) => Margin::FixedIdr(v),
    };
    unit_price(
        base.partner_service_price_id,
        unit_partner_price_idr,
        base.margin_source,
        margin,
    )
}

/// Slot aktif `external_id` milik rekanan `partner_id` untuk pilihan layanan `offer_id` (`service_external_id` = ID
/// pilihan layanan Ruang Sehat, KEPUTUSAN-2061). `None` bila tidak ada, terhapus, milik rekanan lain, atau milik
/// layanan lain (gagal-tertutup).
pub(super) async fn booking_slot(
    pool: &PgPool,
    partner_id: Uuid,
    offer_id: Uuid,
    external_id: &str,
) -> Result<Option<PartnerSlotView>, CatalogError> {
    let service_external_id = offer_id.hyphenated().to_string();
    Ok(sqlx::query_as!(
        PartnerSlotView,
        "SELECT external_id, service_external_id, start_at, end_at, time_zone, capacity, available_count, synced_at \
           FROM app.partner_slot \
          WHERE partner_id = $1 AND service_external_id = $2 AND external_id = $3 AND deleted_at IS NULL",
        partner_id,
        service_external_id,
        external_id,
    )
    .fetch_optional(pool)
    .await?)
}

/// Nama dan alamat rekanan `ids`, termasuk yang terhapus lunak atau tidak aktif. ID yang tidak ada tidak muncul.
pub(super) async fn partner_cards(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<PartnerCard>, CatalogError> {
    Ok(sqlx::query_as!(
        PartnerCard,
        "SELECT id, display_name, address_line, city_name, province_name FROM app.partner WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await?)
}

/// Zona waktu rekanan `partner_id` (nama IANA, AB-40), termasuk rekanan terhapus lunak (pesanan tetap menunjuk
/// rekanannya). `None` = rekanan tidak ada. Hanya baca, tanpa kunci baris.
pub(super) async fn partner_time_zone(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<Option<String>, CatalogError> {
    Ok(sqlx::query_scalar!(
        "SELECT time_zone FROM app.partner WHERE id = $1",
        partner_id,
    )
    .fetch_optional(conn)
    .await?)
}

/// Status integrasi rekanan untuk tampilan pesanan korporat di backoffice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartnerIntegration {
    /// `partner.id`.
    pub id: Uuid,
    /// `partner.integration_status` (CHECK DD A5.1: `not_started`, `testing`, `active`, `disrupted`, `inactive`).
    pub integration_status: String,
}

/// Status integrasi rekanan `ids`, termasuk yang terhapus lunak atau tidak aktif. ID yang tidak ada tidak muncul.
pub(super) async fn partner_integrations(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<PartnerIntegration>, CatalogError> {
    Ok(sqlx::query_as!(
        PartnerIntegration,
        "SELECT id, integration_status FROM app.partner WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn row(price: Option<i64>, min: i32, max: i32) -> OfferRow {
        OfferRow {
            offer_id: new_id(),
            service_name: "Cek darah".into(),
            partner_id: new_id(),
            partner_type: "lab".into(),
            tax_treatment: Some("exempt".into()),
            partner_service_price_id: price.map(|_| new_id()),
            partner_price_idr: price,
            min_participants: price.map(|_| min),
            max_participants: price.map(|_| max),
            margin_rule_id: None,
            margin_type: None,
            margin_percent_bp: None,
            margin_fixed_idr: None,
            default_margin_id: Some(new_id()),
            default_margin_percent_bp: Some(500),
        }
    }

    // trace: KEPUTUSAN-1766 (harga satu orang = harga rekanan + margin; rentang wajib mencakup 1 orang), AB-11a
    #[test]
    fn unit_price_follows_the_patient_price_rule_and_fails_closed() {
        let p = offer_price(&row(Some(100_000), 1, 1)).unwrap();
        assert_eq!(
            (
                p.unit_partner_price_idr,
                p.unit_margin_idr,
                p.unit_price_idr
            ),
            (100_000, 5_000, 105_000)
        );
        assert!(matches!(p.margin_source, MarginSource::Default(_)));
        assert_eq!(offer_price(&row(Some(100_000), 2, 10)), None);
        assert_eq!(offer_price(&row(None, 1, 1)), None);
        let mut no_margin = row(Some(100_000), 1, 1);
        no_margin.default_margin_id = None;
        no_margin.default_margin_percent_bp = None;
        assert_eq!(offer_price(&no_margin), None);
    }

    // trace: AB-15 (harga rekanan terbaru dengan margin yang sama), AB-11a (pembulatan setengah ke atas)
    #[test]
    fn partner_quote_reuses_the_same_margin() {
        let base = offer_price(&row(Some(100_000), 1, 1)).unwrap();
        let q = quote_with_partner_price(&base, 101_010).unwrap();
        assert_eq!((q.unit_margin_idr, q.unit_price_idr), (5_051, 106_061));
        assert_eq!(q.margin_source, base.margin_source);
        assert_eq!(quote_with_partner_price(&base, -1), None);
    }
}
