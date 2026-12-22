//! SQL modul `ordering` untuk rujukan pesanan dari modul lain (US-1103 AC1 "pesanan terkait", TD-94).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::PgPool;

/// Rujukan pesanan pasien (tanpa harga, jadwal, atau data penerima layanan).
pub(super) struct OrderRefRow {
    pub(super) id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
}

/// Pesanan `order_id` milik pasien `patient_id`, semua jenis pesanan. Tidak ada dan milik pasien lain memakai query
/// yang sama dan menghasilkan `None` (KU-03).
pub(super) async fn owned_order_ref(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<OrderRefRow>, RepoError> {
    sqlx::query_as!(
        OrderRefRow,
        "SELECT id, order_number, order_kind FROM app.patient_order WHERE id = $1 AND patient_id = $2",
        order_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}
