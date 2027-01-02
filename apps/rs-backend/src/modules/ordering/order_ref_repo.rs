//! SQL modul `ordering` untuk rujukan pesanan dari modul lain (US-1103 AC1 "pesanan terkait", TD-94).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Pasien pemilik pesanan `order_id`; `None` bila pesanan tidak ada.
pub(super) async fn order_patient(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT patient_id FROM app.patient_order WHERE id = $1",
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi status pesanan `order_id` (`FOR UPDATE OF s`) dan mengembalikan rekanannya; `None` bila tidak ada.
pub(super) async fn lock_order_partner(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT o.partner_id FROM app.order_state s JOIN app.patient_order o ON o.id = s.patient_order_id \
          WHERE s.patient_order_id = $1 FOR UPDATE OF s",
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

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

/// Rujukan pesanan untuk antrean Keuangan (TD-1205): nomor, jenis, rekanan, dan status kini.
pub(super) struct FinanceOrderRefRow {
    pub(super) id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) partner_id: Uuid,
    pub(super) status: String,
}

/// Pesanan `ids` (semua jenis dan status) dengan status kini; ID yang tidak ada tidak dikembalikan.
pub(super) async fn finance_order_refs(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<FinanceOrderRefRow>, RepoError> {
    sqlx::query_as!(
        FinanceOrderRefRow,
        "SELECT o.id, o.order_number, o.order_kind, o.partner_id, s.status \
           FROM app.patient_order o JOIN app.order_state s ON s.patient_order_id = o.id \
          WHERE o.id = ANY($1)",
        ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jenis pesanan `ids` milik pasien `patient_id`: `(id, order_kind)`. ID yang tidak ada atau milik pasien lain tidak
/// dikembalikan (KU-03).
pub(super) async fn owned_order_kinds(
    pool: &PgPool,
    patient_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<(Uuid, String)>, RepoError> {
    sqlx::query!(
        "SELECT id, order_kind FROM app.patient_order WHERE id = ANY($1::uuid[]) AND patient_id = $2",
        ids,
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|r| (r.id, r.order_kind)).collect())
    .map_err(map_db)
}

/// Pesanan sasaran klaim refund (US-807): identitas, status kini, penerima layanan, rekanan, dan jadwal appointment
/// (pendaftaran klinik/lab; jenis lain tanpa jadwal di sini).
pub(super) struct ClaimTargetRow {
    pub(super) id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) status: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) partner_id: Uuid,
    pub(super) scheduled_start_at: Option<time::OffsetDateTime>,
    pub(super) scheduled_end_at: Option<time::OffsetDateTime>,
}

/// Pesanan `order_id` milik pasien `patient_id` beserta status dan jadwalnya (semua jenis). Tidak ada dan milik pasien
/// lain memakai query yang sama dan menghasilkan `None` (KU-03). Tanpa kunci.
pub(super) async fn owned_claim_target(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ClaimTargetRow>, RepoError> {
    sqlx::query_as!(
        ClaimTargetRow,
        r#"SELECT o.id, o.order_number, o.order_kind, s.status, o.care_recipient_id, o.partner_id,
                  a.scheduled_start_at AS "scheduled_start_at?", a.scheduled_end_at AS "scheduled_end_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             LEFT JOIN app.appointment a ON a.patient_order_id = o.id
            WHERE o.id = $1 AND o.patient_id = $2"#,
        order_id,
        patient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Seperti [`owned_claim_target`] di transaksi pemanggil, dengan proyeksi status pesanan dikunci `FOR SHARE`: transisi
/// status pesanan (yang mengunci `FOR UPDATE`) menunggu sampai transaksi klaim selesai, sehingga status yang diperiksa
/// tetap berlaku saat klaim disimpan.
pub(super) async fn lock_owned_claim_target(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ClaimTargetRow>, RepoError> {
    sqlx::query_as!(
        ClaimTargetRow,
        r#"SELECT o.id, o.order_number, o.order_kind, s.status, o.care_recipient_id, o.partner_id,
                  a.scheduled_start_at AS "scheduled_start_at?", a.scheduled_end_at AS "scheduled_end_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             LEFT JOIN app.appointment a ON a.patient_order_id = o.id
            WHERE o.id = $1 AND o.patient_id = $2
              FOR SHARE OF s"#,
        order_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Rujukan pesanan untuk daftar klaim (nomor, jenis, penerima layanan).
pub(super) struct OwnedOrderLabelRow {
    pub(super) id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
}

/// Rujukan pesanan `ids` milik pasien `patient_id`; ID yang tidak ada atau milik pasien lain tidak dikembalikan.
pub(super) async fn owned_order_labels(
    pool: &PgPool,
    patient_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<OwnedOrderLabelRow>, RepoError> {
    sqlx::query_as!(
        OwnedOrderLabelRow,
        "SELECT id, order_number, order_kind, care_recipient_id FROM app.patient_order \
          WHERE id = ANY($1::uuid[]) AND patient_id = $2",
        ids,
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Penerima layanan pesanan `order_id` tanpa batas kepemilikan (`Some(None)` = pesanan produk tanpa penerima; `None` =
/// pesanan tidak ada). Hanya untuk mencatat penolakan akses (E-05 hasil gagal); hasilnya tidak dikirim ke pemanggil.
pub(super) async fn order_care_recipient(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<Option<Uuid>>, RepoError> {
    sqlx::query_scalar!(
        "SELECT care_recipient_id FROM app.patient_order WHERE id = $1",
        order_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}
