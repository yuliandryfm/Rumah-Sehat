//! SQL modul `lab_result`: hanya tabel modul ini (`lab_result`, `lab_result_version`; DD A10.7, A10.8). Keduanya kelas T:
//! hanya `INSERT` dan `SELECT` (ADR-004). Galat sqlx tidak pernah dicatat utuh (dapat memuat nilai).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Database tidak tersedia, atau pesan bersamaan menulis versi/hasil yang sama lebih dulu (dicoba ulang).
    Unavailable,
    /// Galat lain (constraint tak terduga); hanya nama constraint ke log.
    Other,
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        return RepoError::Unavailable;
    }
    let constraint = e.as_database_error().and_then(|d| d.constraint());
    // Pesan bersamaan atas hasil yang sama: yang kalah dijawab sementara dan dikirim ulang rekanan.
    if matches!(
        constraint,
        Some("uq_lab_result_patient_order_id_external_result_id")
            | Some("uq_lab_result_version_lab_result_id_version")
    ) {
        return RepoError::Unavailable;
    }
    tracing::error!(
        constraint = constraint.unwrap_or("-"),
        "lab_result_db_error"
    );
    RepoError::Other
}

/// Hasil yang sudah ada beserta versi terakhirnya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ExistingResult {
    pub(super) id: Uuid,
    pub(super) data_key_id: Uuid,
    pub(super) latest_version: i32,
}

/// Hasil `external_result_id` pendaftaran `order_id` beserta versi terakhirnya; `None` bila belum ada.
pub(super) async fn existing_result(
    conn: &mut PgConnection,
    order_id: Uuid,
    external_result_id: &str,
) -> Result<Option<ExistingResult>, RepoError> {
    sqlx::query_as!(
        ExistingResult,
        r#"SELECT r.id, r.data_key_id,
                  (SELECT max(v.version) FROM app.lab_result_version v WHERE v.lab_result_id = r.id) AS "latest_version!"
             FROM app.lab_result r
            WHERE r.patient_order_id = $1 AND r.external_result_id = $2"#,
        order_id,
        external_result_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Hasil baru (versi pertama menyusul di transaksi yang sama).
pub(super) struct NewResult<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) patient_order_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) external_result_id: &'a str,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn insert_result(
    conn: &mut PgConnection,
    r: &NewResult<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.lab_result (id, created_at, patient_order_id, order_kind, partner_id, external_result_id, \
                                     data_key_id) \
         VALUES ($1, $2, $3, 'lab_registration', $4, $5, $6)",
        r.id,
        r.created_at,
        r.patient_order_id,
        r.partner_id,
        r.external_result_id,
        r.data_key_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Versi baru satu hasil.
pub(super) struct NewVersion<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) lab_result_id: Uuid,
    pub(super) version: i32,
    pub(super) pdf_file_id: Uuid,
    pub(super) correction_reason_enc: Option<&'a [u8]>,
    pub(super) payload_schema_version: i16,
}

pub(super) async fn insert_version(
    conn: &mut PgConnection,
    v: &NewVersion<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.lab_result_version (id, created_at, lab_result_id, version, pdf_file_id, \
                                             correction_reason_enc, payload_schema_version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        v.id,
        v.created_at,
        v.lab_result_id,
        v.version,
        v.pdf_file_id,
        v.correction_reason_enc,
        v.payload_schema_version,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Satu versi untuk daftar pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct VersionRow {
    pub(super) lab_result_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) version_id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    pub(super) has_pdf: bool,
}

/// Semua versi hasil milik pesanan `order_ids`, hasil terbaru lebih dulu lalu versi menurun.
pub(super) async fn versions_of_orders(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<VersionRow>, RepoError> {
    sqlx::query_as!(
        VersionRow,
        r#"SELECT r.id AS lab_result_id, r.patient_order_id, v.id AS version_id, v.version,
                  v.created_at AS received_at, (v.pdf_file_id IS NOT NULL) AS "has_pdf!"
             FROM app.lab_result r
             JOIN app.lab_result_version v ON v.lab_result_id = r.id
            WHERE r.patient_order_id = ANY($1)
            ORDER BY r.created_at DESC, r.id DESC, v.version DESC"#,
        order_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Satu versi untuk unduhan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DownloadRow {
    pub(super) lab_result_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) version: i32,
    pub(super) pdf_file_id: Option<Uuid>,
}

/// Versi `version_id` (tanpa pemeriksaan kepemilikan; pemanggil memeriksa pesanan lewat modul pemesanan).
pub(super) async fn version_for_download(
    pool: &PgPool,
    version_id: Uuid,
) -> Result<Option<DownloadRow>, RepoError> {
    sqlx::query_as!(
        DownloadRow,
        r#"SELECT r.id AS lab_result_id, r.patient_order_id, v.version, v.pdf_file_id
             FROM app.lab_result_version v
             JOIN app.lab_result r ON r.id = v.lab_result_id
            WHERE v.id = $1"#,
        version_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}
