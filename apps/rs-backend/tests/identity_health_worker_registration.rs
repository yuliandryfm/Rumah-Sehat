//! US-202 bagian B1 (T1; AC1, AC3, AC4; ADR-011 butir 6, ADR-030 butir 2, 5, 7; KEPUTUSAN-1741, KEPUTUSAN-1742):
//! pendaftaran tenaga kesehatan `POST /practitioner/v1/registrations` dan daftar klinik penaung
//! `GET /practitioner/v1/clinics` memakai proses `api` lengkap (router produksi) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Proses `api` tidak memanggil Keycloak (TD-30): efek Keycloak (buat pengguna realm `nakes`, email aktivasi,
//! kompensasi) diuji di `identity_idp_worker_health_worker.rs`.
//!
//! Database dipakai bersama test lain yang berjalan paralel: setiap test memakai email, nama klinik, dan klinik baru
//! yang unik, dan pemindaian outbox audit selalu disaring nilai unik test itu (ID korelasi atau ID objek).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use audit_support::assert_event_complete;
use common::Resp;
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::identity::api::{
    EmailQuota, PatientRegistrationGuard, PhoneCryptoError, PhoneFuture, PhoneSealer,
    RateLimitSettings, SealedPhone,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const REGISTER: &str = "/practitioner/v1/registrations";
const CLINICS: &str = "/practitioner/v1/clinics";
const PHONE_INPUT: &str = "0812-0000-5432";
const PHONE_DIGITS: &str = "81200005432";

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

/// Huruf acak (nama orang dan klinik tidak boleh berisi angka).
fn random_letters(n: usize) -> String {
    random_hex(n)
        .chars()
        .map(|c| match c {
            '0'..='9' => char::from(b'g' + (c as u8 - b'0')),
            other => other,
        })
        .collect()
}

/// Tiruan enkripsi Transit (CR-048 B48-T5): ciphertext tanpa nomor terbuka, terikat ke ID niat.
#[derive(Debug, Default)]
struct FakeSealer {
    calls: AtomicUsize,
}

impl PhoneSealer for FakeSealer {
    fn seal<'a>(
        &'a self,
        phone: &'a phone_id::LoginPhone,
        intent: Uuid,
    ) -> PhoneFuture<'a, SealedPhone> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if phone.expose().is_empty() {
                return Err(PhoneCryptoError::Unavailable);
            }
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

struct World {
    addr: SocketAddr,
    app: PgPool,
    relay: PgPool,
    sealer: Arc<FakeSealer>,
}

async fn world(rate_budget: u32, min_response: Duration) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = common::TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    // Valkey tidak terjangkau: kuota gagal-tertutup (tidak ada email), jawaban tetap seragam.
    let quota = EmailQuota::new(
        valkey::Valkey::connect_lazy(&valkey::ValkeyConfig {
            url: foundation::Sensitive::new("redis://127.0.0.1:9".to_string()),
            op_timeout: Duration::from_millis(50),
        })
        .unwrap(),
    );
    let settings = RateLimitSettings {
        per_source: rate_budget,
        per_prefix48: rate_budget.saturating_mul(10),
        global: 1_000_000,
        window: Duration::from_secs(3600),
    };
    let sealer = Arc::new(FakeSealer::default());
    let mut guard = PatientRegistrationGuard::with_settings(settings, None, Some(quota))
        .with_phone_sealer(Arc::clone(&sealer) as Arc<dyn PhoneSealer>);
    guard.min_response = min_response;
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
        sealer,
    }
}

/// Klinik sintetis dengan nama unik; `lifecycle` dan `partner_type` menentukan apakah dapat dipilih.
struct Clinic {
    id: Uuid,
    name: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Counts {
    accounts: i64,
    health_workers: i64,
    licenses: i64,
    intents: i64,
    phone_rows: i64,
}

impl World {
    async fn clinic(&self, tag: &str, partner_type: &str, lifecycle: &str) -> Clinic {
        let id = new_id();
        let name = format!("Klinik {tag} {}", random_letters(4));
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, $3, 'Jl. Uji', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'rme_minimal', $4, \
                     'not_started', now())",
        )
        .bind(id)
        .bind(&name)
        .bind(partner_type)
        .bind(lifecycle)
        .execute(&self.app)
        .await
        .unwrap();
        Clinic { id, name }
    }

    async fn soft_delete_partner(&self, id: Uuid) {
        sqlx::query(
            "UPDATE app.partner SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        )
        .bind(id)
        .execute(&self.app)
        .await
        .unwrap();
    }

    async fn register(&self, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", REGISTER, &[], body).await
    }

    async fn clinics(&self, query: &str) -> Resp {
        common::request(self.addr, "GET", &format!("{CLINICS}?{query}"), &[]).await
    }

    async fn counts(&self, email: &str) -> Counts {
        let n = |sql: &'static str| {
            let app = self.app.clone();
            let email = email.to_string();
            async move {
                sqlx::query_scalar::<_, i64>(sql)
                    .bind(email)
                    .fetch_one(&app)
                    .await
                    .unwrap()
            }
        };
        Counts {
            accounts: n("SELECT count(*) FROM app.account WHERE idp_realm = 'nakes' AND lower(email) = lower($1)")
                .await,
            health_workers: n("SELECT count(*) FROM app.health_worker h JOIN app.account a ON a.id = h.account_id \
                               WHERE lower(a.email) = lower($1)")
            .await,
            licenses: n("SELECT count(*) FROM app.health_worker_license l \
                         JOIN app.health_worker h ON h.id = l.health_worker_id \
                         JOIN app.account a ON a.id = h.account_id WHERE lower(a.email) = lower($1)")
            .await,
            intents: n("SELECT count(*) FROM app.idp_provisioning_intent i JOIN app.account a ON a.id = i.account_id \
                        WHERE lower(a.email) = lower($1)")
            .await,
            phone_rows: n("SELECT count(*) FROM app.idp_phone_pending b \
                           JOIN app.idp_provisioning_intent i ON i.id = b.intent_id \
                           JOIN app.account a ON a.id = i.account_id WHERE lower(a.email) = lower($1)")
            .await,
        }
    }

    async fn events_by_correlation(&self, correlation: &str) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'correlation_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(correlation)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

/// (jenis, nomor, berakhir, berkas, status pemeriksaan) satu baris izin.
type LicenseRow = (
    String,
    Option<String>,
    Option<time::Date>,
    Option<Uuid>,
    String,
);

const ZERO: Counts = Counts {
    accounts: 0,
    health_workers: 0,
    licenses: 0,
    intents: 0,
    phone_rows: 0,
};

fn form(email: &str, clinic: Uuid) -> Value {
    json!({
        "email": email,
        "full_name": format!("dr. Nakes {}", random_letters(3)),
        "profession": "doctor",
        "partner_id": clinic.hyphenated().to_string(),
        "whatsapp_phone": PHONE_INPUT,
        "str_number": format!("STR-{}", random_hex(4)),
        "sip_number": format!("SIP/{}", random_hex(4)),
        "sip_expires_on": "2099-12-31",
    })
}

fn email() -> String {
    format!("nakes-{}@example.com", random_hex(6))
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

/// (field, code) galat isian.
fn field_errors(r: &Resp) -> Vec<(String, String)> {
    r.json()["metadata"]["errors"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    (
                        e["field"].as_str().unwrap_or("").to_string(),
                        e["code"].as_str().unwrap_or("").to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Isi respons tanpa `correlation_id`.
fn answer(r: &Resp) -> (u16, Value) {
    let mut v = r.json();
    if let Some(o) = v.as_object_mut() {
        o.remove("correlation_id");
    }
    (r.status, v)
}

// trace: US-202 AC1; ADR-011 butir 6; ADR-030 butir 2, 5; KEPUTUSAN-1742 (nomor izin tanpa berkas)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_worker_registration_creates_pending_account_profile_licenses_intent_and_complete_audit()
 {
    let w = world(10_000, Duration::ZERO).await;
    let clinic = w.clinic("Daftar", "clinic", "active").await;
    let mail = email();
    let body = form(&mail, clinic.id);
    let r = w.register(&body).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert_eq!(rc(&r), "0000");
    assert_eq!(r.json()["data"], json!({"next_step": "check_email"}));
    common::assert_envelope("POST", REGISTER, &r);
    let cid = r.header("x-correlation-id").unwrap().to_string();

    // Akun realm nakes menunggu penyediaan, tanpa subjek IdP.
    let (account_id, status, subject, account_type): (Uuid, String, Option<String>, String) =
        sqlx::query_as(
            "SELECT id, status, idp_subject, account_type FROM app.account \
          WHERE idp_realm = 'nakes' AND lower(email) = lower($1) AND deleted_at IS NULL",
        )
        .bind(&mail)
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert_eq!(status, "pending_provisioning");
    assert_eq!(subject, None);
    assert_eq!(account_type, "health_worker");

    // Profil "Menunggu verifikasi" pada klinik penaung, nomor HP belum disimpan terbuka.
    let (hw_id, partner, profession, vstatus, phone): (Uuid, Uuid, String, String, Option<String>) =
        sqlx::query_as(
            "SELECT id, partner_id, profession, verification_status, phone FROM app.health_worker \
              WHERE account_id = $1 AND deleted_at IS NULL",
        )
        .bind(account_id)
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert_eq!(partner, clinic.id);
    assert_eq!(profession, "doctor");
    assert_eq!(vstatus, "pending");
    assert_eq!(phone, None);

    // Baris izin STR dan SIP tanpa berkas, menunggu pemeriksaan.
    let licenses: Vec<LicenseRow> = sqlx::query_as(
        "SELECT document_type_code, document_number, expires_on, file_id, review_status \
           FROM app.health_worker_license WHERE health_worker_id = $1 ORDER BY document_type_code",
    )
    .bind(hw_id)
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(licenses.len(), 2, "{licenses:?}");
    assert_eq!(licenses[0].0, "sip");
    assert_eq!(licenses[0].1.as_deref(), body["sip_number"].as_str());
    assert_eq!(licenses[0].2, Some(time::macros::date!(2099 - 12 - 31)));
    assert_eq!(licenses[1].0, "str");
    assert_eq!(licenses[1].1.as_deref(), body["str_number"].as_str());
    assert!(licenses.iter().all(|l| l.3.is_none() && l.4 == "pending"));

    // Satu niat create_user bertujuan pendaftaran tenaga kesehatan di realm nakes, satu job berisi ID niat saja.
    let intents: Vec<(Uuid, String, String, String)> = sqlx::query_as(
        "SELECT id, idp_realm, operation, purpose FROM app.idp_provisioning_intent WHERE account_id = $1",
    )
    .bind(account_id)
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(intents.len(), 1);
    assert_eq!(
        (
            intents[0].1.as_str(),
            intents[0].2.as_str(),
            intents[0].3.as_str()
        ),
        ("nakes", "create_user", "health_worker_self_registration")
    );
    let jobs: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM app.job WHERE job_type = 'idp_create_user' AND payload ->> 'intent_id' = $1",
    )
    .bind(intents[0].0.hyphenated().to_string())
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(jobs.len(), 1);
    assert!(!jobs[0].to_string().contains(&mail));

    // Nomor WhatsApp hanya terenkripsi di penyangga, terikat ke niat.
    let ct: String =
        sqlx::query_scalar("SELECT ciphertext FROM app.idp_phone_pending WHERE intent_id = $1")
            .bind(intents[0].0)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert!(ct.starts_with("vault:v1:") && !ct.contains(PHONE_DIGITS));
    assert_eq!(w.sealer.calls.load(Ordering::SeqCst), 1);

    // Audit: E-04 akun terdaftar dan E-10 profil tenaga kesehatan, lengkap, tanpa data pribadi.
    let events = w.events_by_correlation(&cid).await;
    assert_eq!(events.len(), 2, "{events:?}");
    let e04 = events.iter().find(|e| e["event_code"] == "e_04").unwrap();
    assert_event_complete(e04, "e_04");
    assert_eq!(e04["action_name"], "account_registered");
    assert_eq!(e04["object_id"], account_id.hyphenated().to_string());
    let e10 = events.iter().find(|e| e["event_code"] == "e_10").unwrap();
    assert_event_complete(e10, "e_10");
    assert_eq!(e10["action_name"], "health_worker_registered");
    assert_eq!(e10["object_type"], "health_worker");
    assert_eq!(e10["object_id"], hw_id.hyphenated().to_string());
    assert_eq!(e10["tenant_id"], clinic.id.hyphenated().to_string());
    let text = Value::Array(events.clone()).to_string();
    for secret in [
        mail.as_str(),
        body["full_name"].as_str().unwrap(),
        body["str_number"].as_str().unwrap(),
        body["sip_number"].as_str().unwrap(),
        PHONE_DIGITS,
    ] {
        assert!(
            !text.contains(secret),
            "audit memuat data pribadi: {secret}"
        );
    }
    common::assert_sukses("POST", "/practitioner/v1/registrations");
}

// trace: US-202 AC1 (anti-enumerasi, pola US-101 AC3); ADR-030 butir 7
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registered_email_gets_the_same_answer_changes_nothing_and_is_audited_as_failure() {
    let w = world(10_000, Duration::from_millis(300)).await;
    let clinic = w.clinic("Ganda", "clinic", "active").await;
    let mail = email();
    let started = Instant::now();
    let first = w.register(&form(&mail, clinic.id)).await;
    assert_eq!(first.status, 202, "{}", first.body);
    assert!(started.elapsed() >= Duration::from_millis(300));
    let before = w.counts(&mail).await;
    assert_eq!(
        before,
        Counts {
            accounts: 1,
            health_workers: 1,
            licenses: 2,
            intents: 1,
            phone_rows: 1
        }
    );
    // Huruf besar dan isian lain berbeda: tetap dikenali sebagai email yang sama, jawaban identik.
    let mut again = form(&mail.to_uppercase(), clinic.id);
    again["profession"] = json!("psychologist");
    let started = Instant::now();
    let second = w.register(&again).await;
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(answer(&first), answer(&second));
    assert_eq!(first.header("content-type"), second.header("content-type"));
    assert_eq!(w.counts(&mail).await, before, "email terdaftar = nol efek");
    let cid = second.header("x-correlation-id").unwrap().to_string();
    let events = w.events_by_correlation(&cid).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_event_complete(&events[0], "e_04");
    assert_eq!(events[0]["outcome"], "failure");
    assert_eq!(events[0]["outcome_reason_code"], "email_in_use");
    assert_eq!(events[0]["actor_type"], "system");
    assert!(!events[0].to_string().contains(&mail));
}

// trace: US-202 AC3
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_sip_is_rejected_with_its_message_before_anything_is_written() {
    let w = world(10_000, Duration::ZERO).await;
    let clinic = w.clinic("Sip", "clinic", "active").await;
    let mail = email();
    let mut body = form(&mail, clinic.id);
    body["sip_expires_on"] = json!("2020-01-31");
    let r = w.register(&body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_errors(&r),
        vec![("sip_expires_on".to_string(), "expired".to_string())]
    );
    assert!(r.body.contains("SIP sudah berakhir"), "{}", r.body);
    assert_eq!(w.counts(&mail).await, ZERO);
    assert_eq!(w.sealer.calls.load(Ordering::SeqCst), 0);
    // Email terdaftar dengan SIP berakhir mendapat galat yang sama (validasi tidak bergantung pada email).
    let taken = email();
    assert_eq!(w.register(&form(&taken, clinic.id)).await.status, 202);
    let mut again = form(&taken, clinic.id);
    again["sip_expires_on"] = json!("2020-01-31");
    let r2 = w.register(&again).await;
    assert_eq!(answer(&r), answer(&r2));
    common::assert_gagal("POST", "/practitioner/v1/registrations");
}

// trace: US-202 AC4 (klinik tidak ada, tidak aktif, belum diverifikasi, terhapus, atau bukan klinik: jawaban sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unknown_or_unselectable_clinic_gets_one_identical_rejection_and_nothing_is_written() {
    let w = world(10_000, Duration::ZERO).await;
    let inactive = w.clinic("Nonaktif", "clinic", "inactive").await;
    let pending = w.clinic("Menunggu", "clinic", "pending_verification").await;
    let lab = w.clinic("Lab", "lab", "active").await;
    let deleted = w.clinic("Terhapus", "clinic", "active").await;
    w.soft_delete_partner(deleted.id).await;
    let mut answers = Vec::new();
    for partner in [new_id(), inactive.id, pending.id, lab.id, deleted.id] {
        let mail = email();
        let r = w.register(&form(&mail, partner)).await;
        assert_eq!(r.status, 409, "{}", r.body);
        assert!(r.body.contains("\"rc\":\"3160\""), "{}", r.body);
        assert!(field_errors(&r).is_empty(), "{}", r.body);
        assert_eq!(w.counts(&mail).await, ZERO);
        answers.push(answer(&r));
    }
    assert!(answers.windows(2).all(|p| p[0] == p[1]), "{answers:?}");
    assert_eq!(w.sealer.calls.load(Ordering::SeqCst), 0);
    // ID bukan UUID = galat bentuk.
    let mut bad = form(&email(), new_id());
    bad["partner_id"] = json!("bukan-uuid");
    let r = w.register(&bad).await;
    assert_eq!(
        field_errors(&r),
        vec![("partner_id".to_string(), "invalid_format".to_string())]
    );
}

// trace: US-202 AC1 (daftar tertutup profesi, nomor WhatsApp Indonesia, tanpa password, tanpa nilai masukan di galat)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_profession_phone_and_unknown_fields_are_rejected_without_echo_or_effect() {
    let w = world(10_000, Duration::ZERO).await;
    let clinic = w.clinic("Isian", "clinic", "active").await;
    let mail = email();
    let mut body = form(&mail, clinic.id);
    body["profession"] = json!("bidan");
    let r = w.register(&body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(!r.body.contains("bidan"));
    let mut body = form(&mail, clinic.id);
    body["whatsapp_phone"] = json!("+6581234567");
    let r = w.register(&body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_errors(&r),
        vec![("whatsapp_phone".to_string(), "invalid_format".to_string())]
    );
    assert!(!r.body.contains("6581234567"));
    let mut body = form(&mail, clinic.id);
    body["password"] = json!("kata-sandi-uji-panjang");
    let r = w.register(&body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(!r.body.contains("kata-sandi-uji-panjang"));
    let mut body = form(&mail, clinic.id);
    body["email"] = json!("bukan email");
    body["full_name"] = json!("Nama 123");
    body["str_number"] = json!(" ");
    let r = w.register(&body).await;
    let mut fields: Vec<String> = field_errors(&r).into_iter().map(|f| f.0).collect();
    fields.sort();
    assert_eq!(fields, ["email", "full_name", "str_number"]);
    assert_eq!(w.counts(&mail).await, ZERO);
}

// trace: US-202 AC1 (batas laju per alamat IP seperti pendaftaran pasien, KEPUTUSAN-201)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_is_rate_limited_per_source() {
    let w = world(2, Duration::ZERO).await;
    let clinic = w.clinic("Laju", "clinic", "active").await;
    for _ in 0..2 {
        let r = w.register(&form(&email(), clinic.id)).await;
        assert_ne!(r.status, 429, "{}", r.body);
    }
    let mail = email();
    let r = w.register(&form(&mail, clinic.id)).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(rc(&r), "1006");
    assert_eq!(w.counts(&mail).await, ZERO);
}

// trace: US-202 AC4 (hanya klinik aktif yang tampil; tanpa oracle rekanan tersembunyi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clinic_search_lists_only_active_clinics_with_minimal_fields_and_pages() {
    let w = world(10_000, Duration::ZERO).await;
    let tag = random_letters(6);
    let a = w.clinic(&format!("{tag} A"), "clinic", "active").await;
    let b = w.clinic(&format!("{tag} B"), "clinic", "active").await;
    let inactive = w.clinic(&format!("{tag} C"), "clinic", "inactive").await;
    let pending = w
        .clinic(&format!("{tag} D"), "clinic", "pending_verification")
        .await;
    let lab = w.clinic(&format!("{tag} E"), "lab", "active").await;
    let deleted = w.clinic(&format!("{tag} F"), "clinic", "active").await;
    w.soft_delete_partner(deleted.id).await;

    let r = w.clinics(&format!("q={tag}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("GET", CLINICS, &r);
    let data = &r.json()["data"];
    let ids: Vec<&str> = data["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap())
        .collect();
    let mut expected = [(a.name.clone(), a.id), (b.name.clone(), b.id)];
    expected.sort();
    let expected_ids: Vec<String> = expected
        .iter()
        .map(|e| e.1.hyphenated().to_string())
        .collect();
    assert_eq!(ids, expected_ids);
    for hidden in [&inactive, &pending, &lab, &deleted] {
        assert!(!r.body.contains(&hidden.id.hyphenated().to_string()));
    }
    let item = &data["items"][0];
    let mut keys: Vec<&str> = item
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["city_name", "display_name", "id"]);
    assert_eq!(item["city_name"], "Jakarta Selatan");
    assert_eq!(data["has_more"], false);

    // Halaman berkursor.
    let p1 = w.clinics(&format!("q={tag}&limit=1")).await;
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w.clinics(&format!("q={tag}&limit=1&cursor={cursor}")).await;
    assert_eq!(p2.json()["data"]["items"][0]["id"], expected_ids[1]);
    // Cursor rekanan tersembunyi dan cursor asing = halaman kosong yang sama.
    let hidden = w
        .clinics(&format!("q={tag}&cursor={}", inactive.id.hyphenated()))
        .await;
    let foreign = w
        .clinics(&format!("q={tag}&cursor={}", new_id().hyphenated()))
        .await;
    assert_eq!(answer(&hidden), answer(&foreign));
    assert_eq!(hidden.json()["data"]["items"], json!([]));
    common::assert_sukses("GET", "/practitioner/v1/clinics");
}

// trace: US-202 AC4 (kata kunci wajib, batas halaman)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn clinic_search_requires_a_keyword_and_bounded_page() {
    let w = world(10_000, Duration::ZERO).await;
    for q in [
        "",
        "q=ab",
        "q=%20%20ab%20",
        "q=klinik&limit=51",
        "q=klinik&cursor=x",
        "q=klinik&lain=1",
    ] {
        let r = w.clinics(q).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        common::assert_envelope("GET", CLINICS, &r);
    }
    // Wildcard pengguna dicocokkan sebagai teks biasa.
    let r = w.clinics("q=%25%25%25").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"], json!([]));
    common::assert_gagal("GET", "/practitioner/v1/clinics");
}
