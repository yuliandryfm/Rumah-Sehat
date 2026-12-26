//! US-110 bagian pasien (T1; realm `pasien`, `/patient/v1`; UP-78 a, ASVS 7.5.2; KEPUTUSAN-193, -195, -205; ADR-030
//! amandemen 2026-12-13): perangkat dan sesi aktif ujung ke ujung terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`), router lengkap proses `api` dengan token realm uji, penjaga sesi
//! sungguhan (jalur cadangan PostgreSQL, Valkey tidak terjangkau), dan worker IdP terhadap tiruan Admin REST Keycloak
//! realm `pasien` yang mencatat setiap panggilan. Tanpa variabel `RS_TEST_DB_*` atau Docker, test GAGAL.
//!
//! Skenario negatif: ID sesi akun lain dan ID sesi yang tidak pernah terdaftar (`404` `3001`, sesi akun lain tetap
//! hidup, tanpa pencabutan dan tanpa job), daftar milik akun lain (`404`), tanpa autentikasi ulang atau autentikasi
//! lama (`401` `2008`, tanpa efek), mengakhiri "Sesi ini" (`422`), token realm lain (`401`), token sesi yang sudah
//! diakhiri (`401` `2001`), worker menolak `end_session` untuk sesi yang tidak ada di daftar Keycloak pengguna itu
//! (nol `DELETE`), dan audit/log tanpa ID sesi atau alamat IP. Pengawas umur potret (TD-700): entri lebih dari 30 menit
//! memicu security log `idp_session_list_stale` tanpa data pribadi.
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
use common::{KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use observability::LogLevel;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, JobType, LeaseOutcome, WorkerConfig, WorkerId,
    claim,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker, IntentActor, IntentPurpose, IntentRequest,
    KeycloakAddress, PendingAccountRequest, RealmCredential, SESSION_LIST_STALE_ALERT_SECONDS,
    SessionListAge, check_session_list_age, idp_job_types, record_intent, register_pending_account,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-sesi-aktif-0123456789abcdef";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/pasien/users";
const SESSIONS: &str = "/admin/realms/pasien/sessions/";
const LISTS: &str = "/patient/v1/session-lists";
const END_OTHERS: &str = "/patient/v1/sessions/end-others";
/// `sid` token uji bawaan (`common::token_with_auth_time`).
const MY_SESSION: &str = "sesi-uji";
const IP_OTHER: &str = "198.51.100.23";
// Alamat IP sesi milik sendiri, unik di seluruh test: outbox audit dipakai bersama test lain yang sah
// mencatat IP sumber 203.0.113.9 (ADR-010 butir 6), jadi pemeriksaan kebocoran memakai alamat khusus.
const IP_MINE: &str = "192.0.2.211";

// ------------------------------------------------------------------------------- tiruan Keycloak

#[derive(Clone, Debug)]
struct KcSess {
    id: String,
    ip: String,
    client: String,
}

#[derive(Default)]
struct Kc {
    /// userId → sesi.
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
                client: "rs-pasien-mobile".to_string(),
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
    f.calls
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string()));
    if let Some(sid) = path.strip_prefix(SESSIONS) {
        if method != Method::DELETE {
            return StatusCode::METHOD_NOT_ALLOWED.into_response();
        }
        // Keycloak `deleteSession` tidak memeriksa pemilik (SRC-1940): sesi siapa pun dihapus.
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
                        json!({"id": s.id, "username": "pasien@example.com", "userId": id,
                               "ipAddress": s.ip, "start": 1_765_000_000_000_i64 + n as i64,
                               "lastAccess": 1_765_000_600_000_i64 + n as i64, "rememberMe": false,
                               "clients": {"c-uuid": s.client}})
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

struct Patient {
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
        IdpRealm::Pasien,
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
    /// Pasien aktif dengan pengguna Keycloak tiruan: sesi `sesi-uji` (pemanggil) dan `others` sesi lain.
    async fn patient(&self, others: &[&str]) -> Patient {
        let email = format!("pasien-sesi-{}@example.com", random_hex(8));
        let subject = new_id().hyphenated().to_string();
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
        sqlx::query("UPDATE app.account SET status = 'active', idp_subject = $2 WHERE id = $1")
            .bind(pending.account_id)
            .bind(&subject)
            .execute(&self.pool)
            .await
            .unwrap();
        self.cleanup_jobs("idp_create_user").await;
        self.kc.add_session(&subject, MY_SESSION, IP_MINE);
        for o in others {
            self.kc.add_session(&subject, o, IP_OTHER);
        }
        Patient {
            account_id: pending.account_id,
            subject,
        }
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

    /// Token realm `pasien` dengan `sid` dan umur autentikasi tertentu (`None` = tanpa `auth_time`).
    fn token_sid(&self, p: &Patient, sid: &str, auth_age_secs: Option<i64>) -> String {
        let now = SystemClock.now().unix_timestamp();
        let mut claims = json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": p.subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-pasien-mobile", "iat": now - 5, "exp": now + 300,
            // Realm `pasien` wajib bukti faktor kedua di `amr` (TD-454).
            "amr": ["pwd", "wa_otp"],
        });
        if let Some(a) = auth_age_secs {
            claims["auth_time"] = json!(now - a);
        }
        self.keys.pasien.sign(&claims).unwrap()
    }

    fn token(&self, p: &Patient, auth_age_secs: Option<i64>) -> String {
        self.token_sid(p, MY_SESSION, auth_age_secs)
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

    /// Daftar sesi siap untuk pasien `p` (minta, jalankan worker, baca). Mengembalikan ID daftar dan isinya.
    async fn ready_list(&self, p: &Patient) -> (String, Value) {
        let token = self.token(p, None);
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

    async fn outbox_text(&self) -> String {
        let all = self.outbox().await;
        assert!(
            !all.is_empty(),
            "outbox test ini kosong: pemeriksaan rahasia tidak bermakna"
        );
        all.iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn ended_events(&self, account: Uuid) -> usize {
        let id = account.hyphenated().to_string();
        let all = self.outbox().await;
        all.iter()
            .filter(|p| {
                p["object_id"].as_str() == Some(id.as_str())
                    && p.to_string().contains("session_ended_from_list")
                    && p.to_string().contains("\"success\"")
            })
            .count()
    }
}

// trace: US-110 AC1, AC2, AC3, AC7, AC8 (KEPUTUSAN-193, -205; ADR-030 amandemen 2026-12-13)
#[tokio::test]
async fn patient_lists_and_ends_sessions() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (b, c, d) = (
        unique_sid("sesi-b"),
        unique_sid("sesi-c"),
        unique_sid("sesi-d"),
    );
    let p = env.patient(&[b.as_str(), c.as_str()]).await;
    let me = env.token(&p, None);

    // AC1: minta daftar (202 pending), baca sebelum worker (pending), lalu siap.
    let r = env.call("POST", LISTS, &me).await;
    common::assert_envelope("POST", LISTS, &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/session-lists");
    assert_eq!(r.json()["data"]["state"], "pending");
    let id = r.json()["data"]["session_list_id"]
        .as_str()
        .unwrap()
        .to_string();
    // Klik ulang saat daftar masih dibuat: daftar yang sama, tanpa job tambahan.
    let again = env.call("POST", LISTS, &me).await;
    assert_eq!(again.json()["data"]["session_list_id"], id.as_str());
    assert_eq!(env.queued(IdpJobKind::ListSessions).await, 1);
    let path = format!("{LISTS}/{id}");
    let r = env.call("GET", &path, &me).await;
    assert_eq!(r.json()["data"]["state"], "pending", "{}", r.body);
    env.run(IdpJobKind::ListSessions).await;
    let r = env.call("GET", &path, &me).await;
    common::assert_envelope("GET", "/patient/v1/session-lists/{session_list_id}", &r);
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/session-lists/{session_list_id}");
    let data = r.json()["data"].clone();
    assert_eq!(data["state"], "ready");
    let sessions = data["sessions"].as_array().unwrap();
    // AC7: sesi paralel tetap tampil semua.
    assert_eq!(sessions.len(), 3, "{data}");
    let current: Vec<&Value> = sessions
        .iter()
        .filter(|s| s["is_current"] == true)
        .collect();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0]["session_id"], MY_SESSION);
    for s in sessions {
        assert_eq!(s["app"], "patient_app");
        assert!(s["ip_address"].is_string());
        assert!(s["started_at"].as_str().unwrap().ends_with('Z'));
        assert!(s["last_active_at"].is_string());
    }
    // Urut terakhir aktif terbaru lebih dulu.
    assert_eq!(sessions[0]["session_id"], c.as_str());
    assert_eq!(env.kc.count("GET", "/sessions"), 1);

    // Sebelum diakhiri, token sesi-b berlaku.
    let b_token = env.token_sid(&p, &b, None);
    assert_eq!(env.call("GET", &path, &b_token).await.status, 200);

    // AC2: akhiri sesi-b dengan autentikasi ulang baru.
    let fresh = env.token(&p, Some(30));
    let r = env
        .call("DELETE", &format!("/patient/v1/sessions/{b}"), &fresh)
        .await;
    common::assert_envelope("DELETE", "/patient/v1/sessions/{session_id}", &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("DELETE", "/patient/v1/sessions/{session_id}");
    assert_eq!(r.json()["data"]["ended_sessions"], 1);
    // Seketika: permintaan berikutnya dengan token sesi itu ditolak 401 2001, sebelum worker berjalan.
    let r = env.call("GET", &path, &b_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    assert!(env.revoked(&b).await);
    // Sesi itu tidak lagi tampil di daftar, walaupun Keycloak belum menghapusnya.
    let r = env.call("GET", &path, &me).await;
    let ids: Vec<String> = r.json()["data"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_string())
        .collect();
    assert!(!ids.contains(&b), "{ids:?}");
    // Worker: periksa kepemilikan di Keycloak lalu DELETE.
    env.run(IdpJobKind::EndSession).await;
    assert_eq!(env.kc.count("DELETE", &format!("/sessions/{b}")), 1);
    assert!(!env.kc.sessions(&p.subject).contains(&b));
    // Token sesi-b tetap ditolak sesudahnya.
    let r = env.call("GET", &path, &b_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));

    // AC3: akhiri semua sesi lain; sesi-d muncul sesudah daftar dibuat (tetap diakhiri worker).
    env.kc.add_session(&p.subject, &d, IP_OTHER);
    let r = env.call("POST", END_OTHERS, &fresh).await;
    common::assert_envelope("POST", END_OTHERS, &r);
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/sessions/end-others");
    // Hanya sesi-c yang belum dicabut di daftar.
    assert_eq!(r.json()["data"]["ended_sessions"], 1);
    let c_token = env.token_sid(&p, &c, None);
    let r = env.call("GET", &path, &c_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));
    // "Sesi ini" tetap berjalan.
    assert_eq!(env.call("GET", &path, &me).await.status, 200);
    env.run(IdpJobKind::EndOtherSessions).await;
    assert_eq!(env.kc.sessions(&p.subject), vec![MY_SESSION.to_string()]);
    assert_eq!(env.kc.count("DELETE", "/sessions/sesi-uji"), 0);
    assert!(env.revoked(&d).await);
    let d_token = env.token_sid(&p, &d, None);
    let r = env.call("GET", &path, &d_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));
    assert_eq!(env.call("GET", &path, &me).await.status, 200);

    // AC8: E-03 per sesi yang diakhiri dari daftar (sesi-b, sesi-c), tanpa ID sesi, alamat IP, atau token.
    assert_eq!(env.ended_events(p.account_id).await, 2);
    let id = p.account_id.hyphenated().to_string();
    let stored = env.outbox().await;
    let mut checked = 0;
    for e in stored.iter().filter(|e| {
        e["object_id"].as_str() == Some(id.as_str())
            && e["event_code"].as_str() == Some("e_03")
            && e.to_string().contains("session_ended_from_list")
    }) {
        audit_support::assert_event_complete(e, "e_03");
        checked += 1;
    }
    assert!(checked >= 2, "E-03 tersimpan tidak diperiksa");
    let text = env.outbox_text().await;
    // ID sesi lengkap run ini dan awalannya: awalan tetap menangkap ID sesi yang terpotong.
    for secret in [
        b.as_str(),
        c.as_str(),
        d.as_str(),
        "sesi-b",
        "sesi-c",
        "sesi-d",
        IP_OTHER,
        IP_MINE,
        "token-akses-uji",
    ] {
        assert!(!text.contains(secret), "audit memuat {secret}");
    }
}

// trace: US-110 AC2, AC5 (KU-03), ASVS 7.5.2 (autentikasi ulang), ADR-012 (realm)
#[tokio::test]
async fn foreign_unlisted_stale_and_current_sessions_are_refused() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let p1 = env.patient(&["sesi-p1-lain"]).await;
    let p2 = env.patient(&["sesi-p2"]).await;
    let (p2_list, _) = env.ready_list(&p2).await;
    let (p1_list, _) = env.ready_list(&p1).await;
    let fresh = env.token(&p1, Some(30));
    let p2_token = env.token_sid(&p2, "sesi-p2", None);

    // AC5: ID sesi milik akun lain = 404 3001, tanpa pencabutan, tanpa job, sesi akun lain tetap hidup.
    let r = env
        .call("DELETE", "/patient/v1/sessions/sesi-p2", &fresh)
        .await;
    common::assert_envelope("DELETE", "/patient/v1/sessions/{session_id}", &r);
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(!env.revoked("sesi-p2").await);
    assert_eq!(env.queued(IdpJobKind::EndSession).await, 0);
    let r = env
        .call("GET", &format!("{LISTS}/{p2_list}"), &p2_token)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // ID yang tidak pernah ada di daftar dan ID berbentuk tidak sah: jawaban sama.
    for id in ["sesi-tidak-ada", "x.y"] {
        let r = env
            .call("DELETE", &format!("/patient/v1/sessions/{id}"), &fresh)
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{id}");
    }
    // Daftar milik akun lain dan ID daftar tidak sah = 404 3001.
    let r = env
        .call("GET", &format!("{LISTS}/{p2_list}"), &env.token(&p1, None))
        .await;
    common::assert_envelope("GET", "/patient/v1/session-lists/{session_list_id}", &r);
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = env
        .call("GET", &format!("{LISTS}/bukan-uuid"), &env.token(&p1, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    // AC2: tanpa autentikasi ulang, atau autentikasi lebih dari 5 menit lalu = 401 2008 tanpa efek.
    for token in [env.token(&p1, None), env.token(&p1, Some(301))] {
        let r = env
            .call("DELETE", "/patient/v1/sessions/sesi-p1-lain", &token)
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (401, "2008"), "{}", r.body);
        let r = env.call("POST", END_OTHERS, &token).await;
        common::assert_envelope("POST", END_OTHERS, &r);
        assert_eq!((r.status, rc(&r).as_str()), (401, "2008"));
    }
    assert!(!env.revoked("sesi-p1-lain").await);
    assert_eq!(env.queued(IdpJobKind::EndSession).await, 0);
    assert_eq!(env.queued(IdpJobKind::EndOtherSessions).await, 0);

    // AC4: "Sesi ini" tidak diakhiri lewat endpoint ini (422, pakai keluar).
    let r = env
        .call(
            "DELETE",
            &format!("/patient/v1/sessions/{MY_SESSION}"),
            &fresh,
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(r.json()["metadata"]["errors"][0]["code"], "current_session");
    assert!(!env.revoked(MY_SESSION).await);

    // Realm lain: token realm korporat ke endpoint pasien = 401.
    let korporat = common::token(&env.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &p1.subject);
    for (m, path) in [
        ("POST", LISTS.to_string()),
        ("GET", format!("{LISTS}/{p1_list}")),
        ("DELETE", "/patient/v1/sessions/sesi-p1-lain".to_string()),
        ("POST", END_OTHERS.to_string()),
    ] {
        let r = env.call(m, &path, &korporat).await;
        assert_eq!(r.status, 401, "{m} {path}");
    }
    assert!(!env.revoked("sesi-p1-lain").await);

    // Lapis worker (ADR-030 amandemen 2026-12-13): niat end_session untuk sesi yang tidak ada di daftar Keycloak
    // pengguna akun niat (mis. disisipkan proses api yang diretas) ditolak tanpa DELETE.
    let mut tx = env.pool.begin().await.unwrap();
    let intent = record_intent(
        &mut tx,
        &IntentRequest {
            account_id: p1.account_id,
            realm: IdpRealm::Pasien,
            kind: IdpJobKind::EndSession,
            purpose: IntentPurpose::UserRequest,
            origin_intent_id: None,
            actor: IntentActor::SYSTEM,
            correlation_id: CorrelationId::new(),
        },
        &SystemClock,
    )
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id, target_session_id) \
         VALUES ($1, $2, $3, 'sesi-uji', 'sesi-p2')",
    )
    .bind(new_id())
    .bind(p1.account_id)
    .bind(intent)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let deletes = env.kc.count("DELETE", "/sessions/");
    let job = env
        .claim_kind(IdpJobKind::EndSession.job_type())
        .await
        .expect("job idp_end_session");
    let out = env.worker.handle(job).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "session_not_listed"),
        "{out:?}"
    );
    assert_eq!(env.kc.count("DELETE", "/sessions/"), deletes);
    assert!(
        env.kc
            .sessions(&p2.subject)
            .contains(&"sesi-p2".to_string())
    );
    let status: String = sqlx::query_scalar(
        "SELECT status FROM app.idp_provisioning_intent_state WHERE idp_provisioning_intent_id = $1",
    )
    .bind(intent)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(status, "rejected");
    assert!(!env.revoked("sesi-p2").await);
    assert_eq!(
        env.call("GET", &format!("{LISTS}/{p2_list}"), &p2_token)
            .await
            .status,
        200
    );
}

impl Env {
    /// Niat `user_request` disisipkan langsung (meniru proses api yang keliru atau diretas). `request`: `None` = tanpa
    /// baris `idp_session_request`; `Some(target)` = dengan baris dan sasaran `target`.
    async fn inject(&self, p: &Patient, kind: IdpJobKind, request: Option<Option<&str>>) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let intent = record_intent(
            &mut tx,
            &IntentRequest {
                account_id: p.account_id,
                realm: IdpRealm::Pasien,
                kind,
                purpose: IntentPurpose::UserRequest,
                origin_intent_id: None,
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        if let Some(target) = request {
            sqlx::query(
                "INSERT INTO app.idp_session_request (id, account_id, intent_id, current_session_id, target_session_id) \
                 VALUES ($1, $2, $3, 'sesi-uji', $4)",
            )
            .bind(new_id())
            .bind(p.account_id)
            .bind(intent)
            .bind(target)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
        intent
    }

    async fn intent_status(&self, intent: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT status FROM app.idp_provisioning_intent_state WHERE idp_provisioning_intent_id = $1",
        )
        .bind(intent)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Panggilan Keycloak yang mengubah keadaan (bukan GET dan bukan permintaan token).
    fn kc_writes(&self) -> usize {
        self.kc
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, p)| m != "GET" && !p.contains("/protocol/openid-connect/token"))
            .count()
    }

    async fn revocation_count(&self, p: &Patient) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.session_revocation WHERE account_id = $1")
            .bind(p.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

/// Review US-110 butir 4: niat `user_request` tanpa baris permintaan, dan `end_session` tanpa sasaran, ditolak worker
/// (`session_request_missing`) tanpa panggilan tulis Keycloak, tanpa pencabutan, tanpa potret.
#[tokio::test]
async fn worker_rejects_user_request_without_session_request() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let p = env.patient(&["sesi-w1", "sesi-w2"]).await;
    let before = env.revocation_count(&p).await;
    for (kind, request) in [
        (IdpJobKind::EndSession, None),
        (IdpJobKind::EndSession, Some(None)),
        (IdpJobKind::EndOtherSessions, None),
        (IdpJobKind::ListSessions, None),
    ] {
        let intent = env.inject(&p, kind, request).await;
        let writes = env.kc_writes();
        let job = env
            .claim_kind(kind.job_type())
            .await
            .unwrap_or_else(|| panic!("job {}", kind.job_type()));
        let out = env.worker.handle(job).await;
        assert!(
            matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "session_request_missing"),
            "{kind:?} {request:?}: {out:?}"
        );
        assert_eq!(env.kc_writes(), writes, "{kind:?} {request:?}");
        assert_eq!(env.intent_status(intent).await, "rejected");
    }
    assert_eq!(env.revocation_count(&p).await, before);
    let mut live = env.kc.sessions(&p.subject);
    live.sort();
    assert_eq!(live, ["sesi-uji", "sesi-w1", "sesi-w2"]);
    let entries: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.idp_session_list_entry e JOIN app.idp_session_request r ON r.id = e.request_id \
         WHERE r.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(entries, 0);
}

impl Env {
    /// Permintaan sesi (daftar dan pengakhiran) milik akun `p`; tanpa hitungan global (DB test dipakai bersama).
    async fn session_requests(&self, p: &Patient) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.idp_session_request WHERE account_id = $1")
            .bind(p.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }
}

// trace: US-110 AC1, AC2, AC3 (TD-699: batas laju meminta daftar dan mengakhiri sesi per akun, `429` `1006`, tanpa
// efek; mengakhiri satu sesi dan semua sesi lain dihitung bersama; akun lain tidak terpengaruh; membaca daftar tidak
// dibatasi)
#[tokio::test]
async fn session_actions_are_rate_limited_per_account() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let budget = rs_backend::modules::identity::api::SESSION_ACTION_BUDGET.per_source;
    let p = env.patient(&["sesi-laju-lain"]).await;
    let q_sid = unique_sid("sesi-laju-q");
    let q = env.patient(&[q_sid.as_str()]).await;
    let me = env.token(&p, None);

    // Meminta daftar: permintaan yang masih `pending` dipakai ulang, jadi anggaran habis tanpa menumpuk job.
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
    common::assert_gagal("POST", "/patient/v1/session-lists");
    assert_eq!(env.session_requests(&p).await, 1, "penolakan tanpa efek");
    // Membaca daftar tetap dilayani; akun lain punya anggaran sendiri.
    let r = env.call("GET", &format!("{LISTS}/{list_id}"), &me).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = env.call("POST", LISTS, &env.token(&q, None)).await;
    assert_eq!(r.status, 202, "{}", r.body);

    // Mengakhiri: anggaran dihitung sebelum pemeriksaan kepemilikan, sehingga penebakan ID sesi ikut terbatas.
    let fresh = env.token(&p, Some(30));
    for i in 0..budget {
        let r = env
            .call("DELETE", "/patient/v1/sessions/sesi-tebakan", &fresh)
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{i}: {}",
            r.body
        );
    }
    let r = env
        .call("DELETE", "/patient/v1/sessions/sesi-laju-lain", &fresh)
        .await;
    common::assert_envelope("DELETE", "/patient/v1/sessions/{session_id}", &r);
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    common::assert_gagal("DELETE", "/patient/v1/sessions/{session_id}");
    let r = env.call("POST", END_OTHERS, &fresh).await;
    common::assert_envelope("POST", END_OTHERS, &r);
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    common::assert_gagal("POST", "/patient/v1/sessions/end-others");
    assert!(!env.revoked("sesi-laju-lain").await);
    assert_eq!(env.revocation_count(&p).await, 0);
    assert_eq!(env.session_requests(&p).await, 1, "tanpa niat pengakhiran");
    // Token sesi lain tetap dilayani (tidak ada sesi yang diakhiri).
    let r = env
        .call(
            "GET",
            &format!("{LISTS}/{list_id}"),
            &env.token_sid(&p, "sesi-laju-lain", None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Akun lain tetap dapat mengakhiri sesinya (anggaran terpisah); kedua daftar disiapkan worker dulu.
    env.run(IdpJobKind::ListSessions).await;
    env.run(IdpJobKind::ListSessions).await;
    let r = env
        .call(
            "DELETE",
            &format!("/patient/v1/sessions/{q_sid}"),
            &env.token(&q, Some(30)),
        )
        .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(env.revoked(&q_sid).await);
    env.cleanup_jobs(IdpJobKind::EndSession.job_type()).await;
}

// trace: coding-standards §7.3 butir 1-4 (tanpa token, kedaluwarsa, issuer/audience salah, algoritma tidak diizinkan,
// tanpa faktor kedua di `amr`, token realm admin → 401 `2001`; akun nonaktif → 401 `2004`), US-110 AC1-AC3, ADR-011
// butir 8, KU-10: semua endpoint sesi pasien, tanpa efek
#[tokio::test]
async fn every_session_endpoint_rejects_missing_invalid_and_inactive_callers() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let p = env.patient(&["sesi-tolak-lain"]).await;
    // Dinonaktifkan sebelum permintaan pertamanya (tanpa salinan status akun di penjaga sesi).
    let inactive = env.patient(&["sesi-tolak-nonaktif"]).await;
    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
    )
    .bind(inactive.account_id)
    .execute(&env.pool)
    .await
    .unwrap();
    let (list_id, _) = env.ready_list(&p).await;
    let before = env.session_requests(&p).await;
    let now = SystemClock.now().unix_timestamp();
    let sign = |iss: &str, aud: &str, iat: i64, exp: i64, amr: Option<Value>| {
        let mut c = json!({
            "iss": iss, "aud": aud, "sub": p.subject, "typ": "Bearer", "sid": MY_SESSION,
            "azp": "rs-pasien-mobile", "iat": iat, "exp": exp, "auth_time": iat,
        });
        if let Some(a) = amr {
            c["amr"] = a;
        }
        env.keys.pasien.sign(&c).unwrap()
    };
    let ok_amr = || Some(json!(["pwd", "wa_otp"]));
    let payload = env
        .token(&p, Some(30))
        .split('.')
        .nth(1)
        .unwrap()
        .to_string();
    let invalid = [
        (
            "expired",
            sign(PASIEN_ISS, PASIEN_AUD, now - 900, now - 600, ok_amr()),
        ),
        (
            "wrong_issuer",
            sign(
                "https://auth.ruang-sehat.invalid/realms/lain",
                PASIEN_AUD,
                now - 5,
                now + 300,
                ok_amr(),
            ),
        ),
        (
            "wrong_audience",
            sign(PASIEN_ISS, common::ADMIN_AUD, now - 5, now + 300, ok_amr()),
        ),
        (
            "amr_absent",
            sign(PASIEN_ISS, PASIEN_AUD, now - 5, now + 300, None),
        ),
        (
            "amr_password_only",
            sign(
                PASIEN_ISS,
                PASIEN_AUD,
                now - 5,
                now + 300,
                Some(json!(["pwd"])),
            ),
        ),
        (
            "admin_realm",
            common::token(
                &env.keys.admin,
                common::ADMIN_ISS,
                common::ADMIN_AUD,
                &p.subject,
            ),
        ),
        (
            "alg_none",
            format!("eyJhbGciOiJub25lIiwia2lkIjoia2lkLXBhc2llbiIsInR5cCI6IkpXVCJ9.{payload}."),
        ),
    ];
    let endpoints = [
        ("POST", LISTS.to_string()),
        ("GET", format!("{LISTS}/{list_id}")),
        ("DELETE", "/patient/v1/sessions/sesi-tolak-lain".to_string()),
        ("POST", END_OTHERS.to_string()),
    ];
    let inactive_token = env.token(&inactive, Some(30));
    for (m, path) in &endpoints {
        let r = request(env.addr, m, path, &[]).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (401, "2001"),
            "tanpa token {m} {path}"
        );
        for (why, tok) in &invalid {
            let r = env.call(m, path, tok).await;
            assert_eq!(
                (r.status, rc(&r).as_str()),
                (401, "2001"),
                "{why} {m} {path}: {}",
                r.body
            );
        }
        // Akun nonaktif dengan token yang masih berlaku.
        let r = env.call(m, path, &inactive_token).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (401, "2004"),
            "nonaktif {m} {path}: {}",
            r.body
        );
    }
    // Tanpa efek: tidak ada permintaan sesi baru, tidak ada pencabutan.
    assert_eq!(env.session_requests(&p).await, before);
    assert_eq!(env.session_requests(&inactive).await, 0);
    assert_eq!(env.revocation_count(&p).await, 0);
    assert!(!env.revoked("sesi-tolak-lain").await);
}

// ------------------------------------------------------------------------------- pengawas umur potret (TD-700)

// trace: US-110 (TD-700: peringatan umur entri tertua `idp_session_list_entry` > 30 menit)
#[tokio::test]
async fn stale_session_list_entries_raise_a_security_alert_without_personal_data() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let owner = connect("RS_TEST_DB_OWNER_URL").await;
    let p = env.patient(&["sesi-awas-lain"]).await;
    let (id, _) = env.ready_list(&p).await;
    let request_id: Uuid = id.parse().unwrap();

    // Penyapu tidak berjalan: permintaan dimundurkan 31 menit (hanya pemilik skema dapat UPDATE; rs_app tidak).
    sqlx::query(
        "UPDATE app.idp_session_request SET created_at = now() - interval '31 minutes' WHERE id = $1",
    )
    .bind(request_id)
    .execute(&owner)
    .await
    .unwrap();

    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let verdict = check_session_list_age(&env.pool).await.unwrap();
    drop(guard);
    let SessionListAge::Stale(age) = verdict else {
        panic!("entri 31 menit harus Stale: {verdict:?}");
    };
    assert!(
        age > u64::try_from(SESSION_LIST_STALE_ALERT_SECONDS).unwrap() && age < 3_600,
        "umur {age}"
    );
    let log = sec.text();
    assert!(
        log.contains("\"event_type\":\"idp_session_list_stale\"")
            && log.contains("\"age_seconds\":"),
        "{log}"
    );
    // Tanpa data pribadi: tidak ada alamat IP, ID sesi, ID akun, atau ID daftar di security log.
    let account = p.account_id.hyphenated().to_string();
    for secret in [
        IP_MINE,
        IP_OTHER,
        MY_SESSION,
        "sesi-awas-lain",
        &account,
        &id,
    ] {
        assert!(!log.contains(secret), "{secret} bocor ke log: {log}");
    }

    // Sesudah penyapu berjalan (entri dihapus), entri ini tidak lagi memicu peringatan.
    sqlx::query("DELETE FROM app.idp_session_list_entry WHERE request_id = $1")
        .bind(request_id)
        .execute(&env.pool)
        .await
        .unwrap();
    let verdict = check_session_list_age(&env.pool).await.unwrap();
    assert!(
        !matches!(verdict, SessionListAge::Stale(_)),
        "tanpa entri lama tidak ada peringatan: {verdict:?}"
    );
}
