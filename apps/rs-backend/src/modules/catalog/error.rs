//! Galat modul `catalog` dan pemetaannya ke kode terdaftar (coding-standards §3.2,
//! docs/05-response-codes.md modul `05`, KEPUTUSAN-555).

use crate::modules::platform::api::FileError;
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
    /// Data pendaftaran rekanan berubah sejak dibuka Verifikator (409, `3504`; TD-656).
    PartnerDataChanged,
    /// Perubahan harga bersamaan (409, `3502`).
    PriceChangedConcurrently,
    /// Masukan tidak valid (422).
    Validation(Vec<FieldError>),
    /// Status berubah bersamaan atau tidak sah dari status sekarang (409, `3005`; AB-36): rekening sudah diputuskan,
    /// sudah ada rekening Menunggu persetujuan, atau baris berlaku-mulai bentrok waktu (CR-057 Paket 1).
    Conflict,
    /// Verifikator memutuskan rekening settlement yang ia masukkan sendiri (409, `3154`; US-1923 AC3).
    SettlementSelfDecision,
    /// ID settlement dipakai rekening Aktif klinik lain (409, `3158`; DD A5.4 CR-057).
    SettlementRefTaken,
    /// Terlalu banyak slot unggah dalam jendela waktu (429).
    RateLimited,
    /// Keyring DEK (OpenBao Transit) tidak dipasang: rekening settlement tidak disimpan tanpa enkripsi (503).
    KeyringUnavailable,
    /// Galat berkas (slot, validasi, unduh; pemetaan milik modul `platform`).
    File(FileError),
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
            Self::PartnerDataChanged => f.write_str("data rekanan berubah sejak dibuka"),
            Self::ServiceTypeInUse => f.write_str("jenis layanan masih dipilih rekanan"),
            Self::Validation(_) => f.write_str("data tidak valid"),
            Self::Conflict => f.write_str("konflik status"),
            Self::SettlementSelfDecision => f.write_str("pemasuk rekening tidak dapat memutuskan"),
            Self::SettlementRefTaken => f.write_str("ID settlement sudah dipakai"),
            Self::RateLimited => f.write_str("batas laju"),
            Self::KeyringUnavailable => f.write_str("keyring tidak tersedia"),
            Self::File(e) => write!(f, "berkas: {e}"),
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
            Self::PartnerDataChanged => codes::PARTNER_DATA_CHANGED,
            Self::ServiceTypeInUse => codes::SERVICE_TYPE_IN_USE,
            Self::Validation(_) => codes::INVALID,
            Self::Conflict => codes::STATUS_CONFLICT,
            Self::SettlementSelfDecision => codes::PARTNER_SETTLEMENT_SELF_DECISION,
            Self::SettlementRefTaken => codes::PARTNER_SETTLEMENT_REF_TAKEN,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::KeyringUnavailable => codes::UNAVAILABLE,
            Self::File(e) => e.response_code(),
            Self::Unchanged => codes::INTERNAL,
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
            // CR-057 Paket 1: rekening settlement dan deret berlaku-mulai pengaturan keuangan/pajak.
            Some("uqp_partner_bank_account_gateway_recipient_ref_active") => {
                Self::SettlementRefTaken
            }
            Some("ck_pba_decision_four_eyes" | "fk_pba_decision_account_entered_by") => {
                Self::SettlementSelfDecision
            }
            Some(
                "uqp_partner_bank_account_partner_id_pending"
                | "uqp_partner_bank_account_partner_id_active"
                | "uq_pba_decision_partner_bank_account_id"
                | "uqp_partner_corp_agreement_partner_id_effective_from"
                | "uqp_partner_tax_profile_partner_id_effective_from"
                | "uqp_margin_rule_partner_id_effective_from"
                | "uqp_partner_fee_rule_partner_id_effective_from"
                | "uqp_platform_tax_profile_effective_from"
                | "uqp_corp_fee_tax_treatment_fee_kind_effective_from"
                // US-812 AC4 (TD-123 K-5): tarif PPN dengan waktu berlaku yang sama.
                | "uqp_tax_rate_effective_from",
            ) => Self::Conflict,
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
            (CatalogError::Conflict, "3005"),
            (CatalogError::SettlementSelfDecision, "3154"),
            (CatalogError::SettlementRefTaken, "3158"),
            (CatalogError::RateLimited, "1006"),
            (CatalogError::KeyringUnavailable, "9003"),
            (CatalogError::File(FileError::NotFound), "3001"),
            (CatalogError::Database, "9003"),
            (CatalogError::Internal("x"), "9001"),
        ];
        for (e, code) in cases {
            assert_eq!(e.response_code().as_str(), code);
        }
    }
}
