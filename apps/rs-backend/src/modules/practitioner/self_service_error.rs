//! Galat layanan mandiri tenaga kesehatan (`/practitioner/v1`, US-202 B2) dan pemetaannya ke kode respons ADR-034.

use crate::modules::platform::api::FileError;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat endpoint layanan mandiri tenaga kesehatan. Pesan database dan isi berkas tidak pernah diteruskan.
#[derive(Debug)]
pub enum SelfServiceError {
    /// Badan permintaan tidak dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan bukan `application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan permintaan terlalu besar (413 `1005`).
    PayloadTooLarge,
    /// Isian tidak valid (422 `1001`), galat per field.
    Validation(Vec<FieldError>),
    /// Profil tenaga kesehatan akun pemanggil tidak ada (404 `3001`).
    NotFound,
    /// Dokumen jenis itu sudah disetujui atau tenaga kesehatan sudah terverifikasi (409 `3161`).
    LicenseLocked,
    /// Kuota slot unggah per akun terlampaui (429 `1006`).
    RateLimited,
    /// Galat berkas dari modul `platform` (404/413/415/422/503).
    File(FileError),
    /// PostgreSQL tidak tersedia (503).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for SelfServiceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::NotFound => f.write_str("profil tenaga kesehatan tidak ditemukan"),
            Self::LicenseLocked => f.write_str("dokumen izin sudah disetujui"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::File(e) => write!(f, "berkas: {e}"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for SelfServiceError {}

impl ApiError for SelfServiceError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::LicenseLocked => codes::HEALTH_WORKER_LICENSE_LOCKED,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::File(e) => e.response_code(),
            Self::Database => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(e) => e,
            Self::File(e) => e.field_errors(),
            _ => &[],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (SelfServiceError::BadRequest, "1003"),
            (SelfServiceError::UnsupportedMediaType, "1004"),
            (SelfServiceError::PayloadTooLarge, "1005"),
            (SelfServiceError::Validation(vec![]), "1001"),
            (SelfServiceError::NotFound, "3001"),
            (SelfServiceError::LicenseLocked, "3161"),
            (SelfServiceError::RateLimited, "1006"),
            (SelfServiceError::File(FileError::NotFound), "3001"),
            (SelfServiceError::File(FileError::TooLarge), "1005"),
            (SelfServiceError::File(FileError::UnsupportedType), "1004"),
            (SelfServiceError::Database, "9003"),
            (SelfServiceError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code, "{e}");
        }
    }
}
