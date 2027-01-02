//! SQL antrean Keuangan dana pasien yang perlu dikembalikan (TD-1205, TD-749(c) bagian manual): penerimaan dana
//! `payment_receipt` selain `captured` beserta percobaannya dan refund-nya bila sudah dibuat (US-806). Hanya membaca
//! (ADR-004).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Satu penerimaan dana yang tidak menjadi pembayaran pesanan.
#[derive(Debug, Clone)]
pub(super) struct QueueRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) patient_order_id: Uuid,
    pub(super) gateway_transaction_ref: Option<String>,
    pub(super) amount_received_idr: i64,
    pub(super) received_at: OffsetDateTime,
    pub(super) outcome: String,
    pub(super) gateway_provider: String,
    pub(super) gateway_order_ref: String,
    pub(super) payment_method_code: String,
    pub(super) attempt_amount_idr: i64,
    /// Refund atas dana ini bila sudah dibuat (paling banyak satu, `uq_refund_payment_receipt_id`).
    pub(super) refund_id: Option<Uuid>,
    /// Status refund kini (`refund_state.status`).
    pub(super) refund_status: Option<String>,
}

/// Penerimaan selain `captured`, terbaru dulu (`created_at DESC, id DESC`, indeks parsial
/// `ix_payment_receipt_outcome_created_at`), sesudah posisi `after` bila ada, paling banyak `limit` baris. `outcome`
/// `None` = semua kasus.
pub(super) async fn page(
    conn: &mut PgConnection,
    outcome: Option<&str>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<QueueRow>, sqlx::Error> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        QueueRow,
        "SELECT r.id, r.created_at, r.patient_order_id, r.gateway_transaction_ref, r.amount_received_idr, \
                r.received_at, r.outcome, a.gateway_provider, a.gateway_order_ref, a.payment_method_code, \
                a.amount_idr AS attempt_amount_idr, f.id AS \"refund_id?\", s.status AS \"refund_status?\" \
           FROM app.payment_receipt r JOIN app.payment_attempt a ON a.id = r.payment_attempt_id \
           LEFT JOIN app.refund f ON f.payment_receipt_id = r.id \
           LEFT JOIN app.refund_state s ON s.refund_id = f.id \
          WHERE r.outcome <> 'captured' \
            AND ($1::text IS NULL OR r.outcome = $1) \
            AND ($2::timestamptz IS NULL OR (r.created_at, r.id) < ($2, $3::uuid)) \
          ORDER BY r.created_at DESC, r.id DESC \
          LIMIT $4",
        outcome,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(conn)
    .await
}
