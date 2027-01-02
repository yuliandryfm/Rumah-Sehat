//! Pencarian alamat penerima saat kirim; alamat tidak pernah disimpan di job dan tidak ditulis ke log.

use crate::modules::corporate::api::CorporateDirectory;
use crate::modules::identity::api::{
    admin_notification_email, corporate_hr_notification_email, health_worker_notification_email,
    patient_notification_email, super_admin_notification_email,
};
use authz::CorporateClientStatus;
use foundation::{Sensitive, Uuid};
use sqlx::PgPool;
use std::future::Future;
use std::pin::Pin;

/// Alamat tidak dapat dibaca (sementara).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectoryError;

/// Future pencarian alamat.
pub type RecipientFuture<'a> =
    Pin<Box<dyn Future<Output = Result<Option<Sensitive<String>>, DirectoryError>> + Send + 'a>>;

/// Sumber alamat email penerima. Produksi: [`IdentityRecipientDirectory`]; test dapat memakai tiruan.
pub trait RecipientDirectory: Send + Sync {
    /// Alamat akun `account_id`; `None` bila akun tidak boleh menerima email.
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_>;
}

/// Alamat pasien dari api modul `identity`.
pub struct IdentityRecipientDirectory {
    pool: PgPool,
}

impl IdentityRecipientDirectory {
    /// Direktori atas pool database aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

/// Sumber alamat email HR korporat (CR-047 Paket 4). Produksi: [`CorporateHrRecipientDirectory`]; test dapat memakai
/// tiruan.
pub trait CorporateRecipientDirectory: Send + Sync {
    /// Alamat akun `account_id` bila akun itu saat ini HR aktif perusahaan `corporate_client_id` yang berstatus Aktif;
    /// `None` bila tidak (HR perusahaan lain, keanggotaan dicabut, perusahaan tidak Aktif, akun tidak aktif, alamat
    /// tidak sah).
    fn email(&self, account_id: Uuid, corporate_client_id: Uuid) -> RecipientFuture<'_>;
}

/// Alamat HR dari api modul `corporate` (keanggotaan dan status perusahaan) dan `identity` (akun dan alamat).
pub struct CorporateHrRecipientDirectory {
    pool: PgPool,
    memberships: CorporateDirectory,
}

impl CorporateHrRecipientDirectory {
    /// Direktori atas pool database aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self {
            memberships: CorporateDirectory::new(pool.clone()),
            pool,
        }
    }
}

impl CorporateRecipientDirectory for CorporateHrRecipientDirectory {
    fn email(&self, account_id: Uuid, corporate_client_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            // Keanggotaan aktif dibaca segar (tanpa cache), sama dengan penjaga endpoint HR (ADR-028 butir 1): email
            // hanya ke HR yang saat ini dapat membuka member area perusahaan itu.
            let membership = self
                .memberships
                .membership(account_id)
                .await
                .map_err(|_| DirectoryError)?;
            let member_here = membership.is_some_and(|m| {
                m.corporate_client_id == corporate_client_id
                    && m.client_status == CorporateClientStatus::Active
            });
            if !member_here {
                return Ok(None);
            }
            corporate_hr_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }
}

impl RecipientDirectory for IdentityRecipientDirectory {
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            patient_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }
}

/// Sumber alamat email admin Ruang Sehat (US-1003 bagian admin, US-208 AC8). Produksi:
/// [`AdminIdentityRecipientDirectory`]; test dapat memakai tiruan.
pub trait AdminRecipientDirectory: Send + Sync {
    /// Alamat akun `account_id` bila akun itu saat ini Super Admin atau Auditor aktif; `None` bila tidak (dinonaktifkan,
    /// sub-peran dicabut, terhapus, dianonimkan, bukan admin Ruang Sehat, alamat tidak sah).
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_>;
    /// Alamat akun `account_id` bila akun itu saat ini Super Admin aktif (email yang hanya untuk Super Admin, misalnya
    /// eskalasi klaim refund US-807 AC5); `None` bila tidak (termasuk Auditor).
    fn super_admin_email(&self, account_id: Uuid) -> RecipientFuture<'_>;
}

/// Alamat admin Ruang Sehat dari api modul `identity` (dibaca segar saat kirim, tanpa cache).
pub struct AdminIdentityRecipientDirectory {
    pool: PgPool,
}

impl AdminIdentityRecipientDirectory {
    /// Direktori atas pool database aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl AdminRecipientDirectory for AdminIdentityRecipientDirectory {
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            admin_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }

    fn super_admin_email(&self, account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            super_admin_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }
}

/// Sumber alamat email tenaga kesehatan (US-1003, TD-1003). Produksi: [`PractitionerIdentityRecipientDirectory`]; test
/// dapat memakai tiruan.
pub trait PractitionerRecipientDirectory: Send + Sync {
    /// Alamat akun `account_id` bila akun itu saat ini tenaga kesehatan aktif realm `nakes`; `None` bila tidak (belum
    /// aktivasi, dinonaktifkan, terhapus, dianonimkan, bukan tenaga kesehatan, alamat tidak sah).
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_>;
}

/// Alamat tenaga kesehatan dari api modul `identity` (dibaca segar saat kirim, tanpa cache).
pub struct PractitionerIdentityRecipientDirectory {
    pool: PgPool,
}

impl PractitionerIdentityRecipientDirectory {
    /// Direktori atas pool database aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl PractitionerRecipientDirectory for PractitionerIdentityRecipientDirectory {
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            health_worker_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }
}
