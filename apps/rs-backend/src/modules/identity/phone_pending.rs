//! Penyangga nomor WhatsApp belum terverifikasi (CR-048 B48-T5, ADR-032 butir 12 bagian 1, KEPUTUSAN-659,
//! KEPUTUSAN-1350..1353). Nomor yang diisi di formulir daftar pasien dinormalisasi +62 (`phone_id::normalize_login`),
//! dienkripsi OpenBao Transit langsung dengan kunci turunan `idp-phone` dan context = ID niat `create_user`, lalu
//! disimpan di `app.idp_phone_pending` di transaksi pendaftaran. Worker IdP mendekripsinya saat `idp_create_user` dan
//! menulis atribut `rs_wa_phone_pending` (belum terverifikasi; provider `rs-wa-enroll` membuktikannya dengan kode di
//! tautan aktivasi, ADR-032 butir 6). Baris dihapus sesudah dipakai, saat niat berakhir, atau saat kedaluwarsa.
//!
//! Pemisahan hak di OpenBao (KEPUTUSAN-1351): proses `api` hanya `encrypt` ([`PhoneSealer`]), proses `worker` hanya
//! `decrypt` ([`PhoneOpener`]). Nomor tidak pernah masuk log, audit, muatan job, atau galat (ADR-005); hanya empat
//! digit terakhir lewat `Debug` [`LoginPhone`].

use crypto::{TransitCipher, TransitConfig};
use foundation::{Sensitive, Uuid};
use phone_id::LoginPhone;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use time::Duration;

/// Umur baris penyangga: 48 jam (usulan ADR-032 butir 12, disetujui KEPUTUSAN-1350). Lebih lama dari tautan aktivasi
/// (24 jam) tidak diperlukan karena atribut sudah ditulis saat pengguna dibuat (biasanya beberapa detik).
pub const PHONE_PENDING_TTL: Duration = Duration::hours(48);

/// Kunci Transit bawaan (KEPUTUSAN-1351).
pub const DEFAULT_PHONE_TRANSIT_KEY: &str = "idp-phone";

/// Nomor terenkripsi untuk disimpan.
pub struct SealedPhone {
    /// Ciphertext Transit (`vault:v<N>:...`).
    pub ciphertext: Sensitive<String>,
    /// Versi kunci.
    pub key_version: i32,
}

impl fmt::Debug for SealedPhone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SealedPhone")
            .field("key_version", &self.key_version)
            .finish_non_exhaustive()
    }
}

/// Galat enkripsi/dekripsi nomor; tanpa rincian (ADR-005).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhoneCryptoError {
    /// OpenBao tidak dapat dipakai (tidak terjangkau, hak ditolak, respons rusak).
    Unavailable,
    /// Hasil dekripsi bukan nomor dalam bentuk simpan.
    Invalid,
}

/// Future hasil operasi nomor.
pub type PhoneFuture<'a, T> =
    Pin<Box<dyn Future<Output = Result<T, PhoneCryptoError>> + Send + 'a>>;

/// Enkripsi nomor (proses `api`).
pub trait PhoneSealer: Send + Sync + fmt::Debug {
    /// Mengenkripsi `phone` terikat ke niat `intent`.
    fn seal<'a>(&'a self, phone: &'a LoginPhone, intent: Uuid) -> PhoneFuture<'a, SealedPhone>;
}

/// Dekripsi nomor (proses `worker`).
pub trait PhoneOpener: Send + Sync + fmt::Debug {
    /// Membuka nomor milik niat `intent`; context lain = ditolak OpenBao.
    fn open<'a>(&'a self, sealed: &'a SealedPhone, intent: Uuid) -> PhoneFuture<'a, LoginPhone>;
}

/// Implementasi OpenBao Transit untuk kedua peran. Peran sebenarnya ditentukan token (policy) yang dipegang proses.
#[derive(Debug)]
pub struct TransitPhoneCrypto {
    cipher: TransitCipher,
}

impl TransitPhoneCrypto {
    /// Klien Transit untuk kunci penyangga nomor.
    pub fn new(
        openbao: &crypto::OpenBaoConfig,
        mount: String,
        key_name: String,
    ) -> Result<Self, PhoneCryptoError> {
        TransitCipher::new(openbao, TransitConfig { mount, key_name })
            .map(|cipher| Self { cipher })
            .map_err(|_| PhoneCryptoError::Unavailable)
    }

    /// Pemeriksaan saat start proses api: satu `encrypt` nilai sintetis dengan context acak (hak yang memang dipakai
    /// api). Mount atau kunci salah, kunci bukan turunan, token tanpa hak, atau OpenBao tidak terjangkau = galat.
    /// Ciphertext dibuang.
    pub async fn probe_encrypt(&self) -> Result<(), PhoneCryptoError> {
        self.cipher
            .encrypt(b"probe", foundation::new_id().as_bytes())
            .await
            .map(|_| ())
            .map_err(|_| PhoneCryptoError::Unavailable)
    }
}

impl PhoneSealer for TransitPhoneCrypto {
    fn seal<'a>(&'a self, phone: &'a LoginPhone, intent: Uuid) -> PhoneFuture<'a, SealedPhone> {
        Box::pin(async move {
            let ct = self
                .cipher
                .encrypt(phone.expose().as_bytes(), intent.as_bytes())
                .await
                .map_err(|_| PhoneCryptoError::Unavailable)?;
            Ok(SealedPhone {
                ciphertext: ct.ciphertext,
                key_version: i32::try_from(ct.key_version)
                    .map_err(|_| PhoneCryptoError::Unavailable)?,
            })
        })
    }
}

impl PhoneOpener for TransitPhoneCrypto {
    fn open<'a>(&'a self, sealed: &'a SealedPhone, intent: Uuid) -> PhoneFuture<'a, LoginPhone> {
        Box::pin(async move {
            let version =
                u32::try_from(sealed.key_version).map_err(|_| PhoneCryptoError::Invalid)?;
            let plain = self
                .cipher
                .decrypt(sealed.ciphertext.expose(), version, intent.as_bytes())
                .await
                .map_err(|_| PhoneCryptoError::Unavailable)?;
            let text =
                std::str::from_utf8(plain.expose()).map_err(|_| PhoneCryptoError::Invalid)?;
            LoginPhone::from_stored(text).ok_or(PhoneCryptoError::Invalid)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_phone_debug_never_shows_ciphertext() {
        let s = SealedPhone {
            ciphertext: Sensitive::new("vault:v1:rahasia".into()),
            key_version: 1,
        };
        let d = format!("{s:?}");
        assert!(!d.contains("rahasia") && d.contains("key_version"));
    }

    #[test]
    fn ttl_is_48_hours() {
        assert_eq!(PHONE_PENDING_TTL, Duration::hours(48));
    }
}
