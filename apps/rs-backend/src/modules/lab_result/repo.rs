//! SQL modul `lab_result`: hanya tabel modul ini (`lab_result`, `lab_result_version`; DD A10.7, A10.8; penanda
//! `lab_result_release_notice`, TD-2701). Semuanya kelas T:
//! hanya `INSERT` dan `SELECT` (ADR-004). Galat sqlx tidak pernah dicatat utuh (dapat memuat nilai). Satu hasil
//! menunjuk tepat satu sasaran (`ck_lab_result_target`): pendaftaran lab pasien (`patient_order_id`, US-901) atau peserta
//! pesanan korporat (`corporate_order_id`, `corporate_participant_id`, `corporate_client_id`, US-1915).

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
            | Some("uq_lab_result_corporate_participant_external_result_id")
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

/// Hasil peserta pesanan korporat `external_result_id` beserta versi terakhirnya; `None` bila belum ada (US-1915).
pub(super) async fn existing_corporate_result(
    conn: &mut PgConnection,
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    external_result_id: &str,
) -> Result<Option<ExistingResult>, RepoError> {
    sqlx::query_as!(
        ExistingResult,
        r#"SELECT r.id, r.data_key_id,
                  (SELECT max(v.version) FROM app.lab_result_version v WHERE v.lab_result_id = r.id) AS "latest_version!"
             FROM app.lab_result r
            WHERE r.corporate_order_id = $1 AND r.corporate_participant_id = $2 AND r.external_result_id = $3"#,
        corporate_order_id,
        corporate_participant_id,
        external_result_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Sasaran hasil baru.
#[derive(Debug, Clone, Copy)]
pub(super) enum NewResultTarget {
    /// Pendaftaran lab pasien.
    LabOrder(Uuid),
    /// Peserta pesanan korporat (tenant ikut disimpan untuk FK komposit).
    Corporate {
        order_id: Uuid,
        participant_id: Uuid,
        client_id: Uuid,
    },
}

/// Hasil baru (versi pertama menyusul di transaksi yang sama).
pub(super) struct NewResult<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) target: NewResultTarget,
    pub(super) partner_id: Uuid,
    pub(super) external_result_id: &'a str,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn insert_result(
    conn: &mut PgConnection,
    r: &NewResult<'_>,
) -> Result<(), RepoError> {
    match r.target {
        NewResultTarget::LabOrder(patient_order_id) => sqlx::query!(
            "INSERT INTO app.lab_result (id, created_at, patient_order_id, order_kind, partner_id, external_result_id, \
                                         data_key_id) \
             VALUES ($1, $2, $3, 'lab_registration', $4, $5, $6)",
            r.id,
            r.created_at,
            patient_order_id,
            r.partner_id,
            r.external_result_id,
            r.data_key_id,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_db)?,
        NewResultTarget::Corporate {
            order_id,
            participant_id,
            client_id,
        } => sqlx::query!(
            "INSERT INTO app.lab_result (id, created_at, corporate_order_id, corporate_participant_id, \
                                         corporate_client_id, partner_id, external_result_id, data_key_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            r.id,
            r.created_at,
            order_id,
            participant_id,
            client_id,
            r.partner_id,
            r.external_result_id,
            r.data_key_id,
        )
        .execute(&mut *conn)
        .await
        .map_err(map_db)?,
    };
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
           SELECT p.id AS lab_result_id, p.patient_order_id AS "patient_order_id!", p.created_at AS result_created_at,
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

/// Satu versi untuk daftar hasil peserta korporat (US-1915).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CorporateVersionRow {
    pub(super) lab_result_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    /// `lab_result.created_at` (posisi cursor).
    pub(super) result_created_at: OffsetDateTime,
    pub(super) version_id: Uuid,
    pub(super) version: i32,
    pub(super) received_at: OffsetDateTime,
    pub(super) has_pdf: bool,
    pub(super) has_values: bool,
}

/// Seperti [`versions_page_of_orders`] untuk peserta pesanan korporat: pasangan `(order_ids[i], participant_ids[i])`
/// (panjang sama), hasil terbaru lebih dulu, masing-masing dengan semua versinya menurun. `marker_required[i]` = peserta
/// itu hanya menampilkan hasil berpenanda rilis `lab_result_release_notice` (baris snapshot dianonimkan, BLOKIR-2).
pub(super) async fn versions_page_of_participants(
    pool: &PgPool,
    (order_ids, participant_ids, marker_required): (&[Uuid], &[Uuid], &[bool]),
    after: Option<ResultPosition>,
    limit: i64,
) -> Result<Vec<CorporateVersionRow>, RepoError> {
    let (at, id) = match after {
        Some(p) => p,
        None => (page_start().ok_or(RepoError::Other)?, Uuid::max()),
    };
    sqlx::query_as!(
        CorporateVersionRow,
        r#"WITH target AS (
             SELECT u.order_id, u.participant_id, u.marker_required
               FROM unnest($1::uuid[], $2::uuid[], $6::bool[]) AS u(order_id, participant_id, marker_required)),
           page AS (
             SELECT r.id, r.corporate_order_id, r.corporate_participant_id, r.created_at
               FROM app.lab_result r
               JOIN target t ON t.order_id = r.corporate_order_id AND t.participant_id = r.corporate_participant_id
              WHERE (r.created_at, r.id) < ($3, $4)
                AND (NOT t.marker_required
                     OR EXISTS (SELECT 1 FROM app.lab_result_release_notice n WHERE n.lab_result_id = r.id))
              ORDER BY r.created_at DESC, r.id DESC
              LIMIT $5)
           SELECT p.id AS lab_result_id, p.corporate_order_id AS "corporate_order_id!",
                  p.corporate_participant_id AS "corporate_participant_id!", p.created_at AS result_created_at,
                  v.id AS version_id, v.version, v.created_at AS received_at,
                  (v.pdf_file_id IS NOT NULL) AS "has_pdf!",
                  (v.payload_enc IS NOT NULL) AS "has_values!"
             FROM page p
             JOIN app.lab_result_version v ON v.lab_result_id = p.id
            ORDER BY p.created_at DESC, p.id DESC, v.version DESC"#,
        order_ids,
        participant_ids,
        at,
        id,
        limit,
        marker_required,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Hasil `lab_result_id` sudah punya penanda rilis `lab_result_release_notice` (ditulis hanya saat syarat rilis lengkap
/// terpenuhi, TD-2701). Dipakai untuk peserta korporat yang baris snapshotnya dianonimkan (review DBA k33 BLOKIR-2).
pub(super) async fn release_marked(pool: &PgPool, lab_result_id: Uuid) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.lab_result_release_notice n WHERE n.lab_result_id = $1) AS "marked!""#,
        lab_result_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Sasaran hasil yang tersimpan: pendaftaran lab atau peserta korporat (dibaca untuk pemeriksaan kepemilikan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StoredTarget {
    LabOrder(Uuid),
    Corporate {
        order_id: Uuid,
        participant_id: Uuid,
        client_id: Uuid,
    },
}

/// Sasaran dari kolom baris; bentuk lain = data rusak (`ck_lab_result_target` mencegahnya).
fn stored_target(
    patient_order_id: Option<Uuid>,
    corporate: (Option<Uuid>, Option<Uuid>, Option<Uuid>),
) -> Result<StoredTarget, RepoError> {
    match (patient_order_id, corporate) {
        (Some(o), (None, None, None)) => Ok(StoredTarget::LabOrder(o)),
        (None, (Some(order_id), Some(participant_id), Some(client_id))) => {
            Ok(StoredTarget::Corporate {
                order_id,
                participant_id,
                client_id,
            })
        }
        _ => {
            tracing::error!("lab_result_target_invalid");
            Err(RepoError::Other)
        }
    }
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
    pub(super) target: StoredTarget,
    pub(super) version: i32,
    pub(super) pdf_file_id: Option<Uuid>,
}

/// Versi `version_id` (tanpa pemeriksaan kepemilikan; pemanggil memeriksa pesanan lewat modul pemesanan atau peserta
/// lewat modul korporat).
pub(super) async fn version_for_download(
    pool: &PgPool,
    version_id: Uuid,
) -> Result<Option<DownloadRow>, RepoError> {
    let row = sqlx::query!(
        r#"SELECT r.id AS lab_result_id, r.patient_order_id, r.corporate_order_id, r.corporate_participant_id,
                  r.corporate_client_id, v.version, v.pdf_file_id
             FROM app.lab_result_version v
             JOIN app.lab_result r ON r.id = v.lab_result_id
            WHERE v.id = $1"#,
        version_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)?;
    row.map(|r| {
        Ok(DownloadRow {
            lab_result_id: r.lab_result_id,
            target: stored_target(
                r.patient_order_id,
                (
                    r.corporate_order_id,
                    r.corporate_participant_id,
                    r.corporate_client_id,
                ),
            )?,
            version: r.version,
            pdf_file_id: r.pdf_file_id,
        })
    })
    .transpose()
}

/// Satu versi beserta nilai terstruktur terenkripsinya (TD-1100).
#[derive(Clone, PartialEq, Eq)]
pub(super) struct DetailRow {
    pub(super) lab_result_id: Uuid,
    pub(super) target: StoredTarget,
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
    let row = sqlx::query!(
        r#"SELECT r.id AS lab_result_id, r.patient_order_id, r.corporate_order_id, r.corporate_participant_id,
                  r.corporate_client_id, r.data_key_id, v.version, v.created_at AS received_at,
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
    .map_err(map_db)?;
    row.map(|r| {
        Ok(DetailRow {
            lab_result_id: r.lab_result_id,
            target: stored_target(
                r.patient_order_id,
                (
                    r.corporate_order_id,
                    r.corporate_participant_id,
                    r.corporate_client_id,
                ),
            )?,
            data_key_id: r.data_key_id,
            version: r.version,
            received_at: r.received_at,
            corrected: r.corrected,
            has_pdf: r.has_pdf,
            payload_enc: r.payload_enc,
            payload_schema_version: r.payload_schema_version,
        })
    })
    .transpose()
}

/// Pesanan di antara `order_ids` yang sudah punya hasil lab (TD-1641).
pub(super) async fn orders_with_results(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT patient_order_id AS "patient_order_id!" FROM app.lab_result WHERE patient_order_id = ANY($1::uuid[])"#,
        order_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Hasil peserta korporat yang belum pernah diberitahukan rilisnya (TD-2701).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct UnnoticedResult {
    pub(super) id: Uuid,
    pub(super) data_key_id: Uuid,
}

/// Hasil peserta `corporate_participant_id` pesanan `corporate_order_id` milik `corporate_client_id` yang belum punya
/// baris `lab_result_release_notice` (TD-2701), urut ID. Tanpa kunci: UQ penanda yang menjaga tepat satu pemberitahuan.
pub(super) async fn unnoticed_corporate_results(
    conn: &mut PgConnection,
    corporate_order_id: Uuid,
    corporate_participant_id: Uuid,
    corporate_client_id: Uuid,
) -> Result<Vec<UnnoticedResult>, RepoError> {
    sqlx::query_as!(
        UnnoticedResult,
        r#"SELECT r.id, r.data_key_id
             FROM app.lab_result r
            WHERE r.corporate_order_id = $1 AND r.corporate_participant_id = $2 AND r.corporate_client_id = $3
              AND NOT EXISTS (SELECT 1 FROM app.lab_result_release_notice n WHERE n.lab_result_id = r.id)
            ORDER BY r.id"#,
        corporate_order_id,
        corporate_participant_id,
        corporate_client_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mencatat penanda pemberitahuan rilis pertama hasil `lab_result_id` (TD-2701); `false` = sudah dicatat transaksi
/// lain (tanpa efek; pemanggil tidak memberi tahu lagi).
pub(super) async fn insert_release_notice(
    conn: &mut PgConnection,
    id: Uuid,
    created_at: OffsetDateTime,
    lab_result_id: Uuid,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.lab_result_release_notice (id, created_at, lab_result_id) VALUES ($1, $2, $3) \
         ON CONFLICT ON CONSTRAINT uq_lab_result_release_notice_lab_result_id DO NOTHING",
        id,
        created_at,
        lab_result_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}
