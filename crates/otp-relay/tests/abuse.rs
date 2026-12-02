//! Penyalahgunaan sebelum autentikasi (temuan S2 review keamanan d3ae443, N2 review a283bd5): jabat tangan TLS
//! lambat dilepas sesudah [`TLS_HANDSHAKE_TIMEOUT`], header lambat sesudah [`HEADER_READ_TIMEOUT`], dan koneksi
//! yang ditutup maupun permintaan tanpa token yang sah hanya menghasilkan ringkasan berjumlah per selang, tidak
//! satu baris per koneksi atau permintaan. Satu test: subscriber log per-thread.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{Pki, connect, raw};
use foundation::Sensitive;
use otp_relay::{
    BearerKey, DemoEnv, HEADER_READ_TIMEOUT, MacKey, Relay, RelayLimits, ServerSettings,
    StaticSender, TLS_HANDSHAKE_TIMEOUT, serve, server_tls,
};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};

const BEARER: &str = "token-uji-0123456789-0123456789-abcdef";
const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";

#[tokio::test(flavor = "current_thread")]
async fn slow_clients_are_cut_and_pre_auth_events_are_only_summarised() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, subscriber};
    let (app, sec) = (MemorySink::default(), MemorySink::default());
    let clock = foundation::FixedClock::new(time::OffsetDateTime::UNIX_EPOCH);
    let layer = JsonLogLayer::new(Component::OtpRelay, LogLevel::Trace, Arc::new(clock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()),
        );
    let _guard = tracing::subscriber::set_default(subscriber(layer));

    let pki = Pki::generate();
    let tls = server_tls(&pki.path("cert.pem"), &pki.path("key.pem")).unwrap();
    let limits = RelayLimits {
        per_account: 5,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: 100,
    };
    let sender = StaticSender::new(DemoEnv::Local, "ZZ9ZZ9").unwrap();
    let relay = Relay::new(MacKey::new("k1", KEY_B64).unwrap(), sender, limits).unwrap();
    let bearer = BearerKey::new(&Sensitive::new(BEARER.to_string())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let interval = Duration::from_millis(400);
    let settings = ServerSettings {
        max_connections: 4,
        connection_timeout: Duration::from_secs(10),
        summary_log_interval: interval,
    };
    let server = tokio::spawn(serve(listener, tls, relay, bearer, settings));
    let run = Instant::now();

    // Klien TCP yang tidak pernah memulai TLS dilepas sesudah batas jabat tangan, jauh sebelum batas koneksi 10 s.
    let mut idle = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(6), idle.read(&mut buf))
        .await
        .expect("server wajib menutup koneksi sebelum 6 s");
    assert!(matches!(read, Ok(0) | Err(_)));
    let waited = started.elapsed();
    assert!(
        waited >= TLS_HANDSHAKE_TIMEOUT - Duration::from_millis(200),
        "{waited:?}"
    );
    assert!(waited < Duration::from_secs(5), "{waited:?}");

    // Semua slot ditahan 4 klien TCP diam; 10 koneksi berikutnya langsung ditutup dan hanya dihitung.
    let mut holders = Vec::new();
    for _ in 0..4 {
        holders.push(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    for _ in 0..10 {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let read = tokio::time::timeout(Duration::from_secs(1), s.read(&mut buf))
            .await
            .expect("koneksi di atas batas wajib langsung ditutup");
        assert!(matches!(read, Ok(0) | Err(_)));
    }
    // Pemegang slot dilepas server sesudah batas jabat tangan.
    tokio::time::sleep(TLS_HANDSHAKE_TIMEOUT + Duration::from_millis(500)).await;
    drop(holders);

    // Klien yang lolos TLS lalu tidak mengirim header dilepas sesudah batas baca header, sebelum batas koneksi.
    let mut slow = connect(&pki, port).await;
    let started = Instant::now();
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(6), slow.read_to_end(&mut rest))
        .await
        .expect("server wajib menutup koneksi tanpa header sebelum 6 s");
    let waited = started.elapsed();
    assert!(
        waited >= HEADER_READ_TIMEOUT - Duration::from_millis(200),
        "{waited:?}"
    );
    assert!(waited < Duration::from_secs(5), "{waited:?}");

    // 20 permintaan tanpa token: 20 jawaban 401, tetapi security log hanya memuat ringkasan berjumlah.
    let request =
        "POST /otp/v1/challenges HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n";
    let burst = Instant::now();
    for _ in 0..20 {
        assert_eq!(raw(&pki, port, request).await.0, 401);
    }
    let burst = burst.elapsed();
    tokio::time::sleep(interval * 3).await;
    let run = run.elapsed();
    server.abort();

    // Koneksi yang ditutup: hanya baris ringkasan berjumlah, tanpa baris per koneksi.
    let app_log = app.text();
    assert!(
        !app_log.contains("challenge_relay_connection_closed") && !app_log.contains("\"class\":"),
        "{app_log}"
    );
    let closed: Vec<serde_json::Value> = app_log
        .lines()
        .filter(|l| l.contains("challenge_relay_connections_closed"))
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let sum = |field: &str| -> u64 {
        closed
            .iter()
            .map(|v| v[field].as_u64().unwrap_or_else(|| panic!("{field}: {v}")))
            .sum()
    };
    assert_eq!(sum("tls_handshake_timeout"), 5, "{app_log}");
    assert_eq!(sum("connection_limit"), 10, "{app_log}");
    assert!(sum("http_error") >= 1, "{app_log}");
    assert_eq!(sum("accept_failed"), 0, "{app_log}");
    for v in &closed {
        assert!(v["interval_s"].as_u64().is_some(), "{v}");
        let level = v["level"].as_str().unwrap();
        let expected = if v["connection_limit"].as_u64() > Some(0) {
            "warn"
        } else {
            "info"
        };
        assert_eq!(level, expected, "{v}");
    }
    // 10 penolakan berurutan dalam waktu jauh di bawah satu selang: paling banyak dua baris (melintasi satu tick).
    let limit_lines = closed
        .iter()
        .filter(|v| v["connection_limit"].as_u64() > Some(0))
        .count();
    assert!((1..=2).contains(&limit_lines), "{limit_lines}");
    let max_lines = usize::try_from(run.as_millis() / interval.as_millis()).unwrap() + 2;
    assert!(closed.len() <= max_lines, "{} > {max_lines}", closed.len());

    let security = sec.text();
    let lines: Vec<&str> = security
        .lines()
        .filter(|l| l.contains("\"outcome\":\"unauthorized\""))
        .collect();
    let mut total = 0u64;
    for l in &lines {
        for want in [
            "\"event_type\":\"mfa_challenge\"",
            "\"purpose\":\"none\"",
            "\"level\":\"warn\"",
            "\"log_stream\":\"security\"",
        ] {
            assert!(l.contains(want), "{want}: {l}");
        }
        assert!(
            !l.contains("relay_correlation_id") && !l.contains(BEARER),
            "{l}"
        );
        let v: serde_json::Value = serde_json::from_str(l).unwrap();
        total += v["count"].as_u64().expect("count");
    }
    assert_eq!(total, 20, "{security}");
    // Paling banyak satu baris per selang yang dilalui burst, ditambah satu untuk selang terakhir.
    let intervals = usize::try_from(burst.as_millis() / interval.as_millis()).unwrap() + 2;
    assert!(
        !lines.is_empty() && lines.len() <= intervals,
        "{} > {intervals}",
        lines.len()
    );
}
