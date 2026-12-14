//! Galat kotak notifikasi pasien dan pemetaannya ke kode umum terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md). Tanpa kode modul baru.

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case kotak notifikasi.
#[derive(Debug)]
pub(super) enum InboxError {
    /// Notifikasi tidak ada atau milik akun lain (404, KU-03).
    NotFound,
    /// Parameter tidak valid (422).
    Validation(Vec<FieldError>),
    /// Database tidak tersedia (503).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for InboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for InboxError {}

impl ApiError for InboxError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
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

#[cfg(test)]
mod tests {
    use super::*;

    // trace: docs/05-response-codes.md (kode umum)
    #[test]
    fn inbox_errors_map_to_registered_codes() {
        let cases = [
            (InboxError::NotFound, "3001"),
            (InboxError::Validation(vec![]), "1001"),
            (InboxError::Unavailable, "9003"),
            (InboxError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
