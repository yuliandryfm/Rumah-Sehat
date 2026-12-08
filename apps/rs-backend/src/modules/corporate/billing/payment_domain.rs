//! Aturan murni mutasi bank dan alokasi pembayaran invoice B2B tanpa I/O (US-1910, BR-141, ADR-029 butir 3;
//! KEPUTUSAN-1540..1548): status bersama dan tabel transisinya untuk `status_flow`, empat mata, normalisasi isian
//! mutasi, batas alokasi (Q2 = b), penanda tindak lanjut, dan dua titik kebijakan jawaban user (Q3 pembalik setelah
//! Lunas, Q5 alokasi lintas perusahaan).

use status_flow::TransitionRules;
use time::Date;

use crate::modules::corporate::order::domain::CorporateOrderStatus;

/// Status mutasi bank dan alokasi (KEPUTUSAN-1540, -1545; kode sama dengan CHECK `ck_*_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum RecordStatus {
    /// Menunggu persetujuan orang kedua (status awal).
    PendingApproval,
    /// Berlaku (disetujui orang kedua).
    Effective,
    /// Ditolak penyetuju, final.
    Rejected,
    /// Pembalik diminta, menunggu persetujuan orang kedua.
    ReversalPending,
    /// Dibalik, final.
    Reversed,
}

impl RecordStatus {
    /// Semua status.
    pub(in crate::modules::corporate) const ALL: [Self; 5] = [
        Self::PendingApproval,
        Self::Effective,
        Self::Rejected,
        Self::ReversalPending,
        Self::Reversed,
    ];

    /// Kode database.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Effective => "effective",
            Self::Rejected => "rejected",
            Self::ReversalPending => "reversal_pending",
            Self::Reversed => "reversed",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub(in crate::modules::corporate) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == code)
    }
}

/// Tabel transisi bersama (KEPUTUSAN-1540, -1545), sama dengan trigger `fn_payment_record_status_chain`.
pub(in crate::modules::corporate) struct RecordRules;

impl TransitionRules<RecordStatus> for RecordRules {
    fn allows(&self, from: Option<RecordStatus>, to: RecordStatus) -> bool {
        use RecordStatus as S;
        matches!(
            (from, to),
            (None, S::PendingApproval)
                | (Some(S::PendingApproval), S::Effective | S::Rejected)
                | (Some(S::Effective), S::ReversalPending)
                | (Some(S::ReversalPending), S::Reversed | S::Effective)
        )
    }
}

/// Keputusan orang kedua atas catatan yang menunggu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum Decision {
    /// Setujui.
    Approve,
    /// Tolak (alasan wajib).
    Reject,
}

/// Langkah yang ditinjau penyetuju (BLOKIR-1 review keamanan US-1910): status menunggu dan versi catatan yang tampil
/// di layarnya. Keputusan hanya berlaku untuk langkah itu, jadi "Setujui" basi dari tab lama atau kiriman ulang sesudah
/// pembalik diminta tidak berubah menjadi menyetujui pembalik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ReviewedStep {
    /// Status menunggu yang ditinjau (`PendingApproval` atau `ReversalPending`).
    pub(in crate::modules::corporate) status: RecordStatus,
    /// Versi catatan yang ditinjau.
    pub(in crate::modules::corporate) version: i32,
}

/// Langkah yang ditinjau masih langkah terkini catatan terkunci (status dan versi sama).
pub(in crate::modules::corporate) fn reviewed_step_is_current(
    reviewed: ReviewedStep,
    status: RecordStatus,
    version: i32,
) -> bool {
    reviewed.status == status && reviewed.version == version
}

/// Status tujuan keputusan dari status menunggu `from`; `None` bila `from` tidak menunggu keputusan.
pub(in crate::modules::corporate) const fn decision_target(
    from: RecordStatus,
    decision: Decision,
) -> Option<RecordStatus> {
    use RecordStatus as S;
    match (from, decision) {
        (S::PendingApproval, Decision::Approve) => Some(S::Effective),
        (S::PendingApproval, Decision::Reject) => Some(S::Rejected),
        (S::ReversalPending, Decision::Approve) => Some(S::Reversed),
        (S::ReversalPending, Decision::Reject) => Some(S::Effective),
        _ => None,
    }
}

/// Empat mata (US-1910 AC6, AC7; UP-84): penyetuju tidak boleh sama dengan pelaku event sebelumnya (pencatat atau
/// pemohon pembalik). Juga ditegakkan trigger database.
pub(in crate::modules::corporate) fn may_decide(
    decider: foundation::Uuid,
    previous_actor: foundation::Uuid,
) -> bool {
    decider != previous_actor
}

/// Alasan penolakan oleh penyetuju (KEPUTUSAN-1545; label DRAF, TD-561).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum RejectReason {
    /// Tidak ada di rekening koran.
    NotOnStatement,
    /// Data tidak cocok dengan rekening koran atau invoice.
    DataMismatch,
    /// Lainnya.
    Other,
}

impl RejectReason {
    /// Kode database dan API.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::NotOnStatement => "not_on_statement",
            Self::DataMismatch => "data_mismatch",
            Self::Other => "other",
        }
    }
}

/// Alasan permintaan pembalik (US-1910 AC5; label DRAF, TD-561).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum ReversalReason {
    /// Dialokasikan ke invoice yang salah.
    WrongInvoice,
    /// Nominal salah.
    WrongAmount,
    /// Data mutasi salah dicatat (tanggal valuta, referensi, pengirim).
    WrongEntryData,
    /// Lainnya.
    Other,
}

impl ReversalReason {
    /// Kode database dan API.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::WrongInvoice => "wrong_invoice",
            Self::WrongAmount => "wrong_amount",
            Self::WrongEntryData => "wrong_entry_data",
            Self::Other => "other",
        }
    }
}

/// Batas nominal (bilangan bulat Rupiah, sama dengan CHECK database).
pub(in crate::modules::corporate) const MAX_AMOUNT_IDR: i64 = 999_999_999_999;

/// Referensi bank dinormalkan: tanpa spasi tepi, huruf besar, 1-100 karakter ASCII cetak (CHECK
/// `ck_bank_stmt_entry_bank_reference`). `None` bila tidak sah.
pub(in crate::modules::corporate) fn normalize_reference(raw: &str) -> Option<String> {
    let t = raw.trim();
    let ok = (1..=100).contains(&t.len()) && t.bytes().all(|b| (0x20..=0x7e).contains(&b));
    ok.then(|| t.to_ascii_uppercase())
}

/// Nama pengirim seperti di rekening koran: tanpa spasi tepi, 1-200 karakter, tanpa karakter kontrol.
pub(in crate::modules::corporate) fn normalize_payer_name(raw: &str) -> Option<String> {
    let t = raw.trim();
    let n = t.chars().count();
    ((1..=200).contains(&n) && !t.chars().any(char::is_control)).then(|| t.to_string())
}

/// Berita transfer opsional: kosong = `Some(None)`; 1-140 karakter tanpa kontrol; selain itu `None` (tidak sah).
pub(in crate::modules::corporate) fn normalize_note(raw: Option<&str>) -> Option<Option<String>> {
    match raw.map(str::trim) {
        None | Some("") => Some(None),
        Some(t) if t.chars().count() <= 140 && !t.chars().any(char::is_control) => {
            Some(Some(t.to_string()))
        }
        Some(_) => None,
    }
}

/// Tepat empat digit (rekening pembayar hanya 4 digit terakhir, ADR-029 butir 3).
pub(in crate::modules::corporate) fn is_last4(raw: &str) -> bool {
    raw.len() == 4 && raw.bytes().all(|b| b.is_ascii_digit())
}

/// Tanggal valuta yang diterima: tidak setelah hari ini (WIB) dan tidak lebih dari setahun ke belakang (batas teknis
/// salah ketik; rekonsiliasi harian, US-1910 AC6).
pub(in crate::modules::corporate) fn value_date_ok(value_date: Date, today: Date) -> bool {
    value_date <= today && today.to_julian_day() - value_date.to_julian_day() <= 366
}

/// Hasil pemeriksaan satu alokasi terhadap sisa invoice dan sisa mutasi (Q2 = b, KEPUTUSAN-1547; AC1a).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum AllocationCheck {
    /// Diterima.
    Ok,
    /// Melebihi sisa tagihan invoice (`3142`).
    ExceedsInvoice,
    /// Total alokasi permintaan melebihi sisa mutasi (`3141`).
    ExceedsEntry,
    /// Nominal di luar 1..=batas.
    InvalidAmount,
}

/// Memeriksa satu permintaan alokasi (beberapa invoice) terhadap sisa mutasi `entry_remaining` dan sisa tiap invoice
/// (`(nominal, sisa invoice)` per baris). Urutan: nominal sah, tiap baris <= sisa invoicenya, total <= sisa mutasi.
pub(in crate::modules::corporate) fn check_allocations(
    entry_remaining: i64,
    lines: &[(i64, i64)],
) -> AllocationCheck {
    let mut total: i64 = 0;
    for &(amount, invoice_remaining) in lines {
        if !(1..=MAX_AMOUNT_IDR).contains(&amount) {
            return AllocationCheck::InvalidAmount;
        }
        if amount > invoice_remaining {
            return AllocationCheck::ExceedsInvoice;
        }
        total = match total.checked_add(amount) {
            Some(t) => t,
            None => return AllocationCheck::ExceedsEntry,
        };
    }
    if total > entry_remaining {
        AllocationCheck::ExceedsEntry
    } else {
        AllocationCheck::Ok
    }
}

/// Keadaan pembayaran invoice dari alokasi Berlaku (`paid`) terhadap total (US-1910 AC2, AC3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum PaymentProgress {
    /// Belum ada alokasi Berlaku.
    Unpaid,
    /// Dibayar sebagian (0 < dibayar < total): ditandai untuk tindak lanjut, tidak Lunas.
    PartiallyPaid,
    /// Dibayar penuh: invoice Lunas.
    Settled,
}

/// Keadaan pembayaran dari jumlah Berlaku dan total. Lebih dari total tidak mungkin (Q2 = b; trigger database).
pub(in crate::modules::corporate) fn payment_progress(paid: i64, total: i64) -> PaymentProgress {
    if paid <= 0 {
        PaymentProgress::Unpaid
    } else if paid < total {
        PaymentProgress::PartiallyPaid
    } else {
        PaymentProgress::Settled
    }
}

/// Keadaan alokasi mutasi Berlaku (penanda daftar; US-1910 AC3, keputusan user Q2 = b: kelebihan tetap di mutasi dan
/// ditandai perlu tindak lanjut).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum EntryAllocation {
    /// Belum ada alokasi hidup.
    Unallocated,
    /// Sebagian sudah dialokasikan, sisanya perlu tindak lanjut.
    NeedsFollowUp,
    /// Habis dialokasikan.
    FullyAllocated,
}

/// Penanda alokasi mutasi dari nominal dan jumlah alokasi hidup.
pub(in crate::modules::corporate) fn entry_allocation(
    amount: i64,
    allocated: i64,
) -> EntryAllocation {
    if allocated <= 0 {
        EntryAllocation::Unallocated
    } else if allocated < amount {
        EntryAllocation::NeedsFollowUp
    } else {
        EntryAllocation::FullyAllocated
    }
}

/// Titik kebijakan Q3 (jawaban user 2026-12-07 "A"): pembalik alokasi untuk invoice yang sudah Lunas boleh selama
/// pesanan masih "Lunas, menunggu jadwal"; setelah terjadwal atau dilayani ditolak (`3144`). Saat pembalik disetujui,
/// invoice kembali Terbit dan pesanan kembali Menunggu pembayaran (use case pelunasan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum PaidReversal {
    /// Boleh selama pesanan masih "Lunas, menunggu jadwal".
    WhileAwaitingSchedule,
}

/// Aturan Q3 yang berlaku.
pub(in crate::modules::corporate) const PAID_REVERSAL: PaidReversal =
    PaidReversal::WhileAwaitingSchedule;

/// Apakah pembalik alokasi boleh (diminta atau disetujui) menurut `rule`: invoice belum Lunas selalu boleh; invoice
/// Lunas hanya bila status pesanannya `order_status` masih "Lunas, menunggu jadwal". Invoice Lunas tanpa pesanan
/// tidak dikenal, jadi ditolak (gagal-tertutup).
pub(in crate::modules::corporate) fn may_reverse_allocation(
    rule: PaidReversal,
    invoice_paid: bool,
    order_status: Option<CorporateOrderStatus>,
) -> bool {
    match rule {
        PaidReversal::WhileAwaitingSchedule => {
            !invoice_paid || order_status == Some(CorporateOrderStatus::PaidAwaitingSchedule)
        }
    }
}

/// Titik kebijakan Q5 (jawaban user 2026-12-07 "A"): mutasi dari perusahaan A boleh dialokasikan ke invoice perusahaan
/// B, dengan peringatan yang wajib dikonfirmasi admin; konfirmasinya dicatat di audit trail dan di baris alokasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum CrossCompany {
    /// Izinkan setelah admin mengonfirmasi peringatan.
    AllowWhenAcknowledged,
}

/// Aturan Q5 yang berlaku.
pub(in crate::modules::corporate) const CROSS_COMPANY: CrossCompany =
    CrossCompany::AllowWhenAcknowledged;

/// Kata bentuk badan usaha yang diabaikan saat mencocokkan nama pengirim dengan nama perusahaan (KEPUTUSAN-1550).
const LEGAL_FORM_TOKENS: [&str; 6] = ["PT", "CV", "TBK", "PERSERO", "UD", "FIRMA"];

/// Nama dinormalkan untuk dicocokkan: huruf besar, hanya huruf/angka ASCII, tanpa kata bentuk badan usaha, tanpa
/// spasi.
fn name_key(raw: &str) -> String {
    raw.to_ascii_uppercase()
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty() && !LEGAL_FORM_TOKENS.contains(t))
        .collect()
}

/// Apakah nama pengirim di rekening koran cocok dengan nama perusahaan pemilik invoice (KEPUTUSAN-1550): kunci nama
/// yang satu awalan dari yang lain (rekening koran sering memotong nama). Kunci kosong tidak pernah cocok.
pub(in crate::modules::corporate) fn payer_matches_company(
    payer_name: &str,
    company_name: &str,
) -> bool {
    let p = name_key(payer_name);
    let c = name_key(company_name);
    !p.is_empty() && !c.is_empty() && (p.starts_with(&c) || c.starts_with(&p))
}

/// Penilaian lintas perusahaan untuk satu permintaan alokasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum CrossCompanyCheck {
    /// Tidak ada tanda lintas perusahaan.
    Clear,
    /// Ada tanda lintas perusahaan dan admin sudah mengonfirmasi: diterima, konfirmasi dicatat.
    Acknowledged,
    /// Ada tanda lintas perusahaan tetapi belum dikonfirmasi: ditolak (`3146`), layar menampilkan peringatan.
    NeedsAcknowledgement,
}

/// Q5: `distinct_companies` = jumlah perusahaan berbeda di alokasi hidup mutasi ditambah permintaan ini;
/// `payer_mismatch` = ada invoice permintaan yang perusahaannya tidak cocok dengan nama pengirim. Tanda lintas
/// perusahaan bila salah satunya benar; `acknowledged` = admin mencentang konfirmasi.
pub(in crate::modules::corporate) const fn cross_company(
    rule: CrossCompany,
    distinct_companies: usize,
    payer_mismatch: bool,
    acknowledged: bool,
) -> CrossCompanyCheck {
    match rule {
        CrossCompany::AllowWhenAcknowledged => {
            if distinct_companies <= 1 && !payer_mismatch {
                CrossCompanyCheck::Clear
            } else if acknowledged {
                CrossCompanyCheck::Acknowledged
            } else {
                CrossCompanyCheck::NeedsAcknowledgement
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::date;

    // trace: BLOKIR-1 review keamanan US-1910 (keputusan terikat pada langkah yang ditinjau)
    #[test]
    fn a_decision_binds_to_the_reviewed_status_and_version() {
        use RecordStatus as S;
        let reviewed = ReviewedStep {
            status: S::PendingApproval,
            version: 1,
        };
        assert!(reviewed_step_is_current(reviewed, S::PendingApproval, 1));
        // Pembalik diminta sesudah layar dibuka: status dan versi berubah.
        assert!(!reviewed_step_is_current(reviewed, S::ReversalPending, 3));
        // Status sama, versi lain (dicatat ulang sesudah keputusan lain): tetap ditolak.
        assert!(!reviewed_step_is_current(reviewed, S::PendingApproval, 2));
        assert!(!reviewed_step_is_current(
            ReviewedStep {
                status: S::ReversalPending,
                version: 1
            },
            S::PendingApproval,
            1
        ));
    }

    // trace: KEPUTUSAN-1540, KEPUTUSAN-1545 (status dan tabel transisi bersama mutasi/alokasi)
    #[test]
    fn transition_table_is_closed() {
        use RecordStatus as S;
        let allowed = [
            (None, S::PendingApproval),
            (Some(S::PendingApproval), S::Effective),
            (Some(S::PendingApproval), S::Rejected),
            (Some(S::Effective), S::ReversalPending),
            (Some(S::ReversalPending), S::Reversed),
            (Some(S::ReversalPending), S::Effective),
        ];
        let froms = std::iter::once(None).chain(S::ALL.into_iter().map(Some));
        for from in froms {
            for to in S::ALL {
                assert_eq!(
                    RecordRules.allows(from, to),
                    allowed.contains(&(from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
        for s in S::ALL {
            assert_eq!(S::parse(s.as_str()), Some(s));
        }
        assert_eq!(S::parse("approved"), None);
    }

    // trace: US-1910 AC6 (keputusan orang kedua), KEPUTUSAN-1545 (tolak)
    #[test]
    fn decisions_only_from_pending_states() {
        use RecordStatus as S;
        assert_eq!(
            decision_target(S::PendingApproval, Decision::Approve),
            Some(S::Effective)
        );
        assert_eq!(
            decision_target(S::PendingApproval, Decision::Reject),
            Some(S::Rejected)
        );
        assert_eq!(
            decision_target(S::ReversalPending, Decision::Approve),
            Some(S::Reversed)
        );
        assert_eq!(
            decision_target(S::ReversalPending, Decision::Reject),
            Some(S::Effective)
        );
        for s in [S::Effective, S::Rejected, S::Reversed] {
            assert_eq!(decision_target(s, Decision::Approve), None, "{s:?}");
            assert_eq!(decision_target(s, Decision::Reject), None, "{s:?}");
        }
    }

    // trace: US-1910 AC7 (penyetuju tidak boleh sama dengan pencatat)
    #[test]
    fn the_recorder_cannot_decide() {
        let a = foundation::new_id();
        let b = foundation::new_id();
        assert!(!may_decide(a, a));
        assert!(may_decide(b, a));
    }

    // trace: US-1910 AC1 (referensi dan pengirim dinormalkan; rekening pembayar 4 digit)
    #[test]
    fn entry_fields_are_normalized_or_refused() {
        assert_eq!(
            normalize_reference("  mln0612-90417 "),
            Some("MLN0612-90417".into())
        );
        assert_eq!(normalize_reference(""), None);
        assert_eq!(normalize_reference("ab\u{7}c"), None);
        assert_eq!(normalize_reference("é"), None);
        assert_eq!(normalize_reference(&"x".repeat(101)), None);
        assert_eq!(normalize_payer_name(" PT MITRA "), Some("PT MITRA".into()));
        assert_eq!(normalize_payer_name(" "), None);
        assert_eq!(normalize_note(None), Some(None));
        assert_eq!(normalize_note(Some("  ")), Some(None));
        assert_eq!(normalize_note(Some(&"x".repeat(141))), None);
        assert!(is_last4("0918"));
        for bad in ["918", "09180", "09a8", "1234567890"] {
            assert!(!is_last4(bad), "{bad}");
        }
        let today = date!(2026 - 12 - 07);
        assert!(value_date_ok(today, today));
        assert!(!value_date_ok(date!(2026 - 12 - 08), today));
        assert!(!value_date_ok(date!(2025 - 12 - 01), today));
    }

    // trace: US-1910 AC1a (total <= sisa mutasi), Q2 = b (per invoice <= sisa tagihan), AC3 (kurang = diterima)
    #[test]
    fn allocation_limits() {
        // Pas.
        assert_eq!(
            check_allocations(3_090_000, &[(2_590_000, 2_590_000)]),
            AllocationCheck::Ok
        );
        // Kurang dari sisa tagihan: diterima (dibayar sebagian).
        assert_eq!(
            check_allocations(5_000_000, &[(5_000_000, 7_590_000)]),
            AllocationCheck::Ok
        );
        // Lebih dari sisa tagihan (kelebihan bayar): ditolak, kelebihan tetap di mutasi.
        assert_eq!(
            check_allocations(3_090_000, &[(3_090_000, 2_590_000)]),
            AllocationCheck::ExceedsInvoice
        );
        // Dua invoice melebihi sisa mutasi.
        assert_eq!(
            check_allocations(3_090_000, &[(2_590_000, 2_590_000), (1_000_000, 7_590_000)]),
            AllocationCheck::ExceedsEntry
        );
        // Sisa mutasi habis.
        assert_eq!(
            check_allocations(0, &[(1, 10)]),
            AllocationCheck::ExceedsEntry
        );
        assert_eq!(
            check_allocations(10, &[(0, 10)]),
            AllocationCheck::InvalidAmount
        );
        assert_eq!(
            check_allocations(10, &[(-5, 10)]),
            AllocationCheck::InvalidAmount
        );
        assert_eq!(
            check_allocations(
                i64::MAX,
                &[(MAX_AMOUNT_IDR, i64::MAX), (MAX_AMOUNT_IDR, i64::MAX)]
            ),
            AllocationCheck::Ok
        );
    }

    // trace: US-1910 AC2 (Lunas bila sama), AC3 (kurang = Dibayar sebagian)
    #[test]
    fn progress_and_flags() {
        assert_eq!(payment_progress(0, 100), PaymentProgress::Unpaid);
        assert_eq!(payment_progress(40, 100), PaymentProgress::PartiallyPaid);
        assert_eq!(payment_progress(100, 100), PaymentProgress::Settled);
        assert_eq!(entry_allocation(100, 0), EntryAllocation::Unallocated);
        assert_eq!(entry_allocation(100, 40), EntryAllocation::NeedsFollowUp);
        assert_eq!(entry_allocation(100, 100), EntryAllocation::FullyAllocated);
    }

    // trace: Q3 = A (pembalik setelah Lunas hanya selama pesanan "Lunas, menunggu jadwal")
    #[test]
    fn paid_reversal_only_while_awaiting_schedule() {
        use CorporateOrderStatus as O;
        assert_eq!(PAID_REVERSAL, PaidReversal::WhileAwaitingSchedule);
        assert!(may_reverse_allocation(PAID_REVERSAL, false, None));
        assert!(may_reverse_allocation(
            PAID_REVERSAL,
            false,
            Some(O::AwaitingPayment)
        ));
        assert!(may_reverse_allocation(
            PAID_REVERSAL,
            true,
            Some(O::PaidAwaitingSchedule)
        ));
        for s in [O::Scheduled, O::Completed, O::Cancelled, O::AwaitingPayment] {
            assert!(
                !may_reverse_allocation(PAID_REVERSAL, true, Some(s)),
                "{s:?}"
            );
        }
        assert!(!may_reverse_allocation(PAID_REVERSAL, true, None));
    }

    // trace: Q5 = A (lintas perusahaan boleh setelah konfirmasi), KEPUTUSAN-1550 (pencocokan nama pengirim)
    #[test]
    fn cross_company_needs_acknowledgement() {
        assert_eq!(CROSS_COMPANY, CrossCompany::AllowWhenAcknowledged);
        assert_eq!(
            cross_company(CROSS_COMPANY, 1, false, false),
            CrossCompanyCheck::Clear
        );
        assert_eq!(
            cross_company(CROSS_COMPANY, 1, false, true),
            CrossCompanyCheck::Clear
        );
        assert_eq!(
            cross_company(CROSS_COMPANY, 2, false, false),
            CrossCompanyCheck::NeedsAcknowledgement
        );
        assert_eq!(
            cross_company(CROSS_COMPANY, 1, true, false),
            CrossCompanyCheck::NeedsAcknowledgement
        );
        assert_eq!(
            cross_company(CROSS_COMPANY, 2, true, true),
            CrossCompanyCheck::Acknowledged
        );
        assert!(payer_matches_company(
            "PT MITRA SEJAHTERA ABADI",
            "PT Mitra Sejahtera Abadi"
        ));
        assert!(payer_matches_company(
            "MITRA SEJAHTERA AB",
            "PT Mitra Sejahtera Abadi Tbk"
        ));
        assert!(payer_matches_company("CV. Maju-Jaya", "Maju Jaya"));
        assert!(!payer_matches_company(
            "PT BINA KARYA",
            "PT Mitra Sejahtera Abadi"
        ));
        assert!(!payer_matches_company("PT", "PT Mitra"));
        assert!(!payer_matches_company("", "PT Mitra"));
    }
}
