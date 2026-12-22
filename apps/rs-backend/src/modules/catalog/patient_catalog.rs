//! Use case pencarian klinik dan lab untuk aplikasi pasien (US-401 AC1, AC3; bagian backend). Hanya baca, tanpa aksi
//! sensitif (PRD US-401 "Audit: tidak ada aksi sensitif"), sehingga tanpa audit trail.
//!
//! Harga (AB-10, KEPUTUSAN-2060): setiap layanan membawa `patient_price_idr` = harga bayar satu orang yang SAMA dengan
//! informasi biaya US-601 (`patient_price::price_for_one_person`, KEPUTUSAN-1766: harga rekanan berlaku yang rentang
//! pesertanya mencakup 1 orang + margin berlaku, tanpa PPN). `None` = harga sementara tidak tersedia (KU-08,
//! gagal-tertutup KEPUTUSAN-1310); syarat tampil tidak bergantung pada harga. Harga rekanan dan margin tidak pernah
//! keluar ke respons (AB-13). Setiap layanan juga membawa `bookable` (KEPUTUSAN-2062/2063): harga tersedia dan Keuangan
//! sudah menandai "Bebas PPN"; layanan lain tetap tampil tetapi pemesanan menolaknya (`3213`).
//!
//! Yang belum ada di respons dan alasannya (tidak ditebak, anti-halu):
//! - jadwal tersedia (AB-40) tidak disisipkan di hasil pencarian: jadwal satu layanan dibaca terpisah lewat
//!   `GET /patient/v1/service-offers/{offer_id}/slots` (`patient_slots`, KEPUTUSAN-2061). Zona waktu rekanan (IANA)
//!   dikirim untuk label zona;
//! - jarak dari lokasi perangkat: dokumen tidak menetapkan aturan urutan atau radius; koordinat rekanan (bila ada)
//!   dikirim apa adanya. Pencarian tidak memerlukan lokasi (AC3).

use super::error::CatalogError;
use super::patient_price::{self, PriceInputs};
use super::patient_repo::{self, PartnerSearch, PatientPartnerRow, PatientServiceRow};
use envelope::{FieldError, Meta};
use foundation::Uuid;
use sqlx::PgPool;

/// Ukuran halaman bawaan dan maksimum (sama dengan daftar berkursor lain, coding-standards §2.5).
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
/// Panjang maksimum teks pencarian kota dan nama layanan (kolom `city_name` dan `service_type.name` dibatasi 100 dan
/// 200 karakter; teks lebih panjang dari 100 tidak berguna untuk pencarian substring kota dan ditolak sama untuk
/// keduanya).
const MAX_SEARCH_CHARS: usize = 100;

/// Jenis rekanan yang dapat dicari pasien di US-401.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PatientPartnerType {
    Clinic,
    Lab,
}

impl PatientPartnerType {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Clinic => "clinic",
            Self::Lab => "lab",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        match v {
            "clinic" => Some(Self::Clinic),
            "lab" => Some(Self::Lab),
            _ => None,
        }
    }
}

/// Masukan pencarian dari query string (belum divalidasi).
pub(super) struct SearchInput<'a> {
    pub(super) partner_type: Option<PatientPartnerType>,
    pub(super) city: Option<&'a str>,
    pub(super) service: Option<&'a str>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Satu layanan rekanan yang tampil ke pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PatientService {
    pub(super) offer_id: Uuid,
    pub(super) service_type_id: Uuid,
    pub(super) name: String,
    pub(super) description: Option<String>,
    /// Harga bayar di aplikasi untuk satu orang, tanpa PPN (sama dengan US-601); `None` = sementara tidak tersedia.
    pub(super) patient_price_idr: Option<i64>,
    /// Dapat dipesan sekarang (`patient_price::bookable`, KEPUTUSAN-2062): harga tersedia dan "Bebas PPN".
    pub(super) bookable: bool,
}

/// Satu rekanan beserta layanannya.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct PatientPartner {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) partner_type: PatientPartnerType,
    pub(super) address_line: String,
    pub(super) city_name: String,
    pub(super) province_name: String,
    pub(super) time_zone: String,
    pub(super) latitude: Option<f64>,
    pub(super) longitude: Option<f64>,
    pub(super) services: Vec<PatientService>,
}

fn invalid(field: &str, code: &str, message: &str) -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(field, code, message)])
}

/// Teks pencarian: dipangkas; kosong = tanpa filter; lebih dari [`MAX_SEARCH_CHARS`] karakter ditolak. Hasilnya pola
/// `ILIKE` "mengandung" dengan `%`, `_`, dan `\` di-escape (cocok sebagai teks biasa, tanpa wildcard dari pengguna).
pub(super) fn search_pattern(
    field: &str,
    raw: Option<&str>,
) -> Result<Option<String>, CatalogError> {
    let Some(text) = raw.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > MAX_SEARCH_CHARS {
        return Err(invalid(
            field,
            "too_long",
            "Teks pencarian paling banyak 100 karakter",
        ));
    }
    let mut pattern = String::with_capacity(text.len() + 2);
    pattern.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('%');
    Ok(Some(pattern))
}

pub(super) fn page_size(limit: Option<i64>) -> Result<i64, CatalogError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )),
    }
}

pub(super) fn cursor(raw: Option<&str>) -> Result<Option<Uuid>, CatalogError> {
    raw.map(Uuid::parse_str)
        .transpose()
        .map_err(|_| invalid("cursor", "invalid_format", "Cursor tidak valid"))
}

fn assemble(
    rows: Vec<PatientPartnerRow>,
    services: Vec<PatientServiceRow>,
) -> Result<Vec<PatientPartner>, CatalogError> {
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let partner_type = PatientPartnerType::parse(&r.partner_type)
            .ok_or(CatalogError::Internal("partner_type_invalid"))?;
        let own = services
            .iter()
            .filter(|s| s.partner_id == r.id)
            .map(|s| {
                let patient_price_idr = patient_price::price_for_one_person(&PriceInputs::from(s));
                PatientService {
                    offer_id: s.offer_id,
                    service_type_id: s.service_type_id,
                    name: s.name.clone(),
                    description: s.description.clone(),
                    patient_price_idr,
                    bookable: patient_price::bookable(
                        s.tax_treatment.as_deref(),
                        patient_price_idr,
                    ),
                }
            })
            .collect();
        out.push(PatientPartner {
            id: r.id,
            display_name: r.display_name,
            partner_type,
            address_line: r.address_line,
            city_name: r.city_name,
            province_name: r.province_name,
            time_zone: r.time_zone,
            latitude: r.latitude,
            longitude: r.longitude,
            services: own,
        });
    }
    Ok(out)
}

/// Cari klinik dan lab berdasarkan jenis, kota, dan nama layanan (US-401 AC1, AC3). Setiap rekanan memuat layanan
/// yang cocok dengan nama layanan yang dicari (semua layanannya bila tanpa filter nama). Urut nama rekanan; cursor
/// = ID rekanan terakhir halaman sebelumnya.
pub(super) async fn search_partners(
    pool: &PgPool,
    input: &SearchInput<'_>,
) -> Result<(Vec<PatientPartner>, Meta), CatalogError> {
    let city = search_pattern("city", input.city)?;
    let service = search_pattern("q", input.service)?;
    let limit = page_size(input.limit)?;
    let after = cursor(input.cursor)?;
    let mut rows = patient_repo::search_partners(
        pool,
        &PartnerSearch {
            partner_type: input.partner_type.map(PatientPartnerType::as_str),
            city_pattern: city.as_deref(),
            service_pattern: service.as_deref(),
            after,
            fetch: limit.saturating_add(1),
        },
    )
    .await?;
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let ids: Vec<Uuid> = rows.iter().map(|r| r.id).collect();
    let services = if ids.is_empty() {
        Vec::new()
    } else {
        patient_repo::visible_services(pool, &ids, service.as_deref()).await?
    };
    Ok((
        assemble(rows, services)?,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Detail satu klinik atau lab beserta semua layanannya yang tampil. Rekanan yang tidak ada, terhapus, nonaktif,
/// belum terintegrasi, bukan klinik/lab, atau tanpa layanan dijawab sama: [`CatalogError::NotFound`].
pub(super) async fn partner_detail(
    pool: &PgPool,
    partner_id: Uuid,
) -> Result<PatientPartner, CatalogError> {
    let row = patient_repo::visible_partner(pool, partner_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let services = patient_repo::visible_services(pool, &[row.id], None).await?;
    assemble(vec![row], services)?
        .pop()
        .ok_or(CatalogError::Internal("partner_detail_empty"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected_field(r: Result<impl std::fmt::Debug, CatalogError>) -> String {
        match r {
            Err(CatalogError::Validation(f)) => f[0].field.clone(),
            other => panic!("{other:?}"),
        }
    }

    // trace: US-401 AC1 (teks pencarian dicocokkan sebagai teks biasa; wildcard pengguna tidak berlaku)
    #[test]
    fn search_text_is_trimmed_escaped_and_bounded() {
        assert_eq!(search_pattern("q", None).unwrap(), None);
        assert_eq!(search_pattern("q", Some("   ")).unwrap(), None);
        assert_eq!(
            search_pattern("q", Some("  darah  ")).unwrap().as_deref(),
            Some("%darah%")
        );
        assert_eq!(
            search_pattern("q", Some(r"50%_a\b")).unwrap().as_deref(),
            Some(r"%50\%\_a\\b%")
        );
        let max = "a".repeat(100);
        assert!(search_pattern("city", Some(&max)).unwrap().is_some());
        let over = "a".repeat(101);
        assert_eq!(rejected_field(search_pattern("city", Some(&over))), "city");
    }

    // trace: coding-standards §2.5 (limit 1-100, bawaan 20; cursor UUID)
    #[test]
    fn page_size_and_cursor_are_validated() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(1)).unwrap(), 1);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert_eq!(rejected_field(page_size(Some(0))), "limit");
        assert_eq!(rejected_field(page_size(Some(101))), "limit");
        assert_eq!(cursor(None).unwrap(), None);
        assert_eq!(rejected_field(cursor(Some("bukan-uuid"))), "cursor");
    }

    fn partner_row(id: Uuid) -> PatientPartnerRow {
        PatientPartnerRow {
            id,
            display_name: "Lab Rekanan".into(),
            partner_type: "lab".into(),
            address_line: "Jl. Contoh No. 1".into(),
            city_name: "Kota Contoh".into(),
            province_name: "Provinsi Contoh".into(),
            time_zone: "Asia/Makassar".into(),
            latitude: None,
            longitude: None,
        }
    }

    fn service_row(
        partner_id: Uuid,
        price: Option<i64>,
        default_bp: Option<i32>,
    ) -> PatientServiceRow {
        PatientServiceRow {
            partner_id,
            offer_id: foundation::new_id(),
            service_type_id: foundation::new_id(),
            name: "Pemeriksaan darah".into(),
            description: None,
            tax_treatment: Some("exempt".into()),
            partner_price_idr: price,
            min_participants: price.map(|_| 1),
            max_participants: price.map(|_| 1),
            margin_rule_id: None,
            margin_type: None,
            margin_percent_bp: None,
            margin_fixed_idr: None,
            default_margin_id: default_bp.map(|_| foundation::new_id()),
            default_margin_percent_bp: default_bp,
        }
    }

    // trace: US-401 AC1 (harga AB-10 per layanan), KEPUTUSAN-2060 (rumus sama dengan US-601, KEPUTUSAN-1766),
    // KEPUTUSAN-1310 (tanpa margin = tidak tersedia), KU-08
    #[test]
    fn services_carry_the_patient_price_and_fail_closed() {
        let id = foundation::new_id();
        let mut rule = service_row(id, Some(10_010), Some(500));
        rule.margin_rule_id = Some(foundation::new_id());
        rule.margin_type = Some("fixed".into());
        rule.margin_fixed_idr = Some(2_500);
        let mut corporate_range = service_row(id, Some(10_000), Some(500));
        corporate_range.min_participants = Some(2);
        corporate_range.max_participants = Some(50);
        let rows = vec![
            service_row(id, Some(10_010), Some(500)),
            rule,
            service_row(id, Some(10_000), None),
            service_row(id, None, Some(500)),
            corporate_range,
            service_row(foundation::new_id(), Some(1), Some(0)),
        ];
        let got = assemble(vec![partner_row(id)], rows).unwrap();
        let prices: Vec<Option<i64>> = got[0]
            .services
            .iter()
            .map(|s| s.patient_price_idr)
            .collect();
        // 10.010 + 5% (500,5 -> 501); aturan nominal rekanan menang atas default; sisanya tidak tersedia. Layanan
        // rekanan lain tidak ikut.
        assert_eq!(prices, [Some(10_511), Some(12_510), None, None, None]);
        // KEPUTUSAN-2062: dapat dipesan hanya bila harga tersedia (semua baris uji "Bebas PPN").
        let bookable: Vec<bool> = got[0].services.iter().map(|s| s.bookable).collect();
        assert_eq!(bookable, [true, true, false, false, false]);
    }

    // trace: US-401 AC1 (hanya klinik dan lab)
    #[test]
    fn only_clinic_and_lab_are_searchable_types() {
        assert_eq!(
            PatientPartnerType::parse("clinic"),
            Some(PatientPartnerType::Clinic)
        );
        assert_eq!(
            PatientPartnerType::parse("lab"),
            Some(PatientPartnerType::Lab)
        );
        assert_eq!(PatientPartnerType::parse("pharmacy"), None);
    }
}
