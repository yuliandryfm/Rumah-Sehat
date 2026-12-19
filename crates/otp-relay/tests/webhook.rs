//! Listener webhook publik WhatsApp Cloud API (TD-785, ADR-037 butir 8a): verifikasi langganan, payload bertanda tangan
//! memverifikasi tantangan, tanda tangan salah 401 sebelum badan dibaca, badan besar 413, batas laju 429, API bertoken
//! relay tidak terjangkau dari listener publik, jalur kode keluar mati (`OTP_SENDER=none`), dan log tanpa rahasia.
//! Satu test per biner: subscriber log per-thread tidak boleh bersaing dengan test lain. Rahasia uji sengaja
//! berentropi rendah dan sintetis.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use common::{Pki, raw};
use crypto::HmacSha256Key;
use foundation::{Clock, FixedClock, Sensitive};
use otp_relay::meta::MetaWebhook;
use otp_relay::reverse::{ReverseOutcome, ReverseRequest, Status, StatusRequest, meta_cloud_api};
use otp_relay::webhook::{WEBHOOK_PATH, WebhookSettings, serve_webhook};
use otp_relay::{
    BearerKey, ConfiguredSender, DisabledSender, MacKey, Purpose, Relay, RelayLimits,
    ServerSettings, serve, server_tls,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SECRET: &str = "app-secret-uji-1111";
const VERIFY: &str = "verify-token-uji-sintetis-0000000000";
const BEARER: &str = "token-uji-0123456789-0123456789-abcdef";
const ACC: &str = "01890000-0000-7000-8000-000000000001";
const PHONE: &str = "+6281234567890";
const NOW: i64 = 1_796_000_000;

fn limits() -> RelayLimits {
    RelayLimits {
        per_account: 100,
        per_number: 100,
        numbers_per_account: 3,
        global_per_minute: 100,
    }
}

fn key() -> MacKey {
    MacKey::new("k1", &STANDARD.encode([9u8; 32])).unwrap()
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sign(body: &[u8]) -> String {
    let tag = HmacSha256Key::for_external_secret(SECRET.as_bytes())
        .unwrap()
        .sign(body);
    format!("sha256={}", hexs(&tag))
}

/// Payload pesan teks masuk berbentuk contoh dokumentasi Meta (nilai sintetis).
fn payload(messages: &serde_json::Value) -> String {
    serde_json::json!({
        "object": "whatsapp_business_account",
        "entry": [{
            "id": "1111111111",
            "changes": [{
                "field": "messages",
                "value": {
                    "messaging_product": "whatsapp",
                    "metadata": { "display_phone_number": "6281100000000", "phone_number_id": "2222222222" },
                    "messages": messages
                }
            }]
        }]
    })
    .to_string()
}

fn text(from: &str, id: Option<&str>, body: &str) -> serde_json::Value {
    let mut m = serde_json::json!({
        "from": from,
        "timestamp": NOW.to_string(),
        "type": "text",
        "text": { "body": body }
    });
    if let Some(id) = id {
        m["id"] = serde_json::Value::String(id.to_string());
    }
    m
}

/// Satu permintaan HTTP mentah (tanpa TLS: listener publik di belakang Caddy).
async fn http(port: u16, request: &[u8]) -> (u16, String) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    // Server boleh menjawab dan menutup sebelum seluruh badan terkirim (413): galat tulis diabaikan.
    let _ = s.write_all(request).await;
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8_lossy(&out).into_owned();
    let status = text.split(' ').nth(1).unwrap_or("0").parse().unwrap_or(0);
    (status, text)
}

fn post(path: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\n{headers}Content-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn get(path_and_query: &str) -> Vec<u8> {
    format!("GET {path_and_query} HTTP/1.1\r\nHost: localhost\r\n\r\n").into_bytes()
}

fn issue(relay: &Relay<ConfiguredSender>, binding: &[u8; 32]) -> (String, String) {
    let r = ReverseRequest {
        realm: "korporat".into(),
        account_ref: ACC.into(),
        expected_sender: PHONE.into(),
        purpose: Purpose::Login,
        binding_sha256: hexs(&crypto::sha256(binding)),
    };
    match relay.reverse_challenge(&r).unwrap() {
        ReverseOutcome::Issued(c) => (c.challenge_id, c.token),
        o => panic!("{}", o.class()),
    }
}

fn status(relay: &Relay<ConfiguredSender>, id: &str, binding: &[u8; 32]) -> Status {
    relay
        .reverse_status(&StatusRequest {
            challenge_id: id.into(),
            binding: hexs(binding),
        })
        .unwrap()
}

// trace: TD-785, ADR-037 butir 8a; SRC-1983 (GET verifikasi, tanda tangan), SRC-1982 (batas 3 MB)
#[tokio::test(flavor = "current_thread")]
async fn public_webhook_listener_contract() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let (app, sec) = (MemorySink::default(), MemorySink::default());
    let log_clock = FixedClock::new(time::OffsetDateTime::UNIX_EPOCH);
    let layer = JsonLogLayer::new(Component::OtpRelay, LogLevel::Trace, Arc::new(log_clock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()),
        );
    let _guard = set_default_for_test(layer);

    // Relay production-like: kode keluar mati, pesan masuk dari Meta.
    let relay = Relay::new(key(), ConfiguredSender::Disabled(DisabledSender), limits())
        .unwrap()
        .with_reverse(meta_cloud_api(), limits())
        .unwrap();
    let relay = Arc::new(relay);
    let verifier = relay.reverse_shared().unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock::new(
        time::OffsetDateTime::from_unix_timestamp(NOW + 2).unwrap(),
    ));
    let hook = MetaWebhook::from_config(SECRET.as_bytes(), VERIFY.as_bytes()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = WebhookSettings {
        max_connections: 8,
        connection_timeout: Duration::from_secs(5),
        summary_log_interval: Duration::from_millis(50),
        posts_per_minute: 8,
        gets_per_minute: 5,
        body_read_timeout: Duration::from_secs(2),
    };
    let server = tokio::spawn(serve_webhook(listener, hook, verifier, clock, settings));

    // GET verifikasi langganan: token benar = 200 berisi challenge (text/plain); selain itu 403.
    let ok = format!(
        "{WEBHOOK_PATH}?hub.mode=subscribe&hub.challenge=1158201444&hub.verify_token={VERIFY}"
    );
    let (s, t) = http(port, &get(&ok)).await;
    assert_eq!(s, 200);
    assert!(t.ends_with("\r\n\r\n1158201444"), "{t}");
    assert!(t.contains("text/plain"));
    for bad in [
        format!("{WEBHOOK_PATH}?hub.mode=subscribe&hub.challenge=1&hub.verify_token=salah"),
        format!(
            "{WEBHOOK_PATH}?hub.mode=subscribe&hub.challenge=%3Cx%3E&hub.verify_token={VERIFY}"
        ),
        format!(
            "{WEBHOOK_PATH}?hub.mode=subscribe&hub.challenge=1&hub.verify_token={VERIFY}&hub.verify_token={VERIFY}"
        ),
        WEBHOOK_PATH.to_string(),
    ] {
        let (s, t) = http(port, &get(&bad)).await;
        assert_eq!(s, 403, "{bad}");
        assert!(!t.contains(VERIFY));
    }
    // Batas GET (5 per menit, sudah 5): 429 dengan Retry-After.
    let (s, t) = http(port, &get(&ok)).await;
    assert_eq!(s, 429);
    assert!(t.to_ascii_lowercase().contains("retry-after: 60"));

    // API bertoken relay tidak ada di listener publik, walau token pembawa sah dikirim.
    let auth = format!("Authorization: Bearer {BEARER}\r\n");
    for path in [
        "/otp/v1/challenges",
        "/otp/v1/reverse-challenges",
        "/otp/v1/reverse-challenges/status",
        "/otp/v1/simulator/inbound-messages",
        "/v1/webhooks/whatsapp/inbound/",
        "/V1/webhooks/whatsapp/inbound",
        "/",
    ] {
        let (s, _) = http(port, &post(path, &auth, "{}")).await;
        assert_eq!(s, 404, "{path}");
    }
    let (s, _) = http(
        port,
        format!("PUT {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n")
            .as_bytes(),
    )
    .await;
    assert_eq!(s, 404);

    // Payload bertanda tangan sah dari nomor terdaftar: tantangan terverifikasi. Satu butir tanpa `id` di batch
    // yang sama tidak menggugurkan butir lain (meta.rs:113 lama).
    let binding = [5u8; 32];
    let (id, token) = issue(&relay, &binding);
    let body = payload(&serde_json::json!([
        text("6281234567890", None, &token),
        text(
            "6281234567890",
            Some("wamid.uji-webhook-1"),
            &format!("Kode verifikasi Ruang Sehat: {token}")
        ),
    ]));
    let sig = format!("X-Hub-Signature-256: {}\r\n", sign(body.as_bytes()));

    // Tanda tangan salah, tidak ada, salah bentuk, atau ganda: 401, tantangan tetap menunggu.
    let wrong = format!(
        "X-Hub-Signature-256: {}\r\n",
        sign(body.replacen("RS-", "rs-", 1).as_bytes())
    );
    for headers in [
        wrong.clone(),
        String::new(),
        "X-Hub-Signature-256: sha1=00\r\n".to_string(),
        format!("{sig}{sig}"),
    ] {
        let (s, t) = http(port, &post(WEBHOOK_PATH, &headers, &body)).await;
        assert_eq!(s, 401, "{headers}");
        assert!(!t.contains("RS-"));
    }
    assert!(matches!(
        status(&relay, &id, &binding),
        Status::Pending { .. }
    ));

    // Header tanda tangan salah bentuk ditolak SEBELUM badan dibaca: Content-Length besar tanpa badan dijawab
    // langsung (tanpa menunggu badan yang tidak pernah dikirim).
    let started = std::time::Instant::now();
    let (s, _) = http(
        port,
        format!("POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 1000\r\n\r\n")
            .as_bytes(),
    )
    .await;
    assert_eq!(s, 401);
    assert!(started.elapsed() < Duration::from_secs(4));

    // Content-Length melebihi 3 MiB: 413 sebelum badan dibaca.
    let big = otp_relay::meta::MAX_WEBHOOK_BODY + 1;
    let (s, _) = http(
        port,
        format!(
            "POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\n{sig}Content-Length: {big}\r\n\r\n"
        )
        .as_bytes(),
    )
    .await;
    assert_eq!(s, 413);
    // Badan chunked (tanpa Content-Length) yang melewati batas saat dibaca: 413.
    let mut chunked = format!(
        "POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\n{sig}Transfer-Encoding: chunked\r\n\r\n"
    )
    .into_bytes();
    for size in [otp_relay::meta::MAX_WEBHOOK_BODY, 1] {
        chunked.extend_from_slice(format!("{size:x}\r\n").as_bytes());
        chunked.extend(std::iter::repeat_n(b'a', size));
        chunked.extend_from_slice(b"\r\n");
    }
    chunked.extend_from_slice(b"0\r\n\r\n");
    let (s, _) = http(port, &chunked).await;
    assert_eq!(s, 413);

    // Sah: 200, tantangan terverifikasi, bukti untuk Keycloak tersedia sekali.
    let (s, t) = http(port, &post(WEBHOOK_PATH, &sig, &body)).await;
    assert_eq!(s, 200, "{t}");
    assert!(matches!(
        status(&relay, &id, &binding),
        Status::Verified { .. }
    ));
    // Coba ulang Meta (badan sama): tetap 200 (duplikat, tidak diproses ulang).
    let (s, _) = http(port, &post(WEBHOOK_PATH, &sig, &body)).await;
    assert_eq!(s, 200);
    // Nomor lain mengirim token tantangan baru: tantangan ditutup.
    let binding2 = [6u8; 32];
    let (id2, token2) = issue(&relay, &binding2);
    let other = payload(&serde_json::json!([text(
        "6281299998888",
        Some("wamid.uji-webhook-2"),
        &token2
    )]));
    let other_sig = format!("X-Hub-Signature-256: {}\r\n", sign(other.as_bytes()));
    let (s, _) = http(port, &post(WEBHOOK_PATH, &other_sig, &other)).await;
    assert_eq!(s, 200);
    assert!(matches!(status(&relay, &id2, &binding2), Status::Closed(_)));

    // Payload besar yang sah (di bawah 3 MiB, mis. batch besar): diterima 200 (teks terlalu panjang diabaikan).
    let large = payload(&serde_json::json!([text(
        "6281234567890",
        Some("wamid.uji-webhook-besar"),
        &"x".repeat(otp_relay::meta::MAX_WEBHOOK_BODY - 4096)
    )]));
    assert!(large.len() <= otp_relay::meta::MAX_WEBHOOK_BODY);
    let large_sig = format!("X-Hub-Signature-256: {}\r\n", sign(large.as_bytes()));
    let (s, _) = http(port, &post(WEBHOOK_PATH, &large_sig, &large)).await;
    assert_eq!(s, 200);

    // POST dengan query (bukan jalur Caddy, yang membuang query): 404 walau bertanda tangan sah.
    let (s, _) = http(port, &post(&format!("{WEBHOOK_PATH}?x=1"), &sig, &body)).await;
    assert_eq!(s, 404);

    // Banjir tanda tangan salah (header berbentuk benar) tidak menghabiskan anggaran kiriman Meta (review T1 TD-785
    // BLOKIR-1a): semuanya 401, lalu kiriman sah tetap 200 dan tantangan terverifikasi.
    for _ in 0..30 {
        let (s, _) = http(port, &post(WEBHOOK_PATH, &wrong, "{}")).await;
        assert_eq!(s, 401);
    }
    let binding3 = [7u8; 32];
    let (id3, token3) = issue(&relay, &binding3);
    let after = payload(&serde_json::json!([text(
        "6281234567890",
        Some("wamid.uji-webhook-3"),
        &token3
    )]));
    let after_sig = format!("X-Hub-Signature-256: {}\r\n", sign(after.as_bytes()));
    let (s, _) = http(port, &post(WEBHOOK_PATH, &after_sig, &after)).await;
    assert_eq!(s, 200);
    assert!(matches!(
        status(&relay, &id3, &binding3),
        Status::Verified { .. }
    ));

    // Anggaran POST (8 per menit) hanya untuk kiriman bertanda tangan sah: sesudah habis, 429 dengan Retry-After.
    let junk = r#"{"object":"page","entry":[]}"#;
    let junk_sig = format!("X-Hub-Signature-256: {}\r\n", sign(junk.as_bytes()));
    let mut limited = false;
    for _ in 0..8 {
        let (s, t) = http(port, &post(WEBHOOK_PATH, &junk_sig, junk)).await;
        if s == 429 {
            assert!(t.to_ascii_lowercase().contains("retry-after: 60"));
            limited = true;
            break;
        }
        assert_eq!(s, 200);
    }
    assert!(limited);

    // Ringkasan security log per kelas terbit; tidak ada rahasia, token, nomor, atau isi pesan di log mana pun.
    tokio::time::sleep(Duration::from_millis(200)).await;
    server.abort();
    let all = format!("{}\n{}", app.text(), sec.text());
    for needle in [
        "\"event_type\":\"mfa_reverse_webhook\"",
        "\"outcome\":\"unauthorized\"",
        "\"outcome\":\"too_large\"",
        "\"outcome\":\"rate_limited\"",
        "\"outcome\":\"subscribe_ok\"",
        "\"outcome\":\"subscribe_failed\"",
        "\"outcome\":\"not_found\"",
        "\"event_type\":\"mfa_reverse_inbound\"",
        "\"outcome\":\"verified\"",
        "\"outcome\":\"malformed\"",
        "\"outcome\":\"mismatch\"",
    ] {
        assert!(all.contains(needle), "{needle}\n{all}");
    }
    for secret in [
        SECRET,
        VERIFY,
        BEARER,
        token.as_str(),
        token2.as_str(),
        "81234567890",
        "81299998888",
        "wamid",
        "1158201444",
    ] {
        assert!(!all.contains(secret), "{secret}");
    }
}

// trace: TD-785, ADR-037 butir 8a (OTP_SENDER=none: rute kode keluar 404 sebelum badan dibaca; rute reverse tetap)
#[tokio::test(flavor = "current_thread")]
async fn disabled_sender_closes_outbound_route_on_keycloak_listener() {
    let pki = Pki::generate();
    let tls = server_tls(&pki.path("cert.pem"), &pki.path("key.pem")).unwrap();
    let relay = Relay::new(key(), ConfiguredSender::Disabled(DisabledSender), limits())
        .unwrap()
        .with_reverse(meta_cloud_api(), limits())
        .unwrap();
    assert_eq!(relay.sender_mode().as_str(), "none");
    let bearer = BearerKey::new(&Sensitive::new(BEARER.to_string())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = ServerSettings {
        max_connections: 8,
        connection_timeout: Duration::from_secs(5),
        summary_log_interval: Duration::from_secs(60),
    };
    let server = tokio::spawn(serve(listener, tls, relay, bearer, settings));
    let auth = format!("Authorization: Bearer {BEARER}\r\n");
    let outbound = format!(
        "POST /otp/v1/challenges HTTP/1.1\r\nHost: localhost\r\n{auth}Idempotency-Key: {}\r\n\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}",
        "a".repeat(64)
    );
    assert_eq!(raw(&pki, port, &outbound).await.0, 404);
    // Rute reverse tetap hidup (isi tidak sah = 422, bukan 404); simulator tidak ada pada mode Meta.
    let reverse = format!(
        "POST /otp/v1/reverse-challenges HTTP/1.1\r\nHost: localhost\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    assert_eq!(raw(&pki, port, &reverse).await.0, 422);
    let sim = reverse.replace(
        "/otp/v1/reverse-challenges",
        "/otp/v1/simulator/inbound-messages",
    );
    assert_eq!(raw(&pki, port, &sim).await.0, 404);
    // Webhook publik tidak dilayani listener Keycloak.
    let hook = format!(
        "POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\n{auth}\
         Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{{}}"
    );
    assert_eq!(raw(&pki, port, &hook).await.0, 404);
    server.abort();
}

// trace: TD-785 review T1 BLOKIR-1b (badan dikirim pelan tidak menahan slot koneksi melewati tenggat baca badan)
#[tokio::test(flavor = "current_thread")]
async fn slow_bodies_release_connection_slots_before_connection_timeout() {
    let relay = Relay::new(key(), ConfiguredSender::Disabled(DisabledSender), limits())
        .unwrap()
        .with_reverse(meta_cloud_api(), limits())
        .unwrap();
    let verifier = relay.reverse_shared().unwrap();
    let clock: Arc<dyn Clock> = Arc::new(FixedClock::new(
        time::OffsetDateTime::from_unix_timestamp(NOW + 2).unwrap(),
    ));
    let hook = MetaWebhook::from_config(SECRET.as_bytes(), VERIFY.as_bytes()).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = WebhookSettings {
        max_connections: 4,
        connection_timeout: Duration::from_secs(30),
        summary_log_interval: Duration::from_secs(60),
        posts_per_minute: 100,
        gets_per_minute: 5,
        body_read_timeout: Duration::from_millis(400),
    };
    let server = tokio::spawn(serve_webhook(listener, hook, verifier, clock, settings));
    // Semua slot diisi koneksi yang mengirim header sah-bentuk lalu badan sebagian, tanpa pernah menyelesaikannya.
    let slow_sig = format!("sha256={}", "a".repeat(64));
    let mut slow = Vec::new();
    for _ in 0..4 {
        let mut c = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        c.write_all(
            format!(
                "POST {WEBHOOK_PATH} HTTP/1.1\r\nHost: localhost\r\nX-Hub-Signature-256: {slow_sig}\r\n\
                 Content-Length: 100\r\n\r\n{{\"object\""
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        slow.push(c);
    }
    // Setiap koneksi lambat dijawab 408 jauh sebelum batas koneksi (30 detik) dan slotnya dilepas.
    let started = std::time::Instant::now();
    for mut c in slow {
        let mut out = Vec::new();
        let _ = c.read_to_end(&mut out).await;
        assert!(String::from_utf8_lossy(&out).starts_with("HTTP/1.1 408"));
    }
    assert!(started.elapsed() < Duration::from_secs(5));
    // Sesudahnya kiriman sah diterima dan memverifikasi tantangan.
    let binding = [8u8; 32];
    let (id, token) = issue(&relay, &binding);
    let body = payload(&serde_json::json!([text(
        "6281234567890",
        Some("wamid.uji-lambat"),
        &token
    )]));
    let sig = format!("X-Hub-Signature-256: {}\r\n", sign(body.as_bytes()));
    let (s, _) = http(port, &post(WEBHOOK_PATH, &sig, &body)).await;
    assert_eq!(s, 200);
    assert!(matches!(
        status(&relay, &id, &binding),
        Status::Verified { .. }
    ));
    server.abort();
}
