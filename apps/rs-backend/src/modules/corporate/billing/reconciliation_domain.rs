//! Aturan murni rekonsiliasi harian pembayaran korporat (CR-057 Paket 5; US-1924 AC1, AC2, AC4; ADR-015 butir 8 dan 9,
//! ADR-036 butir 8). Modul kritis T1 (pembayaran).
//!
//! - [`Finding`] dan [`Severity`]: temuan per percobaan (cek status) atau per tangkapan (biaya), dengan tingkat tetap
//!   per jenis temuan. Tingkat yang sama dikunci CHECK `ck_b2b_pay_recon_item_severity`, sehingga aplikasi tidak dapat
//!   menurunkannya diam-diam. Dana yang ditemukan tanpa notifikasi selalu tinggi (ADR-036 butir 8).
//! - [`fee_finding`]: biaya aktual penyedia dibanding biaya terkunci percobaan (US-1924 AC4). Hanya membandingkan;
//!   tagihan HR dan bagian klinik tidak pernah diubah.
//! - [`period`]: tanggal bisnis dan periode tangkapan per jenis putaran (WIB, ADR-017).
//!
//! Laporan split (US-1924 AC3) belum dibandingkan: sumbernya `[TIDAK DIKETAHUI]` (PT-36). Pencocokan tangkapan dengan
//! jurnal (AC1) menunggu posting jurnal pelunasan korporat (TD-130 bagan akun, TD-131); sampai itu, laporan
//! menyatakan pencocokan jurnal belum tersedia ([`JOURNAL_MATCHING_AVAILABLE`]).

use super::gateway_payment_domain::Assessment;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// Pencocokan tangkapan dengan jurnal belum tersedia: jurnal pelunasan korporat belum diposting (TD-130, TD-131;
/// ADR-036 butir 10). Diubah bersama paket posting jurnal.
pub(in crate::modules::corporate) const JOURNAL_MATCHING_AVAILABLE: bool = false;

/// Perbandingan laporan split belum tersedia: sumber laporan `[TIDAK DIKETAHUI]` (PT-36, US-1924 AC3).
pub(in crate::modules::corporate) const SPLIT_REPORT_AVAILABLE: bool = false;

/// Batas percobaan yang dicek status per putaran (angka teknis; sisanya pada putaran berikutnya, `truncated`).
pub(in crate::modules::corporate) const MAX_STATUS_CHECKS: i64 = 1_000;

/// Batas tangkapan yang dibandingkan biayanya per putaran (angka teknis, `truncated`).
pub(in crate::modules::corporate) const MAX_CAPTURE_CHECKS: i64 = 5_000;

/// Percobaan `expired` tanpa penerimaan tetap dicek status selama jendela ini sesudah masa berlakunya (dana terlambat
/// masih dapat diterima DOKU: transisi `expired → captured`). Angka teknis.
pub(in crate::modules::corporate) const EXPIRED_LOOKBACK: Duration = Duration::days(7);

/// Jenis putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum TriggerKind {
    /// Job harian (tanggal bisnis = kemarin WIB).
    Scheduled,
    /// Dijalankan Keuangan dari Back Office (tanggal bisnis = hari ini WIB sampai saat dijalankan).
    Manual,
}

impl TriggerKind {
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
        }
    }
}

/// Jenis pemeriksaan satu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum CheckKind {
    /// Cek status percobaan yang belum final (AC1, AC2).
    StatusCheck,
    /// Tangkapan pada periode putaran (AC4).
    Capture,
}

impl CheckKind {
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::StatusCheck => "status_check",
            Self::Capture => "capture",
        }
    }
}

/// Tingkat temuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::modules::corporate) enum Severity {
    /// Catatan, tanpa tindakan.
    Info,
    /// Perlu diperiksa Keuangan.
    Warning,
    /// Peringatan tinggi (ADR-036 butir 8).
    High,
}

impl Severity {
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Warning => "warning",
            Self::High => "high",
        }
    }
}

/// Temuan satu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum Finding {
    /// Penyedia: belum dibayar atau status tidak dikenal.
    GatewayPending,
    /// Penyedia: gagal, kedaluwarsa, atau dibatalkan (tanpa dana).
    GatewayNotPaid,
    /// Penyedia: dana dikembalikan.
    GatewayRefunded,
    /// Cek status gagal (tidak terjangkau, habis waktu, jawaban tidak terbaca) atau dibayar tanpa nominal sah.
    StatusCheckFailed,
    /// Dana tanpa notifikasi ditemukan dan invoice Lunas lewat penerima kanal yang sama (AC2).
    SettledWithoutNotification,
    /// Dana tanpa notifikasi ditemukan, tercatat untuk antrean Keuangan tanpa ubah status (nominal berbeda, dana kedua,
    /// sesudah batal; US-1922 AC4).
    ReceiptWithoutNotification,
    /// Penerimaan untuk percobaan ini sudah tercatat lebih dulu (notifikasi diproses bersamaan).
    AlreadyRecorded,
    /// Dana ditemukan tetapi penerima kanal menolak atau tidak tersedia: belum tercatat.
    SettlementFailed,
    /// Biaya aktual sama dengan biaya terkunci.
    FeeMatched,
    /// Biaya aktual berbeda dari biaya terkunci (AC4).
    FeeDifference,
    /// Biaya aktual belum tersedia (sumber laporan PT-36).
    FeeUnavailable,
}

impl Finding {
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::GatewayPending => "gateway_pending",
            Self::GatewayNotPaid => "gateway_not_paid",
            Self::GatewayRefunded => "gateway_refunded",
            Self::StatusCheckFailed => "status_check_failed",
            Self::SettledWithoutNotification => "settled_without_notification",
            Self::ReceiptWithoutNotification => "receipt_without_notification",
            Self::AlreadyRecorded => "already_recorded",
            Self::SettlementFailed => "settlement_failed",
            Self::FeeMatched => "fee_matched",
            Self::FeeDifference => "fee_difference",
            Self::FeeUnavailable => "fee_unavailable",
        }
    }

    #[cfg(test)]
    const ALL: [Self; 11] = [
        Self::GatewayPending,
        Self::GatewayNotPaid,
        Self::GatewayRefunded,
        Self::StatusCheckFailed,
        Self::SettledWithoutNotification,
        Self::ReceiptWithoutNotification,
        Self::AlreadyRecorded,
        Self::SettlementFailed,
        Self::FeeMatched,
        Self::FeeDifference,
        Self::FeeUnavailable,
    ];

    #[cfg(test)]
    fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.as_str() == code)
    }

    /// Tingkat tetap per jenis (sama dengan CHECK `ck_b2b_pay_recon_item_severity`).
    pub(in crate::modules::corporate) const fn severity(self) -> Severity {
        match self {
            Self::GatewayRefunded
            | Self::SettledWithoutNotification
            | Self::ReceiptWithoutNotification
            | Self::SettlementFailed => Severity::High,
            Self::StatusCheckFailed | Self::FeeDifference => Severity::Warning,
            Self::GatewayPending
            | Self::GatewayNotPaid
            | Self::AlreadyRecorded
            | Self::FeeMatched
            | Self::FeeUnavailable => Severity::Info,
        }
    }

    /// Jenis pemeriksaan yang boleh menghasilkan temuan ini (CHECK `ck_b2b_pay_recon_item_finding`).
    #[cfg(test)]
    const fn check_kind(self) -> CheckKind {
        match self {
            Self::FeeMatched | Self::FeeDifference | Self::FeeUnavailable => CheckKind::Capture,
            _ => CheckKind::StatusCheck,
        }
    }
}

/// Temuan dari penerima kanal untuk dana tanpa notifikasi (AC2).
pub(in crate::modules::corporate) const fn settlement_finding(
    outcome: Option<Option<Assessment>>,
) -> Finding {
    match outcome {
        // Penerima tidak tersedia (galat sementara) atau menolak.
        None => Finding::SettlementFailed,
        // Penerimaan sudah ada (notifikasi atau rekonsiliasi lain lebih dulu).
        Some(None) => Finding::AlreadyRecorded,
        Some(Some(Assessment::Capturable)) => Finding::SettledWithoutNotification,
        Some(Some(_)) => Finding::ReceiptWithoutNotification,
    }
}

/// Temuan biaya (AC4): `None` = biaya aktual belum tersedia.
pub(in crate::modules::corporate) const fn fee_finding(
    locked: i64,
    actual: Option<i64>,
) -> Finding {
    match actual {
        None => Finding::FeeUnavailable,
        Some(a) if a == locked => Finding::FeeMatched,
        Some(_) => Finding::FeeDifference,
    }
}

/// Biaya terkunci yang dibandingkan dengan biaya aktual penyedia: metode non-QRIS = biaya yang dibayar HR
/// (`fee_idr`); QRIS = potongan MDR dari bagian klinik (`qris_mdr_idr`) karena HR tidak dikenai biaya (ADR-036 butir 1
/// dan 5).
pub(in crate::modules::corporate) const fn locked_fee(
    qris: bool,
    fee_idr: i64,
    qris_mdr_idr: i64,
) -> i64 {
    if qris { qris_mdr_idr } else { fee_idr }
}

fn wib() -> UtcOffset {
    UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC)
}

fn wib_midnight(d: Date) -> OffsetDateTime {
    PrimitiveDateTime::new(d, Time::MIDNIGHT).assume_offset(wib())
}

/// Tanggal bisnis dan periode tangkapan `[start, end)` putaran pada instan `now`:
/// - terjadwal: kemarin WIB, satu hari penuh;
/// - manual: hari ini WIB, dari 00.00 WIB sampai `now` (paling sedikit satu detik).
///
/// `None` hanya pada batas kalender yang tidak dapat dihitung.
pub(in crate::modules::corporate) fn period(
    kind: TriggerKind,
    now: OffsetDateTime,
) -> Option<(Date, OffsetDateTime, OffsetDateTime)> {
    let today = now.to_offset(wib()).date();
    match kind {
        TriggerKind::Scheduled => {
            let day = today.previous_day()?;
            Some((day, wib_midnight(day), wib_midnight(today)))
        }
        TriggerKind::Manual => {
            let start = wib_midnight(today);
            let end = if now > start {
                now
            } else {
                start + Duration::SECOND
            };
            Some((today, start, end))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: US-1924 AC1, ADR-036 butir 8 (dana tanpa notifikasi = peringatan tinggi; tingkat sama dengan CHECK DB)
    #[test]
    fn severities_are_fixed_per_finding() {
        use Finding::*;
        for f in [
            GatewayRefunded,
            SettledWithoutNotification,
            ReceiptWithoutNotification,
            SettlementFailed,
        ] {
            assert_eq!(f.severity(), Severity::High, "{f:?}");
        }
        for f in [StatusCheckFailed, FeeDifference] {
            assert_eq!(f.severity(), Severity::Warning, "{f:?}");
        }
        for f in [
            GatewayPending,
            GatewayNotPaid,
            AlreadyRecorded,
            FeeMatched,
            FeeUnavailable,
        ] {
            assert_eq!(f.severity(), Severity::Info, "{f:?}");
        }
        for f in Finding::ALL {
            assert_eq!(Finding::parse(f.as_str()), Some(f));
        }
        assert_eq!(Finding::parse("fee_ok"), None);
        assert_eq!(FeeDifference.check_kind(), CheckKind::Capture);
        assert_eq!(
            SettledWithoutNotification.check_kind(),
            CheckKind::StatusCheck
        );
    }

    // trace: US-1924 AC2 (penilaian penerima menentukan temuan; tidak ada pelunasan ganda = AlreadyRecorded)
    #[test]
    fn settlement_outcomes_map_to_findings() {
        assert_eq!(
            settlement_finding(Some(Some(Assessment::Capturable))),
            Finding::SettledWithoutNotification
        );
        for a in [
            Assessment::AmountMismatch,
            Assessment::DuplicateAfterCapture,
            Assessment::AfterCancellation,
            Assessment::ManualTransferPresent,
        ] {
            assert_eq!(
                settlement_finding(Some(Some(a))),
                Finding::ReceiptWithoutNotification
            );
        }
        assert_eq!(settlement_finding(Some(None)), Finding::AlreadyRecorded);
        assert_eq!(settlement_finding(None), Finding::SettlementFailed);
    }

    // trace: US-1924 AC4 (selisih biaya aktual vs terkunci hanya ditandai)
    #[test]
    fn fee_comparison_uses_the_locked_charge_of_the_method() {
        assert_eq!(fee_finding(4_000, None), Finding::FeeUnavailable);
        assert_eq!(fee_finding(4_000, Some(4_000)), Finding::FeeMatched);
        assert_eq!(fee_finding(4_000, Some(4_440)), Finding::FeeDifference);
        assert_eq!(fee_finding(0, Some(1)), Finding::FeeDifference);
        assert_eq!(locked_fee(true, 0, 8_547), 8_547);
        assert_eq!(locked_fee(false, 4_000, 0), 4_000);
    }

    // trace: US-1924 AC1 (job harian = kemarin WIB; dua zona waktu Indonesia, ADR-017)
    #[test]
    fn scheduled_period_is_yesterday_wib_and_manual_is_today_so_far() {
        // 2026-12-16 23.30 WIB = 16.30 UTC; dari WITA (UTC+8) instan yang sama = 2026-12-17 00.30 WITA.
        let now = datetime!(2026-12-16 16:30 UTC);
        let (d, s, e) = period(TriggerKind::Scheduled, now).unwrap();
        assert_eq!(d, time::macros::date!(2026 - 12 - 15));
        assert_eq!(s, datetime!(2026-12-14 17:00 UTC));
        assert_eq!(e, datetime!(2026-12-15 17:00 UTC));
        let wita = now.to_offset(UtcOffset::from_hms(8, 0, 0).unwrap());
        assert_eq!(period(TriggerKind::Scheduled, wita).unwrap().0, d);
        let (d, s, e) = period(TriggerKind::Manual, now).unwrap();
        assert_eq!(d, time::macros::date!(2026 - 12 - 16));
        assert_eq!(s, datetime!(2026-12-15 17:00 UTC));
        assert_eq!(e, now);
        // Tepat 00.00 WIB: periode tetap tidak kosong.
        let midnight = datetime!(2026-12-15 17:00 UTC);
        let (_, s, e) = period(TriggerKind::Manual, midnight).unwrap();
        assert!(e > s);
        // 00.10 WIB: putaran terjadwal untuk hari sebelumnya.
        let (d, _, _) = period(TriggerKind::Scheduled, datetime!(2026-12-15 17:10 UTC)).unwrap();
        assert_eq!(d, time::macros::date!(2026 - 12 - 15));
    }
}
