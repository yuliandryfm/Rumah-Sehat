//! Aturan murni refund pasien (US-805, US-806, US-808; PRD §3.5 matriks RF-01..RF-18, AB-30..AB-36; ADR-015 butir 6).
//! Tanpa I/O dan tanpa jam sistem (coding-standards §1.2, §5.7).
//!
//! - Status refund (DD A14.2, §0.9): `processing` (Diproses), `succeeded` (Berhasil), `failed` (Gagal), `needs_review`
//!   (Perlu dicek). Tabel transisi [`RefundRules`]: refund lahir `processing`; `processing` → `succeeded` | `failed` |
//!   `needs_review` (PB-19 habis tanpa konfirmasi penyedia, AB-35); `failed` → `processing` (Keuangan memproses ulang,
//!   AB-32); `needs_review` → `succeeded` | `failed` (setelah status penyedia diketahui; tidak pernah langsung
//!   dieksekusi ulang, AB-35). `succeeded` final.
//! - Rencana refund pembatalan pasien RF-01 ([`plan_patient_cancellation`]): pasien menerima **harga layanan** tanpa
//!   biaya transaksi non-QRIS (PRD §3.5 RF-01, US-806 AC3); kewajiban rekanan = harga rekanan penuh (MDR QRIS tetap
//!   ditanggung rekanan) dan kewajiban Ruang Sehat = margin (AB-34 baris "Pembatalan pasien"). Rumus kelompok penyebab
//!   rekanan/platform memuat "biaya payment gateway yang tidak kembali" `[TIDAK DIKETAHUI]` (AB-34, Tahap 4-5) dan belum
//!   dibangun; pajak dalam refund `[TIDAK DIKETAHUI]` (PRD §3.5 sisa PT-28): hanya layanan "Bebas PPN" yang dapat dibayar
//!   (KEPUTUSAN-1802/1803) sehingga harga terkunci tidak memuat pajak.

use status_flow::TransitionRules;
use time::{Duration, OffsetDateTime};

/// Status refund (`refund_status_event.to_status`, `refund_state.status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefundStatus {
    /// Diproses: dibuat, menunggu atau sedang dieksekusi di penyedia.
    Processing,
    /// Berhasil: dikonfirmasi penyedia.
    Succeeded,
    /// Gagal: penyedia mengembalikan galat; masuk antrean Keuangan (AB-32).
    Failed,
    /// Perlu dicek: Diproses melewati PB-19 tanpa konfirmasi (AB-35).
    NeedsReview,
}

impl RefundStatus {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processing => "processing",
            Self::Succeeded => "succeeded",
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None` (galat data).
    pub fn parse(code: &str) -> Option<Self> {
        match code {
            "processing" => Some(Self::Processing),
            "succeeded" => Some(Self::Succeeded),
            "failed" => Some(Self::Failed),
            "needs_review" => Some(Self::NeedsReview),
            _ => None,
        }
    }
}

/// Tabel transisi refund (lihat dokumentasi modul). Dipakai jalur tulis status `status-flow` (ADR-008 butir 2).
#[derive(Debug, Clone, Copy, Default)]
pub struct RefundRules;

impl TransitionRules<RefundStatus> for RefundRules {
    fn allows(&self, from: Option<RefundStatus>, to: RefundStatus) -> bool {
        use RefundStatus::{Failed, NeedsReview, Processing, Succeeded};
        matches!(
            (from, to),
            (None, Processing)
                | (Some(Processing), Succeeded | Failed | NeedsReview)
                | (Some(Failed), Processing)
                | (Some(NeedsReview), Succeeded | Failed)
        )
    }
}

/// Kejadian refund yang sudah dibangun (kode `refund.refund_case`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundCase {
    /// RF-01: pasien membatalkan paling lambat PB-01 sebelum jadwal.
    PatientCancellation,
}

impl RefundCase {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PatientCancellation => "rf_01",
        }
    }

    /// Kelompok penanggung kewajiban (AB-34; `refund.liability_group`).
    pub const fn liability_group(self) -> &'static str {
        match self {
            Self::PatientCancellation => "patient_cancellation",
        }
    }
}

/// Fakta harga terkunci yang dipakai rencana refund (nilai `order_price_lock` percobaan pembayaran yang ter-capture).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LockedPriceFacts {
    /// Harga rekanan (kewajiban rekanan penuh pada RF-01).
    pub service_partner_total_idr: i64,
    /// Margin Ruang Sehat setelah pembulatan.
    pub service_margin_total_idr: i64,
    /// Harga layanan = harga rekanan + margin.
    pub service_price_total_idr: i64,
    /// Ongkos kirim (harus 0 untuk layanan terjadwal).
    pub shipping_fee_idr: i64,
    /// Biaya transaksi non-QRIS yang dibayar pasien (tidak dikembalikan pada RF-01).
    pub transaction_fee_idr: i64,
    /// Total yang dibayar pasien.
    pub total_idr: i64,
}

/// Rencana refund: nominal ke pasien dan kewajiban per pihak (AB-34).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundPlan {
    /// Nominal yang dikembalikan ke pasien.
    pub amount_idr: i64,
    /// Kewajiban rekanan.
    pub partner_obligation_idr: i64,
    /// Kewajiban Ruang Sehat (margin).
    pub platform_obligation_idr: i64,
}

/// Fakta harga terkunci tidak konsisten atau di luar cakupan RF-01.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    /// Harga layanan tidak sama dengan harga rekanan + margin, angka negatif, atau total tidak cocok.
    InconsistentLock,
    /// Pesanan punya ongkos kirim (produk): RF-11 tidak menyediakan pembatalan, bukan RF-01.
    NotAScheduledService,
}

/// Rencana RF-01 dari harga terkunci. `Ok(None)` = harga layanan Rp0 sehingga tidak ada yang dikembalikan (refund
/// bernominal 0 tidak dibuat, CHECK `amount_idr > 0`).
pub fn plan_patient_cancellation(f: LockedPriceFacts) -> Result<Option<RefundPlan>, PlanError> {
    let consistent = f.service_partner_total_idr >= 0
        && f.service_margin_total_idr >= 0
        && f.shipping_fee_idr >= 0
        && f.transaction_fee_idr >= 0
        && f.service_partner_total_idr
            .checked_add(f.service_margin_total_idr)
            == Some(f.service_price_total_idr)
        && f.service_price_total_idr
            .checked_add(f.shipping_fee_idr)
            .and_then(|v| v.checked_add(f.transaction_fee_idr))
            == Some(f.total_idr);
    if !consistent {
        return Err(PlanError::InconsistentLock);
    }
    if f.shipping_fee_idr != 0 {
        return Err(PlanError::NotAScheduledService);
    }
    if f.service_price_total_idr == 0 {
        return Ok(None);
    }
    Ok(Some(RefundPlan {
        amount_idr: f.service_price_total_idr,
        partner_obligation_idr: f.service_partner_total_idr,
        platform_obligation_idr: f.service_margin_total_idr,
    }))
}

/// Pembatalan "paling lambat PB-01 sebelum jadwal" mendapat refund (RF-01); kurang dari PB-01 tidak (RF-02). Tepat PB-01
/// sebelum jadwal masih RF-01 ("paling lambat"). Jadwal yang sudah mulai bukan pembatalan yang sah (pemanggil menolak
/// sebelum memanggil ini).
pub fn refund_eligible(
    now: OffsetDateTime,
    scheduled_start_at: OffsetDateTime,
    pb_01: Duration,
) -> bool {
    scheduled_start_at - now >= pb_01
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn facts() -> LockedPriceFacts {
        LockedPriceFacts {
            service_partner_total_idr: 100_000,
            service_margin_total_idr: 10_000,
            service_price_total_idr: 110_000,
            shipping_fee_idr: 0,
            transaction_fee_idr: 4_000,
            total_idr: 114_000,
        }
    }

    // trace: PRD §3.5 AB-30..AB-36, AB-35, §3.6 (refund): tabel transisi status refund
    #[test]
    fn refund_status_transitions_follow_the_table() {
        use RefundStatus::{Failed, NeedsReview, Processing, Succeeded};
        let all = [Processing, Succeeded, Failed, NeedsReview];
        for to in all {
            assert_eq!(RefundRules.allows(None, to), to == Processing, "{to:?}");
        }
        let allowed = [
            (Processing, Succeeded),
            (Processing, Failed),
            (Processing, NeedsReview),
            (Failed, Processing),
            (NeedsReview, Succeeded),
            (NeedsReview, Failed),
        ];
        for from in all {
            for to in all {
                assert_eq!(
                    RefundRules.allows(Some(from), to),
                    allowed.contains(&(from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
        // AB-35: "Perlu dicek" tidak pernah langsung kembali ke "Diproses" (tidak dieksekusi ulang tanpa status penyedia).
        assert!(!RefundRules.allows(Some(NeedsReview), Processing));
        // Status akhir.
        for to in all {
            assert!(!RefundRules.allows(Some(Succeeded), to));
        }
    }

    #[test]
    fn status_codes_round_trip_and_unknown_is_rejected() {
        for s in [
            RefundStatus::Processing,
            RefundStatus::Succeeded,
            RefundStatus::Failed,
            RefundStatus::NeedsReview,
        ] {
            assert_eq!(RefundStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(RefundStatus::parse("refunded"), None);
        assert_eq!(RefundStatus::parse(""), None);
    }

    // trace: PRD §3.5 RF-01 "harga layanan; biaya transaksi non-QRIS tidak dikembalikan", AB-34 (pembatalan pasien),
    // US-806 AC3
    #[test]
    fn patient_cancellation_refunds_the_service_price_without_the_transaction_fee() {
        let plan = plan_patient_cancellation(facts()).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 110_000);
        assert_eq!(plan.partner_obligation_idr, 100_000);
        assert_eq!(plan.platform_obligation_idr, 10_000);
        assert_eq!(
            plan.partner_obligation_idr + plan.platform_obligation_idr,
            plan.amount_idr
        );
        assert!(plan.amount_idr < facts().total_idr);
    }

    // trace: US-806 AC3 (QRIS: tanpa biaya transaksi, seluruh pembayaran = harga layanan)
    #[test]
    fn qris_payment_refunds_the_whole_payment() {
        let f = LockedPriceFacts {
            transaction_fee_idr: 0,
            total_idr: 110_000,
            ..facts()
        };
        let plan = plan_patient_cancellation(f).unwrap().unwrap();
        assert_eq!(plan.amount_idr, f.total_idr);
    }

    // trace: CHECK amount_idr > 0 (DD A14.1)
    #[test]
    fn a_free_service_has_nothing_to_refund() {
        let f = LockedPriceFacts {
            service_partner_total_idr: 0,
            service_margin_total_idr: 0,
            service_price_total_idr: 0,
            transaction_fee_idr: 2_500,
            total_idr: 2_500,
            ..facts()
        };
        assert_eq!(plan_patient_cancellation(f), Ok(None));
    }

    // trace: ADR-015 butir 3 (harga terkunci), RF-11 (produk tidak dapat dibatalkan)
    #[test]
    fn inconsistent_or_product_locks_are_refused() {
        let bad = [
            LockedPriceFacts {
                service_price_total_idr: 120_000,
                ..facts()
            },
            LockedPriceFacts {
                total_idr: 110_000,
                ..facts()
            },
            LockedPriceFacts {
                service_margin_total_idr: -1,
                service_partner_total_idr: 110_001,
                ..facts()
            },
            LockedPriceFacts {
                service_partner_total_idr: i64::MAX,
                service_margin_total_idr: 1,
                ..facts()
            },
        ];
        for f in bad {
            assert_eq!(
                plan_patient_cancellation(f),
                Err(PlanError::InconsistentLock)
            );
        }
        let product = LockedPriceFacts {
            shipping_fee_idr: 9_000,
            total_idr: 123_000,
            ..facts()
        };
        assert_eq!(
            plan_patient_cancellation(product),
            Err(PlanError::NotAScheduledService)
        );
    }

    // trace: PRD §3.5 RF-01/RF-02 ("paling lambat PB-01 sebelum jadwal"), US-805 AC1, AC3
    #[test]
    fn cut_off_is_inclusive_at_pb_01_before_the_schedule() {
        let start = datetime!(2027-01-10 09:00 UTC);
        let pb_01 = Duration::hours(24);
        assert!(refund_eligible(start - Duration::hours(48), start, pb_01));
        assert!(refund_eligible(start - Duration::hours(24), start, pb_01));
        assert!(!refund_eligible(
            start - Duration::hours(24) + Duration::seconds(1),
            start,
            pb_01
        ));
        assert!(!refund_eligible(start - Duration::minutes(1), start, pb_01));
    }
}
