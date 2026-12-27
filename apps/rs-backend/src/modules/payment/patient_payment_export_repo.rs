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
