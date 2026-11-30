//! Aturan murni tiket keluhan (US-1103, US-1104): status, kategori, tabel transisi per pelaku, jendela
//! pembukaan kembali 7 hari, nomor tiket, dan validasi teks. Tanpa I/O; waktu selalu dari `Clock` pemanggil
//! (KEPUTUSAN-131, KEPUTUSAN-562).

use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

/// US-1104 AC3: pasien membalas dalam 7 hari sejak penutupan = tiket dibuka kembali `[UP-30]`.
pub(super) const REOPEN_WINDOW: Duration = Duration::days(7);

/// Batas panjang teks pesan (karakter). PRD tidak menetapkan batas teks tiket (DD §0.2: ditetapkan validasi
/// API); angka teknis keputusan implementasi (KEPUTUSAN-563), bukan angka PRD.
pub(super) const MAX_BODY_CHARS: usize = 2000;

/// Percobaan membangkitkan ulang nomor tiket bila bentrok (skema fisik §8: paling banyak 5 kali).
pub(super) const TICKET_NUMBER_ATTEMPTS: usize = 5;

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8, KEPUTUSAN-107): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Status tiket (DD A16.2, US-1104 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TicketStatus {
    /// Baru.
    New,
    /// Diproses.
    InProgress,
    /// Menunggu pasien.
    AwaitingPatient,
    /// Selesai.
    Closed,
}

impl TicketStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::New => "new",
            Self::InProgress => "in_progress",
            Self::AwaitingPatient => "awaiting_patient",
            Self::Closed => "closed",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "new" => Some(Self::New),
            "in_progress" => Some(Self::InProgress),
            "awaiting_patient" => Some(Self::AwaitingPatient),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

/// Kategori keluhan (US-1103 AC1; CHECK `ck_complaint_ticket_category`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, utoipa::ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub(super) enum Category {
    /// Layanan.
    Service,
    /// Pembayaran.
    Payment,
    /// Akun.
    Account,
    /// Lainnya.
    Other,
}

impl Category {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Service => "service",
            Self::Payment => "payment",
            Self::Account => "account",
            Self::Other => "other",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        match s {
            "service" => Some(Self::Service),
            "payment" => Some(Self::Payment),
            "account" => Some(Self::Account),
            "other" => Some(Self::Other),
            _ => None,
        }
    }
}

/// Pelaku transisi (kolom `actor_type` riwayat).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Actor {
    /// Pasien pemilik tiket.
    Patient,
    /// Layanan Pelanggan.
    CustomerService,
}

impl Actor {
    pub(super) const fn actor_type(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::CustomerService => "rs_admin",
        }
    }
}

/// Tabel transisi per pelaku (implementasi `TransitionRules`, ADR-008 butir 2).
///
/// - Pasien: tiket baru (`∅ → new`); balasan saat "Menunggu pasien" mengembalikan ke antrean
///   (`awaiting_patient → in_progress`, KEPUTUSAN-561); pembukaan kembali (`closed → in_progress`,
///   US-1104 AC3, KEPUTUSAN-54). Batas 7 hari diperiksa [`may_reopen`] oleh service, bukan di tabel ini.
/// - Layanan Pelanggan: dari Baru, Diproses, atau Menunggu pasien ke Diproses, Menunggu pasien, atau Selesai,
///   tidak ke status yang sama. Tiket Selesai tidak dibuka kembali oleh staf (hanya oleh balasan pasien).
#[derive(Debug, Clone, Copy)]
pub(super) struct ComplaintRules {
    actor: Actor,
}

impl ComplaintRules {
    pub(super) const fn new(actor: Actor) -> Self {
        Self { actor }
    }
}

impl TransitionRules<TicketStatus> for ComplaintRules {
    fn allows(&self, from: Option<TicketStatus>, to: TicketStatus) -> bool {
        use TicketStatus::{AwaitingPatient, Closed, InProgress, New};
        match (self.actor, from, to) {
            (Actor::Patient, None, New)
            | (Actor::Patient, Some(Closed | AwaitingPatient), InProgress) => true,
            (
                Actor::CustomerService,
                Some(New | InProgress | AwaitingPatient),
                InProgress | AwaitingPatient | Closed,
            ) => from != Some(to),
            _ => false,
        }
    }
}

/// US-1104 AC3: balasan pasien membuka kembali tiket bila datang paling lambat 7 hari sesudah penutupan
/// (batas tepat 7 hari masih termasuk). `closed_at` dan `now` dari `Clock`, bukan jam database.
pub(super) fn may_reopen(closed_at: OffsetDateTime, now: OffsetDateTime) -> bool {
    now - closed_at <= REOPEN_WINDOW
}

/// Tanggal WIB (UTC+7) untuk bagian `YYMMDD` nomor tiket (skema fisik §8, ADR-017).
fn wib_date(at: OffsetDateTime) -> Date {
    at.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC))
        .date()
}

/// Nomor tiket `TK-YYMMDD-XXXXXX` dari waktu dan enam byte acak RNG (alfabet 32 karakter, KEPUTUSAN-107).
/// 256 habis dibagi 32, jadi `byte & 31` tidak bias.
pub(super) fn ticket_number(at: OffsetDateTime, random: [u8; 6]) -> String {
    let d = wib_date(at);
    let mut s = format!(
        "TK-{:02}{:02}{:02}-",
        d.year().rem_euclid(100),
        u8::from(d.month()),
        d.day()
    );
    for b in random {
        // `b & 31` selalu < 32 (panjang alfabet); `get` menjaga tanpa indeks langsung (lint indexing_slicing).
        s.push(
            ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
    s
}

/// Teks pesan: dipangkas, tidak kosong, paling banyak [`MAX_BODY_CHARS`] karakter. Karakter kendali selain
/// baris baru dan tab ditolak. Galat tidak menyalin isi teks (dapat memuat data kesehatan).
pub(super) fn normalize_body(field: &str, raw: &str) -> Result<String, FieldError> {
    let body = raw.trim();
    if body.is_empty() {
        return Err(FieldError::new(field, "required", "Teks wajib diisi"));
    }
    if body.chars().count() > MAX_BODY_CHARS {
        return Err(FieldError::new(
            field,
            "too_long",
            "Teks terlalu panjang (paling banyak 2000 karakter)",
        ));
    }
    if body
        .chars()
        .any(|c| c.is_control() && c != '\n' && c != '\r' && c != '\t')
    {
        return Err(FieldError::new(
            field,
            "invalid_format",
            "Teks memuat karakter yang tidak diizinkan",
        ));
    }
    Ok(body.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use TicketStatus::{AwaitingPatient, Closed, InProgress, New};
    use time::macros::datetime;

    const ALL: [TicketStatus; 4] = [New, InProgress, AwaitingPatient, Closed];

    // trace: US-1104 AC1 (status Baru, Diproses, Menunggu pasien, Selesai)
    #[test]
    fn status_and_category_round_trip() {
        for s in ALL {
            assert_eq!(TicketStatus::parse(s.as_str()), Some(s));
        }
        for c in [
            Category::Service,
            Category::Payment,
            Category::Account,
            Category::Other,
        ] {
            assert_eq!(Category::parse(c.as_str()), Some(c));
        }
        assert_eq!(TicketStatus::parse("reopened"), None);
        assert_eq!(Category::parse("refund"), None);
    }

    // trace: US-1103 AC1 (tiket baru berstatus Baru), US-1104 AC3, KEPUTUSAN-54, KEPUTUSAN-561
    #[test]
    fn patient_transitions_are_create_reopen_and_answer_only() {
        let r = ComplaintRules::new(Actor::Patient);
        assert!(r.allows(None, New));
        assert!(r.allows(Some(Closed), InProgress));
        assert!(r.allows(Some(AwaitingPatient), InProgress));
        for from in ALL {
            for to in ALL {
                let allowed = matches!(
                    (from, to),
                    (Closed, InProgress) | (AwaitingPatient, InProgress)
                );
                assert_eq!(r.allows(Some(from), to), allowed, "{from:?}->{to:?}");
            }
        }
        assert!(!r.allows(None, InProgress));
        assert!(!r.allows(None, Closed));
    }

    // trace: US-1104 AC1
    #[test]
    fn staff_transitions_never_target_new_never_reopen_and_never_repeat() {
        let r = ComplaintRules::new(Actor::CustomerService);
        assert!(!r.allows(None, New));
        for to in ALL {
            assert!(
                !r.allows(Some(Closed), to),
                "tiket Selesai tidak dibuka staf"
            );
            assert!(!r.allows(Some(New), New));
            assert!(
                !r.allows(Some(to), New),
                "tidak ada transisi kembali ke Baru"
            );
        }
        assert!(r.allows(Some(New), InProgress));
        assert!(r.allows(Some(New), AwaitingPatient));
        assert!(r.allows(Some(New), Closed));
        assert!(r.allows(Some(InProgress), AwaitingPatient));
        assert!(r.allows(Some(InProgress), Closed));
        assert!(r.allows(Some(AwaitingPatient), InProgress));
        assert!(r.allows(Some(AwaitingPatient), Closed));
        assert!(!r.allows(Some(InProgress), InProgress));
        assert!(!r.allows(Some(AwaitingPatient), AwaitingPatient));
    }

    // trace: US-1104 AC3 (7 hari; batas tepat masih termasuk)
    #[test]
    fn reopen_window_is_seven_days_inclusive() {
        let closed = datetime!(2027-01-10 03:00:00 UTC);
        assert!(may_reopen(closed, closed));
        assert!(may_reopen(
            closed,
            closed + Duration::days(7) - Duration::seconds(1)
        ));
        assert!(may_reopen(closed, closed + Duration::days(7)));
        assert!(!may_reopen(
            closed,
            closed + Duration::days(7) + Duration::seconds(1)
        ));
        assert!(!may_reopen(closed, closed + Duration::days(30)));
    }

    // trace: skema fisik §8 (KEPUTUSAN-107): TK-YYMMDD-XXXXXX, tanggal WIB
    #[test]
    fn ticket_number_uses_wib_date_and_the_32_character_alphabet() {
        // 2027-02-28 17:30 UTC = 2027-03-01 00:30 WIB.
        let n = ticket_number(datetime!(2027-02-28 17:30:00 UTC), [0, 1, 31, 32, 255, 18]);
        assert_eq!(n, "TK-270301-01Z0ZJ");
        assert_eq!(&n[..10], "TK-270301-");
        assert_eq!(n.len(), 16);
        assert!(n[10..].bytes().all(|b| ALPHABET.contains(&b)));
        assert!(!n[10..].contains(['I', 'L', 'O', 'U']));
    }

    // trace: US-1103 AC1 (deskripsi wajib), coding-standards §5.1 (batas panjang)
    #[test]
    fn body_is_trimmed_bounded_and_free_of_control_characters() {
        assert_eq!(normalize_body("body", "  halo \n").unwrap(), "halo");
        assert_eq!(normalize_body("body", "   ").unwrap_err().code, "required");
        assert!(normalize_body("body", &"a".repeat(MAX_BODY_CHARS)).is_ok());
        assert_eq!(
            normalize_body("body", &"a".repeat(MAX_BODY_CHARS + 1))
                .unwrap_err()
                .code,
            "too_long"
        );
        assert_eq!(
            normalize_body("body", "a\u{0}b").unwrap_err().code,
            "invalid_format"
        );
        assert!(normalize_body("body", "baris1\nbaris2\ttab").is_ok());
    }
}
