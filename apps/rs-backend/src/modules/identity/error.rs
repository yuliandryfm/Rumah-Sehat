//! Galat modul `identity` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3, §6 modul 01). Kode khusus modul: `4090101` (versi teks persetujuan sudah
//! berganti saat pendaftaran, F1-T50).

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case identitas dan sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdentityError {
    /// PostgreSQL tidak tersedia atau query gagal (503; detail hanya di log).
    Database,
    /// Valkey tidak tersedia saat menulis cache (503). Pemanggil mencoba ulang lewat job.
    CacheUnavailable,
    /// Pencabutan tanpa ID sesi atau dengan `expires_at` yang sudah lewat (500: kesalahan pemanggil).
    InvalidRevocation,
}

impl fmt::Display for IdentityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Database => "database tidak tersedia",
            Self::CacheUnavailable => "cache tidak tersedia",
            Self::InvalidRevocation => "pencabutan sesi tidak valid",
        })
    }
}

impl std::error::Error for IdentityError {}

impl IdentityError {
    /// Kode tetap untuk log.
    pub fn code(self) -> &'static str {
        match self {
            Self::Database => "database",
            Self::CacheUnavailable => "cache_unavailable",
            Self::InvalidRevocation => "invalid_revocation",
        }
    }
}

impl ApiError for IdentityError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Database | Self::CacheUnavailable => codes::UNAVAILABLE,
            Self::InvalidRevocation => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        &[]
    }
}

/// Versi teks persetujuan yang dikirim pendaftar bukan versi berlaku (docs/05-response-codes.md §6, modul 01).
pub const CONSENT_OUTDATED: ResponseCode =
    ResponseCode::new("4090101", "Versi teks persetujuan sudah berganti");

/// Galat pendaftaran pasien dan kirim ulang verifikasi (F1-T50, F1-T51).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistrationError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Badan bukan JSON (415).
    UnsupportedMediaType,
    /// Batas laju per alamat IP (429).
    RateLimited,
    /// Isian tidak valid (422), termasuk persetujuan wajib tidak dipilih (US-101 AC4).
    Validation(Vec<FieldError>),
    /// Versi teks persetujuan atau butirnya bukan milik versi berlaku (409 `4090101`); klien memuat ulang teks.
    ConsentOutdated,
    /// Keycloak, database, atau teks persetujuan tidak tersedia (503); dapat dicoba lagi (KU-02).
    Unavailable,
}

impl fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BadRequest => "permintaan tidak dapat dibaca",
            Self::UnsupportedMediaType => "jenis media tidak didukung",
            Self::RateLimited => "batas laju",
            Self::Validation(_) => "data tidak valid",
            Self::ConsentOutdated => "versi teks persetujuan berganti",
            Self::Unavailable => "layanan tidak tersedia",
        })
    }
}

impl std::error::Error for RegistrationError {}

impl ApiError for RegistrationError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Validation(_) => codes::INVALID,
            Self::ConsentOutdated => CONSENT_OUTDATED,
            Self::Unavailable => codes::UNAVAILABLE,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_errors_map_to_registered_codes() {
        for (e, code) in [
            (RegistrationError::BadRequest, "4000001"),
            (RegistrationError::UnsupportedMediaType, "4150001"),
            (RegistrationError::RateLimited, "4290001"),
            (RegistrationError::Validation(vec![]), "4220001"),
            (RegistrationError::ConsentOutdated, "4090101"),
            (RegistrationError::Unavailable, "5030001"),
        ] {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    #[test]
    fn errors_map_to_registered_codes() {
        assert_eq!(IdentityError::Database.response_code().as_str(), "5030001");
        assert_eq!(
            IdentityError::CacheUnavailable.response_code().as_str(),
            "5030001"
        );
        assert_eq!(
            IdentityError::InvalidRevocation.response_code().as_str(),
            "5000001"
        );
    }
}
