//! SQL modul `ordering` untuk salinan data pribadi pasien (US-1604 AC1, TD-1420).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu pesanan pendaftaran klinik/lab atau konsultasi milik pasien beserta detail pendaftarannya (bila ada).
pub(super) struct ExportOrderRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) partner_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) status_updated_at: OffsetDateTime,
    pub(super) quoted_price_idr: Option<i64>,
    pub(super) service_name: Option<String>,
    pub(super) scheduled_start_at: Option<OffsetDateTime>,
    pub(super) scheduled_end_at: Option<OffsetDateTime>,
    pub(super) time_zone: Option<String>,
}

/// Satu halaman pesanan pendaftaran klinik/lab dan konsultasi pasien `patient_id` (hanya `patient_order.patient_id` =
/// pasien itu), opsional hanya untuk penerima layanan `care_recipient_id`, terbaru dulu (`created_at DESC, id DESC`).
/// `after` = posisi penuh `(created_at, id)` baris terakhir halaman sebelumnya (keyset, TD-2365); paling banyak `limit`
/// baris. Pemanggil membaca halaman demi halaman sampai habis: salinan memuat seluruh riwayat, tidak dipotong diam-diam.
/// Dilayani `ix_patient_order_patient_id_created_at_id`.
pub(super) async fn orders_of_patient_page(
    pool: &PgPool,
    patient_id: Uuid,
    care_recipient_id: Option<Uuid>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<ExportOrderRow>, RepoError> {
    let (after_created_at, after_id) = after.unzip();
    sqlx::query_as!(
        ExportOrderRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.care_recipient_id, o.partner_id, o.created_at,
                  s.status, s.updated_at AS status_updated_at, q.unit_price_idr AS "quoted_price_idr?",
                  a.service_name_snapshot AS "service_name?", a.scheduled_start_at AS "scheduled_start_at?",
                  a.scheduled_end_at AS "scheduled_end_at?", a.time_zone AS "time_zone?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             LEFT JOIN app.order_price_quote q ON q.patient_order_id = o.id
             LEFT JOIN app.appointment a ON a.patient_order_id = o.id
            WHERE o.patient_id = $1
              AND o.order_kind IN ('clinic_registration', 'lab_registration', 'consultation')
              AND ($2::uuid IS NULL OR o.care_recipient_id = $2)
              AND ($3::timestamptz IS NULL OR (o.created_at, o.id) < ($3, $4::uuid))
            ORDER BY o.created_at DESC, o.id DESC
            LIMIT $5"#,
        patient_id,
        care_recipient_id,
        after_created_at,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Satu baris riwayat status pesanan untuk salinan (US-1604 AC1, TD-2361): transisi, kode alasan, jenis pelaku, waktu,
/// dan keterangan terenkripsi (dibuka di modul ini, tidak pernah ke log).
pub(super) struct ExportStatusEventRow {
    pub(super) id: Uuid,
    pub(super) patient_order_id: Uuid,
    pub(super) version: i32,
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) note_enc: Option<Vec<u8>>,
    pub(super) note_data_key_id: Option<Uuid>,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

/// Riwayat status pesanan `order_ids` milik pasien `patient_id` (gabung `patient_order.patient_id`: ID pesanan pasien
/// lain tidak pernah menghasilkan baris, KU-03), urut pesanan lalu versi. Pemanggil mengirim satu halaman pesanan
/// (paling banyak `EXPORT_ORDER_BATCH`, TD-2365); riwayat setiap pesanan dimuat utuh.
pub(super) async fn status_events_of_orders(
    pool: &PgPool,
    patient_id: Uuid,
    order_ids: &[Uuid],
) -> Result<Vec<ExportStatusEventRow>, RepoError> {
    sqlx::query_as!(
        ExportStatusEventRow,
        "SELECT e.id, e.patient_order_id, e.version, e.from_status, e.to_status, e.reason_code, e.note_enc, \
                e.note_data_key_id, e.actor_type, e.created_at \
           FROM app.order_status_event e \
           JOIN app.patient_order o ON o.id = e.patient_order_id AND o.order_kind = e.order_kind \
          WHERE o.patient_id = $1 AND e.patient_order_id = ANY($2::uuid[]) \
          ORDER BY e.patient_order_id, e.version",
        patient_id,
        order_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}
