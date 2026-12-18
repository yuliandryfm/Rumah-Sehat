//! CR-047 Paket 4 (US-1909 AC7, US-1906 AC2; T1-dekat karena menulis email ke pengguna tenant): email aplikasi HR
//! korporat lewat modul `notification` terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`) dengan pengirim
//! tiruan. Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Job berbagi tabel `app.job`, sehingga test di berkas ini berjalan satu per satu dan setiap test mulai dengan
//! menggagalkan job email korporat sisa test lain.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::{Clock, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::{
    Component, EnvSource, JsonLogLayer, LogLevel, MemorySink, set_default_for_test,
};
use platform_jobs::{EnqueueOutcome, JobPayload, JobType, MaxAttempts, NewJob};
use rs_backend::modules::identity::api::corporate_hr_notification_email;
use rs_backend::modules::notification::api::{
    CorporateEnqueueReport, CorporateHrRecipientDirectory, CorporateNotificationEvent,
    CorporateNotificationJobs, CorporateRecipientDirectory, DirectoryError,
    IdentityRecipientDirectory, JOB_CORPORATE_EMAIL, MAX_ATTEMPTS, MailError, MailFuture,
    MailSender, NotificationJobs, RecipientFuture, corporate_worker_config, enqueue_corporate,
    worker_config,
};
use rs_backend::modules::payment::api::PatientReceiptSource;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use tokio::sync::MutexGuard;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PORTAL: &str = "https://korporat.example.test/tagihan";

/// Pengirim tiruan: mencatat kiriman; alamat di `failing` gagal dengan galat yang ditentukan.
#[derive(Default)]
struct FakeMail {
    sent: Mutex<Vec<(String, RenderedEmail)>>,
    attempts: Mutex<usize>,
    failing: Mutex<Option<(Option<String>, MailError)>>,
}

impl MailSender for FakeMail {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            *self.attempts.lock().unwrap() += 1;
            let failing = self.failing.lock().unwrap().clone();
            if let Some((who, e)) = failing
                && (who.is_none() || who.as_deref() == Some(to.expose().as_str()))
            {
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

impl CorporateRecipientDirectory for BrokenDirectory {
    fn email(&self, _account_id: Uuid, _corporate_client_id: Uuid) -> RecipientFuture<'_> {
        Box::pin(async { Err(DirectoryError) })
    }
}

struct Env {
    _serial: MutexGuard<'static, ()>,
    pool: PgPool,
    mail: Arc<FakeMail>,
    clock: Arc<FixedClock>,
    jobs: CorporateNotificationJobs,
}

fn branding() -> Branding {
    Branding {
        app_link: AppLink::new(PORTAL).unwrap(),
        support: SupportContact::new("bantuan@example.test").unwrap(),
    }
}

fn random_hex(n: usize) -> String {
    // UUIDv7: awalan adalah stempel waktu, jadi ambil akhiran acak.
    let s = new_id().simple().to_string();
    s[s.len() - n..].to_owned()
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
         last_error = 'test_cleanup' WHERE job_type IN ('notification_corporate_email', 'notification_email') \
           AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let mail = Arc::new(FakeMail::default());
    let clock = Arc::new(FixedClock::new(SystemClock.now()));
    let jobs = CorporateNotificationJobs::new(
        pool.clone(),
        Arc::new(CorporateHrRecipientDirectory::new(pool.clone())),
        mail.clone(),
        branding(),
        clock.clone(),
        corporate_worker_config().unwrap(),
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
    async fn client(&self, status: &str) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        )
        .bind(id)
        .bind(format!("PT Uji Notifikasi {}", random_hex(6)))
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// Akun HR realm `korporat` berstatus `status` dengan alamat `email`, beranggota di `client`.
    async fn hr_with(&self, client: Uuid, status: &str, email: &str) -> Uuid {
        let id = new_id();
        let subject = (status != "pending_provisioning").then(|| format!("hr-notif-{id}"));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now(), 'HR Sintetis')",
        )
        .bind(id)
        .bind(subject)
        .bind(email)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        )
        .bind(new_id())
        .bind(id)
        .bind(client)
        .execute(&self.pool)
        .await
        .unwrap();
        id
    }

    /// HR aktif dengan alamat sintetis ternormalisasi.
    async fn hr(&self, client: Uuid) -> (Uuid, String) {
        let email = format!("hr-notif-{}@example.com", random_hex(12));
        (self.hr_with(client, "active", &email).await, email)
    }

    async fn notify(&self, client: Uuid, invoice: Uuid) -> CorporateEnqueueReport {
        let mut tx = self.pool.begin().await.unwrap();
        let report = enqueue_corporate(
            &mut tx,
            CorporateNotificationEvent::InvoiceIssued,
            client,
            invoice,
            self.clock.as_ref(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        report
    }

    /// Job email korporat yang disusun langsung (penerima dan perusahaan bebas), untuk test penjaga pekerja.
    async fn raw_job(&self, payload: JobPayload) -> Uuid {
        let job = NewJob::new(
            JobType::new(JOB_CORPORATE_EMAIL).unwrap(),
            payload,
            self.clock.now(),
            MaxAttempts::new(MAX_ATTEMPTS).unwrap(),
        );
        let EnqueueOutcome::Enqueued(id) = platform_jobs::enqueue(&self.pool, &job).await.unwrap()
        else {
            panic!("job baru diharapkan");
        };
        id.as_uuid()
    }

    async fn job_for(&self, account: Uuid, client: Uuid) -> Uuid {
        self.raw_job(
            JobPayload::new()
                .with_code("event", "corporate_invoice_issued")
                .unwrap()
                .with_id("account_id", account)
                .unwrap()
                .with_id("corporate_client_id", client)
                .unwrap(),
        )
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

    /// ID job email korporat antre (urut).
    async fn queued(&self) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT id FROM app.job WHERE job_type = 'notification_corporate_email' AND status = 'queued' ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn drain(&self) {
        while self.jobs.round().await.unwrap().claimed > 0 {}
    }

    fn sent_to(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .mail
            .sent
            .lock()
            .unwrap()
            .iter()
            .map(|(to, _)| to.clone())
            .collect();
        v.sort();
        v
    }

    fn sent(&self) -> Vec<(String, RenderedEmail)> {
        self.mail.sent.lock().unwrap().clone()
    }

    fn attempts(&self) -> usize {
        *self.mail.attempts.lock().unwrap()
    }

    fn fail_for(&self, who: Option<&str>, e: MailError) {
        *self.mail.failing.lock().unwrap() = Some((who.map(str::to_owned), e));
    }

    fn heal(&self) {
        *self.mail.failing.lock().unwrap() = None;
    }
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

// trace: US-1909 AC7, US-1906 AC2 (invoice terbit: email ke HR aktif perusahaan pemilik, mengarah ke member area)
#[tokio::test]
async fn invoice_issued_mails_every_active_hr_of_the_company_once() {
    let env = start().await;
    let client = env.client("active").await;
    let (_, first) = env.hr(client).await;
    let (_, second) = env.hr(client).await;
    let other = env.client("active").await;
    let (_, outsider) = env.hr(other).await;

    let report = env.notify(client, new_id()).await;
    assert_eq!(
        report,
        CorporateEnqueueReport {
            enqueued: 2,
            duplicates: 0
        }
    );
    env.drain().await;
    assert_eq!(env.sent_to(), sorted(vec![first, second]));
    assert!(!env.sent_to().contains(&outsider));
    for (_, mail) in env.sent() {
        assert_eq!(
            mail.subject,
            "Invoice pesanan layanan korporat sudah terbit"
        );
        assert!(
            mail.text
                .contains(&format!("Buka member area korporat: {PORTAL}"))
        );
        assert!(mail.html.contains(PORTAL));
        assert!(!mail.text.contains("Buka aplikasi Ruang Sehat"));
        // Tanpa nama penerima, nama perusahaan, token, atau query di tautan.
        for hay in [&mail.text, &mail.html] {
            assert!(!hay.contains("Sintetis") && !hay.contains("PT Uji Notifikasi"));
            assert!(!hay.contains('?') && !hay.to_lowercase().contains("token"));
        }
    }
    let ids = env.queued().await;
    assert!(ids.is_empty());
}

// trace: US-1906 AC2 (job ikut transaksi konfirmasi: batal bersama, tidak ada email untuk invoice yang tidak jadi)
#[tokio::test]
async fn rolled_back_transaction_leaves_no_job() {
    let env = start().await;
    let client = env.client("active").await;
    env.hr(client).await;
    let mut tx = env.pool.begin().await.unwrap();
    let report = enqueue_corporate(
        &mut tx,
        CorporateNotificationEvent::InvoiceIssued,
        client,
        new_id(),
        env.clock.as_ref(),
    )
    .await
    .unwrap();
    assert_eq!(report.enqueued, 1);
    tx.rollback().await.unwrap();
    assert!(env.queued().await.is_empty());
    env.drain().await;
    assert_eq!(env.attempts(), 0);
}

// trace: US-1906 AC3 (konfirmasi ganda: satu email per HR per invoice; KEPUTUSAN-1291)
#[tokio::test]
async fn second_enqueue_for_the_same_invoice_is_a_duplicate() {
    let env = start().await;
    let client = env.client("active").await;
    let (account, _) = env.hr(client).await;
    env.hr(client).await;
    let invoice = new_id();
    env.notify(client, invoice).await;
    assert_eq!(
        env.notify(client, invoice).await,
        CorporateEnqueueReport {
            enqueued: 0,
            duplicates: 2
        }
    );
    assert_eq!(env.queued().await.len(), 2);
    let keys: HashSet<String> = sqlx::query_scalar(
        "SELECT dedupe_key FROM app.job WHERE job_type = 'notification_corporate_email' AND status = 'queued'",
    )
    .fetch_all(&env.pool)
    .await
    .unwrap()
    .into_iter()
    .collect();
    assert!(keys.contains(&format!(
        "notification_corporate_email:corporate_invoice_issued:{invoice}:{account}"
    )));
    // Invoice lain (mis. invoice pengganti, US-1909 AC2) bukan duplikat.
    assert_eq!(env.notify(client, new_id()).await.enqueued, 2);
}

// trace: ADR-005 (baris job hanya kode kejadian, ID akun, ID perusahaan; tanpa alamat dan nama)
#[tokio::test]
async fn job_row_holds_only_event_account_and_company_ids() {
    let env = start().await;
    let client = env.client("active").await;
    let (account, email) = env.hr(client).await;
    env.notify(client, new_id()).await;
    let (payload, row): (Value, String) = sqlx::query_as(
        "SELECT payload, to_jsonb(j)::text FROM app.job j \
          WHERE job_type = 'notification_corporate_email' AND status = 'queued'",
    )
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(
        payload,
        json!({
            "event": "corporate_invoice_issued",
            "account_id": account.to_string(),
            "corporate_client_id": client.to_string(),
        })
    );
    assert!(!row.contains(&email) && !row.contains('@') && !row.contains("Sintetis"));
}

// trace: negatif "HR pending_activation" dan "tanpa alamat": tidak dijadwalkan dan, bila dijadwalkan, tidak dikirim
#[tokio::test]
async fn hr_without_active_account_or_valid_address_is_never_mailed() {
    let env = start().await;
    let client = env.client("active").await;
    let (ok, ok_email) = env.hr(client).await;
    let mut skipped = Vec::new();
    for status in ["pending_provisioning", "pending_activation", "inactive"] {
        let email = format!("hr-{status}-{}@example.com", random_hex(8));
        skipped.push(env.hr_with(client, status, &email).await);
    }
    // Alamat bukan bentuk ternormalisasi (huruf besar, spasi, injeksi header): gagal-tertutup.
    for bad in [
        format!("HR-{}@example.com", random_hex(8)),
        format!(" hr-{}@example.com", random_hex(8)),
        format!("hr-{}@example.com\r\nBcc: x@example.com", random_hex(8)),
    ] {
        skipped.push(env.hr_with(client, "active", &bad).await);
    }
    let deleted = env.hr(client).await.0;
    sqlx::query("UPDATE app.account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1")
        .bind(deleted)
        .execute(&env.pool)
        .await
        .unwrap();
    let anonymized = env.hr(client).await.0;
    sqlx::query("UPDATE app.account SET anonymized_at = now() WHERE id = $1")
        .bind(anonymized)
        .execute(&env.pool)
        .await
        .unwrap();
    skipped.extend([deleted, anonymized]);

    // Saat dijadwalkan: hanya HR aktif yang mendapat job (alamat tidak dibaca saat menjadwalkan).
    let report = env.notify(client, new_id()).await;
    let expected_jobs = 1 + 3; // HR aktif, ditambah tiga HR aktif beralamat tidak sah (disaring saat kirim)
    assert_eq!(report.enqueued, expected_jobs);
    env.drain().await;
    assert_eq!(env.sent_to(), vec![ok_email]);

    // Saat dikirim: job yang (tetap) menunjuk akun tidak memenuhi syarat gagal permanen tanpa kiriman.
    for account in &skipped {
        assert!(
            corporate_hr_notification_email(&env.pool, *account)
                .await
                .unwrap()
                .is_none()
        );
        let before = env.attempts();
        let id = env.job_for(*account, client).await;
        env.drain().await;
        assert_eq!(
            env.job(id).await,
            ("failed".into(), 1, Some("recipient_unavailable".into()))
        );
        assert_eq!(env.attempts(), before);
    }
    assert!(
        corporate_hr_notification_email(&env.pool, ok)
            .await
            .unwrap()
            .is_some()
    );
}

// trace: negatif "perusahaan tanpa HR beralamat": tidak ada job dan tidak ada galat
#[tokio::test]
async fn company_without_active_hr_enqueues_nothing() {
    let env = start().await;
    let client = env.client("active").await;
    env.hr_with(
        client,
        "pending_activation",
        &format!("hr-{}@example.com", random_hex(8)),
    )
    .await;
    assert_eq!(
        env.notify(client, new_id()).await,
        CorporateEnqueueReport::default()
    );
    assert_eq!(
        env.notify(new_id(), new_id()).await,
        CorporateEnqueueReport::default()
    );
    assert!(env.queued().await.is_empty());
}

// trace: ADR-028 butir 1, KU-03 (negatif isolasi: HR perusahaan lain, anggota dicabut, perusahaan tidak Aktif)
#[tokio::test]
async fn recipient_outside_the_company_or_inactive_company_is_never_mailed() {
    let env = start().await;
    let client = env.client("active").await;
    let other = env.client("active").await;
    let (outsider, _) = env.hr(other).await;
    // HR perusahaan lain dalam job perusahaan ini: ditolak saat kirim.
    let id = env.job_for(outsider, client).await;
    env.drain().await;
    assert_eq!(
        env.job(id).await,
        ("failed".into(), 1, Some("recipient_unavailable".into()))
    );

    // Keanggotaan dicabut sesudah dijadwalkan.
    let (revoked, _) = env.hr(client).await;
    env.notify(client, new_id()).await;
    let mut scheduled = env.queued().await;
    assert_eq!(scheduled.len(), 1);
    sqlx::query(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji' \
          WHERE account_id = $1",
    )
    .bind(revoked)
    .execute(&env.pool)
    .await
    .unwrap();
    env.drain().await;

    // Perusahaan dinonaktifkan sesudah dijadwalkan (member area tidak dapat dibuka, US-1916 AC2).
    let closed = env.client("active").await;
    env.hr(closed).await;
    env.notify(closed, new_id()).await;
    let closed_jobs = env.queued().await;
    assert_eq!(closed_jobs.len(), 1);
    scheduled.extend(closed_jobs);
    sqlx::query("UPDATE app.corporate_client SET status = 'inactive' WHERE id = $1")
        .bind(closed)
        .execute(&env.pool)
        .await
        .unwrap();
    env.drain().await;

    assert_eq!(env.attempts(), 0);
    for id in scheduled {
        assert_eq!(
            env.job(id).await,
            ("failed".into(), 1, Some("recipient_unavailable".into()))
        );
    }
}

// trace: US-1001 AC3, US-1908 AC7 pola (SES gagal sementara: dicoba ulang per penerima tanpa email ganda)
#[tokio::test]
async fn temporary_ses_failure_is_retried_per_recipient_without_duplicates() {
    let env = start().await;
    let client = env.client("active").await;
    let (_, first) = env.hr(client).await;
    let (_, second) = env.hr(client).await;
    env.notify(client, new_id()).await;
    env.fail_for(Some(&first), MailError::Temporary);
    let r = env.jobs.round().await.unwrap();
    let r2 = env.jobs.round().await.unwrap();
    assert_eq!(r.succeeded + r2.succeeded, 1);
    assert_eq!(r.requeued + r2.requeued, 1);
    assert_eq!(env.sent_to(), vec![second.clone()]);
    // Belum jatuh tempo: tidak diambil.
    assert!(env.clock.advance(time::Duration::seconds(29)));
    assert_eq!(env.jobs.round().await.unwrap().claimed, 0);
    env.heal();
    assert!(env.clock.advance(time::Duration::seconds(2)));
    env.drain().await;
    // Penerima yang sudah terkirim tidak dikirimi lagi; yang gagal dikirimi tepat sekali.
    assert_eq!(env.sent_to(), sorted(vec![first, second]));
    assert_eq!(env.attempts(), 3);
}

// trace: US-1001 AC3 (penolakan permanen tercatat tanpa diulang; galat baca alamat dicoba ulang)
#[tokio::test]
async fn permanent_rejection_is_final_and_lookup_failure_is_retried() {
    let env = start().await;
    let client = env.client("active").await;
    let (account, _) = env.hr(client).await;
    let id = env.job_for(account, client).await;
    env.fail_for(None, MailError::Permanent);
    env.drain().await;
    assert_eq!(
        env.job(id).await,
        ("failed".into(), 1, Some("mail_rejected".into()))
    );
    env.heal();

    let id = env.job_for(account, client).await;
    let broken = CorporateNotificationJobs::new(
        env.pool.clone(),
        Arc::new(BrokenDirectory),
        env.mail.clone(),
        branding(),
        env.clock.clone(),
        corporate_worker_config().unwrap(),
    );
    assert_eq!(broken.round().await.unwrap().requeued, 1);
    assert_eq!(
        env.job(id).await,
        ("queued".into(), 1, Some("recipient_lookup".into()))
    );
    let closed = PgPoolOptions::new()
        .connect_lazy("postgres://uji@127.0.0.1:9/uji")
        .unwrap();
    closed.close().await;
    assert!(
        corporate_hr_notification_email(&closed, account)
            .await
            .is_err()
    );
}

// Payload asing, kurang, berlebih, atau kejadian tak dikenal: gagal permanen tanpa kiriman.
#[tokio::test]
async fn malformed_jobs_fail_without_sending() {
    let env = start().await;
    let client = env.client("active").await;
    let (account, _) = env.hr(client).await;
    let event = |c: &str| JobPayload::new().with_code("event", c).unwrap();
    let full = |c: &str| {
        event(c)
            .with_id("account_id", account)
            .unwrap()
            .with_id("corporate_client_id", client)
            .unwrap()
    };
    for (payload, code) in [
        (JobPayload::new(), "invalid_payload"),
        (
            event("corporate_invoice_issued")
                .with_id("account_id", account)
                .unwrap(),
            "invalid_payload",
        ),
        (
            event("corporate_invoice_issued")
                .with_id("corporate_client_id", client)
                .unwrap(),
            "invalid_payload",
        ),
        (
            full("corporate_invoice_issued")
                .with_id("lain", new_id())
                .unwrap(),
            "invalid_payload",
        ),
        (full("identity_approved"), "unknown_event"),
        (full("kejadian_lain"), "unknown_event"),
    ] {
        let id = env.raw_job(payload).await;
        env.drain().await;
        assert_eq!(env.job(id).await, ("failed".into(), 1, Some(code.into())));
    }
    assert_eq!(env.attempts(), 0);
}

// Pemisahan antrean: pekerja pasien tidak mengambil job korporat dan sebaliknya (branding masing-masing).
#[tokio::test]
async fn patient_worker_and_corporate_worker_do_not_take_each_others_jobs() {
    let env = start().await;
    let client = env.client("active").await;
    env.hr(client).await;
    env.notify(client, new_id()).await;
    let patient = NotificationJobs::new(
        env.pool.clone(),
        Arc::new(IdentityRecipientDirectory::new(env.pool.clone())),
        Arc::new(PatientReceiptSource::new(env.pool.clone())),
        env.mail.clone(),
        branding(),
        env.clock.clone(),
        worker_config().unwrap(),
    );
    assert_eq!(patient.round().await.unwrap().claimed, 0);
    assert_eq!(env.queued().await.len(), 1);
    assert_eq!(
        corporate_worker_config().unwrap().job_types(),
        &[JobType::new(JOB_CORPORATE_EMAIL).unwrap()]
    );
}

// trace: ADR-005, ADR-010 (log pekerja tanpa alamat, nama, atau tautan; tanda samaran berarti alamat sempat dicatat)
#[tokio::test]
async fn worker_logs_carry_no_address_name_or_link() {
    let env = start().await;
    let client = env.client("active").await;
    let (_, email) = env.hr(client).await;
    let sink = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, env.clock.clone())
        .with_sinks(Arc::new(sink.clone()), Arc::new(sink.clone()));
    let guard = set_default_for_test(layer);
    env.notify(client, new_id()).await;
    env.fail_for(None, MailError::Temporary);
    env.jobs.round().await.unwrap();
    assert!(env.clock.advance(time::Duration::hours(1)));
    env.fail_for(None, MailError::Permanent);
    env.jobs.round().await.unwrap();
    env.heal();
    env.notify(client, new_id()).await;
    env.drain().await;
    drop(guard);
    assert_eq!(env.sent_to(), vec![email.clone()]);
    let text = sink.text();
    assert!(
        text.contains("job_requeued") && text.contains("job_failed"),
        "{text}"
    );
    assert!(
        !text.contains(&email) && !text.contains("[REDACTED]") && !text.contains('@'),
        "{text}"
    );
    assert!(
        !text.contains("Sintetis") && !text.contains(PORTAL),
        "{text}"
    );
}
