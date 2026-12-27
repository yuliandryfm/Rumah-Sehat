//! Kotak notifikasi pasien `/patient/v1/notifications` (US-1001 AC1 kanal di dalam aplikasi, AC2, AC4; CR-007;
//! wireframe A02 bagian 3) lewat HTTP sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan,
//! validator token realm `admin` dan `pasien` dengan kunci realm uji, resolver akun dan penjaga sesi modul identity di
//! atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime). Tanpa variabel database, test GAGAL.
//!
//! Notifikasi dibuat lewat `notification::api::notify_patient` di transaksi sendiri (jalur yang dipakai modul bisnis),
//! dengan jam tetap per notifikasi supaya urutan terbaru dapat diperiksa.
//!
//! Skenario: urut terbaru, tanda dibaca, paginasi cursor, `no-store`; jumlah belum dibaca; tandai satu (idempoten,
//! waktu pertama) dan tandai semua; kanal per kejadian (email hanya untuk kejadian matriks berkanal email); isolasi:
//! pasien lain tidak melihat atau menandai notifikasi pasien ini (404 seragam dengan ID tak dikenal/bukan UUID);
//! jenis pesanan tujuan (`order_kind`, TD-2282) hanya untuk pesanan milik pemanggil;
//! negatif: tanpa token dan token realm admin = 401, parameter tidak valid = 422, tabel menolak UPDATE/DELETE.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;
mod identity_support;
mod valkey_support;

use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use identity_support::{new_admin, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::notification::api::{NotificationEvent, notify_patient};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::net::TcpListener;

/// Jam server proses API (waktu dibaca).
const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const LIST: &str = "/patient/v1/notifications";
const UNREAD: &str = "/patient/v1/notifications/unread-count";
const READ_ALL: &str = "/patient/v1/notifications/read-all";

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
}

impl Fixture {
    async fn new() -> Self {
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let storage = Arc::new(common::unused_file_storage());
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::new(FixedClock::new(T0)),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(pool.clone());
        let denials = DenialSink::start(
            64,
            2,
            Some(Arc::new(AuditDenialRecorder::new(
                pool.clone(),
                Arc::new(SystemClock),
            ))),
        )
        .unwrap();
        let app = build_router(state, auth, directory.clone(), directory, denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        Self { pool, addr, keys }
    }

    fn token(&self, subject: &str) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, subject)
    }

    async fn call(&self, method: &str, path: &str, token: Option<&str>) -> Resp {
        match token {
            Some(t) => {
                request(
                    self.addr,
                    method,
                    path,
                    &[&format!("Authorization: Bearer {t}")],
                )
                .await
            }
            None => request(self.addr, method, path, &[]).await,
        }
    }

    /// Satu kejadian untuk akun `account_id` pada jam `at`, lewat jalur modul bisnis (transaksi sendiri).
    async fn notify(
        &self,
        event: NotificationEvent,
        account_id: Uuid,
        subject: Uuid,
        at: OffsetDateTime,
    ) {
        let mut tx = self.pool.begin().await.unwrap();
        notify_patient(&mut tx, event, account_id, subject, &FixedClock::new(at))
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn email_jobs(&self, subject: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.job WHERE job_type = 'notification_email' AND dedupe_key LIKE $1",
        )
        .bind(format!("%:{}:%", subject.hyphenated()))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().cloned().unwrap()
}

// trace: US-1001 AC1 (kanal sesuai matriks), AC2 (isi tanpa data kesehatan: hanya kode dan ID), AC4 (urut terbaru,
// tanda belum dibaca), CR-007, ADR-034 butir 3 (paginasi cursor)
#[tokio::test]
async fn inbox_lists_newest_first_with_read_marks_and_pages() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p.subject);
    let (req, ticket, later) = (new_id(), new_id(), new_id());
    f.notify(
        NotificationEvent::IdentityRejected,
        p.account_id,
        req,
        datetime!(2027-02-27 01:00:00 UTC),
    )
    .await;
    f.notify(
        NotificationEvent::ComplaintReplied,
        p.account_id,
        ticket,
        datetime!(2027-02-28 01:00:00 UTC),
    )
    .await;
    f.notify(
        NotificationEvent::IdentityApproved,
        p.account_id,
        later,
        datetime!(2027-02-28 02:00:00 UTC),
    )
    .await;
    // Kanal: email hanya untuk kejadian matriks berkanal email.
    assert_eq!(f.email_jobs(req).await, 1);
    assert_eq!(f.email_jobs(later).await, 1);
    assert_eq!(f.email_jobs(ticket).await, 0);

    let r = f.call("GET", LIST, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("GET", "/patient/v1/notifications", &r);
    common::assert_sukses("GET", "/patient/v1/notifications");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let got = items(&r);
    assert_eq!(got.len(), 3, "{}", r.body);
    assert_eq!(got[0]["event_type"], "identity_approved");
    assert_eq!(got[0]["template_code"], "identity_approved");
    assert_eq!(got[0]["target_type"], "identity_verification_request");
    assert_eq!(got[0]["target_id"], later.to_string());
    assert_eq!(got[0]["created_at"], "2027-02-28T02:00:00Z");
    assert_eq!(got[0]["is_read"], false);
    assert!(got[0]["read_at"].is_null());
    assert_eq!(got[1]["event_type"], "complaint_replied");
    assert_eq!(got[1]["target_type"], "complaint_ticket");
    assert_eq!(got[1]["target_id"], ticket.to_string());
    assert_eq!(got[2]["event_type"], "identity_rejected");
    assert_eq!(r.json()["data"]["has_more"], false);
    assert!(r.json()["data"]["next_cursor"].is_null());
    // Hanya kunci yang dikontrakkan (tanpa teks bebas).
    let mut keys: Vec<_> = got[0].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "created_at",
            "event_type",
            "is_read",
            "notification_id",
            "order_kind",
            "read_at",
            "target_id",
            "target_type",
            "template_code"
        ]
    );

    // Paginasi: 2 + 1, tanpa duplikat.
    let r = f.call("GET", &format!("{LIST}?limit=2"), Some(&t)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let first = items(&r);
    assert_eq!(first.len(), 2);
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(cursor, first[1]["notification_id"].as_str().unwrap());
    let r = f
        .call("GET", &format!("{LIST}?limit=2&cursor={cursor}"), Some(&t))
        .await;
    let rest = items(&r);
    assert_eq!(rest.len(), 1);
    assert_eq!(rest[0]["event_type"], "identity_rejected");
    assert_eq!(r.json()["data"]["has_more"], false);

    // Jumlah belum dibaca.
    let r = f.call("GET", UNREAD, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("GET", "/patient/v1/notifications/unread-count", &r);
    common::assert_sukses("GET", "/patient/v1/notifications/unread-count");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["unread_count"], 3);
}

// trace: US-1001 AC4 (tanda dibaca), wireframe A02 "Tandai dibaca", ADR-016 butir 5 (penanda dibaca = baris baru)
#[tokio::test]
async fn mark_one_and_mark_all_read() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p.subject);
    let at = datetime!(2027-02-28 01:00:00 UTC);
    for i in 0..3 {
        f.notify(
            NotificationEvent::ComplaintReplied,
            p.account_id,
            new_id(),
            at + time::Duration::minutes(i),
        )
        .await;
    }
    let r = f.call("GET", LIST, Some(&t)).await;
    let newest = items(&r)[0]["notification_id"]
        .as_str()
        .unwrap()
        .to_string();

    let path = format!("{LIST}/{newest}/read");
    let r = f.call("POST", &path, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope(
        "POST",
        "/patient/v1/notifications/{notification_id}/read",
        &r,
    );
    common::assert_sukses("POST", "/patient/v1/notifications/{notification_id}/read");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["notification_id"], newest);
    assert_eq!(r.json()["data"]["read_at"], "2027-03-01T03:00:00Z");
    // Idempoten: satu penanda, waktu pertama.
    let r = f.call("POST", &path, Some(&t)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["read_at"], "2027-03-01T03:00:00Z");
    let marks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.in_app_notification_read WHERE in_app_notification_id = $1",
    )
    .bind(Uuid::parse_str(&newest).unwrap())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(marks, 1);

    let r = f.call("GET", LIST, Some(&t)).await;
    let got = items(&r);
    assert_eq!(got[0]["is_read"], true);
    assert_eq!(got[0]["read_at"], "2027-03-01T03:00:00Z");
    assert_eq!(got[1]["is_read"], false);
    let r = f.call("GET", UNREAD, Some(&t)).await;
    assert_eq!(r.json()["data"]["unread_count"], 2);

    let r = f.call("POST", READ_ALL, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("POST", "/patient/v1/notifications/read-all", &r);
    common::assert_sukses("POST", "/patient/v1/notifications/read-all");
    assert_eq!(r.json()["data"]["marked_count"], 2);
    assert_eq!(r.json()["data"]["has_more"], false);
    let r = f.call("GET", UNREAD, Some(&t)).await;
    assert_eq!(r.json()["data"]["unread_count"], 0);
    // Tanpa yang belum dibaca: 0, bukan galat.
    let r = f.call("POST", READ_ALL, Some(&t)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["marked_count"], 0);
}

// trace: KU-03, ADR-012 butir 1 (isolasi antarpasien; 404 seragam), US-1001 AC4
#[tokio::test]
async fn patients_never_see_or_mark_each_others_notifications() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let at = datetime!(2027-02-28 01:00:00 UTC);
    f.notify(
        NotificationEvent::ComplaintReplied,
        a.account_id,
        new_id(),
        at,
    )
    .await;
    let ta = f.token(&a.subject);
    let tb = f.token(&b.subject);
    let mine = items(&f.call("GET", LIST, Some(&ta)).await)[0]["notification_id"]
        .as_str()
        .unwrap()
        .to_string();

    let r = f.call("GET", LIST, Some(&tb)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&r).is_empty(), "{}", r.body);
    assert_eq!(
        f.call("GET", UNREAD, Some(&tb)).await.json()["data"]["unread_count"],
        0
    );
    // Cursor milik pasien lain tidak membuka apa pun.
    let r = f
        .call("GET", &format!("{LIST}?cursor={mine}"), Some(&tb))
        .await;
    assert_eq!(r.status, 200);
    assert!(items(&r).is_empty());

    // Tandai milik orang lain = sama dengan ID tak dikenal dan bukan UUID: 404 3001; tanpa penanda.
    for id in [mine.clone(), new_id().to_string(), "bukan-uuid".to_string()] {
        let r = f
            .call("POST", &format!("{LIST}/{id}/read"), Some(&tb))
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (404, "3001"),
            "{id}: {}",
            r.body
        );
    }
    common::assert_gagal("POST", "/patient/v1/notifications/{notification_id}/read");
    let r = f.call("POST", READ_ALL, Some(&tb)).await;
    assert_eq!(r.json()["data"]["marked_count"], 0);
    let marks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.in_app_notification_read WHERE in_app_notification_id = $1",
    )
    .bind(Uuid::parse_str(&mine).unwrap())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(marks, 0, "pasien lain tidak dapat menandai");
    assert_eq!(
        f.call("GET", UNREAD, Some(&ta)).await.json()["data"]["unread_count"],
        1
    );
}

// trace: coding-standards §7.3 skenario 1-2 (tanpa token, realm lain), ADR-012 butir 1
#[tokio::test]
async fn every_endpoint_rejects_missing_token_and_admin_realm() {
    let f = Fixture::new().await;
    let (_, admin_sub) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin_token = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let one = format!("{LIST}/{}/read", new_id());
    let endpoints = [
        ("GET", LIST),
        ("GET", UNREAD),
        ("POST", one.as_str()),
        ("POST", READ_ALL),
    ];
    for (m, path) in endpoints {
        for token in [None, Some(admin_token.as_str())] {
            let r = f.call(m, path, token).await;
            assert_eq!(r.status, 401, "{m} {path}: {}", r.body);
        }
    }
}

// trace: ADR-034 butir 3 (batas halaman), KU-01 (parameter tidak dikenal ditolak)
#[tokio::test]
async fn invalid_paging_parameters_are_rejected() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p.subject);
    for q in [
        "limit=0",
        "limit=101",
        "limit=abc",
        "cursor=bukan-uuid",
        "lain=1",
    ] {
        let r = f.call("GET", &format!("{LIST}?{q}"), Some(&t)).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{q}: {}",
            r.body
        );
    }
    common::assert_gagal("GET", "/patient/v1/notifications");
}

// trace: ADR-004/ADR-016 butir 5 (kelas L: isi dan penanda dibaca tidak pernah diubah atau dihapus aplikasi)
#[tokio::test]
async fn application_role_cannot_update_or_delete_notifications() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let subject = new_id();
    f.notify(
        NotificationEvent::ComplaintReplied,
        p.account_id,
        subject,
        datetime!(2027-02-28 01:00:00 UTC),
    )
    .await;
    for sql in [
        "UPDATE app.in_app_notification SET event_type = 'x' WHERE target_id = $1",
        "DELETE FROM app.in_app_notification WHERE target_id = $1",
    ] {
        let e = sqlx::query(sql)
            .bind(subject)
            .execute(&f.pool)
            .await
            .unwrap_err();
        assert!(e.as_database_error().is_some(), "{sql}: {e}");
    }
}

/// Enam karakter alfabet nomor pesanan (tanpa I, L, O, U).
fn order_code() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

/// Pesanan sintetis jenis `kind` milik pasien `p` (hanya baris `patient_order` + rekanan; tanpa status, jadwal, atau
/// harga, sehingga tidak tersentuh sapuan pesanan).
async fn order_of(f: &Fixture, p: &identity_support::Patient, kind: &str) -> Uuid {
    let patient_id: Uuid = sqlx::query_scalar("SELECT id FROM app.patient WHERE account_id = $1")
        .bind(p.account_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let partner = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 7', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .bind(format!("Klinik Notifikasi {}", order_code()))
    .execute(&f.pool)
    .await
    .unwrap();
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(p.account_id)
    .bind(format!("RS-270301-{}", order_code()))
    .bind(kind)
    .bind(patient_id)
    .bind(p.owner_care_recipient_id)
    .bind(partner)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();
    id
}

// trace: TD-2282 (notifikasi bertujuan pesanan membawa jenis pesanan supaya aplikasi membuka layar detail yang benar:
// pesanan konsultasi atau pendaftaran klinik/lab), KU-03 (jenis pesanan akun lain tidak pernah terbaca)
#[tokio::test]
async fn order_notifications_carry_the_order_kind_of_the_callers_own_orders_only() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let consult = order_of(&f, &a, "consultation").await;
    let clinic = order_of(&f, &a, "clinic_registration").await;
    let lab = order_of(&f, &a, "lab_registration").await;
    let foreign = order_of(&f, &b, "consultation").await;
    let complaint = new_id();
    let base = datetime!(2027-02-28 01:00:00 UTC);
    let events = [
        (NotificationEvent::PaymentSucceeded, consult),
        (NotificationEvent::RefundCreated, consult),
        (NotificationEvent::RefundSucceeded, consult),
        (NotificationEvent::ConsultationReminder, consult),
        (NotificationEvent::PaymentSucceeded, clinic),
        (NotificationEvent::RegistrationCheckedIn, clinic),
        (NotificationEvent::RefundFailed, lab),
        (NotificationEvent::ComplaintReplied, complaint),
        // Negatif: tujuan pesanan milik pasien lain (tidak terjadi di jalur bisnis) tidak membuka jenisnya.
        (NotificationEvent::PaymentSucceeded, foreign),
    ];
    for (i, (event, subject)) in events.iter().enumerate() {
        let at = base + time::Duration::minutes(i64::try_from(i).unwrap());
        f.notify(*event, a.account_id, *subject, at).await;
    }
    // Pasien B: notifikasi pesanannya sendiri.
    f.notify(
        NotificationEvent::PaymentSucceeded,
        b.account_id,
        foreign,
        base,
    )
    .await;

    let r = f.call("GET", LIST, Some(&f.token(&a.subject))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let got: Vec<(String, String, Value)> = items(&r)
        .iter()
        .rev()
        .map(|n| {
            (
                n["event_type"].as_str().unwrap().to_string(),
                n["target_id"].as_str().unwrap().to_string(),
                n["order_kind"].clone(),
            )
        })
        .collect();
    let want: Vec<(String, String, Value)> = [
        ("payment_succeeded", consult, json!("consultation")),
        ("refund_created", consult, json!("consultation")),
        ("refund_succeeded", consult, json!("consultation")),
        ("consultation_reminder", consult, json!("consultation")),
        ("payment_succeeded", clinic, json!("clinic_registration")),
        (
            "registration_checked_in",
            clinic,
            json!("clinic_registration"),
        ),
        ("refund_failed", lab, json!("lab_registration")),
        ("complaint_replied", complaint, Value::Null),
        ("payment_succeeded", foreign, Value::Null),
    ]
    .into_iter()
    .map(|(e, id, k)| (e.to_string(), id.to_string(), k))
    .collect();
    assert_eq!(got, want, "{}", r.body);
    // Tujuan tetap `patient_order` (kompatibel mundur); kunci `order_kind` selalu ada.
    for n in items(&r) {
        assert!(n.as_object().unwrap().contains_key("order_kind"), "{n}");
        if n["target_id"] != json!(complaint.to_string()) {
            assert_eq!(n["target_type"], "patient_order", "{n}");
        }
    }

    // Pasien B hanya melihat notifikasinya sendiri, dengan jenis pesanannya sendiri.
    let r = f.call("GET", LIST, Some(&f.token(&b.subject))).await;
    let mine = items(&r);
    assert_eq!(mine.len(), 1, "{}", r.body);
    assert_eq!(mine[0]["target_id"], foreign.to_string());
    assert_eq!(mine[0]["order_kind"], "consultation");
    for other in [consult, clinic, lab] {
        assert!(!r.body.contains(&other.to_string()), "{}", r.body);
    }
}
