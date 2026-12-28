//! Query rekonsiliasi harian pembayaran korporat (US-1924): kandidat cek status, tangkapan per periode, dan tabel
//! `b2b_payment_reconciliation_run` / `_item` (kelas T, hanya `INSERT`, ADR-004).

use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// UQ parsial satu putaran terjadwal per tanggal bisnis.
pub(super) const SCHEDULED_RUN_UNIQUE: &str = "uqp_b2b_pay_recon_run_business_date_scheduled";

/// Percobaan yang belum final dan belum punya penerimaan (kandidat cek status, AC1).
pub(super) struct Candidate {
    pub(super) id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) gateway_order_ref: String,
    pub(super) status: String,
}

/// Kandidat cek status untuk penyedia `provider`: `created`/`instruction_issued`, atau `expired`/`cancelled` (diganti HR
/// atau ditutup karena invoice dilunasi lewat instruksi lain; instruksinya tetap dapat dibayar di penyedia sampai masa
/// berlakunya habis) yang masa berlakunya berakhir sesudah `expired_since`; tanpa penerimaan. Terlama dulu; paling banyak
/// `limit` baris. Dana untuk instruksi yang diganti HR melunasi invoice yang belum dibayar lewat penerima kanal yang sama
/// (owner 2026-12-18 jawaban B).
pub(super) async fn candidates(
    pool: &PgPool,
    provider: &str,
    expired_since: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Candidate>, sqlx::Error> {
    sqlx::query_as!(
        Candidate,
        "SELECT a.id, a.b2b_invoice_id, a.corporate_client_id, a.gateway_order_ref, s.status \
         FROM app.b2b_payment_attempt a \
         JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id \
         WHERE a.gateway_provider = $1 \
           AND (s.status IN ('created','instruction_issued') OR (s.status IN ('expired','cancelled') AND a.expires_at > $2)) \
           AND NOT EXISTS (SELECT 1 FROM app.b2b_payment_receipt r WHERE r.b2b_payment_attempt_id = a.id) \
         ORDER BY a.created_at, a.id \
         LIMIT $3",
        provider,
        expired_since,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Tangkapan pada periode putaran beserta biaya terkunci percobaannya (AC4).
pub(super) struct CaptureRow {
    pub(super) attempt_id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) gateway_order_ref: String,
    pub(super) method_code: String,
    pub(super) fee_idr: i64,
    pub(super) qris_mdr_idr: i64,
    pub(super) status: String,
}

pub(super) async fn captures(
    pool: &PgPool,
    provider: &str,
    start: OffsetDateTime,
    end: OffsetDateTime,
    limit: i64,
) -> Result<Vec<CaptureRow>, sqlx::Error> {
    sqlx::query_as!(
        CaptureRow,
        "SELECT c.b2b_payment_attempt_id AS attempt_id, c.b2b_invoice_id, c.corporate_client_id, a.gateway_order_ref, \
                a.method_code, a.fee_idr, a.qris_mdr_idr, s.status \
         FROM app.b2b_payment_capture c \
         JOIN app.b2b_payment_attempt a ON a.id = c.b2b_payment_attempt_id \
         JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id \
         WHERE a.gateway_provider = $1 AND c.created_at >= $2 AND c.created_at < $3 \
         ORDER BY c.created_at, c.id \
         LIMIT $4",
        provider,
        start,
        end,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Putaran terjadwal untuk tanggal bisnis ini sudah tercatat.
pub(super) async fn scheduled_run_exists(
    pool: &PgPool,
    business_date: Date,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.b2b_payment_reconciliation_run
                          WHERE trigger_kind = 'scheduled' AND business_date = $1) AS "e!""#,
        business_date,
    )
    .fetch_one(pool)
    .await
}

/// Baris putaran baru.
pub(super) struct NewRun<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Option<Uuid>,
    pub(super) trigger_kind: &'a str,
    pub(super) business_date: Date,
    pub(super) period_start: OffsetDateTime,
    pub(super) period_end: OffsetDateTime,
    pub(super) started_at: OffsetDateTime,
    pub(super) finished_at: OffsetDateTime,
    pub(super) gateway_provider: &'a str,
    pub(super) checked_attempt_count: i32,
    pub(super) checked_capture_count: i32,
    pub(super) warning_count: i32,
    pub(super) high_count: i32,
    pub(super) truncated: bool,
}

pub(super) async fn insert_run(conn: &mut PgConnection, r: &NewRun<'_>) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_payment_reconciliation_run \
             (id, created_by, trigger_kind, business_date, period_start, period_end, started_at, finished_at, \
              gateway_provider, checked_attempt_count, checked_capture_count, warning_count, high_count, truncated) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14)",
        r.id,
        r.created_by,
        r.trigger_kind,
        r.business_date,
        r.period_start,
        r.period_end,
        r.started_at,
        r.finished_at,
        r.gateway_provider,
        r.checked_attempt_count,
        r.checked_capture_count,
        r.warning_count,
        r.high_count,
        r.truncated,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Baris item baru.
pub(super) struct NewItem<'a> {
    pub(super) attempt_id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) check_kind: &'a str,
    pub(super) attempt_status: &'a str,
    pub(super) gateway_status: Option<&'a str>,
    pub(super) gateway_amount_idr: Option<i64>,
    pub(super) finding: &'a str,
    pub(super) severity: &'a str,
    pub(super) locked_fee_idr: Option<i64>,
    pub(super) actual_fee_idr: Option<i64>,
}

pub(super) async fn insert_item(
    conn: &mut PgConnection,
    run_id: Uuid,
    i: &NewItem<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.b2b_payment_reconciliation_item \
             (id, b2b_payment_reconciliation_run_id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, \
              check_kind, attempt_status, gateway_status, gateway_amount_idr, finding, severity, locked_fee_idr, \
              actual_fee_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        foundation::new_id(),
        run_id,
        i.attempt_id,
        i.b2b_invoice_id,
        i.corporate_client_id,
        i.check_kind,
        i.attempt_status,
        i.gateway_status,
        i.gateway_amount_idr,
        i.finding,
        i.severity,
        i.locked_fee_idr,
        i.actual_fee_idr,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Ringkasan satu putaran.
pub(super) struct RunRow {
    pub(super) id: Uuid,
    pub(super) trigger_kind: String,
    pub(super) business_date: Date,
    pub(super) period_start: OffsetDateTime,
    pub(super) period_end: OffsetDateTime,
    pub(super) started_at: OffsetDateTime,
    pub(super) finished_at: OffsetDateTime,
    pub(super) gateway_provider: String,
    pub(super) checked_attempt_count: i32,
    pub(super) checked_capture_count: i32,
    pub(super) warning_count: i32,
    pub(super) high_count: i32,
    pub(super) truncated: bool,
}

/// Putaran terbaru dulu (paling banyak `limit`).
pub(super) async fn latest_runs(pool: &PgPool, limit: i64) -> Result<Vec<RunRow>, sqlx::Error> {
    sqlx::query_as!(
        RunRow,
        "SELECT id, trigger_kind, business_date, period_start, period_end, started_at, finished_at, gateway_provider, \
                checked_attempt_count, checked_capture_count, warning_count, high_count, truncated \
         FROM app.b2b_payment_reconciliation_run \
         ORDER BY created_at DESC, id DESC \
         LIMIT $1",
        limit,
    )
    .fetch_all(pool)
    .await
}

pub(super) async fn run_by_id(pool: &PgPool, id: Uuid) -> Result<Option<RunRow>, sqlx::Error> {
    sqlx::query_as!(
        RunRow,
        "SELECT id, trigger_kind, business_date, period_start, period_end, started_at, finished_at, gateway_provider, \
                checked_attempt_count, checked_capture_count, warning_count, high_count, truncated \
         FROM app.b2b_payment_reconciliation_run WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Item putaran beserta nomor invoice, nama perusahaan (salinan saat terbit), dan referensi percobaan.
pub(super) struct ItemRow {
    pub(super) b2b_payment_attempt_id: Uuid,
    pub(super) b2b_invoice_id: Uuid,
    pub(super) invoice_number: String,
    pub(super) company_legal_name: String,
    pub(super) gateway_order_ref: String,
    pub(super) method_code: String,
    /// Tarif terkunci percobaan (sumber nama metode untuk Keuangan, TD-2502).
    pub(super) payment_method_fee_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) check_kind: String,
    pub(super) attempt_status: String,
    pub(super) gateway_status: Option<String>,
    pub(super) gateway_amount_idr: Option<i64>,
    pub(super) finding: String,
    pub(super) severity: String,
    pub(super) locked_fee_idr: Option<i64>,
    pub(super) actual_fee_idr: Option<i64>,
}

/// Item satu putaran: tingkat tertinggi dulu.
pub(super) async fn items(pool: &PgPool, run_id: Uuid) -> Result<Vec<ItemRow>, sqlx::Error> {
    sqlx::query_as!(
        ItemRow,
        "SELECT i.b2b_payment_attempt_id, i.b2b_invoice_id, v.invoice_number, v.company_legal_name, \
                a.gateway_order_ref, a.method_code, a.payment_method_fee_id, a.amount_idr, i.check_kind, \
                i.attempt_status, i.gateway_status, i.gateway_amount_idr, i.finding, i.severity, i.locked_fee_idr, \
                i.actual_fee_idr \
         FROM app.b2b_payment_reconciliation_item i \
         JOIN app.b2b_payment_attempt a ON a.id = i.b2b_payment_attempt_id \
         JOIN app.b2b_invoice v ON v.id = i.b2b_invoice_id AND v.corporate_client_id = i.corporate_client_id \
         WHERE i.b2b_payment_reconciliation_run_id = $1 \
         ORDER BY CASE i.severity WHEN 'high' THEN 0 WHEN 'warning' THEN 1 ELSE 2 END, i.check_kind DESC, \
                  a.created_at, i.id",
        run_id,
    )
    .fetch_all(pool)
    .await
}
