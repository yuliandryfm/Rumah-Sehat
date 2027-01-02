//! SQL pemesanan konsultasi (US-304, ADR-038) atas tabel milik modul `ordering` saja (`patient_order`,
//! `order_status_event`, `order_state`, `order_price_quote`, `inventory_hold`, `order_parameter_snapshot`). Sesi, slot,
//! dan tarif dibaca lewat `consultation::api` dan `practitioner::api`.

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Isian pesanan konsultasi tersimpan untuk kiriman ulang (KEPUTUSAN-2290).
pub(super) struct StoredConsultationRequest {
    pub(super) order_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) unit_price_idr: i64,
}

/// Pesanan konsultasi dengan kunci `client_request_id` milik pasien `patient_id` (selalu dibatasi akun pemanggil dan
/// jenis `consultation`, ADR-038 butir 12).
pub(super) async fn stored_request(
    pool: &PgPool,
    patient_id: Uuid,
    client_request_id: Uuid,
) -> Result<Option<StoredConsultationRequest>, RepoError> {
    sqlx::query_as!(
        StoredConsultationRequest,
        "SELECT o.id AS order_id, o.care_recipient_id, q.unit_price_idr \
           FROM app.patient_order o \
           JOIN app.order_price_quote q ON q.patient_order_id = o.id \
          WHERE o.patient_id = $1 AND o.client_request_id = $2 AND o.order_kind = 'consultation'",
        patient_id,
        client_request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Kunci idempotensi pasien sudah dipakai pesanan jenis apa pun.
pub(super) async fn request_key_taken(
    pool: &PgPool,
    patient_id: Uuid,
    client_request_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.patient_order WHERE patient_id = $1 AND client_request_id = $2) AS "taken!""#,
        patient_id,
        client_request_id,
    )
    .fetch_one(pool)
    .await
    .map_err(map_db)
}

/// Pesanan konsultasi untuk tampilan pasien.
pub(super) struct ConsultationOrderRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) status: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) partner_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) unit_price_idr: i64,
    pub(super) hold_expires_at: Option<OffsetDateTime>,
}

/// Pesanan konsultasi `order_id` milik pasien `patient_id` (bentuk kueri kepemilikan ADR-038 butir 12; tidak ada, milik
/// akun lain, atau jenis lain = `None`).
pub(super) async fn own_order(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<ConsultationOrderRow>, RepoError> {
    sqlx::query_as!(
        ConsultationOrderRow,
        r#"SELECT o.id AS order_id, o.order_number, s.status, o.care_recipient_id, o.partner_id, o.created_at,
                  q.unit_price_idr, h.expires_at AS "hold_expires_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.order_price_quote q ON q.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE o.id = $1 AND o.patient_id = $2 AND o.order_kind = 'consultation'"#,
        order_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Filter riwayat konsultasi pasien (US-310 AC1).
pub(super) struct ConsultationListFilter<'a> {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: Option<&'a str>,
    /// Sembunyikan pesanan yang tidak jadi dibayar: "Kedaluwarsa", dan "Dibatalkan pasien" langsung dari "Menunggu
    /// pembayaran" (KEPUTUSAN-2810, TD-1907). Dipakai saat `status` kosong.
    pub(super) hide_unpaid: bool,
    /// Pesanan terakhir halaman sebelumnya (milik pasien yang sama); urutan `(created_at, id)` menurun.
    pub(super) after: Option<Uuid>,
    pub(super) fetch: i64,
}

/// Riwayat pesanan konsultasi pasien, terbaru dulu (US-310 AC1), termasuk pesanan untuk anggota keluarga yang sudah
/// dihapus (AC3: baris pesanan tidak ikut terhapus). Cursor yang bukan pesanan konsultasi pasien ini = halaman kosong.
/// `hide_unpaid` membuang pesanan yang tidak jadi dibayar (KEPUTUSAN-2810): status "Kedaluwarsa" (pembayaran terlambat
/// yang diterima memindahkannya ke "Terkonfirmasi"), dan "Dibatalkan pasien" yang event terakhirnya (versi proyeksi,
/// `uq_order_status_event_patient_order_id_version`) berasal dari "Menunggu pembayaran". Batal sesudah bayar tetap tampil.
/// Saringan ada di kueri, sehingga ukuran halaman dan cursor tetap benar; cursor yang menunjuk pesanan tersembunyi
/// tetap sah karena posisinya dibaca dari `patient_order`.
pub(super) async fn list_own(
    pool: &PgPool,
    f: &ConsultationListFilter<'_>,
) -> Result<Vec<ConsultationOrderRow>, RepoError> {
    sqlx::query_as!(
        ConsultationOrderRow,
        r#"SELECT o.id AS order_id, o.order_number, s.status, o.care_recipient_id, o.partner_id, o.created_at,
                  q.unit_price_idr, h.expires_at AS "hold_expires_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.order_price_quote q ON q.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE o.patient_id = $1 AND o.order_kind = 'consultation'
              AND ($2::uuid IS NULL OR o.care_recipient_id = $2)
              AND ($3::text IS NULL OR s.status = $3)
              AND (NOT $6::bool
                   OR NOT (s.status = 'expired'
                           OR (s.status = 'cancelled_by_patient'
                               AND EXISTS (SELECT 1 FROM app.order_status_event e
                                            WHERE e.patient_order_id = o.id AND e.version = s.version
                                              AND e.from_status = 'awaiting_payment'))))
              AND ($4::uuid IS NULL
                   OR (o.created_at, o.id) < (SELECT c.created_at, c.id FROM app.patient_order c
                                               WHERE c.id = $4 AND c.patient_id = $1 AND c.order_kind = 'consultation'))
            ORDER BY o.created_at DESC, o.id DESC
            LIMIT $5"#,
        f.patient_id,
        f.care_recipient_id,
        f.status,
        f.after,
        f.fetch,
        f.hide_unpaid,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pesanan konsultasi pasien yang "Menunggu pembayaran" dengan penahanan masih aktif pada `now` (batas butir 13).
pub(super) async fn active_unpaid_orders(
    conn: &mut PgConnection,
    patient_id: Uuid,
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT o.id FROM app.patient_order o \
           JOIN app.order_state s ON s.patient_order_id = o.id \
           JOIN app.inventory_hold h ON h.patient_order_id = o.id \
          WHERE o.patient_id = $1 AND o.order_kind = 'consultation' AND s.status = 'awaiting_payment' \
            AND h.expires_at > $2 \
          ORDER BY o.id",
        patient_id,
        now,
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// Satu event akhir pesanan konsultasi untuk jeda.
pub(super) struct EndingRow {
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) created_at: OffsetDateTime,
}

/// Event ke `confirmed`, `expired`, atau `cancelled_by_patient` pesanan konsultasi pasien, terbaru dulu, paling banyak
/// `limit`.
pub(super) async fn recent_endings(
    conn: &mut PgConnection,
    patient_id: Uuid,
    limit: i64,
) -> Result<Vec<EndingRow>, RepoError> {
    sqlx::query_as!(
        EndingRow,
        "SELECT e.from_status, e.to_status, e.reason_code, e.created_at \
           FROM app.patient_order o \
           JOIN app.order_status_event e ON e.patient_order_id = o.id \
          WHERE o.patient_id = $1 AND o.order_kind = 'consultation' \
            AND e.to_status IN ('confirmed', 'expired', 'cancelled_by_patient') \
          ORDER BY e.created_at DESC, e.id DESC \
          LIMIT $2",
        patient_id,
        limit,
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// Ringkasan harga pesanan konsultasi (sumber `consultation_rate_id`, ADR-038 butir 4).
pub(super) struct NewConsultationQuote {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) consultation_rate_id: Uuid,
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) margin_type: &'static str,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) unit_partner_price_idr: i64,
    pub(super) unit_margin_idr: i64,
    pub(super) unit_price_idr: i64,
}

pub(super) async fn insert_quote(
    conn: &mut PgConnection,
    q: &NewConsultationQuote,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.order_price_quote \
             (id, created_by, patient_order_id, consultation_rate_id, margin_rule_id, default_margin_id, margin_type, \
              margin_percent_bp, margin_fixed_idr, unit_partner_price_idr, unit_margin_idr, unit_price_idr, \
              tax_pending) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, true)",
        q.id,
        q.account_id,
        q.order_id,
        q.consultation_rate_id,
        q.margin_rule_id,
        q.default_margin_id,
        q.margin_type,
        q.margin_percent_bp,
        q.margin_fixed_idr,
        q.unit_partner_price_idr,
        q.unit_margin_idr,
        q.unit_price_idr,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Penahanan slot konsultasi milik Ruang Sehat (DD A8.9, jenis `consultation_slot`).
pub(super) async fn insert_hold(
    conn: &mut PgConnection,
    id: Uuid,
    order_id: Uuid,
    slot_id: Uuid,
    created_at: OffsetDateTime,
    expires_at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.inventory_hold (id, created_at, expires_at, hold_kind, patient_order_id, consultation_slot_id, \
                                         quantity) \
         VALUES ($1, $2, $3, 'consultation_slot', $4, $5, 1)",
        id,
        created_at,
        expires_at,
        order_id,
        slot_id,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Penahanan yang ada pada slot.
pub(super) struct SlotHold {
    pub(super) order_id: Uuid,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn hold_on_slot(
    conn: &mut PgConnection,
    slot_id: Uuid,
) -> Result<Option<SlotHold>, RepoError> {
    sqlx::query_as!(
        SlotHold,
        "SELECT patient_order_id AS order_id, expires_at FROM app.inventory_hold WHERE consultation_slot_id = $1",
        slot_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi status pesanan lain `order_id` tanpa menunggu (`FOR UPDATE SKIP LOCKED`, pengecualian urutan kunci
/// ADR-038 butir 3.2). `None` = sedang dipegang transaksi lain (atau tidak ada).
pub(super) async fn lock_state_skip_locked(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT status FROM app.order_state WHERE patient_order_id = $1 FOR UPDATE SKIP LOCKED",
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Menghapus penahanan pesanan `order_id` pada slot `slot_id`; jumlah baris terhapus.
pub(super) async fn delete_slot_hold(
    conn: &mut PgConnection,
    order_id: Uuid,
    slot_id: Uuid,
) -> Result<u64, RepoError> {
    sqlx::query!(
        "DELETE FROM app.inventory_hold WHERE patient_order_id = $1 AND consultation_slot_id = $2",
        order_id,
        slot_id,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected())
    .map_err(map_db)
}

/// Pesanan konsultasi yang dikunci untuk pembayaran, pembatalan, atau penerimaan dana.
pub(super) struct LockedConsultationRow {
    pub(super) patient_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: String,
    pub(super) hold_expires_at: Option<OffsetDateTime>,
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` (`FOR UPDATE`, urutan 3.2 langkah 3). `None` bila bukan
/// pesanan konsultasi.
pub(super) async fn lock_consultation(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedConsultationRow>, RepoError> {
    sqlx::query_as!(
        LockedConsultationRow,
        r#"SELECT o.patient_id, o.partner_id, o.care_recipient_id, s.status, h.expires_at AS "hold_expires_at?"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE s.patient_order_id = $1 AND o.order_kind = 'consultation'
              FOR UPDATE OF s"#,
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` **milik pasien `patient_id`** (`FOR UPDATE`, urutan 3.2
/// langkah 3) untuk pembatalan oleh pasien. Kepemilikan dan jenis ada di kueri kunci (bentuk kueri ADR-038 butir 12,
/// KEPUTUSAN-2292; TD-1309): pesanan akun lain tidak pernah dikunci oleh pemanggil. `None` = tidak ada, milik akun lain,
/// atau jenis lain (sama-sama `3001`).
pub(super) async fn lock_own_consultation(
    conn: &mut PgConnection,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedConsultationRow>, RepoError> {
    sqlx::query_as!(
        LockedConsultationRow,
        r#"SELECT o.patient_id, o.partner_id, o.care_recipient_id, s.status, h.expires_at AS "hold_expires_at?"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE s.patient_order_id = $1 AND o.patient_id = $2 AND o.order_kind = 'consultation'
              FOR UPDATE OF s"#,
        order_id,
        patient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Satu nilai parameter yang disalin ke harga terkunci (DD A8.8).
pub(super) struct NewSnapshot<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) lock_id: Uuid,
    pub(super) business_parameter_id: Uuid,
    pub(super) param_code: &'static str,
    pub(super) scope_key: &'a str,
    pub(super) value_number: i64,
    pub(super) unit: &'static str,
}

pub(super) async fn insert_snapshot(
    conn: &mut PgConnection,
    s: &NewSnapshot<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.order_parameter_snapshot \
             (id, created_by, order_price_lock_id, business_parameter_id, param_code, scope_key, value_number, unit) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        s.id,
        s.created_by,
        s.lock_id,
        s.business_parameter_id,
        s.param_code,
        s.scope_key,
        s.value_number,
        s.unit,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Nilai snapshot satu harga terkunci.
pub(super) struct SnapshotRow {
    pub(super) param_code: String,
    pub(super) scope_key: String,
    pub(super) value_number: i64,
    pub(super) unit: String,
}

pub(super) async fn snapshot_of_lock(
    conn: &mut PgConnection,
    lock_id: Uuid,
) -> Result<Vec<SnapshotRow>, RepoError> {
    sqlx::query_as!(
        SnapshotRow,
        "SELECT param_code, scope_key, value_number, unit FROM app.order_parameter_snapshot \
          WHERE order_price_lock_id = $1 ORDER BY param_code, scope_key",
        lock_id,
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// Satu pesanan konsultasi "Kedaluwarsa" untuk pemindaian job acuan `consultation_unpaid` (kunci halaman).
pub(super) struct ExpiredConsultationRow {
    pub(super) order_id: Uuid,
    pub(super) updated_at: OffsetDateTime,
    /// `updated_at` sudah lebih lama dari jeda mengendap (jam database): transaksi yang menulis status sebelumnya sudah
    /// pasti selesai, sehingga kursor boleh melewatinya (TD-1380).
    pub(super) settled: bool,
}

/// Pesanan konsultasi berstatus "Kedaluwarsa" sesudah kunci halaman `after` (`(order_state.updated_at,
/// patient_order_id)`), paling banyak `limit`, urut kunci halaman (`ix_order_state_status_updated_at`). `settle_secs` =
/// jeda mengendap untuk penanda [`ExpiredConsultationRow::settled`].
pub(super) async fn expired_consultation_orders(
    pool: &PgPool,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
    settle_secs: f64,
) -> Result<Vec<ExpiredConsultationRow>, RepoError> {
    let (after_at, after_id) = after.unzip();
    sqlx::query_as!(
        ExpiredConsultationRow,
        r#"SELECT s.patient_order_id AS order_id, s.updated_at,
                  (s.updated_at <= now() - make_interval(secs => $4::double precision)) AS "settled!"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
            WHERE s.status = 'expired' AND o.order_kind = 'consultation'
              AND ($1::timestamptz IS NULL OR (s.updated_at, s.patient_order_id) > ($1::timestamptz, $2::uuid))
            ORDER BY s.updated_at, s.patient_order_id
            LIMIT $3"#,
        after_at,
        after_id,
        limit,
        settle_secs,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Nama kursor job acuan `consultation_unpaid` di `order_sweep_cursor` (TD-1380).
const UNPAID_ANCHOR_SWEEP: &str = "consultation_unpaid_anchor";

/// Posisi kursor job acuan `consultation_unpaid` (`(order_state.updated_at, patient_order_id)`): semua pesanan konsultasi
/// "Kedaluwarsa" sampai posisi ini sudah selesai (kedua DEK sesi beracuan). `None` = belum pernah maju.
pub(super) async fn unpaid_anchor_cursor(
    pool: &PgPool,
) -> Result<Option<(OffsetDateTime, Uuid)>, RepoError> {
    let row = sqlx::query!(
        "SELECT position_updated_at, position_order_id FROM app.order_sweep_cursor WHERE sweep_name = $1",
        UNPAID_ANCHOR_SWEEP,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| (r.position_updated_at, r.position_order_id)))
}

/// Memajukan kursor job acuan `consultation_unpaid` ke `position`; tidak pernah mundur (instans worker lain yang sudah
/// lebih jauh tidak ditimpa). Baris pertama dibuat dengan ID `id`.
pub(super) async fn advance_unpaid_anchor_cursor(
    pool: &PgPool,
    id: Uuid,
    position: (OffsetDateTime, Uuid),
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) \
         VALUES ($1, $2, $3, $4) \
         ON CONFLICT (sweep_name) DO UPDATE \
            SET position_updated_at = EXCLUDED.position_updated_at, \
                position_order_id = EXCLUDED.position_order_id, \
                updated_at = now() \
          WHERE (order_sweep_cursor.position_updated_at, order_sweep_cursor.position_order_id) \
              < (EXCLUDED.position_updated_at, EXCLUDED.position_order_id)",
        id,
        UNPAID_ANCHOR_SWEEP,
        position.0,
        position.1,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` bila masih "Kedaluwarsa" (`FOR UPDATE SKIP LOCKED`, urutan
/// kunci ADR-038 butir 3.2: pesanan dulu, sama dengan penerima pembayaran). Mengembalikan waktu event "Kedaluwarsa"
/// (event versi proyeksi = status akhir itu; acuan retensi butir 5). `None` = bukan lagi "Kedaluwarsa", bukan
/// konsultasi, atau sedang dipegang transaksi lain.
pub(super) async fn lock_expired_consultation_skip_locked(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT e.created_at
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version
            WHERE s.patient_order_id = $1 AND s.status = 'expired' AND e.to_status = 'expired'
              AND o.order_kind = 'consultation'
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Penerima layanan (berbeda) yang pernah menjadi penerima pesanan konsultasi pasien `patient_id`, semua status
/// (TD-1641; sumber sama dengan riwayat konsultasi `list_own`, termasuk status yang hanya tampil lewat saringan).
pub(super) async fn consultation_care_recipients(
    pool: &PgPool,
    patient_id: Uuid,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT o.care_recipient_id AS "care_recipient_id!"
             FROM app.patient_order o
            WHERE o.patient_id = $1 AND o.order_kind = 'consultation' AND o.care_recipient_id IS NOT NULL"#,
        patient_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// ID slot konsultasi yang penahanannya masih menghalangi pemesanan pada `now` (ADR-038 butir 3.3: pesanan pemilik
/// "Menunggu pembayaran" dan `expires_at > now`; pengambilalihan menolaknya `3208`). Penahanan yang sudah habis atau
/// yatim tidak ikut (pemesanan berikutnya mengambil alih atau menghapusnya). Untuk daftar slot pasien (TD-1002).
pub(super) async fn blocking_consultation_holds(
    pool: &PgPool,
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT h.consultation_slot_id AS "slot_id!"
             FROM app.inventory_hold h
             JOIN app.order_state s ON s.patient_order_id = h.patient_order_id
            WHERE h.hold_kind = 'consultation_slot' AND h.expires_at > $1
              AND s.status = 'awaiting_payment'"#,
        now,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pesanan konsultasi "Terkonfirmasi" atau "Berlangsung" sesudah ID `after`, paling banyak `limit`, urut ID (halaman
/// calon job ketidakhadiran US-307). Sesi dan kehadiran disaring lewat `consultation::api`.
pub(super) async fn open_consultation_orders(
    pool: &PgPool,
    after: Option<Uuid>,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT s.patient_order_id FROM app.order_state s \
           JOIN app.patient_order o ON o.id = s.patient_order_id \
          WHERE s.status IN ('confirmed', 'in_progress') AND o.order_kind = 'consultation' \
            AND ($1::uuid IS NULL OR s.patient_order_id > $1) \
          ORDER BY s.patient_order_id \
          LIMIT $2",
        after,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Mengunci proyeksi status pesanan konsultasi `order_id` tanpa menunggu (`FOR UPDATE SKIP LOCKED`, job ketidakhadiran
/// US-307; kunci yang sama dengan masuk ruang sesi dan penerima pembayaran, urutan ADR-038 butir 3.2: pesanan dulu).
/// `None` = bukan pesanan konsultasi atau sedang dipegang transaksi lain (dicoba lagi putaran berikutnya).
pub(super) async fn lock_consultation_skip_locked(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<LockedConsultationRow>, RepoError> {
    sqlx::query_as!(
        LockedConsultationRow,
        r#"SELECT o.patient_id, o.partner_id, o.care_recipient_id, s.status, h.expires_at AS "hold_expires_at?"
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE s.patient_order_id = $1 AND o.order_kind = 'consultation'
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Waktu event "Terkonfirmasi" terakhir pesanan `order_id` (`confirmed_at`, dasar batas kehadiran ADR-038 butir 9).
/// `None` = pesanan belum pernah dikonfirmasi.
pub(super) async fn confirmed_at(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<OffsetDateTime>, RepoError> {
    sqlx::query_scalar!(
        "SELECT created_at FROM app.order_status_event \
          WHERE patient_order_id = $1 AND to_status = 'confirmed' \
          ORDER BY version DESC LIMIT 1",
        order_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}
