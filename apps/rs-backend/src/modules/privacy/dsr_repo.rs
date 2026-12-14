//! Query sqlx atas tabel permintaan hak subjek data milik modul `privacy` (DD A17.1-A17.3): `data_subject_request`
//! (T), `data_subject_request_status_event` (R), `data_subject_request_state` (P). Tabel T dan R hanya `INSERT`
//! (ADR-004, ADR-008); status lewat [`RequestStatusStore`] yang dijalankan pustaka `status-flow`. Semua waktu diisi
//! pemanggil dari `Clock` (KEPUTUSAN-131). Pesan galat database tidak dibawa (dapat memuat isi baris, TD-03).

use super::dsr_domain::{Actor, RequestStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Data tersimpan tidak sesuai kode yang dikenal (CHECK seharusnya mencegah).
    Corrupt,
    /// PostgreSQL tidak terjangkau atau kehabisan koneksi (503).
    Unavailable,
    /// Galat database lain (500).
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

/// Permintaan beserta status terkininya (tanpa keterangan terenkripsi).
pub(super) struct RequestHeader {
    pub(super) id: Uuid,
    pub(super) request_number: String,
    pub(super) care_recipient_id: Uuid,
    pub(super) request_type: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
    pub(super) status: String,
    /// Waktu masuk ke status terkini.
    pub(super) status_since: OffsetDateTime,
}

/// Permintaan milik pasien `patient_id` (pasien akun pemanggil). ID yang tidak ada dan milik pasien lain memakai
/// query yang sama dan menghasilkan `None` yang tidak dapat dibedakan (KU-03).
pub(super) async fn owned_request(
    pool: &PgPool,
    request_id: Uuid,
    patient_id: Uuid,
) -> Result<Option<RequestHeader>, RepoError> {
    sqlx::query_as!(
        RequestHeader,
        "SELECT r.id, r.request_number, r.care_recipient_id, r.request_type, r.created_at, r.due_at, \
                s.status, s.updated_at AS status_since \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE r.id = $1 AND r.patient_id = $2",
        request_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Permintaan milik pasien, terbaru lebih dulu, setelah `after` (ID permintaan terakhir halaman sebelumnya). Cursor
/// yang bukan permintaan milik pasien yang sama menghasilkan halaman kosong (tidak membocorkan urutan milik orang lain).
pub(super) async fn owned_requests(
    pool: &PgPool,
    patient_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<RequestHeader>, RepoError> {
    sqlx::query_as!(
        RequestHeader,
        "SELECT r.id, r.request_number, r.care_recipient_id, r.request_type, r.created_at, r.due_at, \
                s.status, s.updated_at AS status_since \
         FROM app.data_subject_request r \
         JOIN app.data_subject_request_state s ON s.data_subject_request_id = r.id \
         WHERE r.patient_id = $1 \
           AND ($2::uuid IS NULL OR (r.created_at, r.id) < \
                (SELECT c.created_at, c.id FROM app.data_subject_request c \
                 WHERE c.id = $2 AND c.patient_id = $1)) \
         ORDER BY r.created_at DESC, r.id DESC \
         LIMIT $3",
        patient_id,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Subjek data permintaan tanpa batas kepemilikan: hanya untuk mencatat penolakan atas permintaan milik pasien lain
/// (E-05 hasil gagal, KU-03); hasilnya tidak pernah dikirim ke pemanggil.
pub(super) struct RequestOwner {
    pub(super) care_recipient_id: Uuid,
}

pub(super) async fn request_owner(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Option<RequestOwner>, RepoError> {
    sqlx::query_as!(
        RequestOwner,
        "SELECT care_recipient_id FROM app.data_subject_request WHERE id = $1",
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Keterangan terenkripsi dan DEK-nya untuk satu permintaan.
pub(super) struct DetailRow {
    pub(super) detail_enc: Option<Vec<u8>>,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn detail(pool: &PgPool, request_id: Uuid) -> Result<DetailRow, RepoError> {
    sqlx::query_as!(
        DetailRow,
        "SELECT detail_enc, data_key_id FROM app.data_subject_request WHERE id = $1",
        request_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

pub(super) struct NewRequest<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) request_number: &'a str,
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) request_type: &'a str,
    pub(super) detail_enc: Option<&'a [u8]>,
    pub(super) data_key_id: Uuid,
    pub(super) reauthenticated_at: OffsetDateTime,
    pub(super) due_at: OffsetDateTime,
}

/// Menyisipkan permintaan. Nomor yang sudah dipakai tidak menggagalkan transaksi (`ON CONFLICT ... DO NOTHING`):
/// `false` = bangkitkan nomor lain di transaksi yang sama (skema fisik §8).
pub(super) async fn insert_request(
    conn: &mut PgConnection,
    r: &NewRequest<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.data_subject_request \
             (id, created_at, created_by, request_number, patient_id, care_recipient_id, request_type, detail_enc, \
              data_key_id, reauthenticated_at, due_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT ON CONSTRAINT uq_data_subject_request_request_number DO NOTHING",
        r.id,
        r.created_at,
        r.created_by,
        r.request_number,
        r.patient_id,
        r.care_recipient_id,
        r.request_type,
        r.detail_enc,
        r.data_key_id,
        r.reauthenticated_at,
        r.due_at,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Satu baris riwayat status (tahap penanganan, US-1602 AC2), tanpa catatan terenkripsi.
pub(super) struct EventRow {
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn status_events(
    pool: &PgPool,
    request_id: Uuid,
) -> Result<Vec<EventRow>, RepoError> {
    sqlx::query_as!(
        EventRow,
        "SELECT to_status, reason_code, actor_type, created_at \
         FROM app.data_subject_request_status_event \
         WHERE data_subject_request_id = $1 ORDER BY version",
        request_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Keterangan satu event status yang akan ditulis.
pub(super) struct EventDetails {
    pub(super) event_id: Uuid,
    pub(super) actor: Actor,
    pub(super) actor_account_id: Uuid,
    pub(super) correlation_id: CorrelationId,
    /// Waktu dari `Clock` untuk `created_at` event dan `updated_at` proyeksi.
    pub(super) at: OffsetDateTime,
    /// Kode alasan (wajib untuk Ditolak, DD A17.2); `None` untuk transisi lain.
    pub(super) reason_code: Option<&'static str>,
}

/// [`StatusStore`] satu permintaan di transaksi pemanggil (jalur tulis ADR-008 butir 2).
pub(super) struct RequestStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) request_id: Uuid,
    pub(super) details: EventDetails,
}

impl StatusStore<RequestStatus> for RequestStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<RequestStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.data_subject_request_state WHERE data_subject_request_id = $1",
            self.request_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: RequestStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<RequestStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan (tanpa galat yang membatalkan transaksi);
        // pustaka status-flow lalu mengevaluasi ulang dari status baru.
        let n = sqlx::query!(
            "INSERT INTO app.data_subject_request_status_event \
                 (id, data_subject_request_id, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT ON CONSTRAINT uq_dsr_status_event_data_subject_request_id_version DO NOTHING",
            self.details.event_id,
            self.request_id,
            step.version,
            step.from.map(RequestStatus::as_str),
            step.to.as_str(),
            self.details.reason_code,
            self.details.actor.actor_type(),
            self.details.actor_account_id,
            self.details.correlation_id.as_uuid(),
            self.details.at,
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<RequestStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.data_subject_request_state \
                     (data_subject_request_id, status, version, updated_at) VALUES ($1, $2, 1, $3)",
                self.request_id,
                step.to.as_str(),
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.data_subject_request_state \
                 SET status = $2, version = $3, updated_at = $4 \
                 WHERE data_subject_request_id = $1 AND version = $3 - 1",
                self.request_id,
                step.to.as_str(),
                step.version,
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}
