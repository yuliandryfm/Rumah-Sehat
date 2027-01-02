//! Aturan murni klaim refund pasien (US-807; DD A14.6-A14.8; PRD §3.5 RF-07, §3.7 PB-05 dan PB-15, AB-33, AB-36). Tanpa
//! I/O.
//!
//! Cakupan bagian 1: pasien mengajukan klaim RF-07 ("layanan gagal karena gangguan platform Ruang Sehat") untuk pendaftaran
//! klinik/lab yang sudah dibayar. Kasus RF-06/RF-17 (home visit) dan RF-07/RF-10/RF-16 produk menunggu modulnya.
//!
//! Bagian 2: keputusan admin Ruang Sehat (`submitted -> approved | rejected`, sekali, AB-36), wewenang per klaim
//! ([`may_decide`]: sebelum batas keputusan PB-05 Layanan Pelanggan, sesudahnya hanya Super Admin; AB-33, wireframe C03),
//! dan keterangan penolakan wajib ([`normalize_rejection_note`], US-807 AC4).

use crate::modules::platform::api::WorkdayEntry;
use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Duration, OffsetDateTime, Time, UtcOffset};

/// Batas panjang alasan klaim (karakter). PRD tidak menetapkan batas (DD §0.2: ditetapkan validasi API); angka teknis
/// yang sama dengan teks tiket keluhan (KEPUTUSAN-563), bukan angka PRD.
pub(super) const MAX_DESCRIPTION_CHARS: usize = 2000;

/// Batas pencarian kalender hari kerja ke depan (hari). PB-05 bawaan 3 hari kerja (PRD §3.7); 60 hari kalender cukup
/// untuk libur panjang. Kalender yang tidak mencakup batasnya = batas tidak dapat dihitung (tanpa menebak).
pub(super) const WORKDAY_LOOKAHEAD_DAYS: i64 = 60;

/// Zona WIB (UTC+7): "hari kerja ... berakhir pukul 23.59 WIB pada hari kerja ke-N setelah hari kejadian" (PRD §3.7,
/// UP-37).
pub(super) const WIB: UtcOffset = match UtcOffset::from_hms(7, 0, 0) {
    Ok(o) => o,
    Err(_) => UtcOffset::UTC,
};

/// Kasus klaim (CHECK `ck_claim_claim_case`; PRD §3.5).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum ClaimCase {
    /// RF-06: tenaga kesehatan home visit tidak datang (belum didukung).
    #[serde(rename = "rf_06")]
    Rf06,
    /// RF-07: layanan gagal karena gangguan platform Ruang Sehat.
    #[serde(rename = "rf_07")]
    Rf07,
    /// RF-10: barang rusak, tidak sesuai, atau kurang (belum didukung).
    #[serde(rename = "rf_10")]
    Rf10,
    /// RF-16: barang tidak sampai (belum didukung).
    #[serde(rename = "rf_16")]
    Rf16,
    /// RF-17: keberatan atas status "Pasien tidak hadir" home visit (belum didukung).
    #[serde(rename = "rf_17")]
    Rf17,
}

impl ClaimCase {
    pub(super) const ALL: [Self; 5] = [Self::Rf06, Self::Rf07, Self::Rf10, Self::Rf16, Self::Rf17];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Rf06 => "rf_06",
            Self::Rf07 => "rf_07",
            Self::Rf10 => "rf_10",
            Self::Rf16 => "rf_16",
            Self::Rf17 => "rf_17",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == v)
    }

    /// Foto bukti wajib minimal satu saat pengajuan: hanya RF-10 barang rusak, tidak sesuai, atau kurang (US-807 AC1,
    /// US-705 AC2, DD A14.9). Kasus lain boleh tanpa foto.
    pub(super) const fn requires_photo(self) -> bool {
        matches!(self, Self::Rf10)
    }
}

/// Status klaim (DD §3.6 "Klaim": Diajukan, Disetujui, Ditolak).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClaimStatus {
    /// Diajukan.
    Submitted,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl ClaimStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        [Self::Submitted, Self::Approved, Self::Rejected]
            .into_iter()
            .find(|s| s.as_str() == v)
    }
}

/// Pelaku transisi klaim (`claim_status_event.actor_type`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Actor {
    /// Pasien pengaju.
    Patient,
    /// Layanan Pelanggan atau Super Admin Ruang Sehat (US-807 AC3-AC5).
    Admin,
}

impl Actor {
    pub(super) const fn actor_type(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::Admin => "rs_admin",
        }
    }
}

/// Tabel transisi klaim per pelaku (ADR-008 butir 2): pasien hanya mengajukan (`∅ → submitted`); admin Ruang Sehat hanya
/// memutuskan (`submitted → approved | rejected`, keduanya akhir). Ditegakkan juga CHECK `ck_claim_status_event_shape` dan
/// trigger rantai versi `tg_claim_status_event_chain`.
pub(super) struct ClaimRules {
    actor: Actor,
}

impl ClaimRules {
    pub(super) const fn new(actor: Actor) -> Self {
        Self { actor }
    }
}

impl TransitionRules<ClaimStatus> for ClaimRules {
    fn allows(&self, from: Option<ClaimStatus>, to: ClaimStatus) -> bool {
        matches!(
            (self.actor, from, to),
            (Actor::Patient, None, ClaimStatus::Submitted)
                | (
                    Actor::Admin,
                    Some(ClaimStatus::Submitted),
                    ClaimStatus::Approved | ClaimStatus::Rejected
                )
        )
    }
}

/// Keputusan admin atas klaim (US-807 AC3, AC4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum Decision {
    /// Setujui: refund dibuat sesuai matriks dan kewajiban per pihak (AC3).
    Approve,
    /// Tolak dengan alasan (AC4).
    Reject,
}

impl Decision {
    pub(super) const fn status(self) -> ClaimStatus {
        match self {
            Self::Approve => ClaimStatus::Approved,
            Self::Reject => ClaimStatus::Rejected,
        }
    }
}

/// Klaim tereskalasi (AB-33, US-807 AC5): sudah ditandai job eskalasi, atau jam server sudah melewati batas keputusan
/// PB-05 (inklusif 23.59.59 WIB) walau job belum berjalan. Wewenang keputusan tidak bergantung pada jadwal job.
pub(super) fn is_escalated(
    now: OffsetDateTime,
    decision_due_at: OffsetDateTime,
    escalation_recorded: bool,
) -> bool {
    escalation_recorded || now > decision_due_at
}

/// Wewenang memutuskan klaim (US-807 AC3 "Layanan Pelanggan (atau Super Admin untuk klaim tereskalasi)", AB-33,
/// wireframe C03 "klaim lewat PB-05 ... hanya dapat diputuskan Super Admin"): sebelum eskalasi Layanan Pelanggan,
/// sesudahnya hanya Super Admin. Akun yang memegang keduanya memenuhi keduanya.
pub(super) const fn may_decide(escalated: bool, customer_service: bool, super_admin: bool) -> bool {
    if escalated {
        super_admin
    } else {
        customer_service
    }
}

/// Batas panjang keterangan penolakan klaim (karakter). Angka teknis sama dengan alasan klaim pasien, bukan angka PRD.
pub(super) const MAX_REJECTION_NOTE_CHARS: usize = MAX_DESCRIPTION_CHARS;

/// Keterangan penolakan (US-807 AC4 "pasien diberi tahu alasannya"; DD A14.7 `note_enc` wajib): wajib, dipangkas, paling
/// banyak [`MAX_REJECTION_NOTE_CHARS`] karakter, tanpa karakter kendali selain baris baru dan tab.
pub(super) fn normalize_rejection_note(raw: &str) -> Result<String, FieldError> {
    const FIELD: &str = "note";
    let text = raw.trim();
    if text.is_empty() {
        return Err(FieldError::new(
            FIELD,
            "required",
            "Keterangan penolakan wajib diisi",
        ));
    }
    if text.chars().count() > MAX_REJECTION_NOTE_CHARS {
        return Err(FieldError::new(
            FIELD,
            "too_long",
            "Keterangan penolakan terlalu panjang (paling banyak 2000 karakter)",
        ));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(FieldError::new(
            FIELD,
            "invalid_format",
            "Keterangan penolakan memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(text.to_string())
}

/// Alasan klaim: wajib, dipangkas, paling banyak [`MAX_DESCRIPTION_CHARS`] karakter, tanpa karakter kendali selain baris
/// baru dan tab.
pub(super) fn normalize_description(raw: &str) -> Result<String, FieldError> {
    const FIELD: &str = "description";
    let text = raw.trim();
    if text.is_empty() {
        return Err(FieldError::new(
            FIELD,
            "required",
            "Alasan klaim wajib diisi",
        ));
    }
    if text.chars().count() > MAX_DESCRIPTION_CHARS {
        return Err(FieldError::new(
            FIELD,
            "too_long",
            "Alasan klaim terlalu panjang (paling banyak 2000 karakter)",
        ));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(FieldError::new(
            FIELD,
            "invalid_format",
            "Alasan klaim memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(text.to_string())
}

/// Status pendaftaran klinik/lab yang boleh diklaim RF-07: layanan sudah dibayar dan belum berujung refund lain
/// (Terkonfirmasi sesudah jadwal mulai, Check-in, Selesai, Pasien tidak hadir). Dibatalkan pasien/rekanan/sistem sudah
/// punya jalur refund sendiri (RF-01/RF-02, RF-05, RF-18); Menunggu pembayaran dan Kedaluwarsa belum dibayar. Daftar ini
/// usulan keputusan (PRD tidak menyebut status yang boleh diklaim RF-07).
const RF07_REGISTRATION_STATUSES: [&str; 4] =
    ["confirmed", "checked_in", "completed", "patient_no_show"];

/// Jenis pesanan yang didukung bagian 1 (RF-07 layanan terjadwal).
const RF07_ORDER_KINDS: [&str; 2] = ["clinic_registration", "lab_registration"];

/// Alasan pesanan tidak dapat diklaim (dipetakan ke `3237` untuk pasien; rinciannya hanya untuk test dan penanda).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Unavailable {
    /// Jenis pesanan atau kasus belum didukung.
    NotSupported,
    /// Status pesanan tidak mengizinkan klaim.
    Status,
    /// Jadwal belum mulai.
    NotStarted,
    /// Batas pengajuan PB-15 setelah jadwal berakhir sudah lewat.
    WindowElapsed,
}

/// Batas pengajuan klaim RF-07 pendaftaran klinik/lab (US-807 AC1): pesanan jenis dan status yang didukung, waktu `now`
/// sudah mencapai jadwal mulai, dan belum lewat `scheduled_end_at + pb15`. Hasilnya batas akhir pengajuan (inklusif).
/// Pembayaran dan refund diperiksa pemanggil dari tabel modul ini.
pub(super) fn rf07_deadline(
    order_kind: &str,
    status: &str,
    scheduled: Option<(OffsetDateTime, OffsetDateTime)>,
    pb15: Duration,
    now: OffsetDateTime,
) -> Result<OffsetDateTime, Unavailable> {
    if !RF07_ORDER_KINDS.contains(&order_kind) {
        return Err(Unavailable::NotSupported);
    }
    let Some((start, end)) = scheduled else {
        return Err(Unavailable::NotSupported);
    };
    if !RF07_REGISTRATION_STATUSES.contains(&status) {
        return Err(Unavailable::Status);
    }
    if now < start {
        return Err(Unavailable::NotStarted);
    }
    let deadline = end + pb15;
    if now > deadline {
        return Err(Unavailable::WindowElapsed);
    }
    Ok(deadline)
}

/// Batas keputusan PB-05 (US-807 AC1, AB-33): pukul 23.59.59 WIB pada hari kerja ke-`workdays` setelah tanggal pengajuan
/// (WIB), hari libur tidak dihitung (PRD §3.7, UP-37). `entries` = baris kalender mulai hari sesudah pengajuan, urut
/// tanggal. Tanggal yang tidak tercatat di kalender sebelum hari kerja ke-N tercapai = `None` (tidak menebak hari kerja
/// mingguan, KEPUTUSAN-58).
pub(super) fn decision_due_at(
    submitted_at: OffsetDateTime,
    workdays: i64,
    entries: &[WorkdayEntry],
) -> Option<OffsetDateTime> {
    if workdays < 1 {
        return None;
    }
    let mut expected = submitted_at.to_offset(WIB).date().next_day()?;
    let mut counted = 0_i64;
    for e in entries {
        if e.date != expected {
            return None;
        }
        if e.is_workday {
            counted += 1;
            if counted == workdays {
                let end = Time::from_hms(23, 59, 59).ok()?;
                return Some(e.date.with_time(end).assume_offset(WIB));
            }
        }
        expected = expected.next_day()?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    fn day(d: time::Date, is_workday: bool) -> WorkdayEntry {
        WorkdayEntry {
            date: d,
            is_workday,
        }
    }

    // trace: US-807 AC1 (foto wajib untuk RF-10), DD A14.9
    #[test]
    fn only_rf10_requires_a_photo() {
        for c in ClaimCase::ALL {
            assert_eq!(c.requires_photo(), c == ClaimCase::Rf10, "{c:?}");
        }
    }

    // trace: US-807 AC1 (kasus klaim), DD A14.6 (CHECK ck_claim_claim_case)
    #[test]
    fn claim_cases_round_trip_and_reject_unknown() {
        for c in ClaimCase::ALL {
            assert_eq!(ClaimCase::parse(c.as_str()), Some(c));
        }
        for c in ClaimCase::ALL {
            // Kontrak JSON sama dengan kode database (`rf_07`, bukan `rf07`).
            assert_eq!(serde_json::to_value(c).unwrap(), c.as_str());
        }
        assert_eq!(ClaimCase::parse("rf_01"), None);
        assert_eq!(ClaimCase::parse("RF_07"), None);
        for s in [
            ClaimStatus::Submitted,
            ClaimStatus::Approved,
            ClaimStatus::Rejected,
        ] {
            assert_eq!(ClaimStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(ClaimStatus::parse("escalated"), None);
    }

    // trace: US-807 AC1 (klaim berstatus Diajukan), AC2 (tidak dapat diajukan ulang), ADR-008 butir 2
    #[test]
    fn patient_only_submits_and_never_decides() {
        let r = ClaimRules::new(Actor::Patient);
        assert!(r.allows(None, ClaimStatus::Submitted));
        assert!(!r.allows(None, ClaimStatus::Approved));
        assert!(!r.allows(Some(ClaimStatus::Submitted), ClaimStatus::Submitted));
        assert!(!r.allows(Some(ClaimStatus::Submitted), ClaimStatus::Approved));
        assert!(!r.allows(Some(ClaimStatus::Rejected), ClaimStatus::Submitted));
        assert_eq!(Actor::Patient.actor_type(), "patient");
    }

    // trace: US-807 AC3, AC4 (admin memutuskan klaim Diajukan; keputusan final), ADR-008 butir 2
    #[test]
    fn admin_only_decides_submitted_claims_once() {
        let r = ClaimRules::new(Actor::Admin);
        assert!(r.allows(Some(ClaimStatus::Submitted), ClaimStatus::Approved));
        assert!(r.allows(Some(ClaimStatus::Submitted), ClaimStatus::Rejected));
        assert!(!r.allows(None, ClaimStatus::Submitted));
        assert!(!r.allows(None, ClaimStatus::Approved));
        for from in [ClaimStatus::Approved, ClaimStatus::Rejected] {
            for to in [
                ClaimStatus::Submitted,
                ClaimStatus::Approved,
                ClaimStatus::Rejected,
            ] {
                assert!(!r.allows(Some(from), to), "{from:?} -> {to:?}");
            }
        }
        assert_eq!(Actor::Admin.actor_type(), "rs_admin");
        assert_eq!(Decision::Approve.status(), ClaimStatus::Approved);
        assert_eq!(Decision::Reject.status(), ClaimStatus::Rejected);
    }

    // trace: US-807 AC3 (Layanan Pelanggan; Super Admin untuk klaim tereskalasi), AC5, AB-33 (PB-05 habis = eskalasi)
    #[test]
    fn escalation_moves_the_decision_from_customer_service_to_super_admin() {
        let due = datetime!(2027-03-11 23:59:59 +07:00);
        assert!(!is_escalated(due, due, false));
        assert!(is_escalated(due + Duration::seconds(1), due, false));
        assert!(is_escalated(due - Duration::days(1), due, true));
        // (tereskalasi, Layanan Pelanggan, Super Admin) -> boleh.
        assert!(may_decide(false, true, false));
        assert!(!may_decide(false, false, true));
        assert!(may_decide(true, false, true));
        assert!(!may_decide(true, true, false));
        assert!(may_decide(true, true, true) && may_decide(false, true, true));
        assert!(!may_decide(false, false, false) && !may_decide(true, false, false));
    }

    // trace: US-807 AC4 (penolakan tanpa alasan tidak dapat disimpan), DD A14.7
    #[test]
    fn rejection_note_is_required_trimmed_and_bounded() {
        assert_eq!(
            normalize_rejection_note("  Jadwal berjalan normal \n").unwrap(),
            "Jadwal berjalan normal"
        );
        assert_eq!(
            normalize_rejection_note(" \t ").unwrap_err().code,
            "required"
        );
        assert_eq!(
            normalize_rejection_note(&"a".repeat(MAX_REJECTION_NOTE_CHARS + 1))
                .unwrap_err()
                .code,
            "too_long"
        );
        assert_eq!(
            normalize_rejection_note("a\u{7}b").unwrap_err().code,
            "invalid_format"
        );
    }

    // trace: US-807 AC1 (alasan wajib), DD §0.2
    #[test]
    fn description_is_required_trimmed_and_bounded() {
        assert_eq!(
            normalize_description("  Aplikasi galat saat check-in \n").unwrap(),
            "Aplikasi galat saat check-in"
        );
        assert_eq!(normalize_description("   ").unwrap_err().code, "required");
        let long = "a".repeat(MAX_DESCRIPTION_CHARS + 1);
        assert_eq!(normalize_description(&long).unwrap_err().code, "too_long");
        assert!(normalize_description(&"é".repeat(MAX_DESCRIPTION_CHARS)).is_ok());
        assert_eq!(
            normalize_description("a\u{0}b").unwrap_err().code,
            "invalid_format"
        );
        assert!(normalize_description("baris\nkedua\tdengan tab").is_ok());
    }

    // trace: US-807 AC1 (batas pengajuan PB-15 setelah jadwal berakhir; di luar batas tombol klaim tidak tersedia)
    #[test]
    fn rf07_window_runs_from_schedule_start_to_pb15_after_the_end() {
        let start = datetime!(2027-03-01 02:00:00 UTC);
        let end = datetime!(2027-03-01 02:30:00 UTC);
        let pb15 = Duration::hours(48);
        let sched = Some((start, end));
        let kind = "clinic_registration";
        assert_eq!(
            rf07_deadline(kind, "confirmed", sched, pb15, start - Duration::seconds(1)),
            Err(Unavailable::NotStarted)
        );
        assert_eq!(
            rf07_deadline(kind, "confirmed", sched, pb15, start),
            Ok(end + pb15)
        );
        for status in ["checked_in", "completed", "patient_no_show"] {
            assert_eq!(
                rf07_deadline("lab_registration", status, sched, pb15, end + pb15),
                Ok(end + pb15)
            );
        }
        assert_eq!(
            rf07_deadline(
                kind,
                "completed",
                sched,
                pb15,
                end + pb15 + Duration::seconds(1)
            ),
            Err(Unavailable::WindowElapsed)
        );
    }

    // trace: US-807 AC1 (hanya layanan yang sudah dibayar dan belum berujung refund lain), PRD §3.6
    #[test]
    fn rf07_refuses_unpaid_cancelled_and_unsupported_orders() {
        let start = datetime!(2027-03-01 02:00:00 UTC);
        let sched = Some((start, start + Duration::minutes(30)));
        let pb15 = Duration::hours(48);
        let now = start + Duration::hours(1);
        for status in [
            "awaiting_payment",
            "expired",
            "cancelled_by_patient",
            "cancelled_by_partner",
            "cancelled_by_system",
        ] {
            assert_eq!(
                rf07_deadline("clinic_registration", status, sched, pb15, now),
                Err(Unavailable::Status),
                "{status}"
            );
        }
        for kind in ["consultation", "home_visit", "product"] {
            assert_eq!(
                rf07_deadline(kind, "completed", sched, pb15, now),
                Err(Unavailable::NotSupported),
                "{kind}"
            );
        }
        assert_eq!(
            rf07_deadline("clinic_registration", "completed", None, pb15, now),
            Err(Unavailable::NotSupported)
        );
    }

    // trace: US-807 AC1 (batas keputusan PB-05 hari kerja), PRD §3.7 (23.59 WIB hari kerja ke-N, libur tidak dihitung)
    #[test]
    fn decision_due_counts_listed_workdays_after_the_submission_day_in_wib() {
        // Diajukan Jumat 2027-03-05 20:00 WIB (13:00 UTC); Sabtu-Minggu libur, Senin libur nasional.
        let at = datetime!(2027-03-05 13:00:00 UTC);
        let cal = [
            day(date!(2027 - 03 - 06), false),
            day(date!(2027 - 03 - 07), false),
            day(date!(2027 - 03 - 08), false),
            day(date!(2027 - 03 - 09), true),
            day(date!(2027 - 03 - 10), true),
            day(date!(2027 - 03 - 11), true),
        ];
        assert_eq!(
            decision_due_at(at, 3, &cal),
            Some(datetime!(2027-03-11 23:59:59 +07:00))
        );
        assert_eq!(
            decision_due_at(at, 1, &cal),
            Some(datetime!(2027-03-09 23:59:59 +07:00))
        );
        // Pukul 23.30 WIB Kamis (16:30 UTC) masih hari Kamis; 00.30 WIB Jumat (17:30 UTC Kamis) sudah hari Jumat.
        let thu = [
            day(date!(2027 - 03 - 05), true),
            day(date!(2027 - 03 - 06), true),
        ];
        assert_eq!(
            decision_due_at(datetime!(2027-03-04 16:30:00 UTC), 1, &thu),
            Some(datetime!(2027-03-05 23:59:59 +07:00))
        );
        assert_eq!(
            decision_due_at(datetime!(2027-03-04 17:30:00 UTC), 1, &thu[1..]),
            Some(datetime!(2027-03-06 23:59:59 +07:00))
        );
    }

    // trace: KEPUTUSAN-58 (tanpa asumsi hari kerja mingguan): kalender kosong atau berlubang = batas tidak dihitung
    #[test]
    fn decision_due_is_unknown_when_the_calendar_is_missing_or_has_gaps() {
        let at = datetime!(2027-03-05 01:00:00 UTC);
        assert_eq!(decision_due_at(at, 3, &[]), None);
        let short = [
            day(date!(2027 - 03 - 06), true),
            day(date!(2027 - 03 - 07), true),
        ];
        assert_eq!(decision_due_at(at, 3, &short), None);
        let gap = [
            day(date!(2027 - 03 - 06), true),
            day(date!(2027 - 03 - 08), true),
            day(date!(2027 - 03 - 09), true),
        ];
        assert_eq!(decision_due_at(at, 2, &gap), None);
        assert_eq!(decision_due_at(at, 0, &short), None);
        // Kalender yang dimulai bukan dari hari sesudah pengajuan juga tidak dipakai.
        let late = [day(date!(2027 - 03 - 07), true)];
        assert_eq!(decision_due_at(at, 1, &late), None);
    }
}
