//! US-207 AC5 (T1; KEPUTUSAN-665 `[USER]` Q48-3 = A, KEPUTUSAN-204, ADR-030 amandemen 2026-12-07 dan 2026-12-14b):
//! atur ulang verifikasi WhatsApp pasien yang dimulai Layanan Pelanggan, terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`), router lengkap proses `api` (token realm `admin` uji), pekerja
//! email dengan pengirim tiruan, dan worker IdP (penolakan sebelum panggilan Keycloak).
//!
//! Skenario: Layanan Pelanggan memulai dengan alasan → belum ada perubahan apa pun di IdP (tanpa niat), E-04 dengan
//! aktor petugas dan nama field alasan tanpa nilainya → tautan sekali pakai ke email akun → tautan dibuka → niat
//! `reset_wa_factor`/`patient_factor_reset` realm `pasien` + konfirmasi + E-04 aktor sistem → email pemberitahuan
//! dengan kontak Layanan Pelanggan tanpa tautan. Negatif: Super Admin dan sub-peran lain `403`, token pasien `401`,
//! akun nonaktif `409` `3005`, alasan kosong `422`, akun tidak ada `404`, email baru berganti `409` `3149`, kiriman
//! keempat dalam 24 jam `429` `1006`, tautan dipakai ulang, kedaluwarsa, digantikan, bentuk salah, atau asing `409`
//! `3148` tanpa perubahan, tautan pasien lain tidak menyentuh akun ini, dan worker menolak niat tanpa konfirmasi.
//! Tanpa variabel `RS_TEST_DB_*`, test GAGAL.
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

use authz::AdminSubRole;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request_json};
use foundation::{Clock, CorrelationId, Sensitive, SystemClock, Uuid, new_id};
use identity_support::new_admin;
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, JobPayload, JobType, LeaseOutcome, MaxAttempts,
    NewJob, WorkerConfig, WorkerId, claim,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    EmailChangeLinkUrl, EmailChangeNoticeSettings, FACTOR_RESET_LINK_SUBJECT,
    FACTOR_RESET_NOTICE_SUBJECT, IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker, IntentActor,
    IntentPurpose, IntentRequest, JOB_FACTOR_RESET_LINK, JOB_FACTOR_RESET_NOTICE, KeycloakAddress,
    NoticeFuture, NoticeJobs, NoticeSender, PatientRegistrationGuard, RateLimitSettings,
    RealmCredential, SupportText, idp_job_types, record_intent,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Job email dan IdP bersama antar-test di database yang sama: satu test pada satu waktu.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const START: &str = "/backoffice/v1/patient-accounts/{account_id}/factor-resets";
const CONFIRM: &str = "/patient/v1/factor-reset-confirmations";
const SEARCH: &str = "/backoffice/v1/patient-account-searches";
const LINK_BASE: &str = "https://ruangsehat.example/atur-ulang-wa";
const SUPPORT: &str = "Layanan Pelanggan 0800-000-000";
const REASON: &str = "Ponsel hilang dan kode pemulihan tidak tersimpan, laporan telepon";

// ------------------------------------------------------------------------------- tiruan

#[derive(Default)]
struct FakeSender {
    sent: Mutex<Vec<(String, String, String)>>,
}

impl FakeSender {
    fn sent(&self) -> Vec<(String, String, String)> {
        self.sent.lock().unwrap().clone()
    }
    fn token_for(&self, to: &str) -> String {
        let all = self.sent();
        let (_, _, body) = all
            .iter()
            .rev()
            .find(|(t, _, b)| t == to && b.contains("#t="))
            .expect("email tautan terkirim");
        let at = body.find("#t=").unwrap() + 3;
        body[at..at + 43].to_string()
    }
}

impl NoticeSender for FakeSender {
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((to.into(), "exists".into(), String::new()));
            Ok(())
        })
    }
    fn send_text<'a>(
        &'a self,
        to: &'a str,
        subject: &'static str,
        body: &'a Sensitive<String>,
    ) -> NoticeFuture<'a> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((to.into(), subject.into(), body.expose().clone()));
            Ok(())
        })
    }
}

/// Jam sistem dengan geser yang diatur test (masa berlaku 60 menit).
#[derive(Default)]
struct ShiftClock {
    offset_secs: AtomicI64,
}

impl Clock for ShiftClock {
    fn now(&self) -> time::OffsetDateTime {
        SystemClock.now() + time::Duration::seconds(self.offset_secs.load(Ordering::SeqCst))
    }
}

// ------------------------------------------------------------------------------- lingkungan

async fn connect(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

struct Env {
    pool: PgPool,
    relay: PgPool,
    notices: NoticeJobs,
    sender: Arc<FakeSender>,
    worker: IdpWorker,
    addr: SocketAddr,
    keys: TestKeys,
    clock: Arc<ShiftClock>,
}

struct Patient {
    id: Uuid,
    subject: String,
    email: String,
}

async fn start() -> Env {
    let pool = connect("RS_TEST_DB_APP_URL").await;
    let relay = connect("RS_TEST_DB_RELAY_URL").await;
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE (job_type LIKE 'idp\\_%' OR job_type LIKE 'identity\\_factor\\_%') \
         AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let sender = Arc::new(FakeSender::default());
    let notices = NoticeJobs::new(
        pool.clone(),
        Arc::clone(&sender) as Arc<dyn NoticeSender>,
        Arc::new(SystemClock),
    )
    .with_email_change(EmailChangeNoticeSettings {
        link_url: None,
        support: SupportText::parse(SUPPORT),
        factor_reset_link_url: Some(EmailChangeLinkUrl::parse(LINK_BASE, false).unwrap()),
    });
    // Keycloak tidak dapat dihubungi: test worker di sini hanya membuktikan penolakan sebelum panggilan apa pun.
    let creds = HashMap::from([(
        IdpRealm::Pasien,
        RealmCredential {
            client_id: "rs-backend-idp-worker".into(),
            secret: Sensitive::new("rahasia-uji-atur-ulang-0123456789abcdef".into()),
        },
    )]);
    let admin = Arc::new(
        IdpUserAdmin::new(
            "http://127.0.0.1:9".parse::<KeycloakAddress>().unwrap(),
            Duration::from_secs(2),
            creds,
        )
        .unwrap(),
    );
    let worker = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        admin,
        WorkerConfig::new(
            WorkerId::new("idp_worker").unwrap(),
            idp_job_types().unwrap(),
            10,
            time::Duration::seconds(60),
            Backoff::new(time::Duration::seconds(1), time::Duration::seconds(5)).unwrap(),
        )
        .unwrap(),
    )
    .unwrap();
    let settings = RateLimitSettings {
        per_source: 1_000,
        per_prefix48: 10_000,
        global: 1_000_000,
        window: Duration::from_secs(3600),
    };
    let mut guard = PatientRegistrationGuard::with_settings(settings, None, None);
    guard.min_response = Duration::ZERO;
    let clock = Arc::new(ShiftClock::default());
    let files = Arc::new(common::unused_file_storage());
    let keys = TestKeys::generate();
    let directory = common::account_directory(pool.clone());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: pool.clone(),
            clock: Arc::clone(&clock) as Arc<dyn Clock>,
            identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_patient_registration_guard(guard)
    .with_session_revocations(Arc::clone(&directory));
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    Env {
        pool,
        relay,
        notices,
        sender,
        worker,
        addr,
        keys,
        clock,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl Env {
    async fn patient(&self, status: &str) -> Patient {
        let id = new_id();
        let subject = new_id().hyphenated().to_string();
        let email = format!("pasien.{}@contoh.invalid", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
             full_name) VALUES ($1, 'patient', 'pasien', $2, $3, $4, now(), 'Pasien Sintetis')",
        )
        .bind(id)
        .bind(&subject)
        .bind(&email)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        Patient { id, subject, email }
    }

    async fn admin(&self, roles: &[AdminSubRole]) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, roles).await;
        (
            id,
            common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        )
    }

    async fn start_reset(&self, token: &str, target: Uuid, reason: &str) -> Resp {
        let path = START.replace("{account_id}", &target.hyphenated().to_string());
        let r = request_json(
            self.addr,
            "POST",
            &path,
            &[&format!("Authorization: Bearer {token}")],
            &json!({ "reason": reason }),
        )
        .await;
        common::assert_envelope("POST", START, &r);
        r
    }

    async fn confirm(&self, token: &str) -> Resp {
        let r = request_json(self.addr, "POST", CONFIRM, &[], &json!({ "token": token })).await;
        common::assert_envelope("POST", CONFIRM, &r);
        r
    }

    async fn search_state(&self, admin_token: &str, p: &Patient) -> Value {
        let r = request_json(
            self.addr,
            "POST",
            SEARCH,
            &[&format!("Authorization: Bearer {admin_token}")],
            &json!({ "email": p.email }),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["items"][0]["factor_reset"].clone()
    }

    async fn claim_kind(&self, kind: &str) -> Option<ClaimedJob> {
        let types = vec![JobType::new(kind).unwrap()];
        claim(
            &self.pool,
            &ClaimRequest {
                worker: &WorkerId::new("uji").unwrap(),
                job_types: &types,
                limit: 1,
                lease: time::Duration::seconds(60),
            },
            &SystemClock,
        )
        .await
        .unwrap()
        .pop()
    }

    /// Menjalankan job tautan berikutnya; mengembalikan token dari email ke `to`.
    async fn deliver_link(&self, to: &str) -> String {
        let job = self
            .claim_kind(JOB_FACTOR_RESET_LINK)
            .await
            .expect("job tautan");
        assert_eq!(self.notices.handle(job).await, JobOutcome::Succeeded);
        self.sender.token_for(to)
    }

    async fn intents(&self, account: Uuid) -> Vec<(Uuid, String, String, String)> {
        sqlx::query_as::<_, (Uuid, String, String, String)>(
            "SELECT id, operation, purpose, idp_realm FROM app.idp_provisioning_intent WHERE account_id = $1 \
             ORDER BY created_at, id",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn rows(&self, account: Uuid) -> (i64, i64) {
        sqlx::query_as::<_, (i64, i64)>(
            "SELECT (SELECT count(*) FROM app.patient_factor_reset_request WHERE account_id = $1), \
                    (SELECT count(*) FROM app.patient_factor_reset_confirmation WHERE account_id = $1)",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn events(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload->>'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn intent_status(&self, id: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT status FROM app.idp_provisioning_intent_state WHERE idp_provisioning_intent_id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

// ------------------------------------------------------------------------------- skenario

// trace: US-207 AC5 (Layanan Pelanggan memulai; tautan ke email akun; berlaku setelah tautan dibuka; pemberitahuan
// dengan kontak Layanan Pelanggan; E-04 aktor petugas dan alasan tanpa nilai kredensial)
#[tokio::test]
async fn customer_service_starts_a_reset_that_takes_effect_only_from_the_account_email_link() {
    let _s = SERIAL.lock().await;
    let env = start().await;
    let (cs, cs_token) = env.admin(&[AdminSubRole::CustomerService]).await;
    let p = env.patient("active").await;

    assert_eq!(env.search_state(&cs_token, &p).await["state"], "none");
    let r = env.start_reset(&cs_token, p.id, REASON).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let data = r.json()["data"].clone();
    assert_eq!(data["state"], "awaiting_confirmation");
    assert_eq!(data["account_id"], p.id.hyphenated().to_string());
    let expires = time::OffsetDateTime::parse(
        data["expires_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let left = expires - SystemClock.now();
    assert!(
        left > time::Duration::minutes(58) && left <= time::Duration::minutes(60),
        "{left}"
    );

    // Belum ada perubahan apa pun di IdP: nomor lama tetap berlaku sampai tautan dibuka.
    assert!(env.intents(p.id).await.is_empty());
    assert_eq!(env.rows(p.id).await, (1, 0));
    assert_eq!(
        env.search_state(&cs_token, &p).await["state"],
        "awaiting_confirmation"
    );

    // E-04 permintaan: aktor petugas + sub-peran, alasan hanya nama field.
    let evs = env.events(p.id).await;
    assert_eq!(evs.len(), 1, "{evs:?}");
    audit_support::assert_event_complete(&evs[0], "e_04");
    assert_eq!(evs[0]["action_name"], "patient_factor_reset_requested");
    assert_eq!(evs[0]["actor_account_id"], cs.hyphenated().to_string());

    // Tautan ke email akun (bukan kanal laporan); hanya hash 32 byte yang tersimpan.
    let token = env.deliver_link(&p.email).await;
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, p.email);
    assert_eq!(subject, FACTOR_RESET_LINK_SUBJECT);
    assert!(body.contains(&format!("{LINK_BASE}#t={token}")));
    let hash: Vec<u8> = sqlx::query_scalar(
        "SELECT t.token_hash FROM app.patient_factor_reset_token t \
         JOIN app.patient_factor_reset_request r ON r.id = t.request_id WHERE r.account_id = $1",
    )
    .bind(p.id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(hash.len(), 32);

    // Tautan dibuka: niat reset realm pasien + konfirmasi + E-04 aktor sistem.
    let r = env.confirm(&token).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(r.json()["data"]["state"], "processing");
    let intents = env.intents(p.id).await;
    assert_eq!(intents.len(), 1);
    assert_eq!(
        (
            intents[0].1.as_str(),
            intents[0].2.as_str(),
            intents[0].3.as_str()
        ),
        ("reset_wa_factor", "patient_factor_reset", "pasien")
    );
    assert_eq!(env.intent_status(intents[0].0).await, "pending");
    assert_eq!(env.rows(p.id).await, (1, 1));
    assert_eq!(env.search_state(&cs_token, &p).await["state"], "processing");
    let evs = env.events(p.id).await;
    assert_eq!(evs.len(), 2, "{evs:?}");
    audit_support::assert_event_complete(&evs[1], "e_04");
    assert_eq!(evs[1]["action_name"], "patient_factor_reset_confirmed");
    let text = serde_json::to_string(&evs).unwrap();
    assert!(
        !text.contains(&token)
            && !text.contains("Ponsel hilang")
            && !text.contains(&p.email)
            && !text.contains(LINK_BASE),
        "{text}"
    );

    // NEG: tautan dipakai ulang = 3148 tanpa niat kedua; memulai lagi selagi diproses = 3005.
    let r = env.confirm(&token).await;
    assert_eq!((r.status, rc(&r)), (409, "3148".to_string()), "{}", r.body);
    assert_eq!(env.intents(p.id).await.len(), 1);
    let r = env.start_reset(&cs_token, p.id, REASON).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);

    // Pemberitahuan sesudah reset berlaku (job dari hasil worker): email akun, kontak Layanan Pelanggan, tanpa tautan.
    let confirmation: Uuid = sqlx::query_scalar(
        "SELECT id FROM app.patient_factor_reset_confirmation WHERE account_id = $1",
    )
    .bind(p.id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    platform_jobs::enqueue(
        &env.pool,
        &NewJob::new(
            JobType::new(JOB_FACTOR_RESET_NOTICE).unwrap(),
            JobPayload::new()
                .with_id("confirmation_id", confirmation)
                .unwrap(),
            SystemClock.now(),
            MaxAttempts::new(6).unwrap(),
        ),
    )
    .await
    .unwrap();
    let job = env.claim_kind(JOB_FACTOR_RESET_NOTICE).await.unwrap();
    assert_eq!(env.notices.handle(job).await, JobOutcome::Succeeded);
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, p.email);
    assert_eq!(subject, FACTOR_RESET_NOTICE_SUBJECT);
    assert!(body.contains("0800-000-000"), "{body}");
    assert!(!body.contains("http") && !body.contains(&token));
    common::assert_sukses(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/factor-resets",
    );
    common::assert_sukses("POST", "/patient/v1/factor-reset-confirmations");
}

// trace: US-207 AC5, KU-03 (hanya Layanan Pelanggan; Super Admin dan sub-peran lain 403; pasien 401; tanpa jejak)
#[tokio::test]
async fn only_customer_service_may_start_a_reset() {
    let _s = SERIAL.lock().await;
    let env = start().await;
    let p = env.patient("active").await;
    for role in [
        AdminSubRole::SuperAdmin,
        AdminSubRole::Verifier,
        AdminSubRole::Finance,
        AdminSubRole::Content,
        AdminSubRole::Auditor,
        AdminSubRole::PrivacyOfficer,
    ] {
        let (_, t) = env.admin(&[role]).await;
        let r = env.start_reset(&t, p.id, REASON).await;
        assert_eq!(r.status, 403, "{role:?}: {}", r.body);
    }
    let patient_token = common::token(&env.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject);
    let r = env.start_reset(&patient_token, p.id, REASON).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(env.rows(p.id).await, (0, 0));
    assert!(env.events(p.id).await.is_empty());
    assert!(env.claim_kind(JOB_FACTOR_RESET_LINK).await.is_none());
}

// trace: US-207 AC5 (akun tidak aktif, alasan kosong, akun tidak ada, email baru berganti, batas 3 kiriman/24 jam)
#[tokio::test]
async fn start_is_refused_for_unfit_accounts_and_beyond_the_daily_cap() {
    let _s = SERIAL.lock().await;
    let env = start().await;
    let (_cs, cs) = env.admin(&[AdminSubRole::CustomerService]).await;

    let inactive = env.patient("inactive").await;
    let r = env.start_reset(&cs, inactive.id, REASON).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    let pending = env.patient("pending_activation").await;
    let r = env.start_reset(&cs, pending.id, REASON).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);

    let p = env.patient("active").await;
    let r = env.start_reset(&cs, p.id, "   ").await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = env.start_reset(&cs, new_id(), REASON).await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Batas 3 kiriman per akun per 24 jam: kiriman keempat 429 1006 tanpa baris baru.
    for _ in 0..3 {
        let r = env.start_reset(&cs, p.id, REASON).await;
        assert_eq!(r.status, 202, "{}", r.body);
    }
    let r = env.start_reset(&cs, p.id, REASON).await;
    assert_eq!((r.status, rc(&r)), (429, "1006".to_string()), "{}", r.body);
    assert_eq!(env.rows(p.id).await, (3, 0));

    // ADR-030 amandemen 2026-12-07: email akun berganti < 72 jam lalu = 3149, tanpa baris.
    let changed = env.patient("active").await;
    let mut tx = env.pool.begin().await.unwrap();
    let update = record_intent(
        &mut tx,
        &IntentRequest {
            account_id: changed.id,
            realm: IdpRealm::Pasien,
            kind: IdpJobKind::UpdateEmail,
            purpose: IntentPurpose::EmailChange,
            origin_intent_id: None,
            actor: IntentActor::SYSTEM,
            correlation_id: CorrelationId::new(),
        },
        &SystemClock,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent_status_event \
           (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 2, 'pending', 'succeeded', 'system', $3)",
    )
    .bind(new_id())
    .bind(update)
    .bind(new_id())
    .execute(&env.pool)
    .await
    .unwrap();
    let r = env.start_reset(&cs, changed.id, REASON).await;
    assert_eq!((r.status, rc(&r)), (409, "3149".to_string()), "{}", r.body);
    assert_eq!(env.rows(changed.id).await, (0, 0));
}

// trace: US-207 AC5 (tautan kedaluwarsa, digantikan, bentuk salah, asing, atau milik pasien lain tidak mengubah apa pun)
#[tokio::test]
async fn invalid_links_change_nothing() {
    let _s = SERIAL.lock().await;
    let env = start().await;
    let (_cs, cs) = env.admin(&[AdminSubRole::CustomerService]).await;
    let p = env.patient("active").await;
    let other = env.patient("active").await;

    // Bentuk salah dan token asing berbentuk sah: jawaban seragam 3148.
    for t in ["pendek", &"A".repeat(43), &"x".repeat(44)] {
        let r = env.confirm(t).await;
        assert_eq!((r.status, rc(&r)), (409, "3148".to_string()), "{}", r.body);
    }

    // Digantikan: tautan pertama tidak berlaku setelah tautan baru dikirim.
    assert_eq!(env.start_reset(&cs, p.id, REASON).await.status, 202);
    let first = env.deliver_link(&p.email).await;
    assert_eq!(env.start_reset(&cs, p.id, REASON).await.status, 202);
    let second = env.deliver_link(&p.email).await;
    assert_ne!(first, second);
    let r = env.confirm(&first).await;
    assert_eq!((r.status, rc(&r)), (409, "3148".to_string()), "{}", r.body);
    assert!(env.intents(p.id).await.is_empty());

    // Kedaluwarsa: 61 menit kemudian tautan terbaru pun ditolak tanpa perubahan.
    env.clock.offset_secs.store(61 * 60, Ordering::SeqCst);
    let r = env.confirm(&second).await;
    assert_eq!((r.status, rc(&r)), (409, "3148".to_string()), "{}", r.body);
    env.clock.offset_secs.store(0, Ordering::SeqCst);
    assert!(env.intents(p.id).await.is_empty());
    assert_eq!(env.rows(p.id).await, (2, 0));

    // Tautan pasien lain hanya mengenai akun pemiliknya.
    assert_eq!(env.start_reset(&cs, other.id, REASON).await.status, 202);
    let other_token = env.deliver_link(&other.email).await;
    let r = env.confirm(&other_token).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(env.intents(other.id).await.len(), 1);
    assert!(env.intents(p.id).await.is_empty());
    // Setiap penolakan dengan pemilik diketahui dicatat E-04 gagal yang lengkap.
    for e in env.events(p.id).await {
        audit_support::assert_event_complete(&e, "e_04");
    }
    common::assert_gagal("POST", "/patient/v1/factor-reset-confirmations");
}

// trace: US-207 AC5, ADR-030 amandemen 2026-12-14b (worker menolak niat reset pasien tanpa konfirmasi tautan)
#[tokio::test]
async fn worker_refuses_a_patient_reset_intent_without_a_confirmation() {
    let _s = SERIAL.lock().await;
    let env = start().await;
    let p = env.patient("active").await;
    let mut tx = env.pool.begin().await.unwrap();
    let forged = record_intent(
        &mut tx,
        &IntentRequest {
            account_id: p.id,
            realm: IdpRealm::Pasien,
            kind: IdpJobKind::ResetWaFactor,
            purpose: IntentPurpose::PatientFactorReset,
            origin_intent_id: None,
            actor: IntentActor::SYSTEM,
            correlation_id: CorrelationId::new(),
        },
        &SystemClock,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let job = env
        .claim_kind(IdpJobKind::ResetWaFactor.job_type())
        .await
        .expect("job reset");
    // Ditolak sebelum panggilan Keycloak apa pun (alamat Keycloak uji tidak dapat dihubungi).
    let out = env.worker.handle(job).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(env.intent_status(forged).await, "rejected");
    assert!(
        env.claim_kind(IdpJobKind::SendWaReenroll.job_type())
            .await
            .is_none()
    );
    assert!(env.claim_kind(JOB_FACTOR_RESET_NOTICE).await.is_none());
}
