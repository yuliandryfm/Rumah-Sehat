//! Use case informasi biaya MCU dan pemeriksaan lab untuk aplikasi pasien (US-601 AC1-AC3, US-602 bagian backend).
//! Hanya baca, tanpa login (PRD US-601 AC1 "termasuk yang belum masuk"), tanpa aksi sensitif (PRD US-601 "Audit:
//! tidak ada aksi sensitif"), sehingga tanpa audit trail. Modul kritis T1 (harga dan margin, ADR-015).
//!
//! Hasil = pilihan layanan rekanan (`partner_service_offer`) yang tampil ke pasien dengan syarat yang sama dengan
//! pencarian klinik dan lab US-401 (KEPUTUSAN-1745), satu baris per rekanan yang menyediakan layanan itu, sehingga satu
//! layanan dapat dibandingkan antar-rekanan (filter `service_type_id`).
//!
//! Harga bayar di aplikasi (AB-14) per KEPUTUSAN-1766 (`[USER]` 2026-12-15 "A"): harga layanan rekanan yang diisi Back
//! Office (CR-023, KEPUTUSAN-547) ditambah margin berlaku (US-809), dihitung hanya lewat kode harga yang ada
//! ([`price_for_one_person`]):
//! - harga rekanan = baris `partner_service_price` yang berlaku sekarang untuk pilihan layanan non-paket
//!   (`package_kind IS NULL`, syarat tampil); dipakai hanya bila rentang pesertanya mencakup 1 orang. Harga paket
//!   korporat tidak pernah dipakai karena paket korporat tidak tampil;
//! - margin = [`pricing::effective_margin`] (aturan berlaku rekanan menang, tanpa itu margin default; KEPUTUSAN-1310);
//! - harga = [`domain::retail_unit_price_idr`]: harga rekanan + margin (persen dibulatkan ke Rupiah terdekat, setengah
//!   ke atas, AB-11a; nominal ditambahkan utuh) untuk satu orang. **Tanpa PPN**: pasien melihat harga layanan sebagai
//!   satu angka (harga rekanan + margin) dan pajak tampil sebagai baris terpisah di rincian pesanan (AB-13, AB-10a);
//!   ongkos kirim dan biaya transaksi juga tidak termasuk (AB-11a, AB-12);
//! - tanpa harga berlaku, rentang yang tidak mencakup 1 orang, tanpa margin berlaku, atau hasil di luar batas Rupiah =
//!   `None`: aplikasi menyatakan harga sementara tidak tersedia (AC3, KU-08), tanpa angka lama atau perkiraan
//!   (gagal-tertutup, KEPUTUSAN-1310). Syarat tampil tidak berubah karena harga.
//!
//! Harga rekanan dan margin tidak pernah keluar ke respons (AB-13). Pemeriksaan ulang harga ke sistem rekanan saat
//! memesan (AB-15) dan harga terkunci pasien (A8, TD-123) bukan bagian use case ini.
//!
//! Urutan: bawaan nama layanan, nama rekanan, lalu ID (keyset di SQL). Urutan harga terendah (AC1): harga dihitung di
//! server dengan kode harga di atas, sehingga semua baris yang cocok dengan filter dibaca, diurutkan harga naik dengan
//! harga tidak tersedia di akhir (urutan nama sebagai pemecah seri), lalu dipotong per halaman.
//!
//! Yang belum ada dan alasannya (tidak ditebak, anti-halu):
//! - daftar pemeriksaan dalam paket dan informasi persiapan (AC2): tabel rincian paket (DD A7.2) dan kolom persiapan
//!   belum ada; yang tersedia hanya deskripsi jenis layanan master ("isi paket", DD A7.8);
//! - jenis "paket MCU" vs "pemeriksaan lab": master jenis layanan tidak punya penggolongan itu (granularitas master
//!   `[TIDAK DIKETAHUI]`, CR-023), sehingga pencarian memakai nama layanan dan jenis rekanan (klinik/lab).

use super::domain;
use super::error::CatalogError;
use super::patient_catalog::{self, PatientPartnerType};
use super::patient_repo::{self, OfferSearch, PatientServiceRow, PriceOfferRow};
use super::pricing::{self, MarginColumns};
use envelope::{FieldError, Meta};
use foundation::Uuid;
use sqlx::PgPool;

/// Urutan hasil informasi biaya.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum OfferSort {
    /// Bawaan: nama layanan, nama rekanan, lalu ID.
    #[default]
    Name,
    /// Harga bayar terendah dahulu; harga tidak tersedia di akhir (US-601 AC1).
    PriceAsc,
}

/// Masukan pencarian informasi biaya dari query string (belum divalidasi).
pub(super) struct OfferSearchInput<'a> {
    pub(super) partner_type: Option<PatientPartnerType>,
    pub(super) city: Option<&'a str>,
    pub(super) service: Option<&'a str>,
    pub(super) service_type_id: Option<&'a str>,
    pub(super) sort: OfferSort,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Rekanan penyedia satu pilihan layanan.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OfferPartner {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) partner_type: PatientPartnerType,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) time_zone: String,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
}

/// Satu pilihan layanan rekanan beserta harga bayar di aplikasi. Tidak membawa harga rekanan atau margin.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PriceOffer {
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) service_name: String,
    pub(super) description: Option<String>,
    pub(super) partner: OfferPartner,
    /// Harga bayar di aplikasi untuk satu orang, tanpa PPN (lihat dokumen modul); `None` = sementara tidak tersedia.
    pub(super) patient_price_idr: Option<i64>,
    /// Dapat dipesan sekarang ([`bookable`], KEPUTUSAN-2062).
    pub(super) bookable: bool,
}

/// Kolom harga rekanan berlaku dan margin berlaku satu pilihan layanan (dibaca satu pernyataan SQL). Dipakai bersama
/// informasi biaya (US-601) dan layanan di pencarian/detail klinik dan lab (US-401, KEPUTUSAN-2060), sehingga harga
/// yang tampil di kedua layar selalu sama.
pub(super) struct PriceInputs<'a> {
    pub(super) partner_price_idr: Option<i64>,
    pub(super) min_participants: Option<i32>,
    pub(super) max_participants: Option<i32>,
    pub(super) margin: MarginColumns<'a>,
}

impl<'a> From<&'a PriceOfferRow> for PriceInputs<'a> {
    fn from(r: &'a PriceOfferRow) -> Self {
        Self {
            partner_price_idr: r.partner_price_idr,
            min_participants: r.min_participants,
            max_participants: r.max_participants,
            margin: MarginColumns {
                rule_id: r.margin_rule_id,
                rule_type: r.margin_type.as_deref(),
                rule_percent_bp: r.margin_percent_bp,
                rule_fixed_idr: r.margin_fixed_idr,
                default_id: r.default_margin_id,
                default_percent_bp: r.default_margin_percent_bp,
            },
        }
    }
}

impl<'a> From<&'a PatientServiceRow> for PriceInputs<'a> {
    fn from(r: &'a PatientServiceRow) -> Self {
        Self {
            partner_price_idr: r.partner_price_idr,
            min_participants: r.min_participants,
            max_participants: r.max_participants,
            margin: MarginColumns {
                rule_id: r.margin_rule_id,
                rule_type: r.margin_type.as_deref(),
                rule_percent_bp: r.margin_percent_bp,
                rule_fixed_idr: r.margin_fixed_idr,
                default_id: r.default_margin_id,
                default_percent_bp: r.default_margin_percent_bp,
            },
        }
    }
}

/// Harga bayar satu orang (KEPUTUSAN-1766): harga rekanan berlaku yang rentang pesertanya mencakup 1 orang, ditambah
/// margin berlaku, lewat [`pricing::effective_margin`] dan [`domain::retail_unit_price_idr`]. `None` bila salah satu
/// tidak ada atau tidak sah (gagal-tertutup).
pub(super) fn price_for_one_person(p: &PriceInputs<'_>) -> Option<i64> {
    let partner_price_idr = p.partner_price_idr?;
    let (min, max) = (p.min_participants?, p.max_participants?);
    if !(min..=max).contains(&1) {
        return None;
    }
    let (_, margin) = pricing::effective_margin(&p.margin)?;
    domain::retail_unit_price_idr(partner_price_idr, margin)
}

/// Layanan dapat dipesan pasien sekarang (KEPUTUSAN-2062, KEPUTUSAN-2063): harga bayar satu orang tersedia **dan**
/// Keuangan sudah menandai layanan "Bebas PPN". Belum ditandai (`None`, KEPUTUSAN-1140), kode tidak dikenal, atau
/// "Kena PPN" = tidak dapat dipesan: kolom PPN pesanan pasien belum diputuskan (KEPUTUSAN-669, TD-123), sehingga
/// pembayaran menolak layanan selain "Bebas PPN" (`3213`) dan pemesanan tidak boleh menahan slot yang tidak dapat
/// dibayar. Aturan yang sama dipakai pemesanan lewat [`super::patient_booking::RegistrationOffer::bookable`].
pub(super) fn bookable(tax_treatment: Option<&str>, patient_price_idr: Option<i64>) -> bool {
    patient_price_idr.is_some()
        && tax_treatment.and_then(domain::TaxTreatment::parse) == Some(domain::TaxTreatment::Exempt)
}

fn to_offer(r: PriceOfferRow) -> Result<PriceOffer, CatalogError> {
    let partner_type = PatientPartnerType::parse(&r.partner_type)
        .ok_or(CatalogError::Internal("partner_type_invalid"))?;
    let patient_price_idr = price_for_one_person(&PriceInputs::from(&r));
    let bookable = bookable(r.tax_treatment.as_deref(), patient_price_idr);
    Ok(PriceOffer {
        offer_id: r.offer_id,
        service_type_id: r.service_type_id,
        service_name: r.service_name,
        description: r.service_description,
        partner: OfferPartner {
            id: r.partner_id,
            display_name: r.display_name,
            partner_type,
            address_line: r.address_line,
            city_name: r.city_name,
            province_name: r.province_name,
            time_zone: r.time_zone,
            latitude: r.latitude,
            longitude: r.longitude,
        },
        patient_price_idr,
        bookable,
    })
}

fn service_type_filter(raw: Option<&str>) -> Result<Option<Uuid>, CatalogError> {
    raw.map(Uuid::parse_str).transpose().map_err(|_| {
        CatalogError::Validation(vec![FieldError::new(
            "service_type_id",
            "invalid_format",
            "ID jenis layanan tidak valid",
        )])
    })
}

/// Urutkan harga naik dengan harga tidak tersedia di akhir. Pengurutan stabil: seri tetap dalam urutan masukan (urutan
/// nama dari SQL).
fn sort_by_price(items: &mut [PriceOffer]) {
    items.sort_by_key(|o| (o.patient_price_idr.is_none(), o.patient_price_idr));
}

/// Satu halaman dari daftar yang sudah diurutkan: mulai sesudah `after` (ID pilihan layanan). Cursor yang tidak ada di
/// daftar = halaman kosong (sama dengan cursor asing, tanpa oracle keberadaan baris tersembunyi).
fn page_after(
    mut items: Vec<PriceOffer>,
    after: Option<Uuid>,
    keep: usize,
) -> (Vec<PriceOffer>, Meta) {
    let start = match after {
        None => 0,
        Some(id) => match items.iter().position(|o| o.offer_id == id) {
            Some(i) => i.saturating_add(1),
            None => items.len(),
        },
    };
    let mut page = items.split_off(start.min(items.len()));
    let has_more = page.len() > keep;
    page.truncate(keep);
    let next_cursor = if has_more {
        page.last().map(|o| o.offer_id.hyphenated().to_string())
    } else {
        None
    };
    (
        page,
        Meta {
            next_cursor,
            has_more,
        },
    )
}

/// Cari pilihan layanan rekanan berdasarkan nama layanan atau pemeriksaan, kota, jenis rekanan, dan jenis layanan
/// master (US-601 AC1). Urutan bawaan nama layanan, nama rekanan, lalu ID; atau harga terendah dahulu
/// ([`OfferSort::PriceAsc`]). Cursor = ID pilihan layanan terakhir halaman sebelumnya pada urutan yang sama.
pub(super) async fn search_offers(
    pool: &PgPool,
    input: &OfferSearchInput<'_>,
) -> Result<(Vec<PriceOffer>, Meta), CatalogError> {
    let city = patient_catalog::search_pattern("city", input.city)?;
    let service = patient_catalog::search_pattern("q", input.service)?;
    let service_type_id = service_type_filter(input.service_type_id)?;
    let limit = patient_catalog::page_size(input.limit)?;
    let after = patient_catalog::cursor(input.cursor)?;
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let by_name = input.sort == OfferSort::Name;
    let rows = patient_repo::search_offers(
        pool,
        &OfferSearch {
            partner_type: input.partner_type.map(PatientPartnerType::as_str),
            city_pattern: city.as_deref(),
            service_pattern: service.as_deref(),
            service_type_id,
            after: if by_name { after } else { None },
            fetch: by_name.then(|| limit.saturating_add(1)),
        },
    )
    .await?;
    let mut items = rows
        .into_iter()
        .map(to_offer)
        .collect::<Result<Vec<_>, _>>()?;
    if by_name {
        // SQL sudah memulai sesudah cursor; potong ukuran halaman saja.
        return Ok(page_after(items, None, keep));
    }
    sort_by_price(&mut items);
    Ok(page_after(items, after, keep))
}

/// Rincian satu pilihan layanan (US-601 AC2; US-602: layanan dan rekanan terpilih untuk diteruskan ke pendaftaran,
/// juga dibuka ulang setelah pengguna masuk). Pilihan layanan yang tidak ada, terhapus, paket korporat, atau rekanannya
/// tidak tampil dijawab sama: [`CatalogError::NotFound`].
pub(super) async fn offer_detail(
    pool: &PgPool,
    offer_id: Uuid,
) -> Result<PriceOffer, CatalogError> {
    let row = patient_repo::visible_offer(pool, offer_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    to_offer(row)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;

    fn price(r: &PriceOfferRow) -> Option<i64> {
        price_for_one_person(&PriceInputs::from(r))
    }

    // trace: US-601 AC1 (filter jenis layanan untuk membandingkan satu layanan antar-rekanan)
    #[test]
    fn service_type_filter_accepts_uuid_and_rejects_the_rest() {
        assert_eq!(service_type_filter(None).unwrap(), None);
        let id = Uuid::parse_str("0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b").unwrap();
        assert_eq!(
            service_type_filter(Some("0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")).unwrap(),
            Some(id)
        );
        match service_type_filter(Some("bukan-uuid")) {
            Err(CatalogError::Validation(f)) => assert_eq!(f[0].field, "service_type_id"),
            other => panic!("{other:?}"),
        }
    }

    /// Baris dengan harga rekanan `price` (rentang 1-10) tanpa margin apa pun.
    fn row(price: Option<i64>) -> PriceOfferRow {
        PriceOfferRow {
            offer_id: new_id(),
            service_type_id: new_id(),
            service_name: "Pemeriksaan darah lengkap".to_string(),
            service_description: None,
            tax_treatment: None,
            partner_id: new_id(),
            display_name: "Lab Rekanan".to_string(),
            partner_type: "lab".to_string(),
            address_line: "Jl. Contoh No. 1".to_string(),
            city_name: "Kota Contoh".to_string(),
            province_name: "Provinsi Contoh".to_string(),
            time_zone: "Asia/Jakarta".to_string(),
            latitude: None,
            longitude: None,
            partner_price_idr: price,
            min_participants: price.map(|_| 1),
            max_participants: price.map(|_| 10),
            margin_rule_id: None,
            margin_type: None,
            margin_percent_bp: None,
            margin_fixed_idr: None,
            default_margin_id: None,
            default_margin_percent_bp: None,
        }
    }

    fn with_default(mut r: PriceOfferRow, bp: i32) -> PriceOfferRow {
        r.default_margin_id = Some(new_id());
        r.default_margin_percent_bp = Some(bp);
        r
    }

    fn with_rule(
        mut r: PriceOfferRow,
        kind: &str,
        bp: Option<i32>,
        fixed: Option<i64>,
    ) -> PriceOfferRow {
        r.margin_rule_id = Some(new_id());
        r.margin_type = Some(kind.to_string());
        r.margin_percent_bp = bp;
        r.margin_fixed_idr = fixed;
        r
    }

    // trace: KEPUTUSAN-1766 (harga rekanan + margin berlaku), KEPUTUSAN-1310 (aturan menang, default bila tanpa
    // aturan), AB-11a (persen dibulatkan setengah ke atas)
    #[test]
    fn price_is_partner_price_plus_effective_margin_for_one_person() {
        // Default 5%: 10.010 × 5% = 500,5 -> 501.
        assert_eq!(price(&with_default(row(Some(10_010)), 500)), Some(10_511));
        // Aturan rekanan menang atas default, termasuk 0% dan nominal.
        let r = with_rule(
            with_default(row(Some(10_010)), 500),
            "percent",
            Some(1_000),
            None,
        );
        assert_eq!(price(&r), Some(11_011));
        let r = with_rule(
            with_default(row(Some(10_010)), 500),
            "percent",
            Some(0),
            None,
        );
        assert_eq!(price(&r), Some(10_010));
        let r = with_rule(
            with_default(row(Some(10_010)), 500),
            "fixed",
            None,
            Some(2_500),
        );
        assert_eq!(price(&r), Some(12_510));
        // Rentang yang mencakup 1 orang di batasnya.
        let mut r = with_default(row(Some(10_000)), 500);
        r.max_participants = Some(1);
        assert_eq!(price(&r), Some(10_500));
    }

    // trace: KEPUTUSAN-1766 (tanpa baris/tanpa margin = tidak tersedia), KU-08, KEPUTUSAN-1310 (gagal-tertutup)
    #[test]
    fn price_is_unavailable_fail_closed() {
        // Tanpa harga rekanan berlaku.
        assert_eq!(price(&with_default(row(None), 500)), None);
        // Tanpa margin berlaku sama sekali.
        assert_eq!(price(&row(Some(10_000))), None);
        // Rentang peserta tidak mencakup 1 orang.
        let mut r = with_default(row(Some(10_000)), 500);
        r.min_participants = Some(2);
        assert_eq!(price(&r), None);
        // Kolom rentang tidak lengkap.
        let mut r = with_default(row(Some(10_000)), 500);
        r.max_participants = None;
        assert_eq!(price(&r), None);
        // Aturan rusak tidak jatuh ke default.
        let r = with_rule(
            with_default(row(Some(10_000)), 500),
            "percent",
            Some(10_001),
            None,
        );
        assert_eq!(price(&r), None);
        // Hasil melewati batas Rupiah.
        let r = with_default(row(Some(domain::PRICE_MAX_IDR)), 500);
        assert_eq!(price(&r), None);
    }

    // trace: KEPUTUSAN-2062, KEPUTUSAN-2063 (dapat dipesan = harga tersedia dan "Bebas PPN"; selain itu gagal-tertutup),
    // KEPUTUSAN-1140, TD-729(3)
    #[test]
    fn only_priced_tax_exempt_services_are_bookable() {
        assert!(bookable(Some("exempt"), Some(105_000)));
        assert!(!bookable(Some("exempt"), None));
        assert!(!bookable(Some("taxable"), Some(105_000)));
        assert!(!bookable(None, Some(105_000)));
        assert!(!bookable(Some("lainnya"), Some(105_000)));
        let mut r = with_default(row(Some(100_000)), 500);
        assert!(
            !to_offer(with_default(row(Some(100_000)), 500))
                .unwrap()
                .bookable
        );
        r.tax_treatment = Some("exempt".into());
        let o = to_offer(r).unwrap();
        assert_eq!((o.patient_price_idr, o.bookable), (Some(105_000), true));
    }

    fn offer(price: Option<i64>) -> PriceOffer {
        let mut o = to_offer(row(None)).unwrap();
        o.patient_price_idr = price;
        o
    }

    fn ids(items: &[PriceOffer]) -> Vec<Uuid> {
        items.iter().map(|o| o.offer_id).collect()
    }

    // trace: US-601 AC1 (harga terendah dahulu; harga tidak tersedia di akhir; seri tetap urutan nama)
    #[test]
    fn price_sort_puts_lowest_first_and_unavailable_last_and_pages_by_cursor() {
        let input = vec![
            offer(None),
            offer(Some(300)),
            offer(Some(100)),
            offer(None),
            offer(Some(100)),
        ];
        let want = vec![
            input[2].offer_id,
            input[4].offer_id,
            input[1].offer_id,
            input[0].offer_id,
            input[3].offer_id,
        ];
        let mut sorted = input.clone();
        sort_by_price(&mut sorted);
        assert_eq!(ids(&sorted), want);

        let (page, meta) = page_after(sorted.clone(), None, 2);
        assert_eq!(ids(&page), want[..2]);
        assert!(meta.has_more);
        let cursor = Uuid::parse_str(meta.next_cursor.as_deref().unwrap()).unwrap();
        let (page, meta) = page_after(sorted.clone(), Some(cursor), 2);
        assert_eq!(ids(&page), want[2..4]);
        assert!(meta.has_more);
        let cursor = Uuid::parse_str(meta.next_cursor.as_deref().unwrap()).unwrap();
        let (page, meta) = page_after(sorted.clone(), Some(cursor), 2);
        assert_eq!(ids(&page), want[4..]);
        assert!(!meta.has_more);
        assert!(meta.next_cursor.is_none());
        // Cursor yang tidak ada di daftar: halaman kosong.
        let (page, meta) = page_after(sorted, Some(new_id()), 2);
        assert!(page.is_empty());
        assert!(!meta.has_more);
    }
}
