//! Satu-satunya tempat SQL modul `payment` (coding-standards §1.2); job pemroses notifikasi diantrekan lewat crate
//! `platform-jobs` di transaksi yang sama dengan penyimpanan notifikasi (CR-057 Paket 2). Tabel kelas L
//! `payment_gateway_notification` hanya `INSERT` dan `SELECT` (ADR-004, ADR-008).

use foundation::Uuid;
use serde_json::Value as Json;
use sqlx::PgConnection;

/// Baris notifikasi terverifikasi yang akan disimpan.
pub(super) struct NewNotification<'a> {
    pub(super) id: Uuid,
    pub(super) gateway_event_id: &'a str,
    pub(super) event_type: &'static str,
    pub(super) gateway_payment_ref: Option<&'a str>,
    pub(super) amount_idr: Option<i64>,
    pub(super) payload_sanitized: &'a Json,
}

/// Baris notifikasi yang sudah tersimpan (untuk perbandingan kiriman ulang).
pub(super) struct StoredNotification {
    pub(super) id: Uuid,
    pub(super) event_type: String,
    pub(super) gateway_payment_ref: Option<String>,
    pub(super) amount_idr: Option<i64>,
    pub(super) payload_sanitized: Json,
}

/// Menyimpan notifikasi; `false` bila `gateway_event_id` sudah ada (kiriman ulang). `ON CONFLICT ... DO
/// NOTHING` supaya kiriman bersamaan tidak menimbulkan galat 23505 (pola `idp_event_receipt`).
pub(super) async fn insert_notification(
    conn: &mut PgConnection,
    n: &NewNotification<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "INSERT INTO app.payment_gateway_notification \
           (id, gateway_event_id, event_type, gateway_payment_ref, amount_idr, payload_sanitized) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT ON CONSTRAINT uq_payment_gateway_notification_gateway_event_id DO NOTHING",
        n.id,
        n.gateway_event_id,
        n.event_type,
        n.gateway_payment_ref,
        n.amount_idr,
        n.payload_sanitized,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Notifikasi menurut `gateway_event_id`.
pub(super) async fn notification_by_event_id(
    conn: &mut PgConnection,
    gateway_event_id: &str,
) -> Result<Option<StoredNotification>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT id, event_type, gateway_payment_ref, amount_idr, payload_sanitized \
           FROM app.payment_gateway_notification WHERE gateway_event_id = $1",
        gateway_event_id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| StoredNotification {
        id: r.id,
        event_type: r.event_type,
        gateway_payment_ref: r.gateway_payment_ref,
        amount_idr: r.amount_idr,
        payload_sanitized: r.payload_sanitized,
    }))
}

/// Notifikasi yang dibaca job pemroses (CR-057 Paket 2C).
pub(super) struct NotificationForProcessing {
    pub(super) event_type: String,
    pub(super) gateway_payment_ref: Option<String>,
    pub(super) amount_idr: Option<i64>,
}

/// Notifikasi menurut ID baris.
pub(super) async fn notification_by_id(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<NotificationForProcessing>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT event_type, gateway_payment_ref, amount_idr \
           FROM app.payment_gateway_notification WHERE id = $1",
        id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|r| NotificationForProcessing {
        event_type: r.event_type,
        gateway_payment_ref: r.gateway_payment_ref,
        amount_idr: r.amount_idr,
    }))
}

/// Notifikasi terakhir untuk satu referensi pembayaran yang `gateway_event_id`-nya berawalan `event_prefix` (DOKU tiruan
/// KEPUTUSAN-1773: jawaban cek status simulasi dibaca dari notifikasi simulasi terakhir).
pub(super) struct LatestNotification {
    pub(super) amount_idr: Option<i64>,
    pub(super) transaction_status: Option<String>,
}

/// Lihat [`LatestNotification`].
pub(super) async fn latest_notification_for_ref(
    conn: &mut PgConnection,
    gateway_payment_ref: &str,
    event_prefix: &str,
) -> Result<Option<LatestNotification>, sqlx::Error> {
    sqlx::query_as!(
        LatestNotification,
        r#"SELECT amount_idr, payload_sanitized ->> 'transaction_status' AS "transaction_status?"
             FROM app.payment_gateway_notification
            WHERE gateway_payment_ref = $1 AND starts_with(gateway_event_id, $2)
            ORDER BY created_at DESC, id DESC
            LIMIT 1"#,
        gateway_payment_ref,
        event_prefix,
    )
    .fetch_optional(conn)
    .await
}
