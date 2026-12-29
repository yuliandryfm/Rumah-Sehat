//! F1-T50/F1-T51 (T1; ADR-030 langkah 4-6 untuk realm `pasien`, US-101 AC1, AC1b, AC1c, AC2, AC2b; KEPUTUSAN-303,
//! KEPUTUSAN-495): worker IdP untuk pendaftaran pasien terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`) dan tiruan Admin REST Keycloak realm `pasien` di 127.0.0.1 yang menyimpan keadaan
//! pengguna (atribut `rs_intent_id`, kredensial, `enabled`) dan mencatat setiap panggilan. Perilaku Keycloak
//! sungguhan untuk endpoint yang sama diuji `scripts/keycloak-check.sh`. Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Job IdP berbagi tabel `app.job`, sehingga test di berkas ini berjalan satu per satu dan setiap test mulai
//! dengan menggagalkan job IdP sisa test lain.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod audit_support;

use audit_support::assert_event_complete;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, LeaseOutcome, WorkerConfig, WorkerId, claim,
    sweep_expired,
};
use rs_backend::modules::identity::api::sweep_once;
use rs_backend::modules::identity::api::{
    CreateOutcome, IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker, IntentActor, IntentError,
    IntentPurpose, IntentRequest, KeycloakAddress, LOG_WA_BUFFER_OPENER_MISSING, PendingAccount,
    PendingAccountRequest, PhoneCryptoError, PhoneFuture, PhoneOpener, RealmCredential,
    SealedPhone, idp_job_types, record_intent, register_pending_account,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-idp-worker-pasien-0123456789";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/pasien/users";

// ------------------------------------------------------------------------------- tiruan Keycloak

#[derive(Clone, Debug)]
struct KcUser {
    id: String,
    email: String,
    attrs: Vec<String>,
    enabled: bool,
    creds: Vec<String>,
    /// Atribut `rs_wa_phone` terisi (nomor WhatsApp terverifikasi lewat rs-wa-enroll, CR-048 B48-T3).
    wa_phone: bool,
    /// Nilai `rs_wa_phone` dan `rs_wa_phone_pending` apa adanya (salin nomor ke profil, KEPUTUSAN-752); `None` = pakai
    /// `wa_phone`.
    wa_values: Option<(Vec<String>, Vec<String>)>,
}

#[derive(Default)]
struct Kc {
    users: Mutex<Vec<KcUser>>,
    calls: Mutex<Vec<(String, String, Value)>>,
    down: AtomicBool,
    /// Dijalankan tepat sebelum `DELETE` pengguna: mensimulasikan login pertama yang diaktivasi pada saat itu.
    on_delete: Mutex<Option<(PgPool, Uuid)>>,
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
            attrs,
            enabled: true,
            creds: Vec::new(),
            wa_phone: false,
            wa_values: None,
        });
        id
    }
}

fn rep(u: &KcUser) -> Value {
    let mut attributes = json!({"rs_intent_id": u.attrs});
    if let Some((verified, pending)) = &u.wa_values {
        attributes["rs_wa_phone"] = json!(verified);
        attributes["rs_wa_phone_pending"] = json!(pending);
    } else if u.wa_phone {
        // Nilai tiruan (bukan nomor sungguhan); worker hanya membaca keberadaannya.
        attributes["rs_wa_phone"] = json!(["+620000000000"]);
    }
    json!({"id": u.id, "username": u.email, "email": u.email, "enabled": u.enabled,
           "attributes": attributes})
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
                axum::Json(json!({"access_token": "token-akses-uji-worker", "expires_in": 300})),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-uji-worker")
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
    if f.down.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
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
        ("PUT", _, [id, "execute-actions-email"]) | ("POST", _, [id, "logout"]) => {
            if f.user(id).is_some() {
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
        ("DELETE", _, [id]) => {
            let hook = f.on_delete.lock().unwrap().take();
            if let Some((pool, account)) = hook {
                sqlx::query("UPDATE app.account SET status = 'active' WHERE id = $1")
                    .bind(account)
                    .execute(&pool)
                    .await
                    .unwrap();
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
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

// ------------------------------------------------------------------- tiruan pembuka nomor (B48-T5)

/// Nomor sintetis bentuk simpan.
const PHONE: &str = "+6281200004321";
const OPEN_OK: u8 = 0;
const OPEN_UNAVAILABLE: u8 = 1;
const OPEN_INVALID: u8 = 2;

/// Tiruan dekripsi Transit (CR-048 B48-T5): ciphertext tiruan `vault:v1:<ID niat>:<nomor>`; context lain = ditolak
/// seperti OpenBao (kunci turunan berbeda). Mode diatur test.
#[derive(Debug, Default)]
struct FakeOpener {
    mode: AtomicU8,
    calls: AtomicUsize,
}

impl PhoneOpener for FakeOpener {
    fn open<'a>(
        &'a self,
        sealed: &'a SealedPhone,
        intent: Uuid,
    ) -> PhoneFuture<'a, phone_id::LoginPhone> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.mode.load(Ordering::SeqCst) {
                OPEN_UNAVAILABLE => return Err(PhoneCryptoError::Unavailable),
                OPEN_INVALID => return Err(PhoneCryptoError::Invalid),
                _ => {}
            }
            let rest = sealed
                .ciphertext
                .expose()
                .strip_prefix(&format!("vault:v1:{}:", intent.simple()))
                .ok_or(PhoneCryptoError::Unavailable)?;
            phone_id::LoginPhone::from_stored(rest).ok_or(PhoneCryptoError::Invalid)
        })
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

struct Env {
    pool: PgPool,
    relay: PgPool,
    kc: S,
    admin: Arc<IdpUserAdmin>,
    worker: IdpWorker,
    /// Jam pengambilan job (di depan jam sistem supaya job baru sudah jatuh tempo).
    claim_clock: FixedClock,
    opener: Arc<FakeOpener>,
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

async fn start() -> Env {
    let pool = connect("RS_TEST_DB_APP_URL").await;
    let relay = connect("RS_TEST_DB_RELAY_URL").await;
    // Job IdP sisa test lain tidak ikut diambil.
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running')",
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
    let admin = Arc::new(
        IdpUserAdmin::new(
            format!("http://{addr}").parse::<KeycloakAddress>().unwrap(),
            Duration::from_secs(5),
            HashMap::from([(
                IdpRealm::Pasien,
                RealmCredential {
                    client_id: CLIENT.into(),
                    secret: Sensitive::new(SECRET.into()),
                },
            )]),
        )
        .unwrap(),
    );
    let opener = Arc::new(FakeOpener::default());
    let worker = IdpWorker::new(
        pool.clone(),
        Arc::new(SystemClock),
        Arc::clone(&admin),
        worker_cfg(),
    )
    .unwrap()
    .with_phone_opener(Arc::clone(&opener) as Arc<dyn PhoneOpener>);
    let claim_clock = FixedClock::new(SystemClock.now() + time::Duration::hours(1));
    Env {
        pool,
        relay,
        kc,
        admin,
        worker,
        claim_clock,
        opener,
    }
}

impl Env {
    async fn register(&self, email: &str, purpose: IntentPurpose) -> PendingAccount {
        let mut tx = self.pool.begin().await.unwrap();
        let p = register_pending_account(
            &mut tx,
            &PendingAccountRequest {
                account_type: "patient",
                realm: IdpRealm::Pasien,
                email,
                full_name: Some("Pasien Sintetis"),
                purpose,
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        p
    }

    async fn claim_as(&self, worker: &WorkerId, clock: &FixedClock) -> Option<ClaimedJob> {
        let types = idp_job_types().unwrap();
        let mut jobs = claim(
            &self.pool,
            &ClaimRequest {
                worker,
                job_types: &types,
                limit: 1,
                lease: time::Duration::seconds(60),
            },
            clock,
        )
        .await
        .unwrap();
        jobs.pop()
    }

    async fn claim(&self) -> ClaimedJob {
        self.claim_as(&WorkerId::new("idp_worker").unwrap(), &self.claim_clock)
            .await
            .expect("ada job IdP jatuh tempo")
    }

    async fn scalar_text(&self, sql: &'static str, id: Uuid) -> Option<String> {
        sqlx::query_scalar::<_, Option<String>>(sql)
            .bind(id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn account(&self, id: Uuid) -> (String, Option<String>, Option<String>) {
        sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            "SELECT status, idp_subject, delete_reason FROM app.account WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn intent_status(&self, id: Uuid) -> String {
        self.scalar_text(
            "SELECT status FROM app.idp_provisioning_intent_state WHERE idp_provisioning_intent_id = $1",
            id,
        )
        .await
        .unwrap()
    }

    /// Niat lanjutan (operasi) dengan niat asal `origin`.
    async fn follow_up(&self, origin: Uuid, operation: &str) -> Option<Uuid> {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM app.idp_provisioning_intent WHERE origin_intent_id = $1 AND operation = $2",
        )
        .bind(origin)
        .bind(operation)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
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

    /// Niat tanpa niat asal (nonaktifkan/akhiri sesi) di transaksi sendiri, seperti pemanggil API.
    async fn record(
        &self,
        account_id: Uuid,
        realm: IdpRealm,
        kind: IdpJobKind,
        purpose: IntentPurpose,
    ) -> Result<Uuid, IntentError> {
        let mut tx = self.pool.begin().await.unwrap();
        let id = record_intent(
            &mut tx,
            &IntentRequest {
                account_id,
                realm,
                kind,
                purpose,
                origin_intent_id: None,
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await?;
        tx.commit().await.unwrap();
        Ok(id)
    }

    /// Menjalankan job `create_user` akun sampai pengguna diadopsi; mengembalikan ID pengguna Keycloak.
    async fn provision(&self, p: &PendingAccount) -> String {
        let job = self.claim().await;
        let out = self.worker.handle(job).await;
        assert_eq!(out, JobOutcome::Completed(LeaseOutcome::Applied));
        self.account(p.account_id).await.1.unwrap()
    }

    /// Tidak ada email (bagian lokal maupun utuh) di `app.job` atau tabel niat (ADR-030 butir 2).
    async fn assert_no_email_in_job_or_intent(&self, email: &str) {
        let local = email.split('@').next().unwrap();
        let dumps: Vec<String> = sqlx::query_scalar::<_, String>(
            "SELECT to_jsonb(j)::text FROM app.job j WHERE job_type LIKE 'idp\\_%' \
             UNION ALL SELECT to_jsonb(i)::text FROM app.idp_provisioning_intent i \
             UNION ALL SELECT to_jsonb(e)::text FROM app.idp_provisioning_intent_status_event e \
             UNION ALL SELECT to_jsonb(s)::text FROM app.idp_provisioning_intent_state s",
        )
        .fetch_all(&self.pool)
        .await
        .unwrap();
        assert!(!dumps.is_empty());
        for d in dumps {
            assert!(
                !d.contains(local) && !d.contains('@') && !d.contains(SECRET),
                "data pribadi/rahasia di job atau niat: {d}"
            );
        }
    }
}

fn email(tag: &str) -> String {
    format!(
        "pasien-{tag}-{}@example.com",
        &new_id().simple().to_string()[20..]
    )
}

impl Env {
    /// Pendaftaran pasien seperti `api`: akun `pending_provisioning` + niat + job, ditambah pasien dan penerima
    /// layanan pemilik (dihapus lunak bila penyediaan gagal permanen).
    async fn register_patient(&self, mail: &str) -> PendingAccount {
        let p = self
            .register(mail, IntentPurpose::PatientSelfRegistration)
            .await;
        let mut tx = self.pool.begin().await.unwrap();
        let owner = rs_backend::modules::profile::api::validate_owner_profile(
            &rs_backend::modules::profile::api::OwnerProfileInput {
                full_name: "Pasien Sintetis",
                birth_date: "1990-05-17",
                sex: "female",
            },
            SystemClock.now(),
        )
        .unwrap();
        rs_backend::modules::profile::api::create_patient_with_owner(
            &mut tx,
            p.account_id,
            &owner,
            SystemClock.now(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        p
    }

    async fn run_next(&self) -> JobOutcome {
        let job = self.claim().await;
        self.worker.handle(job).await
    }

    /// Niat kirim ulang seperti `api` (F1-T51): `send_activation` berasal dari niat `create_user`.
    async fn resend(&self, account: Uuid, origin: Uuid) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let id = record_intent(
            &mut tx,
            &IntentRequest {
                account_id: account,
                realm: IdpRealm::Pasien,
                kind: IdpJobKind::SendActivation,
                purpose: IntentPurpose::PatientSelfRegistration,
                origin_intent_id: Some(origin),
                actor: IntentActor {
                    actor_type: "patient",
                    account_id: Some(account),
                },
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    /// Niat penghapusan kedaluwarsa seperti yang dicatat penyapu (KEPUTUSAN-526).
    async fn expiry_intent(&self, account: Uuid, origin: Uuid) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let id = record_intent(
            &mut tx,
            &IntentRequest {
                account_id: account,
                realm: IdpRealm::Pasien,
                kind: IdpJobKind::DeleteOrphan,
                purpose: IntentPurpose::RegistrationExpiry,
                origin_intent_id: Some(origin),
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    /// Baris penyangga nomor seperti `api` (CR-048 B48-T5) dengan ciphertext tiruan [`FakeOpener`]; `expired` =
    /// dibuat 49 jam lalu, kedaluwarsa 1 jam lalu.
    async fn buffer_phone(&self, intent: Uuid, expired: bool) {
        // Jam: dibuat `now() - $4 jam`, kedaluwarsa `now() + $5 jam`.
        let (age, left): (i32, i32) = if expired { (49, -1) } else { (0, 48) };
        sqlx::query(
            "INSERT INTO app.idp_phone_pending (id, created_at, intent_id, ciphertext, key_version, expires_at) \
             VALUES ($1, now() - make_interval(hours => $4), $2, $3, 1, now() + make_interval(hours => $5))",
        )
        .bind(new_id())
        .bind(intent)
        .bind(format!("vault:v1:{}:{PHONE}", intent.simple()))
        .bind(age)
        .bind(left)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    async fn phone_rows(&self, intent: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.idp_phone_pending WHERE intent_id = $1",
        )
        .bind(intent)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Menjalankan job email aktivasi yang diantrekan sesudah pengguna dibuat.
    async fn drain_activation(&self) {
        let job = self.claim().await;
        assert_eq!(job.job_type().as_str(), "idp_send_activation");
        assert_eq!(
            self.worker.handle(job).await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
    }

    /// Badan `POST users` terakhir ke tiruan Keycloak.
    fn last_create_body(&self) -> Value {
        self.kc
            .calls()
            .into_iter()
            .rev()
            .find(|(m, path, _)| m == "POST" && path == USERS)
            .map(|(_, _, b)| b)
            .unwrap()
    }

    /// Menuakan akun 8 hari (melewati masa berlaku 7 hari).
    async fn backdate(&self, account: Uuid) {
        sqlx::query("UPDATE app.account SET created_at = now() - interval '8 days' WHERE id = $1")
            .bind(account)
            .execute(&self.pool)
            .await
            .unwrap();
    }

    /// Pendaftaran yang disediakan sampai email aktivasi terkirim; mengembalikan (niat asal, ID pengguna KC).
    async fn provisioned_and_mailed(&self, mail: &str) -> (PendingAccount, String) {
        let p = self.register_patient(mail).await;
        let kc = self.provision(&p).await;
        assert_eq!(
            self.run_next().await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
        (p, kc)
    }

    async fn patient_rows_deleted(&self, account: Uuid) -> (i64, i64) {
        let p = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.patient WHERE account_id = $1 AND deleted_at IS NOT NULL",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let c = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.care_recipient c JOIN app.patient p ON p.id = c.patient_id \
              WHERE p.account_id = $1 AND c.deleted_at IS NOT NULL",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (p, c)
    }
}

// trace: CR-048 B48-T5, ADR-032 butir 6 dan 12 bagian 1, KEPUTUSAN-1353: nomor penyangga ditulis ke
// `rs_wa_phone_pending` (bukan `rs_wa_phone`) saat pengguna dibuat, lalu baris dihapus di transaksi hasil
#[tokio::test]
async fn pending_whatsapp_phone_from_the_buffer_is_written_as_unverified_attribute_and_the_row_is_removed()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("nomor");
    let p = env.register_patient(&mail).await;
    env.buffer_phone(p.intent_id, false).await;

    // NEGATIF: OpenBao tidak tersedia = coba ulang, belum ada panggilan POST, baris tetap.
    env.opener.mode.store(OPEN_UNAVAILABLE, Ordering::SeqCst);
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::Retry(ref c) if c.as_str() == "phone_open"),
        "{out:?}"
    );
    assert_eq!(env.kc.count("POST", USERS), 0);
    assert_eq!(env.phone_rows(p.intent_id).await, 1);

    // Pulih: pengguna dibuat dengan nomor belum terverifikasi.
    env.opener.mode.store(OPEN_OK, Ordering::SeqCst);
    let later = FixedClock::new(env.claim_clock.now() + time::Duration::minutes(5));
    sweep_expired(&env.pool, &idp_job_types().unwrap(), &later)
        .await
        .unwrap();
    let job = env
        .claim_as(&WorkerId::new("idp_worker").unwrap(), &later)
        .await
        .expect("job dikembalikan penyapu");
    assert_eq!(
        env.worker.handle(job).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let body = env.last_create_body();
    assert_eq!(body["attributes"]["rs_wa_phone_pending"], json!([PHONE]));
    assert!(
        body["attributes"].get("rs_wa_phone").is_none(),
        "nomor dari formulir belum terverifikasi"
    );
    assert_eq!(
        body["attributes"]["rs_intent_id"],
        json!([p.intent_id.hyphenated().to_string()])
    );
    assert_eq!(env.account(p.account_id).await.0, "pending_activation");
    assert_eq!(
        env.phone_rows(p.intent_id).await,
        0,
        "baris dihapus sesudah dipakai"
    );
    // Nomor tidak masuk audit, job, atau niat.
    for e in env.audit(p.account_id).await {
        assert!(!e.to_string().contains("81200004321"), "{e}");
    }
    let dumps: Vec<String> = sqlx::query_scalar::<_, String>(
        "SELECT to_jsonb(j)::text FROM app.job j WHERE (payload ->> 'intent_id')::uuid = $1",
    )
    .bind(p.intent_id)
    .fetch_all(&env.pool)
    .await
    .unwrap();
    assert!(dumps.iter().all(|d| !d.contains("81200004321")));
}

// trace: CR-048 B48-T5, KEPUTUSAN-1353 (tanpa baris berlaku, isi rusak, pembuka tidak dirakit, penyapu kedaluwarsa)
#[tokio::test]
async fn phone_buffer_edge_cases_never_block_or_leak_and_expired_rows_are_purged() {
    let _g = SERIAL.lock().await;
    let env = start().await;

    // Tanpa baris (pendaftaran sebelum B48-T5): pengguna dibuat tanpa nomor, pembuka tidak dipanggil.
    let legacy = env.register_patient(&email("tanpa-nomor")).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        env.last_create_body()["attributes"]
            .get("rs_wa_phone_pending")
            .is_none()
    );
    assert_eq!(env.account(legacy.account_id).await.0, "pending_activation");
    assert_eq!(env.opener.calls.load(Ordering::SeqCst), 0);
    env.drain_activation().await;

    // Baris kedaluwarsa tidak pernah dibaca: pengguna dibuat tanpa nomor; baris dihapus bersama hasil.
    let old = env.register_patient(&email("kedaluwarsa")).await;
    env.buffer_phone(old.intent_id, true).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        env.last_create_body()["attributes"]
            .get("rs_wa_phone_pending")
            .is_none()
    );
    assert_eq!(env.opener.calls.load(Ordering::SeqCst), 0);
    assert_eq!(env.phone_rows(old.intent_id).await, 0);
    env.drain_activation().await;

    // NEGATIF: hasil dekripsi bukan nomor = pengguna dibuat tanpa nomor (halaman pertama login meminta nomor),
    // baris dihapus; nilai tidak pernah dikirim ke Keycloak.
    let bad = env.register_patient(&email("rusak")).await;
    env.buffer_phone(bad.intent_id, false).await;
    env.opener.mode.store(OPEN_INVALID, Ordering::SeqCst);
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        env.last_create_body()["attributes"]
            .get("rs_wa_phone_pending")
            .is_none()
    );
    assert_eq!(env.phone_rows(bad.intent_id).await, 0);
    env.opener.mode.store(OPEN_OK, Ordering::SeqCst);
    env.drain_activation().await;

    // NEGATIF: worker tanpa pembuka (salah rakit) = coba ulang, tidak membuat pengguna tanpa nomor diam-diam.
    let bare = IdpWorker::new(
        env.pool.clone(),
        Arc::new(SystemClock),
        Arc::clone(&env.admin),
        worker_cfg(),
    )
    .unwrap();
    let miss = env.register_patient(&email("tanpa-pembuka")).await;
    env.buffer_phone(miss.intent_id, false).await;
    let posts = env.kc.count("POST", USERS);
    let out = bare.handle(env.claim().await).await;
    assert!(
        matches!(out, JobOutcome::Retry(ref c) if c.as_str() == "phone_opener_missing"),
        "{out:?} ({LOG_WA_BUFFER_OPENER_MISSING})"
    );
    assert_eq!(env.kc.count("POST", USERS), posts);
    assert_eq!(env.phone_rows(miss.intent_id).await, 1);

    // Penyapu putaran worker: baris kedaluwarsa niat yang tidak lagi berjalan dihapus; baris berlaku tidak.
    let stale = env.register_patient(&email("sapu")).await;
    env.buffer_phone(stale.intent_id, true).await;
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running')",
    )
    .execute(&env.pool)
    .await
    .unwrap();
    env.worker.round().await.unwrap();
    assert_eq!(
        env.phone_rows(stale.intent_id).await,
        0,
        "kedaluwarsa disapu"
    );
    assert_eq!(
        env.phone_rows(miss.intent_id).await,
        1,
        "berlaku tidak disentuh"
    );
}

// trace: US-101 AC1, AC1c, AC2; ADR-030 butir 3, 4 R1 (VERIFY_EMAIL + UPDATE_PASSWORD + rs-wa-enroll, tanpa
// TOTP, 24 jam), KEPUTUSAN-303, KEPUTUSAN-1342 (CR-048 B48-T3)
#[tokio::test]
async fn patient_user_is_created_without_credentials_and_activation_mail_has_verify_password_and_whatsapp_actions()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("aktivasi");
    let p = env.register_patient(&mail).await;
    assert_eq!(env.account(p.account_id).await.0, "pending_provisioning");

    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let (status, subject, _) = env.account(p.account_id).await;
    assert_eq!(status, "pending_activation", "email belum diverifikasi");
    let subject = subject.unwrap();
    let user = env.kc.user(&subject).unwrap();
    assert_eq!(user.attrs, vec![p.intent_id.hyphenated().to_string()]);
    assert!(
        user.creds.is_empty(),
        "tanpa password/kredensial dari backend"
    );
    let create = env
        .kc
        .calls()
        .into_iter()
        .find(|(m, _, _)| m == "POST")
        .unwrap();
    assert!(
        create.2.get("credentials").is_none() && !create.2.to_string().contains("password"),
        "{}",
        create.2
    );

    // Niat lanjutan send_activation lalu email aksi: tepat dua aksi, 86400 detik, tanpa redirect/client.
    let activation = env.follow_up(p.intent_id, "send_activation").await.unwrap();
    let job = env.claim().await;
    assert_eq!(job.payload().unwrap().id("intent_id"), Some(activation));
    assert_eq!(
        env.worker.handle(job).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let mail_call = env
        .kc
        .calls()
        .into_iter()
        .find(|(_, uri, _)| uri.contains("execute-actions-email"))
        .unwrap();
    assert!(
        mail_call
            .1
            .ends_with("execute-actions-email?lifespan=86400"),
        "{}",
        mail_call.1
    );
    assert!(!mail_call.1.contains("redirect_uri") && !mail_call.1.contains("client_id"));
    assert_eq!(
        mail_call.2,
        json!(["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"])
    );
    assert_eq!(env.intent_status(activation).await, "succeeded");

    // Tidak ada reset password, kredensial, atau peran yang disentuh worker.
    for (_, uri, _) in env.kc.calls() {
        for banned in [
            "reset-password",
            "credentials/",
            "role-mappings",
            "groups",
            "impersonation",
        ] {
            assert!(!uri.contains(banned), "{uri}");
        }
    }
    let events = env.audit(p.account_id).await;
    assert_eq!(events.len(), 2);
    for e in &events {
        assert_event_complete(e, "e_10");
        assert!(!e.to_string().contains(&mail));
    }
    assert_eq!(events[0]["action_name"], "idp_user_provisioned");
    assert_eq!(events[1]["action_name"], "idp_activation_email_sent");
    env.assert_no_email_in_job_or_intent(&mail).await;
}

// trace: US-101 AC2b (tautan baru), AC2 (sudah dipakai: pengguna berkredensial tidak dikirimi lagi), ADR-030 butir 3
#[tokio::test]
async fn resend_sends_a_new_link_but_never_to_a_credentialed_or_foreign_user() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("kirimulang");
    let p = env.register_patient(&mail).await;
    let subject = env.provision(&p).await;
    // Email aktivasi pertama.
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.kc.count("PUT", "execute-actions-email"), 1);

    // Tautan kedaluwarsa: kirim ulang berhasil, email kedua.
    let resend = env.resend(p.account_id, p.intent_id).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(resend).await, "succeeded");
    assert_eq!(env.kc.count("PUT", "execute-actions-email"), 2);

    // Tautan sudah dipakai (password sudah dibuat): kirim ulang ditolak tanpa email.
    env.kc.edit(&subject, |u| u.creds = vec!["password".into()]);
    let used = env.resend(p.account_id, p.intent_id).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "idp_user_credentialed"),
        "{out:?}"
    );
    assert_eq!(env.intent_status(used).await, "rejected");
    // D6 (review DBA): penolakan kirim ulang tercatat audit E-10 hasil gagal, tanpa email.
    let refused: Vec<Value> = env
        .audit(p.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "idp_activation_email_refused")
        .collect();
    assert_eq!(refused.len(), 1);
    assert_event_complete(&refused[0], "e_10");
    assert_eq!(refused[0]["outcome_reason_code"], "idp_user_credentialed");
    assert!(!refused[0].to_string().contains(&mail));
    assert_eq!(env.kc.count("PUT", "execute-actions-email"), 2);

    // Pengguna Keycloak milik niat lain (atribut berbeda): ditolak tanpa email.
    env.kc.edit(&subject, |u| {
        u.creds.clear();
        u.attrs = vec![new_id().hyphenated().to_string()];
    });
    let foreign = env.resend(p.account_id, p.intent_id).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "intent_attribute_mismatch"),
        "{out:?}"
    );
    assert_eq!(env.intent_status(foreign).await, "rejected");
    assert_eq!(env.kc.count("PUT", "execute-actions-email"), 2);
}

// trace: US-101 AC1b, AC1c; ADR-030 butir 5, 6 (kegagalan Keycloak, kompensasi, pendaftaran ulang)
#[tokio::test]
async fn keycloak_failures_are_retried_and_permanent_failure_compensates_and_frees_the_email() {
    let _g = SERIAL.lock().await;
    let env = start().await;

    // (a) Keycloak mati: dicoba ulang, akun dan niat tetap menunggu (pasien tidak melihat galat, AC1c).
    let mail = email("mati");
    let p = env.register_patient(&mail).await;
    env.kc.down.store(true, Ordering::SeqCst);
    let out = env.run_next().await;
    env.kc.down.store(false, Ordering::SeqCst);
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert_eq!(env.account(p.account_id).await.0, "pending_provisioning");
    assert_eq!(env.intent_status(p.intent_id).await, "pending");
    // Keycloak pulih: sewa job habis, penyapu mengembalikannya, dan percobaan kedua berhasil.
    let later = FixedClock::new(env.claim_clock.now() + time::Duration::minutes(5));
    sweep_expired(&env.pool, &idp_job_types().unwrap(), &later)
        .await
        .unwrap();
    let job = env
        .claim_as(&WorkerId::new("idp_worker").unwrap(), &later)
        .await
        .expect("job dikembalikan penyapu");
    assert_eq!(job.attempt(), 2);
    assert_eq!(
        env.worker.handle(job).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.account(p.account_id).await.0, "pending_activation");
    // Email aktivasi menyusul sebagai niat lanjutan.
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );

    // (b) Email sudah dipakai pengguna Keycloak lain (409 tanpa atribut cocok): gagal permanen, akun, pasien,
    // dan penerima layanan dihapus lunak; pengguna Keycloak lain tidak tersentuh; email bebas lagi (AC1b).
    let taken = email("dipakai");
    let victim = env.kc.add(&taken, Vec::new());
    let q = env.register_patient(&taken).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "idp_email_taken"),
        "{out:?}"
    );
    assert_eq!(
        env.account(q.account_id).await.2.as_deref(),
        Some("idp_provisioning_failed")
    );
    assert_eq!(env.patient_rows_deleted(q.account_id).await, (1, 1));
    // D4/D5 (review DBA): penghapusan lunak oleh sistem (updated_by dan deleted_by NULL), event kegagalan merujuk
    // pasien dan penerima layanan yang ikut dihapus.
    let actors = sqlx::query_as::<_, (Option<Uuid>, Option<Uuid>)>(
        "SELECT p.updated_by, p.deleted_by FROM app.patient p WHERE p.account_id = $1",
    )
    .bind(q.account_id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    assert_eq!(actors, (None, None));
    let ids: (Uuid, Uuid) = sqlx::query_as(
        "SELECT p.id, c.id FROM app.patient p JOIN app.care_recipient c ON c.patient_id = p.id \
          WHERE p.account_id = $1",
    )
    .bind(q.account_id)
    .fetch_one(&env.pool)
    .await
    .unwrap();
    let failed: Vec<Value> = env
        .audit(q.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "idp_user_provisioning_failed")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_event_complete(&failed[0], "e_10");
    let dump = failed[0].to_string();
    assert!(dump.contains(&ids.0.hyphenated().to_string()), "{dump}");
    assert!(dump.contains(&ids.1.hyphenated().to_string()), "{dump}");
    assert!(env.kc.user(&victim).is_some(), "akun lain utuh");
    assert_eq!(env.kc.count("DELETE", USERS), 0);
    env.kc.users.lock().unwrap().retain(|u| u.id != victim);
    // Pendaftaran ulang dengan email yang sama berhasil dan bisa disediakan.
    let again = env.register_patient(&taken).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.account(again.account_id).await.0, "pending_activation");
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );

    // (c) Percobaan habis setelah POST berhasil: akun/pasien dihapus lunak, user Keycloak tanpa kredensial
    // dihapus berdasarkan ID lewat niat delete_orphan; yang berkredensial tidak.
    for (tag, credentialed) in [("habis", false), ("habis-kredensial", true)] {
        let mail = email(tag);
        let p = env.register_patient(&mail).await;
        let orphan = match env
            .admin
            .job(&SystemClock, None)
            .create_user(IdpRealm::Pasien, &mail, p.intent_id, None)
            .await
            .unwrap()
        {
            CreateOutcome::Created(id) => id,
            CreateOutcome::Conflict => panic!("bentrok"),
        };
        if credentialed {
            env.kc.edit(&orphan, |u| u.creds = vec!["password".into()]);
        }
        sqlx::query(
            "UPDATE app.job SET attempt_count = max_attempts - 1 \
             WHERE job_type = 'idp_create_user' AND status = 'queued' AND payload->>'intent_id' = $1",
        )
        .bind(p.intent_id.hyphenated().to_string())
        .execute(&env.pool)
        .await
        .unwrap();
        env.kc.down.store(true, Ordering::SeqCst);
        let out = env.run_next().await;
        env.kc.down.store(false, Ordering::SeqCst);
        assert!(
            matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "retries_exhausted"),
            "{out:?}"
        );
        assert_eq!(env.patient_rows_deleted(p.account_id).await, (1, 1));
        let comp = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
        let out = env.run_next().await;
        if credentialed {
            assert!(
                matches!(out, JobOutcome::FailedInTx(_, ref c) if c.as_str() == "idp_user_credentialed")
            );
            assert!(env.kc.user(&orphan).is_some());
        } else {
            assert_eq!(out, JobOutcome::Completed(LeaseOutcome::Applied));
            assert!(env.kc.user(&orphan).is_none());
            assert_eq!(env.intent_status(comp).await, "succeeded");
        }
    }
}

// trace: ADR-030 butir 3 (tujuan pasien hanya di realm pasien), KEPUTUSAN-495
#[tokio::test]
async fn patient_purpose_is_refused_outside_the_patient_realm_and_for_other_operations() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("tujuan");
    let p = env.register_patient(&mail).await;
    for (realm, kind) in [
        (IdpRealm::Korporat, IdpJobKind::CreateUser),
        (IdpRealm::Admin, IdpJobKind::CreateUser),
        (IdpRealm::Pasien, IdpJobKind::DeleteOrphan),
        (IdpRealm::Pasien, IdpJobKind::DisableUser),
    ] {
        let r = env
            .record(
                p.account_id,
                realm,
                kind,
                IntentPurpose::PatientSelfRegistration,
            )
            .await;
        assert!(
            matches!(r, Err(IntentError::InvalidIntent)),
            "{realm:?} {kind:?}"
        );
    }
}

const TTL: Duration = Duration::from_secs(7 * 24 * 3600);

// trace: US-101 AC1d (KEPUTUSAN-526; ADR-030 butir 3): penyapu kedaluwarsa mencatat niat, worker menghapus pengguna
// Keycloak milik pendaftaran itu (juga yang sudah berkredensial, supaya emailnya dapat mendaftar lagi); tidak pernah
// akun aktif, atau pengguna milik niat lain
#[tokio::test]
async fn expiry_deletes_the_users_own_keycloak_account_but_never_an_active_or_foreign_one() {
    let _g = SERIAL.lock().await;
    let env = start().await;

    // (a) Pendaftar sudah memakai tautan (password dibuat) tetapi tidak pernah masuk dalam 7 hari: penyapu hanya
    // mencatat niat (akun tetap hidup, email tetap terpakai); worker menghapus pengguna Keycloak lalu akun, pasien,
    // dan penerima layanan dihapus lunak di transaksi hasil yang sama.
    let (p, kc) = env.provisioned_and_mailed(&email("kedaluwarsa")).await;
    env.kc.edit(&kc, |u| u.creds = vec!["password".into()]);
    env.backdate(p.account_id).await;
    let r = sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    assert!(r.requested >= 1, "{r:?}");
    assert_eq!(env.account(p.account_id).await.0, "pending_activation");
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (0, 0));
    let intent = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(
        env.kc.user(&kc).is_none(),
        "pengguna Keycloak dihapus berdasarkan ID"
    );
    assert_eq!(env.intent_status(intent).await, "succeeded");
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (1, 1));
    assert_eq!(
        env.account(p.account_id).await.2.as_deref(),
        Some("registration_not_activated")
    );
    let events: Vec<Value> = env
        .audit(p.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "registration_expired_account_deleted")
        .collect();
    assert_eq!(events.len(), 1);
    assert_event_complete(&events[0], "e_16");

    // (b) Akun aplikasi aktif (login pertama sudah terjadi): niat kedaluwarsa palsu ditolak, pengguna utuh.
    let (q, kq) = env.provisioned_and_mailed(&email("aktif")).await;
    sqlx::query("UPDATE app.account SET status = 'active' WHERE id = $1")
        .bind(q.account_id)
        .execute(&env.pool)
        .await
        .unwrap();
    let forged = env.expiry_intent(q.account_id, q.intent_id).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "origin_state"),
        "{out:?}"
    );
    assert_eq!(env.intent_status(forged).await, "rejected");
    assert!(env.kc.user(&kq).is_some());

    // (c) Pengguna Keycloak milik niat lain (atribut berbeda): tidak ditemukan menurut niat asal, pengguna utuh.
    let (r, kr) = env.provisioned_and_mailed(&email("asing")).await;
    env.kc
        .edit(&kr, |u| u.attrs = vec![new_id().hyphenated().to_string()]);
    sqlx::query("UPDATE app.account SET created_at = now() - interval '8 days' WHERE id = $1")
        .bind(r.account_id)
        .execute(&env.pool)
        .await
        .unwrap();
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let intent = env.follow_up(r.intent_id, "delete_orphan").await.unwrap();
    // Pencarian menurut atribut niat asal tidak menemukan pengguna beratribut lain: tidak ada yang dihapus.
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(intent).await, "succeeded");
    assert!(env.kc.user(&kr).is_some());
    // Pengguna Keycloak tidak ada menurut niat asal: pendaftaran tetap dibersihkan di sisi aplikasi.
    assert_eq!(env.patient_rows_deleted(r.account_id).await, (1, 1));
}

// trace: US-101 AC1d (review F1-T50 putaran 2 butir 4a; ADR-030 revisi usulan): pengguna Keycloak yang sudah
// menyelesaikan login pertama (kredensial OTP ada) tetapi eventnya belum terbaca TIDAK dihapus: niat ditolak
// `idp_user_logged_in`, akun diaktivasi (E-10) dengan data utuh
#[tokio::test]
async fn expiry_never_deletes_a_user_who_already_completed_first_login_and_activates_the_account_instead()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (p, kc) = env.provisioned_and_mailed(&email("sudah-masuk")).await;
    env.kc
        .edit(&kc, |u| u.creds = vec!["password".into(), "otp".into()]);
    env.backdate(p.account_id).await;
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let intent = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&kc).is_some(), "pengguna Keycloak utuh");
    assert_eq!(env.kc.count("DELETE", USERS), 0);
    assert_eq!(env.intent_status(intent).await, "rejected");
    assert_eq!(env.account(p.account_id).await.0, "active");
    assert_eq!(env.account(p.account_id).await.2, None);
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (0, 0));
    let activated: Vec<Value> = env
        .audit(p.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "patient_account_activated")
        .collect();
    assert_eq!(activated.len(), 1);
    // Putaran berikutnya tidak menyentuh akun aktif.
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    assert_eq!(env.account(p.account_id).await.0, "active");
}

// trace: CR-048 B48-T3, KEPUTUSAN-1345: pasien yang sudah mendaftarkan nomor WhatsApp lewat tautan aktivasi (email,
// password, dan kode WhatsApp terbukti; tanpa kredensial OTP) tetapi login pertamanya belum terbaca TIDAK dihapus:
// niat ditolak `idp_user_logged_in`, akun diaktivasi. NEGATIF pasangannya: hanya password (tanpa nomor) tetap dihapus.
#[tokio::test]
async fn expiry_never_deletes_a_user_with_a_verified_whatsapp_number_but_still_deletes_password_only()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (p, kc) = env.provisioned_and_mailed(&email("wa-terdaftar")).await;
    env.kc.edit(&kc, |u| {
        u.creds = vec!["password".into()];
        u.wa_phone = true;
    });
    let (q, kq) = env.provisioned_and_mailed(&email("hanya-password")).await;
    env.kc.edit(&kq, |u| u.creds = vec!["password".into()]);
    env.backdate(p.account_id).await;
    env.backdate(q.account_id).await;
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let intent_p = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
    let intent_q = env.follow_up(q.intent_id, "delete_orphan").await.unwrap();
    for _ in 0..2 {
        assert_eq!(
            env.run_next().await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
    }
    assert!(
        env.kc.user(&kc).is_some(),
        "pengguna bernomor WhatsApp utuh"
    );
    assert_eq!(env.intent_status(intent_p).await, "rejected");
    assert_eq!(env.account(p.account_id).await.0, "active");
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (0, 0));
    assert!(
        env.kc.user(&kq).is_none(),
        "pengguna hanya-password dihapus"
    );
    assert_eq!(env.intent_status(intent_q).await, "succeeded");
    assert_eq!(env.patient_rows_deleted(q.account_id).await, (1, 1));
}

// trace: US-101 AC1, AC1d (review F1-T50 putaran 2 butir 4b): selama penghapusan kedaluwarsa masih diulang, akun
// tetap hidup dan email tetap terpakai, sehingga pendaftaran ulang ditolak (tidak ada akun kedua yang bisa
// terhapus); sesudah worker berhasil, email bebas dan pendaftaran baru dengan pengguna Keycloak barunya utuh
#[tokio::test]
async fn re_registration_during_pending_expiry_deletion_cannot_create_a_second_account_and_afterwards_works()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("ulang-daftar");
    let (p, kc) = env.provisioned_and_mailed(&mail).await;
    env.backdate(p.account_id).await;
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let intent = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();

    // Keycloak mati: penghapusan diulang.
    env.kc.down.store(true, Ordering::SeqCst);
    let out = env.run_next().await;
    env.kc.down.store(false, Ordering::SeqCst);
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert_eq!(env.intent_status(intent).await, "pending");
    assert_eq!(env.account(p.account_id).await.0, "pending_activation");

    // Pendaftaran ulang email yang sama ditolak: akun lama masih hidup.
    let mut tx = env.pool.begin().await.unwrap();
    let again = register_pending_account(
        &mut tx,
        &PendingAccountRequest {
            account_type: "patient",
            realm: IdpRealm::Pasien,
            email: &mail,
            full_name: Some("Pasien Sintetis"),
            purpose: IntentPurpose::PatientSelfRegistration,
            actor: IntentActor::SYSTEM,
            correlation_id: CorrelationId::new(),
        },
        &SystemClock,
    )
    .await;
    assert!(matches!(again, Err(IntentError::EmailInUse)));
    drop(tx);

    // Keycloak pulih: percobaan kedua menghapus pengguna lama, lalu akun lama dihapus lunak.
    let later = FixedClock::new(env.claim_clock.now() + time::Duration::minutes(5));
    sweep_expired(&env.pool, &idp_job_types().unwrap(), &later)
        .await
        .unwrap();
    let job = env
        .claim_as(&WorkerId::new("idp_worker").unwrap(), &later)
        .await
        .expect("job dikembalikan penyapu");
    assert_eq!(
        env.worker.handle(job).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&kc).is_none());
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (1, 1));

    // Sekarang email bebas: pendaftaran baru disediakan dan penggunanya tidak tersentuh niat lama.
    let b = env.register_patient(&mail).await;
    assert_ne!(b.account_id, p.account_id);
    let kb = env.provision(&b).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&kb).is_some());
    assert_eq!(env.account(b.account_id).await.0, "pending_activation");
    assert_eq!(env.patient_rows_deleted(b.account_id).await, (0, 0));
    assert_eq!(env.intent_status(intent).await, "succeeded");
}

// trace: ADR-030 butir 5 (review F1-T50 putaran 2 butir 4b): kompensasi niat akun lama yang masih menunggu tidak
// pernah menghapus pengguna maupun akun milik pendaftaran baru dengan email yang sama (sasaran dicari menurut
// atribut niat asal)
#[tokio::test]
async fn pending_compensation_of_an_old_registration_never_touches_the_new_one_with_the_same_email()
{
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("kompensasi-lama");
    let a = env.register_patient(&mail).await;
    let orphan = match env
        .admin
        .job(&SystemClock, None)
        .create_user(IdpRealm::Pasien, &mail, a.intent_id, None)
        .await
        .unwrap()
    {
        CreateOutcome::Created(id) => id,
        CreateOutcome::Conflict => panic!("bentrok"),
    };
    sqlx::query(
        "UPDATE app.job SET attempt_count = max_attempts - 1 \
         WHERE job_type = 'idp_create_user' AND status = 'queued' AND payload->>'intent_id' = $1",
    )
    .bind(a.intent_id.hyphenated().to_string())
    .execute(&env.pool)
    .await
    .unwrap();
    env.kc.down.store(true, Ordering::SeqCst);
    let out = env.run_next().await;
    env.kc.down.store(false, Ordering::SeqCst);
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "retries_exhausted"),
        "{out:?}"
    );
    let comp = env.follow_up(a.intent_id, "delete_orphan").await.unwrap();
    assert_eq!(env.intent_status(comp).await, "pending");
    // Pengguna yatim lama sudah hilang dari Keycloak (misalnya dibersihkan manual) sebelum kompensasi berjalan.
    env.kc.users.lock().unwrap().retain(|u| u.id != orphan);

    // Pendaftaran baru dengan email yang sama (akun lama sudah terhapus lunak) disediakan penuh.
    let b = env.register_patient(&mail).await;
    // Tiga job: kompensasi akun lama, create_user baru, dan kirim aktivasi baru; urutan apa pun aman.
    for _ in 0..3 {
        let out = env.run_next().await;
        assert!(
            matches!(out, JobOutcome::Completed(LeaseOutcome::Applied)),
            "{out:?}"
        );
    }
    assert_eq!(env.intent_status(comp).await, "succeeded");
    assert_eq!(env.account(b.account_id).await.0, "pending_activation");
    assert_eq!(env.patient_rows_deleted(b.account_id).await, (0, 0));
    let new_user = env.account(b.account_id).await.1.unwrap();
    assert!(env.kc.user(&new_user).is_some(), "pengguna baru utuh");
    assert_eq!(env.kc.count("DELETE", USERS), 0);
}

// trace: US-101 AC1d (review F1-T50 putaran 3 butir 2): pengguna Keycloak terhapus tetapi akun aplikasi sudah tidak
// menunggu (diaktivasi tepat pada jendela itu): tidak ada yang dihapus lunak, hasil ditandai di audit
// (`expiry_account_unchanged`, tanpa data pribadi) supaya dapat direkonsiliasi
#[tokio::test]
async fn expiry_marks_the_audit_when_the_keycloak_user_is_deleted_but_the_account_is_no_longer_pending()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (p, kc) = env.provisioned_and_mailed(&email("jendela")).await;
    env.backdate(p.account_id).await;
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let intent = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
    *env.kc.on_delete.lock().unwrap() = Some((env.pool.clone(), p.account_id));
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert!(env.kc.user(&kc).is_none());
    assert_eq!(env.intent_status(intent).await, "succeeded");
    assert_eq!(env.account(p.account_id).await.0, "active");
    assert_eq!(env.patient_rows_deleted(p.account_id).await, (0, 0));
    let marked: Vec<Value> = env
        .audit(p.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "idp_orphan_deleted")
        .collect();
    assert_eq!(marked.len(), 1);
    let dump = marked[0].to_string();
    assert!(dump.contains("expiry_account_unchanged"), "{dump}");
    assert!(!dump.contains('@'), "{dump}");
}

impl Env {
    /// Mengakhiri niat `pending` sebagai `failed` (percobaan habis) atau `rejected` seperti worker.
    async fn end_intent(&self, intent: Uuid, status: &str, reason: &str) {
        let mut tx = self.pool.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO app.idp_provisioning_intent_status_event \
                 (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'pending', $3, $4, 'system', $5)",
        )
        .bind(new_id())
        .bind(intent)
        .bind(status)
        .bind(reason)
        .bind(new_id())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.idp_provisioning_intent_state SET status = $2, version = 2 \
              WHERE idp_provisioning_intent_id = $1 AND version = 1",
        )
        .bind(intent)
        .bind(status)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn expiry_intent_count(&self, account: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.idp_provisioning_intent \
              WHERE account_id = $1 AND operation = 'delete_orphan' AND purpose = 'registration_expiry'",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

// trace: US-101 AC1d (review F1-T50 putaran 3 butir 4): penolakan permanen niat kedaluwarsa (mis.
// `intent_attribute_mismatch`) tidak dicatat ulang tiap jam; kegagalan sementara diulang paling banyak tiga niat
// per akun; akun yang sudah aktif tidak memicu peringatan keamanan `origin_state`
#[tokio::test]
async fn expiry_intent_is_not_re_recorded_after_a_permanent_rejection_and_is_capped_after_transient_failures()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;

    // (a) Niat ditolak permanen (mis. `intent_attribute_mismatch`): tidak ada niat kedua.
    let (p, kc) = env.provisioned_and_mailed(&email("ditolak-permanen")).await;
    env.backdate(p.account_id).await;
    sweep_once(&env.pool, &SystemClock, TTL, 1000)
        .await
        .unwrap();
    let first = env.follow_up(p.intent_id, "delete_orphan").await.unwrap();
    env.end_intent(first, "rejected", "intent_attribute_mismatch")
        .await;
    assert_eq!(env.intent_status(first).await, "rejected");
    // Dua jam kemudian (jam uji): penolakan permanen tetap tidak dicatat ulang.
    let later = |h: i64| FixedClock::new(SystemClock.now() + time::Duration::hours(h));
    sweep_once(&env.pool, &later(2), TTL, 1000).await.unwrap();
    assert_eq!(env.expiry_intent_count(p.account_id).await, 1);
    assert!(env.kc.user(&kc).is_some());

    // (b) Kegagalan sementara: diulang setelah jeda, berhenti di tiga niat. Job niat yang sudah diakhiri tidak
    // ikut diambil worker.
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running')",
    )
    .execute(&env.pool)
    .await
    .unwrap();
    let (q, _) = env.provisioned_and_mailed(&email("gagal-berulang")).await;
    env.backdate(q.account_id).await;
    for expected in 1..=3_i64 {
        sweep_once(&env.pool, &later(2 * expected), TTL, 1000)
            .await
            .unwrap();
        assert_eq!(env.expiry_intent_count(q.account_id).await, expected);
        let latest = sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM app.idp_provisioning_intent WHERE account_id = $1 \
               AND operation = 'delete_orphan' ORDER BY id DESC LIMIT 1",
        )
        .bind(q.account_id)
        .fetch_one(&env.pool)
        .await
        .unwrap();
        // Selama niat menunggu, atau baru gagal (< 1 jam), putaran lain tidak menambah niat.
        sweep_once(&env.pool, &later(2 * expected), TTL, 1000)
            .await
            .unwrap();
        assert_eq!(env.expiry_intent_count(q.account_id).await, expected);
        env.end_intent(latest, "failed", "retries_exhausted").await;
        sweep_once(&env.pool, &SystemClock, TTL, 1000)
            .await
            .unwrap();
        assert_eq!(env.expiry_intent_count(q.account_id).await, expected);
    }
    sweep_once(&env.pool, &later(10), TTL, 1000).await.unwrap();
    assert_eq!(
        env.expiry_intent_count(q.account_id).await,
        3,
        "batas tiga niat per akun"
    );
    assert_eq!(env.account(q.account_id).await.0, "pending_activation");
}

// ------------------------------------------------------------------ salin nomor ke profil (KEPUTUSAN-752, TD-460)

impl Env {
    async fn patient_phone(&self, account: Uuid) -> Option<String> {
        sqlx::query_scalar::<_, Option<String>>(
            "SELECT phone FROM app.patient WHERE account_id = $1 AND deleted_at IS NULL",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Event `profile_phone_synced` di outbox untuk penerima layanan pemilik akun `account`.
    async fn phone_synced_events(&self, account: Uuid) -> Vec<Value> {
        let owner: Uuid = sqlx::query_scalar(
            "SELECT c.id FROM app.care_recipient c JOIN app.patient p ON p.id = c.patient_id \
              WHERE p.account_id = $1 AND c.is_account_owner",
        )
        .bind(account)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let id = owner.hyphenated().to_string();
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox ORDER BY occurred_at, id",
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
        .into_iter()
        .filter(|p| {
            p["object_id"].as_str() == Some(id.as_str())
                && p["action_name"].as_str() == Some("profile_phone_synced")
        })
        .collect()
    }

    async fn sync_intent(&self, account: Uuid) -> Uuid {
        self.record(
            account,
            IdpRealm::Pasien,
            IdpJobKind::SyncWaPhone,
            IntentPurpose::WaPhoneSync,
        )
        .await
        .unwrap()
    }

    async fn reason(&self, intent: Uuid) -> Option<String> {
        self.scalar_text(
            "SELECT reason_code FROM app.idp_provisioning_intent_status_event \
              WHERE idp_provisioning_intent_id = $1 ORDER BY version DESC LIMIT 1",
            intent,
        )
        .await
    }

    /// Job IdP yang masih antre disingkirkan supaya hanya job berikutnya yang jatuh tempo.
    async fn cancel_queued_idp_jobs(&self) {
        sqlx::query(
            "UPDATE app.job SET status = 'cancelled', finished_at = now() \
             WHERE job_type LIKE 'idp\\_%' AND status = 'queued'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

/// Nomor sintetis kedua (bentuk simpan).
const PHONE_NEW: &str = "+6281200009876";

fn tail(calls: &[(String, String, Value)], from: usize) -> Vec<(String, String)> {
    calls
        .iter()
        .skip(from)
        .map(|(m, p, _)| (m.clone(), p.clone()))
        .collect()
}

// trace: KEPUTUSAN-752 satu nomor, TD-460, US-101/US-105 (positif lalu NEGATIF): nomor WhatsApp terverifikasi Keycloak
// disalin ke `patient.phone` dengan satu GET (tanpa panggilan tulis), event E-10 nama field saja tanpa nomor; nomor
// sama tidak menulis ulang; nomor pending saja, bentuk tidak sah, atau nilai ganda ditolak `wa_phone_missing` tanpa
// mengubah profil; pemulihan nomor (nomor baru) menimpa nomor lama.
#[tokio::test]
async fn verified_whatsapp_number_becomes_the_profile_phone_and_unverified_or_malformed_values_never_do()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (p, kc_id) = env.provisioned_and_mailed(&email("salin-nomor")).await;
    assert_eq!(env.patient_phone(p.account_id).await, None);
    // Penyediaan akun sudah memanggil PUT execute-actions-email; job salin nomor diukur sesudahnya.
    let put_setup = env.kc.count("PUT", &kc_id);
    let delete_setup = env.kc.count("DELETE", &kc_id);

    // Positif: tepat satu nomor terverifikasi.
    env.kc.edit(&kc_id, |u| {
        u.wa_values = Some((vec![PHONE.into()], vec![]));
    });
    let before = env.kc.calls().len();
    let intent = env.sync_intent(p.account_id).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(intent).await, "succeeded");
    assert_eq!(
        env.patient_phone(p.account_id).await.as_deref(),
        Some(PHONE)
    );
    assert_eq!(
        tail(&env.kc.calls(), before),
        vec![("GET".to_string(), format!("{USERS}/{kc_id}"))]
    );
    let synced = env.phone_synced_events(p.account_id).await;
    assert_eq!(synced.len(), 1);
    assert_event_complete(&synced[0], "e_10");
    let digits = &PHONE[3..];
    for payload in sqlx::query_scalar::<_, Value>("SELECT payload FROM app.audit_outbox")
        .fetch_all(&env.relay)
        .await
        .unwrap()
    {
        assert!(
            !payload.to_string().contains(digits),
            "nomor di audit: {payload}"
        );
    }

    // Nomor sama: niat berhasil, tanpa event profil baru.
    let again = env.sync_intent(p.account_id).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(env.intent_status(again).await, "succeeded");
    assert_eq!(env.phone_synced_events(p.account_id).await.len(), 1);

    // NEGATIF: hanya nomor pending, bentuk tidak sah, nilai ganda, kosong.
    for (verified, pending) in [
        (vec![], vec![PHONE_NEW.to_string()]),
        (vec!["6281200009876".to_string()], vec![]),
        (vec!["+62081200009876".to_string()], vec![]),
        (vec![PHONE_NEW.to_string(), PHONE.to_string()], vec![]),
        (vec![String::new()], vec![]),
    ] {
        env.kc.edit(&kc_id, |u| {
            u.wa_values = Some((verified.clone(), pending.clone()));
        });
        let bad = env.sync_intent(p.account_id).await;
        let out = env.run_next().await;
        assert!(
            matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "wa_phone_missing"),
            "{verified:?}: {out:?}"
        );
        assert_eq!(env.intent_status(bad).await, "rejected", "{verified:?}");
        assert_eq!(env.reason(bad).await.as_deref(), Some("wa_phone_missing"));
        assert_eq!(
            env.patient_phone(p.account_id).await.as_deref(),
            Some(PHONE)
        );
    }

    // Pemulihan nomor: nomor baru menimpa nomor lama, satu event lagi.
    env.kc.edit(&kc_id, |u| {
        u.wa_values = Some((vec![PHONE_NEW.into()], vec![]));
    });
    env.sync_intent(p.account_id).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    assert_eq!(
        env.patient_phone(p.account_id).await.as_deref(),
        Some(PHONE_NEW)
    );
    assert_eq!(env.phone_synced_events(p.account_id).await.len(), 2);
    // Job salin nomor tidak pernah menulis ke Keycloak.
    assert_eq!(env.kc.count("PUT", &kc_id), put_setup);
    assert_eq!(env.kc.count("DELETE", &kc_id), delete_setup);
}

// trace: KEPUTUSAN-752, TD-460 (NEGATIF): akun nonaktif ditolak tanpa panggilan Keycloak dan akun tanpa pengguna
// Keycloak ditolak, profil tidak berubah; Keycloak tidak tersedia = dicoba ulang, niat tetap `pending`; tujuan salin
// nomor di luar realm `pasien` atau untuk operasi lain ditolak sebelum menulis apa pun.
#[tokio::test]
async fn phone_sync_is_refused_for_wrong_account_state_missing_user_other_realms_and_retried_when_keycloak_is_down()
 {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let (p, kc_id) = env.provisioned_and_mailed(&email("salin-tolak")).await;
    env.kc.edit(&kc_id, |u| {
        u.wa_values = Some((vec![PHONE.into()], vec![]));
    });

    // Keycloak tidak tersedia: dicoba ulang, niat tetap pending, profil kosong.
    env.kc.down.store(true, Ordering::SeqCst);
    let intent = env.sync_intent(p.account_id).await;
    assert!(matches!(env.run_next().await, JobOutcome::Retry(_)));
    assert_eq!(env.intent_status(intent).await, "pending");
    assert_eq!(env.patient_phone(p.account_id).await, None);
    env.kc.down.store(false, Ordering::SeqCst);
    env.cancel_queued_idp_jobs().await;

    // Akun nonaktif: ditolak tanpa panggilan Keycloak.
    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
    )
    .bind(p.account_id)
    .execute(&env.pool)
    .await
    .unwrap();
    let before = env.kc.calls().len();
    let inactive = env.sync_intent(p.account_id).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "account_state"),
        "{out:?}"
    );
    assert_eq!(env.intent_status(inactive).await, "rejected");
    assert_eq!(env.reason(inactive).await.as_deref(), Some("account_state"));
    assert_eq!(env.kc.calls().len(), before);
    assert_eq!(env.patient_phone(p.account_id).await, None);

    // Akun aktif tetapi pengguna Keycloak sudah tiada.
    sqlx::query(
        "UPDATE app.account SET status = 'active', status_changed_at = now() WHERE id = $1",
    )
    .bind(p.account_id)
    .execute(&env.pool)
    .await
    .unwrap();
    env.kc.users.lock().unwrap().retain(|u| u.id != kc_id);
    let missing = env.sync_intent(p.account_id).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "idp_user_missing"),
        "{out:?}"
    );
    assert_eq!(
        env.reason(missing).await.as_deref(),
        Some("idp_user_missing")
    );
    assert_eq!(env.patient_phone(p.account_id).await, None);

    // Realm lain dan operasi lain untuk tujuan ini ditolak sebelum menulis apa pun.
    for realm in [IdpRealm::Korporat, IdpRealm::Nakes, IdpRealm::Admin] {
        assert!(matches!(
            env.record(
                p.account_id,
                realm,
                IdpJobKind::SyncWaPhone,
                IntentPurpose::WaPhoneSync
            )
            .await,
            Err(IntentError::InvalidIntent)
        ));
    }
    for (kind, purpose) in [
        (IdpJobKind::SyncWaPhone, IntentPurpose::Reconciliation),
        (IdpJobKind::LogoutUser, IntentPurpose::WaPhoneSync),
    ] {
        assert!(matches!(
            env.record(p.account_id, IdpRealm::Pasien, kind, purpose)
                .await,
            Err(IntentError::InvalidIntent)
        ));
    }
}
