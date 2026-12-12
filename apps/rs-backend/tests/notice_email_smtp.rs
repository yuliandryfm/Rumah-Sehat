//! Email aplikasi lewat penyedia SMTP (CR-059): pengirim email aplikasi (`ProviderNoticeSender`) dan notifikasi
//! (`ProviderMailSender`) dengan `EMAIL_PROVIDER=smtp` menyerahkan MIME ke server SMTP tiruan ber-TLS sesudah AUTH;
//! 4xx → sementara (dicoba ulang), 5xx → permanen. Tanpa database dan tanpa jaringan luar.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../../../crates/smtp-submit/tests/common/mod.rs"]
mod smtp_fake;

use email_template::RenderedEmail;
use foundation::{FixedClock, Sensitive};
use rs_backend::modules::identity::api::{NoticeError, NoticeSender, ProviderNoticeSender};
use rs_backend::modules::notification::api::{MailError, MailSender, ProviderMailSender};
use smtp_fake::{Behavior, FakeSmtp, Mode, TestPki};
use std::sync::Arc;
use std::time::Duration;

fn provider(pki: &TestPki, port: u16, mode: smtp_submit::TlsMode) -> email_relay::ProviderSender {
    let client = smtp_submit::SmtpClient::new(&smtp_submit::SmtpConfig {
        host: "127.0.0.1".to_string(),
        port,
        tls_mode: mode,
        ca_file: pki.ca.clone(),
        timeout: Duration::from_secs(5),
        credentials: smtp_submit::SmtpCredentials {
            username: smtp_fake::USERNAME.to_string(),
            password: Sensitive::new(smtp_fake::PASSWORD.to_string()),
        },
    })
    .unwrap();
    email_relay::ProviderSender::Smtp(email_relay::SmtpSender::new(client))
}

fn clock() -> Arc<FixedClock> {
    Arc::new(FixedClock::new(
        time::macros::datetime!(2026-12-12 03:04:05 UTC),
    ))
}

// trace: CR-059 (email aplikasi lewat SMTP kotak surat), US-101 AC3 (email teks "Anda sudah punya akun")
#[tokio::test]
async fn notice_sender_delivers_text_mail_over_smtp_and_maps_failures() {
    let pki = TestPki::generate("DNS:localhost,IP:127.0.0.1");
    let server = FakeSmtp::start(&pki, Behavior::ok(Mode::StartTls)).await;
    let sender = ProviderNoticeSender::new(
        provider(&pki, server.port, smtp_submit::TlsMode::StartTls),
        smtp_fake::FROM.to_string(),
        format!("Ruang Sehat <{}>", smtp_fake::FROM),
        clock(),
    );
    let body = Sensitive::new("Baris satu\nhttps://app.uji.invalid/x#t=TOKENUJI".to_string());
    sender
        .send_text(smtp_fake::RCPT, "Uji email aplikasi", &body)
        .await
        .unwrap();
    let r = server.records().pop().unwrap();
    assert!(r.auth.unwrap().2, "AUTH hanya di dalam TLS");
    assert_eq!(r.rcpt_to, vec![format!("<{}>", smtp_fake::RCPT)]);
    let data = String::from_utf8(r.data.unwrap()).unwrap();
    assert!(data.contains("Subject: Uji email aplikasi\r\n"), "{data}");
    assert!(data.contains(&format!("From: Ruang Sehat <{}>\r\n", smtp_fake::FROM)));
    assert!(data.contains("#t=TOKENUJI\r\n"));

    for (reply, expected) in [
        ("451 4.3.0 Try again later", NoticeError::Temporary),
        ("550 5.1.1 Mailbox unavailable", NoticeError::Permanent),
    ] {
        let mut b = Behavior::ok(Mode::Implicit);
        b.rcpt_reply = reply;
        let server = FakeSmtp::start(&pki, b).await;
        let sender = ProviderNoticeSender::new(
            provider(&pki, server.port, smtp_submit::TlsMode::Implicit),
            smtp_fake::FROM.to_string(),
            format!("Ruang Sehat <{}>", smtp_fake::FROM),
            clock(),
        );
        assert_eq!(
            sender.send_account_exists(smtp_fake::RCPT).await,
            Err(expected),
            "{reply}"
        );
    }
}

// trace: CR-059, US-1001 AC3 (notifikasi: sementara dicoba ulang, permanen tidak)
#[tokio::test]
async fn notification_mail_sender_delivers_multipart_over_smtp_and_maps_failures() {
    let pki = TestPki::generate("DNS:localhost,IP:127.0.0.1");
    let mail = RenderedEmail {
        subject: "Pengingat uji".to_string(),
        html: "<p>Halo</p>".to_string(),
        text: "Halo".to_string(),
    };
    let to = Sensitive::new(smtp_fake::RCPT.to_string());
    let server = FakeSmtp::start(&pki, Behavior::ok(Mode::Implicit)).await;
    let sender = ProviderMailSender::new(
        provider(&pki, server.port, smtp_submit::TlsMode::Implicit),
        smtp_fake::FROM.to_string(),
        format!("Ruang Sehat <{}>", smtp_fake::FROM),
        clock(),
    );
    sender.send(&to, &mail).await.unwrap();
    let data = String::from_utf8(server.records().pop().unwrap().data.unwrap()).unwrap();
    assert!(
        data.contains("Subject: =?UTF-8?B?UGVuZ2luZ2F0IHVqaQ==?=\r\n"),
        "{data}"
    );
    assert!(data.contains("Content-Type: multipart/alternative;"));

    let mut b = Behavior::ok(Mode::Implicit);
    b.auth_reply = "535 5.7.8 Authentication credentials invalid";
    let server = FakeSmtp::start(&pki, b).await;
    let sender = ProviderMailSender::new(
        provider(&pki, server.port, smtp_submit::TlsMode::Implicit),
        smtp_fake::FROM.to_string(),
        format!("Ruang Sehat <{}>", smtp_fake::FROM),
        clock(),
    );
    assert_eq!(sender.send(&to, &mail).await, Err(MailError::Temporary));

    let mut b = Behavior::ok(Mode::Implicit);
    b.data_reply = "554 5.6.0 Message rejected";
    let server = FakeSmtp::start(&pki, b).await;
    let sender = ProviderMailSender::new(
        provider(&pki, server.port, smtp_submit::TlsMode::Implicit),
        smtp_fake::FROM.to_string(),
        format!("Ruang Sehat <{}>", smtp_fake::FROM),
        clock(),
    );
    assert_eq!(sender.send(&to, &mail).await, Err(MailError::Permanent));
}
