//! Satu-satunya tempat SQL pesanan korporat (CR-047 Paket 2): `corporate_order` (T), `corporate_order_status_event`
//! (R), `corporate_order_state` (P), migrasi `20261206200000`. Tabel T dan R hanya `INSERT` (ADR-004, ADR-008);
//! proyeksi hanya lewat [`OrderStatusStore`] (jalur tulis status `status_flow`). Semua pembacaan HR memfilter
//! `corporate_client_id` perusahaan sesi (ADR-028 butir 1); [`order_owner`] hanya untuk pemeriksaan kepemilikan kedua
//! (`authz::corporate_object`) yang mencatat percobaan lintas perusahaan.

use super::domain::{ActorKind, CorporateOrderStatus};
use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use status_flow::{Appended, Current, StatusStore, Step};
use time::OffsetDateTime;

/// Galat repository.
#[derive(Debug)]
pub(in crate::modules::corporate) enum OrderRepoError {
    /// Galat database (pesan sqlx tidak diteruskan, dapat memuat isi baris; TD-03).
    Database,
    /// Nilai di luar CHECK database (tidak seharusnya terjadi).
    Corrupt,
    /// Pesanan tidak ada atau milik perusahaan lain.
    NotFound,
}

impl std::fmt::Display for OrderRepoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database => f.write_str("database"),
            Self::Corrupt => f.write_str("baris rusak"),
            Self::NotFound => f.write_str("pesanan tidak ditemukan"),
        }
    }
}

fn map_db(_: sqlx::Error) -> OrderRepoError {
    OrderRepoError::Database
}

/// Satu pesanan beserta status terkininya.
pub(super) struct OrderRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) partner_service_offer_id: Uuid,
    pub(super) location_kind: String,
    pub(super) onsite_address: Option<String>,
    pub(super) participant_count: i32,
    pub(super) status: String,
    /// Nama paket dan rekanan yang disalin saat konfirmasi (harga terkunci, TD-353); `None` hanya untuk pesanan tanpa
    /// harga terkunci (tidak dibuat jalur produksi; nama dibaca dari master).
    pub(super) locked_service_name: Option<String>,
    pub(super) locked_partner_name: Option<String>,
    /// Jadwal berlaku (perubahan terakhir, atau jadwal awal; US-1911, KEPUTUSAN-1791) bila sudah dijadwalkan. Hanya
    /// diisi bacaan daftar HR dan jadwal terdekat Beranda (TD-351, TD-572); bacaan detail memakai `schedule::find`.
    pub(super) starts_at: Option<OffsetDateTime>,
    pub(super) time_zone: Option<String>,
    /// Nomor pesanan `PK-YYMMDD-XXXXXX` (TD-573, KEPUTUSAN-1883); `None` hanya untuk pesanan tanpa baris nomor (tidak
    /// dibuat jalur produksi).
    pub(super) order_number: Option<String>,
}

/// Satu baris riwayat status untuk linimasa HR (tanpa pelaku dan catatan).
pub(super) struct HistoryRow {
    pub(super) to_status: String,
    pub(super) created_at: OffsetDateTime,
}

/// Pesanan perusahaan `client_id`, terbaru dulu, sesudah kursor `(after_created_at, after_id)` bila ada; bila `status`
/// ada (kode UP-80), hanya pesanan berstatus terkini itu (TD-854); bila `number` ada, hanya pesanan yang nomornya
/// memuat teks itu (TD-910; `strpos`, bukan `LIKE`, sehingga tidak ada karakter pola). Pesanan tanpa baris nomor tidak
/// cocok.
pub(super) async fn list_orders(
    pool: &PgPool,
    client_id: Uuid,
    status: Option<&str>,
    number: Option<&str>,
    after_created_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id, o.created_at, o.partner_service_offer_id, o.location_kind, o.onsite_address,
                  o.participant_count, s.status,
                  l.service_name AS "locked_service_name?", l.partner_name AS "locked_partner_name?",
                  COALESCE(ch.starts_at, sc.starts_at) AS "starts_at?",
                  COALESCE(ch.time_zone, sc.time_zone) AS "time_zone?",
                  num.order_number AS "order_number?"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           LEFT JOIN app.corporate_order_number num
             ON num.corporate_order_id = o.id AND num.corporate_client_id = o.corporate_client_id
           LEFT JOIN app.corporate_order_schedule sc
             ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE o.corporate_client_id = $1
             AND ($2::timestamptz IS NULL OR $3::uuid IS NULL OR (o.created_at, o.id) < ($2, $3))
             AND ($5::text IS NULL OR strpos(num.order_number, $5) > 0)
             AND ($6::text IS NULL OR s.status = $6)
           ORDER BY o.created_at DESC, o.id DESC
           LIMIT $4"#,
        client_id,
        after_created_at,
        after_id,
        limit,
        number,
        status,
    )
    .fetch_all(pool)
    .await
}

/// Banyaknya pesanan per status terkini.
pub(super) struct OrderStatusCountRow {
    pub(super) status: String,
    pub(super) n: i64,
}

/// Banyaknya pesanan perusahaan `client_id` per status terkini (tab status daftar pesanan HR, TD-854). Tidak
/// dipengaruhi saringan status, pencarian nomor, maupun halaman.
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

/// Pesanan Terjadwal perusahaan `client_id` yang hari pelaksanaannya (tanggal kalender di zona waktu jadwal, AB-40)
/// hari ini atau sesudahnya menurut `now`, mulai paling awal dulu, paling banyak `limit` (jadwal terdekat Beranda,
/// TD-572). Jadwal berlaku = perubahan terakhir, atau jadwal awal (KEPUTUSAN-1791). Pesanan di hari pelaksanaannya
/// tetap tampil sampai hari itu berakhir di zona lokasinya.
pub(super) async fn upcoming_scheduled(
    pool: &PgPool,
    client_id: Uuid,
    now: OffsetDateTime,
    limit: i64,
) -> Result<Vec<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"WITH eff AS (
             SELECT o.id, o.created_at, o.partner_service_offer_id, o.location_kind, o.onsite_address,
                    o.participant_count, s.status, l.service_name AS locked_service_name,
                    l.partner_name AS locked_partner_name,
                    COALESCE(ch.starts_at, sc.starts_at) AS starts_at,
                    COALESCE(ch.time_zone, sc.time_zone) AS time_zone, num.order_number
             FROM app.corporate_order o
             JOIN app.corporate_order_state s
               ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
             JOIN app.corporate_order_schedule sc
               ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
             LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
             LEFT JOIN app.corporate_order_number num
               ON num.corporate_order_id = o.id AND num.corporate_client_id = o.corporate_client_id
             LEFT JOIN LATERAL (
               SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
                WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
                ORDER BY c.revision DESC LIMIT 1) ch ON true
             WHERE o.corporate_client_id = $1 AND s.status = 'scheduled')
           SELECT id AS "id!", created_at AS "created_at!", partner_service_offer_id AS "partner_service_offer_id!",
                  location_kind AS "location_kind!", onsite_address AS "onsite_address?",
                  participant_count AS "participant_count!", status AS "status!",
                  locked_service_name AS "locked_service_name?", locked_partner_name AS "locked_partner_name?",
                  starts_at AS "starts_at?", time_zone AS "time_zone?", order_number AS "order_number?"
           FROM eff
           WHERE (starts_at AT TIME ZONE time_zone)::date >= ($2::timestamptz AT TIME ZONE time_zone)::date
           ORDER BY starts_at, id
           LIMIT $3"#,
        client_id,
        now,
        limit,
    )
    .fetch_all(pool)
    .await
}

/// Banyaknya pesanan yang memenuhi syarat [`upcoming_scheduled`] (tanpa batas).
pub(super) async fn count_upcoming_scheduled(
    pool: &PgPool,
    client_id: Uuid,
    now: OffsetDateTime,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT count(*)::bigint AS "n!"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           JOIN app.corporate_order_schedule sc
             ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE o.corporate_client_id = $1 AND s.status = 'scheduled'
             AND (COALESCE(ch.starts_at, sc.starts_at) AT TIME ZONE COALESCE(ch.time_zone, sc.time_zone))::date
                 >= ($2::timestamptz AT TIME ZONE COALESCE(ch.time_zone, sc.time_zone))::date"#,
        client_id,
        now,
    )
    .fetch_one(pool)
    .await
}

/// Perusahaan pemilik pesanan `order_id` (tanpa filter tenant; hanya untuk `authz::corporate_object`).
pub(super) async fn order_owner(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.corporate_order WHERE id = $1",
        order_id,
    )
    .fetch_optional(pool)
    .await
}

/// Rekanan pelaksana pesanan `order_id` milik perusahaan `client_id` di transaksi pemanggil (selain itu `None`).
pub(in crate::modules::corporate) async fn order_partner(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT partner_id FROM app.corporate_order WHERE id = $1 AND corporate_client_id = $2",
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Pesanan `order_id` milik perusahaan `client_id` (selain itu `None`).
pub(super) async fn find_order(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id, o.created_at, o.partner_service_offer_id, o.location_kind, o.onsite_address,
                  o.participant_count, s.status,
                  l.service_name AS "locked_service_name?", l.partner_name AS "locked_partner_name?",
                  NULL::timestamptz AS "starts_at?", NULL::text AS "time_zone?",
                  num.order_number AS "order_number?"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           LEFT JOIN app.corporate_order_number num
             ON num.corporate_order_id = o.id AND num.corporate_client_id = o.corporate_client_id
           WHERE o.id = $1 AND o.corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Riwayat status pesanan `order_id` milik perusahaan `client_id`, urut versi.
pub(super) async fn status_history(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Vec<HistoryRow>, sqlx::Error> {
    sqlx::query_as!(
        HistoryRow,
        r#"SELECT e.to_status, e.created_at
           FROM app.corporate_order_status_event e
           JOIN app.corporate_order o ON o.id = e.corporate_order_id
           WHERE e.corporate_order_id = $1 AND o.corporate_client_id = $2
           ORDER BY e.version"#,
        order_id,
        client_id,
    )
    .fetch_all(pool)
    .await
}

/// Satu pesanan untuk daftar backoffice lintas perusahaan (US-1911, TD-738 layar penjadwalan): pesanan, perusahaan
/// pemilik, rekanan pelaksana, dan jadwal berlaku bila ada (perubahan terakhir, atau jadwal awal). Tanpa harga dan data
/// peserta.
pub(super) struct BackofficeOrderRow {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_legal_name: String,
    pub(super) partner_id: Uuid,
    pub(super) partner_service_offer_id: Uuid,
    pub(super) location_kind: String,
    pub(super) onsite_address: Option<String>,
    pub(super) participant_count: i32,
    pub(super) status: String,
    pub(super) locked_service_name: Option<String>,
    pub(super) locked_partner_name: Option<String>,
    pub(super) starts_at: Option<OffsetDateTime>,
    pub(super) time_zone: Option<String>,
    pub(super) order_number: Option<String>,
}

impl BackofficeOrderRow {
    /// Bagian pesanan dalam bentuk baris HR (penyusun tampilan yang sama, [`super::service`]).
    pub(super) fn order_row(&self) -> OrderRow {
        OrderRow {
            id: self.id,
            created_at: self.created_at,
            partner_service_offer_id: self.partner_service_offer_id,
            location_kind: self.location_kind.clone(),
            onsite_address: self.onsite_address.clone(),
            participant_count: self.participant_count,
            status: self.status.clone(),
            locked_service_name: self.locked_service_name.clone(),
            locked_partner_name: self.locked_partner_name.clone(),
            starts_at: self.starts_at,
            time_zone: self.time_zone.clone(),
            order_number: self.order_number.clone(),
        }
    }
}

/// Pesanan semua perusahaan, terbaru dulu, sesudah kursor bila ada, dapat disaring menurut status terkini (`status`
/// kode UP-80) dan nomor pesanan `number` (TD-850; `strpos`, bukan `LIKE`, jadi tanpa karakter pola; pesanan tanpa
/// baris nomor tidak cocok). Hanya untuk rute backoffice (tanpa filter tenant, kebijakan rute membatasi sub-peran).
pub(super) async fn list_all_orders(
    pool: &PgPool,
    status: Option<&str>,
    number: Option<&str>,
    after_created_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<BackofficeOrderRow>, sqlx::Error> {
    sqlx::query_as!(
        BackofficeOrderRow,
        r#"SELECT o.id, o.created_at, o.corporate_client_id, c.legal_name AS company_legal_name, o.partner_id,
                  o.partner_service_offer_id, o.location_kind, o.onsite_address, o.participant_count, s.status,
                  l.service_name AS "locked_service_name?", l.partner_name AS "locked_partner_name?",
                  COALESCE(ch.starts_at, sc.starts_at) AS "starts_at?",
                  COALESCE(ch.time_zone, sc.time_zone) AS "time_zone?",
                  num.order_number AS "order_number?"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           JOIN app.corporate_client c ON c.id = o.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           LEFT JOIN app.corporate_order_number num
             ON num.corporate_order_id = o.id AND num.corporate_client_id = o.corporate_client_id
           LEFT JOIN app.corporate_order_schedule sc
             ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE ($1::text IS NULL OR s.status = $1)
             AND ($2::timestamptz IS NULL OR $3::uuid IS NULL OR (o.created_at, o.id) < ($2, $3))
             AND ($5::text IS NULL OR strpos(num.order_number, $5) > 0)
           ORDER BY o.created_at DESC, o.id DESC
           LIMIT $4"#,
        status,
        after_created_at,
        after_id,
        limit,
        number,
    )
    .fetch_all(pool)
    .await
}

/// Satu pesanan `order_id` dari perusahaan mana pun (rute backoffice), dalam bentuk baris daftar backoffice.
pub(super) async fn find_any_order(
    pool: &PgPool,
    order_id: Uuid,
) -> Result<Option<BackofficeOrderRow>, sqlx::Error> {
    sqlx::query_as!(
        BackofficeOrderRow,
        r#"SELECT o.id, o.created_at, o.corporate_client_id, c.legal_name AS company_legal_name, o.partner_id,
                  o.partner_service_offer_id, o.location_kind, o.onsite_address, o.participant_count, s.status,
                  l.service_name AS "locked_service_name?", l.partner_name AS "locked_partner_name?",
                  COALESCE(ch.starts_at, sc.starts_at) AS "starts_at?",
                  COALESCE(ch.time_zone, sc.time_zone) AS "time_zone?",
                  num.order_number AS "order_number?"
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           JOIN app.corporate_client c ON c.id = o.corporate_client_id
           LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
           LEFT JOIN app.corporate_order_number num
             ON num.corporate_order_id = o.id AND num.corporate_client_id = o.corporate_client_id
           LEFT JOIN app.corporate_order_schedule sc
             ON sc.corporate_order_id = o.id AND sc.corporate_client_id = o.corporate_client_id
           LEFT JOIN LATERAL (
             SELECT c.starts_at, c.time_zone FROM app.corporate_order_schedule_change c
              WHERE c.corporate_order_id = o.id AND c.corporate_client_id = o.corporate_client_id
              ORDER BY c.revision DESC LIMIT 1) ch ON true
           WHERE o.id = $1"#,
        order_id,
    )
    .fetch_optional(pool)
    .await
}

/// Pelaku transisi status pesanan (STD-R `actor_type`/`actor_account_id`). Pelaku rekanan (`partner_admin`,
/// `partner_system`) menunggu PT-63 (TD-350) sehingga belum ada variannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderActor {
    /// HR perusahaan (akun realm `korporat`).
    CorporateAdmin(Uuid),
    /// Admin Ruang Sehat (mis. Keuangan).
    RsAdmin(Uuid),
    /// Proses sistem.
    System,
}

impl OrderActor {
    /// Jenis pelaku untuk tabel pelaku per transisi.
    pub(in crate::modules::corporate) fn kind(self) -> ActorKind {
        match self {
            Self::CorporateAdmin(_) => ActorKind::CorporateAdmin,
            Self::RsAdmin(_) => ActorKind::RsAdmin,
            Self::System => ActorKind::System,
        }
    }

    fn columns(self) -> (&'static str, Option<Uuid>) {
        match self {
            Self::CorporateAdmin(a) => ("corporate_admin", Some(a)),
            Self::RsAdmin(a) => ("rs_admin", Some(a)),
            Self::System => ("system", None),
        }
    }
}

/// Apakah `account_id` anggota aktif (tidak dicabut) perusahaan `client_id`, di dalam transaksi pemanggil.
pub(super) async fn is_active_member(
    conn: &mut PgConnection,
    account_id: Uuid,
    client_id: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
               SELECT 1 FROM app.corporate_member
               WHERE account_id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL
           ) AS "member!""#,
        account_id,
        client_id,
    )
    .fetch_one(conn)
    .await
}

/// Penyimpanan riwayat dan proyeksi status satu pesanan di dalam transaksi pemanggil (ADR-008 butir 2-3).
pub(super) struct OrderStatusStore<'c> {
    pub(super) conn: &'c mut PgConnection,
    pub(super) order_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) event_id: Uuid,
    pub(super) actor: OrderActor,
    /// Kode alasan transisi (`reason_code`); hanya pembatalan oleh HR (`cancelled_by_company`, KEPUTUSAN-1434).
    pub(super) reason_code: Option<&'static str>,
    pub(super) correlation_id: CorrelationId,
}

impl StatusStore<CorporateOrderStatus> for OrderStatusStore<'_> {
    type Error = OrderRepoError;

    async fn current(&mut self) -> Result<Option<Current<CorporateOrderStatus>>, OrderRepoError> {
        // Pesanan wajib ada dan milik perusahaan yang diminta (review C1): selain itu NotFound, bukan "belum
        // berstatus", supaya versi 1 tidak pernah dicoba untuk pesanan perusahaan lain.
        let row = sqlx::query!(
            r#"SELECT s.status AS "status?", s.version AS "version?"
               FROM app.corporate_order o
               LEFT JOIN app.corporate_order_state s
                 ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
               WHERE o.id = $1 AND o.corporate_client_id = $2"#,
            self.order_id,
            self.corporate_client_id,
        )
        .fetch_optional(&mut *self.conn)
        .await
        .map_err(map_db)?
        .ok_or(OrderRepoError::NotFound)?;
        match (row.status, row.version) {
            (None, None) => Ok(None),
            (Some(status), Some(version)) => Ok(Some(Current {
                status: CorporateOrderStatus::parse(&status).ok_or(OrderRepoError::Corrupt)?,
                version,
            })),
            _ => Err(OrderRepoError::Corrupt),
        }
    }

    async fn append(
        &mut self,
        step: Step<CorporateOrderStatus>,
    ) -> Result<Appended, OrderRepoError> {
        // AB-36: versi yang sudah dipakai transaksi lain tidak disisipkan; status-flow mengevaluasi ulang.
        let (actor_type, actor_account_id) = self.actor.columns();
        // Hanya untuk pesanan milik perusahaan yang diminta (pertahanan berlapis atas current()).
        let n = sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id, \
                  reason_code) \
             SELECT $1, o.id, $3, $4, $5, $6, $7, $8, $10 FROM app.corporate_order o \
             WHERE o.id = $2 AND o.corporate_client_id = $9 \
             ON CONFLICT ON CONSTRAINT uq_co_status_event_corporate_order_id_version DO NOTHING",
            self.event_id,
            self.order_id,
            step.version,
            step.from.map(CorporateOrderStatus::as_str),
            step.to.as_str(),
            actor_type,
            actor_account_id,
            self.correlation_id.as_uuid(),
            self.corporate_client_id,
            self.reason_code,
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

    async fn project(&mut self, step: Step<CorporateOrderStatus>) -> Result<bool, OrderRepoError> {
        let n = if step.version == 1 {
            sqlx::query!(
                "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
                 VALUES ($1, $2, 1, $3)",
                self.order_id,
                step.to.as_str(),
                self.corporate_client_id,
            )
            .execute(&mut *self.conn)
            .await
        } else {
            sqlx::query!(
                "UPDATE app.corporate_order_state SET status = $3, version = $4, updated_at = now() \
                 WHERE corporate_order_id = $1 AND corporate_client_id = $2 AND version = $4 - 1",
                self.order_id,
                self.corporate_client_id,
                step.to.as_str(),
                step.version,
            )
            .execute(&mut *self.conn)
            .await
        }
        .map_err(map_db)?
        .rows_affected();
        Ok(n == 1)
    }
}

/// Proyeksi status pesanan yang dikunci untuk pembatalan (US-1920).
pub(super) struct LockedOrderState {
    pub(super) status: String,
    pub(super) version: i32,
}

/// Mengunci (`FOR UPDATE`) proyeksi status pesanan `order_id` milik `client_id` di transaksi pemanggil. Dipanggil
/// SESUDAH proyeksi invoice berlaku dikunci (urutan kunci modul penagihan, `billing::order_cancel`). `None` = pesanan
/// tidak ada, milik perusahaan lain, atau belum berstatus.
pub(super) async fn lock_order_state(
    conn: &mut PgConnection,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedOrderState>, sqlx::Error> {
    sqlx::query_as!(
        LockedOrderState,
        "SELECT status, version FROM app.corporate_order_state \
         WHERE corporate_order_id = $1 AND corporate_client_id = $2 \
         FOR UPDATE",
        order_id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

// ---------------------------------------------------------------- konfirmasi pesanan (CR-047 Paket 3)

/// Pesanan baru (baris `corporate_order`, US-1906 AC1). Tenant dan pembuat dari sesi HR, bukan dari permintaan.
pub(super) struct NewOrder<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) partner_service_offer_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) location_kind: &'static str,
    pub(super) onsite_address: Option<&'a str>,
    pub(super) participant_count: i32,
}

/// Menyisipkan baris pesanan di transaksi konfirmasi.
pub(super) async fn insert_order(
    conn: &mut PgConnection,
    o: &NewOrder<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                          location_kind, onsite_address, participant_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        o.id,
        o.created_by,
        o.corporate_client_id,
        o.partner_service_offer_id,
        o.partner_id,
        o.location_kind,
        o.onsite_address,
        o.participant_count,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Nama constraint unik nomor pesanan: pelanggarannya = nomor acak bentrok, diulang dengan nomor baru.
pub(super) const ORDER_NUMBER_UNIQUE: &str = "uq_co_number_order_number";

/// Tanggal WIB menurut jam database transaksi (bagian tanggal nomor `PK-`, sama dengan CHECK `ck_co_number_date` yang
/// memakai `created_at` bawaan `now()`).
pub(super) async fn db_date_wib(conn: &mut PgConnection) -> Result<time::Date, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS "d!""#)
        .fetch_one(conn)
        .await
}

/// Menyisipkan nomor pesanan di transaksi konfirmasi (TD-573). Nomor bentrok = galat database dengan constraint
/// [`ORDER_NUMBER_UNIQUE`].
pub(super) async fn insert_order_number(
    conn: &mut PgConnection,
    id: Uuid,
    created_by: Uuid,
    order_id: Uuid,
    client_id: Uuid,
    order_number: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_number (id, created_by, corporate_order_id, corporate_client_id, order_number) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        created_by,
        order_id,
        client_id,
        order_number,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Harga terkunci satu pesanan (`corporate_order_price_lock`, AB-81, KEPUTUSAN-1145): ID baris harga, margin, dan
/// tarif beserta nilainya (DD §0.8 butir 4).
pub(super) struct NewPriceLock<'a> {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) quote_id: Uuid,
    pub(super) priced_at: OffsetDateTime,
    pub(super) partner_service_offer_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) service_name: &'a str,
    pub(super) partner_name: &'a str,
    pub(super) partner_service_price_id: Uuid,
    pub(super) partner_unit_price_idr: i64,
    /// Sumber margin: tepat satu dari `margin_rule_id` dan `default_margin_id` (KEPUTUSAN-1312).
    pub(super) margin_rule_id: Option<Uuid>,
    pub(super) default_margin_id: Option<Uuid>,
    pub(super) margin_type: &'static str,
    pub(super) margin_percent_bp: Option<i32>,
    pub(super) margin_fixed_idr: Option<i64>,
    pub(super) unit_margin_idr: i64,
    pub(super) unit_price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) max_participants: i32,
    pub(super) billed_participants: i32,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: &'static str,
    pub(super) tax_rate_id: Uuid,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_base_idr: i64,
    pub(super) tax_idr: i64,
    pub(super) partner_tax_idr: i64,
    pub(super) platform_tax_idr: i64,
    pub(super) total_idr: i64,
}

/// Nama constraint unik `quote_id` (KU-05): pelanggarannya = konfirmasi ganda yang bersaing.
pub(super) const QUOTE_ID_UNIQUE: &str = "uq_co_price_lock_quote_id";

/// Menyisipkan harga terkunci di transaksi konfirmasi. `quote_id` yang sudah dipakai = galat database dengan
/// constraint [`QUOTE_ID_UNIQUE`] (transaksi pemanggil batal).
pub(super) async fn insert_price_lock(
    conn: &mut PgConnection,
    l: &NewPriceLock<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_price_lock \
             (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, \
              service_name, partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, \
              default_margin_id, margin_type, margin_percent_bp, margin_fixed_idr, unit_margin_idr, \
              unit_price_idr, min_participants, max_participants, billed_participants, subtotal_idr, tax_treatment, \
              tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, partner_tax_idr, platform_tax_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, $21, \
                 $22, $23, $24, $25, $26, $27, $28, $29, $30)",
        l.id,
        l.created_by,
        l.corporate_order_id,
        l.quote_id,
        l.priced_at,
        l.partner_service_offer_id,
        l.partner_id,
        l.service_name,
        l.partner_name,
        l.partner_service_price_id,
        l.partner_unit_price_idr,
        l.margin_rule_id,
        l.default_margin_id,
        l.margin_type,
        l.margin_percent_bp,
        l.margin_fixed_idr,
        l.unit_margin_idr,
        l.unit_price_idr,
        l.min_participants,
        l.max_participants,
        l.billed_participants,
        l.subtotal_idr,
        l.tax_treatment,
        l.tax_rate_id,
        l.tax_rate_bp,
        l.tax_base_idr,
        l.tax_idr,
        l.partner_tax_idr,
        l.platform_tax_idr,
        l.total_idr,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Baris kunci pajak per pihak (`corporate_order_tax_lock`, CR-057 Paket 1B, US-1926 AC2). Trigger database
/// mencocokkan setiap angka dengan harga terkunci dan profil yang dirujuk.
pub(super) struct NewTaxLock {
    pub(super) id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) corporate_order_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) partner_tax_profile_id: Uuid,
    pub(super) platform_tax_profile_id: Uuid,
    pub(super) platform_fee_tax_treatment_id: Uuid,
    pub(super) partner_is_pkp: bool,
    pub(super) platform_is_pkp: bool,
    pub(super) partner_tax_treatment: &'static str,
    pub(super) platform_tax_treatment: &'static str,
    pub(super) tax_rate_id: Uuid,
    pub(super) tax_rate_bp: i32,
    pub(super) partner_tax_base_idr: i64,
    pub(super) platform_tax_base_idr: i64,
    pub(super) partner_tax_idr: i64,
    pub(super) platform_tax_idr: i64,
}

/// Menyisipkan kunci pajak di transaksi konfirmasi, sesudah harga terkunci.
pub(super) async fn insert_tax_lock(
    conn: &mut PgConnection,
    t: &NewTaxLock,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.corporate_order_tax_lock \
             (id, created_by, corporate_order_id, partner_id, partner_tax_profile_id, platform_tax_profile_id, \
              platform_fee_tax_treatment_id, partner_is_pkp, platform_is_pkp, partner_tax_treatment, \
              platform_tax_treatment, tax_rate_id, tax_rate_bp, partner_tax_base_idr, platform_tax_base_idr, \
              partner_tax_idr, platform_tax_idr) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
        t.id,
        t.created_by,
        t.corporate_order_id,
        t.partner_id,
        t.partner_tax_profile_id,
        t.platform_tax_profile_id,
        t.platform_fee_tax_treatment_id,
        t.partner_is_pkp,
        t.platform_is_pkp,
        t.partner_tax_treatment,
        t.platform_tax_treatment,
        t.tax_rate_id,
        t.tax_rate_bp,
        t.partner_tax_base_idr,
        t.platform_tax_base_idr,
        t.partner_tax_idr,
        t.platform_tax_idr,
    )
    .execute(conn)
    .await
    .map(|_| ())
}

/// Pesanan yang sudah dibuat dengan satu `quote_id` (perusahaan mana pun; hanya untuk keputusan ulangan/konflik KU-05,
/// isinya tidak pernah dikirim ke pemanggil perusahaan lain).
pub(super) struct QuoteUse {
    pub(super) corporate_order_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) partner_service_offer_id: Uuid,
    pub(super) location_kind: String,
    pub(super) onsite_address: Option<String>,
}

/// Pesanan yang memakai `quote_id`, bila ada.
pub(super) async fn order_by_quote(
    pool: &PgPool,
    quote_id: Uuid,
) -> Result<Option<QuoteUse>, sqlx::Error> {
    sqlx::query_as!(
        QuoteUse,
        r#"SELECT o.id AS corporate_order_id, o.corporate_client_id, o.partner_service_offer_id, o.location_kind,
                  o.onsite_address
           FROM app.corporate_order_price_lock l
           JOIN app.corporate_order o ON o.id = l.corporate_order_id
           WHERE l.quote_id = $1"#,
        quote_id,
    )
    .fetch_optional(pool)
    .await
}

/// Rincian harga terkunci untuk HR (tanpa harga rekanan, margin, dan pembagian PPN; AB-13).
pub(super) struct LockedPriceRow {
    pub(super) priced_at: OffsetDateTime,
    pub(super) unit_price_idr: i64,
    pub(super) min_participants: i32,
    pub(super) billed_participants: i32,
    pub(super) subtotal_idr: i64,
    pub(super) tax_treatment: String,
    pub(super) tax_rate_bp: i32,
    pub(super) tax_base_idr: i64,
    pub(super) tax_idr: i64,
    pub(super) total_idr: i64,
}

/// Harga terkunci pesanan `order_id` milik perusahaan `client_id` (selain itu `None`).
pub(super) async fn locked_price(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<LockedPriceRow>, sqlx::Error> {
    sqlx::query_as!(
        LockedPriceRow,
        r#"SELECT l.priced_at, l.unit_price_idr, l.min_participants, l.billed_participants, l.subtotal_idr,
                  l.tax_treatment, l.tax_rate_bp, l.tax_base_idr, l.tax_idr, l.total_idr
           FROM app.corporate_order_price_lock l
           JOIN app.corporate_order o ON o.id = l.corporate_order_id
           WHERE l.corporate_order_id = $1 AND o.corporate_client_id = $2"#,
        order_id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}
