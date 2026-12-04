//! Query sqlx atas tabel pemulihan akses HR milik modul `corporate` (A32-T13, migrasi 20261204300000):
//! `corporate_access_recovery_request` (T), `_request_status_event` (R), `_request_state` (P), dan
//! `_cancel_token` (O), ditambah baca keanggotaan dan perusahaan (tabel modul ini). Tabel T dan R hanya `INSERT`
//! (ADR-004); status lewat [`RecoveryStatusStore`] yang dijalankan pustaka `status-flow`. Semua waktu diisi
//! pemanggil dari `Clock` (KEPUTUSAN-131). Pesan galat database tidak dibawa (TD-03).

use super::recovery_domain::{Actor, RecoveryStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::PgConnection;
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Akun sudah punya permintaan terbuka (`uqp_car_state_open_hr_account_id`).
    OpenRequestExists,
    /// Data tersimpan tidak sesuai kode yang dikenal.
    Corrupt,
    /// PostgreSQL tidak terjangkau (503).
    Unavailable,
    /// Galat database lain (500).
    Database,
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        return RepoError::Unavailable;
    }
    match e
        .as_database_error()
        .and_then(|d| d.constraint().map(str::to_owned))
        .as_deref()
    {
        Some("uqp_car_state_open_hr_account_id") => RepoError::OpenRequestExists,
        _ => RepoError::Database,
    }
}

/// Keanggotaan aktif akun HR beserta status perusahaannya.
pub(super) struct Membership {
    pub(super) member_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) client_status: String,
}

/// Keanggotaan aktif (belum dihapus lunak) akun `account_id` di perusahaan yang belum dihapus.
pub(super) async fn active_membership(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Membership>, RepoError> {
    sqlx::query_as!(
        Membership,
        "SELECT m.id AS member_id, m.corporate_client_id, c.status AS client_status \
           FROM app.corporate_member m \
           JOIN app.corporate_client c ON c.id = m.corporate_client_id AND c.deleted_at IS NULL \
          WHERE m.account_id = $1 AND m.deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mengunci baris perusahaan (`FOR UPDATE`) supaya batas permintaan terbuka per perusahaan dihitung berurutan.
pub(super) async fn lock_client(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<bool, RepoError> {
    let row = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(row.is_some())
}

/// Jumlah permintaan terbuka perusahaan.
pub(super) async fn open_count_for_client(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<i64, RepoError> {
    let n = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM app.corporate_access_recovery_request_state \
          WHERE corporate_client_id = $1 AND status IN ('new','awaiting_verification','verified','approved')",
        client_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(n)
}

/// Apakah akun punya permintaan terbuka.
pub(super) async fn has_open_request(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, RepoError> {
    let n = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM app.corporate_access_recovery_request_state \
          WHERE hr_account_id = $1 AND status IN ('new','awaiting_verification','verified','approved')",
        account_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(n > 0)
}

/// Permintaan akun sejak `since` yang dihitung kuota: tanpa `closed_abuse` dan tanpa pembatalan pemilik lewat
/// token (`reason_code = owner_token`), supaya penyerang tidak menghabiskan kuota korban (rancangan R2.0).
pub(super) async fn counted_requests_since(
    conn: &mut PgConnection,
    account_id: Uuid,
    since: OffsetDateTime,
) -> Result<i64, RepoError> {
    let n = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM app.corporate_access_recovery_request r \
           JOIN app.corporate_access_recovery_request_state s ON s.request_id = r.id \
          WHERE r.hr_account_id = $1 AND r.created_at >= $2 AND s.status <> 'closed_abuse' \
            AND NOT EXISTS (SELECT 1 FROM app.corporate_access_recovery_request_status_event e \
                             WHERE e.request_id = r.id AND e.to_status = 'cancelled' \
                               AND e.reason_code = 'owner_token')",
        account_id,
        since,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(n)
}

/// Baris permintaan baru.
pub(super) struct NewRequest<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Option<Uuid>,
    pub(super) corporate_client_id: Uuid,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) channel: &'a str,
    pub(super) reason_code: &'a str,
    pub(super) requester_name_enc: &'a [u8],
    pub(super) note_enc: Option<&'a [u8]>,
    pub(super) data_key_id: Uuid,
}

pub(super) async fn insert_request(
    conn: &mut PgConnection,
    r: &NewRequest<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request \
             (id, created_at, created_by, corporate_client_id, hr_account_id, corporate_member_id, channel, \
              reason_code, requester_name_enc, note_enc, data_key_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        r.id,
        r.created_at,
        r.created_by,
        r.corporate_client_id,
        r.hr_account_id,
        r.corporate_member_id,
        r.channel,
        r.reason_code,
        r.requester_name_enc,
        r.note_enc,
        r.data_key_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Status terkini permintaan dengan kunci baris proyeksi (`FOR UPDATE`).
pub(super) struct LockedState {
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) status: String,
}

pub(super) async fn lock_state(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<LockedState>, RepoError> {
    sqlx::query_as!(
        LockedState,
        "SELECT hr_account_id, corporate_client_id, status \
           FROM app.corporate_access_recovery_request_state WHERE request_id = $1 FOR UPDATE",
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Menyimpan hash token "Bukan saya, batalkan".
pub(super) async fn insert_cancel_token(
    conn: &mut PgConnection,
    id: Uuid,
    request_id: Uuid,
    token_hash: &[u8],
    created_at: OffsetDateTime,
    expires_at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_at,
        request_id,
        token_hash,
        expires_at,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Memakai token sekali: baris yang belum dipakai dan belum kedaluwarsa ditandai `used_at`; mengembalikan ID
/// permintaannya. Token tidak dikenal, bekas, atau kedaluwarsa = `None` (tanpa perubahan).
pub(super) async fn consume_cancel_token(
    conn: &mut PgConnection,
    token_hash: &[u8],
    now: OffsetDateTime,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "UPDATE app.corporate_access_recovery_cancel_token SET used_at = $2 \
          WHERE token_hash = $1 AND used_at IS NULL AND expires_at > $2 \
         RETURNING request_id",
        token_hash,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Keterangan satu event status yang akan ditulis.
pub(super) struct EventDetails {
    pub(super) event_id: Uuid,
    pub(super) actor: Actor,
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
    pub(super) at: OffsetDateTime,
    /// Diisi untuk transisi pertama (`∅ → new`): kolom tenant proyeksi.
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
}

/// [`StatusStore`] satu permintaan di transaksi pemanggil.
pub(super) struct RecoveryStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) request_id: Uuid,
    pub(super) details: EventDetails,
}

impl StatusStore<RecoveryStatus> for RecoveryStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<RecoveryStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
            self.request_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: RecoveryStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<RecoveryStatus>) -> Result<Appended, RepoError> {
        let n = sqlx::query!(
            "INSERT INTO app.corporate_access_recovery_request_status_event \
                 (id, request_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, \
                  correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) \
             ON CONFLICT ON CONSTRAINT uq_car_status_event_request_id_version DO NOTHING",
            self.details.event_id,
            self.request_id,
            step.version,
            step.from.map(RecoveryStatus::as_str),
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

    async fn project(&mut self, step: Step<RecoveryStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.corporate_access_recovery_request_state \
                     (request_id, status, version, hr_account_id, corporate_client_id, updated_at) \
                 VALUES ($1, $2, 1, $3, $4, $5)",
                self.request_id,
                step.to.as_str(),
                self.details.hr_account_id,
                self.details.corporate_client_id,
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.corporate_access_recovery_request_state \
                 SET status = $2, version = $3, updated_at = $4 \
                 WHERE request_id = $1 AND version = $3 - 1",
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
