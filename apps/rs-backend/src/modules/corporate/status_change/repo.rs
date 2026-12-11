//! Query penonaktifan dan pengaktifan kembali perusahaan (US-1916 AC2, TD-51). Hanya tabel modul Korporat
//! (`corporate_client`, `corporate_client_status_change`); `corporate_client_status_change` (Transaksi) hanya `INSERT`
//! (ADR-004).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Perusahaan terkunci untuk perubahan status.
pub(super) struct LockedClient {
    pub(super) status: String,
    pub(super) nib: String,
}

/// Mengunci baris perusahaan hidup (`FOR UPDATE`): dua perubahan status, keputusan verifikasi, dan penetapan Super Admin
/// atas perusahaan yang sama berurutan, dan yang kedua membaca status hasil yang pertama. Perusahaan terhapus lunak =
/// `None` (ADR-003).
pub(super) async fn lock_client(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<LockedClient>, sqlx::Error> {
    sqlx::query_as!(
        LockedClient,
        "SELECT status, nib FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Memindahkan status perusahaan `from` → `to`. Jumlah baris berubah (0 = baris tidak lagi berada di status `from`).
/// Pengaktifan kembali dapat gagal 23505 `uqp_corporate_client_nib_active` bila perusahaan Aktif lain ber-NIB sama
/// tersimpan bersamaan (TD-51 butir c).
pub(super) async fn set_status(
    conn: &mut PgConnection,
    client_id: Uuid,
    from: &str,
    to: &str,
    actor_id: Uuid,
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        "UPDATE app.corporate_client SET status = $3, updated_at = $5, updated_by = $4 \
         WHERE id = $1 AND status = $2 AND deleted_at IS NULL",
        client_id,
        from,
        to,
        actor_id,
        now,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Baris riwayat perubahan status baru.
pub(super) struct NewStatusChange<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) from_status: &'a str,
    pub(super) to_status: &'a str,
    pub(super) reason: &'a str,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_status_change(
    conn: &mut PgConnection,
    c: &NewStatusChange<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_client_status_change \
           (id, created_at, created_by, corporate_client_id, from_status, to_status, reason) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        c.id,
        c.now,
        c.created_by,
        c.corporate_client_id,
        c.from_status,
        c.to_status,
        c.reason,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Perusahaan hidup (tanpa kunci) untuk riwayat.
pub(super) async fn client_status(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Satu baris riwayat.
pub(super) struct StatusChangeRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) from_status: String,
    pub(super) to_status: String,
    pub(super) reason: String,
}

/// Riwayat perubahan status perusahaan `client_id`, terbaru dulu, paling banyak `limit` baris
/// (`ix_corporate_client_status_change_corporate_client_id`).
pub(super) async fn history(
    pool: &PgPool,
    client_id: Uuid,
    limit: i64,
) -> Result<Vec<StatusChangeRow>, sqlx::Error> {
    sqlx::query_as!(
        StatusChangeRow,
        "SELECT id, created_at, from_status, to_status, reason FROM app.corporate_client_status_change \
         WHERE corporate_client_id = $1 ORDER BY created_at DESC, id DESC LIMIT $2",
        client_id,
        limit,
    )
    .fetch_all(pool)
    .await
}
