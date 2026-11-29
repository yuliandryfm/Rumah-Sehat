//! Antarmuka publik modul `catalog` (coding-standards §1.3): hanya yang dibutuhkan penyambung aplikasi.

pub use super::domain::{PackageKind, ServiceMasterManagers, ServiceMasterManagersError};
pub use super::error::{
    CatalogError, MASTER_NOT_MANAGEABLE, PRICE_CHANGED_CONCURRENTLY, SERVICE_CODE_TAKEN,
};
