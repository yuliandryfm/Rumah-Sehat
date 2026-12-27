//! SQL modul `payment` untuk salinan data pribadi pasien (US-1604 AC1, TD-1420, TD-2362).

use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Tangkapan dana satu pesanan: waktu dana diterima, nominal, kode metode percobaan yang dibayar, dan harga terkunci
/// percobaan itu (sumber ID tarif metode, dibaca lewat `ordering::api`).
pub(super) struct ExportCaptureRow {
    pub(super) patient_order_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) received_at: OffsetDateTime,
    pub(super) payment_method_code: String,
    pub(super) order_price_lock_id: Uuid,
}

/// Tangkapan dana pesanan `order_ids` (paling banyak satu per pesanan, `uq_payment_capture_patient_order_id`).
pub(super) async fn captures_of_orders(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<ExportCaptureRow>, sqlx::Error> {
    sqlx::query_as!(
        ExportCaptureRow,
        "SELECT c.patient_order_id, c.amount_idr, r.received_at, a.payment_method_code, a.order_price_lock_id \
           FROM app.payment_capture c \
           JOIN app.payment_receipt r ON r.id = c.payment_receipt_id \
           JOIN app.payment_attempt a ON a.id = c.payment_attempt_id \
          WHERE c.patient_order_id = ANY($1::uuid[])",
        order_ids,
    )
    .fetch_all(pool)
    .await
}

/// Percobaan pembayaran tanpa dana masuk satu pesanan (TD-2361).
pub(super) struct ExportUnpaidAttemptRow {
    pub(super) patient_order_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) payment_method_code: String,
    pub(super) amount_idr: i64,
    pub(super) expires_at: OffsetDateTime,
    pub(super) order_price_lock_id: Uuid,
    pub(super) status: String,
    pub(super) status_updated_at: OffsetDateTime,
}

/// Percobaan pembayaran pesanan `order_ids` yang tidak pernah menerima dana (tanpa `payment_receipt`), terbaru dulu.
/// Tanpa referensi atau kunci idempotensi payment gateway (KEPUTUSAN-3441).
pub(super) async fn unpaid_attempts_of_orders(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<Vec<ExportUnpaidAttemptRow>, sqlx::Error> {
    sqlx::query_as!(
        ExportUnpaidAttemptRow,
        "SELECT a.patient_order_id, a.created_at, a.payment_method_code, a.amount_idr, a.expires_at, \
                a.order_price_lock_id, s.status, s.updated_at AS status_updated_at \
           FROM app.payment_attempt a \
           JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
          WHERE a.patient_order_id = ANY($1::uuid[]) \
            AND NOT EXISTS (SELECT 1 FROM app.payment_receipt r WHERE r.payment_attempt_id = a.id) \
          ORDER BY a.created_at DESC, a.id DESC",
        order_ids,
    )
    .fetch_all(pool)
    .await
}

/// Nama tampilan tarif `fee_ids` (termasuk tarif terhapus lunak: rujukan historis tarif yang terkunci, TD-1741), sebagai
/// pasangan `(id, display_name)`; ID yang tidak dikenal tidak dikembalikan.
pub(super) async fn method_display_names(
    pool: &PgPool,
    fee_ids: &[Uuid],
) -> Result<Vec<(Uuid, String)>, sqlx::Error> {
    let rows = sqlx::query!(
        "SELECT id, display_name FROM app.payment_method_fee WHERE id = ANY($1::uuid[])",
        fee_ids,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(|r| (r.id, r.display_name)).collect())
}
