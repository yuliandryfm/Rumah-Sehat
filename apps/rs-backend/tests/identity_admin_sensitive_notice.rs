//! US-1003 bagian admin + US-208 AC8 (T1: otorisasi admin; TC-US-208-26, TC-US-208-27): pemberian sub-peran sensitif
//! (Super Admin, Auditor, Verifikator, Keuangan, Petugas PDP) menjadwalkan email ke semua Super Admin dan Auditor aktif
//! di transaksi pemberian, dan pekerja email admin mengirim rincian (pemberi, penerima, sub-peran, waktu) setelah
//! memeriksa ulang penerima. Terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`);
//! tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Sensus admin bersifat global dan database uji dipakai bersama, jadi test ini TIDAK mengosongkan akun admin lain dan
//! tidak memakai hitungan global: penerima yang diperiksa adalah akun yang dibuat test ini (wajib ada atau wajib tidak
//! ada), ditambah syarat bahwa setiap penerima job memang Super Admin/Auditor aktif. Test di berkas ini berjalan satu
//! per satu karena test pekerja menggagalkan job email admin sisa test lain sebelum memutar pekerja.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use audit::{AuditContext, Source, SourceComponent};
use authz::{AdminApp, AdminSubRole};
use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::{Clock, CorrelationId, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{JobPayload, JobType, MaxAttempts, NewJob};
use rs_backend::modules::identity::api::{
    AdminAccounts, AdminActor, AdminRuleViolation, IdentityError, IdpNotConfigured, NewAdminInput,
    NoAccountCache, admin_notification_email, sensitive_grant_facts,
};
use rs_backend::modules::notification::api::{
    AdminIdentityRecipientDirectory, AdminNotificationJobs, JOB_ADMIN_EMAIL, MailError, MailFuture,
    MailSender, admin_worker_config,
};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use AdminSubRole::*;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BACKOFFICE: &str = "https://backoffice.example.test";
/// NIK staf sintetis berawalan `99` (bukan kode wilayah nyata).
const STAFF_NIK: &str = "9900000000000031";

struct Env {
    app: PgPool,
    svc: AdminAccounts,
}

async fn env() -> Env {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .expect("jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`");
    let app = PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let keyring = crypto::NikBlindIndexKeyring::new(vec![(
        1,
        crypto::secret_bytes(vec![7u8; crypto::BLIND_INDEX_KEY_LEN]),
    )])
    .unwrap();
    let svc = AdminAccounts::new(
        app.clone(),
        Arc::new(IdpNotConfigured),
        Arc::new(NoAccountCache),
        clock,
    )
    .with_staff_nik_index(Arc::new(keyring));
    Env { app, svc }
}

fn actor(id: Uuid) -> AdminActor {
    let correlation_id = CorrelationId::new();
    AdminActor {
        account_id: id,
        correlation_id,
        context: AuditContext::new(
            correlation_id,
            Source::component(SourceComponent::Backoffice).ip(IpAddr::from([198, 51, 100, 9])),
        ),
    }
}

fn roles(r: &[AdminSubRole]) -> BTreeSet<AdminSubRole> {
    r.iter().copied().collect()
}

/// Akun admin sintetis langsung di database (email domain contoh RFC 2606, nama unik per akun).
async fn seed(app: &PgPool, status: &str, r: &[AdminSubRole]) -> Uuid {
    let id = new_id();
    let subject = format!("kc-notice-{}", id.simple());
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, $4, now(), $5)",
    )
    .bind(id)
    .bind(&subject)
    .bind(format!("{subject}@example.com"))
    .bind(status)
    .bind(format!("Admin Uji {}", &id.simple().to_string()[24..]))
    .execute(app)
    .await
    .unwrap();
    for role in r {
        sqlx::query("INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3)")
            .bind(new_id())
            .bind(id)
            .bind(role.as_str())
            .execute(app)
            .await
            .unwrap();
    }
    for a in AdminApp::ALL {
        sqlx::query(
            "INSERT INTO app.rs_admin_app_access (id, account_id, app) VALUES ($1, $2, $3)",
        )
        .bind(new_id())
        .bind(id)
        .bind(a.as_str())
        .execute(app)
        .await
        .unwrap();
    }
    id
}

async fn email_of(app: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT email FROM app.account WHERE id = $1")
        .bind(id)
        .fetch_one(app)
        .await
        .unwrap()
}

async fn name_of(app: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar("SELECT full_name FROM app.account WHERE id = $1")
        .bind(id)
        .fetch_one(app)
        .await
        .unwrap()
}

/// ID baris pemberian `role` yang belum dicabut milik `account`.
async fn grant_id(app: &PgPool, account: Uuid, role: AdminSubRole) -> Uuid {
    sqlx::query_scalar(
        "SELECT id FROM app.rs_admin_role WHERE account_id = $1 AND sub_role = $2 AND deleted_at IS NULL",
    )
    .bind(account)
    .bind(role.as_str())
    .fetch_one(app)
    .await
    .unwrap()
}

/// Job email admin untuk baris pemberian `grant`: (penerima, payload, status, max_attempts).
async fn jobs_for(app: &PgPool, grant: Uuid) -> Vec<(Uuid, Value, String, i16)> {
    let rows: Vec<(Value, String, i16)> = sqlx::query_as(
        "SELECT payload, status, max_attempts FROM app.job \
         WHERE job_type = 'notification_admin_email' AND payload ->> 'subject_id' = $1 ORDER BY id",
    )
    .bind(grant.to_string())
    .fetch_all(app)
    .await
    .unwrap();
    rows.into_iter()
        .map(|(p, s, m)| {
            let who = Uuid::parse_str(p["account_id"].as_str().unwrap()).unwrap();
            (who, p, s, m)
        })
        .collect()
}

/// Apakah `id` saat ini Super Admin atau Auditor aktif menurut database (syarat penerima AC8).
async fn is_active_super_admin_or_auditor(app: &PgPool, id: Uuid) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM app.account a JOIN app.rs_admin_role r ON r.account_id = a.id \
           AND r.deleted_at IS NULL AND r.sub_role IN ('super_admin', 'auditor') \
         WHERE a.id = $1 AND a.status = 'active' AND a.deleted_at IS NULL AND a.account_type = 'rs_admin')",
    )
    .bind(id)
    .fetch_one(app)
    .await
    .unwrap()
}

/// Penerima yang wajib dan yang tidak boleh ada di sebuah skenario.
struct Cast {
    sa: Uuid,
    sa2: Uuid,
    au: Uuid,
    au2: Uuid,
    excluded: Vec<Uuid>,
}

async fn cast(app: &PgPool) -> Cast {
    let sa = seed(app, "active", &[SuperAdmin]).await;
    let sa2 = seed(app, "active", &[SuperAdmin, Finance]).await;
    let au = seed(app, "active", &[Auditor]).await;
    let au2 = seed(app, "active", &[Auditor]).await;
    let excluded = vec![
        seed(app, "inactive", &[SuperAdmin]).await,
        seed(app, "inactive", &[Auditor]).await,
        seed(app, "pending_activation", &[SuperAdmin]).await,
        seed(app, "active", &[Verifier]).await,
        seed(app, "active", &[CustomerService]).await,
        seed(app, "active", &[Finance]).await,
        seed(app, "active", &[Content]).await,
        seed(app, "active", &[PrivacyOfficer]).await,
    ];
    Cast {
        sa,
        sa2,
        au,
        au2,
        excluded,
    }
}

/// Memeriksa job satu baris pemberian: semua Super Admin dan Auditor aktif skenario ada, akun lain skenario tidak ada,
/// setiap penerima memang Super Admin/Auditor aktif, satu job per penerima, dan payload persis tiga kunci tanpa alamat.
async fn assert_notified(app: &PgPool, c: &Cast, grant: Uuid, extra_excluded: &[Uuid]) {
    let jobs = jobs_for(app, grant).await;
    let who: Vec<Uuid> = jobs.iter().map(|j| j.0).collect();
    let unique: HashSet<Uuid> = who.iter().copied().collect();
    assert_eq!(unique.len(), who.len(), "satu job per penerima");
    for must in [c.sa, c.sa2, c.au, c.au2] {
        assert!(
            unique.contains(&must),
            "Super Admin/Auditor aktif wajib menerima"
        );
    }
    for not in c.excluded.iter().chain(extra_excluded) {
        assert!(
            !unique.contains(not),
            "nonaktif, menunggu aktivasi, atau sub-peran lain tidak menerima"
        );
    }
    for (recipient, payload, status, max) in &jobs {
        assert!(is_active_super_admin_or_auditor(app, *recipient).await);
        assert_eq!(status, "queued");
        assert_eq!(*max, 6);
        let obj = payload.as_object().unwrap();
        let mut keys: Vec<&str> = obj.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["account_id", "event", "subject_id"]);
        assert_eq!(payload["event"], "admin_sensitive_role_granted");
        assert_eq!(payload["subject_id"], grant.to_string());
        let text = payload.to_string();
        assert!(!text.contains('@'), "alamat tidak pernah di payload job");
    }
}

// trace: US-208 AC8, TC-US-208-26 (setiap sub-peran sensitif lewat ubah sub-peran: semua Super Admin dan Auditor aktif
// dijadwalkan email, akun nonaktif dan menunggu aktivasi tidak), US-1003 bagian admin (kanal email admin)
#[tokio::test(flavor = "multi_thread")]
async fn each_sensitive_grant_schedules_one_email_per_active_super_admin_and_auditor() {
    let _g = SERIAL.lock().await;
    let e = env().await;
    let c = cast(&e.app).await;
    for role in [SuperAdmin, Verifier, Finance, PrivacyOfficer, Auditor] {
        let target = seed(&e.app, "active", &[Content]).await;
        // Auditor eksklusif (AC6): Konten dicabut bersamaan.
        let wanted = if role == Auditor {
            roles(&[Auditor])
        } else {
            roles(&[Content, role])
        };
        let nik = (role == Verifier).then(|| Sensitive::new(STAFF_NIK.to_string()));
        let diff = e
            .svc
            .change_sub_roles_with_staff_nik(&actor(c.sa), target, wanted, nik)
            .await
            .unwrap();
        assert_eq!(diff.granted, roles(&[role]), "{role:?}");
        let grant = grant_id(&e.app, target, role).await;
        // Sasaran baru memegang sub-peran itu; ia bukan Super Admin/Auditor aktif sebelum pemberian.
        assert_notified(&e.app, &c, grant, &[target]).await;

        // Rincian saat kirim: pemberi Super Admin pelaku, penerima sasaran, sub-peran, waktu baris.
        let f = sensitive_grant_facts(&e.app, grant).await.unwrap().unwrap();
        assert_eq!(f.sub_role, role);
        let by = f.granted_by.unwrap();
        assert_eq!(by.email.expose(), &email_of(&e.app, c.sa).await);
        assert_eq!(by.full_name.expose(), &name_of(&e.app, c.sa).await);
        assert_eq!(f.granted_to.email.expose(), &email_of(&e.app, target).await);
    }
}

// trace: US-208 AC8, AC1 (pembuatan akun admin dengan sub-peran sensitif juga diberitahukan; satu baris pemberian per
// sub-peran sensitif, sub-peran tidak sensitif tanpa job)
#[tokio::test(flavor = "multi_thread")]
async fn invited_admin_with_sensitive_role_is_notified_per_sensitive_grant_only() {
    let _g = SERIAL.lock().await;
    let e = env().await;
    let c = cast(&e.app).await;
    let email = format!(
        "undangan-{}@example.com",
        &new_id().simple().to_string()[20..]
    );
    let created = e
        .svc
        .create_admin(
            &actor(c.sa),
            NewAdminInput {
                email: email.clone(),
                full_name: "Calon Keuangan Uji".into(),
                sub_roles: roles(&[Finance, CustomerService]),
                apps: [AdminApp::General].into(),
                staff_nik: None,
            },
        )
        .await
        .unwrap();
    let finance = grant_id(&e.app, created.account_id, Finance).await;
    assert_notified(&e.app, &c, finance, &[created.account_id]).await;
    let cs = grant_id(&e.app, created.account_id, CustomerService).await;
    assert!(
        jobs_for(&e.app, cs).await.is_empty(),
        "Layanan Pelanggan bukan sub-peran sensitif"
    );
    let f = sensitive_grant_facts(&e.app, finance)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(f.granted_to.email.expose(), &email);
    assert_eq!(f.granted_to.full_name.expose(), "Calon Keuangan Uji");
    assert!(sensitive_grant_facts(&e.app, cs).await.unwrap().is_none());
}

// trace: US-208 AC8 negatif, TC-US-208-27 (sub-peran tidak sensitif, pencabutan, dan perubahan yang ditolak tidak
// menjadwalkan email apa pun; KU-03 pelaku bukan Super Admin)
#[tokio::test(flavor = "multi_thread")]
async fn non_sensitive_grants_revocations_and_rejected_changes_notify_nobody() {
    let _g = SERIAL.lock().await;
    let e = env().await;
    let c = cast(&e.app).await;
    let before = |app: PgPool, account: Uuid| async move {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.job j WHERE j.job_type = 'notification_admin_email' \
               AND (j.payload ->> 'subject_id')::uuid IN (SELECT id FROM app.rs_admin_role WHERE account_id = $1)",
        )
        .bind(account)
        .fetch_one(&app)
        .await
        .unwrap();
        n
    };
    // Tidak sensitif: Layanan Pelanggan dan Konten.
    let target = seed(&e.app, "active", &[Verifier]).await;
    e.svc
        .change_sub_roles_with_staff_nik(
            &actor(c.sa),
            target,
            roles(&[Verifier, CustomerService, Content]),
            None,
        )
        .await
        .unwrap();
    assert_eq!(before(e.app.clone(), target).await, 0);

    // Pencabutan sub-peran sensitif (Verifikator) tidak membuat baris pemberian maupun job.
    e.svc
        .change_sub_roles(&actor(c.sa), target, roles(&[CustomerService, Content]))
        .await
        .unwrap();
    assert_eq!(before(e.app.clone(), target).await, 0);

    // Ditolak: pelaku bukan Super Admin (Keuangan aktif, Auditor aktif), dan Auditor tidak eksklusif (AC6).
    for who in [c.excluded[5], c.au] {
        let err = e
            .svc
            .change_sub_roles(&actor(who), target, roles(&[CustomerService, Finance]))
            .await
            .unwrap_err();
        assert!(
            matches!(
                err,
                IdentityError::AdminRule(AdminRuleViolation::ActorNotSuperAdmin)
            ),
            "{err:?}"
        );
    }
    let err = e
        .svc
        .change_sub_roles(&actor(c.sa), target, roles(&[Auditor, Content]))
        .await
        .unwrap_err();
    // AC6 dinyatakan sebagai galat isian `auditor_exclusive` (identity/error.rs).
    assert!(
        matches!(&err, IdentityError::Invalid(f) if f.first().map(|x| x.code.as_str()) == Some("auditor_exclusive")),
        "{err:?}"
    );
    assert_eq!(before(e.app.clone(), target).await, 0);
    let held: Vec<String> = sqlx::query_scalar(
        "SELECT sub_role FROM app.rs_admin_role WHERE account_id = $1 AND deleted_at IS NULL ORDER BY sub_role",
    )
    .bind(target)
    .fetch_all(&e.app)
    .await
    .unwrap();
    assert_eq!(held, ["content", "customer_service"]);
}

/// Pengirim tiruan: mencatat kiriman; alamat di `failing` gagal sementara.
#[derive(Default)]
struct FakeMail {
    sent: Mutex<Vec<(String, RenderedEmail)>>,
}

impl MailSender for FakeMail {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            if to.expose().starts_with("gagal-") {
                return Err(MailError::Temporary);
            }
            self.sent
                .lock()
                .unwrap()
                .push((to.expose().clone(), mail.clone()));
            Ok(())
        })
    }
}

fn worker(app: &PgPool, mail: Arc<FakeMail>) -> AdminNotificationJobs {
    AdminNotificationJobs::new(
        app.clone(),
        Arc::new(AdminIdentityRecipientDirectory::new(app.clone())),
        mail,
        Branding {
            app_link: AppLink::new(BACKOFFICE).unwrap(),
            support: SupportContact::new("bantuan@example.test").unwrap(),
        },
        Arc::new(SystemClock),
        admin_worker_config().unwrap(),
    )
}

async fn drain(w: &AdminNotificationJobs) {
    for _ in 0..200 {
        if w.round().await.unwrap().claimed == 0 {
            return;
        }
    }
    panic!("antrean email admin tidak habis");
}

/// Status dan galat terakhir job email admin baris `grant` untuk penerima `who`.
async fn job_state(app: &PgPool, grant: Uuid, who: Uuid) -> (String, Option<String>) {
    sqlx::query_as(
        "SELECT status, last_error FROM app.job WHERE job_type = 'notification_admin_email' \
           AND payload ->> 'subject_id' = $1 AND payload ->> 'account_id' = $2",
    )
    .bind(grant.to_string())
    .bind(who.to_string())
    .fetch_one(app)
    .await
    .unwrap()
}

// trace: US-208 AC8, TC-US-208-26 (isi: pemberi, penerima, sub-peran, waktu; ke Super Admin dan Auditor aktif),
// TC-US-208-27 (tanpa password, kode MFA, tautan undangan, NIK), US-1003 bagian admin (penerima diperiksa ulang saat
// kirim: dinonaktifkan atau dicabut setelah dijadwalkan = tidak dikirim; rincian tidak ada = final tanpa kiriman)
#[tokio::test(flavor = "multi_thread")]
async fn worker_sends_grant_details_to_current_super_admins_and_auditors_only() {
    let _g = SERIAL.lock().await;
    let e = env().await;
    // Job email admin sisa test lain tidak ikut diputar di sini.
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, last_error = 'test_cleanup' \
         WHERE job_type = 'notification_admin_email' AND status IN ('queued', 'running')",
    )
    .execute(&e.app)
    .await
    .unwrap();
    let c = cast(&e.app).await;
    let target = seed(&e.app, "active", &[Content]).await;
    e.svc
        .change_sub_roles_with_staff_nik(
            &actor(c.sa),
            target,
            roles(&[Content, Verifier]),
            Some(Sensitive::new(STAFF_NIK.to_string())),
        )
        .await
        .unwrap();
    let grant = grant_id(&e.app, target, Verifier).await;
    // Setelah dijadwalkan: sa2 dinonaktifkan dan au2 dicabut Auditor-nya (langsung di database, data uji).
    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
    )
    .bind(c.sa2)
    .execute(&e.app)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.rs_admin_role SET deleted_at = now(), delete_reason = 'uji_cabut' WHERE account_id = $1",
    )
    .bind(c.au2)
    .execute(&e.app)
    .await
    .unwrap();
    assert!(
        admin_notification_email(&e.app, c.sa2)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        admin_notification_email(&e.app, c.au2)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        admin_notification_email(&e.app, target)
            .await
            .unwrap()
            .is_none(),
        "Verifikator bukan penerima"
    );

    let mail = Arc::new(FakeMail::default());
    let w = worker(&e.app, mail.clone());
    drain(&w).await;

    let sent = mail.sent.lock().unwrap().clone();
    let to: HashSet<String> = sent.iter().map(|(t, _)| t.clone()).collect();
    let (sa_mail, au_mail) = (email_of(&e.app, c.sa).await, email_of(&e.app, c.au).await);
    assert!(to.contains(&sa_mail) && to.contains(&au_mail));
    for gone in [c.sa2, c.au2, target] {
        assert!(!to.contains(&email_of(&e.app, gone).await));
    }
    assert_eq!(job_state(&e.app, grant, c.sa).await.0, "succeeded");
    assert_eq!(
        job_state(&e.app, grant, c.sa2).await,
        (
            "failed".to_string(),
            Some("recipient_unavailable".to_string())
        )
    );
    assert_eq!(
        job_state(&e.app, grant, c.au2).await,
        (
            "failed".to_string(),
            Some("recipient_unavailable".to_string())
        )
    );

    let (_, m) = sent.iter().find(|(t, _)| *t == au_mail).unwrap();
    let granted_at: time::OffsetDateTime =
        sqlx::query_scalar("SELECT created_at FROM app.rs_admin_role WHERE id = $1")
            .bind(grant)
            .fetch_one(&e.app)
            .await
            .unwrap();
    let wib = granted_at.to_offset(time::UtcOffset::from_hms(7, 0, 0).unwrap());
    assert_eq!(
        m.subject,
        "Sub-peran sensitif diberikan di Back Office Ruang Sehat"
    );
    for want in [
        format!(
            "Diberikan oleh: {} ({sa_mail})",
            name_of(&e.app, c.sa).await
        ),
        format!(
            "Diberikan kepada: {} ({})",
            name_of(&e.app, target).await,
            email_of(&e.app, target).await
        ),
        "Sub-peran: Verifikator".to_string(),
        format!("{:02}.{:02} WIB", wib.hour(), wib.minute()),
        format!("Buka Back Office: {BACKOFFICE}"),
    ] {
        assert!(m.text.contains(&want), "{want}");
    }
    let hay = format!("{} {}", m.text, m.html).to_lowercase();
    for banned in [
        STAFF_NIK,
        "password",
        "kata sandi",
        "totp",
        "otp",
        "token",
        "undangan",
    ] {
        assert!(!hay.contains(banned), "{banned}");
    }

    // Rincian tidak ada (baris pemberian tidak dikenal): final tanpa kiriman, tanpa diulang.
    let ghost = new_id();
    let job = NewJob::new(
        JobType::new(JOB_ADMIN_EMAIL).unwrap(),
        JobPayload::new()
            .with_code("event", "admin_sensitive_role_granted")
            .unwrap()
            .with_id("account_id", c.sa)
            .unwrap()
            .with_id("subject_id", ghost)
            .unwrap(),
        SystemClock.now(),
        MaxAttempts::new(6).unwrap(),
    );
    platform_jobs::enqueue(&e.app, &job).await.unwrap();
    let count = mail.sent.lock().unwrap().len();
    drain(&w).await;
    assert_eq!(mail.sent.lock().unwrap().len(), count);
    assert_eq!(
        job_state(&e.app, ghost, c.sa).await,
        ("failed".to_string(), Some("grant_unavailable".to_string()))
    );
}
