//! Galat modul `catalog` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md modul `05`, KEPUTUSAN-555).

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// Galat use case katalog.
#[derive(Debug)]
pub enum CatalogError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Badan JSON melewati batas ukuran (413 `1005`, KEPUTUSAN-789).
    PayloadTooLarge,
    /// Rekanan, jenis layanan, atau pilihan layanan tidak ada atau sudah dihapus (404).
    NotFound,
    /// Pemanggil tidak berhak atas use case ini walau lolos middleware (403, `2003`; pertahanan berlapis).
    Forbidden,
    /// Kode jenis layanan sudah dipakai (409, `3501`).
    ServiceCodeTaken,
    /// Jenis layanan masih dipilih rekanan sehingga tidak dapat dihapus (409, `3503`).
    ServiceTypeInUse,
    /// Perubahan harga bersamaan (409, `3502`).
    PriceChangedConcurrently,
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Penanda internal: permintaan tidak mengubah apa pun, transaksi dibatalkan tanpa event audit. Selalu
    /// ditangkap use case dan tidak pernah sampai ke respons (bila bocor menjadi 500).
    Unchanged,
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log, tidak pernah ke respons.
    Internal(&'static str),
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::ServiceCodeTaken => f.write_str("kode jenis layanan sudah dipakai"),
            Self::PriceChangedConcurrently => f.write_str("harga berubah bersamaan"),
            Self::ServiceTypeInUse => f.write_str("jenis layanan masih dipilih rekanan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Unchanged => f.write_str("tidak ada perubahan"),
            Self::Database => f.write_str("database tidak tersedia"),
            Self::Internal(what) => write!(f, "galat internal: {what}"),
        }
    }
}

impl std::error::Error for CatalogError {}

impl ApiError for CatalogError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::NotFound => codes::NOT_FOUND,
            Self::Forbidden => codes::FORBIDDEN,
            Self::ServiceCodeTaken => codes::SERVICE_CODE_TAKEN,
            Self::PriceChangedConcurrently => codes::PRICE_CHANGED_CONCURRENTLY,
            Self::ServiceTypeInUse => codes::SERVICE_TYPE_IN_USE,
            Self::Validation(_) => codes::INVALID,
            Self::Unchanged => codes::INTERNAL,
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

/// Pelanggaran unik yang dikenal menjadi 409; selainnya `Database`. Pesan galat database tidak pernah
/// diteruskan (dapat memuat isi baris, TD-03).
impl From<sqlx::Error> for CatalogError {
    fn from(e: sqlx::Error) -> Self {
        match e.as_database_error().and_then(|d| d.constraint()) {
            Some("uqp_service_type_code") => Self::ServiceCodeTaken,
            Some(
                "uqp_partner_service_price_offer_id_effective_from"
                | "uqp_partner_service_offer_partner_id_service_type_id",
            ) => Self::PriceChangedConcurrently,
            // Pelanggaran trigger penjaga (42501: baris berlaku terkunci, tanggal mundur, kolom identitas) dan CHECK/FK
            // (kelas 23) berarti kode melanggar aturan yang seharusnya sudah dijaga aplikasi: galat internal (500),
            // bukan "database tidak tersedia" (review DBA N-4).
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
            (CatalogError::BadRequest, "1003"),
            (CatalogError::UnsupportedMediaType, "1004"),
            (CatalogError::PayloadTooLarge, "1005"),
            (CatalogError::NotFound, "3001"),
            (CatalogError::Forbidden, "2003"),
            (CatalogError::ServiceCodeTaken, "3501"),
            (CatalogError::PriceChangedConcurrently, "3502"),
            (CatalogError::ServiceTypeInUse, "3503"),
            (CatalogError::Validation(vec![]), "1001"),
            (CatalogError::Database, "9003"),
            (CatalogError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
