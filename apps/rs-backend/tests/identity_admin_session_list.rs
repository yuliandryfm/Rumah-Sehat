//! US-110 bagian Back Office (T1; realm `admin`, `/backoffice/v1/me/session-lists`, `/backoffice/v1/me/sessions/*`;
//! ASVS 7.5.2; KEPUTUSAN-193, -195, -205, -1737, -1740, -2000; ADR-030 amandemen 2026-12-13): perangkat dan sesi aktif
//! akun admin Ruang Sehat ujung ke ujung terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`), router lengkap proses `api` dengan token realm uji, penjaga sesi sungguhan (jalur cadangan PostgreSQL),
//! dan worker IdP terhadap tiruan Admin REST Keycloak realm `admin` yang mencatat setiap panggilan. Tanpa variabel
//! `RS_TEST_DB_*` atau Docker, test GAGAL.
//!
//! Skenario negatif: ID sesi milik admin lain (`404` `3001`, sesi admin lain tetap hidup, tanpa pencabutan dan tanpa
//! job), daftar milik admin lain (`404`), tanpa autentikasi ulang atau autentikasi lama (`401` `2008`, tanpa efek),
//! mengakhiri "Sesi ini" (`422`), tanpa token dan token realm lain (pasien, korporat) (`401`), admin tanpa sub-peran
//! (`403`), melewati batas laju (`429` `1006`, tanpa efek), token sesi yang sudah diakhiri (`401` `2001`), dan audit
//! tanpa ID sesi atau alamat IP.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod audit_support;
mod common;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request,
};
use foundation::{Clock, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, JobType, LeaseOutcome, WorkerConfig, WorkerId,
    claim,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker, KeycloakAddress, RealmCredential, idp_job_types,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-sesi-admin-0123456789abcdef";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/admin/users";
const SESSIONS: &str = "/admin/realms/admin/sessions/";
const LISTS: &str = "/backoffice/v1/me/session-lists";
const END_ONE: &str = "/backoffice/v1/me/sessions/{session_id}";
const END_OTHERS: &str = "/backoffice/v1/me/sessions/end-others";
const ME: &str = "/backoffice/v1/me";
const MY_SESSION: &str = "sesi-admin-ini";
const IP_OTHER: &str = "198.51.100.47";
// Alamat IP khusus test ini: outbox audit dipakai bersama test lain (pemeriksaan kebocoran).
const IP_MINE: &str = "192.0.2.147";

// ------------------------------------------------------------------------------- tiruan Keycloak realm admin

#[derive(Clone, Debug)]
struct KcSess {
    id: String,
    ip: String,
}

#[derive(Default)]
struct Kc {
    users: Mutex<HashMap<String, Vec<KcSess>>>,
    calls: Mutex<Vec<(String, String)>>,
}

type S = Arc<Kc>;

impl Kc {
    fn count(&self, method: &str, contains: &str) -> usize {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m == method && p.contains(contains))
            .count()
    }
    fn sessions(&self, user: &str) -> Vec<String> {
        self.users.lock().unwrap()[user]
            .iter()
            .map(|s| s.id.clone())
            .collect()
    }
    fn add_session(&self, user: &str, id: &str, ip: &str) {
        self.users
            .lock()
            .unwrap()
            .entry(user.to_string())
            .or_default()
            .push(KcSess {
                id: id.to_string(),
                ip: ip.to_string(),
            });
    }
}

async fn any(
    State(f): State<S>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    if path == "/realms/admin/protocol/openid-connect/token" {
        let form = String::from_utf8(body.to_vec()).unwrap();
        if form.contains(&format!("client_id={CLIENT}"))
            && form.contains(&format!("client_secret={SECRET}"))
        {
            return (
                StatusCode::OK,
                axum::Json(json!({"access_token": "token-akses-admin-uji", "expires_in": 300})),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-admin-uji")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    f.calls
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string()));
    if let Some(sid) = path.strip_prefix(SESSIONS) {
        if method != Method::DELETE {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        let mut users = f.users.lock().unwrap();
        for sessions in users.values_mut() {
            if let Some(pos) = sessions.iter().position(|s| s.id == sid) {
                sessions.remove(pos);
                return StatusCode::NO_CONTENT.into_response();
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    let rest = path.strip_prefix(USERS).unwrap_or("!");
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    match (method.as_str(), parts.as_slice()) {
        ("GET", [id, "sessions"]) => match f.users.lock().unwrap().get(*id) {
            Some(list) => axum::Json(Value::Array(
                list.iter()
                    .enumerate()
                    .map(|(n, s)| {
                        json!({"id": s.id, "username": "admin@example.com", "userId": id,
                               "ipAddress": s.ip, "start": 1_765_000_000_000_i64 + n as i64,
                               "lastAccess": 1_765_000_600_000_i64 + n as i64, "rememberMe": false,
                               "clients": {"c-uuid": "rs-backoffice-bff"}})
                    })
                    .collect(),
            ))
            .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        _ => StatusCode::NOT_FOUND.into_response(),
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
    kc: S,
    worker: IdpWorker,
    addr: SocketAddr,
    keys: TestKeys,
    /// Jam DB (`now()::text`) sesudah pembersihan job di `start`: batas bawah `created_at` baris outbox dan job
    /// milik test ini. DB efemeral dipakai bersama semua suite (dan run ulang), jadi pemeriksaan outbox dan
    /// hitungan job tidak boleh global (TD-2161). Semua transaksi test dimulai sesudah titik ini, dan
    /// `created_at` keduanya `DEFAULT now()` (awal transaksi), jadi setiap baris yang dibuat test ini tercakup.
    since: String,
}

struct Admin {
    account_id: Uuid,
    subject: String,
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

async fn start() -> Env {
    let pool = connect("RS_TEST_DB_APP_URL").await;
    let relay = connect("RS_TEST_DB_RELAY_URL").await;
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let since: String = sqlx::query_scalar("SELECT now()::text")
        .fetch_one(&pool)
        .await
        .unwrap();
    let kc: S = Arc::new(Kc::default());
    let router = Router::new().fallback(any).with_state(kc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let kc_addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let creds = HashMap::from([(
        IdpRealm::Admin,
        RealmCredential {
            client_id: CLIENT.into(),
            secret: Sensitive::new(SECRET.into()),
        },
    )]);
    let address = format!("http://{kc_addr}")
        .parse::<KeycloakAddress>()
        .unwrap();
    let admin = Arc::new(IdpUserAdmin::new(address, Duration::from_secs(5), creds).unwrap());
    let directory = common::account_directory(pool.clone());
    let worker = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        Arc::clone(&admin),
        worker_cfg(),
    )
    .unwrap()
    .with_revocations(Arc::clone(&directory));
    let files = Arc::new(common::unused_file_storage());
    let keys = TestKeys::generate();
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: pool.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(pool.clone()),
        },
    )
    .with_session_revocations(Arc::clone(&directory));
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    Env {
        pool,
        relay,
        kc,
        worker,
        addr,
        keys,
        since,
    }
}

/// ID sesi Keycloak tiruan yang unik per run. Pencabutan (`app.session_revocation`) dikunci per ID sesi saja,
/// seperti ID sesi Keycloak sungguhan yang unik global; literal tetap membuat run ulang di DB yang sama melihat
/// pencabutan run sebelumnya (sesi hilang dari daftar, `revoked` benar tanpa aksi) (TD-2161).
fn unique_sid(tag: &str) -> String {
    format!("{tag}-{}", random_hex(8))
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl Env {
    /// Admin Ruang Sehat aktif bersub-peran `roles` dengan semua aplikasi Back Office, beserta pengguna Keycloak
    /// tiruan: sesi `MY_SESSION` (pemanggil) dan `others` sesi lain.
    async fn admin(&self, roles: &[&str], others: &[&str]) -> Admin {
        let id = new_id();
        let subject = new_id().hyphenated().to_string();
        let email = format!("admin-sesi-{}@example.com", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&subject)
        .bind(&email)
        .execute(&self.pool)
        .await
        .unwrap();
        for r in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) \
                 INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r \
                 CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), \
                 ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(*r)
            .execute(&self.pool)
            .await
            .unwrap();
        }
        self.kc.add_session(&subject, MY_SESSION, IP_MINE);
        for o in others {
            self.kc.add_session(&subject, o, IP_OTHER);
        }
        Admin {
            account_id: id,
            subject,
        }
    }

    /// Token realm `admin` dengan `sid` dan umur autentikasi tertentu (`None` = tanpa `auth_time`).
    fn token_sid(&self, a: &Admin, sid: &str, auth_age_secs: Option<i64>) -> String {
        let now = SystemClock.now().unix_timestamp();
        let mut claims = json!({
            "iss": ADMIN_ISS, "aud": ADMIN_AUD, "sub": a.subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-backoffice-bff", "iat": now - 5, "exp": now + 300,
        });
        if let Some(age) = auth_age_secs {
            claims["auth_time"] = json!(now - age);
        }
        self.keys.admin.sign(&claims).unwrap()
    }

    fn token(&self, a: &Admin, auth_age_secs: Option<i64>) -> String {
        self.token_sid(a, MY_SESSION, auth_age_secs)
    }

    async fn call(&self, method: &str, path: &str, token: &str) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        request(self.addr, method, path, &[&auth]).await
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

    async fn run(&self, kind: IdpJobKind) {
        let job = self
            .claim_kind(kind.job_type())
            .await
            .unwrap_or_else(|| panic!("job {}", kind.job_type()));
        assert_eq!(
            self.worker.handle(job).await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
    }

    /// Job antre jenis `kind` yang dibuat sejak `start` test ini (semua akun test ini, bukan suite lain).
    async fn queued(&self, kind: IdpJobKind) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.job WHERE job_type = $1 AND status = 'queued' \
             AND created_at >= $2::timestamptz",
        )
        .bind(kind.job_type())
        .bind(&self.since)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn cleanup_jobs(&self, kind: &str) {
        sqlx::query(
            "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
             last_error = 'test_cleanup' WHERE job_type = $1 AND status = 'queued'",
        )
        .bind(kind)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Daftar sesi siap untuk admin `a` (minta, jalankan worker, baca). Mengembalikan ID daftar dan isinya.
    async fn ready_list(&self, a: &Admin) -> (String, Value) {
        let token = self.token(a, None);
        let r = self.call("POST", LISTS, &token).await;
        assert_eq!(r.status, 202, "{}", r.body);
        let id = r.json()["data"]["session_list_id"]
            .as_str()
            .unwrap()
            .to_string();
        self.run(IdpJobKind::ListSessions).await;
        let r = self.call("GET", &format!("{LISTS}/{id}"), &token).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["data"]["state"], "ready", "{}", r.body);
        (id, r.json()["data"].clone())
    }

    async fn revoked(&self, sid: &str) -> bool {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM app.session_revocation WHERE idp_session_id = $1 \
             AND reason_code = 'user_revoke' AND expires_at > now() + interval '30 days')",
        )
        .bind(sid)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn revocation_count(&self, a: &Admin) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.session_revocation WHERE account_id = $1")
            .bind(a.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn session_requests(&self, a: &Admin) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.idp_session_request WHERE account_id = $1")
            .bind(a.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Semua payload outbox yang dibuat sejak `start` test ini, apa pun akunnya: pemeriksaan ketiadaan rahasia
    /// mencakup setiap baris yang dihasilkan test ini, tanpa baris suite lain atau run sebelumnya (TD-2161).
    async fn outbox(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE created_at >= $1::timestamptz \
             ORDER BY occurred_at, id",
        )
        .bind(&self.since)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn end_path(sid: &str) -> String {
    format!("/backoffice/v1/me/sessions/{sid}")
}

// trace: US-110 AC1, AC2, AC3, AC6 (sisi API), AC7, AC8 bagian Back Office (KEPUTUSAN-193, -205, -1737, -1740)
#[tokio::test]
async fn admin_lists_and_ends_own_sessions() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (sb, sc, sd) = (
        unique_sid("sesi-adm-b"),
        unique_sid("sesi-adm-c"),
        unique_sid("sesi-adm-d"),
    );
    let a = env
        .admin(&["verifier", "finance"], &[sb.as_str(), sc.as_str()])
        .await;
    let me = env.token(&a, None);

    // AC1: minta daftar (202 pending), klik ulang memakai daftar yang sama, lalu siap.
    let r = env.call("POST", LISTS, &me).await;
    common::assert_envelope("POST", LISTS, &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/me/session-lists");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["state"], "pending");
    let id = r.json()["data"]["session_list_id"]
        .as_str()
        .unwrap()
        .to_string();
    let again = env.call("POST", LISTS, &me).await;
    assert_eq!(again.json()["data"]["session_list_id"], id.as_str());
    assert_eq!(env.queued(IdpJobKind::ListSessions).await, 1);
    let path = format!("{LISTS}/{id}");
    assert_eq!(
        env.call("GET", &path, &me).await.json()["data"]["state"],
        "pending"
    );
    env.run(IdpJobKind::ListSessions).await;
    // Worker memanggil Admin REST realm admin, bukan realm lain.
    assert_eq!(
        env.kc
            .count("GET", &format!("{USERS}/{}/sessions", a.subject)),
        1
    );
    let r = env.call("GET", &path, &me).await;
    common::assert_envelope(
        "GET",
        "/backoffice/v1/me/session-lists/{session_list_id}",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/me/session-lists/{session_list_id}");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let data = r.json()["data"].clone();
    assert_eq!(data["state"], "ready");
    let sessions = data["sessions"].as_array().unwrap();
    // AC7: sesi paralel tampil semua.
    assert_eq!(sessions.len(), 3, "{data}");
    let current: Vec<&Value> = sessions
        .iter()
        .filter(|s| s["is_current"] == true)
        .collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["session_id"], MY_SESSION);
    for s in sessions {
        assert_eq!(s["app"], "backoffice");
        assert!(s["ip_address"].is_string());
        assert!(s["started_at"].as_str().unwrap().ends_with('Z'));
        assert!(s["last_active_at"].is_string());
    }

    // Sebelum diakhiri, token sesi-adm-b berlaku untuk Back Office.
    let b_token = env.token_sid(&a, &sb, None);
    assert_eq!(env.call("GET", ME, &b_token).await.status, 200);

    // AC2: akhiri sesi-adm-b dengan autentikasi ulang baru.
    let fresh = env.token(&a, Some(30));
    let r = env.call("DELETE", &end_path(&sb), &fresh).await;
    common::assert_envelope("DELETE", END_ONE, &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("DELETE", "/backoffice/v1/me/sessions/{session_id}");
    assert_eq!(r.json()["data"]["ended_sessions"], 1);
    // Seketika: permintaan berikutnya dengan token sesi itu ditolak 401 2001 (BFF lalu mengakhiri sesi web, AC6).
    let r = env.call("GET", ME, &b_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    assert!(env.revoked(&sb).await);
    let ids: Vec<String> = env.call("GET", &path, &me).await.json()["data"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_string())
        .collect();
    assert!(!ids.contains(&sb), "{ids:?}");
    // Worker: periksa kepemilikan di Keycloak realm admin lalu DELETE.
    env.run(IdpJobKind::EndSession).await;
    assert_eq!(env.kc.count("DELETE", &format!("{SESSIONS}{sb}")), 1);
    assert!(!env.kc.sessions(&a.subject).contains(&sb));

    // AC3: akhiri semua sesi lain; sesi-adm-d muncul sesudah daftar dibuat (tetap diakhiri worker).
    env.kc.add_session(&a.subject, &sd, IP_OTHER);
    let r = env.call("POST", END_OTHERS, &fresh).await;
    common::assert_envelope("POST", END_OTHERS, &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/me/sessions/end-others");
    assert_eq!(r.json()["data"]["ended_sessions"], 1);
    let c_token = env.token_sid(&a, &sc, None);
    let r = env.call("GET", ME, &c_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));
    assert_eq!(
        env.call("GET", ME, &me).await.status,
        200,
        "Sesi ini tetap berjalan"
    );
    env.run(IdpJobKind::EndOtherSessions).await;
    assert_eq!(env.kc.sessions(&a.subject), vec![MY_SESSION.to_string()]);
    assert_eq!(env.kc.count("DELETE", MY_SESSION), 0);
    assert!(env.revoked(&sd).await);
    let d_token = env.token_sid(&a, &sd, None);
    let r = env.call("GET", ME, &d_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));
    assert_eq!(env.call("GET", ME, &me).await.status, 200);

    // AC8: E-03 per sesi yang diakhiri dari daftar (sesi-adm-b, sesi-adm-c): aktor admin beserta sub-perannya,
    // sumber backoffice, tanpa ID sesi, alamat IP, atau token.
    let id = a.account_id.hyphenated().to_string();
    let stored = env.outbox().await;
    let ended: Vec<&Value> = stored
        .iter()
        .filter(|e| {
            e["object_id"].as_str() == Some(id.as_str())
                && e["event_code"].as_str() == Some("e_03")
                && e["action_name"].as_str() == Some("session_ended_from_list")
        })
        .collect();
    assert_eq!(ended.len(), 2, "{ended:?}");
    for e in ended {
        audit_support::assert_event_complete(e, "e_03");
        assert_eq!(e["actor_account_type"], "rs_admin", "{e}");
        assert_eq!(e["actor_account_id"], id.as_str(), "{e}");
        let mut roles: Vec<&str> = e["actor_roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        roles.sort_unstable();
        assert_eq!(roles, ["finance", "verifier"], "{e}");
        assert_eq!(e["source_component"], "backoffice", "{e}");
    }
    let text = stored
        .iter()
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    // ID sesi lengkap run ini dan awalannya: awalan tetap menangkap ID sesi yang terpotong.
    assert!(
        !stored.is_empty(),
        "outbox test ini kosong: pemeriksaan rahasia tidak bermakna"
    );
    for secret in [
        sb.as_str(),
        sc.as_str(),
        sd.as_str(),
        "sesi-adm-b",
        "sesi-adm-c",
        "sesi-adm-d",
        MY_SESSION,
        IP_OTHER,
        IP_MINE,
        "token-akses-admin-uji",
    ] {
        assert!(!text.contains(secret), "audit memuat {secret}");
    }
}

// trace: US-110 AC2, AC4, AC5 (KU-03) bagian Back Office, ASVS 7.5.2 (autentikasi ulang), ADR-012 (realm dan peran)
#[tokio::test]
async fn foreign_stale_current_and_wrong_realm_requests_are_refused() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let a1 = env.admin(&["customer_service"], &["sesi-a1-lain"]).await;
    let a2 = env.admin(&["super_admin"], &["sesi-a2"]).await;
    let (a2_list, _) = env.ready_list(&a2).await;
    let (a1_list, _) = env.ready_list(&a1).await;
    let fresh = env.token(&a1, Some(30));
    let a2_token = env.token_sid(&a2, "sesi-a2", None);

    // AC5: ID sesi milik admin lain = 404 3001, tanpa pencabutan, tanpa job, sesi admin lain tetap hidup.
    let r = env.call("DELETE", &end_path("sesi-a2"), &fresh).await;
    common::assert_envelope("DELETE", END_ONE, &r);
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    common::assert_gagal("DELETE", "/backoffice/v1/me/sessions/{session_id}");
    assert!(!env.revoked("sesi-a2").await);
    assert_eq!(env.queued(IdpJobKind::EndSession).await, 0);
    assert_eq!(env.call("GET", ME, &a2_token).await.status, 200);
    for sid in ["sesi-tidak-ada", "x.y"] {
        let r = env.call("DELETE", &end_path(sid), &fresh).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{sid}");
    }
    // Daftar milik admin lain dan ID daftar tidak sah = 404 3001.
    let r = env
        .call("GET", &format!("{LISTS}/{a2_list}"), &env.token(&a1, None))
        .await;
    common::assert_envelope(
        "GET",
        "/backoffice/v1/me/session-lists/{session_list_id}",
        &r,
    );
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    common::assert_gagal("GET", "/backoffice/v1/me/session-lists/{session_list_id}");
    let r = env
        .call("GET", &format!("{LISTS}/bukan-uuid"), &env.token(&a1, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    // AC2: tanpa autentikasi ulang, atau autentikasi lebih dari 5 menit lalu = 401 2008 tanpa efek.
    for token in [env.token(&a1, None), env.token(&a1, Some(301))] {
        let r = env.call("DELETE", &end_path("sesi-a1-lain"), &token).await;
        assert_eq!((r.status, rc(&r).as_str()), (401, "2008"), "{}", r.body);
        let r = env.call("POST", END_OTHERS, &token).await;
        common::assert_envelope("POST", END_OTHERS, &r);
        assert_eq!((r.status, rc(&r).as_str()), (401, "2008"));
        common::assert_gagal("POST", "/backoffice/v1/me/sessions/end-others");
    }
    assert!(!env.revoked("sesi-a1-lain").await);
    assert_eq!(env.queued(IdpJobKind::EndSession).await, 0);
    assert_eq!(env.queued(IdpJobKind::EndOtherSessions).await, 0);

    // AC4: "Sesi ini" tidak diakhiri lewat endpoint ini (422, pakai keluar).
    let r = env.call("DELETE", &end_path(MY_SESSION), &fresh).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(r.json()["metadata"]["errors"][0]["code"], "current_session");
    assert!(!env.revoked(MY_SESSION).await);

    // Tanpa token, token realm pasien, dan token realm korporat = 401 tanpa efek di keempat endpoint.
    let now = SystemClock.now().unix_timestamp();
    let pasien = env
        .keys
        .pasien
        .sign(&json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": a1.subject, "typ": "Bearer", "sid": MY_SESSION,
            "azp": "rs-pasien-mobile", "iat": now - 5, "exp": now + 300, "auth_time": now - 5,
            "amr": ["pwd", "wa_otp"],
        }))
        .unwrap();
    let korporat = common::token_with_auth_time(
        &env.keys.korporat,
        KORPORAT_ISS,
        KORPORAT_AUD,
        &a1.subject,
        Some(now - 5),
    );
    let endpoints = [
        ("POST", LISTS.to_string()),
        ("GET", format!("{LISTS}/{a1_list}")),
        ("DELETE", end_path("sesi-a1-lain")),
        ("POST", END_OTHERS.to_string()),
    ];
    let before = env.session_requests(&a1).await;
    for (m, path) in &endpoints {
        let r = request(env.addr, m, path, &[]).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (401, "2001"),
            "tanpa token {m} {path}"
        );
        for (why, tok) in [("pasien", &pasien), ("korporat", &korporat)] {
            let r = env.call(m, path, tok).await;
            assert_eq!(r.status, 401, "{why} {m} {path}: {}", r.body);
        }
    }
    assert_eq!(env.session_requests(&a1).await, before);
    assert!(!env.revoked("sesi-a1-lain").await);
    // Endpoint pasien juga menolak token admin (kanal tidak tertukar).
    let r = env
        .call(
            "POST",
            "/patient/v1/session-lists",
            &env.token(&a1, Some(30)),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(env.session_requests(&a1).await, before);

    // Admin tanpa sub-peran: 403 di keempat endpoint, tanpa efek.
    let bare = env.admin(&[], &["sesi-polos-lain"]).await;
    let bare_token = env.token(&bare, Some(30));
    for (m, path) in [
        ("POST", LISTS.to_string()),
        ("GET", format!("{LISTS}/{a1_list}")),
        ("DELETE", end_path("sesi-polos-lain")),
        ("POST", END_OTHERS.to_string()),
    ] {
        let r = env.call(m, &path, &bare_token).await;
        assert_eq!(r.status, 403, "{m} {path}: {}", r.body);
    }
    assert_eq!(env.session_requests(&bare).await, 0);
    assert_eq!(env.revocation_count(&bare).await, 0);
}

// trace: US-110 AC1-AC3 bagian Back Office (TD-699, KEPUTUSAN-2000: batas laju per akun `429` `1006`, diperiksa sebelum
// autentikasi ulang dan kepemilikan, tanpa efek; akun lain tidak terpengaruh; membaca daftar tidak dibatasi)
#[tokio::test]
async fn admin_session_actions_are_rate_limited_per_account() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let budget = rs_backend::modules::identity::api::SESSION_ACTION_BUDGET.per_source;
    let a = env.admin(&["content"], &["sesi-laju-adm"]).await;
    let b_sid = unique_sid("sesi-laju-adm-b");
    let b = env.admin(&["auditor"], &[b_sid.as_str()]).await;
    let me = env.token(&a, None);

    let mut list_id = String::new();
    for i in 0..budget {
        let r = env.call("POST", LISTS, &me).await;
        assert_eq!(r.status, 202, "{i}: {}", r.body);
        list_id = r.json()["data"]["session_list_id"]
            .as_str()
            .unwrap()
            .to_string();
    }
    let r = env.call("POST", LISTS, &me).await;
    common::assert_envelope("POST", LISTS, &r);
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    common::assert_gagal("POST", "/backoffice/v1/me/session-lists");
    assert_eq!(env.session_requests(&a).await, 1, "penolakan tanpa efek");
    assert_eq!(
        env.call("GET", &format!("{LISTS}/{list_id}"), &me)
            .await
            .status,
        200
    );
    assert_eq!(
        env.call("POST", LISTS, &env.token(&b, None)).await.status,
        202
    );

    // Mengakhiri: anggaran dihitung sebelum autentikasi ulang dan kepemilikan (penebakan ID sesi ikut terbatas).
    let stale = env.token(&a, None);
    for i in 0..budget {
        let r = env.call("DELETE", &end_path("sesi-tebakan"), &stale).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (401, "2008"),
            "{i}: {}",
            r.body
        );
    }
    let fresh = env.token(&a, Some(30));
    let r = env.call("DELETE", &end_path("sesi-laju-adm"), &fresh).await;
    common::assert_envelope("DELETE", END_ONE, &r);
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    let r = env.call("POST", END_OTHERS, &fresh).await;
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    assert!(!env.revoked("sesi-laju-adm").await);
    assert_eq!(env.revocation_count(&a).await, 0);
    assert_eq!(env.session_requests(&a).await, 1, "tanpa niat pengakhiran");
    // Akun lain tetap dapat mengakhiri sesinya (anggaran terpisah); kedua daftar disiapkan worker dulu.
    env.run(IdpJobKind::ListSessions).await;
    env.run(IdpJobKind::ListSessions).await;
    let r = env
        .call("DELETE", &end_path(&b_sid), &env.token(&b, Some(30)))
        .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(env.revoked(&b_sid).await);
    env.cleanup_jobs(IdpJobKind::EndSession.job_type()).await;
}
