//! Query sqlx proses `worker` pemulihan akses HR (A32-T13b bagian 3e; rancangan §4, R2.8, R3.1): fakta eksekusi
//! (persetujuan, rute, saksi J1, status flag, jam server), kunci advisory batas harian, status flag, kandidat
//! kedaluwarsa, dan pembersihan token. Tabel milik modul `corporate`. Waktu bisnis masa tunggu dari jam server
//! (`now()`, `approval.created_at`, `enabled_at`); waktu event dan kedaluwarsa dari `Clock` (KEPUTUSAN-131).

use super::recovery_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Namespace kunci advisory transaksi batas eksekusi harian (modul 19 korporat, kunci 01; physical schema §6.4).
pub(super) const EXECUTE_LIMIT_LOCK_NAMESPACE: i32 = 1901;
/// Kunci kedua: satu kunci untuk realm `korporat`.
pub(super) const EXECUTE_LIMIT_LOCK_KEY: i32 = 1;

/// Fakta permintaan `approved` untuk handler eksekusi, dibaca sesudah proyeksi dikunci.
pub(super) struct ExecuteFacts {
    pub(super) approval_created_at: OffsetDateTime,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) route: String,
    /// Keanggotaan dan akun saksi J1 (NULL untuk J3).
    pub(super) peer_member_id: Option<Uuid>,
    pub(super) peer_account_id: Option<Uuid>,
    /// Waktu flag dinyalakan (jam server); `None` = baris flag tidak ada atau flag mati (gagal-tertutup).
    pub(super) flag_enabled_at: Option<OffsetDateTime>,
    /// `now()` server (awal transaksi).
    pub(super) db_now: OffsetDateTime,
}

pub(super) async fn execute_facts(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<ExecuteFacts>, RepoError> {
    sqlx::query_as!(
        ExecuteFacts,
        r#"SELECT a.created_at AS approval_created_at, r.hr_account_id, r.corporate_client_id, r.corporate_member_id,
                  a.route, p.corporate_member_id AS "peer_member_id?", p.hr_account_id AS "peer_account_id?",
                  (SELECT f.enabled_at FROM app.corporate_access_recovery_flag_state f WHERE f.singleton) AS "flag_enabled_at?",
                  now() AS "db_now!"
             FROM app.corporate_access_recovery_request_state s
             JOIN app.corporate_access_recovery_request r ON r.id = s.request_id
             JOIN app.corporate_access_recovery_approval a ON a.id = s.approval_id AND a.request_id = s.request_id
             JOIN app.corporate_access_recovery_verification v ON v.id = a.verification_id AND v.request_id = s.request_id
             LEFT JOIN app.corporate_access_recovery_peer_response p ON p.id = v.peer_response_id AND p.request_id = s.request_id
            WHERE s.request_id = $1"#,
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Status perusahaan (tanpa kunci baris: proyeksi sudah dikunci lebih dulu, dan jalur lain mengunci perusahaan sebelum
/// proyeksi, KEPUTUSAN-955; membaca tanpa kunci mencegah siklus). `None` = tidak ada atau terhapus lunak.
pub(super) async fn client_status(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mengambil kunci advisory transaksi batas harian lalu menghitung event `executed` sejak `since` (index
/// `ix_car_status_event_created_at_executed`). Dua worker serentak berurutan di kunci ini (rancangan R2.8).
pub(super) async fn lock_and_count_executed_since(
    conn: &mut PgConnection,
    since: OffsetDateTime,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT 1::int4 AS "locked!" FROM pg_advisory_xact_lock($1::int4, $2::int4)"#,
        EXECUTE_LIMIT_LOCK_NAMESPACE,
        EXECUTE_LIMIT_LOCK_KEY,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_access_recovery_request_status_event
            WHERE to_status = 'executed' AND created_at > $1"#,
        since,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mencatat status flag yang dipakai proses ini (upsert baris tunggal). `enabled_at` diisi trigger jam server pada
/// transisi mati->hidup (KEPUTUSAN-968); mengembalikan nilainya sesudah tulis.
pub(super) async fn record_flag_state(
    pool: &PgPool,
    id: Uuid,
    enabled: bool,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query_scalar!(
        "INSERT INTO app.corporate_access_recovery_flag_state (id, enabled) VALUES ($1, $2) \
         ON CONFLICT (singleton) DO UPDATE SET enabled = EXCLUDED.enabled \
         RETURNING enabled_at",
        id,
        enabled,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Permintaan terbuka yang belum disetujui dan dibuat paling lambat `cutoff` (kandidat kedaluwarsa), urut terlama.
pub(super) async fn expiry_candidates(
    pool: &PgPool,
    cutoff: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT s.request_id FROM app.corporate_access_recovery_request_state s \
           JOIN app.corporate_access_recovery_request r ON r.id = s.request_id \
          WHERE s.status IN ('new','awaiting_verification','verified') AND r.created_at <= $1 \
          ORDER BY r.created_at, s.request_id \
          LIMIT $2",
        cutoff,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Proyeksi permintaan yang masih dapat kedaluwarsa, dikunci `FOR UPDATE SKIP LOCKED` (instans lain atau aksi petugas
/// yang sedang memegangnya dilewati; diambil lagi putaran berikutnya).
pub(super) struct ExpirableState {
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) status: String,
}

pub(super) async fn lock_expirable(
    conn: &mut PgConnection,
    request_id: Uuid,
    cutoff: OffsetDateTime,
) -> Result<Option<ExpirableState>, RepoError> {
    sqlx::query_as!(
        ExpirableState,
        "SELECT s.hr_account_id, s.corporate_client_id, s.status \
           FROM app.corporate_access_recovery_request_state s \
           JOIN app.corporate_access_recovery_request r ON r.id = s.request_id \
          WHERE s.request_id = $1 AND s.status IN ('new','awaiting_verification','verified') \
            AND r.created_at <= $2 \
            FOR UPDATE OF s SKIP LOCKED",
        request_id,
        cutoff,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Menghapus paling banyak `limit` token pembatalan yang kedaluwarsa atau sudah dipakai sebelum `before` (kelas O,
/// hanya hash; rancangan §4.2). Mengembalikan jumlah baris terhapus.
pub(super) async fn purge_cancel_tokens(
    pool: &PgPool,
    before: OffsetDateTime,
    limit: i64,
) -> Result<u64, RepoError> {
    let done = sqlx::query!(
        "DELETE FROM app.corporate_access_recovery_cancel_token WHERE id IN ( \
           SELECT id FROM app.corporate_access_recovery_cancel_token \
            WHERE expires_at <= $1 OR used_at <= $1 \
            ORDER BY expires_at, id LIMIT $2 FOR UPDATE SKIP LOCKED)",
        before,
        limit,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(done.rows_affected())
}
