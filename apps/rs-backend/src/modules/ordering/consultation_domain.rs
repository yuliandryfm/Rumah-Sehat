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

/// Sistem menjadikan sesi "Tenaga kesehatan tidak hadir" saat batas PB-03 habis dan tenaga kesehatan belum bergabung
/// (PRD §3.6 konsultasi online: dari "Terkonfirmasi" atau "Berlangsung", aktor Sistem, RF-04; US-307 AC1/AC3; seed
/// `order_status_transition` 20261224610000).
pub(super) struct SystemMarksHealthWorkerNoShow;

impl TransitionRules<ConsultationStatus> for SystemMarksHealthWorkerNoShow {
    fn allows(&self, from: Option<ConsultationStatus>, to: ConsultationStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(ConsultationStatus::Confirmed | ConsultationStatus::InProgress),
                ConsultationStatus::HealthWorkerNoShow
            )
        )
    }
}

/// Sistem menjadikan sesi "Pasien tidak hadir" saat tenaga kesehatan sudah bergabung dan batas PB-02 habis tanpa pasien
/// bergabung (PRD §3.6: hanya dari "Berlangsung", aktor Sistem, tanpa refund RF-03; US-307 AC2).
pub(super) struct SystemMarksPatientNoShow;

impl TransitionRules<ConsultationStatus> for SystemMarksPatientNoShow {
    fn allows(&self, from: Option<ConsultationStatus>, to: ConsultationStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(ConsultationStatus::InProgress),
                ConsultationStatus::PatientNoShow
            )
        )
    }
}

/// Sistem menjadikan sesi "Selesai" saat durasinya habis dan kedua pihak pernah bergabung (PRD §3.6 konsultasi online:
/// hanya dari "Berlangsung", aktor Sistem, tanpa refund; US-305 AC4, US-306 AC3; seed `order_status_transition`
/// 20261224610000 baris `in_progress → completed`).
pub(super) struct SystemCompletesSession;

impl TransitionRules<ConsultationStatus> for SystemCompletesSession {
    fn allows(&self, from: Option<ConsultationStatus>, to: ConsultationStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(ConsultationStatus::InProgress),
                ConsultationStatus::Completed
            )
        )
    }
}

/// Apakah sesi sudah dapat menjadi "Selesai" pada jam `now` (US-305 AC4, US-306 AC3): kedua pihak hadir (bergabung
/// pertama sebelum batas pihak itu, [`AttendanceFacts::health_worker_present`]/[`AttendanceFacts::patient_present`]) dan
/// durasi habis sejak tepat akhir jadwal (`now >= end`, sama dengan ruang sesi yang tertutup sejak akhir,
/// [`room_entry`]). Salah satu pihak tidak hadir = bukan "Selesai" (berlaku US-307, [`no_show_verdict`]).
pub(super) fn session_completion_due(f: &AttendanceFacts, now: OffsetDateTime) -> bool {
    f.health_worker_present() && f.patient_present() && now >= f.scheduled_end_at
}

/// Ketidakhadiran yang ditetapkan job US-307.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoShow {
    /// Tenaga kesehatan belum bergabung saat batasnya habis (AC1; juga bila keduanya tidak bergabung, AC3).
    HealthWorker,
    /// Tenaga kesehatan sudah bergabung dan pasien belum bergabung saat batas pasien habis (AC2).
    Patient,
}

/// Fakta satu sesi untuk penilaian ketidakhadiran (jam server; PB dari snapshot harga terkunci, ADR-038 butir 4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AttendanceFacts {
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    /// Waktu event "Terkonfirmasi" (dana diterima).
    pub(super) confirmed_at: OffsetDateTime,
    /// PB-02: toleransi keterlambatan pasien.
    pub(super) pb_02: Duration,
    /// PB-03: toleransi keterlambatan tenaga kesehatan.
    pub(super) pb_03: Duration,
    /// Tenaga kesehatan pertama kali bergabung (jam server, baris `joined` pertama, DD A9.2).
    pub(super) health_worker_joined_at: Option<OffsetDateTime>,
    /// Pasien pertama kali bergabung (jam server).
    pub(super) patient_joined_at: Option<OffsetDateTime>,
}

impl AttendanceFacts {
    /// Dasar batas `A = max(scheduled_start_at, confirmed_at)` (ADR-038 butir 9).
    fn basis(&self) -> OffsetDateTime {
        self.scheduled_start_at.max(self.confirmed_at)
    }

    /// Batas tenaga kesehatan `min(A + PB-03, scheduled_end_at)`.
    pub(super) fn health_worker_deadline(&self) -> OffsetDateTime {
        (self.basis() + self.pb_03).min(self.scheduled_end_at)
    }

    /// Batas pasien `min(A + PB-02, scheduled_end_at)`.
    pub(super) fn patient_deadline(&self) -> OffsetDateTime {
        (self.basis() + self.pb_02).min(self.scheduled_end_at)
    }

    /// Tenaga kesehatan hadir: bergabung pertama **sebelum** batasnya (PRD US-307 AC1 "belum bergabung saat batas
    /// habis"); bergabung tepat pada atau sesudah batas = tidak hadir, walau baris itu tersimpan sebelum job berjalan.
    pub(super) fn health_worker_present(&self) -> bool {
        self.health_worker_joined_at
            .is_some_and(|t| t < self.health_worker_deadline())
    }

    /// Pasien hadir: bergabung pertama sebelum batasnya (US-307 AC2).
    pub(super) fn patient_present(&self) -> bool {
        self.patient_joined_at
            .is_some_and(|t| t < self.patient_deadline())
    }
}

/// Penilaian ketidakhadiran pada jam `now` (US-307 AC1–AC3, PRD §3.5 "batas ketidakhadiran", ADR-038 butir 9). Batas
/// "habis" sejak tepat instan batas (`now >= batas`). Kehadiran = bergabung pertama (jam server) sebelum batas pihak itu
/// (dibaca pemanggil di bawah kunci pesanan); bergabung sesudah batas tidak menghapus ketidakhadiran. Tenaga kesehatan
/// yang tidak hadir dinilai lebih dulu: selama batasnya belum habis tidak ada keputusan, walau batas pasien sudah habis
/// (AC3).
pub(super) fn no_show_verdict(f: &AttendanceFacts, now: OffsetDateTime) -> Option<NoShow> {
    if !f.health_worker_present() {
        return (now >= f.health_worker_deadline()).then_some(NoShow::HealthWorker);
    }
    (!f.patient_present() && now >= f.patient_deadline()).then_some(NoShow::Patient)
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

    fn facts(hw: bool, patient: bool) -> AttendanceFacts {
        AttendanceFacts {
            scheduled_start_at: datetime!(2027-01-10 09:00 UTC),
            scheduled_end_at: datetime!(2027-01-10 09:30 UTC),
            confirmed_at: datetime!(2027-01-09 12:00 UTC),
            pb_02: Duration::minutes(15),
            pb_03: Duration::minutes(15),
            health_worker_joined_at: hw.then_some(datetime!(2027-01-10 09:01 UTC)),
            patient_joined_at: patient.then_some(datetime!(2027-01-10 09:02 UTC)),
        }
    }

    // trace: US-307 AC1 (tenaga kesehatan belum bergabung saat PB-03 habis), AC2 (tenaga kesehatan bergabung, pasien
    // belum saat PB-02 habis), AC3 (keduanya tidak bergabung = AC1); NEG: sebelum batas dan kedua pihak hadir = tanpa
    // keputusan; batas inklusif pada instannya
    #[test]
    fn no_show_follows_the_attendance_deadlines() {
        let at = |m: i64| datetime!(2027-01-10 09:00 UTC) + Duration::minutes(m);
        let just_before = at(15) - Duration::seconds(1);
        // AC1 dan AC3.
        for patient in [false, true] {
            let f = facts(false, patient);
            assert_eq!(no_show_verdict(&f, just_before), None);
            assert_eq!(no_show_verdict(&f, at(15)), Some(NoShow::HealthWorker));
            assert_eq!(no_show_verdict(&f, at(40)), Some(NoShow::HealthWorker));
        }
        // AC2.
        let f = facts(true, false);
        assert_eq!(no_show_verdict(&f, just_before), None);
        assert_eq!(no_show_verdict(&f, at(15)), Some(NoShow::Patient));
        // Keduanya hadir: tidak pernah (Selesai milik US-305 AC4/US-306 AC3).
        assert_eq!(no_show_verdict(&facts(true, true), at(60)), None);
        // Sebelum mulai sama sekali.
        assert_eq!(no_show_verdict(&facts(false, false), at(-5)), None);
    }

    // trace: PRD §3.5 ("atau akhir durasi sesi bila lebih dulu"), ADR-038 butir 9 (A = max(mulai, terkonfirmasi)), AC3
    // dengan PB-02 lebih pendek dari PB-03 (pasien terlambat tidak mendahului penilaian tenaga kesehatan)
    #[test]
    fn deadlines_are_cut_at_the_session_end_and_start_from_a_late_confirmation() {
        let start = datetime!(2027-01-10 09:00 UTC);
        let short = AttendanceFacts {
            scheduled_end_at: start + Duration::minutes(10),
            ..facts(false, false)
        };
        assert_eq!(
            short.health_worker_deadline(),
            start + Duration::minutes(10)
        );
        assert_eq!(short.patient_deadline(), start + Duration::minutes(10));
        let late = AttendanceFacts {
            confirmed_at: start + Duration::minutes(8),
            scheduled_end_at: start + Duration::minutes(60),
            ..facts(false, false)
        };
        assert_eq!(late.health_worker_deadline(), start + Duration::minutes(23));
        assert_eq!(late.patient_deadline(), start + Duration::minutes(23));
        assert_eq!(no_show_verdict(&late, start + Duration::minutes(22)), None);
        let uneven = AttendanceFacts {
            pb_02: Duration::minutes(5),
            ..facts(false, false)
        };
        assert_eq!(
            no_show_verdict(&uneven, start + Duration::minutes(10)),
            None
        );
        assert_eq!(
            no_show_verdict(&uneven, start + Duration::minutes(15)),
            Some(NoShow::HealthWorker)
        );
    }

    // trace: PRD §3.6 konsultasi online, seed 20261224610000 (system: confirmed|in_progress → health_worker_no_show,
    // in_progress → patient_no_show), ADR-038 butir 2; NEG: semua asal lain ditolak
    #[test]
    fn no_show_rules_follow_the_transition_table() {
        use ConsultationStatus as S;
        for from in S::ALL {
            assert_eq!(
                SystemMarksHealthWorkerNoShow.allows(Some(from), S::HealthWorkerNoShow),
                matches!(from, S::Confirmed | S::InProgress),
                "{from:?}"
            );
            assert_eq!(
                SystemMarksPatientNoShow.allows(Some(from), S::PatientNoShow),
                from == S::InProgress,
                "{from:?}"
            );
            assert!(!SystemMarksHealthWorkerNoShow.allows(Some(from), S::PatientNoShow));
            assert!(!SystemMarksPatientNoShow.allows(Some(from), S::HealthWorkerNoShow));
        }
        assert!(!SystemMarksHealthWorkerNoShow.allows(None, S::HealthWorkerNoShow));
        assert!(!SystemMarksPatientNoShow.allows(None, S::PatientNoShow));
    }

    // trace: US-305 AC4, US-306 AC3, PRD §3.6 (system: in_progress → completed, seed 20261224610000); NEG: semua asal
    // lain dan semua tujuan lain ditolak
    #[test]
    fn completion_rule_follows_the_transition_table() {
        use ConsultationStatus as S;
        for from in S::ALL {
            for to in S::ALL {
                assert_eq!(
                    SystemCompletesSession.allows(Some(from), to),
                    from == S::InProgress && to == S::Completed,
                    "{from:?} -> {to:?}"
                );
            }
        }
        assert!(!SystemCompletesSession.allows(None, S::Completed));
    }

    // trace: US-305 AC4, US-306 AC3 ("Selesai" hanya bila kedua pihak hadir, sejak tepat akhir durasi). NEG: sebelum
    // akhir, salah satu/kedua pihak tidak pernah bergabung, atau bergabung sesudah batasnya = bukan "Selesai" (US-307)
    #[test]
    fn completion_needs_both_parties_in_time_and_the_end_of_the_session() {
        let both = facts(true, true);
        let end = both.scheduled_end_at;
        let before = end - Duration::seconds(1);
        assert!(session_completion_due(&both, end));
        assert!(session_completion_due(&both, end + Duration::hours(5)));
        assert!(!session_completion_due(&both, before));
        for (hw, patient) in [(true, false), (false, true), (false, false)] {
            for now in [before, end, end + Duration::days(1)] {
                assert!(
                    !session_completion_due(&facts(hw, patient), now),
                    "{hw} {patient} {now}"
                );
            }
        }
        // Bergabung tepat pada batas pihak itu (09:15) = tidak hadir.
        let late_hw = AttendanceFacts {
            health_worker_joined_at: Some(datetime!(2027-01-10 09:15 UTC)),
            ..both
        };
        let late_patient = AttendanceFacts {
            patient_joined_at: Some(datetime!(2027-01-10 09:15 UTC)),
            ..both
        };
        assert!(!session_completion_due(&late_hw, end));
        assert!(!session_completion_due(&late_patient, end));
        assert_eq!(no_show_verdict(&late_hw, end), Some(NoShow::HealthWorker));
        assert_eq!(no_show_verdict(&late_patient, end), Some(NoShow::Patient));
    }

    // trace: US-307 AC1/AC2 NEG (T1, review keamanan M2ai): kehadiran = bergabung pertama sebelum batas pihak itu, bukan
    // "pernah bergabung sebelum job berjalan". Tenaga kesehatan bergabung batas+1 dtk, job batas+5 dtk = tidak hadir;
    // pasien bergabung sesudah PB-02 dengan tenaga kesehatan hadir = pasien tidak hadir; bergabung batas-1 dtk = hadir
    #[test]
    fn joining_after_the_deadline_does_not_count_as_attendance() {
        let deadline = datetime!(2027-01-10 09:15 UTC);
        let late_hw = AttendanceFacts {
            health_worker_joined_at: Some(deadline + Duration::seconds(1)),
            ..facts(false, true)
        };
        assert_eq!(
            no_show_verdict(&late_hw, deadline + Duration::seconds(5)),
            Some(NoShow::HealthWorker)
        );
        let late_patient = AttendanceFacts {
            patient_joined_at: Some(deadline + Duration::seconds(1)),
            ..facts(true, false)
        };
        assert_eq!(
            no_show_verdict(&late_patient, deadline + Duration::seconds(5)),
            Some(NoShow::Patient)
        );
        let in_time = AttendanceFacts {
            health_worker_joined_at: Some(deadline - Duration::seconds(1)),
            patient_joined_at: Some(deadline - Duration::seconds(1)),
            ..facts(false, false)
        };
        assert_eq!(
            no_show_verdict(&in_time, deadline + Duration::seconds(5)),
            None
        );
    }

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
