//! Pendaftaran pasien native (F1-T50) dan kirim ulang tautan verifikasi (F1-T51, US-101 AC2b); T1 autentikasi +
//! persetujuan: US-101 AC1, AC1a, AC1b, AC1c, AC3, AC4;
//! US-104 AC2, AC5; ADR-011 butir 6; klarifikasi §2.7 (UP-73 opsi B), T-02, T-04.
//!
//! Keycloak di test ini adalah tiruan Admin REST yang setia di 127.0.0.1 (proses test). Bentuk permintaan dan
//! jawaban mengikuti kode sumber Keycloak 26.8.2 (SRC-640, SRC-641, SRC-644): `POST users` → 201 + `Location`
//! `.../users/{id}`, 409 `{"errorMessage":"User exists with same username or email"}` untuk email terdaftar
//! (diperiksa sebelum kebijakan password), 400 `{"error":"invalidPassword...Message"}` untuk kebijakan password;
//! `GET users?email=&exact=true`; `GET users?q=rs_registration_id:<id>&exact=true&briefRepresentation=false`
//! (atribut kustom, SRC-649); `PUT users/{id}/send-verify-email?client_id=&lifespan=` → 204; `DELETE
//! users/{id}` → 204/404; token tanpa izin → 401. Perilaku klien layanan terhadap Keycloak sungguhan (hak minimum
//! `manage-users`, cakupan `kc-admin-api`) diuji `scripts/keycloak-check.sh`, dan endpoint ini dijalankan terhadap
//! Keycloak efemeral sungguhan oleh langkah Schemathesis (KEPUTUSAN-288).
//!
//! PostgreSQL 18 sekali pakai dari `scripts/db-ephemeral.sh` (role `rs_app`; `audit_outbox` dibaca lewat role
//! relay); Valkey efemeral (Docker) untuk kuota email per alamat. Tanpa keduanya test GAGAL.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod valkey_support;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post, put};
use common::{Resp, TestKeys, request_json};
use foundation::{Clock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{Backoff, WorkerConfig, WorkerId, run_batch};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    EmailQuota, NoticeError, NoticeFuture, NoticeSender, RealmCredential, RegistrarClient,
    Registration, RegistrationJobs, RegistrationSettings,
};
use rs_backend::rate_limit::{RateBudget, RateLimiter};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use valkey::{Valkey, ValkeyConfig};

const PATH: &str = "/patient/v1/registrations";

/// Test berbagi antrean job dan mengukur waktu respons: dijalankan satu per satu supaya pekerja job satu test
/// tidak mengambil job test lain dan pengukuran waktu tidak terganggu test lain.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";
const SECRET: &str = "rahasia-registrar-uji-0123456789abcdef";
const PASSWORD: &str = "kata-sandi-uji-panjang-01";

// ------------------------------------------------------------------------------------ tiruan Keycloak

#[derive(Default)]
struct KcState {
    users: Mutex<HashMap<String, (Uuid, bool)>>, // email → (id, emailVerified)
    created_bodies: Mutex<Vec<Value>>,
    deleted: Mutex<Vec<Uuid>>,
    verify_sent: Mutex<Vec<(Uuid, String)>>, // (id, query)
    create_calls: AtomicUsize,
    fail_delete: AtomicBool,
    fail_send: AtomicBool,
    down: AtomicBool,
    /// Jawaban `POST users` hilang setelah user dibuat: `Some(Hang)` = jawaban ditahan melewati batas waktu klien,
    /// `Some(ServerError)` = 500 (mis. galat setelah commit). Sekali pakai.
    lose_create_reply: Mutex<Option<LostReply>>,
    /// Setelah user dibuat, Keycloak tidak tersedia (pencarian langsung gagal).
    down_after_create: AtomicBool,
    reg_ids: Mutex<HashMap<String, Uuid>>, // rs_registration_id → id user
    fixed_id: Mutex<Option<Uuid>>,
    base: Mutex<String>,
}

#[derive(Clone, Copy, Debug)]
enum LostReply {
    Hang,
    ServerError,
}

fn authorized(h: &HeaderMap) -> bool {
    h.get("authorization").and_then(|v| v.to_str().ok()) == Some("Bearer token-registrar-uji")
}

async fn kc_token(body: Bytes) -> Response {
    let text = String::from_utf8_lossy(&body);
    if text.contains("client_id=rs-backend-registrar")
        && text.contains(&format!("client_secret={SECRET}"))
        && text.contains("grant_type=client_credentials")
    {
        (
            StatusCode::OK,
            axum::Json(json!({"access_token": "token-registrar-uji", "expires_in": 300})),
        )
            .into_response()
    } else {
        StatusCode::UNAUTHORIZED.into_response()
    }
}

async fn kc_create(State(s): State<Arc<KcState>>, h: HeaderMap, body: Bytes) -> Response {
    if s.down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    s.create_calls.fetch_add(1, Ordering::SeqCst);
    let v: Value = serde_json::from_slice(&body).unwrap();
    let email = v["email"].as_str().unwrap().to_lowercase();
    // Duplikat diperiksa sebelum kredensial (UsersResource.createUser 26.8.2, SRC-640).
    if s.users.lock().unwrap().contains_key(&email) {
        return (
            StatusCode::CONFLICT,
            axum::Json(json!({"errorMessage": "User exists with same username or email"})),
        )
            .into_response();
    }
    let pw = v["credentials"][0]["value"].as_str().unwrap();
    if pw.encode_utf16().count() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "invalidPasswordMinLengthMessage", "error_description": "Invalid password: minimum length 8."})),
        )
            .into_response();
    }
    let id = s.fixed_id.lock().unwrap().take().unwrap_or_else(new_id);
    s.users.lock().unwrap().insert(email, (id, false));
    if let Some(reg) = v["attributes"]["rs_registration_id"][0].as_str() {
        s.reg_ids.lock().unwrap().insert(reg.to_string(), id);
    }
    let mut redacted = v.clone();
    redacted["credentials"][0]["value"] = json!("[disamarkan]");
    s.created_bodies.lock().unwrap().push(redacted);
    if s.down_after_create.load(Ordering::SeqCst) {
        s.down.store(true, Ordering::SeqCst);
    }
    let lost = s.lose_create_reply.lock().unwrap().take();
    match lost {
        Some(LostReply::Hang) => {
            tokio::time::sleep(Duration::from_secs(3)).await;
        }
        Some(LostReply::ServerError) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                axum::Json(json!({"error": "unknown_error"})),
            )
                .into_response();
        }
        None => {}
    }
    let loc = format!("{}/admin/realms/pasien/users/{id}", s.base.lock().unwrap());
    (StatusCode::CREATED, [("location", loc)]).into_response()
}

async fn kc_find(
    State(s): State<Arc<KcState>>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if s.down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    assert_eq!(q.get("exact").map(String::as_str), Some("true"));
    if let Some(query) = q.get("q") {
        // Pencarian atribut kustom (SearchQueryUtils.getFields: `nama:nilai`); representasi lengkap.
        assert_eq!(
            q.get("briefRepresentation").map(String::as_str),
            Some("false")
        );
        let reg = query
            .strip_prefix("rs_registration_id:")
            .unwrap()
            .to_string();
        let id = s.reg_ids.lock().unwrap().get(&reg).copied();
        let alive = id.filter(|id| s.users.lock().unwrap().values().any(|(u, _)| u == id));
        let list: Vec<Value> = alive
            .map(|id| json!({"id": id.to_string(), "enabled": true, "attributes": {"rs_registration_id": [reg]}}))
            .into_iter()
            .collect();
        return axum::Json(list).into_response();
    }
    let email = q.get("email").cloned().unwrap_or_default();
    let users = s.users.lock().unwrap();
    let list: Vec<Value> = users
        .get(&email)
        .map(|(id, verified)| json!({"id": id.to_string(), "username": email, "email": email, "emailVerified": verified, "enabled": true}))
        .into_iter()
        .collect();
    axum::Json(list).into_response()
}

async fn kc_send_verify(
    State(s): State<Arc<KcState>>,
    h: HeaderMap,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    let id = Uuid::parse_str(&id).unwrap();
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if s.fail_send.load(Ordering::SeqCst) {
        // EmailException → 500 "Failed to send verify email" (SRC-641).
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(json!({"errorMessage": "Failed to send verify email"})),
        )
            .into_response();
    }
    if !s.users.lock().unwrap().values().any(|(u, _)| *u == id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let mut qs: Vec<String> = q.iter().map(|(k, v)| format!("{k}={v}")).collect();
    qs.sort();
    s.verify_sent.lock().unwrap().push((id, qs.join("&")));
    StatusCode::NO_CONTENT.into_response()
}

async fn kc_delete(
    State(s): State<Arc<KcState>>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let id = Uuid::parse_str(&id).unwrap();
    if !authorized(&h) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if s.fail_delete.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let mut users = s.users.lock().unwrap();
    let before = users.len();
    users.retain(|_, (u, _)| *u != id);
    s.deleted.lock().unwrap().push(id);
    if users.len() < before {
        StatusCode::NO_CONTENT.into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

async fn fake_keycloak() -> (SocketAddr, Arc<KcState>) {
    let s = Arc::new(KcState::default());
    let app = Router::new()
        .route(
            "/realms/pasien/protocol/openid-connect/token",
            post(kc_token),
        )
        .route("/admin/realms/pasien/users", post(kc_create).get(kc_find))
        .route(
            "/admin/realms/pasien/users/{id}/send-verify-email",
            put(kc_send_verify),
        )
        .route("/admin/realms/pasien/users/{id}", delete(kc_delete))
        .with_state(Arc::clone(&s));
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    *s.base.lock().unwrap() = format!("http://{addr}");
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (addr, s)
}

// ------------------------------------------------------------------------------------ penyiapan

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(16)
        .connect(url.expose())
        .await
        .unwrap()
}

fn registrar(kc: SocketAddr) -> Arc<RegistrarClient> {
    registrar_with_timeout(kc, Duration::from_secs(5))
}

fn registrar_with_timeout(kc: SocketAddr, timeout: Duration) -> Arc<RegistrarClient> {
    Arc::new(
        RegistrarClient::new(
            format!("http://{kc}").parse().unwrap(),
            timeout,
            RealmCredential {
                client_id: "rs-backend-registrar".into(),
                secret: Sensitive::new(SECRET.into()),
            },
        )
        .unwrap(),
    )
}

fn unreachable_valkey() -> Valkey {
    Valkey::connect_lazy(&ValkeyConfig {
        url: Sensitive::new("redis://127.0.0.1:9".to_string()),
        op_timeout: Duration::from_millis(50),
    })
    .unwrap()
}

struct Fixture {
    addr: SocketAddr,
    kc: Arc<KcState>,
    kc_addr: SocketAddr,
    app: PgPool,
}

async fn fixture_with(valkey: Valkey, per_ip: u32) -> Fixture {
    fixture_full(valkey, per_ip, Duration::from_secs(5)).await
}

async fn fixture_full(valkey: Valkey, per_ip: u32, kc_timeout: Duration) -> Fixture {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let (kc_addr, kc) = fake_keycloak().await;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let registration = Registration::new(
        app.clone(),
        Arc::clone(&clock),
        registrar_with_timeout(kc_addr, kc_timeout),
        EmailQuota::new(valkey),
        RateLimiter::with_window(
            RateBudget {
                per_source: per_ip,
                global: 100_000,
            },
            Duration::from_secs(3600),
        ),
        RateLimiter::with_window(
            RateBudget {
                per_source: per_ip,
                global: 100_000,
            },
            Duration::from_secs(3600),
        ),
        RegistrationSettings {
            verify_client_id: "rs-pasien-mobile".into(),
            response_floor: Duration::from_millis(900),
        },
    );
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock),
            identity: common::unused_identity_services(
                app.clone(),
                Arc::new(common::unused_file_storage()),
            ),
            files: Arc::new(common::unused_file_storage()),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            registration: Arc::new(registration),
        },
    );
    let keys = TestKeys::generate();
    let addr = common::spawn_app(
        state,
        common::auth_state(&keys, Arc::new(SystemClock)),
        Arc::new(common::NoAccounts),
        Arc::new(common::NoAccounts),
    )
    .await;
    Fixture {
        addr,
        kc,
        kc_addr,
        app,
    }
}

async fn fixture() -> Fixture {
    fixture_with(unreachable_valkey(), 100_000).await
}

fn email() -> String {
    format!("pasien.{}@example.com", new_id().simple())
}

fn body(email: &str) -> Value {
    json!({
        "email": email,
        "password": PASSWORD,
        "consent_text_version_id": SEED_VERSION,
        "accepted_consent_item_ids": [SEED_ITEM],
    })
}

impl Fixture {
    async fn post(&self, b: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            PATH,
            &["User-Agent: uji-registrasi/1.0"],
            b,
        )
        .await
    }

    async fn account(&self, email: &str) -> Option<(Uuid, String, String)> {
        sqlx::query!(
            "SELECT id, idp_subject, status FROM app.account WHERE idp_realm = 'pasien' AND email = $1 AND deleted_at IS NULL",
            email
        )
        .fetch_optional(&self.app)
        .await
        .unwrap()
        .map(|r| (r.id, r.idp_subject, r.status))
    }

    async fn consent_count(&self, account_id: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.consent_record c JOIN app.patient p ON p.id = c.patient_id
               WHERE p.account_id = $1"#,
            account_id
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn jobs(&self, job_type: &str, key: &str, id: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.job WHERE job_type = $1 AND payload ->> $2 = $3"#,
            job_type,
            key,
            id.hyphenated().to_string()
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

fn assert_accepted(r: &Resp) {
    assert_eq!(r.status, 202, "{}", r.body);
    let v = r.json();
    assert_eq!(v["response_code"], "2020000");
    assert_eq!(v["data"], json!({"next_step": "check_email"}));
}

/// Bentuk respons tanpa `correlation_id` (yang memang acak per permintaan).
fn shape(r: &Resp) -> (u16, Value) {
    let mut v = r.json();
    v.as_object_mut().unwrap().remove("correlation_id");
    (r.status, v)
}

// ------------------------------------------------------------------------------------ test

// trace: US-101 AC1, US-104 AC2
#[tokio::test]
async fn new_email_creates_keycloak_user_account_consent_and_verification_job() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    let started = Instant::now();
    let r = f.post(&body(&e.to_uppercase())).await;
    assert_accepted(&r);
    assert!(
        started.elapsed() >= Duration::from_millis(900),
        "batas waktu tetap 900 ms"
    );
    // Keycloak: username = email (huruf kecil), emailVerified false, VERIFY_EMAIL, password tidak sementara.
    let created = f.kc.created_bodies.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0]["username"], e);
    assert_eq!(created[0]["email"], e);
    assert_eq!(created[0]["emailVerified"], false);
    assert_eq!(created[0]["enabled"], true);
    assert_eq!(created[0]["requiredActions"], json!(["VERIFY_EMAIL"]));
    assert_eq!(created[0]["credentials"][0]["temporary"], false);
    let kc_id = f.kc.users.lock().unwrap()[&e].0;
    let (account_id, subject, status) = f.account(&e).await.unwrap();
    assert_eq!(subject, kc_id.to_string());
    assert_eq!(status, "active");
    // Bukti persetujuan: versi teks, butir, kanal (US-104 AC2).
    let rec = sqlx::query!(
        "SELECT c.consent_text_version_id, c.consent_item_id, c.action, c.channel \
         FROM app.consent_record c JOIN app.patient p ON p.id = c.patient_id WHERE p.account_id = $1",
        account_id
    )
    .fetch_all(&f.app)
    .await
    .unwrap();
    assert_eq!(rec.len(), 1);
    assert_eq!(rec[0].consent_text_version_id.to_string(), SEED_VERSION);
    assert_eq!(rec[0].consent_item_id.to_string(), SEED_ITEM);
    assert_eq!(
        (rec[0].action.as_str(), rec[0].channel.as_str()),
        ("granted", "patient_app")
    );
    // Email verifikasi dijadwalkan (AC1, AC1c).
    assert_eq!(
        f.jobs("identity_send_verification_email", "account_id", account_id)
            .await,
        1
    );
    // E-04 dan E-13 di outbox, tanpa email/password.
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let events: Vec<Value> = sqlx::query_scalar!(
        r#"SELECT payload AS "payload!" FROM app.audit_outbox WHERE payload ->> 'actor_account_id' = $1"#,
        account_id.hyphenated().to_string()
    )
    .fetch_all(&relay)
    .await
    .unwrap();
    let codes: Vec<&str> = events
        .iter()
        .map(|e| e["event_code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"e_04") && codes.contains(&"e_13"),
        "{codes:?}"
    );
    for ev in &events {
        let text = ev.to_string();
        assert!(
            !text.contains(&e) && !text.contains(PASSWORD),
            "event tanpa email/password"
        );
        assert_eq!(ev["source_component"], "patient_app");
        assert!(ev["source_ip"].is_string());
    }
}

// trace: US-101 AC3
#[tokio::test]
async fn registered_email_is_indistinguishable_and_changes_nothing() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    assert_accepted(&f.post(&body(&e)).await);
    let (account_id, subject, _) = f.account(&e).await.unwrap();
    let consents = f.consent_count(account_id).await;
    let fresh = f.post(&body(&email())).await;
    let again = f.post(&body(&e)).await;
    assert_accepted(&again);
    // Kode dan isi respons identik dengan pendaftaran baru (selain correlation_id acak).
    assert_eq!(shape(&fresh), shape(&again));
    assert_eq!(fresh.header("content-type"), again.header("content-type"));
    // Akun, user Keycloak, dan bukti persetujuan yang ada tidak berubah; tidak ada penghapusan.
    let (account_id2, subject2, _) = f.account(&e).await.unwrap();
    assert_eq!((account_id, subject), (account_id2, subject2.clone()));
    assert_eq!(f.consent_count(account_id).await, consents);
    assert!(f.kc.deleted.lock().unwrap().is_empty());
    assert_eq!(f.kc.users.lock().unwrap()[&e].0.to_string(), subject2);
}

// trace: US-101 AC3 (waktu respons kedua kasus ditahan 900 ms; klarifikasi §2.7 butir 4)
#[tokio::test]
async fn response_time_of_new_and_registered_email_is_held_to_the_same_floor() {
    let _g = SERIAL.lock().await;
    let f = Arc::new(fixture().await);
    let existing = email();
    assert_accepted(&f.post(&body(&existing)).await);
    // Kedua kasus diukur berselang-seling di gelombang yang sama (2 baru + 2 terdaftar per gelombang), sehingga
    // beban mesin uji memengaruhi keduanya setara; 100 permintaan per kasus (klarifikasi §2.7 butir 4).
    let mut new_times = Vec::new();
    let mut old_times = Vec::new();
    for _ in 0..50 {
        let mut tasks = Vec::new();
        for is_new in [true, false, true, false] {
            let f = Arc::clone(&f);
            let b = body(&if is_new { email() } else { existing.clone() });
            tasks.push((
                is_new,
                tokio::spawn(async move {
                    let t = Instant::now();
                    let r = f.post(&b).await;
                    assert_eq!(r.status, 202, "{}", r.body);
                    t.elapsed()
                }),
            ));
        }
        for (is_new, t) in tasks {
            let d = t.await.unwrap();
            if is_new {
                new_times.push(d)
            } else {
                old_times.push(d)
            }
        }
    }
    new_times.sort();
    old_times.sort();
    let stat = |v: &[Duration]| (v[v.len() / 2], v[v.len() * 95 / 100]);
    let (nm, np) = stat(&new_times);
    let (om, op) = stat(&old_times);
    eprintln!("median baru {nm:?} terdaftar {om:?}; p95 baru {np:?} terdaftar {op:?}");
    assert!(
        new_times[0] >= Duration::from_millis(900) && old_times[0] >= Duration::from_millis(900)
    );
    let diff = |a: Duration, b: Duration| a.abs_diff(b);
    assert!(
        diff(nm, om) < Duration::from_millis(100),
        "median berbeda {nm:?} vs {om:?}"
    );
    assert!(
        diff(np, op) < Duration::from_millis(250),
        "p95 berbeda {np:?} vs {op:?}"
    );
}

// trace: US-101 AC4, US-104 AC5
#[tokio::test]
async fn registration_without_required_consent_is_rejected_before_keycloak() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    let mut b = body(&e);
    b["accepted_consent_item_ids"] = json!([]);
    let r = f.post(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let v = r.json();
    assert_eq!(v["response_code"], "4220001");
    assert!(
        v["errors"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["code"] == "consent_required")
    );
    assert_eq!(f.kc.create_calls.load(Ordering::SeqCst), 0);
    assert!(f.account(&e).await.is_none());
}

// trace: US-104 AC3 (versi teks lain: muat ulang)
#[tokio::test]
async fn stale_consent_version_or_foreign_item_is_conflict() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let mut b = body(&email());
    b["consent_text_version_id"] = json!(new_id().to_string());
    let r = f.post(&b).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(r.json()["response_code"], "4090104");
    let mut b = body(&email());
    b["accepted_consent_item_ids"] = json!([SEED_ITEM, new_id().to_string()]);
    assert_eq!(f.post(&b).await.status, 409);
    let mut b = body(&email());
    b["accepted_consent_item_ids"] = json!(["bukan-uuid"]);
    assert_eq!(f.post(&b).await.status, 409);
    assert_eq!(f.kc.create_calls.load(Ordering::SeqCst), 0);
}

// trace: US-101 AC1a
#[tokio::test]
async fn password_policy_and_email_format_are_checked_before_keycloak() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    for (pw, code) in [
        ("pendek1", "too_short"),
        (&"a".repeat(129) as &str, "too_long"),
        (&e.to_uppercase() as &str, "same_as_email"),
    ] {
        let mut b = body(&e);
        b["password"] = json!(pw);
        let r = f.post(&b).await;
        assert_eq!(r.status, 422, "{pw}: {}", r.body);
        let errs = r.json()["errors"].clone();
        assert!(
            errs.as_array()
                .unwrap()
                .iter()
                .any(|x| x["field"] == "password" && x["code"] == code),
            "{errs}"
        );
        assert!(!r.body.contains(pw), "password tidak digemakan");
    }
    // Emoji: 4 karakter = 8 unit UTF-16 (sama dengan Keycloak String.length(), SRC-644) → diterima.
    let mut b = body(&email());
    b["password"] = json!("😀😀😀😀");
    assert_accepted(&f.post(&b).await);
    for bad in [
        "bukan-email",
        "a@b",
        "a..b@example.com",
        ".a@example.com",
        "a@-x.example.com",
        "a b@example.com",
    ] {
        let r = f.post(&body(bad)).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(r.json()["errors"][0]["field"], "email");
    }
    assert_eq!(f.kc.create_calls.load(Ordering::SeqCst), 1);
}

// trace: US-101 AC1b (kompensasi: user Keycloak dihapus berdasarkan ID, lalu daftar ulang berhasil)
#[tokio::test]
async fn database_failure_after_keycloak_compensates_by_id_and_allows_retry() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    // Paksa transaksi gagal: ID Keycloak yang dikembalikan sudah dipetakan akun lain (uqp idp_subject).
    let other = email();
    assert_accepted(&f.post(&body(&other)).await);
    let (other_account, other_subject, _) = f.account(&other).await.unwrap();
    let clash = Uuid::parse_str(&other_subject).unwrap();
    *f.kc.fixed_id.lock().unwrap() = Some(clash);
    let e = email();
    let r = f.post(&body(&e)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert_eq!(r.json()["response_code"], "5030001");
    assert!(
        f.account(&e).await.is_none(),
        "tidak ada akun setengah jadi"
    );
    assert_eq!(
        f.kc.deleted.lock().unwrap().clone(),
        vec![clash],
        "hapus berdasarkan ID permintaan itu"
    );
    assert!(!f.kc.users.lock().unwrap().contains_key(&e));
    // Akun lain beserta persetujuannya tetap.
    assert_eq!(f.account(&other).await.unwrap().0, other_account);
    assert_eq!(f.consent_count(other_account).await, 1);
    // Setelah kompensasi, pendaftaran ulang email yang sama berhasil.
    assert_accepted(&f.post(&body(&e)).await);
    assert!(f.account(&e).await.is_some());
}

// trace: US-101 AC1b (penghapusan kompensasi gagal → job sampai berhasil)
#[tokio::test]
async fn failed_compensation_is_retried_from_job_until_deleted() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let other = email();
    assert_accepted(&f.post(&body(&other)).await);
    let (other_account, other_subject, _) = f.account(&other).await.unwrap();
    let clash = Uuid::parse_str(&other_subject).unwrap();
    *f.kc.fixed_id.lock().unwrap() = Some(clash);
    f.kc.fail_delete.store(true, Ordering::SeqCst);
    let e = email();
    assert_eq!(f.post(&body(&e)).await.status, 503);
    assert_eq!(
        f.jobs("identity_delete_orphan_idp_user", "idp_user_id", clash)
            .await,
        1
    );
    // Job memeriksa ulang: ID masih dipetakan akun aktif → tidak dihapus. Setelah akun itu tidak aktif lagi
    // (dihapus lunak), job menghapus user Keycloak.
    sqlx::query!(
        "UPDATE app.account SET deleted_at = now(), delete_reason = 'uji kompensasi' WHERE id = $1",
        other_account
    )
    .execute(&f.app)
    .await
    .unwrap();
    f.kc.fail_delete.store(false, Ordering::SeqCst);
    let jobs = RegistrationJobs::new(
        f.app.clone(),
        registrar(f.kc_addr),
        Arc::new(NoNotices),
        Arc::new(SystemClock),
        "rs-pasien-mobile".into(),
    );
    run_jobs(&f.app, &jobs).await;
    assert_eq!(
        f.jobs("identity_delete_orphan_idp_user", "idp_user_id", clash)
            .await,
        1
    );
    let status: String = sqlx::query_scalar!(
        "SELECT status FROM app.job WHERE job_type = 'identity_delete_orphan_idp_user' AND payload ->> 'idp_user_id' = $1",
        clash.hyphenated().to_string()
    )
    .fetch_one(&f.app)
    .await
    .unwrap();
    assert_eq!(status, "succeeded");
    assert_eq!(
        f.kc.deleted.lock().unwrap().clone(),
        vec![clash],
        "dihapus job berdasarkan ID"
    );
    assert!(
        !f.kc
            .users
            .lock()
            .unwrap()
            .values()
            .any(|(u, _)| *u == clash)
    );
}

impl Fixture {
    /// ID permintaan pendaftaran yang dikirim di atribut user Keycloak pada pembuatan ke-`n`.
    fn registration_id(&self, n: usize) -> Uuid {
        let bodies = self.kc.created_bodies.lock().unwrap();
        Uuid::parse_str(
            bodies[n]["attributes"]["rs_registration_id"][0]
                .as_str()
                .unwrap(),
        )
        .unwrap()
    }

    fn kc_has_user(&self, id: Uuid) -> bool {
        self.kc
            .users
            .lock()
            .unwrap()
            .values()
            .any(|(u, _)| *u == id)
    }

    async fn reconcile_status(&self, registration_id: Uuid) -> (String, OffsetDateTimeAlias) {
        sqlx::query!(
            "SELECT status, run_at FROM app.job WHERE job_type = 'identity_reconcile_registration_idp_user' \
             AND payload ->> 'registration_id' = $1",
            registration_id.hyphenated().to_string()
        )
        .fetch_one(&self.app)
        .await
        .map(|r| (r.status, r.run_at))
        .unwrap()
    }

    async fn make_reconcile_due(&self, registration_id: Uuid) {
        sqlx::query!(
            "UPDATE app.job SET run_at = now() WHERE job_type = 'identity_reconcile_registration_idp_user' \
             AND payload ->> 'registration_id' = $1",
            registration_id.hyphenated().to_string()
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    fn jobs_runner(&self) -> RegistrationJobs {
        RegistrationJobs::new(
            self.app.clone(),
            registrar(self.kc_addr),
            Arc::new(NoNotices),
            Arc::new(SystemClock),
            "rs-pasien-mobile".into(),
        )
    }
}

type OffsetDateTimeAlias = time::OffsetDateTime;

// trace: US-101 AC1b (jawaban pembuatan user hilang: habis waktu atau 5xx setelah user dibuat → user dicari lewat
// atribut ID permintaan dan dihapus berdasarkan ID-nya; daftar ulang berhasil)
#[tokio::test]
async fn lost_create_reply_finds_user_by_registration_id_and_deletes_it() {
    let _g = SERIAL.lock().await;
    for lost in [LostReply::Hang, LostReply::ServerError] {
        let f = fixture_full(unreachable_valkey(), 100_000, Duration::from_millis(300)).await;
        *f.kc.lose_create_reply.lock().unwrap() = Some(lost);
        let e = email();
        let r = f.post(&body(&e)).await;
        assert_eq!(r.status, 503, "{lost:?}: {}", r.body);
        assert_eq!(r.json()["response_code"], "5030001");
        let reg = f.registration_id(0);
        let created = f.kc.reg_ids.lock().unwrap()[&reg.hyphenated().to_string()];
        assert!(f.account(&e).await.is_none(), "{lost:?}: tanpa akun");
        assert_eq!(
            f.kc.deleted.lock().unwrap().clone(),
            vec![created],
            "{lost:?}: dihapus berdasarkan ID user yang dibuat permintaan itu"
        );
        assert!(!f.kc_has_user(created), "{lost:?}");
        // Rekonsiliasi permintaan ini tetap terjadwal (jaring kedua), jatuh tempo kemudian.
        let (status, run_at) = f.reconcile_status(reg).await;
        assert_eq!(status, "queued");
        assert!(run_at > SystemClock.now() + time::Duration::minutes(9));
        // Daftar ulang email yang sama berhasil.
        assert_accepted(&f.post(&body(&e)).await);
        assert!(f.account(&e).await.is_some(), "{lost:?}");
    }
}

// trace: US-101 AC1b (jawaban hilang dan Keycloak lalu tidak tersedia → job rekonsiliasi menghapus user yatim
// berdasarkan ID setelah Keycloak pulih, diulang sampai berhasil)
#[tokio::test]
async fn lost_create_reply_with_keycloak_down_is_reconciled_by_job() {
    let _g = SERIAL.lock().await;
    let f = fixture_full(unreachable_valkey(), 100_000, Duration::from_millis(300)).await;
    *f.kc.lose_create_reply.lock().unwrap() = Some(LostReply::Hang);
    f.kc.down_after_create.store(true, Ordering::SeqCst);
    let e = email();
    assert_eq!(f.post(&body(&e)).await.status, 503);
    let reg = f.registration_id(0);
    let orphan = f.kc.reg_ids.lock().unwrap()[&reg.hyphenated().to_string()];
    assert!(
        f.kc_has_user(orphan),
        "pencarian langsung gagal: user yatim masih ada"
    );
    assert!(f.kc.deleted.lock().unwrap().is_empty());
    // Keycloak masih mati saat job jatuh tempo: diulang, user tidak disentuh.
    let jobs = f.jobs_runner();
    f.make_reconcile_due(reg).await;
    run_jobs(&f.app, &jobs).await;
    assert_eq!(f.reconcile_status(reg).await.0, "queued");
    assert!(f.kc_has_user(orphan));
    // Keycloak pulih: job menemukan user lewat ID permintaan, tidak ada akun → dihapus berdasarkan ID.
    f.kc.down.store(false, Ordering::SeqCst);
    f.kc.down_after_create.store(false, Ordering::SeqCst);
    f.make_reconcile_due(reg).await;
    run_jobs(&f.app, &jobs).await;
    assert_eq!(f.reconcile_status(reg).await.0, "succeeded");
    assert_eq!(f.kc.deleted.lock().unwrap().clone(), vec![orphan]);
    assert!(!f.kc_has_user(orphan));
    assert!(f.account(&e).await.is_none());
}

// trace: US-101 AC1 (rekonsiliasi tidak pernah menghapus user yang dimiliki akun; permintaan tanpa user = selesai)
#[tokio::test]
async fn reconcile_job_keeps_owned_user_and_ignores_request_without_user() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    assert_accepted(&f.post(&body(&e)).await);
    let reg = f.registration_id(0);
    let (_, subject, _) = f.account(&e).await.unwrap();
    let kc_id = Uuid::parse_str(&subject).unwrap();
    assert_eq!(
        f.kc.reg_ids.lock().unwrap()[&reg.hyphenated().to_string()],
        kc_id
    );
    // Email terdaftar: permintaan kedua tidak membuat user, tetapi tetap punya job rekonsiliasi sendiri.
    let since = SystemClock.now();
    assert_accepted(&f.post(&body(&e)).await);
    let jobs: Vec<String> = sqlx::query_scalar!(
        r#"SELECT payload ->> 'registration_id' AS "id!" FROM app.job
           WHERE job_type = 'identity_reconcile_registration_idp_user' AND created_at >= $1"#,
        since
    )
    .fetch_all(&f.app)
    .await
    .unwrap();
    let mine: Vec<Uuid> = jobs
        .iter()
        .map(|s| Uuid::parse_str(s).unwrap())
        .filter(|id| *id != reg)
        .collect();
    assert_eq!(
        mine.len(),
        1,
        "satu job rekonsiliasi untuk permintaan email terdaftar"
    );
    let runner = f.jobs_runner();
    f.make_reconcile_due(reg).await;
    for other in &mine {
        f.make_reconcile_due(*other).await;
    }
    run_jobs(&f.app, &runner).await;
    assert_eq!(f.reconcile_status(reg).await.0, "succeeded");
    for other in &mine {
        assert_eq!(f.reconcile_status(*other).await.0, "succeeded");
    }
    assert!(f.kc_has_user(kc_id), "user milik akun tidak dihapus");
    assert!(f.kc.deleted.lock().unwrap().is_empty());
    assert!(f.account(&e).await.is_some());
}

struct NoNotices;
impl NoticeSender for NoNotices {
    fn send_account_exists<'a>(&'a self, _to: &'a str) -> NoticeFuture<'a> {
        Box::pin(async { Err(NoticeError::Permanent) })
    }
}

struct CaptureNotices(Mutex<Vec<String>>);
impl NoticeSender for CaptureNotices {
    fn send_account_exists<'a>(&'a self, to: &'a str) -> NoticeFuture<'a> {
        self.0.lock().unwrap().push(to.to_string());
        Box::pin(async { Ok(()) })
    }
}

async fn run_jobs(app: &PgPool, jobs: &RegistrationJobs) {
    let cfg = WorkerConfig::new(
        WorkerId::new("worker_uji").unwrap(),
        RegistrationJobs::job_types().unwrap(),
        100,
        time::Duration::seconds(30),
        Backoff::new(time::Duration::seconds(1), time::Duration::seconds(10)).unwrap(),
    )
    .unwrap();
    // Beberapa putaran: antrean bersama dapat memuat job lama test lain yang diambil lebih dulu.
    for _ in 0..20 {
        let r = run_batch(app, &cfg, &SystemClock, |job| jobs.handle(job))
            .await
            .unwrap();
        if r.claimed == 0 {
            break;
        }
    }
}

// trace: US-101 AC1, AC1c (email verifikasi lewat job; gagal → dicoba ulang, akun tetap)
#[tokio::test]
async fn verification_email_job_sends_24h_link_and_retries_on_failure() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    let e = email();
    assert_accepted(&f.post(&body(&e)).await);
    let (account_id, subject, _) = f.account(&e).await.unwrap();
    let jobs = RegistrationJobs::new(
        f.app.clone(),
        registrar(f.kc_addr),
        Arc::new(NoNotices),
        Arc::new(SystemClock),
        "rs-pasien-mobile".into(),
    );
    f.kc.fail_send.store(true, Ordering::SeqCst);
    run_jobs(&f.app, &jobs).await;
    let st: (String, i16) = sqlx::query!(
        "SELECT status, attempt_count FROM app.job WHERE job_type = 'identity_send_verification_email' AND payload ->> 'account_id' = $1",
        account_id.hyphenated().to_string()
    )
    .fetch_one(&f.app)
    .await
    .map(|r| (r.status, r.attempt_count))
    .unwrap();
    assert_eq!(st.0, "queued", "gagal kirim → dijadwalkan ulang");
    assert!(
        f.account(&e).await.is_some(),
        "akun tidak dibatalkan (AC1c)"
    );
    // Jalankan lagi saat jatuh tempo: kirim berhasil, tautan 24 jam untuk klien aplikasi pasien.
    sqlx::query!(
        "UPDATE app.job SET run_at = now() WHERE job_type = 'identity_send_verification_email' AND payload ->> 'account_id' = $1",
        account_id.hyphenated().to_string()
    )
    .execute(&f.app)
    .await
    .unwrap();
    f.kc.fail_send.store(false, Ordering::SeqCst);
    run_jobs(&f.app, &jobs).await;
    let sent = f.kc.verify_sent.lock().unwrap().clone();
    assert!(
        sent.iter()
            .any(|(id, q)| id.to_string() == subject
                && q == "client_id=rs-pasien-mobile&lifespan=86400"),
        "{sent:?}"
    );
}

// trace: US-101 AC3 (email "sudah punya akun" dibatasi per alamat tujuan, diam)
#[tokio::test]
async fn registered_email_notice_is_queued_and_limited_per_destination() {
    let _g = SERIAL.lock().await;
    let vk = valkey_support::ValkeyContainer::start();
    let f = fixture_with(vk.client(Duration::from_millis(250)), 100_000).await;
    let e = email();
    assert_accepted(&f.post(&body(&e)).await);
    let (account_id, _, _) = f.account(&e).await.unwrap();
    for _ in 0..3 {
        assert_accepted(&f.post(&body(&e)).await);
    }
    // 1 per 60 detik: hanya satu job untuk tiga percobaan beruntun.
    assert_eq!(
        f.jobs("identity_account_exists_notice", "account_id", account_id)
            .await,
        1
    );
    let capture = Arc::new(CaptureNotices(Mutex::new(Vec::new())));
    let jobs = RegistrationJobs::new(
        f.app.clone(),
        registrar(f.kc_addr),
        capture.clone(),
        Arc::new(SystemClock),
        "rs-pasien-mobile".into(),
    );
    run_jobs(&f.app, &jobs).await;
    assert_eq!(capture.0.lock().unwrap().clone(), vec![e.clone()]);
}

// trace: US-101 (batas laju per alamat IP)
#[tokio::test]
async fn registration_is_rate_limited_per_ip() {
    let _g = SERIAL.lock().await;
    let f = fixture_with(unreachable_valkey(), 2).await;
    let mut b = body(&email());
    b["accepted_consent_item_ids"] = json!([]);
    assert_eq!(f.post(&b).await.status, 422);
    assert_eq!(f.post(&b).await.status, 422);
    let r = f.post(&b).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(r.json()["response_code"], "4290001");
}

// KU-02: Keycloak tidak tersedia → 503, tanpa akun.
#[tokio::test]
async fn keycloak_unavailable_is_service_unavailable_without_account() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    f.kc.down.store(true, Ordering::SeqCst);
    let e = email();
    let r = f.post(&body(&e)).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert!(f.account(&e).await.is_none());
    assert!(!r.body.contains(&e));
}

// ------------------------------------------------------------------------------------ kirim ulang (F1-T51)

const RESEND: &str = "/patient/v1/email-verifications";

impl Fixture {
    async fn resend(&self, email: &str) -> Resp {
        request_json(self.addr, "POST", RESEND, &[], &json!({"email": email})).await
    }
}

// trace: US-101 AC2b (respons sama terdaftar atau tidak; email hanya bila belum terverifikasi; kuota per alamat)
#[tokio::test]
async fn resend_is_uniform_and_queues_link_only_for_unverified_account_within_quota() {
    let _g = SERIAL.lock().await;
    let vk = valkey_support::ValkeyContainer::start();
    let f = fixture_with(vk.client(Duration::from_millis(250)), 100_000).await;
    let unverified = email();
    assert_accepted(&f.post(&body(&unverified)).await);
    let (unverified_id, _, _) = f.account(&unverified).await.unwrap();
    let verified = email();
    assert_accepted(&f.post(&body(&verified)).await);
    let (verified_id, _, _) = f.account(&verified).await.unwrap();
    f.kc.users.lock().unwrap().get_mut(&verified).unwrap().1 = true;
    let jobs = |id| f.jobs("identity_send_verification_email", "account_id", id);
    let before_unverified = jobs(unverified_id).await;
    let before_verified = jobs(verified_id).await;

    let started = Instant::now();
    let a = f.resend(&unverified.to_uppercase()).await;
    assert!(started.elapsed() >= Duration::from_millis(900));
    let b = f.resend(&verified).await;
    let c = f.resend(&email()).await;
    for r in [&a, &b, &c] {
        assert_accepted(r);
    }
    assert_eq!(shape(&a), shape(&b));
    assert_eq!(shape(&a), shape(&c));
    assert_eq!(
        jobs(unverified_id).await,
        before_unverified + 1,
        "belum terverifikasi: tautan dijadwalkan"
    );
    assert_eq!(
        jobs(verified_id).await,
        before_verified,
        "sudah terverifikasi: tidak ada email"
    );
    // Dalam 60 detik: permintaan berikutnya tidak menjadwalkan email, respons tetap sama.
    let again = f.resend(&unverified).await;
    assert_eq!(shape(&again), shape(&a));
    assert_eq!(jobs(unverified_id).await, before_unverified + 1);
}

// trace: US-101 AC2b (lebih dari batas per IP → 4290001)
#[tokio::test]
async fn resend_is_rate_limited_per_ip() {
    let _g = SERIAL.lock().await;
    let f = fixture_with(unreachable_valkey(), 2).await;
    assert_eq!(f.resend("bukan-email").await.status, 422);
    assert_eq!(f.resend("bukan-email").await.status, 422);
    let r = f.resend("bukan-email").await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(r.json()["response_code"], "4290001");
    // Anggaran pendaftaran terpisah dari kirim ulang.
    let mut b = body(&email());
    b["accepted_consent_item_ids"] = json!([]);
    assert_eq!(f.post(&b).await.status, 422);
}

// KU-02: Keycloak tidak tersedia → 503 untuk semua email (tidak membuka keberadaan akun).
#[tokio::test]
async fn resend_with_keycloak_down_is_unavailable_for_any_email() {
    let _g = SERIAL.lock().await;
    let f = fixture().await;
    f.kc.down.store(true, Ordering::SeqCst);
    let r = f.resend(&email()).await;
    assert_eq!(r.status, 503, "{}", r.body);
    // Cocok pola skema tetapi label > 63 karakter: tidak mungkin milik akun, dijawab seperti email tak terdaftar.
    assert_accepted(&f.resend(&format!("a@{}.com", "b".repeat(64))).await);
}
