//! Galat modul `corporate` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md §3). Modul Korporat belum punya kode modul di registry §2.1; F1-T104 hanya
//! memakai kode umum modul `00`: keputusan atas pengajuan yang sudah diputuskan = `4090001` "Konflik status"
//! (transisi kalah dari transisi yang tersimpan lebih dulu, AB-36).

use crate::modules::platform::api::FileError;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case modul Korporat. Pesan dan isi tidak pernah memuat NPWP (klasifikasi Terbatas, DD A20).
#[derive(Debug)]
pub enum CorporateError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Perusahaan atau dokumen tidak ada (404, KU-03).
    NotFound,
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Keputusan atas pengajuan yang sudah diputuskan atau tidak lagi menunggu verifikasi (409,
    /// US-1902 AC4).
    AlreadyDecided,
    /// NIB sudah dipakai perusahaan Aktif lain yang belum terhapus (409, US-1903 AC4, CR-035).
    NibAlreadyRegistered,
    /// Email HR pertama sudah dipakai akun di realm `korporat` (409, US-1903 AC1).
    HrEmailAlreadyRegistered,
    /// Teks persetujuan pendaftaran sudah berganti (409, US-104 AC3).
    ConsentOutdated,
    /// Dokumen tidak dapat dikelola pada status perusahaan ini (409, US-1901 AC6, F1-T102).
    DocumentsNotManageable,
    /// Pengajuan belum memuat NIB, NPWP, dan bukti kewenangan sehingga tidak dapat disetujui (409, F1-T102).
    DocumentsIncomplete,
    /// Dokumen aktif berbeda dari versi yang dilihat Verifikator saat memutuskan (409, F1-T102).
    DocumentsChanged,
    /// Pengajuan ulang atas perusahaan yang tidak berstatus Ditolak (409 `4090001`, US-1902 AC3, F1-T102b).
    NotResubmittable,
    /// Pengajuan ulang tanpa ketiga dokumen wajib (409 `4090115`, F1-T102b).
    ResubmissionIncomplete,
    /// Persetujuan atas pengajuan yang NIB-nya sudah dipakai perusahaan Aktif lain (409 `4090116`, CR-035).
    NibInUseByActive,
    /// Batas laju pendaftaran terlampaui (429).
    RateLimited,
    /// Galat berkas dari modul `platform`.
    File(FileError),
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for CorporateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::AlreadyDecided => f.write_str("pengajuan sudah diputuskan"),
            Self::NibAlreadyRegistered => f.write_str("NIB sudah terdaftar"),
            Self::HrEmailAlreadyRegistered => f.write_str("email HR sudah dipakai"),
            Self::ConsentOutdated => f.write_str("teks persetujuan sudah berganti"),
            Self::DocumentsNotManageable => f.write_str("dokumen tidak dapat dikelola"),
            Self::DocumentsIncomplete => f.write_str("dokumen belum lengkap"),
            Self::DocumentsChanged => f.write_str("dokumen berubah sejak dilihat"),
            Self::NotResubmittable => f.write_str("pengajuan tidak dapat diajukan ulang"),
            Self::ResubmissionIncomplete => {
                f.write_str("dokumen belum lengkap untuk pengajuan ulang")
            }
            Self::NibInUseByActive => f.write_str("NIB dipakai perusahaan Aktif lain"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::File(e) => write!(f, "berkas: {e}"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for CorporateError {}

impl ApiError for CorporateError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Validation(_) => codes::INVALID,
            Self::AlreadyDecided => codes::STATUS_CONFLICT,
            Self::NibAlreadyRegistered => codes::NIB_ALREADY_REGISTERED,
            Self::HrEmailAlreadyRegistered => codes::HR_EMAIL_ALREADY_REGISTERED,
            Self::ConsentOutdated => codes::REGISTRATION_CONSENT_OUTDATED,
            Self::DocumentsNotManageable => codes::DOCUMENTS_NOT_MANAGEABLE,
            Self::DocumentsIncomplete => codes::DOCUMENTS_INCOMPLETE,
            Self::DocumentsChanged => codes::DOCUMENTS_CHANGED,
            Self::NotResubmittable => codes::STATUS_CONFLICT,
            Self::ResubmissionIncomplete => codes::RESUBMISSION_DOCUMENTS_INCOMPLETE,
            Self::NibInUseByActive => codes::NIB_IN_USE_BY_ACTIVE,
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
            (CorporateError::BadRequest, "4000001"),
            (CorporateError::UnsupportedMediaType, "4150001"),
            (CorporateError::NotFound, "4040001"),
            (CorporateError::Validation(vec![]), "4220001"),
            (CorporateError::AlreadyDecided, "4090001"),
            (CorporateError::NibAlreadyRegistered, "4090110"),
            (CorporateError::HrEmailAlreadyRegistered, "4090111"),
            (CorporateError::ConsentOutdated, "4090106"),
            (CorporateError::DocumentsNotManageable, "4090112"),
            (CorporateError::DocumentsIncomplete, "4090113"),
            (CorporateError::DocumentsChanged, "4090114"),
            (CorporateError::NotResubmittable, "4090001"),
            (CorporateError::ResubmissionIncomplete, "4090115"),
            (CorporateError::NibInUseByActive, "4090116"),
            (CorporateError::RateLimited, "4290001"),
            (CorporateError::File(FileError::NotFound), "4040001"),
            (CorporateError::Database, "5030001"),
            (CorporateError::Internal("x"), "5000001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
