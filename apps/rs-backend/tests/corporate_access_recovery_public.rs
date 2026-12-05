//! Test integrasi pemulihan akses HR, bagian publik (A32-T13a; ADR-032 butir 7.3 dan 12; KEPUTUSAN-903, -904,
//! -909, -914, -915): pengajuan tanpa login (jawaban 202 seragam, waktu minimum, kuota, enkripsi, audit tanpa data
//! pribadi, job pemberitahuan) dan pembatalan "Bukan saya, batalkan" dengan token sekali pakai. Database efemeral
//! (`bash scripts/db-ephemeral.sh cargo test ...`), data sintetis.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;
mod identity_support;
mod valkey_support;

use audit_support::assert_corporate_events_clean;
use authz::DenialSink;
use common::{Resp, TestKeys};
use crypto::{
    Container, DataKey, DataKeyFuture, DataKeyRecord, DataKeyring, Keyring, KeyringConfig,
    NewDataKey, System,
};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::corporate::api::{
    CorporateRecoveryServices, RecoveryTimings, issue_cancel_token,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;

// Jam tetap di masa lalu: DB menolak permintaan bertanggal lebih dari 5 menit di depan jam server (KEPUTUSAN-963).
const T0: OffsetDateTime = datetime!(2026-10-01 03:00:00 UTC);
const SUBMIT: &str = "/v1/public/corporate-access-recovery-requests";
const CANCEL: &str = "/v1/public/corporate-access-recovery-cancellations";
const MIN_RESPONSE: StdDuration = StdDuration::from_millis(300);
const ROOMY: RateBudget = RateBudget {
    per_source: 10_000,
    global: 10_000,
};

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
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

struct World {
    addr: SocketAddr,
    app: PgPool,
    relay: PgPool,
    clock: Arc<FixedClock>,
}

#[derive(Clone, Copy)]
enum Mode {
    Enabled,
    Disabled,
    NotInstalled,
}

/// Pilihan dunia uji: flag, anggaran batas laju, keyring pengganti (galat Transit, penghitung, perusak), dan
/// alamat peer TCP (`false` = tanpa IP klien).
struct Setup {
    mode: Mode,
    submit: RateBudget,
    cancel: RateBudget,
    keyring: Option<Arc<dyn DataKeyring>>,
    peer: bool,
    min_response: StdDuration,
}

impl Setup {
    fn standard() -> Self {
        Self {
            mode: Mode::Enabled,
            submit: ROOMY,
            cancel: ROOMY,
            keyring: None,
            peer: true,
            min_response: MIN_RESPONSE,
        }
    }
}

fn test_keyring() -> Keyring<TestKek> {
    Keyring::new(
        TestKek,
        KeyringConfig {
            system: System::RuangSehat,
            cache_ttl: time::Duration::minutes(5),
            cache_capacity: 64,
        },
        Arc::new(SystemClock) as Arc<dyn Clock>,
    )
    .unwrap()
}

/// Keyring asli yang menghitung pembuatan DEK (review keamanan M-2 d: jalur akun dikenal dan tidak dikenal
/// memanggil Transit sama banyak).
struct CountingKeyring {
    inner: Keyring<TestKek>,
    created: Arc<AtomicUsize>,
}

impl DataKeyring for CountingKeyring {
    fn create_data_key(&self, container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        self.created.fetch_add(1, Ordering::SeqCst);
        DataKeyring::create_data_key(&self.inner, container)
    }

    fn open_data_key<'a>(
        &'a self,
        record: &'a DataKeyRecord,
        expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        DataKeyring::open_data_key(&self.inner, record, expected)
    }
}

/// Keyring yang mengembalikan baris DEK untuk kontainer lain, sehingga penyisipan permintaan gagal di FK
/// `fk_car_request_data_key_id_id` SESUDAH percabangan akun (review keamanan M-2 b). ID permintaan yang
/// seharusnya (kontainer asli) dicatat untuk pemeriksaan "tanpa baris dan tanpa job".
struct MisboundKeyring {
    inner: Keyring<TestKek>,
    requests: Arc<Mutex<Vec<Uuid>>>,
}

impl DataKeyring for MisboundKeyring {
    fn create_data_key(&self, container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        self.requests.lock().unwrap().push(container.container_id);
        Box::pin(async move {
            let (mut row, key) = DataKeyring::create_data_key(&self.inner, container).await?;
            row.container_id = new_id();
            Ok((row, key))
        })
    }

    fn open_data_key<'a>(
        &'a self,
        record: &'a DataKeyRecord,
        expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        DataKeyring::open_data_key(&self.inner, record, expected)
    }
}

async fn world_with(mode: Mode, submit: RateBudget) -> World {
    world_setup(Setup {
        mode,
        submit,
        ..Setup::standard()
    })
    .await
}

async fn world_setup(o: Setup) -> World {
    let mode = o.mode;
    let app = files::app_pool().await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let clock = Arc::new(FixedClock::new(T0));
    let storage = Arc::new(common::unused_file_storage());
    let mut state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: clock.clone(),
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(app.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    );
    if !matches!(mode, Mode::NotInstalled) {
        let keyring = o
            .keyring
            .unwrap_or_else(|| Arc::new(test_keyring()) as Arc<dyn DataKeyring>);
        state = state.with_corporate_recovery(
            CorporateRecoveryServices::new(
                keyring,
                matches!(mode, Mode::Enabled),
                RecoveryTimings::MINIMUM,
            )
            .with_limits(o.submit, o.cancel, o.min_response),
        );
    }
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let denials = DenialSink::start(
        64,
        2,
        Some(Arc::new(AuditDenialRecorder::new(
            app.clone(),
            Arc::new(SystemClock),
        ))),
    )
    .unwrap();
    let router = build_router(state, auth, directory.clone(), directory, denials).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let peer = o.peer;
    tokio::spawn(async move {
        if peer {
            router
                .serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        } else {
            router
                .serve(listener, std::future::pending())
                .await
                .unwrap();
        }
    });
    World {
        addr,
        app,
        relay,
        clock,
    }
}

async fn world() -> World {
    world_with(Mode::Enabled, ROOMY).await
}

struct Hr {
    account_id: Uuid,
    email: String,
}

impl World {
    async fn client(&self, status: &str) -> Uuid {
        let id = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
            id,
            format!("PT Uji HR {}", random_hex(4)),
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
            status,
        )
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn hr(&self, client_id: Uuid, status: &str) -> Hr {
        let account_id = new_id();
        let subject = format!("hr-{}", random_hex(8));
        let email = format!("{subject}@example.com");
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now())",
            account_id,
            subject,
            email,
            status,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            account_id,
            client_id,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Hr { account_id, email }
    }

    async fn submit(&self, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", SUBMIT, &[], body).await
    }

    async fn cancel(&self, token: &str) -> Resp {
        common::request_json(self.addr, "POST", CANCEL, &[], &json!({ "token": token })).await
    }

    /// Permintaan akun beserta status terkininya, urut waktu.
    async fn requests(&self, account: Uuid) -> Vec<(Uuid, String, Option<Uuid>, String, Vec<u8>)> {
        sqlx::query!(
            "SELECT r.id, r.channel, r.created_by, s.status, r.requester_name_enc \
               FROM app.corporate_access_recovery_request r \
               JOIN app.corporate_access_recovery_request_state s ON s.request_id = r.id \
              WHERE r.hr_account_id = $1 ORDER BY r.created_at, r.id",
            account,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| {
            (
                r.id,
                r.channel,
                r.created_by,
                r.status,
                r.requester_name_enc,
            )
        })
        .collect()
    }

    async fn tenant_events(&self, client: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id"#,
            client.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn notice_jobs(&self, request: Uuid) -> Vec<String> {
        sqlx::query_scalar!(
            r#"SELECT payload ->> 'kind' AS "kind!" FROM app.job
               WHERE job_type = 'corporate_recovery_notice' AND payload ->> 'request_id' = $1
               ORDER BY created_at, id"#,
            request.hyphenated().to_string(),
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn token_for(&self, request: Uuid, expires_in: Duration) -> String {
        let mut tx = self.app.begin().await.unwrap();
        let now = self.clock.now();
        let token = issue_cancel_token(&mut tx, request, now, now + expires_in)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        token.expose().to_owned()
    }

    async fn token_used(&self, request: Uuid) -> Vec<bool> {
        sqlx::query_scalar!(
            r#"SELECT used_at IS NOT NULL AS "used!" FROM app.corporate_access_recovery_cancel_token
               WHERE request_id = $1 ORDER BY created_at, id"#,
            request,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
    }
}

fn body(email: &str) -> Value {
    json!({
        "email": email,
        "requester_name": "Rina Sintetis",
        "reason_code": "lost_number",
        "note": "Ponsel hilang di perjalanan",
    })
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// Isi jawaban tanpa ID korelasi (yang berbeda per permintaan).
fn uniform(r: &Resp) -> Value {
    let mut v = r.json();
    v["metadata"]["correlation_id"] = Value::Null;
    v["metadata"]["timestamp"] = Value::Null;
    v
}

#[tokio::test]
async fn registered_hr_request_is_stored_encrypted_queued_and_audited_without_personal_data() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let r = w.submit(&body(&hr.email.to_uppercase())).await;
    assert_eq!(r.status, 202, "{}", r.body);
    common::assert_envelope("POST", SUBMIT, &r);
    common::assert_sukses("POST", "/v1/public/corporate-access-recovery-requests");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["status"], "processing");

    let rows = w.requests(hr.account_id).await;
    assert_eq!(rows.len(), 1);
    let (id, channel, created_by, status, name_enc) = &rows[0];
    assert_eq!(
        (channel.as_str(), *created_by, status.as_str()),
        ("public_form", None, "new")
    );
    assert_eq!(name_enc[0], 1, "amplop v1");
    assert!(!String::from_utf8_lossy(name_enc).contains("Rina"));
    assert_eq!(w.notice_jobs(*id).await, vec!["request_created".to_owned()]);

    let events = w.tenant_events(client).await;
    assert_corporate_events_clean(
        &events,
        &["e_04"],
        Some(&client.hyphenated().to_string()),
        &[&hr.email, "Rina", "Ponsel"],
    );
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0]["action_name"],
        "corporate_access_recovery_requested"
    );
    assert_eq!(events[0]["object_id"], id.hyphenated().to_string());
}

#[tokio::test]
async fn unknown_ineligible_open_and_quota_cases_get_the_identical_answer_without_a_new_request() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let first = w.submit(&body(&hr.email)).await;
    assert_eq!(first.status, 202);

    // Email tak dikenal; akun belum aktif; perusahaan nonaktif; permintaan terbuka sudah ada.
    let pending = w.hr(client, "pending_activation").await;
    let inactive_client = w.client("inactive").await;
    let in_inactive = w.hr(inactive_client, "active").await;
    for email in [
        format!("tidak-ada-{}@example.com", random_hex(4)),
        pending.email.clone(),
        in_inactive.email.clone(),
        hr.email.clone(),
    ] {
        let r = w.submit(&body(&email)).await;
        assert_eq!(r.status, 202, "{email}: {}", r.body);
        assert_eq!(uniform(&r), uniform(&first), "{email}");
    }
    assert_eq!(w.requests(hr.account_id).await.len(), 1);
    assert!(w.requests(pending.account_id).await.is_empty());
    assert!(w.requests(in_inactive.account_id).await.is_empty());
}

#[tokio::test]
async fn company_open_limit_and_account_window_quota_are_enforced_silently() {
    let w = world().await;
    let client = w.client("active").await;
    let mut hrs = Vec::new();
    for _ in 0..4 {
        hrs.push(w.hr(client, "active").await);
    }
    for hr in &hrs {
        assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    }
    let open: Vec<usize> = hrs.iter().map(|_| 0).collect();
    let mut counts = open;
    for (i, hr) in hrs.iter().enumerate() {
        counts[i] = w.requests(hr.account_id).await.len();
    }
    assert_eq!(counts, vec![1, 1, 1, 0], "batas 3 terbuka per perusahaan");

    // Kuota akun: tiga per 30 hari (permintaan dibatalkan pemilik lewat token tidak dihitung).
    let other = w.client("active").await;
    let hr = w.hr(other, "active").await;
    for round in 0..3 {
        assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
        let rows = w.requests(hr.account_id).await;
        assert_eq!(rows.len(), round + 1);
        // Batalkan lewat petugas tiruan: tutup sebagai penyalahgunaan tidak dihitung, jadi pakai kedaluwarsa.
        expire(&w, rows[round].0).await;
    }
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    assert_eq!(
        w.requests(hr.account_id).await.len(),
        3,
        "kuota 3 per 30 hari"
    );
    // Sesudah 30 hari kuota pulih.
    w.clock.set(T0 + Duration::days(31));
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    assert_eq!(w.requests(hr.account_id).await.len(), 4);
}

/// Menandai permintaan `expired` langsung (penyapu milik A32-T13b) agar slot terbuka akun kosong.
async fn expire(w: &World, request: Uuid) {
    close(w, request, "expired", "system", None).await;
}

/// Menutup permintaan langsung di DB ke status final `to` oleh `actor_type` (alur petugas milik A32-T13b).
async fn close(w: &World, request: Uuid, to: &str, actor_type: &str, actor: Option<Uuid>) {
    let mut tx = w.app.begin().await.unwrap();
    let v: i32 = sqlx::query_scalar!(
        "SELECT version FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
        request,
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    let from: String = sqlx::query_scalar!(
        "SELECT status FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
        request,
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request_status_event \
             (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        new_id(),
        request,
        v + 1,
        from,
        to,
        actor_type,
        actor,
        new_id(),
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.corporate_access_recovery_request_state SET status = $3, version = $2 \
          WHERE request_id = $1",
        request,
        v + 1,
        to,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

#[tokio::test]
async fn every_answer_including_unknown_email_waits_for_the_minimum_response_time() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    for b in [
        body(&hr.email),
        body(&format!("tidak-ada-{}@example.com", random_hex(4))),
        json!({ "email": "bukan-email", "requester_name": "A", "reason_code": "lost_number" }),
    ] {
        let started = Instant::now();
        let r = w.submit(&b).await;
        assert!(
            started.elapsed() >= MIN_RESPONSE,
            "{} {:?}",
            r.status,
            started.elapsed()
        );
    }
}

#[tokio::test]
async fn invalid_input_is_rejected_per_field_without_side_effects() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let cases = [
        (
            json!({ "email": hr.email, "requester_name": "A", "reason_code": "forgot_password" }),
            "reason_code",
        ),
        (
            json!({ "email": "bukan-email", "requester_name": "A", "reason_code": "other" }),
            "email",
        ),
        (
            json!({ "email": hr.email, "requester_name": "Ri\u{202e}na", "reason_code": "other" }),
            "requester_name",
        ),
        (
            json!({ "email": hr.email, "requester_name": "   ", "reason_code": "other" }),
            "requester_name",
        ),
        (
            json!({ "email": hr.email, "requester_name": "A", "reason_code": "other", "note": "x".repeat(501) }),
            "note",
        ),
        (
            json!({ "email": hr.email, "requester_name": "A", "reason_code": "other", "phone": "0812" }),
            "$",
        ),
    ];
    for (b, field) in cases {
        let r = w.submit(&b).await;
        assert_eq!(r.status, 422, "{field}: {}", r.body);
        common::assert_envelope("POST", SUBMIT, &r);
        assert_eq!(code(&r), "1001");
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{}",
            r.body
        );
        assert!(!r.body.contains(&hr.email), "isian tidak dipantulkan");
    }
    assert!(w.requests(hr.account_id).await.is_empty());
    common::assert_gagal("POST", "/v1/public/corporate-access-recovery-requests");
}

#[tokio::test]
async fn disabled_flag_answers_404_missing_services_503_and_nothing_is_stored() {
    for (mode, status) in [(Mode::Disabled, 404), (Mode::NotInstalled, 503)] {
        let w = world_with(mode, ROOMY).await;
        let client = w.client("active").await;
        let hr = w.hr(client, "active").await;
        let r = w.submit(&body(&hr.email)).await;
        assert_eq!(r.status, status, "{}", r.body);
        assert!(w.requests(hr.account_id).await.is_empty());
    }
}

#[tokio::test]
async fn submit_rate_limit_answers_429() {
    let w = world_with(
        Mode::Enabled,
        RateBudget {
            per_source: 1,
            global: 100,
        },
    )
    .await;
    let email = format!("tidak-ada-{}@example.com", random_hex(4));
    assert_eq!(w.submit(&body(&email)).await.status, 202);
    let r = w.submit(&body(&email)).await;
    assert_eq!(r.status, 429, "{}", r.body);
}

#[tokio::test]
async fn owner_token_cancels_once_and_every_other_token_gets_the_same_404() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let request = w.requests(hr.account_id).await[0].0;
    let token = w.token_for(request, Duration::days(7)).await;
    assert_eq!(token.len(), 43);

    let r = w.cancel(&token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("POST", CANCEL, &r);
    common::assert_sukses("POST", "/v1/public/corporate-access-recovery-cancellations");
    assert_eq!(r.json()["data"]["status"], "cancelled");
    assert_eq!(w.requests(hr.account_id).await[0].3, "cancelled");
    let reason: Option<String> = sqlx::query_scalar!(
        "SELECT reason_code FROM app.corporate_access_recovery_request_status_event \
          WHERE request_id = $1 AND to_status = 'cancelled'",
        request,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(reason.as_deref(), Some("owner_token"));
    assert_eq!(
        w.notice_jobs(request).await,
        vec!["request_created".to_owned(), "request_cancelled".to_owned()]
    );
    let events = w.tenant_events(client).await;
    assert_corporate_events_clean(
        &events,
        &["e_04"],
        Some(&client.hyphenated().to_string()),
        &[&token, &hr.email],
    );

    let second = w.cancel(&token).await;
    let random = w.cancel(&"A".repeat(43)).await;
    let malformed = w.cancel("pendek").await;
    for r in [&second, &random, &malformed] {
        assert_eq!(r.status, 404, "{}", r.body);
        common::assert_envelope("POST", CANCEL, r);
        assert_eq!(code(r), "3001");
        assert_eq!(uniform(r), uniform(&second));
    }
    common::assert_gagal("POST", "/v1/public/corporate-access-recovery-cancellations");

    // Pembatalan pemilik tidak menghabiskan kuota dan membuka slot permintaan baru.
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    assert_eq!(w.requests(hr.account_id).await.len(), 2);
}

#[tokio::test]
async fn expired_token_and_token_of_a_final_request_are_refused_and_stay_unused() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let request = w.requests(hr.account_id).await[0].0;
    let short = w.token_for(request, Duration::minutes(10)).await;
    let long = w.token_for(request, Duration::days(7)).await;

    w.clock.set(T0 + Duration::minutes(11));
    let r = w.cancel(&short).await;
    assert_eq!((r.status, code(&r)), (404, "3001".to_owned()));

    expire(&w, request).await;
    let r = w.cancel(&long).await;
    assert_eq!((r.status, code(&r)), (404, "3001".to_owned()));
    assert_eq!(
        w.token_used(request).await,
        vec![false, false],
        "rollback: token tidak ditandai"
    );
    assert_eq!(w.requests(hr.account_id).await[0].3, "expired");
}

// trace: review kode S1 (h): token di query diabaikan; yang dibaca hanya badan (token salah = 404, tetap new)
#[tokio::test]
async fn token_in_query_string_is_ignored_and_only_the_body_token_counts() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let request = w.requests(hr.account_id).await[0].0;
    let token = w.token_for(request, Duration::days(7)).await;
    let wrong = "B".repeat(43);
    assert_ne!(token, wrong);
    let r = common::request_json(
        w.addr,
        "POST",
        &format!("{CANCEL}?token={token}"),
        &[],
        &json!({ "token": wrong }),
    )
    .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(w.requests(hr.account_id).await[0].3, "new");
    assert_eq!(w.token_used(request).await, vec![false]);
}

fn correlation(r: &Resp) -> String {
    r.header("x-correlation-id").unwrap().to_owned()
}

impl World {
    /// Event penolakan pengajuan (E-04) untuk ID korelasi jawaban.
    async fn refusals(&self, correlation_ids: &[String]) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'action_name' = 'corporate_access_recovery_request_refused'
                 AND payload ->> 'correlation_id' = ANY($1) ORDER BY occurred_at, id"#,
            correlation_ids,
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

// trace: review keamanan M-2 (c), review kode S1 (a): Transit gagal = 503 identik untuk akun dikenal dan tidak
#[tokio::test]
async fn transit_failure_answers_the_identical_503_for_known_and_unknown_email() {
    let w = world_setup(Setup {
        keyring: Some(Arc::new(common::UnreachableKeyring)),
        ..Setup::standard()
    })
    .await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let known = w.submit(&body(&hr.email)).await;
    let unknown = w
        .submit(&body(&format!("tidak-ada-{}@example.com", random_hex(4))))
        .await;
    for r in [&known, &unknown] {
        assert_eq!(r.status, 503, "{}", r.body);
        common::assert_envelope("POST", SUBMIT, r);
        assert!(!r.body.contains(&hr.email));
    }
    assert_eq!(uniform(&known), uniform(&unknown));
    assert!(w.requests(hr.account_id).await.is_empty());
    assert!(w.tenant_events(client).await.is_empty());
}

// trace: review keamanan M-2 (b), review kode S1 (b): galat sesudah percabangan akun = 202 seragam, tanpa baris/job
#[tokio::test]
async fn failure_after_the_account_branch_still_answers_202_and_leaves_nothing_behind() {
    let attempted = Arc::new(Mutex::new(Vec::new()));
    let w = world_setup(Setup {
        keyring: Some(Arc::new(MisboundKeyring {
            inner: test_keyring(),
            requests: Arc::clone(&attempted),
        })),
        ..Setup::standard()
    })
    .await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let known = w.submit(&body(&hr.email)).await;
    let unknown = w
        .submit(&body(&format!("tidak-ada-{}@example.com", random_hex(4))))
        .await;
    assert_eq!(known.status, 202, "{}", known.body);
    assert_eq!(uniform(&known), uniform(&unknown));
    assert!(
        w.requests(hr.account_id).await.is_empty(),
        "transaksi dibatalkan"
    );
    assert!(
        w.tenant_events(client).await.is_empty(),
        "tanpa event audit"
    );
    let ids = attempted.lock().unwrap().clone();
    assert_eq!(ids.len(), 2, "DEK dibuat untuk kedua pengajuan");
    for id in ids {
        assert!(
            w.notice_jobs(id).await.is_empty(),
            "tanpa job pemberitahuan"
        );
    }
    assert!(
        w.refusals(&[correlation(&known)]).await.is_empty(),
        "galat bukan penolakan"
    );
}

// trace: review keamanan M-2 (d): jumlah pembuatan DEK sama untuk semua cabang (tanpa sinyal waktu Transit)
#[tokio::test]
async fn every_branch_creates_exactly_one_data_key() {
    let created = Arc::new(AtomicUsize::new(0));
    let w = world_setup(Setup {
        keyring: Some(Arc::new(CountingKeyring {
            inner: test_keyring(),
            created: Arc::clone(&created),
        })),
        ..Setup::standard()
    })
    .await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let pending = w.hr(client, "pending_activation").await;
    for email in [
        hr.email.clone(),
        format!("tidak-ada-{}@example.com", random_hex(4)),
        pending.email.clone(),
        hr.email.clone(),
    ] {
        let before = created.load(Ordering::SeqCst);
        assert_eq!(w.submit(&body(&email)).await.status, 202);
        assert_eq!(created.load(Ordering::SeqCst) - before, 1, "{email}");
    }
}

async fn submit_concurrently(w: &World, b: &Value, n: usize) -> Vec<Resp> {
    let mut set = tokio::task::JoinSet::new();
    for _ in 0..n {
        let addr = w.addr;
        let b = b.clone();
        set.spawn(async move { common::request_json(addr, "POST", SUBMIT, &[], &b).await });
    }
    let mut out = Vec::new();
    while let Some(r) = set.join_next().await {
        out.push(r.unwrap());
    }
    out
}

// trace: review keamanan M-2 (a), review kode S1 (c): pengajuan bersamaan = satu permintaan, sisanya penolakan
#[tokio::test]
async fn concurrent_submissions_for_one_account_store_one_request_and_refuse_the_rest() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let rs = submit_concurrently(&w, &body(&hr.email), 6).await;
    let mut cids = Vec::new();
    for r in &rs {
        assert_eq!(r.status, 202, "{}", r.body);
        assert_eq!(uniform(r), uniform(&rs[0]));
        cids.push(correlation(r));
    }
    assert_eq!(w.requests(hr.account_id).await.len(), 1);
    let refusals = w.refusals(&cids).await;
    assert_eq!(refusals.len(), 5, "{refusals:?}");
    for e in &refusals {
        assert_eq!(e["outcome"], "failure");
        assert_eq!(e["outcome_reason_code"], "open_request_exists", "{e}");
    }
}

// trace: review keamanan M-2 (e), review kode S1 (g): penolakan dicatat E-04 gagal, tanpa email atau akun
#[tokio::test]
async fn refusal_is_audited_as_a_failed_e04_attempt_without_personal_data() {
    let w = world().await;
    let email = format!("tidak-ada-{}@example.com", random_hex(4));
    let r = w.submit(&body(&email)).await;
    assert_eq!(r.status, 202);
    let events = w.refusals(&[correlation(&r)]).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_04");
    assert_eq!(e["outcome"], "failure");
    assert_eq!(e["outcome_reason_code"], "not_eligible");
    assert_eq!(e["object_type"], "corporate_access_recovery_attempt");
    let text = e.to_string();
    assert!(!text.contains(&email) && !text.contains("Rina") && !text.contains("Ponsel"));
}

// trace: review kode S1 (d): tanpa IP klien pengajuan gagal-tertutup, tidak ada baris
#[tokio::test]
async fn submission_without_client_ip_fails_closed_and_stores_nothing() {
    let w = world_setup(Setup {
        peer: false,
        ..Setup::standard()
    })
    .await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let r = w.submit(&body(&hr.email)).await;
    assert_eq!((r.status, code(&r).as_str()), (500, "9001"), "{}", r.body);
    assert!(!r.body.contains(&hr.email));
    assert!(w.requests(hr.account_id).await.is_empty());
}

// trace: rancangan R2.0, review kode S1 (e): penutupan penyalahgunaan tidak menghabiskan kuota korban
#[tokio::test]
async fn abuse_closures_do_not_count_toward_the_account_quota() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let (verifier, _) = identity_support::new_admin(&w.app, &[]).await;
    for round in 0..3 {
        assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
        let rows = w.requests(hr.account_id).await;
        assert_eq!(rows.len(), round + 1);
        close(
            &w,
            rows[round].0,
            "closed_abuse",
            "rs_admin",
            Some(verifier),
        )
        .await;
    }
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let rows = w.requests(hr.account_id).await;
    assert_eq!(rows.len(), 4, "closed_abuse tidak dihitung");
    assert_eq!(rows[3].3, "new");
}

// trace: review kode S1 (f), KEPUTUSAN-937: flag mati = 404 3001 seketika; pembatalan token tetap berjalan
#[tokio::test]
async fn disabled_flag_refuses_submission_at_once_but_owner_token_still_cancels() {
    // Waktu minimum dunia mati dibuat sangat panjang (review kode O5): "seketika" = jauh di bawah waktu minimum,
    // tanpa bergantung pada beban mesin test (batas 300 ms sebelumnya rawan gagal di CI yang sibuk).
    let off_min_response = StdDuration::from_secs(30);
    let on = world().await;
    let off = world_setup(Setup {
        mode: Mode::Disabled,
        min_response: off_min_response,
        ..Setup::standard()
    })
    .await;
    let client = on.client("active").await;
    let hr = on.hr(client, "active").await;
    assert_eq!(on.submit(&body(&hr.email)).await.status, 202);
    let request = on.requests(hr.account_id).await[0].0;
    let token = on.token_for(request, Duration::days(7)).await;

    let started = Instant::now();
    let r = off.submit(&body(&hr.email)).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(
        started.elapsed() < off_min_response / 2,
        "{:?}",
        started.elapsed()
    );
    assert!(!r.body.contains("CORPORATE_RECOVERY"));
    assert_eq!(on.requests(hr.account_id).await.len(), 1);

    let r = off.cancel(&token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(on.requests(hr.account_id).await[0].3, "cancelled");
}

// trace: review kode S1 (h): tiga pembatalan pemilik berturut-turut tidak menghabiskan kuota 3 per 30 hari
#[tokio::test]
async fn owner_cancellations_never_consume_the_account_quota() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    for round in 0..3 {
        assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
        let rows = w.requests(hr.account_id).await;
        assert_eq!(rows.len(), round + 1);
        let token = w.token_for(rows[round].0, Duration::days(7)).await;
        assert_eq!(w.cancel(&token).await.status, 200);
    }
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let rows = w.requests(hr.account_id).await;
    assert_eq!(rows.len(), 4, "pengajuan keempat diterima");
    assert_eq!(rows[3].3, "new");
}

// trace: review keamanan M-1, KEPUTUSAN-936: anggaran global hanya untuk token gagal; token sah tetap diterima
#[tokio::test]
async fn failed_tokens_exhaust_only_their_own_budget_and_a_valid_token_still_cancels() {
    let w = world_setup(Setup {
        cancel: RateBudget {
            per_source: 10_000,
            global: 3,
        },
        ..Setup::standard()
    })
    .await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let request = w.requests(hr.account_id).await[0].0;
    let token = w.token_for(request, Duration::days(7)).await;
    let mut statuses = Vec::new();
    for i in 0..4u8 {
        let fake = format!("{}{}", char::from(b'C' + i), "x".repeat(42));
        statuses.push(w.cancel(&fake).await.status);
    }
    assert_eq!(statuses, vec![404, 404, 404, 429]);
    let r = w.cancel(&token).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

// trace: KEPUTUSAN-938, review kode R7: badan di atas 16 KiB = 413 1005 di kedua rute, tanpa baris
#[tokio::test]
async fn bodies_above_sixteen_kibibytes_are_refused_with_413() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let mut big = body(&hr.email);
    big["note"] = json!("x".repeat(17 * 1024));
    let r = w.submit(&big).await;
    assert_eq!((r.status, code(&r).as_str()), (413, "1005"), "{}", r.body);
    let r = common::request_json(
        w.addr,
        "POST",
        CANCEL,
        &[],
        &json!({ "token": "x".repeat(17 * 1024) }),
    )
    .await;
    assert_eq!((r.status, code(&r).as_str()), (413, "1005"), "{}", r.body);
    assert!(w.requests(hr.account_id).await.is_empty());
}

// trace: review keamanan putaran 2 N-2 (KEPUTUSAN-934): pengajuan yang benar-benar menabrak indeks unik
// `uqp_car_state_open_hr_account_id` (23505) dijawab 202 seragam dan dicatat penolakan `open_request_exists`.
// Deterministik: transaksi lain menyisipkan permintaan terbuka untuk akun yang sama tanpa commit, sehingga
// pemeriksaan "sudah ada terbuka" pengajuan tidak melihatnya; penyisipan proyeksi pengajuan menunggu indeks unik,
// lalu transaksi lain commit dan pengajuan mendapat 23505.
#[tokio::test]
async fn submission_racing_an_uncommitted_open_request_hits_the_unique_index_and_is_refused() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    let member: Uuid = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_member WHERE account_id = $1",
        hr.account_id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let (other, key) = (new_id(), new_id());
    let mut tx = w.app.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'corporate_access_recovery', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        key,
        other,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request \
             (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id) \
         VALUES ($1, $2, $3, $4, 'public_form', 'lost_number', decode(repeat('01', 30), 'hex'), $5)",
        other,
        client,
        hr.account_id,
        member,
        key,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request_status_event \
             (id, request_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 1, NULL, 'new', 'anonymous', $3)",
        new_id(),
        other,
        new_id(),
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id) \
         VALUES ($1, 'new', 1, $2, $3)",
        other,
        hr.account_id,
        client,
    )
    .execute(&mut *tx)
    .await
    .unwrap();

    let addr = w.addr;
    let b = body(&hr.email);
    let pending =
        tokio::spawn(async move { common::request_json(addr, "POST", SUBMIT, &[], &b).await });
    // Tunggu sampai pengajuan benar-benar tertahan di indeks unik (menunggu kunci transaksi ini).
    let mut waited = 0;
    loop {
        let blocked: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM pg_stat_activity
               WHERE wait_event_type = 'Lock' AND query LIKE '%corporate_access_recovery_request_state%'"#
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        if blocked > 0 {
            break;
        }
        waited += 1;
        assert!(waited < 400, "pengajuan tidak pernah menunggu indeks unik");
        tokio::time::sleep(StdDuration::from_millis(25)).await;
    }
    tx.commit().await.unwrap();
    let r = pending.await.unwrap();
    assert_eq!(r.status, 202, "{}", r.body);
    let rows = w.requests(hr.account_id).await;
    assert_eq!(
        rows.len(),
        1,
        "hanya permintaan transaksi lain yang tersimpan"
    );
    assert_eq!(rows[0].0, other);
    let refusals = w.refusals(&[correlation(&r)]).await;
    assert_eq!(refusals.len(), 1, "{refusals:?}");
    assert_eq!(refusals[0]["outcome_reason_code"], "open_request_exists");
}
