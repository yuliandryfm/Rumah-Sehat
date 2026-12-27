//! Aturan murni pembayaran (US-802, ADR-015). Tanpa I/O dan tanpa jam sistem (coding-standards §1.2, §5.7).
//!
//! - Status percobaan pembayaran (DD §0.9, A12.2): `pending`, `succeeded`, `failed`, `expired`, `cancelled`,
//!   kode teknis yang tidak ditampilkan sebagai status pesanan. Perubahan lewat jalur tulis status ADR-008
//!   (crate `status-flow`) dengan aturan [`AttemptRules`]. PRD §3.6 tidak memuat tabel transisi percobaan;
//!   tabel di [`AttemptRules`] adalah KEPUTUSAN-690.
//! - Penilaian dana masuk (DD A12.5 `payment_receipt.outcome`, KEPUTUSAN-49): [`assess_receipt`] memetakan
//!   fakta penerimaan ke `captured`, `duplicate` (RF-12, US-802 AC6), `amount_mismatch` (RF-14, AC3), atau
//!   `late_unavailable` (RF-13, AC5). Urutan pemeriksaan adalah KEPUTUSAN-695.

use super::gateway::NotificationKind;
use foundation::Idr;
use status_flow::TransitionRules;

/// Status percobaan pembayaran (`payment_attempt_status_event.to_status`, `payment_attempt_state.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AttemptStatus {
    /// Instruksi dibuat, menunggu dana.
    Pending,
    /// Dana diterima.
    Succeeded,
    /// Penyedia melaporkan gagal.
    Failed,
    /// PB-07 habis tanpa dana.
    Expired,
    /// Instruksi dibatalkan karena pasien berganti metode (US-802 AC4).
    Cancelled,
}

impl AttemptStatus {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Cancelled => "cancelled",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (diperlakukan galat data, bukan status baru).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "pending" => Some(Self::Pending),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "expired" => Some(Self::Expired),
            "cancelled" => Some(Self::Cancelled),
            _ => None,
        }
    }
}

/// Tabel transisi percobaan pembayaran (KEPUTUSAN-690):
/// - versi 1 selalu `pending` (percobaan dicatat sebelum penyedia dipanggil, ADR-015 butir 5);
/// - `pending` → `succeeded` | `failed` | `expired` | `cancelled`;
/// - `failed` | `expired` | `cancelled` → `succeeded`: dana tetap dapat masuk setelah gagal (DOKU Checkout
///   mengizinkan pasien mencoba lagi), setelah PB-07 (US-802 AC5), atau saat penyedia tidak mendukung
///   pembatalan (AC4). Dana yang benar-benar masuk tidak boleh hilang dari catatan; nasib pesanan diputuskan
///   [`assess_receipt`];
/// - `succeeded` final. Dana kedua atas percobaan yang sama dicatat sebagai penerimaan `duplicate`, bukan
///   transisi status.
#[derive(Debug, Clone, Copy, Default)]
pub struct AttemptRules;

impl TransitionRules<AttemptStatus> for AttemptRules {
    fn allows(&self, from: Option<AttemptStatus>, to: AttemptStatus) -> bool {
        use AttemptStatus::{Cancelled, Expired, Failed, Pending, Succeeded};
        matches!(
            (from, to),
            (None, Pending)
                | (Some(Pending), Succeeded | Failed | Expired | Cancelled)
                | (Some(Failed | Expired | Cancelled), Succeeded)
        )
    }
}

/// Akibat satu notifikasi terhadap percobaan dan pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationEffect {
    /// Dinilai sebagai penerimaan dana.
    AssessReceipt,
    /// Hanya disimpan sebagai bukti; status percobaan dan pesanan tidak berubah.
    EvidenceOnly,
}

/// Akibat notifikasi Checkout (review C-2). `FAILED` wajib diabaikan karena pasien dapat mencoba lagi
/// `[SRC-1120]`, jadi hanya pembayaran berhasil yang dinilai. Job slice 4 wajib memakai fungsi ini.
pub const fn notification_effect(kind: NotificationKind) -> NotificationEffect {
    match kind {
        NotificationKind::PaymentSucceeded => NotificationEffect::AssessReceipt,
        NotificationKind::PaymentFailed | NotificationKind::Unrecognized => {
            NotificationEffect::EvidenceOnly
        }
    }
}

/// Ketersediaan slot/stok untuk dana yang masuk setelah PB-07 (US-802 AC5). Pemeriksaan slot/stok milik modul
/// pemesanan; nilai ini diisi pemanggil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lateness {
    /// Dana diterima sebelum PB-07 habis.
    OnTime,
    /// Setelah PB-07, slot/stok masih tersedia: pesanan tetap dikonfirmasi.
    LateAvailable,
    /// Setelah PB-07, slot/stok tidak tersedia: RF-13.
    LateUnavailable,
}

/// Fakta satu penerimaan dana yang dinilai.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReceiptFacts {
    /// Total harga terkunci percobaan (`payment_attempt.amount_idr`).
    pub expected: Idr,
    /// Nominal yang diterima menurut penyedia.
    pub received: Idr,
    /// Pesanan sudah punya tangkapan (`payment_capture`) dari penerimaan lain.
    pub order_already_captured: bool,
    /// Waktu dana terhadap PB-07 dan ketersediaan slot/stok.
    pub lateness: Lateness,
}

/// Hasil penilaian (`payment_receipt.outcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReceiptOutcome {
    /// Mengonfirmasi pesanan.
    Captured,
    /// Pembayaran ganda: RF-12 langsung (US-802 AC6).
    Duplicate,
    /// Nominal berbeda: pesanan tidak dikonfirmasi, menjadi Kedaluwarsa, antrean Keuangan RF-14 (AC3).
    AmountMismatch,
    /// Berhasil setelah kedaluwarsa tanpa slot/stok: RF-13 (AC5).
    LateUnavailable,
}

impl ReceiptOutcome {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Captured => "captured",
            Self::Duplicate => "duplicate",
            Self::AmountMismatch => "amount_mismatch",
            Self::LateUnavailable => "late_unavailable",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (diperlakukan galat data, bukan hasil baru).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "captured" => Some(Self::Captured),
            "duplicate" => Some(Self::Duplicate),
            "amount_mismatch" => Some(Self::AmountMismatch),
            "late_unavailable" => Some(Self::LateUnavailable),
            _ => None,
        }
    }
}

/// Nominal penerimaan yang tidak sah (penerimaan selalu `> 0`, DD A12.5 CHECK).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NonPositiveAmount;

/// Menilai satu penerimaan dana (KEPUTUSAN-695). Urutan:
/// 1. pesanan sudah tertangkap → `duplicate` (dana ini bukan pembayaran pesanan, apa pun nominalnya; RF-12
///    dibuat tanpa menunggu rekonsiliasi, AC6);
/// 2. nominal ≠ total terkunci → `amount_mismatch` (AC3; tidak pernah dikonfirmasi walau slot tersedia);
/// 3. terlambat tanpa slot/stok → `late_unavailable` (AC5);
/// 4. selain itu → `captured`.
///
/// Nominal ≤ 0 ditolak sebagai data rusak (bukan dinilai).
pub fn assess_receipt(facts: ReceiptFacts) -> Result<ReceiptOutcome, NonPositiveAmount> {
    if facts.received.get() <= 0 || facts.expected.get() <= 0 {
        return Err(NonPositiveAmount);
    }
    if facts.order_already_captured {
        return Ok(ReceiptOutcome::Duplicate);
    }
    if facts.received != facts.expected {
        return Ok(ReceiptOutcome::AmountMismatch);
    }
    if facts.lateness == Lateness::LateUnavailable {
        return Ok(ReceiptOutcome::LateUnavailable);
    }
    Ok(ReceiptOutcome::Captured)
}

#[cfg(test)]
mod tests {
    use super::*;
    use AttemptStatus::{Cancelled, Expired, Failed, Pending, Succeeded};

    const ALL: [AttemptStatus; 5] = [Pending, Succeeded, Failed, Expired, Cancelled];

    #[test]
    fn status_codes_round_trip() {
        for s in ALL {
            assert_eq!(AttemptStatus::parse(s.as_str()), Some(s));
        }
    }

    #[test]
    fn unknown_status_code_is_not_parsed() {
        for code in ["", "PENDING", "paid", "refunded", "succeeded "] {
            assert_eq!(AttemptStatus::parse(code), None, "{code:?}");
        }
    }

    // trace: TD-2561 (hasil penerimaan dana dibaca ulang untuk salinan data pribadi; kode tak dikenal = galat data)
    #[test]
    fn receipt_outcome_codes_round_trip_and_unknown_codes_are_not_parsed() {
        for o in [
            ReceiptOutcome::Captured,
            ReceiptOutcome::Duplicate,
            ReceiptOutcome::AmountMismatch,
            ReceiptOutcome::LateUnavailable,
        ] {
            assert_eq!(ReceiptOutcome::parse(o.as_str()), Some(o));
        }
        for code in ["", "Captured", "mismatch", "late", "duplicate "] {
            assert_eq!(ReceiptOutcome::parse(code), None, "{code:?}");
        }
    }

    #[test]
    fn first_version_must_be_pending() {
        let r = AttemptRules;
        assert!(r.allows(None, Pending));
        for s in [Succeeded, Failed, Expired, Cancelled] {
            assert!(!r.allows(None, s), "{s:?}");
        }
    }

    #[test]
    fn transition_table_is_exactly_as_decided() {
        let r = AttemptRules;
        let allowed = [
            (Pending, Succeeded),
            (Pending, Failed),
            (Pending, Expired),
            (Pending, Cancelled),
            (Failed, Succeeded),
            (Expired, Succeeded),
            (Cancelled, Succeeded),
        ];
        for from in ALL {
            for to in ALL {
                assert_eq!(
                    r.allows(Some(from), to),
                    allowed.contains(&(from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
    }

    // trace: US-802 AC2 (Checkout: FAILED tidak mengubah percobaan atau pesanan)
    #[test]
    fn only_successful_payment_has_an_effect() {
        for (kind, effect) in [
            (
                NotificationKind::PaymentSucceeded,
                NotificationEffect::AssessReceipt,
            ),
            (
                NotificationKind::PaymentFailed,
                NotificationEffect::EvidenceOnly,
            ),
            (
                NotificationKind::Unrecognized,
                NotificationEffect::EvidenceOnly,
            ),
        ] {
            assert_eq!(notification_effect(kind), effect, "{kind:?}");
        }
    }

    #[test]
    fn succeeded_is_final() {
        let r = AttemptRules;
        for to in ALL {
            assert!(!r.allows(Some(Succeeded), to), "{to:?}");
        }
    }

    fn facts(expected: i64, received: i64) -> ReceiptFacts {
        ReceiptFacts {
            expected: Idr::new(expected),
            received: Idr::new(received),
            order_already_captured: false,
            lateness: Lateness::OnTime,
        }
    }

    // trace: US-802 AC2
    #[test]
    fn matching_amount_on_time_is_captured() {
        assert_eq!(
            assess_receipt(facts(150_000, 150_000)),
            Ok(ReceiptOutcome::Captured)
        );
    }

    // trace: US-802 AC3
    #[test]
    fn amount_mismatch_is_never_captured() {
        for received in [149_999, 150_001, 1, 300_000] {
            let mut f = facts(150_000, received);
            assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::AmountMismatch));
            f.lateness = Lateness::LateAvailable;
            assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::AmountMismatch));
            f.lateness = Lateness::LateUnavailable;
            assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::AmountMismatch));
        }
    }

    // trace: US-802 AC5
    #[test]
    fn late_payment_depends_on_availability() {
        let mut f = facts(150_000, 150_000);
        f.lateness = Lateness::LateAvailable;
        assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::Captured));
        f.lateness = Lateness::LateUnavailable;
        assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::LateUnavailable));
    }

    // trace: US-802 AC6
    #[test]
    fn payment_for_already_captured_order_is_duplicate_whatever_the_amount() {
        for received in [150_000, 1, 999_999] {
            let mut f = facts(150_000, received);
            f.order_already_captured = true;
            assert_eq!(assess_receipt(f), Ok(ReceiptOutcome::Duplicate));
        }
    }

    #[test]
    fn non_positive_amounts_are_rejected() {
        assert_eq!(assess_receipt(facts(150_000, 0)), Err(NonPositiveAmount));
        assert_eq!(
            assess_receipt(facts(150_000, -150_000)),
            Err(NonPositiveAmount)
        );
        assert_eq!(assess_receipt(facts(0, 0)), Err(NonPositiveAmount));
        assert_eq!(
            assess_receipt(facts(i64::MIN, i64::MIN)),
            Err(NonPositiveAmount)
        );
    }

    #[test]
    fn outcome_codes_match_database_check() {
        assert_eq!(ReceiptOutcome::Captured.as_str(), "captured");
        assert_eq!(ReceiptOutcome::Duplicate.as_str(), "duplicate");
        assert_eq!(ReceiptOutcome::AmountMismatch.as_str(), "amount_mismatch");
        assert_eq!(ReceiptOutcome::LateUnavailable.as_str(), "late_unavailable");
    }
}
