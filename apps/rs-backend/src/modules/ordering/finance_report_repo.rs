//! SQL laporan transaksi pasien untuk Keuangan (US-811 AC1): pesanan yang pernah dikonfirmasi oleh tangkapan dana, dan
//! rincian harga terkunci percobaan yang dibayar. Hanya membaca (ADR-004).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu pesanan yang dikonfirmasi oleh pembayaran (transisi sistem dengan alasan `payment_captured`).
pub(super) struct PaidOrderRow {
    pub(super) event_id: Uuid,
    pub(super) paid_at: OffsetDateTime,
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) partner_id: Uuid,
    pub(super) status: String,
}

/// Filter halaman: batas waktu `from` (termasuk) dan `to` (tidak termasuk), rekanan, jenis, dan status kini.
pub(super) struct PaidFilter<'a> {
    pub(super) from: Option<OffsetDateTime>,
    pub(super) to: Option<OffsetDateTime>,
    pub(super) partner_id: Option<Uuid>,
    pub(super) order_kind: Option<&'a str>,
    pub(super) status: Option<&'a str>,
}

/// Pesanan terbayar, terbaru dulu (`paid_at DESC, event_id DESC`), sesudah posisi `after` bila ada, paling banyak
/// `limit` baris. Setiap pesanan punya paling banyak satu transisi `payment_captured` (konfirmasi hanya dari "Menunggu
/// pembayaran" atau "Kedaluwarsa", PRD §3.6).
pub(super) async fn paid_orders_page(
    pool: &PgPool,
    f: &PaidFilter<'_>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<PaidOrderRow>, RepoError> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        PaidOrderRow,
        "SELECT e.id AS event_id, e.created_at AS paid_at, o.id AS order_id, o.order_number, o.order_kind, \
                o.partner_id, s.status \
           FROM app.order_status_event e \
           JOIN app.patient_order o ON o.id = e.patient_order_id \
           JOIN app.order_state s ON s.patient_order_id = o.id \
          WHERE e.to_status = 'confirmed' AND e.reason_code = 'payment_captured' \
            AND ($1::timestamptz IS NULL OR e.created_at >= $1) \
            AND ($2::timestamptz IS NULL OR e.created_at < $2) \
            AND ($3::uuid IS NULL OR o.partner_id = $3) \
            AND ($4::text IS NULL OR o.order_kind = $4) \
            AND ($5::text IS NULL OR s.status = $5) \
            AND ($6::timestamptz IS NULL OR (e.created_at, e.id) < ($6, $7::uuid)) \
          ORDER BY e.created_at DESC, e.id DESC \
          LIMIT $8",
        f.from,
        f.to,
        f.partner_id,
        f.order_kind,
        f.status,
        after_at,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Rincian harga terkunci (Rupiah).
pub(super) struct LockAmountsRow {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) service_partner_total_idr: i64,
    pub(super) service_margin_total_idr: i64,
    pub(super) shipping_fee_idr: i64,
    pub(super) transaction_fee_idr: i64,
    pub(super) expected_mdr_idr: Option<i64>,
    pub(super) expected_partner_share_idr: i64,
    pub(super) total_idr: i64,
}

/// Harga terkunci `ids`; ID yang tidak ada tidak dikembalikan.
pub(super) async fn lock_amounts(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<LockAmountsRow>, RepoError> {
    sqlx::query_as!(
        LockAmountsRow,
        "SELECT id, patient_order_id, service_partner_total_idr, service_margin_total_idr, shipping_fee_idr, \
                transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr \
           FROM app.order_price_lock WHERE id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}
