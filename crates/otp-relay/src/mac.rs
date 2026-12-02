//! MAC tantangan (ADR-032 butir 3, KEPUTUSAN-474, KEPUTUSAN-755).
//!
//! `HMAC-SHA256(K_host, frame)`; `frame` = label domain, salt, challenge_id, realm, account_ref, purpose, recipient,
//! kode, berurutan, masing-masing didahului panjangnya (u32 big-endian), sehingga batas bidang tidak ambigu.
//! Keycloak menghitung ulang bentuk yang sama; vektor bersama: `vectors/mac.json`.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, SHA256_LEN, SecretBytes, secret_bytes};

/// Label domain versi 1.
pub const MAC_LABEL_V1: &str = "rs.otp-challenge.v1";
/// Panjang salt (byte).
pub const SALT_LEN: usize = 16;
/// Panjang `K_host` (byte).
pub const MAC_KEY_LEN: usize = 32;

/// Bidang yang diikat MAC selain kode.
#[derive(Debug, Clone, Copy)]
pub struct MacFields<'a> {
    /// Salt acak per tantangan.
    pub salt: &'a [u8],
    /// ID tantangan (UUID kanonik huruf kecil).
    pub challenge_id: &'a str,
    /// Realm Keycloak.
    pub realm: &'a str,
    /// ID pengguna Keycloak.
    pub account_ref: &'a str,
    /// Tujuan.
    pub purpose: &'a str,
    /// Nomor bentuk simpan.
    pub recipient: &'a str,
}

/// `K_host` ditolak (tanpa nilai).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacKeyError;

impl std::fmt::Display for MacKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("kunci MAC relay tidak valid")
    }
}

impl std::error::Error for MacKeyError {}

/// `K_host` beserta penandanya. `Debug` tersamar.
pub struct MacKey {
    id: String,
    key: HmacSha256Key,
}

impl std::fmt::Debug for MacKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MacKey({})", self.id)
    }
}

impl MacKey {
    /// `id` = `[a-z0-9-]{1,32}`; `key_base64` = tepat 32 byte, base64 standar.
    pub fn new(id: &str, key_base64: &str) -> Result<Self, MacKeyError> {
        let id_ok = (1..=32).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        let raw: SecretBytes = secret_bytes(STANDARD.decode(key_base64).map_err(|_| MacKeyError)?);
        if !id_ok || raw.expose().len() != MAC_KEY_LEN {
            return Err(MacKeyError);
        }
        Ok(Self {
            id: id.to_string(),
            key: HmacSha256Key::new(raw.expose()).map_err(|_| MacKeyError)?,
        })
    }

    /// Penanda kunci (`key_id`).
    pub fn id(&self) -> &str {
        &self.id
    }

    /// MAC satu tantangan.
    pub fn sign(&self, f: &MacFields<'_>, code: &[u8]) -> [u8; SHA256_LEN] {
        let msg = secret_bytes(frame(&[
            MAC_LABEL_V1.as_bytes(),
            f.salt,
            f.challenge_id.as_bytes(),
            f.realm.as_bytes(),
            f.account_ref.as_bytes(),
            f.purpose.as_bytes(),
            f.recipient.as_bytes(),
            code,
        ]));
        self.key.sign(msg.expose())
    }
}

/// Menyambung bidang dengan awalan panjang u32 big-endian.
pub(crate) fn frame(parts: &[&[u8]]) -> Vec<u8> {
    // Kapasitas dihitung di muka supaya tidak ada realokasi yang meninggalkan salinan kode.
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.len() + 4).sum());
    for p in parts {
        // Semua bidang dibatasi jauh di bawah u32 (badan permintaan 2 KiB).
        let len = u32::try_from(p.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key() -> MacKey {
        MacKey::new("k1", &STANDARD.encode([7u8; 32])).unwrap()
    }

    fn fields() -> MacFields<'static> {
        MacFields {
            salt: &[1; 16],
            challenge_id: "c",
            realm: "korporat",
            account_ref: "a",
            purpose: "login",
            recipient: "+6281234567890",
        }
    }

    // trace: KEPUTUSAN-755 (setiap bidang terikat, batas bidang tidak ambigu)
    #[test]
    fn every_field_is_bound_and_boundaries_are_unambiguous() {
        let base = key().sign(&fields(), b"ZZ9ZZ9");
        let mut variants = vec![key().sign(&fields(), b"ZZ9ZZ8")];
        for f in [
            MacFields {
                salt: &[2; 16],
                ..fields()
            },
            MacFields {
                challenge_id: "d",
                ..fields()
            },
            MacFields {
                realm: "pasien",
                ..fields()
            },
            MacFields {
                account_ref: "b",
                ..fields()
            },
            MacFields {
                purpose: "enroll",
                ..fields()
            },
            MacFields {
                recipient: "+6281234567891",
                ..fields()
            },
            // Geser satu karakter antarbidang: untai gabungan polos sama, bingkai berbeda.
            MacFields {
                challenge_id: "ck",
                realm: "orporat",
                ..fields()
            },
        ] {
            variants.push(key().sign(&f, b"ZZ9ZZ9"));
        }
        let other = MacKey::new("k1", &STANDARD.encode([8u8; 32])).unwrap();
        variants.push(other.sign(&fields(), b"ZZ9ZZ9"));
        for (i, v) in variants.iter().enumerate() {
            assert_ne!(&base, v, "varian {i}");
        }
        assert_eq!(base, key().sign(&fields(), b"ZZ9ZZ9"));
    }

    #[test]
    fn frame_prefixes_each_part_with_its_length() {
        assert_eq!(frame(&[b"ab", b""]), [0, 0, 0, 2, b'a', b'b', 0, 0, 0, 0]);
    }

    #[test]
    fn invalid_keys_are_rejected_and_debug_hides_the_key() {
        let good = STANDARD.encode([7u8; 32]);
        for (id, k) in [
            ("", good.as_str()),
            ("K1", good.as_str()),
            ("k 1", good.as_str()),
            ("k1", ""),
            ("k1", "bukan base64!"),
            ("k1", "AAAA"),
        ] {
            assert_eq!(MacKey::new(id, k).err(), Some(MacKeyError), "{id}");
        }
        let long = "a".repeat(33);
        assert!(MacKey::new(&long, &good).is_err());
        assert!(MacKey::new("k1", &STANDARD.encode([7u8; 33])).is_err());
        assert_eq!(format!("{:?}", key()), "MacKey(k1)");
    }
}
