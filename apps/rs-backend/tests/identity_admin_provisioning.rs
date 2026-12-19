//! US-208 AC1, AC5, TD-102 (T1; ADR-030 langkah 5): akun admin Ruang Sehat yang dibuat dan dinonaktifkan Super Admin
//! lewat `AdminAccounts` (proses `api`, tanpa klien `manage-users`: `IdpNotConfigured`) disediakan worker IdP realm
//! `admin` terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`) dan tiruan Admin REST Keycloak realm
//! `admin` di 127.0.0.1 yang menyimpan keadaan pengguna dan mencatat setiap panggilan. Perilaku Keycloak sungguhan
//! untuk klien `rs-backend-idp-worker` realm `admin` diuji `scripts/keycloak-check.sh` (`cek_pekerja_idp`).
//!
//! Skenario: undangan → pengguna tanpa kredensial beratribut `rs_intent_id` → adopsi (`pending_activation`) → email
//! aksi tepat `VERIFY_EMAIL`, `UPDATE_PASSWORD`, `CONFIGURE_TOTP` berlaku 86400 detik (MFA wajib saat pertama masuk);
//! penonaktifan → `PUT enabled=false` + logout; negatif: worker tanpa kredensial realm admin tidak memanggil Keycloak
//! (job dicoba ulang), email undangan tidak dikirim ke pengguna berkredensial, dan niat penonaktifan untuk akun yang
//! sudah diaktifkan kembali ditolak tanpa panggilan Keycloak. Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Job IdP berbagi tabel `app.job`, sehingga test di berkas ini berjalan satu per satu dan setiap test mulai dengan
//! menggagalkan job IdP sisa test lain dan mengeluarkan akun admin sisa test lain dari sensus.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod audit_support;

use audit::{AuditContext, Source, SourceComponent};
use authz::AdminSubRole;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, LeaseOutcome, WorkerConfig, WorkerId, claim,
};
use rs_backend::modules::identity::api::{
    AccountChangeListener, AdminAccounts, AdminActor, IdpNotConfigured, IdpRealm, IdpUserAdmin,
    IdpWorker, KeycloakAddress, NewAdminInput, RealmCredential, idp_job_types,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::net::IpAddr;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-idp-worker-admin-0123456789ab";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/admin/users";

// ------------------------------------------------------------------------------- tiruan Keycloak

#[derive(Clone, Debug)]
struct KcUser {
    id: String,
    email: String,
    attrs: Vec<String>,
    enabled: bool,
    creds: Vec<String>,
    /// Sesi online (`GET users/{id}/sessions`, US-207: penonaktifan mencabut setiap sesi).
    sessions: Vec<String>,
}

#[derive(Default)]
struct Kc {
    users: Mutex<Vec<KcUser>>,
    calls: Mutex<Vec<(String, String, Value)>>,
    /// `DELETE` pengguna dijawab 503 (kegagalan sementara, US-208 TD-653: worker mencoba ulang).
    delete_down: std::sync::atomic::AtomicBool,
    /// Dijalankan tepat sesudah `POST users` berhasil: mensimulasikan pembatalan undangan yang commit selagi worker
    /// sedang membuat pengguna Keycloak (sebelum adopsi).
    on_create: Mutex<Option<(PgPool, Uuid)>>,
}

type S = Arc<Kc>;

impl Kc {
    fn calls(&self) -> Vec<(String, String, Value)> {
        self.calls.lock().unwrap().clone()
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
        if let Some(u) = self.users.lock().unwrap().iter_mut().find(|u| u.id == id) {
            f(u);
        }
    }
}

fn rep(u: &KcUser) -> Value {
    json!({"id": u.id, "username": u.email, "email": u.email, "enabled": u.enabled,
           "attributes": {"rs_intent_id": u.attrs}})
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
                axum::Json(
                    json!({"access_token": "token-akses-uji-worker-admin", "expires_in": 300}),
                ),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-uji-worker-admin")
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
            let id = new_id().hyphenated().to_string();
            f.users.lock().unwrap().push(KcUser {
                id: id.clone(),
                email,
                attrs,
                enabled: json_body["enabled"].as_bool().unwrap_or(false),
                creds: Vec::new(),
                sessions: Vec::new(),
            });
            let hook = f.on_create.lock().unwrap().take();
            if let Some((pool, account)) = hook {
                sqlx::query(
                    "UPDATE app.account SET deleted_at = now(), delete_reason = 'admin_invitation_cancelled' \
                     WHERE id = $1",
                )
                .bind(account)
                .execute(&pool)
                .await
                .unwrap();
            }
            let mut h = HeaderMap::new();
            h.insert(
                "location",
                format!("http://127.0.0.1{USERS}/{id}").parse().unwrap(),
            );
            (StatusCode::CREATED, h).into_response()
        }
        ("GET", "", _) => {
            let q = uri
                .query()
                .unwrap_or("")
                .split('&')
                .find_map(|kv| kv.strip_prefix("q=rs_intent_id:"))
                .unwrap_or("")
                .to_string();
            let list: Vec<Value> = f
                .users
                .lock()
                .unwrap()
                .iter()
                .filter(|u| u.attrs.contains(&q))
                .map(rep)
                .collect();
            axum::Json(Value::Array(list)).into_response()
        }
        ("GET", _, [id]) => match f.user(id) {
            Some(u) => axum::Json(rep(&u)).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", _, [id, "credentials"]) => match f.user(id) {
            Some(u) => axum::Json(Value::Array(
                u.creds
                    .iter()
                    .map(|c| json!({"id": "c", "type": c, "createdDate": 1}))
                    .collect(),
            ))
            .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", _, [id, "sessions"]) => match f.user(id) {
            Some(u) => axum::Json(Value::Array(
                u.sessions.iter().map(|s| json!({"id": s})).collect(),
            ))
            .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("PUT", _, [id, "execute-actions-email"]) | ("POST", _, [id, "logout"]) => {
            if f.user(id).is_some() {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        ("DELETE", _, [id]) => {
            if f.delete_down.load(std::sync::atomic::Ordering::SeqCst) {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let mut users = f.users.lock().unwrap();
            let before = users.len();
            users.retain(|u| u.id != *id);
            if users.len() < before {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        ("PUT", _, [id]) => {
            if f.user(id).is_none() {
                return StatusCode::NOT_FOUND.into_response();
            }
            let enabled = json_body["enabled"].as_bool().unwrap_or(true);
            f.edit(id, |u| u.enabled = enabled);
            StatusCode::NO_CONTENT.into_response()
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

// ------------------------------------------------------------------------------------- perakitan

async fn connect(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

#[derive(Default)]
struct Cache(Mutex<Vec<String>>);

impl AccountChangeListener for Cache {
    fn account_changed<'a>(
        &'a self,
        subject: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move {
            self.0.lock().unwrap().push(subject.to_string());
            true
        })
    }
}

struct Env {
    pool: PgPool,
    relay: PgPool,
    kc: S,
    worker: IdpWorker,
    /// Worker yang hanya memegang kredensial realm `korporat` (realm admin tidak dikonfigurasi).
    worker_without_admin: IdpWorker,
    svc: AdminAccounts,
    claim_clock: FixedClock,
}

fn worker_config() -> WorkerConfig {
    WorkerConfig::new(
        WorkerId::new("idp_worker").unwrap(),
        idp_job_types().unwrap(),
        10,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(1), time::Duration::seconds(5)).unwrap(),
    )
    .unwrap()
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
    sqlx::query(
        "UPDATE app.account SET deleted_at = now(), delete_reason = 'uji_us208_td102_reset' \
         WHERE account_type = 'rs_admin' AND deleted_at IS NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    let kc: S = Arc::new(Kc::default());
    let app = Router::new().fallback(any).with_state(kc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let address = format!("http://{addr}").parse::<KeycloakAddress>().unwrap();
    let credential = RealmCredential {
        client_id: CLIENT.into(),
        secret: Sensitive::new(SECRET.into()),
    };
    let admin = Arc::new(
        IdpUserAdmin::new(
            address,
            Duration::from_secs(5),
            HashMap::from([(IdpRealm::Admin, credential.clone())]),
        )
        .unwrap(),
    );
    let korporat_only = Arc::new(
        IdpUserAdmin::new(
            address,
            Duration::from_secs(5),
            HashMap::from([(IdpRealm::Korporat, credential)]),
        )
        .unwrap(),
    );
    let worker =
        IdpWorker::new(pool.clone(), Arc::new(SystemClock), admin, worker_config()).unwrap();
    let worker_without_admin = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        korporat_only,
        worker_config(),
    )
    .unwrap();
    let keyring = crypto::NikBlindIndexKeyring::new(vec![(
        1,
        crypto::secret_bytes(vec![7u8; crypto::BLIND_INDEX_KEY_LEN]),
    )])
    .unwrap();
    // Seperti proses `api`: tanpa klien Keycloak (ADR-030 butir 1, TD-26).
    let svc = AdminAccounts::new(
        pool.clone(),
        Arc::new(IdpNotConfigured),
        Arc::new(Cache::default()),
        Arc::new(SystemClock),
    )
    .with_staff_nik_index(Arc::new(keyring));
    Env {
        pool,
        relay,
        kc,
        worker,
        worker_without_admin,
        svc,
        claim_clock: FixedClock::new(SystemClock.now() + time::Duration::hours(1)),
    }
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

/// Super Admin aktif sintetis langsung di database.
async fn seed_super_admin(pool: &PgPool) -> Uuid {
    let id = new_id();
    let subject = format!("kc-seed-{}", id.simple());
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Super Admin Uji')",
    )
    .bind(id)
    .bind(&subject)
    .bind(format!("{subject}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'super_admin') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

impl Env {
    async fn claim(&self) -> ClaimedJob {
        let types = idp_job_types().unwrap();
        let mut jobs = claim(
            &self.pool,
            &ClaimRequest {
                worker: &WorkerId::new("idp_worker").unwrap(),
                job_types: &types,
                limit: 1,
                lease: time::Duration::seconds(60),
            },
            &self.claim_clock,
        )
        .await
        .unwrap();
        jobs.pop().expect("ada job IdP jatuh tempo")
    }

    async fn run_next(&self) -> JobOutcome {
        let job = self.claim().await;
        self.worker.handle(job).await
    }

    async fn account(&self, id: Uuid) -> (String, Option<String>) {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT status, idp_subject FROM app.account WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn intent_state(&self, account: Uuid, operation: &str) -> String {
        sqlx::query_scalar::<_, String>(
            "SELECT s.status FROM app.idp_provisioning_intent i \
             JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id \
             WHERE i.account_id = $1 AND i.operation = $2",
        )
        .bind(account)
        .bind(operation)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn invite(&self, sa: Uuid, email: &str, roles: &[AdminSubRole]) -> Uuid {
        self.svc
            .create_admin(
                &actor(sa),
                NewAdminInput {
                    email: email.into(),
                    full_name: "Admin Undangan Sintetis".into(),
                    sub_roles: roles.iter().copied().collect::<BTreeSet<_>>(),
                    apps: authz::AdminApp::ALL.into_iter().collect(),
                    staff_nik: None,
                },
            )
            .await
            .unwrap()
            .account_id
    }

    /// Payload audit di outbox untuk objek akun `account`.
    async fn audit(&self, account: Uuid) -> Vec<Value> {
        let all: Vec<Value> = sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox ORDER BY occurred_at, id",
        )
        .fetch_all(&self.relay)
        .await
        .unwrap();
        let id = account.hyphenated().to_string();
        all.into_iter()
            .filter(|p| p["object_id"].as_str() == Some(id.as_str()))
            .collect()
    }
}

fn email(tag: &str) -> String {
    format!(
        "admin-{tag}-{}@contoh.invalid",
        &new_id().simple().to_string()[24..]
    )
}

// ------------------------------------------------------------------------------------------- test

// trace: US-208 AC1 (MFA wajib saat pertama masuk, undangan 24 jam), TD-102, ADR-030 butir 3, 5, 6
#[tokio::test]
async fn invited_admin_is_created_adopted_and_sent_a_totp_activation_link_by_the_worker() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;
    let mail = email("undang");
    let id = env.invite(sa, &mail, &[AdminSubRole::Content]).await;
    assert_eq!(env.account(id).await, ("pending_provisioning".into(), None));
    assert!(
        env.kc.calls().is_empty(),
        "proses api tidak memanggil Keycloak"
    );

    // 1) idp_create_user: pengguna tanpa kredensial beratribut rs_intent_id, lalu diadopsi.
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let (status, subject) = env.account(id).await;
    assert_eq!(status, "pending_activation");
    let subject = subject.unwrap();
    let user = env.kc.user(&subject).unwrap();
    assert_eq!(user.email, mail);
    assert!(user.creds.is_empty());
    let intent: Uuid = sqlx::query_scalar(
        "SELECT id FROM app.idp_provisioning_intent WHERE account_id = $1 AND operation = 'create_user'",
    )
    .bind(id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(user.attrs, [intent.hyphenated().to_string()]);
    let created = env
        .kc
        .calls()
        .into_iter()
        .find(|(m, p, _)| m == "POST" && p == USERS)
        .unwrap();
    assert!(
        created.2.get("credentials").is_none() && created.2.get("requiredActions").is_none(),
        "tanpa kredensial dan tanpa aksi di badan POST users: {}",
        created.2
    );
    assert_eq!(env.intent_state(id, "create_user").await, "succeeded");

    // 2) idp_send_activation: susunan aksi dan masa berlaku ditetapkan kode per realm/tujuan.
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let mail_call = env
        .kc
        .calls()
        .into_iter()
        .find(|(m, p, _)| m == "PUT" && p.contains("/execute-actions-email"))
        .unwrap();
    assert!(
        mail_call
            .1
            .ends_with(&format!("{subject}/execute-actions-email?lifespan=86400")),
        "{}",
        mail_call.1
    );
    assert_eq!(
        mail_call.2,
        json!(["VERIFY_EMAIL", "UPDATE_PASSWORD", "CONFIGURE_TOTP"])
    );
    assert_eq!(env.intent_state(id, "send_activation").await, "succeeded");
    // Audit hasil worker: E-10 pembuatan dan email, aktor sistem, tanpa email atau subjek Keycloak.
    let evs: Vec<Value> = env
        .audit(id)
        .await
        .into_iter()
        .filter(|e| {
            e["action_name"]
                .as_str()
                .is_some_and(|a| a.starts_with("idp_"))
        })
        .collect();
    audit_support::assert_events_complete(&evs, &["e_10"]);
    let names: Vec<&str> = evs
        .iter()
        .filter_map(|e| e["action_name"].as_str())
        .collect();
    assert_eq!(names, ["idp_user_provisioned", "idp_activation_email_sent"]);
    let raw = serde_json::to_string(&evs).unwrap();
    assert!(!raw.contains(&mail) && !raw.contains(&subject));
}

// trace: US-208 AC2, AC5, TD-102, ADR-030 butir 3 (penonaktifan: status aplikasi dulu, Keycloak lewat worker); US-207
// review keamanan BLOKIR-1 (PUT enabled=false dulu, lalu GET sesi + pencabutan `account_deactivated`, lalu logout)
#[tokio::test]
async fn deactivated_admin_is_disabled_and_logged_out_in_keycloak_by_the_worker() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;
    let id = env
        .invite(sa, &email("nonaktif"), &[AdminSubRole::Finance])
        .await;
    env.run_next().await; // create_user
    env.run_next().await; // send_activation
    let subject = env.account(id).await.1.unwrap();
    sqlx::query(
        "UPDATE app.account SET status = 'active', status_changed_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&env.pool)
    .await
    .unwrap();
    // Dua sesi online dengan ID unik untuk test ini (session_revocation dipakai bersama test lain).
    let sesi: Vec<String> = (0..2)
        .map(|_| format!("sesi-admin-{}", new_id().simple()))
        .collect();
    env.kc.edit(&subject, |u| u.sessions = sesi.clone());
    let before = env.kc.calls().len();
    env.svc
        .deactivate_admin(&actor(sa), id, "Kontrak berakhir")
        .await
        .unwrap();
    assert_eq!(env.account(id).await.0, "inactive");
    assert_eq!(env.kc.calls().len(), before, "api tidak memanggil Keycloak");
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(!env.kc.user(&subject).unwrap().enabled);
    let tail: Vec<(String, String)> = env.kc.calls()[before..]
        .iter()
        .map(|(m, p, _)| (m.clone(), p.clone()))
        .collect();
    assert_eq!(
        tail,
        [
            ("PUT".to_string(), format!("{USERS}/{subject}")),
            ("GET".to_string(), format!("{USERS}/{subject}/sessions")),
            ("POST".to_string(), format!("{USERS}/{subject}/logout")),
        ]
    );
    assert_eq!(env.intent_state(id, "disable_user").await, "succeeded");
    let mut revoked: Vec<(String, String)> = sqlx::query_as(
        "SELECT idp_session_id, reason_code FROM app.session_revocation \
         WHERE account_id = $1 AND idp_session_id = ANY($2) ORDER BY idp_session_id",
    )
    .bind(id)
    .bind(&sesi)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    revoked.sort();
    let mut expected: Vec<(String, String)> = sesi
        .iter()
        .map(|s| (s.clone(), "account_deactivated".to_string()))
        .collect();
    expected.sort();
    assert_eq!(revoked, expected);
}

// trace: US-208 TD-102, ADR-030 butir 3 dan 6 (negatif: realm tanpa kredensial tidak dipanggil; email aktivasi tidak
// dikirim ke pengguna berkredensial; niat penonaktifan untuk akun yang tidak lagi nonaktif ditolak tanpa Keycloak)
#[tokio::test]
async fn worker_refuses_admin_jobs_without_credentials_or_with_unsafe_preconditions() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;

    // Worker tanpa kredensial realm admin: dicoba ulang, nol panggilan Keycloak, akun tetap menunggu penyediaan.
    let id = env
        .invite(sa, &email("tanpa-kredensial"), &[AdminSubRole::Content])
        .await;
    let job = env.claim().await;
    let out = env.worker_without_admin.handle(job).await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert!(env.kc.calls().is_empty());
    assert_eq!(env.account(id).await.0, "pending_provisioning");

    // Hasil `Retry` belum diterapkan ke baris job (pekerja platform-jobs yang menerapkannya); job dikembalikan ke antrean.
    sqlx::query(
        "UPDATE app.job SET status = 'queued', locked_by = NULL, locked_until = NULL \
         WHERE job_type = 'idp_create_user' AND status = 'running'",
    )
    .execute(&env.pool)
    .await
    .unwrap();
    // Pengguna sudah berkredensial sebelum email aktivasi: email ditolak (bukan dikirim ulang ke akun yang dipakai).
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let subject = env.account(id).await.1.unwrap();
    env.kc.edit(&subject, |u| {
        u.creds = vec!["password".into(), "otp".into()]
    });
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert!(
        !env.kc
            .calls()
            .iter()
            .any(|(m, p, _)| m == "PUT" && p.contains("execute-actions-email")),
        "tidak ada email aksi ke pengguna berkredensial"
    );
    assert_eq!(env.intent_state(id, "send_activation").await, "rejected");

    // Niat penonaktifan, lalu akun diaktifkan kembali sebelum worker berjalan: ditolak tanpa panggilan Keycloak.
    sqlx::query(
        "UPDATE app.account SET status = 'active', status_changed_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&env.pool)
    .await
    .unwrap();
    env.svc
        .deactivate_admin(&actor(sa), id, "Uji prasyarat")
        .await
        .unwrap();
    sqlx::query(
        "UPDATE app.account SET status = 'active', status_changed_at = now() WHERE id = $1",
    )
    .bind(id)
    .execute(&env.pool)
    .await
    .unwrap();
    let before = env.kc.calls().len();
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(env.kc.calls().len(), before);
    assert!(env.kc.user(&subject).unwrap().enabled);
    assert_eq!(env.intent_state(id, "disable_user").await, "rejected");
}

// ------------------------------------------------------------------------- TD-653 batal undangan

impl Env {
    async fn deleted(&self, id: Uuid) -> (bool, Option<String>) {
        sqlx::query_as::<_, (bool, Option<String>)>(
            "SELECT deleted_at IS NOT NULL, delete_reason FROM app.account WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn intent_states(&self, account: Uuid, operation: &str) -> Vec<(String, String)> {
        sqlx::query_as::<_, (String, String)>(
            "SELECT i.purpose, s.status FROM app.idp_provisioning_intent i \
             JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id \
             WHERE i.account_id = $1 AND i.operation = $2 ORDER BY i.created_at, i.id",
        )
        .bind(account)
        .bind(operation)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    fn deletes(&self) -> Vec<String> {
        self.kc
            .calls()
            .into_iter()
            .filter(|(m, _, _)| m == "DELETE")
            .map(|(_, p, _)| p)
            .collect()
    }

    /// Job yang dijawab `Retry` dikembalikan ke antrean (pekerja platform-jobs yang biasanya menerapkannya).
    async fn requeue_running(&self) {
        sqlx::query(
            "UPDATE app.job SET status = 'queued', locked_by = NULL, locked_until = NULL \
             WHERE job_type LIKE 'idp\\_%' AND status = 'running'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn active_roles(&self, id: Uuid) -> Vec<String> {
        sqlx::query_scalar::<_, String>(
            "SELECT sub_role FROM app.rs_admin_role WHERE account_id = $1 AND deleted_at IS NULL ORDER BY sub_role",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

// trace: US-208 TD-653 (`[USER]` 2026-12-12 "A"), ADR-030 butir 3 dan 5: undangan terkirim yang dibatalkan = api tanpa
// panggilan Keycloak; worker menghapus pengguna Keycloak undangan (juga yang sudah membuat password/TOTP lewat tautan)
// menurut atribut niat asal, lalu akun dihapus lunak di transaksi hasil; email dapat diundang lagi; audit tanpa email
#[tokio::test]
async fn cancelled_sent_invitation_deletes_the_keycloak_user_then_frees_the_email() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;
    let mail = email("batal");
    let id = env
        .invite(sa, &mail, &[AdminSubRole::Content, AdminSubRole::Finance])
        .await;
    env.run_next().await; // create_user
    env.run_next().await; // send_activation
    let subject = env.account(id).await.1.unwrap();
    // Calon admin sudah membuka tautan dan membuat password + TOTP, tetapi pembatalan tetap menghapus penggunanya.
    env.kc.edit(&subject, |u| {
        u.creds = vec!["password".into(), "otp".into()]
    });
    let before = env.kc.calls().len();
    let done = env.svc.cancel_invitation(&actor(sa), id).await.unwrap();
    assert!(done.intent_id.is_some());
    assert_eq!(env.kc.calls().len(), before, "api tidak memanggil Keycloak");
    assert_eq!(env.account(id).await.0, "inactive");
    assert!(env.active_roles(id).await.is_empty());
    assert_eq!(env.deleted(id).await, (false, None), "email belum bebas");

    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&subject).is_none(), "pengguna Keycloak dihapus");
    assert_eq!(env.deletes(), [format!("{USERS}/{subject}")]);
    assert_eq!(
        env.deleted(id).await,
        (true, Some("admin_invitation_cancelled".into()))
    );
    assert_eq!(
        env.intent_states(id, "delete_orphan").await,
        [(
            "admin_invitation_cancellation".to_string(),
            "succeeded".to_string()
        )]
    );
    let evs: Vec<Value> = env
        .audit(id)
        .await
        .into_iter()
        .filter(|e| {
            e["action_name"]
                .as_str()
                .is_some_and(|a| a.starts_with("idp_"))
        })
        .collect();
    let last = evs.last().unwrap();
    assert_eq!(last["outcome"], "success");
    audit_support::assert_events_complete(std::slice::from_ref(last), &["e_10"]);
    let raw = serde_json::to_string(&env.audit(id).await).unwrap();
    assert!(!raw.contains(&mail) && !raw.contains(&subject));
    assert!(raw.contains("delete_reason"));

    // Email yang sama dapat diundang lagi: pengguna Keycloak baru dibuat tanpa bentrok.
    let again = env.invite(sa, &mail, &[AdminSubRole::Content]).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.account(again).await.0, "pending_activation");
}

// trace: US-208 TD-653, ADR-030 butir 5 (balapan dengan worker): undangan dibatalkan sebelum pengguna Keycloak dibuat =
// job create_user ditolak tanpa panggilan Keycloak; dibatalkan selagi worker membuat pengguna = adopsi gagal dan
// kompensasi worker menghapus pengguna itu. Tidak ada pengguna Keycloak yang tertinggal.
#[tokio::test]
async fn cancel_before_or_during_provisioning_leaves_no_keycloak_user() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;

    // Masih antre: tanpa POST users, kompensasi tidak menemukan apa pun.
    let queued = env
        .invite(sa, &email("antre"), &[AdminSubRole::Content])
        .await;
    let done = env.svc.cancel_invitation(&actor(sa), queued).await.unwrap();
    assert_eq!(done.intent_id, None);
    assert_eq!(
        env.deleted(queued).await,
        (true, Some("admin_invitation_cancelled".into()))
    );
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert!(env.kc.calls().iter().all(|(m, _, _)| m != "POST"));
    assert_eq!(env.intent_state(queued, "create_user").await, "rejected");
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.deletes().is_empty());

    // Sedang dibuat: pembatalan commit tepat sesudah POST users (sebelum adopsi).
    let mail = email("sedang");
    let racing = env.invite(sa, &mail, &[AdminSubRole::Content]).await;
    *env.kc.on_create.lock().unwrap() = Some((env.pool.clone(), racing));
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(
        env.account(racing).await,
        ("pending_provisioning".into(), None)
    );
    assert_eq!(env.kc.users.lock().unwrap().len(), 1);
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        env.kc.users.lock().unwrap().is_empty(),
        "kompensasi menghapus pengguna"
    );
    assert_eq!(
        env.intent_states(racing, "delete_orphan").await,
        [(
            "provisioning_compensation".to_string(),
            "succeeded".to_string()
        )]
    );
}

// trace: US-208 TD-653 (percobaan ulang worker dan NEGATIF): DELETE yang gagal sementara dicoba ulang (akun tetap
// nonaktif dan email tetap terpakai sampai berhasil); niat pembatalan untuk akun yang tidak lagi berstatus
// "dibatalkan" ditolak tanpa DELETE
#[tokio::test]
async fn cancellation_is_retried_and_never_deletes_a_user_whose_account_is_not_cancelled() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;
    let id = env
        .invite(sa, &email("ulang"), &[AdminSubRole::Content])
        .await;
    env.run_next().await;
    env.run_next().await;
    let subject = env.account(id).await.1.unwrap();
    env.svc.cancel_invitation(&actor(sa), id).await.unwrap();
    env.kc
        .delete_down
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let out = env.run_next().await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert!(env.kc.user(&subject).is_some());
    assert_eq!(env.deleted(id).await, (false, None));
    assert_eq!(env.account(id).await.0, "inactive");
    env.requeue_running().await;
    env.kc
        .delete_down
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&subject).is_none());
    assert!(env.deleted(id).await.0);

    // NEGATIF: akun berubah dari "dibatalkan" (mis. dipulihkan manual) sebelum worker berjalan: ditolak, tanpa DELETE.
    let other = env
        .invite(sa, &email("pulih"), &[AdminSubRole::Content])
        .await;
    env.run_next().await;
    env.run_next().await;
    let other_subject = env.account(other).await.1.unwrap();
    env.svc.cancel_invitation(&actor(sa), other).await.unwrap();
    sqlx::query("UPDATE app.account SET status_reason = 'Kontrak berakhir' WHERE id = $1")
        .bind(other)
        .execute(&env.pool)
        .await
        .unwrap();
    let before = env.deletes().len();
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(env.deletes().len(), before);
    assert!(env.kc.user(&other_subject).is_some());
    assert_eq!(
        env.intent_states(other, "delete_orphan").await,
        [(
            "admin_invitation_cancellation".to_string(),
            "rejected".to_string()
        )]
    );
}

// trace: US-208 TD-653 (undangan ditinggalkan): worker gagal permanen membuat pengguna Keycloak (email sudah dipakai di
// Keycloak) = akun dihapus lunak, sub-perannya dicabut, dan NIK staf dikosongkan; E-11 per sub-peran tanpa NIK
#[tokio::test]
async fn abandoned_invitation_releases_sub_roles_and_staff_nik() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let sa = seed_super_admin(&env.pool).await;
    let mail = email("tinggal");
    env.kc.users.lock().unwrap().push(KcUser {
        id: new_id().hyphenated().to_string(),
        email: mail.clone(),
        attrs: Vec::new(),
        enabled: true,
        creds: Vec::new(),
        sessions: Vec::new(),
    });
    let id = env
        .svc
        .create_admin(
            &actor(sa),
            NewAdminInput {
                email: mail.clone(),
                full_name: "Admin Ditinggalkan Sintetis".into(),
                sub_roles: [AdminSubRole::Verifier, AdminSubRole::Content]
                    .into_iter()
                    .collect(),
                apps: authz::AdminApp::ALL.into_iter().collect(),
                staff_nik: Some(Sensitive::new("9900000000000007".into())),
            },
        )
        .await
        .unwrap()
        .account_id;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(
        env.deleted(id).await,
        (true, Some("idp_provisioning_failed".into()))
    );
    assert!(env.active_roles(id).await.is_empty());
    let nik: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT staff_nik_bidx FROM app.account WHERE id = $1")
            .bind(id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert!(nik.is_none(), "NIK staf dikosongkan");
    let evs = env.audit(id).await;
    let released: Vec<Value> = evs
        .iter()
        .filter(|e| e["event_code"] == "e_11" && e["actor_type"] == "system")
        .cloned()
        .collect();
    assert_eq!(released.len(), 2, "{evs:?}");
    audit_support::assert_events_complete(&released, &["e_11"]);
    let raw = serde_json::to_string(&evs).unwrap();
    assert!(!raw.contains(&mail) && !raw.contains("9900000000000007"));
}
