//! Kontrak HTTPS relay dan isi log (A32-T3, ADR-032 butir 3, ADR-005, ADR-010). Satu test: subscriber log
//! per-thread tidak boleh bersaing dengan test lain di biner yang sama.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{Pki, raw};
use foundation::Sensitive;
use otp_relay::{
    BearerKey, DemoEnv, MAX_BODY_BYTES, MacKey, Relay, RelayLimits, ServerSettings, StaticSender,
    TlsSetupError, serve, server_tls,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

const BEARER: &str = "token-uji-0123456789-0123456789-abcdef";
const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ACCOUNT: &str = "01890000-0000-7000-8000-000000000001";
const NUMBER: &str = "+6281234567890";
const CODE: &str = "ZZ9ZZ9";

fn body(realm: &str, extra: &str) -> String {
    format!(
        r#"{{"realm":"{realm}","account_ref":"{ACCOUNT}","recipient":"{NUMBER}","purpose":"login","locale":"id"{extra}}}"#
    )
}

fn post(auth: &str, key: &str, body: &str) -> String {
    format!(
        "POST /otp/v1/challenges HTTP/1.1\r\nHost: localhost\r\n{auth}Idempotency-Key: {key}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test(flavor = "current_thread")]
async fn https_contract_and_logs_without_secrets() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let (app, sec) = (MemorySink::default(), MemorySink::default());
    let clock = foundation::FixedClock::new(time::OffsetDateTime::UNIX_EPOCH);
    let layer = JsonLogLayer::new(Component::OtpRelay, LogLevel::Trace, Arc::new(clock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()),
        );
    let _guard = set_default_for_test(layer);

    let pki = Pki::generate();
    // Galat TLS gagal-tertutup dengan kelas tetap.
    let (cert, key, none) = (
        pki.path("cert.pem"),
        pki.path("key.pem"),
        pki.path("tidak-ada.pem"),
    );
    for (c, k, e) in [
        (&none, &key, TlsSetupError::Certificate),
        (&key, &key, TlsSetupError::Certificate),
        (&cert, &none, TlsSetupError::PrivateKey),
        (&cert, &cert, TlsSetupError::PrivateKey),
    ] {
        assert_eq!(server_tls(c, k).err(), Some(e));
    }
    let tls = server_tls(&cert, &key).unwrap();
    let limits = RelayLimits {
        per_account: 3,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: 100,
    };
    let sender = StaticSender::new(DemoEnv::Local, CODE).unwrap();
    let relay = Relay::new(MacKey::new("k1", KEY_B64).unwrap(), sender, limits).unwrap();
    assert!(BearerKey::new(&Sensitive::new("pendek".to_string())).is_none());
    let bearer = BearerKey::new(&Sensitive::new(BEARER.to_string())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = ServerSettings {
        max_connections: 8,
        connection_timeout: Duration::from_secs(5),
        summary_log_interval: Duration::from_millis(100),
    };
    let server = tokio::spawn(serve(listener, tls, relay, bearer, settings));

    let auth = format!("Authorization: Bearer {BEARER}\r\n");
    let k = |i: u32| format!("{i:064x}");
    let ok = body("korporat", "");
    let mut all = String::new();

    let (status, text) = raw(&pki, port, &post(&auth, &k(1), &ok)).await;
    assert_eq!(status, 201);
    assert!(text.to_lowercase().contains("cache-control: no-store"));
    let json: serde_json::Value =
        serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    let names: Vec<_> = json.as_object().unwrap().keys().cloned().collect();
    let mut want = vec![
        "challenge_id",
        "expires_in_s",
        "key_id",
        "mac",
        "recipient_hint",
        "salt",
        "sender_mode",
    ];
    want.sort_unstable();
    let mut names: Vec<&str> = names.iter().map(String::as_str).collect();
    names.sort_unstable();
    assert_eq!(names, want);
    assert_eq!(json["sender_mode"], "static");
    let mac = json["mac"].as_str().unwrap().to_string();
    all.push_str(&text);

    // Token: tidak ada, salah, skema salah, ganda, awalan.
    for bad in [
        String::new(),
        format!("Authorization: Bearer {BEARER}x\r\n"),
        format!("Authorization: Basic {BEARER}\r\n"),
        format!("{auth}{auth}"),
        format!("Authorization: Bearer {}\r\n", &BEARER[..BEARER.len() - 1]),
    ] {
        let (s, t) = raw(&pki, port, &post(&bad, &k(2), &ok)).await;
        assert_eq!(s, 401);
        all.push_str(&t);
    }
    // Rute lain.
    for line in [
        "GET /otp/v1/challenges",
        "POST /otp/v1/challenges?x=1",
        "POST /lain",
        "GET /",
    ] {
        let r = format!("{line} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Length: 0\r\n\r\n");
        assert_eq!(raw(&pki, port, &r).await.0, 404, "{line}");
    }
    // Isi ditolak.
    let big = body(
        "korporat",
        &format!(r#","x":"{}""#, "a".repeat(MAX_BODY_BYTES)),
    );
    for bad in [
        // B48-T2: realm yang belum beralih (admin, TD-450) tetap 422.
        body("admin", ""),
        body("korporat", r#","code":"ABCDEF""#),
        ok.replace("login", "lain"),
        "{".to_string(),
        String::new(),
        big,
    ] {
        let (s, t) = raw(&pki, port, &post(&auth, &k(3), &bad)).await;
        assert_eq!(s, 422);
        all.push_str(&t);
    }
    for r in [
        post(&auth, "pendek", &ok),
        post(&auth, &k(3), &ok).replace("application/json", "text/plain"),
        post(&auth, &k(3), &ok).replace("Idempotency-Key", "X-Lain"),
    ] {
        assert_eq!(raw(&pki, port, &r).await.0, 422);
    }
    // Batas laju: dua lagi lolos, berikutnya 429 dengan retry_after_s.
    for i in 4..6 {
        assert_eq!(raw(&pki, port, &post(&auth, &k(i), &ok)).await.0, 201);
    }
    let (s, t) = raw(&pki, port, &post(&auth, &k(6), &ok)).await;
    assert_eq!(s, 429);
    assert!(t.contains("retry_after_s") && t.to_lowercase().contains("retry-after:"));
    all.push_str(&t);
    // Ringkasan `unauthorized` ditulis per selang; tunggu satu selang lebih agar ringkasan terakhir tercatat.
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.abort();

    assert!(!all.contains(CODE) && !all.contains(NUMBER) && !all.contains(BEARER));
    let security = sec.text();
    // KEPUTUSAN-758: relay hanya dipanggil sesudah password benar, jadi 429 untuk `login` adalah tanda password
    // bocor dan dasar peringatan (docs/05-stack.md §4.3). Tingkat warn, tanpa nomor dan akun.
    let limited = security
        .lines()
        .find(|l| l.contains("\"outcome\":\"rate_limited\""))
        .expect("baris rate_limited");
    for want in [
        "\"event_type\":\"mfa_challenge\"",
        "\"purpose\":\"login\"",
        "\"level\":\"warn\"",
        "\"log_stream\":\"security\"",
    ] {
        assert!(limited.contains(want), "{want}: {limited}");
    }
    for o in ["issued", "unauthorized", "rejected", "rate_limited"] {
        assert!(
            security.contains(&format!("\"outcome\":\"{o}\"")),
            "{o}: {security}"
        );
    }
    let logs = format!("{}{security}", app.text());
    for secret in [
        CODE,
        NUMBER,
        "81234567890",
        BEARER,
        KEY_B64,
        ACCOUNT,
        mac.as_str(),
    ] {
        assert!(!logs.contains(secret));
    }
}
