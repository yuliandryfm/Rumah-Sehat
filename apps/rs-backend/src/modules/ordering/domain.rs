//! Aturan murni pemesanan pendaftaran klinik/lab (US-402): jenis dan status pesanan (DD §0.9), tabel transisi PRD §3.6
//! untuk pelaku pasien, nomor pesanan dan kode check-in (skema fisik §8, KEPUTUSAN-107), dan validasi masukan. Tanpa
//! I/O; waktu dari `Clock` pemanggil (KEPUTUSAN-131).

use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Date, OffsetDateTime, UtcOffset};

/// Percobaan membangkitkan ulang nomor yang bentrok (skema fisik §8: paling banyak 5 kali).
pub(super) const NUMBER_ATTEMPTS: usize = 5;

/// Batas atas Rupiah yang diterima (sama dengan batas harga katalog, CHECK `ck_order_price_quote_amounts`).
pub(super) const PRICE_MAX_IDR: i64 = 999_999_999_999;

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Jenis pesanan pendaftaran (DD A8.1 `order_kind`), dari jenis rekanan pilihan layanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegistrationKind {
    /// Pendaftaran klinik.
    Clinic,
    /// Pendaftaran lab.
    Lab,
}

impl RegistrationKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Clinic => "clinic_registration",
            Self::Lab => "lab_registration",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        match v {
            "clinic_registration" => Some(Self::Clinic),
            "lab_registration" => Some(Self::Lab),
            _ => None,
        }
    }
}

/// Status pesanan pendaftaran klinik/lab (DD §0.9; PRD §3.6 transisi bersama + "Pendaftaran klinik dan lab").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderStatus {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Terkonfirmasi.
    Confirmed,
    /// Kedaluwarsa.
    Expired,
    /// Dibatalkan pasien.
    CancelledByPatient,
    /// Dibatalkan rekanan.
    CancelledByPartner,
    /// Dibatalkan sistem.
    CancelledBySystem,
    /// Check-in.
    CheckedIn,
    /// Pasien tidak hadir.
    PatientNoShow,
    /// Selesai.
    Completed,
}

/// Status "Berlangsung" pesanan konsultasi (seed `order_status_transition`, migrasi 20261224610000); bukan bagian
/// dari [`OrderStatus`] karena hanya jenis konsultasi yang memilikinya.
pub(super) const CONSULTATION_IN_PROGRESS: &str = "in_progress";

impl OrderStatus {
    pub(super) const ALL: [Self; 9] = [
        Self::AwaitingPayment,
        Self::Confirmed,
        Self::Expired,
        Self::CancelledByPatient,
        Self::CancelledByPartner,
        Self::CancelledBySystem,
        Self::CheckedIn,
        Self::PatientNoShow,
        Self::Completed,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::Confirmed => "confirmed",
            Self::Expired => "expired",
            Self::CancelledByPatient => "cancelled_by_patient",
            Self::CancelledByPartner => "cancelled_by_partner",
            Self::CancelledBySystem => "cancelled_by_system",
            Self::CheckedIn => "checked_in",
            Self::PatientNoShow => "patient_no_show",
            Self::Completed => "completed",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == v)
    }

    /// Kode check-in hanya berlaku untuk pendaftaran "Terkonfirmasi" (US-403 AC1, AC3; US-404 AC4).
    pub(super) const fn check_in_code_valid(self) -> bool {
        matches!(self, Self::Confirmed)
    }

    /// Pesanan terjadwal yang sudah dibayar dan belum selesai (US-109 AC2): "Terkonfirmasi" (hanya dari pembayaran
    /// yang ter-capture, KEPUTUSAN-1801) atau "Check-in". Status akhir dan "Menunggu pembayaran" tidak termasuk.
    pub(super) const fn is_paid_and_open(self) -> bool {
        matches!(self, Self::Confirmed | Self::CheckedIn)
    }

    /// Kode status [`Self::is_paid_and_open`] untuk filter SQL, ditambah "Berlangsung" milik pesanan konsultasi
    /// (`in_progress`, KEPUTUSAN-2660): sesi konsultasi yang sudah dibayar dan sedang berjalan belum selesai, sehingga
    /// ikut menahan penghapusan anggota keluarga (US-109 AC2). Pesanan konsultasi "Terkonfirmasi" sudah tercakup
    /// karena kueri tidak membedakan jenis pesanan.
    pub(super) fn paid_and_open_codes() -> Vec<String> {
        Self::ALL
            .into_iter()
            .filter(|s| s.is_paid_and_open())
            .map(|s| s.as_str().to_string())
            .chain(std::iter::once(CONSULTATION_IN_PROGRESS.to_string()))
            .collect()
    }
}

/// Pelaku pasien pada pesanan pendaftaran: hanya membuat pesanan (versi 1 "Menunggu pembayaran"). Pembatalan pasien
/// (US-805) belum dibangun.
pub(super) struct PatientCreates;

impl TransitionRules<OrderStatus> for PatientCreates {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!((from, to), (None, OrderStatus::AwaitingPayment))
    }
}

/// Tanggal WIB (UTC+7) untuk bagian `YYMMDD` (skema fisik §8, ADR-017).
fn wib_date(at: OffsetDateTime) -> Date {
    at.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC))
        .date()
}

fn push_random(s: &mut String, random: &[u8]) {
    for b in random {
        // `b & 31` selalu < 32; 256 habis dibagi 32 sehingga tidak bias.
        s.push(
            ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
}

/// Nomor pesanan `RS-YYMMDD-XXXXXX` (skema fisik §8, KEPUTUSAN-107).
pub(super) fn order_number(at: OffsetDateTime, random: [u8; 6]) -> String {
    let d = wib_date(at);
    let mut s = format!(
        "RS-{:02}{:02}{:02}-",
        d.year().rem_euclid(100),
        u8::from(d.month()),
        d.day()
    );
    push_random(&mut s, &random);
    s
}

/// Kode check-in 8 karakter tanpa tanggal (skema fisik §8; ditampilkan `XXXX-XXXX`).
pub(super) fn check_in_code(random: [u8; 8]) -> String {
    let mut s = String::with_capacity(8);
    push_random(&mut s, &random);
    s
}

/// ID di sistem rekanan: karakter aman path, 1..64 (sama dengan CHECK A7.4/A10.1).
pub(super) fn valid_external_id(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// Isian pesanan yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RegistrationRequest {
    pub(super) care_recipient_id: foundation::Uuid,
    pub(super) offer_id: foundation::Uuid,
    pub(super) slot_external_id: String,
    pub(super) quoted_price_idr: i64,
}

/// Validasi isian (KU-01). ID yang bukan UUID ditolak di lapisan DTO.
pub(super) fn validate(
    care_recipient_id: foundation::Uuid,
    offer_id: foundation::Uuid,
    slot_external_id: &str,
    quoted_price_idr: i64,
) -> Result<RegistrationRequest, Vec<FieldError>> {
    let mut errors = Vec::new();
    if !valid_external_id(slot_external_id) {
        errors.push(FieldError::new(
            "slot_id",
            "invalid_format",
            "ID jadwal tidak valid",
        ));
    }
    if !(0..=PRICE_MAX_IDR).contains(&quoted_price_idr) {
        errors.push(FieldError::new(
            "quoted_price_idr",
            "out_of_range",
            "Harga tidak valid",
        ));
    }
    if errors.is_empty() {
        Ok(RegistrationRequest {
            care_recipient_id,
            offer_id,
            slot_external_id: slot_external_id.to_string(),
            quoted_price_idr,
        })
    } else {
        Err(errors)
    }
}

/// Satu lingkup pengingat jadwal PB-08 (`reminder_1`, `reminder_2`; DD A6.3) dengan nilai yang berlaku.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReminderSlot {
    /// Lingkup PB-08 (kolom `order_reminder.reminder_key`).
    pub(super) key: &'static str,
    /// Jarak pengingat sebelum jadwal mulai.
    pub(super) lead: time::Duration,
    /// Baris `business_parameter` yang dipakai (DD §0.8 butir 4).
    pub(super) parameter_id: foundation::Uuid,
}

/// Keputusan untuk satu lingkup pengingat yang jatuh tempo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ReminderDecision {
    pub(super) slot: ReminderSlot,
    /// Waktu pengingat = jadwal mulai dikurangi `slot.lead`.
    pub(super) due_at: OffsetDateTime,
    /// `true` = dikirim; `false` = dilewati (pengingat lain yang lebih dekat ke jadwal dikirim sekarang).
    pub(super) send: bool,
}

/// US-1002: pengingat jadwal untuk satu pesanan "Terkonfirmasi" pada `now`. Pemanggil sudah memastikan status masih
/// "Terkonfirmasi" (AC3: layanan dibatalkan tidak diingatkan).
///
/// Satu lingkup jatuh tempo bila waktunya (`start - lead`) sudah tiba (`<= now`), jadwal belum mulai (`now < start`),
/// lingkup itu belum pernah diputuskan (`recorded`), dan waktunya **tidak** lebih awal dari saat pesanan terkonfirmasi
/// (AC2: pengingat yang waktunya sudah lewat saat pemesanan dikonfirmasi tidak dikirim). Bila beberapa lingkup jatuh
/// tempo sekaligus (pekerja tertunda), hanya yang paling dekat ke jadwal yang dikirim; sisanya dilewati supaya pasien
/// tidak menerima dua pengingat bersamaan dan pengingat lama tidak menyusul belakangan.
pub(super) fn plan_reminders(
    start: OffsetDateTime,
    confirmed_at: OffsetDateTime,
    now: OffsetDateTime,
    slots: &[ReminderSlot],
    recorded: &[String],
) -> Vec<ReminderDecision> {
    if now >= start {
        return Vec::new();
    }
    let mut due: Vec<(OffsetDateTime, ReminderSlot)> = slots
        .iter()
        .filter(|s| !recorded.iter().any(|r| r == s.key))
        .filter_map(|s| start.checked_sub(s.lead).map(|at| (at, *s)))
        .filter(|(at, _)| *at >= confirmed_at && *at <= now)
        .collect();
    due.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.key.cmp(b.1.key)));
    let last = due.len().saturating_sub(1);
    due.into_iter()
        .enumerate()
        .map(|(i, (due_at, slot))| ReminderDecision {
            slot,
            due_at,
            send: i == last,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn slots() -> [ReminderSlot; 2] {
        let id = foundation::new_id();
        [
            ReminderSlot {
                key: "reminder_1",
                lead: time::Duration::hours(24),
                parameter_id: id,
            },
            ReminderSlot {
                key: "reminder_2",
                lead: time::Duration::hours(1),
                parameter_id: id,
            },
        ]
    }

    fn sent(plan: &[ReminderDecision]) -> Vec<&'static str> {
        plan.iter().filter(|d| d.send).map(|d| d.slot.key).collect()
    }

    fn skipped(plan: &[ReminderDecision]) -> Vec<&'static str> {
        plan.iter()
            .filter(|d| !d.send)
            .map(|d| d.slot.key)
            .collect()
    }

    // trace: US-109 AC2 (hanya pesanan terjadwal terbayar yang belum selesai menahan penghapusan anggota keluarga)
    #[test]
    fn only_confirmed_and_checked_in_are_paid_and_open() {
        assert_eq!(
            OrderStatus::paid_and_open_codes(),
            vec![
                "confirmed".to_string(),
                "checked_in".to_string(),
                "in_progress".to_string()
            ]
        );
        for s in [
            OrderStatus::AwaitingPayment,
            OrderStatus::Expired,
            OrderStatus::CancelledByPatient,
            OrderStatus::CancelledByPartner,
            OrderStatus::CancelledBySystem,
            OrderStatus::PatientNoShow,
            OrderStatus::Completed,
        ] {
            assert!(!s.is_paid_and_open(), "{s:?}");
        }
    }

    // trace: US-1002 AC1 (PB-08 24 jam dan 1 jam sebelum jadwal), TC-US-1002-1, idempoten per lingkup
    #[test]
    fn reminders_fire_at_their_lead_time_once() {
        let start = datetime!(2027-03-02 09:00:00 +7);
        let confirmed = datetime!(2027-02-25 10:00:00 +7);
        let s = slots();
        let before = start - time::Duration::hours(24) - time::Duration::seconds(1);
        assert!(plan_reminders(start, confirmed, before, &s, &[]).is_empty());
        let at24 = start - time::Duration::hours(24);
        let p = plan_reminders(start, confirmed, at24, &s, &[]);
        assert_eq!((sent(&p), skipped(&p)), (vec!["reminder_1"], vec![]));
        assert_eq!(p.first().map(|d| d.due_at), Some(at24));
        let done = ["reminder_1".to_string()];
        let mid = start - time::Duration::hours(5);
        assert!(plan_reminders(start, confirmed, mid, &s, &done).is_empty());
        let at1 = start - time::Duration::hours(1);
        let p = plan_reminders(start, confirmed, at1, &s, &done);
        assert_eq!((sent(&p), skipped(&p)), (vec!["reminder_2"], vec![]));
        let all = ["reminder_1".to_string(), "reminder_2".to_string()];
        assert!(plan_reminders(start, confirmed, at1, &s, &all).is_empty());
    }

    // trace: US-1002 AC2 (dipesan setelah waktu pengingat pertama lewat: hanya pengingat yang belum lewat), TC-US-1002-2
    // (dipesan 23 jam sebelum jadwal: hanya pengingat 1 jam; 30 menit sebelum jadwal: tidak ada pengingat)
    #[test]
    fn reminder_passed_before_confirmation_is_never_sent() {
        let start = datetime!(2027-03-02 09:00:00 +7);
        let s0 = slots();
        let at23 = start - time::Duration::hours(23);
        let p = plan_reminders(start, at23, start - time::Duration::minutes(59), &s0, &[]);
        assert_eq!((sent(&p), skipped(&p)), (vec!["reminder_2"], vec![]));
        let at30 = start - time::Duration::minutes(30);
        for now in [at30, start - time::Duration::minutes(1)] {
            assert!(plan_reminders(start, at30, now, &s0, &[]).is_empty());
        }
        let confirmed = start - time::Duration::hours(10);
        let s = slots();
        for now in [
            confirmed,
            start - time::Duration::hours(2),
            start - time::Duration::minutes(61),
        ] {
            assert!(plan_reminders(start, confirmed, now, &s, &[]).is_empty());
        }
        let p = plan_reminders(
            start,
            confirmed,
            start - time::Duration::minutes(30),
            &s,
            &[],
        );
        assert_eq!((sent(&p), skipped(&p)), (vec!["reminder_2"], vec![]));
        // Batas: waktu pengingat sama dengan saat terkonfirmasi tetap dikirim.
        let p = plan_reminders(
            start,
            start - time::Duration::hours(24),
            start - time::Duration::hours(23),
            &s,
            &[],
        );
        assert_eq!(sent(&p), vec!["reminder_1"]);
    }

    // trace: US-1002 (pekerja tertunda: hanya pengingat terdekat; yang lama dilewati), jadwal sudah mulai
    #[test]
    fn overdue_reminders_collapse_into_the_latest_and_nothing_after_start() {
        let start = datetime!(2027-03-02 09:00:00 +7);
        let confirmed = start - time::Duration::days(3);
        let s = slots();
        let p = plan_reminders(
            start,
            confirmed,
            start - time::Duration::minutes(20),
            &s,
            &[],
        );
        assert_eq!(
            (sent(&p), skipped(&p)),
            (vec!["reminder_2"], vec!["reminder_1"])
        );
        assert!(plan_reminders(start, confirmed, start, &s, &[]).is_empty());
        assert!(
            plan_reminders(start, confirmed, start + time::Duration::hours(1), &s, &[]).is_empty()
        );
        // Lingkup dengan jarak sama: satu dikirim, satu dilewati (deterministik).
        let mut same = slots();
        if let Some(x) = same.get_mut(1) {
            x.lead = time::Duration::hours(24);
        }
        let p = plan_reminders(
            start,
            confirmed,
            start - time::Duration::hours(2),
            &same,
            &[],
        );
        assert_eq!(
            (sent(&p), skipped(&p)),
            (vec!["reminder_2"], vec!["reminder_1"])
        );
    }

    // trace: skema fisik §8 (KEPUTUSAN-107): RS-YYMMDD-XXXXXX tanggal WIB; kode check-in 8 karakter
    #[test]
    fn numbers_use_wib_date_and_the_32_character_alphabet() {
        let n = order_number(datetime!(2027-02-28 17:30:00 UTC), [0, 1, 31, 32, 255, 18]);
        assert_eq!(n, "RS-270301-01Z0ZJ");
        let c = check_in_code([0, 1, 31, 32, 255, 18, 7, 40]);
        assert_eq!(c, "01Z0ZJ78");
        assert!(!c.contains(['I', 'L', 'O', 'U']));
    }

    // trace: US-402 (pasien hanya membuat pesanan "Menunggu pembayaran"; PRD §3.6)
    #[test]
    fn patient_only_creates_awaiting_payment() {
        assert!(PatientCreates.allows(None, OrderStatus::AwaitingPayment));
        assert!(!PatientCreates.allows(None, OrderStatus::Confirmed));
        assert!(!PatientCreates.allows(
            Some(OrderStatus::AwaitingPayment),
            OrderStatus::AwaitingPayment
        ));
        for s in OrderStatus::ALL {
            assert_eq!(OrderStatus::parse(s.as_str()), Some(s));
        }
        assert!(!OrderStatus::AwaitingPayment.check_in_code_valid());
        assert!(OrderStatus::Confirmed.check_in_code_valid());
    }

    // trace: KU-01 (validasi isian), CHECK A10.1 ID rekanan
    #[test]
    fn request_is_validated() {
        let id = foundation::new_id();
        assert!(validate(id, id, "slot-1:a.b_c", 0).is_ok());
        let e = validate(id, id, "-x", -1).unwrap_err();
        assert_eq!(
            e.iter().map(|f| f.field.as_str()).collect::<Vec<_>>(),
            ["slot_id", "quoted_price_idr"]
        );
        assert!(validate(id, id, &"a".repeat(65), 1).is_err());
        assert!(validate(id, id, "", 1).is_err());
        assert!(validate(id, id, "a/b", 1).is_err());
        assert!(validate(id, id, "a", PRICE_MAX_IDR + 1).is_err());
        assert_eq!(
            RegistrationKind::parse("lab_registration"),
            Some(RegistrationKind::Lab)
        );
    }
}
