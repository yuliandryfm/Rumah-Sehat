//! Query sqlx atas tabel milik modul `integration_gateway` (DD A18.1, A18.3, A18.4; `apps/rs-backend/module-tables.toml`):
//! `integration_client` (M), `inbound_idempotency_key` (O), dan `integration_error_log` (L, hanya INSERT).

use foundation::{CorrelationId, Uuid};
use serde_json::Value;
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

/// Klien integrasi aktif dengan `client_id` Keycloak `idp_client_id`: `(integration_client.id, partner_id)`.
pub(super) async fn active_client(
    pool: &PgPool,
    idp_client_id: &str,
) -> Result<Option<(Uuid, Uuid)>, RepoError> {
    sqlx::query!(
        "SELECT id, partner_id FROM app.integration_client \
          WHERE idp_client_id = $1 AND deleted_at IS NULL AND status = 'active'",
        idp_client_id,
    )
    .fetch_optional(pool)
    .await
    .map(|r| r.map(|r| (r.id, r.partner_id)))
    .map_err(map_db)
}

/// Kunci idempotensi tersimpan.
pub(super) struct StoredKey {
    pub(super) id: Uuid,
    pub(super) expires_at: OffsetDateTime,
    pub(super) request_hash: Vec<u8>,
    pub(super) response_status: i16,
    pub(super) response_body: Option<Value>,
}

/// Kunci `key` milik klien `client_id` (di transaksi pemanggil, setelah baris rekanan terkunci).
pub(super) async fn find_key(
    conn: &mut PgConnection,
    client_id: Uuid,
    key: &str,
) -> Result<Option<StoredKey>, RepoError> {
    sqlx::query_as!(
        StoredKey,
        "SELECT id, expires_at, request_hash, response_status, response_body \
           FROM app.inbound_idempotency_key WHERE integration_client_id = $1 AND idempotency_key = $2",
        client_id,
        key,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Menghapus kunci kedaluwarsa `id` supaya kunci yang sama dapat dipakai lagi (kelas O).
pub(super) async fn delete_key(conn: &mut PgConnection, id: Uuid) -> Result<(), RepoError> {
    sqlx::query!("DELETE FROM app.inbound_idempotency_key WHERE id = $1", id)
        .execute(conn)
        .await
        .map(|_| ())
        .map_err(map_db)
}

/// Kunci idempotensi baru beserta respons yang dikembalikan (DD A18.3).
pub(super) struct NewKey<'a> {
    pub(super) client_id: Uuid,
    pub(super) key: &'a str,
    pub(super) request_hash: &'a [u8],
    pub(super) created_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
    pub(super) response_status: i16,
    pub(super) response_body: &'a Value,
}

/// Menyimpan kunci idempotensi di transaksi yang sama dengan efeknya.
pub(super) async fn insert_key(conn: &mut PgConnection, k: &NewKey<'_>) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.inbound_idempotency_key \
           (id, created_at, expires_at, integration_client_id, idempotency_key, request_hash, response_status, response_body) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        foundation::new_id(),
        k.created_at,
        k.expires_at,
        k.client_id,
        k.key,
        k.request_hash,
        k.response_status,
        k.response_body,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Satu baris log galat pesan masuk (DD A18.4), tanpa nilai dari pesan rekanan.
pub(super) struct NewErrorLog<'a> {
    pub(super) created_at: OffsetDateTime,
    pub(super) partner_id: Uuid,
    pub(super) message_type: &'a str,
    pub(super) error_code: &'a str,
    pub(super) http_status: i16,
    pub(super) detail: Option<Value>,
    pub(super) correlation_id: CorrelationId,
}

/// Mencatat galat pesan masuk rekanan terautentikasi (US-1402 AC2) di luar transaksi pesan (yang sudah dibatalkan).
pub(super) async fn insert_error_log(pool: &PgPool, e: &NewErrorLog<'_>) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.integration_error_log \
           (id, created_at, partner_id, direction, message_type, error_code, http_status, detail, correlation_id) \
         VALUES ($1, $2, $3, 'inbound', $4, $5, $6, $7, $8)",
        foundation::new_id(),
        e.created_at,
        e.partner_id,
        e.message_type,
        e.error_code,
        e.http_status,
        e.detail,
        e.correlation_id.as_uuid(),
    )
    .execute(pool)
    .await
    .map(|_| ())
    .map_err(map_db)
}
