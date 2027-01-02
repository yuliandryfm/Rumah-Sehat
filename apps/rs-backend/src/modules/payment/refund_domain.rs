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
//!   ditanggung rekanan) dan kewajiban Ruang Sehat = margin (AB-34 baris "Pembatalan pasien").
//! - Rencana refund kelompok penyebab platform ([`plan_platform_cause`], RF-07 klaim disetujui, US-807 AC3): pasien
//!   menerima seluruh pembayaran; kewajiban rekanan = bagian yang diterimanya (harga rekanan dikurangi MDR QRIS). Bagian
//!   Ruang Sehat (margin + "biaya payment gateway yang tidak kembali", nominalnya `[TIDAK DIKETAHUI]`, AB-34) tidak
//!   dicatat sebagai baris kewajiban. Kelompok penyebab rekanan lain (RF-06/RF-10/RF-17) belum dibangun (RF-04 di butir berikut); pajak dalam refund `[TIDAK DIKETAHUI]` (PRD §3.5 sisa PT-28): hanya layanan "Bebas PPN" yang dapat dibayar
//!   (KEPUTUSAN-1802/1803) sehingga harga terkunci tidak memuat pajak.
//! - Rencana refund kelompok "Penyebab rekanan" RF-04 ([`plan_partner_cause_full_refund`], US-307 AC1): pasien menerima
//!   **seluruh pembayaran** (harga layanan + biaya transaksi non-QRIS; PRD §3.5) dan kewajiban Ruang Sehat = margin
//!   (AB-34 kolom "Kewajiban Ruang Sehat"). Karena kewajiban Ruang Sehat tidak punya tabel dan dihitung sebagai nominal
//!   refund dikurangi kewajiban rekanan (migrasi 20261225100000), kewajiban rekanan = seluruh pembayaran − margin = harga
//!   rekanan + biaya transaksi. Ini sama dengan rumus AB-34 bila biaya payment gateway tidak dikembalikan penyedia (PRD:
//!   "untuk QRIS hasilnya sama dengan harga rekanan penuh bila MDR tidak dikembalikan"); bila penyedia ternyata
//!   mengembalikan sebagian biaya, kewajiban rekanan lebih kecil `[TIDAK DIKETAHUI]` (AB-34, TD-1605) dan Keuangan
//!   mengoreksinya lewat pembalikan dan terbit ulang kewajiban (TD-2740).
//! - Rencana refund dana yang tidak menjadi pembayaran pesanan RF-12/RF-13/RF-14 ([`plan_unconfirmed_receipt`], US-802
//!   AC3/AC5/AC6, US-806 AC1; AB-36, KEPUTUSAN-67): pasien menerima **seluruh dana yang diterima** (PRD §3.5 "seluruh
//!   pembayaran ganda", "seluruh pembayaran", "seluruh nominal yang diterima"), kelompok penyebab platform. Kewajiban
//!   rekanan = bagian yang benar-benar diterimanya dari pembayaran itu (AB-34) = Rp0: dana ini tidak pernah menjadi
//!   tangkapan pesanan (`payment_capture`), dan kanal pasien tidak membagi dana di penyedia (`CreatePayment.settlement`
//!   kosong, KEPUTUSAN-1801), sehingga tidak ada bagian yang sampai ke rekanan. Seluruh nominal menjadi kewajiban Ruang
//!   Sehat; rincian biaya payment gateway yang tidak kembali di dalamnya `[TIDAK DIKETAHUI]` (AB-34) tidak mengubah
//!   nominal ke pasien maupun kewajiban rekanan. Bila pembagian dana di penyedia (US-803) kelak dibangun, rumus ini
//!   wajib ditinjau ulang.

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
    /// RF-04: tenaga kesehatan tidak hadir di sesi konsultasi (US-307 AC1/AC3), otomatis.
    HealthWorkerNoShow,
    /// RF-07: layanan gagal karena gangguan platform Ruang Sehat, klaim disetujui (US-807 AC3).
    PlatformFailureClaim,
    /// RF-12: pembayaran ganda (dana `duplicate`), otomatis saat notifikasi berhasil kedua diterima (US-802 AC6).
    DuplicatePayment,
    /// RF-13: dana berhasil sesudah pesanan kedaluwarsa dan slot/stok tidak tersedia (dana `late_unavailable`),
    /// otomatis (US-802 AC5).
    LateUnavailable,
    /// RF-14: nominal notifikasi tidak sama dengan nominal pesanan (dana `amount_mismatch`); dibuat Keuangan dalam PB-16
    /// atau otomatis sesudah PB-16 habis (US-802 AC3).
    AmountMismatch,
}

impl RefundCase {
    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::PatientCancellation => "rf_01",
            Self::HealthWorkerNoShow => "rf_04",
            Self::PlatformFailureClaim => "rf_07",
            Self::DuplicatePayment => "rf_12",
            Self::LateUnavailable => "rf_13",
            Self::AmountMismatch => "rf_14",
        }
    }

    /// Kasus refund untuk hasil penilaian dana (`payment_receipt.outcome`) yang tidak menjadi pembayaran pesanan;
    /// `captured` dan kode lain = `None` (DB: `ck_refund_receipt_outcome`).
    pub fn for_unconfirmed_outcome(outcome: &str) -> Option<Self> {
        match outcome {
            "duplicate" => Some(Self::DuplicatePayment),
            "late_unavailable" => Some(Self::LateUnavailable),
            "amount_mismatch" => Some(Self::AmountMismatch),
            _ => None,
        }
    }

    /// Kelompok penanggung kewajiban (AB-34; `refund.liability_group`). RF-07 = penyebab platform (PRD §3.5; CHECK
    /// `ck_refund_rf_07_platform_cause`).
    pub const fn liability_group(self) -> &'static str {
        match self {
            Self::PatientCancellation => "patient_cancellation",
            Self::HealthWorkerNoShow => "partner_cause",
            Self::PlatformFailureClaim
            | Self::DuplicatePayment
            | Self::LateUnavailable
            | Self::AmountMismatch => "platform_cause",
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

/// Fakta harga terkunci konsisten: tidak negatif, harga layanan = harga rekanan + margin, dan total = harga layanan +
/// ongkos kirim + biaya transaksi; selain itu [`PlanError::InconsistentLock`]. Ongkos kirim (produk) =
/// [`PlanError::NotAScheduledService`].
fn scheduled_service_lock(f: &LockedPriceFacts) -> Result<(), PlanError> {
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
    Ok(())
}

/// Rencana RF-01 dari harga terkunci. `Ok(None)` = harga layanan Rp0 sehingga tidak ada yang dikembalikan (refund
/// bernominal 0 tidak dibuat, CHECK `amount_idr > 0`).
pub fn plan_patient_cancellation(f: LockedPriceFacts) -> Result<Option<RefundPlan>, PlanError> {
    scheduled_service_lock(&f)?;
    if f.service_price_total_idr == 0 {
        return Ok(None);
    }
    Ok(Some(RefundPlan {
        amount_idr: f.service_price_total_idr,
        partner_obligation_idr: f.service_partner_total_idr,
        platform_obligation_idr: f.service_margin_total_idr,
    }))
}

/// Rencana refund kelompok "Penyebab rekanan" dari harga terkunci (RF-04, lihat dokumentasi modul): nominal = seluruh
/// pembayaran, kewajiban Ruang Sehat = margin, kewajiban rekanan = sisanya. `Ok(None)` = tidak ada yang dibayar (total
/// Rp0; refund bernominal 0 tidak dibuat).
pub fn plan_partner_cause_full_refund(
    f: LockedPriceFacts,
) -> Result<Option<RefundPlan>, PlanError> {
    scheduled_service_lock(&f)?;
    if f.total_idr == 0 {
        return Ok(None);
    }
    Ok(Some(RefundPlan {
        amount_idr: f.total_idr,
        partner_obligation_idr: f.total_idr - f.service_margin_total_idr,
        platform_obligation_idr: f.service_margin_total_idr,
    }))
}

/// Fakta harga terkunci untuk refund kelompok penyebab platform: total yang dibayar pasien dan bagian rekanan yang benar-benar
/// diterimanya (`order_price_lock.expected_partner_share_idr` = harga rekanan dikurangi MDR QRIS; AB-22, KEPUTUSAN-1802).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformCauseFacts {
    /// Harga rekanan terkunci.
    pub service_partner_total_idr: i64,
    /// MDR QRIS yang dipotong dari bagian rekanan (`None` untuk metode non-QRIS).
    pub expected_mdr_idr: Option<i64>,
    /// Bagian rekanan yang diterimanya.
    pub expected_partner_share_idr: i64,
    /// Total yang dibayar pasien.
    pub total_idr: i64,
}

/// Rencana refund kelompok penyebab platform (RF-07 klaim disetujui; PRD §3.5 matriks RF-07 "seluruh pembayaran", AB-34
/// baris "Penyebab platform"): pasien menerima **seluruh pembayaran** (termasuk biaya transaksi), kewajiban rekanan =
/// bagian yang benar-benar diterimanya dari pembayaran itu (harga rekanan dikurangi MDR bila QRIS), dan Ruang Sehat
/// menanggung sisanya (margin + semua biaya payment gateway yang tidak kembali). `total_idr` wajib sama dengan dana yang
/// ditangkap (diperiksa pemanggil). `Ok(None)` = pembayaran Rp0 (refund bernominal 0 tidak dibuat).
pub fn plan_platform_cause(f: PlatformCauseFacts) -> Result<Option<RefundPlan>, PlanError> {
    let mdr = f.expected_mdr_idr.unwrap_or(0);
    let consistent = f.service_partner_total_idr >= 0
        && mdr >= 0
        && f.expected_partner_share_idr >= 0
        && f.total_idr >= 0
        && f.service_partner_total_idr.checked_sub(mdr) == Some(f.expected_partner_share_idr)
        && f.expected_partner_share_idr <= f.total_idr;
    if !consistent {
        return Err(PlanError::InconsistentLock);
    }
    if f.total_idr == 0 {
        return Ok(None);
    }
    Ok(Some(RefundPlan {
        amount_idr: f.total_idr,
        partner_obligation_idr: f.expected_partner_share_idr,
        platform_obligation_idr: f.total_idr - f.expected_partner_share_idr,
    }))
}

/// Rencana refund RF-12/RF-13/RF-14 atas dana `amount_received_idr` yang tidak menjadi pembayaran pesanan (lihat
/// dokumentasi modul): nominal = seluruh dana diterima, kewajiban rekanan Rp0, kewajiban Ruang Sehat = seluruhnya.
/// Negatif = [`PlanError::InconsistentLock`] (data rusak); Rp0 = `Ok(None)` (refund bernominal 0 tidak dibuat).
pub fn plan_unconfirmed_receipt(amount_received_idr: i64) -> Result<Option<RefundPlan>, PlanError> {
    if amount_received_idr < 0 {
        return Err(PlanError::InconsistentLock);
    }
    if amount_received_idr == 0 {
        return Ok(None);
    }
    Ok(Some(RefundPlan {
        amount_idr: amount_received_idr,
        partner_obligation_idr: 0,
        platform_obligation_idr: amount_received_idr,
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

    // trace: PRD §3.5 RF-04 "seluruh pembayaran", AB-34 kelompok penyebab rekanan (kewajiban Ruang Sehat = margin),
    // US-307 AC1; kasus dan kelompok cocok dengan CHECK DD A14.1
    #[test]
    fn health_worker_no_show_refunds_the_whole_payment_and_the_platform_bears_the_margin() {
        let plan = plan_partner_cause_full_refund(facts()).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 114_000, "termasuk biaya transaksi");
        assert_eq!(plan.platform_obligation_idr, 10_000);
        assert_eq!(plan.partner_obligation_idr, 104_000);
        assert_eq!(
            plan.partner_obligation_idr + plan.platform_obligation_idr,
            plan.amount_idr
        );
        // QRIS (tanpa biaya transaksi): kewajiban rekanan = harga rekanan penuh (PRD AB-34).
        let qris = LockedPriceFacts {
            transaction_fee_idr: 0,
            total_idr: 110_000,
            ..facts()
        };
        let plan = plan_partner_cause_full_refund(qris).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 110_000);
        assert_eq!(plan.partner_obligation_idr, 100_000);
        assert_eq!(RefundCase::HealthWorkerNoShow.as_str(), "rf_04");
        assert_eq!(
            RefundCase::HealthWorkerNoShow.liability_group(),
            "partner_cause"
        );
        // Total Rp0 = tanpa refund; kunci rusak dan produk ditolak sama seperti RF-01.
        let free = LockedPriceFacts {
            service_partner_total_idr: 0,
            service_margin_total_idr: 0,
            service_price_total_idr: 0,
            transaction_fee_idr: 0,
            total_idr: 0,
            ..facts()
        };
        assert_eq!(plan_partner_cause_full_refund(free), Ok(None));
        let broken = LockedPriceFacts {
            total_idr: 110_000,
            ..facts()
        };
        assert_eq!(
            plan_partner_cause_full_refund(broken),
            Err(PlanError::InconsistentLock)
        );
        let product = LockedPriceFacts {
            shipping_fee_idr: 9_000,
            total_idr: 123_000,
            ..facts()
        };
        assert_eq!(
            plan_partner_cause_full_refund(product),
            Err(PlanError::NotAScheduledService)
        );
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

    fn platform() -> PlatformCauseFacts {
        PlatformCauseFacts {
            service_partner_total_idr: 100_000,
            expected_mdr_idr: None,
            expected_partner_share_idr: 100_000,
            total_idr: 114_000,
        }
    }

    // trace: PRD §3.5 RF-07 "seluruh pembayaran, penyebab platform", AB-34 baris penyebab platform, US-807 AC3
    #[test]
    fn platform_cause_refunds_the_whole_payment_and_the_partner_returns_what_it_received() {
        let plan = plan_platform_cause(platform()).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 114_000);
        assert_eq!(plan.partner_obligation_idr, 100_000);
        // Margin + biaya transaksi yang tidak kembali ditanggung Ruang Sehat.
        assert_eq!(plan.platform_obligation_idr, 14_000);
        assert_eq!(RefundCase::PlatformFailureClaim.as_str(), "rf_07");
        assert_eq!(
            RefundCase::PlatformFailureClaim.liability_group(),
            "platform_cause"
        );
        // QRIS: MDR dipotong dari bagian rekanan, jadi kewajiban rekanan = harga rekanan dikurangi MDR.
        let qris = PlatformCauseFacts {
            expected_mdr_idr: Some(770),
            expected_partner_share_idr: 99_230,
            total_idr: 110_000,
            ..platform()
        };
        let plan = plan_platform_cause(qris).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 110_000);
        assert_eq!(plan.partner_obligation_idr, 99_230);
        assert_eq!(plan.platform_obligation_idr, 10_770);
    }

    // trace: ADR-015 butir 3 (harga terkunci konsisten), CHECK amount_idr > 0
    #[test]
    fn platform_cause_refuses_inconsistent_locks_and_skips_free_orders() {
        for bad in [
            PlatformCauseFacts {
                expected_partner_share_idr: 99_000,
                ..platform()
            },
            PlatformCauseFacts {
                expected_mdr_idr: Some(-1),
                expected_partner_share_idr: 100_001,
                ..platform()
            },
            PlatformCauseFacts {
                total_idr: 90_000,
                ..platform()
            },
            PlatformCauseFacts {
                service_partner_total_idr: i64::MIN,
                expected_mdr_idr: Some(1),
                ..platform()
            },
        ] {
            assert_eq!(plan_platform_cause(bad), Err(PlanError::InconsistentLock));
        }
        let free = PlatformCauseFacts {
            service_partner_total_idr: 0,
            expected_mdr_idr: None,
            expected_partner_share_idr: 0,
            total_idr: 0,
        };
        assert_eq!(plan_platform_cause(free), Ok(None));
    }

    // trace: PRD §3.5 RF-12/RF-13/RF-14 (seluruh dana diterima, penyebab platform), AB-34 (rekanan tidak menerima bagian
    // dari dana yang tidak menjadi pembayaran pesanan), AB-36; CHECK amount_idr > 0
    #[test]
    fn unconfirmed_receipts_refund_everything_received_and_the_partner_owes_nothing() {
        let plan = plan_unconfirmed_receipt(114_001).unwrap().unwrap();
        assert_eq!(plan.amount_idr, 114_001);
        assert_eq!(plan.partner_obligation_idr, 0);
        assert_eq!(plan.platform_obligation_idr, 114_001);
        assert_eq!(plan_unconfirmed_receipt(0), Ok(None));
        assert_eq!(
            plan_unconfirmed_receipt(-1),
            Err(PlanError::InconsistentLock)
        );
        for (outcome, case, code) in [
            ("duplicate", RefundCase::DuplicatePayment, "rf_12"),
            ("late_unavailable", RefundCase::LateUnavailable, "rf_13"),
            ("amount_mismatch", RefundCase::AmountMismatch, "rf_14"),
        ] {
            assert_eq!(RefundCase::for_unconfirmed_outcome(outcome), Some(case));
            assert_eq!(case.as_str(), code);
            assert_eq!(case.liability_group(), "platform_cause");
        }
        for other in ["captured", "", "DUPLICATE", "refunded"] {
            assert_eq!(RefundCase::for_unconfirmed_outcome(other), None, "{other}");
        }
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
