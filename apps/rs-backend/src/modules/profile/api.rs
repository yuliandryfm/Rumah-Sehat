//! Antarmuka publik modul `profile` untuk modul lain (F1-T38).
//!
//! Pola pemeriksaan relasi (ADR-012 butir 1 dan 4, KU-03): service pemakai membaca pemilik dengan
//! [`care_recipient_owner`], lalu memutuskan lewat `authz::care_recipient_access`; bukti
//! `authz::OwnedCareRecipient` yang dihasilkan menjadi syarat fungsi data penerima layanan. Query yang
//! sama dijalankan untuk ID yang tidak ada maupun milik orang lain, sehingga keduanya tidak dapat
//! dibedakan dari waktu tanggap.

use super::repo;
use authz::CareRecipientOwner;
use foundation::{Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

pub use super::error::ProfileError;

/// Membuat profil pasien (`patient`, status pemrosesan `normal`) untuk akun `account_id` di transaksi milik
/// pemanggil (pendaftaran F1-T50, KEPUTUSAN-114). Nama dan data diri diisi kemudian (US-105). Mengembalikan
/// `patient.id`.
pub async fn create_patient(
    conn: &mut PgConnection,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<Uuid, ProfileError> {
    let id = new_id();
    repo::insert_patient(conn, id, account_id, now)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(id)
}

/// Pemilik penerima layanan `care_recipient_id` (`patient.account_id`, `is_account_owner`). `None` bila
/// penerima layanan atau pasiennya tidak ada atau terhapus (ADR-003).
pub async fn care_recipient_owner(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<CareRecipientOwner>, ProfileError> {
    let row = repo::care_recipient_owner(pool, care_recipient_id)
        .await
        .map_err(|_| ProfileError::Database)?;
    Ok(row.map(|r| CareRecipientOwner::new(care_recipient_id, r.account_id, r.is_account_owner)))
}
