//! Relay dengan penyedia SMTP (CR-059): pesan serupa Keycloak lewat relay (STARTTLS) diteruskan ke server SMTP
//! tiruan ber-TLS (TLS implisit dan STARTTLS wajib, AUTH) sebagai MIME mentah; 4xx penyedia → 451 relay, 5xx → 554.
//! Server tiruan dan CA-nya dari perlengkapan test crate smtp-submit (satu sumber, tanpa salinan).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;
#[path = "../../smtp-submit/tests/common/mod.rs"]
mod smtp_fake;

use common::{Client, FROM, RCPT, keycloak_like_message, settings};
use email_relay::{ProviderSender, Relay, SmtpSender};
use foundation::Sensitive;
use smtp_fake::{Behavior, FakeSmtp, Mode};
use std::time::Duration;
use tokio::net::TcpListener;

struct Setup {
    relay_pki: common::TestPki,
    _smtp_pki: smtp_fake::TestPki,
    relay_port: u16,
    smtp: FakeSmtp,
}

async fn setup(behavior: Behavior, tls_mode: smtp_submit::TlsMode) -> Setup {
    let relay_pki = common::TestPki::generate();
    let smtp_pki = smtp_fake::TestPki::generate("DNS:localhost,IP:127.0.0.1");
    let smtp = FakeSmtp::start(&smtp_pki, behavior).await;
    let client = smtp_submit::SmtpClient::new(&smtp_submit::SmtpConfig {
        host: "127.0.0.1".to_string(),
        port: smtp.port,
        tls_mode,
        ca_file: smtp_pki.ca.clone(),
        timeout: Duration::from_secs(5),
        credentials: smtp_submit::SmtpCredentials {
            username: smtp_fake::USERNAME.to_string(),
            password: Sensitive::new(smtp_fake::PASSWORD.to_string()),
        },
    })
    .unwrap();
    let sender = ProviderSender::Smtp(SmtpSender::new(client));
    assert_eq!(sender.label(), "smtp");
    let tls = email_relay::server_tls(&relay_pki.cert, &relay_pki.key).unwrap();
    let relay = Relay::new(settings(), tls, sender).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let relay_port = listener.local_addr().unwrap().port();
    tokio::spawn(relay.serve(listener));
    Setup {
        relay_pki,
        _smtp_pki: smtp_pki,
        relay_port,
        smtp,
    }
}

async fn relay_send(s: &Setup) -> String {
    let (mut c, greeting) = Client::connect(s.relay_port).await;
    assert!(greeting.starts_with("220"), "{greeting}");
    c.starttls(&s.relay_pki).await;
    c.send_message(FROM, RCPT, &keycloak_like_message("Verifikasi email"))
        .await
}

#[tokio::test]
async fn relay_forwards_raw_mime_over_smtp_in_both_tls_modes() {
    for (mode, tls) in [
        (Mode::Implicit, smtp_submit::TlsMode::Implicit),
        (Mode::StartTls, smtp_submit::TlsMode::StartTls),
    ] {
        let s = setup(Behavior::ok(mode), tls).await;
        let reply = relay_send(&s).await;
        assert!(reply.starts_with("250 "), "{mode:?}: {reply}");
        let r = s.smtp.records().pop().unwrap();
        let auth = r.auth.clone().unwrap();
        assert_eq!(auth.0, smtp_fake::USERNAME);
        assert!(auth.2, "AUTH hanya di dalam TLS");
        assert_eq!(r.mail_from.as_deref(), Some(format!("<{FROM}>").as_str()));
        assert_eq!(r.rcpt_to, vec![format!("<{RCPT}>")]);
        let data = String::from_utf8(r.data.unwrap()).unwrap();
        assert!(data.contains("Subject: Verifikasi email\r\n"), "{data}");
        assert!(data.contains("action-token?key=token-aksi-sintetis-uji\r\n"));
        // Dot-stuffing dibuka relay dan dipasang ulang klien SMTP: baris tetap utuh di penerima.
        assert!(data.contains("\r\n.baris diawali titik\r\n"), "{data}");
    }
}

#[tokio::test]
async fn provider_4xx_becomes_relay_451_and_5xx_becomes_554() {
    let mut b = Behavior::ok(Mode::Implicit);
    b.rcpt_reply = "450 4.2.0 Mailbox busy";
    let s = setup(b, smtp_submit::TlsMode::Implicit).await;
    let reply = relay_send(&s).await;
    assert!(reply.starts_with("451 "), "{reply}");

    let mut b = Behavior::ok(Mode::Implicit);
    b.data_reply = "550 5.7.1 Message rejected";
    let s = setup(b, smtp_submit::TlsMode::Implicit).await;
    let reply = relay_send(&s).await;
    assert!(reply.starts_with("554 "), "{reply}");

    // AUTH ditolak = masalah konfigurasi: sementara (451), pesan tidak dibuang permanen.
    let mut b = Behavior::ok(Mode::Implicit);
    b.auth_reply = "535 5.7.8 Authentication credentials invalid";
    let s = setup(b, smtp_submit::TlsMode::Implicit).await;
    let reply = relay_send(&s).await;
    assert!(reply.starts_with("451 "), "{reply}");
}
