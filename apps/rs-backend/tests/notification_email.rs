//! US-1001 slice 2 (T1 karena membaca alamat dari modul `identity`): modul `notification` terhadap PostgreSQL 18
//! sekali pakai (`scripts/db-ephemeral.sh`) dengan pengirim email tiruan. Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Job berbagi tabel `app.job`, sehingga test di berkas ini berjalan satu per satu dan setiap test mulai dengan
//! menggagalkan job notifikasi sisa test lain.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::{Clock, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::{Component, EnvSource, JsonLogLayer, LogLevel, MemorySink, subscriber};
use platform_jobs::{
    ClaimRequest, EnqueueOutcome, JobPayload, JobType, MaxAttempts, NewJob, WorkerId, claim,
};
use rs_backend::modules::identity::api::patient_notification_email;
use rs_backend::modules::notification::api::{
    DirectoryError, IdentityRecipientDirectory, JOB_EMAIL, MAX_ATTEMPTS, MailError, MailFuture,
    MailSender, NotificationEvent, NotificationJobs, RecipientDirectory, RecipientFuture, enqueue,
    worker_config,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::{Arc, Mutex};
use tokio::sync::MutexGuard;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Pengirim tiruan: mencatat kiriman; gagal sesuai `failure` bila diisi.
#[derive(Default)]
struct FakeMail {
    sent: Mutex<Vec<(String, RenderedEmail)>>,
    attempts: Mutex<usize>,
    failure: Mutex<Option<MailError>>,
}

impl MailSender for FakeMail {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            *self.attempts.lock().unwrap() += 1;
            if let Some(e) = *self.failure.lock().unwrap() {
                return Err(e);
            }
            self.sent
                .lock()
                .unwrap()
                .push((to.expose().clone(), mail.clone()));
            Ok(())
        })
    }
}

struct BrokenDirectory;

impl RecipientDirectory for BrokenDirectory {
    fn email(&self, _account_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async { Err(DirectoryError) })
    }
}

struct Env {
    _serial: MutexGuard<'static, ()>,
    pool: PgPool,
    mail: Arc<FakeMail>,
    clock: Arc<FixedClock>,
    jobs: NotificationJobs,
}

fn branding() -> Branding {
    Branding {
        app_link: AppLink::new("https://app.example.test/buka").unwrap(),
        support: SupportContact::new("bantuan@example.test").unwrap(),
    }
}

fn jobs_with(env: &Env, directory: Arc<dyn RecipientDirectory>) -> NotificationJobs {
    NotificationJobs::new(
        env.pool.clone(),
        directory,
        env.mail.clone(),
        branding(),
        env.clock.clone(),
        worker_config().unwrap(),
    )
}

async fn start() -> Env {
    let serial = SERIAL.lock().await;
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .expect("jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`");
    let pool = PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap();
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type = 'notification_email' AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mail = Arc::new(FakeMail::default());
    let clock = Arc::new(FixedClock::new(SystemClock.now()));
    let jobs = NotificationJobs::new(
        pool.clone(),
        Arc::new(IdentityRecipientDirectory::new(pool.clone())),
        mail.clone(),
        branding(),
        clock.clone(),
        worker_config().unwrap(),
    );
    Env {
        _serial: serial,
        pool,
        mail,
        clock,
        jobs,
    }
}

impl Env {
    async fn account_with(&self, email: &str, status: &str) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'patient', 'pasien', $2, $3, $4, now(), 'Pasien Sintetis')",
        )
        .bind(id)
        .bind(format!("uji-notif-{id}"))
        .bind(email)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// Akun pasien aktif dengan alamat sintetis.
    async fn patient(&self) -> (Uuid, String) {
        let email = format!("uji-notif-{}@example.com", new_id().simple());
        (self.account_with(&email, "active").await, email)
    }

    async fn schedule(&self, event: NotificationEvent, account: Uuid, subject: Uuid) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let out = enqueue(&mut tx, event, account, subject, self.clock.as_ref())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        match out {
            EnqueueOutcome::Enqueued(id) => id.as_uuid(),
            EnqueueOutcome::Duplicate => panic!("job baru diharapkan"),
        }
    }

    async fn approved(&self, account: Uuid) -> Uuid {
        self.schedule(NotificationEvent::IdentityApproved, account, new_id())
            .await
    }

    /// (status, percobaan, kode galat) job.
    async fn job(&self, id: Uuid) -> (String, i16, Option<String>) {
        sqlx::query_as("SELECT status, attempt_count, last_error FROM app.job WHERE id = $1")
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn queued(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.job WHERE job_type = 'notification_email' AND status = 'queued'",
        )
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    fn sent(&self) -> Vec<(String, RenderedEmail)> {
        self.mail.sent.lock().unwrap().clone()
    }

    fn attempts(&self) -> usize {
        *self.mail.attempts.lock().unwrap()
    }

    fn fail_with(&self, e: Option<MailError>) {
        *self.mail.failure.lock().unwrap() = e;
    }
}

// trace: US-1001 AC1, AC2 (email diserahkan dengan templat kejadian; tanpa nama dan tanpa data klinis)
#[tokio::test]
async fn scheduled_event_is_handed_over_once_with_its_template() {
    let env = start().await;
    for (event, subject) in [
        (
            NotificationEvent::IdentityApproved,
            "Verifikasi identitas Anda disetujui",
        ),
        (
            NotificationEvent::IdentityRejected,
            "Verifikasi identitas Anda belum dapat disetujui",
        ),
    ] {
        let (account, email) = env.patient().await;
        let job = env.schedule(event, account, new_id()).await;
        assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
        assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
        assert_eq!(env.job(job).await, ("succeeded".into(), 1, None));
        let (to, mail) = env.sent().pop().unwrap();
        assert_eq!(to, email);
        assert_eq!(mail.subject, subject);
        assert!(mail.text.contains("https://app.example.test/buka"));
        assert!(mail.text.contains("bantuan@example.test"));
        assert!(!mail.text.contains("Sintetis") && !mail.html.contains("Sintetis"));
    }
    assert_eq!(env.sent().len(), 2);
}

// trace: US-1001 AC1 (job ikut transaksi pemanggil)
#[tokio::test]
async fn rolled_back_transaction_leaves_no_job() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let mut tx = env.pool.begin().await.unwrap();
    let out = enqueue(
        &mut tx,
        NotificationEvent::IdentityApproved,
        account,
        new_id(),
        env.clock.as_ref(),
    )
    .await
    .unwrap();
    assert!(matches!(out, EnqueueOutcome::Enqueued(_)));
    tx.rollback().await.unwrap();
    assert_eq!(env.queued().await, 0);
    assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
    assert_eq!(env.attempts(), 0);
}

// trace: KEPUTUSAN-714 (deduplikasi per kejadian dan entitas)
#[tokio::test]
async fn dedupe_is_per_event_and_subject_entity() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let subject = new_id();
    let first = env
        .schedule(NotificationEvent::IdentityApproved, account, subject)
        .await;
    let mut tx = env.pool.begin().await.unwrap();
    let again = enqueue(
        &mut tx,
        NotificationEvent::IdentityApproved,
        account,
        subject,
        env.clock.as_ref(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(again, EnqueueOutcome::Duplicate);
    // Kejadian lain untuk entitas yang sama, dan entitas lain untuk kejadian yang sama, bukan duplikat.
    env.schedule(NotificationEvent::IdentityRejected, account, subject)
        .await;
    env.schedule(NotificationEvent::IdentityApproved, account, new_id())
        .await;
    assert_eq!(env.queued().await, 3);
    let key: String = sqlx::query_scalar("SELECT dedupe_key FROM app.job WHERE id = $1")
        .bind(first)
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(
        key,
        format!("notification_email:identity_approved:{subject}:{account}")
    );
}

// trace: KEPUTUSAN-714 (dua penerima untuk kejadian dan entitas yang sama: keduanya dikirimi)
#[tokio::test]
async fn two_recipients_of_one_event_are_both_mailed() {
    let env = start().await;
    let (first, first_email) = env.patient().await;
    let (second, second_email) = env.patient().await;
    let subject = new_id();
    for account in [first, second] {
        env.schedule(NotificationEvent::IdentityApproved, account, subject)
            .await;
    }
    assert_eq!(env.queued().await, 2);
    for _ in 0..2 {
        assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
    }
    let mut to: Vec<String> = env.sent().into_iter().map(|(to, _)| to).collect();
    to.sort();
    let mut expected = vec![first_email, second_email];
    expected.sort();
    assert_eq!(to, expected);
}

// trace: KEPUTUSAN-714 (deduplikasi hanya selama job antre atau berjalan)
#[tokio::test]
async fn same_enqueue_after_success_is_enqueued_again() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let subject = new_id();
    let first = env
        .schedule(NotificationEvent::IdentityApproved, account, subject)
        .await;
    assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
    assert_eq!(env.job(first).await.0, "succeeded");
    // `schedule` panik bila hasilnya Duplicate.
    let second = env
        .schedule(NotificationEvent::IdentityApproved, account, subject)
        .await;
    assert_ne!(first, second);
    assert_eq!(env.queued().await, 1);
}

// trace: ADR-005 (baris job tanpa alamat, nama, dan entitas di payload)
#[tokio::test]
async fn job_row_holds_only_event_and_account_id() {
    let env = start().await;
    let (account, email) = env.patient().await;
    let id = env.approved(account).await;
    let (payload, row): (Value, String) =
        sqlx::query_as("SELECT payload, to_jsonb(j)::text FROM app.job j WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(
        payload,
        json!({"event": "identity_approved", "account_id": account.to_string()})
    );
    assert!(!row.contains(&email) && !row.contains('@') && !row.contains("Sintetis"));
}

// trace: US-1001 AC3 (gagal sementara dicoba ulang dengan jeda, lalu berhasil)
#[tokio::test]
async fn temporary_failure_is_retried_after_backoff() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    env.fail_with(Some(MailError::Temporary));
    assert_eq!(env.jobs.round().await.unwrap().requeued, 1);
    assert_eq!(
        env.job(id).await,
        ("queued".into(), 1, Some("mail_temporary".into()))
    );
    // Belum jatuh tempo: tidak diambil.
    assert!(env.clock.advance(time::Duration::seconds(29)));
    assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
    env.fail_with(None);
    assert!(env.clock.advance(time::Duration::seconds(2)));
    assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
    assert_eq!(env.job(id).await, ("succeeded".into(), 2, None));
    assert_eq!(env.sent().len(), 1);
}

// trace: US-1001 AC3 (kegagalan akhir tercatat setelah percobaan habis; job lain tidak terhenti)
#[tokio::test]
async fn exhausted_retries_are_recorded_as_failed() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    env.fail_with(Some(MailError::Temporary));
    for _ in 0..MAX_ATTEMPTS {
        assert_eq!(env.jobs.round().await.unwrap().claimed, 1);
        assert!(env.clock.advance(time::Duration::hours(1)));
    }
    assert_eq!(
        env.job(id).await,
        ("failed".into(), MAX_ATTEMPTS, Some("mail_temporary".into()))
    );
    env.fail_with(None);
    let next = env.approved(account).await;
    assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
    assert_eq!(env.job(next).await.0, "succeeded");
    assert_eq!(env.attempts(), usize::try_from(MAX_ATTEMPTS).unwrap() + 1);
}

// trace: US-1001 AC3 (penolakan permanen tercatat tanpa diulang)
#[tokio::test]
async fn permanent_rejection_is_final_and_recorded() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    env.fail_with(Some(MailError::Permanent));
    assert_eq!(env.jobs.round().await.unwrap().failed, 1);
    assert_eq!(
        env.job(id).await,
        ("failed".into(), 1, Some("mail_rejected".into()))
    );
    assert!(env.clock.advance(time::Duration::hours(2)));
    assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
    assert_eq!(env.attempts(), 1);
}

// trace: US-1001 AC3 (pekerja mati: sewa habis disapu dan job dicoba lagi)
#[tokio::test]
async fn job_of_a_dead_worker_is_retried_after_its_lease() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    let worker = WorkerId::new("notification_worker").unwrap();
    let taken = claim(
        &env.pool,
        &ClaimRequest {
            worker: &worker,
            job_types: &[JobType::new(JOB_EMAIL).unwrap()],
            limit: 1,
            lease: time::Duration::seconds(60),
        },
        env.clock.as_ref(),
    )
    .await
    .unwrap();
    assert_eq!(taken.len(), 1);
    assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
    assert!(env.clock.advance(time::Duration::seconds(61)));
    assert_eq!(env.jobs.round().await.unwrap().succeeded, 1);
    assert_eq!(env.job(id).await, ("succeeded".into(), 2, None));
}

/// Mengubah akun lewat SQL `set` (uji saja), lalu memeriksa accessor identity dan hasil job.
async fn assert_never_mailed(env: &Env, account: Uuid, case: &str) {
    assert!(
        patient_notification_email(&env.pool, account)
            .await
            .unwrap()
            .is_none(),
        "{case}"
    );
    let id = env.approved(account).await;
    assert_eq!(env.jobs.round().await.unwrap().failed, 1, "{case}");
    assert_eq!(
        env.job(id).await,
        ("failed".into(), 1, Some("recipient_unavailable".into())),
        "{case}"
    );
    assert_eq!(env.attempts(), 0, "{case}");
}

// trace: US-1001 (accessor identity, T1: akun terhapus, belum terverifikasi, nonaktif, anonim, bukan pasien, tidak ada)
#[tokio::test]
async fn only_live_verified_patients_have_an_address() {
    let env = start().await;
    let (ok, email) = env.patient().await;
    assert_eq!(
        patient_notification_email(&env.pool, ok)
            .await
            .unwrap()
            .map(|e| e.expose().clone()),
        Some(email)
    );

    for status in ["pending_provisioning", "pending_activation", "inactive"] {
        let id = env
            .account_with(&format!("{}@example.com", new_id().simple()), status)
            .await;
        assert_never_mailed(&env, id, status).await;
    }
    // Bentuk bukan hasil normalisasi (huruf besar, spasi, percobaan injeksi header): gagal-tertutup.
    for bad in [
        format!("UJI-{}@example.com", new_id().simple()),
        format!(" {}@example.com", new_id().simple()),
        format!("{}@example.com\r\nBcc: x@example.com", new_id().simple()),
    ] {
        let id = env.account_with(&bad, "active").await;
        assert_never_mailed(&env, id, "bentuk alamat").await;
    }
    let (deleted, _) = env.patient().await;
    sqlx::query("UPDATE app.account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1")
        .bind(deleted)
        .execute(&env.pool)
        .await
        .unwrap();
    assert_never_mailed(&env, deleted, "terhapus").await;

    let (anonymized, _) = env.patient().await;
    sqlx::query("UPDATE app.account SET anonymized_at = now() WHERE id = $1")
        .bind(anonymized)
        .execute(&env.pool)
        .await
        .unwrap();
    assert_never_mailed(&env, anonymized, "dianonimkan").await;

    for (kind, realm) in [
        ("rs_admin", "admin"),
        ("health_worker", "nakes"),
        ("corporate_admin", "korporat"),
    ] {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, $2, $3, $4, $5, 'active', now(), 'Staf Sintetis')",
        )
        .bind(id)
        .bind(kind)
        .bind(realm)
        .bind(format!("uji-notif-{id}"))
        .bind(format!("{}@example.com", id.simple()))
        .execute(&env.pool)
        .await
        .unwrap();
        assert_never_mailed(&env, id, kind).await;
    }
    assert_never_mailed(&env, new_id(), "akun tidak ada").await;
}

#[tokio::test]
async fn account_deleted_after_scheduling_is_not_mailed() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    sqlx::query("UPDATE app.account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1")
        .bind(account)
        .execute(&env.pool)
        .await
        .unwrap();
    assert_eq!(env.jobs.round().await.unwrap().failed, 1);
    assert_eq!(
        env.job(id).await.2.as_deref(),
        Some("recipient_unavailable")
    );
    assert_eq!(env.attempts(), 0);
}

// Galat baca alamat bersifat sementara: dicoba ulang, tidak dianggap "tidak ada penerima".
#[tokio::test]
async fn lookup_failure_is_retried_not_dropped() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let id = env.approved(account).await;
    let broken = jobs_with(&env, Arc::new(BrokenDirectory));
    assert_eq!(broken.round().await.unwrap().requeued, 1);
    assert_eq!(
        env.job(id).await,
        ("queued".into(), 1, Some("recipient_lookup".into()))
    );
    assert_eq!(env.attempts(), 0);
    let closed = PgPoolOptions::new()
        .connect_lazy("postgres://uji@127.0.0.1:9/uji")
        .unwrap();
    closed.close().await;
    assert!(patient_notification_email(&closed, account).await.is_err());
}

// Payload asing, kurang, berlebih, atau kejadian tak dikenal: gagal permanen tanpa kiriman.
#[tokio::test]
async fn malformed_jobs_fail_without_sending() {
    let env = start().await;
    let (account, _) = env.patient().await;
    let event = |c: &str| JobPayload::new().with_code("event", c).unwrap();
    for (payload, code) in [
        (JobPayload::new(), "invalid_payload"),
        (event("identity_approved"), "invalid_payload"),
        (
            JobPayload::new().with_id("account_id", account).unwrap(),
            "invalid_payload",
        ),
        (
            event("identity_approved")
                .with_code("account_id", "bukan_uuid")
                .unwrap(),
            "invalid_payload",
        ),
        (
            event("identity_approved")
                .with_id("account_id", account)
                .unwrap()
                .with_id("lain", new_id())
                .unwrap(),
            "invalid_payload",
        ),
        (
            event("kejadian_lain")
                .with_id("account_id", account)
                .unwrap(),
            "unknown_event",
        ),
    ] {
        let job = NewJob::new(
            JobType::new(JOB_EMAIL).unwrap(),
            payload,
            env.clock.now(),
            MaxAttempts::new(MAX_ATTEMPTS).unwrap(),
        );
        let EnqueueOutcome::Enqueued(id) = platform_jobs::enqueue(&env.pool, &job).await.unwrap()
        else {
            panic!("job baru diharapkan");
        };
        assert_eq!(env.jobs.round().await.unwrap().failed, 1);
        assert_eq!(
            env.job(id.as_uuid()).await,
            ("failed".into(), 1, Some(code.into()))
        );
    }
    assert_eq!(env.attempts(), 0);
}

// trace: ADR-005, ADR-010 (log pekerja tanpa alamat; nilai tersamar berarti alamat sempat dicatat, jadi juga gagal)
#[tokio::test]
async fn worker_logs_carry_no_address_or_name() {
    let env = start().await;
    let (account, email) = env.patient().await;
    let sink = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, env.clock.clone())
        .with_sinks(Arc::new(sink.clone()), Arc::new(sink.clone()));
    let guard = tracing::subscriber::set_default(subscriber(layer));
    let id = env.approved(account).await;
    env.fail_with(Some(MailError::Temporary));
    env.jobs.round().await.unwrap();
    assert!(env.clock.advance(time::Duration::hours(1)));
    env.fail_with(Some(MailError::Permanent));
    env.jobs.round().await.unwrap();
    env.fail_with(None);
    env.approved(account).await;
    env.jobs.round().await.unwrap();
    drop(guard);
    assert_eq!(env.job(id).await.0, "failed");
    let text = sink.text();
    assert!(text.contains("job_requeued") && text.contains("job_failed"));
    // Sink menyamarkan alamat, jadi tanda samaran pun berarti alamat sempat dicatat.
    assert!(
        !text.contains(&email) && !text.contains("[REDACTED]"),
        "{text}"
    );
    assert!(!text.contains("Sintetis"), "{text}");
}
