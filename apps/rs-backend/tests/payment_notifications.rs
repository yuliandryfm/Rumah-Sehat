//! Penerimaan notifikasi payment gateway (US-802 slice 1, ADR-015 butir 5, NFR-INT-04) di atas PostgreSQL
//! efemeral `scripts/db-ephemeral.sh` dengan role runtime `rs_api` (anggota `rs_app`). Verifikator DOKU
//! sungguhan dengan Secret Key sintetis; tanda tangan uji dihitung ulang di berkas ini mengikuti dokumentasi
//! DOKU [SRC-1122], bukan memanggil kode yang diuji. Jam server tetap (`FixedClock`). Tanpa variabel database,
//! test GAGAL.
//!
//! Skenario: notifikasi sah tersimpan sekali dan kiriman ulang (berurutan maupun bersamaan) idempoten; tanda
//! tangan tidak valid, `Client-Id` asing, dan replay stempel waktu lama ditolak tanpa baris dan tercatat di
//! security log; ID kejadian sama dengan isi berbeda ditolak tanpa mengubah baris tersimpan; data pembayar
//! tidak tersimpan dan rahasia tidak masuk log; notifikasi void tersimpan sebagai `unrecognized`; role
//! aplikasi tidak dapat mengubah atau menghapus log notifikasi.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use crypto::{HmacSha256Key, sha256};
use foundation::{FixedClock, Sensitive, Uuid, new_id};
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, subscriber};
use observability::{EnvSource, LogLevel};
use rs_backend::modules::payment::api::{
    DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow, NotificationHeaders,
    NotificationKind, NotificationRejection, NotificationRequest, PaymentError,
    ingest_notification,
};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

const NOW: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
const CLIENT: &str = "MCH-0001-10791114622547";
const SECRET: &str = "SK-sintetis-uji-payment-notifikasi";
const PATH: &str = "/v1/payment-gateway/doku/notifications";
const ROUTE: &str = "/v1/payment-gateway/doku/notifications";

async fn pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!(
                "RS_TEST_DB_APP_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

fn verifier() -> DokuNotificationVerifier {
    DokuNotificationVerifier::new(DokuNotificationConfig {
        client_id: CLIENT.into(),
        secret_key: Sensitive::new(SECRET.into()),
        notification_path: PATH.into(),
        freshness: FreshnessWindow::default(),
    })
    .unwrap()
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

/// Tanda tangan notifikasi DOKU non-SNAP [SRC-1122]: HMAC-SHA256 base64 atas lima baris komponen.
fn sign(secret: &str, request_id: &str, ts: &str, body: &[u8]) -> String {
    let digest = STANDARD.encode(sha256(body));
    let component = format!(
        "Client-Id:{CLIENT}\nRequest-Id:{request_id}\nRequest-Timestamp:{ts}\nRequest-Target:{PATH}\nDigest:{digest}"
    );
    let key = HmacSha256Key::for_external_secret(secret.as_bytes()).unwrap();
    format!(
        "HMACSHA256={}",
        STANDARD.encode(key.sign(component.as_bytes()))
    )
}

fn headers(request_id: &str, ts: &str, signature: String) -> NotificationHeaders {
    NotificationHeaders {
        client_id: Some(CLIENT.into()),
        request_id: Some(request_id.into()),
        request_timestamp: Some(ts.into()),
        signature: Some(Sensitive::new(signature)),
    }
}

/// Header sah untuk `body`, stempel waktu 30 detik sebelum jam server.
fn signed(request_id: &str, body: &str) -> NotificationHeaders {
    let ts = rfc3339(NOW - time::Duration::seconds(30));
    headers(
        request_id,
        &ts,
        sign(SECRET, request_id, &ts, body.as_bytes()),
    )
}

/// Badan notifikasi VA berhasil (bentuk sampel DOKU [SRC-1121]) dengan nomor VA dan data pembayar sintetis.
fn va_success(invoice: &str, amount: i64) -> String {
    format!(
        r#"{{"service": {{"id": "VIRTUAL_ACCOUNT"}}, "acquirer": {{"id": "BCA"}},
            "channel": {{"id": "VIRTUAL_ACCOUNT_BCA"}},
            "transaction": {{"status": "SUCCESS", "date": "2027-01-10T02:58:00Z",
                            "original_request_id": "00000aaa-000a-0a00-aaa0-aaaaa00001aa"}},
            "order": {{"invoice_number": "{invoice}", "amount": {amount}}},
            "virtual_account_info": {{"virtual_account_number": "0000000000000005"}},
            "customer": {{"name": "Pasien Sintetis", "email": "pasien.sintetis@contoh.invalid"}}}}"#
    )
}

async fn ingest(
    pool: &PgPool,
    h: &NotificationHeaders,
    body: &str,
) -> Result<rs_backend::modules::payment::api::Ingested, PaymentError> {
    let clock = FixedClock::new(NOW);
    ingest_notification(
        pool,
        &verifier(),
        &clock,
        ROUTE,
        NotificationRequest {
            headers: h,
            body: body.as_bytes(),
        },
    )
    .await
}

async fn rows_for(pool: &PgPool, request_id: &str) -> i64 {
    sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM app.payment_gateway_notification WHERE gateway_event_id = $1",
    )
    .bind(format!("doku:{request_id}"))
    .fetch_one(pool)
    .await
    .unwrap()
}

fn capture() -> (MemorySink, MemorySink, tracing::subscriber::DefaultGuard) {
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(
        Component::Api,
        LogLevel::Info,
        Arc::new(FixedClock::new(NOW)),
    )
    .with_sinks(
        Arc::new(app.clone()) as Arc<dyn LogSink>,
        Arc::new(sec.clone()) as Arc<dyn LogSink>,
    );
    (
        app,
        sec,
        tracing::subscriber::set_default(subscriber(layer)),
    )
}

fn rid() -> String {
    new_id().to_string()
}

// trace: US-802 AC2
#[tokio::test]
async fn valid_notification_is_stored_once_and_redelivery_is_idempotent() {
    let pool = pool().await;
    let id = rid();
    let invoice = format!("INV-{}", &id[..8]);
    let body = va_success(&invoice, 150_000);
    let h = signed(&id, &body);

    let first = ingest(&pool, &h, &body).await.unwrap();
    assert_eq!(first.kind, NotificationKind::PaymentSucceeded);
    assert!(!first.duplicate);

    for _ in 0..3 {
        let again = ingest(&pool, &h, &body).await.unwrap();
        assert!(again.duplicate);
        assert_eq!(again.notification_id, first.notification_id);
    }
    assert_eq!(rows_for(&pool, &id).await, 1);

    let (event_type, payment_ref, amount): (String, Option<String>, Option<i64>) = sqlx::query_as(
        "SELECT event_type, gateway_payment_ref, amount_idr FROM app.payment_gateway_notification WHERE id = $1",
    )
    .bind(first.notification_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event_type, "payment_succeeded");
    assert_eq!(payment_ref.as_deref(), Some(invoice.as_str()));
    assert_eq!(amount, Some(150_000));
}

// trace: US-802 AC2 (notifikasi bersamaan dari percobaan ulang penyedia)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_redeliveries_store_exactly_one_row() {
    let pool = pool().await;
    let id = rid();
    let body = va_success("INV-BERSAMAAN", 75_000);
    let h = signed(&id, &body);
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (pool, h, body) = (pool.clone(), h.clone(), body.clone());
        tasks.push(tokio::spawn(async move { ingest(&pool, &h, &body).await }));
    }
    let mut ids = Vec::new();
    let mut fresh = 0;
    for t in tasks {
        let r = t.await.unwrap().unwrap();
        if !r.duplicate {
            fresh += 1;
        }
        ids.push(r.notification_id);
    }
    assert_eq!(fresh, 1, "tepat satu kiriman menyimpan baris");
    assert!(ids.iter().all(|x| *x == ids[0]));
    assert_eq!(rows_for(&pool, &id).await, 1);
}

#[tokio::test]
async fn invalid_signature_is_rejected_logged_and_not_stored() {
    let pool = pool().await;
    let (app, sec, _guard) = capture();
    let id = rid();
    let body = va_success("INV-PALSU", 150_000);
    let ts = rfc3339(NOW - time::Duration::seconds(30));
    let forged = headers(
        &id,
        &ts,
        sign("SK-tebakan-penyerang", &id, &ts, body.as_bytes()),
    );

    let err = ingest(&pool, &forged, &body).await.unwrap_err();
    assert!(matches!(
        err,
        PaymentError::NotificationRejected(NotificationRejection::InvalidSignature)
    ));
    // Isi diubah setelah ditandatangani (nominal dinaikkan).
    let h = signed(&id, &body);
    let tampered = body.replace("150000", "1");
    let err = ingest(&pool, &h, &tampered).await.unwrap_err();
    assert!(matches!(
        err,
        PaymentError::NotificationRejected(NotificationRejection::InvalidSignature)
    ));
    assert_eq!(rows_for(&pool, &id).await, 0);

    let sec = sec.text();
    assert_eq!(sec.matches("webhook_signature_invalid").count(), 2, "{sec}");
    assert!(sec.contains(ROUTE));
    let all = format!("{sec}{}", app.text());
    for leaked in [SECRET, "HMACSHA256=", "0000000000000005", "Pasien Sintetis"] {
        assert!(!all.contains(leaked), "{leaked} bocor ke log");
    }
}

#[tokio::test]
async fn unknown_client_is_rejected_and_logged() {
    let pool = pool().await;
    let (_app, sec, _guard) = capture();
    let id = rid();
    let body = va_success("INV-KLIEN", 10_000);
    let mut h = signed(&id, &body);
    h.client_id = Some("MCH-MERCHANT-LAIN".into());
    let err = ingest(&pool, &h, &body).await.unwrap_err();
    assert!(matches!(
        err,
        PaymentError::NotificationRejected(NotificationRejection::UnknownClient)
    ));
    assert_eq!(rows_for(&pool, &id).await, 0);
    assert!(sec.text().contains("webhook_signature_invalid"));
}

// Replay: kiriman sah yang direkam lalu diputar ulang setelah jendela kesegaran ditolak, walau tanda
// tangannya sah dan ID kejadiannya belum pernah tersimpan.
#[tokio::test]
async fn replay_with_stale_timestamp_is_rejected_without_storing() {
    let pool = pool().await;
    let (_app, sec, _guard) = capture();
    let id = rid();
    let body = va_success("INV-REPLAY", 150_000);
    let old = rfc3339(NOW - time::Duration::hours(13) - time::Duration::seconds(1));
    let h = headers(&id, &old, sign(SECRET, &id, &old, body.as_bytes()));
    let err = ingest(&pool, &h, &body).await.unwrap_err();
    assert!(matches!(
        err,
        PaymentError::NotificationRejected(NotificationRejection::StaleTimestamp)
    ));
    assert_eq!(rows_for(&pool, &id).await, 0);
    let sec = sec.text();
    assert!(
        sec.contains("webhook_anomaly") && sec.contains("stale_timestamp"),
        "{sec}"
    );
    assert!(!sec.contains("webhook_signature_invalid"), "{sec}");
}

#[tokio::test]
async fn same_event_id_with_different_content_is_a_conflict_and_keeps_the_original() {
    let pool = pool().await;
    let (_app, sec, _guard) = capture();
    let id = rid();
    let body = va_success("INV-ASLI", 150_000);
    let first = ingest(&pool, &signed(&id, &body), &body).await.unwrap();

    let other = va_success("INV-ASLI", 999_000);
    let err = ingest(&pool, &signed(&id, &other), &other)
        .await
        .unwrap_err();
    assert!(matches!(err, PaymentError::NotificationConflict));

    let amount: Option<i64> =
        sqlx::query_scalar("SELECT amount_idr FROM app.payment_gateway_notification WHERE id = $1")
            .bind(first.notification_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(amount, Some(150_000));
    assert_eq!(rows_for(&pool, &id).await, 1);
    assert!(sec.text().contains("content_conflict"), "{}", sec.text());
}

#[tokio::test]
async fn payer_data_is_never_stored() {
    let pool = pool().await;
    let id = rid();
    let body = va_success("INV-PRIVASI", 50_000);
    let r = ingest(&pool, &signed(&id, &body), &body).await.unwrap();
    let stored: Value = sqlx::query_scalar(
        "SELECT payload_sanitized FROM app.payment_gateway_notification WHERE id = $1",
    )
    .bind(r.notification_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    let text = stored.to_string();
    for forbidden in [
        "0000000000000005",
        "Pasien Sintetis",
        "pasien.sintetis",
        "virtual_account",
        "customer",
    ] {
        assert!(!text.contains(forbidden), "{forbidden} tersimpan: {text}");
    }
    assert_eq!(stored["order_amount"], 50_000);
    assert_eq!(stored["transaction_status"], "SUCCESS");
}

#[tokio::test]
async fn void_notification_is_stored_as_unrecognized() {
    let pool = pool().await;
    let id = rid();
    let body = r#"{"order": {"invoice_number": "INV-VOID", "amount": 5000},
                   "transaction": {"status": "VOIDED", "date": "2027-01-10T02:58:00Z"},
                   "service": {"id": "CREDIT_CARD"},
                   "card_payment": {"masked_card_number": "000000******0000"}}"#;
    let r = ingest(&pool, &signed(&id, body), body).await.unwrap();
    assert_eq!(r.kind, NotificationKind::Unrecognized);
    let (event_type, payload): (String, Value) = sqlx::query_as(
        "SELECT event_type, payload_sanitized FROM app.payment_gateway_notification WHERE id = $1",
    )
    .bind(r.notification_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(event_type, "unrecognized");
    assert!(!payload.to_string().contains("000000******"));
}

#[tokio::test]
async fn application_role_cannot_update_delete_or_truncate_notifications() {
    let pool = pool().await;
    let id = rid();
    let body = va_success("INV-IMMUTABLE", 20_000);
    let r = ingest(&pool, &signed(&id, &body), &body).await.unwrap();
    let target: Uuid = r.notification_id;
    for sql in [
        "UPDATE app.payment_gateway_notification SET amount_idr = 1 WHERE id = $1",
        "DELETE FROM app.payment_gateway_notification WHERE id = $1",
    ] {
        let err = sqlx::query(sql).bind(target).execute(&pool).await;
        assert!(err.is_err(), "{sql} harus ditolak");
    }
    let err = sqlx::query("TRUNCATE app.payment_gateway_notification")
        .execute(&pool)
        .await;
    assert!(err.is_err(), "TRUNCATE harus ditolak");
    let amount: Option<i64> =
        sqlx::query_scalar("SELECT amount_idr FROM app.payment_gateway_notification WHERE id = $1")
            .bind(target)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(amount, Some(20_000));
}

// Review B-1/B-2: sampel resmi QRIS (`20000.00`) dan Direct Debit (tanggal tanpa zona) tersimpan sebagai sukses.
#[tokio::test]
async fn official_qris_and_direct_debit_samples_are_stored_as_paid() {
    let pool = pool().await;
    for (body, amount) in [
        (include_str!("fixtures/doku/23_qris.json"), 20_000_i64),
        (include_str!("fixtures/doku/21_direct_debit.json"), 90_000),
    ] {
        let id = rid();
        let r = ingest(&pool, &signed(&id, body), body).await.unwrap();
        assert_eq!(r.kind, NotificationKind::PaymentSucceeded);
        let stored: Option<i64> = sqlx::query_scalar(
            "SELECT amount_idr FROM app.payment_gateway_notification WHERE id = $1",
        )
        .bind(r.notification_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, Some(amount));
    }
}

#[tokio::test]
async fn unreadable_signed_body_is_stored_once_without_content_and_alerts() {
    let pool = pool().await;
    let (app, sec, _guard) = capture();
    let id = rid();
    let body = "bukan json 4000000000000002";
    let h = signed(&id, body);
    let first = ingest(&pool, &h, body).await.unwrap();
    assert_eq!(first.kind, NotificationKind::Unrecognized);
    assert!(ingest(&pool, &h, body).await.unwrap().duplicate);
    assert_eq!(rows_for(&pool, &id).await, 1);
    let payload: Value = sqlx::query_scalar(
        "SELECT payload_sanitized FROM app.payment_gateway_notification WHERE id = $1",
    )
    .bind(first.notification_id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(payload, serde_json::json!({}));
    assert!(sec.text().contains("unreadable_content"), "{}", sec.text());
    assert!(!format!("{}{}", sec.text(), app.text()).contains("4000000000000002"));
}

// NUL di teks tidak boleh menjadi galat basis data yang membuat penyedia mengirim ulang terus.
#[tokio::test]
async fn nul_in_text_is_stored_as_unrecognized_not_a_database_error() {
    let pool = pool().await;
    let id = rid();
    let body = r#"{"order": {"invoice_number": "INV\u0000", "amount": 1}, "transaction": {"status": "SUCCESS"}}"#;
    let r = ingest(&pool, &signed(&id, body), body).await.unwrap();
    assert_eq!(r.kind, NotificationKind::Unrecognized);
}

#[tokio::test]
async fn created_at_is_always_server_time() {
    let pool = pool().await;
    // Nilai mundur dan maju sama-sama diganti; now() = waktu transaksi, jadi persis sama dalam satu pernyataan.
    for forced in ["2000-01-01T00:00:00Z", "2999-01-01T00:00:00Z"] {
        let id = new_id();
        let (created, server_now): (OffsetDateTime, OffsetDateTime) = sqlx::query_as(
            "INSERT INTO app.payment_gateway_notification \
               (id, created_at, gateway_event_id, event_type, payload_sanitized) \
             VALUES ($1, $2::text::timestamptz, $3, 'unrecognized', '{}') \
             RETURNING created_at, now()",
        )
        .bind(id)
        .bind(forced)
        .bind(format!("doku:{id}"))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(created, server_now, "{forced}");
    }
}

#[tokio::test]
async fn database_outage_is_an_error_not_an_acceptance() {
    let pool = pool().await;
    let id = rid();
    let body = va_success("INV-DB-MATI", 1_000);
    pool.close().await;
    let err = ingest(&pool, &signed(&id, &body), &body).await.unwrap_err();
    assert!(matches!(err, PaymentError::Database));
}

// Digest: header tetap, badan diubah (nominal, invoice, spasi, atau dipotong) ditolak dan tidak tersimpan.
#[tokio::test]
async fn changed_body_with_unchanged_headers_is_rejected_and_not_stored() {
    let pool = pool().await;
    let (_app, sec, _guard) = capture();
    let id = rid();
    let body = va_success("INV-DIGEST", 150_000);
    let h = signed(&id, &body);
    let changed = [
        body.replace("150000", "150001"),
        body.replace("INV-DIGEST", "INV-LAIN"),
        format!("{body} "),
        String::new(),
    ];
    for other in &changed {
        assert_ne!(other, &body);
        let err = ingest(&pool, &h, other).await.unwrap_err();
        assert!(matches!(
            err,
            PaymentError::NotificationRejected(NotificationRejection::InvalidSignature)
        ));
    }
    assert_eq!(rows_for(&pool, &id).await, 0);
    assert_eq!(
        sec.text().matches("webhook_signature_invalid").count(),
        changed.len()
    );
}

// Request-Id terlalu panjang atau memuat CR/LF ditolak walau tanda tangannya dihitung atas nilai itu.
#[tokio::test]
async fn oversized_or_injected_request_id_is_rejected_and_not_stored() {
    let pool = pool().await;
    let body = va_success("INV-REQID", 10_000);
    for id in [
        "r".repeat(129),
        format!("{}\r\nRequest-Target:/lain", rid()),
        format!("{}\n", rid()),
        format!("{}\r", rid()),
    ] {
        let err = ingest(&pool, &signed(&id, &body), &body).await.unwrap_err();
        assert!(
            matches!(
                err,
                PaymentError::NotificationRejected(NotificationRejection::MissingOrInvalidHeader)
            ),
            "{id:?}"
        );
        assert_eq!(rows_for(&pool, &id).await, 0, "{id:?}");
    }
    // Batas tepat 128 karakter diterima.
    let id = format!("{}{}", rid(), "r".repeat(128 - 36));
    assert_eq!(id.len(), 128);
    ingest(&pool, &signed(&id, &body), &body).await.unwrap();
    assert_eq!(rows_for(&pool, &id).await, 1);
}

// Nominal pecahan atau negatif: bukti tersimpan tanpa nominal, tidak pernah `payment_succeeded`.
#[tokio::test]
async fn fractional_or_negative_amount_is_stored_without_amount_and_never_as_paid() {
    let pool = pool().await;
    let (_app, sec, _guard) = capture();
    let amounts = [
        "150000.5",
        "150000.01",
        "150000.0000000000001",
        "-150000",
        "-150000.00",
    ];
    for amount in amounts {
        let id = rid();
        let body = va_success("INV-NOMINAL", 150_000)
            .replace("\"amount\": 150000", &format!("\"amount\": {amount}"));
        assert!(body.contains(amount));
        let r = ingest(&pool, &signed(&id, &body), &body).await.unwrap();
        let (event_type, stored, payload): (String, Option<i64>, Value) = sqlx::query_as(
            "SELECT event_type, amount_idr, payload_sanitized FROM app.payment_gateway_notification WHERE id = $1",
        )
        .bind(r.notification_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(event_type, "unrecognized", "{amount}");
        assert_eq!(stored, None, "{amount}");
        assert!(payload.get("order_amount").is_none(), "{amount}");
    }
    assert_eq!(
        sec.text().matches("unreadable_content").count(),
        amounts.len()
    );
}
