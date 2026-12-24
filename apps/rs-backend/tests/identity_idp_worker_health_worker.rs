//! US-202 bagian B1 (T1; ADR-030 langkah 4-6 untuk realm `nakes`, ADR-011 butir 6; KEPUTUSAN-1741, KEPUTUSAN-1742):
//! worker IdP untuk pendaftaran tenaga kesehatan terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`) dan
//! tiruan Admin REST Keycloak realm `nakes` di 127.0.0.1 yang menyimpan pengguna (atribut `rs_intent_id`) dan mencatat
//! setiap panggilan. Pola dan tiruan sama dengan `identity_idp_worker_patient.rs` (realm `pasien`). Tanpa variabel
//! `RS_TEST_DB_*` test GAGAL.
//!
//! Job IdP berbagi tabel `app.job`, sehingga test di berkas ini berjalan satu per satu dan setiap test mulai dengan
//! menggagalkan job IdP sisa test lain. Pemindaian outbox audit selalu disaring ID objek milik test.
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
};
use rs_backend::modules::identity::api::{
    IdpRealm, IdpUserAdmin, IdpWorker, IntentActor, IntentError, IntentPurpose, KeycloakAddress,
    PendingAccount, PendingAccountRequest, PhoneCryptoError, PhoneFuture, PhoneOpener,
    RealmCredential, SealedPhone, idp_job_types, register_pending_account,
};
use rs_backend::modules::practitioner::api::{
    LicenseInput, NewHealthWorker, Profession, create_pending_health_worker, validate_licenses,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const SECRET: &str = "rahasia-uji-idp-worker-nakes-0123456789";
const CLIENT: &str = "rs-backend-idp-worker";
const USERS: &str = "/admin/realms/nakes/users";
/// Nomor sintetis bentuk simpan.
const PHONE: &str = "+6281200006543";

// ------------------------------------------------------------------------------- tiruan Keycloak

#[derive(Clone, Debug)]
struct KcUser {
    id: String,
    email: String,
    attrs: Vec<String>,
}

#[derive(Default)]
struct Kc {
    users: Mutex<Vec<KcUser>>,
    calls: Mutex<Vec<(String, String, Value)>>,
}

type S = Arc<Kc>;

impl Kc {
    fn calls(&self) -> Vec<(String, String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn add(&self, email: &str, attrs: Vec<String>) -> String {
        let id = new_id().hyphenated().to_string();
        self.users.lock().unwrap().push(KcUser {
            id: id.clone(),
            email: email.to_string(),
            attrs,
        });
        id
    }
    fn user(&self, id: &str) -> Option<KcUser> {
        self.users
            .lock()
            .unwrap()
            .iter()
            .find(|u| u.id == id)
            .cloned()
    }
}

fn rep(u: &KcUser) -> Value {
    json!({"id": u.id, "username": u.email, "email": u.email, "enabled": true,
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
    if path == "/realms/nakes/protocol/openid-connect/token" {
        let form = String::from_utf8(body.to_vec()).unwrap();
        if form.contains(&format!("client_id={CLIENT}"))
            && form.contains(&format!("client_secret={SECRET}"))
        {
            return (
                StatusCode::OK,
                axum::Json(json!({"access_token": "token-akses-uji-nakes", "expires_in": 300})),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-uji-nakes")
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
            Some(_) => axum::Json(json!([])).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("PUT", _, [id, "execute-actions-email"]) => {
            if f.user(id).is_some() {
                StatusCode::NO_CONTENT.into_response()
            } else {
                StatusCode::NOT_FOUND.into_response()
            }
        }
        ("DELETE", _, [id]) => {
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

/// Tiruan dekripsi Transit: ciphertext tiruan `vault:v1:<ID niat>:<nomor>`; context lain ditolak seperti OpenBao.
#[derive(Debug, Default)]
struct FakeOpener;

impl PhoneOpener for FakeOpener {
    fn open<'a>(
        &'a self,
        sealed: &'a SealedPhone,
        intent: Uuid,
    ) -> PhoneFuture<'a, phone_id::LoginPhone> {
        Box::pin(async move {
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
    worker: IdpWorker,
    claim_clock: FixedClock,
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
                IdpRealm::Nakes,
                RealmCredential {
                    client_id: CLIENT.into(),
                    secret: Sensitive::new(SECRET.into()),
                },
            )]),
        )
        .unwrap(),
    );
    let cfg = WorkerConfig::new(
        WorkerId::new("idp_worker").unwrap(),
        idp_job_types().unwrap(),
        10,
        time::Duration::seconds(60),
        Backoff::new(time::Duration::seconds(1), time::Duration::seconds(5)).unwrap(),
    )
    .unwrap();
    let worker = IdpWorker::new(pool.clone(), Arc::new(SystemClock), admin, cfg)
        .unwrap()
        .with_phone_opener(Arc::new(FakeOpener) as Arc<dyn PhoneOpener>);
    Env {
        pool,
        relay,
        kc,
        worker,
        claim_clock: FixedClock::new(SystemClock.now() + time::Duration::hours(1)),
    }
}

fn email(tag: &str) -> String {
    format!(
        "nakes-{tag}-{}@example.com",
        &new_id().simple().to_string()[20..]
    )
}

impl Env {
    /// Pendaftaran tenaga kesehatan seperti `api`: akun + niat + job, penyangga nomor, profil dan izin STR/SIP.
    async fn register_health_worker(&self, mail: &str) -> (PendingAccount, Uuid) {
        let mut tx = self.pool.begin().await.unwrap();
        let p = register_pending_account(
            &mut tx,
            &PendingAccountRequest {
                account_type: "health_worker",
                realm: IdpRealm::Nakes,
                email: mail,
                full_name: Some("Nakes Sintetis"),
                purpose: IntentPurpose::HealthWorkerSelfRegistration,
                actor: IntentActor {
                    actor_type: "health_worker",
                    account_id: None,
                },
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.idp_phone_pending (id, intent_id, ciphertext, key_version, expires_at) \
             VALUES ($1, $2, $3, 1, now() + interval '48 hours')",
        )
        .bind(new_id())
        .bind(p.intent_id)
        .bind(format!("vault:v1:{}:{PHONE}", p.intent_id.simple()))
        .execute(&mut *tx)
        .await
        .unwrap();
        let partner = new_id();
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, 'PT Klinik Worker', 'Klinik Worker', 'clinic', 'Jl. Uji', 'DKI Jakarta', 'Jakarta Pusat', \
                     'Asia/Jakarta', 'rme_minimal', 'active', 'not_started', now())",
        )
        .bind(partner)
        .execute(&mut *tx)
        .await
        .unwrap();
        let licenses = validate_licenses(
            &LicenseInput {
                str_number: "STR-WORKER",
                sip_number: "SIP-WORKER",
                sip_expires_on: "2099-01-01",
            },
            SystemClock.now(),
        )
        .unwrap();
        let hw = create_pending_health_worker(
            &mut tx,
            &NewHealthWorker {
                account_id: p.account_id,
                partner_id: partner,
                full_name: "Nakes Sintetis",
                profession: Profession::Physiotherapist,
                licenses: &licenses,
                now: SystemClock.now(),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        (p, hw)
    }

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

    async fn account(&self, id: Uuid) -> (String, Option<String>, Option<String>) {
        sqlx::query_as::<_, (String, Option<String>, Option<String>)>(
            "SELECT status, idp_subject, delete_reason FROM app.account WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn follow_up(&self, origin: Uuid, operation: &str) -> Option<(Uuid, String)> {
        sqlx::query_as::<_, (Uuid, String)>(
            "SELECT id, purpose FROM app.idp_provisioning_intent WHERE origin_intent_id = $1 AND operation = $2",
        )
        .bind(origin)
        .bind(operation)
        .fetch_optional(&self.pool)
        .await
        .unwrap()
    }

    /// Payload audit di outbox untuk objek `object` saja (disaring di SQL, nilai unik test).
    async fn audit(&self, object: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(object.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn deleted_rows(&self, health_worker: Uuid) -> (i64, i64) {
        let hw = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.health_worker WHERE id = $1 AND deleted_at IS NOT NULL \
               AND updated_by IS NULL AND deleted_by IS NULL",
        )
        .bind(health_worker)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        let lic = sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.health_worker_license WHERE health_worker_id = $1 AND deleted_at IS NOT NULL",
        )
        .bind(health_worker)
        .fetch_one(&self.pool)
        .await
        .unwrap();
        (hw, lic)
    }
}

// trace: US-202 B1, ADR-011 butir 6, ADR-030 langkah 4-6, CR-048 B48-T5: pengguna realm nakes dibuat tanpa kredensial
// dengan nomor belum terverifikasi, lalu email aktivasi berisi verifikasi email, atur password, dan daftar WhatsApp
#[tokio::test]
async fn health_worker_user_is_created_with_pending_phone_and_activation_mail_has_three_actions() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let mail = email("aktivasi");
    let (p, hw) = env.register_health_worker(&mail).await;
    assert_eq!(
        env.run_next().await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    let (status, subject, _) = env.account(p.account_id).await;
    assert_eq!(status, "pending_activation");
    let subject = subject.unwrap();
    assert_eq!(
        env.kc.user(&subject).unwrap().attrs,
        vec![p.intent_id.hyphenated().to_string()]
    );
    let create = env
        .kc
        .calls()
        .into_iter()
        .find(|(m, path, _)| m == "POST" && path == USERS)
        .unwrap();
    let pending = create.2["attributes"]["rs_wa_phone_pending"][0]
        .as_str()
        .unwrap()
        .to_string();
    assert!(pending.ends_with("81200006543"), "{pending}");
    assert!(create.2["attributes"].get("rs_wa_phone").is_none());
    assert!(create.2.get("credentials").is_none() && !create.2.to_string().contains("password"));
    let buffered: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app.idp_phone_pending WHERE intent_id = $1")
            .bind(p.intent_id)
            .fetch_one(&env.pool)
            .await
            .unwrap();
    assert_eq!(buffered, 0, "penyangga nomor dihapus di transaksi hasil");

    let (activation, purpose) = env.follow_up(p.intent_id, "send_activation").await.unwrap();
    assert_eq!(purpose, "health_worker_self_registration");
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
        mail_call.1.starts_with(USERS)
            && mail_call
                .1
                .ends_with("execute-actions-email?lifespan=86400"),
        "{}",
        mail_call.1
    );
    assert_eq!(
        mail_call.2,
        json!(["VERIFY_EMAIL", "UPDATE_PASSWORD", "rs-wa-enroll"])
    );
    let events = env.audit(p.account_id).await;
    assert_eq!(events.len(), 2, "{events:?}");
    for e in &events {
        assert_event_complete(e, "e_10");
        assert!(!e.to_string().contains(&mail));
    }
    assert_eq!(events[0]["action_name"], "idp_user_provisioned");
    assert_eq!(events[1]["action_name"], "idp_activation_email_sent");
    // Profil tetap menunggu verifikasi (status verifikasi bukan urusan worker IdP).
    assert_eq!(env.deleted_rows(hw).await, (0, 0));
}

// trace: US-202 B1, ADR-030 butir 5: kegagalan permanen menghapus lunak akun, profil, dan izin; email bebas lagi
#[tokio::test]
async fn permanent_failure_soft_deletes_the_profile_and_licenses_and_audits_the_profile_id() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let taken = email("dipakai");
    let _other = env.kc.add(&taken, Vec::new());
    let (p, hw) = env.register_health_worker(&taken).await;
    let out = env.run_next().await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "idp_email_taken"),
        "{out:?}"
    );
    assert_eq!(
        env.account(p.account_id).await.2.as_deref(),
        Some("idp_provisioning_failed")
    );
    assert_eq!(env.deleted_rows(hw).await, (1, 2));
    let failed: Vec<Value> = env
        .audit(p.account_id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "idp_user_provisioning_failed")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_event_complete(&failed[0], "e_10");
    assert!(
        failed[0].to_string().contains(&hw.hyphenated().to_string()),
        "{}",
        failed[0]
    );
    assert!(!failed[0].to_string().contains("STR-WORKER"));
    // Email bebas: pendaftaran ulang membuat akun dan profil baru.
    env.kc.users.lock().unwrap().clear();
    let (again, hw2) = env.register_health_worker(&taken).await;
    assert_ne!(again.account_id, p.account_id);
    assert_ne!(hw2, hw);
}

// trace: US-202 B1, ADR-030 langkah 1 (tujuan pendaftaran tenaga kesehatan ditolak di realm lain, tanpa efek)
#[tokio::test]
async fn health_worker_purpose_is_refused_outside_the_nakes_realm() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    for (realm, account_type) in [
        (IdpRealm::Pasien, "patient"),
        (IdpRealm::Korporat, "corporate_admin"),
        (IdpRealm::Admin, "rs_admin"),
    ] {
        let mail = email("salah-realm");
        let mut tx = env.pool.begin().await.unwrap();
        let r = register_pending_account(
            &mut tx,
            &PendingAccountRequest {
                account_type,
                realm,
                email: &mail,
                full_name: Some("Salah Realm"),
                purpose: IntentPurpose::HealthWorkerSelfRegistration,
                actor: IntentActor::SYSTEM,
                correlation_id: CorrelationId::new(),
            },
            &SystemClock,
        )
        .await;
        assert_eq!(r.err(), Some(IntentError::InvalidIntent), "{realm:?}");
        tx.rollback().await.unwrap();
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM app.account WHERE lower(email) = lower($1)")
                .bind(&mail)
                .fetch_one(&env.pool)
                .await
                .unwrap();
        assert_eq!(n, 0);
    }
    // Tujuan pasien di realm nakes juga ditolak.
    let mail = email("tujuan-pasien");
    let mut tx = env.pool.begin().await.unwrap();
    let r = register_pending_account(
        &mut tx,
        &PendingAccountRequest {
            account_type: "health_worker",
            realm: IdpRealm::Nakes,
            email: &mail,
            full_name: None,
            purpose: IntentPurpose::PatientSelfRegistration,
            actor: IntentActor::SYSTEM,
            correlation_id: CorrelationId::new(),
        },
        &SystemClock,
    )
    .await;
    assert_eq!(r.err(), Some(IntentError::InvalidIntent));
    tx.rollback().await.unwrap();
}

// trace: TD-1530 (KEPUTUSAN-2590); NEG: profil tenaga kesehatan tidak pernah ditulis untuk akun bukan tenaga kesehatan
// (pasien, akun tenaga kesehatan yang sudah dihapus lunak, akun yang tidak ada), sehingga `health_worker.account_id`
// selalu menunjuk akun `health_worker` dan jalur `order_corrupt` konfirmasi pembayaran konsultasi tidak dapat terjadi
#[tokio::test]
async fn health_worker_profile_is_refused_for_an_account_that_is_not_a_health_worker() {
    let _g = SERIAL.lock().await;
    let env = start().await;
    let patient = new_id();
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
         full_name) VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now(), 'Pasien Sintetis')",
    )
    .bind(patient)
    .bind(format!("uji-penjaga-{}", patient.simple()))
    .bind(format!("penjaga.{}@contoh.invalid", patient.simple()))
    .execute(&env.pool)
    .await
    .unwrap();
    // Akun tenaga kesehatan yang sudah dihapus lunak juga bukan sasaran yang sah.
    let (deleted, _) = env.register_health_worker(&email("penjaga-terhapus")).await;
    sqlx::query("UPDATE app.account SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1")
        .bind(deleted.account_id)
        .execute(&env.pool)
        .await
        .unwrap();
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM app.health_worker")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    let licenses = validate_licenses(
        &LicenseInput {
            str_number: "STR-PENJAGA",
            sip_number: "SIP-PENJAGA",
            sip_expires_on: "2099-01-01",
        },
        SystemClock.now(),
    )
    .unwrap();
    for target in [patient, deleted.account_id, new_id()] {
        let mut tx = env.pool.begin().await.unwrap();
        let r = create_pending_health_worker(
            &mut tx,
            &NewHealthWorker {
                account_id: target,
                partner_id: new_id(),
                full_name: "Nakes Sintetis",
                profession: Profession::Physiotherapist,
                licenses: &licenses,
                now: SystemClock.now(),
            },
        )
        .await;
        assert_eq!(
            r.err(),
            Some(rs_backend::modules::practitioner::api::PractitionerError::NotHealthWorkerAccount)
        );
        tx.rollback().await.unwrap();
    }
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM app.health_worker")
        .fetch_one(&env.pool)
        .await
        .unwrap();
    assert_eq!(before, after);
}
