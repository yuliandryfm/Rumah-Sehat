//! Klien SMTP submission (CR-059) terhadap server SMTP tiruan ber-TLS di 127.0.0.1: TLS implisit dan STARTTLS
//! wajib, AUTH, MIME mentah, pemetaan 4xx/5xx, serta skenario negatif (sertifikat tidak dipercaya/nama salah,
//! STARTTLS tidak ditawarkan, injeksi sesudah STARTTLS, AUTH ditolak/tidak ada, batas waktu, server teks polos).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Behavior, FakeSmtp, Mode, TestPki};
use foundation::Sensitive;
use smtp_submit::{RawEmail, SmtpClient, SmtpConfig, SmtpCredentials, SmtpError, TlsMode};
use std::time::{Duration, Instant};

const SAN: &str = "DNS:localhost,IP:127.0.0.1";

fn config(ca: &std::path::Path, host: &str, port: u16, mode: TlsMode) -> SmtpConfig {
    SmtpConfig {
        host: host.to_string(),
        port,
        tls_mode: mode,
        ca_file: ca.to_path_buf(),
        timeout: Duration::from_secs(5),
        credentials: SmtpCredentials {
            username: common::USERNAME.to_string(),
            password: Sensitive::new(common::PASSWORD.to_string()),
        },
    }
}

fn message() -> Vec<u8> {
    format!(
        "From: Ruang Sehat <{}>\r\nTo: <{}>\r\nSubject: Uji\r\nMIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=UTF-8\r\n\r\nBaris satu\r\n.baris diawali titik\r\nselesai\r\n",
        common::FROM,
        common::RCPT
    )
    .into_bytes()
}

async fn send(cfg: &SmtpConfig) -> Result<smtp_submit::Accepted, SmtpError> {
    let raw = message();
    SmtpClient::new(cfg)
        .unwrap()
        .send_raw(&RawEmail {
            from: common::FROM,
            to: common::RCPT,
            raw: &raw,
        })
        .await
}

async fn started(pki: &TestPki, b: Behavior) -> FakeSmtp {
    FakeSmtp::start(pki, b).await
}

fn assert_no_auth_or_mail(server: &FakeSmtp) {
    for r in server.records() {
        assert!(r.auth.is_none(), "AUTH tidak boleh terkirim: {r:?}");
        assert!(r.mail_from.is_none() && r.data.is_none(), "{r:?}");
    }
}

#[tokio::test]
async fn implicit_tls_delivers_raw_mime_after_auth() {
    let pki = TestPki::generate(SAN);
    let server = started(&pki, Behavior::ok(Mode::Implicit)).await;
    let ok = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap();
    assert_eq!(ok.queue_id.as_deref(), Some("4QUEUE42"));
    let r = server.records().pop().unwrap();
    assert_eq!(
        r.auth,
        Some((
            common::USERNAME.to_string(),
            common::PASSWORD.to_string(),
            true
        ))
    );
    assert_eq!(
        r.mail_from.as_deref(),
        Some(format!("<{}>", common::FROM).as_str())
    );
    assert_eq!(r.rcpt_to, vec![format!("<{}>", common::RCPT)]);
    // MIME mentah sampai utuh (termasuk baris diawali titik sesudah dot-unstuffing).
    assert_eq!(r.data.unwrap(), message());
    assert!(r.commands.iter().all(|(_, tls)| *tls));
}

#[tokio::test]
async fn starttls_required_upgrades_before_auth_and_reads_ehlo_again() {
    let pki = TestPki::generate(SAN);
    let server = started(&pki, Behavior::ok(Mode::StartTls)).await;
    send(&config(
        &pki.ca,
        "localhost",
        server.port,
        TlsMode::StartTls,
    ))
    .await
    .unwrap();
    let r = server.records().pop().unwrap();
    // Teks polos hanya EHLO dan STARTTLS; EHLO diulang di dalam TLS; AUTH dan pesan hanya di dalam TLS.
    let plain: Vec<_> = r
        .commands
        .iter()
        .filter(|(_, tls)| !tls)
        .map(|(c, _)| c.as_str())
        .collect();
    assert_eq!(plain, vec!["EHLO [127.0.0.1]", "STARTTLS"]);
    let secure: Vec<_> = r
        .commands
        .iter()
        .filter(|(_, tls)| *tls)
        .map(|(c, _)| c.split(' ').next().unwrap_or("").to_string())
        .collect();
    assert_eq!(secure.first().map(String::as_str), Some("EHLO"));
    assert!(secure.iter().any(|c| c == "AUTH"));
    assert!(r.auth.unwrap().2);
    assert_eq!(r.data.unwrap(), message());
}

#[tokio::test]
async fn starttls_not_offered_fails_without_plaintext_auth() {
    let pki = TestPki::generate(SAN);
    let mut b = Behavior::ok(Mode::StartTls);
    b.offer_starttls = false;
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::StartTls,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::StartTlsUnavailable);
    assert!(e.is_temporary());
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_no_auth_or_mail(&server);
}

#[tokio::test]
async fn bytes_injected_after_starttls_reply_abort_the_session() {
    let pki = TestPki::generate(SAN);
    let mut b = Behavior::ok(Mode::StartTls);
    b.inject_after_starttls = "250-smtp-palsu\r\n250 AUTH PLAIN\r\n";
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::StartTls,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::InvalidResponse);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_no_auth_or_mail(&server);
}

#[tokio::test]
async fn untrusted_certificate_is_tls_error_in_both_modes() {
    let pki = TestPki::generate(SAN);
    let other = TestPki::generate(SAN);
    for (mode, tls) in [
        (Mode::Implicit, TlsMode::Implicit),
        (Mode::StartTls, TlsMode::StartTls),
    ] {
        let server = started(&pki, Behavior::ok(mode)).await;
        let e = send(&config(&other.ca, "127.0.0.1", server.port, tls))
            .await
            .unwrap_err();
        assert_eq!(e, SmtpError::Tls, "{mode:?}");
        assert!(e.is_temporary());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_no_auth_or_mail(&server);
    }
}

#[tokio::test]
async fn certificate_name_mismatch_is_tls_error() {
    let pki = TestPki::generate("DNS:smtp-lain.uji.invalid");
    let server = started(&pki, Behavior::ok(Mode::Implicit)).await;
    let e = send(&config(
        &pki.ca,
        "localhost",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::Tls);
    assert_no_auth_or_mail(&server);
}

#[tokio::test]
async fn plaintext_server_on_implicit_port_is_tls_error() {
    let pki = TestPki::generate(SAN);
    let server = started(&pki, Behavior::ok(Mode::PlainOnly)).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::Tls);
    assert_no_auth_or_mail(&server);
}

#[tokio::test]
async fn auth_failures_are_temporary_configuration_errors() {
    let pki = TestPki::generate(SAN);
    for (reply, expected) in [
        (
            "535 5.7.8 Authentication credentials invalid",
            SmtpError::AuthRejected { code: 535 },
        ),
        (
            "454 4.7.0 Temporary authentication failure",
            SmtpError::Transient { code: 454 },
        ),
    ] {
        let mut b = Behavior::ok(Mode::Implicit);
        b.auth_reply = reply;
        let server = started(&pki, b).await;
        let e = send(&config(
            &pki.ca,
            "127.0.0.1",
            server.port,
            TlsMode::Implicit,
        ))
        .await
        .unwrap_err();
        assert_eq!(e, expected);
        assert!(e.is_temporary(), "{reply}");
        // Galat tidak membawa kredensial atau teks balasan server.
        let shown = format!("{e} {e:?}");
        assert!(!shown.contains(common::PASSWORD) && !shown.contains("credentials invalid"));
        tokio::time::sleep(Duration::from_millis(50)).await;
        for r in server.records() {
            assert!(r.mail_from.is_none());
        }
    }
}

#[tokio::test]
async fn missing_auth_capability_is_auth_unavailable() {
    let pki = TestPki::generate(SAN);
    let mut b = Behavior::ok(Mode::Implicit);
    b.offer_auth = false;
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::AuthUnavailable);
    assert!(e.is_temporary());
}

#[tokio::test]
async fn reply_4xx_is_temporary_and_5xx_is_permanent() {
    let pki = TestPki::generate(SAN);
    let mut b = Behavior::ok(Mode::Implicit);
    b.rcpt_reply = "550 5.1.1 <pasien.uji@uji.invalid>: Recipient address rejected";
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::Rejected { code: 550 });
    assert!(!e.is_temporary());
    assert!(!format!("{e} {e:?}").contains("uji.invalid"));

    let mut b = Behavior::ok(Mode::StartTls);
    b.data_reply = "451 4.3.0 Try again later";
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::StartTls,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::Transient { code: 451 });
    assert!(e.is_temporary());

    let mut b = Behavior::ok(Mode::Implicit);
    b.data_reply = "554 5.6.0 Message rejected";
    let server = started(&pki, b).await;
    let e = send(&config(
        &pki.ca,
        "127.0.0.1",
        server.port,
        TlsMode::Implicit,
    ))
    .await
    .unwrap_err();
    assert_eq!(e, SmtpError::Rejected { code: 554 });
}

#[tokio::test]
async fn silent_or_slow_server_times_out_within_configured_limit() {
    let pki = TestPki::generate(SAN);
    let port = common::silent_server().await;
    for mode in [TlsMode::Implicit, TlsMode::StartTls] {
        let mut cfg = config(&pki.ca, "127.0.0.1", port, mode);
        cfg.timeout = Duration::from_millis(300);
        let started_at = Instant::now();
        let e = send(&cfg).await.unwrap_err();
        assert_eq!(e, SmtpError::Timeout, "{mode:?}");
        assert!(e.is_temporary());
        assert!(started_at.elapsed() < Duration::from_secs(3));
    }
    // Server lambat sesudah TCP (salam tertunda melewati batas).
    let mut b = Behavior::ok(Mode::Implicit);
    b.greeting_delay = Duration::from_secs(2);
    let server = started(&pki, b).await;
    let mut cfg = config(&pki.ca, "127.0.0.1", server.port, TlsMode::Implicit);
    cfg.timeout = Duration::from_millis(300);
    assert_eq!(send(&cfg).await.unwrap_err(), SmtpError::Timeout);
}

#[tokio::test]
async fn connection_refused_is_unavailable() {
    let pki = TestPki::generate(SAN);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let e = send(&config(&pki.ca, "127.0.0.1", port, TlsMode::Implicit))
        .await
        .unwrap_err();
    assert_eq!(e, SmtpError::Unavailable);
    assert!(e.is_temporary());
}

#[tokio::test]
async fn invalid_inputs_and_ca_are_rejected_before_connecting() {
    let pki = TestPki::generate(SAN);
    let cfg = config(&pki.ca, "127.0.0.1", 1, TlsMode::Implicit);
    let client = SmtpClient::new(&cfg).unwrap();
    let raw = message();
    for (from, to, field) in [
        ("bukan-alamat", common::RCPT, "from"),
        (common::FROM, "bukan alamat", "to"),
    ] {
        assert_eq!(
            client
                .send_raw(&RawEmail {
                    from,
                    to,
                    raw: &raw
                })
                .await,
            Err(SmtpError::InvalidInput(field))
        );
    }
    assert_eq!(
        client
            .send_raw(&RawEmail {
                from: common::FROM,
                to: common::RCPT,
                raw: b""
            })
            .await,
        Err(SmtpError::InvalidInput("raw"))
    );
    let mut bad = cfg.clone();
    bad.ca_file = pki.key.clone();
    assert_eq!(SmtpClient::new(&bad).err(), Some(SmtpError::CaBundle));
    bad.ca_file = pki.dir.join("tidak-ada.pem");
    assert_eq!(SmtpClient::new(&bad).err(), Some(SmtpError::CaBundle));
    let shown = format!("{client:?}");
    assert!(
        !shown.contains(common::PASSWORD) && !shown.contains(common::USERNAME),
        "{shown}"
    );
}
