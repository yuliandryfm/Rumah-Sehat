//! SQL laporan transaksi pasien Keuangan (US-811 AC1): tangkapan dana per pesanan beserta percobaan yang dibayar.
//! Hanya membaca (ADR-004).

use foundation::Uuid;
use sqlx::PgPool;

/// Tangkapan dana satu pesanan dan percobaan yang dibayar.
#[derive(Debug, Clone)]
pub(super) struct CaptureRow {
    pub(super) patient_order_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) order_price_lock_id: Uuid,
    pub(super) payment_method_code: String,
    pub(super) gateway_provider: String,
}

/// Tangkapan untuk pesanan `order_ids` (paling banyak satu per pesanan, `uq_payment_capture_patient_order_id`).
pub(super) async fn captures(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<CaptureRow>, sqlx::Error> {
    sqlx::query_as!(
        CaptureRow,
        "SELECT c.patient_order_id, c.amount_idr, a.order_price_lock_id, a.payment_method_code, a.gateway_provider \
           FROM app.payment_capture c JOIN app.payment_attempt a ON a.id = c.payment_attempt_id \
          WHERE c.patient_order_id = ANY($1)",
        order_ids,
    )
    .fetch_all(pool)
    .await
}
