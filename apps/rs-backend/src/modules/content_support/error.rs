//! Galat domain modul `content_support` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md). CMS memakai kode umum modul `00`; tiket keluhan (US-1103/US-1104) menambah
//! satu kode modul `11` (`4091101`).

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// US-1104 AC3: balasan pasien atas tiket yang sudah Selesai lebih dari 7 hari tidak membuka tiket kembali.
const COMPLAINT_REOPEN_WINDOW_ELAPSED: ResponseCode = ResponseCode::new(
    "4091101",
    "Tiket sudah selesai lebih dari 7 hari dan tidak dapat dibuka kembali. Ajukan tiket baru",
);

/// US-1104 AC2: penerusan tiket ke rekanan dimatikan lewat konfigurasi (KEPUTUSAN-567) sampai tabel partner dan FK ada.
const COMPLAINT_FORWARDING_DISABLED: ResponseCode =
    ResponseCode::new("4031101", "Penerusan tiket ke rekanan belum diaktifkan");

/// Galat use case konten.
#[derive(Debug)]
pub enum ContentError {
    /// Badan permintaan tidak dapat dibaca (400).
    BadRequest,
    /// Konten tidak ada, terhapus, atau (jalur publik) tidak sedang tayang (404, KU-03, US-1801 AC3).
    NotFound,
    /// Transisi status tidak sah atau kalah balapan, atau versi halaman tetap lain bentrok (409).
    StatusConflict,
    /// Pasien membalas tiket Selesai setelah jendela 7 hari (409, US-1104 AC3, `4091101`).
    ComplaintReopenWindowElapsed,
    /// Penerusan tiket ke rekanan tidak aktif (403, `4031101`, KEPUTUSAN-567).
    ComplaintForwardingDisabled,
    /// Berkas gambar terlalu besar (413).
    PayloadTooLarge,
    /// Jenis media tidak didukung (415): badan bukan JSON, atau jenis gambar menurut isi bukan JPG/PNG.
    UnsupportedMediaType,
    /// Validasi gagal dengan galat per isian (422, KU-01).
    Validation(Vec<FieldError>),
    /// Batas laju jalur publik terlampaui (429).
    RateLimited,
    /// Object storage tidak tersedia (503).
    Unavailable,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for ContentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::NotFound => f.write_str("konten tidak ditemukan"),
            Self::StatusConflict => f.write_str("konflik status konten"),
            Self::ComplaintReopenWindowElapsed => f.write_str("jendela pembukaan kembali terlewat"),
            Self::ComplaintForwardingDisabled => f.write_str("penerusan ke rekanan tidak aktif"),
            Self::PayloadTooLarge => f.write_str("berkas terlalu besar"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for ContentError {}

impl ApiError for ContentError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::NotFound => codes::NOT_FOUND,
            Self::StatusConflict => codes::STATUS_CONFLICT,
            Self::ComplaintReopenWindowElapsed => COMPLAINT_REOPEN_WINDOW_ELAPSED,
            Self::ComplaintForwardingDisabled => COMPLAINT_FORWARDING_DISABLED,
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

impl From<sqlx::Error> for ContentError {
    fn from(e: sqlx::Error) -> Self {
        // Pelanggaran unik halaman tetap (uqp_cms_content_site_page_open) = balapan penayangan (409).
        // Pesan galat database tidak pernah diteruskan (dapat memuat isi baris, TD-03).
        // Idem uqp_cms_content_text_slot_open untuk teks situs (CR-043): schedule dan restore yang bentrok dengan
        // versi terbuka lain = 409, bukan 500.
        let unique_page = e
            .as_database_error()
            .and_then(|d| d.constraint())
            .is_some_and(|c| {
                matches!(
                    c,
                    "uqp_cms_content_site_page_open" | "uqp_cms_content_text_slot_open"
                )
            });
        if unique_page {
            Self::StatusConflict
        } else {
            Self::Internal("database")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_registered_codes() {
        let cases = [
            (ContentError::BadRequest, "4000001"),
            (ContentError::NotFound, "4040001"),
            (ContentError::StatusConflict, "4090001"),
            (ContentError::ComplaintReopenWindowElapsed, "4091101"),
            (ContentError::ComplaintForwardingDisabled, "4031101"),
            (ContentError::UnsupportedMediaType, "4150001"),
            (ContentError::Validation(vec![]), "4220001"),
            (ContentError::RateLimited, "4290001"),
            (ContentError::PayloadTooLarge, "4130001"),
            (ContentError::Unavailable, "5030001"),
            (ContentError::Internal("x"), "5000001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
