//! US-1501 AC3 peringatan Fase 1 (klarifikasi T-21, TC-US-1501-17): setiap kegagalan mencatat event audit menghasilkan
//! tepat satu entri security log berkategori kegagalan audit (`audit_write_failed`), tanpa data terlarang PRD §7.3, dan
//! menaikkan metrik penghitung [`security::audit_write_failures_total`] satu per kegagalan. Tiga jenis aksi yang
//! diuji: aksi pengguna (E-07 oleh akun), aksi sistem (E-09 oleh aktor sistem), dan login gagal (E-02 hasil gagal,
//! jalur pengambil event Keycloak). Penulisan `audit_outbox` digagalkan dengan kunci tabel (lock_timeout) seperti
//! `outbox_pg_store_failure.rs`. Berkas terpisah: penghitung bersifat global per proses dan kunci tabel tidak boleh
//! mengganggu test lain (cargo menjalankan biner test satu per satu, berkas ini hanya berisi satu test).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use audit::{
    Actor, AuditErrorKind, AuditEvent, AuditedTxError, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Subject, Value, in_audited_tx,
};
use common::*;
use foundation::{FixedClock, new_id};
use observability::LogLevel;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, subscriber};
use observability::security;
use std::convert::Infallible;
use std::sync::{Arc, Mutex};
use time::macros::datetime;
use tracing::instrument::WithSubscriber;

static REGISTRATION: ObjectPolicy =
    ObjectPolicy::non_clinical("clinic_registration", &[FieldRule::value("status")]);
static ACCOUNT: ObjectPolicy = ObjectPolicy::non_clinical("account", &[FieldRule::value("status")]);

/// Aksi sistem (proses otomatis): pendaftaran kedaluwarsa oleh aktor sistem.
fn system_event(subject: foundation::Uuid) -> AuditEvent {
    AuditEvent::new(
        EventCode::E09,
        code("clinic_registration_expired"),
        Actor::system(),
        ObjectRef::with_uuid(&REGISTRATION, new_id()),
    )
    .subject(Subject::care_recipient(subject))
    .change(FieldChange::new(
        "status",
        Some(Value::code("pending").unwrap()),
        Some(Value::code("expired").unwrap()),
    ))
    .outcome(Outcome::success())
    .context(&ctx())
}

/// Login gagal (pengambil event Keycloak): hasil gagal dengan kode alasan.
fn failed_login_event(subject: foundation::Uuid) -> AuditEvent {
    AuditEvent::new(
        EventCode::E02,
        code("login_failed"),
        Actor::account(subject, code("patient"), vec![code("account_owner")]),
        ObjectRef::with_uuid(&ACCOUNT, subject),
    )
    .subject(Subject::care_recipient(subject))
    .outcome(Outcome::failure(code("invalid_credentials")))
    .context(&ctx())
}

// trace: US-1501 AC3 (TC-US-1501-17), klarifikasi T-21 (KEPUTUSAN-197), ADR-009 butir 2
#[tokio::test]
async fn each_audit_write_failure_emits_one_security_entry_and_counts_once() {
    let app = app_pool().await;
    let relay = relay_pool().await;
    let clock = FixedClock::new(datetime!(2027-03-01 10:00:00 UTC));
    let user = new_id();
    let system = new_id();
    let login = new_id();

    let app_sink = MemorySink::default();
    let sec_sink = MemorySink::default();
    let layer = JsonLogLayer::new(
        Component::Api,
        LogLevel::Info,
        Arc::new(FixedClock::new(datetime!(2027-03-01 10:00:00 UTC))),
    )
    .with_sinks(
        Arc::new(app_sink.clone()) as Arc<dyn LogSink>,
        Arc::new(sec_sink.clone()),
    );
    let dispatch = tracing::Dispatch::new(subscriber(layer));

    // Sesi relay menahan kunci SHARE (bentrok dengan ROW EXCLUSIVE milik INSERT) selama tiga aksi.
    let mut holder = relay.begin().await.unwrap();
    sqlx::raw_sql("LOCK TABLE app.audit_outbox IN SHARE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();

    let before = security::audit_write_failures_total();
    let cases: [(&str, foundation::Uuid, AuditEvent); 3] = [
        ("e_07", user, valid_event(user)),
        ("e_09", system, system_event(system)),
        ("e_02", login, failed_login_event(login)),
    ];
    let mut jobs = Vec::new();
    for (_, _, event) in cases.iter().map(|(c, s, e)| (c, s, e.clone())) {
        let slot = Arc::new(Mutex::new(None));
        let seen = slot.clone();
        let err = in_audited_tx(&app, &clock, move |conn| {
            Box::pin(async move {
                sqlx::raw_sql("SET LOCAL lock_timeout = '300ms'")
                    .execute(&mut *conn)
                    .await
                    .unwrap();
                let job = insert_business_row(conn, "uji_audit_failure_alert").await;
                *seen.lock().unwrap() = Some(job);
                Ok::<_, Infallible>(((), vec![event]))
            })
        })
        .with_subscriber(dispatch.clone())
        .await
        .unwrap_err();
        match err {
            AuditedTxError::Audit(a) => assert_eq!(a.kind(), AuditErrorKind::Write),
            other => panic!("galat tak terduga: {other}"),
        }
        jobs.push(slot.lock().unwrap().unwrap());
    }
    holder.rollback().await.unwrap();

    // Aksi dibatalkan: tidak ada perubahan bisnis maupun event yang tersisa.
    for job in jobs {
        assert!(!business_row_exists(&app, job).await);
    }
    for (_, subject, _) in &cases {
        assert_eq!(outbox_count_for_subject(&relay, *subject).await, 0);
    }

    // Tepat tiga entri security log (satu per kegagalan) dan penghitung naik tiga.
    assert_eq!(security::audit_write_failures_total() - before, 3);
    let sec = sec_sink.lines();
    assert_eq!(sec.len(), 3, "{sec:?}");
    for ((code, subject, _), line) in cases.iter().zip(&sec) {
        assert!(
            line.contains("\"event_type\":\"audit_write_failed\""),
            "{line}"
        );
        assert!(line.contains("\"stage\":\"store_error\""), "{line}");
        assert!(
            line.contains(&format!("\"event_code\":\"{code}\"")),
            "{line}"
        );
        // Tanpa data terlarang §7.3 maupun pengenal subjek, IP, atau agen pengguna.
        for forbidden in [
            NIK,
            "198.51.100.23",
            "Mozilla",
            &subject.hyphenated().to_string(),
        ] {
            assert!(!line.contains(forbidden), "bocor {forbidden}: {line}");
        }
    }
    // Kategori kegagalan audit hanya di aliran security, tidak di log aplikasi.
    assert!(!app_sink.text().contains("audit_write_failed"));
    assert!(!app_sink.text().contains(NIK));
}
