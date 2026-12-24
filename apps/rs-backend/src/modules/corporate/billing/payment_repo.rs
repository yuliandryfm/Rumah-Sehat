//! Satu-satunya tempat SQL mutasi bank dan alokasi pembayaran (US-1910; migrasi `20261207950000`):
//! `bank_statement_entry` (T), `bank_statement_entry_status_event` (R), `bank_statement_entry_state` (P),
//! `b2b_payment_allocation` (T), `b2b_payment_allocation_status_event` (R), `b2b_payment_allocation_state` (P). Tabel T
//! dan R hanya `INSERT` (ADR-004, ADR-008); proyeksi hanya lewat [`EntryStatusStore`] dan [`AllocationStatusStore`].
//! Keuangan bekerja lintas perusahaan (backoffice), jadi tanpa filter tenant; tenant alokasi ikut invoice (FK komposit).

use super::payment_domain::RecordStatus;
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::{Date, OffsetDateTime};

/// Nama constraint kunci unik hidup mutasi (KEPUTUSAN-1542): pelanggarannya = mutasi sudah tercatat (`3140`).
pub(super) const ENTRY_KEY_UNIQUE: &str = "uqp_bank_stmt_state_key_live";
/// Constraint batas alokasi di trigger proyeksi alokasi.
pub(super) const ALLOC_ENTRY_AMOUNT: &str = "ck_b2b_pay_alloc_entry_amount";
pub(super) const ALLOC_INVOICE_AMOUNT: &str = "ck_b2b_pay_alloc_invoice_amount";
pub(super) const ALLOC_ENTRY_EFFECTIVE: &str = "ck_b2b_pay_alloc_entry_effective";
pub(super) const ALLOC_INVOICE_OPEN: &str = "ck_b2b_pay_alloc_invoice_open";
pub(super) const ALLOC_INVOICE_PAID: &str = "ck_b2b_pay_alloc_invoice_paid";
pub(super) const ENTRY_LIVE_ALLOCATIONS: &str = "ck_bank_stmt_state_no_live_allocations";
/// Idempotensi alokasi (kunci permintaan klien + invoice).
pub(super) const ALLOC_REQUEST_UNIQUE: &str = "uq_b2b_pay_alloc_client_request_id_b2b_invoice_id";

/// Galat repository status.
#[derive(Debug)]
pub(in crate::modules::corporate) enum PaymentRepoError {
    /// Galat database (pesan sqlx tidak diteruskan; TD-03). Nama constraint disimpan untuk peta galat.
    Database(Option<String>),
    /// Nilai di luar CHECK database.
    Corrupt,
    /// Catatan tidak ada.
    NotFound,
    /// Deadlock (`40P01`) atau kegagalan serialisasi (`40001`): transaksi dibatalkan utuh dan aman diulang.
    LockConflict,
}

impl std::fmt::Display for PaymentRepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(_) => f.write_str("database"),
            Self::Corrupt => f.write_str("baris rusak"),
            Self::NotFound => f.write_str("catatan tidak ditemukan"),
            Self::LockConflict => f.write_str("konflik kunci"),
        }
    }
}

/// Nama constraint pelanggaran (tanpa DETAIL berisi nilai baris).
pub(super) fn constraint_of(e: &sqlx::Error) -> Option<String> {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .map(str::to_owned)
}

/// Deadlock (`40P01`) atau kegagalan serialisasi (`40001`) (review US-1910).
pub(super) fn is_lock_conflict(e: &sqlx::Error) -> bool {
    lock_conflict_code(e.as_database_error().and_then(|d| d.code()).as_deref())
}

/// SQLSTATE konflik kunci yang dapat diulang.
pub(super) fn lock_conflict_code(sqlstate: Option<&str>) -> bool {
    matches!(sqlstate, Some("40P01" | "40001"))
}

fn map_db(e: sqlx::Error) -> PaymentRepoError {
    if is_lock_conflict(&e) {
        return PaymentRepoError::LockConflict;
    }
    PaymentRepoError::Database(constraint_of(&e))
}

// ===== Mutasi bank =====

/// Mutasi baru (T).
pub(super) struct NewEntry<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) destination_bank_name: &'a str,
    pub(super) destination_account_number: &'a str,
    pub(super) value_date: Date,
    pub(super) bank_reference: &'a str,
    pub(super) amount_idr: i64,
    pub(super) payer_name: &'a str,
    pub(super) payer_account_last4: &'a str,
    pub(super) transfer_note: Option<&'a str>,
    pub(super) proof_stored_file_id: Uuid,
}

pub(super) async fn insert_entry(
    conn: &mut PgConnection,
    e: &NewEntry<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.bank_statement_entry \
             (id, created_by, destination_bank_name, destination_account_number, value_date, bank_reference, amount_idr, \
              payer_name, payer_account_last4, transfer_note, proof_stored_file_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        e.id,
        e.created_by,
        e.destination_bank_name,
        e.destination_account_number,
        e.value_date,
        e.bank_reference,
        e.amount_idr,
        e.payer_name,
        e.payer_account_last4,
        e.transfer_note,
        e.proof_stored_file_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Ada mutasi hidup dengan kunci yang sama (`3140`; penentu akhirnya indeks unik parsial `uqp_bank_stmt_state_key_live`).
pub(super) async fn live_entry_exists(
    conn: &mut PgConnection,
    destination_account_number: &str,
    value_date: Date,
    bank_reference: &str,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.bank_statement_entry_state
            WHERE destination_account_number = $1 AND value_date = $2 AND bank_reference = $3
              AND status IN ('pending_approval','effective','reversal_pending')) AS "e!""#,
        destination_account_number,
        value_date,
        bank_reference,
    )
    .fetch_one(conn)
    .await
}

/// Mutasi yang dikunci untuk keputusan atau alokasi.
pub(super) struct LockedEntry {
    pub(super) amount_idr: i64,
    pub(super) payer_name: String,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) last_actor: Uuid,
    pub(super) allocated_idr: i64,
}

/// Mengunci proyeksi mutasi `id` (`FOR UPDATE`): keputusan, pembalik, dan alokasi atas mutasi yang sama berurutan.
pub(super) async fn lock_entry(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedEntry>, sqlx::Error> {
    let Some(row) = sqlx::query!(
        "SELECT t.amount_idr, t.payer_name, s.status, s.version \
         FROM app.bank_statement_entry t \
         JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id \
         WHERE t.id = $1 \
         FOR UPDATE OF s",
        id,
    )
    .fetch_optional(&mut *conn)
    .await?
    else {
        return Ok(None);
    };
    let last_actor = sqlx::query_scalar!(
        "SELECT actor_account_id FROM app.bank_statement_entry_status_event \
         WHERE bank_statement_entry_id = $1 ORDER BY version DESC LIMIT 1",
        id,
    )
    .fetch_one(&mut *conn)
    .await?;
    let allocated_idr = sqlx::query_scalar!(
        r#"SELECT COALESCE(sum(amount_idr), 0)::bigint AS "s!" FROM app.b2b_payment_allocation_state
           WHERE bank_statement_entry_id = $1 AND status IN ('pending_approval','effective','reversal_pending')"#,
        id,
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(Some(LockedEntry {
        amount_idr: row.amount_idr,
        payer_name: row.payer_name,
        status: row.status,
        version: row.version,
        last_actor,
        allocated_idr,
    }))
}

/// Penyimpanan riwayat dan proyeksi status satu mutasi di transaksi pemanggil (ADR-008 butir 2-3).
pub(super) struct EntryStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) entry_id: Uuid,
    pub(super) event_id: Uuid,
    pub(super) actor_account_id: Uuid,
    pub(super) reason_code: Option<&'static str>,
    pub(super) statement_checked: bool,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<RecordStatus> for EntryStatusStore<'_> {
    type Error = PaymentRepoError;

    async fn current(&mut self) -> Result<Option<Current<RecordStatus>>, PaymentRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.bank_statement_entry t
               LEFT JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id
               WHERE t.id = $1"#,
            self.entry_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?
        .ok_or(PaymentRepoError::NotFound)?;
        current_of(row.status, row.version)
    }

    async fn append(&mut self, step: Step<RecordStatus>) -> Result<Appended, PaymentRepoError> {
        let n = sqlx::query!(
            "INSERT INTO app.bank_statement_entry_status_event \
                 (id, bank_statement_entry_id, version, from_status, to_status, reason_code, statement_checked, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             ON CONFLICT ON CONSTRAINT uq_bank_stmt_status_event_entry_id_version DO NOTHING",
            self.event_id,
            self.entry_id,
            step.version,
            step.from.map(RecordStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            self.statement_checked,
            self.actor_account_id,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(appended(n))
    }

    async fn project(&mut self, step: Step<RecordStatus>) -> Result<bool, PaymentRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.bank_statement_entry_state \
                     (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) \
                 SELECT t.id, $2, 1, t.destination_account_number, t.value_date, t.bank_reference \
                 FROM app.bank_statement_entry t WHERE t.id = $1",
                self.entry_id,
                step.to.as_str(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.bank_statement_entry_state SET status = $2, version = $3, updated_at = now() \
                 WHERE bank_statement_entry_id = $1 AND version = $3 - 1",
                self.entry_id,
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

fn current_of(
    status: Option<String>,
    version: Option<i32>,
) -> Result<Option<Current<RecordStatus>>, PaymentRepoError> {
    match (status, version) {
        (None, None) => Ok(None),
        (Some(s), Some(version)) => Ok(Some(Current {
            status: RecordStatus::parse(&s).ok_or(PaymentRepoError::Corrupt)?,
            version,
        })),
        _ => Err(PaymentRepoError::Corrupt),
    }
}

const fn appended(n: u64) -> Appended {
    if n == 1 {
        Appended::Inserted
    } else {
        Appended::Lost
    }
}

/// Satu mutasi di daftar atau detail, dengan jumlah alokasi hidup dan Berlaku.
pub(super) struct EntryRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) destination_bank_name: String,
    pub(super) destination_account_number: String,
    pub(super) value_date: Date,
    pub(super) bank_reference: String,
    pub(super) amount_idr: i64,
    pub(super) payer_name: String,
    pub(super) payer_account_last4: String,
    pub(super) transfer_note: Option<String>,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) allocated_idr: i64,
    pub(super) effective_allocated_idr: i64,
}

/// Daftar mutasi terbaru dulu (waktu catat, lalu ID; indeks `ix_bank_stmt_entry_created_at_id`), sesudah kursor
/// `(after_at, after_id)` bila ada. `status` menyaring proyeksi; `q` mencari referensi atau nama pengirim (tanpa beda
/// huruf besar/kecil).
pub(super) async fn list_entries(
    pool: &PgPool,
    status: Option<&str>,
    q: Option<&str>,
    after_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<EntryRow>, sqlx::Error> {
    sqlx::query_as!(
        EntryRow,
        r#"SELECT t.id, t.created_at, t.created_by, t.destination_bank_name, t.destination_account_number, t.value_date,
                  t.bank_reference, t.amount_idr, t.payer_name, t.payer_account_last4, t.transfer_note, s.status, s.version,
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.bank_statement_entry_id = t.id
                               AND a.status IN ('pending_approval','effective','reversal_pending')), 0)::bigint
                    AS "allocated_idr!",
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.bank_statement_entry_id = t.id AND a.status IN ('effective','reversal_pending')), 0)::bigint
                    AS "effective_allocated_idr!"
           FROM app.bank_statement_entry t
           JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id
           WHERE ($1::text IS NULL OR s.status = $1)
             AND ($2::text IS NULL OR t.bank_reference LIKE '%' || upper($2) || '%'
                  OR upper(t.payer_name) LIKE '%' || upper($2) || '%')
             AND ($3::timestamptz IS NULL OR $4::uuid IS NULL OR (t.created_at, t.id) < ($3, $4))
           ORDER BY t.created_at DESC, t.id DESC
           LIMIT $5"#,
        status,
        q,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Satu mutasi.
pub(super) async fn find_entry(pool: &PgPool, id: Uuid) -> Result<Option<EntryRow>, sqlx::Error> {
    sqlx::query_as!(
        EntryRow,
        r#"SELECT t.id, t.created_at, t.created_by, t.destination_bank_name, t.destination_account_number, t.value_date,
                  t.bank_reference, t.amount_idr, t.payer_name, t.payer_account_last4, t.transfer_note, s.status, s.version,
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.bank_statement_entry_id = t.id
                               AND a.status IN ('pending_approval','effective','reversal_pending')), 0)::bigint
                    AS "allocated_idr!",
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.bank_statement_entry_id = t.id AND a.status IN ('effective','reversal_pending')), 0)::bigint
                    AS "effective_allocated_idr!"
           FROM app.bank_statement_entry t
           JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id
           WHERE t.id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Ringkasan status mutasi untuk kartu atas daftar.
pub(super) struct EntryStats {
    pub(super) pending: i64,
    pub(super) remaining_idr: i64,
    pub(super) follow_up: i64,
}

pub(super) async fn entry_stats(pool: &PgPool) -> Result<EntryStats, sqlx::Error> {
    sqlx::query_as!(
        EntryStats,
        r#"WITH x AS (
             SELECT s.status, t.amount_idr,
                    COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                               WHERE a.bank_statement_entry_id = t.id
                                 AND a.status IN ('pending_approval','effective','reversal_pending')), 0) AS used
             FROM app.bank_statement_entry t
             JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id)
           SELECT count(*) FILTER (WHERE status IN ('pending_approval','reversal_pending')) AS "pending!",
                  COALESCE(sum(amount_idr - used) FILTER (WHERE status = 'effective'), 0)::bigint AS "remaining_idr!",
                  count(*) FILTER (WHERE status = 'effective' AND used > 0 AND used < amount_idr) AS "follow_up!"
           FROM x"#,
    )
    .fetch_one(pool)
    .await
}

/// Satu event riwayat (mutasi atau alokasi).
pub(super) struct EventRow {
    pub(super) version: i32,
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) actor_account_id: Uuid,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn entry_events(pool: &PgPool, id: Uuid) -> Result<Vec<EventRow>, sqlx::Error> {
    sqlx::query_as!(
        EventRow,
        "SELECT version, from_status, to_status, reason_code, actor_account_id, created_at \
         FROM app.bank_statement_entry_status_event WHERE bank_statement_entry_id = $1 ORDER BY version",
        id,
    )
    .fetch_all(pool)
    .await
}

/// Berkas bukti transfer mutasi `id`.
pub(super) async fn entry_proof_file(pool: &PgPool, id: Uuid) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT proof_stored_file_id FROM app.bank_statement_entry WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await
}

// ===== Alokasi =====

/// Saldo invoice untuk alokasi (dikunci `FOR UPDATE` di transaksi pemanggil).
pub(super) struct InvoiceBalance {
    pub(super) id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) total_idr: i64,
    pub(super) live_idr: i64,
    pub(super) effective_idr: i64,
    pub(super) order_status: Option<String>,
}

pub(super) async fn lock_invoice_balance(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<InvoiceBalance>, sqlx::Error> {
    sqlx::query_as!(
        InvoiceBalance,
        r#"SELECT i.id, i.corporate_client_id, i.corporate_order_id, i.company_legal_name, s.status,
                  s.version, i.total_idr,
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.b2b_invoice_id = i.id
                               AND a.status IN ('pending_approval','effective','reversal_pending')), 0)::bigint AS "live_idr!",
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.b2b_invoice_id = i.id AND a.status = 'effective'), 0)::bigint AS "effective_idr!",
                  (SELECT os.status FROM app.corporate_order_state os
                    WHERE os.corporate_order_id = i.corporate_order_id
                      AND os.corporate_client_id = i.corporate_client_id) AS "order_status?"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE i.id = $1
           FOR UPDATE OF s"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Jumlah alokasi hidup invoice `invoice_id` (pembatalan invoice, KEPUTUSAN-1327).
pub(super) async fn live_allocation_total(
    conn: &mut PgConnection,
    invoice_id: Uuid,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT COALESCE(sum(amount_idr), 0)::bigint AS "s!" FROM app.b2b_payment_allocation_state
           WHERE b2b_invoice_id = $1 AND status IN ('pending_approval','effective','reversal_pending')"#,
        invoice_id,
    )
    .fetch_one(conn)
    .await
}

/// Perusahaan invoice yang sudah menerima alokasi hidup dari mutasi `entry_id` (Q5).
pub(super) async fn entry_companies(
    conn: &mut PgConnection,
    entry_id: Uuid,
) -> Result<Vec<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT DISTINCT a.corporate_client_id FROM app.b2b_payment_allocation a \
         JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id \
         WHERE a.bank_statement_entry_id = $1 AND s.status IN ('pending_approval','effective','reversal_pending')",
        entry_id,
    )
    .fetch_all(conn)
    .await
}

/// Alokasi baru (T).
pub(super) struct NewAllocation {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) client_request_id: Uuid,
    pub(super) bank_statement_entry_id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) cross_company_acknowledged: bool,
}

pub(super) async fn insert_allocation(
    conn: &mut PgConnection,
    a: &NewAllocation,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_payment_allocation \
             (id, created_by, client_request_id, bank_statement_entry_id, b2b_invoice_id, corporate_client_id, amount_idr, \
              cross_company_acknowledged) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        a.id,
        a.created_by,
        a.client_request_id,
        a.bank_statement_entry_id,
        a.b2b_invoice_id,
        a.corporate_client_id,
        a.amount_idr,
        a.cross_company_acknowledged,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Alokasi yang sudah tercatat untuk kunci permintaan `request_id` (ulangan idempoten).
pub(super) struct RequestRow {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) bank_statement_entry_id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) amount_idr: i64,
}

pub(super) async fn allocations_by_request(
    conn: &mut PgConnection,
    request_id: Uuid,
) -> Result<Vec<RequestRow>, sqlx::Error> {
    sqlx::query_as!(
        RequestRow,
        "SELECT id, created_by, bank_statement_entry_id, b2b_invoice_id, amount_idr \
         FROM app.b2b_payment_allocation WHERE client_request_id = $1 ORDER BY b2b_invoice_id",
        request_id,
    )
    .fetch_all(conn)
    .await
}

/// Alokasi yang dikunci untuk keputusan atau pembalik.
pub(super) struct LockedAllocation {
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) last_actor: Uuid,
}

/// Mengunci proyeksi alokasi `id` (`FOR UPDATE`).
pub(super) async fn lock_allocation(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedAllocation>, sqlx::Error> {
    sqlx::query_as!(
        LockedAllocation,
        r#"SELECT a.b2b_invoice_id, a.corporate_client_id, s.status,
                  s.version,
                  (SELECT e.actor_account_id FROM app.b2b_payment_allocation_status_event e
                    WHERE e.b2b_payment_allocation_id = a.id ORDER BY e.version DESC LIMIT 1) AS "last_actor!"
           FROM app.b2b_payment_allocation a
           JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id
           WHERE a.id = $1
           FOR UPDATE OF s"#,
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Penyimpanan riwayat dan proyeksi status satu alokasi di transaksi pemanggil.
pub(super) struct AllocationStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) allocation_id: Uuid,
    pub(super) event_id: Uuid,
    pub(super) actor_account_id: Uuid,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<RecordStatus> for AllocationStatusStore<'_> {
    type Error = PaymentRepoError;

    async fn current(&mut self) -> Result<Option<Current<RecordStatus>>, PaymentRepoError> {
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.b2b_payment_allocation a
               LEFT JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id
               WHERE a.id = $1"#,
            self.allocation_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?
        .ok_or(PaymentRepoError::NotFound)?;
        current_of(row.status, row.version)
    }

    async fn append(&mut self, step: Step<RecordStatus>) -> Result<Appended, PaymentRepoError> {
        let n = sqlx::query!(
            "INSERT INTO app.b2b_payment_allocation_status_event \
                 (id, b2b_payment_allocation_id, version, from_status, to_status, reason_code, actor_account_id, \
                  correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
             ON CONFLICT ON CONSTRAINT uq_b2b_pay_alloc_status_event_allocation_id_version DO NOTHING",
            self.event_id,
            self.allocation_id,
            step.version,
            step.from.map(RecordStatus::as_str),
            step.to.as_str(),
            self.reason_code,
            self.actor_account_id,
            self.correlation_id.as_uuid(),
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(appended(n))
    }

    async fn project(&mut self, step: Step<RecordStatus>) -> Result<bool, PaymentRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.b2b_payment_allocation_state \
                     (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) \
                 SELECT a.id, $2, 1, a.bank_statement_entry_id, a.b2b_invoice_id, a.amount_idr \
                 FROM app.b2b_payment_allocation a WHERE a.id = $1",
                self.allocation_id,
                step.to.as_str(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.b2b_payment_allocation_state SET status = $2, version = $3, updated_at = now() \
                 WHERE b2b_payment_allocation_id = $1 AND version = $3 - 1",
                self.allocation_id,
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

/// Satu alokasi di detail mutasi atau invoice.
pub(super) struct AllocationRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) created_by: Uuid,
    pub(super) bank_statement_entry_id: Uuid,
    pub(super) bank_reference: String,
    pub(super) value_date: Date,
    pub(super) payer_name: String,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) amount_idr: i64,
    pub(super) cross_company_acknowledged: bool,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) last_actor: Uuid,
    pub(super) last_reason_code: Option<String>,
    pub(super) invoice_status: String,
}

/// Alokasi mutasi `entry_id` (bila `Some`) atau invoice `invoice_id` (bila `Some`), terlama dulu.
pub(super) async fn allocations(
    pool: &PgPool,
    entry_id: Option<Uuid>,
    invoice_id: Option<Uuid>,
) -> Result<Vec<AllocationRow>, sqlx::Error> {
    sqlx::query_as!(
        AllocationRow,
        r#"SELECT a.id, a.created_at, a.created_by, a.bank_statement_entry_id, t.bank_reference, t.value_date, t.payer_name,
                  a.b2b_invoice_id, i.invoice_number, a.corporate_client_id, i.company_legal_name, a.amount_idr,
                  a.cross_company_acknowledged, s.status, s.version,
                  (SELECT e.actor_account_id FROM app.b2b_payment_allocation_status_event e
                    WHERE e.b2b_payment_allocation_id = a.id ORDER BY e.version DESC LIMIT 1) AS "last_actor!",
                  (SELECT e.reason_code FROM app.b2b_payment_allocation_status_event e
                    WHERE e.b2b_payment_allocation_id = a.id ORDER BY e.version DESC LIMIT 1) AS "last_reason_code?",
                  ist.status AS invoice_status
           FROM app.b2b_payment_allocation a
           JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id
           JOIN app.bank_statement_entry t ON t.id = a.bank_statement_entry_id
           JOIN app.b2b_invoice i ON i.id = a.b2b_invoice_id AND i.corporate_client_id = a.corporate_client_id
           JOIN app.b2b_invoice_state ist ON ist.b2b_invoice_id = i.id AND ist.corporate_client_id = i.corporate_client_id
           WHERE ($1::uuid IS NULL OR a.bank_statement_entry_id = $1)
             AND ($2::uuid IS NULL OR a.b2b_invoice_id = $2)
             AND ($1::uuid IS NOT NULL OR $2::uuid IS NOT NULL)
           ORDER BY a.created_at, a.id"#,
        entry_id,
        invoice_id,
    )
    .fetch_all(pool)
    .await
}

// ===== Antrean persetujuan =====

/// Satu catatan yang menunggu keputusan orang kedua.
pub(super) struct PendingRow {
    pub(super) kind: String,
    pub(super) id: Uuid,
    pub(super) status: String,
    pub(super) version: i32,
    pub(super) bank_statement_entry_id: Uuid,
    pub(super) bank_reference: String,
    pub(super) value_date: Date,
    pub(super) payer_name: String,
    pub(super) entry_amount_idr: i64,
    pub(super) amount_idr: i64,
    pub(super) b2b_invoice_id: Option<Uuid>,
    pub(super) invoice_number: Option<String>,
    pub(super) company_legal_name: Option<String>,
    pub(super) cross_company_acknowledged: Option<bool>,
    pub(super) reason_code: Option<String>,
    pub(super) requested_by: Uuid,
    pub(super) requested_at: OffsetDateTime,
}

/// Semua catatan menunggu (mutasi dan alokasi, termasuk pembalik), terlama dulu. Volume kecil (pekerjaan harian
/// Keuangan); dibatasi `limit`.
pub(super) async fn pending(pool: &PgPool, limit: i64) -> Result<Vec<PendingRow>, sqlx::Error> {
    sqlx::query_as!(
        PendingRow,
        r#"SELECT * FROM (
             SELECT 'entry'::text AS "kind!", t.id AS "id!", s.status AS "status!", s.version AS "version!",
                    t.id AS "bank_statement_entry_id!", t.bank_reference AS "bank_reference!", t.value_date AS "value_date!",
                    t.payer_name AS "payer_name!", t.amount_idr AS "entry_amount_idr!", t.amount_idr AS "amount_idr!",
                    NULL::uuid AS "b2b_invoice_id?", NULL::text AS "invoice_number?", NULL::text AS "company_legal_name?",
                    NULL::boolean AS "cross_company_acknowledged?", e.reason_code AS "reason_code?", e.actor_account_id AS "requested_by!", e.created_at AS "requested_at!"
             FROM app.bank_statement_entry t
             JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id
             JOIN app.bank_statement_entry_status_event e
               ON e.bank_statement_entry_id = t.id AND e.version = s.version
             WHERE s.status IN ('pending_approval','reversal_pending')
             UNION ALL
             SELECT 'allocation'::text, a.id, s.status, s.version, t.id, t.bank_reference, t.value_date, t.payer_name,
                    t.amount_idr, a.amount_idr, i.id, i.invoice_number, i.company_legal_name, a.cross_company_acknowledged,
                    e.reason_code,
                    e.actor_account_id, e.created_at
             FROM app.b2b_payment_allocation a
             JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id
             JOIN app.b2b_payment_allocation_status_event e
               ON e.b2b_payment_allocation_id = a.id AND e.version = s.version
             JOIN app.bank_statement_entry t ON t.id = a.bank_statement_entry_id
             JOIN app.b2b_invoice i ON i.id = a.b2b_invoice_id AND i.corporate_client_id = a.corporate_client_id
             WHERE s.status IN ('pending_approval','reversal_pending')
           ) q
           ORDER BY "requested_at!", "id!"
           LIMIT $1"#,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Jumlah persis dan permintaan terlama di antrean persetujuan (Beranda staf, CR-055). Saringan dan join sama dengan
/// [`pending`] tanpa batas tampilan, sehingga angka tidak terpotong `PENDING_LIMIT`.
pub(super) struct PendingStatsRow {
    pub(super) waiting: i64,
    pub(super) oldest: Option<OffsetDateTime>,
}

pub(super) async fn pending_stats(pool: &PgPool) -> Result<PendingStatsRow, sqlx::Error> {
    sqlx::query_as!(
        PendingStatsRow,
        r#"SELECT count(*)::bigint AS "waiting!", min(q.requested_at) AS oldest FROM (
             SELECT e.created_at AS requested_at
             FROM app.bank_statement_entry t
             JOIN app.bank_statement_entry_state s ON s.bank_statement_entry_id = t.id
             JOIN app.bank_statement_entry_status_event e
               ON e.bank_statement_entry_id = t.id AND e.version = s.version
             WHERE s.status IN ('pending_approval','reversal_pending')
             UNION ALL
             SELECT e.created_at
             FROM app.b2b_payment_allocation a
             JOIN app.b2b_payment_allocation_state s ON s.b2b_payment_allocation_id = a.id
             JOIN app.b2b_payment_allocation_status_event e
               ON e.b2b_payment_allocation_id = a.id AND e.version = s.version
             JOIN app.bank_statement_entry t ON t.id = a.bank_statement_entry_id
             JOIN app.b2b_invoice i ON i.id = a.b2b_invoice_id AND i.corporate_client_id = a.corporate_client_id
             WHERE s.status IN ('pending_approval','reversal_pending')
           ) q"#,
    )
    .fetch_one(pool)
    .await
}

/// Satu hari dalam jendela hitungan keputusan: `day` = indeks hari sejak `from`.
pub(super) struct DecisionDayRow {
    pub(super) day: i32,
    pub(super) n: i64,
}

/// Keputusan orang kedua oleh `actor` (US-1910 AC6: setujui/tolak mutasi, alokasi, dan pembalik) pada `[from, to)`,
/// per 24 jam sejak `from` (tengah malam WIB). Keputusan = event riwayat dari status menunggu
/// (`pending_approval`/`reversal_pending`; trigger empat mata menjamin pelakunya bukan pencatat). Dilayani
/// `ix_bank_stmt_status_event_actor_account_id` dan `ix_b2b_pay_alloc_status_event_actor_account_id`.
pub(super) async fn approver_decisions_per_day(
    pool: &PgPool,
    actor: Uuid,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Vec<DecisionDayRow>, sqlx::Error> {
    sqlx::query_as!(
        DecisionDayRow,
        r#"SELECT floor(extract(epoch FROM (q.created_at - $2)) / 86400)::int AS "day!",
                  count(*)::bigint AS "n!"
           FROM (
             SELECT e.created_at FROM app.bank_statement_entry_status_event e
             WHERE e.actor_account_id = $1 AND e.from_status IN ('pending_approval','reversal_pending')
               AND e.created_at >= $2 AND e.created_at < $3
             UNION ALL
             SELECT e.created_at FROM app.b2b_payment_allocation_status_event e
             WHERE e.actor_account_id = $1 AND e.from_status IN ('pending_approval','reversal_pending')
               AND e.created_at >= $2 AND e.created_at < $3
           ) q
           GROUP BY 1"#,
        actor,
        from,
        to,
    )
    .fetch_all(pool)
    .await
}

// ===== Invoice untuk Keuangan =====

/// Jumlah pembayaran per invoice (Berlaku, menunggu) untuk daftar dan detail Keuangan.
pub(super) struct InvoicePaymentRow {
    pub(super) b2b_invoice_id: Uuid,
    pub(super) effective_idr: i64,
    pub(super) pending_idr: i64,
}

pub(super) async fn invoice_payments(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<InvoicePaymentRow>, sqlx::Error> {
    sqlx::query_as!(
        InvoicePaymentRow,
        r#"SELECT b2b_invoice_id,
                  COALESCE(sum(amount_idr) FILTER (WHERE status IN ('effective','reversal_pending')), 0)::bigint
                    AS "effective_idr!",
                  COALESCE(sum(amount_idr) FILTER (WHERE status = 'pending_approval'), 0)::bigint AS "pending_idr!"
           FROM app.b2b_payment_allocation_state
           WHERE b2b_invoice_id = ANY($1)
           GROUP BY b2b_invoice_id"#,
        ids,
    )
    .fetch_all(pool)
    .await
}

/// Invoice Terbit yang masih dapat menerima alokasi, dicari dari nomor atau nama perusahaan. Invoice tanpa baris tetap
/// tercantum dengan nama layanan dari harga terkunci pesanannya (TD-851, pola KEPUTUSAN-1931 / `repo::list_all`): harga
/// terkunci selalu ada (FK `fk_b2b_invoice_corporate_order_id_price_lock`), jadi JOIN biasa ke sana tidak membuang
/// invoice apa pun.
pub(super) struct OpenInvoiceRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) service_name: String,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    pub(super) effective_idr: i64,
    pub(super) pending_idr: i64,
}

pub(super) async fn open_invoices(
    pool: &PgPool,
    q: Option<&str>,
    limit: i64,
) -> Result<Vec<OpenInvoiceRow>, sqlx::Error> {
    sqlx::query_as!(
        OpenInvoiceRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_client_id, i.company_legal_name,
                  COALESCE(l.description, pl.service_name) AS "service_name!", i.due_date, i.total_idr,
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.b2b_invoice_id = i.id AND a.status IN ('effective','reversal_pending')), 0)::bigint
                    AS "effective_idr!",
                  COALESCE((SELECT sum(a.amount_idr) FROM app.b2b_payment_allocation_state a
                             WHERE a.b2b_invoice_id = i.id AND a.status = 'pending_approval'), 0)::bigint AS "pending_idr!"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_line l ON l.b2b_invoice_id = i.id AND l.line_no = 1
           WHERE s.status = 'issued'
             AND ($1::text IS NULL OR i.invoice_number LIKE '%' || upper($1) || '%'
                  OR upper(i.company_legal_name) LIKE '%' || upper($1) || '%')
           ORDER BY i.due_date, i.id
           LIMIT $2"#,
        q,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Header invoice untuk detail Keuangan (tanpa NPWP dan alamat perusahaan maupun klinik penerbit). Invoice tanpa baris
/// tetap dapat dibuka; nama layanan dari harga terkunci pesanannya (TD-851, pola KEPUTUSAN-1931).
pub(super) struct FinanceInvoiceRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) service_name: String,
    pub(super) issue_date: Date,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    /// Rekening invoice lama (transfer manual); `None` untuk invoice atas nama klinik (US-1909 AC7).
    pub(super) bank_name: Option<String>,
    pub(super) bank_account_number: Option<String>,
    /// Nama badan klinik penerbit yang disalin saat invoice terbit (US-1909 AC1); `None` untuk invoice lama.
    pub(super) issuer_legal_name: Option<String>,
    pub(super) status: String,
    pub(super) order_status: Option<String>,
}

pub(super) async fn finance_invoice(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<FinanceInvoiceRow>, sqlx::Error> {
    sqlx::query_as!(
        FinanceInvoiceRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_client_id, i.company_legal_name, i.corporate_order_id,
                  COALESCE(l.description, pl.service_name) AS "service_name!", i.issue_date, i.due_date, i.total_idr,
                  i.bank_name, i.bank_account_number,
                  iss.issuer_legal_name AS "issuer_legal_name?", s.status, os.status AS "order_status?"
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_line l ON l.b2b_invoice_id = i.id AND l.line_no = 1
           LEFT JOIN app.corporate_order_state os ON os.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_issuer iss
             ON iss.b2b_invoice_id = i.id AND iss.corporate_client_id = i.corporate_client_id
           WHERE i.id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
}
