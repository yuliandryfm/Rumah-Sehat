//! SQL tindak lanjut Keuangan atas refund pasien dan kewajiban rekanan (TD-1942; US-808 AC2, AC4, AC5; DD A14.1-A14.4,
//! A14.11-A14.13). Tabel T dan R hanya `INSERT` (ADR-004); proyeksi lewat `status_flow`. Jalur tulis status refund
//! memakai [`RefundStatusStore`] modul mesin refund; yang ditambahkan di sini hanya baris riwayat bersama rujukan bukti
//! transfer manual (`refund_status_event.evidence_reference`, migrasi 20261225800000) dan jalur tulis status kewajiban
//! rekanan `open -> settled` dengan rujukan bukti (US-808 AC5).

use super::refund_domain::RefundStatus;
use super::refund_repo::{RefundRepoError, RefundStatusStore};
use foundation::{CorrelationId, Uuid};
use sqlx::PgConnection;
use status_flow::{Appended, Current, StatusStore, Step, TransitionRules};
use time::OffsetDateTime;

/// Penjaga DB: refund yang pernah dikirim ke penyedia tidak dapat dicatat sebagai transfer manual.
pub(super) const MANUAL_TRANSFER_UNDISPATCHED: &str =
    "ck_refund_status_event_manual_transfer_undispatched";

/// Satu refund di antrean tindak lanjut Keuangan ("Gagal" atau "Perlu dicek").
#[derive(Debug, Clone)]
pub(super) struct ActionRow {
    pub(super) refund_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) refund_case: String,
    pub(super) amount_idr: i64,
    pub(super) patient_order_id: Uuid,
    pub(super) status: String,
    pub(super) status_changed_at: OffsetDateTime,
    pub(super) reason_code: Option<String>,
    pub(super) gateway_provider: String,
    pub(super) gateway_order_ref: String,
    pub(super) gateway_transaction_ref: Option<String>,
    pub(super) payment_method_code: String,
    pub(super) dispatched: bool,
    pub(super) obligation_id: Option<Uuid>,
    pub(super) obligation_amount_idr: Option<i64>,
    pub(super) obligation_status: Option<String>,
}

/// Refund "Gagal" atau "Perlu dicek" (`status` `None` = keduanya), paling lama dibuat dulu (`created_at, id`), sesudah
/// posisi `after` bila ada, paling banyak `limit` baris.
pub(super) async fn action_page(
    conn: &mut PgConnection,
    status: Option<&str>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<ActionRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        ActionRow,
        r#"SELECT r.id AS refund_id, r.created_at, r.refund_case, r.amount_idr, r.patient_order_id,
                  s.status, s.updated_at AS status_changed_at, e.reason_code,
                  a.gateway_provider, a.gateway_order_ref, a.payment_method_code, p.gateway_transaction_ref,
                  EXISTS (SELECT 1 FROM app.refund_execution_attempt x
                           WHERE x.refund_id = r.id AND x.phase = 'dispatch') AS "dispatched!",
                  o.id AS "obligation_id?", o.amount_idr AS "obligation_amount_idr?",
                  os.status AS "obligation_status?"
             FROM app.refund_state s
             JOIN app.refund r ON r.id = s.refund_id
             JOIN app.refund_status_event e ON e.refund_id = s.refund_id AND e.version = s.version
             JOIN app.payment_attempt a ON a.id = r.payment_attempt_id
             JOIN app.payment_receipt p ON p.id = r.payment_receipt_id
             LEFT JOIN app.partner_obligation o
               ON o.refund_id = r.id AND o.reverses_partner_obligation_id IS NULL
              AND NOT EXISTS (SELECT 1 FROM app.partner_obligation v WHERE v.reverses_partner_obligation_id = o.id)
             LEFT JOIN app.partner_obligation_state os ON os.partner_obligation_id = o.id
            WHERE s.status IN ('failed', 'needs_review')
              AND ($1::text IS NULL OR s.status = $1)
              AND ($2::timestamptz IS NULL OR (r.created_at, r.id) > ($2, $3::uuid))
            ORDER BY r.created_at, r.id
            LIMIT $4"#,
        status,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
}

/// Status refund terkini beserta baris riwayat terakhirnya.
#[derive(Debug, Clone)]
pub(super) struct RefundNow {
    pub(super) status: String,
    pub(super) updated_at: OffsetDateTime,
    pub(super) reason_code: Option<String>,
    pub(super) evidence_reference: Option<String>,
    pub(super) amount_idr: i64,
    pub(super) patient_order_id: Uuid,
    pub(super) dispatched: bool,
}

/// Status refund `refund_id` terkini; `lock` = proyeksi dikunci `FOR UPDATE` (transaksi pemanggil). `None` bila
/// refund tidak ada atau belum punya status.
pub(super) async fn refund_now(
    conn: &mut PgConnection,
    refund_id: Uuid,
    lock: bool,
) -> Result<Option<RefundNow>, sqlx::Error> {
    if lock {
        sqlx::query_scalar!(
            "SELECT refund_id FROM app.refund_state WHERE refund_id = $1 FOR UPDATE",
            refund_id,
        )
        .fetch_optional(&mut *conn)
        .await?;
    }
    sqlx::query_as!(
        RefundNow,
        r#"SELECT s.status, s.updated_at, e.reason_code, e.evidence_reference, r.amount_idr,
                  r.patient_order_id,
                  EXISTS (SELECT 1 FROM app.refund_execution_attempt x
                           WHERE x.refund_id = r.id AND x.phase = 'dispatch') AS "dispatched!"
             FROM app.refund_state s
             JOIN app.refund r ON r.id = s.refund_id
             JOIN app.refund_status_event e ON e.refund_id = s.refund_id AND e.version = s.version
            WHERE s.refund_id = $1"#,
        refund_id,
    )
    .fetch_optional(conn)
    .await
}

/// Jalur tulis status refund yang menyertakan rujukan bukti transfer manual di baris riwayat (Keuangan, alasan
/// `finance_manual_transfer`). Membaca dan memproyeksikan lewat [`RefundStatusStore`]; hanya `append` yang berbeda.
pub(super) struct ManualTransferStore<'c, 'e> {
    pub(super) inner: RefundStatusStore<'c>,
    pub(super) finance_account_id: Uuid,
    pub(super) evidence_reference: &'e str,
}

/// Galat jalur tulis transfer manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ManualStoreError {
    /// Galat jalur tulis status refund.
    Repo(RefundRepoError),
    /// Penjaga DB: refund pernah dikirim ke penyedia.
    SentToProvider,
}

impl StatusStore<RefundStatus> for ManualTransferStore<'_, '_> {
    type Error = ManualStoreError;

    async fn current(&mut self) -> Result<Option<Current<RefundStatus>>, ManualStoreError> {
        self.inner.current().await.map_err(ManualStoreError::Repo)
    }

    async fn append(&mut self, step: Step<RefundStatus>) -> Result<Appended, ManualStoreError> {
        let n = sqlx::query!(
            "INSERT INTO app.refund_status_event \
                 (id, refund_id, version, from_status, to_status, reason_code, evidence_reference, actor_type, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'rs_admin', $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_refund_status_event_refund_id_version DO NOTHING",
            foundation::new_id(),
            self.inner.refund_id,
            step.version,
            step.from.map(RefundStatus::as_str),
            step.to.as_str(),
            self.inner.reason_code,
            self.evidence_reference,
            self.finance_account_id,
            self.inner.correlation_id.as_uuid(),
        )
        .execute(&mut *self.inner.conn)
        .await
        .map_err(|e| {
            if e.as_database_error().and_then(|d| d.constraint())
                == Some(MANUAL_TRANSFER_UNDISPATCHED)
            {
                ManualStoreError::SentToProvider
            } else {
                ManualStoreError::Repo(RefundRepoError::Database)
            }
        })?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<RefundStatus>) -> Result<bool, ManualStoreError> {
        self.inner
            .project(step)
            .await
            .map_err(ManualStoreError::Repo)
    }
}

// ------------------------------------------------------------------------------------------------ kewajiban rekanan

/// Status kewajiban rekanan (DD A14.12-A14.13): `open` (Terbuka) dan `settled` (Selesai).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum ObligationStatus {
    /// Terbuka.
    Open,
    /// Selesai (dilunasi rekanan, dengan rujukan bukti).
    Settled,
}

impl ObligationStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Settled => "settled",
        }
    }

    pub(super) fn parse(code: &str) -> Option<Self> {
        match code {
            "open" => Some(Self::Open),
            "settled" => Some(Self::Settled),
            _ => None,
        }
    }
}

/// Tabel transisi kewajiban rekanan: lahir `open` (oleh mesin refund), lalu `open -> settled` (US-808 AC5). Sama dengan
/// penjaga DB `fn_partner_obligation_status_chain`.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct ObligationRules;

impl TransitionRules<ObligationStatus> for ObligationRules {
    fn allows(&self, from: Option<ObligationStatus>, to: ObligationStatus) -> bool {
        matches!(
            (from, to),
            (None, ObligationStatus::Open)
                | (Some(ObligationStatus::Open), ObligationStatus::Settled)
        )
    }
}

/// Penjaga DB: kewajiban yang sudah punya baris pembalik tidak dapat berubah status (migrasi 20261228410000).
pub(super) const STATUS_EVENT_REVERSED: &str = "ck_partner_obligation_status_event_reversed";

/// Galat jalur tulis status kewajiban rekanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObligationStoreError {
    /// Galat baca/tulis umum.
    Repo(RefundRepoError),
    /// Penjaga DB: kewajiban sudah dibalik oleh transaksi lain (TD-2780 butir 1: dipetakan ke `409`, bukan `500`).
    Reversed,
}

impl From<RefundRepoError> for ObligationStoreError {
    fn from(e: RefundRepoError) -> Self {
        Self::Repo(e)
    }
}

/// Jalur tulis status satu kewajiban rekanan oleh Keuangan (ADR-008 butir 2).
pub(super) struct ObligationStatusStore<'c, 'e> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) obligation_id: Uuid,
    pub(super) finance_account_id: Uuid,
    pub(super) evidence_reference: &'e str,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<ObligationStatus> for ObligationStatusStore<'_, '_> {
    type Error = ObligationStoreError;

    async fn current(&mut self) -> Result<Option<Current<ObligationStatus>>, ObligationStoreError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
                 FROM app.partner_obligation o
                 LEFT JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id
                WHERE o.id = $1"#,
            self.obligation_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(|_| RefundRepoError::Database)?
        .ok_or(RefundRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: ObligationStatus::parse(&status).ok_or(RefundRepoError::Corrupt)?,
                version,
            })),
            _ => Err(RefundRepoError::Corrupt.into()),
        }
    }

    async fn append(
        &mut self,
        step: Step<ObligationStatus>,
    ) -> Result<Appended, ObligationStoreError> {
        let n = sqlx::query!(
            "INSERT INTO app.partner_obligation_status_event \
                 (id, partner_obligation_id, version, from_status, to_status, evidence_reference, actor_type, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, 'rs_admin', $7, $8) \
             ON CONFLICT ON CONSTRAINT uq_partner_obligation_status_event_obligation_version DO NOTHING",
            foundation::new_id(),
            self.obligation_id,
            step.version,
            step.from.map(ObligationStatus::as_str),
            step.to.as_str(),
            self.evidence_reference,
            self.finance_account_id,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(|e| {
            if e.as_database_error().and_then(|d| d.constraint()) == Some(STATUS_EVENT_REVERSED) {
                ObligationStoreError::Reversed
            } else {
                ObligationStoreError::Repo(RefundRepoError::Database)
            }
        })?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(
        &mut self,
        step: Step<ObligationStatus>,
    ) -> Result<bool, ObligationStoreError> {
        // Kewajiban lahir dengan proyeksi versi 1 (mesin refund); jalur ini hanya memajukan.
        let n = sqlx::query!(
            "UPDATE app.partner_obligation_state SET status = $2, version = $3, updated_at = now() \
              WHERE partner_obligation_id = $1 AND version = $3 - 1",
            self.obligation_id,
            step.to.as_str(),
            step.version,
        )
        .execute(&mut *self.conn)
        .await
        .map_err(|_| RefundRepoError::Database)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Satu kewajiban rekanan asal (bukan pembalik) beserta status, refund, dan tautan koreksinya.
#[derive(Debug, Clone)]
pub(super) struct ObligationRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) refund_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) liability_group: String,
    pub(super) amount_idr: i64,
    pub(super) status: String,
    /// Versi proyeksi status (versi baris riwayat terakhir).
    pub(super) version: i32,
    pub(super) status_changed_at: OffsetDateTime,
    pub(super) evidence_reference: Option<String>,
    pub(super) patient_order_id: Uuid,
    pub(super) refund_status: String,
    /// Kewajiban yang digantikan (kewajiban ini pengganti; owner P2 2026-12-28).
    pub(super) reissues_partner_obligation_id: Option<Uuid>,
    /// Sudah punya baris pembalik ("Dibalik", KEPUTUSAN-3860).
    pub(super) reversed: bool,
    /// Pengganti yang sudah diterbitkan untuk kewajiban yang dibalik ini.
    pub(super) replacement_partner_obligation_id: Option<Uuid>,
}

/// Kewajiban rekanan asal pada saringan `filter`, paling lama dibuat dulu, sesudah posisi `after`, paling banyak
/// `limit`. `open`/`settled`: kewajiban yang belum dibalik berstatus itu; `reversed`: kewajiban yang sudah punya baris
/// pembalik (ADR-004), apa pun statusnya. Baris pembalik itu sendiri tidak pernah tampil.
pub(super) async fn obligation_page(
    conn: &mut PgConnection,
    filter: &str,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<ObligationRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        ObligationRow,
        r#"SELECT o.id, o.created_at, o.refund_id, o.partner_id, o.liability_group, o.amount_idr,
                  s.status, s.version, s.updated_at AS status_changed_at, e.evidence_reference,
                  r.patient_order_id, rs.status AS refund_status, o.reissues_partner_obligation_id,
                  EXISTS (SELECT 1 FROM app.partner_obligation v
                           WHERE v.reverses_partner_obligation_id = o.id) AS "reversed!",
                  (SELECT n.id FROM app.partner_obligation n
                    WHERE n.reissues_partner_obligation_id = o.id) AS "replacement_partner_obligation_id?"
             FROM app.partner_obligation o
             JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id
             JOIN app.partner_obligation_status_event e
               ON e.partner_obligation_id = o.id AND e.version = s.version
             JOIN app.refund r ON r.id = o.refund_id
             JOIN app.refund_state rs ON rs.refund_id = r.id
            WHERE o.reverses_partner_obligation_id IS NULL
              AND CASE WHEN $1::text = 'reversed'
                       THEN EXISTS (SELECT 1 FROM app.partner_obligation v
                                     WHERE v.reverses_partner_obligation_id = o.id)
                       ELSE NOT EXISTS (SELECT 1 FROM app.partner_obligation v
                                         WHERE v.reverses_partner_obligation_id = o.id)
                            AND s.status = $1 END
              AND ($2::timestamptz IS NULL OR (o.created_at, o.id) > ($2, $3::uuid))
            ORDER BY o.created_at, o.id
            LIMIT $4"#,
        filter,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
}

/// Kewajiban rekanan yang dikunci beserta tanda pembalik.
pub(super) struct ObligationNow {
    pub(super) row: ObligationRow,
    pub(super) reversed: bool,
}

/// Kewajiban rekanan `id` (asal, bukan pembalik) dengan proyeksi dikunci `FOR UPDATE`; `reversed` = sudah punya baris
/// pembalik. `None` bila tidak ada, pembalik, atau tanpa proyeksi.
pub(super) async fn lock_obligation(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<ObligationNow>, sqlx::Error> {
    let Some(_) = sqlx::query_scalar!(
        "SELECT s.partner_obligation_id FROM app.partner_obligation_state s \
           JOIN app.partner_obligation o ON o.id = s.partner_obligation_id \
          WHERE s.partner_obligation_id = $1 AND o.reverses_partner_obligation_id IS NULL \
            FOR UPDATE OF s",
        id,
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let row = sqlx::query_as!(
        ObligationRow,
        r#"SELECT o.id, o.created_at, o.refund_id, o.partner_id, o.liability_group, o.amount_idr,
                  s.status, s.version, s.updated_at AS status_changed_at, e.evidence_reference,
                  r.patient_order_id, rs.status AS refund_status, o.reissues_partner_obligation_id,
                  EXISTS (SELECT 1 FROM app.partner_obligation v
                           WHERE v.reverses_partner_obligation_id = o.id) AS "reversed!",
                  (SELECT n.id FROM app.partner_obligation n
                    WHERE n.reissues_partner_obligation_id = o.id) AS "replacement_partner_obligation_id?"
             FROM app.partner_obligation o
             JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id
             JOIN app.partner_obligation_status_event e
               ON e.partner_obligation_id = o.id AND e.version = s.version
             JOIN app.refund r ON r.id = o.refund_id
             JOIN app.refund_state rs ON rs.refund_id = r.id
            WHERE o.id = $1"#,
        id,
    )
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| ObligationNow {
        reversed: row.reversed,
        row,
    }))
}
