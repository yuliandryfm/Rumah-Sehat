//! TD-1920 (US-110 bagian pasien, T1; ADR-030 amandemen 2026-12-13, TD-700): job worker IdP `idp_list_sessions` dan
//! `idp_end_session` dijalankan ujung ke ujung terhadap Keycloak **sungguhan** (Keycloak sekali pakai milik
//! `scripts/keycloak-check.sh ephemeral`), bukan tiruan Admin REST seperti `identity_session_list.rs`. Router lengkap
//! proses `api` dengan token realm uji, PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`), dan worker IdP dengan
//! klien `rs-backend-idp-worker` realm `pasien` (secret acak run itu).
//!
//! Bergerbang variabel lingkungan: tanpa `RS_KC_E2E_BASE_URL` test ini dilewati (lulus tanpa memeriksa apa pun), karena
//! `scripts/verify.sh` tidak menyalakan Keycloak. `infra/keycloak/test/keycloak_check.py` (skenario worker IdP realm
//! `pasien`) menyiapkan pengguna dan sesi sungguhan, menjalankan test ini dengan variabel di bawah, memastikan penanda
//! [`RAN_MARKER`] tercetak (test benar-benar berjalan, bukan dilewati), lalu memeriksa sisi Keycloak secara mandiri.
//!
//! - `RS_KC_E2E_BASE_URL`: URL dasar Keycloak (hanya 127.0.0.1).
//! - `RS_KC_E2E_IDP_WORKER_SECRET`: secret klien worker IdP realm `pasien` (tidak dicetak).
//! - `RS_KC_E2E_SUBJECT`: ID pengguna Keycloak pasien uji.
//! - `RS_KC_E2E_CURRENT_SESSION`, `RS_KC_E2E_OTHER_SESSION`: dua sesi aktif pengguna itu ("Sesi ini" dan sesi lain).
//! - `RS_KC_E2E_FOREIGN_SESSION`: sesi aktif pengguna Keycloak lain di realm yang sama.
//!
//! Negatif: niat `end_session` untuk sesi milik pengguna Keycloak lain ditolak `session_not_listed` tanpa pencabutan
//! (sesi itu tetap hidup, diperiksa `keycloak_check.py`); akun dengan subjek yang tidak ada di Keycloak = daftar sesi
//! ditolak `idp_user_missing`; variabel gerbang ada tetapi variabel lain kosong = test GAGAL (bukan dilewati diam-diam).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use platform_jobs::{
    Backoff, ClaimRequest, ClaimedJob, JobOutcome, JobType, LeaseOutcome, WorkerConfig, WorkerId,
    claim,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    IdpJobKind, IdpRealm, IdpUserAdmin, IdpWorker, IntentActor, IntentPurpose, IntentRequest,
    KeycloakAddress, PendingAccountRequest, RealmCredential, idp_job_types, record_intent,
    register_pending_account,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

/// Variabel gerbang: tanpa ini test dilewati.
const GATE: &str = "RS_KC_E2E_BASE_URL";
/// Dicetak sesudah semua asersi lulus; diperiksa `keycloak_check.py` supaya test yang dilewati tidak dihitung lulus.
const RAN_MARKER: &str = "TD-1920: job sesi IdP lulus terhadap Keycloak sungguhan";
const CLIENT: &str = "rs-backend-idp-worker";
const LISTS: &str = "/patient/v1/session-lists";

/// Masukan dari `keycloak_check.py`.
struct Input {
    base_url: String,
    secret: String,
    subject: String,
    current: String,
    other: String,
    foreign: String,
}

impl std::fmt::Debug for Input {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Input")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// Membaca masukan dari `lookup`. `Ok(None)` = gerbang tidak diset (dilewati); `Err(nama)` = gerbang diset tetapi
/// variabel `nama` kosong atau tidak ada.
fn read_input(lookup: impl Fn(&str) -> Option<String>) -> Result<Option<Input>, &'static str> {
    let Some(base_url) = lookup(GATE).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let need = |name: &'static str| lookup(name).filter(|v| !v.is_empty()).ok_or(name);
    Ok(Some(Input {
        base_url,
        secret: need("RS_KC_E2E_IDP_WORKER_SECRET")?,
        subject: need("RS_KC_E2E_SUBJECT")?,
        current: need("RS_KC_E2E_CURRENT_SESSION")?,
        other: need("RS_KC_E2E_OTHER_SESSION")?,
        foreign: need("RS_KC_E2E_FOREIGN_SESSION")?,
    }))
}

/// Pencari variabel dari peta uji.
fn from(m: HashMap<&'static str, &'static str>) -> impl Fn(&str) -> Option<String> {
    move |k: &str| m.get(k).map(|v| (*v).to_string())
}

// trace: TD-1920 (gerbang: tanpa variabel gerbang dilewati; gerbang tanpa variabel wajib lain = galat, tidak dilewati)
#[test]
fn the_gate_skips_only_when_the_base_url_is_unset() {
    let full: HashMap<&'static str, &'static str> = HashMap::from([
        (GATE, "http://127.0.0.1:1"),
        ("RS_KC_E2E_IDP_WORKER_SECRET", "s"),
        ("RS_KC_E2E_SUBJECT", "u"),
        ("RS_KC_E2E_CURRENT_SESSION", "a"),
        ("RS_KC_E2E_OTHER_SESSION", "b"),
        ("RS_KC_E2E_FOREIGN_SESSION", "c"),
    ]);
    assert!(read_input(from(HashMap::new())).unwrap().is_none());
    let mut empty_gate = full.clone();
    empty_gate.insert(GATE, "");
    assert!(read_input(from(empty_gate)).unwrap().is_none());
    assert!(read_input(from(full.clone())).unwrap().is_some());
    for missing in [
        "RS_KC_E2E_IDP_WORKER_SECRET",
        "RS_KC_E2E_SUBJECT",
        "RS_KC_E2E_CURRENT_SESSION",
        "RS_KC_E2E_OTHER_SESSION",
        "RS_KC_E2E_FOREIGN_SESSION",
    ] {
        let mut m = full.clone();
        m.remove(missing);
        assert_eq!(read_input(from(m)).unwrap_err(), missing);
        let mut m = full.clone();
        m.insert(missing, "");
        assert_eq!(read_input(from(m)).unwrap_err(), missing);
    }
    // Secret tidak tercetak di Debug.
    let shown = format!("{:?}", read_input(from(full)).unwrap().unwrap());
    assert!(
        !shown.contains("secret") && !shown.contains("\"s\""),
        "{shown}"
    );
}

async fn connect(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(4)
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
    worker: IdpWorker,
    addr: SocketAddr,
    keys: TestKeys,
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn start(input: &Input) -> Env {
    let pool = connect("RS_TEST_DB_APP_URL").await;
    // Job IdP sisa run lain tidak ikut diambil (DB efemeral milik run ini, tetapi tetap dibersihkan).
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
         last_error = 'test_cleanup' WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let creds = HashMap::from([(
        IdpRealm::Pasien,
        RealmCredential {
            client_id: CLIENT.into(),
            secret: Sensitive::new(input.secret.clone()),
        },
    )]);
    let address = input.base_url.parse::<KeycloakAddress>().unwrap();
    let admin = Arc::new(IdpUserAdmin::new(address, Duration::from_secs(10), creds).unwrap());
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
        worker,
        addr,
        keys,
    }
}

impl Env {
    /// Akun pasien aktif yang terikat ke pengguna Keycloak `subject`.
    async fn patient(&self, subject: &str) -> Uuid {
        // UUIDv7: awalan heks adalah cap waktu (sama untuk panggilan berdekatan), jadi ambil bagian acak di ujung.
        let uid = new_id().simple().to_string();
        let email = format!("pasien-td1920-{}@example.com", &uid[uid.len() - 12..]);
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
            .bind(subject)
            .execute(&self.pool)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, \
             last_error = 'test_cleanup' WHERE job_type = 'idp_create_user' AND status = 'queued'",
        )
        .execute(&self.pool)
        .await
        .unwrap();
        pending.account_id
    }

    /// Token realm `pasien` sesi `sid` (`auth_age_secs`: umur autentikasi, `None` = tanpa `auth_time`).
    fn token(&self, subject: &str, sid: &str, auth_age_secs: Option<i64>) -> String {
        let now = SystemClock.now().unix_timestamp();
        let mut claims = json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-pasien-mobile", "iat": now - 5, "exp": now + 300,
            "amr": ["pwd", "wa_otp"],
        });
        if let Some(a) = auth_age_secs {
            claims["auth_time"] = json!(now - a);
        }
        self.keys.pasien.sign(&claims).unwrap()
    }

    async fn call(&self, method: &str, path: &str, token: &str) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        request(self.addr, method, path, &[&auth]).await
    }

    async fn claim_kind(&self, kind: IdpJobKind) -> ClaimedJob {
        let types = vec![JobType::new(kind.job_type()).unwrap()];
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
        .unwrap_or_else(|| panic!("job {}", kind.job_type()))
    }

    async fn run(&self, kind: IdpJobKind) -> JobOutcome {
        let job = self.claim_kind(kind).await;
        self.worker.handle(job).await
    }

    /// Daftar sesi siap: minta, jalankan job `idp_list_sessions` terhadap Keycloak, lalu baca.
    async fn ready_list(&self, token: &str) -> Value {
        let r = self.call("POST", LISTS, token).await;
        assert_eq!(r.status, 202, "{}", r.body);
        let id = r.json()["data"]["session_list_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            self.run(IdpJobKind::ListSessions).await,
            JobOutcome::Completed(LeaseOutcome::Applied)
        );
        let r = self.call("GET", &format!("{LISTS}/{id}"), token).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["data"]["state"], "ready", "{}", r.body);
        r.json()["data"].clone()
    }

    async fn revoked(&self, sid: &str) -> bool {
        sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM app.session_revocation WHERE idp_session_id = $1 \
             AND reason_code = 'user_revoke')",
        )
        .bind(sid)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Niat `end_session` dengan sasaran `target` disisipkan langsung (meniru proses `api` yang keliru atau diretas).
    async fn inject_end_session(&self, account: Uuid, current: &str, target: &str) -> Uuid {
        let mut tx = self.pool.begin().await.unwrap();
        let intent = record_intent(
            &mut tx,
            &IntentRequest {
                account_id: account,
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
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(new_id())
        .bind(account)
        .bind(intent)
        .bind(current)
        .bind(target)
        .execute(&mut *tx)
        .await
        .unwrap();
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
}

fn session_ids(list: &Value) -> Vec<String> {
    list["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["session_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: TD-1920, TD-700; US-110 AC1, AC2, AC5 (ADR-030 amandemen 2026-12-13): job `idp_list_sessions` membaca sesi
// pengguna dari Keycloak sungguhan menjadi potret, job `idp_end_session` memeriksa kepemilikan sesi di Keycloak lalu
// mengakhirinya; negatif: sesi pengguna lain ditolak `session_not_listed` tanpa pencabutan, subjek yang tidak ada
// ditolak `idp_user_missing`
#[tokio::test]
async fn idp_session_jobs_against_real_keycloak() {
    let source = EnvSource::from_process();
    let input = match read_input(|k| source.optional_or(k, String::new()).ok()) {
        Ok(Some(i)) => i,
        Ok(None) => {
            eprintln!(
                "TD-1920 dilewati: {GATE} tidak diset (hanya dijalankan scripts/keycloak-check.sh ephemeral)"
            );
            return;
        }
        Err(name) => panic!("{GATE} diset tetapi {name} kosong"),
    };
    let env = start(&input).await;
    let account = env.patient(&input.subject).await;
    let me = env.token(&input.subject, &input.current, None);

    // AC1: potret dari Keycloak memuat kedua sesi pengguna; "Sesi ini" ditandai; sesi pengguna lain tidak ada.
    let list = env.ready_list(&me).await;
    let ids = session_ids(&list);
    assert!(ids.contains(&input.current), "{list}");
    assert!(ids.contains(&input.other), "{list}");
    assert!(!ids.contains(&input.foreign), "{list}");
    for s in list["sessions"].as_array().unwrap() {
        assert_eq!(s["app"], "patient_app", "{s}");
        assert!(s["ip_address"].is_string(), "{s}");
        assert!(s["started_at"].as_str().unwrap().ends_with('Z'), "{s}");
        assert!(s["last_active_at"].is_string(), "{s}");
        assert_eq!(
            s["is_current"] == true,
            s["session_id"] == input.current.as_str(),
            "{s}"
        );
    }

    // AC2: akhiri sesi lain (autentikasi ulang baru); worker memeriksa kepemilikan di Keycloak lalu DELETE.
    let fresh = env.token(&input.subject, &input.current, Some(30));
    let r = env
        .call(
            "DELETE",
            &format!("/patient/v1/sessions/{}", input.other),
            &fresh,
        )
        .await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(r.json()["data"]["ended_sessions"], 1, "{}", r.body);
    assert!(env.revoked(&input.other).await);
    assert_eq!(
        env.run(IdpJobKind::EndSession).await,
        JobOutcome::Completed(LeaseOutcome::Applied)
    );
    // Token sesi yang diakhiri ditolak; "Sesi ini" tetap berjalan.
    let other_token = env.token(&input.subject, &input.other, None);
    let r = env.call("POST", LISTS, &other_token).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    // Potret baru dari Keycloak: sesi lain sudah hilang di Keycloak, "Sesi ini" masih ada.
    let list = env.ready_list(&me).await;
    let ids = session_ids(&list);
    assert_eq!(ids, vec![input.current.clone()], "{list}");

    // Negatif (AC5, lapis worker): sesi milik pengguna Keycloak lain tidak ada di daftar sesi pengguna akun niat =
    // ditolak tanpa DELETE dan tanpa pencabutan (keycloak_check.py memastikan sesi itu tetap hidup di Keycloak).
    let intent = env
        .inject_end_session(account, &input.current, &input.foreign)
        .await;
    let out = env.run(IdpJobKind::EndSession).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "session_not_listed"),
        "{out:?}"
    );
    assert_eq!(env.intent_status(intent).await, "rejected");
    assert!(!env.revoked(&input.foreign).await);

    // Negatif: akun dengan subjek yang tidak ada di Keycloak = daftar sesi ditolak, tanpa potret.
    let ghost = new_id().hyphenated().to_string();
    env.patient(&ghost).await;
    let r = env
        .call("POST", LISTS, &env.token(&ghost, "sesi-hantu", None))
        .await;
    assert_eq!(r.status, 202, "{}", r.body);
    let out = env.run(IdpJobKind::ListSessions).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "idp_user_missing"),
        "{out:?}"
    );

    println!("{RAN_MARKER}");
}
