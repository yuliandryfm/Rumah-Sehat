//! Galat domain modul `platform` (berkas; parameter bisnis US-812) dan pemetaannya ke kode terdaftar (coding-standards
//! §3.2, docs/05-response-codes.md §3). Tidak ada kode baru: semua kasus memakai kode umum modul `00`.

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case berkas.
#[derive(Debug)]
pub enum FileError {
    /// Slot atau berkas tidak ada, milik akun lain, sudah dipakai, kedaluwarsa, atau tidak boleh diakses
    /// (404, KU-03 dan ADR-012 butir 4: tidak membedakan).
    NotFound,
    /// Berkas melebihi batas ukuran (413, NFR-SEC-08, US-106 AC3).
    TooLarge,
    /// Jenis berkas menurut isi tidak didukung atau tidak cocok dengan yang dinyatakan (415, US-106 AC3).
    UnsupportedType,
    /// Masukan tidak valid (422), misalnya jenis yang dinyatakan bukan JPG/PNG atau berkas belum diunggah.
    Validation(Vec<FieldError>),
    /// Object storage tidak tersedia atau habis waktu (503).
    StorageUnavailable,
    /// Antrean validasi penuh melewati batas tunggu (503, TD-17).
    Busy,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("slot unggah atau berkas tidak ditemukan"),
            Self::TooLarge => f.write_str("berkas terlalu besar"),
            Self::UnsupportedType => f.write_str("jenis berkas tidak didukung"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::StorageUnavailable => f.write_str("object storage tidak tersedia"),
            Self::Busy => f.write_str("antrean validasi berkas penuh"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for FileError {}

impl ApiError for FileError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::NotFound => codes::NOT_FOUND,
            Self::TooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::UnsupportedType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::Validation(_) => codes::INVALID,
            Self::StorageUnavailable | Self::Busy => codes::UNAVAILABLE,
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

/// Galat use case parameter bisnis (US-812).
#[derive(Debug)]
pub enum ParameterError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400 `1003`).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Bukan Super Admin walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Baris parameter tidak ada atau sudah dibatalkan (404 `3001`).
    NotFound,
    /// Isian tidak valid (422 `1001`, US-812 AC3).
    Validation(Vec<FieldError>),
    /// Waktu berlaku bentrok dengan nilai lain untuk parameter dan lingkup yang sama, atau baris yang akan dibatalkan
    /// sudah berlaku (409 `3005`).
    Conflict,
    /// PostgreSQL tidak tersedia (503 `9003`; detail hanya di log).
    Database,
    /// Galat tak terduga (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for ParameterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::NotFound => f.write_str("parameter tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Conflict => f.write_str("waktu berlaku bentrok atau sudah berlaku"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ParameterError {}

impl ApiError for ParameterError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Forbidden => codes::FORBIDDEN,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::Conflict => codes::STATUS_CONFLICT,
            Self::Database => codes::UNAVAILABLE,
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

/// Pelanggaran unik deret berlaku-mulai menjadi 409; pelanggaran trigger penjaga (42501) dan CHECK/FK (kelas 23)
/// berarti kode melanggar aturan yang seharusnya sudah dijaga aplikasi (500). Pesan galat database tidak diteruskan.
impl From<sqlx::Error> for ParameterError {
    fn from(e: sqlx::Error) -> Self {
        match e.as_database_error().and_then(|d| d.constraint()) {
            Some("uqp_business_parameter_param_code_scope_key_effective_from") => Self::Conflict,
            _ => match e.as_database_error().and_then(|d| d.code()) {
                Some(code) if code == "42501" || code.starts_with("23") => {
                    Self::Internal("database_rule_violation")
                }
                _ => Self::Database,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (FileError::NotFound, "3001"),
            (FileError::TooLarge, "1005"),
            (FileError::UnsupportedType, "1004"),
            (FileError::Validation(vec![]), "1001"),
            (FileError::StorageUnavailable, "9003"),
            (FileError::Busy, "9003"),
            (FileError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }

    #[test]
    fn parameter_errors_map_to_registered_codes() {
        let cases = [
            (ParameterError::BadRequest, "1003"),
            (ParameterError::UnsupportedMediaType, "1004"),
            (ParameterError::PayloadTooLarge, "1005"),
            (ParameterError::Forbidden, "2003"),
            (ParameterError::NotFound, "3001"),
            (ParameterError::Validation(vec![]), "1001"),
            (ParameterError::Conflict, "3005"),
            (ParameterError::Database, "9003"),
            (ParameterError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
