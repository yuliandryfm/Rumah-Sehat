//! Aturan murni anggota keluarga (US-108, US-109; AB-03, AB-04). Tanpa I/O dan tanpa jam sistem (coding-standards
//! §1.2, §5.7): tanggal "hari ini" (WIB) selalu diberikan pemanggil.
//!
//! - Alur dewasa (NIK + foto KTP + pernyataan pemilik akun) atau anak (NIK + foto Kartu Keluarga + persetujuan
//!   orang tua/wali) ditentukan sistem dari tanggal lahir, bukan dipilih pasien (US-108 AC6). Batas usia
//!   [`FAMILY_ADULT_MIN_AGE_YEARS`] = 17 tahun penuh adalah keputusan owner `[USER]` KEPUTUSAN-2804; konfirmasi legal
//!   L-08 tetap diminta sebelum go-live.
//! - Daftar hubungan [`Relationship`] final = Anak, Suami/Istri, Orang tua, Lainnya `[USER]` KEPUTUSAN-2806 (usulan
//!   wireframe A04 dikukuhkan). Nilai yang sama dikunci CHECK `ck_care_recipient_relationship_code` (migrasi
//!   20261225610000); kode baru wajib lewat migrasi dan perubahan di sini bersama-sama.
//! - Anak yang didaftarkan dengan Kartu Keluarga lalu genap 17 tahun tetap berfungsi (status identitas dan
//!   pemesanan tidak berubah); profilnya memberi penanda "perlu KTP" ([`ktp_required`], KEPUTUSAN-2808).

use super::domain::DocumentType;
use super::profile_rules::{MAX_AGE_YEARS, years_before};
use crate::modules::privacy::api::ConsentType;
use envelope::FieldError;
use time::Date;

/// Usia (tahun penuh) mulai anggota keluarga diperlakukan dewasa (alur KTP; US-108 AC6). `[USER]` KEPUTUSAN-2804
/// (owner 2026-12-24): 17 tahun; di bawahnya alur anak (Kartu Keluarga). Konfirmasi legal L-08 tetap diminta
/// sebelum go-live.
pub(super) const FAMILY_ADULT_MIN_AGE_YEARS: i32 = 17;

/// Jumlah anggota keluarga aktif maksimum per akun. `[ASUMSI]` batas teknis pencegah penyalahgunaan (pola batas
/// alamat `MAX_ADDRESSES`); PRD tidak membatasi. Terlampaui = `409` `3218`.
pub(super) const MAX_FAMILY_MEMBERS: i64 = 20;

/// Alasan soft delete anggota keluarga oleh pasien (`care_recipient.delete_reason`, ADR-003, US-109 AC3).
pub(super) const FAMILY_DELETE_REASON: &str = "patient_request";

/// Kelompok usia anggota keluarga (AB-03).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AgeGroup {
    /// Dewasa: NIK + foto KTP + pernyataan pemilik akun (US-108 AC1, AB-04).
    Adult,
    /// Anak: NIK + foto Kartu Keluarga + persetujuan orang tua/wali (US-108 AC2, BR-104).
    Child,
}

impl AgeGroup {
    /// Kode API.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Adult => "adult",
            Self::Child => "child",
        }
    }

    /// Dokumen identitas yang diminta (AB-03).
    pub(super) const fn document_type(self) -> DocumentType {
        match self {
            Self::Adult => DocumentType::Ktp,
            Self::Child => DocumentType::Kk,
        }
    }

    /// Jenis teks persetujuan yang wajib disetujui saat menambah (AB-04; DD A3.1 `consent_type`).
    pub(super) const fn consent_type(self) -> ConsentType {
        match self {
            Self::Adult => ConsentType::FamilyAdultStatement,
            Self::Child => ConsentType::GuardianConsent,
        }
    }
}

/// Kelompok usia untuk tanggal lahir `birth_date` pada tanggal WIB `today_wib` (US-108 AC6): dewasa bila sudah
/// genap [`FAMILY_ADULT_MIN_AGE_YEARS`] tahun (hari ulang tahun itu termasuk dewasa).
pub(super) fn age_group(birth_date: Date, today_wib: Date) -> AgeGroup {
    if birth_date <= years_before(today_wib, FAMILY_ADULT_MIN_AGE_YEARS) {
        AgeGroup::Adult
    } else {
        AgeGroup::Child
    }
}

/// Hubungan anggota keluarga dengan pemilik akun (`care_recipient.relationship`). Daftar final `[USER]`
/// KEPUTUSAN-2806 (DD A2.2, wireframe A04), dikunci CHECK `ck_care_recipient_relationship_code`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Relationship {
    /// Anak.
    Child,
    /// Suami/istri.
    Spouse,
    /// Orang tua.
    Parent,
    /// Lainnya.
    Other,
}

impl Relationship {
    /// Semua kode, urut tampilan wireframe A04.
    pub(super) const ALL: [Self; 4] = [Self::Child, Self::Spouse, Self::Parent, Self::Other];

    /// Kode di database dan API.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Child => "child",
            Self::Spouse => "spouse",
            Self::Parent => "parent",
            Self::Other => "other",
        }
    }

    /// Mengurai kode; tidak dikenal = `None`.
    pub(super) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == code)
    }
}

/// Penanda "perlu KTP" (KEPUTUSAN-2808): anggota keluarga yang kini dewasa menurut tanggal lahir (`group`) tetapi
/// dokumen identitas terakhir yang diajukan (`submitted`) adalah Kartu Keluarga, yaitu anak yang genap 17 tahun
/// sesudah didaftarkan. Hanya penanda: status identitas dan pemesanan tidak berubah. Belum pernah mengajukan
/// dokumen (`None`) = `false` (dokumen berikutnya sudah KTP lewat `document_type`).
pub(super) fn ktp_required(group: AgeGroup, submitted: Option<DocumentType>) -> bool {
    group == AgeGroup::Adult && submitted == Some(DocumentType::Kk)
}

/// Hubungan dari isian API (galat per field `relationship`).
pub(super) fn parse_relationship(input: &str) -> Result<Relationship, FieldError> {
    Relationship::parse(input).ok_or_else(|| {
        FieldError::new(
            "relationship",
            "invalid_format",
            "Hubungan harus salah satu dari child, spouse, parent, atau other",
        )
    })
}

/// Tanggal lahir anggota keluarga `YYYY-MM-DD`: tanggal sah, tidak di masa depan menurut tanggal WIB `today_wib`,
/// tidak lebih dari 120 tahun lalu (aturan US-105 AC1a tanpa usia minimum pemilik akun: anak boleh bayi).
pub(super) fn parse_family_birth_date(input: &str, today_wib: Date) -> Result<Date, FieldError> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    let date = (input.len() == 10)
        .then(|| Date::parse(input, &format).ok())
        .flatten()
        .ok_or_else(|| {
            FieldError::new(
                "birth_date",
                "invalid_format",
                "Tanggal lahir harus tanggal sah berformat TTTT-BB-HH",
            )
        })?;
    if date > today_wib {
        return Err(FieldError::new(
            "birth_date",
            "out_of_range",
            "Tanggal lahir tidak boleh di masa depan",
        ));
    }
    if date < years_before(today_wib, MAX_AGE_YEARS) {
        return Err(FieldError::new(
            "birth_date",
            "out_of_range",
            "Tanggal lahir tidak boleh lebih dari 120 tahun lalu",
        ));
    }
    Ok(date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    const TODAY: Date = date!(2026 - 12 - 15);

    // trace: TC-US-108-6 (US-108 AC6: alur ditentukan sistem dari tanggal lahir; tepat di batas, sehari sebelum
    // dan sesudah)
    #[test]
    fn age_group_boundary_is_decided_by_birth_date() {
        let boundary = years_before(TODAY, FAMILY_ADULT_MIN_AGE_YEARS);
        assert_eq!(boundary, date!(2009 - 12 - 15));
        assert_eq!(age_group(boundary, TODAY), AgeGroup::Adult);
        assert_eq!(
            age_group(boundary.previous_day().unwrap(), TODAY),
            AgeGroup::Adult
        );
        assert_eq!(
            age_group(boundary.next_day().unwrap(), TODAY),
            AgeGroup::Child
        );
        assert_eq!(age_group(TODAY, TODAY), AgeGroup::Child);
        assert_eq!(AgeGroup::Adult.document_type(), DocumentType::Ktp);
        assert_eq!(AgeGroup::Child.document_type(), DocumentType::Kk);
        assert_eq!(
            AgeGroup::Adult.consent_type(),
            ConsentType::FamilyAdultStatement
        );
        assert_eq!(AgeGroup::Child.consent_type(), ConsentType::GuardianConsent);
    }

    // trace: TC-US-108-6 (29 Februari pada tahun bukan kabisat: sama dengan aturan usia pemilik akun
    // `years_before`, dewasa mulai 1 Maret)
    #[test]
    fn leap_day_birth_follows_owner_age_rule() {
        let born = date!(2008 - 02 - 29);
        assert_eq!(age_group(born, date!(2025 - 02 - 28)), AgeGroup::Child);
        assert_eq!(age_group(born, date!(2025 - 03 - 01)), AgeGroup::Adult);
    }

    // trace: KEPUTUSAN-2808 (anak ber-KK yang genap 17 tahun: penanda perlu KTP tepat di hari ulang tahun, belum
    // sehari sebelumnya; dewasa yang sudah KTP tidak ditandai)
    #[test]
    fn ktp_required_only_for_adult_registered_with_family_card() {
        let seventeenth = years_before(TODAY, FAMILY_ADULT_MIN_AGE_YEARS);
        let on_birthday = age_group(seventeenth, TODAY);
        let day_before = age_group(seventeenth, TODAY.previous_day().unwrap());
        assert!(ktp_required(on_birthday, Some(DocumentType::Kk)));
        assert!(!ktp_required(day_before, Some(DocumentType::Kk)));
        assert!(!ktp_required(AgeGroup::Adult, Some(DocumentType::Ktp)));
        assert!(!ktp_required(AgeGroup::Child, Some(DocumentType::Kk)));
        assert!(!ktp_required(AgeGroup::Adult, None));
        assert!(!ktp_required(AgeGroup::Child, None));
    }

    #[test]
    fn relationship_codes_round_trip_and_unknown_is_rejected() {
        for r in Relationship::ALL {
            assert_eq!(Relationship::parse(r.as_str()), Some(r));
        }
        assert_eq!(parse_relationship("spouse").unwrap(), Relationship::Spouse);
        let e = parse_relationship("Suami").unwrap_err();
        assert_eq!(e.field, "relationship");
        assert!(parse_relationship("").is_err());
    }

    #[test]
    fn family_birth_date_accepts_newborn_and_rejects_future_and_bad_format() {
        assert_eq!(parse_family_birth_date("2026-12-15", TODAY).unwrap(), TODAY);
        assert_eq!(
            parse_family_birth_date("2026-12-16", TODAY)
                .unwrap_err()
                .code,
            "out_of_range"
        );
        assert_eq!(
            parse_family_birth_date("1906-12-14", TODAY)
                .unwrap_err()
                .code,
            "out_of_range"
        );
        assert!(parse_family_birth_date("1906-12-15", TODAY).is_ok());
        for bad in ["2020-02-30", "2020-2-1", "15-12-2020", ""] {
            assert_eq!(
                parse_family_birth_date(bad, TODAY).unwrap_err().code,
                "invalid_format"
            );
        }
    }
}
