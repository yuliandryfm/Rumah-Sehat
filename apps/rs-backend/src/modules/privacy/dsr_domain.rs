//! Aturan murni permintaan hak subjek data (US-1602, US-1603): jenis, status, tabel transisi per pelaku, batas waktu
//! 3 x 24 jam dan tanda mendesak 12 jam, nomor permintaan, kode alasan penolakan, dan validasi keterangan serta
//! tanggapan. Tanpa I/O; waktu selalu dari `Clock` pemanggil (KEPUTUSAN-131).

use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

/// Batas penanganan 3 x 24 jam sejak permintaan (US-1603 AC1, AC4; `ck_data_subject_request_due_at`).
pub(super) const RESPONSE_WINDOW: Duration = Duration::hours(72);

/// Batas panjang keterangan pemohon (karakter). PRD tidak menetapkan batas (DD §0.2: ditetapkan validasi API);
/// angka teknis keputusan implementasi yang sama dengan teks tiket keluhan (KEPUTUSAN-563), bukan angka PRD.
pub(super) const MAX_DETAIL_CHARS: usize = 2000;

/// Sisa waktu yang membuat permintaan yang belum selesai ditandai mendesak (US-1603 AC2).
pub(super) const URGENT_WINDOW: Duration = Duration::hours(12);

/// Batas panjang tanggapan Petugas PDP (karakter). PRD tidak menetapkan batas; angka teknis keputusan implementasi
/// (bukan angka PRD): tanggapan tertulis dapat memuat rincian data yang diberikan atau alasan penolakan, jadi dua kali
/// batas keterangan pemohon.
pub(super) const MAX_RESPONSE_CHARS: usize = 4000;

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
    /// Admin Ruang Sehat bersub-peran Petugas PDP (US-1603; sub-peran ditegakkan kebijakan endpoint).
    PrivacyOfficer,
}

impl Actor {
    pub(super) const fn actor_type(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::PrivacyOfficer => "rs_admin",
        }
    }
}

/// Tabel transisi per pelaku (implementasi `TransitionRules`, ADR-008 butir 2): pasien hanya mengajukan
/// (`∅ → received`, US-1602 AC1); Petugas PDP mulai memproses (`received → in_progress`) lalu menyelesaikan atau
/// menolak (`in_progress → completed | rejected`, US-1603 AC3). Selesai dan Ditolak adalah status akhir.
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
                | (
                    Actor::PrivacyOfficer,
                    Some(RequestStatus::Received),
                    RequestStatus::InProgress
                )
                | (
                    Actor::PrivacyOfficer,
                    Some(RequestStatus::InProgress),
                    RequestStatus::Completed | RequestStatus::Rejected
                )
        )
    }
}

/// Batas waktu penanganan permintaan yang diajukan pada `created_at`.
pub(super) fn due_at(created_at: OffsetDateTime) -> OffsetDateTime {
    created_at + RESPONSE_WINDOW
}

impl RequestStatus {
    /// Diterima atau Diproses: masih berjalan menuju batas waktu.
    pub(super) const fn is_open(self) -> bool {
        matches!(self, Self::Received | Self::InProgress)
    }
}

/// Tanda batas waktu di antrean Petugas PDP (US-1603 AC1, AC2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Urgency {
    /// Belum selesai, sisa waktu lebih dari 12 jam.
    OnTrack,
    /// Belum selesai, sisa waktu 12 jam atau kurang (US-1603 AC2).
    Urgent,
    /// Belum selesai dan batas waktu sudah lewat.
    Overdue,
    /// Sudah Selesai atau Ditolak.
    Closed,
}

/// Tanda batas waktu permintaan berstatus `status` dengan batas `due_at` pada waktu `now`. Tepat di batas = lewat;
/// sisa tepat 12 jam = mendesak (sama dengan filter SQL antrean).
pub(super) fn urgency(
    status: RequestStatus,
    due_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Urgency {
    if !status.is_open() {
        Urgency::Closed
    } else if due_at <= now {
        Urgency::Overdue
    } else if due_at - now <= URGENT_WINDOW {
        Urgency::Urgent
    } else {
        Urgency::OnTrack
    }
}

/// Kode alasan penolakan (wajib di riwayat berstatus Ditolak, DD A17.2). PRD tidak menetapkan daftarnya: kategori
/// teknis usulan implementasi yang menunggu tinjauan Petugas PDP/legal; alasan lengkap selalu ditulis di tanggapan
/// kepada pasien (US-1603 AC3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum RejectionReason {
    /// Informasi dalam permintaan tidak cukup untuk ditindaklanjuti.
    InsufficientInformation,
    /// Permintaan sama dengan permintaan lain yang sedang atau sudah ditangani.
    DuplicateRequest,
    /// Data wajib disimpan menurut kewajiban hukum.
    LegalRetentionObligation,
    /// Pengecualian lain menurut peraturan perundang-undangan.
    LegalException,
    /// Alasan lain (dijelaskan di tanggapan).
    Other,
}

impl RejectionReason {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::InsufficientInformation => "insufficient_information",
            Self::DuplicateRequest => "duplicate_request",
            Self::LegalRetentionObligation => "legal_retention_obligation",
            Self::LegalException => "legal_exception",
            Self::Other => "other",
        }
    }
}

/// Hasil keputusan Petugas PDP atas permintaan yang sedang diproses (US-1603 AC3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    /// Selesai dipenuhi.
    Complete,
    /// Ditolak dengan kode alasan.
    Reject(RejectionReason),
}

impl Decision {
    pub(super) const fn status(self) -> RequestStatus {
        match self {
            Self::Complete => RequestStatus::Completed,
            Self::Reject(_) => RequestStatus::Rejected,
        }
    }

    pub(super) const fn reason_code(self) -> Option<&'static str> {
        match self {
            Self::Complete => None,
            Self::Reject(r) => Some(r.as_str()),
        }
    }
}

/// Jenis yang belum dapat dinyatakan Selesai: penghapusan terblokir sampai L-06 dan PT-24 terjawab (US-1605 AC3,
/// KEPUTUSAN-1703). Penolakan tetap boleh.
pub(super) const fn completion_blocked(t: DataSubjectRequestType) -> bool {
    matches!(t, DataSubjectRequestType::Erasure)
}

/// Jenis yang bila dinyatakan Selesai menerapkan "Pemrosesan dibatasi" pada akun pasien (US-1603 AC6): penundaan atau
/// pembatasan, dan keberatan.
pub(super) const fn applies_restriction(t: DataSubjectRequestType) -> bool {
    matches!(
        t,
        DataSubjectRequestType::Restriction | DataSubjectRequestType::Objection
    )
}

/// Alasan Petugas PDP mencabut "Pemrosesan dibatasi" (US-1603 AC6: atas permintaan pasien, atau setelah keberatan
/// diputuskan).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum RestrictionLiftReason {
    /// Pasien meminta pembatasan diakhiri.
    PatientRequest,
    /// Keberatan sudah diputuskan (hanya untuk permintaan keberatan).
    ObjectionDecided,
}

impl RestrictionLiftReason {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PatientRequest => "patient_request",
            Self::ObjectionDecided => "objection_decided",
        }
    }

    /// Alasan yang sah untuk permintaan berjenis `t`: "keberatan sudah diputuskan" hanya untuk keberatan.
    pub(super) const fn allowed_for(self, t: DataSubjectRequestType) -> bool {
        match self {
            Self::PatientRequest => applies_restriction(t),
            Self::ObjectionDecided => matches!(t, DataSubjectRequestType::Objection),
        }
    }
}

/// Tanggapan Petugas PDP (wajib): dipangkas; kosong ditolak; paling banyak [`MAX_RESPONSE_CHARS`] karakter; karakter
/// kendali selain baris baru dan tab ditolak. Galat tidak menyalin isi teks.
pub(super) fn normalize_response(raw: &str) -> Result<String, FieldError> {
    let text = raw.trim();
    if text.is_empty() {
        return Err(FieldError::new(
            "response",
            "required",
            "Tanggapan kepada pasien wajib diisi",
        ));
    }
    if text.chars().count() > MAX_RESPONSE_CHARS {
        return Err(FieldError::new(
            "response",
            "too_long",
            "Tanggapan paling banyak 4000 karakter",
        ));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t' && c != '\r')
    {
        return Err(FieldError::new(
            "response",
            "invalid_format",
            "Tanggapan memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(text.to_owned())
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

    // trace: US-1603 AC3 (Petugas PDP memproses lalu menyelesaikan atau menolak), ADR-008 butir 2
    #[test]
    fn privacy_officer_starts_then_completes_or_rejects_and_final_states_stay_final() {
        let r = RequestRules::new(Actor::PrivacyOfficer);
        assert!(r.allows(Some(RequestStatus::Received), RequestStatus::InProgress));
        assert!(r.allows(Some(RequestStatus::InProgress), RequestStatus::Completed));
        assert!(r.allows(Some(RequestStatus::InProgress), RequestStatus::Rejected));
        // Tidak melompati Diproses, tidak membuat permintaan, tidak membuka status akhir.
        assert!(!r.allows(None, RequestStatus::Received));
        assert!(!r.allows(Some(RequestStatus::Received), RequestStatus::Completed));
        assert!(!r.allows(Some(RequestStatus::Received), RequestStatus::Rejected));
        assert!(!r.allows(Some(RequestStatus::InProgress), RequestStatus::InProgress));
        for done in [RequestStatus::Completed, RequestStatus::Rejected] {
            for to in [
                RequestStatus::Received,
                RequestStatus::InProgress,
                RequestStatus::Completed,
                RequestStatus::Rejected,
            ] {
                assert!(!r.allows(Some(done), to), "{done:?} -> {to:?}");
            }
        }
        // Pasien tidak dapat mengubah status setelah mengajukan.
        let p = RequestRules::new(Actor::Patient);
        assert!(!p.allows(Some(RequestStatus::Received), RequestStatus::InProgress));
        assert_eq!(Actor::PrivacyOfficer.actor_type(), "rs_admin");
    }

    // trace: US-1603 AC1 (sisa waktu), AC2 (mendesak 12 jam)
    #[test]
    fn urgency_marks_twelve_hours_left_as_urgent_and_past_due_as_overdue() {
        let due = datetime!(2027-03-04 03:00:00 UTC);
        let open = RequestStatus::InProgress;
        assert_eq!(
            urgency(open, due, due - Duration::hours(13)),
            Urgency::OnTrack
        );
        assert_eq!(
            urgency(open, due, due - Duration::hours(12) - Duration::seconds(1)),
            Urgency::OnTrack
        );
        assert_eq!(
            urgency(open, due, due - Duration::hours(12)),
            Urgency::Urgent
        );
        assert_eq!(
            urgency(RequestStatus::Received, due, due - Duration::seconds(1)),
            Urgency::Urgent
        );
        assert_eq!(urgency(open, due, due), Urgency::Overdue);
        assert_eq!(
            urgency(open, due, due + Duration::days(1)),
            Urgency::Overdue
        );
        assert_eq!(
            urgency(RequestStatus::Completed, due, due + Duration::days(1)),
            Urgency::Closed
        );
        assert_eq!(
            urgency(RequestStatus::Rejected, due, due - Duration::hours(1)),
            Urgency::Closed
        );
    }

    // trace: US-1603 AC3 (alasan penolakan), DD A17.2 (kode alasan wajib untuk Ditolak), US-1605 AC3 (terblokir)
    #[test]
    fn decisions_carry_status_and_reason_and_erasure_cannot_be_completed() {
        assert_eq!(Decision::Complete.status(), RequestStatus::Completed);
        assert_eq!(Decision::Complete.reason_code(), None);
        let d = Decision::Reject(RejectionReason::DuplicateRequest);
        assert_eq!(d.status(), RequestStatus::Rejected);
        assert_eq!(d.reason_code(), Some("duplicate_request"));
        for r in [
            RejectionReason::InsufficientInformation,
            RejectionReason::DuplicateRequest,
            RejectionReason::LegalRetentionObligation,
            RejectionReason::LegalException,
            RejectionReason::Other,
        ] {
            // CHECK ck_dsr_status_event_reason_code: ^[a-z][a-z0-9_]{0,63}$
            let c = r.as_str();
            assert!(
                c.len() <= 64 && c.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
                "{c}"
            );
        }
        assert!(completion_blocked(DataSubjectRequestType::Erasure));
        assert!(!completion_blocked(DataSubjectRequestType::Rectification));
        assert!(!completion_blocked(DataSubjectRequestType::Information));
    }

    // trace: US-1603 AC6 (pembatasan dan keberatan membatasi pemrosesan; alasan pencabutan per jenis)
    #[test]
    fn only_restriction_and_objection_restrict_and_objection_decided_fits_objections_only() {
        use DataSubjectRequestType as T;
        let all = [
            T::Information,
            T::AccessCopy,
            T::Rectification,
            T::Erasure,
            T::Restriction,
            T::Objection,
            T::Portability,
        ];
        for t in all {
            let restricts = matches!(t, T::Restriction | T::Objection);
            assert_eq!(applies_restriction(t), restricts, "{t:?}");
            assert_eq!(
                RestrictionLiftReason::PatientRequest.allowed_for(t),
                restricts,
                "{t:?}"
            );
            assert_eq!(
                RestrictionLiftReason::ObjectionDecided.allowed_for(t),
                t == T::Objection,
                "{t:?}"
            );
        }
        assert_eq!(
            RestrictionLiftReason::PatientRequest.as_str(),
            "patient_request"
        );
        assert_eq!(
            RestrictionLiftReason::ObjectionDecided.as_str(),
            "objection_decided"
        );
    }

    // trace: US-1603 AC3, AC7 (tanggapan tertulis wajib), coding-standards §5.1
    #[test]
    fn response_is_required_trimmed_bounded_and_free_of_control_characters() {
        assert_eq!(normalize_response("   ").unwrap_err().code, "required");
        assert_eq!(
            normalize_response("  Data sudah diperbaiki. \n").unwrap(),
            "Data sudah diperbaiki."
        );
        assert!(normalize_response(&"a".repeat(MAX_RESPONSE_CHARS)).is_ok());
        assert_eq!(
            normalize_response(&"a".repeat(MAX_RESPONSE_CHARS + 1))
                .unwrap_err()
                .code,
            "too_long"
        );
        assert_eq!(
            normalize_response("a\u{7}b").unwrap_err().code,
            "invalid_format"
        );
        assert!(normalize_response("baris1\r\nbaris2\ttab").is_ok());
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
