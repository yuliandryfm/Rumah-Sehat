//! Kontrak HTTPS rute reverse OTP dan isi log (ADR-037 butir 4, 7, 10; CR-062). Satu test per biner: subscriber log
//! per-thread tidak boleh bersaing dengan test lain.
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
use foundation::Sensitive;
use otp_relay::reverse::{PROOF_PREFIX, simulator};
use otp_relay::{
    BearerKey, DemoEnv, MacFields, MacKey, Relay, RelayLimits, ServerSettings, StaticSender, serve,
    server_tls,
};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

const BEARER: &str = "token-uji-0123456789-0123456789-abcdef";
const KEY_B64: &str = "BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=";
const ACCOUNT: &str = "01890000-0000-7000-8000-000000000001";
const NUMBER: &str = "+6281234567890";
const OTHER: &str = "+6281299998888";

fn limits() -> RelayLimits {
    RelayLimits {
        per_account: 10,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: 100,
    }
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn req(path: &str, auth: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nHost: localhost\r\n{auth}Content-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

fn json_of(text: &str) -> serde_json::Value {
    serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap()).unwrap()
}

async fn start(pki: &Pki, reverse: bool) -> (u16, tokio::task::JoinHandle<()>) {
    let tls = server_tls(&pki.path("cert.pem"), &pki.path("key.pem")).unwrap();
    let sender = StaticSender::new(DemoEnv::Local, "ZZ9ZZ9").unwrap();
    let mut relay = Relay::new(MacKey::new("k1", KEY_B64).unwrap(), sender, limits()).unwrap();
    if reverse {
        relay = relay
            .with_reverse(simulator(DemoEnv::Local), limits())
            .unwrap();
    }
    let bearer = BearerKey::new(&Sensitive::new(BEARER.to_string())).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let settings = ServerSettings {
        max_connections: 8,
        connection_timeout: Duration::from_secs(5),
        summary_log_interval: Duration::from_millis(100),
    };
    (
        port,
        tokio::spawn(serve(listener, tls, relay, bearer, settings)),
    )
}

// trace: ADR-037 butir 4, 7, 10 (kontrak rute reverse, rute mati bila OTP_INBOUND tidak diisi, log tanpa rahasia)
#[tokio::test(flavor = "current_thread")]
async fn reverse_https_contract_and_logs_without_secrets() {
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
    let auth = format!("Authorization: Bearer {BEARER}\r\n");
    let binding = [5u8; 32];
    let create = format!(
        r#"{{"realm":"korporat","account_ref":"{ACCOUNT}","expected_sender":"{NUMBER}","purpose":"login","binding_sha256":"{}"}}"#,
        hexs(&crypto::sha256(&binding))
    );

    // Mode reverse mati: semua rute reverse 404, rute keluar tetap ada.
    let (port, off) = start(&pki, false).await;
    for path in [
        "/otp/v1/reverse-challenges",
        "/otp/v1/reverse-challenges/status",
        "/otp/v1/simulator/inbound-messages",
    ] {
        assert_eq!(
            raw(&pki, port, &req(path, &auth, &create)).await.0,
            404,
            "{path}"
        );
    }
    off.abort();

    let (port, server) = start(&pki, true).await;
    let mut all = String::new();
    // Tanpa token: 401 sebelum rute dibaca.
    for path in [
        "/otp/v1/reverse-challenges",
        "/otp/v1/simulator/inbound-messages",
    ] {
        assert_eq!(raw(&pki, port, &req(path, "", &create)).await.0, 401);
    }
    // Isi tidak sah: 422, termasuk bidang tak dikenal.
    for bad in [
        "{".to_string(),
        create.replace("korporat", "admin"),
        create.replace("}", r#","x":1}"#),
    ] {
        let (s, t) = raw(&pki, port, &req("/otp/v1/reverse-challenges", &auth, &bad)).await;
        assert_eq!(s, 422, "{bad}");
        all.push_str(&t);
    }
    let (s, t) = raw(
        &pki,
        port,
        &req("/otp/v1/reverse-challenges", &auth, &create),
    )
    .await;
    assert_eq!(s, 201);
    assert!(t.to_lowercase().contains("cache-control: no-store"));
    let issued = json_of(&t);
    let mut names: Vec<String> = issued.as_object().unwrap().keys().cloned().collect();
    names.sort_unstable();
    assert_eq!(
        names,
        [
            "challenge_id",
            "expires_in_s",
            "inbound_mode",
            "key_id",
            "salt",
            "sender_hint",
            "token"
        ]
    );
    assert_eq!(issued["inbound_mode"], "simulator");
    assert_eq!(issued["sender_hint"], "7890");
    let token = issued["token"].as_str().unwrap().to_string();
    let id = issued["challenge_id"].as_str().unwrap().to_string();
    let salt = STANDARD.decode(issued["salt"].as_str().unwrap()).unwrap();
    all.push_str(&t);

    let status_body =
        |b: &[u8; 32]| format!(r#"{{"challenge_id":"{id}","binding":"{}"}}"#, hexs(b));
    let status = "/otp/v1/reverse-challenges/status";
    let (s, t) = raw(&pki, port, &req(status, &auth, &status_body(&binding))).await;
    assert_eq!(
        (s, json_of(&t)["state"].as_str().unwrap()),
        (200, "pending")
    );
    // Pengikat lain: closed/unknown, tantangan tidak tersentuh.
    let (_, t) = raw(&pki, port, &req(status, &auth, &status_body(&[6u8; 32]))).await;
    assert_eq!(json_of(&t)["reason"], "unknown");

    // Simulator: jawaban seragam 202 tanpa memantulkan hasil, untuk pengirim salah dan benar.
    let sim = |sender: &str, text: &str| {
        serde_json::json!({ "sender": sender, "text": text }).to_string()
    };
    let msg = format!("Kode verifikasi Ruang Sehat: {token}\nSaya sendiri yang sedang masuk.");
    let (s, t) = raw(
        &pki,
        port,
        &req(
            "/otp/v1/simulator/inbound-messages",
            &auth,
            &sim("08123", "halo"),
        ),
    )
    .await;
    assert_eq!((s, json_of(&t)), (202, serde_json::json!({})));
    let (s, t) = raw(
        &pki,
        port,
        &req(
            "/otp/v1/simulator/inbound-messages",
            &auth,
            &sim(NUMBER, &msg),
        ),
    )
    .await;
    assert_eq!((s, json_of(&t)), (202, serde_json::json!({})));
    all.push_str(&t);
    let (_, t) = raw(&pki, port, &req(status, &auth, &status_body(&binding))).await;
    let v = json_of(&t);
    assert_eq!(v["state"], "verified");
    let proof = STANDARD.decode(v["proof"].as_str().unwrap()).unwrap();
    let want = MacKey::new("k1", KEY_B64).unwrap().sign(
        &MacFields {
            salt: &salt,
            challenge_id: &id,
            realm: "korporat",
            account_ref: ACCOUNT,
            purpose: "login",
            recipient: NUMBER,
        },
        &[PROOF_PREFIX, token.as_bytes()].concat(),
    );
    assert_eq!(proof, want.to_vec());
    all.push_str(&t);
    // Sekali pakai.
    let (_, t) = raw(&pki, port, &req(status, &auth, &status_body(&binding))).await;
    assert_eq!(json_of(&t)["state"], "closed");

    // Pengirim salah menutup tantangan baru.
    let (_, t) = raw(
        &pki,
        port,
        &req("/otp/v1/reverse-challenges", &auth, &create),
    )
    .await;
    let second = json_of(&t);
    let token2 = second["token"].as_str().unwrap().to_string();
    let id2 = second["challenge_id"].as_str().unwrap().to_string();
    let msg2 = format!("Kode verifikasi Ruang Sehat: {token2}");
    raw(
        &pki,
        port,
        &req(
            "/otp/v1/simulator/inbound-messages",
            &auth,
            &sim(OTHER, &msg2),
        ),
    )
    .await;
    let body2 = format!(
        r#"{{"challenge_id":"{id2}","binding":"{}"}}"#,
        hexs(&binding)
    );
    let (_, t) = raw(&pki, port, &req(status, &auth, &body2)).await;
    assert_eq!(json_of(&t)["state"], "closed");
    assert_eq!(json_of(&t)["reason"], "mismatch");
    tokio::time::sleep(Duration::from_millis(300)).await;
    server.abort();

    let security = sec.text();
    for want in [
        "\"event_type\":\"mfa_reverse_challenge\"",
        "\"event_type\":\"mfa_reverse_status\"",
        "\"event_type\":\"mfa_reverse_inbound\"",
        "\"outcome\":\"mismatch\"",
        "\"outcome\":\"verified\"",
        "\"source\":\"simulator\"",
    ] {
        assert!(security.contains(want), "{want}: {security}");
    }
    let logs = format!("{}{security}", app.text());
    for secret in [
        token.as_str(),
        token2.as_str(),
        NUMBER,
        OTHER,
        "81234567890",
        BEARER,
        KEY_B64,
        ACCOUNT,
        &hexs(&binding),
    ] {
        assert!(!logs.contains(secret), "log memuat rahasia");
    }
    assert!(!all.contains(NUMBER) && !all.contains(BEARER));
}
