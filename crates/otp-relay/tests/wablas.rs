//! Adaptor WABLAS terhadap tiruan HTTPS lokal (A32-T10; SRC-1992 + uji langsung owner 2026-12-31). Semua nilai
//! sintetis berentropi rendah. Satu test per skenario log dalam satu fungsi: subscriber log per-thread.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

// Hanya `Pki` yang dipakai; klien HTTPS mentah untuk test relay lain.
#[allow(dead_code)]
mod common;

use common::Pki;
use foundation::Sensitive;
use otp_relay::wablas::{WablasCredentials, WablasSender, WablasSettings, WablasSetupError};
use otp_relay::{
    ChallengeRequest, DemoEnv, MacKey, OtpSender, Outcome, Purpose, Relay, RelayLimits,
    SendOutcome, SenderMode, TlsAcceptor, server_tls,
};
use phone_id::LoginPhone;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: &str = "tokenuji";
const SECRET: &str = "rahasiauji";
const NUMBER: &str = "+6281200000000";
const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ACCOUNT: &str = "01890000-0000-7000-8000-000000000001";
const OK: &str = r#"{"status":true,"message":"Message is pending and waiting to be processed","data":{"device_id":"ABC123","quota":10,"messages":[{"id":"00000000-0000-4000-8000-000000000000","phone":"6281200000000","message":"teks","status":"pending","ref_id":""}]}}"#;

/// Jawaban tiruan.
#[derive(Clone)]
enum Reply {
    Http(u16, &'static str),
    /// Terima permintaan, tidak pernah menjawab.
    Hang,
}

/// Tiruan WABLAS HTTPS: menyimpan permintaan mentah terakhir.
struct FakeWablas {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
    reply: Arc<Mutex<Reply>>,
}

impl FakeWablas {
    async fn start(tls: TlsAcceptor) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reply = Arc::new(Mutex::new(Reply::Http(200, OK)));
        let (s, r) = (seen.clone(), reply.clone());
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let (tls, s, r) = (tls.clone(), s.clone(), r.clone());
                tokio::spawn(async move {
                    let Ok(mut stream) = tls.accept(tcp).await else {
                        return;
                    };
                    let request = read_request(&mut stream).await;
                    s.lock().unwrap().push(request);
                    let reply = r.lock().unwrap().clone();
                    match reply {
                        Reply::Http(status, body) => {
                            let text = format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(text.as_bytes()).await;
                            let _ = stream.shutdown().await;
                        }
                        Reply::Hang => tokio::time::sleep(Duration::from_secs(30)).await,
                    }
                });
            }
        });
        Self { port, seen, reply }
    }

    fn set(&self, reply: Reply) {
        *self.reply.lock().unwrap() = reply;
    }

    fn last(&self) -> String {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }
}

/// Header sampai baris kosong lalu badan sepanjang `Content-Length`.
async fn read_request<S: AsyncReadExt + Unpin>(s: &mut S) -> String {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let n = s.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let text = String::from_utf8_lossy(&buf).to_string();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let len = head
                .lines()
                .find_map(|l| {
                    l.to_ascii_lowercase()
                        .strip_prefix("content-length:")
                        .map(|v| v.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            if body.len() >= len {
                break;
            }
        }
    }
    String::from_utf8_lossy(&buf).to_string()
}

fn credentials(token: &str, secret: &str) -> WablasCredentials {
    WablasCredentials {
        token: Sensitive::new(token.to_string()),
        secret_key: Sensitive::new(secret.to_string()),
    }
}

fn sender(pki: &Pki, port: u16, timeout: Duration) -> WablasSender {
    WablasSender::new(
        DemoEnv::Local,
        WablasSettings {
            endpoint: &format!("https://localhost:{port}"),
            ca_file: &pki.path("cert.pem"),
            timeout,
            credentials: credentials(TOKEN, SECRET),
        },
    )
    .unwrap()
}

// trace: A32-T10 butir 1-2, ADR-005 (tanpa token, secret key, kode, teks, atau nomor lengkap di log)
#[tokio::test(flavor = "current_thread")]
async fn wablas_request_shape_outcomes_and_logs_without_secrets() {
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
    let tls = server_tls(&pki.path("cert.pem"), &pki.path("key.pem")).unwrap();
    let fake = FakeWablas::start(tls).await;
    let s = sender(&pki, fake.port, Duration::from_secs(2));
    assert_eq!(s.mode(), SenderMode::Whatsapp);
    assert!(!format!("{s:?}").contains(TOKEN) && !format!("{s:?}").contains(SECRET));
    let phone = LoginPhone::from_stored(NUMBER).unwrap();
    let code = s.new_code().unwrap();
    let code_text = std::str::from_utf8(code.expose()).unwrap().to_string();

    // Sukses: bentuk permintaan persis.
    assert_eq!(s.send(&phone, &code).await, SendOutcome::Accepted);
    let req = fake.last();
    let (head, body) = req.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    assert_eq!(lines.next().unwrap(), "POST /api/send-message HTTP/1.1");
    let headers: Vec<String> = lines.map(str::to_ascii_lowercase).collect();
    assert!(headers.contains(&format!("authorization: {TOKEN}.{SECRET}")));
    assert!(headers.contains(&"content-type: application/x-www-form-urlencoded".to_string()));
    assert!(headers.contains(&format!("host: localhost:{}", fake.port)));
    assert!(body.starts_with("phone=6281200000000&message=Kode%20masuk%20Ruang%20Sehat"));
    assert!(body.contains(&code_text));
    assert!(body.ends_with("&flag=instant"));
    // Kredensial tidak pernah di baris permintaan (query string) atau badan.
    assert!(!head.lines().next().unwrap().contains('?'));
    assert!(!body.contains(TOKEN) && !body.contains(SECRET));

    // Galat dan kelasnya.
    let cases: &[(Reply, SendOutcome, &str)] = &[
        (
            Reply::Http(401, r#"{"message":"Unauthenticated."}"#),
            SendOutcome::Temporary,
            "credentials",
        ),
        (
            Reply::Http(
                429,
                r#"{"message":"Send rate limit exceeded","retry_after":30}"#,
            ),
            SendOutcome::Temporary,
            "throttled",
        ),
        (
            Reply::Http(
                500,
                r#"{"status":false,"message":"device disconnected, need to scan qr code again"}"#,
            ),
            SendOutcome::Temporary,
            "device_disconnected",
        ),
        (
            Reply::Http(
                500,
                r#"{"status":false,"message":"quota is not enough, please top up your quota"}"#,
            ),
            SendOutcome::Temporary,
            "quota",
        ),
        (
            Reply::Http(
                500,
                r#"{"status":false,"message":"phone number param 6281200000000 invalid"}"#,
            ),
            SendOutcome::Permanent,
            "phone_invalid",
        ),
        (
            Reply::Http(200, "{bukan json"),
            SendOutcome::Temporary,
            "invalid_response",
        ),
        (
            Reply::Http(200, r#"{"status":false,"message":"lain"}"#),
            SendOutcome::Temporary,
            "rejected",
        ),
        (Reply::Http(503, ""), SendOutcome::Temporary, "server_error"),
    ];
    for (reply, want, reason) in cases {
        fake.set(reply.clone());
        assert_eq!(s.send(&phone, &code).await, *want, "{reason}");
        assert!(
            app.text().contains(&format!("\"reason\":\"{reason}\"")),
            "log reason {reason}"
        );
    }

    // Batas waktu: tiruan tidak menjawab; selesai dalam batas yang dikonfigurasi.
    fake.set(Reply::Hang);
    let short = sender(&pki, fake.port, Duration::from_millis(300));
    let started = std::time::Instant::now();
    assert_eq!(short.send(&phone, &code).await, SendOutcome::Temporary);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(app.text().contains("\"reason\":\"timeout\""));

    // Port tertutup.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().port()
    };
    assert_eq!(
        sender(&pki, closed, Duration::from_secs(2))
            .send(&phone, &code)
            .await,
        SendOutcome::Temporary
    );
    assert!(app.text().contains("\"reason\":\"unavailable\""));

    // Sertifikat tidak tepercaya (CA lain): gagal TLS, tanpa permintaan HTTP sampai ke tiruan.
    let other = Pki::generate();
    let before = fake.count();
    fake.set(Reply::Http(200, OK));
    let untrusted = WablasSender::new(
        DemoEnv::Local,
        WablasSettings {
            endpoint: &format!("https://localhost:{}", fake.port),
            ca_file: &other.path("cert.pem"),
            timeout: Duration::from_secs(2),
            credentials: credentials(TOKEN, SECRET),
        },
    )
    .unwrap();
    assert_eq!(untrusted.send(&phone, &code).await, SendOutcome::Temporary);
    assert!(app.text().contains("\"reason\":\"tls\""));
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(fake.count(), before);

    // Log tidak memuat rahasia, kode, teks pesan, atau nomor lengkap.
    let logs = format!("{}{}", app.text(), sec.text());
    for forbidden in [
        TOKEN,
        SECRET,
        code_text.as_str(),
        "81200000000",
        "Kode masuk",
    ] {
        assert!(!logs.contains(forbidden), "log memuat {forbidden}");
    }
}

// trace: A32-T10 butir 1 (sender_mode `whatsapp` ke Keycloak; kode dari CSPRNG sama dengan yang dikirim)
#[tokio::test(flavor = "current_thread")]
async fn relay_issues_whatsapp_challenge_and_maps_failures() {
    let pki = Pki::generate();
    let tls = server_tls(&pki.path("cert.pem"), &pki.path("key.pem")).unwrap();
    let fake = FakeWablas::start(tls).await;
    let limits = RelayLimits {
        per_account: 5,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: 100,
    };
    let relay = Relay::new(
        MacKey::new("k1", KEY_B64).unwrap(),
        sender(&pki, fake.port, Duration::from_secs(2)),
        limits,
    )
    .unwrap();
    let req = ChallengeRequest {
        realm: "korporat".into(),
        account_ref: ACCOUNT.into(),
        recipient: NUMBER.into(),
        purpose: Purpose::Login,
        locale: "id".into(),
    };
    match relay.challenge(&format!("{:064x}", 1), &req).await {
        Outcome::Issued {
            challenge,
            replayed,
        } => {
            assert!(!replayed);
            assert_eq!(challenge.sender_mode.as_str(), "whatsapp");
            assert_eq!(challenge.recipient_hint, "0000");
        }
        _ => panic!("tantangan tidak terbit"),
    }
    fake.set(Reply::Http(
        500,
        r#"{"status":false,"message":"device disconnected, need to scan qr code again"}"#,
    ));
    assert!(matches!(
        relay.challenge(&format!("{:064x}", 2), &req).await,
        Outcome::Unavailable
    ));
    fake.set(Reply::Http(
        422,
        r#"{"message":"Validation failed.","errors":{"phone":["x"]}}"#,
    ));
    assert!(matches!(
        relay.challenge(&format!("{:064x}", 3), &req).await,
        Outcome::Rejected
    ));
}

// trace: A32-T10 butir 3 (penjaga: staging hanya domain WABLAS, kredensial dan CA divalidasi)
#[test]
fn setup_is_validated_without_leaking() {
    let pki = Pki::generate();
    let ca = pki.path("cert.pem");
    let build = |env, endpoint: &str, token: &str, secret: &str, ca: &std::path::Path, t| {
        WablasSender::new(
            env,
            WablasSettings {
                endpoint,
                ca_file: ca,
                timeout: t,
                credentials: credentials(token, secret),
            },
        )
        .err()
    };
    let t = Duration::from_secs(5);
    assert_eq!(
        build(
            DemoEnv::Staging,
            "https://smg.wablas.com",
            TOKEN,
            SECRET,
            &ca,
            t
        ),
        None
    );
    assert_eq!(
        build(
            DemoEnv::Staging,
            "https://localhost:8443",
            TOKEN,
            SECRET,
            &ca,
            t
        ),
        Some(WablasSetupError::Endpoint)
    );
    assert_eq!(
        build(
            DemoEnv::Local,
            "https://smg.wablas.com",
            TOKEN,
            SECRET,
            &ca,
            Duration::from_secs(6)
        ),
        Some(WablasSetupError::Endpoint)
    );
    for (tok, sec) in [("", SECRET), (TOKEN, ""), ("a b", SECRET), (TOKEN, "x\n")] {
        let e = build(DemoEnv::Local, "https://smg.wablas.com", tok, sec, &ca, t);
        assert_eq!(e, Some(WablasSetupError::Credentials));
        assert!(!e.unwrap().to_string().contains(SECRET));
    }
    assert_eq!(
        build(
            DemoEnv::Local,
            "https://smg.wablas.com",
            TOKEN,
            SECRET,
            &pki.path("tidak-ada.pem"),
            t
        ),
        Some(WablasSetupError::CaBundle)
    );
}
