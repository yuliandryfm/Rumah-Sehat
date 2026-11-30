//! Galat modul `audit_log` dan pemetaannya ke kode terdaftar (coding-standards §3.2, docs/05-response-codes.md
//! §3). Halaman Audit Log (US-1502) hanya membaca, jadi cukup kode umum modul `00`: tidak ada kode baru.

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case Audit Log.
#[derive(Debug)]
pub enum AuditLogError {
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Batas laju per akun terlampaui (429).
    RateLimited,
    /// Event tidak ada, atau ID bukan UUID (404, KU-03).
    NotFound,
    /// Database audit tidak dikonfigurasi atau tidak tersedia (503; detail hanya di log).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for AuditLogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(_) => f.write_str("parameter tidak valid"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::NotFound => f.write_str("event tidak ditemukan"),
            Self::Unavailable => f.write_str("database audit tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for AuditLogError {}

impl ApiError for AuditLogError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Validation(_) => codes::INVALID,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::NotFound => codes::NOT_FOUND,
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

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (AuditLogError::Validation(vec![]), "4220001"),
            (AuditLogError::RateLimited, "4290001"),
            (AuditLogError::NotFound, "4040001"),
            (AuditLogError::Unavailable, "5030001"),
            (AuditLogError::Internal("x"), "5000001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
