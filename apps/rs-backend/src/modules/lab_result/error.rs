//! Galat modul `lab_result` dan pemetaannya ke kode terdaftar (coding-standards §3.2, docs/05-response-codes.md).
//! Sisi pasien memakai kode umum; penolakan hasil untuk pendaftaran yang statusnya belum/tidak menerima hasil memakai
//! kode modul baru `3225` (dipetakan gateway integrasi).

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case hasil lab sisi pasien.
#[derive(Debug)]
pub enum LabResultError {
    /// Parameter daftar tidak valid (`cursor`, `limit`; 422 `1001`).
    Validation(Vec<FieldError>),
    /// Hasil tidak ada atau bukan milik akun pemanggil (404 `3001`, KU-03: tidak dibedakan).
    NotFound,
    /// Batas laju membuka nilai hasil per akun terlampaui (429 `1006`, TD-1680); ditolak sebelum database dan DEK.
    RateLimited,
    /// Layanan hasil lab belum dipasang di proses ini, database, atau object storage tidak tersedia (503 `9003`).
    Unavailable,
    /// Galat tak terduga, termasuk pencatatan audit gagal (500 `9001`); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for LabResultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation(_) => f.write_str("parameter tidak valid"),
            Self::NotFound => f.write_str("hasil lab tidak ditemukan"),
            Self::RateLimited => f.write_str("terlalu banyak permintaan"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for LabResultError {}

impl ApiError for LabResultError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Validation(_) => codes::INVALID,
            Self::NotFound => codes::NOT_FOUND,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Internal(_) => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Validation(errors) => errors,
            _ => &[],
        }
    }
}

/// Galat penerimaan hasil dari rekanan (US-901). Dipetakan ke galat Partner Integration API oleh gateway integrasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReceiveError {
    /// Nomor pesanan tidak ada, milik rekanan lain, atau bukan pendaftaran lab (US-901 AC2; jawaban sama, ADR-014
    /// butir 3).
    UnknownOrder,
    /// `participant_ref` tidak ada, peserta pesanan rekanan lain, atau baris snapshot dihapus/dianonimkan (US-1915;
    /// jawaban sama, ADR-014 butir 3).
    UnknownParticipant,
    /// Pendaftaran belum atau tidak lagi menerima hasil: belum dibayar, kedaluwarsa, dibatalkan, atau pasien tidak
    /// hadir (KEPUTUSAN-2800); atau wadah hasil sudah dimusnahkan. Peserta korporat: pesanan belum Terjadwal/Selesai,
    /// atau peserta belum tertaut ke tepat satu akun pasien (US-1915 AC3, PT-71 bawaan aman).
    NotAccepting,
    /// Hasil dengan ID ini sudah ada: pesan baru adalah koreksi dan wajib membawa alasan (US-901 AC3, DD A10.8).
    CorrectionReasonRequired,
    /// Hasil dengan ID ini belum ada, tetapi pesan membawa alasan koreksi.
    NotACorrection,
    /// Slot unggah sudah dipakai, kedaluwarsa, atau tidak cocok saat dicatat.
    UploadSlotGone,
    /// Sementara (database, layanan kunci, persaingan pesan bersamaan): rekanan mengirim ulang dengan kunci yang sama.
    Unavailable,
    /// Galat tak terduga; sumbernya hanya untuk log.
    Internal(&'static str),
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: docs/05-response-codes.md §3 (kode umum), US-902 AC2 (KU-03)
    #[test]
    fn patient_errors_map_to_registered_codes() {
        let cases = [
            (LabResultError::Validation(Vec::new()), "1001", 422),
            (LabResultError::NotFound, "3001", 404),
            (LabResultError::RateLimited, "1006", 429),
            (LabResultError::Unavailable, "9003", 503),
            (LabResultError::Internal("x"), "9001", 500),
        ];
        for (e, code, status) in cases {
            assert_eq!(e.response_code().as_str(), code);
            assert_eq!(e.http_status().as_u16(), status);
        }
    }
}
