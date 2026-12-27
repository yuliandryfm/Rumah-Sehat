//! F1-T50 dan F1-T51 (T1; US-101 AC1, AC1a-AC1c, AC2b, AC3, AC4; US-104 AC2, AC5; US-105 AC1a-AC1b; ADR-030 butir
//! 2, 5, 7; KEPUTUSAN-303, KEPUTUSAN-495, KEPUTUSAN-496): pendaftaran pasien `POST /patient/v1/registrations` dan
//! kirim ulang verifikasi `POST /patient/v1/email-verifications` memakai proses `api` lengkap (router produksi)
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan Valkey efemeral
//! (Docker) untuk kuota email per alamat. Tanpa variabel `RS_TEST_DB_*` dan Docker test GAGAL.
//!
//! Proses `api` tidak memanggil Keycloak (TD-30): efek Keycloak (buat pengguna, email aktivasi, kompensasi) diuji
//! di `identity_idp_worker_patient.rs` terhadap tiruan Admin REST.
//!
//! Yang diuji: pendaftaran baru membuat akun `pending_provisioning` tanpa `idp_subject`, `patient`, penerima layanan
//! pemilik dengan data diri, bukti persetujuan per butir, satu niat `create_user` dan satu job berisi ID niat saja,
//! serta E-04/E-13 lengkap tanpa data pribadi; password tidak diterima; email terdaftar (jawaban, status, header,
//! dan waktu seragam, nol efek, email "sudah punya akun" dibatasi kuota, E-04 gagal); persetujuan hilang dan versi
//! basi; validasi per field (usia minimum); batas laju per IP; kirim ulang (seragam, hanya akun belum terverifikasi,
//! kuota 1/60 detik, Valkey mati diam, 429 per IP).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod idp_cursor_support;
mod valkey_support;

use common::Resp;
use foundation::{Clock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    EmailQuota, ExpirySettings, PatientRegistrationGuard, PhoneCryptoError, PhoneFuture,
    PhoneSealer, RateLimitSettings, SealedPhone, sweep_if_reader_healthy, sweep_once,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use valkey_support::ValkeyContainer;

const REGISTER: &str = "/patient/v1/registrations";
const RESEND: &str = "/patient/v1/email-verifications";
/// Seed draf teks persetujuan pasien dan butir wajibnya (migrasi 20261126200000).
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";

async fn pool(var: &str) -> PgPool {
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

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Nomor WhatsApp sintetis formulir (bentuk masukan pengguna) dan bentuk simpannya.
const PHONE_INPUT: &str = "0812-0000-4321";
const PHONE_DIGITS: &str = "81200004321";

/// Tiruan enkripsi Transit (CR-048 B48-T5): ciphertext berbentuk `vault:v1:` tanpa nomor terbuka; menghitung
/// panggilan supaya test dapat memastikan validasi terjadi sebelum OpenBao dipanggil. `fail` = OpenBao tidak tersedia.
#[derive(Debug, Default)]
struct FakeSealer {
    calls: AtomicUsize,
    fail: bool,
}

impl PhoneSealer for FakeSealer {
    fn seal<'a>(
        &'a self,
        phone: &'a phone_id::LoginPhone,
        intent: Uuid,
    ) -> PhoneFuture<'a, SealedPhone> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(PhoneCryptoError::Unavailable);
            }
            // Bukti sederhana keterikatan ke niat tanpa memuat nomor: panjang nomor + ID niat.
            Ok(SealedPhone {
                ciphertext: foundation::Sensitive::new(format!(
                    "vault:v1:uji-{}-{}",
                    phone.expose().len(),
                    intent.simple()
                )),
                key_version: 1,
            })
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Sealer {
    Working,
    Failing,
    Missing,
}

struct Options {
    min_response: Duration,
    rate_budget: u32,
    valkey: Option<Arc<ValkeyContainer>>,
    sealer: Sealer,
}

impl Options {
    fn quick() -> Self {
        Self {
            min_response: Duration::ZERO,
            rate_budget: 10_000,
            valkey: None,
            sealer: Sealer::Working,
        }
    }

    fn with_valkey(mut self) -> Self {
        self.valkey = Some(Arc::new(ValkeyContainer::start()));
        self
    }
}

struct World {
    addr: SocketAddr,
    app: PgPool,
    relay: PgPool,
    _valkey: Option<Arc<ValkeyContainer>>,
    sealer: Arc<FakeSealer>,
}

async fn world(o: Options) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = common::TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let quota = match &o.valkey {
        Some(v) => EmailQuota::new(v.client(Duration::from_secs(2))),
        // Valkey tidak terjangkau: kuota gagal-tertutup (tidak ada email), jawaban tetap seragam.
        None => EmailQuota::new(
            valkey::Valkey::connect_lazy(&valkey::ValkeyConfig {
                url: foundation::Sensitive::new("redis://127.0.0.1:9".to_string()),
                op_timeout: Duration::from_millis(50),
            })
            .unwrap(),
        ),
    };
    let settings = RateLimitSettings {
        per_source: o.rate_budget,
        per_prefix48: o.rate_budget.saturating_mul(10),
        global: 1_000_000,
        window: Duration::from_secs(3600),
    };
    let sealer = Arc::new(FakeSealer {
        calls: AtomicUsize::new(0),
        fail: o.sealer == Sealer::Failing,
    });
    let mut guard = PatientRegistrationGuard::with_settings(settings, None, Some(quota));
    if o.sealer != Sealer::Missing {
        guard = guard.with_phone_sealer(Arc::clone(&sealer) as Arc<dyn PhoneSealer>);
    }
    guard.min_response = o.min_response;
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    )
    .with_patient_registration_guard(guard);
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        app,
        relay,
        _valkey: o.valkey,
        sealer,
    }
}

#[derive(Clone)]
struct Form {
    email: String,
    full_name: String,
    birth_date: String,
}

impl Form {
    fn new() -> Self {
        Self {
            email: format!("pasien-{}@example.com", random_hex(6)),
            full_name: format!(
                "Siti Uji {}",
                random_hex(2).replace(|c: char| c.is_ascii_digit(), "x")
            ),
            birth_date: "1990-05-17".to_string(),
        }
    }

    fn body(&self) -> Value {
        json!({
            "email": self.email,
            "full_name": self.full_name,
            "birth_date": self.birth_date,
            "sex": "female",
            "whatsapp_phone": PHONE_INPUT,
            "consent_text_version_id": SEED_VERSION,
            "accepted_consent_item_ids": [SEED_ITEM],
        })
    }
}

/// Isi respons tanpa `correlation_id` (berbeda per permintaan).
fn answer(r: &Resp) -> (u16, Value) {
    let mut v = r.json();
    if let Some(o) = v.as_object_mut() {
        o.remove("correlation_id");
    }
    (r.status, v)
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn field_names(r: &Resp) -> Vec<String> {
    let mut v: Vec<String> = r.json()["metadata"]["errors"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e["field"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Baris yang tidak boleh berubah oleh pendaftaran yang ditolak atau diseragamkan, dibatasi pada email uji
/// (test lain berjalan paralel di database yang sama).
#[derive(Debug, PartialEq, Eq)]
struct Counts {
    accounts: i64,
    patients: i64,
    recipients: i64,
    intents: i64,
    jobs: i64,
    consents: i64,
}

impl World {
    async fn register(&self, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", REGISTER, &[], body).await
    }

    async fn resend(&self, email: &str) -> Resp {
        common::request_json(self.addr, "POST", RESEND, &[], &json!({ "email": email })).await
    }

    async fn counts(&self, email: &str) -> Counts {
        let r = sqlx::query!(
            r#"SELECT
                 (SELECT count(*) FROM app.account a
                   WHERE a.idp_realm = 'pasien' AND lower(a.email) = lower($1)) AS "accounts!",
                 (SELECT count(*) FROM app.patient p
                   WHERE p.account_id IN (SELECT a.id FROM app.account a
                                           WHERE a.idp_realm = 'pasien' AND lower(a.email) = lower($1))) AS "patients!",
                 (SELECT count(*) FROM app.care_recipient c
                   WHERE c.patient_id IN (SELECT p.id FROM app.patient p
                                           WHERE p.account_id IN (SELECT a.id FROM app.account a
                                                                   WHERE a.idp_realm = 'pasien'
                                                                     AND lower(a.email) = lower($1)))) AS "recipients!",
                 (SELECT count(*) FROM app.idp_provisioning_intent i
                   WHERE i.account_id IN (SELECT a.id FROM app.account a
                                           WHERE a.idp_realm = 'pasien' AND lower(a.email) = lower($1))) AS "intents!",
                 (SELECT count(*) FROM app.job j
                   WHERE j.job_type LIKE 'idp\_%'
                     AND (j.payload ->> 'intent_id')::uuid IN (
                           SELECT i.id FROM app.idp_provisioning_intent i
                            WHERE i.account_id IN (SELECT a.id FROM app.account a
                                                    WHERE a.idp_realm = 'pasien'
                                                      AND lower(a.email) = lower($1)))) AS "jobs!",
                 (SELECT count(*) FROM app.consent_record r
                   WHERE r.patient_id IN (SELECT p.id FROM app.patient p
                                           WHERE p.account_id IN (SELECT a.id FROM app.account a
                                                                   WHERE a.idp_realm = 'pasien'
                                                                     AND lower(a.email) = lower($1)))) AS "consents!""#,
            email,
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        Counts {
            accounts: r.accounts,
            patients: r.patients,
            recipients: r.recipients,
            intents: r.intents,
            jobs: r.jobs,
            consents: r.consents,
        }
    }

    /// Baris penyangga nomor (CR-048 B48-T5) milik akun dengan email itu: (ID niat, ciphertext, versi kunci, umur).
    async fn phone_rows(&self, email: &str) -> Vec<(Uuid, String, i32, i64)> {
        sqlx::query!(
            r#"SELECT b.intent_id AS "intent!", b.ciphertext AS "ct!", b.key_version AS "v!",
                      extract(epoch FROM (b.expires_at - b.created_at))::bigint AS "ttl!"
                 FROM app.idp_phone_pending b
                 JOIN app.idp_provisioning_intent i ON i.id = b.intent_id
                 JOIN app.account a ON a.id = i.account_id
                WHERE a.idp_realm = 'pasien' AND lower(a.email) = lower($1)"#,
            email
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.intent, r.ct, r.v, r.ttl))
        .collect()
    }

    async fn account_of(&self, email: &str) -> Option<Uuid> {
        sqlx::query_scalar!(
            r#"SELECT id AS "id!" FROM app.account
               WHERE idp_realm = 'pasien' AND lower(email) = lower($1) AND deleted_at IS NULL"#,
            email
        )
        .fetch_optional(&self.app)
        .await
        .unwrap()
    }

    async fn events_by_correlation(&self, correlation: &str) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'correlation_id' = $1 ORDER BY occurred_at, id"#,
            correlation,
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Memundurkan `created_at` akun (menggeser umur pendaftaran tanpa menunggu jam).
    async fn backdate(&self, account: Uuid, days: i32) {
        sqlx::query!(
            "UPDATE app.account SET created_at = now() - make_interval(days => $2) WHERE id = $1",
            account,
            days,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Event audit untuk satu objek (ID objek), urut waktu.
    async fn events_for_object(&self, object: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            object.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn notice_jobs(&self, account: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.job
               WHERE job_type = 'identity_account_exists_notice' AND payload ->> 'account_id' = $1"#,
            account.hyphenated().to_string()
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn activation_intents(&self, account: Uuid) -> Vec<(Uuid, Option<Uuid>)> {
        sqlx::query!(
            r#"SELECT id AS "id!", origin_intent_id FROM app.idp_provisioning_intent
               WHERE account_id = $1 AND operation = 'send_activation' ORDER BY id"#,
            account
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.id, r.origin_intent_id))
        .collect()
    }

    /// Meniru hasil worker IdP yang berhasil: pengguna Keycloak dibuat (akun `pending_activation`) dan niat
    /// `create_user` berstatus `succeeded`. Perilaku worker sendiri diuji `identity_idp_worker_patient.rs`.
    async fn mark_provisioned(&self, account: Uuid) -> Uuid {
        let intent = sqlx::query_scalar!(
            r#"SELECT id AS "id!" FROM app.idp_provisioning_intent
               WHERE account_id = $1 AND operation = 'create_user'"#,
            account
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.account SET idp_subject = $2, status = 'pending_activation' WHERE id = $1",
            account,
            format!("kc-{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.idp_provisioning_intent_status_event \
               (id, idp_provisioning_intent_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'pending', 'succeeded', 'system', $3)",
            new_id(),
            intent,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.idp_provisioning_intent_state SET status = 'succeeded', version = 2 \
              WHERE idp_provisioning_intent_id = $1",
            intent
        )
        .execute(&self.app)
        .await
        .unwrap();
        intent
    }
}

// trace: US-101 AC1, AC4; US-104 AC2, AC5; ADR-030 butir 2, 5; KEPUTUSAN-303 (tanpa password), KEPUTUSAN-496
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_creates_pending_account_owner_recipient_consent_intent_and_complete_audit() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    let r = w.register(&f.body()).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(code(&r), "0000");
    assert_eq!(r.json()["data"], json!({"next_step": "check_email"}));
    let cid = r.header("x-correlation-id").unwrap().to_string();

    // Akun menunggu penyediaan: tanpa idp_subject; email belum diverifikasi (status belum aktif).
    let acc = sqlx::query!(
        r#"SELECT id AS "id!", account_type AS "t!", idp_realm AS "realm!", idp_subject, status AS "status!",
                  full_name
           FROM app.account WHERE idp_realm = 'pasien' AND lower(email) = lower($1) AND deleted_at IS NULL"#,
        f.email
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (acc.t.as_str(), acc.realm.as_str(), acc.status.as_str()),
        ("patient", "pasien", "pending_provisioning")
    );
    assert_eq!(acc.idp_subject, None, "Keycloak hanya disentuh worker");
    assert_eq!(acc.full_name.as_deref(), Some(f.full_name.as_str()));

    // Pasien dan penerima layanan pemilik dengan data diri nyata.
    let cr = sqlx::query!(
        r#"SELECT c.id AS "id!", c.is_account_owner AS "owner!", c.full_name AS "name!",
                  c.birth_date AS "birth!", c.sex AS "sex!", p.processing_status AS "ps!"
             FROM app.care_recipient c JOIN app.patient p ON p.id = c.patient_id
            WHERE p.account_id = $1 AND c.deleted_at IS NULL"#,
        acc.id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(cr.owner);
    assert_eq!(cr.name, f.full_name);
    assert_eq!(cr.birth.to_string(), "1990-05-17");
    assert_eq!((cr.sex.as_str(), cr.ps.as_str()), ("female", "normal"));

    // Bukti persetujuan per butir untuk pasien itu, kanal aplikasi pasien.
    let consents = sqlx::query!(
        r#"SELECT r.channel AS "channel!", r.action AS "action!", r.consent_text_version_id AS "v!",
                  r.consent_item_id AS "i!"
             FROM app.consent_record r JOIN app.patient p ON p.id = r.patient_id WHERE p.account_id = $1"#,
        acc.id
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(consents.len(), 1);
    assert_eq!(
        (consents[0].channel.as_str(), consents[0].action.as_str()),
        ("patient_app", "granted")
    );
    assert_eq!(consents[0].v.to_string(), SEED_VERSION);
    assert_eq!(consents[0].i.to_string(), SEED_ITEM);

    // Satu niat create_user (patient_self_registration, menunggu) dan satu job berisi ID niat saja.
    let intents = sqlx::query!(
        r#"SELECT i.id AS "id!", i.operation AS "operation!", i.purpose AS "purpose!", i.idp_realm AS "realm!",
                  s.status AS "status!"
           FROM app.idp_provisioning_intent i
           JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
           WHERE i.account_id = $1"#,
        acc.id
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(
        (
            intents[0].operation.as_str(),
            intents[0].purpose.as_str(),
            intents[0].realm.as_str(),
            intents[0].status.as_str()
        ),
        (
            "create_user",
            "patient_self_registration",
            "pasien",
            "pending"
        )
    );
    let jobs = sqlx::query_scalar!(
        r#"SELECT payload AS "payload!" FROM app.job
           WHERE job_type = 'idp_create_user' AND (payload ->> 'intent_id')::uuid = $1"#,
        intents[0].id
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(
        jobs[0],
        json!({ "intent_id": intents[0].id.hyphenated().to_string() })
    );

    // CR-048 B48-T5: nomor WhatsApp hanya di penyangga, terenkripsi dan terikat ke niat create_user, umur 48 jam;
    // tidak di muatan job.
    let phones = w.phone_rows(&f.email).await;
    assert_eq!(phones.len(), 1);
    let (intent, ct, version, ttl) = &phones[0];
    assert_eq!(*intent, intents[0].id);
    assert_eq!(*version, 1);
    assert_eq!(*ttl, 48 * 3600);
    assert_eq!(
        ct,
        &format!("vault:v1:uji-14-{}", intents[0].id.simple()),
        "dienkripsi dari bentuk +62 (14 karakter) dengan context ID niat"
    );
    assert!(!ct.contains(PHONE_DIGITS));
    assert!(!jobs[0].to_string().contains(PHONE_DIGITS));
    assert_eq!(w.sealer.calls.load(Ordering::SeqCst), 1);

    // Audit: E-04 (akun terdaftar) dan E-13 (persetujuan) lengkap, tanpa email, nama, atau tanggal lahir.
    let events = w.events_by_correlation(&cid).await;
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_04", "e_13"],
        None,
        &[&f.email, &f.full_name, &f.birth_date, "Siti", PHONE_DIGITS],
    );
    let codes: Vec<&str> = events
        .iter()
        .map(|e| e["event_code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes.iter().filter(|c| **c == "e_04").count(),
        1,
        "{codes:?}"
    );
    assert_eq!(
        codes.iter().filter(|c| **c == "e_13").count(),
        1,
        "{codes:?}"
    );
    let e13 = events.iter().find(|e| e["event_code"] == "e_13").unwrap();
    assert_eq!(
        e13["subjects"][0]["subject_id"].as_str(),
        Some(cr.id.hyphenated().to_string().as_str()),
        "subjek E-13 = penerima layanan pemilik"
    );
    common::assert_sukses("POST", "/patient/v1/registrations");
}

// trace: US-101 AC1 (KEPUTUSAN-303: password tidak lewat api)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_in_the_form_is_not_accepted_and_nothing_is_created() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    let mut b = f.body();
    b["password"] = json!("kata-sandi-uji-panjang");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(!r.body.contains("kata-sandi-uji-panjang"));
    assert_eq!(
        w.counts(&f.email).await,
        Counts {
            accounts: 0,
            patients: 0,
            recipients: 0,
            intents: 0,
            jobs: 0,
            consents: 0
        }
    );
}

// trace: US-101 AC3 (UP-73 opsi B), KEPUTUSAN-201 butir 2; ADR-030 butir 7
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registered_email_is_indistinguishable_changes_nothing_and_is_audited_as_failure() {
    let w = world(Options::quick().with_valkey()).await;
    let f = Form::new();
    let first = w.register(&f.body()).await;
    assert_eq!(first.status, 202, "{}", first.body);
    let before = w.counts(&f.email).await;
    assert_eq!(
        before,
        Counts {
            accounts: 1,
            patients: 1,
            recipients: 1,
            intents: 1,
            jobs: 1,
            consents: 1
        }
    );
    let account = w.account_of(&f.email).await.unwrap();
    // Pendaftaran kedua dengan email sama (huruf besar) dan data diri berbeda.
    let mut again = f.body();
    again["email"] = json!(f.email.to_uppercase());
    again["full_name"] = json!("Orang Lain Sama Sekali");
    let second = w.register(&again).await;
    assert_eq!(answer(&first), answer(&second), "jawaban seragam");
    assert_eq!(
        first.header("content-type"),
        second.header("content-type"),
        "header seragam"
    );
    // Nol efek: tanpa akun, pasien, niat, job, atau bukti persetujuan baru; akun lama tidak berubah.
    assert_eq!(w.counts(&f.email).await, before);
    let name = sqlx::query_scalar!(
        r#"SELECT full_name AS "n" FROM app.account WHERE id = $1"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(name.as_deref(), Some(f.full_name.as_str()));
    // Akun masih menunggu penyediaan: tidak ada email baru (tautan aktivasi pertama disiapkan worker).
    assert_eq!(w.notice_jobs(account).await, 0);
    assert!(w.activation_intents(account).await.is_empty());
    // S5: akun "email belum diverifikasi" (pengguna Keycloak ada) mendaftar ulang dengan email sama: tautan aktivasi
    // DIKIRIM ULANG (niat send_activation, kuota Verification), bukan email "sudah punya akun"; jawaban sama.
    let origin = w.mark_provisioned(account).await;
    let third = w.register(&again).await;
    assert_eq!(answer(&first), answer(&third));
    let intents = w.activation_intents(account).await;
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].1, Some(origin));
    assert_eq!(w.notice_jobs(account).await, 0);
    let fourth = w.register(&again).await;
    assert_eq!(answer(&first), answer(&fourth));
    assert_eq!(
        w.activation_intents(account).await.len(),
        1,
        "kuota 1 per 60 detik"
    );
    assert_eq!(w.counts(&f.email).await.accounts, 1);
    // Akun aktif: email "Anda sudah punya akun" dijadwalkan sekali; permintaan lanjutan dalam 60 detik tidak menambah.
    sqlx::query!(
        "UPDATE app.account SET status = 'active' WHERE id = $1",
        account
    )
    .execute(&w.app)
    .await
    .unwrap();
    let fifth = w.register(&again).await;
    assert_eq!(answer(&first), answer(&fifth));
    assert_eq!(w.notice_jobs(account).await, 1);
    let sixth = w.register(&again).await;
    assert_eq!(answer(&first), answer(&sixth));
    assert_eq!(w.notice_jobs(account).await, 1, "kuota 1 per 60 detik");
    assert_eq!(w.activation_intents(account).await.len(), 1);
    // Penolakan tercatat E-04 hasil gagal (aktor sistem), tanpa email atau nama.
    let cid = second.header("x-correlation-id").unwrap().to_string();
    let events = w.events_by_correlation(&cid).await;
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_04"],
        None,
        &[&f.email, "Orang Lain", &f.full_name],
    );
    assert_eq!(events[0]["outcome"], "failure");
    assert_eq!(events[0]["outcome_reason_code"], "email_in_use");
}

// trace: US-101 AC3 (kuota gagal-tertutup: Valkey mati = tanpa email, jawaban tetap sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registered_email_with_unavailable_quota_store_sends_no_notice_but_answers_the_same() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    let first = w.register(&f.body()).await;
    let second = w.register(&f.body()).await;
    assert_eq!(answer(&first), answer(&second));
    let account = w.account_of(&f.email).await.unwrap();
    assert_eq!(w.notice_jobs(account).await, 0);
}

// trace: US-101 AC3 (waktu respons ditahan sampai batas tetap untuk kedua kasus)
//
// Bukti (TD-115): setiap sampel kedua jalur ditahan >= batas, dan waktu INTRINSIK kedua jalur sama dalam 400 ms.
// Waktu intrinsik diperkirakan dengan MINIMUM beberapa sampel berselang-seling setelah satu permintaan pemanasan:
// beban mesin hanya MENAMBAH waktu (derau tak-negatif), sehingga minimum adalah penaksir yang tahan beban, sedangkan
// selisih yang tetap (mis. satu jalur tidur dua kali batas atau melakukan kerja lambat yang selalu ada) muncul di
// setiap sampel dan tetap tertangkap. Satu sampel tunggal tanpa pemanasan sebelumnya gagal palsu ("selisih 678ms")
// ketika satu permintaan kebetulan tertunda lonjakan load, atau permintaan pertama menanggung biaya awal (koneksi
// pool, koneksi HTTP).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn response_time_of_new_and_registered_email_is_held_to_the_same_floor() {
    const SAMPLES: usize = 3;
    let floor = Duration::from_millis(700);
    let w = world(Options {
        min_response: floor,
        ..Options::quick()
    })
    .await;
    // Pemanasan: biaya awal tidak dibebankan ke sampel mana pun.
    assert_eq!(w.register(&Form::new().body()).await.status, 202);
    let mut new_samples = Vec::with_capacity(SAMPLES);
    let mut dup_samples = Vec::with_capacity(SAMPLES);
    for _ in 0..SAMPLES {
        let f = Form::new();
        let t = Instant::now();
        let first = w.register(&f.body()).await;
        let new_elapsed = t.elapsed();
        let t = Instant::now();
        let second = w.register(&f.body()).await;
        let dup_elapsed = t.elapsed();
        assert_eq!(first.status, 202);
        assert_eq!(second.status, 202);
        assert_eq!(answer(&first), answer(&second));
        assert!(new_elapsed >= floor, "{new_elapsed:?}");
        assert!(dup_elapsed >= floor, "{dup_elapsed:?}");
        new_samples.push(new_elapsed);
        dup_samples.push(dup_elapsed);
    }
    let new_min = new_samples.iter().min().copied().unwrap();
    let dup_min = dup_samples.iter().min().copied().unwrap();
    let diff = new_min.abs_diff(dup_min);
    assert!(
        diff < Duration::from_millis(400),
        "selisih {diff:?} (baru {new_samples:?}, terdaftar {dup_samples:?})"
    );
}

// trace: US-101 AC4 (persetujuan wajib), US-104 AC3 (versi basi); KEPUTUSAN-189 (tanpa akun setengah jadi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_consent_or_stale_version_is_rejected_without_any_row() {
    let w = world(Options::quick()).await;
    let zero = Counts {
        accounts: 0,
        patients: 0,
        recipients: 0,
        intents: 0,
        jobs: 0,
        consents: 0,
    };
    let f = Form::new();
    let mut b = f.body();
    b["accepted_consent_item_ids"] = json!([]);
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(field_names(&r).contains(&"accepted_consent_item_ids".to_string()));
    assert_eq!(w.counts(&f.email).await, zero);

    let mut b = f.body();
    b["consent_text_version_id"] = json!(new_id().to_string());
    let r = w.register(&b).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3104"));
    let mut b = f.body();
    b["accepted_consent_item_ids"] = json!([SEED_ITEM, new_id().to_string()]);
    let r = w.register(&b).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3104"));
    let mut b = f.body();
    // Butir yang bukan UUID = galat isian 422 (bukan 409): bentuknya salah, bukan butir versi lain.
    b["accepted_consent_item_ids"] = json!(["bukan-uuid"]);
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_names(&r),
        vec!["accepted_consent_item_ids".to_string()]
    );
    assert_eq!(w.counts(&f.email).await, zero);
}

// trace: US-101 AC1a, KU-01; US-105 AC1a, AC1b (nama, tanggal lahir, usia minimum, jenis kelamin)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_fields_are_reported_per_field_before_anything_is_written() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    let mut b = f.body();
    b["email"] = json!("bukan-email");
    b["full_name"] = json!("   ");
    b["birth_date"] = json!("2999-01-01");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_names(&r),
        vec![
            "birth_date".to_string(),
            "email".to_string(),
            "full_name".to_string()
        ]
    );
    // Usia di bawah minimum pemilik akun.
    let mut b = f.body();
    b["birth_date"] = json!("2020-01-01");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422);
    assert_eq!(field_names(&r), vec!["birth_date".to_string()]);
    assert!(
        r.json()["metadata"]["errors"][0]["code"] == "below_minimum_age",
        "{}",
        r.body
    );
    // Nama berisi angka dan tanggal yang bukan tanggal kalender.
    let mut b = f.body();
    b["full_name"] = json!("R2D2");
    b["birth_date"] = json!("1990-13-45");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_names(&r),
        vec!["birth_date".to_string(), "full_name".to_string()]
    );
    // Jenis kelamin di luar daftar.
    let mut b = f.body();
    b["sex"] = json!("lainnya");
    assert_eq!(w.register(&b).await.status, 422);
    // Isian wajib hilang.
    let mut b = f.body();
    b.as_object_mut().unwrap().remove("birth_date");
    assert_eq!(w.register(&b).await.status, 422);
    assert_eq!(w.counts(&f.email).await.accounts, 0);
    // Validasi tidak bergantung pada terdaftar-tidaknya email: email terdaftar dengan isian salah juga 422.
    let first = w.register(&f.body()).await;
    assert_eq!(first.status, 202);
    let mut b = f.body();
    b["birth_date"] = json!("2020-01-01");
    assert_eq!(w.register(&b).await.status, 422);
}

// trace: CR-048 B48-T5, ADR-032 butir 6, [USER] Telegram 2026-12-06 12:58 UTC (nomor wajib saat daftar)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn whatsapp_phone_is_required_and_validated_before_anything_is_written() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    let zero = Counts {
        accounts: 0,
        patients: 0,
        recipients: 0,
        intents: 0,
        jobs: 0,
        consents: 0,
    };
    // NEGATIF: isian tidak ada = 422 (badan tidak sesuai skema), nol efek.
    let mut b = f.body();
    b.as_object_mut().unwrap().remove("whatsapp_phone");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422, "{}", r.body);
    // NEGATIF: null juga ditolak.
    let mut b = f.body();
    b["whatsapp_phone"] = Value::Null;
    assert_eq!(w.register(&b).await.status, 422);
    // NEGATIF: nomor tidak valid (kosong, terlalu pendek, negara lain, huruf, 0 sesudah 62, terlalu panjang)
    // = 422 dengan galat per field `whatsapp_phone`, tanpa menggemakan masukan.
    for bad in [
        "",
        "   ",
        "0812",
        "+6581234567",
        "08ab12345678",
        "+620812345678",
        "0812345678901234",
    ] {
        let mut b = f.body();
        b["whatsapp_phone"] = json!(bad);
        let r = w.register(&b).await;
        assert_eq!(r.status, 422, "{bad:?}: {}", r.body);
        assert_eq!(
            field_names(&r),
            vec!["whatsapp_phone".to_string()],
            "{bad:?}"
        );
        assert_eq!(
            r.json()["metadata"]["errors"][0]["code"],
            "invalid_format",
            "{bad:?}"
        );
        if bad.trim().len() >= 4 {
            assert!(!r.body.contains(bad), "{bad:?}");
        }
    }
    // Galat nomor dilaporkan bersama galat field lain (validasi lengkap sebelum menulis).
    let mut b = f.body();
    b["whatsapp_phone"] = json!("12");
    b["full_name"] = json!("   ");
    let r = w.register(&b).await;
    assert_eq!(r.status, 422);
    assert_eq!(
        field_names(&r),
        vec!["full_name".to_string(), "whatsapp_phone".to_string()]
    );
    assert_eq!(w.counts(&f.email).await, zero);
    assert!(w.phone_rows(&f.email).await.is_empty());
    assert_eq!(
        w.sealer.calls.load(Ordering::SeqCst),
        0,
        "OpenBao tidak dipanggil untuk masukan tidak valid"
    );
    // Bentuk lain nomor yang sama diterima (spasi, +62, 62).
    for (i, ok) in ["+62 812 0000 4321", "62812-0000-4321", "(0812) 0000.4321"]
        .into_iter()
        .enumerate()
    {
        let mut g = Form::new();
        g.email = format!("pasien-nomor-{i}-{}@example.com", random_hex(4));
        let mut b = g.body();
        b["whatsapp_phone"] = json!(ok);
        let r = w.register(&b).await;
        assert_eq!(r.status, 202, "{ok:?}: {}", r.body);
        assert_eq!(w.phone_rows(&g.email).await.len(), 1, "{ok:?}");
    }
}

// trace: CR-048 B48-T5, KEPUTUSAN-1351 (gagal-tertutup: nomor tidak pernah disimpan terbuka)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_working_phone_sealer_registration_is_503_and_rolled_back() {
    for mode in [Sealer::Missing, Sealer::Failing] {
        let w = world(Options {
            sealer: mode,
            ..Options::quick()
        })
        .await;
        let f = Form::new();
        let r = w.register(&f.body()).await;
        assert_eq!(r.status, 503, "{}", r.body);
        assert!(!r.body.contains(PHONE_DIGITS));
        // NEGATIF: transaksi pendaftaran dibatalkan seluruhnya (akun, pasien, persetujuan, niat, job, penyangga).
        assert_eq!(
            w.counts(&f.email).await,
            Counts {
                accounts: 0,
                patients: 0,
                recipients: 0,
                intents: 0,
                jobs: 0,
                consents: 0
            }
        );
        assert!(w.phone_rows(&f.email).await.is_empty());
        let expected_calls = usize::from(mode == Sealer::Failing);
        assert_eq!(w.sealer.calls.load(Ordering::SeqCst), expected_calls);
    }
}

// trace: US-101 AC3 (batas laju per alamat IP), AC2b (1006)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_and_resend_are_rate_limited_per_ip() {
    let w = world(Options {
        rate_budget: 2,
        ..Options::quick()
    })
    .await;
    for _ in 0..2 {
        assert_eq!(w.register(&Form::new().body()).await.status, 202);
    }
    let r = w.register(&Form::new().body()).await;
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
    for _ in 0..2 {
        assert_eq!(w.resend("siapa@example.com").await.status, 202);
    }
    let r = w.resend("siapa@example.com").await;
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
    common::assert_gagal("POST", "/patient/v1/registrations");
    common::assert_gagal("POST", "/patient/v1/email-verifications");
}

// trace: US-101 AC2b (jawaban seragam; hanya akun belum terverifikasi; 1 per 60 detik per email)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resend_is_uniform_and_queues_activation_only_for_unverified_account_within_quota() {
    let w = world(Options::quick().with_valkey()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();

    // Email tidak terdaftar dan akun yang masih menunggu penyediaan: jawaban sama, tanpa niat baru.
    let unknown = w
        .resend(&format!("tidak-ada-{}@example.com", random_hex(4)))
        .await;
    assert_eq!(unknown.status, 202, "{}", unknown.body);
    let waiting = w.resend(&f.email).await;
    assert_eq!(answer(&unknown), answer(&waiting));
    assert!(w.activation_intents(account).await.is_empty());

    // Setelah pengguna Keycloak dibuat (email belum diverifikasi): satu niat send_activation berasal dari
    // niat create_user, job hanya berisi ID niat; permintaan lanjutan dalam 60 detik tidak menambah.
    let origin = w.mark_provisioned(account).await;
    let sent = w.resend(&f.email.to_uppercase()).await;
    assert_eq!(answer(&unknown), answer(&sent));
    let intents = w.activation_intents(account).await;
    assert_eq!(intents.len(), 1);
    assert_eq!(intents[0].1, Some(origin));
    let job = sqlx::query_scalar!(
        r#"SELECT payload AS "payload!" FROM app.job
           WHERE job_type = 'idp_send_activation' AND (payload ->> 'intent_id')::uuid = $1"#,
        intents[0].0
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        job,
        json!({ "intent_id": intents[0].0.hyphenated().to_string() })
    );
    let again = w.resend(&f.email).await;
    assert_eq!(answer(&unknown), answer(&again));
    assert_eq!(
        w.activation_intents(account).await.len(),
        1,
        "kuota 1/60 detik"
    );

    // Akun yang sudah aktif (email terverifikasi): jawaban sama, tidak ada niat baru.
    let g = Form::new();
    assert_eq!(w.register(&g.body()).await.status, 202);
    let active = w.account_of(&g.email).await.unwrap();
    w.mark_provisioned(active).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'active' WHERE id = $1",
        active
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.resend(&g.email).await;
    assert_eq!(answer(&unknown), answer(&r));
    assert!(w.activation_intents(active).await.is_empty());

    // Bentuk email salah: 422; email melebihi batas panjang tetapi cocok pola: dijawab seperti tak terdaftar.
    assert_eq!(w.resend("bukan-email").await.status, 422);
    let long = format!("{}@example.com", "a".repeat(65));
    assert_eq!(answer(&w.resend(&long).await), answer(&unknown));
    common::assert_sukses("POST", "/patient/v1/email-verifications");
}

// trace: US-101 AC2b (batas 5 per 60 menit per email), KEPUTUSAN-192
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resend_quota_is_five_per_hour_per_address() {
    let w = world(Options::quick().with_valkey()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();
    w.mark_provisioned(account).await;
    let valkey = w._valkey.as_ref().unwrap().clone();
    for n in 1..=7 {
        assert_eq!(w.resend(&f.email).await.status, 202);
        // Menghapus penanda jeda 60 detik supaya hanya batas per jam yang diuji.
        valkey.cli(&["DEL", &format!("rs:quota:verification:{account}:cooldown")]);
        let expected = n.min(5);
        assert_eq!(
            w.activation_intents(account).await.len(),
            expected,
            "permintaan ke-{n}"
        );
    }
}

// trace: US-101 AC2b (Valkey mati: tanpa niat, jawaban sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resend_with_unavailable_quota_store_queues_nothing_and_answers_the_same() {
    let w = world(Options::quick()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();
    w.mark_provisioned(account).await;
    let r = w.resend(&f.email).await;
    assert_eq!(r.status, 202);
    assert!(w.activation_intents(account).await.is_empty());
}

const TTL: Duration = Duration::from_secs(7 * 24 * 3600);

/// Penyapu menyisir SEMUA akun pasien yang kedaluwarsa di database test bersama, dan kursor event hanya satu baris.
/// Test yang memundurkan umur akun atau menjalankan penyapu harus berjalan bergantian; kalau tidak, penyapu test
/// lain bisa menghapus akun test ini lebih dulu (laporan `expired` jadi 0) atau mengubah kursor di tengah jalan.
async fn sweep_serial() -> tokio::sync::MutexGuard<'static, ()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    LOCK.lock().await
}

// trace: US-101 AC1d (`[USER]` S1, KEPUTUSAN-526; ADR-003, ADR-004, ADR-005, ADR-030): pendaftaran yang tidak
// diaktivasi dalam 7 hari dan penggunanya belum dibuat di Keycloak (`pending_provisioning`) dihapus lunak langsung
// bersama datanya, setiap langkah teraudit tanpa nilai data pribadi, bukti persetujuan tidak dihapus, tanpa niat
// IdP, dan emailnya dapat mendaftar lagi
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unactivated_registration_expires_with_data_soft_deleted_audited_and_email_reusable() {
    let _sweep = sweep_serial().await;
    let w = world(Options::quick()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();
    let ids = sqlx::query!(
        r#"SELECT p.id AS "patient!", c.id AS "recipient!" FROM app.patient p
             JOIN app.care_recipient c ON c.patient_id = p.id WHERE p.account_id = $1"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();

    // Belum 7 hari: tidak disentuh.
    w.backdate(account, 6).await;
    sweep_once(&w.app, &SystemClock, TTL, 1000).await.unwrap();
    assert_eq!(w.account_of(&f.email).await, Some(account));

    // Lewat 7 hari: dibersihkan.
    w.backdate(account, 8).await;
    sweep_once(&w.app, &SystemClock, TTL, 1000).await.unwrap();
    assert_eq!(w.account_of(&f.email).await, None, "akun dihapus lunak");
    let acc = sqlx::query!(
        r#"SELECT deleted_at IS NOT NULL AS "deleted!", delete_reason, deleted_by, updated_by
             FROM app.account WHERE id = $1"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(acc.deleted);
    assert_eq!(
        acc.delete_reason.as_deref(),
        Some("registration_not_activated")
    );
    assert_eq!(
        (acc.deleted_by, acc.updated_by),
        (None, None),
        "pelaku sistem"
    );
    let soft = sqlx::query!(
        r#"SELECT
             (SELECT deleted_at IS NOT NULL FROM app.patient WHERE id = $1) AS "patient!",
             (SELECT deleted_at IS NOT NULL FROM app.care_recipient WHERE id = $2) AS "recipient!",
             (SELECT count(*) FROM app.consent_record WHERE patient_id = $1) AS "consents!""#,
        ids.patient,
        ids.recipient,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(soft.patient && soft.recipient);
    assert_eq!(soft.consents, 1, "bukti persetujuan (T) tidak dihapus");

    // Pengguna Keycloak belum dibuat: tidak ada niat penghapusan pengguna.
    let intents = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.idp_provisioning_intent
            WHERE account_id = $1 AND operation = 'delete_orphan'"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(intents, 0);

    // Audit E-16 per akun, pasien, penerima layanan: lengkap dan tanpa data pribadi.
    for (object, action) in [
        (account, "registration_expired_account_deleted"),
        (ids.patient, "registration_expired_patient_deleted"),
        (ids.recipient, "registration_expired_recipient_deleted"),
    ] {
        let events = w.events_for_object(object).await;
        let mine: Vec<Value> = events
            .into_iter()
            .filter(|e| e["action_name"] == action)
            .collect();
        assert_eq!(mine.len(), 1, "{action}");
        audit_support::assert_corporate_events_clean(
            &mine,
            &["e_16"],
            None,
            &[&f.email, &f.full_name, &f.birth_date],
        );
    }

    // Email yang sama dapat mendaftar lagi.
    let again = w.register(&f.body()).await;
    assert_eq!(again.status, 202, "{}", again.body);
    let new_account = w.account_of(&f.email).await.unwrap();
    assert_ne!(new_account, account);
    assert_eq!(
        w.counts(&f.email).await.accounts,
        2,
        "satu terhapus lunak, satu baru"
    );
}

// trace: US-101 AC1d (KEPUTUSAN-526): akun aktif dan pendaftaran baru tidak tersentuh; akun yang belum sempat
// disediakan pengguna Keycloak-nya ikut dibersihkan tanpa niat penghapusan (job pembuatan ditolak worker)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_and_recent_accounts_are_untouched_and_unprovisioned_ones_expire_without_idp_intent()
{
    let _sweep = sweep_serial().await;
    let w = world(Options::quick()).await;
    let active = Form::new();
    let recent = Form::new();
    let stale_pending = Form::new();
    for f in [&active, &recent, &stale_pending] {
        assert_eq!(w.register(&f.body()).await.status, 202);
    }
    let a = w.account_of(&active.email).await.unwrap();
    w.mark_provisioned(a).await;
    sqlx::query!("UPDATE app.account SET status = 'active' WHERE id = $1", a)
        .execute(&w.app)
        .await
        .unwrap();
    w.backdate(a, 30).await; // lama tetapi sudah aktif
    let r = w.account_of(&recent.email).await.unwrap();
    let s = w.account_of(&stale_pending.email).await.unwrap();
    w.backdate(s, 9).await; // pengguna Keycloak belum pernah dibuat
    sweep_once(&w.app, &SystemClock, TTL, 1000).await.unwrap();
    assert_eq!(w.account_of(&active.email).await, Some(a));
    assert_eq!(w.account_of(&recent.email).await, Some(r));
    assert_eq!(w.account_of(&stale_pending.email).await, None);
    let alive = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.patient WHERE account_id = ANY($1) AND deleted_at IS NULL"#,
        &[a, r][..]
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(alive, 2, "pasien akun aktif dan baru tidak dihapus");
    let deletes = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.idp_provisioning_intent
            WHERE account_id = ANY($1) AND operation = 'delete_orphan'"#,
        &[a, r, s][..]
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(deletes, 0);
}

// trace: US-101 AC1d (KEPUTUSAN-526, review F1-T50 putaran 2; ADR-030 revisi usulan): pengguna Keycloak sudah ada
// = penyapu HANYA mencatat niat; akun, pasien, dan penerima layanan tetap hidup sampai worker IdP menghapus
// pengguna (email tetap terpakai: pendaftaran ulang tidak membuat akun kedua); putaran berikutnya tidak menumpuk niat
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expiry_with_an_existing_keycloak_user_only_requests_deletion_and_keeps_the_account_until_the_worker_acts()
 {
    let _sweep = sweep_serial().await;
    let w = world(Options::quick()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();
    let origin = w.mark_provisioned(account).await;
    w.backdate(account, 8).await;

    let r = sweep_once(&w.app, &SystemClock, TTL, 1000).await.unwrap();
    assert!(r.requested >= 1 && r.failed == 0, "{r:?}");
    assert_eq!(
        w.account_of(&f.email).await,
        Some(account),
        "akun tetap hidup"
    );
    let live = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.patient p JOIN app.care_recipient c ON c.patient_id = p.id
            WHERE p.account_id = $1 AND p.deleted_at IS NULL AND c.deleted_at IS NULL"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(live, 1, "pasien dan penerima layanan belum dihapus");
    let intent = sqlx::query!(
        r#"SELECT purpose AS "purpose!", origin_intent_id FROM app.idp_provisioning_intent
            WHERE account_id = $1 AND operation = 'delete_orphan'"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(intent.purpose, "registration_expiry");
    assert_eq!(intent.origin_intent_id, Some(origin));

    // Putaran berikutnya melewati akun yang niatnya masih menunggu: tidak ada niat kedua.
    sweep_once(&w.app, &SystemClock, TTL, 1000).await.unwrap();
    let intents = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.idp_provisioning_intent
            WHERE account_id = $1 AND operation = 'delete_orphan'"#,
        account
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(intents, 1, "tidak ada niat kedua");
    // Pendaftaran ulang dengan email yang sama selagi niat menunggu: tidak ada akun kedua.
    assert_eq!(w.register(&f.body()).await.status, 202);
    assert_eq!(w.counts(&f.email).await.accounts, 1);
    assert_eq!(w.account_of(&f.email).await, Some(account));
    let events = w.events_for_object(account).await;
    assert_eq!(
        events
            .iter()
            .filter(|e| e["action_name"] == "registration_expiry_requested")
            .count(),
        1
    );
    audit_support::assert_corporate_events_clean(
        &events
            .into_iter()
            .filter(|e| e["action_name"] == "registration_expiry_requested")
            .collect::<Vec<_>>(),
        &["e_16"],
        None,
        &[&f.email, &f.full_name, &f.birth_date],
    );
}

// trace: US-101 AC1d (review F1-T50 putaran 2 butir 4c, KEPUTUSAN-538): penyapu berhenti sementara (tanpa menyentuh
// akun) selama pembaca event Keycloak realm `pasien` belum pernah selesai atau tertinggal lebih dari batas, dan
// berjalan lagi setelah pembaca menyusul
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sweeper_pauses_while_the_event_reader_is_unhealthy_and_resumes_when_it_catches_up() {
    let _sweep = sweep_serial().await;
    let w = world(Options::quick()).await;
    let f = Form::new();
    assert_eq!(w.register(&f.body()).await.status, 202);
    let account = w.account_of(&f.email).await.unwrap();
    w.backdate(account, 8).await; // pengguna Keycloak belum dibuat: akan langsung dihapus bila penyapu jalan
    let settings = ExpirySettings {
        ttl: TTL,
        interval: Duration::from_secs(600),
        batch: 1000,
        max_event_lag: Duration::from_secs(120),
    };
    // Kunci posisi baca test (TD-2300) dipegang sejak membaca kursor `pasien` sampai kursor dipulihkan, supaya suite
    // pengambil event di binary paralel tidak mengubah atau menghapus kursor di tengah skenario.
    let cursor_url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap();
    let _cursor = idp_cursor_support::hold(cursor_url.expose()).await;
    let saved: Option<(i64, Option<time::OffsetDateTime>)> = sqlx::query_as(
        "SELECT position_ms, last_pulled_at FROM app.idp_event_cursor WHERE idp_realm = 'pasien'",
    )
    .fetch_optional(&w.app)
    .await
    .unwrap();
    let set_cursor = |last: Option<time::OffsetDateTime>| {
        let pool = w.app.clone();
        async move {
            sqlx::query(
                "INSERT INTO app.idp_event_cursor (id, idp_realm, position_ms, last_pulled_at) \
                 VALUES ($1, 'pasien', 0, $2) \
                 ON CONFLICT (idp_realm) DO UPDATE SET last_pulled_at = EXCLUDED.last_pulled_at",
            )
            .bind(new_id())
            .bind(last)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    let now = SystemClock.now();

    // Pembaca belum pernah menyelesaikan putaran: berhenti.
    set_cursor(None).await;
    let r = sweep_if_reader_healthy(&w.app, &SystemClock, &settings)
        .await
        .unwrap();
    assert!(r.is_none());
    assert_eq!(w.account_of(&f.email).await, Some(account));
    // Pembaca tertinggal 10 menit (batas 2 menit): berhenti.
    set_cursor(Some(now - time::Duration::minutes(10))).await;
    let r = sweep_if_reader_healthy(&w.app, &SystemClock, &settings)
        .await
        .unwrap();
    assert!(r.is_none());
    assert_eq!(w.account_of(&f.email).await, Some(account));
    // Pembaca menyusul: penyapu berjalan.
    set_cursor(Some(SystemClock.now())).await;
    let r = sweep_if_reader_healthy(&w.app, &SystemClock, &settings)
        .await
        .unwrap();
    assert!(r.is_some_and(|r| r.expired >= 1));
    assert_eq!(w.account_of(&f.email).await, None);

    // Pulihkan kursor seperti semula.
    match saved {
        Some((_, last)) => set_cursor(last).await,
        None => {
            sqlx::query("DELETE FROM app.idp_event_cursor WHERE idp_realm = 'pasien'")
                .execute(&w.app)
                .await
                .unwrap();
        }
    }
}

/// Batas badan JSON ekstraktor axum (`DefaultBodyLimit` bawaan, axum-core 0.5.6 `DEFAULT_LIMIT` = 2.097.152 byte).
const JSON_LIMIT: usize = 2_097_152;
const AS_JSON: &[&str] = &["Content-Type: application/json"];

/// `body` sebagai teks JSON yang diberi spasi di akhir hingga tepat `len` byte (spasi = whitespace JSON yang sah).
fn padded(body: &Value, len: usize) -> Vec<u8> {
    let mut b = body.to_string().into_bytes();
    assert!(b.len() < len);
    b.resize(len, b' ');
    b
}

// trace: KEPUTUSAN-789, TD-151 (JSON melewati batas = 413 `1005`; galat baca lain tetap 400 `1003`), US-101 AC1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn oversized_json_is_413_1005_without_effect_and_other_read_errors_stay_400() {
    let w = world(Options::quick()).await;
    let post = |body: Vec<u8>, headers: &'static [&'static str]| {
        let addr = w.addr;
        async move { common::request_with_body(addr, "POST", REGISTER, headers, Some(&body)).await }
    };

    // Satu byte melewati batas: 413, rc 1005, data kosong, tanpa baris apa pun.
    let over = Form::new();
    let r = post(padded(&over.body(), JSON_LIMIT + 1), AS_JSON).await;
    assert_eq!(
        (r.status, code(&r)),
        (413, "1005".to_string()),
        "{}",
        r.body
    );
    assert_eq!(r.json()["data"], json!({}));
    assert_eq!(
        r.json()["metadata"]["message"],
        "Permintaan atau berkas terlalu besar"
    );
    assert_eq!(
        w.counts(&over.email).await,
        Counts {
            accounts: 0,
            patients: 0,
            recipients: 0,
            intents: 0,
            jobs: 0,
            consents: 0
        }
    );

    // Tepat di batas: dibaca dan diproses seperti biasa.
    let at = Form::new();
    let r = post(padded(&at.body(), JSON_LIMIT), AS_JSON).await;
    assert_eq!(
        (r.status, code(&r)),
        (202, "0000".to_string()),
        "{}",
        r.body
    );
    assert_eq!(w.counts(&at.email).await.accounts, 1);

    // Negatif: galat yang bukan ukuran tidak menjadi 413.
    // JSON rusak (kecil, dan besar tepat di batas) tetap 400 `1003`.
    let r = post(b"{bukan json".to_vec(), AS_JSON).await;
    assert_eq!(
        (r.status, code(&r)),
        (400, "1003".to_string()),
        "{}",
        r.body
    );
    let mut broken = b"{\"email\": ".to_vec();
    broken.resize(JSON_LIMIT, b'x');
    let r = post(broken, AS_JSON).await;
    assert_eq!(
        (r.status, code(&r)),
        (400, "1003".to_string()),
        "{}",
        r.body
    );
    // Jenis media salah tetap 415 `1004`.
    let r = post(
        Form::new().body().to_string().into_bytes(),
        &["Content-Type: text/plain"],
    )
    .await;
    assert_eq!(
        (r.status, code(&r)),
        (415, "1004".to_string()),
        "{}",
        r.body
    );
    // Isian bertipe salah tetap 422 `1001`.
    let mut wrong = Form::new().body();
    wrong["email"] = json!(42);
    let r = post(wrong.to_string().into_bytes(), AS_JSON).await;
    assert_eq!(
        (r.status, code(&r)),
        (422, "1001".to_string()),
        "{}",
        r.body
    );
    common::assert_gagal("POST", "/patient/v1/registrations");
}
