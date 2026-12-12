//! Kredensial AUTH kotak surat dari OpenBao KV v2 (CR-059, pola `ses::load_from_openbao`, KEPUTUSAN-79): field
//! `username` dan `password`. Policy OpenBao per proses hanya mengizinkan path proses itu (relay vs worker).

use crate::config::SmtpCredentials;
use crate::error::SmtpError;
use crypto::{CryptoError, OpenBaoConfig};

/// Nama field nama pengguna di rahasia KV.
pub const FIELD_USERNAME: &str = "username";
/// Nama field kata sandi di rahasia KV.
pub const FIELD_PASSWORD: &str = "password";

/// Galat pemuatan kredensial (tanpa nilai).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CredentialsError {
    /// OpenBao gagal atau menolak (jenis galat crypto).
    OpenBao(CryptoError),
    /// Field wajib tidak ada atau kosong.
    MissingField(&'static str),
    /// Bentuk kredensial tidak valid.
    Invalid(SmtpError),
}

impl std::fmt::Display for CredentialsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::OpenBao(e) => write!(f, "kredensial SMTP dari OpenBao gagal: {e}"),
            Self::MissingField(n) => write!(f, "kredensial SMTP: field {n} tidak ada"),
            Self::Invalid(e) => write!(f, "kredensial SMTP tidak valid: {e}"),
        }
    }
}

impl std::error::Error for CredentialsError {}

/// Memuat dan memvalidasi kredensial dari `<mount>/data/<path>`.
pub async fn load_from_openbao(
    openbao: &OpenBaoConfig,
    mount: &str,
    path: &str,
) -> Result<SmtpCredentials, CredentialsError> {
    let mut secret = crypto::read_kv_secret(openbao, mount, path)
        .await
        .map_err(CredentialsError::OpenBao)?;
    let username = secret
        .take(FIELD_USERNAME)
        .ok_or(CredentialsError::MissingField(FIELD_USERNAME))?;
    let password = secret
        .take(FIELD_PASSWORD)
        .ok_or(CredentialsError::MissingField(FIELD_PASSWORD))?;
    let creds = SmtpCredentials {
        username: username.into_inner(),
        password,
    };
    creds.validate().map_err(CredentialsError::Invalid)?;
    Ok(creds)
}
