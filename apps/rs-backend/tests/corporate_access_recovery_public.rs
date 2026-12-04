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
use crypto::{Keyring, KeyringConfig, System};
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
use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;

const T0: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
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

async fn world_with(mode: Mode, submit: RateBudget) -> World {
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
        let keyring = Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::new(SystemClock) as Arc<dyn Clock>,
        )
        .unwrap();
        state = state.with_corporate_recovery(
            CorporateRecoveryServices::new(
                Arc::new(keyring),
                matches!(mode, Mode::Enabled),
                RecoveryTimings::MINIMUM,
            )
            .with_limits(submit, ROOMY, MIN_RESPONSE),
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
    tokio::spawn(async move {
        router
            .serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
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
             (id, request_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, $3, $4, 'expired', 'system', $5)",
        new_id(),
        request,
        v + 1,
        from,
        new_id(),
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.corporate_access_recovery_request_state SET status = 'expired', version = $2 \
          WHERE request_id = $1",
        request,
        v + 1,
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
            json!({ "email": hr.email, "requester_name": "A", "reason_code": "other", "note": "x".repeat(1001) }),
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

#[tokio::test]
async fn token_in_query_string_is_not_accepted() {
    let w = world().await;
    let client = w.client("active").await;
    let hr = w.hr(client, "active").await;
    assert_eq!(w.submit(&body(&hr.email)).await.status, 202);
    let request = w.requests(hr.account_id).await[0].0;
    let token = w.token_for(request, Duration::days(7)).await;
    let r = common::request_json(
        w.addr,
        "POST",
        &format!("{CANCEL}?token={token}"),
        &[],
        &json!({}),
    )
    .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.requests(hr.account_id).await[0].3, "new");
}
