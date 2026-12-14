//! Query sqlx salinan data pribadi milik modul `privacy` (US-1604): tabel DD A17.5 `data_export_package` (T, hanya
//! `INSERT`, ADR-004) dan waktu Selesai permintaan dari riwayat status A17.2. Waktu diisi pemanggil dari `Clock`
//! (KEPUTUSAN-131). Pesan galat database tidak dibawa (TD-03).

use super::dsr_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Waktu permintaan masuk status Selesai (`completed`), `None` bila belum.
pub(super) async fn completed_at(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query_scalar!(
        "SELECT created_at FROM app.data_subject_request_status_event \
         WHERE data_subject_request_id = $1 AND to_status = 'completed' \
         ORDER BY version DESC LIMIT 1",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Berkas salinan satu permintaan dan format.
pub(super) struct PackageRow {
    pub(super) id: Uuid,
    pub(super) file_id: Uuid,
}

pub(super) async fn package(
    pool: &PgPool,
    request_id: Uuid,
    format: &str,
) -> Result<Option<PackageRow>, RepoError> {
    sqlx::query_as!(
        PackageRow,
        "SELECT id, file_id FROM app.data_export_package \
         WHERE data_subject_request_id = $1 AND format = $2",
        request_id,
        format,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Baris `data_export_package` baru.
pub(super) struct NewPackage<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) request_id: Uuid,
    pub(super) format: &'a str,
    pub(super) file_id: Uuid,
    pub(super) download_expires_at: OffsetDateTime,
}

/// Menulis paket; `false` bila paket permintaan dan format yang sama sudah ada (pembuatan bersamaan; UQ DD A17.5).
pub(super) async fn insert_package(
    conn: &mut PgConnection,
    p: &NewPackage<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.data_export_package \
           (id, created_at, created_by, data_subject_request_id, format, file_id, download_expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT (data_subject_request_id, format) DO NOTHING",
        p.id,
        p.created_at,
        p.created_by,
        p.request_id,
        p.format,
        p.file_id,
        p.download_expires_at,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}
