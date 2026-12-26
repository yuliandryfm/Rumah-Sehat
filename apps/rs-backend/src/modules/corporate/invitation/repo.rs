//! SQL undangan peserta korporat (US-1908). Tabel T/R hanya `INSERT` (ADR-004); status dan proyeksi hanya lewat
//! [`InvitationStatusStore`] (jalur tulis status `status_flow`, ADR-008). Setiap pembacaan untuk HR dibatasi
//! `corporate_client_id` dari sesi (ADR-028 butir 1). Email peserta dibaca dari snapshot pesanan (US-1906 AC2) saat
//! dibutuhkan dan tidak pernah ditulis ke log.

use super::domain::{ActorKind, InvitationStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Ruang nama kunci advisory transaksi batas laju kirim ulang per perusahaan (modul korporat 19, kunci 02; pola
/// `EXECUTE_LIMIT_LOCK_NAMESPACE` 1901).
const RESEND_LOCK_NAMESPACE: i32 = 1902;

/// Galat penyimpanan (tanpa teks pustaka: pesan sqlx dapat memuat isi baris).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RepoError {
    /// Database tidak tersedia atau galat lain.
    Database,
    /// Baris yang wajib ada tidak ada atau milik perusahaan lain.
    NotFound,
    /// Nilai tersimpan di luar daftar.
    Corrupt,
    /// Pelanggaran unik (kode `23505`) dengan nama constraint.
    Unique(Option<&'static str>),
}

impl std::fmt::Display for RepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Database => "database",
            Self::NotFound => "not_found",
            Self::Corrupt => "corrupt",
            Self::Unique(_) => "unique_violation",
        })
    }
}

/// Constraint unik yang dipetakan pemanggil.
pub(super) const UQ_LIVE: &str = "uqp_corp_inv_state_live";
pub(super) const UQ_ACCEPTED: &str = "uqp_corp_inv_state_accepted";
pub(super) const UQ_RESPONSE: &str = "uq_corp_inv_response_invitation_id";

fn map_db(e: sqlx::Error) -> RepoError {
    if let sqlx::Error::Database(d) = &e
        && d.code().as_deref() == Some("23505")
    {
        let name = d.constraint().and_then(|c| {
            [UQ_LIVE, UQ_ACCEPTED, UQ_RESPONSE]
                .into_iter()
                .find(|k| *k == c)
        });
        return RepoError::Unique(name);
    }
    RepoError::Database
}

// ------------------------------------------------------------------ pembacaan HR

/// Undangan terbaru satu peserta pesanan.
pub(super) struct LatestRow {
    pub(super) corporate_participant_id: Uuid,
    pub(super) status: String,
    pub(super) expires_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
}

/// Undangan terbaru per peserta `participant_ids` di pesanan `order_id` milik `client_id`.
pub(super) async fn latest_for_participants(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
    participant_ids: &[Uuid],
) -> Result<Vec<LatestRow>, RepoError> {
    sqlx::query_as!(
        LatestRow,
        r#"SELECT DISTINCT ON (i.corporate_participant_id)
                  i.corporate_participant_id, s.status, i.expires_at, i.created_at
           FROM app.corporate_invitation i
           JOIN app.corporate_invitation_state s
             ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2
             AND i.corporate_participant_id = ANY($3)
           ORDER BY i.corporate_participant_id, i.created_at DESC, i.id DESC"#,
        order_id,
        client_id,
        participant_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Status pesanan `order_id` milik `client_id` (`None` = tidak ada atau milik perusahaan lain).
pub(super) async fn order_status(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = $1 AND corporate_client_id = $2",
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Status pesanan di transaksi pemanggil, dikunci `FOR SHARE` (perubahan status pesanan menunggu transaksi ini).
pub(super) async fn order_status_for_share(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = $1 AND corporate_client_id = $2 \
         FOR SHARE",
        order_id,
        client_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Pemilik pesanan (`None` = tidak ada).
pub(super) async fn order_owner(pool: &PgPool, order_id: Uuid) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.corporate_order WHERE id = $1",
        order_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

// ------------------------------------------------------------------ kirim ulang

/// Kunci advisory transaksi batas laju kirim ulang perusahaan `client_id`: dua kiriman ulang serentak perusahaan yang
/// sama berurutan, sehingga hitungan dan sisipan tidak dapat melewati batas.
pub(super) async fn lock_company_resends(
    conn: &mut PgConnection,
    client_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query_scalar!(
        r#"SELECT 1::int4 AS "locked!" FROM pg_advisory_xact_lock($1::int4, hashtext($2::text))"#,
        RESEND_LOCK_NAMESPACE,
        client_id.hyphenated().to_string(),
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Jumlah kiriman ulang HR sejak `since`: `(peserta pesanan ini, seluruh perusahaan)`.
pub(super) async fn count_resends(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
    since: OffsetDateTime,
) -> Result<(i64, i64), RepoError> {
    let row = sqlx::query!(
        r#"SELECT count(*) FILTER (WHERE corporate_order_id = $2 AND corporate_participant_id = $3) AS "participant!",
                  count(*) AS "company!"
           FROM app.corporate_invitation
           WHERE corporate_client_id = $1 AND created_by IS NOT NULL AND created_at > $4"#,
        client_id,
        order_id,
        participant_id,
        since,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok((row.participant, row.company))
}

/// Peserta beku pesanan: `Some(email)` bila baris snapshot ada dan masih terdaftar (email `None` = tanpa email).
/// Baris yang sudah dihapus atau dianonimkan (`deleted_at` atau `anonymized_at` terisi) = `None`, sama dengan baris yang
/// tidak ada (TD-2120, KEPUTUSAN-3106): kirim ulang ke peserta itu tidak pernah dibuat.
pub(super) async fn snapshot_email(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<Option<String>>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.corporate_order_participant \
         WHERE corporate_order_id = $1 AND corporate_client_id = $2 AND corporate_participant_id = $3 \
           AND deleted_at IS NULL AND anonymized_at IS NULL",
        order_id,
        client_id,
        participant_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Undangan terbuka (queued, sent, send_failed) satu peserta pesanan, dikunci `FOR UPDATE` lewat proyeksinya.
pub(super) async fn open_invitations_for_update(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT corporate_invitation_id FROM app.corporate_invitation_state \
         WHERE corporate_order_id = $1 AND corporate_client_id = $2 AND corporate_participant_id = $3 \
           AND status IN ('queued','sent','send_failed') \
         ORDER BY corporate_invitation_id FOR UPDATE",
        order_id,
        client_id,
        participant_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Status undangan terbaru satu peserta pesanan di transaksi pemanggil (sesudah kunci).
pub(super) async fn latest_status(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
    participant_id: Uuid,
) -> Result<Option<(String, OffsetDateTime)>, RepoError> {
    let row = sqlx::query!(
        r#"SELECT s.status, i.expires_at
           FROM app.corporate_invitation i
           JOIN app.corporate_invitation_state s
             ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE i.corporate_order_id = $1 AND i.corporate_client_id = $2 AND i.corporate_participant_id = $3
           ORDER BY i.created_at DESC, i.id DESC
           LIMIT 1"#,
        order_id,
        client_id,
        participant_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| (r.status, r.expires_at)))
}

/// Undangan baru (baris `corporate_invitation`).
pub(super) struct NewInvitation {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    /// `None` = sistem (pengiriman awal); akun HR untuk kirim ulang.
    pub(super) created_by: Option<Uuid>,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn insert_invitation(
    conn: &mut PgConnection,
    n: &NewInvitation,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_invitation \
             (id, created_at, created_by, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        n.id,
        n.created_at,
        n.created_by,
        n.corporate_client_id,
        n.corporate_order_id,
        n.corporate_participant_id,
        n.expires_at,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

// ------------------------------------------------------------------ jalur tulis status

/// Penyimpanan riwayat dan proyeksi satu undangan di transaksi pemanggil (ADR-008 butir 2-3).
pub(super) struct InvitationStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) invitation_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) event_id: Uuid,
    pub(super) actor: ActorKind,
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<InvitationStatus> for InvitationStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<InvitationStatus>>, RepoError> {
        // Undangan wajib ada dan milik perusahaan yang diminta: selain itu NotFound, bukan "belum berstatus".
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.corporate_invitation i
               LEFT JOIN app.corporate_invitation_state s
                 ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
               WHERE i.id = $1 AND i.corporate_client_id = $2"#,
            self.invitation_id,
            self.corporate_client_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?
        .ok_or(RepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: InvitationStatus::parse(&status).ok_or(RepoError::Corrupt)?,
                version,
            })),
            _ => Err(RepoError::Corrupt),
        }
    }

    async fn append(&mut self, step: Step<InvitationStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan; status-flow mengevaluasi ulang.
        let n = sqlx::query!(
            "INSERT INTO app.corporate_invitation_status_event \
                 (id, corporate_invitation_id, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, correlation_id) \
             SELECT $1, i.id, $3, $4, $5, $6, $7, $8, $9 FROM app.corporate_invitation i \
             WHERE i.id = $2 AND i.corporate_client_id = $10 \
             ON CONFLICT ON CONSTRAINT uq_corp_inv_status_event_invitation_id_version DO NOTHING",
            self.event_id,
            self.invitation_id,
            step.version,
            step.from.map(InvitationStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            self.actor.as_str(),
            self.actor_account_id,
            self.correlation_id.as_uuid(),
            self.corporate_client_id,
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

    async fn project(&mut self, step: Step<InvitationStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.corporate_invitation_state \
                     (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, \
                      corporate_participant_id) \
                 SELECT i.id, $2, 1, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id \
                 FROM app.corporate_invitation i WHERE i.id = $1 AND i.corporate_client_id = $3",
                self.invitation_id,
                step.to.as_str(),
                self.corporate_client_id,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.corporate_invitation_state SET status = $3, version = $4, updated_at = now() \
                 WHERE corporate_invitation_id = $1 AND corporate_client_id = $2 AND version = $4 - 1",
                self.invitation_id,
                self.corporate_client_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}

// ------------------------------------------------------------------ dispatcher

/// Peserta yang belum diundang.
pub(super) struct DispatchRow {
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
}

/// Paling banyak `limit` peserta beku pesanan berstatus `statuses` yang beremail, masih terdaftar (baris snapshot belum
/// dihapus atau dianonimkan, TD-2120), dan belum punya undangan selain yang dibatalkan (dispatcher; lintas perusahaan,
/// tanpa sesi HR).
pub(super) async fn dispatch_candidates(
    pool: &PgPool,
    statuses: &[String],
    limit: i64,
) -> Result<Vec<DispatchRow>, RepoError> {
    sqlx::query_as!(
        DispatchRow,
        "SELECT p.corporate_order_id, p.corporate_client_id, p.corporate_participant_id \
         FROM app.corporate_order_state o \
         JOIN app.corporate_order_participant p \
           ON p.corporate_order_id = o.corporate_order_id AND p.corporate_client_id = o.corporate_client_id \
         WHERE o.status = ANY($1) AND p.email IS NOT NULL \
           AND p.deleted_at IS NULL AND p.anonymized_at IS NULL \
           AND NOT EXISTS ( \
             SELECT 1 FROM app.corporate_invitation_state s \
              WHERE s.corporate_order_id = p.corporate_order_id \
                AND s.corporate_participant_id = p.corporate_participant_id \
                AND s.corporate_client_id = p.corporate_client_id \
                AND s.status <> 'cancelled') \
         ORDER BY p.corporate_order_id, p.corporate_participant_id \
         LIMIT $2",
        statuses,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

// ------------------------------------------------------------------ pekerja email

/// Fakta satu undangan untuk pekerja email.
pub(super) struct SendFacts {
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) status: String,
    pub(super) expires_at: OffsetDateTime,
    pub(super) email: Option<String>,
    /// Baris snapshot peserta sudah dihapus atau dianonimkan (TD-2120): tidak dikirim.
    pub(super) participant_removed: bool,
    pub(super) order_status: String,
}

pub(super) async fn send_facts(
    pool: &PgPool,
    invitation_id: Uuid,
) -> Result<Option<SendFacts>, RepoError> {
    sqlx::query_as!(
        SendFacts,
        r#"SELECT i.corporate_client_id, i.corporate_participant_id, s.status, i.expires_at, p.email,
                  (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS "participant_removed!",
                  o.status AS order_status
           FROM app.corporate_invitation i
           JOIN app.corporate_invitation_state s
             ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_participant p
             ON p.corporate_order_id = i.corporate_order_id AND p.corporate_participant_id = i.corporate_participant_id
            AND p.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state o
             ON o.corporate_order_id = i.corporate_order_id AND o.corporate_client_id = i.corporate_client_id
           WHERE i.id = $1"#,
        invitation_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Hash token baru untuk undangan `invitation_id`.
pub(super) async fn insert_token(
    conn: &mut PgConnection,
    id: Uuid,
    invitation_id: Uuid,
    client_id: Uuid,
    token_hash: &[u8],
    created_at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.corporate_invitation_token (id, created_at, corporate_invitation_id, corporate_client_id, token_hash) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_at,
        invitation_id,
        client_id,
        token_hash,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

// ------------------------------------------------------------------ peserta (realm pasien)

/// Fakta undangan dari hash token, untuk pratinjau dan jawaban peserta. Nama perusahaan dan layanan hanya dipakai
/// setelah semua syarat lolos (AC5). Baris snapshot peserta yang dihapus atau dianonimkan tetap dibaca (penanda
/// `participant_removed`) supaya penolakannya tercatat dengan alasan sendiri di log, tetapi jawabannya `3136` yang sama
/// dengan token tidak dikenal (TD-2182).
pub(super) struct TokenFacts {
    pub(super) invitation_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_participant_id: Uuid,
    pub(super) status: String,
    pub(super) expires_at: OffsetDateTime,
    pub(super) email: Option<String>,
    /// Baris snapshot peserta sudah dihapus atau dianonimkan (TD-2182, KEPUTUSAN-3263): tautan tidak berlaku lagi.
    pub(super) participant_removed: bool,
    pub(super) order_status: String,
    pub(super) company_name: String,
    pub(super) service_name: Option<String>,
}

pub(super) async fn token_facts(
    conn: &mut PgConnection,
    token_hash: &[u8],
) -> Result<Option<TokenFacts>, RepoError> {
    sqlx::query_as!(
        TokenFacts,
        r#"SELECT i.id AS invitation_id, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id,
                  s.status, i.expires_at, p.email,
                  (p.deleted_at IS NOT NULL OR p.anonymized_at IS NOT NULL) AS "participant_removed!",
                  o.status AS order_status, c.legal_name AS company_name,
                  l.service_name AS "service_name?"
           FROM app.corporate_invitation_token t
           JOIN app.corporate_invitation i
             ON i.id = t.corporate_invitation_id AND i.corporate_client_id = t.corporate_client_id
           JOIN app.corporate_invitation_state s
             ON s.corporate_invitation_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_participant p
             ON p.corporate_order_id = i.corporate_order_id AND p.corporate_participant_id = i.corporate_participant_id
            AND p.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_state o
             ON o.corporate_order_id = i.corporate_order_id AND o.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_client c ON c.id = i.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = i.corporate_order_id
           WHERE t.token_hash = $1"#,
        token_hash,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Jawaban peserta baru.
pub(super) struct NewResponse {
    pub(super) id: Uuid,
    pub(super) invitation_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) decision: InvitationStatus,
    pub(super) account_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
}

pub(super) async fn insert_response(
    conn: &mut PgConnection,
    r: &NewResponse,
) -> Result<(), RepoError> {
    let decision = match r.decision {
        InvitationStatus::Accepted => "accepted",
        InvitationStatus::Declined => "declined",
        _ => return Err(RepoError::Corrupt),
    };
    sqlx::query!(
        "INSERT INTO app.corporate_invitation_response \
             (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        r.id,
        r.invitation_id,
        r.corporate_client_id,
        decision,
        r.account_id,
        r.care_recipient_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}
