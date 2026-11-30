//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi.

pub use super::domain::PackageKind;
pub use super::error::{
    CatalogError, PRICE_CHANGED_CONCURRENTLY, SERVICE_CODE_TAKEN, SERVICE_TYPE_IN_USE,
};
