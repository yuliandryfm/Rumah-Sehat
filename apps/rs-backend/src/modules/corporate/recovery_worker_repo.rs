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
    /// Persetujuan yang tercatat di proyeksi (dasar tautan eksekusi, KEPUTUSAN-985).
    pub(super) approval_id: Uuid,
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
        r#"SELECT a.id AS approval_id, a.created_at AS approval_created_at, r.hr_account_id, r.corporate_client_id, r.corporate_member_id,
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

/// Mencatat tautan eksekusi permintaan ↔ niat reset faktor di transaksi `executed` (KEPUTUSAN-985). `created_at`
/// diisi trigger jam server; UNIQUE `request_id`/`intent_id` dan FK komposit menolak tautan kedua atau akun lain.
pub(super) async fn insert_execution(
    conn: &mut PgConnection,
    request_id: Uuid,
    hr_account_id: Uuid,
    intent_id: Uuid,
    approval_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id) \
         VALUES ($1, $2, $3, $4, $5)",
        foundation::new_id(),
        request_id,
        hr_account_id,
        intent_id,
        approval_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Fakta mentah tautan eksekusi untuk prasyarat DB worker IdP (rancangan A32-T14 §3.2), dibaca ulang dari tabel
/// append-only (permintaan, persetujuan, verifikasi, respons rekan) dan proyeksi status. Penilaiannya murni di
/// `recovery_worker::evaluate_execution`.
pub(super) struct ExecutionRow {
    pub(super) request_id: Uuid,
    pub(super) hr_account_id: Uuid,
    pub(super) approval_id: Uuid,
    /// `car_execution.created_at` (jam server saat transisi `executed`).
    pub(super) executed_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) state_approval_id: Option<Uuid>,
    pub(super) corporate_client_id: Uuid,
    /// Pencatat permintaan (petugas); `None` untuk formulir publik.
    pub(super) request_created_by: Option<Uuid>,
    pub(super) approval_created_at: OffsetDateTime,
    pub(super) approved_by: Uuid,
    pub(super) verified_by: Uuid,
    /// HR rekan saksi J1 (`None` untuk J3).
    pub(super) peer_account_id: Option<Uuid>,
    /// Keanggotaan yang tercatat masih aktif dan milik akun serta perusahaan permintaan.
    pub(super) member_active: bool,
    /// `corporate_client.status` (belum terhapus lunak); `None` bila tidak ada.
    pub(super) client_status: Option<String>,
    /// Email pemilik `request_created` dan `request_approved` tercatat terkirim (KEPUTUSAN-1025, A32-T14 B8a).
    pub(super) owner_notices_sent: bool,
    pub(super) db_now: OffsetDateTime,
}

pub(super) async fn execution_row(
    conn: &mut PgConnection,
    intent_id: Uuid,
) -> Result<Option<ExecutionRow>, RepoError> {
    sqlx::query_as!(
        ExecutionRow,
        r#"SELECT x.request_id, x.hr_account_id, x.approval_id, x.created_at AS executed_at,
                  s.status, s.approval_id AS "state_approval_id?", r.corporate_client_id,
                  r.created_by AS request_created_by, a.created_at AS approval_created_at, a.approved_by,
                  v.verified_by, p.hr_account_id AS "peer_account_id?",
                  EXISTS (SELECT 1 FROM app.corporate_member m
                           WHERE m.id = r.corporate_member_id AND m.account_id = r.hr_account_id
                             AND m.corporate_client_id = r.corporate_client_id AND m.deleted_at IS NULL) AS "member_active!",
                  (SELECT c.status FROM app.corporate_client c
                    WHERE c.id = r.corporate_client_id AND c.deleted_at IS NULL) AS "client_status?",
                  (SELECT count(DISTINCT d.kind) = 2 FROM app.corporate_access_recovery_notice_delivery d
                    WHERE d.request_id = x.request_id AND d.recipient_account_id = x.hr_account_id
                      AND d.kind IN ('request_created', 'request_approved') AND d.sent_at IS NOT NULL) AS "owner_notices_sent!",
                  now() AS "db_now!"
             FROM app.corporate_access_recovery_execution x
             JOIN app.corporate_access_recovery_request r ON r.id = x.request_id AND r.hr_account_id = x.hr_account_id
             JOIN app.corporate_access_recovery_request_state s ON s.request_id = x.request_id
             JOIN app.corporate_access_recovery_approval a ON a.id = x.approval_id AND a.request_id = x.request_id
             JOIN app.corporate_access_recovery_verification v ON v.id = a.verification_id AND v.request_id = x.request_id
             LEFT JOIN app.corporate_access_recovery_peer_response p ON p.id = v.peer_response_id AND p.request_id = x.request_id
            WHERE x.intent_id = $1"#,
        intent_id,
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
