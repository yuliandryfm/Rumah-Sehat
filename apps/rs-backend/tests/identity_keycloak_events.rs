//! F1-T34 (T1; ADR-009 butir 2, ADR-011 butir 10, PRD §7.1-§7.3): pengambil event Keycloak E-01-E-04 ke
//! `audit_outbox` lewat `audit::in_audited_tx`, satu pengambil aktif (kunci 7001002), posisi baca tahan
//! restart, tanpa duplikasi, tanpa email/token/ID sesi di payload, dan peringatan keterlambatan.
//!
//! Keycloak di test ini adalah tiruan Admin REST yang setia di 127.0.0.1 (proses test): bentuk JSON event
//! disalin dari respons Keycloak 26.8.2 sungguhan (SRC-621, termasuk `details.username` = email,
//! `token_id`, `refresh_token_id`, `reason`), semantik parameter `type`/`dateFrom`/`dateTo`/`direction`/
//! `first`/`max` mengikuti kode sumber `RealmAdminResource` dan `JpaEventQuery` 26.8.2 (SRC-620): urutan
//! hanya menurut `time` (seri disusun berbeda per permintaan supaya pemecah seri tidak diandalkan),
//! `type` tak dikenal -> 500, token tanpa izin -> 401. Perilaku klien layanan terhadap Keycloak
//! sungguhan (hak minimum, cakupan `kc-admin-api`) diuji `scripts/keycloak-check.sh`.
//!
//! PostgreSQL 18 sekali pakai dari `scripts/db-ephemeral.sh`; tanpa variabel `RS_TEST_DB_*` test GAGAL.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod audit_support;
mod common;
mod idp_cursor_support;
mod valkey_support;

use authn::Realm;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use foundation::{Clock, FixedClock, Sensitive, Uuid, new_id};
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use observability::{EnvSource, LogLevel};
use platform_jobs::lock::{RS_KEYCLOAK_EVENT_PULLER, RS_PRIVACY_WORKER};
use platform_jobs::{LockAttempt, SingletonLock};
use rs_backend::modules::identity::api::{
    AccountDirectory, IdpRealm, KeycloakAddress, KeycloakClient, KeycloakError, PullError,
    PullOptions, Puller, RealmCredential,
};
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use time::macros::datetime;

/// Test berbagi tabel posisi baca per realm dan tanda terima: dijalankan satu per satu, sehingga penanda `since`
/// per test juga memisahkan baris `audit_outbox` antartest di berkas ini.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const NOW: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const CLIENT_ID: &str = "rs-backend-event-reader";
const SECRET_PASIEN: &str = "rahasia-uji-pasien-0123456789abcdef";
const SECRET_ADMIN: &str = "rahasia-uji-admin-0123456789abcdef";
const SECRET_KORPORAT: &str = "rahasia-uji-korporat-0123456789abcdef";
const SECRET_NAKES: &str = "rahasia-uji-nakes-0123456789abcdef";
const HR_EMAIL: &str = "hr.uji@example.invalid";
const FORMER_HR_EMAIL: &str = "hr.lama.uji@example.invalid";
const PATIENT_EMAIL: &str = "budi.uji@example.invalid";
const UNKNOWN_EMAIL: &str = "tidak.terdaftar@example.invalid";
const ADMIN_EMAIL: &str = "admin.uji@example.invalid";
const TOKEN_ID: &str = "onrtro:94a37201-2b5f-7e8e-aff1-64fda8203d40";
const REFRESH_TOKEN_ID: &str = "ca30a31c-2f6d-9af7-3c23-6766b3f8931a";
const SESSION_ID: &str = "YK9dKN5WZg0tGfmg2RvbYtzf";
const REASON_TEXT: &str = "Error when attempting to send the email to the server. More information is available in the server log.";

// ------------------------------------------------------------------------------------ tiruan Keycloak

/// Nama `EventType` Keycloak 26.8.2 yang dipakai fixture (SRC-622); nama lain -> HTTP 500 seperti
/// `EventType.valueOf`.
const KNOWN_TYPES: &[&str] = &[
    "LOGIN",
    "LOGIN_ERROR",
    "LOGOUT",
    "LOGOUT_ERROR",
    "REGISTER",
    "REGISTER_ERROR",
    "CODE_TO_TOKEN",
    "CLIENT_LOGIN",
    "CLIENT_LOGIN_ERROR",
    "UPDATE_PASSWORD",
    "UPDATE_PASSWORD_ERROR",
    "UPDATE_TOTP",
    "UPDATE_TOTP_ERROR",
    "REMOVE_TOTP",
    "REMOVE_TOTP_ERROR",
    "UPDATE_CREDENTIAL",
    "UPDATE_CREDENTIAL_ERROR",
    "REMOVE_CREDENTIAL",
    "REMOVE_CREDENTIAL_ERROR",
    "RESET_PASSWORD",
    "RESET_PASSWORD_ERROR",
    "SEND_RESET_PASSWORD",
    "SEND_RESET_PASSWORD_ERROR",
    "USER_DISABLED_BY_TEMPORARY_LOCKOUT",
    "USER_DISABLED_BY_PERMANENT_LOCKOUT",
    "VERIFY_EMAIL",
];

#[derive(Default)]
struct FakeKc {
    events: Mutex<HashMap<String, Vec<Value>>>,
    secrets: Mutex<HashMap<String, String>>,
    tokens: Mutex<HashSet<String>>,
    down: AtomicBool,
    /// Bila > 0: permintaan event ke-N dan seterusnya dijawab 503.
    fail_from_request: AtomicUsize,
    event_requests: AtomicUsize,
    token_requests: AtomicUsize,
}

type Fake = Arc<FakeKc>;

fn kc_json(status: StatusCode, v: Value) -> Response {
    (
        status,
        [("content-type", "application/json")],
        v.to_string(),
    )
        .into_response()
}

fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let h = std::str::from_utf8(&b[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(h, 16).unwrap());
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap()
}

fn pairs(s: &str) -> Vec<(String, String)> {
    s.split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (pct_decode(k), pct_decode(v))
        })
        .collect()
}

async fn token(State(kc): State<Fake>, Path(realm): Path<String>, body: Bytes) -> Response {
    if kc.down.load(Ordering::SeqCst) {
        return kc_json(StatusCode::SERVICE_UNAVAILABLE, json!({}));
    }
    kc.token_requests.fetch_add(1, Ordering::SeqCst);
    let form: HashMap<String, String> = pairs(std::str::from_utf8(&body).unwrap())
        .into_iter()
        .collect();
    let ok = form.get("grant_type").map(String::as_str) == Some("client_credentials")
        && form.get("client_id").map(String::as_str) == Some(CLIENT_ID)
        && kc.secrets.lock().unwrap().get(&realm) == form.get("client_secret");
    if !ok {
        return kc_json(
            StatusCode::UNAUTHORIZED,
            json!({"error": "unauthorized_client", "error_description": "Invalid client or Invalid client credentials"}),
        );
    }
    let t = format!("{realm}.{}", new_id());
    kc.tokens.lock().unwrap().insert(t.clone());
    kc_json(
        StatusCode::OK,
        json!({"access_token": t, "expires_in": 300, "refresh_expires_in": 0, "token_type": "Bearer",
               "not-before-policy": 0, "scope": "email profile kc-admin-api"}),
    )
}

/// `DateUtil.toStartOfDay`/`toEndOfDay` Keycloak 26.8.2: `yyyy-MM-dd` (UTC) atau milidetik epoch.
fn date_param(v: &str, end: bool) -> Option<i64> {
    if v.contains('-') {
        let mut it = v.split('-');
        let (y, m, d) = (
            it.next()?.parse().ok()?,
            it.next()?.parse::<u8>().ok()?,
            it.next()?.parse().ok()?,
        );
        let date = time::Date::from_calendar_date(y, time::Month::try_from(m).ok()?, d).ok()?;
        let t = if end {
            date.with_hms_milli(23, 59, 59, 999).ok()?
        } else {
            date.midnight()
        };
        Some((t.assume_utc().unix_timestamp_nanos() / 1_000_000) as i64)
    } else {
        v.parse().ok()
    }
}

async fn events(
    State(kc): State<Fake>,
    Path(realm): Path<String>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    if kc.down.load(Ordering::SeqCst) {
        return kc_json(StatusCode::SERVICE_UNAVAILABLE, json!({}));
    }
    let n = kc.event_requests.fetch_add(1, Ordering::SeqCst) + 1;
    let fail_from = kc.fail_from_request.load(Ordering::SeqCst);
    if fail_from > 0 && n >= fail_from {
        return kc_json(StatusCode::SERVICE_UNAVAILABLE, json!({}));
    }
    let bearer = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if !bearer.starts_with(&format!("{realm}.")) || !kc.tokens.lock().unwrap().contains(bearer) {
        return kc_json(
            StatusCode::UNAUTHORIZED,
            json!({"error": "HTTP 401 Unauthorized"}),
        );
    }
    let q = pairs(uri.query().unwrap_or(""));
    let mut types = Vec::new();
    let (mut from, mut to, mut first, mut max, mut asc) = (None, None, 0usize, 100usize, false);
    for (k, v) in &q {
        match k.as_str() {
            "type" => {
                if !KNOWN_TYPES.contains(&v.as_str()) {
                    return kc_json(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        json!({"error": "unknown_error"}),
                    );
                }
                types.push(v.clone());
            }
            "dateFrom" => match date_param(v, false) {
                Some(t) => from = Some(t),
                None => {
                    return kc_json(
                        StatusCode::BAD_REQUEST,
                        json!({"error": "Invalid value for 'dateFrom'"}),
                    );
                }
            },
            "dateTo" => match date_param(v, true) {
                Some(t) => to = Some(t),
                None => {
                    return kc_json(
                        StatusCode::BAD_REQUEST,
                        json!({"error": "Invalid value for 'dateTo'"}),
                    );
                }
            },
            "direction" => match v.as_str() {
                "asc" => asc = true,
                "desc" => asc = false,
                _ => {
                    return kc_json(
                        StatusCode::BAD_REQUEST,
                        json!({"error": "Invalid value for sortDirection"}),
                    );
                }
            },
            "first" => first = v.parse().unwrap(),
            "max" => max = v.parse().unwrap(),
            _ => {}
        }
    }
    let all = kc
        .events
        .lock()
        .unwrap()
        .get(&realm)
        .cloned()
        .unwrap_or_default();
    let mut sel: Vec<Value> = all
        .into_iter()
        .filter(|e| {
            let t = e["time"].as_i64().unwrap();
            (types.is_empty() || types.iter().any(|x| e["type"] == *x))
                && from.is_none_or(|f| t >= f)
                && to.is_none_or(|x| t <= x)
        })
        .collect();
    // Urutan hanya menurut time (JpaEventQuery); seri sengaja disusun berbeda tiap permintaan.
    if n % 2 == 0 {
        sel.reverse();
    }
    sel.sort_by_key(|e| e["time"].as_i64().unwrap());
    if !asc {
        sel.reverse();
    }
    let page: Vec<Value> = sel.into_iter().skip(first).take(max).collect();
    kc_json(StatusCode::OK, Value::Array(page))
}

async fn start_fake() -> (Fake, SocketAddr) {
    let kc: Fake = Arc::new(FakeKc::default());
    kc.secrets
        .lock()
        .unwrap()
        .insert("pasien".into(), SECRET_PASIEN.into());
    kc.secrets
        .lock()
        .unwrap()
        .insert("admin".into(), SECRET_ADMIN.into());
    kc.secrets
        .lock()
        .unwrap()
        .insert("korporat".into(), SECRET_KORPORAT.into());
    kc.secrets
        .lock()
        .unwrap()
        .insert("nakes".into(), SECRET_NAKES.into());
    let app = Router::new()
        .route("/realms/{realm}/protocol/openid-connect/token", post(token))
        .route("/admin/realms/{realm}/events", get(events))
        .with_state(kc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (kc, addr)
}

fn push(kc: &Fake, realm: &str, ev: Value) {
    kc.events
        .lock()
        .unwrap()
        .entry(realm.into())
        .or_default()
        .push(ev);
}

fn ms(t: OffsetDateTime) -> i64 {
    (t.unix_timestamp_nanos() / 1_000_000) as i64
}

/// Event berbentuk EventRepresentation Keycloak 26.8.2 (SRC-621).
fn kc_event(
    time: i64,
    kind: &str,
    user: Option<&str>,
    error: Option<&str>,
    details: Value,
) -> Value {
    let mut e = json!({
        "id": new_id().hyphenated().to_string(),
        "time": time,
        "type": kind,
        "realmId": "5cf927d1-f2b5-4d7b-aa5e-48394f57de41",
        "clientId": "rs-pasien-mobile",
        "ipAddress": "203.0.113.7",
        "details": details,
    });
    if let Some(u) = user {
        e["userId"] = json!(u);
    }
    if let Some(x) = error {
        e["error"] = json!(x);
    }
    e
}

fn login_details(email: &str) -> Value {
    json!({"auth_method": "openid-connect", "token_id": TOKEN_ID, "grant_type": "authorization_code",
           "refresh_token_type": "Refresh", "scope": "openid email profile", "refresh_token_id": REFRESH_TOKEN_ID,
           "code_id": SESSION_ID, "client_auth_method": "client-secret", "username": email,
           "redirect_uri": "id.ruangsehat.pasien.dev:/oauth2redirect"})
}

// ------------------------------------------------------------------------------------ pembantu

fn url(var: &str) -> Sensitive<String> {
    EnvSource::from_process().required_secret(var).unwrap_or_else(|_| {
        panic!("{var} tidak diset: test integrasi wajib lewat `bash scripts/db-ephemeral.sh cargo test ...` (scripts/verify.sh)")
    })
}

async fn pool(var: &str) -> PgPool {
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url(var).expose())
        .await
        .unwrap_or_else(|_| panic!("koneksi {var} gagal"))
}

async fn lock() -> SingletonLock {
    let conn = PgConnection::connect(url("RS_TEST_DB_APP_URL").expose())
        .await
        .unwrap();
    match SingletonLock::try_acquire(conn, RS_KEYCLOAK_EVENT_PULLER)
        .await
        .unwrap()
    {
        LockAttempt::Acquired(l) => l,
        LockAttempt::Busy(_) => panic!("kunci 7001002 dipegang sesi lain"),
    }
}

struct Env {
    app: PgPool,
    relay: PgPool,
    kc: Fake,
    addr: SocketAddr,
    /// Penanda jam DB saat `env()` (KEPUTUSAN-3300, TD-2221): outbox dibaca hanya `created_at >= since`.
    since: String,
    /// Kunci posisi baca test (TD-2300), dilepas saat `Env` dibuang.
    _cursor: idp_cursor_support::CursorGuard,
}

/// Realm yang posisi baca dan tanda terimanya dipakai suite ini (semua realm pengambil).
const SUITE_REALMS: &[&str] = &["pasien", "admin", "nakes", "korporat"];

/// Mengosongkan posisi baca dan tanda terima realm suite ini sambil memegang kunci posisi baca test (TD-2300; kunci
/// dipegang `Env` sampai test selesai, sehingga suite lain di binary paralel menunggu). `audit_outbox` tidak dihapus:
/// tabel itu dipakai bersama suite lain di DB efemeral, jadi pembacaan dibatasi penanda `since`.
async fn env() -> Env {
    let cursor = idp_cursor_support::hold(url("RS_TEST_DB_APP_URL").expose()).await;
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    idp_cursor_support::clear_realms(&app, SUITE_REALMS).await;
    let since: String = sqlx::query_scalar("SELECT now()::text")
        .fetch_one(&relay)
        .await
        .unwrap();
    let (kc, addr) = start_fake().await;
    Env {
        app,
        relay,
        kc,
        addr,
        since,
        _cursor: cursor,
    }
}

fn client(addr: SocketAddr, secret_pasien: &str) -> Arc<KeycloakClient> {
    let mut creds = HashMap::new();
    creds.insert(
        IdpRealm::Pasien,
        RealmCredential {
            client_id: CLIENT_ID.into(),
            secret: Sensitive::new(secret_pasien.into()),
        },
    );
    creds.insert(
        IdpRealm::Admin,
        RealmCredential {
            client_id: CLIENT_ID.into(),
            secret: Sensitive::new(SECRET_ADMIN.into()),
        },
    );
    creds.insert(
        IdpRealm::Korporat,
        RealmCredential {
            client_id: CLIENT_ID.into(),
            secret: Sensitive::new(SECRET_KORPORAT.into()),
        },
    );
    creds.insert(
        IdpRealm::Nakes,
        RealmCredential {
            client_id: CLIENT_ID.into(),
            secret: Sensitive::new(SECRET_NAKES.into()),
        },
    );
    let a: KeycloakAddress = format!("http://{addr}").parse().unwrap();
    Arc::new(KeycloakClient::new(a, Duration::from_secs(5), creds).unwrap())
}

fn options(realms: &[IdpRealm], page_size: usize) -> PullOptions {
    PullOptions {
        realms: realms.to_vec(),
        page_size,
        overlap: time::Duration::seconds(120),
        lag_alert: time::Duration::minutes(5),
    }
}

/// Payload outbox yang dibuat sejak `env()` test ini (tanpa baris suite lain atau run sebelumnya, TD-2221).
async fn outbox(e: &Env) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT payload FROM app.audit_outbox WHERE created_at >= $1::timestamptz \
         ORDER BY occurred_at, id",
    )
    .bind(&e.since)
    .fetch_all(&e.relay)
    .await
    .unwrap()
}

async fn receipts(app: &PgPool) -> i64 {
    sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM app.idp_event_receipt"#)
        .fetch_one(app)
        .await
        .unwrap()
}

async fn position(app: &PgPool, realm: &str) -> Option<i64> {
    sqlx::query_scalar!(
        "SELECT position_ms FROM app.idp_event_cursor WHERE idp_realm = $1",
        realm
    )
    .fetch_optional(app)
    .await
    .unwrap()
}

async fn insert_account(
    app: &PgPool,
    account_type: &str,
    realm: &str,
    subject: &str,
    email: &str,
) -> Uuid {
    let id = new_id();
    let full_name = (account_type == "rs_admin").then_some("Admin Uji");
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, $2, $3, $4, $5, 'active', now(), $6)",
        id, account_type, realm, subject, email, full_name,
    )
    .execute(app)
    .await
    .unwrap();
    id
}

fn capture() -> (MemorySink, tracing::subscriber::DefaultGuard) {
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(
        Component::Worker,
        LogLevel::Info,
        Arc::new(FixedClock::new(NOW)),
    )
    .with_sinks(
        Arc::new(app) as Arc<dyn LogSink>,
        Arc::new(sec.clone()) as Arc<dyn LogSink>,
    );
    (sec, set_default_for_test(layer))
}

fn by_action<'a>(rows: &'a [Value], action: &str) -> Vec<&'a Value> {
    rows.iter().filter(|p| p["action_name"] == action).collect()
}

// ------------------------------------------------------------------------------------ test

#[tokio::test]
async fn events_are_mapped_masked_and_written_once() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let (sec, _guard) = capture();
    let kc_patient = new_id().hyphenated().to_string();
    let kc_admin = new_id().hyphenated().to_string();
    let patient = insert_account(&e.app, "patient", "pasien", &kc_patient, PATIENT_EMAIL).await;
    let admin = insert_account(&e.app, "rs_admin", "admin", &kc_admin, ADMIN_EMAIL).await;
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'verifier') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        admin
    )
    .execute(&e.app)
    .await
    .unwrap();

    let t0 = ms(NOW) - 60_000;
    let p = Some(kc_patient.as_str());
    push(
        &e.kc,
        "pasien",
        kc_event(t0, "LOGIN", p, None, login_details(PATIENT_EMAIL)),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 1,
            "LOGIN_ERROR",
            p,
            Some("invalid_user_credentials"),
            json!({"auth_method": "openid-connect", "username": PATIENT_EMAIL, "redirect_uri": "x"}),
        ),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 2,
            "LOGIN_ERROR",
            None,
            Some("user_not_found"),
            json!({"auth_method": "openid-connect", "username": UNKNOWN_EMAIL}),
        ),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 3,
            "USER_DISABLED_BY_TEMPORARY_LOCKOUT",
            p,
            None,
            json!({}),
        ),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(t0 + 4, "LOGOUT", p, None, json!({"redirect_uri": "x"})),
    );
    // Satu perubahan OTP: Keycloak 26.8.2 memancarkan UPDATE_CREDENTIAL dan salinan usang UPDATE_TOTP.
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 5,
            "UPDATE_CREDENTIAL",
            p,
            None,
            json!({"credential_type": "otp", "username": PATIENT_EMAIL, "custom_required_action": "CONFIGURE_TOTP"}),
        ),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 5,
            "UPDATE_TOTP",
            p,
            None,
            json!({"username": PATIENT_EMAIL}),
        ),
    );
    // Lupa password dengan email gagal terkirim (F1-T36): details berisi email dan teks galat.
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 6,
            "SEND_RESET_PASSWORD_ERROR",
            p,
            Some("email_send_failed"),
            json!({"reason": REASON_TEXT, "email": PATIENT_EMAIL, "username": PATIENT_EMAIL, "auth_method": "openid-connect"}),
        ),
    );
    // Jenis di luar pemetaan: token klien layanan dan pertukaran kode.
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 7,
            "CLIENT_LOGIN",
            None,
            None,
            json!({"token_id": TOKEN_ID, "username": "service-account-rs-backend-event-reader"}),
        ),
    );
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 8,
            "CODE_TO_TOKEN",
            p,
            None,
            json!({"token_id": TOKEN_ID}),
        ),
    );
    let mut adm = kc_event(
        t0 + 9,
        "LOGIN",
        Some(kc_admin.as_str()),
        None,
        login_details(ADMIN_EMAIL),
    );
    adm["clientId"] = json!("rs-backoffice-bff");
    adm["ipAddress"] = json!("2001:db8::17");
    push(&e.kc, "admin", adm);

    let client = client(e.addr, SECRET_PASIEN);
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien, IdpRealm::Admin], 100),
        client,
        clock.now(),
    );
    let mut l = lock().await;
    let res = puller.round(&mut l, &e.app, &clock).await.unwrap();
    let pasien = res
        .iter()
        .find(|(r, _)| *r == IdpRealm::Pasien)
        .unwrap()
        .1
        .clone()
        .unwrap();
    assert_eq!(
        (pasien.fetched, pasien.written, pasien.duplicates),
        (7, 7, 0),
        "{pasien:?}"
    );
    assert_eq!(pasien.position_ms, t0 + 6);

    let rows = outbox(&e).await;
    // F1-T69 (US-1501 AC1–AC2): semua event E-01–E-04 dari IdP lengkap dan bersih, termasuk subjek tidak
    // dikenal (tanpa ID objek) dan penguncian (E-02 hasil gagal).
    audit_support::assert_events_complete(&rows, &["e_01", "e_02", "e_03", "e_04"]);
    let locked = by_action(&rows, "account_locked_temporarily");
    assert_eq!(locked[0]["outcome"], "failure");
    assert_eq!(
        locked[0]["outcome_reason_code"],
        "user_temporarily_disabled"
    );
    assert_eq!(
        rows.len(),
        8,
        "7 event pasien + 1 admin; UPDATE_TOTP, CLIENT_LOGIN, CODE_TO_TOKEN tidak dicatat"
    );

    let login = by_action(&rows, "login");
    let pl = login
        .iter()
        .find(|p| p["source_component"] == "patient_app")
        .unwrap();
    assert_eq!(pl["event_code"], "e_01");
    assert_eq!(pl["actor_type"], "account");
    assert_eq!(
        pl["actor_account_id"],
        json!(patient.hyphenated().to_string())
    );
    assert_eq!(pl["actor_account_type"], "patient");
    assert_eq!(pl["object_type"], "account");
    assert_eq!(pl["object_id"], json!(patient.hyphenated().to_string()));
    assert_eq!(pl["source_ip"], "203.0.113.7");
    assert_eq!(pl["outcome"], "success");
    assert_eq!(
        pl["occurred_at"], "2027-03-01T02:59:00Z",
        "occurred_at = waktu event Keycloak"
    );
    let al = login
        .iter()
        .find(|p| p["source_component"] == "backoffice")
        .unwrap();
    assert_eq!(
        al["actor_account_id"],
        json!(admin.hyphenated().to_string())
    );
    assert_eq!(al["actor_roles"], json!(["verifier"]));
    assert_eq!(al["source_ip"], "2001:db8::17");

    let failed = by_action(&rows, "login_failed");
    assert_eq!(failed.len(), 2);
    let known = failed
        .iter()
        .find(|p| p["actor_type"] == "account")
        .unwrap();
    assert_eq!(
        (
            known["event_code"].as_str(),
            known["outcome_reason_code"].as_str()
        ),
        (Some("e_02"), Some("invalid_user_credentials"))
    );
    let unknown = failed.iter().find(|p| p["actor_type"] == "system").unwrap();
    assert_eq!(unknown["event_code"], "e_02");
    assert_eq!(unknown["outcome"], "failure");
    assert_eq!(unknown["outcome_reason_code"], "user_not_found");
    assert_eq!(unknown["actor_account_id"], Value::Null);
    assert_eq!(unknown["object_id"], Value::Null);
    assert_eq!(unknown["source_ip"], "203.0.113.7");

    assert_eq!(
        by_action(&rows, "account_locked_temporarily")[0]["event_code"],
        "e_02"
    );
    assert_eq!(by_action(&rows, "logout")[0]["event_code"], "e_03");
    let otp = by_action(&rows, "otp_configured");
    assert_eq!(otp.len(), 1, "UPDATE_TOTP usang tidak menggandakan E-04");
    assert_eq!(otp[0]["event_code"], "e_04");
    let reset = by_action(&rows, "password_reset_requested");
    assert_eq!(
        (
            reset[0]["event_code"].as_str(),
            reset[0]["outcome_reason_code"].as_str()
        ),
        (Some("e_04"), Some("email_send_failed"))
    );

    // Field terlarang tidak masuk outbox (PRD §7.3, ADR-005): email, token, ID sesi, teks alasan Keycloak.
    let all = serde_json::to_string(&rows).unwrap();
    for forbidden in [
        PATIENT_EMAIL,
        UNKNOWN_EMAIL,
        ADMIN_EMAIL,
        "@",
        TOKEN_ID,
        REFRESH_TOKEN_ID,
        SESSION_ID,
        "Error when attempting",
        "username",
        "redirect_uri",
        "token_id",
        "service-account",
        kc_patient.as_str(),
        kc_admin.as_str(),
    ] {
        assert!(!all.contains(forbidden), "outbox memuat {forbidden}");
    }
    // Diteruskan juga ke security log (ADR-011 butir 10), tanpa email.
    let log = sec.text();
    assert_eq!(
        log.matches("\"event_type\":\"idp_event\"").count(),
        8,
        "{log}"
    );
    assert!(!log.contains('@') && !log.contains(TOKEN_ID), "{log}");
    assert_eq!(receipts(&e.app).await, 8);

    // Putaran kedua membaca ulang jendela tumpang-tindih: tidak ada yang tercatat dua kali.
    let again = puller.round(&mut l, &e.app, &clock).await.unwrap();
    let r2 = again[0].1.clone().unwrap();
    assert_eq!((r2.written, r2.duplicates), (0, 7), "{r2:?}");
    assert_eq!(outbox(&e).await.len(), 8);
    assert_eq!(
        e.kc.token_requests.load(Ordering::SeqCst),
        2,
        "token disimpan per realm sampai kedaluwarsa"
    );
    l.release().await.unwrap();
}

#[tokio::test]
async fn restart_and_rereads_neither_lose_nor_duplicate_events() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let t0 = ms(NOW) - 30_000;
    // Tujuh event, dua pasang di milidetik yang sama (batas halaman ukuran 2 jatuh di tengah seri).
    let times = [t0, t0 + 1, t0 + 1, t0 + 2, t0 + 3, t0 + 3, t0 + 4];
    let mut ids = Vec::new();
    for t in times {
        let ev = kc_event(
            t,
            "LOGIN_ERROR",
            None,
            Some("user_not_found"),
            json!({"username": UNKNOWN_EMAIL}),
        );
        ids.push(ev["id"].as_str().unwrap().to_string());
        push(&e.kc, "pasien", ev);
    }
    // Keycloak mengembalikan event yang sama dua kali (salinan identik).
    let dup = e.kc.events.lock().unwrap()["pasien"][4].clone();
    push(&e.kc, "pasien", dup);
    let clock = FixedClock::new(NOW);
    let opts = options(&[IdpRealm::Pasien], 2);

    // Proses pertama "mati" di tengah: permintaan event ke-3 dan seterusnya gagal.
    e.kc.fail_from_request.store(3, Ordering::SeqCst);
    let mut first = Puller::new(opts.clone(), client(e.addr, SECRET_PASIEN), clock.now());
    let mut l = lock().await;
    let res = first.round(&mut l, &e.app, &clock).await.unwrap();
    assert_eq!(
        res[0].1,
        Err(PullError::Keycloak(KeycloakError::Status(503)))
    );
    let partial = outbox(&e).await.len();
    assert!(
        partial > 0 && partial < 7,
        "sebagian tertulis sebelum gagal: {partial}"
    );
    let saved = position(&e.app, "pasien").await.unwrap();
    assert!(
        saved >= t0 && saved < t0 + 4,
        "posisi tersimpan per halaman: {saved}"
    );
    l.release().await.unwrap();
    drop(first);

    // Proses baru (restart): melanjutkan dari posisi tersimpan.
    e.kc.fail_from_request.store(0, Ordering::SeqCst);
    let mut second = Puller::new(opts.clone(), client(e.addr, SECRET_PASIEN), clock.now());
    let mut l = lock().await;
    let r = second.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!(r.position_ms, t0 + 4);
    assert_eq!(
        outbox(&e).await.len(),
        7,
        "tepat tujuh: tanpa kehilangan, tanpa duplikat"
    );
    assert_eq!(receipts(&e.app).await, 7);

    // Event yang commit terlambat dengan waktu di dalam jendela tumpang-tindih tetap terambil sekali.
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0 + 2,
            "LOGIN_ERROR",
            None,
            Some("user_not_found"),
            json!({}),
        ),
    );
    let r = second.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!(r.written, 1, "{r:?}");
    let r = second.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!(r.written, 0, "{r:?}");
    assert_eq!(outbox(&e).await.len(), 8);

    // Halaman penuh yang seluruhnya di satu milidetik tetap diselesaikan.
    for _ in 0..5 {
        push(
            &e.kc,
            "pasien",
            kc_event(t0 + 10, "LOGOUT", None, None, json!({})),
        );
    }
    let r = second.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!((r.written, r.position_ms), (5, t0 + 10), "{r:?}");
    assert_eq!(outbox(&e).await.len(), 13);
    l.release().await.unwrap();
}

#[tokio::test]
async fn keycloak_unavailable_warns_without_losing_position() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let (sec, _guard) = capture();
    let t0 = ms(NOW) - 10_000;
    push(
        &e.kc,
        "pasien",
        kc_event(t0, "LOGOUT", None, None, json!({})),
    );
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    let mut l = lock().await;
    puller.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!(position(&e.app, "pasien").await, Some(t0));

    // Keycloak tidak tersedia: galat per realm, peringatan, posisi tetap.
    e.kc.down.store(true, Ordering::SeqCst);
    push(
        &e.kc,
        "pasien",
        kc_event(t0 + 5, "LOGOUT", None, None, json!({})),
    );
    clock.advance(time::Duration::minutes(1));
    let res = puller.round(&mut l, &e.app, &clock).await.unwrap();
    assert!(
        matches!(res[0].1, Err(PullError::Keycloak(_))),
        "{:?}",
        res[0].1
    );
    assert_eq!(position(&e.app, "pasien").await, Some(t0));
    let log = sec.text();
    assert!(
        log.contains("\"event_type\":\"idp_event_pull_failed\"")
            && log.contains("\"stage\":\"keycloak_unavailable\""),
        "{log}"
    );
    assert!(
        !log.contains("idp_event_pull_delayed"),
        "belum lewat ambang 5 menit"
    );

    // Lewat ambang keterlambatan 5 menit sejak putaran terakhir yang berhasil.
    clock.advance(time::Duration::minutes(5));
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    let log = sec.text();
    assert!(
        log.contains("\"event_type\":\"idp_event_pull_delayed\"")
            && log.contains("\"realm\":\"pasien\""),
        "{log}"
    );
    assert_eq!(position(&e.app, "pasien").await, Some(t0));
    assert_eq!(outbox(&e).await.len(), 1);

    // Pulih: event yang tertahan terambil, tanpa kehilangan.
    e.kc.down.store(false, Ordering::SeqCst);
    let r = puller.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!((r.written, r.position_ms), (1, t0 + 5));
    assert_eq!(outbox(&e).await.len(), 2);

    // Kredensial klien salah: ditolak endpoint token, tidak ada event yang ditulis, posisi tetap.
    push(
        &e.kc,
        "pasien",
        kc_event(t0 + 9, "LOGOUT", None, None, json!({})),
    );
    let mut wrong = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, "rahasia-salah"),
        clock.now(),
    );
    let res = wrong.round(&mut l, &e.app, &clock).await.unwrap();
    assert_eq!(
        res[0].1,
        Err(PullError::Keycloak(KeycloakError::Token(401)))
    );
    assert!(sec.text().contains("\"stage\":\"keycloak_auth\""));
    assert!(!sec.text().contains("rahasia-salah") && !sec.text().contains(SECRET_PASIEN));
    assert_eq!(position(&e.app, "pasien").await, Some(t0 + 5));
    assert_eq!(outbox(&e).await.len(), 2);
    l.release().await.unwrap();
}

#[tokio::test]
async fn single_active_puller_and_wrong_lock_is_rejected() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let l = lock().await;
    let other = PgConnection::connect(url("RS_TEST_DB_APP_URL").expose())
        .await
        .unwrap();
    assert!(matches!(
        SingletonLock::try_acquire(other, RS_KEYCLOAK_EVENT_PULLER)
            .await
            .unwrap(),
        LockAttempt::Busy(_)
    ));
    let conn = PgConnection::connect(url("RS_TEST_DB_APP_URL").expose())
        .await
        .unwrap();
    let LockAttempt::Acquired(mut foreign) = SingletonLock::try_acquire(conn, RS_PRIVACY_WORKER)
        .await
        .unwrap()
    else {
        panic!("kunci uji lain dipegang")
    };
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    assert_eq!(
        puller
            .round(&mut foreign, &e.app, &clock)
            .await
            .unwrap_err(),
        PullError::WrongLock
    );
    assert_eq!(e.kc.event_requests.load(Ordering::SeqCst), 0);
    foreign.release().await.unwrap();
    l.release().await.unwrap();
}

#[tokio::test]
async fn invalid_event_stops_the_realm_without_skipping_it() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let (sec, _guard) = capture();
    let t0 = ms(NOW) - 20_000;
    push(
        &e.kc,
        "pasien",
        kc_event(t0, "LOGOUT", None, None, json!({})),
    );
    let mut bad = kc_event(
        t0 + 1,
        "LOGIN_ERROR",
        None,
        Some("user_not_found"),
        json!({}),
    );
    bad["ipAddress"] = json!("bukan-alamat-ip");
    push(&e.kc, "pasien", bad);
    push(
        &e.kc,
        "pasien",
        kc_event(t0 + 2, "LOGOUT", None, None, json!({})),
    );
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    let mut l = lock().await;
    let res = puller.round(&mut l, &e.app, &clock).await.unwrap();
    assert_eq!(res[0].1, Err(PullError::InvalidEvent("ipAddress")));
    assert_eq!(
        position(&e.app, "pasien").await,
        None,
        "posisi tidak maju melewati event yang gagal"
    );
    assert_eq!(
        outbox(&e).await.len(),
        1,
        "event sebelum event rusak tercatat, sesudahnya tidak"
    );
    assert!(
        sec.text().contains("\"stage\":\"invalid_event\""),
        "{}",
        sec.text()
    );
    assert!(!sec.text().contains("bukan-alamat-ip"));
    l.release().await.unwrap();
}

/// F1-T65 (US-208 AC1/AC4): login pertama yang berhasil di realm `admin` mengaktifkan akun admin yang menunggu
/// aktivasi, dengan E-10 `admin_account_activated` di transaksi yang sama dengan E-01. Login gagal, login
/// kedua, dan akun admin nonaktif tidak berubah.
#[tokio::test]
async fn first_admin_login_activates_pending_admin_account() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let pending_kc = new_id().hyphenated().to_string();
    let inactive_kc = new_id().hyphenated().to_string();
    let pending = insert_account(&e.app, "rs_admin", "admin", &pending_kc, ADMIN_EMAIL).await;
    let inactive = insert_account(&e.app, "rs_admin", "admin", &inactive_kc, ADMIN_EMAIL).await;
    for (id, st) in [(pending, "pending_activation"), (inactive, "inactive")] {
        sqlx::query!("UPDATE app.account SET status = $2 WHERE id = $1", id, st)
            .execute(&e.app)
            .await
            .unwrap();
    }
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'super_admin') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        pending
    )
    .execute(&e.app)
    .await
    .unwrap();
    let t0 = ms(NOW) - 60_000;
    let pk = Some(pending_kc.as_str());
    let admin_login = |t: i64, user: Option<&str>, err: Option<&str>| {
        let kind = if err.is_some() {
            "LOGIN_ERROR"
        } else {
            "LOGIN"
        };
        let mut ev = kc_event(t, kind, user, err, login_details(ADMIN_EMAIL));
        ev["clientId"] = json!("rs-backoffice-bff");
        ev
    };
    push(
        &e.kc,
        "admin",
        admin_login(t0, pk, Some("invalid_user_credentials")),
    );
    push(
        &e.kc,
        "admin",
        admin_login(t0 + 1, Some(inactive_kc.as_str()), None),
    );
    push(&e.kc, "admin", admin_login(t0 + 2, pk, None));
    push(&e.kc, "admin", admin_login(t0 + 3, pk, None));

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Admin], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    for (id, want) in [(pending, "active"), (inactive, "inactive")] {
        let st = sqlx::query_scalar!("SELECT status FROM app.account WHERE id = $1", id)
            .fetch_one(&e.app)
            .await
            .unwrap();
        assert_eq!(st, want);
    }
    let rows = outbox(&e).await;
    audit_support::assert_events_complete(&rows, &["e_01", "e_02", "e_10"]);
    let activated = by_action(&rows, "admin_account_activated");
    assert_eq!(activated.len(), 1, "hanya login pertama yang berhasil");
    let a = activated[0];
    assert_eq!(a["event_code"], "e_10");
    assert_eq!(a["object_id"], pending.to_string());
    assert_eq!(a["actor_account_id"], pending.to_string());
    assert_eq!(a["before_values"]["status"], "pending_activation");
    assert_eq!(a["after_values"]["status"], "active");
    assert_eq!(a["source_ip"], "203.0.113.7");
    assert_eq!(by_action(&rows, "login").len(), 3);
    assert!(!serde_json::to_string(&rows).unwrap().contains(ADMIN_EMAIL));
}

/// KEPUTUSAN-752 satu nomor (TD-460): event `UPDATE_CREDENTIAL` `credential_type=rs-wa-phone` sukses (rs-wa-enroll
/// mengikat nomor WhatsApp saat aktivasi atau pemulihan) untuk akun pasien mencatat tepat satu niat `sync_wa_phone`
/// (tujuan `wa_phone_sync`, realm `pasien`, tanpa niat asal) beserta jobnya, di transaksi event itu. NEGATIF: event
/// gagal pengikatan, perubahan kredensial lain, dan event yang diputar ulang tidak mencatat niat; event tidak membawa
/// nomor, jadi niat dan job juga tidak.
#[tokio::test]
async fn whatsapp_binding_event_records_one_phone_sync_intent_for_the_patient_only() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let bound_kc = new_id().hyphenated().to_string();
    let failed_kc = new_id().hyphenated().to_string();
    let otp_kc = new_id().hyphenated().to_string();
    let email = "pasien-nomor@example.com";
    let bound = insert_account(&e.app, "patient", "pasien", &bound_kc, email).await;
    let failed = insert_account(&e.app, "patient", "pasien", &failed_kc, email).await;
    let otp = insert_account(&e.app, "patient", "pasien", &otp_kc, email).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'pending_activation' WHERE id = $1",
        bound
    )
    .execute(&e.app)
    .await
    .unwrap();
    let t0 = ms(NOW) - 60_000;
    let enroll = |t: i64, kind: &str, user: &str, err: Option<&str>, credential: &str| {
        kc_event(
            t,
            kind,
            Some(user),
            err,
            json!({"credential_type": credential, "custom_required_action": "rs-wa-enroll",
                   "rs_wa_enroll": "activation", "username": email}),
        )
    };
    let ok = enroll(t0, "UPDATE_CREDENTIAL", &bound_kc, None, "rs-wa-phone");
    push(&e.kc, "pasien", ok.clone());
    // Diputar ulang (ID event sama): tanda terima duplikat, tanpa niat kedua.
    push(&e.kc, "pasien", ok);
    push(
        &e.kc,
        "pasien",
        enroll(
            t0 + 1,
            "UPDATE_CREDENTIAL_ERROR",
            &failed_kc,
            Some("invalid_user_credentials"),
            "rs-wa-phone",
        ),
    );
    push(
        &e.kc,
        "pasien",
        enroll(t0 + 2, "UPDATE_CREDENTIAL", &otp_kc, None, "otp"),
    );

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    let intents = |account: Uuid| {
        let pool = e.app.clone();
        async move {
            sqlx::query_as::<_, (String, String, String, Option<Uuid>)>(
                "SELECT operation, purpose, idp_realm, origin_intent_id FROM app.idp_provisioning_intent \
                  WHERE account_id = $1 AND operation = 'sync_wa_phone'",
            )
            .bind(account)
            .fetch_all(&pool)
            .await
            .unwrap()
        }
    };
    assert_eq!(
        intents(bound).await,
        vec![(
            "sync_wa_phone".to_string(),
            "wa_phone_sync".to_string(),
            "pasien".to_string(),
            None
        )]
    );
    assert!(intents(failed).await.is_empty());
    assert!(intents(otp).await.is_empty());
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.job j JOIN app.idp_provisioning_intent i \
           ON j.payload->>'intent_id' = i.id::text \
          WHERE i.account_id = $1 AND j.job_type = 'idp_sync_wa_phone'",
    )
    .bind(bound)
    .fetch_one(&e.app)
    .await
    .unwrap();
    assert_eq!(jobs, 1);
    let rows = outbox(&e).await;
    let mine: Vec<&Value> = rows
        .iter()
        .filter(|r| r["object_id"] == bound.to_string())
        .collect();
    // Event sukses akun ini sekali (duplikat tidak ditulis ulang); event gagal pengikatan akun lain tetap tercatat
    // dengan aksi yang sama dan hasil gagal, tetapi tanpa niat.
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0]["event_code"], "e_04");
    assert_eq!(mine[0]["action_name"], "wa_phone_bound");
    let bound_actions = by_action(&rows, "wa_phone_bound");
    assert_eq!(bound_actions.len(), 2, "{bound_actions:?}");
    assert!(
        bound_actions
            .iter()
            .any(|r| r["object_id"] == failed.to_string() && r["outcome"] == "failure"),
        "{bound_actions:?}"
    );
}

/// F1-T50 (US-101 AC2, AC5): login pertama yang berhasil di realm `pasien` mengaktifkan akun pasien yang menunggu
/// aktivasi ("email belum diverifikasi"), dengan E-10 `patient_account_activated` di transaksi yang sama dengan
/// E-01. Login gagal, login kedua, akun nonaktif, dan akun admin dengan subjek yang sama di realm lain tidak
/// berubah.
#[tokio::test]
async fn first_patient_login_activates_pending_patient_account() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let pending_kc = new_id().hyphenated().to_string();
    let inactive_kc = new_id().hyphenated().to_string();
    let email = "pasien-aktivasi@example.com";
    let pending = insert_account(&e.app, "patient", "pasien", &pending_kc, email).await;
    let inactive = insert_account(&e.app, "patient", "pasien", &inactive_kc, email).await;
    for (id, st) in [(pending, "pending_activation"), (inactive, "inactive")] {
        sqlx::query!("UPDATE app.account SET status = $2 WHERE id = $1", id, st)
            .execute(&e.app)
            .await
            .unwrap();
    }
    let t0 = ms(NOW) - 60_000;
    let pk = Some(pending_kc.as_str());
    let login = |t: i64, user: Option<&str>, err: Option<&str>| {
        let kind = if err.is_some() {
            "LOGIN_ERROR"
        } else {
            "LOGIN"
        };
        let mail = if user == Some(inactive_kc.as_str()) {
            "nakes-nonaktif@example.com"
        } else {
            email
        };
        let mut ev = kc_event(t, kind, user, err, login_details(mail));
        ev["clientId"] = json!("rs-pasien-mobile");
        ev
    };
    push(
        &e.kc,
        "pasien",
        login(t0, pk, Some("invalid_user_credentials")),
    );
    push(
        &e.kc,
        "pasien",
        login(t0 + 1, Some(inactive_kc.as_str()), None),
    );
    push(&e.kc, "pasien", login(t0 + 2, pk, None));
    push(&e.kc, "pasien", login(t0 + 3, pk, None));

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    for (id, want) in [(pending, "active"), (inactive, "inactive")] {
        let st = sqlx::query_scalar!("SELECT status FROM app.account WHERE id = $1", id)
            .fetch_one(&e.app)
            .await
            .unwrap();
        assert_eq!(st, want);
    }
    let rows = outbox(&e).await;
    let mine: Vec<Value> = rows
        .iter()
        .filter(|r| r["object_id"] == pending.to_string() || r["object_id"] == inactive.to_string())
        .cloned()
        .collect();
    audit_support::assert_events_complete(&mine, &["e_01", "e_02", "e_10"]);
    let activated = by_action(&mine, "patient_account_activated");
    assert_eq!(activated.len(), 1, "hanya login pertama yang berhasil");
    let a = activated[0];
    assert_eq!(a["event_code"], "e_10");
    assert_eq!(a["object_id"], pending.to_string());
    assert_eq!(a["before_values"]["status"], "pending_activation");
    assert_eq!(a["after_values"]["status"], "active");
    assert!(!serde_json::to_string(&mine).unwrap().contains(email));
}

/// US-202 B2 (TD-715): login pertama yang berhasil di realm `nakes` mengaktifkan akun tenaga kesehatan yang menunggu
/// aktivasi, dengan E-10 `health_worker_account_activated` bertenant klinik penaung di transaksi yang sama dengan E-01.
/// Status verifikasi profil tidak berubah (US-202 AC2). Login gagal, login kedua, dan akun nonaktif tidak berubah.
#[tokio::test]
async fn first_health_worker_login_activates_pending_account_with_clinic_tenant() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let pending_kc = new_id().hyphenated().to_string();
    let inactive_kc = new_id().hyphenated().to_string();
    let email = "nakes-aktivasi@example.com";
    let pending = insert_account(&e.app, "health_worker", "nakes", &pending_kc, email).await;
    let inactive = insert_account(
        &e.app,
        "health_worker",
        "nakes",
        &inactive_kc,
        "nakes-nonaktif@example.com",
    )
    .await;
    let clinic = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, 'Klinik Event Sintetis', 'Klinik Event Sintetis', 'clinic', 'Jl. Uji', 'DKI Jakarta', \
                 'Jakarta Selatan', 'Asia/Jakarta', 'rme_minimal', 'active', 'not_started', now())",
    )
    .bind(clinic)
    .execute(&e.app)
    .await
    .unwrap();
    let profile = new_id();
    sqlx::query(
        "INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) \
         VALUES ($1, $2, $3, 'dr. Event Sintetis', 'doctor', 'pending')",
    )
    .bind(profile)
    .bind(pending)
    .bind(clinic)
    .execute(&e.app)
    .await
    .unwrap();
    for (id, st) in [(pending, "pending_activation"), (inactive, "inactive")] {
        sqlx::query!("UPDATE app.account SET status = $2 WHERE id = $1", id, st)
            .execute(&e.app)
            .await
            .unwrap();
    }
    let t0 = ms(NOW) - 60_000;
    let pk = Some(pending_kc.as_str());
    let login = |t: i64, user: Option<&str>, err: Option<&str>| {
        let kind = if err.is_some() {
            "LOGIN_ERROR"
        } else {
            "LOGIN"
        };
        let mail = if user == Some(inactive_kc.as_str()) {
            "nakes-nonaktif@example.com"
        } else {
            email
        };
        let mut ev = kc_event(t, kind, user, err, login_details(mail));
        ev["clientId"] = json!("rs-nakes-mobile");
        ev
    };
    push(
        &e.kc,
        "nakes",
        login(t0, pk, Some("invalid_user_credentials")),
    );
    push(
        &e.kc,
        "nakes",
        login(t0 + 1, Some(inactive_kc.as_str()), None),
    );
    push(&e.kc, "nakes", login(t0 + 2, pk, None));
    push(&e.kc, "nakes", login(t0 + 3, pk, None));

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Nakes], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    for (id, want) in [(pending, "active"), (inactive, "inactive")] {
        let st = sqlx::query_scalar!("SELECT status FROM app.account WHERE id = $1", id)
            .fetch_one(&e.app)
            .await
            .unwrap();
        assert_eq!(st, want);
    }
    let verification: String =
        sqlx::query_scalar("SELECT verification_status FROM app.health_worker WHERE id = $1")
            .bind(profile)
            .fetch_one(&e.app)
            .await
            .unwrap();
    assert_eq!(verification, "pending", "verifikasi profil tidak berubah");
    let rows = outbox(&e).await;
    let mine: Vec<Value> = rows
        .iter()
        .filter(|r| r["object_id"] == pending.to_string() || r["object_id"] == inactive.to_string())
        .cloned()
        .collect();
    audit_support::assert_events_complete(&mine, &["e_01", "e_02", "e_10"]);
    let activated = by_action(&mine, "health_worker_account_activated");
    assert_eq!(activated.len(), 1, "hanya login pertama yang berhasil");
    let a = activated[0];
    assert_eq!(a["event_code"], "e_10");
    assert_eq!(a["object_id"], pending.to_string());
    assert_eq!(a["actor_account_id"], pending.to_string());
    assert_eq!(a["tenant_id"], clinic.to_string());
    assert_eq!(a["before_values"]["status"], "pending_activation");
    assert_eq!(a["after_values"]["status"], "active");
    assert!(!serde_json::to_string(&mine).unwrap().contains(email));
}

/// Perusahaan sintetis; `revoked` = keanggotaan HR `account` sudah dicabut (hapus lunak).
async fn bind_hr(app: &PgPool, account: Uuid, revoked: bool) -> Uuid {
    let company = new_id();
    let digits = |n: usize| -> String {
        let tail = new_id().as_u128().to_string();
        format!("99{}", &tail[tail.len() - (n - 2)..])
    };
    sqlx::query(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, 'PT Event Sintetis', $2, $3, 'Jl. Event Sintetis', '0210000008', 'active', 'created_by_admin')",
    )
    .bind(company)
    .bind(digits(13))
    .bind(digits(16))
    .execute(app)
    .await
    .unwrap();
    let deleted_at = revoked.then_some(NOW);
    sqlx::query(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, deleted_at, deleted_by, delete_reason) \
         VALUES ($1, $2, $3, $4, CASE WHEN $4 IS NULL THEN NULL ELSE $2 END, \
                 CASE WHEN $4 IS NULL THEN NULL ELSE 'deactivated_by_corporate_hr' END)",
    )
    .bind(new_id())
    .bind(account)
    .bind(company)
    .bind(deleted_at)
    .execute(app)
    .await
    .unwrap();
    company
}

// trace: F1-T109 (US-1501 AC1-AC2, US-1904 audit E-01-E-04, KEPUTUSAN-380/381): realm `korporat` ikut diambil;
// login, login gagal, perubahan kredensial (password dan TOTP saat aktivasi), dan logout HR menjadi E-01-E-04
// dengan komponen member area korporat dan tenant = perusahaan HR (keanggotaan aktif, atau terakhir bila sudah
// dicabut). Subjek tidak dikenal tanpa tenant. Tanpa email, ID token, atau ID sesi di payload.
#[tokio::test]
async fn hr_events_from_korporat_realm_are_recorded_with_the_company_as_tenant() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let kc_hr = new_id().hyphenated().to_string();
    let kc_former = new_id().hyphenated().to_string();
    let hr = insert_account(&e.app, "corporate_admin", "korporat", &kc_hr, HR_EMAIL).await;
    let former = insert_account(
        &e.app,
        "corporate_admin",
        "korporat",
        &kc_former,
        FORMER_HR_EMAIL,
    )
    .await;
    let company = bind_hr(&e.app, hr, false).await;
    let former_company = bind_hr(&e.app, former, true).await;

    let t0 = ms(NOW) - 60_000;
    let h = Some(kc_hr.as_str());
    let korporat = |mut ev: Value| {
        ev["clientId"] = json!("rs-korporat-bff");
        ev
    };
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(t0, "LOGIN", h, None, login_details(HR_EMAIL))),
    );
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(
            t0 + 1,
            "UPDATE_CREDENTIAL",
            h,
            None,
            json!({"credential_type": "password", "username": HR_EMAIL}),
        )),
    );
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(
            t0 + 2,
            "UPDATE_CREDENTIAL",
            h,
            None,
            json!({"credential_type": "otp", "username": HR_EMAIL, "custom_required_action": "CONFIGURE_TOTP"}),
        )),
    );
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(
            t0 + 3,
            "LOGIN_ERROR",
            Some(kc_former.as_str()),
            Some("user_disabled"),
            json!({"auth_method": "openid-connect", "username": FORMER_HR_EMAIL, "redirect_uri": "x"}),
        )),
    );
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(
            t0 + 4,
            "LOGIN_ERROR",
            None,
            Some("user_not_found"),
            json!({"auth_method": "openid-connect", "username": UNKNOWN_EMAIL, "redirect_uri": "x"}),
        )),
    );
    push(
        &e.kc,
        "korporat",
        korporat(kc_event(
            t0 + 5,
            "LOGOUT",
            h,
            None,
            json!({"redirect_uri": "x"}),
        )),
    );

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    let rows = outbox(&e).await;
    let actions: Vec<&str> = rows
        .iter()
        .map(|p| p["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "login",
            "password_changed",
            "otp_configured",
            "login_failed",
            "login_failed",
            "logout"
        ],
        "{rows:?}"
    );
    let hr_id = hr.to_string();
    let of_hr: Vec<Value> = rows
        .iter()
        .filter(|p| p["object_id"] == hr_id.as_str())
        .cloned()
        .collect();
    assert_eq!(of_hr.len(), 4);
    let raw = [
        HR_EMAIL,
        FORMER_HR_EMAIL,
        UNKNOWN_EMAIL,
        TOKEN_ID,
        REFRESH_TOKEN_ID,
        SESSION_ID,
        kc_hr.as_str(),
        kc_former.as_str(),
    ];
    let tenant = company.to_string();
    audit_support::assert_corporate_events_clean(
        &of_hr,
        &["e_01", "e_03", "e_04"],
        Some(&tenant),
        &raw,
    );
    for p in &of_hr {
        assert_eq!(p["actor_account_type"], "corporate_admin");
        assert_eq!(p["source_component"], "corporate_portal");
        assert_eq!(p["source_ip"], "203.0.113.7");
    }
    let e04: Vec<&Value> = of_hr.iter().filter(|p| p["event_code"] == "e_04").collect();
    assert_eq!(e04.len(), 2, "password dan TOTP saat aktivasi = E-04");
    // HR yang keanggotaannya sudah dicabut: tenant = perusahaan terakhirnya.
    let former_rows: Vec<Value> = rows
        .iter()
        .filter(|p| p["object_id"] == former.to_string().as_str())
        .cloned()
        .collect();
    assert_eq!(former_rows.len(), 1);
    assert_eq!(former_rows[0]["outcome_reason_code"], "user_disabled");
    let former_tenant = former_company.to_string();
    audit_support::assert_corporate_events_clean(
        &former_rows,
        &["e_02"],
        Some(&former_tenant),
        &raw,
    );
    // Subjek tidak dikenal: aktor sistem, tanpa objek dan tanpa tenant.
    let unknown: Vec<Value> = rows
        .iter()
        .filter(|p| p["object_id"].is_null())
        .cloned()
        .collect();
    assert_eq!(unknown.len(), 1);
    assert_eq!(unknown[0]["actor_type"], "system");
    audit_support::assert_corporate_events_clean(&unknown, &["e_02"], None, &raw);
}

// trace: F1-T109 review keamanan butir 4 (KEPUTUSAN-381/388): akun dicari per (realm, subjek). Event realm `pasien`
// dan `admin` yang `userId`-nya sama dengan subjek Keycloak akun HR (dan `clientId` milik realm `korporat`) tidak
// menghasilkan aktor HR, objek akun HR, tenant perusahaan HR, maupun komponen member area korporat.
#[tokio::test]
async fn other_realm_events_with_an_hr_subject_do_not_become_hr_events() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let kc_hr = new_id().hyphenated().to_string();
    let hr = insert_account(&e.app, "corporate_admin", "korporat", &kc_hr, HR_EMAIL).await;
    let company = bind_hr(&e.app, hr, false).await;
    let t0 = ms(NOW) - 60_000;
    let h = Some(kc_hr.as_str());
    let cross = |mut ev: Value| {
        ev["clientId"] = json!("rs-korporat-bff");
        ev
    };
    push(
        &e.kc,
        "pasien",
        cross(kc_event(t0, "LOGIN", h, None, login_details(HR_EMAIL))),
    );
    push(
        &e.kc,
        "admin",
        cross(kc_event(
            t0 + 1,
            "LOGIN_ERROR",
            h,
            Some("invalid_user_credentials"),
            json!({"auth_method": "openid-connect", "username": HR_EMAIL, "redirect_uri": "x"}),
        )),
    );

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Pasien, IdpRealm::Admin], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    let rows = outbox(&e).await;
    assert_eq!(rows.len(), 2, "{rows:?}");
    let company = company.to_string();
    let hr = hr.to_string();
    for p in &rows {
        assert_eq!(p["actor_type"], "system", "{p}");
        assert!(p["object_id"].is_null(), "{p}");
        assert!(p["tenant_id"].is_null(), "{p}");
        let text = p.to_string();
        assert!(!text.contains(&hr) && !text.contains(&company), "{p}");
        assert_ne!(p["source_component"], "corporate_portal", "{p}");
    }
    let mut components: Vec<&str> = rows
        .iter()
        .map(|p| p["source_component"].as_str().unwrap())
        .collect();
    components.sort_unstable();
    assert_eq!(components, ["backoffice", "patient_app"], "{rows:?}");
    audit_support::assert_corporate_events_clean(
        &rows,
        &["e_01", "e_02"],
        None,
        &[HR_EMAIL, kc_hr.as_str()],
    );
}

// ------------------------------------------------------------------------------------ TD-192 aktivasi HR

/// Akun HR sintetis berstatus `status` (realm `korporat`), terikat lewat keanggotaan aktif ke perusahaan baru
/// berstatus `company_status`. Mengembalikan (akun, perusahaan).
async fn hr_in_company(
    app: &PgPool,
    subject: &str,
    email: &str,
    status: &str,
    company_status: &str,
) -> (Uuid, Uuid) {
    let account = insert_account(app, "corporate_admin", "korporat", subject, email).await;
    sqlx::query!(
        "UPDATE app.account SET status = $2 WHERE id = $1",
        account,
        status
    )
    .execute(app)
    .await
    .unwrap();
    let company = bind_hr(app, account, false).await;
    sqlx::query!(
        "UPDATE app.corporate_client SET status = $2 WHERE id = $1",
        company,
        company_status
    )
    .execute(app)
    .await
    .unwrap();
    // Niat worker seperti di stack nyata (create_user lalu send_activation satu jam sebelum NOW).
    activation_sent(app, account, NOW - time::Duration::hours(1)).await;
    (account, company)
}

/// Niat worker IdP (ADR-030) seperti di stack nyata: `create_user` lalu `send_activation` (tujuan undangan HR)
/// yang berhasil pada `sent_at` (waktu `succeeded`; sejak O5, KEPUTUSAN-848, tidak lagi syarat aktivasi).
async fn activation_sent(app: &PgPool, account: Uuid, sent_at: OffsetDateTime) {
    let create = new_id();
    let send = new_id();
    for (intent, operation, origin) in [
        (create, "create_user", None),
        (send, "send_activation", Some(create)),
    ] {
        sqlx::query!(
            "INSERT INTO app.idp_provisioning_intent \
               (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
             VALUES ($1, $2, 'korporat', $3, 'hr_invitation', $4, $5)",
            intent,
            account,
            operation,
            origin,
            new_id(),
        )
        .execute(app)
        .await
        .unwrap();
        for (version, from, to) in [(1, None, "pending"), (2, Some("pending"), "succeeded")] {
            sqlx::query!(
                "INSERT INTO app.idp_provisioning_intent_status_event \
                   (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, \
                    correlation_id, created_at) \
                 VALUES ($1, $2, $3, $4, $5, 'system', $6, $7)",
                new_id(),
                intent,
                version,
                from,
                to,
                new_id(),
                sent_at,
            )
            .execute(app)
            .await
            .unwrap();
        }
    }
}

async fn account_status(app: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar!("SELECT status FROM app.account WHERE id = $1", id)
        .fetch_one(app)
        .await
        .unwrap()
}

async fn company_status(app: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar!("SELECT status FROM app.corporate_client WHERE id = $1", id)
        .fetch_one(app)
        .await
        .unwrap()
}

fn hr_login(t: i64, user: Option<&str>, err: Option<&str>, email: &str) -> Value {
    let kind = if err.is_some() {
        "LOGIN_ERROR"
    } else {
        "LOGIN"
    };
    let mut ev = kc_event(t, kind, user, err, login_details(email));
    ev["clientId"] = json!("rs-korporat-bff");
    ev
}

// trace: TD-192 (US-1903 AC1, US-1904 AC1/AC2, US-1901 AC6, ADR-030 butir 5, KEPUTUSAN-381/829): login pertama
// yang berhasil di realm `korporat` mengaktifkan akun HR `pending_activation` dengan E-10
// `corporate_admin_account_activated` (aktor HR itu, tenant = perusahaannya) di transaksi yang sama dengan E-01;
// status perusahaan (Menunggu verifikasi) tidak berubah. Negatif: login gagal, login kedua (tanpa E-10 kedua),
// event yang dibaca ulang di putaran berikutnya, akun nonaktif, dan akun terhapus tidak mengaktifkan apa pun.
// Event realm `pasien`/`admin` bersubjek akun HR hanya membuktikan pencarian akun per (realm, subjek)
// (`repo::find_account`); syarat `realm == Korporat` di cabang aktivasi `jobs.rs` adalah pertahanan berlapis yang
// tidak dapat diuji dari luar (review kode TD-192 temuan 3).
#[tokio::test]
async fn first_korporat_login_activates_pending_hr_account_only() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let kc_pending = new_id().hyphenated().to_string();
    let kc_failed = new_id().hyphenated().to_string();
    let kc_inactive = new_id().hyphenated().to_string();
    let kc_deleted = new_id().hyphenated().to_string();
    let kc_cross = new_id().hyphenated().to_string();
    let (pending, company) = hr_in_company(
        &e.app,
        &kc_pending,
        HR_EMAIL,
        "pending_activation",
        "pending_verification",
    )
    .await;
    let (failed, _) =
        hr_in_company(&e.app, &kc_failed, HR_EMAIL, "pending_activation", "active").await;
    let (inactive, _) = hr_in_company(&e.app, &kc_inactive, HR_EMAIL, "inactive", "active").await;
    let (deleted, _) = hr_in_company(
        &e.app,
        &kc_deleted,
        HR_EMAIL,
        "pending_activation",
        "active",
    )
    .await;
    sqlx::query!(
        "UPDATE app.account SET deleted_at = now(), deleted_by = id, delete_reason = 'uji_td_192' \
         WHERE id = $1",
        deleted
    )
    .execute(&e.app)
    .await
    .unwrap();
    let (cross, _) =
        hr_in_company(&e.app, &kc_cross, HR_EMAIL, "pending_activation", "active").await;

    let t0 = ms(NOW) - 60_000;
    let p = Some(kc_pending.as_str());
    push(
        &e.kc,
        "korporat",
        hr_login(t0, p, Some("invalid_user_credentials"), HR_EMAIL),
    );
    push(
        &e.kc,
        "korporat",
        hr_login(
            t0 + 1,
            Some(kc_failed.as_str()),
            Some("invalid_user_credentials"),
            HR_EMAIL,
        ),
    );
    push(
        &e.kc,
        "korporat",
        hr_login(t0 + 2, Some(kc_inactive.as_str()), None, HR_EMAIL),
    );
    push(
        &e.kc,
        "korporat",
        hr_login(t0 + 3, Some(kc_deleted.as_str()), None, HR_EMAIL),
    );
    push(&e.kc, "korporat", hr_login(t0 + 4, p, None, HR_EMAIL));
    push(&e.kc, "korporat", hr_login(t0 + 5, p, None, HR_EMAIL));
    // Subjek akun HR di realm lain: `find_account` (realm, subjek) tidak menemukan akun HR. Ini bukan bukti
    // syarat realm di cabang aktivasi (pertahanan berlapis, tidak teruji dari luar).
    push(
        &e.kc,
        "pasien",
        hr_login(t0 + 6, Some(kc_cross.as_str()), None, HR_EMAIL),
    );
    push(
        &e.kc,
        "admin",
        hr_login(t0 + 7, Some(kc_cross.as_str()), None, HR_EMAIL),
    );

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(
            &[IdpRealm::Korporat, IdpRealm::Pasien, IdpRealm::Admin],
            100,
        ),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    // Putaran kedua membaca ulang jendela tumpang-tindih: event yang sama tidak diproses lagi.
    let later = FixedClock::new(NOW + time::Duration::seconds(30));
    puller.round(&mut l, &e.app, &later).await.unwrap();
    l.release().await.unwrap();

    for (id, want) in [
        (pending, "active"),
        (failed, "pending_activation"),
        (inactive, "inactive"),
        (deleted, "pending_activation"),
        (cross, "pending_activation"),
    ] {
        assert_eq!(account_status(&e.app, id).await, want, "{id}");
    }
    assert_eq!(
        company_status(&e.app, company).await,
        "pending_verification",
        "aktivasi akun tidak mengubah status perusahaan"
    );

    let rows = outbox(&e).await;
    let activated = by_action(&rows, "corporate_admin_account_activated");
    assert_eq!(
        activated.len(),
        1,
        "hanya login pertama yang berhasil: {rows:?}"
    );
    let a = activated[0];
    assert_eq!(a["event_code"], "e_10");
    assert_eq!(a["object_id"], pending.to_string());
    assert_eq!(a["actor_account_id"], pending.to_string());
    assert_eq!(a["actor_account_type"], "corporate_admin");
    assert_eq!(a["before_values"]["status"], "pending_activation");
    assert_eq!(a["after_values"]["status"], "active");
    assert_eq!(a["source_component"], "corporate_portal");
    assert_eq!(a["source_ip"], "203.0.113.7");
    let of_pending: Vec<Value> = rows
        .iter()
        .filter(|r| r["object_id"] == pending.to_string())
        .cloned()
        .collect();
    assert_eq!(
        of_pending.len(),
        4,
        "E-02, E-01, E-10, E-01: {of_pending:?}"
    );
    let tenant = company.to_string();
    audit_support::assert_corporate_events_clean(
        &of_pending,
        &["e_01", "e_02", "e_10"],
        Some(&tenant),
        &[
            HR_EMAIL,
            TOKEN_ID,
            REFRESH_TOKEN_ID,
            SESSION_ID,
            kc_pending.as_str(),
        ],
    );
    // E-10 berwaktu sama dengan E-01 pemicunya (transaksi yang sama, waktu event Keycloak), bukan login kedua.
    let trigger: Vec<&Value> = of_pending
        .iter()
        .filter(|r| r["action_name"] == "login" && r["occurred_at"] == a["occurred_at"])
        .collect();
    assert_eq!(trigger.len(), 1, "{of_pending:?}");
    for other in [failed, inactive, deleted, cross] {
        assert!(
            rows.iter()
                .filter(|r| r["object_id"] == other.to_string())
                .all(|r| r["event_code"] != "e_10"),
            "{other}"
        );
    }
    assert!(!serde_json::to_string(&rows).unwrap().contains(HR_EMAIL));
}

/// Menunggu (paling lama 15 detik) sampai satu sesi database tertahan kunci pada `UPDATE` aktivasi HR
/// (`corporate_hr_repo::activate_pending_hr`). Gagal bila tidak pernah terlihat menunggu: test balapan hanya sah
/// bila jalur tunggu-kunci lalu evaluasi ulang `WHERE` (SRC-1636) benar-benar dijalani.
async fn wait_until_activation_blocks(app: &PgPool) {
    for _ in 0..300 {
        let waiting = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM pg_stat_activity
                WHERE datname = current_database() AND pid <> pg_backend_pid()
                  AND wait_event_type = 'Lock' AND query LIKE 'UPDATE app.account%SET status = ''active''%'"#
        )
        .fetch_one(app)
        .await
        .unwrap();
        if waiting > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("UPDATE aktivasi tidak pernah tertahan kunci baris: jalur balapan tidak teruji");
}

/// Direktori akun proses `api` di atas Valkey `vk` (TTL 30 detik seperti produksi).
fn directory_on(app: &PgPool, vk: &valkey_support::ValkeyContainer) -> Arc<AccountDirectory> {
    Arc::new(AccountDirectory::new(
        app.clone(),
        vk.client(Duration::from_secs(2)),
        Arc::new(foundation::SystemClock),
        Duration::from_secs(30),
    ))
}

/// Status akun `subject` realm `realm` di cache Valkey (`rs:account:<realm>:<subjek>`), `None` bila tidak ada.
fn cached_status(
    vk: &valkey_support::ValkeyContainer,
    realm: &str,
    subject: &str,
) -> Option<String> {
    let raw = vk.cli(&["GET", &format!("rs:account:{realm}:{subject}")]);
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let v: Value =
        serde_json::from_str(raw).unwrap_or_else(|_| panic!("nilai cache bukan JSON: {raw}"));
    v["status"].as_str().map(str::to_string)
}

// trace: TD-192 review K3 / temuan kode 2 (KEPUTUSAN-830, KEPUTUSAN-834): aktivasi yang berbalapan dengan
// penonaktifan HR (US-1904 AC2) tidak pernah mengaktifkan ulang akun. Transaksi penonaktifan memegang kunci baris;
// test menunggu sampai `UPDATE` aktivasi pengambil benar-benar tertahan kunci (`pg_stat_activity`, dibatasi waktu,
// gagal bila tidak pernah menunggu), baru penonaktifan di-commit, sehingga evaluasi ulang `WHERE` pasti dijalani.
// Aktivasi tidak terjadi, jadi pengambil tidak menyentuh cache Valkey (entri `pending_activation` tetap); penulisan
// cache yang berbalapan dengan penonaktifan diuji di `activation_cache_refresh_never_overwrites_a_newer_status`.
#[tokio::test]
async fn hr_activation_racing_a_deactivation_never_reactivates() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let vk = valkey_support::ValkeyContainer::start();
    let directory = directory_on(&e.app, &vk);
    let kc_hr = new_id().hyphenated().to_string();
    let (hr, _) = hr_in_company(&e.app, &kc_hr, HR_EMAIL, "pending_activation", "active").await;
    directory
        .refresh_account(Realm::Korporat, &kc_hr)
        .await
        .unwrap();
    assert_eq!(
        cached_status(&vk, "korporat", &kc_hr).as_deref(),
        Some("pending_activation")
    );
    push(
        &e.kc,
        "korporat",
        hr_login(ms(NOW) - 60_000, Some(kc_hr.as_str()), None, HR_EMAIL),
    );

    let mut deactivation = e.app.begin().await.unwrap();
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = 'deactivated_by_corporate_hr', \
           status_changed_at = now() WHERE id = $1",
        hr
    )
    .execute(&mut *deactivation)
    .await
    .unwrap();

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    )
    .with_revocations(Arc::clone(&directory));
    let (round, ()) = tokio::join!(puller.round(&mut l, &e.app, &clock), async {
        wait_until_activation_blocks(&e.app).await;
        deactivation.commit().await.unwrap();
    });
    let report = round.unwrap()[0].1.clone().unwrap();
    assert_eq!(report.written, 1);
    l.release().await.unwrap();

    assert_eq!(account_status(&e.app, hr).await, "inactive");
    let rows = outbox(&e).await;
    assert!(
        by_action(&rows, "corporate_admin_account_activated").is_empty(),
        "{rows:?}"
    );
    assert_eq!(by_action(&rows, "login").len(), 1, "E-01 tetap tercatat");
    assert_eq!(
        cached_status(&vk, "korporat", &kc_hr).as_deref(),
        Some("pending_activation"),
        "tanpa aktivasi, pengambil tidak menulis cache"
    );
}

// trace: TD-196 / review ulang R3 (KEPUTUSAN-853): pembaruan hilang antar-penulis cache. Interleaving: aktivasi
// commit, pengambil membaca `active` dari PostgreSQL, penonaktifan commit dan menulis `inactive` ke Valkey, lalu
// `SET` pengambil tiba terakhir. Test membekukan titik itu: entri sudah `inactive` (tulisan penonaktifan) saat
// pengambil menyegarkan cache sesudah aktivasi commit. Penulisan bersyarat tidak boleh menimpanya dengan `active`.
// Pembanding positif: entri `pending_activation` dan entri yang tidak ada diganti `active`.
#[tokio::test]
async fn activation_cache_refresh_never_overwrites_a_newer_status() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let vk = valkey_support::ValkeyContainer::start();
    let directory = directory_on(&e.app, &vk);
    let newer = new_id().hyphenated().to_string();
    let pending = new_id().hyphenated().to_string();
    let absent = new_id().hyphenated().to_string();
    let mut hrs = Vec::new();
    for (i, kc) in [&newer, &pending, &absent].into_iter().enumerate() {
        let email = format!("hr-cache-{i}@contoh.co.id");
        let (hr, _) = hr_in_company(&e.app, kc, &email, "pending_activation", "active").await;
        hrs.push(hr);
        push(
            &e.kc,
            "korporat",
            hr_login(ms(NOW) - 60_000 + i as i64, Some(kc.as_str()), None, &email),
        );
    }
    directory
        .refresh_account(Realm::Korporat, &pending)
        .await
        .unwrap();
    let stale_inactive = format!(
        r#"{{"v":1,"id":"{}","account_type":"corporate_admin","status":"inactive","sub_roles":[]}}"#,
        hrs[0].hyphenated()
    );
    vk.cli(&[
        "SET",
        &format!("rs:account:korporat:{newer}"),
        &stale_inactive,
        "PX",
        "30000",
    ]);

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    )
    .with_revocations(Arc::clone(&directory));
    let report = puller.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    l.release().await.unwrap();
    assert_eq!(report.written, 3);
    for hr in &hrs {
        assert_eq!(account_status(&e.app, *hr).await, "active");
    }

    assert_eq!(
        cached_status(&vk, "korporat", &newer).as_deref(),
        Some("inactive"),
        "status yang ditulis penulis lain tidak ditimpa"
    );
    assert_eq!(
        cached_status(&vk, "korporat", &pending).as_deref(),
        Some("active")
    );
    assert_eq!(
        cached_status(&vk, "korporat", &absent).as_deref(),
        Some("active")
    );
}

// trace: TD-192 review K3 (urutan terbalik, KEPUTUSAN-834): aktivasi commit lebih dulu, lalu HR lain
// menonaktifkannya lewat use case sungguhan (`POST /v1/corporate/members/{id}/deactivate`: `lock_members` +
// `deactivate_hr`): hasil akhir `inactive`, dan API menolak token HR itu.
#[tokio::test]
async fn hr_activated_first_is_still_deactivated_by_the_real_use_case() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let (addr, keys) = spawn_api(&e.app).await;
    let kc_hr = new_id().hyphenated().to_string();
    let kc_peer = new_id().hyphenated().to_string();
    let (hr, company) =
        hr_in_company(&e.app, &kc_hr, HR_EMAIL, "pending_activation", "active").await;
    let peer = insert_account(
        &e.app,
        "corporate_admin",
        "korporat",
        &kc_peer,
        FORMER_HR_EMAIL,
    )
    .await;
    // Penonaktif harus Super Admin HR (CR-054 P2, KEPUTUSAN-1587).
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, member_role) \
         VALUES ($1, $2, $3, 'super_admin')",
        new_id(),
        peer,
        company,
    )
    .execute(&e.app)
    .await
    .unwrap();
    let member = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_member WHERE account_id = $1 AND deleted_at IS NULL",
        hr
    )
    .fetch_one(&e.app)
    .await
    .unwrap();
    push(
        &e.kc,
        "korporat",
        hr_login(ms(NOW) - 60_000, Some(kc_hr.as_str()), None, HR_EMAIL),
    );
    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();
    assert_eq!(account_status(&e.app, hr).await, "active");

    let bearer = |sub: &str| {
        format!(
            "Authorization: Bearer {}",
            common::token(
                &keys.korporat,
                common::KORPORAT_ISS,
                common::KORPORAT_AUD,
                sub
            )
        )
    };
    let path = format!("/v1/corporate/members/{member}/deactivate");
    let r = common::request(addr, "POST", &path, &[&bearer(&kc_peer)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(account_status(&e.app, hr).await, "inactive");
    let again = common::request(addr, "GET", "/v1/corporate/members", &[&bearer(&kc_hr)]).await;
    assert_eq!(again.status, 401, "{}", again.body);
}

/// Akun HR `pending_activation` terikat ke perusahaan baru (Aktif), tanpa tautan aktivasi terkirim.
async fn pending_hr_without_link(app: &PgPool, subject: &str) -> (Uuid, Uuid) {
    let id = insert_account(app, "corporate_admin", "korporat", subject, HR_EMAIL).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'pending_activation' WHERE id = $1",
        id
    )
    .execute(app)
    .await
    .unwrap();
    let company = bind_hr(app, id, false).await;
    (id, company)
}

// trace: TD-198, O5 (KEPUTUSAN-848, mencabut jendela 24 jam KEPUTUSAN-832): HR yang menyelesaikan tautan aktivasi
// tepat waktu lalu login pertama kali lebih dari masa berlaku tautan sesudahnya tetap diaktifkan pada login itu
// (E-10 hasil berhasil, perubahan status). Akun tanpa niat `send_activation` tercatat sama sekali juga diaktifkan:
// niat tautan tidak lagi relevan untuk aktivasi.
// Negatif "undangan kedaluwarsa dihidupkan lewat Lupa kata sandi tidak mengaktifkan akun" kini ditegakkan realm:
// akun tanpa `rs_wa_phone` terverifikasi tidak dapat memasang password lewat atur ulang (penjaga mode reset) dan
// tidak dapat login (gerbang), sehingga event LOGIN berhasil tidak pernah ada; dibuktikan `keycloak-check`
// skenario 8 (TD-192 K1), merah tanpa penjaga (run B A32-T6).
#[tokio::test]
async fn login_long_after_the_activation_link_still_activates_the_hr_account() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let kc_late = new_id().hyphenated().to_string();
    let kc_no_intent = new_id().hyphenated().to_string();
    let login_at = NOW - time::Duration::seconds(60);
    let (late, company) = pending_hr_without_link(&e.app, &kc_late).await;
    // Tautan terkirim 3 hari sebelum login (masa berlaku tautan HR 24 jam, HR_ACTIVATION_LIFESPAN_SECONDS).
    activation_sent(&e.app, late, login_at - time::Duration::days(3)).await;
    let (no_intent, _) = pending_hr_without_link(&e.app, &kc_no_intent).await;

    let t = ms(login_at);
    for kc in [&kc_late, &kc_no_intent] {
        push(
            &e.kc,
            "korporat",
            hr_login(t, Some(kc.as_str()), None, HR_EMAIL),
        );
    }
    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    let report = puller.round(&mut l, &e.app, &clock).await.unwrap()[0]
        .1
        .clone()
        .unwrap();
    assert_eq!(report.written, 2);
    l.release().await.unwrap();

    for id in [late, no_intent] {
        assert_eq!(account_status(&e.app, id).await, "active", "{id}");
    }
    let rows = outbox(&e).await;
    let of = |id: Uuid| -> Vec<Value> {
        rows.iter()
            .filter(|r| {
                r["object_id"] == id.to_string()
                    && r["action_name"] == "corporate_admin_account_activated"
            })
            .cloned()
            .collect()
    };
    for ok in [late, no_intent] {
        let ev = of(ok);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert_eq!(ev[0]["event_code"], "e_10");
        assert_eq!(ev[0]["outcome"], "success", "{ev:?}");
        assert_eq!(ev[0]["after_values"]["status"], "active", "{ev:?}");
    }
    let tenant = company.to_string();
    audit_support::assert_corporate_events_clean(
        &of(late),
        &["e_10"],
        Some(&tenant),
        &[HR_EMAIL, kc_late.as_str()],
    );
}

// trace: TD-196 (review kode temuan 1 opsi b, KEPUTUSAN-835): setelah aktivasi commit, pengambil menimpa entri
// cache akun di Valkey dari PostgreSQL untuk ketiga realm, sehingga status `pending_activation` lama tidak
// bertahan sampai TTL. Negatif: Valkey tidak tersedia tidak menggagalkan putaran (aktivasi tetap commit, hanya
// peringatan).
#[tokio::test]
async fn activation_refreshes_the_account_cache_and_a_cache_failure_does_not_fail_the_round() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let vk = valkey_support::ValkeyContainer::start();
    let directory = directory_on(&e.app, &vk);
    let kc_hr = new_id().hyphenated().to_string();
    let kc_admin = new_id().hyphenated().to_string();
    let kc_patient = new_id().hyphenated().to_string();
    let (hr, _) = hr_in_company(&e.app, &kc_hr, HR_EMAIL, "pending_activation", "active").await;
    let admin = insert_account(&e.app, "rs_admin", "admin", &kc_admin, ADMIN_EMAIL).await;
    let patient = insert_account(&e.app, "patient", "pasien", &kc_patient, PATIENT_EMAIL).await;
    for id in [admin, patient] {
        sqlx::query!(
            "UPDATE app.account SET status = 'pending_activation' WHERE id = $1",
            id
        )
        .execute(&e.app)
        .await
        .unwrap();
    }
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'super_admin') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        admin
    )
    .execute(&e.app)
    .await
    .unwrap();
    for (realm, kc) in [
        (Realm::Korporat, &kc_hr),
        (Realm::Admin, &kc_admin),
        (Realm::Pasien, &kc_patient),
    ] {
        directory.refresh_account(realm, kc).await.unwrap();
    }
    for (realm, kc) in [
        ("korporat", &kc_hr),
        ("admin", &kc_admin),
        ("pasien", &kc_patient),
    ] {
        assert_eq!(
            cached_status(&vk, realm, kc).as_deref(),
            Some("pending_activation"),
            "{realm}"
        );
    }

    let t0 = ms(NOW) - 60_000;
    push(
        &e.kc,
        "korporat",
        hr_login(t0, Some(kc_hr.as_str()), None, HR_EMAIL),
    );
    let mut admin_login = kc_event(
        t0,
        "LOGIN",
        Some(kc_admin.as_str()),
        None,
        login_details(ADMIN_EMAIL),
    );
    admin_login["clientId"] = json!("rs-backoffice-bff");
    push(&e.kc, "admin", admin_login);
    push(
        &e.kc,
        "pasien",
        kc_event(
            t0,
            "LOGIN",
            Some(kc_patient.as_str()),
            None,
            login_details(PATIENT_EMAIL),
        ),
    );

    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(
            &[IdpRealm::Korporat, IdpRealm::Admin, IdpRealm::Pasien],
            100,
        ),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    )
    .with_revocations(Arc::clone(&directory));
    for (realm, r) in puller.round(&mut l, &e.app, &clock).await.unwrap() {
        assert_eq!(r.unwrap().written, 1, "{realm:?}");
    }
    l.release().await.unwrap();
    for (realm, kc) in [
        ("korporat", &kc_hr),
        ("admin", &kc_admin),
        ("pasien", &kc_patient),
    ] {
        assert_eq!(
            cached_status(&vk, realm, kc).as_deref(),
            Some("active"),
            "{realm}"
        );
    }
    assert_eq!(account_status(&e.app, hr).await, "active");

    // Valkey tidak tersedia: putaran tetap berhasil, aktivasi tetap commit.
    let kc_late = new_id().hyphenated().to_string();
    let (late, _) = hr_in_company(&e.app, &kc_late, HR_EMAIL, "pending_activation", "active").await;
    push(
        &e.kc,
        "korporat",
        hr_login(t0 + 10, Some(kc_late.as_str()), None, HR_EMAIL),
    );
    let dead = Arc::new(AccountDirectory::new(
        e.app.clone(),
        valkey::Valkey::connect_lazy(&valkey::ValkeyConfig {
            url: valkey_support::dead_url(),
            op_timeout: Duration::from_millis(200),
        })
        .unwrap(),
        Arc::new(foundation::SystemClock),
        Duration::from_secs(30),
    ));
    let mut l = lock().await;
    let mut broken = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    )
    .with_revocations(dead);
    let res = broken.round(&mut l, &e.app, &clock).await.unwrap();
    let r = res[0].1.clone().unwrap();
    assert!(r.written >= 1, "{r:?}");
    l.release().await.unwrap();
    assert_eq!(account_status(&e.app, late).await, "active");
}

/// Proses `api` lengkap (router produksi, resolver akun dan keanggotaan sungguhan, tanpa Valkey) di atas `app`.
async fn spawn_api(app: &PgPool) -> (SocketAddr, common::TestKeys) {
    let keys = common::TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let state = rs_backend::app::AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        rs_backend::app::AppServices {
            pool: app.clone(),
            clock: Arc::new(foundation::SystemClock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    let auth = common::auth_state(&keys, Arc::new(foundation::SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    (addr, keys)
}

// trace: TD-192 (US-1904 AC1/AC2/AC5, KEPUTUSAN-831): kelas cacat "fixture HR langsung `active`". HR berangkat
// dari `pending_activation` seperti di stack nyata: sebelum login pertamanya terbaca, API HR menolak (401);
// setelah pengambil event memproses login pertama, API HR yang sama dapat dipakai. HR perusahaan Nonaktif ikut
// diaktifkan akunnya, tetapi perusahaan tidak diaktifkan ulang dan API HR tetap menolak.
#[tokio::test]
async fn pending_hr_reaches_the_corporate_api_only_after_the_first_login_is_recorded() {
    let _serial = SERIAL.lock().await;
    let e = env().await;
    let (addr, keys) = spawn_api(&e.app).await;
    let kc_hr = new_id().hyphenated().to_string();
    let kc_closed = new_id().hyphenated().to_string();
    let (hr, _) = hr_in_company(&e.app, &kc_hr, HR_EMAIL, "pending_activation", "active").await;
    let (closed, closed_company) = hr_in_company(
        &e.app,
        &kc_closed,
        FORMER_HR_EMAIL,
        "pending_activation",
        "inactive",
    )
    .await;
    let members = |sub: &str| {
        let h = format!(
            "Authorization: Bearer {}",
            common::token(
                &keys.korporat,
                common::KORPORAT_ISS,
                common::KORPORAT_AUD,
                sub
            )
        );
        async move { common::request(addr, "GET", "/v1/corporate/members", &[&h]).await }
    };

    let before = members(&kc_hr).await;
    assert_eq!(before.status, 401, "{}", before.body);
    // KEPUTUSAN-855 (TD-211 pilihan A): kode tersendiri, bukan `2001`, supaya web korporat tidak berputar ke login.
    let rc: Value = serde_json::from_str(&before.body).unwrap();
    assert_eq!(rc["metadata"]["rc"], "2007", "{}", before.body);

    let t0 = ms(NOW) - 60_000;
    push(
        &e.kc,
        "korporat",
        hr_login(t0, Some(kc_hr.as_str()), None, HR_EMAIL),
    );
    push(
        &e.kc,
        "korporat",
        hr_login(t0 + 1, Some(kc_closed.as_str()), None, FORMER_HR_EMAIL),
    );
    let mut l = lock().await;
    let clock = FixedClock::new(NOW);
    let mut puller = Puller::new(
        options(&[IdpRealm::Korporat], 100),
        client(e.addr, SECRET_PASIEN),
        clock.now(),
    );
    puller.round(&mut l, &e.app, &clock).await.unwrap();
    l.release().await.unwrap();

    assert_eq!(account_status(&e.app, hr).await, "active");
    let after = members(&kc_hr).await;
    assert_eq!(after.status, 200, "{}", after.body);
    assert!(after.body.contains(HR_EMAIL), "{}", after.body);

    assert_eq!(account_status(&e.app, closed).await, "active");
    assert_eq!(company_status(&e.app, closed_company).await, "inactive");
    let denied = members(&kc_closed).await;
    assert_eq!(denied.status, 401, "{}", denied.body);
}
