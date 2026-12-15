//! F1-T57 (T1; US-105 AC4, AC4a–AC4e; KEPUTUSAN-187, -192, -195, -198, -200, -1530; ADR-030 amandemen 2026-12-07):
//! ubah email pasien ujung ke ujung terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`), Valkey efemeral (kuota email), router lengkap proses `api` dengan token realm `pasien` uji, pekerja email
//! dengan pengirim tiruan, dan worker IdP terhadap tiruan Admin REST Keycloak realm `pasien` (pengguna, event `LOGIN`,
//! sesi) yang mencatat setiap panggilan. Perilaku Keycloak sungguhan untuk endpoint yang sama dibuktikan
//! `scripts/keycloak-check.sh` (TD lanjutan). Tanpa variabel `RS_TEST_DB_*` atau Docker, test GAGAL.
//!
//! Skenario negatif: tanpa autentikasi ulang, token asing, bentuk salah, kedaluwarsa, digantikan, dipakai ulang, token
//! ditukar akun lain yang sedang masuk, alamat terpakai saat pengajuan (respons sama, pemberitahuan ke pemegang) dan
//! saat PUT (409), batas laju, worker tanpa event `LOGIN` di jendela (nol PUT), worker tanpa konfirmasi, worker tanpa
//! klien pembaca event, dan audit/log/job tanpa token, hash, atau alamat.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;
mod valkey_support;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, JobType, LeaseOutcome, WorkerConfig, WorkerId,
    claim, complete,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    EMAIL_CHANGE_PENDING_SUBJECT, EMAIL_CHANGED_SUBJECT, EmailChangeLinkUrl,
    EmailChangeNoticeSettings, EmailQuota, IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker,
    IntentActor, IntentPurpose, IntentRequest, JOB_EMAIL_CHANGE_LINK,
    JOB_EMAIL_CHANGE_PENDING_NOTICE, JOB_EMAIL_CHANGED_NOTICE, JOB_EMAIL_TAKEN_NOTICE,
    KeycloakAddress, KeycloakClient, NoticeFuture, NoticeJobs, NoticeSender,
    PatientRegistrationGuard, PendingAccountRequest, RateLimitSettings, RealmCredential,
    SupportText, WA_RECOVERY_EMAIL_COOL_OFF, email_change_applied_at, idp_job_types, mask_email,
    record_intent, register_pending_account, sweep_email_change_once,
    wa_recovery_blocked_by_email_change, wa_recovery_cooling_off,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use valkey_support::ValkeyContainer;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-email-change-0123456789abcdef";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/pasien/users";
const SESSIONS: &str = "/admin/realms/pasien/sessions/";
const EVENTS: &str = "/admin/realms/pasien/events";
const REQUESTS: &str = "/patient/v1/email-change-requests";
const CONFIRMATIONS: &str = "/patient/v1/email-change-confirmations";
const LATEST: &str = "/patient/v1/email-change-requests/latest";
const LINK_BASE: &str = "https://ruangsehat.example/ubah-email";
/// `sid` token uji (`common::token_with_auth_time`): sesi yang menukar token.
const MY_SESSION: &str = "sesi-uji";

// ------------------------------------------------------------------------------- tiruan Keycloak

#[derive(Clone, Debug)]
struct KcUser {
    id: String,
    email: String,
    username: String,
    verified: bool,
    attrs: Vec<String>,
    enabled: bool,
    sessions: Vec<String>,
}

#[derive(Default)]
struct Kc {
    users: Mutex<Vec<KcUser>>,
    /// (time ms, userId, clientId, type)
    events: Mutex<Vec<(i64, String, String, String)>>,
    calls: Mutex<Vec<(String, String, Value)>>,
    /// PUT email berikutnya dijawab 409 (alamat keburu dipakai di Keycloak).
    conflict_next_put: Mutex<bool>,
    /// `GET users/{id}` dijawab 503 sesudah PUT email berhasil (verifikasi gagal sementara).
    user_get_fails_after_put: AtomicBool,
    put_done: AtomicBool,
    /// `GET events` dijawab 503.
    events_down: AtomicBool,
    /// PUT email menyimpan alamat ini, bukan alamat yang diminta (perubahan di luar rencana).
    put_diverts_to: Mutex<Option<String>>,
    /// `GET users/{id}/sessions` dijawab 404.
    sessions_missing: AtomicBool,
}

type S = Arc<Kc>;

impl Kc {
    fn calls(&self) -> Vec<(String, String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn count(&self, method: &str, contains: &str) -> usize {
        self.calls()
            .iter()
            .filter(|(m, p, _)| m == method && p.contains(contains))
            .count()
    }
    fn user(&self, id: &str) -> Option<KcUser> {
        self.users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
    }
    fn edit(&self, id: &str, f: impl FnOnce(&mut KcUser)) {
        let mut users = self.users.lock().unwrap();
        f(users.iter_mut().find(|u| u.id == id).unwrap());
    }
    fn add(&self, email: &str, attrs: Vec<String>) -> String {
        let id = new_id().hyphenated().to_string();
        self.users.lock().unwrap().push(KcUser {
            id: id.clone(),
            email: email.to_string(),
            username: email.to_string(),
            verified: true,
            attrs,
            enabled: true,
            sessions: Vec::new(),
        });
        id
    }
    fn login(&self, user: &str, at_ms: i64, client: &str) {
        self.events.lock().unwrap().push((
            at_ms,
            user.to_string(),
            client.to_string(),
            "LOGIN".to_string(),
        ));
    }
}

fn rep(u: &KcUser) -> Value {
    json!({"id": u.id, "username": u.username, "email": u.email, "emailVerified": u.verified,
           "enabled": u.enabled, "attributes": {"rs_intent_id": u.attrs}})
}

fn decode(q: &str) -> String {
    q.replace("%40", "@")
        .replace("%2B", "+")
        .replace("%2E", ".")
}

fn query_param(uri: &Uri, key: &str) -> Option<String> {
    uri.query()?
        .split('&')
        .find_map(|kv| kv.strip_prefix(&format!("{key}=")))
        .map(decode)
}

async fn any(
    State(f): State<S>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    if path == "/realms/pasien/protocol/openid-connect/token" {
        let form = String::from_utf8(body.to_vec()).unwrap();
        if form.contains(&format!("client_id={CLIENT}"))
            && form.contains(&format!("client_secret={SECRET}"))
        {
            return (
                StatusCode::OK,
                axum::Json(json!({"access_token": "token-akses-uji", "expires_in": 300})),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some("Bearer token-akses-uji")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let json_body: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    f.calls
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string(), json_body.clone()));
    if path == EVENTS {
        if f.events_down.load(Ordering::SeqCst) {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        let from: i64 = query_param(&uri, "dateFrom").unwrap().parse().unwrap();
        let to: i64 = query_param(&uri, "dateTo").unwrap().parse().unwrap();
        let user = query_param(&uri, "user").unwrap();
        let list: Vec<Value> = f
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, u, _, _)| *u == user && (from..=to).contains(t))
            .map(|(t, u, c, k)| {
                json!({"time": t, "type": k, "userId": u, "clientId": c,
                       "ipAddress": "203.0.113.9", "sessionId": "sesi-lain"})
            })
            .collect();
        return axum::Json(Value::Array(list)).into_response();
    }
    if let Some(sid) = path.strip_prefix(SESSIONS) {
        if method != Method::DELETE {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let mut users = f.users.lock().unwrap();
        for u in users.iter_mut() {
            if let Some(pos) = u.sessions.iter().position(|s| s == sid) {
                u.sessions.remove(pos);
                return StatusCode::NO_CONTENT.into_response();
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    let rest = path.strip_prefix(USERS).unwrap_or("!");
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    match (method.as_str(), rest, parts.as_slice()) {
        ("POST", "", _) => {
            let email = json_body["email"].as_str().unwrap().to_string();
            if f.users.lock().unwrap().iter().any(|u| u.email == email) {
                return StatusCode::CONFLICT.into_response();
            }
            let attrs: Vec<String> = json_body["attributes"]["rs_intent_id"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap().to_string()).collect())
                .unwrap_or_default();
            let id = f.add(&email, attrs);
            f.edit(&id, |u| u.verified = false);
            let mut h = HeaderMap::new();
            h.insert(
                "location",
                format!("http://127.0.0.1{USERS}/{id}").parse().unwrap(),
            );
            (StatusCode::CREATED, h).into_response()
        }
        ("GET", "", _) => {
            let users = f.users.lock().unwrap();
            let list: Vec<Value> = match (query_param(&uri, "q"), query_param(&uri, "email")) {
                (Some(q), _) => {
                    let want = q.strip_prefix("rs_intent_id:").unwrap_or("").to_string();
                    users
                        .iter()
                        .filter(|u| u.attrs.contains(&want))
                        .map(rep)
                        .collect()
                }
                (None, Some(e)) => users
                    .iter()
                    .filter(|u| u.email.eq_ignore_ascii_case(&e))
                    .map(|u| json!({"id": u.id, "email": u.email, "username": u.username}))
                    .collect(),
                _ => Vec::new(),
            };
            axum::Json(Value::Array(list)).into_response()
        }
        ("GET", _, [_])
            if f.user_get_fails_after_put.load(Ordering::SeqCst)
                && f.put_done.load(Ordering::SeqCst) =>
        {
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
        ("POST", _, [id, "logout"]) => match f.user(id) {
            Some(_) => {
                f.edit(id, |u| u.sessions.clear());
                StatusCode::NO_CONTENT.into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", _, [_, "sessions"]) if f.sessions_missing.load(Ordering::SeqCst) => {
            StatusCode::NOT_FOUND.into_response()
        }
        ("GET", _, [id]) => match f.user(id) {
            Some(u) => axum::Json(rep(&u)).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", _, [id, "credentials"]) => match f.user(id) {
            Some(_) => axum::Json(json!([])).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", _, [id, "sessions"]) => match f.user(id) {
            Some(u) => axum::Json(Value::Array(
                u.sessions
                    .iter()
                    .map(|s| json!({"id": s, "ipAddress": "203.0.113.9"}))
                    .collect(),
            ))
            .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("PUT", _, [_, "execute-actions-email"]) => StatusCode::NO_CONTENT.into_response(),
        ("PUT", _, [id]) => {
            if f.user(id).is_none() {
                return StatusCode::NOT_FOUND.into_response();
            }
            if let Some(email) = json_body["email"].as_str() {
                let mut conflict = f.conflict_next_put.lock().unwrap();
                let taken = f
                    .users
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|u| u.id != *id && u.email == email);
                if *conflict || taken {
                    *conflict = false;
                    return StatusCode::CONFLICT.into_response();
                }
                let verified = json_body["emailVerified"].as_bool().unwrap_or(false);
                let stored = f
                    .put_diverts_to
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| email.to_string());
                // registrationEmailAsUsername: username mengikuti email (SRC-1941).
                f.edit(id, |u| {
                    u.email = stored.clone();
                    u.username = stored;
                    u.verified = verified;
                });
                f.put_done.store(true, Ordering::SeqCst);
            }
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

// ------------------------------------------------------------------------------- tiruan pengirim email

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

// ------------------------------------------------------------------------------- jam uji

/// Jam sistem dengan geser yang diatur test (masa berlaku 24 jam).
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

fn worker_cfg() -> WorkerConfig {
    WorkerConfig::new(
        WorkerId::new("idp_worker").unwrap(),
        idp_job_types().unwrap(),
        10,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(1), time::Duration::seconds(5)).unwrap(),
    )
    .unwrap()
}

struct Env {
    pool: PgPool,
    relay: PgPool,
    valkey: ValkeyContainer,
    kc: S,
    worker: IdpWorker,
    worker_no_events: IdpWorker,
    notices: NoticeJobs,
    sender: Arc<FakeSender>,
    addr: SocketAddr,
    keys: TestKeys,
    clock: Arc<ShiftClock>,
}

struct Patient {
    account_id: Uuid,
    subject: String,
    email: String,
}

fn random_hex(n: usize) -> String {
    new_id()
        .simple()
        .to_string()
        .chars()
        .rev()
        .take(n)
        .collect()
}

async fn start(rate_budget: u32) -> Env {
    let pool = connect("RS_TEST_DB_APP_URL").await;
    let relay = connect("RS_TEST_DB_RELAY_URL").await;
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE (job_type LIKE 'idp\\_%' OR job_type LIKE 'identity\\_email\\_%') \
         AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let kc: S = Arc::new(Kc::default());
    let router = Router::new().fallback(any).with_state(kc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let kc_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let creds = || {
        HashMap::from([(
            IdpRealm::Pasien,
            RealmCredential {
                client_id: CLIENT.into(),
                secret: Sensitive::new(SECRET.into()),
            },
        )])
    };
    let address = || {
        format!("http://{kc_addr}")
            .parse::<KeycloakAddress>()
            .unwrap()
    };
    let admin = Arc::new(IdpUserAdmin::new(address(), Duration::from_secs(5), creds()).unwrap());
    let events = Arc::new(KeycloakClient::new(address(), Duration::from_secs(5), creds()).unwrap());
    let worker = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        Arc::clone(&admin),
        worker_cfg(),
    )
    .unwrap()
    .with_login_events(events);
    let worker_no_events = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        Arc::clone(&admin),
        worker_cfg(),
    )
    .unwrap();
    let sender = Arc::new(FakeSender::default());
    let notices = NoticeJobs::new(
        pool.clone(),
        Arc::clone(&sender) as Arc<dyn NoticeSender>,
        Arc::new(SystemClock),
    )
    .with_email_change(EmailChangeNoticeSettings {
        link_url: Some(EmailChangeLinkUrl::parse(LINK_BASE, false).unwrap()),
        support: SupportText::parse("Layanan Pelanggan 0800-000-000"),
        factor_reset_link_url: None,
    });
    let valkey = ValkeyContainer::start();
    let quota = EmailQuota::new(valkey.client(Duration::from_secs(2)));
    let settings = RateLimitSettings {
        per_source: rate_budget,
        per_prefix48: rate_budget.saturating_mul(10),
        global: 1_000_000,
        window: Duration::from_secs(3600),
    };
    let mut guard = PatientRegistrationGuard::with_settings(settings, None, Some(quota));
    guard.min_response = Duration::ZERO;
    let clock = Arc::new(ShiftClock::default());
    let files = Arc::new(common::unused_file_storage());
    let keys = TestKeys::generate();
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
            corporate_hr: common::corporate_hr(pool.clone()),
        },
    )
    .with_patient_registration_guard(guard);
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(pool.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    Env {
        pool,
        relay,
        valkey,
        kc,
        worker,
        worker_no_events,
        notices,
        sender,
        addr,
        keys,
        clock,
    }
}

fn now_ms() -> i64 {
    SystemClock.now().unix_timestamp() * 1000
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Isi respons tanpa `correlation_id`.
fn answer(r: &Resp) -> (u16, Value) {
    let mut v = r.json();
    if let Some(m) = v["metadata"].as_object_mut() {
        m.remove("correlation_id");
    }
    if let Some(o) = v.as_object_mut() {
        o.remove("correlation_id");
    }
    (r.status, v)
}

impl Env {
    /// Pasien aktif yang terikat ke pengguna Keycloak tiruan lewat niat `create_user` yang berhasil (pengikatan
    /// KEPUTUSAN-986), dengan sesi Keycloak `sesi-uji` dan satu sesi lain.
    async fn patient(&self) -> Patient {
        let email = format!("pasien-{}@example.com", random_hex(8));
        let mut tx = self.pool.begin().await.unwrap();
        let pending = register_pending_account(
            &mut tx,
            &PendingAccountRequest {
                account_type: "patient",
                realm: IdpRealm::Pasien,
                email: &email,
                full_name: Some("Pasien Sintetis"),
                purpose: IntentPurpose::PatientSelfRegistration,
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let job = self
            .claim_kind(IdpJobKind::CreateUser.job_type())
            .await
            .unwrap();
        assert_eq!(
            self.worker.handle(job).await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
        // Login pertama selesai (pembaca event); job aktivasi tidak dipakai di sini.
        sqlx::query("UPDATE app.account SET status = 'active' WHERE id = $1")
            .bind(pending.account_id)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
             last_error = 'test_cleanup' WHERE job_type = 'idp_send_activation' AND status = 'queued'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        let subject: String =
            sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
                .bind(pending.account_id)
                .fetch_one(&self.pool)
                .await
                .unwrap();
        self.kc.edit(&subject, |u| {
            u.verified = true;
            u.sessions = vec![MY_SESSION.to_string(), format!("sesi-{}", random_hex(6))];
        });
        Patient {
            account_id: pending.account_id,
            subject,
            email,
        }
    }

    fn token(&self, p: &Patient, auth_age_secs: Option<i64>) -> String {
        common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            auth_age_secs.map(|a| SystemClock.now().unix_timestamp() - a),
        )
    }

    async fn post(&self, path: &str, token: &str, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        request_json(self.addr, "POST", path, &[&auth], body).await
    }

    async fn get(&self, path: &str, token: &str) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        request(self.addr, "GET", path, &[&auth]).await
    }

    /// Pengajuan dengan kuota email dikosongkan lebih dulu (kuota 1/60 detik per akun diuji tersendiri).
    async fn submit(&self, p: &Patient, new_email: &str) -> Resp {
        self.valkey.flush_all();
        self.submit_keep_quota(p, new_email).await
    }

    async fn submit_keep_quota(&self, p: &Patient, new_email: &str) -> Resp {
        self.post(
            REQUESTS,
            &self.token(p, Some(10)),
            &json!({"new_email": new_email}),
        )
        .await
    }

    async fn queued(&self, kind: &str) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.job WHERE job_type = $1 AND status = 'queued'")
            .bind(kind)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn confirm(&self, p: &Patient, token: &str) -> Resp {
        self.post(
            CONFIRMATIONS,
            &self.token(p, None),
            &json!({"token": token}),
        )
        .await
    }

    async fn state(&self, p: &Patient) -> String {
        let r = self.get(LATEST, &self.token(p, None)).await;
        assert_eq!(r.status, 200, "{:?}", r.json());
        r.json()["data"]["state"].as_str().unwrap().to_string()
    }

    async fn claim_kind(&self, kind: &str) -> Option<ClaimedJob> {
        let types = vec![JobType::new(kind).unwrap()];
        let clock = FixedClock::new(SystemClock.now() + time::Duration::minutes(5));
        claim(
            &self.pool,
            &ClaimRequest {
                worker: &WorkerId::new("uji").unwrap(),
                job_types: &types,
                limit: 1,
                lease: time::Duration::seconds(60),
            },
            &clock,
        )
        .await
        .unwrap()
        .pop()
    }

    /// Menjalankan job tautan berikutnya lewat pekerja email; mengembalikan token dari email ke `to`.
    async fn deliver_link(&self, to: &str) -> String {
        let job = self
            .claim_kind(JOB_EMAIL_CHANGE_LINK)
            .await
            .expect("job tautan");
        assert_eq!(self.notices.handle(job).await, JobOutcome::Succeeded);
        self.sender.token_for(to)
    }

    async fn requests(&self, account: Uuid) -> Vec<(Option<String>, String)> {
        sqlx::query_as::<_, (Option<String>, String)>(
            "SELECT new_email, delivery FROM app.email_change_request WHERE account_id = $1 \
             ORDER BY created_at, id",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn confirmations(&self, account: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.email_change_confirmation WHERE account_id = $1",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn update_intent(&self, account: Uuid) -> Option<Uuid> {
        sqlx::query_scalar(
            "SELECT id FROM app.idp_provisioning_intent WHERE account_id = $1 AND operation = 'update_email' \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(account)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    async fn intent_status(&self, id: Uuid) -> (String, Option<String>) {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT s.status, e.reason_code FROM app.idp_provisioning_intent_state s \
             JOIN app.idp_provisioning_intent_status_event e ON e.idp_provisioning_intent_id = s.idp_provisioning_intent_id \
             WHERE s.idp_provisioning_intent_id = $1 ORDER BY e.version DESC LIMIT 1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn account_email(&self, account: Uuid) -> String {
        sqlx::query_scalar("SELECT email FROM app.account WHERE id = $1")
            .bind(account)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Menjalankan job `idp_update_email` berikutnya.
    async fn run_update(&self, worker: &IdpWorker) -> JobOutcome {
        let job = self
            .claim_kind(IdpJobKind::UpdateEmail.job_type())
            .await
            .expect("job idp_update_email");
        worker.handle(job).await
    }

    /// Menjalankan job `idp_update_email` berikutnya sebagai percobaan terakhir.
    async fn run_update_last_attempt(&self) -> JobOutcome {
        sqlx::query(
            "UPDATE app.job SET attempt_count = max_attempts - 1 \
             WHERE job_type = 'idp_update_email' AND status = 'queued'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        self.run_update(&self.worker).await
    }

    /// Job `kind` yang sedang berjalan dikembalikan ke antrean (pengganti `retry_or_fail` runner di test).
    async fn requeue(&self, kind: &str) {
        sqlx::query(
            "UPDATE app.job SET status = 'queued', locked_by = NULL, locked_until = NULL, run_at = now() \
             WHERE job_type = $1 AND status = 'running'",
        )
        .bind(kind)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Menjalankan job niat lanjutan `idp_end_other_sessions` berikutnya.
    async fn run_end_sessions(&self) -> JobOutcome {
        let job = self
            .claim_kind(IdpJobKind::EndOtherSessions.job_type())
            .await
            .expect("job idp_end_other_sessions");
        self.worker.handle(job).await
    }

    /// Menjalankan job email berikutnya dan, bila berhasil, menandainya `succeeded` seperti runner.
    async fn deliver(&self, kind: &str) -> JobOutcome {
        let job = self.claim_kind(kind).await.expect("job email");
        let lease = job.lease().clone();
        let out = self.notices.handle(job).await;
        if out == JobOutcome::Succeeded {
            assert_eq!(
                complete(&self.pool, &lease, &SystemClock).await.unwrap(),
                LeaseOutcome::Applied
            );
        }
        out
    }

    async fn intent_of(&self, account: Uuid, operation: &str) -> Option<Uuid> {
        sqlx::query_scalar(
            "SELECT id FROM app.idp_provisioning_intent WHERE account_id = $1 AND operation = $2 \
             ORDER BY id DESC LIMIT 1",
        )
        .bind(account)
        .bind(operation)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    /// Jumlah baris ubah email milik akun di keempat tabel (pengajuan, token, konfirmasi, pemberitahuan).
    async fn change_rows(&self, account: Uuid) -> (i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM app.email_change_request WHERE account_id = $1), \
                    (SELECT count(*) FROM app.email_change_token t JOIN app.email_change_request r \
                       ON r.id = t.request_id WHERE r.account_id = $1), \
                    (SELECT count(*) FROM app.email_change_confirmation WHERE account_id = $1), \
                    (SELECT count(*) FROM app.email_change_notice n JOIN app.email_change_confirmation c \
                       ON c.id = n.confirmation_id WHERE c.account_id = $1)",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Semua payload audit outbox (teks) sesudah titik ini dipakai untuk memeriksa ketiadaan rahasia.
    async fn outbox_text(&self) -> String {
        let all: Vec<String> = sqlx::query_scalar(
            "SELECT payload::text FROM app.audit_outbox ORDER BY occurred_at, id",
        )
        .fetch_all(&self.relay)
        .await
        .unwrap();
        all.join("\n")
    }

    async fn audit_for(&self, account: Uuid) -> Vec<Value> {
        let id = account.hyphenated().to_string();
        let all: Vec<Value> =
            sqlx::query_scalar("SELECT payload FROM app.audit_outbox ORDER BY occurred_at, id")
                .fetch_all(&self.relay)
                .await
                .unwrap();
        all.into_iter()
            .filter(|p| p["object_id"].as_str() == Some(id.as_str()))
            .collect()
    }

    async fn jobs_text(&self) -> String {
        let all: Vec<String> = sqlx::query_scalar(
            "SELECT to_jsonb(j)::text FROM app.job j \
             WHERE job_type LIKE 'idp\\_%' OR job_type LIKE 'identity\\_email\\_%'",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        all.join("\n")
    }
}

/// Pemeriksa kelengkapan event (PRD §7.2, `audit-event-coverage.toml`): setiap payload lolos `audit::check_payload`.
fn assert_email_change_events_complete<'a>(events: impl IntoIterator<Item = &'a Value>) {
    for e in events {
        assert!(audit::check_payload(e).is_empty(), "{e}");
    }
}

fn assert_no_secret(haystack: &str, secrets: &[&str]) {
    for s in secrets {
        assert!(!haystack.contains(s), "rahasia/PII bocor: {s}");
    }
}

// ------------------------------------------------------------------------------- test

// trace: US-105 AC4, AC4b, AC4d (positif ujung ke ujung) + ADR-030 amandemen: bukti LOGIN, badan PUT dua kunci,
// sesi lain diakhiri (pencabutan dicatat lebih dulu), account.email diganti, email lama diberi tahu, E-04 tanpa
// alamat/token.
#[tokio::test]
async fn email_change_round_trip_changes_keycloak_and_app_and_notifies_old_email() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("baru-{}@example.com", random_hex(8));
    assert_eq!(env.state(&p).await, "none");

    let r = env.submit(&p, &new_email.to_uppercase()).await;
    assert_eq!(r.status, 202, "{:?}", r.json());
    assert_eq!(r.json()["data"]["state"], "awaiting_confirmation");
    assert_eq!(
        env.requests(p.account_id).await,
        vec![(Some(new_email.clone()), "link".to_string())]
    );
    assert_eq!(env.state(&p).await, "awaiting_confirmation");
    // AC4b: email lama tetap berlaku sampai tautan dibuka.
    assert_eq!(env.account_email(p.account_id).await, p.email);

    let token = env.deliver_link(&new_email).await;
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, new_email);
    assert_eq!(subject, "Konfirmasi email baru akun Ruang Sehat");
    assert!(body.contains(&format!("{LINK_BASE}#t={token}")));
    // Hanya SHA-256 token yang tersimpan.
    let hash: Vec<u8> = sqlx::query_scalar(
        "SELECT t.token_hash FROM app.email_change_token t JOIN app.email_change_request r ON r.id = t.request_id \
         WHERE r.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(hash.len(), 32);

    let r = env.confirm(&p, &token).await;
    assert_eq!(r.status, 202, "{:?}", r.json());
    assert_eq!(r.json()["data"]["state"], "processing");
    assert_eq!(env.state(&p).await, "processing");
    let intent = env.update_intent(p.account_id).await.unwrap();
    let other_session = env.kc.user(&p.subject).unwrap().sessions[1].clone();

    // AC4f (keputusan pemilik 2026-12-07): sebelum PUT, email akun sekarang diberi tahu "akan diganti" dengan alamat
    // baru tersamar, tanpa tautan atau token.
    assert_eq!(
        env.deliver(JOB_EMAIL_CHANGE_PENDING_NOTICE).await,
        JobOutcome::Succeeded
    );
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, p.email);
    assert_eq!(subject, EMAIL_CHANGE_PENDING_SUBJECT);
    assert!(body.contains(&mask_email(&new_email)), "{body}");
    assert!(body.contains("0800-000-000"));
    assert!(!body.contains(&new_email) && !body.contains(&token) && !body.contains("http"));
    assert_eq!(env.kc.count("PUT", USERS), 0);

    // Bukti A4: login penuh dari aplikasi pasien sesaat sebelum pengajuan.
    env.kc
        .login(&p.subject, now_ms() - 30_000, "rs-pasien-mobile");
    assert_eq!(
        env.run_update(&env.worker).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(intent).await.0, "succeeded");
    // BLOKIR-1 a, b: email akun dan pemberitahuan email lama sudah tercatat; sesi lain baru diakhiri niat lanjutan.
    assert_eq!(env.account_email(p.account_id).await, new_email);
    assert_eq!(env.queued(JOB_EMAIL_CHANGED_NOTICE).await, 1);
    assert_eq!(env.kc.count("DELETE", SESSIONS), 0);
    let follow_up = env
        .intent_of(p.account_id, "end_other_sessions")
        .await
        .unwrap();
    assert_eq!(env.intent_status(follow_up).await.0, "pending");
    assert_eq!(
        env.run_end_sessions().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(follow_up).await.0, "succeeded");

    // Keycloak: email dan username berganti, terverifikasi, atribut tetap; sesi lain diakhiri, sesi penukar tetap.
    let u = env.kc.user(&p.subject).unwrap();
    assert_eq!(u.email, new_email);
    assert_eq!(u.username, new_email);
    assert!(u.verified && u.enabled);
    assert_eq!(u.sessions, vec![MY_SESSION.to_string()]);
    let puts: Vec<Value> = env
        .kc
        .calls()
        .into_iter()
        .filter(|(m, path, _)| m == "PUT" && path == &format!("{USERS}/{}", p.subject))
        .map(|(_, _, b)| b)
        .collect();
    assert_eq!(
        puts,
        vec![json!({"email": new_email, "emailVerified": true})]
    );
    assert_eq!(
        env.kc
            .count("DELETE", &format!("{SESSIONS}{other_session}")),
        1
    );
    assert_eq!(
        env.kc.count("DELETE", &format!("{SESSIONS}{MY_SESSION}")),
        0
    );
    let events_call = env
        .kc
        .calls()
        .into_iter()
        .find(|(_, path, _)| path.starts_with(EVENTS))
        .unwrap()
        .1;
    assert!(events_call.contains("type=LOGIN"));
    assert!(events_call.contains("client=rs-pasien-mobile"));
    assert!(events_call.contains(&format!("user={}", p.subject)));
    let revoked: Vec<(String, String)> = sqlx::query_as(
        "SELECT idp_session_id, reason_code FROM app.session_revocation WHERE account_id = $1",
    )
    .bind(p.account_id)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    assert_eq!(revoked, vec![(other_session, "email_changed".to_string())]);

    // Aplikasi: email akun berganti; status selesai.
    assert_eq!(env.account_email(p.account_id).await, new_email);
    assert_eq!(env.state(&p).await, "completed");

    // AC4d: email lama menerima pemberitahuan dengan kontak Layanan Pelanggan.
    let job = env
        .claim_kind(JOB_EMAIL_CHANGED_NOTICE)
        .await
        .expect("job pemberitahuan");
    assert_eq!(env.notices.handle(job).await, JobOutcome::Succeeded);
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, p.email);
    assert_eq!(subject, "Email akun Ruang Sehat Anda telah diganti");
    assert!(body.contains("0800-000-000"));
    assert!(!body.contains(&new_email));

    // Audit E-04 tanpa alamat, token, atau hash; job tanpa alamat atau token.
    let events = env.audit_for(p.account_id).await;
    let actions: Vec<&str> = events
        .iter()
        .filter_map(|e| e["action_name"].as_str())
        .collect();
    for a in [
        "email_change_requested",
        "email_change_confirmed",
        "email_changed",
    ] {
        assert!(actions.contains(&a), "{a}: {actions:?}");
    }
    for e in &events {
        if e["action_name"].as_str().is_some_and(|a| {
            [
                "email_change_requested",
                "email_change_confirmed",
                "email_changed",
            ]
            .contains(&a)
        }) {
            assert_eq!(e["event_code"], "e_04", "{e}");
        }
    }
    assert!(
        actions.contains(&"email_change_sessions_ended"),
        "{actions:?}"
    );
    assert_email_change_events_complete(&events);
    let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
    let secrets = [
        token.as_str(),
        hex.as_str(),
        new_email.as_str(),
        p.email.as_str(),
    ];
    assert_no_secret(&env.outbox_text().await, &secrets);
    assert_no_secret(&env.jobs_text().await, &secrets);
    common::assert_sukses("POST", "/patient/v1/email-change-requests");
    common::assert_sukses("POST", "/patient/v1/email-change-confirmations");
    common::assert_sukses("GET", "/patient/v1/email-change-requests/latest");
}

// trace: US-105 AC4a (KEPUTUSAN-195): pengajuan tanpa autentikasi ulang dalam 5 menit = 401 2008 tanpa efek;
// isian salah dan email sama = 422.
#[tokio::test]
async fn submit_requires_recent_authentication_and_a_different_valid_email() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let body = json!({"new_email": "baru-reauth@example.com"});
    for t in [
        env.token(&p, None),
        env.token(&p, Some(301)),
        env.token(&p, Some(-120)),
    ] {
        let r = env.post(REQUESTS, &t, &body).await;
        assert_eq!(r.status, 401, "{:?}", r.json());
        assert_eq!(code(&r), "2008");
    }
    assert!(env.requests(p.account_id).await.is_empty());
    let r = env.submit(&p, "bukan-email").await;
    assert_eq!((r.status, code(&r)), (422, "1001".to_string()));
    let r = env.submit(&p, &p.email.to_uppercase()).await;
    assert_eq!((r.status, code(&r)), (422, "1001".to_string()));
    assert_eq!(r.json()["metadata"]["errors"][0]["code"], "same_as_current");
    let r = env
        .post(
            REQUESTS,
            &env.token(&p, Some(5)),
            &json!({"new_email": "a@example.com", "x": 1}),
        )
        .await;
    assert_eq!(r.status, 422);
    let r = request_json(env.addr, "POST", REQUESTS, &[], &body).await;
    assert_eq!(r.status, 401);
    assert!(env.requests(p.account_id).await.is_empty());
}

// trace: US-105 AC4e, UP-73 butir 7, KEPUTUSAN-192: alamat dipakai akun lain = respons sama persis, pemegang alamat
// menerima pemberitahuan (tanpa tautan), email akun tidak berubah, dan tidak ada token yang dapat ditukar.
#[tokio::test]
async fn taken_address_answers_the_same_and_notifies_the_holder() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let holder = env.patient().await;
    let free = format!("bebas-{}@example.com", random_hex(8));
    let free_answer = answer(&env.submit(&p, &free).await);
    let taken_answer = answer(&env.submit(&p, &holder.email).await);
    assert_eq!(free_answer, taken_answer);
    // Review DBA US-105 B1 a: alamat milik akun lain tidak disimpan.
    assert_eq!(
        env.requests(p.account_id).await.last().unwrap(),
        &(None, "address_taken".to_string())
    );
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app.email_change_request WHERE new_email = $1")
            .bind(&holder.email)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(stored, 0);
    assert_eq!(env.state(&p).await, "awaiting_confirmation");
    let job = env
        .claim_kind(JOB_EMAIL_TAKEN_NOTICE)
        .await
        .expect("job pemberitahuan");
    assert_eq!(env.notices.handle(job).await, JobOutcome::Succeeded);
    let (to, subject, body) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, holder.email);
    assert_eq!(subject, "Alamat email ini sudah terdaftar di Ruang Sehat");
    assert!(!body.contains("http") && !body.contains(&p.email));
    // Pengajuan alamat bebas sudah digantikan pengajuan alamat terpakai: job tautannya tidak mengirim apa pun.
    let job = env
        .claim_kind(JOB_EMAIL_CHANGE_LINK)
        .await
        .expect("job tautan");
    let before = env.sender.sent().len();
    assert_eq!(env.notices.handle(job).await, JobOutcome::Succeeded);
    assert_eq!(env.sender.sent().len(), before);
    assert_eq!(env.account_email(p.account_id).await, p.email);
    assert_eq!(env.account_email(holder.account_id).await, holder.email);
    assert!(env.update_intent(p.account_id).await.is_none());
}

// trace: US-105 AC4c (KEPUTUSAN-187): token asing, bentuk salah, akun lain yang sedang masuk, dipakai ulang,
// digantikan, dan kedaluwarsa = 409 3130 seragam, email tidak berubah, E-04 hasil gagal tanpa token.
#[tokio::test]
async fn invalid_links_are_refused_uniformly_without_effect() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let other = env.patient().await;
    let first = format!("satu-{}@example.com", random_hex(8));
    assert_eq!(env.submit(&p, &first).await.status, 202);
    let token1 = env.deliver_link(&first).await;

    let refused = |r: &Resp| {
        assert_eq!(r.status, 409, "{:?}", r.json());
        assert_eq!(code(r), "3130");
    };
    // Token yang tidak pernah diterbitkan, bentuk salah, dan token milik akun lain yang sedang masuk.
    refused(&env.confirm(&p, &"Q".repeat(43)).await);
    refused(&env.confirm(&p, "pendek").await);
    refused(&env.confirm(&p, &format!("{}=", "A".repeat(42))).await);
    refused(&env.confirm(&other, &token1).await);
    assert_eq!(env.confirmations(p.account_id).await, 0);
    assert_eq!(env.confirmations(other.account_id).await, 0);
    let foreign_answer = answer(&env.confirm(&other, &token1).await);
    let unknown_answer = answer(&env.confirm(&other, &"Z".repeat(43)).await);
    assert_eq!(foreign_answer, unknown_answer);

    // Digantikan: pengajuan baru membatalkan tautan lama.
    let second = format!("dua-{}@example.com", random_hex(8));
    assert_eq!(env.submit(&p, &second).await.status, 202);
    let token2 = env.deliver_link(&second).await;
    refused(&env.confirm(&p, &token1).await);
    assert_eq!(env.confirmations(p.account_id).await, 0);

    // Sekali pakai.
    assert_eq!(env.confirm(&p, &token2).await.status, 202);
    refused(&env.confirm(&p, &token2).await);
    assert_eq!(env.confirmations(p.account_id).await, 1);

    // Kedaluwarsa: 24 jam sejak pengajuan menurut jam server aplikasi.
    let third = format!("tiga-{}@example.com", random_hex(8));
    assert_eq!(env.submit(&p, &third).await.status, 202);
    let token3 = env.deliver_link(&third).await;
    env.clock.offset_secs.store(24 * 3600 + 5, Ordering::SeqCst);
    refused(&env.confirm(&p, &token3).await);
    assert_eq!(env.state(&p).await, "expired");
    env.clock.offset_secs.store(0, Ordering::SeqCst);
    assert_eq!(env.confirmations(p.account_id).await, 1);
    assert_eq!(env.account_email(p.account_id).await, p.email);

    let refusals: Vec<Value> = env
        .audit_for(p.account_id)
        .await
        .into_iter()
        .chain(env.audit_for(other.account_id).await)
        .filter(|e| e["action_name"] == "email_change_confirm_refused")
        .collect();
    assert!(refusals.len() >= 6, "{}", refusals.len());
    for e in &refusals {
        assert_eq!(e["event_code"], "e_04");
    }
    assert_email_change_events_complete(&refusals);
    assert_no_secret(
        &env.outbox_text().await,
        &[&token1, &token2, &token3, &first, &second, &third],
    );
}

// trace: KEPUTUSAN-192: lebih dari batas per alamat IP = 429 1006 tanpa efek; email tautan paling banyak 1 per 60
// detik per akun pemohon (diam: respons sama, tanpa job email kedua).
#[tokio::test]
async fn submit_and_confirm_are_rate_limited_per_ip() {
    let _g = SERIAL.lock().await;
    let env = start(2).await;
    let p = env.patient().await;
    env.valkey.flush_all();
    for i in 0..2 {
        let r = env
            .submit_keep_quota(&p, &format!("laju-{i}-{}@example.com", random_hex(6)))
            .await;
        assert_eq!(r.status, 202);
    }
    assert_eq!(env.queued(JOB_EMAIL_CHANGE_LINK).await, 1);
    let r = env.submit(&p, "laju-lebih@example.com").await;
    assert_eq!((r.status, code(&r)), (429, "1006".to_string()));
    assert_eq!(env.requests(p.account_id).await.len(), 2);
    for _ in 0..2 {
        assert_eq!(env.confirm(&p, &"Q".repeat(43)).await.status, 409);
    }
    let r = env.confirm(&p, &"Q".repeat(43)).await;
    assert_eq!((r.status, code(&r)), (429, "1006".to_string()));
}

/// Pengajuan + tautan + penukaran untuk `p`; mengembalikan ID niat `update_email`.
async fn confirmed(env: &Env, p: &Patient, new_email: &str) -> Uuid {
    assert_eq!(env.submit(p, new_email).await.status, 202);
    let token = env.deliver_link(new_email).await;
    assert_eq!(env.confirm(p, &token).await.status, 202);
    env.update_intent(p.account_id).await.unwrap()
}

// trace: ADR-030 amandemen 2026-12-07 bukti A4: tanpa event LOGIN pengguna itu dari klien aplikasi pasien di jendela
// [pengajuan − 360 detik, pengajuan + 60 detik] worker menolak tanpa panggilan tulis; klien lain, pengguna lain, dan
// event di luar jendela tidak dihitung.
#[tokio::test]
async fn worker_refuses_without_a_login_event_in_the_window() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("tanpa-bukti-{}@example.com", random_hex(8));
    let intent = confirmed(&env, &p, &new_email).await;
    env.kc
        .login(&p.subject, now_ms() - 400_000, "rs-pasien-mobile");
    env.kc
        .login(&p.subject, now_ms() + 120_000, "rs-pasien-mobile");
    env.kc.login(&p.subject, now_ms(), "rs-backoffice-bff");
    let stranger = env.kc.add("orang-lain@example.com", Vec::new());
    env.kc.login(&stranger, now_ms(), "rs-pasien-mobile");
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    assert_eq!(
        env.intent_status(intent).await,
        (
            "rejected".to_string(),
            Some("login_proof_missing".to_string())
        )
    );
    assert_eq!(env.kc.count("PUT", USERS), 0);
    assert_eq!(env.kc.count("DELETE", SESSIONS), 0);
    assert_eq!(env.kc.user(&p.subject).unwrap().email, p.email);
    assert_eq!(env.account_email(p.account_id).await, p.email);
    assert_eq!(env.state(&p).await, "failed");
    let e = env
        .audit_for(p.account_id)
        .await
        .into_iter()
        .find(|e| e["action_name"] == "email_change_refused")
        .unwrap();
    assert_eq!(e["event_code"], "e_10");
}

// trace: ADR-030 amandemen (A1 tidak cukup sendiri) dan butir 3: niat `update_email` yang disisipkan tanpa
// konfirmasi penukaran ditolak tanpa panggilan Keycloak; worker tanpa klien pembaca event menunda tanpa panggilan.
#[tokio::test]
async fn worker_refuses_unconfirmed_intents_and_defers_without_event_reader() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let mut tx = env.pool.begin().await.unwrap();
    let forged = record_intent(
        &mut tx,
        &IntentRequest {
            account_id: p.account_id,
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
    env.kc.login(&p.subject, now_ms(), "rs-pasien-mobile");
    let calls_before = env.kc.calls().len();
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    assert_eq!(
        env.intent_status(forged).await,
        (
            "rejected".to_string(),
            Some("email_change_not_confirmed".to_string())
        )
    );
    assert_eq!(env.kc.calls().len(), calls_before);

    let new_email = format!("tunda-{}@example.com", random_hex(8));
    let intent = confirmed(&env, &p, &new_email).await;
    let calls_before = env.kc.calls().len();
    assert!(matches!(
        env.run_update(&env.worker_no_events).await,
        JobOutcome::Deferred(_)
    ));
    assert_eq!(env.intent_status(intent).await.0, "pending");
    assert_eq!(env.kc.calls().len(), calls_before);
    assert_eq!(env.kc.user(&p.subject).unwrap().email, p.email);
}

// trace: US-105 AC4e + KEPUTUSAN-1530 sub-butir 2: alamat keburu dipakai di antara pengajuan dan penukaran
// (pengguna Keycloak lain, atau 409 PUT) = niat `rejected` `email_taken`, email tidak berubah, status `failed`.
#[tokio::test]
async fn address_taken_in_the_race_leaves_email_unchanged() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("balapan-{}@example.com", random_hex(8));
    let intent = confirmed(&env, &p, &new_email).await;
    env.kc
        .login(&p.subject, now_ms() - 10_000, "rs-pasien-mobile");
    env.kc.add(&new_email, Vec::new());
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    assert_eq!(
        env.intent_status(intent).await,
        ("rejected".to_string(), Some("idp_email_taken".to_string()))
    );
    assert_eq!(env.kc.count("PUT", &format!("{USERS}/{}", p.subject)), 0);
    assert_eq!(env.state(&p).await, "failed");

    // 409 dari PUT (celah antara pencarian dan PUT ditutup Keycloak).
    let second = format!("balapan-dua-{}@example.com", random_hex(8));
    let intent = confirmed(&env, &p, &second).await;
    *env.kc.conflict_next_put.lock().unwrap() = true;
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    assert_eq!(
        env.intent_status(intent).await,
        ("rejected".to_string(), Some("idp_email_taken".to_string()))
    );
    assert_eq!(env.kc.user(&p.subject).unwrap().email, p.email);
    assert_eq!(env.account_email(p.account_id).await, p.email);
    assert_eq!(env.kc.count("DELETE", SESSIONS), 0);
    assert_eq!(env.state(&p).await, "failed");
}

// trace: AC4b: pengajuan baru sesudah penukaran (sebelum worker berjalan) membuat niat lama ditolak `superseded`.
#[tokio::test]
async fn worker_refuses_a_superseded_confirmation() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("lama-{}@example.com", random_hex(8));
    let intent = confirmed(&env, &p, &new_email).await;
    assert_eq!(
        env.submit(&p, &format!("pengganti-{}@example.com", random_hex(8)))
            .await
            .status,
        202
    );
    env.kc.login(&p.subject, now_ms(), "rs-pasien-mobile");
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    assert_eq!(
        env.intent_status(intent).await,
        (
            "rejected".to_string(),
            Some("email_change_superseded".to_string())
        )
    );
    assert_eq!(env.kc.count("PUT", USERS), 0);
}

/// Pasien dengan perubahan email yang sudah dikonfirmasi dan bukti LOGIN di jendela; mengembalikan ID niat.
async fn ready(env: &Env, p: &Patient, new_email: &str) -> Uuid {
    let intent = confirmed(env, p, new_email).await;
    env.kc
        .login(&p.subject, now_ms() - 10_000, "rs-pasien-mobile");
    intent
}

/// Pemberitahuan email lama terkirim ke `old` (job `identity_email_changed_notice`).
async fn assert_old_email_notified(env: &Env, old: &str) {
    assert_eq!(
        env.deliver(JOB_EMAIL_CHANGED_NOTICE).await,
        JobOutcome::Succeeded
    );
    let (to, subject, _) = env.sender.sent().last().cloned().unwrap();
    assert_eq!(to, old);
    assert_eq!(subject, EMAIL_CHANGED_SUBJECT);
}

// trace: review keamanan US-105 BLOKIR-1 c, e(1): PUT berhasil, lalu verifikasi dan percobaan berikutnya gagal
// sementara sampai percobaan habis. Percobaan terakhir didahului GET: Keycloak sudah alamat baru = hasil "email
// berganti" (bukan `failed`), email akun mengikuti Keycloak, email lama diberi tahu.
#[tokio::test]
async fn put_then_transient_failures_until_attempts_run_out_still_settle_and_notify() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("habis-{}@example.com", random_hex(8));
    let intent = ready(&env, &p, &new_email).await;
    env.kc
        .user_get_fails_after_put
        .store(true, Ordering::SeqCst);
    let out = env.run_update(&env.worker).await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert_eq!(env.kc.user(&p.subject).unwrap().email, new_email);
    assert_eq!(env.account_email(p.account_id).await, p.email);
    assert_eq!(env.queued(JOB_EMAIL_CHANGED_NOTICE).await, 0);
    assert_eq!(env.intent_status(intent).await.0, "pending");

    // Percobaan berikutnya: pembaca event mati (gagal sementara), juga pada percobaan terakhir.
    env.kc
        .user_get_fails_after_put
        .store(false, Ordering::SeqCst);
    env.kc.events_down.store(true, Ordering::SeqCst);
    env.requeue(IdpJobKind::UpdateEmail.job_type()).await;
    let out = env.run_update(&env.worker).await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    env.requeue(IdpJobKind::UpdateEmail.job_type()).await;
    assert_eq!(
        env.run_update_last_attempt().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(intent).await.0, "succeeded");
    assert_eq!(env.account_email(p.account_id).await, new_email);
    assert_eq!(env.kc.count("PUT", &format!("{USERS}/{}", p.subject)), 1);
    assert_old_email_notified(&env, &p.email).await;
    assert!(
        env.intent_of(p.account_id, "end_other_sessions")
            .await
            .is_some()
    );

    // GET pada percobaan terakhir juga gagal: ditunda tanpa hasil `failed` (tidak menghabiskan percobaan).
    let q = env.patient().await;
    let second = format!("tunda-akhir-{}@example.com", random_hex(8));
    let intent = ready(&env, &q, &second).await;
    env.kc.events_down.store(false, Ordering::SeqCst);
    env.kc.put_done.store(false, Ordering::SeqCst);
    env.kc
        .user_get_fails_after_put
        .store(true, Ordering::SeqCst);
    let out = env.run_update(&env.worker).await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    env.requeue(IdpJobKind::UpdateEmail.job_type()).await;
    assert!(matches!(
        env.run_update_last_attempt().await,
        JobOutcome::Deferred(_)
    ));
    assert_eq!(env.intent_status(intent).await.0, "pending");
    env.kc
        .user_get_fails_after_put
        .store(false, Ordering::SeqCst);
}

// trace: BLOKIR-1 e(2): GET verifikasi sesudah PUT menemukan email Keycloak berubah ke alamat di luar rencana = niat
// `failed` `email_change_lost_update` (rekonsiliasi), email akun tetap, email lama tetap diberi tahu, tanpa niat
// lanjutan.
#[tokio::test]
async fn verification_mismatch_after_put_fails_for_reconciliation_and_notifies_old_email() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("rencana-{}@example.com", random_hex(8));
    let intent = ready(&env, &p, &new_email).await;
    let elsewhere = format!("lain-{}@example.com", random_hex(8));
    *env.kc.put_diverts_to.lock().unwrap() = Some(elsewhere.clone());
    assert!(matches!(
        env.run_update(&env.worker).await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    *env.kc.put_diverts_to.lock().unwrap() = None;
    assert_eq!(
        env.intent_status(intent).await,
        (
            "failed".to_string(),
            Some("email_change_lost_update".to_string())
        )
    );
    assert_eq!(env.kc.user(&p.subject).unwrap().email, elsewhere);
    assert_eq!(env.account_email(p.account_id).await, p.email);
    assert_old_email_notified(&env, &p.email).await;
    assert!(
        env.intent_of(p.account_id, "end_other_sessions")
            .await
            .is_none()
    );
    assert_eq!(env.state(&p).await, "failed");
}

// trace: BLOKIR-1 b, e(3): daftar sesi 404 pada niat lanjutan tidak menyentuh hasil ubah email: email akun sudah
// berganti dan email lama tetap diberi tahu.
#[tokio::test]
async fn session_listing_404_does_not_cancel_the_change_or_the_old_email_notice() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let new_email = format!("sesi-hilang-{}@example.com", random_hex(8));
    let intent = ready(&env, &p, &new_email).await;
    assert_eq!(
        env.run_update(&env.worker).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(intent).await.0, "succeeded");
    env.kc.sessions_missing.store(true, Ordering::SeqCst);
    assert!(matches!(
        env.run_end_sessions().await,
        JobOutcome::FailedInTx(LeaseOutcome::Applied, _)
    ));
    env.kc.sessions_missing.store(false, Ordering::SeqCst);
    let follow_up = env
        .intent_of(p.account_id, "end_other_sessions")
        .await
        .unwrap();
    assert_eq!(
        env.intent_status(follow_up).await,
        ("rejected".to_string(), Some("idp_user_missing".to_string()))
    );
    assert_eq!(env.intent_status(intent).await.0, "succeeded");
    assert_eq!(env.account_email(p.account_id).await, new_email);
    assert_old_email_notified(&env, &p.email).await;
    assert_eq!(env.state(&p).await, "completed");
}

// trace: review keamanan US-105 catatan 1: sesi lain melebihi anggaran per percobaan; percobaan berikutnya habis, lalu
// percobaan terakhir memakai cadangan `POST users/{id}/logout` yang mengakhiri semua sesi, termasuk sesi penukar token
// (pencabutannya dicatat lebih dulu).
#[tokio::test]
async fn many_sessions_fall_back_to_logout_on_the_last_attempt() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    env.kc.edit(&p.subject, |u| {
        u.sessions = std::iter::once(MY_SESSION.to_string())
            .chain((0..25).map(|n| format!("sesi-banyak-{n:02}")))
            .collect();
    });
    let new_email = format!("banyak-sesi-{}@example.com", random_hex(8));
    ready(&env, &p, &new_email).await;
    assert_eq!(
        env.run_update(&env.worker).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    // Percobaan biasa: 10 DELETE, sisanya menunggu percobaan berikutnya.
    assert!(matches!(env.run_end_sessions().await, JobOutcome::Retry(_)));
    assert_eq!(env.kc.user(&p.subject).unwrap().sessions.len(), 16);
    assert_eq!(env.kc.count("POST", "/logout"), 0);
    // Percobaan terakhir: masih 15 sesi lain (> anggaran) = logout semua sesi.
    env.requeue(IdpJobKind::EndOtherSessions.job_type()).await;
    sqlx::query(
        "UPDATE app.job SET attempt_count = max_attempts - 1 \
         WHERE job_type = 'idp_end_other_sessions' AND status = 'queued'",
    )
    .execute(&env.pool)
    .await
    .unwrap();
    let deletes_before = env.kc.count("DELETE", SESSIONS);
    assert_eq!(
        env.run_end_sessions().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.kc.count("POST", "/logout"), 1);
    assert_eq!(env.kc.count("DELETE", SESSIONS), deletes_before);
    assert!(env.kc.user(&p.subject).unwrap().sessions.is_empty());
    let follow_up = env
        .intent_of(p.account_id, "end_other_sessions")
        .await
        .unwrap();
    assert_eq!(env.intent_status(follow_up).await.0, "succeeded");
    let revoked: Vec<String> = sqlx::query_scalar(
        "SELECT idp_session_id FROM app.session_revocation WHERE account_id = $1",
    )
    .bind(p.account_id)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    assert_eq!(revoked.len(), 26);
    assert!(revoked.contains(&MY_SESSION.to_string()));
    assert_eq!(env.account_email(p.account_id).await, new_email);
    // Token uji semua pasien memakai `sid` yang sama: pencabutan sesi penukar dibuang agar test lain tidak terkena.
    sqlx::query("DELETE FROM app.session_revocation WHERE idp_session_id = $1")
        .bind(MY_SESSION)
        .execute(&env.pool)
        .await
        .unwrap();
}

// trace: review DBA US-105 B1 b: penyapu retensi menghapus pengajuan lama beserta token, konfirmasi, dan
// pemberitahuannya, kecuali yang niatnya (atau niat lanjutannya) masih `pending`; baris pemberitahuan dihapus begitu
// jobnya selesai.
#[tokio::test]
async fn retention_sweeper_spares_pending_intents_and_clears_sent_notices() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let q = env.patient().await;
    let holder = env.patient().await;
    let new_email = format!("sapu-{}@example.com", random_hex(8));
    ready(&env, &p, &new_email).await;
    assert_eq!(
        env.run_update(&env.worker).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.change_rows(p.account_id).await, (1, 1, 1, 1));
    // Pemberitahuan belum terkirim: penyapu tidak menyentuh pengajuan baru.
    assert_eq!(
        sweep_email_change_once(&env.pool, &SystemClock)
            .await
            .unwrap(),
        0
    );
    assert_eq!(env.change_rows(p.account_id).await.3, 1);
    // Terkirim: pekerja email menghapus alamat lama.
    assert_old_email_notified(&env, &p.email).await;
    assert_eq!(env.change_rows(p.account_id).await, (1, 1, 1, 0));

    // Pengajuan `address_taken` q (tanpa konfirmasi) dan pengajuan p (niat lanjutan masih pending), 97 jam kemudian.
    assert_eq!(env.submit(&q, &holder.email).await.status, 202);
    let later = FixedClock::new(SystemClock.now() + time::Duration::hours(97));
    sweep_email_change_once(&env.pool, &later).await.unwrap();
    assert_eq!(env.change_rows(q.account_id).await, (0, 0, 0, 0));
    assert_eq!(env.change_rows(p.account_id).await, (1, 1, 1, 0));
    // Belum lewat retensi: tetap.
    let early = FixedClock::new(SystemClock.now() + time::Duration::hours(95));
    assert_eq!(
        env.run_end_sessions().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    sweep_email_change_once(&env.pool, &early).await.unwrap();
    assert_eq!(env.change_rows(p.account_id).await, (1, 1, 1, 0));
    sweep_email_change_once(&env.pool, &later).await.unwrap();
    assert_eq!(env.change_rows(p.account_id).await, (0, 0, 0, 0));
    assert_eq!(env.account_email(p.account_id).await, new_email);
}

// trace: US-105 AC4g (keputusan pemilik 2026-12-07 15:49 UTC "A"): pemulihan nomor WhatsApp lewat tautan email
// ditolak 72 jam sejak email berganti menurut jam server database; sesudahnya boleh; akun lain tidak terpengaruh.
#[tokio::test]
async fn wa_recovery_is_refused_for_72_hours_after_an_email_change() {
    let _g = SERIAL.lock().await;
    let env = start(10_000).await;
    let p = env.patient().await;
    let other = env.patient().await;
    assert!(
        !wa_recovery_blocked_by_email_change(&env.pool, p.account_id)
            .await
            .unwrap()
    );
    let new_email = format!("tenang-{}@example.com", random_hex(8));
    ready(&env, &p, &new_email).await;
    // Konfirmasi saja belum menerapkan perubahan.
    assert!(
        !wa_recovery_blocked_by_email_change(&env.pool, p.account_id)
            .await
            .unwrap()
    );
    assert_eq!(
        env.run_update(&env.worker).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        wa_recovery_blocked_by_email_change(&env.pool, p.account_id)
            .await
            .unwrap()
    );
    assert!(
        !wa_recovery_blocked_by_email_change(&env.pool, other.account_id)
            .await
            .unwrap()
    );
    // Batas: waktu penerapan dari riwayat status (jam server database); 72 jam sesudahnya boleh lagi.
    let (applied_at, db_now) = email_change_applied_at(&env.pool, p.account_id)
        .await
        .unwrap();
    let applied_at = applied_at.unwrap();
    assert!(db_now >= applied_at && db_now - applied_at < time::Duration::minutes(5));
    assert!(wa_recovery_cooling_off(
        Some(applied_at),
        applied_at + WA_RECOVERY_EMAIL_COOL_OFF - time::Duration::seconds(1)
    ));
    assert!(!wa_recovery_cooling_off(
        Some(applied_at),
        applied_at + WA_RECOVERY_EMAIL_COOL_OFF
    ));
}
