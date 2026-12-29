//! SQL modul `ordering` atas tabel miliknya saja (`patient_order`, `order_status_event`, `order_state`, `appointment`,
//! `order_price_quote`, `inventory_hold`; `order_status_transition` hanya dirujuk FK). Tabel T dan R hanya `INSERT`
//! (ADR-004); proyeksi lewat jalur tulis status (`status_flow`). Catatan pengingat jadwal `order_reminder` (US-1002,
//! kelas T) juga hanya `INSERT`.

use super::domain::OrderStatus;
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug)]
pub(super) enum RepoError {
    /// Kunci idempotensi pasien sudah dipakai pesanan lain (`uq_patient_order_patient_id_client_request_id`).
    RequestTaken,
    /// Baris tidak sesuai harapan (nilai di luar daftar).
    Corrupt,
    /// Database tidak tersedia.
    Unavailable,
    /// Galat lain (constraint tak terduga); hanya nama constraint ke log.
    Other,
}

/// Jenis galat sqlx untuk application log (TD-775): hanya nama varian, tanpa teks galat yang dapat memuat nilai baris
/// atau parameter.
pub(super) fn db_error_kind(e: &sqlx::Error) -> &'static str {
    match e {
        sqlx::Error::PoolTimedOut => "pool_timed_out",
        sqlx::Error::PoolClosed => "pool_closed",
        sqlx::Error::Io(_) => "io",
        sqlx::Error::Tls(_) => "tls",
        sqlx::Error::Protocol(_) => "protocol",
        sqlx::Error::Database(_) => "database",
        sqlx::Error::RowNotFound => "row_not_found",
        sqlx::Error::ColumnNotFound(_) | sqlx::Error::ColumnIndexOutOfBounds { .. } => "column",
        sqlx::Error::ColumnDecode { .. } | sqlx::Error::Decode(_) => "decode",
        sqlx::Error::Configuration(_) => "configuration",
        _ => "other",
    }
}

/// SQLSTATE galat dari server untuk log; `-` bila galat terjadi di sisi klien (pool, jaringan, decode).
pub(super) fn db_sqlstate(e: &sqlx::Error) -> String {
    e.as_database_error()
        .and_then(|d| d.code())
        .map_or_else(|| "-".to_owned(), |c| c.into_owned())
}

pub(super) fn map_db(e: sqlx::Error) -> RepoError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        // TD-775: jenis galat koneksi terlihat di log, bukan hanya "database tidak tersedia".
        tracing::warn!(kind = db_error_kind(&e), "ordering_db_unavailable");
        return RepoError::Unavailable;
    }
    let constraint = e.as_database_error().and_then(|d| d.constraint());
    if constraint == Some("uq_patient_order_patient_id_client_request_id") {
        return RepoError::RequestTaken;
    }
    tracing::error!(
        constraint = constraint.unwrap_or("-"),
        kind = db_error_kind(&e),
        sqlstate = %db_sqlstate(&e),
        "ordering_db_failed"
    );
    RepoError::Other
}

/// Isian pesanan tersimpan untuk membandingkan kiriman ulang (KU-05).
pub(super) struct StoredRequest {
    pub(super) order_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) offer_id: Uuid,
    pub(super) slot_external_id: String,
    pub(super) unit_price_idr: i64,
}

/// Pesanan pendaftaran untuk kunci idempotensi `client_request_id` milik pasien.
pub(super) async fn stored_request(
    pool: &PgPool,
    patient_id: Uuid,
    client_request_id: Uuid,
) -> Result<Option<StoredRequest>, RepoError> {
    sqlx::query_as!(
        StoredRequest,
        "SELECT o.id AS order_id, o.care_recipient_id, a.partner_service_offer_id AS offer_id, \
                a.partner_slot_external_id AS slot_external_id, q.unit_price_idr \
           FROM app.patient_order o \
           JOIN app.appointment a ON a.patient_order_id = o.id \
           JOIN app.order_price_quote q ON q.patient_order_id = o.id \
          WHERE o.patient_id = $1 AND o.client_request_id = $2",
        patient_id,
        client_request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Baris baru `patient_order`.
pub(super) struct NewOrder<'a> {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) order_number: &'a str,
    pub(super) order_kind: &'static str,
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) client_request_id: Uuid,
}

/// `false` = nomor pesanan bentrok (dibangkitkan ulang pemanggil, skema fisik §8).
pub(super) async fn insert_order(
    conn: &mut PgConnection,
    o: &NewOrder<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.patient_order \
             (id, created_by, order_number, order_kind, patient_id, care_recipient_id, partner_id, client_request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT ON CONSTRAINT uq_patient_order_order_number DO NOTHING",
        o.id,
        o.account_id,
        o.order_number,
        o.order_kind,
        o.patient_id,
        o.care_recipient_id,
        o.partner_id,
        o.client_request_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Baris baru `appointment`.
pub(super) struct NewAppointment<'a> {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) order_kind: &'static str,
    pub(super) partner_id: Uuid,
    pub(super) offer_id: Uuid,
    pub(super) service_external_id: &'a str,
    pub(super) slot_external_id: &'a str,
    pub(super) service_name: &'a str,
    pub(super) start_at: OffsetDateTime,
    pub(super) end_at: OffsetDateTime,
    pub(super) time_zone: &'a str,
    pub(super) check_in_code: &'a str,
}

/// `false` = kode check-in bentrok (dibangkitkan ulang pemanggil).
pub(super) async fn insert_appointment(
    conn: &mut PgConnection,
    a: &NewAppointment<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.appointment \
             (id, created_by, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
              partner_service_external_id, partner_slot_external_id, service_name_snapshot, scheduled_start_at, \
              scheduled_end_at, time_zone, check_in_code) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
         ON CONFLICT ON CONSTRAINT uq_appointment_check_in_code DO NOTHING",
        a.id,
        a.account_id,
        a.order_id,
        a.order_kind,
        a.partner_id,
        a.offer_id,
        a.service_external_id,
        a.slot_external_id,
        a.service_name,
        a.start_at,
        a.end_at,
        a.time_zone,
        a.check_in_code,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Baris baru `order_price_quote` (tanpa PPN: `tax_pending` selalu true).
pub(super) struct NewQuote {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) offer_id: Uuid,
    pub(super) partner_service_price_id: Uuid,
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) margin_type: &'static str,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) unit_partner_price_idr: i64,
    pub(super) unit_margin_idr: i64,
    pub(super) unit_price_idr: i64,
}

pub(super) async fn insert_quote(conn: &mut PgConnection, q: &NewQuote) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.order_price_quote \
             (id, created_by, patient_order_id, partner_service_offer_id, partner_service_price_id, margin_rule_id, \
              default_margin_id, margin_type, margin_percent_bp, margin_fixed_idr, unit_partner_price_idr, \
              unit_margin_idr, unit_price_idr, tax_pending) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, true)",
        q.id,
        q.account_id,
        q.order_id,
        q.offer_id,
        q.partner_service_price_id,
        q.margin_rule_id,
        q.default_margin_id,
        q.margin_type,
        q.margin_percent_bp,
        q.margin_fixed_idr,
        q.unit_partner_price_idr,
        q.unit_margin_idr,
        q.unit_price_idr,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Baris baru `inventory_hold` jenis `partner_slot`.
pub(super) struct NewHold<'a> {
    pub(super) id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) slot_external_id: &'a str,
    pub(super) partner_hold_ref: &'a str,
    pub(super) created_at: OffsetDateTime,
    pub(super) expires_at: OffsetDateTime,
}

pub(super) async fn insert_hold(conn: &mut PgConnection, h: &NewHold<'_>) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.inventory_hold \
             (id, created_at, expires_at, hold_kind, patient_order_id, partner_id, partner_slot_external_id, quantity, \
              partner_hold_ref) \
         VALUES ($1, $2, $3, 'partner_slot', $4, $5, $6, 1, $7)",
        h.id,
        h.created_at,
        h.expires_at,
        h.order_id,
        h.partner_id,
        h.slot_external_id,
        h.partner_hold_ref,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Jalur tulis status satu pesanan (ADR-008 butir 2). Pelaku pasien (`actor_account_id` terisi), sistem rekanan
/// (`actor_partner_id` terisi, US-404/US-1404), atau sistem (keduanya `None`, mis. konfirmasi setelah pembayaran US-802
/// AC2 dan kedaluwarsa nominal berbeda AC3).
///
/// `at` = jam aplikasi pemanggil (`Clock`, KEPUTUSAN-131) yang ditulis ke `order_status_event.created_at` (TD-2520): aturan
/// yang membandingkan waktu event dengan jam aplikasi (mis. batas inklusif pengingat US-1002 AC2,
/// `domain::plan_reminders`) tidak bergeser oleh selisih jam DB dan aplikasi. `DEFAULT now()` di kolom hanya cadangan.
pub(super) struct OrderStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) order_id: Uuid,
    pub(super) order_kind: &'static str,
    pub(super) event_id: Uuid,
    pub(super) actor_account_id: Option<Uuid>,
    pub(super) actor_partner_id: Option<Uuid>,
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
    pub(super) at: OffsetDateTime,
}

/// Kode status pesanan yang ditulis [`OrderStatusStore`]: status bersama klinik/lab ([`OrderStatus`]) atau status
/// pesanan konsultasi (`ConsultationStatus`, yang juga punya "Berlangsung" dan "Tenaga kesehatan tidak hadir"). Kolom dan
/// tabel transisi sama (DD §0.9, A8.13); kode di luar jenis itu saat dibaca = data rusak.
pub(super) trait OrderStatusCode: Copy + Send + Sync {
    /// Kode DD §0.9.
    fn code(self) -> &'static str;
    /// Status untuk kode `v`; `None` bila bukan status jenis ini.
    fn from_code(v: &str) -> Option<Self>;
}

impl OrderStatusCode for OrderStatus {
    fn code(self) -> &'static str {
        self.as_str()
    }

    fn from_code(v: &str) -> Option<Self> {
        Self::parse(v)
    }
}

impl<S: OrderStatusCode> StatusStore<S> for OrderStatusStore<'_> {
    type Error = RepoError;

    async fn current(&mut self) -> Result<Option<Current<S>>, RepoError> {
        let row = sqlx::query!(
            "SELECT status, version FROM app.order_state WHERE patient_order_id = $1",
            self.order_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?;
        row.map(|r| {
            Ok(Current {
                status: S::from_code(&r.status).ok_or(RepoError::Corrupt)?,
                version: r.version,
            })
        })
        .transpose()
    }

    async fn append(&mut self, step: Step<S>) -> Result<Appended, RepoError> {
        let n = sqlx::query!(
            "INSERT INTO app.order_status_event \
                 (id, patient_order_id, order_kind, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, actor_partner_id, correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, \
                     CASE WHEN $8::uuid IS NOT NULL THEN 'patient' \
                          WHEN $9::uuid IS NOT NULL THEN 'partner_system' ELSE 'system' END, \
                     $8, $9, $10, $11) \
             ON CONFLICT ON CONSTRAINT uq_order_status_event_patient_order_id_version DO NOTHING",
            self.event_id,
            self.order_id,
            self.order_kind,
            step.version,
            step.from.map(S::code),
            step.to.code(),
            self.reason_code,
            self.actor_account_id,
            self.actor_partner_id,
            self.correlation_id.as_uuid(),
            self.at,
        )
        .execute(&mut *self.conn)
        .await
        .map_err(map_db)?
        .rows_affected();
        Ok(if n == 1 {
            Appended::Inserted
        } else {
            Appended::Lost
        })
    }

    async fn project(&mut self, step: Step<S>) -> Result<bool, RepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
                self.order_id,
                step.to.code(),
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.order_state SET status = $2, version = $3, updated_at = now() \
                  WHERE patient_order_id = $1 AND version = $4",
                self.order_id,
                step.to.code(),
                step.version,
                step.version.saturating_sub(1),
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Satu pesanan pendaftaran untuk tampilan pasien.
pub(super) struct OrderRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) partner_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: String,
    pub(super) offer_id: Uuid,
    pub(super) service_name: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) time_zone: String,
    pub(super) check_in_code: String,
    pub(super) unit_price_idr: i64,
    pub(super) tax_pending: bool,
    pub(super) hold_expires_at: Option<OffsetDateTime>,
}

/// Pesanan pendaftaran `order_id` milik pasien `patient_id` (`None` bila tidak ada atau milik pasien lain).
pub(super) async fn own_order(
    pool: &PgPool,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<Option<OrderRow>, RepoError> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.care_recipient_id, o.partner_id, o.created_at,
                  s.status, a.partner_service_offer_id AS offer_id, a.service_name_snapshot AS service_name,
                  a.scheduled_start_at, a.scheduled_end_at, a.time_zone, a.check_in_code,
                  q.unit_price_idr, q.tax_pending, h.expires_at AS "hold_expires_at?"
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

/// Pemilik pesanan untuk catatan penolakan akses (TD-1642, TD-1782).
pub(super) struct OrderOwnerRow {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
}

/// Pemilik pesanan `order_id` berjenis salah satu `kinds`, tanpa syarat akun (`None` = tidak ada atau jenis lain).
/// Hanya untuk memutuskan apakah penolakan dicatat E-05 hasil gagal sesudah kueri milik pemanggil tidak menemukan
/// pesanan; isinya tidak pernah dikembalikan ke pemanggil HTTP.
pub(super) async fn order_owner(
    pool: &PgPool,
    order_id: Uuid,
    kinds: &[String],
) -> Result<Option<OrderOwnerRow>, RepoError> {
    sqlx::query_as!(
        OrderOwnerRow,
        "SELECT patient_id, care_recipient_id FROM app.patient_order \
          WHERE id = $1 AND order_kind = ANY($2)",
        order_id,
        kinds,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Filter daftar riwayat pendaftaran (US-406).
pub(super) struct ListFilter<'a> {
    pub(super) patient_id: Uuid,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: Option<&'a str>,
    /// Pesanan terakhir halaman sebelumnya (milik pasien yang sama); urutan `(created_at, id)` menurun.
    pub(super) after: Option<Uuid>,
    pub(super) fetch: i64,
}

/// Riwayat pendaftaran klinik/lab pasien, terbaru dulu. Cursor yang bukan pesanan pasien ini = halaman kosong.
pub(super) async fn list_own(
    pool: &PgPool,
    f: &ListFilter<'_>,
) -> Result<Vec<OrderRow>, RepoError> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.care_recipient_id, o.partner_id, o.created_at,
                  s.status, a.partner_service_offer_id AS offer_id, a.service_name_snapshot AS service_name,
                  a.scheduled_start_at, a.scheduled_end_at, a.time_zone, a.check_in_code,
                  q.unit_price_idr, q.tax_pending, h.expires_at AS "hold_expires_at?"
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.appointment a ON a.patient_order_id = o.id
             JOIN app.order_price_quote q ON q.patient_order_id = o.id
             LEFT JOIN app.inventory_hold h ON h.patient_order_id = o.id
            WHERE o.patient_id = $1
              AND o.order_kind IN ('clinic_registration', 'lab_registration')
              AND ($2::uuid IS NULL OR o.care_recipient_id = $2)
              AND ($3::text IS NULL OR s.status = $3)
              AND ($4::uuid IS NULL
                   OR (o.created_at, o.id) < (SELECT c.created_at, c.id FROM app.patient_order c
                                               WHERE c.id = $4 AND c.patient_id = $1))
            ORDER BY o.created_at DESC, o.id DESC
            LIMIT $5"#,
        f.patient_id,
        f.care_recipient_id,
        f.status,
        f.after,
        f.fetch,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pesanan pendaftaran terjadwal yang sudah dibayar dan belum dimulai (status "Terkonfirmasi") milik pasien.
pub(super) struct ScheduledRow {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) service_name: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) time_zone: String,
}

/// Pendaftaran klinik/lab pasien `patient_id` berstatus `confirmed`, jadwal terdekat dulu, paling banyak `fetch` baris
/// (US-1601 AC3).
pub(super) async fn confirmed_scheduled(
    pool: &PgPool,
    patient_id: Uuid,
    fetch: i64,
) -> Result<Vec<ScheduledRow>, RepoError> {
    sqlx::query_as!(
        ScheduledRow,
        r#"SELECT o.id AS order_id, o.order_number, o.order_kind, o.care_recipient_id,
                  a.service_name_snapshot AS service_name, a.scheduled_start_at, a.scheduled_end_at, a.time_zone
             FROM app.patient_order o
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.appointment a ON a.patient_order_id = o.id
            WHERE o.patient_id = $1
              AND o.order_kind IN ('clinic_registration', 'lab_registration')
              AND s.status = 'confirmed'
            ORDER BY a.scheduled_start_at ASC, o.id ASC
            LIMIT $2"#,
        patient_id,
        fetch,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Ada pesanan untuk penerima layanan `care_recipient_id` yang statusnya salah satu dari `statuses` (US-109 AC2).
/// Dibaca di transaksi pemanggil sesudah baris penerima layanan dikunci.
pub(super) async fn care_recipient_has_order_in(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    statuses: &[String],
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1
               FROM app.patient_order o
               JOIN app.order_state s ON s.patient_order_id = o.id
              WHERE o.care_recipient_id = $1
                AND s.status = ANY($2)
           ) AS "exists!""#,
        care_recipient_id,
        statuses,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Ada pesanan milik pasien `patient_id` (semua penerima layanannya, termasuk pesanan tanpa penerima) yang statusnya
/// salah satu dari `statuses` (US-207 AC3). Dibaca di transaksi pemanggil sesudah baris akun pasien dikunci.
pub(super) async fn patient_has_order_in(
    conn: &mut PgConnection,
    patient_id: Uuid,
    statuses: &[String],
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1
               FROM app.patient_order o
               JOIN app.order_state s ON s.patient_order_id = o.id
              WHERE o.patient_id = $1
                AND s.status = ANY($2)
           ) AS "exists!""#,
        patient_id,
        statuses,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Pesanan "Terkonfirmasi" yang jadwalnya dalam `(now, horizon]` dan punya lingkup pengingat PB-08 (`keys`, jarak
/// `lead_secs` detik, berpasangan) yang waktunya sudah tiba, tidak lebih awal dari saat terkonfirmasi, dan belum
/// diputuskan (US-1002). Jadwal terdekat dulu, paling banyak `fetch` ID. Aturan akhirnya tetap di
/// `domain::plan_reminders`, di transaksi yang mengunci proyeksi status.
pub(super) async fn reminder_candidates(
    pool: &PgPool,
    now: OffsetDateTime,
    horizon: OffsetDateTime,
    keys: &[String],
    lead_secs: &[i64],
    fetch: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT o.id AS "order_id!"
             FROM app.appointment a
             JOIN app.patient_order o ON o.id = a.patient_order_id
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.order_status_event e ON e.patient_order_id = o.id AND e.version = s.version
            WHERE a.scheduled_start_at > $1
              AND a.scheduled_start_at <= $2
              AND s.status = 'confirmed'
              AND EXISTS (
                    SELECT 1
                      FROM unnest($3::text[], $4::bigint[]) AS p(reminder_key, lead_secs)
                     WHERE a.scheduled_start_at - p.lead_secs::double precision * interval '1 second' <= $1
                       AND a.scheduled_start_at - p.lead_secs::double precision * interval '1 second' >= e.created_at
                       AND NOT EXISTS (SELECT 1 FROM app.order_reminder r
                                        WHERE r.patient_order_id = o.id AND r.reminder_key = p.reminder_key))
            ORDER BY a.scheduled_start_at ASC, o.id ASC
            LIMIT $5"#,
        now,
        horizon,
        keys,
        lead_secs,
        fetch,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Dari sesi konsultasi `order_ids` yang mulai `starts` (berpasangan, dibaca lewat `consultation::api`, TD-743(a)),
/// pesanan "Terkonfirmasi" yang punya lingkup pengingat PB-08 (`keys`, jarak `lead_secs` detik) yang waktunya sudah
/// tiba, tidak lebih awal dari saat terkonfirmasi, dan belum diputuskan; aturan yang sama dengan
/// [`reminder_candidates`]. Urut jadwal lalu ID, paling banyak `fetch` ID.
pub(super) async fn consultation_reminder_candidates(
    pool: &PgPool,
    now: OffsetDateTime,
    order_ids: &[Uuid],
    starts: &[OffsetDateTime],
    keys: &[String],
    lead_secs: &[i64],
    fetch: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT o.id AS "order_id!"
             FROM unnest($2::uuid[], $3::timestamptz[]) AS x(order_id, scheduled_start_at)
             JOIN app.patient_order o ON o.id = x.order_id
             JOIN app.order_state s ON s.patient_order_id = o.id
             JOIN app.order_status_event e ON e.patient_order_id = o.id AND e.version = s.version
            WHERE o.order_kind = 'consultation'
              AND s.status = 'confirmed'
              AND x.scheduled_start_at > $1
              AND EXISTS (
                    SELECT 1
                      FROM unnest($4::text[], $5::bigint[]) AS p(reminder_key, lead_secs)
                     WHERE x.scheduled_start_at - p.lead_secs::double precision * interval '1 second' <= $1
                       AND x.scheduled_start_at - p.lead_secs::double precision * interval '1 second' >= e.created_at
                       AND NOT EXISTS (SELECT 1 FROM app.order_reminder r
                                        WHERE r.patient_order_id = o.id AND r.reminder_key = p.reminder_key))
            ORDER BY x.scheduled_start_at ASC, o.id ASC
            LIMIT $6"#,
        now,
        order_ids,
        starts,
        keys,
        lead_secs,
        fetch,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Pesanan "Terkonfirmasi" yang proyeksi statusnya dikunci untuk keputusan pengingat.
pub(super) struct ReminderTarget {
    pub(super) patient_id: Uuid,
    /// Jenis pesanan (`clinic_registration`, `lab_registration`, `consultation`).
    pub(super) order_kind: String,
    /// Jadwal pendaftaran klinik/lab (`appointment`); `None` untuk konsultasi (jadwal dibaca lewat
    /// `consultation::api`).
    pub(super) appointment_start_at: Option<OffsetDateTime>,
    /// Waktu event status yang berlaku (transisi ke "Terkonfirmasi").
    pub(super) confirmed_at: OffsetDateTime,
}

/// Mengunci proyeksi status pesanan `order_id` bila masih "Terkonfirmasi" (`FOR UPDATE ... SKIP LOCKED`): transisi
/// status bersamaan (pembatalan) menunggu transaksi pengingat, atau baris dilewati bila sedang dikunci pihak lain.
/// `None` = tidak lagi "Terkonfirmasi" atau sedang dikunci (dicoba putaran berikutnya).
pub(super) async fn lock_reminder_target(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<ReminderTarget>, RepoError> {
    sqlx::query_as!(
        ReminderTarget,
        r#"SELECT o.patient_id, o.order_kind, a.scheduled_start_at AS "appointment_start_at?",
                  e.created_at AS confirmed_at
             FROM app.order_state s
             JOIN app.patient_order o ON o.id = s.patient_order_id
             LEFT JOIN app.appointment a ON a.patient_order_id = o.id
             JOIN app.order_status_event e ON e.patient_order_id = o.id AND e.version = s.version
            WHERE s.patient_order_id = $1
              AND s.status = 'confirmed'
              FOR UPDATE OF s SKIP LOCKED"#,
        order_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Lingkup pengingat yang sudah diputuskan untuk pesanan `order_id`.
pub(super) async fn recorded_reminders(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Vec<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT reminder_key FROM app.order_reminder WHERE patient_order_id = $1",
        order_id,
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(map_db)
}

/// Baris baru `order_reminder`.
pub(super) struct NewReminder<'a> {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) order_id: Uuid,
    pub(super) reminder_key: &'a str,
    pub(super) sent: bool,
    pub(super) due_at: OffsetDateTime,
    pub(super) parameter_id: Uuid,
}

/// Mencatat keputusan pengingat; `false` = lingkup itu sudah diputuskan transaksi lain (tanpa efek).
pub(super) async fn insert_reminder(
    conn: &mut PgConnection,
    r: &NewReminder<'_>,
) -> Result<bool, RepoError> {
    let n = sqlx::query!(
        "INSERT INTO app.order_reminder \
             (id, created_at, patient_order_id, reminder_key, outcome, due_at, business_parameter_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7) \
         ON CONFLICT ON CONSTRAINT uq_order_reminder_patient_order_id_reminder_key DO NOTHING",
        r.id,
        r.created_at,
        r.order_id,
        r.reminder_key,
        if r.sent { "sent" } else { "skipped" },
        r.due_at,
        r.parameter_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    Ok(n == 1)
}

/// Jumlah unit yang masih ditahan Ruang Sehat per ID slot rekanan `partner_id` di antara `slot_external_ids`
/// (TD-1080 butir 1): penahanan jenis `partner_slot` yang belum habis (`expires_at > now()`, jam database yang sama
/// dengan saringan slot katalog) milik pesanan yang masih "Menunggu pembayaran". Penahanan pesanan yang sudah
/// terbayar, kedaluwarsa, atau dibatalkan tidak dihitung. Slot tanpa penahanan berlaku tidak muncul. Hanya baca.
pub(super) async fn active_partner_slot_holds(
    pool: &PgPool,
    partner_id: Uuid,
    slot_external_ids: &[String],
) -> Result<Vec<(String, i64)>, RepoError> {
    let rows = sqlx::query!(
        r#"SELECT h.partner_slot_external_id AS "slot_external_id!", SUM(h.quantity)::bigint AS "held!"
             FROM app.inventory_hold h
             JOIN app.order_state s ON s.patient_order_id = h.patient_order_id
            WHERE h.hold_kind = 'partner_slot' AND h.partner_id = $1
              AND h.partner_slot_external_id = ANY($2::text[])
              AND h.expires_at > now() AND s.status = 'awaiting_payment'
            GROUP BY h.partner_slot_external_id"#,
        partner_id,
        slot_external_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)?;
    Ok(rows
        .into_iter()
        .map(|r| (r.slot_external_id, r.held))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: TD-775 (jenis galat koneksi terlihat di log tanpa teks galat)
    #[test]
    fn client_side_errors_have_distinct_kinds_and_no_sqlstate() {
        let cases = [
            (sqlx::Error::PoolTimedOut, "pool_timed_out"),
            (sqlx::Error::PoolClosed, "pool_closed"),
            (
                sqlx::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset)),
                "io",
            ),
            (sqlx::Error::RowNotFound, "row_not_found"),
            (sqlx::Error::Protocol("x".to_owned()), "protocol"),
        ];
        for (e, kind) in cases {
            assert_eq!(db_error_kind(&e), kind);
            assert_eq!(db_sqlstate(&e), "-");
        }
        assert!(matches!(
            map_db(sqlx::Error::PoolTimedOut),
            RepoError::Unavailable
        ));
        assert!(matches!(map_db(sqlx::Error::RowNotFound), RepoError::Other));
    }
}
