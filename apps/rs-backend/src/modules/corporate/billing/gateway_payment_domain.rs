//! Aturan murni pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3; US-1921, US-1922; ADR-036 butir 1,
//! 2, 5, 6, 7). Tanpa I/O dan tanpa jam sistem (coding-standards §1.2, §5.7).
//!
//! - Status percobaan ([`AttemptStatus`], tabel transisi [`AttemptRules`] = trigger `fn_b2b_pay_attempt_status_chain`).
//! - Referensi DOKU per percobaan `KP-YYMMDD-XXXXXX` ([`attempt_ref`], ADR-036 butir 6).
//! - Masa berlaku instruksi ([`instruction_minutes`], `[USER]` Q2 = A, PB-26): nilai terkecil antara batas konfigurasi
//!   (batas DOKU per metode `[TIDAK DIKETAHUI]`, PT-36) dan sisa waktu sampai akhir hari jatuh tempo WIB.
//! - Bagian klinik dan penjaga split ([`split_plan`], ADR-036 butir 1-2) di atas fungsi Paket 1C: bagian klinik =
//!   (harga klinik x jumlah ditagih) + PPN bagian klinik - MDR QRIS terkonfigurasi; wajib positif, tidak melebihi
//!   perkiraan Net Settlement, dan lebih kecil dari nominal (split yang tidak muat tidak dijalankan DOKU `[SRC-1946]`).
//! - Penilaian dana masuk ([`assess`], ADR-036 butir 7, US-1922 AC4).

use crate::modules::payment::api::{
    CorporateMethodCharge, MAX_ORDER_AMOUNT_IDR, clinic_share_fits, corporate_clinic_share,
};
use foundation::Idr;
use status_flow::TransitionRules;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// Status percobaan (`b2b_payment_attempt_status_event.to_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum AttemptStatus {
    /// Percobaan dan instruksi split tercatat, DOKU belum menjawab sukses.
    Created,
    /// Halaman pembayaran DOKU sudah dibuat.
    InstructionIssued,
    /// Dana melunasi invoice (tangkapan).
    Captured,
    /// Masa berlaku habis tanpa dana.
    Expired,
    /// DOKU menolak pembuatan pembayaran.
    Failed,
    /// Ditutup sebelum dibayar: HR mengganti metode selama instruksi masih berlaku (alasan `method_switched`, pelaku HR;
    /// owner 2026-12-18), atau invoice dilunasi lewat percobaan lain (alasan `invoice_paid`, pelaku sistem).
    Cancelled,
}

impl AttemptStatus {
    /// Semua status.
    pub(in crate::modules::corporate) const ALL: [Self; 6] = [
        Self::Created,
        Self::InstructionIssued,
        Self::Captured,
        Self::Expired,
        Self::Failed,
        Self::Cancelled,
    ];

    /// Kode database.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::InstructionIssued => "instruction_issued",
            Self::Captured => "captured",
            Self::Expired => "expired",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Mengurai kode database.
    pub(in crate::modules::corporate) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == code)
    }

    /// Status aktif (satu per invoice, `uqp_b2b_pay_attempt_state_active`).
    pub(in crate::modules::corporate) const fn is_open(self) -> bool {
        matches!(self, Self::Created | Self::InstructionIssued)
    }
}

/// Tabel transisi percobaan (sama dengan trigger `fn_b2b_pay_attempt_status_chain`):
/// - versi 1 selalu `created` (dicatat sebelum DOKU dipanggil, ADR-015 butir 5);
/// - `created` → `instruction_issued` | `failed` (DOKU menolak) | `expired` | `captured` (dana masuk walau jawaban
///   pembuatan tidak sampai) | `cancelled` (HR mengganti metode, atau invoice dilunasi lewat percobaan lain);
/// - `instruction_issued` → `captured` | `expired` | `failed` | `cancelled`;
/// - `cancelled` → `captured`: dana yang tetap dibayarkan ke instruksi yang diganti HR (DOKU Checkout tidak dapat
///   membatalkannya) melunasi invoice yang belum dibayar (owner 2026-12-18 jawaban B, TD-756(d)); instruksi pengganti
///   yang masih aktif ditutup `cancelled` alasan `invoice_paid` di transaksi yang sama (`gateway_payment_sink`). Lapis DB
///   membatasi asal ini pada pembatalan beralasan `method_switched`;
/// - `expired` → `captured`: dana yang tetap diterima DOKU tidak boleh hilang dari catatan; nasib invoice diputuskan
///   [`assess`].
#[derive(Debug, Clone, Copy, Default)]
pub(in crate::modules::corporate) struct AttemptRules;

impl TransitionRules<AttemptStatus> for AttemptRules {
    fn allows(&self, from: Option<AttemptStatus>, to: AttemptStatus) -> bool {
        use AttemptStatus as S;
        matches!(
            (from, to),
            (None, S::Created)
                | (
                    Some(S::Created),
                    S::InstructionIssued | S::Failed | S::Expired | S::Captured | S::Cancelled
                )
                | (
                    Some(S::InstructionIssued),
                    S::Captured | S::Expired | S::Failed | S::Cancelled
                )
                | (Some(S::Expired | S::Cancelled), S::Captured)
        )
    }
}

/// Alfabet 32 karakter (skema fisik §8, KEPUTUSAN-107/1320).
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Referensi DOKU `KP-YYMMDD-XXXXXX` dari tanggal WIB (jam database transaksi pembuatan, sama dengan CHECK
/// `ck_b2b_pay_attempt_gateway_order_ref_date`) dan enam byte acak RNG.
pub(in crate::modules::corporate) fn attempt_ref(date_wib: Date, random: [u8; 6]) -> String {
    let mut s = format!(
        "KP-{:02}{:02}{:02}-",
        date_wib.year().rem_euclid(100),
        u8::from(date_wib.month()),
        date_wib.day()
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

fn wib() -> UtcOffset {
    UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC)
}

/// Akhir hari jatuh tempo WIB (00.00 WIB hari berikutnya; KEPUTUSAN-1322).
pub(in crate::modules::corporate) fn due_end(due_date: Date) -> Option<OffsetDateTime> {
    let next = due_date.next_day()?;
    Some(PrimitiveDateTime::new(next, Time::MIDNIGHT).assume_offset(wib()))
}

/// Masa berlaku instruksi dalam menit (`payment.payment_due_date` `[SRC-1947]`, `[USER]` Q2 = A): minimum dari
/// `max_minutes` dan menit penuh tersisa sampai akhir hari jatuh tempo WIB. `None` = kurang dari satu menit tersisa
/// (invoice sudah atau hampir lewat jatuh tempo: tidak dapat dibuatkan instruksi, US-1921 AC4, US-1909 AC9).
pub(in crate::modules::corporate) fn instruction_minutes(
    now: OffsetDateTime,
    due_date: Date,
    max_minutes: u32,
) -> Option<u32> {
    let end = due_end(due_date)?;
    let left = (end - now).whole_minutes();
    if left < 1 || max_minutes == 0 {
        return None;
    }
    let left = u32::try_from(left).unwrap_or(u32::MAX);
    Some(left.min(max_minutes))
}

/// Instan kedaluwarsa instruksi dari `now` dan menitnya.
pub(in crate::modules::corporate) fn expires_at(
    now: OffsetDateTime,
    minutes: u32,
) -> OffsetDateTime {
    now + Duration::minutes(i64::from(minutes))
}

/// Rencana nominal satu percobaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) struct SplitPlan {
    /// Nominal invoice (tidak berubah, `[USER]` P4).
    pub(in crate::modules::corporate) invoice_amount: Idr,
    /// Biaya HR.
    pub(in crate::modules::corporate) fee: Idr,
    /// Nominal dibayar = invoice + biaya.
    pub(in crate::modules::corporate) amount: Idr,
    /// MDR QRIS terkonfigurasi (0 untuk non-QRIS).
    pub(in crate::modules::corporate) qris_mdr: Idr,
    /// Bagian klinik `FIX`.
    pub(in crate::modules::corporate) clinic_share: Idr,
}

/// Alasan metode tidak dapat ditawarkan (tanpa sebab internal ke HR; dicatat di log untuk Keuangan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum SplitRefusal {
    /// Bagian klinik tidak positif, tidak muat dalam perkiraan Net Settlement, atau tidak lebih kecil dari nominal
    /// (ADR-036 butir 2; split yang tidak muat tidak dijalankan DOKU dan dana jatuh ke rekening utama `[SRC-1946]`).
    ShareDoesNotFit,
    /// Luapan aritmetika, nominal di luar batas 12 digit `[SRC-1124]`, atau biaya tidak sesuai total invoice.
    Overflow,
}

impl SplitRefusal {
    /// Kode untuk log.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::ShareDoesNotFit => "clinic_share_does_not_fit",
            Self::Overflow => "amount_overflow",
        }
    }
}

/// Rencana nominal dan bagian klinik untuk satu biaya metode (`charge`, dihitung `payment::api::corporate_charges` dari
/// tarif berlaku atas total invoice) dengan harga klinik x jumlah ditagih `partner_subtotal` dan PPN bagian klinik
/// `partner_tax` dari harga terkunci (AB-81). Rumus bagian klinik dan penjaga Net Settlement memakai fungsi Paket 1C
/// (`corporate_clinic_share`, `clinic_share_fits`; ADR-036 butir 1-2), ditambah syarat bagian klinik lebih kecil dari
/// nominal dibayar dan nominal dalam batas `order.amount` 12 digit `[SRC-1124]`.
pub(in crate::modules::corporate) fn split_plan(
    charge: &CorporateMethodCharge,
    invoice_total: Idr,
    partner_subtotal: Idr,
    partner_tax: Idr,
) -> Result<SplitPlan, SplitRefusal> {
    if charge.invoice_amount != invoice_total
        || charge.amount.get() > MAX_ORDER_AMOUNT_IDR
        || partner_subtotal.get() < 0
        || partner_tax.get() < 0
    {
        return Err(SplitRefusal::Overflow);
    }
    let clinic_share = corporate_clinic_share(partner_subtotal, partner_tax, charge)
        .map_err(|_| SplitRefusal::Overflow)?;
    if !clinic_share_fits(clinic_share, charge) || clinic_share >= charge.amount {
        return Err(SplitRefusal::ShareDoesNotFit);
    }
    Ok(SplitPlan {
        invoice_amount: charge.invoice_amount,
        fee: charge.payer_fee,
        amount: charge.amount,
        qris_mdr: charge.partner_share_deduction,
        clinic_share,
    })
}

/// Penilaian satu penerimaan dana yang sudah dikonfirmasi cek status (`b2b_payment_receipt.assessment`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum Assessment {
    /// Melunasi invoice.
    Capturable,
    /// Nominal berbeda dari `amount_idr` percobaan.
    AmountMismatch,
    /// Invoice sudah Lunas oleh tangkapan lain.
    DuplicateAfterCapture,
    /// Invoice atau pesanan Dibatalkan (atau invoice tidak lagi dapat dilunasi).
    AfterCancellation,
    /// Invoice punya alokasi transfer manual hidup (data lama US-1910, ADR-036 butir 11): Keuangan memutuskan, agar
    /// invoice tidak lunas dua kali.
    ManualTransferPresent,
}

impl Assessment {
    /// Kode database.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Capturable => "capturable",
            Self::AmountMismatch => "amount_mismatch",
            Self::DuplicateAfterCapture => "duplicate_after_capture",
            Self::AfterCancellation => "after_cancellation",
            Self::ManualTransferPresent => "manual_transfer_present",
        }
    }
}

/// Fakta penilaian.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ReceiptFacts {
    /// `amount_idr` percobaan.
    pub(in crate::modules::corporate) expected: Idr,
    /// Nominal yang dibenarkan notifikasi dan cek status.
    pub(in crate::modules::corporate) received: Idr,
    /// Invoice sudah punya tangkapan.
    pub(in crate::modules::corporate) invoice_captured: bool,
    /// Invoice berstatus Terbit (bukan Lunas, Dibatalkan).
    pub(in crate::modules::corporate) invoice_issued: bool,
    /// Pesanan berstatus Menunggu pembayaran.
    pub(in crate::modules::corporate) order_awaiting_payment: bool,
    /// Invoice punya alokasi transfer manual hidup (menunggu, Berlaku, menunggu pembalik).
    pub(in crate::modules::corporate) manual_allocation: bool,
}

/// Penilaian (urutan: dana kedua, nominal, transfer manual, pembatalan). Hanya [`Assessment::Capturable`] yang mengubah status invoice
/// dan pesanan; sisanya masuk antrean Keuangan (US-1922 AC4, US-1925).
pub(in crate::modules::corporate) const fn assess(f: ReceiptFacts) -> Assessment {
    if f.invoice_captured {
        return Assessment::DuplicateAfterCapture;
    }
    if f.received.get() != f.expected.get() {
        return Assessment::AmountMismatch;
    }
    if f.manual_allocation {
        return Assessment::ManualTransferPresent;
    }
    if !f.invoice_issued || !f.order_awaiting_payment {
        return Assessment::AfterCancellation;
    }
    Assessment::Capturable
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::Uuid;
    use time::macros::{date, datetime};

    // trace: ADR-036 butir 6 (tabel transisi percobaan sama dengan trigger database)
    #[test]
    fn transitions_match_the_database_chain() {
        use AttemptStatus as S;
        let r = AttemptRules;
        let allowed = [
            (None, S::Created),
            (Some(S::Created), S::InstructionIssued),
            (Some(S::Created), S::Failed),
            (Some(S::Created), S::Expired),
            (Some(S::Created), S::Captured),
            (Some(S::Created), S::Cancelled),
            (Some(S::InstructionIssued), S::Captured),
            (Some(S::InstructionIssued), S::Expired),
            (Some(S::InstructionIssued), S::Failed),
            (Some(S::InstructionIssued), S::Cancelled),
            (Some(S::Expired), S::Captured),
            (Some(S::Cancelled), S::Captured),
        ];
        let froms = [None]
            .into_iter()
            .chain(S::ALL.into_iter().map(Some))
            .collect::<Vec<_>>();
        for from in &froms {
            for to in S::ALL {
                assert_eq!(
                    r.allows(*from, to),
                    allowed.contains(&(*from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
        for s in S::ALL {
            assert_eq!(S::parse(s.as_str()), Some(s));
        }
        assert!(S::Created.is_open() && S::InstructionIssued.is_open());
        assert!(!S::Captured.is_open() && !S::Expired.is_open() && !S::Failed.is_open());
        assert!(!S::Cancelled.is_open());
    }

    #[test]
    fn reference_has_the_kp_format_within_doku_limit() {
        let r = attempt_ref(date!(2027 - 03 - 01), [0, 1, 31, 32, 255, 18]);
        assert_eq!(r, "KP-270301-01Z0ZJ");
        assert_eq!(r.len(), 16);
        assert!(r.len() <= 30);
    }

    // trace: [USER] Q2 = A, PB-26 (tidak pernah melewati akhir hari jatuh tempo WIB)
    #[test]
    fn instruction_never_outlives_the_due_date() {
        let due = date!(2027 - 03 - 10);
        // 23.00 WIB hari jatuh tempo: sisa 60 menit.
        let now = datetime!(2027-03-10 16:00 UTC);
        assert_eq!(instruction_minutes(now, due, 1440), Some(60));
        assert_eq!(instruction_minutes(now, due, 30), Some(30));
        // Tepat 00.00 WIB sesudah jatuh tempo dan sesudahnya: tidak ada instruksi.
        assert_eq!(
            instruction_minutes(datetime!(2027-03-10 17:00 UTC), due, 60),
            None
        );
        assert_eq!(
            instruction_minutes(datetime!(2027-03-10 16:59:30 UTC), due, 60),
            None
        );
        assert_eq!(instruction_minutes(now, due, 0), None);
        let e = expires_at(now, 60);
        assert!(e <= due_end(due).unwrap_or(now));
    }

    fn charge(method: &str, fee: i64, mdr: i64, total: i64) -> CorporateMethodCharge {
        CorporateMethodCharge {
            fee_id: Uuid::nil(),
            method_code: method.into(),
            display_name: method.into(),
            invoice_amount: Idr::new(total),
            payer_fee: Idr::new(fee),
            partner_share_deduction: Idr::new(mdr),
            amount: Idr::new(total + fee),
        }
    }

    // trace: ADR-036 butir 1 dan 2 (bagian klinik, penjaga split)
    #[test]
    fn clinic_share_follows_adr_036_and_must_fit() {
        // Invoice 1.221.000 = klinik 1.000.000 + PPN klinik 110.000 + margin 100.000 + PPN margin 11.000.
        let (subtotal, tax) = (Idr::new(1_000_000), Idr::new(110_000));
        let total = Idr::new(1_221_000);
        let va = split_plan(
            &charge("VIRTUAL_ACCOUNT_BCA", 4_000, 0, 1_221_000),
            total,
            subtotal,
            tax,
        );
        assert_eq!(
            va,
            Ok(SplitPlan {
                invoice_amount: total,
                fee: Idr::new(4_000),
                amount: Idr::new(1_225_000),
                qris_mdr: Idr::ZERO,
                clinic_share: Idr::new(1_110_000),
            })
        );
        let qris = split_plan(&charge("QRIS", 0, 8_547, 1_221_000), total, subtotal, tax).ok();
        assert_eq!(qris.map(|p| p.amount), Some(total));
        assert_eq!(qris.map(|p| p.clinic_share), Some(Idr::new(1_101_453)));
        // Bagian klinik sama dengan nominal (margin 0) atau habis dipotong: tidak muat.
        assert_eq!(
            split_plan(
                &charge("CREDIT_CARD", 0, 0, 1_221_000),
                total,
                Idr::new(1_111_000),
                tax
            ),
            Err(SplitRefusal::ShareDoesNotFit)
        );
        assert_eq!(
            split_plan(
                &charge("QRIS", 0, 1_110_000, 1_221_000),
                total,
                subtotal,
                tax
            ),
            Err(SplitRefusal::ShareDoesNotFit)
        );
        // Bagian klinik (data rusak) melebihi perkiraan Net Settlement.
        assert_eq!(
            split_plan(
                &charge("QRIS", 0, 8_547, 1_221_000),
                total,
                Idr::new(1_200_000),
                tax
            ),
            Err(SplitRefusal::ShareDoesNotFit)
        );
        // Biaya untuk total lain atau nominal di atas 12 digit.
        assert_eq!(
            split_plan(&charge("QRIS", 0, 0, 1_000), total, subtotal, tax),
            Err(SplitRefusal::Overflow)
        );
        assert_eq!(
            split_plan(
                &charge("CREDIT_CARD", 1, 0, MAX_ORDER_AMOUNT_IDR),
                Idr::new(MAX_ORDER_AMOUNT_IDR),
                subtotal,
                tax
            ),
            Err(SplitRefusal::Overflow)
        );
    }

    // trace: ADR-036 butir 7, US-1922 AC4 (dana tidak sesuai tidak mengubah status)
    #[test]
    fn only_matching_funds_for_an_open_invoice_are_capturable() {
        let base = ReceiptFacts {
            expected: Idr::new(1_225_000),
            received: Idr::new(1_225_000),
            invoice_captured: false,
            invoice_issued: true,
            order_awaiting_payment: true,
            manual_allocation: false,
        };
        assert_eq!(assess(base), Assessment::Capturable);
        // ADR-036 butir 11: alokasi manual hidup, termasuk invoice yang sudah Lunas lewat transfer manual.
        for issued in [true, false] {
            assert_eq!(
                assess(ReceiptFacts {
                    manual_allocation: true,
                    invoice_issued: issued,
                    ..base
                }),
                Assessment::ManualTransferPresent
            );
        }
        assert_eq!(
            assess(ReceiptFacts {
                received: Idr::new(1_224_999),
                ..base
            }),
            Assessment::AmountMismatch
        );
        assert_eq!(
            assess(ReceiptFacts {
                invoice_captured: true,
                ..base
            }),
            Assessment::DuplicateAfterCapture
        );
        assert_eq!(
            assess(ReceiptFacts {
                invoice_issued: false,
                ..base
            }),
            Assessment::AfterCancellation
        );
        assert_eq!(
            assess(ReceiptFacts {
                order_awaiting_payment: false,
                ..base
            }),
            Assessment::AfterCancellation
        );
        for a in [
            Assessment::Capturable,
            Assessment::ManualTransferPresent,
            Assessment::AmountMismatch,
            Assessment::DuplicateAfterCapture,
            Assessment::AfterCancellation,
        ] {
            assert!(!a.as_str().is_empty());
        }
    }
}
