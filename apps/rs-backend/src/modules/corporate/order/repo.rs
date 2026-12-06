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
}

/// Satu baris riwayat status untuk linimasa HR (tanpa pelaku dan catatan).
pub(super) struct HistoryRow {
    pub(super) to_status: String,
    pub(super) created_at: OffsetDateTime,
}

/// Pesanan perusahaan `client_id`, terbaru dulu, sesudah kursor `(after_created_at, after_id)` bila ada.
pub(super) async fn list_orders(
    pool: &PgPool,
    client_id: Uuid,
    after_created_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    limit: i64,
) -> Result<Vec<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id, o.created_at, o.partner_service_offer_id, o.location_kind, o.onsite_address,
                  o.participant_count, s.status
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
           WHERE o.corporate_client_id = $1
             AND ($2::timestamptz IS NULL OR $3::uuid IS NULL OR (o.created_at, o.id) < ($2, $3))
           ORDER BY o.created_at DESC, o.id DESC
           LIMIT $4"#,
        client_id,
        after_created_at,
        after_id,
        limit,
    )
    .fetch_all(pool)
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

/// Pesanan `order_id` milik perusahaan `client_id` (selain itu `None`).
pub(super) async fn find_order(
    pool: &PgPool,
    client_id: Uuid,
    order_id: Uuid,
) -> Result<Option<OrderRow>, sqlx::Error> {
    sqlx::query_as!(
        OrderRow,
        r#"SELECT o.id, o.created_at, o.partner_service_offer_id, o.location_kind, o.onsite_address,
                  o.participant_count, s.status
           FROM app.corporate_order o
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = o.id AND s.corporate_client_id = o.corporate_client_id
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
                 (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             SELECT $1, o.id, $3, $4, $5, $6, $7, $8 FROM app.corporate_order o \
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
