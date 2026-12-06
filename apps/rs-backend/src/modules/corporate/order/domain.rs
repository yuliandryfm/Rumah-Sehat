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
}

impl CorporateOrderStatus {
    /// Semua status, urutan UP-80.
    pub const ALL: [Self; 5] = [
        Self::AwaitingPayment,
        Self::PaidAwaitingSchedule,
        Self::Scheduled,
        Self::Completed,
        Self::Cancelled,
    ];

    /// Kode di database.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::PaidAwaitingSchedule => "paid_awaiting_schedule",
            Self::Scheduled => "scheduled",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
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
/// - Lunas, menunggu jadwal → Terjadwal (US-1911 AC1).
///
/// Selesai, Dibatalkan, dan pembalikan status menunggu PT-63 (UP-80 "transisi lengkap setelah PT-63"; US-1906 AC6),
/// jadi ditolak (gagal-tertutup, TD-350). Pelaku per transisi diperiksa use case pemanggil.
pub(in crate::modules::corporate) struct OrderRules;

impl TransitionRules<CorporateOrderStatus> for OrderRules {
    fn allows(&self, from: Option<CorporateOrderStatus>, to: CorporateOrderStatus) -> bool {
        use CorporateOrderStatus as S;
        matches!(
            (from, to),
            (None, S::AwaitingPayment)
                | (Some(S::AwaitingPayment), S::PaidAwaitingSchedule)
                | (Some(S::PaidAwaitingSchedule), S::Scheduled)
        )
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
                "cancelled"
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
    }

    // trace: UP-80 (transisi lengkap setelah PT-63), US-1906 AC2, US-1910 AC2, US-1911 AC1; KEPUTUSAN-1162, TD-350
    #[test]
    fn only_documented_transitions_are_allowed() {
        use CorporateOrderStatus as S;
        let allowed = [
            (None, S::AwaitingPayment),
            (Some(S::AwaitingPayment), S::PaidAwaitingSchedule),
            (Some(S::PaidAwaitingSchedule), S::Scheduled),
        ];
        let froms = std::iter::once(None).chain(S::ALL.into_iter().map(Some));
        for from in froms {
            for to in S::ALL {
                let expected = allowed.contains(&(from, to));
                assert_eq!(OrderRules.allows(from, to), expected, "{from:?} -> {to:?}");
            }
        }
    }
}
