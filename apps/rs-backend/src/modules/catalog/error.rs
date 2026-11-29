//! Galat modul `catalog` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md modul `05`, KEPUTUSAN-555).

use envelope::{ApiError, FieldError, ResponseCode, codes};
use std::fmt;

/// `4030501`: akun admin tidak berhak mengelola master jenis layanan. Selama sub-peran pengelolanya belum
/// diputuskan (`[TIDAK DIKETAHUI]`, CR-047 §18.3) konfigurasi `SERVICE_MASTER_SUB_ROLES` kosong dan semua
/// penulisan master ditolak dengan kode ini (gagal-tertutup, KEPUTUSAN-551).
pub const MASTER_NOT_MANAGEABLE: ResponseCode = ResponseCode::new(
    "4030501",
    "Akun ini belum diizinkan mengelola master jenis layanan",
);
/// `4090501`: kode jenis layanan sudah dipakai jenis layanan lain yang belum dihapus.
pub const SERVICE_CODE_TAKEN: ResponseCode =
    ResponseCode::new("4090501", "Kode jenis layanan sudah dipakai");
/// `4090502`: harga rekanan untuk pilihan layanan itu berubah bersamaan dengan permintaan lain (dua perubahan pada
/// instan yang sama). Pengguna memuat ulang lalu mengulang.
pub const PRICE_CHANGED_CONCURRENTLY: ResponseCode = ResponseCode::new(
    "4090502",
    "Harga rekanan untuk layanan ini baru saja berubah. Muat ulang lalu ulangi",
);

/// `4090503`: jenis layanan tidak dapat dihapus selama masih dipilih rekanan (pilihan layanan belum dicabut).
pub const SERVICE_TYPE_IN_USE: ResponseCode = ResponseCode::new(
    "4090503",
    "Jenis layanan masih dipilih rekanan. Cabut pilihan layanan di rekanan lebih dulu",
);

/// Galat use case katalog.
#[derive(Debug)]
pub enum CatalogError {
    /// Badan permintaan bukan JSON yang dapat dibaca (400).
    BadRequest,
    /// Badan permintaan tanpa `Content-Type: application/json` (415).
    UnsupportedMediaType,
    /// Rekanan, jenis layanan, atau pilihan layanan tidak ada atau sudah dihapus (404).
    NotFound,
    /// Pemanggil tidak berhak atas use case ini walau lolos middleware (403, `4030001`; pertahanan berlapis).
    Forbidden,
    /// Sub-peran pemanggil bukan pengelola master (403, `4030501`).
    MasterNotManageable,
    /// Kode jenis layanan sudah dipakai (409, `4090501`).
    ServiceCodeTaken,
    /// Jenis layanan masih dipilih rekanan sehingga tidak dapat dihapus (409, `4090503`).
    ServiceTypeInUse,
    /// Perubahan harga bersamaan (409, `4090502`).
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
            Self::NotFound => f.write_str("data tidak ditemukan"),
            Self::Forbidden => f.write_str("tidak diizinkan"),
            Self::MasterNotManageable => {
                f.write_str("master jenis layanan tidak dapat dikelola akun ini")
            }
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
            Self::NotFound => codes::NOT_FOUND,
            Self::Forbidden => codes::FORBIDDEN,
            Self::MasterNotManageable => MASTER_NOT_MANAGEABLE,
            Self::ServiceCodeTaken => SERVICE_CODE_TAKEN,
            Self::PriceChangedConcurrently => PRICE_CHANGED_CONCURRENTLY,
            Self::ServiceTypeInUse => SERVICE_TYPE_IN_USE,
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
            (CatalogError::BadRequest, "4000001"),
            (CatalogError::UnsupportedMediaType, "4150001"),
            (CatalogError::NotFound, "4040001"),
            (CatalogError::Forbidden, "4030001"),
            (CatalogError::MasterNotManageable, "4030501"),
            (CatalogError::ServiceCodeTaken, "4090501"),
            (CatalogError::PriceChangedConcurrently, "4090502"),
            (CatalogError::ServiceTypeInUse, "4090503"),
            (CatalogError::Validation(vec![]), "4220001"),
            (CatalogError::Database, "5030001"),
            (CatalogError::Internal("x"), "5000001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
