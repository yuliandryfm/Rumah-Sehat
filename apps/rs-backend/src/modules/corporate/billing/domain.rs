//! Aturan murni invoice B2B tanpa I/O (CR-047 Paket 5a, US-1909): status UP-80, tabel transisi dan pelaku untuk
//! `status_flow` (ADR-008 butir 2-3), nomor invoice, jatuh tempo, alasan pembatalan, dan aturan otorisasi pembatalan.

use status_flow::TransitionRules;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

/// Status invoice B2B (PRD UP-80; kode sama dengan CHECK `ck_b2b_inv_status_event_to_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvoiceStatus {
    /// Terbit (status awal setiap invoice).
    Issued,
    /// Lunas (US-1910 AC2, Paket 6).
    Paid,
    /// Lewat jatuh tempo (US-1909 AC5, Paket 5b).
    Overdue,
    /// Dibatalkan (US-1909 AC2), final.
    Cancelled,
}

impl InvoiceStatus {
    /// Semua status, urutan UP-80.
    pub(in crate::modules::corporate) const ALL: [Self; 4] =
        [Self::Issued, Self::Paid, Self::Overdue, Self::Cancelled];

    /// Kode di database.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Issued => "issued",
            Self::Paid => "paid",
            Self::Overdue => "overdue",
            Self::Cancelled => "cancelled",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub(in crate::modules::corporate) fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == code)
    }
}

/// Tabel transisi invoice (KEPUTUSAN-1325). Paket 5a hanya:
/// - invoice baru → Terbit (konfirmasi pesanan US-1906 AC2, atau invoice pengganti US-1909 AC2);
/// - Terbit atau Lewat jatuh tempo → Dibatalkan (koreksi US-1909 AC2; `[USER]` 2026-12-06: hanya invoice tanpa
///   alokasi pembayaran, KEPUTUSAN-1327).
///
/// US-1910 (Paket 6) menambah:
/// - Terbit → Lunas: alokasi Berlaku sama dengan total (US-1910 AC2; trigger `ck_b2b_inv_state_paid_allocations`);
/// - Lunas → Terbit: pembalik alokasi yang disetujui orang kedua selama pesanan masih "Lunas, menunggu jadwal"
///   (jawaban user Q3 = A 2026-12-07, KEPUTUSAN-1549).
///
/// Lewat jatuh tempo (Paket 5b) belum ada transisinya, jadi ditolak (gagal-tertutup). Dibatalkan final (juga
/// ditegakkan trigger rantai versi).
pub(in crate::modules::corporate) struct InvoiceRules;

impl TransitionRules<InvoiceStatus> for InvoiceRules {
    fn allows(&self, from: Option<InvoiceStatus>, to: InvoiceStatus) -> bool {
        use InvoiceStatus as S;
        matches!(
            (from, to),
            (None, S::Issued)
                | (Some(S::Issued | S::Overdue), S::Cancelled)
                | (Some(S::Issued), S::Paid)
                | (Some(S::Paid), S::Issued)
        )
    }
}

/// Jenis pelaku transisi invoice (identitas dan keanggotaan diperiksa use case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum InvoiceActorKind {
    /// HR perusahaan pemilik pesanan.
    CorporateAdmin,
    /// HR perusahaan pemilik pesanan yang membatalkan pesanannya sebelum dibayar (US-1920 AC1, KEPUTUSAN-1434). Jenis
    /// tersendiri supaya izin HR membatalkan invoice hanya berlaku di jalur pembatalan pesanan, bukan di jalur invoice
    /// lain; hanya `billing::order_cancel` yang membentuk pelaku ini. Di database tetap `corporate_admin`.
    CorporateAdminCancellingOrder,
    /// Admin Ruang Sehat (sub-peran diperiksa kebijakan rute dan [`may_cancel`]). Pelaku sistem (job lewat jatuh
    /// tempo) ditambah Paket 5b.
    RsAdmin,
    /// Proses sistem: pelunasan otomatis dari payment gateway (CR-057 Paket 3, US-1922 AC1). Hanya → Lunas.
    System,
}

/// Tabel pelaku per transisi invoice (KEPUTUSAN-1325), gagal-tertutup:
/// - → Terbit: HR (invoice terbit saat HR mengonfirmasi, US-1906 AC2) atau admin Ruang Sehat (invoice pengganti yang
///   diterbitkan Keuangan, US-1909 AC2);
/// - → Dibatalkan: admin Ruang Sehat (Keuangan, `[USER]` 2026-12-06), atau HR hanya lewat pembatalan pesanan
///   ([`InvoiceActorKind::CorporateAdminCancellingOrder`], US-1920 AC1, perluasan oleh `[USER]` Q51-1 = A,
///   KEPUTUSAN-1434); HR biasa tidak;
/// - → Lunas: admin Ruang Sehat (Keuangan/penyetuju orang kedua, data lama US-1910 AC2, AC7) atau proses sistem
///   (pelunasan otomatis dari payment gateway setelah cek status DOKU cocok, US-1922 AC1, ADR-036 butir 7; penegakan
///   database `ck_b2b_inv_state_paid_capture`).
///
/// Kembali ke Terbit dari Lunas hanya admin Ruang Sehat; karena tujuannya sama dengan invoice baru, pelaku dibedakan
/// menurut status asal di [`actor_may_from`].
pub(in crate::modules::corporate) fn actor_may(to: InvoiceStatus, actor: InvoiceActorKind) -> bool {
    use InvoiceActorKind as A;
    use InvoiceStatus as S;
    matches!(
        (to, actor),
        (S::Issued, A::CorporateAdmin | A::RsAdmin)
            | (S::Cancelled | S::Paid, A::RsAdmin)
            | (S::Cancelled, A::CorporateAdminCancellingOrder)
            | (S::Paid, A::System)
    )
}

/// Pelaku menurut status asal (KEPUTUSAN-1549): Lunas → Terbit hanya admin Ruang Sehat; selain itu [`actor_may`].
pub(in crate::modules::corporate) fn actor_may_from(
    from: Option<InvoiceStatus>,
    to: InvoiceStatus,
    actor: InvoiceActorKind,
) -> bool {
    match (from, to) {
        (Some(InvoiceStatus::Paid), InvoiceStatus::Issued) => actor == InvoiceActorKind::RsAdmin,
        _ => actor_may(to, actor),
    }
}

/// Aturan otorisasi pembatalan + invoice pengganti (KEPUTUSAN-1327, `[USER]` 2026-12-06 jawaban Q4 = A). Dipisah
/// supaya mudah diganti bila user kelak meminta persetujuan orang kedua: ubah [`CANCEL_APPROVAL`] dan tambahkan
/// cabang di [`may_cancel`] serta alur persetujuannya di use case.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum CancelApproval {
    /// Satu Keuangan membatalkan dan menerbitkan pengganti sekaligus, tanpa orang kedua.
    SingleFinance,
}

/// Aturan yang berlaku sekarang.
pub(in crate::modules::corporate) const CANCEL_APPROVAL: CancelApproval =
    CancelApproval::SingleFinance;

/// Apakah pemegang sub-peran ini boleh membatalkan invoice dan menerbitkan pengganti menurut `rule`.
/// `is_finance` = pemanggil memegang sub-peran Keuangan (Super Admin tidak otomatis berhak).
pub(in crate::modules::corporate) fn may_cancel(rule: CancelApproval, is_finance: bool) -> bool {
    match rule {
        CancelApproval::SingleFinance => is_finance,
    }
}

/// Alasan pembatalan invoice (KEPUTUSAN-1326, `[USER]` 2026-12-06). Kode sama dengan `reason_code` riwayat status.
/// Label tampilan DRAF (TD-441).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum CancelReason {
    /// Koreksi data perusahaan pada invoice.
    CompanyDataCorrection,
    /// Rekening tujuan berubah.
    BankAccountChange,
    /// Alasan lain.
    Other,
    /// Pesanan dibatalkan HR sebelum dibayar, tanpa invoice pengganti (US-1920 AC1, KEPUTUSAN-1434). Tidak dapat
    /// dipilih Keuangan (DTO pembatalan Keuangan tidak memuatnya).
    OrderCancelled,
}

impl CancelReason {
    /// Semua alasan.
    #[cfg(test)]
    const ALL: [Self; 4] = [
        Self::CompanyDataCorrection,
        Self::BankAccountChange,
        Self::Other,
        Self::OrderCancelled,
    ];

    /// Kode di database dan API.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::CompanyDataCorrection => "company_data_correction",
            Self::BankAccountChange => "bank_account_change",
            Self::Other => "other",
            Self::OrderCancelled => "order_cancelled",
        }
    }
}

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8, KEPUTUSAN-107): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Tanggal WIB (UTC+7, ADR-017) dari instan waktu.
pub(in crate::modules::corporate) fn wib_date(at: OffsetDateTime) -> Date {
    at.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC))
        .date()
}

/// Nomor invoice `IV-YYMMDD-XXXXXX` (KEPUTUSAN-1320, pola KEPUTUSAN-107) dari tanggal terbit WIB dan enam byte acak
/// RNG. 256 habis dibagi 32, jadi `byte & 31` tidak bias.
pub(in crate::modules::corporate) fn invoice_number(issue_date: Date, random: [u8; 6]) -> String {
    let mut s = format!(
        "IV-{:02}{:02}{:02}-",
        issue_date.year().rem_euclid(100),
        u8::from(issue_date.month()),
        issue_date.day()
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

/// Jatuh tempo = tanggal terbit WIB + `term_days` hari kalender (KEPUTUSAN-1322, `[USER]` 2026-12-06; PB-25), berlaku
/// sampai akhir hari itu WIB. `None` bila keluar rentang tanggal.
pub(in crate::modules::corporate) fn due_date(issue_date: Date, term_days: u16) -> Option<Date> {
    issue_date.checked_add(Duration::days(i64::from(term_days)))
}

/// Status invoice yang dilihat pengguna (US-1909 AC5, UP-80; KEPUTUSAN-1371): invoice Terbit yang jatuh temponya sudah
/// lewat (`today` WIB sesudah `due_date`, karena jatuh tempo berlaku sampai akhir hari itu WIB, KEPUTUSAN-1322) dibaca
/// "Lewat jatuh tempo". Diturunkan saat dibaca dari jam server, tidak ditulis ke riwayat status: akibat lewat jatuh
/// tempo bagi pesanan `[TIDAK DIKETAHUI]` (PT-63, TD-470), jadi tidak ada job atau transisi yang dikarang. Status lain
/// apa adanya.
pub(in crate::modules::corporate) fn effective_status(
    stored: InvoiceStatus,
    due_date: Date,
    today: Date,
) -> InvoiceStatus {
    match stored {
        InvoiceStatus::Issued if today > due_date => InvoiceStatus::Overdue,
        s => s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    // trace: UP-80 (status invoice: Terbit, Lunas, Lewat jatuh tempo, Dibatalkan)
    #[test]
    fn status_codes_round_trip_and_match_the_database_check() {
        let codes: Vec<&str> = InvoiceStatus::ALL.iter().map(|s| s.as_str()).collect();
        assert_eq!(codes, ["issued", "paid", "overdue", "cancelled"]);
        for s in InvoiceStatus::ALL {
            assert_eq!(InvoiceStatus::parse(s.as_str()), Some(s));
        }
        for bad in ["", "Issued", "awaiting_payment", "void"] {
            assert_eq!(InvoiceStatus::parse(bad), None, "{bad}");
        }
    }

    // trace: US-1906 AC2, US-1909 AC2, US-1910 AC2 dan Q3 = A; KEPUTUSAN-1325, KEPUTUSAN-1327, KEPUTUSAN-1549
    // (Lewat jatuh tempo belum ada)
    #[test]
    fn only_documented_invoice_transitions_are_allowed() {
        use InvoiceStatus as S;
        let allowed = [
            (None, S::Issued),
            (Some(S::Issued), S::Cancelled),
            (Some(S::Overdue), S::Cancelled),
            (Some(S::Issued), S::Paid),
            (Some(S::Paid), S::Issued),
        ];
        let froms = std::iter::once(None).chain(S::ALL.into_iter().map(Some));
        for from in froms {
            for to in S::ALL {
                assert_eq!(
                    InvoiceRules.allows(from, to),
                    allowed.contains(&(from, to)),
                    "{from:?} -> {to:?}"
                );
            }
        }
    }

    // trace: US-1906 AC2 (HR menerbitkan lewat konfirmasi), US-1909 AC2 ([USER] 2026-12-06: hanya Keuangan membatalkan),
    // US-1920 AC1 (HR membatalkan hanya lewat pembatalan pesanan, KEPUTUSAN-1434), US-1922 AC1 (sistem hanya → Lunas)
    #[test]
    fn only_documented_actors_may_move_an_invoice() {
        use InvoiceActorKind as A;
        use InvoiceStatus as S;
        let allowed = [
            (S::Issued, A::CorporateAdmin),
            (S::Issued, A::RsAdmin),
            (S::Cancelled, A::RsAdmin),
            (S::Cancelled, A::CorporateAdminCancellingOrder),
            (S::Paid, A::RsAdmin),
            (S::Paid, A::System),
        ];
        for to in S::ALL {
            for actor in [
                A::CorporateAdmin,
                A::CorporateAdminCancellingOrder,
                A::RsAdmin,
                A::System,
            ] {
                assert_eq!(
                    actor_may(to, actor),
                    allowed.contains(&(to, actor)),
                    "{to:?} oleh {actor:?}"
                );
            }
        }
    }

    // trace: US-1910 Q3 = A, KEPUTUSAN-1549 (Lunas kembali Terbit hanya oleh admin Ruang Sehat)
    #[test]
    fn unsettling_needs_rs_admin() {
        use InvoiceActorKind as A;
        use InvoiceStatus as S;
        assert!(actor_may_from(Some(S::Paid), S::Issued, A::RsAdmin));
        assert!(!actor_may_from(Some(S::Paid), S::Issued, A::CorporateAdmin));
        assert!(actor_may_from(None, S::Issued, A::CorporateAdmin));
        assert!(!actor_may_from(Some(S::Issued), S::Paid, A::CorporateAdmin));
    }

    // trace: KEPUTUSAN-1327 ([USER] 2026-12-06 Q4 = A: satu Keuangan, tanpa orang kedua)
    #[test]
    fn cancellation_needs_finance_under_the_current_rule() {
        assert_eq!(CANCEL_APPROVAL, CancelApproval::SingleFinance);
        assert!(may_cancel(CANCEL_APPROVAL, true));
        assert!(!may_cancel(CANCEL_APPROVAL, false));
    }

    // trace: KEPUTUSAN-1326 (kode alasan pembatalan), KEPUTUSAN-1434 (`order_cancelled`, US-1920)
    #[test]
    fn cancel_reason_codes_are_closed() {
        let codes: Vec<&str> = CancelReason::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(
            codes,
            [
                "company_data_correction",
                "bank_account_change",
                "other",
                "order_cancelled"
            ]
        );
    }

    // trace: KEPUTUSAN-1320 (IV-YYMMDD-XXXXXX, tanggal WIB, alfabet 32 tanpa bias)
    #[test]
    fn invoice_number_uses_the_wib_date_and_the_32_character_alphabet() {
        // 17:30 UTC 28 Februari = 00:30 WIB 1 Maret.
        let d = wib_date(datetime!(2027-02-28 17:30:00 UTC));
        assert_eq!(d, date!(2027 - 03 - 01));
        let n = invoice_number(d, [0, 1, 31, 32, 255, 18]);
        assert_eq!(n, "IV-270301-01Z0ZJ");
        // Pola sama dengan CHECK database ck_b2b_invoice_invoice_number.
        let tail = n.get(10..).unwrap_or_default();
        assert_eq!(tail.len(), 6);
        assert!(tail.bytes().all(|b| ALPHABET.contains(&b)));
        assert!(!tail.contains(['I', 'L', 'O', 'U']));
    }

    // trace: US-1909 AC5 (UP-80 "Lewat jatuh tempo"), KEPUTUSAN-1322 (berlaku sampai akhir hari jatuh tempo WIB),
    // KEPUTUSAN-1371 (diturunkan saat dibaca)
    #[test]
    fn issued_invoice_reads_as_overdue_only_after_the_due_day_ends() {
        use InvoiceStatus as S;
        let due = date!(2026 - 12 - 20);
        assert_eq!(
            effective_status(S::Issued, due, date!(2026 - 12 - 06)),
            S::Issued
        );
        assert_eq!(effective_status(S::Issued, due, due), S::Issued);
        assert_eq!(
            effective_status(S::Issued, due, date!(2026 - 12 - 21)),
            S::Overdue
        );
        // 23:59 WIB hari jatuh tempo masih Terbit; 00:00 WIB hari berikutnya Lewat jatuh tempo.
        assert_eq!(
            effective_status(
                S::Issued,
                due,
                wib_date(datetime!(2026-12-20 16:59:59.999 UTC))
            ),
            S::Issued
        );
        assert_eq!(
            effective_status(S::Issued, due, wib_date(datetime!(2026-12-20 17:00:00 UTC))),
            S::Overdue
        );
        // Lunas, Dibatalkan, dan Lewat jatuh tempo yang tersimpan tidak pernah berubah karena tanggal.
        for s in [S::Paid, S::Cancelled, S::Overdue] {
            assert_eq!(effective_status(s, due, date!(2027 - 06 - 01)), s, "{s:?}");
            assert_eq!(effective_status(s, due, date!(2026 - 12 - 01)), s, "{s:?}");
        }
    }

    // trace: KEPUTUSAN-1322 ([USER] 2026-12-06 Q2 = A: 14 hari kalender dari tanggal terbit WIB), PB-25
    #[test]
    fn due_date_counts_calendar_days_from_the_issue_date() {
        assert_eq!(
            due_date(date!(2026 - 12 - 20), 14),
            Some(date!(2027 - 01 - 03))
        );
        assert_eq!(
            due_date(date!(2027 - 02 - 20), 14),
            Some(date!(2027 - 03 - 06))
        );
        assert_eq!(
            due_date(date!(2026 - 12 - 06), 1),
            Some(date!(2026 - 12 - 07))
        );
    }
}
