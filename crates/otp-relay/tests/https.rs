//! Kontrak HTTPS relay dan isi log (A32-T3, ADR-032 butir 3, ADR-005, ADR-010). Satu test: subscriber log
//! per-thread tidak boleh bersaing dengan test lain di biner yang sama.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use foundation::Sensitive;
use otp_relay::{
    BearerKey, DemoEnv, MAX_BODY_BYTES, MacKey, Relay, RelayLimits, ServerSettings, StaticSender,
    TlsSetupError, serve, server_tls,
};
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, ServerName};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const BEARER: &str = "token-uji-0123456789-0123456789-abcdef";
const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ACCOUNT: &str = "01890000-0000-7000-8000-000000000001";
const NUMBER: &str = "+6281234567890";
const CODE: &str = "ZZ9ZZ9";

struct Pki(PathBuf);

impl Pki {
    /// Sertifikat swatanda tangan EC P-256, SAN localhost, berlaku 1 hari.
    fn generate() -> Self {
        let mut rnd = [0u8; 8];
        crypto::fill_random(&mut rnd).unwrap();
        let tag: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("rs-otp-relay-uji-{tag}"));
        std::fs::create_dir_all(&dir).unwrap();
        let args = "req -x509 -newkey ec -pkeyopt ec_paramgen_curve:P-256 -nodes -keyout key.pem \
                    -out cert.pem -days 1 -subj /CN=localhost -addext subjectAltName=DNS:localhost \
                    -addext basicConstraints=critical,CA:FALSE";
        let out = Command::new("openssl")
            .current_dir(&dir)
            .args(args.split_whitespace())
            .output()
            .expect("openssl wajib ada");
        assert!(out.status.success());
        Self(dir)
    }
    fn path(&self, f: &str) -> PathBuf {
        Path::new(&self.0).join(f)
    }
}

impl Drop for Pki {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn raw(pki: &Pki, port: u16, request: &str) -> (u16, String) {
    let mut roots = rustls::RootCertStore::empty();
    roots
        .add(CertificateDer::from_pem_file(pki.path("cert.pem")).unwrap())
        .unwrap();
    let config = rustls::ClientConfig::builder_with_provider(crypto::tls_crypto_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut s = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(ServerName::try_from("localhost").unwrap(), tcp)
        .await
        .unwrap();
    s.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    // Server boleh menutup tanpa close_notify; yang dinilai hanya isi yang sudah diterima.
    let _ = s.read_to_end(&mut out).await;
    let text = String::from_utf8(out).unwrap();
    let status = text.split(' ').nth(1).unwrap().parse().unwrap();
    (status, text)
}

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
        body("pasien", ""),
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
