//! Bagian profil untuk salinan data pribadi (US-1604 AC1: profil dan anggota keluarga). Baca saja, tanpa audit:
//! pemanggil (modul `privacy`) sudah memeriksa kepemilikan permintaan dan mencatat unduhan (E-12). Hanya kolom
//! data diri yang tersimpan; status identitas dan 4 digit terakhir NIK diambil lewat `identity_status` (sumber yang
//! sama dengan layar profil).

use super::error::ProfileError;
use foundation::Uuid;
use sqlx::PgPool;
use std::fmt;
use time::{Date, OffsetDateTime};

/// Satu penerima layanan milik pasien (pemilik akun atau anggota keluarga).
#[derive(Clone, PartialEq, Eq)]
pub struct CareRecipientRecord {
    /// ID penerima layanan.
    pub id: Uuid,
    /// Pemilik akun (`true`) atau anggota keluarga.
    pub is_account_owner: bool,
    /// Hubungan dengan pemilik akun (anggota keluarga); `None` untuk pemilik akun.
    pub relationship: Option<String>,
    /// Nama lengkap.
    pub full_name: String,
    /// Tanggal lahir.
    pub birth_date: Date,
    /// `male` | `female`.
    pub sex: String,
    /// Waktu data dibuat.
    pub created_at: OffsetDateTime,
}

impl fmt::Debug for CareRecipientRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CareRecipientRecord")
            .field("id", &self.id)
            .field("is_account_owner", &self.is_account_owner)
            .finish_non_exhaustive()
    }
}

/// Penerima layanan aktif (tanpa yang terhapus, ADR-003) milik pasien `patient_id`, pemilik akun lebih dulu lalu urut
/// waktu dibuat.
pub(super) async fn care_recipients_of_patient(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<CareRecipientRecord>, ProfileError> {
    sqlx::query_as!(
        CareRecipientRecord,
        "SELECT id, is_account_owner, relationship, full_name, birth_date, sex, created_at \
           FROM app.care_recipient \
          WHERE patient_id = $1 AND deleted_at IS NULL \
          ORDER BY is_account_owner DESC, created_at, id",
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map_err(|_| ProfileError::Database)
}
