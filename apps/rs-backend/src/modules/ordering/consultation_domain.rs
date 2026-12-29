//! Aturan murni pemesanan sesi konsultasi (US-304; ADR-038 butir 2, 3.1, 12, 13). Tanpa I/O; jam dari pemanggil.

use super::domain::{OrderStatus, PRICE_MAX_IDR};
use envelope::FieldError;
use foundation::Uuid;
use status_flow::TransitionRules;
use time::{Duration, OffsetDateTime};

/// Jenis pesanan konsultasi (DD A8.1 `order_kind`).
pub(super) const CONSULTATION_KIND: &str = "consultation";

/// Sisa waktu bayar minimum `M` (konstanta teknis, bukan angka PRD; ADR-038 butir 3.1).
pub(super) const CONSULTATION_MIN_PAYMENT_WINDOW: Duration = Duration::minutes(5);

/// Jarak `G` antara akhir instruksi bayar dan batas bayar, supaya notifikasi yang sedikit terlambat masih jatuh di dalam
/// penahanan (konstanta teknis, dikalibrasi di sandbox; ADR-038 butir 3.1).
pub(super) const CONSULTATION_PAYMENT_NOTIFY_SLACK: Duration = Duration::minutes(1);

/// Panjang keluhan awal maksimum (karakter, US-304 AC1).
pub(super) const CHIEF_COMPLAINT_MAX_CHARS: usize = 500;

/// Jenis sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsultationMode {
    /// Chat.
    Chat,
    /// Video.
    Video,
}

impl ConsultationMode {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Video => "video",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        match v {
            "chat" => Some(Self::Chat),
            "video" => Some(Self::Video),
            _ => None,
        }
    }
}

/// Isian pemesanan konsultasi yang sudah divalidasi. `Debug` tanpa keluhan (KEPUTUSAN-2292).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ConsultationRequest {
    pub(super) health_worker_id: Uuid,
    pub(super) consultation_slot_id: Uuid,
    pub(super) mode: ConsultationMode,
    pub(super) care_recipient_id: Uuid,
    /// Keluhan awal (1–500 karakter); `None` bila kosong atau tidak dikirim.
    pub(super) chief_complaint: Option<String>,
    pub(super) quoted_price_idr: i64,
}

impl std::fmt::Debug for ConsultationRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsultationRequest")
            .field("health_worker_id", &self.health_worker_id)
            .field("consultation_slot_id", &self.consultation_slot_id)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// Validasi keluhan awal: kosong (setelah dipangkas) = tidak diisi; lebih dari 500 karakter ditolak tanpa menggemakan
/// nilainya (US-304 AC1, KEPUTUSAN-2292).
pub(super) fn chief_complaint(raw: Option<&str>) -> Result<Option<String>, FieldError> {
    let Some(text) = raw.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if text.chars().count() > CHIEF_COMPLAINT_MAX_CHARS {
        return Err(FieldError::new(
            "chief_complaint",
            "too_long",
            "Keluhan awal paling banyak 500 karakter",
        ));
    }
    if text
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(FieldError::new(
            "chief_complaint",
            "invalid_format",
            "Keluhan awal memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(Some(text.to_string()))
}

/// Validasi harga dan jenis (ID sudah diurai lapisan DTO).
pub(super) fn validate(
    mode: &str,
    raw_complaint: Option<&str>,
    quoted_price_idr: i64,
) -> Result<(ConsultationMode, Option<String>), Vec<FieldError>> {
    let mut errors = Vec::new();
    let mode = ConsultationMode::parse(mode);
    if mode.is_none() {
        errors.push(FieldError::new(
            "consultation_mode",
            "invalid_value",
            "Jenis sesi harus chat atau video",
        ));
    }
    let complaint = chief_complaint(raw_complaint)
        .map_err(|e| errors.push(e))
        .ok()
        .flatten();
    if !(0..=PRICE_MAX_IDR).contains(&quoted_price_idr) {
        errors.push(FieldError::new(
            "quoted_price_idr",
            "out_of_range",
            "Harga tidak valid",
        ));
    }
    match mode {
        Some(m) if errors.is_empty() => Ok((m, complaint)),
        _ => Err(errors),
    }
}

/// Nilai parameter waktu yang berlaku saat memesan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BookingWindows {
    /// PB-02: toleransi keterlambatan pasien.
    pub(super) pb_02: Duration,
    /// PB-03: toleransi keterlambatan tenaga kesehatan.
    pub(super) pb_03: Duration,
    /// PB-07: batas bayar.
    pub(super) pb_07: Duration,
    /// PB-01 lingkup konsultasi: batas pembatalan berbayar-kembali.
    pub(super) pb_01: Duration,
}

/// Batas konfirmasi `B = min(start + PB-02, end − PB-03)` (ADR-038 butir 3.1).
pub(super) fn confirmation_deadline(
    start_at: OffsetDateTime,
    end_at: OffsetDateTime,
    pb_02: Duration,
    pb_03: Duration,
) -> OffsetDateTime {
    (start_at + pb_02).min(end_at - pb_03)
}

/// Hasil hitung batas bayar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HoldWindow {
    /// Batas bayar (`inventory_hold.expires_at`).
    Until(OffsetDateTime),
    /// Sisa waktu bayar kurang dari `M` (atau jadwal sudah lewat): `3208`.
    TooShort,
    /// PB-07 lebih pendek dari `M`: semua pemesanan `3208` dengan log `pb_07_below_min_window`.
    Pb07BelowMinimum,
}

/// `expires_at = min(now + PB-07, B)`, diterima hanya bila `expires_at − now ≥ M` (ADR-038 butir 3.1).
pub(super) fn hold_window(
    now: OffsetDateTime,
    start_at: OffsetDateTime,
    end_at: OffsetDateTime,
    w: &BookingWindows,
) -> HoldWindow {
    if w.pb_07 < CONSULTATION_MIN_PAYMENT_WINDOW {
        return HoldWindow::Pb07BelowMinimum;
    }
    let until = (now + w.pb_07).min(confirmation_deadline(start_at, end_at, w.pb_02, w.pb_03));
    if until - now >= CONSULTATION_MIN_PAYMENT_WINDOW {
        HoldWindow::Until(until)
    } else {
        HoldWindow::TooShort
    }
}

/// Pembatalan sesudah membayar tidak mendapat refund bila mulai sesi kurang dari PB-01 lagi (US-304 AC3, RF-02).
pub(super) fn non_refundable_cancellation(
    now: OffsetDateTime,
    start_at: OffsetDateTime,
    pb_01: Duration,
) -> bool {
    start_at - now < pb_01
}

/// Durasi slot terpanjang yang dapat dipesan (menit); dipakai juga penyaring slot yang ditawarkan (US-303, TD-1002).
pub(super) const SLOT_MAX_MINUTES: i64 = 1_440;

/// Durasi slot dalam menit (kelipatan menit penuh, 1..=[`SLOT_MAX_MINUTES`]); selain itu slot dianggap rusak.
pub(super) fn slot_minutes(start_at: OffsetDateTime, end_at: OffsetDateTime) -> Option<i32> {
    let d = end_at - start_at;
    let m = d.whole_minutes();
    (d == Duration::minutes(m) && (1..=SLOT_MAX_MINUTES).contains(&m))
        .then(|| i32::try_from(m).ok())
        .flatten()
}

/// Status pesanan konsultasi online (PRD §3.6 "Transisi bersama" + "Konsultasi online"; seed `order_status_transition`
/// jenis `consultation`, migrasi 20261224610000). Berbeda dari [`OrderStatus`] pendaftaran klinik/lab: konsultasi punya
/// "Berlangsung" dan "Tenaga kesehatan tidak hadir", tetapi tidak punya "Check-in" dan "Dibatalkan sistem" (TD-1781).
/// Status yang sama dengan klinik/lab dipetakan lewat [`Self::shared`] untuk aturan transisi bersama (`status_flow`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ConsultationStatus {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Terkonfirmasi.
    Confirmed,
    /// Kedaluwarsa.
    Expired,
    /// Dibatalkan pasien.
    CancelledByPatient,
    /// Dibatalkan rekanan (tenaga kesehatan, admin RS, atau sistem).
    CancelledByPartner,
    /// Berlangsung.
    InProgress,
    /// Tenaga kesehatan tidak hadir.
    HealthWorkerNoShow,
    /// Pasien tidak hadir.
    PatientNoShow,
    /// Selesai.
    Completed,
}

impl ConsultationStatus {
    pub(super) const ALL: [Self; 9] = [
        Self::AwaitingPayment,
        Self::Confirmed,
        Self::Expired,
        Self::CancelledByPatient,
        Self::CancelledByPartner,
        Self::InProgress,
        Self::HealthWorkerNoShow,
        Self::PatientNoShow,
        Self::Completed,
    ];

    /// Kode DD §0.9 (kolom `patient_order_status.status`).
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::Confirmed => "confirmed",
            Self::Expired => "expired",
            Self::CancelledByPatient => "cancelled_by_patient",
            Self::CancelledByPartner => "cancelled_by_partner",
            Self::InProgress => "in_progress",
            Self::HealthWorkerNoShow => "health_worker_no_show",
            Self::PatientNoShow => "patient_no_show",
            Self::Completed => "completed",
        }
    }

    /// Status untuk kode `v`; `None` bila bukan status pesanan konsultasi (data rusak).
    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == v)
    }

    /// Padanan [`OrderStatus`] bagi status yang juga dimiliki pendaftaran klinik/lab; `None` untuk "Berlangsung" dan
    /// "Tenaga kesehatan tidak hadir". Dipakai aturan transisi pasien (sebelum dan sesudah bayar) yang ditulis atas
    /// [`OrderStatus`]: status khusus konsultasi tidak pernah menjadi asal transisi pasien.
    pub(super) const fn shared(self) -> Option<OrderStatus> {
        match self {
            Self::AwaitingPayment => Some(OrderStatus::AwaitingPayment),
            Self::Confirmed => Some(OrderStatus::Confirmed),
            Self::Expired => Some(OrderStatus::Expired),
            Self::CancelledByPatient => Some(OrderStatus::CancelledByPatient),
            Self::CancelledByPartner => Some(OrderStatus::CancelledByPartner),
            Self::PatientNoShow => Some(OrderStatus::PatientNoShow),
            Self::Completed => Some(OrderStatus::Completed),
            Self::InProgress | Self::HealthWorkerNoShow => None,
        }
    }
}

impl super::repo::OrderStatusCode for ConsultationStatus {
    fn code(self) -> &'static str {
        self.as_str()
    }

    fn from_code(v: &str) -> Option<Self> {
        Self::parse(v)
    }
}

/// Pelaku pasien pada pesanan konsultasi (tabel transisi ADR-038 butir 2): membuat (versi 1 "Menunggu pembayaran") dan
/// membatalkan sebelum bayar. Pembatalan sesudah bayar (US-805, TD-1604) memakai `cancel_paid::PatientCancelsPaid`.
pub(super) struct PatientConsultation;

impl TransitionRules<OrderStatus> for PatientConsultation {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (None, OrderStatus::AwaitingPayment)
                | (
                    Some(OrderStatus::AwaitingPayment),
                    OrderStatus::CancelledByPatient
                )
        )
    }
}

/// Sistem memulai sesi saat pihak pertama bergabung (ADR-038 butir 2, transisi `confirmed → in_progress` aktor `system`;
/// US-305 AC1, US-306 AC1). Satu-satunya transisi ke "Berlangsung".
pub(super) struct SystemStartsSession;

impl TransitionRules<ConsultationStatus> for SystemStartsSession {
    fn allows(&self, from: Option<ConsultationStatus>, to: ConsultationStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(ConsultationStatus::Confirmed),
                ConsultationStatus::InProgress
            )
        )
    }
}

/// Hasil penilaian membuka ruang sesi oleh peserta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoomEntry {
    /// Pihak pertama bergabung: catat kehadiran dan pesanan menjadi "Berlangsung".
    StartSession,
    /// Sesi sudah "Berlangsung": catat kehadiran saja (bila peran ini belum pernah bergabung).
    Join,
}

/// Penolakan membuka ruang sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RoomRefusal {
    /// Status bukan "Terkonfirmasi" atau "Berlangsung" (belum dibayar, kedaluwarsa, dibatalkan, selesai, tidak hadir).
    Status,
    /// Waktu mulai sesi belum tiba (PRD §3.5: bergabung dicatat sesudah waktu mulai tiba).
    NotOpenYet,
    /// Durasi sesi sudah habis (US-305 AC4, US-306 AC3: sesi tidak diperpanjang).
    Ended,
}

/// Apakah ruang sesi berstatus `status` dengan jadwal `[start, end)` dapat dibuka pada jam server `now`. Status diperiksa
/// lebih dulu, lalu jendela waktu: ruang terbuka sejak tepat `start` sampai sebelum `end`.
pub(super) fn room_entry(
    status: ConsultationStatus,
    now: OffsetDateTime,
    start: OffsetDateTime,
    end: OffsetDateTime,
) -> Result<RoomEntry, RoomRefusal> {
    let entry = match status {
        ConsultationStatus::Confirmed => RoomEntry::StartSession,
        ConsultationStatus::InProgress => RoomEntry::Join,
        _ => return Err(RoomRefusal::Status),
    };
    if now < start {
        return Err(RoomRefusal::NotOpenYet);
    }
    if now >= end {
        return Err(RoomRefusal::Ended);
    }
    Ok(entry)
}

/// Alasan pesanan berakhir tanpa dibayar karena pasien (dihitung jeda, ADR-038 butir 13).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EndingKind {
    /// `expired` alasan `pb_07_elapsed` atau `cancelled_by_patient` dari `awaiting_payment`.
    UnpaidByPatient,
    /// `confirmed`: memutus deret.
    Paid,
    /// Alasan lain (`amount_mismatch`, `slot_unavailable`, `health_worker_unavailable`): tidak dihitung dan tidak
    /// memutus deret.
    Neutral,
}

/// Penilaian satu event status pesanan konsultasi untuk jeda.
pub(super) fn ending_kind(
    from: Option<&str>,
    to: &str,
    reason: Option<&str>,
) -> Option<EndingKind> {
    match (from, to, reason) {
        (_, "confirmed", _) => Some(EndingKind::Paid),
        (Some("awaiting_payment"), "expired", Some("pb_07_elapsed"))
        | (Some("awaiting_payment"), "cancelled_by_patient", _) => {
            Some(EndingKind::UnpaidByPatient)
        }
        (Some("awaiting_payment"), "expired", _) => Some(EndingKind::Neutral),
        _ => None,
    }
}

/// Jeda berlaku sampai kapan, dari event akhir terbaru dulu: `n` kejadian berturut-turut "tidak dibayar karena pasien"
/// (tanpa dibayar di antaranya; event netral dilewati) → jeda sampai kejadian terakhir + `cooldown`.
pub(super) fn cooldown_until(
    newest_first: &[(EndingKind, OffsetDateTime)],
    n: u32,
    cooldown: Duration,
) -> Option<OffsetDateTime> {
    let mut streak = 0u32;
    let mut latest = None;
    for (kind, at) in newest_first {
        match kind {
            EndingKind::Paid => break,
            EndingKind::Neutral => {}
            EndingKind::UnpaidByPatient => {
                latest.get_or_insert(*at);
                streak += 1;
                if streak >= n {
                    return latest.map(|t| t + cooldown);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: TD-1781 (status pesanan konsultasi = semua tujuan seed `order_status_transition` jenis `consultation`,
    // migrasi 20261224610000; PRD §3.6), kode tidak dikenal ditolak
    #[test]
    fn consultation_statuses_are_exactly_the_seeded_ones() {
        let seeded = [
            "awaiting_payment",
            "confirmed",
            "expired",
            "cancelled_by_patient",
            "cancelled_by_partner",
            "in_progress",
            "health_worker_no_show",
            "patient_no_show",
            "completed",
        ];
        let codes: Vec<&str> = ConsultationStatus::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(codes, seeded);
        for s in ConsultationStatus::ALL {
            assert_eq!(ConsultationStatus::parse(s.as_str()), Some(s));
        }
        // Status klinik/lab yang tidak dimiliki konsultasi, kode lain, dan huruf besar ditolak.
        for bad in [
            "checked_in",
            "cancelled_by_system",
            "assigned",
            "",
            "CONFIRMED",
        ] {
            assert_eq!(ConsultationStatus::parse(bad), None, "{bad}");
        }
    }

    // trace: TD-1781 (status bersama dipetakan ke OrderStatus dengan kode yang sama; Berlangsung dan Tenaga kesehatan
    // tidak hadir tidak punya padanan)
    #[test]
    fn shared_statuses_keep_their_code_and_consultation_only_ones_have_none() {
        for s in ConsultationStatus::ALL {
            match s.shared() {
                Some(o) => assert_eq!(o.as_str(), s.as_str(), "{s:?}"),
                None => assert!(
                    matches!(
                        s,
                        ConsultationStatus::InProgress | ConsultationStatus::HealthWorkerNoShow
                    ),
                    "{s:?}"
                ),
            }
        }
    }

    // trace: US-305 AC1, US-306 AC1 (ruang terbuka sejak waktu mulai, Terkonfirmasi → Berlangsung saat pihak pertama
    // bergabung), US-305 AC4/US-306 AC3 (tidak diperpanjang). NEG: sebelum mulai, tepat di akhir, dan status lain ditolak
    #[test]
    fn the_room_opens_from_the_start_until_just_before_the_end_for_paid_sessions_only() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let end = datetime!(2027-03-10 09:30 +07:00);
        let sec = Duration::seconds(1);
        let c = ConsultationStatus::Confirmed;
        let p = ConsultationStatus::InProgress;
        assert_eq!(
            room_entry(c, start, start, end),
            Ok(RoomEntry::StartSession)
        );
        assert_eq!(
            room_entry(c, end - sec, start, end),
            Ok(RoomEntry::StartSession)
        );
        assert_eq!(room_entry(p, start, start, end), Ok(RoomEntry::Join));
        assert_eq!(room_entry(p, end - sec, start, end), Ok(RoomEntry::Join));
        for s in [c, p] {
            assert_eq!(
                room_entry(s, start - sec, start, end),
                Err(RoomRefusal::NotOpenYet)
            );
            assert_eq!(room_entry(s, end, start, end), Err(RoomRefusal::Ended));
        }
        for s in ConsultationStatus::ALL {
            if matches!(
                s,
                ConsultationStatus::Confirmed | ConsultationStatus::InProgress
            ) {
                continue;
            }
            // Status diperiksa sebelum waktu: status akhir tetap `Status` di dalam maupun di luar jendela.
            for now in [start - sec, start, end] {
                assert_eq!(
                    room_entry(s, now, start, end),
                    Err(RoomRefusal::Status),
                    "{s:?}"
                );
            }
        }
    }

    // trace: ADR-038 butir 2 (hanya sistem, hanya Terkonfirmasi → Berlangsung). NEG: asal lain dan tujuan lain ditolak
    #[test]
    fn only_a_confirmed_session_can_start() {
        for from in ConsultationStatus::ALL {
            for to in ConsultationStatus::ALL {
                let expected =
                    from == ConsultationStatus::Confirmed && to == ConsultationStatus::InProgress;
                assert_eq!(
                    SystemStartsSession.allows(Some(from), to),
                    expected,
                    "{from:?} -> {to:?}"
                );
            }
            assert!(!SystemStartsSession.allows(None, from));
        }
    }

    fn windows() -> BookingWindows {
        BookingWindows {
            pb_02: Duration::minutes(15),
            pb_03: Duration::minutes(15),
            pb_07: Duration::minutes(30),
            pb_01: Duration::hours(24),
        }
    }

    // trace: US-304 AC1, ADR-038 3.1 (B = min(start + PB-02, end − PB-03); batas bayar = min(now + PB-07, B))
    #[test]
    fn hold_window_follows_the_confirmation_deadline_and_minimum() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let end = datetime!(2027-03-10 09:30 +07:00);
        let w = windows();
        assert_eq!(
            confirmation_deadline(start, end, w.pb_02, w.pb_03),
            datetime!(2027-03-10 09:15 +07:00)
        );
        // Jauh sebelum jadwal: PB-07 penuh.
        let now = datetime!(2027-03-10 07:00 +07:00);
        assert_eq!(
            hold_window(now, start, end, &w),
            HoldWindow::Until(now + Duration::minutes(30))
        );
        // Mendekati B: dipotong B.
        let now = datetime!(2027-03-10 09:00 +07:00);
        assert_eq!(
            hold_window(now, start, end, &w),
            HoldWindow::Until(datetime!(2027-03-10 09:15 +07:00))
        );
        // Tepat M sebelum B masih diterima; kurang dari M ditolak.
        let now = datetime!(2027-03-10 09:10 +07:00);
        assert!(matches!(
            hold_window(now, start, end, &w),
            HoldWindow::Until(_)
        ));
        let now = datetime!(2027-03-10 09:10:01 +07:00);
        assert_eq!(hold_window(now, start, end, &w), HoldWindow::TooShort);
        // Sesudah B.
        let now = datetime!(2027-03-10 09:20 +07:00);
        assert_eq!(hold_window(now, start, end, &w), HoldWindow::TooShort);
        // Sesi pendek: B = end − PB-03.
        let short_end = datetime!(2027-03-10 09:20 +07:00);
        assert_eq!(
            confirmation_deadline(start, short_end, w.pb_02, w.pb_03),
            datetime!(2027-03-10 09:05 +07:00)
        );
        // PB-07 < M: gagal-tertutup.
        let w2 = BookingWindows {
            pb_07: Duration::minutes(4),
            ..w
        };
        assert_eq!(
            hold_window(datetime!(2027-03-10 07:00 +07:00), start, end, &w2),
            HoldWindow::Pb07BelowMinimum
        );
    }

    // trace: US-304 AC3 (pembatalan sesudah bayar tanpa refund bila mulai < PB-01)
    #[test]
    fn non_refundable_flag_uses_pb_01() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let pb_01 = Duration::hours(24);
        assert!(!non_refundable_cancellation(
            datetime!(2027-03-09 09:00 +07:00),
            start,
            pb_01
        ));
        assert!(non_refundable_cancellation(
            datetime!(2027-03-09 09:00:01 +07:00),
            start,
            pb_01
        ));
    }

    // trace: US-304 AC1 (keluhan 1–500 karakter, kosong = tidak diisi, tanpa gema nilai)
    #[test]
    fn chief_complaint_is_bounded_and_never_echoed() {
        assert_eq!(chief_complaint(None).unwrap(), None);
        assert_eq!(chief_complaint(Some("   ")).unwrap(), None);
        assert_eq!(
            chief_complaint(Some(" Demam dua hari "))
                .unwrap()
                .as_deref(),
            Some("Demam dua hari")
        );
        let max = "é".repeat(500);
        assert_eq!(
            chief_complaint(Some(&max)).unwrap().as_deref(),
            Some(max.as_str())
        );
        let long = "a".repeat(501);
        let e = chief_complaint(Some(&long)).unwrap_err();
        let v = serde_json::to_value(&e).unwrap();
        assert_eq!(v["field"], "chief_complaint");
        assert!(!v.to_string().contains("aaaa"));
        assert!(chief_complaint(Some("a\u{0}b")).is_err());
        let r = ConsultationRequest {
            health_worker_id: Uuid::nil(),
            consultation_slot_id: Uuid::nil(),
            mode: ConsultationMode::Chat,
            care_recipient_id: Uuid::nil(),
            chief_complaint: Some("rahasia-keluhan".into()),
            quoted_price_idr: 1,
        };
        assert!(!format!("{r:?}").contains("rahasia"));
    }

    // trace: US-304 AC1 (validasi jenis dan harga)
    #[test]
    fn validation_reports_each_field() {
        assert!(validate("chat", None, 1).is_ok());
        let e = validate("phone", Some(&"x".repeat(501)), -1).unwrap_err();
        let fields: Vec<_> = e
            .iter()
            .map(|f| serde_json::to_value(f).unwrap()["field"].clone())
            .collect();
        assert_eq!(
            fields,
            ["consultation_mode", "chief_complaint", "quoted_price_idr"]
        );
    }

    // trace: ADR-038 butir 2 (pelaku pasien: buat dan batal sebelum bayar saja)
    #[test]
    fn patient_rules_follow_the_consultation_table() {
        use OrderStatus::*;
        assert!(PatientConsultation.allows(None, AwaitingPayment));
        assert!(PatientConsultation.allows(Some(AwaitingPayment), CancelledByPatient));
        assert!(!PatientConsultation.allows(Some(Confirmed), CancelledByPatient));
        assert!(!PatientConsultation.allows(Some(Expired), CancelledByPatient));
        assert!(!PatientConsultation.allows(Some(AwaitingPayment), Confirmed));
    }

    // trace: ADR-038 butir 13 (jeda sesudah N pesanan berturut-turut tidak dibayar karena pasien)
    #[test]
    fn cooldown_counts_consecutive_unpaid_endings() {
        let t = |m: i64| datetime!(2027-03-10 09:00 UTC) + Duration::minutes(m);
        let u = EndingKind::UnpaidByPatient;
        let cd = Duration::hours(2);
        assert_eq!(
            cooldown_until(&[(u, t(30)), (u, t(20)), (u, t(10))], 3, cd),
            Some(t(30) + cd)
        );
        // Netral tidak memutus dan tidak dihitung.
        assert_eq!(
            cooldown_until(
                &[
                    (u, t(40)),
                    (EndingKind::Neutral, t(30)),
                    (u, t(20)),
                    (u, t(10))
                ],
                3,
                cd
            ),
            Some(t(40) + cd)
        );
        // Dibayar memutus deret.
        assert_eq!(
            cooldown_until(
                &[(u, t(30)), (EndingKind::Paid, t(20)), (u, t(10)), (u, t(5))],
                3,
                cd
            ),
            None
        );
        assert_eq!(cooldown_until(&[(u, t(30)), (u, t(20))], 3, cd), None);
        assert_eq!(
            ending_kind(Some("awaiting_payment"), "expired", Some("pb_07_elapsed")),
            Some(u)
        );
        assert_eq!(
            ending_kind(Some("awaiting_payment"), "expired", Some("amount_mismatch")),
            Some(EndingKind::Neutral)
        );
        assert_eq!(
            ending_kind(Some("awaiting_payment"), "cancelled_by_patient", None),
            Some(u)
        );
        assert_eq!(
            ending_kind(Some("confirmed"), "cancelled_by_patient", None),
            None
        );
        assert_eq!(
            ending_kind(Some("expired"), "confirmed", None),
            Some(EndingKind::Paid)
        );
        assert_eq!(slot_minutes(t(0), t(30)), Some(30));
        assert_eq!(slot_minutes(t(0), t(0)), None);
    }
}
