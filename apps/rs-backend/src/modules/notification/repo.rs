//! Query sqlx atas tabel milik modul `notification` (DD A15.1-A15.2; `apps/rs-backend/module-tables.toml`):
//! `in_app_notification` dan `in_app_notification_read`, keduanya kelas L. Hak `rs_app`: SELECT, INSERT saja
//! (UPDATE/DELETE ditolak trigger). Setiap baca dibatasi akun penerima, sehingga notifikasi akun lain tidak pernah
//! terbaca atau tertandai (KU-03).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Galat repo tanpa isi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Pool habis, tertutup, atau koneksi putus.
    Unavailable,
    /// Galat database lain.
    Database,
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        RepoError::Unavailable
    } else {
        RepoError::Database
    }
}

/// Notifikasi baru di dalam aplikasi. `params` selalu objek kosong: kejadian saat ini tidak membawa nilai (AB-73).
pub(super) struct NewInApp<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) recipient_account_id: Uuid,
    pub(super) event_type: &'a str,
    pub(super) template_code: &'a str,
    pub(super) target_type: &'a str,
    pub(super) target_id: Uuid,
}

/// Menyisipkan satu notifikasi di transaksi pemanggil.
pub(super) async fn insert_in_app(
    conn: &mut PgConnection,
    n: &NewInApp<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.in_app_notification \
           (id, created_at, recipient_account_id, event_type, template_code, params, target_type, target_id) \
         VALUES ($1, $2, $3, $4, $5, '{}'::jsonb, $6, $7)",
        n.id,
        n.created_at,
        n.recipient_account_id,
        n.event_type,
        n.template_code,
        n.target_type,
        n.target_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Satu baris kotak notifikasi beserta waktu dibaca (bila sudah).
pub(super) struct InboxRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) event_type: String,
    pub(super) template_code: String,
    pub(super) target_type: Option<String>,
    pub(super) target_id: Option<Uuid>,
    pub(super) read_at: Option<OffsetDateTime>,
}

/// Notifikasi milik `account_id`, terbaru lebih dulu (`created_at DESC, id DESC`, index
/// `ix_in_app_notification_recipient_account_id_created_at`). `after` = ID baris terakhir halaman sebelumnya; ID yang
/// bukan milik akun ini membuat halaman kosong (tidak membocorkan keberadaannya).
pub(super) async fn page(
    pool: &PgPool,
    account_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<InboxRow>, RepoError> {
    sqlx::query_as!(
        InboxRow,
        r#"SELECT n.id, n.created_at, n.event_type, n.template_code, n.target_type, n.target_id,
                  r.created_at AS "read_at?"
           FROM app.in_app_notification n
           LEFT JOIN app.in_app_notification_read r ON r.in_app_notification_id = n.id
           WHERE n.recipient_account_id = $1
             AND ($2::uuid IS NULL OR (n.created_at, n.id) <
                  (SELECT c.created_at, c.id FROM app.in_app_notification c
                   WHERE c.id = $2 AND c.recipient_account_id = $1))
           ORDER BY n.created_at DESC, n.id DESC
           LIMIT $3"#,
        account_id,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jumlah notifikasi milik `account_id` yang belum dibaca.
pub(super) async fn unread_count(pool: &PgPool, account_id: Uuid) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "count!"
           FROM app.in_app_notification n
           WHERE n.recipient_account_id = $1
             AND NOT EXISTS (SELECT 1 FROM app.in_app_notification_read r
                             WHERE r.in_app_notification_id = n.id)"#,
        account_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Menandai notifikasi `notification_id` milik `account_id` sudah dibaca (idempoten: penanda pertama yang berlaku),
/// lalu mengembalikan waktu dibacanya. `None` bila notifikasi tidak ada atau milik akun lain.
pub(super) async fn mark_read(
    pool: &PgPool,
    read_id: Uuid,
    now: OffsetDateTime,
    notification_id: Uuid,
    account_id: Uuid,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query!(
        "INSERT INTO app.in_app_notification_read (id, created_at, in_app_notification_id) \
         SELECT $1, $2, n.id FROM app.in_app_notification n \
         WHERE n.id = $3 AND n.recipient_account_id = $4 \
         ON CONFLICT ON CONSTRAINT uq_in_app_notification_read_in_app_notification_id DO NOTHING",
        read_id,
        now,
        notification_id,
        account_id,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    sqlx::query_scalar!(
        "SELECT r.created_at FROM app.in_app_notification_read r \
         JOIN app.in_app_notification n ON n.id = r.in_app_notification_id \
         WHERE n.id = $1 AND n.recipient_account_id = $2",
        notification_id,
        account_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// ID notifikasi milik `account_id` yang belum dibaca, terlama lebih dulu, paling banyak `limit`.
pub(super) async fn unread_ids(
    pool: &PgPool,
    account_id: Uuid,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT n.id FROM app.in_app_notification n \
         WHERE n.recipient_account_id = $1 \
           AND NOT EXISTS (SELECT 1 FROM app.in_app_notification_read r \
                           WHERE r.in_app_notification_id = n.id) \
         ORDER BY n.created_at, n.id \
         LIMIT $2",
        account_id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Menandai sekaligus notifikasi `notification_ids` milik `account_id` sudah dibaca; `read_ids` sepanjang
/// `notification_ids`. Yang sudah ditandai (permintaan bersamaan) dilewati. Mengembalikan jumlah penanda baru.
pub(super) async fn mark_many_read(
    pool: &PgPool,
    read_ids: &[Uuid],
    notification_ids: &[Uuid],
    now: OffsetDateTime,
    account_id: Uuid,
) -> Result<u64, RepoError> {
    sqlx::query!(
        "INSERT INTO app.in_app_notification_read (id, created_at, in_app_notification_id) \
         SELECT u.read_id, $3, n.id \
         FROM unnest($1::uuid[], $2::uuid[]) AS u(read_id, notification_id) \
         JOIN app.in_app_notification n ON n.id = u.notification_id AND n.recipient_account_id = $4 \
         ON CONFLICT ON CONSTRAINT uq_in_app_notification_read_in_app_notification_id DO NOTHING",
        read_ids,
        notification_ids,
        now,
        account_id,
    )
    .execute(pool)
    .await
    .map(|r| r.rows_affected())
    .map_err(map_db)
}
