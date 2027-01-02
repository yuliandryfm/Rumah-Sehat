//! Query sqlx atas tabel klaim refund milik modul `payment` (DD A14.6-A14.8): `claim` (T), `claim_status_event` (R),
//! `claim_state` (P); dan pemeriksaan dana pesanan (`payment_capture`, `refund`). Tabel T dan R hanya `INSERT` (ADR-004,
//! ADR-008); status lewat [`ClaimStatusStore`] yang dijalankan pustaka `status-flow`. Semua waktu diisi pemanggil dari
//! `Clock` (KEPUTUSAN-131). Pesan galat database tidak dibawa (dapat memuat isi baris, TD-03).

use super::claim_domain::{Actor, ClaimStatus};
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

/// Dana pesanan `order_id` sudah diterima (ada tangkapan dana pesanan).
pub(super) async fn order_paid(conn: &mut PgConnection, order_id: Uuid) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.payment_capture WHERE patient_order_id = $1) AS "e!""#,
        order_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Pesanan `order_id` sudah punya refund atas pembayaran pesanan (satu refund per pesanan, AB-36,
/// `uq_refund_patient_order_id` parsial: RF-12/RF-13/RF-14 bukan refund atas pembayaran pesanan).
pub(super) async fn order_refunded(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.refund
                           WHERE patient_order_id = $1 AND refund_case NOT IN ('rf_12', 'rf_13', 'rf_14')) AS "e!""#,
        order_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Klaim pesanan `order_id` milik pasien `patient_id` (paling banyak satu, apa pun statusnya, KEPUTUSAN-50).
pub(super) async fn claim_of_order(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.claim WHERE patient_order_id = $1 AND patient_id = $2",
        order_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

pub(super) struct NewClaim<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) patient_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) claim_case: &'a str,
    pub(super) description_enc: &'a [u8],
    pub(super) data_key_id: Uuid,
    /// Batas keputusan PB-05, dihitung sekali saat pengajuan (KEPUTUSAN-3972).
    pub(super) decision_due_at: OffsetDateTime,
}

/// Menyisipkan klaim. Pesanan yang sudah punya klaim tidak menggagalkan transaksi (`ON CONFLICT ... DO NOTHING` atas
/// `uq_claim_patient_order_id`): `false` = sudah diklaim (pengajuan bersamaan, KU-05).
pub(super) async fn insert_claim(
    conn: &mut PgConnection,
    c: &NewClaim<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.claim \
             (id, created_at, created_by, patient_id, patient_order_id, claim_case, description_enc, data_key_id, \
              decision_due_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
         ON CONFLICT ON CONSTRAINT uq_claim_patient_order_id DO NOTHING",
        c.id,
        c.created_at,
        c.created_by,
        c.patient_id,
        c.patient_order_id,
        c.claim_case,
        c.description_enc,
        c.data_key_id,
        c.decision_due_at,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Klaim beserta status terkininya (tanpa alasan terenkripsi).
pub(super) struct ClaimHeader {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) claim_case: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) data_key_id: Uuid,
    /// Batas keputusan PB-05 yang disimpan saat pengajuan.
    pub(super) decision_due_at: OffsetDateTime,
    pub(super) status: String,
    /// Waktu masuk ke status terkini.
    pub(super) status_since: OffsetDateTime,
}

/// Klaim milik pasien `patient_id`. ID yang tidak ada dan milik pasien lain memakai query yang sama dan menghasilkan
/// `None` yang tidak dapat dibedakan (KU-03).
pub(super) async fn owned_claim(
    pool: &PgPool,
    claim_id: Uuid,
    patient_id: Uuid,
) -> Result<Option<ClaimHeader>, RepoError> {
    sqlx::query_as!(
        ClaimHeader,
        "SELECT c.id, c.patient_order_id, c.claim_case, c.created_at, c.data_key_id, c.decision_due_at, \
                s.status, s.updated_at AS status_since \
           FROM app.claim c JOIN app.claim_state s ON s.claim_id = c.id \
          WHERE c.id = $1 AND c.patient_id = $2",
        claim_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Klaim milik pasien, terbaru lebih dulu, setelah `after` (ID klaim terakhir halaman sebelumnya). Cursor yang bukan
/// klaim milik pasien yang sama menghasilkan halaman kosong.
pub(super) async fn owned_claims(
    pool: &PgPool,
    patient_id: Uuid,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<ClaimHeader>, RepoError> {
    sqlx::query_as!(
        ClaimHeader,
        "SELECT c.id, c.patient_order_id, c.claim_case, c.created_at, c.data_key_id, c.decision_due_at, \
                s.status, s.updated_at AS status_since \
           FROM app.claim c JOIN app.claim_state s ON s.claim_id = c.id \
          WHERE c.patient_id = $1 \
            AND ($2::uuid IS NULL OR (c.created_at, c.id) < \
                 (SELECT p.created_at, p.id FROM app.claim p WHERE p.id = $2 AND p.patient_id = $1)) \
          ORDER BY c.created_at DESC, c.id DESC \
          LIMIT $3",
        patient_id,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pesanan klaim tanpa batas kepemilikan: hanya untuk mencatat penolakan atas klaim milik pasien lain (E-05 hasil
/// gagal, KU-03); hasilnya tidak pernah dikirim ke pemanggil.
pub(super) async fn claim_order(pool: &PgPool, claim_id: Uuid) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT patient_order_id FROM app.claim WHERE id = $1",
        claim_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Alasan klaim terenkripsi.
pub(super) async fn description(pool: &PgPool, claim_id: Uuid) -> Result<Vec<u8>, RepoError> {
    sqlx::query_scalar!(
        "SELECT description_enc FROM app.claim WHERE id = $1",
        claim_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Klaim untuk keputusan admin (US-807 AC3-AC5): kepala klaim, status terkini, dan tanda eskalasi.
pub(super) struct DecisionRow {
    pub(super) id: Uuid,
    pub(super) patient_id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) claim_case: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) data_key_id: Uuid,
    pub(super) decision_due_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) status_since: OffsetDateTime,
    /// Sudah ditandai job eskalasi (A14.10).
    pub(super) escalated_at: Option<OffsetDateTime>,
}

/// Klaim `claim_id` untuk keputusan admin, tanpa kunci (pemeriksaan awal dan detail Back Office).
pub(super) async fn claim_for_decision(
    pool: &PgPool,
    claim_id: Uuid,
) -> Result<Option<DecisionRow>, RepoError> {
    sqlx::query_as!(
        DecisionRow,
        r#"SELECT c.id, c.patient_id, c.patient_order_id, c.claim_case, c.created_at, c.data_key_id,
                  c.decision_due_at, s.status, s.version, s.updated_at AS status_since,
                  e.created_at AS "escalated_at?"
             FROM app.claim c
             JOIN app.claim_state s ON s.claim_id = c.id
             LEFT JOIN app.claim_escalation e ON e.claim_id = c.id
            WHERE c.id = $1"#,
        claim_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Seperti [`claim_for_decision`] di transaksi keputusan, dengan proyeksi klaim dikunci `FOR UPDATE`: keputusan lain dan
/// job eskalasi atas klaim yang sama menunggu transaksi ini (satu keputusan per klaim, AB-36).
pub(super) async fn lock_claim_for_decision(
    conn: &mut PgConnection,
    claim_id: Uuid,
) -> Result<Option<DecisionRow>, RepoError> {
    sqlx::query_as!(
        DecisionRow,
        r#"SELECT c.id, c.patient_id, c.patient_order_id, c.claim_case, c.created_at, c.data_key_id,
                  c.decision_due_at, s.status, s.version, s.updated_at AS status_since,
                  e.created_at AS "escalated_at?"
             FROM app.claim c
             JOIN app.claim_state s ON s.claim_id = c.id
             LEFT JOIN app.claim_escalation e ON e.claim_id = c.id
            WHERE c.id = $1
              FOR UPDATE OF s"#,
        claim_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Antrean klaim Back Office (US-807 AC3-AC5, wireframe C03): klaim berstatus `status`, urut batas keputusan terdekat
/// lalu ID, sesudah klaim `after` (cursor = ID klaim terakhir halaman sebelumnya; posisinya `(decision_due_at, id)`
/// tidak berubah, jadi klaim kursor yang diputuskan admin lain di antara dua halaman tetap menjadi acuan; ID yang bukan
/// klaim = halaman kosong). `escalated` = hanya yang tereskalasi (`true`) atau belum (`false`) pada jam `now`.
pub(super) async fn admin_claims(
    pool: &PgPool,
    status: &str,
    escalated: Option<bool>,
    now: OffsetDateTime,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<DecisionRow>, RepoError> {
    sqlx::query_as!(
        DecisionRow,
        r#"SELECT c.id, c.patient_id, c.patient_order_id, c.claim_case, c.created_at, c.data_key_id,
                  c.decision_due_at, s.status, s.version, s.updated_at AS status_since,
                  e.created_at AS "escalated_at?"
             FROM app.claim c
             JOIN app.claim_state s ON s.claim_id = c.id
             LEFT JOIN app.claim_escalation e ON e.claim_id = c.id
            WHERE s.status = $1
              AND ($2::boolean IS NULL OR $2 = (e.claim_id IS NOT NULL OR c.decision_due_at < $3))
              AND ($4::uuid IS NULL OR (c.decision_due_at, c.id) >
                   (SELECT p.decision_due_at, p.id FROM app.claim p WHERE p.id = $4))
            ORDER BY c.decision_due_at, c.id
            LIMIT $5"#,
        status,
        escalated,
        now,
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Penolakan klaim (kode alasan dan keterangan terenkripsi DEK wadah klaim yang sama, FK komposit A14.7).
pub(super) struct RejectionRow {
    pub(super) reason_code: Option<String>,
    pub(super) note_enc: Option<Vec<u8>>,
}

/// Riwayat penolakan klaim `claim_id` (paling banyak satu: keputusan final di versi 2).
pub(super) async fn rejection(
    pool: &PgPool,
    claim_id: Uuid,
) -> Result<Option<RejectionRow>, RepoError> {
    sqlx::query_as!(
        RejectionRow,
        "SELECT reason_code, note_enc FROM app.claim_status_event \
          WHERE claim_id = $1 AND to_status = 'rejected'",
        claim_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Pelaku dan waktu keputusan klaim (versi 2), bila sudah diputuskan.
pub(super) struct DecisionEventRow {
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) created_at: OffsetDateTime,
}

/// Keputusan klaim `claim_id` (Disetujui atau Ditolak), bila ada.
pub(super) async fn decision_event(
    pool: &PgPool,
    claim_id: Uuid,
) -> Result<Option<DecisionEventRow>, RepoError> {
    sqlx::query_as!(
        DecisionEventRow,
        "SELECT actor_account_id, created_at FROM app.claim_status_event \
          WHERE claim_id = $1 AND to_status IN ('approved', 'rejected')",
        claim_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Klaim Diajukan yang batas keputusannya sudah lewat pada `now` tanpa tanda eskalasi (job AB-33), batas terlama dulu.
pub(super) async fn overdue_unescalated(
    pool: &PgPool,
    now: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT c.id FROM app.claim c \
           JOIN app.claim_state s ON s.claim_id = c.id \
          WHERE c.decision_due_at < $1 AND s.status = 'submitted' \
            AND NOT EXISTS (SELECT 1 FROM app.claim_escalation e WHERE e.claim_id = c.id) \
          ORDER BY c.decision_due_at, c.id \
          LIMIT $2",
        now,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Menandai klaim `claim_id` tereskalasi (A14.10) di transaksi pemanggil. `false` = sudah ditandai (job lain lebih dulu).
pub(super) async fn insert_escalation(
    conn: &mut PgConnection,
    id: Uuid,
    claim_id: Uuid,
    at: OffsetDateTime,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.claim_escalation (id, created_at, claim_id) VALUES ($1, $2, $3) \
         ON CONFLICT ON CONSTRAINT uq_claim_escalation_claim_id DO NOTHING",
        id,
        at,
        claim_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Satu foto bukti klaim (A14.9), tanpa rujukan berkas.
pub(super) struct EvidenceRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

/// Foto bukti klaim `claim_id`, urut waktu unggah lalu ID.
pub(super) async fn evidence_of(
    pool: &PgPool,
    claim_id: Uuid,
) -> Result<Vec<EvidenceRow>, RepoError> {
    sqlx::query_as!(
        EvidenceRow,
        "SELECT id, created_at FROM app.claim_evidence WHERE claim_id = $1 ORDER BY created_at, id",
        claim_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jumlah foto bukti klaim `claim_id` di transaksi pemanggil (proyeksi klaim sudah dikunci).
pub(super) async fn evidence_count(
    conn: &mut PgConnection,
    claim_id: Uuid,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.claim_evidence WHERE claim_id = $1"#,
        claim_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Berkas foto bukti `evidence_id` bila milik klaim `claim_id`; bukti klaim lain = `None` (sama dengan tidak ada).
pub(super) async fn evidence_file(
    pool: &PgPool,
    claim_id: Uuid,
    evidence_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT file_id FROM app.claim_evidence WHERE id = $1 AND claim_id = $2",
        evidence_id,
        claim_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Mencatat satu foto bukti (A14.9) di transaksi pemanggil.
pub(super) async fn insert_evidence(
    conn: &mut PgConnection,
    id: Uuid,
    at: OffsetDateTime,
    created_by: Uuid,
    claim_id: Uuid,
    file_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.claim_evidence (id, created_at, created_by, claim_id, file_id) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        at,
        created_by,
        claim_id,
        file_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Keterangan satu event status yang akan ditulis.
pub(super) struct EventDetails {
    pub(super) event_id: Uuid,
    pub(super) actor: Actor,
    pub(super) actor_account_id: Uuid,
    pub(super) correlation_id: CorrelationId,
    /// Waktu dari `Clock` untuk `created_at` event dan `updated_at` proyeksi.
    pub(super) at: OffsetDateTime,
    /// Kode alasan penolakan (A6.7 konteks `claim_rejection`); `None` selain penolakan.
    pub(super) reason_code: Option<String>,
    /// Keterangan penolakan terenkripsi DEK wadah klaim beserta ID DEK-nya (DD A14.7); `None` selain penolakan.
    pub(super) note: Option<(Vec<u8>, Uuid)>,
}

/// [`StatusStore`] satu klaim di transaksi pemanggil (jalur tulis ADR-008 butir 2).
pub(super) struct ClaimStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) claim_id: Uuid,
    pub(super) details: EventDetails,
}

impl StatusStore<ClaimStatus> for ClaimStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<ClaimStatus>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.claim_state WHERE claim_id = $1",
            self.claim_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: ClaimStatus::parse(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<ClaimStatus>) -> Result<Appended, RepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan (tanpa galat yang membatalkan transaksi).
        let n = sqlx::query!(
            "INSERT INTO app.claim_status_event \
                 (id, claim_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id, \
                  created_at, reason_code, note_enc, note_data_key_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12) \
             ON CONFLICT ON CONSTRAINT uq_claim_status_event_claim_id_version DO NOTHING",
            self.details.event_id,
            self.claim_id,
            step.version,
            step.from.map(ClaimStatus::as_str),
            step.to.as_str(),
            self.details.actor.actor_type(),
            self.details.actor_account_id,
            self.details.correlation_id.as_uuid(),
            self.details.at,
            self.details.reason_code.as_deref(),
            self.details.note.as_ref().map(|(enc, _)| enc.as_slice()),
            self.details.note.as_ref().map(|(_, key)| *key),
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

    async fn project(&mut self, step: Step<ClaimStatus>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.claim_state (claim_id, status, version, updated_at) VALUES ($1, $2, 1, $3)",
                self.claim_id,
                step.to.as_str(),
                self.details.at,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.claim_state SET status = $2, version = $3, updated_at = $4 \
                  WHERE claim_id = $1 AND version = $3 - 1",
                self.claim_id,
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
