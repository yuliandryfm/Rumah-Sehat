//! Aturan murni verifikasi tenaga kesehatan oleh Verifikator (US-203 AC1-AC4; DD A4.3, A4.4). Tanpa I/O.

use envelope::FieldError;
use foundation::Uuid;
use time::{Date, OffsetDateTime};

/// Konteks `reason_code` alasan penolakan (nilai `ck_reason_code_context`, DD A6.7).
pub(super) const REJECTION_CONTEXT: &str = "health_worker_rejection";

/// Status verifikasi tenaga kesehatan (CHECK `ck_health_worker_verification_status`, DD A4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum VerificationStatus {
    /// Menunggu verifikasi (US-202 AC1).
    Pending,
    /// Disetujui Verifikator (US-203 AC1).
    Approved,
    /// Ditolak Verifikator (US-203 AC3).
    Rejected,
}

impl VerificationStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        [Self::Pending, Self::Approved, Self::Rejected]
            .into_iter()
            .find(|s| s.as_str() == v)
    }
}

/// Alasan penolakan (daftar tertutup, sama dengan migrasi data 20261215520000; DRAF sampai disetujui user).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RejectionReason {
    StrDocumentInvalid,
    SipDocumentInvalid,
    AssignmentLetterInvalid,
    AffiliationNotConfirmed,
    PersonalDataMismatch,
}

impl RejectionReason {
    pub(super) const ALL: [Self; 5] = [
        Self::StrDocumentInvalid,
        Self::SipDocumentInvalid,
        Self::AssignmentLetterInvalid,
        Self::AffiliationNotConfirmed,
        Self::PersonalDataMismatch,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::StrDocumentInvalid => "str_document_invalid",
            Self::SipDocumentInvalid => "sip_document_invalid",
            Self::AssignmentLetterInvalid => "assignment_letter_invalid",
            Self::AffiliationNotConfirmed => "affiliation_not_confirmed",
            Self::PersonalDataMismatch => "personal_data_mismatch",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|r| r.as_str() == v)
    }
}

/// Satu dokumen izin terbuka (bukan `superseded`, belum terhapus) untuk aturan kelengkapan dan masa berlaku.
#[derive(Debug, Clone)]
pub(super) struct OpenLicense {
    pub(super) id: Uuid,
    pub(super) document_type_code: String,
    pub(super) file_id: Option<Uuid>,
    pub(super) expires_on: Option<Date>,
}

/// Token versi pengajuan yang dilihat Verifikator: SHA-256 heksadesimal atas pasangan (ID dokumen terbuka, ID berkas)
/// terurut. Unggahan baru (baris baru) maupun berkas yang menyusul pada baris yang sama (`file_id` diisi, KEPUTUSAN-1742)
/// mengubah token, sehingga keputusan atas pengajuan yang berubah sejak dibuka ditolak (pola `documents_version`
/// verifikasi perusahaan, KEPUTUSAN-415).
pub(super) fn documents_version(licenses: &[OpenLicense]) -> String {
    let mut pairs: Vec<(Uuid, Option<Uuid>)> = licenses.iter().map(|l| (l.id, l.file_id)).collect();
    pairs.sort();
    let mut bytes = Vec::with_capacity(pairs.len() * 33);
    for (id, file) in &pairs {
        bytes.extend_from_slice(id.as_bytes());
        match file {
            Some(f) => {
                bytes.push(1);
                bytes.extend_from_slice(f.as_bytes());
            }
            None => bytes.push(0),
        }
    }
    crypto::sha256(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Pengajuan lengkap (US-203 AC1 "pengajuan lengkap", US-202 AC1 dokumen wajib PB-14): ada STR dan SIP terbuka, dan
/// setiap dokumen terbuka sudah berberkas. Dokumen penugasan klinik belum menjadi syarat: daftar dokumen wajib final
/// `[TIDAK DIKETAHUI]` (L-07; US-202 B1 hanya mencatat STR dan SIP).
pub(super) fn documents_complete(licenses: &[OpenLicense]) -> bool {
    let has = |code: &str| {
        licenses
            .iter()
            .any(|l| l.document_type_code == code && l.file_id.is_some())
    };
    has("str") && has("sip") && licenses.iter().all(|l| l.file_id.is_some())
}

/// Tanggal kalender WIB (UTC+7 tanpa musim panas), acuan masa berlaku dan tanggal konfirmasi.
pub(super) fn wib_date(now: OffsetDateTime) -> Date {
    now.to_offset(time::macros::offset!(+7)).date()
}

/// Ada dokumen terbuka yang tanggal berakhirnya sebelum hari ini (WIB): BR-102 "hanya STR dan SIP yang masih berlaku";
/// berakhir hari ini masih berlaku pada hari itu (sama dengan US-202 AC3).
pub(super) fn any_expired(licenses: &[OpenLicense], now: OffsetDateTime) -> bool {
    let today = wib_date(now);
    licenses
        .iter()
        .any(|l| l.expires_on.is_some_and(|d| d < today))
}

/// Konfirmasi afiliasi tervalidasi (US-203 AC1). `Debug` tanpa nama petugas (data pribadi).
#[derive(Clone)]
pub(super) struct AffiliationInput {
    pub(super) confirmed_on: Date,
    pub(super) confirmation_method: String,
    pub(super) clinic_officer_name: String,
}

impl std::fmt::Debug for AffiliationInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AffiliationInput").finish_non_exhaustive()
    }
}

fn bounded_text(
    errors: &mut Vec<FieldError>,
    field: &str,
    label: &str,
    raw: &str,
    max: usize,
) -> Option<String> {
    let t = raw.trim();
    if t.is_empty() {
        errors.push(FieldError::new(
            field,
            "required",
            format!("{label} wajib diisi"),
        ));
        return None;
    }
    if t.chars().count() > max {
        errors.push(FieldError::new(
            field,
            "out_of_range",
            format!("{label} paling banyak {max} karakter"),
        ));
        return None;
    }
    if t.chars().any(char::is_control) {
        errors.push(FieldError::new(
            field,
            "invalid_format",
            format!("{label} memuat karakter yang tidak diizinkan"),
        ));
        return None;
    }
    Some(t.to_string())
}

/// Memeriksa konfirmasi afiliasi: tanggal `YYYY-MM-DD` tidak setelah hari ini (WIB), cara konfirmasi 1-200 karakter,
/// nama petugas klinik 1-100 karakter (CHECK `ck_hw_affil_conf_*`). Satu galat per field; pesan tanpa nilai masukan.
pub(super) fn validate_affiliation(
    confirmed_on: &str,
    confirmation_method: &str,
    clinic_officer_name: &str,
    now: OffsetDateTime,
) -> Result<AffiliationInput, Vec<FieldError>> {
    let mut errors = Vec::new();
    let format = time::macros::format_description!("[year]-[month]-[day]");
    let date = match (confirmed_on.len() == 10)
        .then(|| Date::parse(confirmed_on, &format).ok())
        .flatten()
    {
        Some(d) if d > wib_date(now) => {
            errors.push(FieldError::new(
                "confirmed_on",
                "in_future",
                "Tanggal konfirmasi tidak boleh setelah hari ini",
            ));
            None
        }
        Some(d) => Some(d),
        None => {
            errors.push(FieldError::new(
                "confirmed_on",
                "invalid_format",
                "Tanggal konfirmasi harus berformat YYYY-MM-DD",
            ));
            None
        }
    };
    let method = bounded_text(
        &mut errors,
        "confirmation_method",
        "Cara konfirmasi",
        confirmation_method,
        200,
    );
    let officer = bounded_text(
        &mut errors,
        "clinic_officer_name",
        "Nama petugas klinik",
        clinic_officer_name,
        100,
    );
    match (date, method, officer) {
        (Some(confirmed_on), Some(confirmation_method), Some(clinic_officer_name))
            if errors.is_empty() =>
        {
            Ok(AffiliationInput {
                confirmed_on,
                confirmation_method,
                clinic_officer_name,
            })
        }
        _ => Err(errors),
    }
}

/// Kursor antrean: posisi `(created_at, id)` item terakhir halaman sebelumnya, bentuk teks
/// `<mikrodetik epoch Unix>.<UUID>` (pola `corporate::domain::QueueCursor`). Opaque bagi klien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QueueCursor {
    pub(super) created_at: OffsetDateTime,
    pub(super) id: Uuid,
}

impl QueueCursor {
    pub(super) fn encode(&self) -> String {
        format!(
            "{}.{}",
            self.created_at.unix_timestamp_nanos() / 1_000,
            self.id.hyphenated()
        )
    }

    pub(super) fn parse(text: &str) -> Option<Self> {
        let (micros, id) = text.split_once('.')?;
        if micros.is_empty() || micros.len() > 19 || !micros.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if id.len() != 36 {
            return None;
        }
        let micros: i64 = micros.parse().ok()?;
        let nanos = i128::from(micros).checked_mul(1_000)?;
        let created_at = OffsetDateTime::from_unix_timestamp_nanos(nanos).ok()?;
        let id = Uuid::parse_str(id).ok()?;
        Some(Self { created_at, id })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    fn lic(code: &str, file: bool, expires_on: Option<Date>) -> OpenLicense {
        OpenLicense {
            id: foundation::new_id(),
            document_type_code: code.to_string(),
            file_id: file.then(foundation::new_id),
            expires_on,
        }
    }

    // trace: US-203 AC1 ("pengajuan lengkap"), US-202 AC1 (STR dan SIP berberkas)
    #[test]
    fn application_is_complete_only_with_str_and_sip_files_and_no_open_document_without_file() {
        let sip = Some(date!(2030 - 01 - 01));
        assert!(documents_complete(&[
            lic("str", true, None),
            lic("sip", true, sip)
        ]));
        assert!(!documents_complete(&[lic("str", true, None)]));
        assert!(!documents_complete(&[
            lic("str", false, None),
            lic("sip", true, sip)
        ]));
        assert!(!documents_complete(&[
            lic("str", true, None),
            lic("sip", true, sip),
            lic("assignment_letter", false, None)
        ]));
        assert!(!documents_complete(&[]));
    }

    // trace: BR-102, US-203 (SIP berakhir tidak dapat disetujui; berakhir hari ini masih berlaku)
    #[test]
    fn expiry_is_judged_by_wib_calendar_date() {
        // 2026-12-14 18:00 UTC = 2026-12-15 01:00 WIB.
        let now = datetime!(2026-12-14 18:00 UTC);
        assert!(any_expired(
            &[lic("sip", true, Some(date!(2026 - 12 - 14)))],
            now
        ));
        assert!(!any_expired(
            &[lic("sip", true, Some(date!(2026 - 12 - 15)))],
            now
        ));
        assert!(!any_expired(&[lic("str", true, None)], now));
    }

    // trace: US-203 TC-US-203-5 (keputusan atas pengajuan yang berubah ditolak)
    #[test]
    fn documents_version_changes_with_new_rows_or_late_files_and_ignores_order() {
        let mut a = lic("str", false, None);
        let b = lic("sip", true, Some(date!(2030 - 01 - 01)));
        let v = documents_version(&[a.clone(), b.clone()]);
        assert_eq!(v.len(), 64);
        assert_eq!(v, documents_version(&[b.clone(), a.clone()]));
        a.file_id = Some(foundation::new_id());
        assert_ne!(
            v,
            documents_version(&[a.clone(), b.clone()]),
            "berkas menyusul"
        );
        assert_ne!(v, documents_version(&[b]), "dokumen hilang");
        assert_ne!(documents_version(&[]), v);
    }

    // trace: US-203 AC1 (tanggal, cara, nama petugas klinik)
    #[test]
    fn affiliation_input_is_trimmed_bounded_and_not_in_the_future() {
        let now = datetime!(2026-12-14 18:00 UTC); // 2026-12-15 WIB
        let ok = validate_affiliation("2026-12-15", "  Telepon ke klinik ", " Budi ", now).unwrap();
        assert_eq!(ok.confirmation_method, "Telepon ke klinik");
        assert_eq!(ok.clinic_officer_name, "Budi");
        assert!(!format!("{ok:?}").contains("Budi"));
        let e = validate_affiliation("2026-12-16", "", &"x".repeat(101), now).unwrap_err();
        let codes: Vec<_> = e
            .iter()
            .map(|f| {
                let j = serde_json::to_value(f).unwrap();
                (
                    j["field"].as_str().unwrap().to_string(),
                    j["code"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        assert_eq!(
            codes,
            [
                ("confirmed_on".to_string(), "in_future".to_string()),
                ("confirmation_method".to_string(), "required".to_string()),
                (
                    "clinic_officer_name".to_string(),
                    "out_of_range".to_string()
                )
            ]
        );
        for bad in ["15-12-2026", "2026-02-30", ""] {
            assert!(validate_affiliation(bad, "a", "b", now).is_err(), "{bad}");
        }
        assert!(validate_affiliation("2026-12-01", "a\u{0007}", "b", now).is_err());
        assert!(
            validate_affiliation("2026-12-01", &"m".repeat(200), &"n".repeat(100), now).is_ok()
        );
    }

    #[test]
    fn codes_match_check_constraints_and_seed() {
        assert_eq!(
            RejectionReason::ALL.map(RejectionReason::as_str),
            [
                "str_document_invalid",
                "sip_document_invalid",
                "assignment_letter_invalid",
                "affiliation_not_confirmed",
                "personal_data_mismatch"
            ]
        );
        for r in RejectionReason::ALL {
            assert_eq!(RejectionReason::parse(r.as_str()), Some(r));
        }
        assert_eq!(RejectionReason::parse("other"), None);
        for s in ["pending", "approved", "rejected"] {
            assert_eq!(
                VerificationStatus::parse(s).map(VerificationStatus::as_str),
                Some(s)
            );
        }
        assert_eq!(VerificationStatus::parse("active"), None);
    }

    #[test]
    fn queue_cursor_round_trips_and_rejects_malformed_text() {
        let at = OffsetDateTime::from_unix_timestamp_nanos(1_795_000_000_123_456_000).unwrap();
        let id = Uuid::parse_str("0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b").unwrap();
        let c = QueueCursor { created_at: at, id };
        assert_eq!(QueueCursor::parse(&c.encode()), Some(c));
        for bad in [
            "",
            "0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            ".0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "-1.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "1.bukan-uuid",
        ] {
            assert_eq!(QueueCursor::parse(bad), None, "{bad}");
        }
    }
}
