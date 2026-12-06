//! Enkripsi langsung OpenBao Transit dengan kunci turunan (derived) dan konteks per baris (CR-048 B48-T5,
//! ADR-032 butir 12 bagian 1, KEPUTUSAN-1351). Hanya untuk data berumur pendek yang tidak terikat subjek dengan DEK
//! (tabel penyangga nomor WhatsApp `idp_phone_pending`); data lain tetap amplop ADR-013 ([`crate::Keyring`]).
//! Pengecualian ADR-013 ini menunggu review keamanan di gate (TD-461).
//!
//! - `POST /v1/<mount>/encrypt/<kunci>` dengan `plaintext` dan `context` (base64); respons `ciphertext`
//!   (`vault:v<N>:...`). `context` wajib bila kunci dibuat `derived=true` [SRC-485].
//! - `POST /v1/<mount>/decrypt/<kunci>` dengan `ciphertext` dan `context` yang sama; konteks lain = OpenBao menolak
//!   (kunci turunan berbeda), sehingga ciphertext tidak dapat dipindah ke baris lain.
//! - Versi kunci dibaca dari awalan ciphertext `vault:v<N>:` (pola [`crate::TransitKek`]).
//!
//! Pemisahan hak: proses yang hanya mengenkripsi memegang token dengan izin `encrypt` saja, proses yang mendekripsi
//! hanya `decrypt` (policy OpenBao, bukan crate ini).

use crate::envelope::{SecretBytes, secret_bytes};
use crate::error::CryptoError;
use crate::openbao::{OpenBaoClient, OpenBaoConfig, valid_path};
use crate::transit::{TransitConfig, wrapped_version};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use foundation::Sensitive;
use http::Method;
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::{Zeroize, Zeroizing};

/// Konteks turunan maksimum (byte) sebelum base64. ID UUID = 16 byte; batas ini hanya pagar.
pub const MAX_CONTEXT_LEN: usize = 64;
/// Plaintext maksimum (byte) yang diterima. Pagar terhadap pemakaian untuk data besar.
pub const MAX_PLAINTEXT_LEN: usize = 256;

/// Ciphertext Transit beserta versi kuncinya.
pub struct TransitCiphertext {
    /// String ciphertext Transit apa adanya (`vault:v<N>:...`), opaque.
    pub ciphertext: Sensitive<String>,
    /// Versi kunci dari awalan ciphertext.
    pub key_version: u32,
}

impl fmt::Debug for TransitCiphertext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransitCiphertext")
            .field("ciphertext", &self.ciphertext)
            .field("key_version", &self.key_version)
            .finish()
    }
}

/// Klien enkripsi langsung satu kunci Transit turunan.
#[derive(Debug)]
pub struct TransitCipher {
    client: OpenBaoClient,
    mount: String,
    key_name: String,
}

#[derive(Serialize)]
struct EncryptRequest<'a> {
    plaintext: &'a str,
    context: &'a str,
}

#[derive(Serialize)]
struct DecryptRequest<'a> {
    ciphertext: &'a str,
    context: &'a str,
}

#[derive(Deserialize)]
struct Envelope<T> {
    data: T,
}

#[derive(Deserialize)]
struct EncryptData {
    ciphertext: String,
}

#[derive(Deserialize)]
struct DecryptData {
    plaintext: String,
}

fn check_context(context: &[u8]) -> Result<String, CryptoError> {
    if context.is_empty() || context.len() > MAX_CONTEXT_LEN {
        return Err(CryptoError::InvalidAad);
    }
    Ok(STANDARD.encode(context))
}

impl TransitCipher {
    /// Membuat klien. Nama mount dan kunci hanya `[a-z0-9_-]`.
    pub fn new(openbao: &OpenBaoConfig, transit: TransitConfig) -> Result<Self, CryptoError> {
        if !valid_path(&transit.mount, false) || !valid_path(&transit.key_name, false) {
            return Err(CryptoError::InvalidConfig);
        }
        Ok(Self {
            client: OpenBaoClient::new(openbao)?,
            mount: transit.mount,
            key_name: transit.key_name,
        })
    }

    /// Mengenkripsi `plaintext` (1..=[`MAX_PLAINTEXT_LEN`] byte) dengan konteks turunan `context`
    /// (1..=[`MAX_CONTEXT_LEN`] byte).
    pub async fn encrypt(
        &self,
        plaintext: &[u8],
        context: &[u8],
    ) -> Result<TransitCiphertext, CryptoError> {
        if plaintext.is_empty() || plaintext.len() > MAX_PLAINTEXT_LEN {
            return Err(CryptoError::EncryptionFailed);
        }
        let ctx = check_context(context)?;
        let mut b64 = Zeroizing::new(STANDARD.encode(plaintext));
        let body = serde_json::to_vec(&EncryptRequest {
            plaintext: &b64,
            context: &ctx,
        })
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::InvalidConfig)?;
        b64.zeroize();
        let path = format!("/v1/{}/encrypt/{}", self.mount, self.key_name);
        let raw = self
            .client
            .call(Method::POST, &path, Some(body.to_vec()))
            .await?;
        let parsed: Envelope<EncryptData> =
            serde_json::from_slice(&raw).map_err(|_| CryptoError::KmsInvalidResponse)?;
        let ciphertext = parsed.data.ciphertext;
        let key_version = wrapped_version(&ciphertext).ok_or(CryptoError::KmsInvalidResponse)?;
        Ok(TransitCiphertext {
            ciphertext: Sensitive::new(ciphertext),
            key_version,
        })
    }

    /// Mendekripsi ciphertext Transit dengan konteks turunan yang sama saat enkripsi. `key_version` tersimpan
    /// wajib sama dengan awalan ciphertext.
    pub async fn decrypt(
        &self,
        ciphertext: &str,
        key_version: u32,
        context: &[u8],
    ) -> Result<SecretBytes, CryptoError> {
        if wrapped_version(ciphertext) != Some(key_version) {
            return Err(CryptoError::MalformedWrappedKey);
        }
        let ctx = check_context(context)?;
        let body = serde_json::to_vec(&DecryptRequest {
            ciphertext,
            context: &ctx,
        })
        .map_err(|_| CryptoError::InvalidConfig)?;
        let path = format!("/v1/{}/decrypt/{}", self.mount, self.key_name);
        let raw = self.client.call(Method::POST, &path, Some(body)).await?;
        let parsed: Envelope<DecryptData> =
            serde_json::from_slice(&raw).map_err(|_| CryptoError::KmsInvalidResponse)?;
        let mut b64 = parsed.data.plaintext;
        let decoded = STANDARD.decode(b64.as_bytes()).map(Zeroizing::new);
        b64.zeroize();
        let bytes = decoded.map_err(|_| CryptoError::KmsInvalidResponse)?;
        Ok(secret_bytes(bytes.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn cipher() -> TransitCipher {
        TransitCipher::new(
            &OpenBaoConfig {
                address: "http://127.0.0.1:18200".into(),
                token: Sensitive::new("uji".into()),
                timeout: Duration::from_secs(1),
            },
            TransitConfig {
                mount: "transit".into(),
                key_name: "idp-phone".into(),
            },
        )
        .unwrap()
    }

    #[test]
    fn context_is_required_and_bounded() {
        assert_eq!(check_context(b""), Err(CryptoError::InvalidAad));
        assert_eq!(check_context(&[0u8; 65]), Err(CryptoError::InvalidAad));
        assert_eq!(check_context(&[1u8; 16]).unwrap().len(), 24);
    }

    #[tokio::test]
    async fn empty_or_oversized_plaintext_and_version_mismatch_are_refused_before_any_call() {
        let c = cipher();
        assert_eq!(
            c.encrypt(b"", b"ctx").await.err(),
            Some(CryptoError::EncryptionFailed)
        );
        assert_eq!(
            c.encrypt(&[1u8; 257], b"ctx").await.err(),
            Some(CryptoError::EncryptionFailed)
        );
        assert_eq!(
            c.decrypt("vault:v2:abc", 1, b"ctx").await.err(),
            Some(CryptoError::MalformedWrappedKey)
        );
        assert_eq!(
            c.decrypt("bukan-transit", 1, b"ctx").await.err(),
            Some(CryptoError::MalformedWrappedKey)
        );
        assert_eq!(
            c.encrypt(b"x", b"").await.err(),
            Some(CryptoError::InvalidAad)
        );
    }

    #[test]
    fn invalid_mount_or_key_name_is_rejected() {
        let o = OpenBaoConfig {
            address: "http://127.0.0.1:18200".into(),
            token: Sensitive::new("uji".into()),
            timeout: Duration::from_secs(1),
        };
        for (m, k) in [
            ("transit", "../x"),
            ("Transit", "idp-phone"),
            ("transit", ""),
        ] {
            assert!(
                TransitCipher::new(
                    &o,
                    TransitConfig {
                        mount: m.into(),
                        key_name: k.into()
                    }
                )
                .is_err()
            );
        }
    }
}
