//! Aturan salinan data pribadi (US-1604; DD A17.5 `data_export_package`; T1 EP-16, ADR-018 butir 3).
//!
//! - Salinan hanya untuk permintaan "akses dan salinan" atau "portabilitas" yang sudah Selesai (US-1604 AC1 "permintaan
//!   ... disetujui" = diselesaikan Petugas PDP, US-1603 AC3; usulan KEPUTUSAN US-1604-A).
//! - Masa unduh 7 hari (UP-47, US-1604 AC2) dihitung dari saat permintaan Selesai (salinan siap), inklusif: hari ke-7
//!   masih berlaku, hari ke-8 tidak (TC-US-1604-3).
//! - Format dapat dibaca mesin: dokumen JSON ([`build_document`]). Format dapat dibaca orang `[TIDAK DIKETAHUI]`
//!   (bentuknya belum ditetapkan dokumen; PDF butuh dependensi baru, HTML butuh perluasan CHECK `mime_type`): belum
//!   dibuat dan tidak ada di kontrak.
//! - Isi: profil, identitas, dan anggota keluarga dari modul `profile`. Kategori lain di US-1604 AC1 (isi chat,
//!   catatan konsultasi, resep) belum ada di sistem sehingga tidak ada datanya. Data yang sudah ada di modul lain
//!   tetapi belum disusun (tiket keluhan, riwayat persetujuan, berkas dokumen identitas, kepesertaan program
//!   perusahaan, pendaftaran klinik/lab dan pesanan konsultasi beserta pembayarannya, hasil lab, kotak notifikasi) dan
//!   rekam jejak pemrosesan dari audit dinyatakan terang di `omitted_categories` ([`OMITTED_CATEGORIES`], usulan TD
//!   US-1604-A; KEPUTUSAN-1752). Setiap kategori baru yang mulai tersimpan di sistem wajib masuk salinan atau daftar
//!   ini.

use super::dsr_domain::DataSubjectRequestType;
use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use time::{Date, Duration, OffsetDateTime};

/// Masa unduh salinan sejak salinan siap (UP-47, US-1604 AC2).
pub(super) const DOWNLOAD_WINDOW: Duration = Duration::days(7);

/// Versi bentuk dokumen JSON salinan; dinaikkan bila bentuknya berubah tidak kompatibel.
pub(super) const DOCUMENT_FORMAT_VERSION: i64 = 1;

/// Kategori data yang tersimpan di sistem (atau, untuk rekam jejak pemrosesan, tersirat di audit) tetapi belum
/// disusun ke salinan versi ini: `(kategori, alasan, keterangan)`. Dinyatakan terang agar salinan tidak terkesan
/// lengkap (US-1604 AC1; usulan TD US-1604-A). Alasan `not_yet_included`: datanya ada di modul pemiliknya tetapi belum
/// diambil lewat `api.rs` modul itu; `not_yet_available`: susunan datanya belum ada di sistem.
pub(super) const OMITTED_CATEGORIES: &[(&str, &str, &str)] = &[
    (
        "complaint_tickets",
        "not_yet_included",
        "Tiket keluhan dan pesannya tersimpan di modul layanan pelanggan, belum disertakan di salinan ini.",
    ),
    (
        "consent_records",
        "not_yet_included",
        "Riwayat persetujuan tersimpan di modul persetujuan, belum disertakan di salinan ini.",
    ),
    (
        "identity_document",
        "not_yet_included",
        "Berkas dokumen identitas dan NIK lengkap tidak disertakan; salinan hanya memuat status dan 4 digit terakhir NIK.",
    ),
    (
        "corporate_program_participation",
        "not_yet_included",
        "Data kepesertaan program perusahaan dan pesanan perusahaan yang memuat Anda belum disertakan di salinan ini.",
    ),
    (
        "clinic_lab_registrations",
        "not_yet_included",
        "Riwayat pendaftaran klinik dan lab beserta pembayaran dan bukti bayarnya tersimpan di modul pemesanan dan pembayaran, belum disertakan di salinan ini.",
    ),
    (
        "consultation_bookings",
        "not_yet_included",
        "Pesanan sesi konsultasi beserta keluhan awal dan pembayarannya tersimpan di modul pemesanan, konsultasi, dan pembayaran, belum disertakan di salinan ini.",
    ),
    (
        "lab_results",
        "not_yet_included",
        "Hasil lab dan riwayat koreksinya tersimpan di modul hasil lab dan dapat dilihat serta diunduh di aplikasi, belum disertakan di salinan ini.",
    ),
    (
        "in_app_notifications",
        "not_yet_included",
        "Isi kotak notifikasi di dalam aplikasi belum disertakan di salinan ini.",
    ),
    (
        "processing_history",
        "not_yet_available",
        "Rekam jejak pemrosesan data dari catatan audit belum dapat disusun.",
    ),
];

/// Format berkas salinan (CHECK `format` DD A17.5). Hanya format dapat dibaca mesin yang sudah dibuat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportFormat {
    /// Dapat dibaca mesin (JSON).
    MachineReadable,
}

impl ExportFormat {
    /// Nilai kolom `format`.
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::MachineReadable => "machine_readable",
        }
    }
}

/// Jenis permintaan yang menghasilkan salinan (US-1604 AC1).
pub(super) const fn produces_copy(t: DataSubjectRequestType) -> bool {
    matches!(
        t,
        DataSubjectRequestType::AccessCopy | DataSubjectRequestType::Portability
    )
}

/// Batas akhir unduh untuk salinan yang siap pada `ready_at`.
pub(super) fn available_until(ready_at: OffsetDateTime) -> OffsetDateTime {
    ready_at + DOWNLOAD_WINDOW
}

/// Apakah salinan yang siap pada `ready_at` masih dapat diunduh pada `now` (batas inklusif).
pub(super) fn still_downloadable(ready_at: OffsetDateTime, now: OffsetDateTime) -> bool {
    now <= available_until(ready_at)
}

/// Data diri satu penerima layanan di salinan.
pub(super) struct PersonRecord<'a> {
    pub(super) care_recipient_id: foundation::Uuid,
    pub(super) is_account_owner: bool,
    pub(super) relationship: Option<&'a str>,
    pub(super) full_name: &'a str,
    pub(super) birth_date: Date,
    pub(super) sex: &'a str,
    pub(super) recorded_at: OffsetDateTime,
}

/// Kontak akun (hanya bila subjek adalah pemilik akun).
pub(super) struct AccountContact<'a> {
    pub(super) phone: Option<&'a str>,
    pub(super) email: Option<&'a str>,
}

/// Satu alamat pemilik akun.
pub(super) struct AddressRecord<'a> {
    pub(super) label: Option<&'a str>,
    pub(super) recipient_name: &'a str,
    pub(super) recipient_phone: &'a str,
    pub(super) address_line: &'a str,
    pub(super) province_name: &'a str,
    pub(super) city_name: &'a str,
    pub(super) postal_code: Option<&'a str>,
    pub(super) notes: Option<&'a str>,
    pub(super) time_zone: &'a str,
    pub(super) is_default: bool,
}

/// Status identitas subjek (AB-05).
pub(super) struct IdentityRecord<'a> {
    pub(super) status: &'a str,
    pub(super) nik_last4: Option<&'a str>,
    pub(super) submitted_at: Option<OffsetDateTime>,
}

/// Masukan dokumen salinan.
pub(super) struct DocumentInput<'a> {
    pub(super) generated_at: OffsetDateTime,
    pub(super) request_number: &'a str,
    pub(super) request_type: DataSubjectRequestType,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) completed_at: OffsetDateTime,
    pub(super) subject: PersonRecord<'a>,
    pub(super) contact: Option<AccountContact<'a>>,
    pub(super) addresses: Vec<AddressRecord<'a>>,
    pub(super) identity: IdentityRecord<'a>,
    /// Anggota keluarga (hanya bila subjek adalah pemilik akun).
    pub(super) family_members: Vec<PersonRecord<'a>>,
}

/// Galat penyusunan dokumen (selalu galat internal).
#[derive(Debug, PartialEq, Eq)]
pub(super) struct DocumentError;

fn ts(t: OffsetDateTime) -> Result<String, DocumentError> {
    t.format(&Rfc3339).map_err(|_| DocumentError)
}

fn person(p: &PersonRecord<'_>) -> Result<Value, DocumentError> {
    Ok(json!({
        "care_recipient_id": p.care_recipient_id.hyphenated().to_string(),
        "is_account_owner": p.is_account_owner,
        "relationship": p.relationship,
        "full_name": p.full_name,
        "birth_date": p.birth_date.to_string(),
        "sex": p.sex,
        "recorded_at": ts(p.recorded_at)?,
    }))
}

/// Menyusun dokumen JSON salinan data pribadi (format dapat dibaca mesin). Hanya data subjek permintaan; anggota
/// keluarga hanya tercantum bila subjeknya pemilik akun (TC-US-1604-2).
pub(super) fn build_document(input: &DocumentInput<'_>) -> Result<Vec<u8>, DocumentError> {
    let mut profile = person(&input.subject)?;
    if let (Some(c), Some(obj)) = (&input.contact, profile.as_object_mut()) {
        obj.insert("phone".into(), json!(c.phone));
        obj.insert("email".into(), json!(c.email));
        let addresses: Vec<Value> = input
            .addresses
            .iter()
            .map(|a| {
                json!({
                    "label": a.label,
                    "recipient_name": a.recipient_name,
                    "recipient_phone": a.recipient_phone,
                    "address_line": a.address_line,
                    "province_name": a.province_name,
                    "city_name": a.city_name,
                    "postal_code": a.postal_code,
                    "notes": a.notes,
                    "time_zone": a.time_zone,
                    "is_default": a.is_default,
                })
            })
            .collect();
        obj.insert("addresses".into(), Value::Array(addresses));
    }
    let family = input
        .family_members
        .iter()
        .map(person)
        .collect::<Result<Vec<_>, _>>()?;
    let doc = json!({
        "document": "ruang_sehat_personal_data_copy",
        "format_version": DOCUMENT_FORMAT_VERSION,
        "generated_at": ts(input.generated_at)?,
        "request": {
            "request_number": input.request_number,
            "request_type": input.request_type.as_str(),
            "submitted_at": ts(input.submitted_at)?,
            "completed_at": ts(input.completed_at)?,
        },
        "profile": profile,
        "identity": {
            "status": input.identity.status,
            "nik_last4": input.identity.nik_last4,
            "submitted_at": input.identity.submitted_at.map(ts).transpose()?,
        },
        "family_members": family,
        "omitted_categories": OMITTED_CATEGORIES
            .iter()
            .map(|(category, reason, note)| json!({"category": category, "reason": reason, "note": note}))
            .collect::<Vec<_>>(),
    });
    serde_json::to_vec_pretty(&doc).map_err(|_| DocumentError)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::Uuid;
    use time::macros::{date, datetime};

    fn owner(id: Uuid) -> PersonRecord<'static> {
        PersonRecord {
            care_recipient_id: id,
            is_account_owner: true,
            relationship: None,
            full_name: "Pasien Sintetis",
            birth_date: date!(1990 - 01 - 02),
            sex: "female",
            recorded_at: datetime!(2027-01-01 00:00 UTC),
        }
    }

    #[test]
    fn only_copy_request_types_produce_a_copy() {
        assert!(produces_copy(DataSubjectRequestType::AccessCopy));
        assert!(produces_copy(DataSubjectRequestType::Portability));
        for t in [
            DataSubjectRequestType::Information,
            DataSubjectRequestType::Rectification,
            DataSubjectRequestType::Erasure,
            DataSubjectRequestType::Restriction,
            DataSubjectRequestType::Objection,
        ] {
            assert!(!produces_copy(t));
        }
    }

    #[test]
    fn day_seven_is_still_downloadable_and_day_eight_is_not() {
        let ready = datetime!(2027-03-01 03:00 UTC);
        assert!(still_downloadable(ready, ready));
        assert!(still_downloadable(ready, ready + Duration::days(7)));
        assert!(!still_downloadable(
            ready,
            ready + Duration::days(7) + Duration::seconds(1)
        ));
        assert!(!still_downloadable(ready, ready + Duration::days(8)));
    }

    // trace: US-1604 AC1 (KEPUTUSAN-1752: kategori yang belum disusun dinyatakan terang)
    #[test]
    fn document_is_json_with_profile_identity_family_and_declared_omissions() {
        let id = foundation::new_id();
        let member = foundation::new_id();
        let input = DocumentInput {
            generated_at: datetime!(2027-03-02 00:00 UTC),
            request_number: "DSR-1",
            request_type: DataSubjectRequestType::Portability,
            submitted_at: datetime!(2027-03-01 00:00 UTC),
            completed_at: datetime!(2027-03-01 12:00 UTC),
            subject: owner(id),
            contact: Some(AccountContact {
                phone: Some("+6281200000000"),
                email: Some("pasien@example.com"),
            }),
            addresses: vec![],
            identity: IdentityRecord {
                status: "approved",
                nik_last4: Some("1234"),
                submitted_at: None,
            },
            family_members: vec![PersonRecord {
                care_recipient_id: member,
                is_account_owner: false,
                relationship: Some("child"),
                ..owner(member)
            }],
        };
        let v: Value = serde_json::from_slice(&build_document(&input).unwrap()).unwrap();
        assert_eq!(v["format_version"], 1);
        assert_eq!(v["request"]["request_type"], "portability");
        assert_eq!(v["profile"]["email"], "pasien@example.com");
        assert_eq!(v["identity"]["nik_last4"], "1234");
        assert_eq!(v["family_members"][0]["relationship"], "child");
        let omitted: Vec<&str> = v["omitted_categories"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["category"].as_str().unwrap())
            .collect();
        assert_eq!(
            omitted,
            [
                "complaint_tickets",
                "consent_records",
                "identity_document",
                "corporate_program_participation",
                "clinic_lab_registrations",
                "consultation_bookings",
                "lab_results",
                "in_app_notifications",
                "processing_history"
            ]
        );
        assert_eq!(v["omitted_categories"][8]["reason"], "not_yet_available");
        assert_eq!(v["omitted_categories"][5]["reason"], "not_yet_included");
        assert_eq!(v["omitted_categories"][0]["reason"], "not_yet_included");
    }
}
