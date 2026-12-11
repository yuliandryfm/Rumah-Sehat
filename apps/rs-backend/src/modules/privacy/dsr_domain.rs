//! Aturan murni permintaan hak subjek data (US-1602): jenis, status, tabel transisi, batas waktu 3 x 24 jam, nomor
//! permintaan, dan validasi keterangan. Tanpa I/O; waktu selalu dari `Clock` pemanggil (KEPUTUSAN-131).

use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

/// Batas penanganan 3 x 24 jam sejak permintaan (US-1603 AC1, AC4; `ck_data_subject_request_due_at`).
pub(super) const RESPONSE_WINDOW: Duration = Duration::hours(72);

/// Batas panjang keterangan pemohon (karakter). PRD tidak menetapkan batas (DD §0.2: ditetapkan validasi API);
/// angka teknis keputusan implementasi yang sama dengan teks tiket keluhan (KEPUTUSAN-563), bukan angka PRD.
pub(super) const MAX_DETAIL_CHARS: usize = 2000;

/// Percobaan membangkitkan ulang nomor permintaan bila bentrok (skema fisik §8: paling banyak 5 kali).
pub(super) const REQUEST_NUMBER_ATTEMPTS: usize = 5;

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8, KEPUTUSAN-107): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Jenis permintaan (US-1602 AC1; CHECK `ck_data_subject_request_request_type`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum DataSubjectRequestType {
    /// Informasi.
    Information,
    /// Akses dan salinan.
    AccessCopy,
    /// Perbaikan.
    Rectification,
    /// Penghapusan.
    Erasure,
    /// Penundaan atau pembatasan.
    Restriction,
    /// Keberatan.
    Objection,
    /// Portabilitas.
    Portability,
}

impl DataSubjectRequestType {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Information => "information",
            Self::AccessCopy => "access_copy",
            Self::Rectification => "rectification",
            Self::Erasure => "erasure",
            Self::Restriction => "restriction",
            Self::Objection => "objection",
            Self::Portability => "portability",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "information" => Some(Self::Information),
            "access_copy" => Some(Self::AccessCopy),
            "rectification" => Some(Self::Rectification),
            "erasure" => Some(Self::Erasure),
            "restriction" => Some(Self::Restriction),
            "objection" => Some(Self::Objection),
            "portability" => Some(Self::Portability),
            _ => None,
        }
    }
}

/// Status permintaan (DD A17.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestStatus {
    /// Diterima (US-1602 AC1).
    Received,
    /// Diproses.
    InProgress,
    /// Selesai.
    Completed,
    /// Ditolak (wajib berkode alasan).
    Rejected,
}

impl RequestStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Received => "received",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
            Self::Rejected => "rejected",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "received" => Some(Self::Received),
            "in_progress" => Some(Self::InProgress),
            "completed" => Some(Self::Completed),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Pelaku transisi (kolom `actor_type` STD-R).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Actor {
    /// Pasien pemohon.
    Patient,
}

impl Actor {
    pub(super) const fn actor_type(self) -> &'static str {
        match self {
            Self::Patient => "patient",
        }
    }
}

/// Tabel transisi per pelaku (implementasi `TransitionRules`, ADR-008 butir 2). US-1602 hanya memuat pengajuan
/// pasien (`∅ → received`); transisi Petugas PDP (`received → in_progress → completed | rejected`) ditambahkan
/// US-1603 bersama aturan perannya.
pub(super) struct RequestRules {
    actor: Actor,
}

impl RequestRules {
    pub(super) const fn new(actor: Actor) -> Self {
        Self { actor }
    }
}

impl TransitionRules<RequestStatus> for RequestRules {
    fn allows(&self, from: Option<RequestStatus>, to: RequestStatus) -> bool {
        matches!(
            (self.actor, from, to),
            (Actor::Patient, None, RequestStatus::Received)
        )
    }
}

/// Batas waktu penanganan permintaan yang diajukan pada `created_at`.
pub(super) fn due_at(created_at: OffsetDateTime) -> OffsetDateTime {
    created_at + RESPONSE_WINDOW
}

/// Tanggal kalender WIB (UTC+7) dari waktu UTC, untuk bagian tanggal nomor (skema fisik §8).
fn wib_date(at: OffsetDateTime) -> Date {
    at.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC))
        .date()
}

/// Nomor permintaan `DS-YYMMDD-XXXXXX` dari waktu dan enam byte acak RNG (alfabet 32 karakter, KEPUTUSAN-107).
/// 256 habis dibagi 32, jadi `byte & 31` tidak bias.
pub(super) fn request_number(at: OffsetDateTime, random: [u8; 6]) -> String {
    let d = wib_date(at);
    let mut s = format!(
        "DS-{:02}{:02}{:02}-",
        d.year().rem_euclid(100),
        u8::from(d.month()),
        d.day()
    );
    for b in random {
        s.push(
            ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
    s
}

/// Keterangan pemohon (opsional): dipangkas; kosong setelah dipangkas = tanpa keterangan; paling banyak
/// [`MAX_DETAIL_CHARS`] karakter; karakter kendali selain baris baru dan tab ditolak. Galat tidak menyalin isi teks.
pub(super) fn normalize_detail(raw: Option<&str>) -> Result<Option<String>, FieldError> {
    let Some(raw) = raw else { return Ok(None) };
    let detail = raw.trim();
    if detail.is_empty() {
        return Ok(None);
    }
    if detail.chars().count() > MAX_DETAIL_CHARS {
        return Err(FieldError::new(
            "detail",
            "too_long",
            "Keterangan paling banyak 2000 karakter",
        ));
    }
    if detail
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t' && c != '\r')
    {
        return Err(FieldError::new(
            "detail",
            "invalid_format",
            "Keterangan memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(Some(detail.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: US-1602 AC1 (tujuh jenis permintaan), DD A17.1 CHECK request_type
    #[test]
    fn request_types_round_trip_through_their_codes() {
        let all = [
            DataSubjectRequestType::Information,
            DataSubjectRequestType::AccessCopy,
            DataSubjectRequestType::Rectification,
            DataSubjectRequestType::Erasure,
            DataSubjectRequestType::Restriction,
            DataSubjectRequestType::Objection,
            DataSubjectRequestType::Portability,
        ];
        for t in all {
            assert_eq!(DataSubjectRequestType::parse(t.as_str()), Some(t));
        }
        assert_eq!(DataSubjectRequestType::parse("deletion"), None);
        for s in [
            RequestStatus::Received,
            RequestStatus::InProgress,
            RequestStatus::Completed,
            RequestStatus::Rejected,
        ] {
            assert_eq!(RequestStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(RequestStatus::parse("new"), None);
    }

    // trace: US-1602 AC1 (status "Diterima"), ADR-008 butir 2
    #[test]
    fn patient_may_only_create_a_received_request() {
        let r = RequestRules::new(Actor::Patient);
        assert!(r.allows(None, RequestStatus::Received));
        assert!(!r.allows(None, RequestStatus::InProgress));
        assert!(!r.allows(Some(RequestStatus::Received), RequestStatus::Completed));
        assert!(!r.allows(Some(RequestStatus::Received), RequestStatus::Received));
    }

    // trace: US-1603 AC1, AC4 (3 x 24 jam)
    #[test]
    fn due_is_exactly_seventy_two_hours_later() {
        let t = datetime!(2027-03-01 10:15:30 UTC);
        assert_eq!(due_at(t), datetime!(2027-03-04 10:15:30 UTC));
    }

    // trace: skema fisik §8 (KEPUTUSAN-107): DS-YYMMDD-XXXXXX, tanggal WIB
    #[test]
    fn request_number_uses_wib_date_and_the_32_character_alphabet() {
        let n = request_number(datetime!(2027-02-28 17:30:00 UTC), [0, 1, 31, 32, 255, 18]);
        assert_eq!(n, "DS-270301-01Z0ZJ");
        assert_eq!(n.len(), 16);
        assert!(n[10..].bytes().all(|b| ALPHABET.contains(&b)));
    }

    // trace: coding-standards §5.1 (batas panjang), DD A17.1 detail_enc opsional
    #[test]
    fn detail_is_optional_trimmed_bounded_and_free_of_control_characters() {
        assert_eq!(normalize_detail(None).unwrap(), None);
        assert_eq!(normalize_detail(Some("   ")).unwrap(), None);
        assert_eq!(
            normalize_detail(Some("  ubah alamat \n"))
                .unwrap()
                .as_deref(),
            Some("ubah alamat")
        );
        assert!(normalize_detail(Some(&"a".repeat(MAX_DETAIL_CHARS))).is_ok());
        assert_eq!(
            normalize_detail(Some(&"a".repeat(MAX_DETAIL_CHARS + 1)))
                .unwrap_err()
                .code,
            "too_long"
        );
        assert_eq!(
            normalize_detail(Some("a\u{0}b")).unwrap_err().code,
            "invalid_format"
        );
        assert!(normalize_detail(Some("baris1\r\nbaris2\ttab")).is_ok());
    }
}
