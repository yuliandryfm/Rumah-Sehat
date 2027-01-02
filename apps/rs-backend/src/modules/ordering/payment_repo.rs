//! SQL modul `ordering` untuk pembayaran pesanan pendaftaran (US-802 slice 2): membaca pesanan yang akan dibayar,
//! mengunci proyeksi statusnya, dan menulis harga terkunci `order_price_lock` (DD A8.6, kelas T: hanya `INSERT`).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pesanan pendaftaran yang akan dibayar, dengan harga salinan pemesanan (harga rekanan yang dibenarkan rekanan).
pub(super) struct PayableRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) partner_id: Uuid,
    pub(super) status: String,
    pub(super) offer_id: Uuid,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) partner_service_price_id: Uuid,
    pub(super) unit_partner_price_idr: i64,
    pub(super) unit_price_idr: i64,
    pub(super) hold_expires_at: Option<OffsetDateTime>,
}

/// Pesanan pendaftaran `order_id` milik pasien `patient_id` (`None` bila tidak ada atau milik pasien lain, KU-03).
pub(super) async fn payable_row(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<PayableRow>, RepoError> {
    sqlx::query_as!(
        PayableRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.partner_id, s.status,
                  a.partner_service_offer_id AS offer_id, a.scheduled_start_at,
                  q.partner_service_price_id AS "partner_service_price_id!", q.unit_partner_price_idr, q.unit_price_idr,
                  h.expires_at AS "hold_expires_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.appointment a ON a.patient_order_id = o.id
             JOIN app.order_price_quote q ON q.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE o.id = $1 AND o.patient_id = $2
              AND o.order_kind IN ('clinic_registration', 'lab_registration')"#,
        order_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Proyeksi status pesanan yang dikunci untuk keputusan pembayaran.
pub(super) struct LockedRow {
    pub(super) patient_id: Uuid,
    pub(super) order_kind: String,
    pub(super) partner_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) hold_expires_at: Option<OffsetDateTime>,
}

/// Mengunci proyeksi status pesanan pendaftaran `order_id` (`FOR UPDATE`; urutan kunci: pesanan dulu, lalu percobaan
/// pembayaran).
pub(super) async fn lock_for_payment(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedRow>, RepoError> {
    sqlx::query_as!(
        LockedRow,
        r#"SELECT o.patient_id, o.order_kind, o.partner_id, o.care_recipient_id, s.status, a.scheduled_start_at,
                  h.expires_at AS "hold_expires_at?"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             JOIN app.appointment a ON a.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE s.patient_order_id = $1
              AND o.order_kind IN ('clinic_registration', 'lab_registration')
              FOR UPDATE OF s"#,
        order_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Seperti [`lock_for_payment`], tetapi hanya pesanan milik pasien `patient_id`: pemilik ada di kueri kunci, sehingga
/// pesanan akun lain tidak pernah dikunci (`None` sama dengan "tidak ada"; TD-1940, pola `lock_own_consultation`
/// TD-1309).
pub(super) async fn lock_own_for_payment(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedRow>, RepoError> {
    sqlx::query_as!(
        LockedRow,
        r#"SELECT o.patient_id, o.order_kind, o.partner_id, o.care_recipient_id, s.status, a.scheduled_start_at,
                  h.expires_at AS "hold_expires_at?"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             JOIN app.appointment a ON a.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE s.patient_order_id = $1 AND o.patient_id = $2
              AND o.order_kind IN ('clinic_registration', 'lab_registration')
              FOR UPDATE OF s"#,
        order_id,
        patient_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Baris baru `order_price_lock` (DD A8.6) untuk satu percobaan pembayaran.
pub(super) struct NewPriceLock<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) order_id: Uuid,
    pub(super) partner_service_price_id: Option<Uuid>,
    pub(super) consultation_rate_id: Option<Uuid>,
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) margin_type: &'static str,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) service_partner_total_idr: i64,
    pub(super) service_margin_total_idr: i64,
    pub(super) service_price_total_idr: i64,
    pub(super) payment_method_fee_id: Uuid,
    pub(super) payment_method_code: &'a str,
    pub(super) transaction_fee_idr: i64,
    pub(super) expected_mdr_idr: Option<i64>,
    pub(super) expected_partner_share_idr: i64,
    pub(super) total_idr: i64,
}

pub(super) async fn insert_price_lock(
    conn: &mut PgConnection,
    l: &NewPriceLock<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.order_price_lock \
             (id, created_by, patient_order_id, partner_service_price_id, consultation_rate_id, margin_rule_id, \
              default_margin_id, margin_type, margin_percent_bp, margin_fixed_idr, service_partner_total_idr, \
              service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, \
              payment_method_code, transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 0, $14, $15, $16, $17, $18, $19)",
        l.id,
        l.created_by,
        l.order_id,
        l.partner_service_price_id,
        l.consultation_rate_id,
        l.margin_rule_id,
        l.default_margin_id,
        l.margin_type,
        l.margin_percent_bp,
        l.margin_fixed_idr,
        l.service_partner_total_idr,
        l.service_margin_total_idr,
        l.service_price_total_idr,
        l.payment_method_fee_id,
        l.payment_method_code,
        l.transaction_fee_idr,
        l.expected_mdr_idr,
        l.expected_partner_share_idr,
        l.total_idr,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Tarif metode yang dikunci pada harga terkunci `lock_id` (pembanding kiriman ulang, KU-05).
pub(super) async fn price_lock_fee(
    pool: &PgPool,
    lock_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT payment_method_fee_id FROM app.order_price_lock WHERE id = $1",
        lock_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Tarif metode terkunci per harga terkunci `lock_ids`: `(order_price_lock.id, payment_method_fee_id)`; ID yang tidak
/// ada tidak dikembalikan.
pub(super) async fn price_lock_fees(
    pool: &PgPool,
    lock_ids: &[Uuid],
) -> Result<Vec<(Uuid, Uuid)>, RepoError> {
    sqlx::query!(
        "SELECT id, payment_method_fee_id FROM app.order_price_lock WHERE id = ANY($1::uuid[])",
        lock_ids,
    )
    .fetch_all(pool)
    .await
    .map(|rows| {
        rows.into_iter()
            .map(|r| (r.id, r.payment_method_fee_id))
            .collect()
    })
    .map_err(map_db)
}

/// Pesanan pendaftaran "Menunggu pembayaran" yang penahanan slotnya (PB-07) sudah habis pada `now`, yang paling lama
/// habis lebih dulu, paling banyak `limit` (job kedaluwarsa PB-07, US-402 AC1, US-802 AC4). Dimulai dari proyeksi status
/// (`ix_order_state_status_updated_at`): penahanan milik pesanan yang sudah terkonfirmasi tidak dipindai.
pub(super) async fn elapsed_hold_orders(
    pool: &PgPool,
    now: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT s.patient_order_id
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             JOIN app.inventory_hold h ON h.patient_order_id = s.patient_order_id
            WHERE s.status = 'awaiting_payment' AND h.expires_at <= $1
              AND o.order_kind IN ('clinic_registration', 'lab_registration', 'consultation')
            ORDER BY h.expires_at, s.patient_order_id
            LIMIT $2"#,
        now,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi status pesanan `order_id` bila masih "Menunggu pembayaran" dan penahanan slotnya sudah habis pada
/// `now` (`FOR UPDATE SKIP LOCKED`: pesanan yang sedang dipegang transaksi lain, misalnya penerima notifikasi pembayaran,
/// dilewati dan diambil putaran berikutnya). `None` = tidak memenuhi syarat atau sedang dikunci; selain itu jenis
/// pesanannya (pendaftaran klinik/lab atau konsultasi, ADR-038 butir 3.5).
pub(super) async fn lock_elapsed_hold(
    conn: &mut PgConnection,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT o.order_kind
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             JOIN app.inventory_hold h ON h.patient_order_id = s.patient_order_id
            WHERE s.patient_order_id = $1 AND s.status = 'awaiting_payment' AND h.expires_at <= $2
              AND o.order_kind IN ('clinic_registration', 'lab_registration', 'consultation')
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Melepas penahanan slot pesanan `order_id` (DD A8.9, kelas O). Mengembalikan jumlah baris yang dihapus.
pub(super) async fn delete_hold(conn: &mut PgConnection, order_id: Uuid) -> Result<u64, RepoError> {
    sqlx::query!(
        "DELETE FROM app.inventory_hold WHERE patient_order_id = $1",
        order_id,
    )
    .execute(&mut *conn)
    .await
    .map(|r| r.rows_affected())
    .map_err(map_db)
}

/// Rincian harga terkunci untuk bukti pembayaran (US-804 AC1).
pub(super) struct LockBreakdownRow {
    pub(super) patient_order_id: Uuid,
    pub(super) payment_method_fee_id: Uuid,
    pub(super) payment_method_code: String,
    pub(super) service_price_total_idr: i64,
    pub(super) shipping_fee_idr: i64,
    pub(super) transaction_fee_idr: i64,
    pub(super) total_idr: i64,
}

/// Harga terkunci `lock_id`.
pub(super) async fn lock_breakdown(
    pool: &PgPool,
    lock_id: Uuid,
) -> Result<Option<LockBreakdownRow>, RepoError> {
    sqlx::query_as!(
        LockBreakdownRow,
        "SELECT patient_order_id, payment_method_fee_id, payment_method_code, service_price_total_idr, \
                shipping_fee_idr, transaction_fee_idr, total_idr \
           FROM app.order_price_lock WHERE id = $1",
        lock_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Fakta harga terkunci untuk rencana refund (US-805, US-806 AC3). PB-01 yang berlaku saat pembayaran dibuat (AB-17)
/// dibaca dari `order_parameter_snapshot` harga terkunci yang sama (TD-1608).
pub(super) struct LockRefundFactsRow {
    pub(super) service_partner_total_idr: i64,
    pub(super) service_margin_total_idr: i64,
    pub(super) service_price_total_idr: i64,
    pub(super) shipping_fee_idr: i64,
    pub(super) transaction_fee_idr: i64,
    pub(super) total_idr: i64,
}

/// Harga terkunci `lock_id` milik pesanan `order_id` (`None` bila bukan milik pesanan itu).
pub(super) async fn lock_refund_facts(
    conn: &mut PgConnection,
    order_id: Uuid,
    lock_id: Uuid,
) -> Result<Option<LockRefundFactsRow>, RepoError> {
    sqlx::query_as!(
        LockRefundFactsRow,
        "SELECT service_partner_total_idr, service_margin_total_idr, service_price_total_idr, \
                shipping_fee_idr, transaction_fee_idr, total_idr \
           FROM app.order_price_lock WHERE id = $1 AND patient_order_id = $2",
        lock_id,
        order_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Bagian rekanan pada harga terkunci untuk refund kelompok penyebab platform (RF-07 klaim disetujui, US-807 AC3, AB-34).
pub(super) struct LockPartnerShareRow {
    pub(super) service_partner_total_idr: i64,
    pub(super) expected_mdr_idr: Option<i64>,
    pub(super) expected_partner_share_idr: i64,
    pub(super) total_idr: i64,
}

/// Bagian rekanan harga terkunci `lock_id` milik pesanan `order_id` (`None` bila bukan milik pesanan itu).
pub(super) async fn lock_partner_share(
    conn: &mut PgConnection,
    order_id: Uuid,
    lock_id: Uuid,
) -> Result<Option<LockPartnerShareRow>, RepoError> {
    sqlx::query_as!(
        LockPartnerShareRow,
        "SELECT service_partner_total_idr, expected_mdr_idr, expected_partner_share_idr, total_idr \
           FROM app.order_price_lock WHERE id = $1 AND patient_order_id = $2",
        lock_id,
        order_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}
