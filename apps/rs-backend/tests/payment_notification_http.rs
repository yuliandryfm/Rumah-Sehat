//! Rute notifikasi payment gateway `POST /webhook/doku/payment-notifications` (CR-057 Paket 2A, TD-126; ADR-033) di
//! atas PostgreSQL efemeral (`bash scripts/db-ephemeral.sh cargo test ...`) dengan role runtime `rs_api`. Router
//! lengkap (`build_router`), verifikator DOKU sungguhan dengan Secret Key sintetis; tanda tangan uji dihitung ulang
//! di berkas ini mengikuti dokumentasi DOKU [SRC-1122]. Data sintetis.
//!
//! Skenario (ADR-033 "yang harus dijaga"): notifikasi sah tersimpan sekali bersama satu job pemroses dan kiriman
//! ulang dijawab 200 tanpa efek kedua; tanpa atau salah tanda tangan, `Client-Id` asing, stempel usang, badan
//! diubah, query string, dan header ganda dijawab 401 `2009` seragam tanpa baris; konflik isi 409 `3006` tanpa
//! mengubah baris; badan > 64 KiB 413 sebelum dibaca; badan lambat 400; batas laju 429; rute tanpa konfigurasi 404;
//! notifikasi gagal dan isi tak terbaca ber-HMAC sah tersimpan tanpa job; jawaban tidak memuat data.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;

use authz::DenialSink;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::{Resp, TestKeys};
use crypto::{HmacSha256Key, sha256};
use foundation::{FixedClock, Sensitive, SystemClock, Uuid, new_id};
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::payment::api::{
    DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow, PaymentNotificationServices,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration as StdDuration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const NOW: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
const CLIENT: &str = "MCH-0001-10791114622547";
const SECRET: &str = "SK-sintetis-uji-rute-notifikasi";
const ROUTE: &str = "/webhook/doku/payment-notifications";
const ROOMY: RateBudget = RateBudget {
    per_source: 10_000,
    global: 10_000,
};

struct World {
    addr: SocketAddr,
    db: PgPool,
}

async fn world_with(services: Option<PaymentNotificationServices>) -> World {
    let db = files::app_pool().await;
    let keys = TestKeys::generate();
    let storage = Arc::new(common::unused_file_storage());
    let mut state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: db.clone(),
            clock: Arc::new(FixedClock::new(NOW)),
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(db.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    );
    if let Some(s) = services {
        state = state.with_payment_notifications(s);
    }
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(db.clone());
    let denials = DenialSink::start(16, 1, None).unwrap();
    let router = build_router(state, auth, directory.clone(), directory, denials).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        router
            .serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
    });
    World { addr, db }
}

fn services(rate: RateBudget) -> PaymentNotificationServices {
    let verifier = DokuNotificationVerifier::new(DokuNotificationConfig {
        client_id: CLIENT.into(),
        secret_key: Sensitive::new(SECRET.into()),
        notification_path: ROUTE.into(),
        freshness: FreshnessWindow::default(),
    })
    .unwrap();
    PaymentNotificationServices::new(Arc::new(verifier), rate, 8)
}

async fn world() -> World {
    world_with(Some(services(ROOMY))).await
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

/// Tanda tangan notifikasi DOKU non-SNAP [SRC-1122].
fn sign(secret: &str, client: &str, request_id: &str, ts: &str, body: &[u8]) -> String {
    let digest = STANDARD.encode(sha256(body));
    let component = format!(
        "Client-Id:{client}\nRequest-Id:{request_id}\nRequest-Timestamp:{ts}\nRequest-Target:{ROUTE}\nDigest:{digest}"
    );
    let key = HmacSha256Key::for_external_secret(secret.as_bytes()).unwrap();
    format!(
        "HMACSHA256={}",
        STANDARD.encode(key.sign(component.as_bytes()))
    )
}

fn header_lines(client: &str, request_id: &str, ts: &str, signature: &str) -> Vec<String> {
    vec![
        "Content-Type: application/json".to_owned(),
        format!("Client-Id: {client}"),
        format!("Request-Id: {request_id}"),
        format!("Request-Timestamp: {ts}"),
        format!("Signature: {signature}"),
    ]
}

/// Header sah untuk `body`, stempel 30 detik sebelum jam server.
fn signed(request_id: &str, body: &str) -> Vec<String> {
    let ts = rfc3339(NOW - time::Duration::seconds(30));
    let sig = sign(SECRET, CLIENT, request_id, &ts, body.as_bytes());
    header_lines(CLIENT, request_id, &ts, &sig)
}

async fn post(w: &World, path: &str, headers: &[String], body: &[u8]) -> Resp {
    let h: Vec<&str> = headers.iter().map(String::as_str).collect();
    common::request_with_body(w.addr, "POST", path, &h, Some(body)).await
}

fn random_suffix() -> String {
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn corporate_ref() -> String {
    format!("KP-270110-{}", random_suffix())
}

fn success_body(invoice: &str, amount: i64) -> String {
    format!(
        r#"{{"service":{{"id":"VIRTUAL_ACCOUNT"}},"acquirer":{{"id":"BCA"}},"channel":{{"id":"VIRTUAL_ACCOUNT_BCA"}},
            "transaction":{{"status":"SUCCESS","date":"2027-01-10T02:58:00Z"}},
            "order":{{"invoice_number":"{invoice}","amount":{amount}}},
            "virtual_account_info":{{"virtual_account_number":"0000000000000005"}},
            "customer":{{"name":"HR Sintetis","email":"hr.sintetis@contoh.invalid"}}}}"#
    )
}

fn request_id() -> String {
    format!("req-{}", new_id())
}

async fn notification_id(db: &PgPool, request_id: &str) -> Option<Uuid> {
    sqlx::query_scalar::<_, Uuid>(
        "SELECT id FROM app.payment_gateway_notification WHERE gateway_event_id = $1",
    )
    .bind(format!("doku:{request_id}"))
    .fetch_optional(db)
    .await
    .unwrap()
}

async fn jobs_for(db: &PgPool, id: Uuid) -> Vec<(String, OffsetDateTime)> {
    sqlx::query_as::<_, (String, OffsetDateTime)>(
        "SELECT job_type, run_at FROM app.job WHERE dedupe_key = $1",
    )
    .bind(format!("payment_notification:{}", id.hyphenated()))
    .fetch_all(db)
    .await
    .unwrap()
}

fn assert_rc(r: &Resp, status: u16, rc: &str) {
    assert_eq!(r.status, status, "{}", r.body);
    assert_eq!(r.json()["metadata"]["rc"], rc, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
}

// trace: TD-126, ADR-033 butir 5-7, ADR-036 butir 7 (satu rute, idempoten, job pemroses)
#[tokio::test]
async fn valid_notification_is_stored_once_with_one_job_and_replay_gets_the_same_answer() {
    let w = world().await;
    let rid = request_id();
    let body = success_body(&corporate_ref(), 1_050_000);
    let first = post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await;
    assert_rc(&first, 200, "0000");
    // Jawaban tidak memuat data apa pun selain penanda diterima (ADR-033 butir 7).
    assert_eq!(first.json()["data"], json!({"status": "received"}));
    assert!(!first.body.contains("KP-") && !first.body.contains("1050000"));
    common::assert_sukses("POST", "/webhook/doku/payment-notifications");

    let id = notification_id(&w.db, &rid).await.unwrap();
    let jobs = jobs_for(&w.db, id).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].0, "payment_notification_process");
    // Cek status paling cepat 60 detik sesudah pembayaran [SRC-1129].
    assert_eq!(jobs[0].1, NOW + time::Duration::seconds(60));

    let again = post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await;
    assert_rc(&again, 200, "0000");
    assert_eq!(again.json()["data"], first.json()["data"]);
    assert_eq!(notification_id(&w.db, &rid).await, Some(id));
    assert_eq!(jobs_for(&w.db, id).await.len(), 1);
}

// trace: ADR-033 butir 1, 6 (jawaban seragam; tidak ada yang disimpan)
#[tokio::test]
async fn forged_foreign_stale_or_tampered_notifications_get_one_uniform_401() {
    let w = world().await;
    let body = success_body(&corporate_ref(), 1_050_000);
    let ts = rfc3339(NOW - time::Duration::seconds(30));
    let stale = rfc3339(NOW - time::Duration::hours(14));
    let future = rfc3339(NOW + time::Duration::minutes(6));
    let cases: Vec<(&str, Vec<String>, String)> = {
        let mut v = Vec::new();
        let rid = request_id();
        v.push((
            "rahasia lain",
            header_lines(
                CLIENT,
                &rid,
                &ts,
                &sign("SK-lain", CLIENT, &rid, &ts, body.as_bytes()),
            ),
            rid,
        ));
        let rid = request_id();
        v.push((
            "client asing",
            header_lines(
                "MCH-asing",
                &rid,
                &ts,
                &sign(SECRET, "MCH-asing", &rid, &ts, body.as_bytes()),
            ),
            rid,
        ));
        let rid = request_id();
        v.push((
            "stempel usang",
            header_lines(
                CLIENT,
                &rid,
                &stale,
                &sign(SECRET, CLIENT, &rid, &stale, body.as_bytes()),
            ),
            rid,
        ));
        let rid = request_id();
        v.push((
            "stempel masa depan",
            header_lines(
                CLIENT,
                &rid,
                &future,
                &sign(SECRET, CLIENT, &rid, &future, body.as_bytes()),
            ),
            rid,
        ));
        let rid = request_id();
        v.push((
            "badan diubah",
            header_lines(CLIENT, &rid, &ts, &sign(SECRET, CLIENT, &rid, &ts, b"{}")),
            rid,
        ));
        let rid = request_id();
        let mut no_sig = signed(&rid, &body);
        no_sig.retain(|h| !h.starts_with("Signature"));
        v.push(("tanpa tanda tangan", no_sig, rid));
        let rid = request_id();
        v.push((
            "tanda tangan rusak",
            header_lines(CLIENT, &rid, &ts, "HMACSHA256=%%%"),
            rid,
        ));
        v
    };
    let mut bodies = Vec::new();
    for (why, headers, rid) in cases {
        let r = post(&w, ROUTE, &headers, body.as_bytes()).await;
        assert_rc(&r, 401, "2009");
        assert_eq!(r.json()["data"], json!({}), "{why}");
        assert!(notification_id(&w.db, &rid).await.is_none(), "{why}");
        bodies.push(r.json()["metadata"].clone());
    }
    assert!(
        bodies.windows(2).all(|p| p[0] == p[1]),
        "jawaban tidak seragam"
    );
    common::assert_gagal("POST", "/webhook/doku/payment-notifications");
}

// trace: ADR-033 butir 2 (query, header ganda)
#[tokio::test]
async fn query_string_and_duplicate_signed_headers_are_rejected() {
    let w = world().await;
    let body = success_body(&corporate_ref(), 1_050_000);
    let rid = request_id();
    let r = post(
        &w,
        &format!("{ROUTE}?x=1"),
        &signed(&rid, &body),
        body.as_bytes(),
    )
    .await;
    assert_rc(&r, 401, "2009");
    assert!(notification_id(&w.db, &rid).await.is_none());

    let rid = request_id();
    let mut dup = signed(&rid, &body);
    dup.push(format!("Request-Id: {}", request_id()));
    let r = post(&w, ROUTE, &dup, body.as_bytes()).await;
    assert_rc(&r, 401, "2009");
    assert!(notification_id(&w.db, &rid).await.is_none());

    // Path lain (percent-encoding, garis miring tambahan) tidak cocok dengan rute: 404.
    let rid = request_id();
    for path in [
        "/webhook/doku/payment%2Dnotifications",
        "/webhook/doku/payment-notifications/",
        "/webhook/DOKU/payment-notifications",
    ] {
        let r = post(&w, path, &signed(&rid, &body), body.as_bytes()).await;
        assert_eq!(r.status, 404, "{path}");
    }
    assert!(notification_id(&w.db, &rid).await.is_none());
}

// trace: ADR-033 butir 6 (konflik isi = 4xx, baris asli tetap)
#[tokio::test]
async fn same_request_id_with_different_content_is_a_conflict_and_keeps_the_original() {
    let w = world().await;
    let rid = request_id();
    let invoice = corporate_ref();
    let body = success_body(&invoice, 1_050_000);
    assert_rc(
        &post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await,
        200,
        "0000",
    );
    let changed = success_body(&invoice, 1_000);
    let r = post(&w, ROUTE, &signed(&rid, &changed), changed.as_bytes()).await;
    assert_rc(&r, 409, "3006");
    let amount: Option<i64> = sqlx::query_scalar(
        "SELECT amount_idr FROM app.payment_gateway_notification WHERE gateway_event_id = $1",
    )
    .bind(format!("doku:{rid}"))
    .fetch_one(&w.db)
    .await
    .unwrap();
    assert_eq!(amount, Some(1_050_000));
}

// trace: ADR-033 butir 3 (badan dibatasi sebelum dibaca penuh)
#[tokio::test]
async fn oversized_body_is_rejected_before_it_is_read() {
    let w = world().await;
    let rid = request_id();
    let big = format!(
        "{{\"order\":{{\"invoice_number\":\"{}\",\"amount\":1}},\"pad\":\"{}\"}}",
        corporate_ref(),
        "a".repeat(70_000)
    );
    let r = post(&w, ROUTE, &signed(&rid, &big), big.as_bytes()).await;
    assert_rc(&r, 413, "1005");
    assert!(notification_id(&w.db, &rid).await.is_none());
}

// trace: ADR-033 butir 3 (batas waktu baca badan, pengirim lambat)
#[tokio::test]
async fn slow_body_is_cut_off() {
    let w = world_with(Some(
        services(ROOMY).with_body_read_timeout(StdDuration::from_millis(300)),
    ))
    .await;
    let rid = request_id();
    let body = success_body(&corporate_ref(), 1_050_000);
    let mut head = format!(
        "POST {ROUTE} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for h in signed(&rid, &body) {
        head.push_str(&h);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    let mut s = TcpStream::connect(w.addr).await.unwrap();
    s.write_all(head.as_bytes()).await.unwrap();
    s.write_all(&body.as_bytes()[..10]).await.unwrap();
    let mut buf = Vec::new();
    tokio::time::timeout(StdDuration::from_secs(5), s.read_to_end(&mut buf))
        .await
        .unwrap()
        .unwrap();
    let text = String::from_utf8_lossy(&buf);
    assert!(text.starts_with("HTTP/1.1 400"), "{text}");
    assert!(text.contains("\"1003\""), "{text}");
    assert!(notification_id(&w.db, &rid).await.is_none());
}

// trace: ADR-033 butir 4 (batas laju, jawaban non-2xx)
#[tokio::test]
async fn rate_limit_answers_429() {
    let w = world_with(Some(services(RateBudget {
        per_source: 1,
        global: 100,
    })))
    .await;
    let body = success_body(&corporate_ref(), 1_050_000);
    let rid = request_id();
    assert_rc(
        &post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await,
        200,
        "0000",
    );
    let rid2 = request_id();
    let r = post(&w, ROUTE, &signed(&rid2, &body), body.as_bytes()).await;
    assert_rc(&r, 429, "1006");
    assert!(notification_id(&w.db, &rid2).await.is_none());
}

// trace: ADR-033 butir 1 (tanpa Secret Key rute tidak aktif, tanpa mode lewati verifikasi)
#[tokio::test]
async fn route_without_configuration_is_not_found() {
    let w = world_with(None).await;
    let rid = request_id();
    let body = success_body(&corporate_ref(), 1_050_000);
    let r = post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await;
    assert_rc(&r, 404, "3001");
    assert!(notification_id(&w.db, &rid).await.is_none());
}

// trace: US-802 AC2 (FAILED tidak diproses), KEPUTUSAN-692 (isi tak terbaca disimpan sebagai bukti)
#[tokio::test]
async fn failed_and_unreadable_notifications_are_evidence_without_job() {
    let w = world().await;
    let failed = success_body(&corporate_ref(), 1_050_000).replace("SUCCESS", "FAILED");
    let unreadable = "bukan json sama sekali".to_owned();
    let unknown_ref = success_body("KP-270110-5M8RT", 1_050_000);
    for body in [failed, unreadable, unknown_ref] {
        let rid = request_id();
        let r = post(&w, ROUTE, &signed(&rid, &body), body.as_bytes()).await;
        assert_rc(&r, 200, "0000");
        let id = notification_id(&w.db, &rid).await.unwrap();
        let kind: String = sqlx::query_scalar(
            "SELECT event_type FROM app.payment_gateway_notification WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&w.db)
        .await
        .unwrap();
        // Referensi KP- yang formatnya salah tetap tersimpan dan diberi job; pemilahan di job (bukti saja).
        let expect_job = kind == "payment_succeeded";
        assert_eq!(
            jobs_for(&w.db, id).await.len(),
            usize::from(expect_job),
            "{body}"
        );
        if !expect_job {
            assert!(kind == "payment_failed" || kind == "unrecognized", "{kind}");
        }
    }
}

// trace: ADR-033 butir 8 (tidak ada rahasia atau data pembayar di jawaban)
#[tokio::test]
async fn answers_never_echo_headers_or_body() {
    let w = world().await;
    let rid = request_id();
    let body = success_body(&corporate_ref(), 1_050_000);
    let ts = rfc3339(NOW - time::Duration::seconds(30));
    let r = post(
        &w,
        ROUTE,
        &header_lines(CLIENT, &rid, &ts, "HMACSHA256=QUJD"),
        body.as_bytes(),
    )
    .await;
    assert_rc(&r, 401, "2009");
    for leaked in [
        CLIENT,
        rid.as_str(),
        "QUJD",
        "HR Sintetis",
        "0000000000000005",
    ] {
        assert!(!r.body.contains(leaked), "{leaked} bocor: {}", r.body);
    }
    let v: Value = r.json();
    assert_eq!(
        v["metadata"]["message"],
        "Notifikasi tidak dapat diverifikasi"
    );
}
