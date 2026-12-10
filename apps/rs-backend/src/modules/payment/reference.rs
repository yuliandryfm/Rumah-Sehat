//! Referensi pembayaran yang dikirim ke payment gateway (`order.invoice_number` DOKU) dan pemilahan kanal
//! pembayaran dari referensi itu (CR-057 Paket 2; ADR-036 butir 6 dan 7; TD-127 gerbang G2 dan G3).
//!
//! - [`GatewayOrderRef`]: satu-satunya tipe yang boleh masuk ke path cek status DOKU
//!   (`/orders/v1/status/{order.invoice_number}`, `[SRC-1129]`). Bentuk `[A-Za-z0-9_-]{1,30}` dan diawali huruf
//!   (G2, G3): 30 = batas `order.invoice_number` bila kanal kartu kredit aktif `[SRC-1124]` `[SRC-1947]`; tanpa
//!   `/`, `?`, `%`, `.`, sehingga tidak dapat mengubah path permintaan keluar.
//! - [`PaymentChannel`]: awalan `KP-` = pembayaran invoice korporat (format `KP-YYMMDD-XXXXXX`, alfabet 32 karakter
//!   docs/05-physical-schema.md §8), referensi sah lain = pembayaran pasien (A12), selain itu tidak dikenal
//!   (disimpan sebagai bukti saja, ADR-036 butir 7). Referensi berawalan `KP-` yang formatnya salah TIDAK pernah
//!   jatuh ke kanal pasien.

use std::fmt;

/// Panjang maksimum referensi (batas `order.invoice_number` saat kanal kartu aktif `[SRC-1124]`).
pub const MAX_ORDER_REF_CHARS: usize = 30;

/// Awalan referensi pembayaran invoice korporat (ADR-036 butir 6).
pub const CORPORATE_PREFIX: &str = "KP-";

/// Alfabet bagian acak nomor yang dibaca manusia (docs/05-physical-schema.md §8, KEPUTUSAN-107).
const HUMAN_ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Referensi pembayaran yang sudah divalidasi (G2/G3).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct GatewayOrderRef(String);

/// Referensi tidak memenuhi bentuk G2/G3 (pesan statis, tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidOrderRef;

impl fmt::Display for InvalidOrderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid_order_ref")
    }
}

impl std::error::Error for InvalidOrderRef {}

impl GatewayOrderRef {
    /// Memvalidasi referensi: 1–30 karakter `[A-Za-z0-9_-]`, karakter pertama huruf ASCII.
    pub fn parse(raw: &str) -> Result<Self, InvalidOrderRef> {
        let first_is_letter = raw.bytes().next().is_some_and(|b| b.is_ascii_alphabetic());
        let charset_ok = raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if !first_is_letter || !charset_ok || raw.len() > MAX_ORDER_REF_CHARS {
            return Err(InvalidOrderRef);
        }
        Ok(Self(raw.to_owned()))
    }

    /// Teks referensi.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for GatewayOrderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Referensi bukan data pribadi (ADR-036 butir 6), boleh tampil di log.
        f.debug_tuple("GatewayOrderRef").field(&self.0).finish()
    }
}

impl fmt::Display for GatewayOrderRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Kanal pembayaran menurut referensi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaymentChannel {
    /// Pembayaran invoice korporat (`KP-YYMMDD-XXXXXX`, tabel `b2b_payment_*`).
    Corporate(GatewayOrderRef),
    /// Pembayaran pesanan pasien (A12).
    Patient(GatewayOrderRef),
    /// Referensi tidak ada, tidak sah, atau berawalan `KP-` dengan format salah: bukti saja.
    Unknown,
}

impl PaymentChannel {
    /// Kode kanal untuk log (tanpa nilai referensi).
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Corporate(_) => "corporate",
            Self::Patient(_) => "patient",
            Self::Unknown => "unknown",
        }
    }
}

/// `KP-` + 6 digit tanggal + `-` + 6 karakter alfabet §8.
fn corporate_format_ok(raw: &str) -> bool {
    let b = raw.as_bytes();
    b.len() == 16
        && raw.starts_with(CORPORATE_PREFIX)
        && b.get(3..9)
            .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
        && b.get(9) == Some(&b'-')
        && b.get(10..16)
            .is_some_and(|r| r.iter().all(|c| HUMAN_ALPHABET.contains(c)))
}

/// Memilah referensi notifikasi ke kanal pembayarannya (ADR-036 butir 7).
pub fn classify(reference: Option<&str>) -> PaymentChannel {
    let Some(raw) = reference else {
        return PaymentChannel::Unknown;
    };
    if raw.starts_with(CORPORATE_PREFIX) {
        return match GatewayOrderRef::parse(raw) {
            Ok(r) if corporate_format_ok(raw) => PaymentChannel::Corporate(r),
            _ => PaymentChannel::Unknown,
        };
    }
    match GatewayOrderRef::parse(raw) {
        Ok(r) => PaymentChannel::Patient(r),
        Err(InvalidOrderRef) => PaymentChannel::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-127 G2, G3
    #[test]
    fn order_ref_accepts_only_safe_short_tokens_starting_with_a_letter() {
        for ok in [
            "KP-270301-5M8RTQ",
            "RS-270301-7K3QXP",
            "a",
            "INV_1-x",
            &"A".repeat(30),
        ] {
            assert_eq!(GatewayOrderRef::parse(ok).unwrap().as_str(), ok, "{ok}");
        }
        for bad in [
            "",
            "1KP-270301-5M8RTQ",
            "-KP",
            "KP/270301",
            "KP-27..01",
            "KP-270301?x=1",
            "KP%2F",
            "KP 270301",
            "KP-270301-5M8RTQ\n",
            "Ä",
            &"A".repeat(31),
        ] {
            assert_eq!(GatewayOrderRef::parse(bad), Err(InvalidOrderRef), "{bad:?}");
        }
    }

    // trace: ADR-036 butir 7 (pemilahan awalan KP-)
    #[test]
    fn corporate_prefix_goes_to_corporate_only_with_exact_format() {
        assert_eq!(
            classify(Some("KP-270301-5M8RTQ")).as_str(),
            "corporate",
            "format sah"
        );
        for malformed in [
            "KP-270301-5M8RT",   // pendek
            "KP-270301-5M8RTQ1", // panjang
            "KP-2703A1-5M8RTQ",  // tanggal bukan angka
            "KP-270301_5M8RTQ",  // pemisah salah
            "KP-270301-5M8RTI",  // I bukan alfabet §8
            "KP-270301-5m8rtq",  // huruf kecil
            "KP-",
        ] {
            assert_eq!(
                classify(Some(malformed)),
                PaymentChannel::Unknown,
                "{malformed}"
            );
        }
    }

    #[test]
    fn other_valid_refs_are_patient_and_invalid_or_missing_are_unknown() {
        assert!(matches!(
            classify(Some("RS-270301-7K3QXP")),
            PaymentChannel::Patient(_)
        ));
        // `kp-` huruf kecil bukan awalan korporat; referensi sah lain dianggap pasien.
        assert!(matches!(
            classify(Some("kp-270301-5M8RTQ")),
            PaymentChannel::Patient(_)
        ));
        assert_eq!(classify(None), PaymentChannel::Unknown);
        assert_eq!(classify(Some("1234")), PaymentChannel::Unknown);
        assert_eq!(classify(Some("INV.1")), PaymentChannel::Unknown);
    }
}
