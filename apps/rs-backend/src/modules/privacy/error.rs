//! Galat modul `privacy` dan pemetaannya ke kode terdaftar (coding-standards §3.2, docs/05-response-codes.md).
//! F1-T49 memakai kode umum modul `00` saja.

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case persetujuan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivacyError {
    /// Batas laju terlampaui (429).
    RateLimited,
    /// Belum ada versi teks yang berlaku, atau database tidak tersedia (503). Tanpa versi berlaku,
    /// pendaftaran tidak dapat dilakukan (US-101 AC4); ini galat penyebaran, bukan galat pengguna.
    Unavailable,
    /// Galat tak terduga, misalnya isi versi tidak berbentuk `rs-consent-text/1` (500). Sumbernya hanya di log.
    Internal(&'static str),
}

impl fmt::Display for PrivacyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateLimited => f.write_str("batas laju"),
            Self::Unavailable => f.write_str("teks persetujuan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for PrivacyError {}

impl ApiError for PrivacyError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        &[]
    }
}

/// Galat use case permintaan hak subjek data (US-1602, US-1603) dan daftar persetujuan milik pasien (US-1601 AC1). Terpisah
/// dari [`PrivacyError`] yang `Copy` dan dipakai modul lain lewat `privacy::api`.
#[derive(Debug)]
pub enum RequestError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Akun belum memiliki data pasien, penerima layanan bukan milik akun, atau permintaan tidak ada atau milik
    /// pasien lain (404, KU-03).
    NotFound,
    /// Autentikasi terakhir lebih tua dari 5 menit atau tidak ada (401 `2008`, US-1602 AC1, ADR-011 butir 9).
    ReauthRequired,
    /// Status permintaan tidak mengizinkan tindakan ini, termasuk karena baru saja diubah Petugas PDP lain (409
    /// `3005`, US-1603).
    StatusConflict,
    /// Badan permintaan terlalu besar (413).
    PayloadTooLarge,
    /// Badan bukan JSON (415).
    UnsupportedMediaType,
    /// Validasi gagal dengan galat per isian (422, KU-01).
    Validation(Vec<FieldError>),
    /// Kuota per akun terlampaui, misalnya slot unggah bukti per jam (429, US-1603 AC7).
    RateLimited,
    /// Database, keyring, atau dependensi belum terpasang (503).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::ReauthRequired => f.write_str("perlu autentikasi ulang"),
            Self::StatusConflict => f.write_str("konflik status"),
            Self::PayloadTooLarge => f.write_str("badan terlalu besar"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for RequestError {}

impl ApiError for RequestError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::NotFound => codes::NOT_FOUND,
            Self::ReauthRequired => codes::REAUTHENTICATION_REQUIRED,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::Validation(_) => codes::INVALID,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

/// Galat persetujuan ulang pasien atas versi teks yang berlaku (US-104 AC4, TD-689).
#[derive(Debug)]
pub enum ConsentGrantError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Badan permintaan terlalu besar (413).
    PayloadTooLarge,
    /// Badan bukan JSON (415).
    UnsupportedMediaType,
    /// Isian tidak sah atau butir wajib tidak dipilih (422, KU-01, US-104 AC5).
    Validation(Vec<FieldError>),
    /// Akun belum memiliki data pasien (404).
    NotFound,
    /// Versi yang dikirim bukan versi berlaku, atau ada butir yang bukan milik versi berlaku (409 `3104`): klien
    /// memuat ulang `GET /patient/v1/consent-texts/current` (US-104 AC3).
    Outdated,
    /// Belum ada versi berlaku (atau draf di production) atau database tidak tersedia (503).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ConsentGrantError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::PayloadTooLarge => f.write_str("badan terlalu besar"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::Outdated => f.write_str("versi teks persetujuan berganti"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ConsentGrantError {}

impl ApiError for ConsentGrantError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::Outdated => codes::CONSENT_OUTDATED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            _ => &[],
        }
    }
}

impl From<PrivacyError> for ConsentGrantError {
    fn from(e: PrivacyError) -> Self {
        match e {
            PrivacyError::Unavailable | PrivacyError::RateLimited => Self::Unavailable,
            PrivacyError::Internal(what) => Self::Internal(what),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-104 AC4, docs/05-response-codes.md (3104 dipakai ulang untuk versi basi)
    #[test]
    fn consent_grant_errors_map_to_registered_codes() {
        let cases = [
            (ConsentGrantError::BadRequest, "1003"),
            (ConsentGrantError::PayloadTooLarge, "1005"),
            (ConsentGrantError::UnsupportedMediaType, "1004"),
            (ConsentGrantError::Validation(vec![]), "1001"),
            (ConsentGrantError::NotFound, "3001"),
            (ConsentGrantError::Outdated, "3104"),
            (ConsentGrantError::Unavailable, "9003"),
            (ConsentGrantError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    // trace: docs/05-response-codes.md (kode umum), US-1602 AC1 (2008 autentikasi ulang)
    #[test]
    fn request_errors_map_to_registered_codes() {
        let cases = [
            (RequestError::BadRequest, "1003"),
            (RequestError::NotFound, "3001"),
            (RequestError::ReauthRequired, "2008"),
            (RequestError::StatusConflict, "3005"),
            (RequestError::PayloadTooLarge, "1005"),
            (RequestError::UnsupportedMediaType, "1004"),
            (RequestError::Validation(vec![]), "1001"),
            (RequestError::Unavailable, "9003"),
            (RequestError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    #[test]
    fn errors_map_to_registered_codes() {
        assert_eq!(PrivacyError::RateLimited.response_code().as_str(), "1006");
        assert_eq!(PrivacyError::Unavailable.response_code().as_str(), "9003");
        assert_eq!(PrivacyError::Internal("x").response_code().as_str(), "9001");
    }
}
