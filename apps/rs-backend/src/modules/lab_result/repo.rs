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
    pub(super) pdf_file_id: Option<Uuid>,
    pub(super) payload_enc: Option<&'a [u8]>,
    pub(super) correction_reason_enc: Option<&'a [u8]>,
    pub(super) payload_schema_version: i16,
}

pub(super) async fn insert_version(
    conn: &mut PgConnection,
    v: &NewVersion<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.lab_result_version (id, created_at, lab_result_id, version, pdf_file_id, payload_enc, \
                                             correction_reason_enc, payload_schema_version) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        v.id,
        v.created_at,
        v.lab_result_id,
        v.version,
        v.pdf_file_id,
        v.payload_enc,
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
    /// `lab_result.created_at` (posisi cursor).
    pub(super) result_created_at: OffsetDateTime,
    pub(super) version_id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    pub(super) has_pdf: bool,
    /// Versi ini membawa nilai terstruktur (`payload_enc`, TD-1100).
    pub(super) has_values: bool,
}

/// Posisi cursor daftar hasil: `(created_at, id)` hasil terakhir halaman sebelumnya (nilai, bukan ID yang dibaca
/// ulang).
pub(super) type ResultPosition = (OffsetDateTime, Uuid);

/// Satu halaman versi hasil milik pesanan `order_ids`: paling banyak `limit` hasil sesudah posisi `after` (urutan hasil
/// terbaru lebih dulu, `created_at DESC, id DESC`), masing-masing dengan **semua** versinya menurun. Tanpa `after` =
/// halaman pertama (posisi awal di atas semua baris, sehingga perbandingan baris tanpa `OR` pada parameter).
pub(super) async fn versions_page_of_orders(
    pool: &PgPool,
    order_ids: &[Uuid],
    after: Option<ResultPosition>,
    limit: i64,
) -> Result<Vec<VersionRow>, RepoError> {
    let (at, id) = match after {
        Some(p) => p,
        None => (page_start().ok_or(RepoError::Other)?, Uuid::max()),
    };
    sqlx::query_as!(
        VersionRow,
        r#"WITH page AS (
             SELECT r.id, r.patient_order_id, r.created_at
               FROM app.lab_result r
              WHERE r.patient_order_id = ANY($1) AND (r.created_at, r.id) < ($2, $3)
              ORDER BY r.created_at DESC, r.id DESC
              LIMIT $4)
           SELECT p.id AS lab_result_id, p.patient_order_id, p.created_at AS result_created_at,
                  v.id AS version_id, v.version, v.created_at AS received_at,
                  (v.pdf_file_id IS NOT NULL) AS "has_pdf!",
                  (v.payload_enc IS NOT NULL) AS "has_values!"
             FROM page p
             JOIN app.lab_result_version v ON v.lab_result_id = p.id
            ORDER BY p.created_at DESC, p.id DESC, v.version DESC"#,
        order_ids,
        at,
        id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Posisi awal halaman pertama: lebih akhir dari `created_at` mana pun (jam server tidak mungkin mencapai tahun 9999;
/// masih dalam rentang `timestamptz`).
fn page_start() -> Option<OffsetDateTime> {
    time::Date::from_calendar_date(9999, time::Month::December, 31)
        .ok()
        .map(|d| OffsetDateTime::new_utc(d, time::Time::MIDNIGHT))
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

/// Satu versi beserta nilai terstruktur terenkripsinya (TD-1100).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct DetailRow {
    pub(super) lab_result_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) data_key_id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    /// Ada versi lebih tinggi untuk hasil yang sama (US-901 AC3).
    pub(super) corrected: bool,
    pub(super) has_pdf: bool,
    pub(super) payload_enc: Option<Vec<u8>>,
    pub(super) payload_schema_version: i16,
}

impl std::fmt::Debug for DetailRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetailRow")
            .field("lab_result_id", &self.lab_result_id)
            .field("version", &self.version)
            .finish_non_exhaustive()
    }
}

/// Versi `version_id` untuk tampilan nilai (tanpa pemeriksaan kepemilikan; pemanggil memeriksa pesanan lewat modul
/// pemesanan).
pub(super) async fn version_detail(
    pool: &PgPool,
    version_id: Uuid,
) -> Result<Option<DetailRow>, RepoError> {
    sqlx::query_as!(
        DetailRow,
        r#"SELECT r.id AS lab_result_id, r.patient_order_id, r.data_key_id, v.version, v.created_at AS received_at,
                  EXISTS (SELECT 1 FROM app.lab_result_version n
                           WHERE n.lab_result_id = v.lab_result_id AND n.version > v.version) AS "corrected!",
                  (v.pdf_file_id IS NOT NULL) AS "has_pdf!",
                  v.payload_enc, v.payload_schema_version
             FROM app.lab_result_version v
             JOIN app.lab_result r ON r.id = v.lab_result_id
            WHERE v.id = $1"#,
        version_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}
