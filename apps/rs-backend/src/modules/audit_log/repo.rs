//! Akses baca database audit untuk Audit Log (US-1502). Seluruh SQL ada di crate `audit-store` (`query`,
//! `reader`): makronya dicek terhadap database audit, bukan database aplikasi, dan modul ini tidak memiliki
//! tabel aplikasi (`module-tables.toml`). Koneksi memakai login `rs_audit_reader_login` yang hanya punya
//! `SELECT` (DD §0.6 B); tidak ada jalur tulis di modul ini (US-1504 AC1).

use super::error::AuditLogError;
use audit_store::query::{self, DescCursor, EventFilter, EventListItem};
use audit_store::{StoreError, StoredEvent, find_event};
use foundation::Uuid;
use sqlx::PgPool;
use sqlx::Postgres;
use sqlx::pool::PoolConnection;
use time::OffsetDateTime;

async fn conn(pool: &PgPool) -> Result<PoolConnection<Postgres>, AuditLogError> {
    pool.acquire().await.map_err(|_| {
        tracing::warn!("audit_log_database_unavailable");
        AuditLogError::Unavailable
    })
}

fn failed(e: &StoreError) -> AuditLogError {
    // Hanya jenis, tahap, dan SQLSTATE yang dicatat (StoreError tidak memuat isi baris).
    tracing::error!(
        what = e.what(),
        sqlstate = e.sqlstate().unwrap_or("-"),
        "audit_log_read_failed"
    );
    AuditLogError::Unavailable
}

pub(super) async fn list(
    pool: &PgPool,
    filter: &EventFilter,
    after: Option<DescCursor>,
    limit: i64,
) -> Result<Vec<EventListItem>, AuditLogError> {
    let mut c = conn(pool).await?;
    query::list_events(&mut c, filter, after, limit)
        .await
        .map_err(|e| failed(&e))
}

pub(super) async fn find(pool: &PgPool, id: Uuid) -> Result<Option<StoredEvent>, AuditLogError> {
    let mut c = conn(pool).await?;
    find_event(&mut c, id).await.map_err(|e| failed(&e))
}

pub(super) async fn last_recorded_at(
    pool: &PgPool,
) -> Result<Option<OffsetDateTime>, AuditLogError> {
    let mut c = conn(pool).await?;
    query::last_recorded_at(&mut c)
        .await
        .map_err(|e| failed(&e))
}
