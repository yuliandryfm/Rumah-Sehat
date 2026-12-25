//! Query sqlx sesi aktif pemilik akun (US-110 bagian pasien; DD A1.14 `idp_session_request`, A1.15
//! `idp_session_list_entry`; migrasi 20261213100000). Dipakai use case [`super::session_list`] (proses `api`) dan
//! worker IdP ([`super::idp_worker`]).
//!
//! Umur memakai jam database (`created_at` diisi trigger jam server): potret daftar tampil
//! [`LIST_DISPLAY_SECONDS`] detik, menjadi bukti kepemilikan sesi untuk pengakhiran selama [`OWNERSHIP_PROOF_SECONDS`]
//! detik, lalu entri (berisi alamat IP) dihapus penyapu worker.

use super::idp_repo::{RepoError, map_db};
use super::idp_worker_client::KcSessionDetail;
use foundation::{Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Umur potret daftar sesi yang masih ditampilkan (detik). Usulan teknis US-110 (keputusan orkestrator 2026-12-13
/// "TTL ~2 menit"): daftar lebih tua dari ini dijawab `expired` dan aplikasi meminta daftar baru.
pub const LIST_DISPLAY_SECONDS: f64 = 120.0;
/// Umur potret yang masih menjadi bukti kepemilikan sesi untuk pengakhiran (detik): mencakup autentikasi ulang
/// (KEPUTUSAN-195, jendela 5 menit) sesudah daftar dibuka. Sesudah ini entri potret (alamat IP) dihapus penyapu.
pub const OWNERSHIP_PROOF_SECONDS: f64 = 600.0;
/// Umur permintaan sesi yang sudah final sebelum disapu (detik): 24 jam.
pub const REQUEST_RETENTION_SECONDS: f64 = 86_400.0;
/// Entri potret terbanyak per daftar (sesi paralel tidak dibatasi, NFR-SEC-11): sesi dengan aktivitas terbaru.
pub const MAX_LIST_ENTRIES: usize = 100;
/// Sesi lain terbanyak yang dicabut `api` dalam satu "akhiri semua sesi lain"; sisanya diakhiri worker.
pub const MAX_LISTED_OTHERS: i64 = 100;

/// Permintaan baru.
#[derive(Debug, Clone)]
pub(super) struct NewSessionRequest<'a> {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) intent_id: Uuid,
    pub(super) current_session_id: &'a str,
    pub(super) target_session_id: Option<&'a str>,
}

pub(super) async fn insert_request(
    conn: &mut PgConnection,
    r: &NewSessionRequest<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.idp_session_request \
           (id, account_id, intent_id, current_session_id, target_session_id) \
         VALUES ($1, $2, $3, $4, $5)",
        r.id,
        r.account_id,
        r.intent_id,
        r.current_session_id,
        r.target_session_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Permintaan daftar yang niatnya masih `pending` dan belum melewati umur tampil (dedup klik ulang).
pub(super) async fn pending_list_request(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT r.id FROM app.idp_session_request r
             JOIN app.idp_provisioning_intent i ON i.id = r.intent_id
             JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
            WHERE r.account_id = $1 AND i.operation = 'list_sessions' AND s.status = 'pending'
              AND r.created_at > now() - make_interval(secs => $2)
            ORDER BY r.created_at DESC
            LIMIT 1"#,
        account_id,
        LIST_DISPLAY_SECONDS,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Keadaan satu permintaan daftar milik akun.
#[derive(Debug, Clone)]
pub(super) struct ListRow {
    pub(super) status: Option<String>,
    pub(super) fresh: bool,
}

pub(super) async fn list_request(
    pool: &PgPool,
    request_id: Uuid,
    account_id: Uuid,
) -> Result<Option<ListRow>, RepoError> {
    sqlx::query_as!(
        ListRow,
        r#"SELECT s.status AS "status?",
                  (r.created_at > now() - make_interval(secs => $3)) AS "fresh!"
             FROM app.idp_session_request r
             JOIN app.idp_provisioning_intent i ON i.id = r.intent_id
             LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
            WHERE r.id = $1 AND r.account_id = $2 AND i.operation = 'list_sessions'"#,
        request_id,
        account_id,
        LIST_DISPLAY_SECONDS,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Satu entri potret.
#[derive(Debug, Clone)]
pub(super) struct EntryRow {
    pub(super) idp_session_id: String,
    pub(super) ip_address: Option<String>,
    pub(super) started_at: Option<OffsetDateTime>,
    pub(super) last_access_at: Option<OffsetDateTime>,
    pub(super) client_ids: Vec<String>,
}

/// Entri potret yang sesinya belum dicabut (US-110 AC2: sesi yang diakhiri tidak lagi tampil, walaupun potret dibuat
/// sebelum `DELETE` di Keycloak selesai).
pub(super) async fn list_entries(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Vec<EntryRow>, RepoError> {
    sqlx::query_as!(
        EntryRow,
        "SELECT e.idp_session_id, e.ip_address, e.started_at, e.last_access_at, e.client_ids \
           FROM app.idp_session_list_entry e WHERE e.request_id = $1 \
            AND NOT EXISTS (SELECT 1 FROM app.session_revocation v \
                             WHERE v.idp_session_id = e.idp_session_id AND v.expires_at > now()) \
          ORDER BY e.last_access_at DESC NULLS LAST, e.idp_session_id",
        request_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Bukti kepemilikan (US-110 AC5): sesi `session_id` ada di potret daftar akun `account_id` yang dibuat worker dari
/// Keycloak dalam [`OWNERSHIP_PROOF_SECONDS`] terakhir.
pub(super) async fn session_listed_for(
    conn: &mut PgConnection,
    account_id: Uuid,
    session_id: &str,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.idp_session_list_entry e
               JOIN app.idp_session_request r ON r.id = e.request_id
              WHERE r.account_id = $1 AND e.idp_session_id = $2
                AND r.created_at > now() - make_interval(secs => $3)) AS "listed!""#,
        account_id,
        session_id,
        OWNERSHIP_PROOF_SECONDS,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Sesi lain akun `account_id` (selain `keep`) di potret daftar dalam [`OWNERSHIP_PROOF_SECONDS`] terakhir yang belum
/// dicabut, paling banyak [`MAX_LISTED_OTHERS`].
pub(super) async fn listed_other_sessions(
    conn: &mut PgConnection,
    account_id: Uuid,
    keep: &str,
) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT e.idp_session_id
             FROM app.idp_session_list_entry e
             JOIN app.idp_session_request r ON r.id = e.request_id
            WHERE r.account_id = $1 AND e.idp_session_id <> $2
              AND r.created_at > now() - make_interval(secs => $3)
              AND NOT EXISTS (SELECT 1 FROM app.session_revocation v
                               WHERE v.idp_session_id = e.idp_session_id AND v.expires_at > now())
            ORDER BY e.idp_session_id
            LIMIT $4"#,
        account_id,
        keep,
        OWNERSHIP_PROOF_SECONDS,
        MAX_LISTED_OTHERS,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Permintaan milik niat `intent_id` akun `account_id` (worker).
#[derive(Debug, Clone)]
pub(super) struct RequestRow {
    pub(super) id: Uuid,
    pub(super) current_session_id: String,
    pub(super) target_session_id: Option<String>,
}

pub(super) async fn request_for_intent(
    conn: &mut PgConnection,
    intent_id: Uuid,
    account_id: Uuid,
) -> Result<Option<RequestRow>, RepoError> {
    sqlx::query_as!(
        RequestRow,
        "SELECT id, current_session_id, target_session_id FROM app.idp_session_request \
          WHERE intent_id = $1 AND account_id = $2",
        intent_id,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Menulis entri potret (transaksi hasil worker): paling banyak [`MAX_LIST_ENTRIES`] sesi dengan aktivitas terbaru.
pub(super) async fn insert_entries(
    conn: &mut PgConnection,
    request_id: Uuid,
    sessions: &[KcSessionDetail],
) -> Result<(), RepoError> {
    let mut ordered: Vec<&KcSessionDetail> = sessions.iter().collect();
    ordered.sort_by(|a, b| {
        b.last_access_at
            .cmp(&a.last_access_at)
            .then(a.id.cmp(&b.id))
    });
    ordered.dedup_by(|a, b| a.id == b.id);
    for s in ordered.into_iter().take(MAX_LIST_ENTRIES) {
        sqlx::query!(
            "INSERT INTO app.idp_session_list_entry \
               (id, request_id, idp_session_id, ip_address, started_at, last_access_at, client_ids) \
             VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT ON CONSTRAINT uq_idp_session_list_entry_request_id_idp_session_id DO NOTHING",
            new_id(),
            request_id,
            s.id,
            s.ip_address.as_ref().map(|ip| ip.expose().as_str()),
            s.started_at,
            s.last_access_at,
            &s.client_ids,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_db)?;
    }
    Ok(())
}

/// Penyapu retensi (pola A1.9): entri potret lebih tua dari [`OWNERSHIP_PROOF_SECONDS`], lalu permintaan lebih tua
/// dari [`REQUEST_RETENTION_SECONDS`] yang niatnya tidak lagi `pending` dan tanpa entri; masing-masing paling banyak
/// `limit` baris. Jumlah baris terhapus.
pub(super) async fn sweep(pool: &PgPool, limit: i64) -> Result<u64, RepoError> {
    let mut tx = pool.begin().await.map_err(map_db)?;
    let entries = sqlx::query!(
        "DELETE FROM app.idp_session_list_entry WHERE id IN ( \
           SELECT e.id FROM app.idp_session_list_entry e \
             JOIN app.idp_session_request r ON r.id = e.request_id \
            WHERE r.created_at < now() - make_interval(secs => $1) \
            LIMIT $2)",
        OWNERSHIP_PROOF_SECONDS,
        limit,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?
    .rows_affected();
    let requests = sqlx::query!(
        "DELETE FROM app.idp_session_request WHERE id IN ( \
           SELECT r.id FROM app.idp_session_request r \
            WHERE r.created_at < now() - make_interval(secs => $1) \
              AND NOT EXISTS (SELECT 1 FROM app.idp_session_list_entry e WHERE e.request_id = r.id) \
              AND NOT EXISTS (SELECT 1 FROM app.idp_provisioning_intent_state s \
                               WHERE s.idp_provisioning_intent_id = r.intent_id AND s.status = 'pending') \
            ORDER BY r.created_at \
            LIMIT $2)",
        REQUEST_RETENTION_SECONDS,
        limit,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?
    .rows_affected();
    tx.commit().await.map_err(map_db)?;
    Ok(entries + requests)
}

/// Umur entri potret tertua dalam detik menurut jam database (`created_at` permintaannya); `None` bila tidak ada entri.
/// Dasar peringatan penyapu macet (TD-700, [`super::session_watch`]). Tabel entri kecil karena disapu tiap putaran.
pub(super) async fn oldest_entry_age_seconds(pool: &PgPool) -> Result<Option<i64>, RepoError> {
    sqlx::query_scalar!(
        "SELECT floor(EXTRACT(EPOCH FROM now() - min(r.created_at)))::bigint AS age \
           FROM app.idp_session_list_entry e \
           JOIN app.idp_session_request r ON r.id = e.request_id",
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}
