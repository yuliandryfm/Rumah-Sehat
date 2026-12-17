//! Outbox integrasi keluar `integration_outbox` (DD A19.2, ADR-014 butir 4, ADR-007 butir 3; US-1403). Tabel milik
//! modul `platform` (coding-standards §1.3); satu-satunya pemakai adalah modul `integration_gateway` lewat `api`.
//!
//! Baris hanya berisi rujukan (jenis pesan + entitas), bukan isi pesan (coding-standards §5.2). Pengambilan memakai
//! sewa tanpa kolom tambahan: [`claim_integration_messages`] menaikkan `attempt_count` dan memajukan `available_at`
//! sejauh masa sewa dalam satu transaksi pendek `FOR UPDATE SKIP LOCKED` [SRC-36], sehingga pekerja lain tidak
//! mengambil baris yang sama dan baris dari pekerja yang mati diambil lagi setelah sewa habis. Pengiriman HTTP terjadi
//! di luar transaksi (KEPUTUSAN-125); hasilnya dicatat [`finish_integration_message`] atau
//! [`reschedule_integration_message`] dengan syarat `attempt_count` sama (pagar sewa).

use foundation::{CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Galat outbox tanpa isi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationOutboxError {
    /// Pool habis, tertutup, atau koneksi putus.
    Unavailable,
    /// Galat database lain.
    Database,
}

fn map_db(e: sqlx::Error) -> IntegrationOutboxError {
    if matches!(
        e,
        sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Io(_)
    ) {
        IntegrationOutboxError::Unavailable
    } else {
        IntegrationOutboxError::Database
    }
}

/// Pesan baru untuk outbox (ditulis di transaksi use case pemanggil).
#[derive(Debug, Clone)]
pub struct NewIntegrationMessage<'a> {
    /// ID unik pesan untuk rekanan (penolak duplikat, US-1403 AC2).
    pub event_id: Uuid,
    /// Rekanan tujuan.
    pub partner_id: Uuid,
    /// Jenis pesan (`^[a-z][a-z0-9_]{0,63}$`).
    pub message_type: &'a str,
    /// Jenis entitas rujukan (`^[a-z][a-z0-9_]{0,63}$`).
    pub entity_type: &'a str,
    /// ID entitas rujukan.
    pub entity_id: Uuid,
    /// Batas percobaan (jadwal mulai untuk layanan terjadwal, PB-06 untuk produk; ADR-014 butir 4).
    pub deadline_at: Option<OffsetDateTime>,
    /// ID korelasi permintaan asal.
    pub correlation_id: CorrelationId,
    /// Jam server.
    pub now: OffsetDateTime,
}

/// Menyisipkan pesan; `event_id` yang sudah ada tidak menggandakan baris (hasil `false`).
pub async fn enqueue_integration_message(
    conn: &mut PgConnection,
    m: &NewIntegrationMessage<'_>,
) -> Result<bool, IntegrationOutboxError> {
    sqlx::query!(
        "INSERT INTO app.integration_outbox \
           (id, created_at, updated_at, event_id, partner_id, message_type, entity_type, entity_id, available_at, \
            attempt_count, deadline_at, first_failed_at, status, correlation_id) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $2, 0, $8, NULL, 'pending', $9) \
         ON CONFLICT (event_id) DO NOTHING",
        foundation::new_id(),
        m.now,
        m.event_id,
        m.partner_id,
        m.message_type,
        m.entity_type,
        m.entity_id,
        m.deadline_at,
        m.correlation_id.as_uuid(),
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected() == 1)
    .map_err(map_db)
}

/// Pesan yang diambil satu pekerja (setelah `attempt_count` dinaikkan).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedIntegrationMessage {
    /// `integration_outbox.id`.
    pub id: Uuid,
    /// ID pesan untuk rekanan.
    pub event_id: Uuid,
    /// Rekanan tujuan.
    pub partner_id: Uuid,
    /// Jenis pesan.
    pub message_type: String,
    /// Jenis entitas rujukan.
    pub entity_type: String,
    /// ID entitas rujukan.
    pub entity_id: Uuid,
    /// Waktu kejadian (baris dibuat).
    pub created_at: OffsetDateTime,
    /// Nomor percobaan ini (dimulai 1); juga pagar sewa.
    pub attempt_count: i16,
    /// Batas percobaan.
    pub deadline_at: Option<OffsetDateTime>,
    /// Kegagalan pertama.
    pub first_failed_at: Option<OffsetDateTime>,
    /// ID korelasi permintaan asal.
    pub correlation_id: Uuid,
}

/// Mengambil paling banyak `limit` pesan jatuh tempo dan menyewanya sampai `now + lease`.
pub async fn claim_integration_messages(
    pool: &PgPool,
    now: OffsetDateTime,
    lease: time::Duration,
    limit: i64,
) -> Result<Vec<ClaimedIntegrationMessage>, IntegrationOutboxError> {
    let lease_until = now + lease;
    sqlx::query_as!(
        ClaimedIntegrationMessage,
        "WITH due AS ( \
           SELECT id FROM app.integration_outbox \
            WHERE status = 'pending' AND available_at <= $1 \
            ORDER BY available_at LIMIT $3 FOR UPDATE SKIP LOCKED) \
         UPDATE app.integration_outbox o \
            SET attempt_count = o.attempt_count + 1, available_at = $2, updated_at = $1 \
           FROM due WHERE o.id = due.id \
         RETURNING o.id, o.event_id, o.partner_id, o.message_type, o.entity_type, o.entity_id, o.created_at, \
                   o.attempt_count, o.deadline_at, o.first_failed_at, o.correlation_id",
        now,
        lease_until,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Status akhir pesan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IntegrationMessageFinal {
    /// Rekanan menerima.
    Delivered,
    /// Batas percobaan habis (RF-18/RF-08 oleh modul pemilik pesanan).
    Abandoned,
}

/// Menandai pesan selesai bila sewa `attempt_count` masih milik pemanggil. Hasil `false` = sewa sudah lepas.
pub async fn finish_integration_message(
    conn: &mut PgConnection,
    id: Uuid,
    attempt_count: i16,
    outcome: IntegrationMessageFinal,
    now: OffsetDateTime,
) -> Result<bool, IntegrationOutboxError> {
    let status = match outcome {
        IntegrationMessageFinal::Delivered => "delivered",
        IntegrationMessageFinal::Abandoned => "abandoned",
    };
    sqlx::query!(
        "UPDATE app.integration_outbox SET status = $3, updated_at = $4 \
          WHERE id = $1 AND attempt_count = $2 AND status = 'pending'",
        id,
        attempt_count,
        status,
        now,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected() == 1)
    .map_err(map_db)
}

/// Menjadwalkan percobaan berikutnya pada `available_at` dan mengisi `first_failed_at` bila masih kosong.
pub async fn reschedule_integration_message(
    conn: &mut PgConnection,
    id: Uuid,
    attempt_count: i16,
    available_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<bool, IntegrationOutboxError> {
    sqlx::query!(
        "UPDATE app.integration_outbox \
            SET available_at = $3, first_failed_at = coalesce(first_failed_at, $4), updated_at = $4 \
          WHERE id = $1 AND attempt_count = $2 AND status = 'pending'",
        id,
        attempt_count,
        available_at,
        now,
    )
    .execute(conn)
    .await
    .map(|r| r.rows_affected() == 1)
    .map_err(map_db)
}

/// Keadaan satu pesan untuk modul pemilik pesanan (penanda 30 menit US-402 AC3, RF-18/RF-08 setelah abandoned).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntegrationMessageState {
    /// `pending`, `delivered`, atau `abandoned`.
    pub status: String,
    /// Jumlah percobaan sejauh ini.
    pub attempt_count: i16,
    /// Kegagalan pertama.
    pub first_failed_at: Option<OffsetDateTime>,
}

/// Keadaan pesan `event_id`, bila ada.
pub async fn integration_message_state(
    pool: &PgPool,
    event_id: Uuid,
) -> Result<Option<IntegrationMessageState>, IntegrationOutboxError> {
    sqlx::query_as!(
        IntegrationMessageState,
        "SELECT status, attempt_count, first_failed_at FROM app.integration_outbox WHERE event_id = $1",
        event_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Pesan keluar terakhir satu entitas (penanda tindak lanjut Layanan Pelanggan, ADR-014 butir 4; TD-740(a)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LatestIntegrationMessage {
    /// ID entitas rujukan.
    pub entity_id: Uuid,
    /// Jenis pesan.
    pub message_type: String,
    /// `pending`, `delivered`, atau `abandoned`.
    pub status: String,
    /// Kegagalan pertama (kosong bila belum pernah gagal).
    pub first_failed_at: Option<OffsetDateTime>,
}

/// Pesan keluar terakhir (urut `created_at`, lalu `id` UUIDv7) setiap entitas `entity_ids` berjenis `entity_type`.
/// Entitas tanpa pesan tidak ada di hasil.
pub async fn latest_integration_messages(
    pool: &PgPool,
    entity_type: &str,
    entity_ids: &[Uuid],
) -> Result<Vec<LatestIntegrationMessage>, IntegrationOutboxError> {
    if entity_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        LatestIntegrationMessage,
        "SELECT DISTINCT ON (entity_id) entity_id, message_type, status, first_failed_at \
         FROM app.integration_outbox \
         WHERE entity_type = $1 AND entity_id = ANY($2) \
         ORDER BY entity_id, created_at DESC, id DESC",
        entity_type,
        entity_ids,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}
