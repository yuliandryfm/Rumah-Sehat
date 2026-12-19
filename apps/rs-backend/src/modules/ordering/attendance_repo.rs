//! SQL modul `ordering` untuk kedatangan pendaftaran klinik/lab (US-404, US-1404 AC1-AC2): mencari dan mengunci
//! pesanan dari kode check-in milik rekanan pemanggil, dan kandidat pekerja penutup (Selesai di akhir hari kalender
//! rekanan, Pasien tidak hadir setelah jadwal berakhir). Hanya tabel modul ini (`order_state`, `patient_order`,
//! `appointment`); status ditulis lewat jalur tulis status (`repo::OrderStatusStore`).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Pesanan pendaftaran yang dikunci dari kode check-in.
pub(super) struct CheckInRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
    /// Pasien pemilik pesanan (penerima notifikasi lewat akunnya, KEPUTUSAN-1831).
    pub(super) patient_id: Uuid,
    pub(super) status: String,
    pub(super) service_external_id: String,
    pub(super) slot_external_id: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) time_zone: String,
    /// Tanggal `now` di zona waktu jadwal sama dengan tanggal mulai jadwal di zona itu (US-404 AC4 "tanggal lain").
    pub(super) same_day: bool,
}

/// Mengunci (`FOR UPDATE`, menunggu transaksi lain) proyeksi status pesanan pendaftaran yang kode check-in-nya `code`
/// dan rekanan pelaksananya `partner_id`. Kode milik rekanan lain sama dengan kode yang tidak ada (`None`, ADR-014
/// butir 3).
pub(super) async fn lock_by_check_in_code(
    conn: &mut PgConnection,
    partner_id: Uuid,
    code: &str,
    now: OffsetDateTime,
) -> Result<Option<CheckInRow>, RepoError> {
    sqlx::query_as!(
        CheckInRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.care_recipient_id, o.patient_id, s.status,
                  a.partner_service_external_id AS service_external_id,
                  a.partner_slot_external_id AS slot_external_id,
                  a.scheduled_start_at, a.scheduled_end_at, a.time_zone,
                  ($3::timestamptz AT TIME ZONE a.time_zone)::date
                    = (a.scheduled_start_at AT TIME ZONE a.time_zone)::date AS "same_day!"
             FROM app.appointment a
             JOIN app.patient_order o ON o.id = a.patient_order_id AND o.partner_id = a.partner_id
             JOIN app.order_state s ON s.patient_order_id = o.id
            WHERE a.check_in_code = $1 AND a.partner_id = $2
              AND o.order_kind IN ('clinic_registration', 'lab_registration')
              FOR UPDATE OF s"#,
        code,
        partner_id,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Pesanan "Check-in" yang hari kalender rekanannya (tanggal mulai jadwal di zona waktu jadwal, AB-40) sudah berakhir
/// pada `now`, yang paling lama lebih dulu, paling banyak `limit` (US-404 AC2). Tidak menulis apa pun.
pub(super) async fn day_ended_check_ins(
    pool: &PgPool,
    now: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT s.patient_order_id
             FROM app.order_state s
             JOIN app.appointment a ON a.patient_order_id = s.patient_order_id
            WHERE s.status = 'checked_in'
              AND ((date_trunc('day', a.scheduled_start_at AT TIME ZONE a.time_zone) + interval '1 day')
                   AT TIME ZONE a.time_zone) <= $1
            ORDER BY a.scheduled_start_at, s.patient_order_id
            LIMIT $2"#,
        now,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi pesanan `order_id` bila masih "Check-in" dan hari kalender rekanannya sudah berakhir pada `now`
/// (`FOR UPDATE SKIP LOCKED`). `false` = tidak memenuhi syarat atau sedang dipegang transaksi lain.
pub(super) async fn lock_day_ended_check_in(
    conn: &mut PgConnection,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT s.patient_order_id
             FROM app.order_state s
             JOIN app.appointment a ON a.patient_order_id = s.patient_order_id
            WHERE s.patient_order_id = $1 AND s.status = 'checked_in'
              AND ((date_trunc('day', a.scheduled_start_at AT TIME ZONE a.time_zone) + interval '1 day')
                   AT TIME ZONE a.time_zone) <= $2
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map(|r| r.is_some())
    .map_err(map_db)
}

/// Pesanan "Terkonfirmasi" yang jadwalnya sudah berakhir pada `now`, urut (akhir jadwal, ID) sesudah kursor `after`,
/// paling banyak `limit` (US-404 AC3). Tidak menulis apa pun.
pub(super) async fn ended_unchecked_orders(
    pool: &PgPool,
    now: OffsetDateTime,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<(OffsetDateTime, Uuid)>, RepoError> {
    let (after_end, after_id) = after.map_or((None, None), |(e, i)| (Some(e), Some(i)));
    let rows = sqlx::query!(
        r#"SELECT a.scheduled_end_at, s.patient_order_id
             FROM app.order_state s
             JOIN app.appointment a ON a.patient_order_id = s.patient_order_id
            WHERE s.status = 'confirmed'
              -- Tidak hadir baru di akhir hari kalender rekanan, bukan di akhir slot (KEPUTUSAN-1827, owner B):
              -- pasien terlambat di hari yang sama masih dapat check-in.
              AND ((date_trunc('day', a.scheduled_start_at AT TIME ZONE a.time_zone) + interval '1 day')
                   AT TIME ZONE a.time_zone) <= $1
              AND ($2::timestamptz IS NULL OR (a.scheduled_end_at, s.patient_order_id) > ($2, $3::uuid))
            ORDER BY a.scheduled_end_at, s.patient_order_id
            LIMIT $4"#,
        now,
        after_end,
        after_id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)?;
    Ok(rows
        .into_iter()
        .map(|r| (r.scheduled_end_at, r.patient_order_id))
        .collect())
}

/// Mengunci proyeksi pesanan `order_id` bila masih "Terkonfirmasi" dan hari kalender rekanan jadwalnya sudah berakhir pada `now`
/// (`FOR UPDATE SKIP LOCKED`). `false` = tidak memenuhi syarat atau sedang dipegang transaksi lain.
pub(super) async fn lock_ended_unchecked(
    conn: &mut PgConnection,
    order_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT s.patient_order_id
             FROM app.order_state s
             JOIN app.appointment a ON a.patient_order_id = s.patient_order_id
            WHERE s.patient_order_id = $1 AND s.status = 'confirmed'
              AND ((date_trunc('day', a.scheduled_start_at AT TIME ZONE a.time_zone) + interval '1 day')
                   AT TIME ZONE a.time_zone) <= $2
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map(|r| r.is_some())
    .map_err(map_db)
}
