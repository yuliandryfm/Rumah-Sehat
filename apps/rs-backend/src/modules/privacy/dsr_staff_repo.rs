//! Query sqlx sisi Petugas PDP atas permintaan hak subjek data (US-1603; DD A17.1-A17.4): antrean menurut batas waktu,
//! ringkasan angka antrean, satu permintaan tanpa batas kepemilikan (otorisasi sub-peran sudah di kebijakan endpoint),
//! dan tanggapan tertulis (A17.4, hanya `INSERT`, ADR-004). Semua waktu diisi pemanggil dari `Clock`
//! (KEPUTUSAN-131). Pesan galat database tidak dibawa (dapat memuat isi baris, TD-03).

use super::dsr_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Permintaan beserta status terkininya untuk staf (tanpa keterangan terenkripsi).
pub(super) struct StaffRow {
    pub(super) id: Uuid,
    pub(super) request_number: String,
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) request_type: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
    pub(super) reauthenticated_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) status_since: OffsetDateTime,
}

/// Saringan antrean. Batas `due_after` (eksklusif) dan `due_until` (inklusif) dipakai untuk tanda mendesak dan
/// lewat batas (sama dengan `dsr_domain::urgency`).
pub(super) struct QueueFilter<'a> {
    pub(super) statuses: &'a [String],
    pub(super) request_type: Option<&'a str>,
    pub(super) request_number: Option<&'a str>,
    pub(super) due_after: Option<OffsetDateTime>,
    pub(super) due_until: Option<OffsetDateTime>,
    pub(super) after: Option<Uuid>,
    pub(super) limit: i64,
}

/// Permintaan yang masih berjalan: batas waktu terdekat dulu (US-1603 AC1), setelah cursor `after`.
pub(super) async fn open_queue(
    pool: &PgPool,
    f: &QueueFilter<'_>,
) -> Result<Vec<StaffRow>, RepoError> {
    sqlx::query_as!(
        StaffRow,
        "SELECT r.id, r.request_number, r.patient_id, r.care_recipient_id, r.request_type, r.created_at, r.due_at, \
                r.reauthenticated_at, s.status, s.updated_at AS status_since \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE s.status = ANY($1::text[]) \
           AND ($2::text IS NULL OR r.request_type = $2) \
           AND ($3::text IS NULL OR r.request_number = $3) \
           AND ($4::timestamptz IS NULL OR r.due_at > $4) \
           AND ($5::timestamptz IS NULL OR r.due_at <= $5) \
           AND ($6::uuid IS NULL OR (r.due_at, r.id) > \
                (SELECT c.due_at, c.id FROM app.data_subject_request c WHERE c.id = $6)) \
         ORDER BY r.due_at, r.id \
         LIMIT $7",
        f.statuses,
        f.request_type,
        f.request_number,
        f.due_after,
        f.due_until,
        f.after,
        f.limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Permintaan yang sudah Selesai atau Ditolak: yang terakhir diputuskan dulu, setelah cursor `after`. Saringan batas
/// waktu tidak berlaku (service menolaknya).
pub(super) async fn closed_queue(
    pool: &PgPool,
    f: &QueueFilter<'_>,
) -> Result<Vec<StaffRow>, RepoError> {
    sqlx::query_as!(
        StaffRow,
        "SELECT r.id, r.request_number, r.patient_id, r.care_recipient_id, r.request_type, r.created_at, r.due_at, \
                r.reauthenticated_at, s.status, s.updated_at AS status_since \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE s.status = ANY($1::text[]) \
           AND ($2::text IS NULL OR r.request_type = $2) \
           AND ($3::text IS NULL OR r.request_number = $3) \
           AND ($4::uuid IS NULL OR (s.updated_at, r.id) < \
                (SELECT c.updated_at, c.data_subject_request_id FROM app.data_subject_request_state c \
                 WHERE c.data_subject_request_id = $4)) \
         ORDER BY s.updated_at DESC, r.id DESC \
         LIMIT $5",
        f.statuses,
        f.request_type,
        f.request_number,
        f.after,
        f.limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Angka antrean yang masih berjalan pada waktu `now` (US-1603 AC1, AC2).
pub(super) struct QueueCounts {
    pub(super) received: i64,
    pub(super) in_progress: i64,
    pub(super) urgent: i64,
    pub(super) overdue: i64,
}

pub(super) async fn queue_counts(
    pool: &PgPool,
    now: OffsetDateTime,
    urgent_until: OffsetDateTime,
) -> Result<QueueCounts, RepoError> {
    sqlx::query_as!(
        QueueCounts,
        "SELECT count(*) FILTER (WHERE s.status = 'received') AS \"received!\", \
                count(*) FILTER (WHERE s.status = 'in_progress') AS \"in_progress!\", \
                count(*) FILTER (WHERE r.due_at > $1 AND r.due_at <= $2) AS \"urgent!\", \
                count(*) FILTER (WHERE r.due_at <= $1) AS \"overdue!\" \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE s.status IN ('received', 'in_progress')",
        now,
        urgent_until,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Satu permintaan untuk staf; `None` bila tidak ada.
pub(super) async fn staff_request(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<StaffRow>, RepoError> {
    sqlx::query_as!(
        StaffRow,
        "SELECT r.id, r.request_number, r.patient_id, r.care_recipient_id, r.request_type, r.created_at, r.due_at, \
                r.reauthenticated_at, s.status, s.updated_at AS status_since \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE r.id = $1",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Pemohon, subjek, dan DEK permintaan di transaksi keputusan (dibaca ulang di dalam transaksi, bukan dari pembacaan
/// sebelumnya). `patient_id` = pasien pemohon, penerima pemberitahuan tanggapan (US-1603 AC3).
pub(super) struct DecisionTarget {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn decision_target(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<DecisionTarget>, RepoError> {
    sqlx::query_as!(
        DecisionTarget,
        "SELECT patient_id, care_recipient_id, data_key_id FROM app.data_subject_request WHERE id = $1",
        request_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Tanggapan tertulis yang akan disimpan (A17.4).
pub(super) struct NewResponse<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) request_id: Uuid,
    pub(super) response_enc: &'a [u8],
    /// Berkas bukti pengerjaan (US-1603 AC7); `None` bila tidak dilampirkan.
    pub(super) evidence_file_id: Option<Uuid>,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn insert_response(
    conn: &mut PgConnection,
    r: &NewResponse<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.data_subject_request_response \
             (id, created_at, created_by, data_subject_request_id, response_enc, evidence_file_id, data_key_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        r.id,
        r.created_at,
        r.created_by,
        r.request_id,
        r.response_enc,
        r.evidence_file_id,
        r.data_key_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Tanggapan tersimpan untuk satu permintaan (paling banyak satu, `uq_dsr_response_data_subject_request_id`).
pub(super) struct ResponseRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) response_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn response(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<ResponseRow>, RepoError> {
    sqlx::query_as!(
        ResponseRow,
        "SELECT id, created_at, response_enc, data_key_id \
         FROM app.data_subject_request_response WHERE data_subject_request_id = $1",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Berkas bukti tanggapan satu permintaan (US-1603 AC7): `Ok(None)` bila belum ada tanggapan atau tanggapan tanpa bukti.
pub(super) async fn evidence_file(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT evidence_file_id FROM app.data_subject_request_response WHERE data_subject_request_id = $1",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map(Option::flatten)
    .map_err(map_db)
}
