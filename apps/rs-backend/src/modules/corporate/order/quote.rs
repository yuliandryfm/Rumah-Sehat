//! Aturan murni ringkasan dan konfirmasi pesanan korporat tanpa I/O (CR-047 Paket 3, US-1906 AC1-AC4; T1 harga).
//!
//! - [`validate`]: isian pesanan (paket, lokasi, alamat on-site, pilihan peserta, sidik himpunan peserta) diperiksa
//!   sebelum database; galat per isian (`422`, KU-01). Jumlah peserta tidak pernah dari klien: dihitung server dari
//!   pilihan grup atau semua peserta (CR-051 P4, US-1906 AC1, AC1d).
//! - [`check_location`]: lokasi on-site hanya untuk paket yang rekanannya dapat on-site (US-1906 AC1; area layanan
//!   rekanan `[TIDAK DIKETAHUI]` PT-74, AC5, tidak diperiksa).
//! - [`quote_version`]: sidik ringkasan yang dilihat HR (isian + sidik himpunan peserta + jumlah peserta + angka yang
//!   ditampilkan + tanda dan tarif PPN, CR-051 §6.7). Konfirmasi
//!   membawa sidik itu; server menghitung ulang di transaksi konfirmasi dan menolak bila berbeda (`409` `3123`, US-1906
//!   AC4 pola AB-15, KEPUTUSAN-1221). ID baris harga/margin/tarif tidak ikut: HR menyetujui nilai, bukan baris, sehingga
//!   baris baru bernilai sama tidak memaksa persetujuan ulang; baris yang dikunci tetap baris yang berlaku saat
//!   konfirmasi (AB-81).
//! - [`same_request`]: konfirmasi ulang dengan `quote_id` yang sudah dipakai (KU-05) hanya dijawab sebagai ulangan bila
//!   isiannya sama (termasuk pilihan peserta); selain itu `409` `3006` (KEPUTUSAN-1220).

use super::domain::LocationKind;
use super::selection::{self, RawSelection, Selection};
use crate::modules::catalog::api::CorporateQuote;
use envelope::FieldError;
use foundation::Uuid;

/// Batas teknis jumlah peserta per pesanan (sama dengan `ck_corporate_order_participant_count`, KEPUTUSAN-576).
pub(in crate::modules::corporate) const PARTICIPANTS_MAX: i32 = 100_000;
/// Batas panjang alamat on-site setelah dipangkas (sama dengan `ck_corporate_order_onsite_address_length`).
const ONSITE_ADDRESS_MAX_CHARS: usize = 500;

/// Isian pesanan mentah dari permintaan (sudah lolos bentuk JSON).
pub(in crate::modules::corporate) struct RawOrderRequest<'a> {
    pub(in crate::modules::corporate) offer_id: &'a str,
    pub(in crate::modules::corporate) location_kind: LocationKind,
    pub(in crate::modules::corporate) onsite_address: Option<&'a str>,
    pub(in crate::modules::corporate) selection: RawSelection<'a>,
    /// `participant_set_version` dari pratinjau (`POST /v1/corporate/order-participant-previews`).
    pub(in crate::modules::corporate) participant_set_version: &'a str,
}

/// Isian pesanan yang sah.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::corporate) struct OrderRequest {
    /// Butir katalog (`partner_service_offer.id`, = `catalog_item_id` katalog HR).
    pub(in crate::modules::corporate) offer_id: Uuid,
    pub(in crate::modules::corporate) location: LocationKind,
    /// Alamat on-site yang sudah dipangkas; selalu ada untuk on-site dan tidak ada untuk di rekanan.
    pub(in crate::modules::corporate) onsite_address: Option<String>,
    pub(in crate::modules::corporate) selection: Selection,
    /// Sidik himpunan peserta yang dilihat HR (bentuk sudah diperiksa).
    pub(in crate::modules::corporate) set_version: String,
}

/// Memeriksa isian pesanan. Semua galat isian dikumpulkan (bukan berhenti di yang pertama).
pub(in crate::modules::corporate) fn validate(
    raw: &RawOrderRequest<'_>,
) -> Result<OrderRequest, Vec<FieldError>> {
    let mut errors = Vec::new();
    let offer_id = Uuid::parse_str(raw.offer_id).ok();
    if offer_id.is_none() {
        errors.push(FieldError::new(
            "catalog_item_id",
            "invalid_format",
            "Paket tidak valid",
        ));
    }
    let address = raw.onsite_address.map(str::trim).filter(|a| !a.is_empty());
    let onsite_address = match (raw.location_kind, address) {
        (LocationKind::Onsite, None) => {
            errors.push(FieldError::new(
                "onsite_address",
                "required",
                "Isi alamat kantor untuk layanan di kantor perusahaan",
            ));
            None
        }
        (LocationKind::Onsite, Some(a)) if a.chars().count() > ONSITE_ADDRESS_MAX_CHARS => {
            errors.push(FieldError::new(
                "onsite_address",
                "too_long",
                "Alamat paling banyak 500 karakter",
            ));
            None
        }
        (LocationKind::Onsite, Some(a)) if a.chars().any(char::is_control) => {
            errors.push(FieldError::new(
                "onsite_address",
                "invalid_format",
                "Alamat tidak boleh memuat karakter kontrol",
            ));
            None
        }
        (LocationKind::Onsite, Some(a)) => Some(a.to_string()),
        (LocationKind::PartnerSite, Some(_)) => {
            errors.push(FieldError::new(
                "onsite_address",
                "not_allowed",
                "Alamat hanya diisi untuk layanan di kantor perusahaan",
            ));
            None
        }
        (LocationKind::PartnerSite, None) => None,
    };
    let selection = match selection::parse_selection(&raw.selection) {
        Ok(s) => Some(s),
        Err(e) => {
            errors.push(e);
            None
        }
    };
    if !selection::is_set_version(raw.participant_set_version) {
        errors.push(FieldError::new(
            "participant_set_version",
            "invalid_format",
            "Versi daftar peserta tidak valid. Muat ulang pratinjau peserta",
        ));
    }
    match (offer_id, selection) {
        (Some(offer_id), Some(selection)) if errors.is_empty() => Ok(OrderRequest {
            offer_id,
            location: raw.location_kind,
            onsite_address,
            selection,
            set_version: raw.participant_set_version.to_string(),
        }),
        _ => Err(errors),
    }
}

/// Lokasi on-site hanya untuk paket yang rekanannya dapat melaksanakan di kantor perusahaan (US-1906 AC1, KR-22 "hanya
/// opsi yang tersedia untuk paket"). Galat isian `location_kind`.
pub(in crate::modules::corporate) fn check_location(
    req: &OrderRequest,
    quote: &CorporateQuote,
) -> Result<(), FieldError> {
    if req.location == LocationKind::Onsite && !quote.onsite_available {
        return Err(FieldError::new(
            "location_kind",
            "not_available",
            "Paket ini tidak tersedia di kantor perusahaan. Pilih di klinik/lab rekanan",
        ));
    }
    Ok(())
}

fn push_text(bytes: &mut Vec<u8>, s: &str) {
    // Panjang lebih dulu supaya batas antarisian tidak ambigu.
    bytes.extend_from_slice(&u64::try_from(s.len()).unwrap_or(u64::MAX).to_be_bytes());
    bytes.extend_from_slice(s.as_bytes());
}

/// Sidik ringkasan (64 karakter heksadesimal SHA-256): isian pesanan, sidik himpunan peserta dan jumlahnya (CR-051
/// §6.7), dan angka yang dilihat HR (harga per peserta, jumlah ditagih, subtotal, tanda PPN, tarif, dasar, PPN, total). Margin dan harga rekanan tidak ikut sebagai nilai
/// tersendiri karena sudah tercermin di harga per peserta (AB-13: tidak terlihat HR).
pub(in crate::modules::corporate) fn quote_version(
    req: &OrderRequest,
    participants: i32,
    quote: &CorporateQuote,
) -> String {
    let mut b = Vec::with_capacity(240);
    // v3 (CR-057): rincian harga klinik, biaya platform, PPN per pihak, dan penerbit ikut tampil ke HR.
    b.extend_from_slice(b"rs.corporate_order_quote.v3");
    b.extend_from_slice(req.offer_id.as_bytes());
    push_text(&mut b, req.location.as_str());
    match &req.onsite_address {
        Some(a) => {
            b.push(1);
            push_text(&mut b, a);
        }
        None => b.push(0),
    }
    push_text(&mut b, &req.set_version);
    b.extend_from_slice(&participants.to_be_bytes());
    b.extend_from_slice(&quote.billed_participants.to_be_bytes());
    b.extend_from_slice(&quote.unit_price_idr.to_be_bytes());
    b.extend_from_slice(&quote.subtotal_idr.to_be_bytes());
    push_text(&mut b, quote.tax_treatment.as_str());
    b.extend_from_slice(&quote.tax_rate_bp.to_be_bytes());
    b.extend_from_slice(&quote.tax_base_idr.to_be_bytes());
    b.extend_from_slice(&quote.ppn.tax_idr.to_be_bytes());
    b.extend_from_slice(&quote.total_idr.to_be_bytes());
    b.extend_from_slice(&quote.partner_unit_price_idr.to_be_bytes());
    b.extend_from_slice(&quote.unit_margin_idr.to_be_bytes());
    b.push(u8::from(quote.partner_tax.applies()));
    b.extend_from_slice(&quote.ppn.partner_tax_idr.to_be_bytes());
    b.push(u8::from(quote.platform_tax.applies()));
    b.extend_from_slice(&quote.ppn.platform_tax_idr.to_be_bytes());
    push_text(&mut b, &quote.issuer_name);
    crypto::sha256(&b)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect()
}

/// Bentuk sidik ringkasan yang sah (64 heksadesimal huruf kecil); selain itu `422`.
pub(in crate::modules::corporate) fn is_quote_version(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

/// Isian pesanan yang sudah tersimpan untuk satu `quote_id`.
pub(in crate::modules::corporate) struct StoredRequest {
    pub(in crate::modules::corporate) corporate_client_id: Uuid,
    pub(in crate::modules::corporate) offer_id: Uuid,
    pub(in crate::modules::corporate) location: Option<LocationKind>,
    pub(in crate::modules::corporate) onsite_address: Option<String>,
    /// Pilihan peserta dari snapshot pesanan; `None` = pesanan sebelum CR-051 tanpa snapshot (tidak pernah sama).
    pub(in crate::modules::corporate) selection: Option<Selection>,
}

/// Konfirmasi ulang sah sebagai ulangan (KU-05) hanya dari perusahaan yang sama dengan isian yang sama.
pub(in crate::modules::corporate) fn same_request(
    stored: &StoredRequest,
    corporate_client_id: Uuid,
    req: &OrderRequest,
) -> bool {
    stored.corporate_client_id == corporate_client_id
        && stored.offer_id == req.offer_id
        && stored.location == Some(req.location)
        && stored.onsite_address == req.onsite_address
        && stored.selection.as_ref() == Some(&req.selection)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::catalog::api::{
        MarginSource, MarginTerms, PackageKind, PartyTax, PpnSplit, TaxProfileTerms, TaxTreatment,
    };
    use foundation::new_id;
    use time::OffsetDateTime;

    const SET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn raw<'a>(
        offer: &'a str,
        loc: LocationKind,
        addr: Option<&'a str>,
        groups: Option<&'a [String]>,
        all: Option<bool>,
        set: &'a str,
    ) -> RawOrderRequest<'a> {
        RawOrderRequest {
            offer_id: offer,
            location_kind: loc,
            onsite_address: addr,
            selection: RawSelection {
                group_ids: groups,
                all_participants: all,
            },
            participant_set_version: set,
        }
    }

    fn all<'a>(offer: &'a str, loc: LocationKind, addr: Option<&'a str>) -> RawOrderRequest<'a> {
        raw(offer, loc, addr, None, Some(true), SET)
    }

    fn fields(e: Vec<FieldError>) -> Vec<(String, String)> {
        e.into_iter().map(|f| (f.field, f.code)).collect()
    }

    fn quote(offer_id: Uuid) -> CorporateQuote {
        CorporateQuote {
            at: OffsetDateTime::UNIX_EPOCH,
            offer_id,
            partner_id: new_id(),
            service_type_id: new_id(),
            service_name: "Paket MCU".into(),
            package_kind: PackageKind::MassMcu,
            partner_name: "Klinik".into(),
            issuer_name: "PT Klinik".into(),
            onsite_available: true,
            partner_service_price_id: new_id(),
            margin_source: MarginSource::Rule(new_id()),
            margin: MarginTerms::PercentBp(1_000),
            tax_rate_id: new_id(),
            tax_treatment: TaxTreatment::Taxable,
            tax_rate_bp: 1_100,
            requested_participants: 12,
            billed_participants: 12,
            min_participants: 10,
            max_participants: 50,
            unit_price_idr: 110_000,
            partner_unit_price_idr: 100_000,
            unit_margin_idr: 10_000,
            subtotal_idr: 1_320_000,
            tax_base_idr: 1_320_000,
            ppn: PpnSplit {
                tax_idr: 145_200,
                partner_tax_idr: 132_000,
                platform_tax_idr: 13_200,
            },
            total_idr: 1_465_200,
            partner_tax: PartyTax {
                profile: TaxProfileTerms {
                    id: new_id(),
                    is_pkp: true,
                },
                tax_treatment: TaxTreatment::Taxable,
                tax_base_idr: 1_200_000,
                tax_idr: 132_000,
            },
            platform_tax: PartyTax {
                profile: TaxProfileTerms {
                    id: new_id(),
                    is_pkp: true,
                },
                tax_treatment: TaxTreatment::Taxable,
                tax_base_idr: 120_000,
                tax_idr: 13_200,
            },
            platform_fee_treatment_id: new_id(),
        }
    }

    fn request(offer_id: Uuid) -> OrderRequest {
        OrderRequest {
            offer_id,
            location: LocationKind::Onsite,
            onsite_address: Some("Jl. Kantor".into()),
            selection: Selection::Groups(vec![new_id()]),
            set_version: SET.into(),
        }
    }

    // trace: US-1906 AC1 (lokasi on-site dengan alamat atau di rekanan), AC1d/AC1e (pilihan peserta, tanpa jumlah dari
    // klien), KU-01
    #[test]
    fn order_input_is_validated_per_field() {
        let id = new_id().to_string();
        let ok = validate(&all(&id, LocationKind::Onsite, Some("  Jl. Kantor 1  "))).unwrap();
        assert_eq!(
            ok.onsite_address.as_deref(),
            Some("Jl. Kantor 1"),
            "dipangkas"
        );
        assert_eq!(ok.selection, Selection::All);
        assert_eq!(ok.set_version, SET);
        let ok = validate(&all(&id, LocationKind::PartnerSite, Some("   "))).unwrap();
        assert_eq!(
            ok.onsite_address, None,
            "alamat kosong di rekanan = tidak ada"
        );
        let g = new_id();
        let groups = vec![g.to_string()];
        let ok = validate(&raw(
            &id,
            LocationKind::PartnerSite,
            None,
            Some(&groups),
            None,
            SET,
        ))
        .unwrap();
        assert_eq!(ok.selection, Selection::Groups(vec![g]));

        let long = "a".repeat(501);
        let cases: Vec<(RawOrderRequest<'_>, Vec<(&str, &str)>)> = vec![
            (
                all("bukan-uuid", LocationKind::PartnerSite, None),
                vec![("catalog_item_id", "invalid_format")],
            ),
            (
                all(&id, LocationKind::Onsite, None),
                vec![("onsite_address", "required")],
            ),
            (
                all(&id, LocationKind::Onsite, Some("  \t ")),
                vec![("onsite_address", "required")],
            ),
            (
                all(&id, LocationKind::Onsite, Some(&long)),
                vec![("onsite_address", "too_long")],
            ),
            (
                all(&id, LocationKind::Onsite, Some("Jl.\u{0007} Uji")),
                vec![("onsite_address", "invalid_format")],
            ),
            (
                all(&id, LocationKind::PartnerSite, Some("Jl. X")),
                vec![("onsite_address", "not_allowed")],
            ),
            (
                raw(&id, LocationKind::PartnerSite, None, None, None, SET),
                vec![("participant_group_ids", "required")],
            ),
            (
                raw(
                    &id,
                    LocationKind::PartnerSite,
                    None,
                    Some(&groups),
                    Some(true),
                    SET,
                ),
                vec![("participant_group_ids", "not_allowed")],
            ),
            (
                raw(&id, LocationKind::PartnerSite, None, None, Some(true), "ZZ"),
                vec![("participant_set_version", "invalid_format")],
            ),
            (
                raw("x", LocationKind::Onsite, None, None, None, ""),
                vec![
                    ("catalog_item_id", "invalid_format"),
                    ("onsite_address", "required"),
                    ("participant_group_ids", "required"),
                    ("participant_set_version", "invalid_format"),
                ],
            ),
        ];
        for (input, expected) in cases {
            let got = fields(validate(&input).unwrap_err());
            let expected: Vec<(String, String)> = expected
                .into_iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect();
            assert_eq!(got, expected);
        }
        // Tepat 500 karakter (setelah dipangkas) masih sah.
        let max = "b".repeat(500);
        assert!(validate(&all(&id, LocationKind::Onsite, Some(&max))).is_ok());
    }

    // trace: US-1906 AC1, KR-22 (on-site hanya bila tersedia untuk paket)
    #[test]
    fn onsite_is_refused_when_the_partner_cannot_serve_onsite() {
        let id = new_id();
        let mut q = quote(id);
        let onsite = request(id);
        let partner_site = OrderRequest {
            location: LocationKind::PartnerSite,
            onsite_address: None,
            ..onsite.clone()
        };
        assert!(check_location(&onsite, &q).is_ok());
        q.onsite_available = false;
        let e = check_location(&onsite, &q).unwrap_err();
        assert_eq!(
            (e.field.as_str(), e.code.as_str()),
            ("location_kind", "not_available")
        );
        assert!(check_location(&partner_site, &q).is_ok());
    }

    // trace: US-1906 AC4 (harga/tarif/peserta berubah = persetujuan ulang), KEPUTUSAN-1221, KEPUTUSAN-1423
    #[test]
    fn quote_version_changes_with_any_visible_term_or_input_only() {
        let id = new_id();
        let req = request(id);
        let base = quote(id);
        let v = quote_version(&req, 12, &base);
        assert!(is_quote_version(&v), "{v}");
        assert_eq!(v, quote_version(&req, 12, &base.clone()), "deterministik");

        // Baris lain bernilai sama (harga/margin/tarif baru, waktu lain): sidik sama.
        let mut same_values = base.clone();
        same_values.partner_service_price_id = new_id();
        // Sumber margin berganti (aturan -> default, KEPUTUSAN-1310) dengan nilai sama: sidik sama.
        same_values.margin_source = MarginSource::Default(new_id());
        same_values.tax_rate_id = new_id();
        same_values.at += time::Duration::hours(1);
        // Baris profil pajak/perlakuan lain bernilai sama (CR-057): sidik sama.
        same_values.partner_tax.profile.id = new_id();
        same_values.platform_tax.profile.id = new_id();
        same_values.platform_fee_treatment_id = new_id();
        assert_eq!(v, quote_version(&req, 12, &same_values));

        let mut changed: Vec<CorporateQuote> = Vec::new();
        let mut c = base.clone();
        c.unit_price_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.tax_rate_bp = 1_200;
        changed.push(c);
        let mut c = base.clone();
        c.tax_treatment = TaxTreatment::Exempt;
        changed.push(c);
        let mut c = base.clone();
        c.ppn.tax_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.total_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.billed_participants = 13;
        changed.push(c);
        let mut c = base.clone();
        c.subtotal_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.tax_base_idr = 0;
        changed.push(c);
        // CR-057: rincian yang tampil ke HR (US-1906 AC1).
        let mut c = base.clone();
        c.partner_unit_price_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.unit_margin_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.ppn.partner_tax_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.ppn.platform_tax_idr += 1;
        changed.push(c);
        let mut c = base.clone();
        c.partner_tax.profile.is_pkp = false;
        changed.push(c);
        let mut c = base.clone();
        c.platform_tax.tax_treatment = TaxTreatment::Exempt;
        changed.push(c);
        let mut c = base.clone();
        c.issuer_name = "PT Klinik Lain".into();
        changed.push(c);
        for c in &changed {
            assert_ne!(v, quote_version(&req, 12, c));
        }
        assert_ne!(v, quote_version(&req, 13, &base), "jumlah peserta");
        let other_inputs = [
            OrderRequest {
                set_version: "f".repeat(64),
                ..req.clone()
            },
            OrderRequest {
                onsite_address: Some("Jl. Kantor 2".into()),
                ..req.clone()
            },
            OrderRequest {
                location: LocationKind::PartnerSite,
                onsite_address: None,
                ..req.clone()
            },
            OrderRequest {
                offer_id: new_id(),
                ..req.clone()
            },
        ];
        for r in &other_inputs {
            assert_ne!(v, quote_version(r, 12, &base));
        }
        assert!(!is_quote_version(&v.to_uppercase()));
        assert!(!is_quote_version(&v[1..]));
        assert!(!is_quote_version(""));
    }

    // trace: US-1906 AC3, KU-05 (ulangan hanya bila perusahaan dan isian sama, termasuk pilihan peserta),
    // KEPUTUSAN-1220
    #[test]
    fn replay_requires_the_same_company_and_the_same_input() {
        let client = new_id();
        let req = request(new_id());
        let stored = StoredRequest {
            corporate_client_id: client,
            offer_id: req.offer_id,
            location: Some(LocationKind::Onsite),
            onsite_address: Some("Jl. Kantor".into()),
            selection: Some(req.selection.clone()),
        };
        assert!(same_request(&stored, client, &req));
        assert!(!same_request(&stored, new_id(), &req), "perusahaan lain");
        for other in [
            OrderRequest {
                selection: Selection::All,
                ..req.clone()
            },
            OrderRequest {
                selection: Selection::Groups(vec![new_id()]),
                ..req.clone()
            },
            OrderRequest {
                onsite_address: Some("Jl. Lain".into()),
                ..req.clone()
            },
            OrderRequest {
                location: LocationKind::PartnerSite,
                onsite_address: None,
                ..req.clone()
            },
            OrderRequest {
                offer_id: new_id(),
                ..req.clone()
            },
        ] {
            assert!(!same_request(&stored, client, &other));
        }
        let legacy = StoredRequest {
            selection: None,
            ..stored
        };
        assert!(
            !same_request(&legacy, client, &req),
            "pesanan tanpa snapshot tidak pernah dianggap ulangan"
        );
        let corrupt = StoredRequest {
            location: None,
            selection: Some(req.selection.clone()),
            ..legacy
        };
        assert!(!same_request(&corrupt, client, &req));
    }
}
