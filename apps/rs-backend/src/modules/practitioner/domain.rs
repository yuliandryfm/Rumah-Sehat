//! Tipe dan aturan murni modul `practitioner` (US-202 AC1, AC3; DD A4.1, A4.2).

use envelope::FieldError;
use time::Date;

/// Jenis tenaga kesehatan (US-202 AC1; CHECK `ck_health_worker_profession`). Hanya dokter yang dapat menerbitkan
/// resep (AB-53, ditegakkan modul resep).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profession {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl Profession {
    /// Nilai kolom `profession`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Psychologist => "psychologist",
            Self::Physiotherapist => "physiotherapist",
            Self::MedicalStaff => "medical_staff",
        }
    }

    /// Kebalikan [`Self::as_str`]; nilai lain = `None`.
    pub fn parse(v: &str) -> Option<Self> {
        [
            Self::Doctor,
            Self::Psychologist,
            Self::Physiotherapist,
            Self::MedicalStaff,
        ]
        .into_iter()
        .find(|p| p.as_str() == v)
    }
}

/// Jenis dokumen izin awal (DD A4.2: `str`, `sip`, ditambah `assignment_letter` dari US-202 AC1). Daftar final dokumen
/// wajib tenaga kesehatan `[TIDAK DIKETAHUI]` (L-07); tabel `document_requirement` (A5.6) belum ada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LicenseType {
    /// Surat Tanda Registrasi.
    Str,
    /// Surat Izin Praktik (wajib tanggal berakhir, CHECK `ck_health_worker_license_sip_expires_on`).
    Sip,
}

impl LicenseType {
    pub(super) const fn code(self) -> &'static str {
        match self {
            Self::Str => "str",
            Self::Sip => "sip",
        }
    }
}

/// Panjang maksimum nomor STR/SIP (CHECK `ck_health_worker_license_document_number_length`).
pub(super) const DOCUMENT_NUMBER_MAX_CHARS: usize = 100;

/// Nomor STR atau SIP: dipangkas, 1-100 karakter, tanpa karakter kendali. Format resmi nomor STR/SIP tidak
/// ditetapkan dokumen proyek (kanal pemeriksaan keabsahan `[TIDAK DIKETAHUI]` L-07, US-203 AC4), sehingga tidak ada
/// pola yang lebih ketat. Pesan galat tidak memuat nilai masukan.
pub(super) fn normalize_document_number(
    field: &str,
    label: &str,
    raw: &str,
) -> Result<String, FieldError> {
    let t = raw.trim();
    if t.is_empty() {
        return Err(FieldError::new(
            field,
            "required",
            format!("Nomor {label} wajib diisi"),
        ));
    }
    if t.chars().count() > DOCUMENT_NUMBER_MAX_CHARS {
        return Err(FieldError::new(
            field,
            "out_of_range",
            format!("Nomor {label} paling banyak 100 karakter"),
        ));
    }
    if t.chars().any(char::is_control) {
        return Err(FieldError::new(
            field,
            "invalid_format",
            format!("Nomor {label} memuat karakter yang tidak diizinkan"),
        ));
    }
    Ok(t.to_string())
}

/// Tanggal berakhir SIP `YYYY-MM-DD`. SIP yang berakhir sebelum `today_wib` ditolak dengan pesan "SIP sudah berakhir"
/// (US-202 AC3); SIP yang berakhir hari ini masih berlaku pada hari itu.
pub(super) fn parse_sip_expiry(
    field: &str,
    raw: &str,
    today_wib: Date,
) -> Result<Date, FieldError> {
    let format = time::macros::format_description!("[year]-[month]-[day]");
    let date = (raw.len() == 10)
        .then(|| Date::parse(raw, &format).ok())
        .flatten()
        .ok_or_else(|| {
            FieldError::new(
                field,
                "invalid_format",
                "Tanggal berakhir SIP harus berformat YYYY-MM-DD",
            )
        })?;
    if date < today_wib {
        return Err(FieldError::new(field, "expired", "SIP sudah berakhir"));
    }
    Ok(date)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    // trace: US-202 AC3
    #[test]
    fn sip_that_ended_before_today_is_rejected_but_today_is_still_valid() {
        let today = date!(2026 - 12 - 14);
        let e = parse_sip_expiry("sip_expires_on", "2026-12-13", today).unwrap_err();
        let j = serde_json::to_value(&e).unwrap();
        assert_eq!(j["code"], "expired");
        assert_eq!(j["message"], "SIP sudah berakhir");
        assert_eq!(
            parse_sip_expiry("sip_expires_on", "2026-12-14", today).unwrap(),
            today
        );
        for bad in ["14-12-2026", "2026-02-30", "", "2026-12-1"] {
            let j = serde_json::to_value(parse_sip_expiry("f", bad, today).unwrap_err()).unwrap();
            assert_eq!(j["code"], "invalid_format", "{bad}");
        }
    }

    #[test]
    fn document_number_is_trimmed_bounded_and_never_echoed() {
        assert_eq!(
            normalize_document_number("str_number", "STR", "  1234/ABC  ").unwrap(),
            "1234/ABC"
        );
        let long = "9".repeat(101);
        for bad in ["", "   ", "12\u{0007}34", long.as_str()] {
            let e = normalize_document_number("str_number", "STR", bad).unwrap_err();
            let j = serde_json::to_string(&e).unwrap();
            assert!(j.contains("str_number"), "{j}");
            if !bad.trim().is_empty() {
                assert!(!j.contains(bad.trim()), "{j}");
            }
        }
        assert_eq!(
            normalize_document_number("n", "SIP", &"9".repeat(100))
                .unwrap()
                .len(),
            100
        );
    }

    #[test]
    fn codes_match_check_constraints() {
        assert_eq!(
            [
                Profession::Doctor,
                Profession::Psychologist,
                Profession::Physiotherapist,
                Profession::MedicalStaff
            ]
            .map(Profession::as_str),
            ["doctor", "psychologist", "physiotherapist", "medical_staff"]
        );
        assert_eq!(LicenseType::Str.code(), "str");
        assert_eq!(LicenseType::Sip.code(), "sip");
    }
}
