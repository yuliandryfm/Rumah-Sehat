//! Kanal notifikasi tenaga kesehatan (US-1003 bagian tenaga kesehatan, TD-1003; dipakai US-203 AC1/AC3 dan US-304 AC2)
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime). Tanpa variabel `RS_TEST_DB_*` test
//! GAGAL. Data sintetis.
//!
//! - `notify_practitioner` di transaksi pemanggil: notifikasi di dalam aplikasi + job email
//!   `notification_practitioner_email`; ikut batal bila transaksi batal; penerima bukan tenaga kesehatan (pasien, admin,
//!   tidak ada, terhapus, dianonimkan) ditolak tanpa menulis apa pun.
//! - Kotak `/practitioner/v1/notifications` lewat router produksi (`build_router`): urut terbaru, jumlah belum dibaca,
//!   tandai satu dan semua; isolasi antar-tenaga kesehatan (404 seragam); token realm pasien dan admin `401`; token
//!   tenaga kesehatan tidak membuka kotak pasien.
//! - Pekerja email: kiriman sekali dengan templat tenaga kesehatan dan tautan aplikasi tenaga kesehatan; penerima yang
//!   tidak lagi tenaga kesehatan aktif tidak dikirimi; payload asing gagal permanen.
//!
//! Job berbagi tabel `app.job`, sehingga test berjalan satu per satu dan setiap test mulai dengan menggagalkan job email
//! tenaga kesehatan sisa test lain.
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
use common::{ADMIN_AUD, ADMIN_ISS, NAKES_AUD, NAKES_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys};
use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::{Clock, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use identity_support::{new_admin, new_patient};
use platform_jobs::{JobPayload, JobType, MaxAttempts, NewJob};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::identity::api::health_worker_notification_email;
use rs_backend::modules::notification::api::{
    JOB_PRACTITIONER_EMAIL, MAX_ATTEMPTS, MailError, MailFuture, MailSender,
    PractitionerIdentityRecipientDirectory, PractitionerNotificationEvent,
    PractitionerNotificationJobs, PractitionerNotifyError, notify_practitioner,
    practitioner_worker_config,
};
use serde_json::Value;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::net::TcpListener;
use tokio::sync::MutexGuard;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Jam server proses API (waktu dibaca).
const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const LIST: &str = "/practitioner/v1/notifications";
const UNREAD: &str = "/practitioner/v1/notifications/unread-count";
const READ_ALL: &str = "/practitioner/v1/notifications/read-all";

/// Pengirim tiruan: mencatat kiriman.
#[derive(Default)]
struct FakeMail {
    sent: Mutex<Vec<(String, RenderedEmail)>>,
}

impl MailSender for FakeMail {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((to.expose().clone(), mail.clone()));
            Ok::<(), MailError>(())
        })
    }
}

struct Fixture {
    _serial: MutexGuard<'static, ()>,
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
    mail: Arc<FakeMail>,
    jobs: PractitionerNotificationJobs,
}

/// Tenaga kesehatan sintetis: akun realm `nakes` berstatus `status`.
struct Worker {
    account: Uuid,
    subject: String,
    email: String,
}

impl Fixture {
    async fn new() -> Self {
        let serial = SERIAL.lock().await;
        let pool = files::app_pool().await;
        sqlx::query(
            "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
             last_error = 'test_cleanup' WHERE job_type = $1 AND status IN ('queued', 'running')",
        )
        .bind(JOB_PRACTITIONER_EMAIL)
        .execute(&pool)
        .await
        .unwrap();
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
        let mail = Arc::new(FakeMail::default());
        let jobs = PractitionerNotificationJobs::new(
            pool.clone(),
            Arc::new(PractitionerIdentityRecipientDirectory::new(pool.clone())),
            mail.clone(),
            Branding {
                app_link: AppLink::new("https://nakes.example.test/buka").unwrap(),
                support: SupportContact::new("bantuan@example.test").unwrap(),
            },
            // Jam pekerja sesudah semua jam kejadian (T0) dan jam penjadwalan job uji: setiap job uji sudah jatuh tempo.
            Arc::new(FixedClock::new(T0 + time::Duration::hours(1))),
            practitioner_worker_config().unwrap(),
        );
        Self {
            _serial: serial,
            pool,
            addr,
            keys,
            mail,
            jobs,
        }
    }

    async fn worker(&self, status: &str) -> Worker {
        let account = new_id();
        let subject = format!("uji-nakes-notif-{}", account.simple());
        let email = format!("{subject}@example.com");
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'health_worker', 'nakes', $2, $3, $4, now())",
        )
        .bind(account)
        .bind(&subject)
        .bind(&email)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        Worker {
            account,
            subject,
            email,
        }
    }

    fn nakes(&self, subject: &str) -> String {
        common::token(&self.keys.nakes, NAKES_ISS, NAKES_AUD, subject)
    }

    async fn call(&self, method: &str, path: &str, token: Option<&str>) -> Resp {
        match token {
            Some(t) => {
                common::request(
                    self.addr,
                    method,
                    path,
                    &[&format!("Authorization: Bearer {t}")],
                )
                .await
            }
            None => common::request(self.addr, method, path, &[]).await,
        }
    }

    /// Satu kejadian untuk `account` pada jam `at`, lewat jalur modul bisnis (transaksi sendiri).
    async fn notify(
        &self,
        event: PractitionerNotificationEvent,
        account: Uuid,
        subject: Uuid,
        at: OffsetDateTime,
    ) -> Result<(), PractitionerNotifyError> {
        let mut tx = self.pool.begin().await.unwrap();
        let r = notify_practitioner(&mut tx, event, account, subject, &FixedClock::new(at)).await;
        if r.is_ok() {
            tx.commit().await.unwrap();
        } else {
            tx.rollback().await.unwrap();
        }
        r
    }

    async fn in_app(&self, subject: Uuid) -> Vec<(Uuid, String, Option<String>)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type, target_type FROM app.in_app_notification \
             WHERE target_id = $1 ORDER BY created_at",
        )
        .bind(subject)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn email_jobs(&self, subject: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.job WHERE job_type = $1 AND dedupe_key LIKE $2",
        )
        .bind(JOB_PRACTITIONER_EMAIL)
        .bind(format!("%:{}:%", subject.hyphenated()))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// (status, kode galat) job email tenaga kesehatan untuk entitas `subject`.
    async fn job_state(&self, subject: Uuid) -> (String, Option<String>) {
        sqlx::query_as(
            "SELECT status, last_error FROM app.job WHERE job_type = $1 AND dedupe_key LIKE $2",
        )
        .bind(JOB_PRACTITIONER_EMAIL)
        .bind(format!("%:{}:%", subject.hyphenated()))
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    fn sent(&self) -> Vec<(String, RenderedEmail)> {
        self.mail.sent.lock().unwrap().clone()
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

// trace: US-1003 AC1 (email dan di dalam aplikasi), US-203 AC3, TD-1003 (kanal tenaga kesehatan), CR-007 (urut
// terbaru, tanda belum dibaca), ADR-034 butir 3 (paginasi cursor)
#[tokio::test]
async fn practitioner_inbox_lists_newest_first_and_marks_read() {
    let f = Fixture::new().await;
    let w = f.worker("active").await;
    let t = f.nakes(&w.subject);
    let (decision, order) = (new_id(), new_id());
    f.notify(
        PractitionerNotificationEvent::VerificationRejected,
        w.account,
        decision,
        datetime!(2027-02-27 01:00:00 UTC),
    )
    .await
    .unwrap();
    f.notify(
        PractitionerNotificationEvent::ConsultationBooked,
        w.account,
        order,
        datetime!(2027-02-28 01:00:00 UTC),
    )
    .await
    .unwrap();
    assert_eq!(f.email_jobs(decision).await, 1);
    assert_eq!(f.email_jobs(order).await, 1);
    assert_eq!(
        f.in_app(decision).await,
        vec![(
            w.account,
            "practitioner_verification_rejected".to_string(),
            Some("health_worker_verification_decision".to_string())
        )]
    );

    let r = f.call("GET", LIST, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("GET", "/practitioner/v1/notifications", &r);
    common::assert_sukses("GET", "/practitioner/v1/notifications");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let got = items(&r);
    assert_eq!(got.len(), 2, "{}", r.body);
    assert_eq!(got[0]["event_type"], "practitioner_consultation_booked");
    assert_eq!(got[0]["template_code"], "practitioner_consultation_booked");
    assert_eq!(got[0]["target_type"], "consultation_booking");
    assert_eq!(got[0]["target_id"], order.to_string());
    assert_eq!(got[0]["created_at"], "2027-02-28T01:00:00Z");
    assert_eq!(got[0]["is_read"], false);
    assert_eq!(got[1]["event_type"], "practitioner_verification_rejected");
    assert_eq!(got[1]["target_id"], decision.to_string());
    // Hanya kunci yang dikontrakkan (tanpa teks bebas, kode alasan, atau nama pasien).
    let mut keys: Vec<_> = got[0].as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "created_at",
            "event_type",
            "is_read",
            "notification_id",
            "read_at",
            "target_id",
            "target_type",
            "template_code"
        ]
    );
    let r = f.call("GET", &format!("{LIST}?limit=1"), Some(&t)).await;
    assert_eq!(items(&r).len(), 1);
    assert_eq!(r.json()["data"]["has_more"], true);

    let r = f.call("GET", UNREAD, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("GET", "/practitioner/v1/notifications/unread-count", &r);
    common::assert_sukses("GET", "/practitioner/v1/notifications/unread-count");
    assert_eq!(r.json()["data"]["unread_count"], 2);

    let newest = got[0]["notification_id"].as_str().unwrap().to_string();
    let r = f
        .call("POST", &format!("{LIST}/{newest}/read"), Some(&t))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope(
        "POST",
        "/practitioner/v1/notifications/{notification_id}/read",
        &r,
    );
    common::assert_sukses(
        "POST",
        "/practitioner/v1/notifications/{notification_id}/read",
    );
    assert_eq!(r.json()["data"]["read_at"], "2027-03-01T03:00:00Z");
    assert_eq!(
        f.call("GET", UNREAD, Some(&t)).await.json()["data"]["unread_count"],
        1
    );

    let r = f.call("POST", READ_ALL, Some(&t)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("POST", "/practitioner/v1/notifications/read-all", &r);
    common::assert_sukses("POST", "/practitioner/v1/notifications/read-all");
    assert_eq!(r.json()["data"]["marked_count"], 1);
    assert_eq!(
        f.call("GET", UNREAD, Some(&t)).await.json()["data"]["unread_count"],
        0
    );
}

// trace: KU-03, ADR-012 butir 1 (isolasi antar-akun; 404 seragam), TD-1003 (kotak tenaga kesehatan terpisah dari
// kotak pasien), coding-standards §7.3 (tanpa token, realm lain = 401)
#[tokio::test]
async fn practitioners_never_see_others_and_other_realms_are_refused() {
    let f = Fixture::new().await;
    let a = f.worker("active").await;
    let b = f.worker("active").await;
    f.notify(
        PractitionerNotificationEvent::VerificationApproved,
        a.account,
        new_id(),
        datetime!(2027-02-28 01:00:00 UTC),
    )
    .await
    .unwrap();
    let ta = f.nakes(&a.subject);
    let tb = f.nakes(&b.subject);
    let mine = items(&f.call("GET", LIST, Some(&ta)).await)[0]["notification_id"]
        .as_str()
        .unwrap()
        .to_string();

    let r = f.call("GET", LIST, Some(&tb)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&r).is_empty(), "{}", r.body);
    let r = f
        .call("GET", &format!("{LIST}?cursor={mine}"), Some(&tb))
        .await;
    assert!(items(&r).is_empty());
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
    common::assert_gagal(
        "POST",
        "/practitioner/v1/notifications/{notification_id}/read",
    );
    assert_eq!(
        f.call("POST", READ_ALL, Some(&tb)).await.json()["data"]["marked_count"],
        0
    );
    assert_eq!(
        f.call("GET", UNREAD, Some(&ta)).await.json()["data"]["unread_count"],
        1
    );

    // Realm lain: pasien dan admin ditolak 401 di setiap endpoint; tanpa token juga.
    let p = new_patient(&f.pool).await;
    let patient_token = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject);
    let (_, admin_sub) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin_token = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let one = format!("{LIST}/{mine}/read");
    for (m, path) in [
        ("GET", LIST),
        ("GET", UNREAD),
        ("POST", one.as_str()),
        ("POST", READ_ALL),
    ] {
        for token in [
            None,
            Some(patient_token.as_str()),
            Some(admin_token.as_str()),
        ] {
            let r = f.call(m, path, token).await;
            assert_eq!(r.status, 401, "{m} {path}: {}", r.body);
        }
    }
    // Token tenaga kesehatan tidak membuka kotak pasien.
    let r = f.call("GET", "/patient/v1/notifications", Some(&ta)).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let marks: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.in_app_notification_read WHERE in_app_notification_id = $1",
    )
    .bind(Uuid::parse_str(&mine).unwrap())
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(marks, 0, "akun lain tidak dapat menandai");
}

// trace: ADR-034 butir 3 (batas halaman), KU-01 (parameter tidak dikenal ditolak)
#[tokio::test]
async fn invalid_paging_parameters_are_rejected() {
    let f = Fixture::new().await;
    let w = f.worker("active").await;
    let t = f.nakes(&w.subject);
    for q in ["limit=0", "limit=101", "cursor=bukan-uuid", "lain=1"] {
        let r = f.call("GET", &format!("{LIST}?{q}"), Some(&t)).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{q}: {}",
            r.body
        );
    }
    common::assert_gagal("GET", "/practitioner/v1/notifications");
}

// trace: TD-1003 negatif (kejadian tenaga kesehatan tidak pernah ditulis ke akun lain; gagal-tertutup), US-1003 AC1
// (kanal ikut transaksi pemanggil)
#[tokio::test]
async fn only_practitioner_accounts_receive_and_rollback_leaves_nothing() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let (admin, _) = new_admin(&f.pool, &[authz::AdminSubRole::Verifier]).await;
    let deleted = f.worker("active").await;
    sqlx::query("UPDATE app.account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1")
        .bind(deleted.account)
        .execute(&f.pool)
        .await
        .unwrap();
    for (account, case) in [
        (p.account_id, "pasien"),
        (admin, "admin"),
        (new_id(), "tidak ada"),
        (deleted.account, "terhapus"),
    ] {
        let subject = new_id();
        let r = f
            .notify(
                PractitionerNotificationEvent::VerificationRejected,
                account,
                subject,
                T0,
            )
            .await;
        assert_eq!(r, Err(PractitionerNotifyError::NotPractitioner), "{case}");
        assert!(f.in_app(subject).await.is_empty(), "{case}");
        assert_eq!(f.email_jobs(subject).await, 0, "{case}");
    }

    // Transaksi pemanggil batal: tidak ada notifikasi dan job.
    let w = f.worker("active").await;
    let subject = new_id();
    let mut tx = f.pool.begin().await.unwrap();
    notify_practitioner(
        &mut tx,
        PractitionerNotificationEvent::ConsultationBookedStarted,
        w.account,
        subject,
        &FixedClock::new(T0),
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    assert!(f.in_app(subject).await.is_empty());
    assert_eq!(f.email_jobs(subject).await, 0);

    // Akun tenaga kesehatan belum aktivasi tetap mendapat notifikasi di dalam aplikasi (dibaca setelah aktivasi).
    let pending = f.worker("pending_activation").await;
    let subject = new_id();
    f.notify(
        PractitionerNotificationEvent::VerificationRejected,
        pending.account,
        subject,
        T0,
    )
    .await
    .unwrap();
    assert_eq!(f.in_app(subject).await.len(), 1);
}

// trace: US-1003 AC1 (email tenaga kesehatan), ADR-038 butir 11 (tanpa nama pasien atau keluhan), TD-1003 (tautan
// aplikasi tenaga kesehatan; penerima dicek ulang saat kirim)
#[tokio::test]
async fn worker_mails_active_practitioners_once_with_their_template() {
    let f = Fixture::new().await;
    let w = f.worker("active").await;
    let subject = new_id();
    f.notify(
        PractitionerNotificationEvent::ConsultationBookedStarted,
        w.account,
        subject,
        T0,
    )
    .await
    .unwrap();
    assert_eq!(f.jobs.round().await.unwrap().succeeded, 1);
    assert_eq!(f.jobs.round().await.unwrap().claimed, 0);
    assert_eq!(f.job_state(subject).await, ("succeeded".to_string(), None));
    let (to, mail) = f.sent().pop().unwrap();
    assert_eq!(to, w.email);
    assert_eq!(
        mail.subject,
        "Sesi konsultasi Anda sudah dimulai dan pasien menunggu"
    );
    assert!(
        mail.text
            .contains("Buka aplikasi tenaga kesehatan: https://nakes.example.test/buka")
    );
    assert!(!mail.text.contains("Buka aplikasi Ruang Sehat"));

    // Akun dinonaktifkan setelah dijadwalkan, atau belum aktivasi: tidak dikirim, gagal final.
    for status in ["inactive", "pending_activation"] {
        let other = f.worker("active").await;
        let subject = new_id();
        f.notify(
            PractitionerNotificationEvent::VerificationApproved,
            other.account,
            subject,
            T0,
        )
        .await
        .unwrap();
        sqlx::query("UPDATE app.account SET status = $2, status_changed_at = now() WHERE id = $1")
            .bind(other.account)
            .bind(status)
            .execute(&f.pool)
            .await
            .unwrap();
        assert!(
            health_worker_notification_email(&f.pool, other.account)
                .await
                .unwrap()
                .is_none(),
            "{status}"
        );
        assert_eq!(f.jobs.round().await.unwrap().failed, 1, "{status}");
        assert_eq!(
            f.job_state(subject).await,
            (
                "failed".to_string(),
                Some("recipient_unavailable".to_string())
            ),
            "{status}"
        );
    }
    // Alamat pasien tidak pernah terbaca lewat direktori tenaga kesehatan.
    let p = new_patient(&f.pool).await;
    assert!(
        health_worker_notification_email(&f.pool, p.account_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(f.sent().len(), 1);
}

// Payload asing, kurang, berlebih, atau kejadian tak dikenal (termasuk kejadian pasien): gagal permanen tanpa kiriman.
#[tokio::test]
async fn malformed_practitioner_jobs_fail_without_sending() {
    let f = Fixture::new().await;
    let w = f.worker("active").await;
    let event = |c: &str| JobPayload::new().with_code("event", c).unwrap();
    for (payload, expected) in [
        (JobPayload::new(), "invalid_payload"),
        (
            event("practitioner_verification_rejected"),
            "invalid_payload",
        ),
        (
            event("practitioner_verification_rejected")
                .with_id("account_id", w.account)
                .unwrap()
                .with_id("subject_id", new_id())
                .unwrap(),
            "invalid_payload",
        ),
        (
            event("identity_approved")
                .with_id("account_id", w.account)
                .unwrap(),
            "unknown_event",
        ),
        (
            event("kejadian_lain")
                .with_id("account_id", w.account)
                .unwrap(),
            "unknown_event",
        ),
    ] {
        let job = NewJob::new(
            JobType::new(JOB_PRACTITIONER_EMAIL).unwrap(),
            payload,
            SystemClock.now(),
            MaxAttempts::new(MAX_ATTEMPTS).unwrap(),
        );
        let mut tx = f.pool.begin().await.unwrap();
        platform_jobs::enqueue(&mut *tx, &job).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(f.jobs.round().await.unwrap().failed, 1, "{expected}");
        let last: Option<String> = sqlx::query_scalar(
            "SELECT last_error FROM app.job WHERE job_type = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(JOB_PRACTITIONER_EMAIL)
        .fetch_one(&f.pool)
        .await
        .unwrap();
        assert_eq!(last.as_deref(), Some(expected));
    }
    assert!(f.sent().is_empty());
}
