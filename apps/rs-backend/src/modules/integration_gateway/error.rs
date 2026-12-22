//! Galat Partner Integration API dan pemetaannya ke kode umum terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3). Kasus US-1401/US-1402 tertampung kode umum; kehadiran peserta korporat (US-1917 AC4)
//! memakai kode modul korporat `3290`/`3291` yang sama dengan Back Office; status pendaftaran klinik/lab (US-404)
//! memakai `3223`/`3224`; hasil lab untuk pendaftaran yang belum/tidak lagi menerima hasil (US-901) memakai `3225`.

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case gateway integrasi.
#[derive(Debug)]
pub(super) enum GatewayError {
    /// Badan bukan JSON yang sah, header `Idempotency-Key` tidak ada/ganda/tidak sah, atau badan tidak terbaca dalam batas
    /// waktu (400 `1003`).
    BadRequest,
    /// Badan tanpa `Content-Type: application/json` (415 `1004`).
    UnsupportedMediaType,
    /// Badan melebihi batas pesan (413 `1005`, ADR-014 butir 7).
    PayloadTooLarge,
    /// Isian tidak valid; seluruh pesan ditolak (422 `1001`, US-1402 AC2).
    Validation(Vec<FieldError>),
    /// Data tidak ada atau milik rekanan lain (404 `3001`, KU-03), atau API tidak diaktifkan.
    NotFound,
    /// Kunci idempotensi sudah dipakai dengan isi berbeda (409 `3006`, KEPUTUSAN-126).
    IdempotencyConflict,
    /// Kehadiran untuk pesanan yang tidak Terjadwal atau Selesai (409 `3290`, US-1912 AC1).
    AttendanceUnavailable,
    /// Kehadiran sebelum hari layanan (409 `3291`, KEPUTUSAN-1788).
    AttendanceBeforeServiceDay,
    /// Check-in di luar tanggal jadwal di zona waktu jadwal (409 `3223`, US-404 AC4).
    RegistrationNotServiceDay,
    /// Status pendaftaran tidak mengizinkan transisi dari rekanan (409 `3224`, US-404 AC4, US-1404 AC2).
    RegistrationStatusNotAllowed,
    /// Pendaftaran lab belum atau tidak lagi menerima hasil (409 `3225`, US-901).
    LabResultNotAccepted,
    /// Batas laju per klien rekanan terlampaui (429 `1006`, ADR-014 butir 7).
    RateLimited,
    /// Database tidak tersedia (503 `9003`); rekanan mencoba lagi dengan kunci yang sama.
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl GatewayError {
    /// Status HTTP untuk log galat integrasi (DD A18.4 `http_status`).
    pub(super) fn http_status_code(&self) -> u16 {
        self.http_status().as_u16()
    }
}

impl fmt::Display for GatewayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::NotFound => f.write_str("tidak ditemukan"),
            Self::IdempotencyConflict => {
                f.write_str("kunci idempotensi dipakai dengan isi berbeda")
            }
            Self::AttendanceUnavailable => f.write_str("kehadiran belum tersedia"),
            Self::AttendanceBeforeServiceDay => f.write_str("hari layanan belum tiba"),
            Self::RegistrationNotServiceDay => f.write_str("bukan tanggal jadwal"),
            Self::RegistrationStatusNotAllowed => f.write_str("transisi status tidak diizinkan"),
            Self::LabResultNotAccepted => f.write_str("pendaftaran tidak menerima hasil lab"),
            Self::RateLimited => f.write_str("terlalu banyak permintaan"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for GatewayError {}

impl ApiError for GatewayError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::IdempotencyConflict => codes::IDEMPOTENCY_KEY_REUSED,
            Self::AttendanceUnavailable => codes::CORPORATE_ATTENDANCE_UNAVAILABLE,
            Self::AttendanceBeforeServiceDay => codes::CORPORATE_ATTENDANCE_BEFORE_SERVICE_DAY,
            Self::RegistrationNotServiceDay => codes::REGISTRATION_CHECK_IN_NOT_SERVICE_DAY,
            Self::RegistrationStatusNotAllowed => codes::REGISTRATION_STATUS_NOT_ALLOWED,
            Self::LabResultNotAccepted => codes::LAB_RESULT_NOT_ACCEPTED,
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

#[cfg(test)]
mod tests {
    use super::*;

    // trace: docs/05-response-codes.md §3 (kode umum), ADR-014 butir 4 dan 7
    #[test]
    fn gateway_errors_map_to_registered_codes() {
        let cases = [
            (GatewayError::BadRequest, "1003", 400),
            (GatewayError::UnsupportedMediaType, "1004", 415),
            (GatewayError::PayloadTooLarge, "1005", 413),
            (GatewayError::Validation(vec![]), "1001", 422),
            (GatewayError::NotFound, "3001", 404),
            (GatewayError::IdempotencyConflict, "3006", 409),
            (GatewayError::AttendanceUnavailable, "3290", 409),
            (GatewayError::AttendanceBeforeServiceDay, "3291", 409),
            (GatewayError::RegistrationNotServiceDay, "3223", 409),
            (GatewayError::RegistrationStatusNotAllowed, "3224", 409),
            (GatewayError::LabResultNotAccepted, "3225", 409),
            (GatewayError::RateLimited, "1006", 429),
            (GatewayError::Unavailable, "9003", 503),
            (GatewayError::Internal("x"), "9001", 500),
        ];
        for (e, code, status) in cases {
            assert_eq!(e.response_code().as_str(), code);
            assert_eq!(e.http_status_code(), status);
        }
    }
}
