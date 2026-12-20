//! SQL kerangka dan Beranda member area HR (TD-500, KEPUTUSAN-1439): hanya baca, tabel modul Korporat saja
//! (`corporate_client`, `corporate_order*`, `b2b_invoice*`, `corporate_participant*`). Setiap query memfilter
//! `corporate_client_id` perusahaan sesi (`CorporateScope`, ADR-028 butir 1); tidak ada query lintas perusahaan dan
//! tidak ada kolom data pribadi peserta yang dibaca (hanya hitungan). Data master memakai filter `deleted_at IS NULL`
//! (ADR-003).

use foundation::Uuid;
use sqlx::PgPool;
use time::{Date, OffsetDateTime};

/// Nama badan usaha perusahaan `client_id` yang belum dihapus lunak.
pub(super) async fn company_legal_name(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT legal_name FROM app.corporate_client WHERE id = $1 AND deleted_at IS NULL",
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Jumlah pesanan per status terkini (proyeksi `corporate_order_state`) perusahaan `client_id`. Dimulai dari
/// `corporate_order` supaya dilayani index `ix_corporate_order_corporate_client_id_created_at_id`.
pub(super) struct OrderStatusCountRow {
    pub(super) status: String,
    pub(super) n: i64,
}

pub(super) async fn order_status_counts(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<Vec<OrderStatusCountRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderStatusCountRow,
        r#"SELECT s.status, count(*)::bigint AS "n!"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           WHERE o.corporate_client_id = $1
           GROUP BY s.status"#,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Jumlah total harga terkunci (`corporate_order_price_lock.total_idr`, termasuk PPN) pesanan perusahaan `client_id`
/// yang dibuat pada `[from, to)` dan tidak berstatus Dibatalkan.
pub(super) async fn order_value_between(
    pool: &PgPool,
    client_id: Uuid,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT COALESCE(sum(l.total_idr), 0)::bigint AS "total!"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           WHERE o.corporate_client_id = $1 AND s.status <> 'cancelled'
             AND o.created_at >= $2 AND o.created_at < $3"#,
        client_id,
        from,
        to,
    )
    .fetch_one(pool)
    .await
}

/// Ringkasan invoice belum lunas (status tersimpan Terbit atau Lewat jatuh tempo) perusahaan `client_id`.
pub(super) struct UnpaidTotalsRow {
    pub(super) count: i64,
    pub(super) total_idr: i64,
    pub(super) overdue_count: i64,
    pub(super) nearest_due_date: Option<Date>,
}

/// `today` = tanggal WIB saat ini; Terbit yang jatuh temponya sebelum `today` dihitung Lewat jatuh tempo
/// (KEPUTUSAN-1371, sama dengan `billing::domain::effective_status`).
pub(super) async fn unpaid_totals(
    pool: &PgPool,
    client_id: Uuid,
    today: Date,
) -> Result<UnpaidTotalsRow, sqlx::Error> {
    sqlx::query_as!(
        UnpaidTotalsRow,
        r#"SELECT count(*)::bigint AS "count!",
                  COALESCE(sum(i.total_idr), 0)::bigint AS "total_idr!",
                  (count(*) FILTER (WHERE s.status = 'overdue' OR i.due_date < $2))::bigint AS "overdue_count!",
                  min(i.due_date) AS nearest_due_date
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           WHERE i.corporate_client_id = $1 AND s.status IN ('issued', 'overdue')"#,
        client_id,
        today,
    )
    .fetch_one(pool)
    .await
}

/// Satu invoice belum lunas untuk kartu "Invoice perlu dibayar".
pub(super) struct UnpaidInvoiceRow {
    pub(super) id: Uuid,
    pub(super) invoice_number: String,
    pub(super) corporate_order_id: Uuid,
    pub(super) service_name: String,
    pub(super) due_date: Date,
    pub(super) total_idr: i64,
    pub(super) status: String,
}

/// Invoice belum lunas perusahaan `client_id`, jatuh tempo terdekat dulu, paling banyak `limit`.
///
/// Himpunan baris sama dengan [`unpaid_totals`] (TD-574): baris invoice ke-1 di-LEFT JOIN karena skema tidak menjamin
/// invoice punya baris, dan nama layanan jatuh ke `service_name` harga terkunci pesanannya. Harga terkunci selalu ada:
/// `b2b_invoice.corporate_order_id` ber-FK ke `corporate_order_price_lock` (`fk_b2b_invoice_corporate_order_id_price_lock`),
/// jadi JOIN biasa ke sana tidak membuang invoice apa pun.
pub(super) async fn unpaid_invoices(
    pool: &PgPool,
    client_id: Uuid,
    limit: i64,
) -> Result<Vec<UnpaidInvoiceRow>, sqlx::Error> {
    sqlx::query_as!(
        UnpaidInvoiceRow,
        r#"SELECT i.id, i.invoice_number, i.corporate_order_id,
                  COALESCE(l.description, pl.service_name) AS "service_name!", i.due_date, i.total_idr, s.status
           FROM app.b2b_invoice i
           JOIN app.b2b_invoice_state s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
           JOIN app.corporate_order_price_lock pl ON pl.corporate_order_id = i.corporate_order_id
           LEFT JOIN app.b2b_invoice_line l ON l.b2b_invoice_id = i.id AND l.line_no = 1
           WHERE i.corporate_client_id = $1 AND s.status IN ('issued', 'overdue')
           ORDER BY i.due_date, i.issued_at, i.id
           LIMIT $2"#,
        client_id,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Jumlah peserta dan grup perusahaan `client_id` yang belum dihapus lunak (hitungan saja, tanpa data pribadi).
pub(super) struct ParticipantCountsRow {
    pub(super) participants: i64,
    pub(super) groups: i64,
}

pub(super) async fn participant_counts(
    pool: &PgPool,
    client_id: Uuid,
) -> Result<ParticipantCountsRow, sqlx::Error> {
    sqlx::query_as!(
        ParticipantCountsRow,
        r#"SELECT
             (SELECT count(*) FROM app.corporate_participant
               WHERE corporate_client_id = $1 AND deleted_at IS NULL)::bigint AS "participants!",
             (SELECT count(*) FROM app.corporate_participant_group
               WHERE corporate_client_id = $1 AND deleted_at IS NULL)::bigint AS "groups!""#,
        client_id,
    )
    .fetch_one(pool)
    .await
}
