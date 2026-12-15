//! Aturan murni pemesanan pendaftaran klinik/lab (US-402): jenis dan status pesanan (DD §0.9), tabel transisi PRD §3.6
//! untuk pelaku pasien, nomor pesanan dan kode check-in (skema fisik §8, KEPUTUSAN-107), dan validasi masukan. Tanpa
//! I/O; waktu dari `Clock` pemanggil (KEPUTUSAN-131).

use envelope::FieldError;
use status_flow::TransitionRules;
use time::{Date, OffsetDateTime, UtcOffset};

/// Percobaan membangkitkan ulang nomor yang bentrok (skema fisik §8: paling banyak 5 kali).
pub(super) const NUMBER_ATTEMPTS: usize = 5;

/// Batas atas Rupiah yang diterima (sama dengan batas harga katalog, CHECK `ck_order_price_quote_amounts`).
pub(super) const PRICE_MAX_IDR: i64 = 999_999_999_999;

/// Alfabet 32 karakter nomor yang dibaca manusia (skema fisik §8): tanpa I, L, O, U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Jenis pesanan pendaftaran (DD A8.1 `order_kind`), dari jenis rekanan pilihan layanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RegistrationKind {
    /// Pendaftaran klinik.
    Clinic,
    /// Pendaftaran lab.
    Lab,
}

impl RegistrationKind {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Clinic => "clinic_registration",
            Self::Lab => "lab_registration",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        match v {
            "clinic_registration" => Some(Self::Clinic),
            "lab_registration" => Some(Self::Lab),
            _ => None,
        }
    }
}

/// Status pesanan pendaftaran klinik/lab (DD §0.9; PRD §3.6 transisi bersama + "Pendaftaran klinik dan lab").
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OrderStatus {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Terkonfirmasi.
    Confirmed,
    /// Kedaluwarsa.
    Expired,
    /// Dibatalkan pasien.
    CancelledByPatient,
    /// Dibatalkan rekanan.
    CancelledByPartner,
    /// Dibatalkan sistem.
    CancelledBySystem,
    /// Check-in.
    CheckedIn,
    /// Pasien tidak hadir.
    PatientNoShow,
    /// Selesai.
    Completed,
}

impl OrderStatus {
    pub(super) const ALL: [Self; 9] = [
        Self::AwaitingPayment,
        Self::Confirmed,
        Self::Expired,
        Self::CancelledByPatient,
        Self::CancelledByPartner,
        Self::CancelledBySystem,
        Self::CheckedIn,
        Self::PatientNoShow,
        Self::Completed,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::AwaitingPayment => "awaiting_payment",
            Self::Confirmed => "confirmed",
            Self::Expired => "expired",
            Self::CancelledByPatient => "cancelled_by_patient",
            Self::CancelledByPartner => "cancelled_by_partner",
            Self::CancelledBySystem => "cancelled_by_system",
            Self::CheckedIn => "checked_in",
            Self::PatientNoShow => "patient_no_show",
            Self::Completed => "completed",
        }
    }

    pub(super) fn parse(v: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.as_str() == v)
    }

    /// Kode check-in hanya berlaku untuk pendaftaran "Terkonfirmasi" (US-403 AC1, AC3; US-404 AC4).
    pub(super) const fn check_in_code_valid(self) -> bool {
        matches!(self, Self::Confirmed)
    }
}

/// Pelaku pasien pada pesanan pendaftaran: hanya membuat pesanan (versi 1 "Menunggu pembayaran"). Pembatalan pasien
/// (US-805) belum dibangun.
pub(super) struct PatientCreates;

impl TransitionRules<OrderStatus> for PatientCreates {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!((from, to), (None, OrderStatus::AwaitingPayment))
    }
}

/// Tanggal WIB (UTC+7) untuk bagian `YYMMDD` (skema fisik §8, ADR-017).
fn wib_date(at: OffsetDateTime) -> Date {
    at.to_offset(UtcOffset::from_hms(7, 0, 0).unwrap_or(UtcOffset::UTC))
        .date()
}

fn push_random(s: &mut String, random: &[u8]) {
    for b in random {
        // `b & 31` selalu < 32; 256 habis dibagi 32 sehingga tidak bias.
        s.push(
            ALPHABET
                .get(usize::from(b & 31))
                .copied()
                .map_or('0', char::from),
        );
    }
}

/// Nomor pesanan `RS-YYMMDD-XXXXXX` (skema fisik §8, KEPUTUSAN-107).
pub(super) fn order_number(at: OffsetDateTime, random: [u8; 6]) -> String {
    let d = wib_date(at);
    let mut s = format!(
        "RS-{:02}{:02}{:02}-",
        d.year().rem_euclid(100),
        u8::from(d.month()),
        d.day()
    );
    push_random(&mut s, &random);
    s
}

/// Kode check-in 8 karakter tanpa tanggal (skema fisik §8; ditampilkan `XXXX-XXXX`).
pub(super) fn check_in_code(random: [u8; 8]) -> String {
    let mut s = String::with_capacity(8);
    push_random(&mut s, &random);
    s
}

/// ID di sistem rekanan: karakter aman path, 1..64 (sama dengan CHECK A7.4/A10.1).
pub(super) fn valid_external_id(v: &str) -> bool {
    let b = v.as_bytes();
    !b.is_empty()
        && b.len() <= 64
        && b.first().is_some_and(u8::is_ascii_alphanumeric)
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b':' | b'-'))
}

/// Isian pesanan yang sudah divalidasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RegistrationRequest {
    pub(super) care_recipient_id: foundation::Uuid,
    pub(super) offer_id: foundation::Uuid,
    pub(super) slot_external_id: String,
    pub(super) quoted_price_idr: i64,
}

/// Validasi isian (KU-01). ID yang bukan UUID ditolak di lapisan DTO.
pub(super) fn validate(
    care_recipient_id: foundation::Uuid,
    offer_id: foundation::Uuid,
    slot_external_id: &str,
    quoted_price_idr: i64,
) -> Result<RegistrationRequest, Vec<FieldError>> {
    let mut errors = Vec::new();
    if !valid_external_id(slot_external_id) {
        errors.push(FieldError::new(
            "slot_id",
            "invalid_format",
            "ID jadwal tidak valid",
        ));
    }
    if !(0..=PRICE_MAX_IDR).contains(&quoted_price_idr) {
        errors.push(FieldError::new(
            "quoted_price_idr",
            "out_of_range",
            "Harga tidak valid",
        ));
    }
    if errors.is_empty() {
        Ok(RegistrationRequest {
            care_recipient_id,
            offer_id,
            slot_external_id: slot_external_id.to_string(),
            quoted_price_idr,
        })
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: skema fisik §8 (KEPUTUSAN-107): RS-YYMMDD-XXXXXX tanggal WIB; kode check-in 8 karakter
    #[test]
    fn numbers_use_wib_date_and_the_32_character_alphabet() {
        let n = order_number(datetime!(2027-02-28 17:30:00 UTC), [0, 1, 31, 32, 255, 18]);
        assert_eq!(n, "RS-270301-01Z0ZJ");
        let c = check_in_code([0, 1, 31, 32, 255, 18, 7, 40]);
        assert_eq!(c, "01Z0ZJ78");
        assert!(!c.contains(['I', 'L', 'O', 'U']));
    }

    // trace: US-402 (pasien hanya membuat pesanan "Menunggu pembayaran"; PRD §3.6)
    #[test]
    fn patient_only_creates_awaiting_payment() {
        assert!(PatientCreates.allows(None, OrderStatus::AwaitingPayment));
        assert!(!PatientCreates.allows(None, OrderStatus::Confirmed));
        assert!(!PatientCreates.allows(
            Some(OrderStatus::AwaitingPayment),
            OrderStatus::AwaitingPayment
        ));
        for s in OrderStatus::ALL {
            assert_eq!(OrderStatus::parse(s.as_str()), Some(s));
        }
        assert!(!OrderStatus::AwaitingPayment.check_in_code_valid());
        assert!(OrderStatus::Confirmed.check_in_code_valid());
    }

    // trace: KU-01 (validasi isian), CHECK A10.1 ID rekanan
    #[test]
    fn request_is_validated() {
        let id = foundation::new_id();
        assert!(validate(id, id, "slot-1:a.b_c", 0).is_ok());
        let e = validate(id, id, "-x", -1).unwrap_err();
        assert_eq!(
            e.iter().map(|f| f.field.as_str()).collect::<Vec<_>>(),
            ["slot_id", "quoted_price_idr"]
        );
        assert!(validate(id, id, &"a".repeat(65), 1).is_err());
        assert!(validate(id, id, "", 1).is_err());
        assert!(validate(id, id, "a/b", 1).is_err());
        assert!(validate(id, id, "a", PRICE_MAX_IDR + 1).is_err());
        assert_eq!(
            RegistrationKind::parse("lab_registration"),
            Some(RegistrationKind::Lab)
        );
    }
}
