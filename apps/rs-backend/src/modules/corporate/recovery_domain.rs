//! Domain pemulihan akses HR korporat lewat tiket (A32-T13, ADR-032 butir 7.3 dan 12; KEPUTUSAN-900–920):
//! status, pelaku, tabel transisi, nilai waktu dengan batas bawah konstanta, dan validasi isian teks.
//! Tanpa I/O; diuji unit.

use envelope::FieldError;
use status_flow::TransitionRules;
use std::time::Duration;

/// Status permintaan (CHECK `ck_car_state_status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum RecoveryStatus {
    New,
    AwaitingVerification,
    Verified,
    Approved,
    Executed,
    Rejected,
    Cancelled,
    Expired,
    ClosedAbuse,
}

impl RecoveryStatus {
    pub(super) const ALL: [Self; 9] = [
        Self::New,
        Self::AwaitingVerification,
        Self::Verified,
        Self::Approved,
        Self::Executed,
        Self::Rejected,
        Self::Cancelled,
        Self::Expired,
        Self::ClosedAbuse,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::AwaitingVerification => "awaiting_verification",
            Self::Verified => "verified",
            Self::Approved => "approved",
            Self::Executed => "executed",
            Self::Rejected => "rejected",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::ClosedAbuse => "closed_abuse",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }

    /// Status terbuka (indeks unik parsial `uqp_car_state_open_hr_account_id`).
    pub(super) const fn is_open(self) -> bool {
        matches!(
            self,
            Self::New | Self::AwaitingVerification | Self::Verified | Self::Approved
        )
    }
}

/// Kanal pengajuan (CHECK `ck_car_request_channel`). Pengajuan publik memakai [`Channel::PublicForm`]; kanal
/// petugas (`StaffPhone`, `StaffEmail`) dipakai pencatatan Layanan Pelanggan di backoffice (A32-T13b). `expect`
/// hanya menutupi dua varian petugas dan dilepas begitu keduanya dipakai (review kode O4).
#[expect(
    dead_code,
    reason = "kanal petugas dipakai pencatatan Layanan Pelanggan A32-T13b"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Channel {
    PublicForm,
    StaffPhone,
    StaffEmail,
}

impl Channel {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PublicForm => "public_form",
            Self::StaffPhone => "staff_phone",
            Self::StaffEmail => "staff_email",
        }
    }
}

/// Alasan pengajuan (CHECK `ck_car_request_reason_code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReasonCode {
    LostNumber,
    ChangedNumber,
    Other,
}

impl ReasonCode {
    pub(super) const ALL: [Self; 3] = [Self::LostNumber, Self::ChangedNumber, Self::Other];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::LostNumber => "lost_number",
            Self::ChangedNumber => "changed_number",
            Self::Other => "other",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|v| v.as_str() == s)
    }
}

/// Pelaku transisi. Pelaku selain pengaju publik dipakai jalur backoffice, korporat, dan worker (A32-T13b).
/// `actor_type` di riwayat: Layanan Pelanggan dan Verifikator = `rs_admin`.
#[cfg_attr(not(test), expect(dead_code, reason = "pelaku lain dipakai A32-T13b"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Actor {
    /// Pengaju tanpa login (formulir publik) atau pemegang token "Bukan saya, batalkan".
    Anonymous,
    /// HR korporat (pemilik akun lewat sesi, atau HR rekan).
    CorporateAdmin,
    /// Layanan Pelanggan.
    CustomerService,
    /// Verifikator.
    Verifier,
    /// Worker (eksekusi, kedaluwarsa, prasyarat gagal).
    System,
}

impl Actor {
    pub(super) const fn actor_type(self) -> &'static str {
        match self {
            Self::Anonymous => "anonymous",
            Self::CorporateAdmin => "corporate_admin",
            Self::CustomerService | Self::Verifier => "rs_admin",
            Self::System => "system",
        }
    }
}

/// Tabel transisi per pelaku (ADR-008 butir 2; rancangan A32-T13 §2.5 dan Revisi 2, KEPUTUSAN-933). Aturan dua
/// orang dan syarat saksi diperiksa service dan DB, bukan di tabel ini. Pasangan pelaku-status yang sama ditegakkan
/// DB (`ck_car_status_event_actor_type_to_status`):
/// - penolakan (`rejected`) oleh Verifikator atau HR rekan, hanya sebelum `approved` (R2.2: penolakan rekan saat
///   `approved` menjadi `cancelled` alasan `peer_rejected`);
/// - penutupan penyalahgunaan (`closed_abuse`) hanya oleh Verifikator dan hanya sebelum `approved` (§2.5);
///   permintaan `approved` dihentikan lewat pembatalan.
#[derive(Debug, Clone, Copy)]
pub(super) struct RecoveryRules {
    actor: Actor,
}

impl RecoveryRules {
    pub(super) const fn new(actor: Actor) -> Self {
        Self { actor }
    }
}

impl TransitionRules<RecoveryStatus> for RecoveryRules {
    fn allows(&self, from: Option<RecoveryStatus>, to: RecoveryStatus) -> bool {
        use RecoveryStatus::{
            Approved, AwaitingVerification, Cancelled, ClosedAbuse, Executed, Expired, New,
            Rejected, Verified,
        };
        let open = from.is_some_and(RecoveryStatus::is_open);
        match (self.actor, from, to) {
            // Pengajuan: formulir publik atau dicatat Layanan Pelanggan.
            (Actor::Anonymous | Actor::CustomerService, None, New) => true,
            // Pembatalan oleh pemilik (token/sesi), rekan, Layanan Pelanggan, Verifikator, atau worker.
            (_, Some(_), Cancelled) => open,
            (Actor::CustomerService, Some(New), AwaitingVerification)
            | (Actor::CustomerService, Some(AwaitingVerification), Verified)
            | (Actor::Verifier, Some(Verified), Approved)
            | (
                Actor::Verifier | Actor::CorporateAdmin,
                Some(New | AwaitingVerification | Verified),
                Rejected,
            )
            | (Actor::System, Some(Approved), Executed)
            | (Actor::System, Some(New | AwaitingVerification | Verified), Expired)
            | (Actor::Verifier, Some(New | AwaitingVerification | Verified), ClosedAbuse) => true,
            _ => false,
        }
    }
}

/// Nilai waktu alur pemulihan. Dapat dikonfigurasi, tetapi tidak di bawah batas bawah konstanta
/// (KEPUTUSAN-916; `[USER]` Q-01 A dan Q-03 A, KEPUTUSAN-920).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryTimings {
    /// Masa tunggu sejak disetujui sampai dieksekusi (≥ 24 jam).
    pub waiting: Duration,
    /// Jendela konfirmasi rekan J1 sebelum J3 boleh dipakai (≥ 48 jam).
    pub peer_window: Duration,
    /// Nomor telepon kantor yang dikoreksi kurang dari ini tidak dipakai untuk J3 (≥ 30 hari).
    pub office_phone_block: Duration,
    /// Rekan yang dipulihkan kurang dari ini tidak menjadi saksi (≥ 7 hari).
    pub recent_recovery_block: Duration,
    /// Permintaan yang belum disetujui kedaluwarsa sesudah ini (≥ 7 hari).
    pub expiry: Duration,
}

const HOUR: u64 = 3_600;
const DAY: u64 = 86_400;

impl RecoveryTimings {
    /// Batas bawah (sekaligus nilai bawaan) yang disetujui user.
    pub const MINIMUM: Self = Self {
        waiting: Duration::from_secs(24 * HOUR),
        peer_window: Duration::from_secs(48 * HOUR),
        office_phone_block: Duration::from_secs(30 * DAY),
        recent_recovery_block: Duration::from_secs(7 * DAY),
        expiry: Duration::from_secs(7 * DAY),
    };

    /// Selisih minimum kedaluwarsa permintaan terhadap masa tunggu (rancangan R2.12: kedaluwarsa ≥ masa tunggu +
    /// 1 hari; KEPUTUSAN-938).
    pub const EXPIRY_MARGIN: Duration = Duration::from_secs(DAY);

    /// Menolak nilai di bawah batas bawah dan kedaluwarsa yang kurang dari masa tunggu + [`Self::EXPIRY_MARGIN`].
    /// Nama nilai yang gagal dikembalikan untuk pesan galat konfigurasi saat start.
    pub fn validate(self) -> Result<Self, &'static str> {
        let m = Self::MINIMUM;
        if self.waiting < m.waiting {
            return Err("waiting");
        }
        if self.peer_window < m.peer_window {
            return Err("peer_window");
        }
        if self.office_phone_block < m.office_phone_block {
            return Err("office_phone_block");
        }
        if self.recent_recovery_block < m.recent_recovery_block {
            return Err("recent_recovery_block");
        }
        if self.expiry < m.expiry || self.expiry < self.waiting.saturating_add(Self::EXPIRY_MARGIN)
        {
            return Err("expiry");
        }
        Ok(self)
    }
}

impl Default for RecoveryTimings {
    fn default() -> Self {
        Self::MINIMUM
    }
}

/// Batas kuota (rancangan R2.0): satu terbuka per akun (indeks unik), tiga per 30 hari per akun (tanpa
/// `closed_abuse` dan pembatalan pemilik lewat token), tiga terbuka per perusahaan.
pub(super) const REQUESTS_PER_ACCOUNT_WINDOW: i64 = 3;
pub(super) const ACCOUNT_WINDOW: Duration = Duration::from_secs(30 * DAY);
pub(super) const OPEN_PER_COMPANY: i64 = 3;

/// Panjang maksimum isian teks bebas: nama 120, keterangan 500 karakter (rancangan §2.3 dan §3.1; review kode R3,
/// KEPUTUSAN-938).
pub(super) const NAME_MAX_CHARS: usize = 120;
pub(super) const NOTE_MAX_CHARS: usize = 500;

fn forbidden(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')
}

/// Isian teks: dipangkas, tidak kosong (bila `required`), ≤ `max` karakter, tanpa karakter kendali atau
/// penanda arah teks. Baris baru diizinkan untuk catatan (`multiline`).
pub(super) fn normalize_text(
    field: &str,
    raw: &str,
    max: usize,
    multiline: bool,
) -> Result<String, FieldError> {
    let v = raw.trim();
    if v.is_empty() {
        return Err(FieldError::new(field, "required", "Wajib diisi"));
    }
    if v.chars().count() > max {
        return Err(FieldError::new(field, "too_long", "Terlalu panjang"));
    }
    if v.chars()
        .any(|c| forbidden(c) && !(multiline && (c == '\n' || c == '\r' || c == '\t')))
    {
        return Err(FieldError::new(
            field,
            "invalid_characters",
            "Memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(v.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use RecoveryStatus::*;

    #[test]
    fn status_round_trips_and_open_set_matches_partial_index() {
        for s in RecoveryStatus::ALL {
            assert_eq!(RecoveryStatus::parse(s.as_str()), Some(s));
        }
        assert_eq!(RecoveryStatus::parse("reopened"), None);
        let open: Vec<_> = RecoveryStatus::ALL
            .into_iter()
            .filter(|s| s.is_open())
            .collect();
        assert_eq!(open, vec![New, AwaitingVerification, Verified, Approved]);
    }

    #[test]
    fn only_public_form_and_customer_service_create() {
        for a in [Actor::Anonymous, Actor::CustomerService] {
            assert!(RecoveryRules::new(a).allows(None, New));
        }
        for a in [Actor::CorporateAdmin, Actor::Verifier, Actor::System] {
            assert!(!RecoveryRules::new(a).allows(None, New));
        }
        for s in RecoveryStatus::ALL.into_iter().filter(|s| *s != New) {
            for a in [
                Actor::Anonymous,
                Actor::CorporateAdmin,
                Actor::CustomerService,
                Actor::Verifier,
                Actor::System,
            ] {
                assert!(!RecoveryRules::new(a).allows(None, s), "{a:?} {s:?}");
            }
        }
    }

    #[test]
    fn two_person_split_customer_service_verifies_verifier_approves() {
        let cs = RecoveryRules::new(Actor::CustomerService);
        let ver = RecoveryRules::new(Actor::Verifier);
        assert!(cs.allows(Some(New), AwaitingVerification));
        assert!(cs.allows(Some(AwaitingVerification), Verified));
        assert!(!cs.allows(Some(Verified), Approved));
        assert!(!cs.allows(Some(Verified), Rejected));
        assert!(ver.allows(Some(Verified), Approved));
        assert!(!ver.allows(Some(AwaitingVerification), Approved));
        assert!(!ver.allows(Some(AwaitingVerification), Verified));
        assert!(!RecoveryRules::new(Actor::CorporateAdmin).allows(Some(Verified), Approved));
        assert!(!RecoveryRules::new(Actor::System).allows(Some(Verified), Approved));
    }

    #[test]
    fn only_system_executes_and_expires_and_never_from_final_states() {
        let sys = RecoveryRules::new(Actor::System);
        assert!(sys.allows(Some(Approved), Executed));
        assert!(!sys.allows(Some(Verified), Executed));
        assert!(!sys.allows(Some(Approved), Expired));
        for a in [
            Actor::CustomerService,
            Actor::Verifier,
            Actor::CorporateAdmin,
            Actor::Anonymous,
        ] {
            assert!(!RecoveryRules::new(a).allows(Some(Approved), Executed));
        }
        for fin in [Executed, Rejected, Cancelled, Expired, ClosedAbuse] {
            for to in RecoveryStatus::ALL {
                for a in [
                    Actor::Anonymous,
                    Actor::CorporateAdmin,
                    Actor::CustomerService,
                    Actor::Verifier,
                    Actor::System,
                ] {
                    assert!(
                        !RecoveryRules::new(a).allows(Some(fin), to),
                        "{a:?} {fin:?}->{to:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn cancel_from_any_open_state_including_approved() {
        for a in [
            Actor::Anonymous,
            Actor::CorporateAdmin,
            Actor::CustomerService,
            Actor::Verifier,
            Actor::System,
        ] {
            for s in [New, AwaitingVerification, Verified, Approved] {
                assert!(RecoveryRules::new(a).allows(Some(s), Cancelled));
            }
        }
        assert!(!RecoveryRules::new(Actor::CustomerService).allows(Some(New), ClosedAbuse));
    }

    // trace: rancangan §2.5, R2.2; review kode R1 (KEPUTUSAN-933)
    #[test]
    fn abuse_closure_and_rejection_only_before_approval() {
        let ver = RecoveryRules::new(Actor::Verifier);
        let peer = RecoveryRules::new(Actor::CorporateAdmin);
        for s in [New, AwaitingVerification, Verified] {
            assert!(ver.allows(Some(s), ClosedAbuse), "{s:?}");
            assert!(ver.allows(Some(s), Rejected), "{s:?}");
            assert!(peer.allows(Some(s), Rejected), "rekan menolak {s:?}");
        }
        // Permintaan yang sudah disetujui hanya dapat dibatalkan (penolakan rekan = cancelled peer_rejected).
        assert!(!ver.allows(Some(Approved), ClosedAbuse));
        assert!(!ver.allows(Some(Approved), Rejected));
        assert!(!peer.allows(Some(Approved), Rejected));
        assert!(peer.allows(Some(Approved), Cancelled));
        for a in [Actor::Anonymous, Actor::CustomerService, Actor::System] {
            for s in [New, AwaitingVerification, Verified] {
                assert!(!RecoveryRules::new(a).allows(Some(s), Rejected), "{a:?}");
                assert!(!RecoveryRules::new(a).allows(Some(s), ClosedAbuse), "{a:?}");
            }
        }
        assert!(!peer.allows(Some(New), ClosedAbuse));
    }

    #[test]
    fn timings_reject_values_below_hard_lower_bounds() {
        let m = RecoveryTimings::MINIMUM;
        assert_eq!(m.validate(), Ok(m));
        assert_eq!(m.waiting, Duration::from_secs(86_400));
        assert_eq!(m.expiry, Duration::from_secs(7 * 86_400));
        let one = Duration::from_secs(1);
        let cases: [(RecoveryTimings, &str); 7] = [
            (
                RecoveryTimings {
                    waiting: m.waiting - one,
                    ..m
                },
                "waiting",
            ),
            (
                RecoveryTimings {
                    peer_window: m.peer_window - one,
                    ..m
                },
                "peer_window",
            ),
            (
                RecoveryTimings {
                    office_phone_block: m.office_phone_block - one,
                    ..m
                },
                "office_phone_block",
            ),
            (
                RecoveryTimings {
                    recent_recovery_block: m.recent_recovery_block - one,
                    ..m
                },
                "recent_recovery_block",
            ),
            (
                RecoveryTimings {
                    expiry: m.expiry - one,
                    ..m
                },
                "expiry",
            ),
            (
                RecoveryTimings {
                    waiting: m.expiry,
                    ..m
                },
                "expiry",
            ),
            // trace: rancangan R2.12, review kode R2: kedaluwarsa ≥ masa tunggu + 1 hari (KEPUTUSAN-938).
            (
                RecoveryTimings {
                    waiting: m.expiry - Duration::from_secs(86_400) + one,
                    ..m
                },
                "expiry",
            ),
        ];
        for (t, name) in cases {
            assert_eq!(t.validate(), Err(name));
        }
        let longer = RecoveryTimings {
            waiting: m.waiting * 2,
            expiry: m.expiry * 2,
            ..m
        };
        assert_eq!(longer.validate(), Ok(longer));
        let edge = RecoveryTimings {
            waiting: m.expiry - Duration::from_secs(86_400),
            ..m
        };
        assert_eq!(edge.validate(), Ok(edge), "tepat masa tunggu + 1 hari");
        assert_eq!(NOTE_MAX_CHARS, 500, "rancangan §2.3");
    }

    #[test]
    fn text_is_trimmed_bounded_and_free_of_control_and_bidi_characters() {
        assert_eq!(normalize_text("n", "  Budi  ", 120, false).unwrap(), "Budi");
        assert_eq!(
            normalize_text("n", "   ", 120, false).unwrap_err().code,
            "required"
        );
        assert_eq!(
            normalize_text("n", &"a".repeat(121), 120, false)
                .unwrap_err()
                .code,
            "too_long"
        );
        assert!(normalize_text("n", &"é".repeat(120), 120, false).is_ok());
        assert_eq!(
            normalize_text("n", "Bu\u{202e}di", 120, false)
                .unwrap_err()
                .code,
            "invalid_characters"
        );
        assert_eq!(
            normalize_text("n", "Bu\ndi", 120, false).unwrap_err().code,
            "invalid_characters"
        );
        assert!(normalize_text("n", "baris\nkedua", 1000, true).is_ok());
        assert_eq!(
            normalize_text("n", "a\u{0}b", 1000, true).unwrap_err().code,
            "invalid_characters"
        );
    }
}
