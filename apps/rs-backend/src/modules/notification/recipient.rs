//! Pencarian alamat penerima saat kirim; alamat tidak pernah disimpan di job dan tidak ditulis ke log.

use crate::modules::identity::api::patient_notification_email;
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

impl RecipientDirectory for IdentityRecipientDirectory {
    fn email(&self, account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async move {
            patient_notification_email(&self.pool, account_id)
                .await
                .map_err(|_| DirectoryError)
        })
    }
}
