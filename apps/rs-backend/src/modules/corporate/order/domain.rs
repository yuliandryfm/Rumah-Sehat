//! Aturan murni pesanan korporat tanpa I/O (CR-047 Paket 2): status UP-80, jenis lokasi, dan tabel transisi untuk
//! `status_flow` (ADR-008 butir 2-3).

use status_flow::TransitionRules;

/// Status pesanan korporat (PRD UP-80, US-1906 AC2; kode sama dengan CHECK `ck_co_status_event_to_status`,
/// KEPUTUSAN-1162).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorporateOrderStatus {
    /// Menunggu pembayaran (status awal setiap pesanan, US-1906 AC2).
    AwaitingPayment,
    /// Lunas, menunggu jadwal (US-1910 AC2).
    PaidAwaitingSchedule,
    /// Terjadwal (US-1911 AC1).
    Scheduled,
    /// Selesai.
    Completed,
    /// Dibatalkan.
    Cancelled,
    /// Ditutup manual: kasus sesudah bayar diselesaikan di luar aplikasi, ditutup Keuangan dengan persetujuan orang
    /// kedua (UP-80 CR-057, US-1925 AC6, `[USER]` Q5 = A, KEPUTUSAN-1638, KEPUTUSAN-1639). Terminal.
    ClosedManually,
}

impl CorporateOrderStatus {
    /// Semua status, urutan UP-80.
    pub const ALL: [Self; 6] = [
        Self::AwaitingPayment,
        Self::PaidAwaitingSchedule,
        Self::Scheduled,
        Self::Completed,
        Self::Cancelled,
        Self::ClosedManually,
    ];

    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::PaidAwaitingSchedule => "paid_awaiting_schedule",
            Self::Scheduled => "scheduled",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::ClosedManually => "closed_manually",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == code)
    }
}

/// Lokasi pelaksanaan (US-1906 AC1; CHECK `ck_corporate_order_location_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum LocationKind {
    /// Di kantor perusahaan (on-site), dengan alamat.
    Onsite,
    /// Di klinik/lab rekanan.
    PartnerSite,
}

impl LocationKind {
    /// Kode di database.
    pub(in crate::modules::corporate) const fn as_str(self) -> &'static str {
        match self {
            Self::Onsite => "onsite",
            Self::PartnerSite => "partner_site",
        }
    }

    /// Mengurai kode database; kode tidak dikenal = `None`.
    pub(in crate::modules::corporate) fn parse(code: &str) -> Option<Self> {
        match code {
            "onsite" => Some(Self::Onsite),
            "partner_site" => Some(Self::PartnerSite),
            _ => None,
        }
    }
}

/// Tabel transisi pesanan korporat (KEPUTUSAN-1162). Hanya transisi yang tertulis di PRD:
/// - pesanan baru → Menunggu pembayaran (US-1906 AC2);
/// - Menunggu pembayaran → Lunas, menunggu jadwal (US-1910 AC2);
/// - Lunas, menunggu jadwal → Terjadwal (US-1911 AC1);
/// - Lunas, menunggu jadwal → Menunggu pembayaran: pembalik alokasi pembayaran yang disetujui orang kedua selama
///   pesanan belum terjadwal (US-1910, jawaban user Q3 = A 2026-12-07; KEPUTUSAN-1549);
/// - Menunggu pembayaran → Dibatalkan: HR membatalkan pesanan yang belum dibayar (US-1920 AC1, `[USER]` Q51-1 = A,
///   KEPUTUSAN-1430, KEPUTUSAN-1434). Dibatalkan final: tidak ada transisi keluar.
/// - Lunas, menunggu jadwal atau Terjadwal → Ditutup manual: penutupan manual oleh Keuangan yang disetujui orang kedua
///   (US-1925 AC6, `[USER]` Q5 = A, KEPUTUSAN-1639). Ditutup manual final: tidak ada transisi keluar.
///
/// Selesai, pembatalan setelah pembayaran (refund), dan pembalikan status lain menunggu PT-63 (UP-80 "transisi lengkap
/// setelah PT-63"; US-1906 AC6, US-1920 AC3), jadi ditolak (gagal-tertutup, TD-350). Pelaku per transisi diperiksa use
/// case pemanggil.
pub(in crate::modules::corporate) struct OrderRules;

impl TransitionRules<CorporateOrderStatus> for OrderRules {
    fn allows(&self, from: Option<CorporateOrderStatus>, to: CorporateOrderStatus) -> bool {
        use CorporateOrderStatus as S;
        matches!(
            (from, to),
            (None, S::AwaitingPayment)
                | (Some(S::AwaitingPayment), S::PaidAwaitingSchedule)
                | (Some(S::PaidAwaitingSchedule), S::Scheduled)
                | (Some(S::PaidAwaitingSchedule), S::AwaitingPayment)
                | (Some(S::AwaitingPayment), S::Cancelled)
                | (
                    Some(S::PaidAwaitingSchedule | S::Scheduled),
                    S::ClosedManually
                )
        )
    }
}

/// Jenis pelaku transisi (tanpa identitas; identitas dan keanggotaan diperiksa use case).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::modules::corporate) enum ActorKind {
    /// HR perusahaan pemilik pesanan.
    CorporateAdmin,
    /// Admin Ruang Sehat (sub-peran diperiksa kebijakan rute pemanggil).
    RsAdmin,
    /// Proses sistem.
    System,
}

/// Tabel pelaku per transisi (KEPUTUSAN-1164), gagal-tertutup:
/// - → Menunggu pembayaran (pesanan baru, versi 1; `OrderRules` hanya mengizinkannya dari "belum berstatus"): hanya HR
///   perusahaan, karena HR yang mengonfirmasi pesanan (US-1906 AC2 "Given HR mengonfirmasi").
/// - → Lunas, menunggu jadwal: admin Ruang Sehat (Keuangan; data lama: alokasi mutasi yang disetujui orang kedua,
///   US-1910 AC2, AC6, AC7) atau proses sistem (pelunasan otomatis dari payment gateway setelah cek status DOKU cocok,
///   CR-057 Paket 3, US-1922 AC1, ADR-036 butir 7); bukan HR.
/// - → Terjadwal: pihak yang menetapkan jadwal `[TIDAK DIKETAHUI]` (US-1911 AC1 "pihak dan cara konfirmasi rekanan:
///   PT-63"); tidak ada dokumen yang mengizinkan sistem atau rekanan, jadi hanya admin Ruang Sehat.
/// - → Dibatalkan: hanya HR perusahaan pemilik (US-1920 AC1, KEPUTUSAN-1434: pembatalan sebelum dibayar oleh HR;
///   pembatalan oleh Layanan Pelanggan atau Keuangan dan refund tidak ada di rilis ini, PT-63).
/// - → Selesai: belum ada transisinya (PT-63, TD-350), jadi tidak ada pelaku yang boleh.
/// - → Ditutup manual: hanya admin Ruang Sehat (Keuangan penyetuju pengajuan penutupan, US-1925 AC6; database
///   menegakkan pelaku = penyetuju keputusan yang cocok, `ck_co_status_event_closed_manually`).
/// - → Menunggu pembayaran dari Lunas, menunggu jadwal: hanya admin Ruang Sehat (Keuangan, pembalik alokasi yang
///   disetujui orang kedua, KEPUTUSAN-1549). Karena status tujuan sama dengan pesanan baru, pelaku untuk tujuan ini
///   dibedakan menurut status asal di [`actor_may_from`].
pub(in crate::modules::corporate) fn actor_may(to: CorporateOrderStatus, actor: ActorKind) -> bool {
    use CorporateOrderStatus as S;
    matches!(
        (to, actor),
        (
            S::AwaitingPayment,
            ActorKind::CorporateAdmin | ActorKind::RsAdmin
        ) | (
            S::PaidAwaitingSchedule,
            ActorKind::RsAdmin | ActorKind::System
        ) | (S::Scheduled | S::ClosedManually, ActorKind::RsAdmin)
            | (S::Cancelled, ActorKind::CorporateAdmin)
    )
}

/// Pelaku menurut status asal untuk tujuan Menunggu pembayaran (KEPUTUSAN-1164, -1549): pesanan baru hanya HR;
/// kembali dari Lunas, menunggu jadwal hanya admin Ruang Sehat; asal lain tidak ada pelaku (transisinya pun tidak ada).
/// Tujuan lain mengikuti [`actor_may`].
pub(in crate::modules::corporate) fn actor_may_from(
    from: Option<CorporateOrderStatus>,
    to: CorporateOrderStatus,
    actor: ActorKind,
) -> bool {
    use CorporateOrderStatus as S;
    match (from, to) {
        (None, S::AwaitingPayment) => actor == ActorKind::CorporateAdmin,
        (Some(S::PaidAwaitingSchedule), S::AwaitingPayment) => actor == ActorKind::RsAdmin,
        (Some(_), S::AwaitingPayment) => false,
        _ => actor_may(to, actor),
    }
}

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8, KEPUTUSAN-107): tanpa I, L, O, U.
const NUMBER_ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Nomor pesanan korporat `PK-YYMMDD-XXXXXX` (TD-573, KEPUTUSAN-1883, pola KEPUTUSAN-107) dari tanggal WIB menurut jam
/// database transaksi konfirmasi (sama dengan CHECK `ck_co_number_date` atas `created_at` bawaan `now()`) dan enam byte
/// acak RNG. 256 habis dibagi 32, jadi `byte & 31` tidak bias. Awalan `PK-` berbeda dari referensi pembayaran `KP-` dan
/// nomor invoice `IV-`.
pub(in crate::modules::corporate) fn order_number(date_wib: time::Date, random: [u8; 6]) -> String {
    let mut s = format!(
        "PK-{:02}{:02}{:02}-",
        date_wib.year().rem_euclid(100),
        u8::from(date_wib.month()),
        date_wib.day()
    );
    for b in random {
        s.push(
            NUMBER_ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
    s
}

/// Teks pengganti nama peserta snapshot pesanan yang sudah dihapus atau dianonimkan, di layar dan berkas ekspor HR
/// (KEPUTUSAN-3106; sama dengan `web/korporat` `TEKS_PESERTA_TIDAK_TERDAFTAR`).
pub(in crate::modules::corporate) const REMOVED_PARTICIPANT_LABEL: &str =
    "Peserta tidak lagi terdaftar";

/// Identitas peserta snapshot pesanan yang boleh dikirim ke HR. Baris snapshot yang dihapus atau dianonimkan
/// (`deleted_at` atau `anonymized_at` terisi) tidak membawa nama dan nomor induk (KEPUTUSAN-3106, TD-1908, TD-2081):
/// keduanya dibuang di sini, sebelum DTO, jadi tidak ada jalur HR (rekap kehadiran, tab Peserta, ringkasan hasil, dan
/// ekspornya) yang dapat mengirimnya. Daftar Back Office tidak memakai tipe ini.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::modules::corporate) struct ParticipantIdentity {
    /// `None` = peserta tidak lagi terdaftar.
    pub(in crate::modules::corporate) full_name: Option<String>,
    pub(in crate::modules::corporate) employee_number: Option<String>,
}

impl ParticipantIdentity {
    /// Identitas dari baris snapshot; `removed` = baris sudah dihapus atau dianonimkan.
    pub(in crate::modules::corporate) fn of(
        full_name: String,
        employee_number: Option<String>,
        removed: bool,
    ) -> Self {
        if removed {
            Self {
                full_name: None,
                employee_number: None,
            }
        } else {
            Self {
                full_name: Some(full_name),
                employee_number,
            }
        }
    }

    /// Masih terdaftar (baris snapshot belum dihapus atau dianonimkan).
    pub(in crate::modules::corporate) const fn registered(&self) -> bool {
        self.full_name.is_some()
    }

    /// Nama untuk sel berkas ekspor: nama snapshot, atau [`REMOVED_PARTICIPANT_LABEL`].
    pub(in crate::modules::corporate) fn export_name(&self) -> &str {
        self.full_name
            .as_deref()
            .unwrap_or(REMOVED_PARTICIPANT_LABEL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: UP-80, US-1906 AC2 (kode status sama dengan CHECK database)
    #[test]
    fn status_codes_round_trip_and_match_the_database_check() {
        let codes: Vec<&str> = CorporateOrderStatus::ALL
            .iter()
            .map(|s| s.as_str())
            .collect();
        assert_eq!(
            codes,
            [
                "awaiting_payment",
                "paid_awaiting_schedule",
                "scheduled",
                "completed",
                "cancelled",
                "closed_manually"
            ]
        );
        for s in CorporateOrderStatus::ALL {
            assert_eq!(CorporateOrderStatus::parse(s.as_str()), Some(s));
        }
        for bad in ["", "overdue", "Awaiting_payment", "paid"] {
            assert_eq!(CorporateOrderStatus::parse(bad), None, "{bad}");
        }
        assert_eq!(LocationKind::parse("onsite"), Some(LocationKind::Onsite));
        assert_eq!(
            LocationKind::parse("partner_site"),
            Some(LocationKind::PartnerSite)
        );
        assert_eq!(LocationKind::parse("online"), None);
        for l in [LocationKind::Onsite, LocationKind::PartnerSite] {
            assert_eq!(LocationKind::parse(l.as_str()), Some(l));
        }
    }

    // trace: US-1906 AC2, US-1910 AC2/AC6/AC7, US-1911 AC1 (PT-63 [TIDAK DIKETAHUI]); KEPUTUSAN-1164; US-1920 AC1
    // (hanya HR membatalkan, KEPUTUSAN-1434); US-1922 AC1 (sistem → Lunas, menunggu jadwal setelah cek status DOKU)
    #[test]
    fn only_documented_actors_may_move_an_order() {
        use ActorKind as A;
        use CorporateOrderStatus as S;
        let allowed = [
            (S::AwaitingPayment, A::CorporateAdmin),
            (S::AwaitingPayment, A::RsAdmin),
            (S::PaidAwaitingSchedule, A::RsAdmin),
            (S::PaidAwaitingSchedule, A::System),
            (S::Scheduled, A::RsAdmin),
            (S::Cancelled, A::CorporateAdmin),
            (S::ClosedManually, A::RsAdmin),
        ];
        for to in S::ALL {
            for actor in [A::CorporateAdmin, A::RsAdmin, A::System] {
                assert_eq!(
                    actor_may(to, actor),
                    allowed.contains(&(to, actor)),
                    "{to:?} oleh {actor:?}"
                );
            }
        }
    }

    // trace: UP-80 (transisi lengkap setelah PT-63), US-1906 AC2, US-1910 AC2, US-1911 AC1; KEPUTUSAN-1162, TD-350;
    // US-1920 AC1, AC3 (hanya Menunggu pembayaran → Dibatalkan; Dibatalkan final)
    #[test]
    fn only_documented_transitions_are_allowed() {
        use CorporateOrderStatus as S;
        let allowed = [
            (None, S::AwaitingPayment),
            (Some(S::AwaitingPayment), S::PaidAwaitingSchedule),
            (Some(S::PaidAwaitingSchedule), S::Scheduled),
            (Some(S::PaidAwaitingSchedule), S::AwaitingPayment),
            (Some(S::AwaitingPayment), S::Cancelled),
            (Some(S::PaidAwaitingSchedule), S::ClosedManually),
            (Some(S::Scheduled), S::ClosedManually),
        ];
        let froms = std::iter::once(None).chain(S::ALL.into_iter().map(Some));
        for from in froms {
            for to in S::ALL {
                let expected = allowed.contains(&(from, to));
                assert_eq!(OrderRules.allows(from, to), expected, "{from:?} -> {to:?}");
            }
        }
    }

    // trace: KEPUTUSAN-1164 (pesanan baru hanya HR), US-1910 Q3 = A / KEPUTUSAN-1549 (kembali ke Menunggu pembayaran
    // hanya admin Ruang Sehat dari Lunas, menunggu jadwal)
    #[test]
    fn awaiting_payment_actor_depends_on_origin() {
        use ActorKind as A;
        use CorporateOrderStatus as S;
        for actor in [A::CorporateAdmin, A::RsAdmin, A::System] {
            assert_eq!(
                actor_may_from(None, S::AwaitingPayment, actor),
                actor == A::CorporateAdmin,
                "{actor:?}"
            );
            assert_eq!(
                actor_may_from(Some(S::PaidAwaitingSchedule), S::AwaitingPayment, actor),
                actor == A::RsAdmin,
                "{actor:?}"
            );
            for from in [
                S::AwaitingPayment,
                S::Scheduled,
                S::Completed,
                S::Cancelled,
                S::ClosedManually,
            ] {
                assert!(
                    !actor_may_from(Some(from), S::AwaitingPayment, actor),
                    "{from:?} {actor:?}"
                );
            }
            assert_eq!(
                actor_may_from(Some(S::AwaitingPayment), S::PaidAwaitingSchedule, actor),
                actor_may(S::PaidAwaitingSchedule, actor)
            );
        }
    }

    // trace: TD-573, KEPUTUSAN-1883 (PK-YYMMDD-XXXXXX, tanggal WIB, alfabet 32 tanpa I/L/O/U, tanpa bias)
    #[test]
    fn order_number_uses_the_wib_date_and_the_32_character_alphabet() {
        let d = time::macros::date!(2027 - 03 - 01);
        assert_eq!(order_number(d, [0, 1, 31, 32, 255, 18]), "PK-270301-01Z0ZJ");
        assert_eq!(
            order_number(time::macros::date!(2026 - 12 - 20), [7; 6]),
            "PK-261220-777777"
        );
        // Setiap nilai byte memetakan ke alfabet; tidak pernah I, L, O, U.
        for b in 0..=255u8 {
            let n = order_number(d, [b; 6]);
            assert_eq!(n.len(), 16);
            assert!(!n[10..].contains(['I', 'L', 'O', 'U']), "{n}");
        }
    }
}
