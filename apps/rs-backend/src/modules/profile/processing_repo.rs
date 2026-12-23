//! Query sqlx status pemrosesan pasien (`app.patient.processing_status`, DD A2.1; US-1601 AC2, US-1603 AC6). Filter
//! default `deleted_at IS NULL` (ADR-003).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Status pemrosesan pasien tanpa kunci. `None` bila pasien tidak ada atau terhapus.
pub(super) async fn status(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT processing_status FROM app.patient WHERE id = $1 AND deleted_at IS NULL",
        patient_id,
    )
    .fetch_optional(conn)
    .await
}

/// Status pemrosesan pasien dengan kunci baris (`FOR UPDATE`) di transaksi pemanggil. `None` bila pasien tidak ada
/// atau terhapus.
pub(super) async fn lock_status(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT processing_status FROM app.patient WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        patient_id,
    )
    .fetch_optional(conn)
    .await
}

/// Status pemrosesan pasien akun `account_id` dengan kunci baris bersama (`FOR SHARE`) di transaksi pemanggil
/// (TD-1160, TD-1161). Bentrok dengan `FOR UPDATE` [`lock_status`] (tarik persetujuan, persetujuan kembali,
/// pembatasan), tetapi tidak dengan kunci kunci-asing (`FOR KEY SHARE`) pemesanan yang menulis baris anak pasien.
/// `None` bila akun tanpa pasien atau pasiennya terhapus.
pub(super) async fn share_lock_status_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT processing_status FROM app.patient WHERE account_id = $1 AND deleted_at IS NULL FOR SHARE",
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Menulis status pemrosesan beserta waktu perubahannya (jam aplikasi pemanggil) dan pelakunya.
pub(super) async fn write_status(
    conn: &mut PgConnection,
    patient_id: Uuid,
    status: &str,
    actor_account_id: Uuid,
    now: OffsetDateTime,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE app.patient SET processing_status = $2, processing_status_changed_at = $3, updated_at = $3, \
           updated_by = $4 \
         WHERE id = $1 AND deleted_at IS NULL",
        patient_id,
        status,
        now,
        actor_account_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}
