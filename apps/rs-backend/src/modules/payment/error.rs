//! Galat modul `payment` (coding-standards §3.2). Pemetaan ke `ResponseCode` (docs/05-response-codes.md modul `08`)
//! ada di rute notifikasi (`http.rs`, CR-057 Paket 2A): penolakan `2009`, konflik isi `3006`, database `9003`.

use super::gateway::NotificationRejection;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case pembayaran.
#[derive(Debug)]
pub enum PaymentError {
    /// Notifikasi ditolak verifikasi (tidak disimpan). Alasan tanpa isi header/badan.
    NotificationRejected(NotificationRejection),
    /// `gateway_event_id` sudah tersimpan dengan isi berbeda: tidak diproses, dicatat sebagai anomali.
    /// Dengan tanda tangan sah ini hanya mungkin bila penyedia memakai ulang ID kejadian atau Secret Key bocor.
    NotificationConflict,
    /// Basis data tidak tersedia atau galat lain di sisi server (503/500 di endpoint).
    Database,
}

impl fmt::Display for PaymentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotificationRejected(r) => write!(f, "notification_rejected: {r}"),
            Self::NotificationConflict => f.write_str("notification_conflict"),
            Self::Database => f.write_str("database_unavailable"),
        }
    }
}

impl std::error::Error for PaymentError {}

impl From<sqlx::Error> for PaymentError {
    fn from(_: sqlx::Error) -> Self {
        // Teks galat sqlx dapat memuat nilai parameter; tidak diteruskan.
        Self::Database
    }
}

/// Galat use case tarif biaya layanan pembayaran di Back Office (CR-057 Paket 1C, US-1927). Pemetaan ke kode terdaftar
/// (docs/05-response-codes.md); tidak ada kode baru: validasi `1001`, bentrok waktu berlaku `3005`.
#[derive(Debug)]
pub enum FeeSettingError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`).
    PayloadTooLarge,
    /// Bukan Keuangan walau lolos middleware (403 `2003`; pertahanan berlapis).
    Forbidden,
    /// Isian tidak valid (422 `1001`), termasuk QRIS dibebankan ke pembayar (US-1927 AC2).
    Validation(Vec<FieldError>),
    /// Tarif lain untuk metode yang sama pada waktu berlaku yang sama (409 `3005`).
    Conflict,
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for FeeSettingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Conflict => f.write_str("waktu berlaku bentrok"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for FeeSettingError {}

impl ApiError for FeeSettingError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Forbidden => codes::FORBIDDEN,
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
impl From<sqlx::Error> for FeeSettingError {
    fn from(e: sqlx::Error) -> Self {
        match e.as_database_error().and_then(|d| d.constraint()) {
            Some("uqp_payment_method_fee_segment_method_code_effective_from") => Self::Conflict,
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
    fn fee_setting_errors_map_to_registered_codes() {
        let cases = [
            (FeeSettingError::BadRequest, "1003"),
            (FeeSettingError::UnsupportedMediaType, "1004"),
            (FeeSettingError::PayloadTooLarge, "1005"),
            (FeeSettingError::Forbidden, "2003"),
            (FeeSettingError::Validation(vec![]), "1001"),
            (FeeSettingError::Conflict, "3005"),
            (FeeSettingError::Database, "9003"),
            (FeeSettingError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
