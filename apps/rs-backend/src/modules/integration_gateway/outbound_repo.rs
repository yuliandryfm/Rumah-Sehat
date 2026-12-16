//! Query sqlx untuk integrasi keluar (US-1403): `partner_endpoint` (DD A18.2), rahasia `integration_client` (A18.1),
//! `outbound_delivery_attempt` (A18.5, hanya INSERT), dan `integration_error_log` arah keluar (A18.4, hanya INSERT).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Jenis endpoint rekanan (CHECK DD A18.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EndpointKind {
    Webhook,
    AvailabilityCheck,
}

impl EndpointKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Webhook => "webhook",
            Self::AvailabilityCheck => "availability_check",
        }
    }
}

/// Konfigurasi keluar satu rekanan: URL aktif dan rahasia penandatangan terenkripsi milik klien aktif.
pub(super) struct OutboundConfigRow {
    pub(super) url: String,
    pub(super) integration_client_id: Uuid,
    pub(super) secret_enc: Vec<u8>,
    pub(super) data_key_id: Uuid,
}

/// Rekanan di antara `partner_ids` yang punya URL `kind` aktif dan klien integrasi aktif: predikat "terkonfigurasi" yang
/// dipakai penulisan outbox ([`super::outbound_service::enqueue_partner_message`]) dan penanda pesanan korporat di
/// backoffice, supaya keduanya tidak menyimpang (TD-740(f)). Predikat WAJIB sama dengan [`outbound_config`] (pembaca
/// URL dan rahasia saat kirim).
pub(super) async fn configured_partners(
    conn: &mut PgConnection,
    partner_ids: &[Uuid],
    kind: EndpointKind,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT DISTINCT e.partner_id AS "partner_id!"
           FROM app.partner_endpoint e
           JOIN app.integration_client c ON c.partner_id = e.partner_id
          WHERE e.partner_id = ANY($1) AND e.endpoint_kind = $2 AND e.is_active AND e.deleted_at IS NULL
            AND c.status = 'active' AND c.deleted_at IS NULL"#,
        partner_ids,
        kind.as_str(),
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// URL `kind` aktif rekanan beserta rahasia klien aktifnya; `None` = belum dikonfigurasi.
pub(super) async fn outbound_config(
    conn: &mut PgConnection,
    partner_id: Uuid,
    kind: EndpointKind,
) -> Result<Option<OutboundConfigRow>, RepoError> {
    sqlx::query_as!(
        OutboundConfigRow,
        "SELECT e.url, c.id AS integration_client_id, c.webhook_signing_secret_enc AS secret_enc, c.data_key_id \
           FROM app.partner_endpoint e \
           JOIN app.integration_client c ON c.partner_id = e.partner_id \
          WHERE e.partner_id = $1 AND e.endpoint_kind = $2 AND e.is_active AND e.deleted_at IS NULL \
            AND c.status = 'active' AND c.deleted_at IS NULL",
        partner_id,
        kind.as_str(),
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Satu baris percobaan pengiriman (DD A18.5).
pub(super) struct NewAttempt<'a> {
    pub(super) created_at: OffsetDateTime,
    pub(super) event_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) message_type: &'a str,
    pub(super) attempt_no: i16,
    pub(super) outcome: &'a str,
    pub(super) http_status: Option<i16>,
}

pub(super) async fn insert_attempt(
    conn: &mut PgConnection,
    a: &NewAttempt<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.outbound_delivery_attempt \
           (id, created_at, event_id, partner_id, message_type, attempt_no, outcome, http_status) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        foundation::new_id(),
        a.created_at,
        a.event_id,
        a.partner_id,
        a.message_type,
        a.attempt_no,
        a.outcome,
        a.http_status,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Satu baris log galat keluar (DD A18.4), tanpa isi pesan atau URL.
pub(super) struct NewOutboundError<'a> {
    pub(super) created_at: OffsetDateTime,
    pub(super) partner_id: Uuid,
    /// `outbound_webhook` atau `outbound_sync_check`.
    pub(super) direction: &'a str,
    pub(super) message_type: &'a str,
    pub(super) error_code: &'a str,
    pub(super) http_status: Option<i16>,
    pub(super) detail: Option<Value>,
    pub(super) correlation_id: Uuid,
}

pub(super) async fn insert_outbound_error(
    conn: &mut PgConnection,
    e: &NewOutboundError<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.integration_error_log \
           (id, created_at, partner_id, direction, message_type, error_code, http_status, detail, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        foundation::new_id(),
        e.created_at,
        e.partner_id,
        e.direction,
        e.message_type,
        e.error_code,
        e.http_status,
        e.detail,
        e.correlation_id,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Mencatat galat keluar di koneksi pool tersendiri (di luar transaksi apa pun).
pub(super) async fn log_outbound_error(
    pool: &PgPool,
    e: &NewOutboundError<'_>,
) -> Result<(), RepoError> {
    let mut conn = pool.acquire().await.map_err(map_db)?;
    insert_outbound_error(&mut conn, e).await
}
