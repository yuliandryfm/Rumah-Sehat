//! SQL pembayaran pesanan pasien (US-802 slice 2; DD A12.1-A12.6): `payment_attempt`, `payment_attempt_gateway_ref`,
//! `payment_attempt_status_event`, `payment_attempt_state`, `payment_receipt`, `payment_capture`. Tabel T dan R hanya
//! `INSERT` (ADR-004); proyeksi lewat `status_flow`.

use super::domain::AttemptStatus;
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::{Date, OffsetDateTime};

/// Kunci idempotensi sudah dipakai percobaan lain.
pub(super) const ATTEMPT_KEY_UNIQUE: &str = "uq_payment_attempt_idempotency_key";
/// Referensi DOKU bentrok (dibangkitkan ulang).
pub(super) const ATTEMPT_REF_UNIQUE: &str = "uq_payment_attempt_gateway_order_ref";
/// Pesanan tidak "Menunggu pembayaran" (lapis DB).
pub(super) const ATTEMPT_ORDER_OPEN: &str = "ck_payment_attempt_order_awaiting_payment";
/// Masa berlaku instruksi melewati penahanan slot (lapis DB).
pub(super) const ATTEMPT_WITHIN_HOLD: &str = "ck_payment_attempt_within_hold";
/// Satu percobaan pending per pesanan.
pub(super) const ATTEMPT_PENDING_UNIQUE: &str = "uqp_payment_attempt_state_pending";
/// Satu penerimaan per percobaan.
pub(super) const RECEIPT_ATTEMPT_UNIQUE: &str = "uq_payment_receipt_payment_attempt_id";
/// Satu penerimaan per notifikasi.
pub(super) const RECEIPT_NOTIFICATION_UNIQUE: &str =
    "uqp_payment_receipt_payment_gateway_notification_id";
/// Satu tangkapan per pesanan.
pub(super) const CAPTURE_ORDER_UNIQUE: &str = "uq_payment_capture_patient_order_id";

/// Satu percobaan beserta status terkininya.
#[derive(Debug, Clone)]
pub(super) struct AttemptRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) patient_order_id: Uuid,
    pub(super) order_price_lock_id: Uuid,
    pub(super) idempotency_key: Uuid,
    pub(super) gateway_provider: String,
    pub(super) gateway_order_ref: String,
    pub(super) payment_method_code: String,
    pub(super) amount_idr: i64,
    pub(super) due_minutes: i32,
    pub(super) expires_at: OffsetDateTime,
    pub(super) status: String,
}

/// Percobaan dengan kunci idempotensi `key`.
pub(super) async fn attempt_by_key(
    conn: &mut PgConnection,
    key: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        "SELECT a.id, a.created_at, a.patient_order_id, a.order_price_lock_id, a.idempotency_key, a.gateway_provider, \
                a.gateway_order_ref, a.payment_method_code, a.amount_idr, a.due_minutes, a.expires_at, s.status \
           FROM app.payment_attempt a JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE a.idempotency_key = $1",
        key,
    )
    .fetch_optional(conn)
    .await
}

/// Percobaan dengan referensi DOKU `reference` (`PP-`).
pub(super) async fn attempt_by_ref(
    conn: &mut PgConnection,
    reference: &str,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        "SELECT a.id, a.created_at, a.patient_order_id, a.order_price_lock_id, a.idempotency_key, a.gateway_provider, \
                a.gateway_order_ref, a.payment_method_code, a.amount_idr, a.due_minutes, a.expires_at, s.status \
           FROM app.payment_attempt a JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE a.gateway_order_ref = $1",
        reference,
    )
    .fetch_optional(conn)
    .await
}

/// Percobaan terakhir pesanan `order_id`.
pub(super) async fn latest_attempt(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        "SELECT a.id, a.created_at, a.patient_order_id, a.order_price_lock_id, a.idempotency_key, a.gateway_provider, \
                a.gateway_order_ref, a.payment_method_code, a.amount_idr, a.due_minutes, a.expires_at, s.status \
           FROM app.payment_attempt a JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE a.patient_order_id = $1 \
          ORDER BY a.created_at DESC, a.id DESC LIMIT 1",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Percobaan `pending` pesanan `order_id` (paling banyak satu, `uqp_payment_attempt_state_pending`).
pub(super) async fn pending_attempt(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<AttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        AttemptRow,
        "SELECT a.id, a.created_at, a.patient_order_id, a.order_price_lock_id, a.idempotency_key, a.gateway_provider, \
                a.gateway_order_ref, a.payment_method_code, a.amount_idr, a.due_minutes, a.expires_at, s.status \
           FROM app.payment_attempt a JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE s.patient_order_id = $1 AND s.status = 'pending'",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Masa berlaku instruksi `pending` per pesanan di antara `order_ids` (paling banyak satu per pesanan,
/// `uqp_payment_attempt_state_pending`); pesanan tanpa instruksi `pending` tidak ada di hasil. Tanpa kunci.
pub(super) struct PendingExpiryRow {
    pub(super) patient_order_id: Uuid,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn pending_expiries(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<PendingExpiryRow>, sqlx::Error> {
    sqlx::query_as!(
        PendingExpiryRow,
        "SELECT s.patient_order_id, a.expires_at \
           FROM app.payment_attempt a JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE s.patient_order_id = ANY($1::uuid[]) AND s.status = 'pending'",
        order_ids,
    )
    .fetch_all(pool)
    .await
}

/// Jam database transaksi.
pub(super) async fn db_now(conn: &mut PgConnection) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT now() AS "t!""#)
        .fetch_one(conn)
        .await
}

/// Tanggal WIB menurut jam database transaksi (bagian tanggal referensi `PP-`, sama dengan CHECK
/// `ck_payment_attempt_gateway_order_ref_date` yang memakai `created_at` bawaan `now()`).
pub(super) async fn db_date_wib(conn: &mut PgConnection) -> Result<Date, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS "d!""#)
        .fetch_one(conn)
        .await
}

/// Baris percobaan baru.
pub(super) struct NewAttempt<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) order_id: Uuid,
    pub(super) lock_id: Uuid,
    pub(super) idempotency_key: Uuid,
    pub(super) provider: &'a str,
    pub(super) gateway_order_ref: &'a str,
    pub(super) method_code: &'a str,
    pub(super) amount_idr: i64,
    pub(super) due_minutes: i32,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn insert_attempt(
    conn: &mut PgConnection,
    a: &NewAttempt<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.payment_attempt \
             (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, gateway_provider, \
              gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        a.id,
        a.created_by,
        a.order_id,
        a.lock_id,
        a.idempotency_key,
        a.provider,
        a.gateway_order_ref,
        a.method_code,
        a.amount_idr,
        a.due_minutes,
        a.expires_at,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Referensi sesi dari penyedia (sekali per percobaan; jawaban ulang tanpa efek).
pub(super) async fn insert_gateway_ref(
    conn: &mut PgConnection,
    attempt_id: Uuid,
    session_ref: &str,
    gateway_expires_at: Option<OffsetDateTime>,
) -> Result<bool, sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.payment_attempt_gateway_ref (id, payment_attempt_id, gateway_session_ref, gateway_expires_at) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT ON CONSTRAINT uq_payment_attempt_gateway_ref_payment_attempt_id DO NOTHING",
        foundation::new_id(),
        attempt_id,
        session_ref,
        gateway_expires_at,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected() == 1)
}

/// Pesanan `order_id` sudah punya tangkapan dana.
pub(super) async fn order_captured(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.payment_capture WHERE patient_order_id = $1) AS "e!""#,
        order_id,
    )
    .fetch_one(conn)
    .await
}

/// Penerimaan yang sudah tercatat untuk percobaan `attempt_id`.
pub(super) async fn receipt_for_attempt(
    conn: &mut PgConnection,
    attempt_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT id FROM app.payment_receipt WHERE payment_attempt_id = $1",
        attempt_id,
    )
    .fetch_optional(conn)
    .await
}

/// Baris penerimaan baru.
pub(super) struct NewReceipt<'a> {
    pub(super) id: Uuid,
    pub(super) attempt_id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) notification_id: Option<Uuid>,
    pub(super) transaction_ref: Option<&'a str>,
    pub(super) amount_idr: i64,
    pub(super) received_at: OffsetDateTime,
    pub(super) outcome: &'static str,
}

pub(super) async fn insert_receipt(
    conn: &mut PgConnection,
    r: &NewReceipt<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.payment_receipt \
             (id, payment_attempt_id, patient_order_id, payment_gateway_notification_id, gateway_transaction_ref, \
              amount_received_idr, received_at, outcome) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        r.id,
        r.attempt_id,
        r.order_id,
        r.notification_id,
        r.transaction_ref,
        r.amount_idr,
        r.received_at,
        r.outcome,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

pub(super) async fn insert_capture(
    conn: &mut PgConnection,
    receipt_id: Uuid,
    attempt_id: Uuid,
    order_id: Uuid,
    amount_idr: i64,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) \
         VALUES ($1, $2, $3, $4, $5)",
        foundation::new_id(),
        order_id,
        receipt_id,
        attempt_id,
        amount_idr,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Tangkapan dana pesanan beserta percobaan dan penerimaannya (bukti pembayaran, US-804 AC1).
pub(super) struct CaptureRow {
    pub(super) order_price_lock_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) received_at: OffsetDateTime,
}

/// Tangkapan dana pesanan `order_id` (paling banyak satu, `uq_payment_capture_patient_order_id`).
pub(super) async fn capture_of_order(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<CaptureRow>, sqlx::Error> {
    sqlx::query_as!(
        CaptureRow,
        "SELECT a.order_price_lock_id, c.amount_idr, r.received_at \
           FROM app.payment_capture c \
           JOIN app.payment_receipt r ON r.id = c.payment_receipt_id \
           JOIN app.payment_attempt a ON a.id = c.payment_attempt_id \
          WHERE c.patient_order_id = $1",
        order_id,
    )
    .fetch_optional(conn)
    .await
}

/// Nominal tangkapan dana per pesanan.
pub(super) struct CapturedAmountRow {
    pub(super) patient_order_id: Uuid,
    pub(super) amount_idr: i64,
}

/// Nominal tangkapan dana pesanan `order_ids` (pesanan tanpa tangkapan tidak ada di hasil).
pub(super) async fn captured_amounts(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<CapturedAmountRow>, sqlx::Error> {
    sqlx::query_as!(
        CapturedAmountRow,
        "SELECT c.patient_order_id, c.amount_idr \
           FROM app.payment_capture c \
          WHERE c.patient_order_id = ANY($1::uuid[])",
        order_ids,
    )
    .fetch_all(pool)
    .await
}

/// Nama tampilan tarif metode `fee_id` (termasuk tarif yang sudah diganti atau dihapus lunak: bukti memakai tarif yang
/// dikunci).
pub(super) async fn method_display_name(
    conn: &mut PgConnection,
    fee_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT display_name FROM app.payment_method_fee WHERE id = $1",
        fee_id,
    )
    .fetch_optional(conn)
    .await
}

/// Galat jalur tulis status percobaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AttemptRepoError {
    NotFound,
    Corrupt,
    Database,
}

/// Jalur tulis status satu percobaan (ADR-008 butir 2). Pelaku pasien (`actor_account_id` terisi) atau sistem.
pub(super) struct AttemptStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) attempt_id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<AttemptStatus> for AttemptStatusStore<'_> {
    type Error = AttemptRepoError;

    async fn current(&mut self) -> Result<Option<Current<AttemptStatus>>, AttemptRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.payment_attempt a
               LEFT JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id
               WHERE a.id = $1 AND a.patient_order_id = $2"#,
            self.attempt_id,
            self.order_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(|_| AttemptRepoError::Database)?
        .ok_or(AttemptRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: AttemptStatus::parse(&status).ok_or(AttemptRepoError::Corrupt)?,
                version,
            })),
            _ => Err(AttemptRepoError::Corrupt),
        }
    }

    async fn append(&mut self, step: Step<AttemptStatus>) -> Result<Appended, AttemptRepoError> {
        let n = sqlx::query!(
            "INSERT INTO app.payment_attempt_status_event \
                 (id, payment_attempt_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, \
                  correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $7::uuid IS NULL THEN 'system' ELSE 'patient' END, $7, $8) \
             ON CONFLICT ON CONSTRAINT uq_payment_attempt_status_event_payment_attempt_id_version DO NOTHING",
            foundation::new_id(),
            self.attempt_id,
            step.version,
            step.from.map(AttemptStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            self.actor_account_id,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(|_| AttemptRepoError::Database)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<AttemptStatus>) -> Result<bool, AttemptRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.payment_attempt_state (payment_attempt_id, status, version, patient_order_id) \
                 VALUES ($1, $2, 1, $3)",
                self.attempt_id,
                step.to.as_str(),
                self.order_id,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.payment_attempt_state SET status = $2, version = $3, updated_at = now() \
                 WHERE payment_attempt_id = $1 AND version = $3 - 1",
                self.attempt_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(|_| AttemptRepoError::Database)?
        .rows_affected();
        Ok(n == 1)
    }
}
