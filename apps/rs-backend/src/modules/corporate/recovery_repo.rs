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
    /// Rekan sudah menjawab permintaan ini (`uq_car_peer_response_request_id_hr_account_id`).
    PeerAlreadyResponded,
    /// Konfirmasi rekan dari keanggotaan yang tidak lebih dulu dari permintaan (`ck_car_peer_response_witness_tenure`,
    /// KEPUTUSAN-951).
    WitnessTenure,
    /// Persetujuan kedua untuk permintaan yang sama (`uq_car_approval_request_id`; review keamanan 73186d5 L-1).
    ApprovalExists,
    /// Aturan dua orang ditegakkan DB (`ck_car_approval_two_person`, `ck_car_verification_not_intake`).
    SeparationOfDuties,
    /// Lantai masa tunggu eksekusi DB (`ck_car_state_execute_waiting`, KEPUTUSAN-942; review DBA 16e605c butir 2).
    ExecuteWaiting,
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
    map_constraint(
        e.as_database_error()
            .and_then(|d| d.constraint().map(str::to_owned))
            .as_deref(),
    )
}

/// Pemetaan nama constraint ke galat repository (pure, diuji unit). Constraint yang tidak dikenal = [`RepoError::Database`].
pub(super) fn map_constraint(constraint: Option<&str>) -> RepoError {
    match constraint {
        Some("uqp_car_state_open_hr_account_id") => RepoError::OpenRequestExists,
        Some("uq_car_peer_response_request_id_hr_account_id") => RepoError::PeerAlreadyResponded,
        Some("ck_car_peer_response_witness_tenure") => RepoError::WitnessTenure,
        Some("ck_car_state_execute_waiting") => RepoError::ExecuteWaiting,
        Some("uq_car_approval_request_id") => RepoError::ApprovalExists,
        Some("ck_car_approval_two_person" | "ck_car_verification_not_intake") => {
            RepoError::SeparationOfDuties
        }
        _ => RepoError::Database,
    }
}

/// Keanggotaan aktif akun HR (baris terkunci).
pub(super) struct Membership {
    pub(super) member_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    /// Jam server saat keanggotaan disisipkan (`recorded_at`, syarat saksi Q-06: sebelum permintaan tercatat,
    /// KEPUTUSAN-951, -966). Bukan `created_at` (Clock aplikasi, dapat dimundurkan pemanggil INSERT).
    pub(super) recorded_at: OffsetDateTime,
}

/// Keanggotaan aktif (belum dihapus lunak) akun `account_id`, dikunci `FOR SHARE` sampai akhir transaksi supaya
/// tidak dicabut di antara pemeriksaan dan penyisipan permintaan (review DBA S2, KEPUTUSAN-934). Kunci diambil
/// lebih dulu; nilai yang dikembalikan adalah versi baris sesudah kunci (PostgreSQL mengevaluasi ulang `WHERE`
/// atas versi terbaru), jadi keanggotaan yang baru dicabut transaksi lain tidak dikembalikan.
pub(super) async fn lock_active_membership(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Membership>, RepoError> {
    sqlx::query_as!(
        Membership,
        "SELECT id AS member_id, corporate_client_id, recorded_at FROM app.corporate_member \
          WHERE account_id = $1 AND deleted_at IS NULL \
            FOR SHARE",
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mengunci baris perusahaan (`FOR NO KEY UPDATE`: saling menunggu antarpengajuan, tidak menghalangi penyisipan
/// baris anak ber-FK) lalu mengembalikan statusnya dari baris yang sudah terkunci, sehingga batas permintaan
/// terbuka per perusahaan dan syarat perusahaan aktif diperiksa berurutan (review DBA S2, KEPUTUSAN-934).
/// `None` = perusahaan tidak ada atau terhapus lunak.
pub(super) async fn lock_client_status(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL FOR NO KEY UPDATE",
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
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

/// Permintaan akun sejak `since` yang dihitung kuota: tanpa `closed_abuse`, tanpa pembatalan pemilik lewat token atau
/// sesi (`owner_token`/`owner_session`), dan tanpa penghentian oleh HR rekan (`peer_cancelled`/`peer_rejected`),
/// supaya penyerang maupun rekan jahat tidak menghabiskan kuota korban (rancangan R2.0; keputusan orkestrator review
/// keamanan 16e605c L-2, OWASP "no lockouts", KEPUTUSAN-952).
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
                             WHERE e.request_id = r.id AND e.to_status IN ('cancelled','rejected') \
                               AND e.reason_code IN ('owner_token','owner_session','peer_cancelled','peer_rejected'))",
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
    /// Baris bukti yang diikat ke proyeksi (KEPUTUSAN-931): verifikasi `confirmed` untuk transisi ke `verified`,
    /// persetujuan untuk transisi ke `approved`. `None` = bukti yang sudah tercatat tidak berubah. DB menolak
    /// `verified`/`approved` tanpa bukti yang cocok (`ck_car_state_evidence`, FK komposit).
    pub(super) evidence: Evidence,
}

/// Bukti yang diikat ke proyeksi pada satu transisi (KEPUTUSAN-931).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Evidence {
    pub(super) verification_id: Option<Uuid>,
    pub(super) approval_id: Option<Uuid>,
}

/// Nilai `verification_outcome` proyeksi untuk verifikasi yang diikat (CHECK `ck_car_state_verification_outcome`).
const CONFIRMED: &str = "confirmed";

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
            // Hanya kolom yang boleh di-UPDATE rs_app (KEPUTUSAN-932). Bukti yang tidak diberikan tetap.
            let ev = self.details.evidence;
            sqlx::query!(
                "UPDATE app.corporate_access_recovery_request_state \
                 SET status = $2, version = $3, updated_at = $4, \
                     verification_id = COALESCE($5, verification_id), \
                     verification_outcome = CASE WHEN $5::uuid IS NULL THEN verification_outcome ELSE $7 END, \
                     approval_id = COALESCE($6, approval_id) \
                 WHERE request_id = $1 AND version = $3 - 1",
                self.request_id,
                step.to.as_str(),
                step.version,
                self.details.at,
                ev.verification_id,
                ev.approval_id,
                CONFIRMED,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Pemilik permintaan (tenant dan akun HR), dibaca tanpa filter tenant supaya percobaan lintas perusahaan dapat
/// dikenali dan dicatat (`authz::corporate_object`); pemanggil WAJIB memeriksa tenant sebelum memakai isinya.
pub(super) struct RequestOwner {
    pub(super) corporate_client_id: Uuid,
    pub(super) hr_account_id: Uuid,
}

/// Pemilik permintaan `request_id`, bila ada.
pub(super) async fn request_owner(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<RequestOwner>, RepoError> {
    sqlx::query_as!(
        RequestOwner,
        "SELECT corporate_client_id, hr_account_id FROM app.corporate_access_recovery_request_state \
          WHERE request_id = $1",
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Satu permintaan terbuka di perusahaan, dari sudut pandang HR `viewer`.
pub(super) struct OpenRequestRow {
    pub(super) request_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) hr_account_id: Uuid,
    pub(super) status: String,
    /// Jawaban HR `viewer` sebagai rekan (`confirm`/`reject`), `None` bila belum menjawab.
    pub(super) my_response: Option<String>,
}

/// Permintaan terbuka perusahaan `client_id` (filter tenant di query), urut waktu dibuat; `my_response` = jawaban HR
/// `viewer` sebagai rekan (paling banyak satu, UQ `(request_id, hr_account_id)` yang juga melayani subquery ini).
/// Tanpa `LIMIT` (KEPUTUSAN-1080, review keamanan A32-T15 R-1): batas baris sebelum penempatan dapat memotong
/// permintaan terbaru, termasuk yang `approved`, dari semua daftar. Jumlah baris sudah dibatasi skema: paling banyak
/// satu permintaan terbuka per akun HR (`uqp_car_state_open_hr_account_id`), dan pengajuan baru menegakkan kuota
/// terbuka per perusahaan (`OPEN_PER_COMPANY`); indeks parsial `ix_car_state_open_corporate_client_id` melayani filter.
pub(super) async fn open_requests_for_client(
    conn: &mut PgConnection,
    client_id: Uuid,
    viewer: Uuid,
) -> Result<Vec<OpenRequestRow>, RepoError> {
    sqlx::query_as!(
        OpenRequestRow,
        "SELECT s.request_id, r.created_at, s.hr_account_id, s.status, \
                (SELECT p.response FROM app.corporate_access_recovery_peer_response p \
                  WHERE p.request_id = s.request_id AND p.hr_account_id = $2) AS my_response \
           FROM app.corporate_access_recovery_request_state s \
           JOIN app.corporate_access_recovery_request r ON r.id = s.request_id \
          WHERE s.corporate_client_id = $1 \
            AND s.status IN ('new','awaiting_verification','verified','approved') \
          ORDER BY r.created_at, s.request_id",
        client_id,
        viewer,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Jam server saat permintaan `request_id` disisipkan (`recorded_at`, syarat saksi Q-06, KEPUTUSAN-951, -966). Luar
/// `None` = permintaan tidak ada; dalam `None` = permintaan lama sebelum migrasi 20261205400000 (gagal-tertutup).
pub(super) async fn request_recorded_at(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Option<Option<OffsetDateTime>>, RepoError> {
    sqlx::query_scalar!(
        "SELECT recorded_at FROM app.corporate_access_recovery_request WHERE id = $1",
        request_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Apakah akun dipulihkan (permintaan `executed`) sejak `since` (syarat saksi, KEPUTUSAN-905).
pub(super) async fn executed_since(
    conn: &mut PgConnection,
    account_id: Uuid,
    since: OffsetDateTime,
) -> Result<bool, RepoError> {
    let n = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM app.corporate_access_recovery_request_status_event e \
           JOIN app.corporate_access_recovery_request r ON r.id = e.request_id \
          WHERE r.hr_account_id = $1 AND e.to_status = 'executed' AND e.created_at >= $2",
        account_id,
        since,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(n > 0)
}

/// Baris jawaban rekan baru.
pub(super) struct NewPeerResponse<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) request_id: Uuid,
    pub(super) requester_account_id: Uuid,
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_member_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) response: &'a str,
}

/// Menyimpan jawaban rekan. Jawaban kedua rekan yang sama = [`RepoError::PeerAlreadyResponded`].
pub(super) async fn insert_peer_response(
    conn: &mut PgConnection,
    p: &NewPeerResponse<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_peer_response \
             (id, created_at, request_id, requester_account_id, hr_account_id, corporate_member_id, \
              corporate_client_id, response) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        p.id,
        p.created_at,
        p.request_id,
        p.requester_account_id,
        p.hr_account_id,
        p.corporate_member_id,
        p.corporate_client_id,
        p.response,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}
