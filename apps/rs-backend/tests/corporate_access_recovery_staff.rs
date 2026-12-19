//! Pemulihan akses HR di backoffice (A32-T13b bagian 3; rancangan §3.3, §3.5–§3.7, §8 "Backoffice", R2.10): antrean
//! dan detail (email tersamar, E-05 sebelum dekripsi), pencatatan oleh Layanan Pelanggan (seragam, pembatas sendiri),
//! ambil, verifikasi J1/J3 (3117–3120), bukti kewenangan, persetujuan (bukti dari baris persetujuan, dua Verifikator
//! bersamaan), tolak, tutup penyalahgunaan, batal, dan penolakan per realm/sub-peran.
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
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token_with_auth_time,
};
use crypto::{Keyring, KeyringConfig, System};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use observability::{EnvSource, LogLevel};
use platform_jobs::{
    Backoff, ClaimRequest, EnqueueOutcome, JobOutcome, JobPayload, JobType, LeaseOutcome,
    MaxAttempts, NewJob, WorkerConfig, WorkerId, claim, enqueue,
};
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    APPROVED_TOKEN_GRACE, CancelUrl, CorporateRecoveryServices, DAILY_EXECUTION_LIMIT,
    NOTICE_LOG_FAILED, NOTICE_LOG_SENT, NOTICE_SUBJECT, NoticeMailError, NoticeMailFuture,
    RecoveryExecutionContext, RecoveryNoticeJobs, RecoveryNoticeMailer, RecoveryNoticeMessage,
    RecoveryNoticeSettings, RecoveryTimings, RecoveryWorker, RecoveryWorkerSettings,
    issue_cancel_token, record_recovery_flag_state, recovery_execution_context, recovery_round,
};
use rs_backend::modules::identity::api::{
    BoundEmailReader, IdpRealm, IdpUserAdmin, IdpWorker, KeycloakAddress, KeycloakBoundEmails,
    RealmCredential, ResetWriteSettings, idp_job_types, record_wa_reset_intent,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const BASE: &str = "/backoffice/v1/corporate-access-recovery-requests";
const ID_PATH: &str = "/backoffice/v1/corporate-access-recovery-requests/{request_id}";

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
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

#[derive(Clone)]
struct Hr {
    account_id: Uuid,
    subject: String,
    email: String,
}

struct Staff {
    id: Uuid,
    token: String,
}

async fn world() -> World {
    world_with(true, 100).await
}

/// `enabled` = flag `CORPORATE_RECOVERY_ENABLED`; `public_budget` = anggaran formulir publik (per sumber dan global).
async fn world_with(enabled: bool, public_budget: u32) -> World {
    let app = files::app_pool().await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let storage = Arc::new(common::unused_file_storage());
    let keyring = Keyring::new(
        TestKek,
        KeyringConfig {
            system: System::RuangSehat,
            cache_ttl: time::Duration::minutes(5),
            cache_capacity: 64,
        },
        Arc::clone(&clock),
    )
    .unwrap();
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock),
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(app.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    )
    .with_corporate_recovery(
        CorporateRecoveryServices::new(Arc::new(keyring), enabled, RecoveryTimings::MINIMUM)
            .with_limits(
                RateBudget {
                    per_source: public_budget,
                    global: public_budget,
                },
                RateBudget {
                    per_source: 100,
                    global: 100,
                },
                std::time::Duration::from_millis(1),
            ),
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

impl World {
    /// Perusahaan Aktif; `registrant` = pendaftar berkas (diisi sesudah akun dibuat lewat [`World::make_registrant`]).
    async fn client(&self) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji No. 3', '0210000003', 'active', 'self_registered')",
        )
        .bind(id)
        .bind(format!("PT Pulih Staf {}", random_hex(4)))
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn make_registrant(&self, client: Uuid, hr: &Hr) {
        sqlx::query("UPDATE app.corporate_client SET created_by = $2 WHERE id = $1")
            .bind(client)
            .bind(hr.account_id)
            .execute(&self.app)
            .await
            .unwrap();
    }

    async fn authority_proof(&self, client: Uuid) -> Uuid {
        let file = new_id();
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
        )
        .bind(file)
        .bind(format!("uji/{}", random_hex(12)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) \
             VALUES ($1, $2, 'authority_proof', $3)",
        )
        .bind(new_id())
        .bind(client)
        .bind(file)
        .execute(&self.app)
        .await
        .unwrap();
        file
    }

    async fn hr(&self, client: Uuid) -> Hr {
        let account_id = new_id();
        let subject = format!("hr-staf-{}", random_hex(8));
        let email = format!("{subject}@example.com");
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
        )
        .bind(account_id)
        .bind(&subject)
        .bind(&email)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at) \
             VALUES ($1, $2, $3, now() - interval '1 day')",
        )
        .bind(new_id())
        .bind(account_id)
        .bind(client)
        .execute(&self.app)
        .await
        .unwrap();
        Hr {
            account_id,
            subject,
            email,
        }
    }

    /// Admin Ruang Sehat dengan sub-peran `roles` beserta tokennya.
    async fn staff(&self, roles: &[&str]) -> Staff {
        self.staff_with_email(roles, None).await
    }

    async fn staff_with_email(&self, roles: &[&str], email: Option<&str>) -> Staff {
        let id = new_id();
        let subject = format!("uji-adm-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&subject)
        .bind(email.map_or_else(|| format!("{subject}@example.com"), str::to_owned))
        .execute(&self.app)
        .await
        .unwrap();
        for role in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(role)
            .execute(&self.app)
            .await
            .unwrap();
        }
        Staff {
            id,
            token: common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &subject),
        }
    }

    async fn call(&self, who: &Staff, method: &str, path: &str, body: Option<Value>) -> Resp {
        let h = format!("Authorization: Bearer {}", who.token);
        match body {
            None => common::request(self.addr, method, path, &[&h]).await,
            Some(b) => common::request_json(self.addr, method, path, &[&h], &b).await,
        }
    }

    /// Aksi petugas atas permintaan; respons diperiksa envelope-nya dengan jalur OpenAPI.
    async fn act(&self, who: &Staff, request: Uuid, action: &str, body: Option<Value>) -> Resp {
        let r = self
            .call(who, "POST", &format!("{BASE}/{request}/{action}"), body)
            .await;
        common::assert_envelope("POST", &format!("{ID_PATH}/{action}"), &r);
        r
    }

    async fn record(&self, cs: &Staff, email: &str) -> Resp {
        let r = self
            .call(
                cs,
                "POST",
                BASE,
                Some(json!({
                    "email": email,
                    "requester_name": "Penelepon Uji <b>pancingan</b>",
                    "reason_code": "lost_number",
                    "channel": "staff_phone",
                    "note": "Catatan pancingan rahasia"
                })),
            )
            .await;
        common::assert_envelope("POST", BASE, &r);
        r
    }

    /// Mencatat permintaan untuk `hr` lewat Layanan Pelanggan `cs` dan mengembalikan ID-nya.
    async fn recorded(&self, cs: &Staff, hr: &Hr) -> Uuid {
        let r = self.record(cs, &hr.email).await;
        assert_eq!(r.status, 202, "{}", r.body);
        self.request_of(hr).await.unwrap()
    }

    async fn request_of(&self, hr: &Hr) -> Option<Uuid> {
        sqlx::query_scalar(
            "SELECT id FROM app.corporate_access_recovery_request WHERE hr_account_id = $1 ORDER BY created_at DESC LIMIT 1",
        )
        .bind(hr.account_id)
        .fetch_optional(&self.app)
        .await
        .unwrap()
    }

    async fn status(&self, request: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT status FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
        )
        .bind(request)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Konfirmasi rekan lewat member area HR (autentikasi ulang baru); mengembalikan ID jawaban.
    async fn confirm(&self, peer: &Hr, request: Uuid) -> Uuid {
        let h = format!(
            "Authorization: Bearer {}",
            token_with_auth_time(
                &self.keys.korporat,
                KORPORAT_ISS,
                KORPORAT_AUD,
                &peer.subject,
                Some(SystemClock.now().unix_timestamp() - 10),
            )
        );
        let r = common::request_json(
            self.addr,
            "POST",
            &format!("/v1/corporate/access-recovery-requests/{request}/peer-responses"),
            &[&h],
            &json!({ "response": "confirm" }),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        sqlx::query_scalar(
            "SELECT id FROM app.corporate_access_recovery_peer_response WHERE request_id = $1 AND hr_account_id = $2",
        )
        .bind(request)
        .bind(peer.account_id)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    fn j1(peer_response: Uuid) -> Value {
        json!({ "route": "j1", "outcome": "confirmed", "peer_response_id": peer_response.to_string() })
    }

    fn j3() -> Value {
        json!({
            "route": "j3", "outcome": "confirmed", "office_phone_called": true,
            "requester_confirmed_in_person": true, "contact_name": "Penerima Pancingan"
        })
    }

    async fn events(&self, client: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(client.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn failures(&self, client: Uuid, reason: &str) -> usize {
        self.events(client)
            .await
            .iter()
            .filter(|e| e["outcome"] == "failure" && e["outcome_reason_code"] == reason)
            .count()
    }

    async fn approvals(&self, request: Uuid) -> Vec<(Uuid, Uuid, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT id, verification_id, proof_view_id FROM app.corporate_access_recovery_approval WHERE request_id = $1",
        )
        .bind(request)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }
}

/// Permintaan J1 sampai `verified`: dicatat `recorder`, diambil, dikonfirmasi `peer`, diverifikasi `verifier_cs`.
async fn verified_j1(
    w: &World,
    recorder: &Staff,
    verifier_cs: &Staff,
    owner: &Hr,
    peer: &Hr,
) -> (Uuid, Uuid) {
    let request = w.recorded(recorder, owner).await;
    assert_eq!(w.act(recorder, request, "claim", None).await.status, 200);
    let pr = w.confirm(peer, request).await;
    let r = w
        .act(verifier_cs, request, "verifications", Some(World::j1(pr)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    (request, pr)
}

// trace: rancangan §3.3, KEPUTUSAN-904, -911, -941; US-1904 AC9 (cakupan terbatas KEPUTUSAN-940): pencatatan oleh
// Layanan Pelanggan seragam 202, antrean dan detail memakai email tersamar, detail tercatat E-05 sebelum isian
// dibuka, nomor kantor hanya untuk Layanan Pelanggan, email sendiri 3117, flag mati 404
#[tokio::test]
async fn staff_intake_is_uniform_and_staff_screens_mask_the_email() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client).await;
    let cs = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;

    let unknown = w.record(&cs, "tidak-terdaftar@example.com").await;
    assert_eq!(unknown.status, 202, "{}", unknown.body);
    let known = w.record(&cs, &owner.email.to_uppercase()).await;
    assert_eq!(known.status, 202, "{}", known.body);
    assert_eq!(
        unknown.json()["data"],
        known.json()["data"],
        "jawaban seragam"
    );
    common::assert_sukses("POST", "/backoffice/v1/corporate-access-recovery-requests");
    let request = w.request_of(&owner).await.expect("permintaan tercatat");
    let (channel, created_by): (String, Option<Uuid>) = sqlx::query_as(
        "SELECT channel, created_by FROM app.corporate_access_recovery_request WHERE id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!((channel.as_str(), created_by), ("staff_phone", Some(cs.id)));

    let q = w
        .call(
            &verifier,
            "GET",
            &format!("{BASE}?status=new&limit=100"),
            None,
        )
        .await;
    common::assert_envelope("GET", BASE, &q);
    assert_eq!(q.status, 200, "{}", q.body);
    common::assert_sukses("GET", "/backoffice/v1/corporate-access-recovery-requests");
    let items = q.json()["data"]["items"].as_array().unwrap().clone();
    let item = items
        .iter()
        .find(|i| i["request_id"] == request.hyphenated().to_string())
        .expect("permintaan di antrean");
    let masked = item["requester_email_masked"].as_str().unwrap();
    assert!(
        masked.contains("***") && !masked.contains(&owner.subject),
        "{masked}"
    );
    assert!(!q.body.contains(&owner.email) && !q.body.contains("pancingan"));

    let d = w
        .call(&verifier, "GET", &format!("{BASE}/{request}"), None)
        .await;
    common::assert_envelope("GET", ID_PATH, &d);
    assert_eq!(d.status, 200, "{}", d.body);
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}",
    );
    assert_eq!(d.header("cache-control"), Some("no-store"));
    let data = &d.json()["data"];
    assert_eq!(
        data["unverified_requester_input"]["name"],
        "Penelepon Uji <b>pancingan</b>"
    );
    assert_eq!(
        data["unverified_requester_input"]["note"],
        "Catatan pancingan rahasia"
    );
    assert!(
        data["office_phone"].is_null(),
        "nomor kantor hanya untuk Layanan Pelanggan"
    );
    assert!(!d.body.contains(&owner.email));
    let d_cs = w.call(&cs, "GET", &format!("{BASE}/{request}"), None).await;
    assert_eq!(d_cs.json()["data"]["office_phone"], "0210000003");
    assert_eq!(d_cs.json()["data"]["recorded_by_me"], true);

    let events = w.events(client).await;
    let opened: Vec<&Value> = events
        .iter()
        .filter(|e| {
            e["event_code"] == "e_05"
                && e["action_name"] == "corporate_access_recovery_detail_opened"
        })
        .collect();
    assert_eq!(opened.len(), 2, "dua pembukaan detail tercatat");
    assert_eq!(
        opened[0]["actor_account_id"],
        verifier.id.hyphenated().to_string()
    );
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[&owner.email, "pancingan", "Penelepon", "0210000003"],
    );

    // Email akun petugas sendiri (US-1904 AC9 cakupan terbatas): 3117 tanpa permintaan.
    let other = w.hr(client).await;
    let insider = w
        .staff_with_email(&["customer_service"], Some(&other.email.to_uppercase()))
        .await;
    let r = w.record(&insider, &other.email).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    assert!(w.request_of(&other).await.is_none());

    // Flag mati: rute pencatatan tertutup (KEPUTUSAN-914).
    let off = world_with(false, 100).await;
    let cs_off = off.staff(&["customer_service"]).await;
    let r = off.record(&cs_off, &other.email).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
}

// trace: rancangan §3.5–§3.6, KEPUTUSAN-906, -931; review DBA r2 butir 1; R2.10 butir 11: J1 dengan pemisahan tugas
// (pencatat tidak memverifikasi, pemverifikasi tidak menyetujui walau memegang dua sub-peran); bukti `approved`
// dari baris persetujuan; job eksekusi pada approval.created_at + masa tunggu; aktor E-04 akun staf + sub-peran
#[tokio::test]
async fn j1_flow_separates_duties_and_takes_approval_evidence_from_the_approval_row() {
    let w = world().await;
    let client = w.client().await;
    let (owner, peer) = (w.hr(client).await, w.hr(client).await);
    let recorder = w.staff(&["customer_service"]).await;
    let both = w.staff(&["customer_service", "verifier"]).await;
    let verifier = w.staff(&["verifier"]).await;

    let request = w.recorded(&recorder, &owner).await;
    let claim = w.act(&recorder, request, "claim", None).await;
    assert_eq!(claim.status, 200, "{}", claim.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/claim",
    );
    let again = w.act(&recorder, request, "claim", None).await;
    assert_eq!((again.status, code(&again).as_str()), (409, "3005"));

    // J1 tanpa konfirmasi rekan, atau menunjuk jawaban yang bukan konfirmasi: 422 tanpa baris.
    let r = w
        .act(
            &both,
            request,
            "verifications",
            Some(json!({ "route": "j1", "outcome": "confirmed" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .act(&both, request, "verifications", Some(World::j1(new_id())))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let pr = w.confirm(&peer, request).await;
    // Pencatat permintaan tidak memverifikasi (KEPUTUSAN-906).
    let r = w
        .act(&recorder, request, "verifications", Some(World::j1(pr)))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    let r = w
        .act(&both, request, "verifications", Some(World::j1(pr)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/verifications",
    );
    assert_eq!(w.status(request).await, "verified");

    // Pemverifikasi yang juga Verifikator tidak menyetujui.
    let r = w.act(&both, request, "approve", Some(json!({}))).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    assert_eq!(w.failures(client, "separation_of_duties").await, 2);
    let r = w.act(&verifier, request, "approve", Some(json!({}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/approve",
    );
    assert_eq!(w.status(request).await, "approved");

    let approvals = w.approvals(request).await;
    assert_eq!(approvals.len(), 1);
    let (approval, verification, _) = approvals[0];
    let (ev_verification, ev_approval): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT verification_id, approval_id FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (ev_verification, ev_approval),
        (Some(verification), Some(approval))
    );
    let gap: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM j.run_at - a.created_at)::float8 FROM app.job j, app.corporate_access_recovery_approval a \
          WHERE j.dedupe_key = $1 AND a.id = $2 AND j.status = 'queued'",
    )
    .bind(format!("car_execute:{}", request.hyphenated()))
    .bind(approval)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(
        (gap - 86_400.0).abs() < 1.0,
        "run_at = approval.created_at + 24 jam: {gap}"
    );

    let events = w.events(client).await;
    let approved = events
        .iter()
        .find(|e| {
            e["action_name"] == "corporate_access_recovery_approved" && e["outcome"] == "success"
        })
        .expect("E-04 persetujuan");
    assert_eq!(
        approved["actor_account_id"],
        verifier.id.hyphenated().to_string()
    );
    assert_eq!(approved["actor_roles"], json!(["verifier"]));
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[&owner.email, &peer.email, "pancingan", "Penelepon"],
    );
}

// trace: review DBA r2 butir 1 (KEPUTUSAN-931): dua verifikasi `confirmed` pada satu permintaan; persetujuan memakai
// verifikasi yang terikat di proyeksi, bukan yang terbaru
#[tokio::test]
async fn approval_uses_the_bound_verification_when_two_are_confirmed() {
    let w = world().await;
    let client = w.client().await;
    let (owner, peer) = (w.hr(client).await, w.hr(client).await);
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let late_cs = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;
    let (request, pr) = verified_j1(&w, &recorder, &cs, &owner, &peer).await;
    let bound: Uuid = sqlx::query_scalar(
        "SELECT verification_id FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let key: Uuid = sqlx::query_scalar(
        "SELECT data_key_id FROM app.corporate_access_recovery_request WHERE id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    // Verifikasi kedua yang lebih baru (petugas lain), langsung di DB.
    sqlx::query(
        "INSERT INTO app.corporate_access_recovery_verification \
             (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, \
              outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, 'j1', 'confirmed', $7, 'confirm', false, false, $8, now() + interval '1 second')",
    )
    .bind(new_id())
    .bind(request)
    .bind(client)
    .bind(owner.account_id)
    .bind(recorder.id)
    .bind(late_cs.id)
    .bind(pr)
    .bind(key)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.act(&verifier, request, "approve", Some(json!({}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let approvals = w.approvals(request).await;
    assert_eq!(approvals.len(), 1);
    assert_eq!(
        approvals[0].1, bound,
        "persetujuan mengikat verifikasi di proyeksi"
    );
}

// trace: rancangan §3.5, R2.10 butir 1, KEPUTUSAN-905, -918; P32-14 (`[USER]` Q-07 A): J3 ditolak 3120 selama rekan
// masih ada dan jendela belum lewat, 3119 untuk bukan pendaftar, 3118 bila nomor kantor dikoreksi < 30 hari; masing-
// masing tanpa baris dan tercatat E-04 gagal
#[tokio::test]
async fn j3_is_refused_with_peers_for_non_registrants_and_after_an_office_phone_change() {
    let w = world().await;
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;

    let c1 = w.client().await;
    let (owner, _peer) = (w.hr(c1).await, w.hr(c1).await);
    w.make_registrant(c1, &owner).await;
    let request = w.recorded(&recorder, &owner).await;
    w.act(&recorder, request, "claim", None).await;
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3120"), "{}", r.body);
    assert_eq!(w.failures(c1, "peer_confirmation_pending").await, 1);

    let c2 = w.client().await;
    let invited = w.hr(c2).await;
    let request = w.recorded(&recorder, &invited).await;
    w.act(&recorder, request, "claim", None).await;
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3119"), "{}", r.body);
    assert_eq!(w.failures(c2, "not_registrant").await, 1);

    let c3 = w.client().await;
    let registrant = w.hr(c3).await;
    w.make_registrant(c3, &registrant).await;
    sqlx::query(
        "INSERT INTO app.corporate_client_correction (id, corporate_client_id, submission_round, previous_office_phone) \
         VALUES ($1, $2, 2, '0219999999')",
    )
    .bind(new_id())
    .bind(c3)
    .execute(&w.app)
    .await
    .unwrap();
    let request = w.recorded(&recorder, &registrant).await;
    w.act(&recorder, request, "claim", None).await;
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3118"), "{}", r.body);
    assert_eq!(w.failures(c3, "office_phone_recently_changed").await, 1);

    // CR-054 P2 (adendum ADR-028 butir 6): nomor kantor yang diubah Super Admin HR < 30 hari juga ditolak 3118.
    let c4 = w.client().await;
    let registrant4 = w.hr(c4).await;
    w.make_registrant(c4, &registrant4).await;
    sqlx::query(
        "INSERT INTO app.corporate_client_contact_change (id, created_by, corporate_client_id, previous_office_phone) \
         VALUES ($1, $2, $3, '0219999999')",
    )
    .bind(new_id())
    .bind(registrant4.account_id)
    .bind(c4)
    .execute(&w.app)
    .await
    .unwrap();
    let request = w.recorded(&recorder, &registrant4).await;
    w.act(&recorder, request, "claim", None).await;
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3118"), "{}", r.body);
    assert_eq!(w.failures(c4, "office_phone_recently_changed").await, 1);

    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_verification WHERE corporate_client_id = ANY($1)",
    )
    .bind(vec![c1, c2, c3, c4])
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 0, "tanpa baris verifikasi");
}

// trace: rancangan R2.7, R3.2, R2.10 butir 13; KEPUTUSAN-912, -944: persetujuan J3 wajib pembukaan bukti kewenangan
// oleh penyetuju sendiri sesudah verifikasi dan atestasi kecocokan nama; URL bukti hanya untuk J3 `verified`
#[tokio::test]
async fn j3_approval_requires_the_approvers_own_proof_view() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client).await;
    w.make_registrant(client, &owner).await;
    w.authority_proof(client).await;
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let (verifier, other_verifier) = (w.staff(&["verifier"]).await, w.staff(&["verifier"]).await);
    let request = w.recorded(&recorder, &owner).await;
    w.act(&recorder, request, "claim", None).await;

    let early = w.act(&verifier, request, "authority-proof-url", None).await;
    assert_eq!(
        (early.status, code(&early).as_str()),
        (409, "3005"),
        "{}",
        early.body
    );
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let r = w
        .act(
            &verifier,
            request,
            "approve",
            Some(json!({ "registrant_match": true })),
        )
        .await;
    assert_eq!(r.status, 422, "tanpa pembukaan bukti: {}", r.body);
    // Pembukaan oleh Verifikator lain tidak berlaku untuk penyetuju.
    let r = w
        .act(&other_verifier, request, "authority-proof-url", None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .act(
            &verifier,
            request,
            "approve",
            Some(json!({ "registrant_match": true })),
        )
        .await;
    assert_eq!(r.status, 422, "bukti dibuka Verifikator lain: {}", r.body);

    let r = w.act(&verifier, request, "authority-proof-url", None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/authority-proof-url",
    );
    let r = w
        .act(
            &verifier,
            request,
            "approve",
            Some(json!({ "registrant_match": false })),
        )
        .await;
    assert_eq!(r.status, 422, "tanpa atestasi: {}", r.body);
    let r = w
        .act(
            &verifier,
            request,
            "approve",
            Some(json!({ "registrant_match": true })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let approvals = w.approvals(request).await;
    assert_eq!(approvals.len(), 1);
    let viewer: Uuid = sqlx::query_scalar(
        "SELECT viewed_by FROM app.corporate_access_recovery_proof_view WHERE id = $1",
    )
    .bind(approvals[0].2.expect("proof_view terikat"))
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(viewer, verifier.id);
    let events = w.events(client).await;
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[
            &owner.email,
            "Penerima Pancingan",
            "pancingan",
            "X-Amz-Signature",
        ],
    );
}

// trace: rancangan §8 "Backoffice": dua Verifikator menyetujui bersamaan → satu menang, lainnya 3005 tanpa baris
// ganda
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_verifiers_approving_at_once_store_one_approval() {
    let w = world().await;
    let client = w.client().await;
    let (owner, peer) = (w.hr(client).await, w.hr(client).await);
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let (v1, v2) = (w.staff(&["verifier"]).await, w.staff(&["verifier"]).await);
    let (request, _) = verified_j1(&w, &recorder, &cs, &owner, &peer).await;
    let path = format!("{BASE}/{request}/approve");
    let (a, b) = tokio::join!(
        w.call(&v1, "POST", &path, Some(json!({}))),
        w.call(&v2, "POST", &path, Some(json!({})))
    );
    let mut statuses = [(a.status, code(&a)), (b.status, code(&b))];
    statuses.sort();
    assert_eq!(
        statuses,
        [(200, "0000".to_owned()), (409, "3005".to_owned())],
        "{} / {}",
        a.body,
        b.body
    );
    assert_eq!(w.approvals(request).await.len(), 1);
}

// trace: rancangan §3.7, R9, KEPUTUSAN-957: tolak, tutup penyalahgunaan, dan batal oleh petugas; pembatalan saat
// `approved` membatalkan job eksekusi; tolak sesudah `approved` 3005; Layanan Pelanggan tidak menutup atau menyetujui
#[tokio::test]
async fn reject_close_and_cancel_follow_the_status_rules() {
    let w = world().await;
    let client = w.client().await;
    let cs = w.staff(&["customer_service"]).await;
    let cs2 = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;

    let a = w.hr(client).await;
    let ra = w.recorded(&cs, &a).await;
    let r = w
        .act(
            &verifier,
            ra,
            "reject",
            Some(json!({ "reason": "identity_mismatch" })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/reject",
    );
    assert_eq!(w.status(ra).await, "rejected");
    let r = w
        .act(
            &verifier,
            ra,
            "reject",
            Some(json!({ "reason": "bukan_alasan" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let client_b = w.client().await;
    let b = w.hr(client_b).await;
    let rb = w.recorded(&cs, &b).await;
    let r = w.act(&cs, rb, "close-as-abuse", None).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w.act(&verifier, rb, "close-as-abuse", None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/close-as-abuse",
    );
    assert_eq!(w.status(rb).await, "closed_abuse");

    let client_c = w.client().await;
    let (c, peer) = (w.hr(client_c).await, w.hr(client_c).await);
    let (rc, _) = verified_j1(&w, &cs, &cs2, &c, &peer).await;
    let r = w.act(&cs, rc, "approve", Some(json!({}))).await;
    assert_eq!(r.status, 403, "Layanan Pelanggan tidak menyetujui");
    assert_eq!(
        w.act(&verifier, rc, "approve", Some(json!({})))
            .await
            .status,
        200
    );
    let r = w
        .act(&verifier, rc, "reject", Some(json!({ "reason": "other" })))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    let r = w.act(&cs2, rc, "cancel", None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}/cancel",
    );
    assert_eq!(w.status(rc).await, "cancelled");
    let job: String = sqlx::query_scalar("SELECT status FROM app.job WHERE dedupe_key = $1")
        .bind(format!("car_execute:{}", rc.hyphenated()))
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert_eq!(job, "cancelled");
    let r = w.act(&cs2, rc, "cancel", None).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"));
    for client in [client, client_b, client_c] {
        assert_corporate_events_clean(
            &w.events(client).await,
            &["e_04", "e_05"],
            Some(&client.hyphenated().to_string()),
            &[&a.email, &b.email, &c.email, "pancingan"],
        );
    }
}

/// Jawaban atau pembatalan oleh HR lewat member area korporat (autentikasi 10 detik lalu).
async fn hr_post(w: &World, hr: &Hr, path: &str, body: Option<Value>) -> Resp {
    let h = format!(
        "Authorization: Bearer {}",
        token_with_auth_time(
            &w.keys.korporat,
            KORPORAT_ISS,
            KORPORAT_AUD,
            &hr.subject,
            Some(SystemClock.now().unix_timestamp() - 10),
        )
    );
    match body {
        None => common::request(w.addr, "POST", path, &[&h]).await,
        Some(b) => common::request_json(w.addr, "POST", path, &[&h], &b).await,
    }
}

/// Seluruh antrean untuk `query` (tanpa `limit`/`cursor`), mengikuti cursor sampai habis; setiap halaman diperiksa
/// envelope-nya terhadap OpenAPI.
async fn queue_all(w: &World, who: &Staff, query: &str, limit: u32) -> Vec<Value> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let sep = if query.is_empty() { "" } else { "&" };
        let mut path = format!("{BASE}?{query}{sep}limit={limit}");
        if let Some(c) = &cursor {
            path.push_str(&format!("&cursor={c}"));
        }
        let r = w.call(who, "GET", &path, None).await;
        common::assert_envelope("GET", BASE, &r);
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let j = r.json();
        out.extend(j["data"]["items"].as_array().unwrap().iter().cloned());
        if j["data"]["has_more"] != true {
            break;
        }
        cursor = Some(j["data"]["next_cursor"].as_str().unwrap().to_owned());
    }
    out
}

fn ids_in(items: &[Value], mine: &[Uuid]) -> Vec<String> {
    let mine: Vec<String> = mine.iter().map(|u| u.hyphenated().to_string()).collect();
    items
        .iter()
        .filter_map(|i| i["request_id"].as_str())
        .filter(|id| mine.iter().any(|m| m == id))
        .map(str::to_owned)
        .collect()
}

// trace: TD-251, rancangan A32-T15 K-10 dan P6a, R2.2/F15 (tanda "perlu diselidiki"), ADR-032 7.3 (pembatalan
// menandai akun), KEPUTUSAN-954, -964, -1044: `investigate=true` hanya mengembalikan permintaan yang kode alasan
// terakhirnya penolakan rekan, pembatalan rekan, atau pembatalan pemilik (token/sesi); dapat digabung dengan status;
// urutan dan cursor sama; nilai selain true/false = 422; tanpa isian pemohon
#[tokio::test]
async fn investigate_filter_returns_only_requests_whose_last_reason_marks_them_for_investigation() {
    let w = world().await;
    let cs = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;
    // Satu perusahaan per permintaan (batas permintaan terbuka per perusahaan), pemilik dan rekan di perusahaan itu.
    let mut owners = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..7 {
        let client = w.client().await;
        let (owner, peer) = (w.hr(client).await, w.hr(client).await);
        let id = w.recorded(&cs, &owner).await;
        owners.push((owner, peer));
        ids.push(id);
    }
    let [
        peer_rejected,
        owner_session,
        peer_cancelled,
        owner_token,
        staff_cancelled,
        verifier_rejected,
        open,
    ] = <[Uuid; 7]>::try_from(ids.clone()).unwrap();
    let r = hr_post(
        &w,
        &owners[0].1,
        &format!("/v1/corporate/access-recovery-requests/{peer_rejected}/peer-responses"),
        Some(json!({ "response": "reject" })),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = hr_post(
        &w,
        &owners[1].0,
        &format!("/v1/corporate/access-recovery-requests/{owner_session}/cancel"),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = hr_post(
        &w,
        &owners[2].1,
        &format!("/v1/corporate/access-recovery-requests/{peer_cancelled}/cancel"),
        None,
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let token = {
        let mut tx = w.app.begin().await.unwrap();
        let now = SystemClock.now();
        let t = issue_cancel_token(&mut tx, owner_token, now, now + time::Duration::days(7))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        t.expose().to_owned()
    };
    let r = common::request_json(
        w.addr,
        "POST",
        "/v1/public/corporate-access-recovery-cancellations",
        &[],
        &json!({ "token": token }),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.act(&cs, staff_cancelled, "cancel", None).await.status,
        200
    );
    let r = w
        .act(
            &verifier,
            verifier_rejected,
            "reject",
            Some(json!({ "reason": "identity_mismatch" })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    for (id, reason) in [
        (peer_rejected, Some("peer_rejected")),
        (owner_session, Some("owner_session")),
        (peer_cancelled, Some("peer_cancelled")),
        (owner_token, Some("owner_token")),
        (staff_cancelled, Some("staff_cancelled")),
        (verifier_rejected, Some("identity_mismatch")),
        (open, None),
    ] {
        assert_eq!(last_reason(&w, id).await.as_deref(), reason, "{id}");
    }
    let s = |u: &[Uuid]| -> Vec<String> { u.iter().map(|x| x.hyphenated().to_string()).collect() };

    // Positif: tepat empat permintaan bertanda selidiki milik test ini, urut (updated_at, request_id) naik.
    let all = queue_all(&w, &verifier, "investigate=true", 100).await;
    let mut expected = s(&[peer_rejected, owner_session, peer_cancelled, owner_token]);
    let got = ids_in(&all, &ids);
    let mut sorted = got.clone();
    sorted.sort();
    expected.sort();
    assert_eq!(sorted, expected);
    // NEGATIF: tidak satu pun butir (dari test mana pun) membawa kode alasan di luar himpunan K-10.
    for i in &all {
        let code = i["last_reason_code"].as_str().unwrap_or("<null>");
        assert!(
            [
                "peer_rejected",
                "peer_cancelled",
                "owner_token",
                "owner_session"
            ]
            .contains(&code),
            "{code}"
        );
    }
    // Urutan dan cursor sama: halaman berisi satu butir menghasilkan urutan identik tanpa duplikat.
    let paged = queue_all(&w, &cs, "investigate=true", 1).await;
    let paged_ids: Vec<&str> = paged
        .iter()
        .filter_map(|i| i["request_id"].as_str())
        .collect();
    let all_ids: Vec<&str> = all
        .iter()
        .filter_map(|i| i["request_id"].as_str())
        .collect();
    assert_eq!(paged_ids, all_ids);
    let mut keys: Vec<(String, String)> = all
        .iter()
        .map(|i| {
            (
                i["updated_at"].as_str().unwrap().to_owned(),
                i["request_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let before = keys.clone();
    keys.sort();
    assert_eq!(keys, before, "urut (updated_at, request_id) naik");

    // Digabung status: dibatalkan + selidiki = tiga pembatalan; ditolak + selidiki = penolakan rekan saja.
    let mut c = ids_in(
        &queue_all(&w, &cs, "investigate=true&status=cancelled", 100).await,
        &ids,
    );
    c.sort();
    let mut e = s(&[owner_session, peer_cancelled, owner_token]);
    e.sort();
    assert_eq!(c, e);
    assert_eq!(
        ids_in(
            &queue_all(&w, &cs, "status=rejected&investigate=true", 100).await,
            &ids
        ),
        s(&[peer_rejected])
    );
    // investigate=false sama dengan tanpa saringan.
    let mut f = ids_in(&queue_all(&w, &cs, "investigate=false", 100).await, &ids);
    let mut n = ids_in(&queue_all(&w, &cs, "", 100).await, &ids);
    f.sort();
    n.sort();
    let mut every = s(&ids);
    every.sort();
    assert_eq!(f, every);
    assert_eq!(n, every);

    // NEGATIF: nilai selain true/false, berulang, atau kosong → 422 tanpa data.
    for q in [
        "investigate=1",
        "investigate=yes",
        "investigate=TRUE",
        "investigate=",
        "investigate=true&investigate=false",
    ] {
        let r = w.call(&cs, "GET", &format!("{BASE}?{q}"), None).await;
        common::assert_envelope("GET", BASE, &r);
        assert_eq!(r.status, 422, "{q}: {}", r.body);
    }
    // NEGATIF: saringan tidak membocorkan isian pemohon atau email lengkap.
    let r = w
        .call(
            &verifier,
            "GET",
            &format!("{BASE}?investigate=true&limit=100"),
            None,
        )
        .await;
    assert!(!r.body.contains("pancingan"));
    for (owner, _) in &owners {
        assert!(!r.body.contains(&owner.email));
    }
}

fn endpoints(id: Uuid) -> Vec<(&'static str, String, Option<Value>)> {
    vec![
        ("GET", BASE.to_owned(), None),
        // TD-251 (KEPUTUSAN-1044): saringan selidiki tidak mengubah kebijakan peran antrean.
        (
            "GET",
            format!("{BASE}?investigate=true&status=cancelled"),
            None,
        ),
        (
            "POST",
            BASE.to_owned(),
            Some(
                json!({ "email": "x@example.com", "requester_name": "X", "reason_code": "other", "channel": "staff_email" }),
            ),
        ),
        ("GET", format!("{BASE}/{id}"), None),
        ("POST", format!("{BASE}/{id}/claim"), None),
        (
            "POST",
            format!("{BASE}/{id}/verifications"),
            Some(json!({ "route": "j1", "outcome": "failed", "peer_response_id": id.to_string() })),
        ),
        ("POST", format!("{BASE}/{id}/authority-proof-url"), None),
        ("POST", format!("{BASE}/{id}/approve"), Some(json!({}))),
        (
            "POST",
            format!("{BASE}/{id}/reject"),
            Some(json!({ "reason": "other" })),
        ),
        ("POST", format!("{BASE}/{id}/close-as-abuse"), None),
        ("POST", format!("{BASE}/{id}/cancel"), None),
    ]
}

// trace: rancangan §8 "Lima skenario penolakan per endpoint", KU-03, KU-10: tanpa token / realm korporat → 401;
// sub-peran lain → 403; ID acak → 404; tanpa efek
#[tokio::test]
async fn backoffice_recovery_routes_refuse_other_realms_roles_and_unknown_ids() {
    let w = world().await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    let hr_token = token_with_auth_time(
        &w.keys.korporat,
        KORPORAT_ISS,
        KORPORAT_AUD,
        &hr.subject,
        Some(SystemClock.now().unix_timestamp() - 10),
    );
    let id = new_id();
    for (m, path, body) in endpoints(id) {
        for tok in [None, Some(hr_token.as_str())] {
            let h: Vec<String> = tok
                .map(|t| vec![format!("Authorization: Bearer {t}")])
                .unwrap_or_default();
            let refs: Vec<&str> = h.iter().map(String::as_str).collect();
            let r = match &body {
                None => common::request(w.addr, m, &path, &refs).await,
                Some(b) => common::request_json(w.addr, m, &path, &refs, b).await,
            };
            assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "{m} {path}");
        }
    }
    for role in [
        "super_admin",
        "auditor",
        "finance",
        "content",
        "privacy_officer",
    ] {
        let s = w.staff(&[role]).await;
        for (m, path, body) in endpoints(id) {
            let r = w.call(&s, m, &path, body).await;
            assert_eq!(r.status, 403, "{role} {m} {path}: {}", r.body);
        }
    }
    let cs = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;
    // Review keamanan 73186d5 (catatan): pembagian sub-peran diuji di tingkat HTTP. Layanan Pelanggan tidak membuka
    // bukti, menyetujui, menolak, atau menutup; Verifikator tidak mencatat, mengambil, atau memverifikasi.
    for (m, path, body) in endpoints(id) {
        let verifier_only = ["authority-proof-url", "approve", "reject", "close-as-abuse"]
            .iter()
            .any(|s| path.ends_with(s));
        let cs_only = (m == "POST" && path == BASE)
            || path.ends_with("claim")
            || path.ends_with("verifications");
        if verifier_only {
            let r = w.call(&cs, m, &path, body.clone()).await;
            assert_eq!(r.status, 403, "Layanan Pelanggan {m} {path}: {}", r.body);
        }
        if cs_only {
            let r = w.call(&verifier, m, &path, body.clone()).await;
            assert_eq!(r.status, 403, "Verifikator {m} {path}: {}", r.body);
        }
    }
    for (m, path, body) in endpoints(id)
        .into_iter()
        .filter(|(_, p, _)| p.starts_with(&format!("{BASE}/")))
    {
        let who = if path.ends_with("claim") || path.ends_with("verifications") {
            &cs
        } else {
            &verifier
        };
        let r = w.call(who, m, &path, body).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (404, "3001"),
            "{m} {path}: {}",
            r.body
        );
    }
    let r = w
        .call(&verifier, "GET", &format!("{BASE}/bukan-uuid"), None)
        .await;
    assert_eq!(r.status, 404);
    common::assert_envelope("GET", ID_PATH, &r);
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-access-recovery-requests/{request_id}",
    );
}

// trace: coding-standards §7.3 butir 1-3 (review kode 73186d5 N2): token kedaluwarsa, audience/issuer salah,
// algoritma di luar daftar izin, kunci tak dikenal → 401 2001; akun nonaktif dengan token berlaku → 401 2004; sesi
// dicabut → 401 2001; semuanya untuk 10 endpoint backoffice pemulihan, tanpa efek
#[tokio::test]
async fn backoffice_recovery_routes_refuse_invalid_tokens_inactive_accounts_and_revoked_sessions() {
    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let w = world().await;
    let verifier = w.staff(&["verifier", "customer_service"]).await;
    let subject: String = sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
        .bind(verifier.id)
        .fetch_one(&w.app)
        .await
        .unwrap();
    let now = SystemClock.now().unix_timestamp();
    let claims = |iss: &str, aud: &str, iat: i64, exp: i64, sid: &str| {
        json!({
            "iss": iss, "aud": aud, "sub": subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-backoffice-bff", "iat": iat, "exp": exp,
        })
    };
    let alg_none = format!(
        "{}.{}.",
        URL_SAFE_NO_PAD.encode(br#"{"alg":"none","kid":"kid-admin","typ":"JWT"}"#),
        URL_SAFE_NO_PAD.encode(
            claims(ADMIN_ISS, ADMIN_AUD, now - 5, now + 300, "sesi-uji")
                .to_string()
                .as_bytes()
        )
    );
    let invalid = [
        (
            "expired",
            w.keys
                .admin
                .sign(&claims(
                    ADMIN_ISS,
                    ADMIN_AUD,
                    now - 900,
                    now - 600,
                    "sesi-uji",
                ))
                .unwrap(),
        ),
        (
            "wrong_audience",
            w.keys
                .admin
                .sign(&claims(
                    ADMIN_ISS,
                    KORPORAT_AUD,
                    now - 5,
                    now + 300,
                    "sesi-uji",
                ))
                .unwrap(),
        ),
        (
            "wrong_issuer",
            w.keys
                .admin
                .sign(&claims(
                    "https://auth.ruang-sehat.invalid/realms/lain",
                    ADMIN_AUD,
                    now - 5,
                    now + 300,
                    "sesi-uji",
                ))
                .unwrap(),
        ),
        ("alg_none", alg_none),
        (
            "unknown_key",
            w.keys
                .korporat
                .sign(&claims(
                    ADMIN_ISS,
                    ADMIN_AUD,
                    now - 5,
                    now + 300,
                    "sesi-uji",
                ))
                .unwrap(),
        ),
    ];
    let id = new_id();
    let send = |tok: String, m: &'static str, path: String, body: Option<Value>| {
        let addr = w.addr;
        async move {
            let h = format!("Authorization: Bearer {tok}");
            match body {
                None => common::request(addr, m, &path, &[&h]).await,
                Some(b) => common::request_json(addr, m, &path, &[&h], &b).await,
            }
        }
    };
    for (m, path, body) in endpoints(id) {
        for (why, tok) in &invalid {
            let r = send(tok.clone(), m, path.clone(), body.clone()).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (401, "2001"),
                "{why} {m} {path}: {}",
                r.body
            );
        }
    }
    // Sesi dicabut: token sah dengan `sid` yang tercatat dicabut (PostgreSQL sumber kebenaran, Valkey uji mati).
    let sid = format!("sesi-dicabut-{}", random_hex(6));
    sqlx::query(
        "INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) \
         VALUES ($1, $2, $3, 'logout', now() + interval '1 hour')",
    )
    .bind(new_id())
    .bind(verifier.id)
    .bind(&sid)
    .execute(&w.app)
    .await
    .unwrap();
    let revoked = w
        .keys
        .admin
        .sign(&claims(ADMIN_ISS, ADMIN_AUD, now - 5, now + 300, &sid))
        .unwrap();
    for (m, path, body) in endpoints(id) {
        let r = send(revoked.clone(), m, path.clone(), body.clone()).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2001"),
            "sesi dicabut {m} {path}: {}",
            r.body
        );
    }
    // Akun nonaktif dengan token masih berlaku.
    let inactive = w.staff(&["verifier", "customer_service"]).await;
    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
    )
    .bind(inactive.id)
    .execute(&w.app)
    .await
    .unwrap();
    for (m, path, body) in endpoints(id) {
        let r = w.call(&inactive, m, &path, body).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2004"),
            "nonaktif {m} {path}: {}",
            r.body
        );
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_request WHERE created_by IN ($1, $2)",
    )
    .bind(verifier.id)
    .bind(inactive.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 0, "tanpa efek");
}

// trace: KEPUTUSAN-936, -953; rancangan R2.11 F16: pencatatan oleh petugas tidak berbagi anggaran formulir publik
#[tokio::test]
async fn staff_intake_does_not_share_the_public_form_budget() {
    let w = world_with(true, 1).await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    let body =
        json!({ "email": "siapa@example.com", "requester_name": "Publik", "reason_code": "other" });
    let first = common::request_json(
        w.addr,
        "POST",
        "/v1/public/corporate-access-recovery-requests",
        &[],
        &body,
    )
    .await;
    assert_eq!(first.status, 202, "{}", first.body);
    let second = common::request_json(
        w.addr,
        "POST",
        "/v1/public/corporate-access-recovery-requests",
        &[],
        &body,
    )
    .await;
    assert_eq!(second.status, 429, "anggaran publik habis");
    let cs = w.staff(&["customer_service"]).await;
    let r = w.record(&cs, &hr.email).await;
    assert_eq!(r.status, 202, "{}", r.body);
    assert!(w.request_of(&hr).await.is_some());
}

// trace: rancangan §8 "Rekan" (keanggotaan dicabut di antara baca dan tulis), KEPUTUSAN-951: saksi J1 yang
// keanggotaannya dicabut sesudah mengonfirmasi tidak dapat menjadi dasar verifikasi (3117)
#[tokio::test]
async fn witness_who_lost_membership_cannot_ground_a_j1_verification() {
    let w = world().await;
    let client = w.client().await;
    let (owner, peer) = (w.hr(client).await, w.hr(client).await);
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let request = w.recorded(&recorder, &owner).await;
    w.act(&recorder, request, "claim", None).await;
    let pr = w.confirm(&peer, request).await;
    sqlx::query(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji dicabut' WHERE account_id = $1",
    )
    .bind(peer.account_id)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .act(&cs, request, "verifications", Some(World::j1(pr)))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    assert_eq!(w.status(request).await, "awaiting_verification");
}

/// Pemilik skema (penyuntikan galat audit).
async fn owner_pool() -> PgPool {
    pool("RS_TEST_DB_OWNER_URL").await
}

/// Trigger sementara di `audit_outbox` yang menolak HANYA event aksi `action` atas objek `object_id` (pola
/// `support_complaints.rs::staff_open_fails_closed_when_the_audit_write_fails`); dilepas lewat [`unblock_outbox`].
async fn block_outbox(owner: &PgPool, object_id: Uuid, action: &str) -> String {
    let suffix = object_id.simple().to_string();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION app.fn_uji_tolak_outbox_{suffix}() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN \
           IF NEW.payload ->> 'object_id' = '{object_id}' AND NEW.payload ->> 'action_name' = '{action}' THEN \
             RAISE EXCEPTION 'uji: outbox ditolak'; END IF; RETURN NEW; END $f$"
    )))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER tg_uji_tolak_outbox_{suffix} BEFORE INSERT ON app.audit_outbox FOR EACH ROW \
         EXECUTE FUNCTION app.fn_uji_tolak_outbox_{suffix}()"
    )))
    .execute(owner)
    .await
    .unwrap();
    suffix
}

async fn unblock_outbox(owner: &PgPool, suffix: &str) {
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP TRIGGER tg_uji_tolak_outbox_{suffix} ON app.audit_outbox"
    )))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP FUNCTION app.fn_uji_tolak_outbox_{suffix}()"
    )))
    .execute(owner)
    .await
    .unwrap();
}

async fn proof_views(w: &World, request: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_proof_view WHERE request_id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Permintaan J3 sampai `verified` dengan bukti kewenangan aktif: (permintaan, perusahaan, berkas bukti, Verifikator).
async fn verified_j3(w: &World) -> (Uuid, Uuid, Uuid, Staff) {
    let client = w.client().await;
    let owner = w.hr(client).await;
    w.make_registrant(client, &owner).await;
    let file = w.authority_proof(client).await;
    let recorder = w.staff(&["customer_service"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let request = w.recorded(&recorder, &owner).await;
    assert_eq!(w.act(&recorder, request, "claim", None).await.status, 200);
    let r = w
        .act(&cs, request, "verifications", Some(World::j3()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    (request, client, file, w.staff(&["verifier"]).await)
}

// trace: rancangan R3.2, KEPUTUSAN-912, -944 (review kode 73186d5 N3): dokumen bukti dihapus lunak di antara baca
// dan kunci → 404 tanpa baris proof_view; tulis E-05 gagal → tanpa URL dan tanpa baris
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn proof_url_is_atomic_with_the_document_lock_and_the_e05_write() {
    let w = world().await;
    let owner = owner_pool().await;

    // (1) Hapus lunak yang belum di-commit saat endpoint membaca dokumen: kunci FOR SHARE di kait menunggu, lalu
    // mengevaluasi ulang `deleted_at IS NULL` atas versi terbaru dan menolak.
    let (request, client, _file, verifier) = verified_j3(&w).await;
    let mut tx = w.app.begin().await.unwrap();
    sqlx::query(
        "UPDATE app.corporate_client_document SET deleted_at = now(), delete_reason = 'uji' \
          WHERE corporate_client_id = $1 AND document_kind = 'authority_proof'",
    )
    .bind(client)
    .execute(&mut *tx)
    .await
    .unwrap();
    let xid: String = sqlx::query_scalar("SELECT pg_current_xact_id()::text")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let (addr, token) = (w.addr, verifier.token.clone());
    let path = format!("{BASE}/{request}/authority-proof-url");
    let call = tokio::spawn(async move {
        let h = format!("Authorization: Bearer {token}");
        common::request(addr, "POST", &path, &[&h]).await
    });
    // Tunggu sampai kait benar-benar menunggu kunci baris dokumen.
    let mut waited = false;
    for _ in 0..100 {
        // Kait menunggu transaksi penghapus (kunci transactionid tidak diberikan).
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks \
              WHERE locktype = 'transactionid' AND NOT granted AND transactionid::text = $1",
        )
        .bind(&xid)
        .fetch_one(&owner)
        .await
        .unwrap();
        if n > 0 {
            waited = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    tx.commit().await.unwrap();
    let r = call.await.unwrap();
    assert!(waited, "kait tidak pernah menunggu kunci dokumen");
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(proof_views(&w, request).await, 0);

    // (2) Tulis E-05 berkas gagal: tanpa URL, tanpa baris proof_view; kontrol positif sesudah dilepas.
    let (request, _client, file, verifier) = verified_j3(&w).await;
    let suffix = block_outbox(&owner, file, "stored_file_opened").await;
    let r = w.act(&verifier, request, "authority-proof-url", None).await;
    let blocked = (r.status, r.body.clone());
    unblock_outbox(&owner, &suffix).await;
    assert!(
        blocked.0 == 500 || blocked.0 == 503,
        "{}: {}",
        blocked.0,
        blocked.1
    );
    assert!(
        !blocked.1.contains("X-Amz") && !blocked.1.contains("\"url\""),
        "{}",
        blocked.1
    );
    assert_eq!(proof_views(&w, request).await, 0);
    let r = w.act(&verifier, request, "authority-proof-url", None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(proof_views(&w, request).await, 1);
}

// trace: rancangan R2.11 F17, KEPUTUSAN-941 (review kode 73186d5 N3): detail tidak membuka isian pemohon bila E-05
// pembukaan gagal ditulis
#[tokio::test]
async fn detail_returns_no_requester_input_when_the_e05_write_fails() {
    let w = world().await;
    let owner = owner_pool().await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    let cs = w.staff(&["customer_service"]).await;
    let request = w.recorded(&cs, &hr).await;
    let suffix = block_outbox(&owner, request, "corporate_access_recovery_detail_opened").await;
    let r = w.call(&cs, "GET", &format!("{BASE}/{request}"), None).await;
    let blocked = (r.status, r.body.clone());
    unblock_outbox(&owner, &suffix).await;
    assert!(
        blocked.0 == 500 || blocked.0 == 503,
        "{}: {}",
        blocked.0,
        blocked.1
    );
    assert!(
        !blocked.1.contains("pancingan") && !blocked.1.contains("Penelepon"),
        "isian tidak boleh keluar: {}",
        blocked.1
    );
    let r = w.call(&cs, "GET", &format!("{BASE}/{request}"), None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("Penelepon"), "kontrol positif");
}

// ---------------------------------------------------------------------------------------------------------------
// Worker pemulihan (A32-T13b bagian 3e; rancangan §4, §8 "Status dan worker", R2.8, R2.10 butir 8-9, R3.1).
// Semua test worker memakai satu kunci (baris flag tunggal dan batas harian bersifat global di database), dan fixture
// eksekusi memundurkan `approval.created_at` / `enabled_at` sebagai pemilik skema di satu transaksi.
// ---------------------------------------------------------------------------------------------------------------

static WORKER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn worker_settings(enabled: bool) -> RecoveryWorkerSettings {
    RecoveryWorkerSettings::new(enabled, RecoveryTimings::MINIMUM)
}

async fn owner_exec(owner: &PgPool, sql: &[&str]) {
    let mut tx = owner.begin().await.unwrap();
    for s in sql {
        sqlx::query(sqlx::AssertSqlSafe(s.to_string()))
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
}

/// Mengosongkan jendela batas harian (global di database): event `executed` 24 jam terakhir dari test lain dimundurkan
/// 25 jam lewat pemilik skema, supaya urutan test tidak memengaruhi hasil.
async fn clear_daily_window(owner: &PgPool) {
    owner_exec(
        owner,
        &[
            "ALTER TABLE app.corporate_access_recovery_request_status_event DISABLE TRIGGER tg_car_status_event_reject_ud",
            "UPDATE app.corporate_access_recovery_request_status_event SET created_at = created_at - interval '25 hours' \
              WHERE to_status = 'executed' AND created_at > now() - interval '24 hours'",
            "ALTER TABLE app.corporate_access_recovery_request_status_event ENABLE TRIGGER tg_car_status_event_reject_ud",
        ],
    )
    .await;
}

/// Memundurkan persetujuan `request` sebanyak `hours` jam (jam server) lewat pemilik skema.
async fn backdate_approval(owner: &PgPool, request: Uuid, hours: i32) {
    let update = format!(
        "UPDATE app.corporate_access_recovery_approval SET created_at = now() - interval '{hours} hours' WHERE request_id = '{request}'"
    );
    owner_exec(
        owner,
        &[
            "ALTER TABLE app.corporate_access_recovery_approval DISABLE TRIGGER tg_car_approval_reject_ud",
            &update,
            "ALTER TABLE app.corporate_access_recovery_approval ENABLE TRIGGER tg_car_approval_reject_ud",
        ],
    )
    .await;
}

/// Flag hidup dengan `enabled_at` mundur `hours` jam (fixture pemilik; trigger jam server dinonaktifkan sesaat).
async fn flag_on_since(w: &World, owner: &PgPool, hours: i32) {
    record_recovery_flag_state(&w.app, true).await.unwrap();
    let update = format!(
        "UPDATE app.corporate_access_recovery_flag_state SET enabled_at = now() - interval '{hours} hours' WHERE singleton"
    );
    owner_exec(
        owner,
        &[
            "ALTER TABLE app.corporate_access_recovery_flag_state DISABLE TRIGGER tg_car_flag_state_server_time",
            &update,
            "ALTER TABLE app.corporate_access_recovery_flag_state ENABLE TRIGGER tg_car_flag_state_server_time",
        ],
    )
    .await;
}

/// Job eksekusi permintaan: (status, run_at - now() dalam detik).
async fn execute_job(w: &World, request: Uuid) -> (String, f64) {
    sqlx::query_as(
        "SELECT status, extract(epoch FROM run_at - now())::float8 FROM app.job WHERE dedupe_key = $1 \
          ORDER BY created_at DESC LIMIT 1",
    )
    .bind(format!("car_execute:{}", request.hyphenated()))
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Jumlah percobaan job eksekusi terbaru permintaan.
async fn execute_attempts(w: &World, request: Uuid) -> i16 {
    sqlx::query_scalar(
        "SELECT attempt_count FROM app.job WHERE dedupe_key = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(format!("car_execute:{}", request.hyphenated()))
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Mengantrekan ulang job eksekusi terbaru permintaan (apa pun statusnya) dan membuatnya jatuh tempo: mensimulasikan job
/// yang tertinggal sesudah permintaannya final (job ganda, sewa lama, atau pengantrean ulang manual).
async fn requeue(w: &World, request: Uuid) {
    sqlx::query(
        "UPDATE app.job SET status = 'queued', run_at = now() - interval '1 second', locked_by = NULL, \
                locked_until = NULL, finished_at = NULL           WHERE id = (SELECT id FROM app.job WHERE dedupe_key = $1 ORDER BY created_at DESC LIMIT 1)",
    )
    .bind(format!("car_execute:{}", request.hyphenated()))
    .execute(&w.app)
    .await
    .unwrap();
}

/// Jumlah job `idp_reset_wa_factor` untuk niat akun `account`.
async fn wa_reset_jobs(w: &World, account: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.job WHERE job_type = 'idp_reset_wa_factor' AND payload ->> 'intent_id' IN \
            (SELECT id::text FROM app.idp_provisioning_intent WHERE account_id = $1)",
    )
    .bind(account)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// `application_name` koneksi worker yang berebut di batas harian (penanda di `pg_stat_activity`).
const RACER_APP: &str = "car_recovery_racer";

/// Pool `rs_api` khusus worker yang berebut, ditandai [`RACER_APP`].
async fn racer_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat scripts/db-ephemeral.sh")
        });
    let options: sqlx::postgres::PgConnectOptions = url.expose().parse().unwrap();
    PgPoolOptions::new()
        .max_connections(8)
        .connect_with(options.application_name(RACER_APP))
        .await
        .unwrap()
}

/// Jumlah event `executed` 24 jam terakhir (jendela batas harian, jam server).
async fn executed_last_day(w: &World) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_request_status_event \
          WHERE to_status = 'executed' AND created_at > now() - interval '24 hours'",
    )
    .fetch_one(&w.app)
    .await
    .unwrap()
}

async fn make_due(w: &World, request: Uuid) {
    sqlx::query("UPDATE app.job SET run_at = now() - interval '1 second' WHERE dedupe_key = $1 AND status = 'queued'")
        .bind(format!("car_execute:{}", request.hyphenated()))
        .execute(&w.app)
        .await
        .unwrap();
}

async fn wa_reset_intents(w: &World, account: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.idp_provisioning_intent WHERE account_id = $1 AND operation = 'reset_wa_factor' \
            AND purpose = 'hr_access_recovery' AND idp_realm = 'korporat'",
    )
    .bind(account)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Permintaan J1 `approved` di perusahaan baru dengan email pemilik `request_created` dan `request_approved` tercatat
/// terkirim (prasyarat eksekusi KEPUTUSAN-1025, A32-T14 B8a): (permintaan, perusahaan, pemilik, rekan).
async fn approved_j1(w: &World) -> (Uuid, Uuid, Hr, Hr) {
    let out = approved_j1_unnotified(w).await;
    mark_owner_notices(
        w,
        out.0,
        out.2.account_id,
        &["request_created", "request_approved"],
    )
    .await;
    out
}

/// Baris pengiriman pemberitahuan `kinds` untuk `recipient` yang sudah terkirim (fixture; handler mengisinya sesudah
/// SES menerima email).
async fn mark_owner_notices(w: &World, request: Uuid, recipient: Uuid, kinds: &[&str]) {
    for kind in kinds {
        sqlx::query(
            "INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id, sent_at) \
             VALUES ($1, $2, $3, $4, now())",
        )
        .bind(new_id())
        .bind(request)
        .bind(*kind)
        .bind(recipient)
        .execute(&w.app)
        .await
        .unwrap();
    }
}

/// Seperti [`approved_j1`] tanpa email pemilik tercatat terkirim.
async fn approved_j1_unnotified(w: &World) -> (Uuid, Uuid, Hr, Hr) {
    let client = w.client().await;
    let (owner, peer) = (w.hr(client).await, w.hr(client).await);
    let cs1 = w.staff(&["customer_service"]).await;
    let cs2 = w.staff(&["customer_service"]).await;
    let verifier = w.staff(&["verifier"]).await;
    let (request, _) = verified_j1(w, &cs1, &cs2, &owner, &peer).await;
    let r = w.act(&verifier, request, "approve", Some(json!({}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    (request, client, owner, peer)
}

async fn last_reason(w: &World, request: Uuid) -> Option<String> {
    sqlx::query_scalar(
        "SELECT reason_code FROM app.corporate_access_recovery_request_status_event WHERE request_id = $1 \
          ORDER BY version DESC LIMIT 1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

// trace: rancangan §4.3, §8 "Status dan worker", R3.1 (a)(b)(c), R2.8, KEPUTUSAN-908, -942, -968 (NEGATIF dan
// positif berurutan, satu kunci worker): eksekusi tidak terjadi sebelum masa tunggu (ditunda dari jam server, bukan
// galat), flag mati = ditunda tanpa efek, nilai flag tidak terbaca = ditunda, flag dinyalakan ulang = menunggu masa
// tunggu penuh sejak penyalaan, lalu dieksekusi dengan niat reset faktor WhatsApp, pemberitahuan, dan E-04 di
// transaksi yang sama
#[tokio::test]
async fn worker_executes_only_after_the_server_clock_waiting_period_and_flag_rules() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    let clock = SystemClock;
    flag_on_since(&w, &owner_db, 48).await;
    let (request, client, owner, peer) = approved_j1(&w).await;

    // Job belum jatuh tempo: tidak diambil (status dan jumlah percobaan tetap; review kode 07774a0 butir 3).
    let attempts = execute_attempts(&w, request).await;
    recovery_round(&w.app, &clock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(execute_job(&w, request).await.0, "queued");
    assert_eq!(execute_attempts(&w, request).await, attempts);
    // Dipaksa jatuh tempo sebelum 24 jam: ditunda ke approval.created_at + 24 jam + jeda (jam server), tanpa transisi.
    make_due(&w, request).await;
    recovery_round(&w.app, &clock, &worker_settings(true))
        .await
        .unwrap();
    let (status, wait) = execute_job(&w, request).await;
    assert_eq!(status, "queued");
    assert!(
        (86_400.0..86_400.0 + 120.0).contains(&wait),
        "run_at dari jam server: {wait}"
    );
    assert_eq!(w.status(request).await, "approved");

    // Flag mati di proses ini: ditunda tanpa efek walau masa tunggu lewat (R3.1).
    backdate_approval(&owner_db, request, 25).await;
    make_due(&w, request).await;
    recovery_round(&w.app, &clock, &worker_settings(false))
        .await
        .unwrap();
    let (status, wait) = execute_job(&w, request).await;
    assert_eq!(
        (status.as_str(), w.status(request).await.as_str()),
        ("queued", "approved")
    );
    assert!(wait > 3_000.0, "ditunda sekitar satu jam: {wait}");

    // Nilai flag tidak terbaca (baris mati, enabled_at NULL) sementara proses menganggap hidup: gagal-tertutup.
    record_recovery_flag_state(&w.app, false).await.unwrap();
    make_due(&w, request).await;
    recovery_round(&w.app, &clock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(w.status(request).await, "approved");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);

    // Flag dinyalakan ulang sekarang: persetujuan 25 jam lalu tetap menunggu 24 jam sejak penyalaan (R3.1 (b)).
    let enabled_at = record_recovery_flag_state(&w.app, true).await.unwrap();
    assert!(enabled_at.is_some(), "enabled_at diisi jam server");
    make_due(&w, request).await;
    recovery_round(&w.app, &clock, &worker_settings(true))
        .await
        .unwrap();
    let (status, wait) = execute_job(&w, request).await;
    assert_eq!(
        (status.as_str(), w.status(request).await.as_str()),
        ("queued", "approved")
    );
    assert!(
        (86_000.0..86_400.0 + 120.0).contains(&wait),
        "24 jam sejak penyalaan: {wait}"
    );
    // rs_app tidak dapat memundurkan enabled_at: trigger jam server mempertahankannya (KEPUTUSAN-968).
    sqlx::query(
        "UPDATE app.corporate_access_recovery_flag_state SET enabled = true WHERE singleton",
    )
    .execute(&w.app)
    .await
    .unwrap();
    let kept: Option<time::OffsetDateTime> = sqlx::query_scalar(
        "SELECT enabled_at FROM app.corporate_access_recovery_flag_state WHERE singleton",
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(kept, enabled_at);
    // Nilai pemanggil diabaikan: memundurkan enabled_at tidak berpengaruh.
    sqlx::query(
        "UPDATE app.corporate_access_recovery_flag_state SET enabled_at = now() - interval '9 days' WHERE singleton",
    )
    .execute(&w.app)
    .await
    .unwrap();
    let kept: Option<time::OffsetDateTime> = sqlx::query_scalar(
        "SELECT enabled_at FROM app.corporate_access_recovery_flag_state WHERE singleton",
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(kept, enabled_at);

    // Masa tunggu sejak penyalaan lewat: dieksekusi.
    flag_on_since(&w, &owner_db, 25).await;
    clear_daily_window(&owner_db).await;
    make_due(&w, request).await;
    let r = recovery_round(&w.app, &clock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(r.execute.succeeded, 1, "{r:?}");
    assert_eq!(w.status(request).await, "executed");
    assert_eq!(execute_job(&w, request).await.0, "succeeded");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 1);
    let jobs: Vec<String> = sqlx::query_scalar(
        "SELECT job_type FROM app.job WHERE (payload ->> 'request_id' = $1 AND payload ->> 'kind' = 'request_executed') \
            OR (job_type = 'idp_reset_wa_factor' AND payload ->> 'intent_id' IN \
                (SELECT id::text FROM app.idp_provisioning_intent WHERE account_id = $2)) ORDER BY job_type",
    )
    .bind(request.hyphenated().to_string())
    .bind(owner.account_id)
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec!["corporate_recovery_notice", "idp_reset_wa_factor"]
    );
    let events = w.events(client).await;
    let executed = events
        .iter()
        .find(|e| e["action_name"] == "corporate_access_recovery_executed")
        .expect("E-04 eksekusi");
    assert_eq!(executed["actor_type"], "system", "{executed}");
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[&owner.email, &peer.email],
    );
    // Pembatalan sesudah executed: 3005.
    let cs = w.staff(&["customer_service"]).await;
    let r = w.act(&cs, request, "cancel", Some(json!({}))).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
}

// trace: rancangan R2.8, R2.10 butir 8, KEPUTUSAN-917 (NEGATIF): keanggotaan pemohon dicabut lalu ditambah ulang
// (ID berbeda) sebelum eksekusi = `cancelled` alasan `precondition_failed`, tanpa niat IdP, tanpa percobaan ulang
#[tokio::test]
async fn worker_cancels_with_precondition_failed_when_the_membership_changed() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    let (request, client, owner, _peer) = approved_j1(&w).await;
    sqlx::query(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji dicabut' WHERE account_id = $1 AND deleted_at IS NULL",
    )
    .bind(owner.account_id)
    .execute(&w.app)
    .await
    .unwrap();
    sqlx::query("INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)")
        .bind(new_id())
        .bind(owner.account_id)
        .bind(client)
        .execute(&w.app)
        .await
        .unwrap();
    backdate_approval(&owner_db, request, 25).await;
    make_due(&w, request).await;
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(w.status(request).await, "cancelled");
    assert_eq!(
        last_reason(&w, request).await.as_deref(),
        Some("precondition_failed")
    );
    assert_eq!(execute_job(&w, request).await.0, "succeeded");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);
    let events = w.events(client).await;
    let cancelled = events
        .iter()
        .find(|e| {
            e["action_name"] == "corporate_access_recovery_cancelled" && e["actor_type"] == "system"
        })
        .expect("E-04 pembatalan prasyarat");
    assert_eq!(cancelled["outcome"], "success");
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[&owner.email],
    );
}

// trace: rancangan R2.8, R2.10 butir 9, §8 "Batas harian tercapai", review kode 07774a0 butir 1 (NEGATIF
// konkurensi, KEPUTUSAN-983): jendela diisi sampai sisa ruang 1, lalu empat worker serentak (masing-masing mengklaim
// satu job, total klaim > sisa ruang) berebut di batas; kunci advisory transaksi menjamin tepat satu yang dieksekusi,
// sisanya tetap `approved` dan ditunda sekitar satu jam. Merah tanpa kunci: cadangan/review/a32t13b6-cap-merah.log
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_workers_never_exceed_the_daily_execution_limit() {
    const RACERS: usize = 4;
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    assert_eq!(executed_last_day(&w).await, 0, "jendela dikosongkan");
    // Isi jendela sampai sisa ruang 1 lewat worker sendiri (berurutan, satu putaran).
    let mut seeded = Vec::new();
    for _ in 1..DAILY_EXECUTION_LIMIT {
        let (request, ..) = approved_j1(&w).await;
        backdate_approval(&owner_db, request, 25).await;
        seeded.push(request);
    }
    for r in &seeded {
        make_due(&w, *r).await;
    }
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    for r in &seeded {
        assert_eq!(w.status(*r).await, "executed");
    }
    assert_eq!(executed_last_day(&w).await, DAILY_EXECUTION_LIMIT - 1);

    let mut racing = Vec::new();
    for _ in 0..RACERS {
        let (request, ..) = approved_j1(&w).await;
        backdate_approval(&owner_db, request, 25).await;
        racing.push(request);
    }
    for r in &racing {
        make_due(&w, *r).await;
    }
    let settings = RecoveryWorkerSettings {
        batch: 1,
        ..worker_settings(true)
    };
    // Balapan dibuat pasti: pemilik memegang kunci SHARE atas tabel niat IdP, sehingga setiap transaksi eksekusi
    // tertahan SESUDAH menghitung batas harian (sisipan niat) dan sebelum commit. Kunci dilepas hanya bila keempat
    // worker sudah menunggu (kunci tabel ini, atau kunci advisory batas harian bila kunci itu ada).
    let racer_pool = racer_pool().await;
    let mut hold = owner_db.begin().await.unwrap();
    sqlx::query("LOCK TABLE app.idp_provisioning_intent IN SHARE MODE")
        .execute(&mut *hold)
        .await
        .unwrap();
    let handles: Vec<_> = (0..RACERS)
        .map(|_| {
            let pool = racer_pool.clone();
            tokio::spawn(async move { recovery_round(&pool, &SystemClock, &settings).await })
        })
        .collect();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks l JOIN pg_stat_activity a ON a.pid = l.pid \
              WHERE NOT l.granted AND a.application_name = $1",
        )
        .bind(RACER_APP)
        .fetch_one(&w.app)
        .await
        .unwrap();
        if waiting >= i64::try_from(RACERS).unwrap() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "worker tidak tertahan di kunci: {waiting} menunggu"
        );
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    hold.commit().await.unwrap();
    let mut claimed = 0;
    for h in handles {
        claimed += h.await.unwrap().unwrap().execute.claimed;
    }
    assert_eq!(claimed, RACERS, "setiap worker mengklaim satu job");
    assert_eq!(executed_last_day(&w).await, DAILY_EXECUTION_LIMIT);
    let mut still = 0;
    for r in &racing {
        if w.status(*r).await == "approved" {
            still += 1;
            let (status, wait) = execute_job(&w, *r).await;
            assert_eq!(status, "queued");
            assert!(wait > 3_000.0, "ditunda sekitar satu jam: {wait}");
        }
    }
    assert_eq!(still, RACERS - 1);
}

// trace: rancangan §4.1, §4.2, §8 "Kedaluwarsa tepat 7 hari; approved tidak kedaluwarsa", R3.1 (penyapu tetap jalan
// saat flag mati): permintaan belum disetujui yang dibuat lebih dari 7 hari menjadi `expired` (E-04 pelaku system),
// permintaan `approved` tidak; token kedaluwarsa/terpakai lebih dari 7 hari dihapus, token baru tetap
#[tokio::test]
async fn sweeper_expires_unapproved_requests_and_purges_old_tokens_with_the_flag_off() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    let cs = w.staff(&["customer_service"]).await;
    let open = w.recorded(&cs, &hr).await;
    let (approved, ..) = approved_j1(&w).await;
    let backdate = |id: Uuid, days: i32| {
        format!(
            "UPDATE app.corporate_access_recovery_request SET created_at = now() - interval '{days} days' WHERE id = '{id}'"
        )
    };
    let (o, a) = (backdate(open, 8), backdate(approved, 8));
    owner_exec(
        &owner_db,
        &[
            "ALTER TABLE app.corporate_access_recovery_request DISABLE TRIGGER tg_car_request_reject_ud",
            &o,
            &a,
            "ALTER TABLE app.corporate_access_recovery_request ENABLE TRIGGER tg_car_request_reject_ud",
        ],
    )
    .await;
    for (id, created, expires, used) in [
        (
            new_id(),
            "now() - interval '10 days'",
            "now() - interval '8 days'",
            "NULL",
        ),
        (
            new_id(),
            "now() - interval '10 days'",
            "now() + interval '1 day'",
            "now() - interval '8 days'",
        ),
        (new_id(), "now()", "now() + interval '1 day'", "NULL"),
    ] {
        let mut hash = vec![0u8; 32];
        crypto::fill_random(&mut hash).unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at, used_at) \
             VALUES ($1, {created}, $2, $3, {expires}, {used})"
        )))
        .bind(id)
        .bind(approved)
        .bind(hash)
        .execute(&w.app)
        .await
        .unwrap();
    }
    let r = recovery_round(&w.app, &SystemClock, &worker_settings(false))
        .await
        .unwrap();
    assert!(r.expired >= 1 && r.tokens_purged >= 2, "{r:?}");
    assert_eq!(w.status(open).await, "expired");
    assert_eq!(
        w.status(approved).await,
        "approved",
        "approved tidak kedaluwarsa"
    );
    let tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_cancel_token WHERE request_id = $1",
    )
    .bind(approved)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(tokens, 1, "hanya token baru yang tersisa");
    let events = w.events(client).await;
    let expired = events
        .iter()
        .find(|e| e["action_name"] == "corporate_access_recovery_expired")
        .expect("E-04 kedaluwarsa");
    assert_eq!(expired["actor_type"], "system");
    assert_corporate_events_clean(
        &events,
        &["e_04", "e_05"],
        Some(&client.hyphenated().to_string()),
        &[&hr.email],
    );
}

// trace: review keamanan 07774a0 L-2, review DBA butir 3, KEPUTUSAN-981 (NEGATIF): proses dengan flag hidup yang gagal
// mencatat status flagnya tidak mengeksekusi apa pun walau baris flag lama hidup sejak 48 jam (enabled_at lama tidak
// dipercaya); penyapu tetap jalan. Sesudah pencatatan berhasil, putaran berikutnya mengeksekusi (kontrol positif)
#[tokio::test]
async fn worker_skips_execution_until_its_flag_state_is_recorded() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    let (request, _, owner, _) = approved_j1(&w).await;
    backdate_approval(&owner_db, request, 25).await;
    make_due(&w, request).await;
    // Pencatatan gagal: hak tulis rs_app atas tabel flag dicabut sesaat (dipulihkan sebelum assert).
    owner_exec(
        &owner_db,
        &["REVOKE INSERT, UPDATE ON app.corporate_access_recovery_flag_state FROM rs_app"],
    )
    .await;
    let mut worker = RecoveryWorker::new(worker_settings(true)).unwrap();
    let first = worker.tick(&w.app, &SystemClock).await;
    owner_exec(
        &owner_db,
        &["GRANT INSERT, UPDATE ON app.corporate_access_recovery_flag_state TO rs_app"],
    )
    .await;
    let first = first.unwrap();
    assert!(!worker.flag_recorded());
    assert!(first.execute_skipped, "{first:?}");
    assert_eq!(first.execute.claimed, 0, "{first:?}");
    assert_eq!(w.status(request).await, "approved");
    let (status, wait) = execute_job(&w, request).await;
    assert_eq!(status, "queued");
    assert!(wait < 0.0, "job tidak disentuh: {wait}");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);

    // Flag mati yang gagal dicatat tidak menghalangi apa pun (tidak pernah mengeksekusi).
    let mut off = RecoveryWorker::new(worker_settings(false)).unwrap();
    owner_exec(
        &owner_db,
        &["REVOKE INSERT, UPDATE ON app.corporate_access_recovery_flag_state FROM rs_app"],
    )
    .await;
    let r_off = off.tick(&w.app, &SystemClock).await;
    owner_exec(
        &owner_db,
        &["GRANT INSERT, UPDATE ON app.corporate_access_recovery_flag_state TO rs_app"],
    )
    .await;
    let r_off = r_off.unwrap();
    assert!(!off.flag_recorded() && !r_off.execute_skipped, "{r_off:?}");
    assert_eq!(w.status(request).await, "approved");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);

    // Kontrol positif: pencatatan berhasil (flag tetap hidup, enabled_at lama dipertahankan trigger) lalu dieksekusi.
    make_due(&w, request).await;
    let second = worker.tick(&w.app, &SystemClock).await.unwrap();
    assert!(worker.flag_recorded());
    assert!(!second.execute_skipped, "{second:?}");
    assert_eq!(w.status(request).await, "executed");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 1);
}

// trace: rancangan R2.8, review kode 07774a0 butir 2 dan catatan A, rancangan A32-T14 §7, KEPUTUSAN-1021 (NEGATIF
// prasyarat): perusahaan tidak aktif, akun pemohon tidak aktif, keanggotaan pemohon dicabut, keanggotaan saksi J1
// dicabut, dan akun saksi J1 tidak aktif sebelum eksekusi = `cancelled` alasan `precondition_failed`, tanpa niat
// IdP, job selesai tanpa percobaan ulang. Setiap cabang dibedakan lewat alasan di log
// `corporate_recovery_execute_precondition_failed` milik request_id-nya (penangkap TD-230)
#[tokio::test]
async fn worker_cancels_with_precondition_failed_for_inactive_company_requester_or_witness() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    let (company, company_client, company_owner, _) = approved_j1(&w).await;
    sqlx::query("UPDATE app.corporate_client SET status = 'inactive' WHERE id = $1")
        .bind(company_client)
        .execute(&w.app)
        .await
        .unwrap();
    let deactivate =
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1";
    let revoke_member = "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji keanggotaan dicabut' \
          WHERE account_id = $1 AND deleted_at IS NULL";
    let (requester, _, requester_owner, _) = approved_j1(&w).await;
    sqlx::query(deactivate)
        .bind(requester_owner.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let (membership, _, membership_owner, _) = approved_j1(&w).await;
    sqlx::query(revoke_member)
        .bind(membership_owner.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let (witness, _, witness_owner, peer) = approved_j1(&w).await;
    sqlx::query(revoke_member)
        .bind(peer.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let (witness_account, _, witness_account_owner, inactive_peer) = approved_j1(&w).await;
    sqlx::query(deactivate)
        .bind(inactive_peer.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let cases = [
        ("company_inactive", company, &company_owner),
        ("requester_account_inactive", requester, &requester_owner),
        (
            "requester_membership_changed",
            membership,
            &membership_owner,
        ),
        ("witness_membership_changed", witness, &witness_owner),
        (
            "witness_account_inactive",
            witness_account,
            &witness_account_owner,
        ),
    ];
    for (_, request, _) in cases {
        backdate_approval(&owner_db, request, 25).await;
        make_due(&w, request).await;
    }
    let logs = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(logs.clone()) as Arc<dyn LogSink>,
            Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
        );
    let log_guard = set_default_for_test(layer);
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    drop(log_guard);
    let lines: Vec<Value> = logs
        .lines()
        .iter()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    for (label, request, owner) in cases {
        let reasons: Vec<&Value> = lines
            .iter()
            .filter(|l| {
                l["message"] == "corporate_recovery_execute_precondition_failed"
                    && l["request_id"] == request.hyphenated().to_string()
            })
            .map(|l| &l["reason"])
            .collect();
        assert_eq!(
            reasons,
            vec![&json!(label)],
            "{label}: alasan di log per request_id"
        );
        assert_eq!(w.status(request).await, "cancelled", "{label}");
        assert_eq!(
            last_reason(&w, request).await.as_deref(),
            Some("precondition_failed"),
            "{label}"
        );
        assert_eq!(execute_job(&w, request).await.0, "succeeded", "{label}");
        assert_eq!(
            execute_attempts(&w, request).await,
            1,
            "{label}: tanpa percobaan ulang"
        );
        assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0, "{label}");
    }
    assert_eq!(executed_last_day(&w).await, 0, "tidak ada eksekusi");
}

// trace: rancangan §4.3, KEPUTUSAN-947, review kode 07774a0 butir 2 (NEGATIF eksekusi ganda): job eksekusi yang
// tertinggal untuk permintaan yang sudah dibatalkan atau sudah dieksekusi selesai tanpa efek (Noop): status tetap,
// tanpa niat reset faktor WhatsApp kedua, tanpa job IdP kedua
#[tokio::test]
async fn leftover_execute_job_for_a_cancelled_or_executed_request_is_a_noop() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    let (cancelled, _, cancelled_owner, _) = approved_j1(&w).await;
    let cs = w.staff(&["customer_service"]).await;
    let r = w.act(&cs, cancelled, "cancel", Some(json!({}))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.status(cancelled).await, "cancelled");
    let (executed, _, executed_owner, _) = approved_j1(&w).await;
    backdate_approval(&owner_db, executed, 25).await;
    make_due(&w, executed).await;
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(w.status(executed).await, "executed");
    assert_eq!(wa_reset_intents(&w, executed_owner.account_id).await, 1);
    assert_eq!(wa_reset_jobs(&w, executed_owner.account_id).await, 1);

    backdate_approval(&owner_db, cancelled, 25).await;
    requeue(&w, cancelled).await;
    requeue(&w, executed).await;
    let r = recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    assert!(r.execute.succeeded >= 2, "{r:?}");
    assert_eq!(w.status(cancelled).await, "cancelled");
    assert_eq!(execute_job(&w, cancelled).await.0, "succeeded");
    assert_eq!(wa_reset_intents(&w, cancelled_owner.account_id).await, 0);
    assert_eq!(w.status(executed).await, "executed");
    assert_eq!(execute_job(&w, executed).await.0, "succeeded");
    assert_eq!(
        wa_reset_intents(&w, executed_owner.account_id).await,
        1,
        "tanpa niat kedua"
    );
    assert_eq!(
        wa_reset_jobs(&w, executed_owner.account_id).await,
        1,
        "tanpa job IdP kedua"
    );
    assert_eq!(executed_last_day(&w).await, 1);
}

// trace: rancangan §4.1, §4.2, §8 "Kedaluwarsa tepat 7 hari", review kode 07774a0 butir 2 (batas): permintaan berumur
// 8 hari berstatus `new`, `awaiting_verification`, dan `verified` menjadi `expired`; permintaan berumur 6 hari tetap;
// token kedaluwarsa atau terpakai kurang dari 7 hari lalu tetap, yang lebih dari 7 hari dihapus
#[tokio::test]
async fn sweeper_expires_every_unapproved_status_after_seven_days_only() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    let cs = w.staff(&["customer_service"]).await;
    let cs2 = w.staff(&["customer_service"]).await;
    // Satu perusahaan per permintaan (pencatatan petugas bersifat seragam 202, jadi penolakan tidak terlihat).
    let h_new = w.hr(w.client().await).await;
    let h_young = w.hr(w.client().await).await;
    let h_claimed = w.hr(w.client().await).await;
    let client = w.client().await;
    let fresh = w.recorded(&cs, &h_new).await;
    let young = w.recorded(&cs, &h_young).await;
    let claimed = w.recorded(&cs, &h_claimed).await;
    assert_eq!(w.act(&cs, claimed, "claim", None).await.status, 200);
    let (h_owner, h_peer) = (w.hr(client).await, w.hr(client).await);
    let (verified, _) = verified_j1(&w, &cs, &cs2, &h_owner, &h_peer).await;
    assert_eq!(w.status(fresh).await, "new");
    assert_eq!(w.status(claimed).await, "awaiting_verification");
    assert_eq!(w.status(verified).await, "verified");
    let backdate = |id: Uuid, days: i32| {
        format!(
            "UPDATE app.corporate_access_recovery_request SET created_at = now() - interval '{days} days' WHERE id = '{id}'"
        )
    };
    let (a, b, c, d) = (
        backdate(fresh, 8),
        backdate(claimed, 8),
        backdate(verified, 8),
        backdate(young, 6),
    );
    owner_exec(
        &owner_db,
        &[
            "ALTER TABLE app.corporate_access_recovery_request DISABLE TRIGGER tg_car_request_reject_ud",
            &a,
            &b,
            &c,
            &d,
            "ALTER TABLE app.corporate_access_recovery_request ENABLE TRIGGER tg_car_request_reject_ud",
        ],
    )
    .await;
    let mut kept = Vec::new();
    for (created, expires, used, keep) in [
        (
            "now() - interval '10 days'",
            "now() - interval '6 days'",
            "NULL",
            true,
        ),
        (
            "now() - interval '10 days'",
            "now() + interval '1 day'",
            "now() - interval '6 days'",
            true,
        ),
        (
            "now() - interval '10 days'",
            "now() - interval '8 days'",
            "NULL",
            false,
        ),
    ] {
        let id = new_id();
        let mut hash = vec![0u8; 32];
        crypto::fill_random(&mut hash).unwrap();
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "INSERT INTO app.corporate_access_recovery_cancel_token (id, created_at, request_id, token_hash, expires_at, used_at) \
             VALUES ($1, {created}, $2, $3, {expires}, {used})"
        )))
        .bind(id)
        .bind(young)
        .bind(hash)
        .execute(&w.app)
        .await
        .unwrap();
        kept.push((id, keep));
    }
    // Penyapu memproses paling banyak `batch` kandidat terlama per putaran; dua putaran menghabiskan sisa test lain.
    for _ in 0..2 {
        recovery_round(&w.app, &SystemClock, &worker_settings(false))
            .await
            .unwrap();
    }
    for (label, id) in [
        ("new", fresh),
        ("awaiting_verification", claimed),
        ("verified", verified),
    ] {
        assert_eq!(w.status(id).await, "expired", "{label} berumur 8 hari");
    }
    assert_eq!(w.status(young).await, "new", "6 hari belum kedaluwarsa");
    for (id, keep) in kept {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM app.corporate_access_recovery_cancel_token WHERE id = $1)",
        )
        .bind(id)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(exists, keep, "token {id}");
    }
}

/// Niat `reset_wa_factor` satu-satunya akun `account` (dicatat eksekusi).
async fn reset_intent(w: &World, account: Uuid) -> Uuid {
    sqlx::query_scalar(
        "SELECT id FROM app.idp_provisioning_intent WHERE account_id = $1 AND operation = 'reset_wa_factor'",
    )
    .bind(account)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// `corporate::api::recovery_execution_context` lewat koneksi `rs_api` (role worker IdP: anggota `rs_app`).
async fn execution_context(w: &World, intent: Uuid) -> Option<RecoveryExecutionContext> {
    let mut conn = w.app.acquire().await.unwrap();
    recovery_execution_context(&mut conn, intent).await.unwrap()
}

/// Persetujuan yang tercatat di proyeksi permintaan.
async fn state_approval(w: &World, request: Uuid) -> Uuid {
    sqlx::query_scalar(
        "SELECT approval_id FROM app.corporate_access_recovery_request_state WHERE request_id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Niat reset yang disisipkan langsung lewat `rs_app` (skenario `api` diretas), tanpa permintaan executed.
async fn injected_reset_intent(w: &World, account: Uuid) -> Uuid {
    let mut conn = w.app.acquire().await.unwrap();
    record_wa_reset_intent(
        &mut conn,
        account,
        foundation::CorrelationId::new(),
        &SystemClock,
    )
    .await
    .unwrap()
}

// trace: rancangan A32-T14 §2.1, §3.2, §9 B3, KEPUTUSAN-985 (positif lalu NEGATIF, skenario `api` diretas H): eksekusi
// menulis tautan permintaan <-> niat <-> persetujuan di transaksi `executed` yang sama (xmin sama dengan event status
// `executed`), konteks mengembalikan fakta permintaan itu; niat reset tanpa tautan, tautan palsu ke permintaan
// `approved`, persetujuan < 24 jam (jam server), dan keanggotaan dicabut = `None`.
// Merah dulu: cadangan/review/a32t14-2-b3-konteks-merah.log
#[tokio::test]
async fn execution_writes_the_link_and_the_context_requires_an_executed_request() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    let (request, client, owner, _peer) = approved_j1(&w).await;
    backdate_approval(&owner_db, request, 25).await;
    make_due(&w, request).await;
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(w.status(request).await, "executed");
    let intent = reset_intent(&w, owner.account_id).await;
    let approval = state_approval(&w, request).await;

    // Tautan ada, satu, dan ditulis transaksi yang sama dengan event `executed`.
    let (linked, same_tx): (i64, Option<bool>) = sqlx::query_as(
        "SELECT count(*), bool_and(x.xmin::text = e.xmin::text) \
           FROM app.corporate_access_recovery_execution x \
           JOIN app.corporate_access_recovery_request_status_event e \
             ON e.request_id = x.request_id AND e.to_status = 'executed' \
          WHERE x.request_id = $1 AND x.intent_id = $2 AND x.hr_account_id = $3 AND x.approval_id = $4",
    )
    .bind(request)
    .bind(intent)
    .bind(owner.account_id)
    .bind(approval)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (linked, same_tx),
        (1, Some(true)),
        "tautan di transaksi executed"
    );

    let ctx = execution_context(&w, intent).await.expect("konteks lulus");
    assert_eq!(
        (
            ctx.request_id,
            ctx.hr_account_id,
            ctx.corporate_client_id,
            ctx.approval_id
        ),
        (request, owner.account_id, client, approval)
    );
    assert!(ctx.executed_at <= ctx.db_now);

    // H: niat reset yang disisipkan langsung (tanpa permintaan executed) tidak punya tautan.
    let orphan = injected_reset_intent(&w, owner.account_id).await;
    assert_eq!(
        execution_context(&w, orphan).await,
        None,
        "niat tanpa tautan"
    );

    // H: `rs_app` memalsukan tautan ke permintaan yang baru `approved` (FK komposit lulus): status bukan executed.
    let (approved, _, owner2, _) = approved_j1(&w).await;
    let forged = injected_reset_intent(&w, owner2.account_id).await;
    sqlx::query(
        "INSERT INTO app.corporate_access_recovery_execution (id, request_id, hr_account_id, intent_id, approval_id) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(new_id())
    .bind(approved)
    .bind(owner2.account_id)
    .bind(forged)
    .bind(state_approval(&w, approved).await)
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        execution_context(&w, forged).await,
        None,
        "permintaan approved"
    );

    // H: persetujuan kurang dari 24 jam sebelum eksekusi dan sekarang (jam server) = None.
    backdate_approval(&owner_db, request, 1).await;
    assert_eq!(
        execution_context(&w, intent).await,
        None,
        "persetujuan < 24 jam"
    );
    backdate_approval(&owner_db, request, 25).await;
    assert!(execution_context(&w, intent).await.is_some());

    // Keanggotaan pemohon yang tercatat dicabut sesudah eksekusi = None.
    sqlx::query(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji dicabut' \
          WHERE account_id = $1 AND deleted_at IS NULL",
    )
    .bind(owner.account_id)
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        execution_context(&w, intent).await,
        None,
        "keanggotaan dicabut"
    );
}

// ------------------------------------------------------------------ worker IdP: prasyarat reset faktor (A32-T14 B5a)

const KC_SECRET: &str = "rahasia-uji-reset-wa-korporat-0123456789";
const KC_CLIENT: &str = "rs-backend-idp-worker";
const KC_USERS: &str = "/admin/realms/korporat/users";

/// Pengguna tiruan Keycloak: atribut yang dibaca handler reset, kredensial, sesi, dan field puncak untuk diff B5b.
#[derive(Clone)]
struct ResetKcUser {
    intent_attr: Vec<String>,
    enabled: bool,
    reset_pending: Vec<String>,
    phone: Vec<String>,
    phone_pending: Vec<String>,
    email: String,
    required_actions: Vec<String>,
    recovery_id: Option<String>,
    sessions: Vec<String>,
    not_before: i64,
}

impl ResetKcUser {
    fn bound(create: Uuid) -> Self {
        Self {
            intent_attr: vec![create.hyphenated().to_string()],
            enabled: true,
            reset_pending: Vec::new(),
            phone: vec!["+620000000000".into()],
            phone_pending: Vec::new(),
            email: "hr@example.com".into(),
            required_actions: Vec::new(),
            recovery_id: Some(new_id().hyphenated().to_string()),
            sessions: Vec::new(),
            not_before: 0,
        }
    }
}

/// Gangguan yang disuntikkan tiruan saat PUT reset (skenario lost update, review keamanan S-2).
#[derive(Clone, Copy, PartialEq, Eq)]
enum KcTamper {
    None,
    /// Admin lain mengubah email di antara GET awal dan GET verifikasi.
    EmailChanged,
    /// Pengguna dinonaktifkan di antara GET awal dan GET verifikasi.
    Disabled,
}

/// Tiruan Admin REST realm `korporat` untuk worker reset (B5a, B5b, B6): GET pengguna/kredensial/sesi, PUT pengguna,
/// DELETE kredensial, POST logout, PUT execute-actions-email. Setiap panggilan dicatat (metode, path); badan dan
/// query panggilan tulis dicatat terpisah. Saat logout, jumlah baris `session_revocation` `factor_reset` untuk sesi
/// pengguna itu dibaca dari database (urutan S-4: pencabutan sebelum logout).
/// Satu panggilan tulis yang dicatat tiruan: (metode, path, query, badan JSON).
type KcBody = (String, String, Option<String>, Value);

struct ResetKc {
    users: std::sync::Mutex<std::collections::HashMap<String, ResetKcUser>>,
    calls: std::sync::Mutex<Vec<(String, String)>>,
    bodies: std::sync::Mutex<Vec<KcBody>>,
    logout_failures: std::sync::atomic::AtomicUsize,
    keep_sessions: std::sync::atomic::AtomicBool,
    tamper: std::sync::Mutex<KcTamper>,
    revoked_at_logout: std::sync::Mutex<Vec<i64>>,
    db: PgPool,
}

impl ResetKc {
    fn new(db: PgPool) -> Self {
        Self {
            users: std::sync::Mutex::default(),
            calls: std::sync::Mutex::default(),
            bodies: std::sync::Mutex::default(),
            logout_failures: std::sync::atomic::AtomicUsize::new(0),
            keep_sessions: std::sync::atomic::AtomicBool::new(false),
            tamper: std::sync::Mutex::new(KcTamper::None),
            revoked_at_logout: std::sync::Mutex::default(),
            db,
        }
    }
    fn calls(&self) -> Vec<(String, String)> {
        self.calls.lock().unwrap().clone()
    }
    fn writes(&self) -> usize {
        self.calls().iter().filter(|(m, _)| m != "GET").count()
    }
    fn put(&self, id: &str, u: ResetKcUser) {
        self.users.lock().unwrap().insert(id.to_string(), u);
    }
    fn edit(&self, id: &str, f: impl FnOnce(&mut ResetKcUser)) {
        f(self.users.lock().unwrap().get_mut(id).unwrap());
    }
    fn user(&self, id: &str) -> ResetKcUser {
        self.users.lock().unwrap().get(id).cloned().unwrap()
    }
    fn clear(&self) {
        self.calls.lock().unwrap().clear();
        self.bodies.lock().unwrap().clear();
        self.revoked_at_logout.lock().unwrap().clear();
    }
    fn bodies(&self) -> Vec<KcBody> {
        self.bodies.lock().unwrap().clone()
    }
}

fn kc_user_json(id: &str, u: &ResetKcUser) -> Value {
    let mut attrs = serde_json::Map::new();
    attrs.insert("rs_intent_id".into(), json!(u.intent_attr));
    if !u.phone.is_empty() {
        attrs.insert("rs_wa_phone".into(), json!(u.phone));
    }
    if !u.phone_pending.is_empty() {
        attrs.insert("rs_wa_phone_pending".into(), json!(u.phone_pending));
    }
    if !u.reset_pending.is_empty() {
        attrs.insert("rs_wa_reset_pending".into(), json!(u.reset_pending));
    }
    json!({
        "id": id, "username": "hr", "email": u.email, "emailVerified": true, "enabled": u.enabled,
        "firstName": "Hr", "notBefore": u.not_before, "requiredActions": u.required_actions,
        "attributes": attrs
    })
}

fn kc_values(attrs: &Value, name: &str) -> Vec<String> {
    attrs[name]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

async fn reset_kc_any(
    axum::extract::State(kc): axum::extract::State<Arc<ResetKc>>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    headers: axum::http::HeaderMap,
    body: axum::body::Bytes,
) -> axum::response::Response {
    use axum::http::StatusCode;
    use axum::response::IntoResponse;
    use std::sync::atomic::Ordering as O;
    let path = uri.path().to_string();
    if path == "/realms/korporat/protocol/openid-connect/token" {
        let form = String::from_utf8(body.to_vec()).unwrap();
        if form.contains(&format!("client_id={KC_CLIENT}"))
            && form.contains(&format!("client_secret={KC_SECRET}"))
        {
            return axum::Json(json!({"access_token": "token-akses-uji-reset", "expires_in": 300}))
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-uji-reset")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    kc.calls
        .lock()
        .unwrap()
        .push((method.to_string(), path.clone()));
    if method != axum::http::Method::GET {
        let parsed = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
        kc.bodies.lock().unwrap().push((
            method.to_string(),
            path.clone(),
            uri.query().map(str::to_string),
            parsed,
        ));
    }
    let rest = path.strip_prefix(KC_USERS).unwrap_or("!");
    let parts: Vec<&str> = rest.trim_start_matches('/').split('/').collect();
    let user = |id: &str| kc.users.lock().unwrap().get(id).cloned();
    match (method.as_str(), parts.as_slice()) {
        ("GET", [id]) => match user(id) {
            Some(u) => axum::Json(kc_user_json(id, &u)).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", [id, "credentials"]) => match user(id) {
            Some(u) => {
                let mut creds = vec![
                    json!({"id": new_id().hyphenated().to_string(), "type": "password", "createdDate": 1}),
                ];
                if let Some(r) = u.recovery_id {
                    creds.push(json!({"id": r, "type": "recovery-authn-codes", "createdDate": 1}));
                }
                axum::Json(Value::Array(creds)).into_response()
            }
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("GET", [id, "sessions"]) => match user(id) {
            Some(u) => axum::Json(Value::Array(
                u.sessions
                    .iter()
                    .map(|s| json!({"id": s, "userId": id}))
                    .collect(),
            ))
            .into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        ("PUT", [id]) => {
            let v = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
            let tamper = *kc.tamper.lock().unwrap();
            let mut users = kc.users.lock().unwrap();
            let Some(u) = users.get_mut(*id) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            // Perilaku Keycloak 26.8.2 yang dipakai (SRC-1721, SRC-1722): peta `attributes` dikirim = atribut terkelola
            // yang tidak dikirim dihapus; `requiredActions` dikirim = daftar diganti; `attributes` tanpa `email` =
            // 400 `error-user-attribute-required` (dibuktikan B7a, KEPUTUSAN-1198); `email` dikirim = email diganti.
            let Some(email) = v.get("email").and_then(Value::as_str) else {
                return StatusCode::BAD_REQUEST.into_response();
            };
            u.email = email.to_string();
            if let Some(attrs) = v.get("attributes") {
                u.intent_attr = kc_values(attrs, "rs_intent_id");
                u.phone = kc_values(attrs, "rs_wa_phone");
                u.phone_pending = kc_values(attrs, "rs_wa_phone_pending");
                u.reset_pending = kc_values(attrs, "rs_wa_reset_pending");
            }
            if let Some(actions) = v.get("requiredActions").and_then(Value::as_array) {
                u.required_actions = actions
                    .iter()
                    .filter_map(|a| a.as_str().map(str::to_string))
                    .collect();
            }
            match tamper {
                KcTamper::None => {}
                KcTamper::EmailChanged => u.email = "lain@example.com".into(),
                KcTamper::Disabled => u.enabled = false,
            }
            StatusCode::NO_CONTENT.into_response()
        }
        ("DELETE", [id, "credentials", cid]) => {
            let mut users = kc.users.lock().unwrap();
            match users.get_mut(*id) {
                Some(u) if u.recovery_id.as_deref() == Some(*cid) => {
                    u.recovery_id = None;
                    StatusCode::NO_CONTENT.into_response()
                }
                _ => StatusCode::NOT_FOUND.into_response(),
            }
        }
        ("POST", [id, "logout"]) => {
            let Some(u) = user(id) else {
                return StatusCode::NOT_FOUND.into_response();
            };
            let revoked: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM app.session_revocation \
                  WHERE idp_session_id = ANY($1) AND reason_code = 'factor_reset'",
            )
            .bind(&u.sessions)
            .fetch_one(&kc.db)
            .await
            .unwrap();
            kc.revoked_at_logout.lock().unwrap().push(revoked);
            if kc
                .logout_failures
                .try_update(O::SeqCst, O::SeqCst, |n| n.checked_sub(1))
                .is_ok()
            {
                return StatusCode::SERVICE_UNAVAILABLE.into_response();
            }
            let keep = kc.keep_sessions.load(O::SeqCst);
            kc.edit(id, |u| {
                u.not_before += 1;
                if !keep {
                    u.sessions.clear();
                }
            });
            StatusCode::NO_CONTENT.into_response()
        }
        ("PUT", [id, "execute-actions-email"]) => match user(id) {
            Some(_) => StatusCode::NO_CONTENT.into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        },
        _ => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

struct ResetEnv {
    kc: Arc<ResetKc>,
    worker: IdpWorker,
    /// Klien Admin REST yang sama dengan worker (pembaca alamat pemberitahuan B8a memakai klien ini).
    admin: Arc<IdpUserAdmin>,
}

/// Lingkungan worker IdP dengan sakelar tulis mati (perakitan production sampai B8a, KEPUTUSAN-1190).
async fn reset_env(w: &World) -> ResetEnv {
    reset_env_with(w, false).await
}

/// Lingkungan worker IdP; `writes` = sakelar tulis reset hidup (`with_reset_writes`, hanya test) dengan jeda
/// percobaan ulang logout 1 milidetik.
async fn reset_env_with(w: &World, writes: bool) -> ResetEnv {
    let kc = Arc::new(ResetKc::new(w.app.clone()));
    let app = axum::Router::new()
        .fallback(reset_kc_any)
        .with_state(Arc::clone(&kc));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let admin = Arc::new(
        IdpUserAdmin::new(
            format!("http://{addr}").parse::<KeycloakAddress>().unwrap(),
            std::time::Duration::from_secs(5),
            std::collections::HashMap::from([(
                IdpRealm::Korporat,
                RealmCredential {
                    client_id: KC_CLIENT.into(),
                    secret: foundation::Sensitive::new(KC_SECRET.into()),
                },
            )]),
        )
        .unwrap(),
    );
    let cfg = WorkerConfig::new(
        WorkerId::new("idp_worker").unwrap(),
        idp_job_types().unwrap(),
        10,
        time::Duration::seconds(600),
        Backoff::new(time::Duration::seconds(1), time::Duration::seconds(5)).unwrap(),
    )
    .unwrap();
    let mut worker = IdpWorker::new(
        w.app.clone(),
        Arc::new(SystemClock),
        Arc::clone(&admin),
        cfg,
    )
    .unwrap();
    if writes {
        worker = worker.with_reset_writes(ResetWriteSettings {
            logout_retry_delays: [std::time::Duration::from_millis(1); 3],
        });
    }
    ResetEnv { kc, worker, admin }
}

/// Mengikat akun HR ke pengguna tiruan Keycloak seperti hasil `idp_create_user` (KEPUTUSAN-986): satu niat
/// `create_user` dengan riwayat `pending` → `succeeded`, `account.idp_subject` = ID pengguna, dan atribut
/// `rs_intent_id` pengguna = ID niat itu. Mengembalikan ID pengguna Keycloak.
async fn bind_hr(w: &World, env: &ResetEnv, account: Uuid) -> String {
    let create = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) \
         VALUES ($1, $2, 'korporat', 'create_user', 'hr_invitation', $3)",
    )
    .bind(create)
    .bind(account)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    intent_event(w, create, 1, None, "pending").await;
    intent_event(w, create, 2, Some("pending"), "succeeded").await;
    let user = new_id().hyphenated().to_string();
    sqlx::query("UPDATE app.account SET idp_subject = $2 WHERE id = $1")
        .bind(account)
        .bind(&user)
        .execute(&w.app)
        .await
        .unwrap();
    env.kc.put(&user, ResetKcUser::bound(create));
    user
}

/// Event riwayat niat seperti `IntentStatusStore::append` (rantai versi KEPUTUSAN-1031).
async fn intent_event(w: &World, intent: Uuid, version: i32, from: Option<&str>, to: &str) {
    let reason = matches!(to, "rejected" | "failed").then_some("idp_unavailable");
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent_status_event \
             (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, 'system', $7)",
    )
    .bind(new_id())
    .bind(intent)
    .bind(version)
    .bind(from)
    .bind(to)
    .bind(reason)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
}

/// Mengosongkan jendela batas harian reset lapis IdP (global): event `succeeded` niat reset dan tiket penerimaan
/// (KEPUTUSAN-1191) 24 jam terakhir dimundurkan 25 jam lewat pemilik skema.
async fn clear_idp_reset_window(owner: &PgPool) {
    owner_exec(
        owner,
        &[
            "ALTER TABLE app.idp_wa_reset_admission DISABLE TRIGGER tg_idp_reset_admission_reject_ud",
            "UPDATE app.idp_wa_reset_admission SET created_at = created_at - interval '25 hours' \
              WHERE created_at > now() - interval '24 hours'",
            "ALTER TABLE app.idp_wa_reset_admission ENABLE TRIGGER tg_idp_reset_admission_reject_ud",
            "ALTER TABLE app.idp_provisioning_intent_status_event DISABLE TRIGGER tg_idp_intent_event_reject_ud",
            "UPDATE app.idp_provisioning_intent_status_event e SET created_at = e.created_at - interval '25 hours' \
               FROM app.idp_provisioning_intent i \
              WHERE i.id = e.idp_provisioning_intent_id AND i.operation = 'reset_wa_factor' \
                AND e.to_status = 'succeeded' AND e.created_at > now() - interval '24 hours'",
            "ALTER TABLE app.idp_provisioning_intent_status_event ENABLE TRIGGER tg_idp_intent_event_reject_ud",
        ],
    )
    .await;
}

/// Permintaan J1 dieksekusi worker korporat (persetujuan 25 jam lalu): (niat reset, pemilik).
async fn executed_reset(w: &World, owner_db: &PgPool) -> (Uuid, Hr) {
    clear_daily_window(owner_db).await;
    let (request, _client, owner, _peer) = approved_j1(w).await;
    backdate_approval(owner_db, request, 25).await;
    make_due(w, request).await;
    recovery_round(&w.app, &SystemClock, &worker_settings(true))
        .await
        .unwrap();
    assert_eq!(w.status(request).await, "executed");
    (reset_intent(w, owner.account_id).await, owner)
}

/// Menjalankan job IdP niat `intent` lewat worker IdP: job IdP lain yang masih antre digagalkan dulu, job niat ini
/// dibuat jatuh tempo, lalu diambil dan dijalankan.
async fn run_idp_job(w: &World, env: &ResetEnv, intent: Uuid) -> JobOutcome {
    sqlx::query(
        "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, last_error = 'test_cleanup' \
          WHERE job_type LIKE 'idp\\_%' AND status IN ('queued', 'running') AND payload ->> 'intent_id' <> $1",
    )
    .bind(intent.hyphenated().to_string())
    .execute(&w.app)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.job SET status = 'queued', run_at = now() - interval '1 second', locked_by = NULL, \
                locked_until = NULL, finished_at = NULL \
          WHERE id = (SELECT id FROM app.job WHERE job_type LIKE 'idp\\_%' AND payload ->> 'intent_id' = $1 \
                       ORDER BY created_at DESC LIMIT 1)",
    )
    .bind(intent.hyphenated().to_string())
    .execute(&w.app)
    .await
    .unwrap();
    let types = idp_job_types().unwrap();
    let mut jobs = claim(
        &w.app,
        &ClaimRequest {
            worker: &WorkerId::new("idp_worker").unwrap(),
            job_types: &types,
            limit: 1,
            lease: time::Duration::seconds(600),
        },
        &SystemClock,
    )
    .await
    .unwrap();
    let job = jobs.pop().expect("job IdP niat jatuh tempo");
    assert_eq!(
        job.payload().unwrap().id("intent_id"),
        Some(intent),
        "job niat ini"
    );
    env.worker.handle(job).await
}

/// Riwayat status niat (status, alasan), urut versi.
async fn intent_history(w: &World, intent: Uuid) -> Vec<(String, Option<String>)> {
    sqlx::query_as(
        "SELECT to_status, reason_code FROM app.idp_provisioning_intent_status_event \
          WHERE idp_provisioning_intent_id = $1 ORDER BY version",
    )
    .bind(intent)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

/// (status, last_error, run_at - now() detik) job IdP terbaru niat `intent`.
async fn idp_job_state(w: &World, intent: Uuid) -> (String, Option<String>, f64) {
    sqlx::query_as(
        "SELECT status, last_error, extract(epoch FROM run_at - now())::float8 FROM app.job \
          WHERE job_type LIKE 'idp\\_%' AND payload ->> 'intent_id' = $1 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(intent.hyphenated().to_string())
    .fetch_one(&w.app)
    .await
    .unwrap()
}

fn rejected(reason: &str) -> Vec<(String, Option<String>)> {
    vec![
        ("pending".to_string(), None),
        ("rejected".to_string(), Some(reason.to_string())),
    ]
}

fn pending_only() -> Vec<(String, Option<String>)> {
    vec![("pending".to_string(), None)]
}

// trace: rancangan A32-T14 §3.2, §9 B5a H1, H6; KEPUTUSAN-985, -1034 (NEGATIF, skenario `api` diretas): niat reset
// yang disisipkan langsung tanpa permintaan `executed` ditolak `recovery_not_executed` (niat `rejected`, alasan
// tercatat) tanpa panggilan Keycloak; job `idp_reset_wa_factor` yang menunjuk niat operasi lain gagal
// `job_kind_mismatch` tanpa panggilan Keycloak dan niat itu tidak disentuh (penyimpangan KEPUTUSAN-1034, lihat
// KEPUTUSAN-1050).
// Merah dulu: cadangan/review/a32t14-3-b5a-tautan-merah.log
#[tokio::test]
async fn reset_job_without_an_executed_link_is_rejected_without_keycloak_calls() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let env = reset_env(&w).await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    bind_hr(&w, &env, hr.account_id).await;

    let orphan = injected_reset_intent(&w, hr.account_id).await;
    let out = run_idp_job(&w, &env, orphan).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(
        intent_history(&w, orphan).await,
        rejected("recovery_not_executed")
    );
    assert_eq!(env.kc.calls(), Vec::new(), "tanpa panggilan Keycloak");

    // Job reset yang menunjuk niat `disable_user` (pendaftar `api` diretas): job gagal, niat tetap `pending`.
    let disable = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent (id, account_id, idp_realm, operation, purpose, correlation_id) \
         VALUES ($1, $2, 'korporat', 'disable_user', 'account_deactivation', $3)",
    )
    .bind(disable)
    .bind(hr.account_id)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    intent_event(&w, disable, 1, None, "pending").await;
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) \
         VALUES ($1, 'pending', 1)",
    )
    .bind(disable)
    .execute(&w.app)
    .await
    .unwrap();
    let mut conn = w.app.acquire().await.unwrap();
    platform_jobs::enqueue(
        &mut *conn,
        &platform_jobs::NewJob::new(
            platform_jobs::JobType::new("idp_reset_wa_factor").unwrap(),
            platform_jobs::JobPayload::new()
                .with_id("intent_id", disable)
                .unwrap(),
            SystemClock.now(),
            platform_jobs::MaxAttempts::new(5).unwrap(),
        ),
    )
    .await
    .unwrap();
    drop(conn);
    let out = run_idp_job(&w, &env, disable).await;
    assert!(
        matches!(out, JobOutcome::Fail(ref c) if c.as_str() == "job_kind_mismatch"),
        "{out:?}"
    );
    assert_eq!(intent_history(&w, disable).await, pending_only());
    assert_eq!(env.kc.calls(), Vec::new(), "tanpa panggilan Keycloak");
}

// trace: rancangan A32-T14 §2.2a, §3.2, §9 B5a; KEPUTUSAN-986, -988, -1024 (positif lalu NEGATIF berurutan pada satu
// niat): niat reset dengan permintaan `executed`, pengikatan sah, pengguna aktif, dan `rs_wa_reset_pending` kosong
// atau sama dengan niat ini lulus semua prasyarat dengan hanya GET pengguna dan GET kredensial, lalu ditunda tanpa
// panggilan tulis (B5a belum menulis; KEPUTUSAN-1049); `rs_wa_reset_pending` berisi niat lain yang tidak dikenal =
// `reset_pending_conflict`; job yang diantrekan ulang sesudah niat terminal = `intent_replayed` tanpa panggilan Keycloak
// (H4) dan riwayat tidak bertambah.
// Merah dulu: cadangan/review/a32t14-3-b5a-prasyarat-merah.log
#[tokio::test]
async fn reset_job_passes_preconditions_with_reads_only_then_refuses_conflicts_and_replays() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env(&w).await;
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;

    let out = run_idp_job(&w, &env, intent).await;
    assert_eq!(out, JobOutcome::Deferred(LeaseOutcome::Applied));
    let reads = vec![
        ("GET".to_string(), format!("{KC_USERS}/{user}")),
        ("GET".to_string(), format!("{KC_USERS}/{user}/credentials")),
    ];
    assert_eq!(env.kc.calls(), reads, "hanya baca");
    assert_eq!(intent_history(&w, intent).await, pending_only());
    // Sakelar tulis mati (KEPUTUSAN-1190): batas harian hanya dihitung, tanpa tiket penerimaan.
    let tickets: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app.idp_wa_reset_admission WHERE intent_id = $1")
            .bind(intent)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(tickets, 0, "tanpa reservasi saat sakelar tulis mati");
    let (status, _, wait) = idp_job_state(&w, intent).await;
    assert_eq!(status, "queued");
    assert!(
        (3_000.0..3_700.0).contains(&wait),
        "ditunda satu jam: {wait}"
    );

    // Pengulangan sesudah PUT berhasil (atribut = niat ini): tetap lulus prasyarat.
    env.kc.edit(&user, |u| {
        u.reset_pending = vec![intent.hyphenated().to_string()]
    });
    let out = run_idp_job(&w, &env, intent).await;
    assert_eq!(out, JobOutcome::Deferred(LeaseOutcome::Applied));
    assert_eq!(env.kc.writes(), 0);

    // Pemulihan lain yang tidak dikenal masih menunggu: konflik, tanpa tulis.
    env.kc.edit(&user, |u| {
        u.reset_pending = vec![new_id().hyphenated().to_string()]
    });
    let out = run_idp_job(&w, &env, intent).await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("reset_pending_conflict")
    );
    assert_eq!(env.kc.writes(), 0);

    // H4: job diantrekan ulang sesudah niat terminal: `intent_replayed`, nol panggilan Keycloak, riwayat tetap.
    let before = env.kc.calls().len();
    let out = run_idp_job(&w, &env, intent).await;
    assert!(
        matches!(out, JobOutcome::Fail(ref c) if c.as_str() == "intent_replayed"),
        "{out:?}"
    );
    assert_eq!(env.kc.calls().len(), before, "tanpa panggilan Keycloak");
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("reset_pending_conflict")
    );
}

// trace: rancangan A32-T14 §3.2, §9 B5a H2; KEPUTUSAN-986 (NEGATIF): `account.idp_subject` ditukar ke pengguna
// Keycloak lain (dibuat niat lain) = `idp_binding_mismatch`; pengguna terikat tetapi nonaktif = `idp_user_disabled`;
// keduanya tanpa panggilan tulis.
#[tokio::test]
async fn reset_job_refuses_a_swapped_subject_and_a_disabled_user() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env(&w).await;

    let (intent, owner) = executed_reset(&w, &owner_db).await;
    bind_hr(&w, &env, owner.account_id).await;
    let foreign = new_id().hyphenated().to_string();
    env.kc.put(&foreign, ResetKcUser::bound(new_id()));
    sqlx::query("UPDATE app.account SET idp_subject = $2 WHERE id = $1")
        .bind(owner.account_id)
        .bind(&foreign)
        .execute(&w.app)
        .await
        .unwrap();
    run_idp_job(&w, &env, intent).await;
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("idp_binding_mismatch")
    );

    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;
    env.kc.edit(&user, |u| u.enabled = false);
    run_idp_job(&w, &env, intent).await;
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("idp_user_disabled")
    );
    assert_eq!(env.kc.writes(), 0, "tanpa panggilan tulis");
}

// trace: rancangan A32-T14 §2.2a, §3.2, §9 B5a H7; KEPUTUSAN-1051, -1024 (NEGATIF lalu positif): eksekusi berumur 49 jam
// (jam server `car_execution.created_at`) = `stale_execution` tanpa panggilan Keycloak; lima reset `succeeded` dalam
// 24 jam = job ditunda satu jam dengan log `idp_wa_reset_daily_limit`, niat tetap `pending`, tanpa panggilan Keycloak;
// `rs_wa_reset_pending` berisi pemulihan lama yang sudah `succeeded` dan reenroll-nya final = ditimpa (lulus), yang
// reenroll-nya masih `pending` = `reset_pending_conflict`.
#[tokio::test]
async fn reset_job_honours_the_execution_age_the_daily_limit_and_settled_prior_resets() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env(&w).await;

    // Umur eksekusi 49 jam (persetujuan dimundurkan juga, supaya syarat "persetujuan >= 24 jam sebelum eksekusi"
    // konteks tetap lulus dan yang diuji hanya umur eksekusi).
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    bind_hr(&w, &env, owner.account_id).await;
    let request: Uuid = sqlx::query_scalar(
        "SELECT request_id FROM app.corporate_access_recovery_execution WHERE intent_id = $1",
    )
    .bind(intent)
    .fetch_one(&w.app)
    .await
    .unwrap();
    backdate_approval(&owner_db, request, 80).await;
    let backdate = format!(
        "UPDATE app.corporate_access_recovery_execution SET created_at = now() - interval '49 hours' \
          WHERE intent_id = '{intent}'"
    );
    owner_exec(
        &owner_db,
        &[
            "ALTER TABLE app.corporate_access_recovery_execution DISABLE TRIGGER tg_car_execution_reject_ud",
            "ALTER TABLE app.corporate_access_recovery_execution DISABLE TRIGGER tg_car_execution_server_time",
            &backdate,
            "ALTER TABLE app.corporate_access_recovery_execution ENABLE TRIGGER tg_car_execution_server_time",
            "ALTER TABLE app.corporate_access_recovery_execution ENABLE TRIGGER tg_car_execution_reject_ud",
        ],
    )
    .await;
    run_idp_job(&w, &env, intent).await;
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("stale_execution")
    );
    assert_eq!(env.kc.calls(), Vec::new(), "tanpa panggilan Keycloak");

    // Pemulihan lama akun yang sama: `succeeded`, reenroll masih `pending` (konflik), lalu final (ditimpa).
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;
    let prior = injected_reset_intent(&w, owner.account_id).await;
    intent_event(&w, prior, 2, Some("pending"), "succeeded").await;
    let reenroll = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent \
             (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, 'korporat', 'send_wa_reenroll', 'hr_access_recovery', $3, $4)",
    )
    .bind(reenroll)
    .bind(owner.account_id)
    .bind(prior)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    intent_event(&w, reenroll, 1, None, "pending").await;
    env.kc.edit(&user, |u| {
        u.reset_pending = vec![prior.hyphenated().to_string()]
    });
    run_idp_job(&w, &env, intent).await;
    assert_eq!(
        intent_history(&w, intent).await,
        rejected("reset_pending_conflict")
    );

    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;
    let prior = injected_reset_intent(&w, owner.account_id).await;
    intent_event(&w, prior, 2, Some("pending"), "succeeded").await;
    let reenroll = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent \
             (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, 'korporat', 'send_wa_reenroll', 'hr_access_recovery', $3, $4)",
    )
    .bind(reenroll)
    .bind(owner.account_id)
    .bind(prior)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    intent_event(&w, reenroll, 1, None, "pending").await;
    intent_event(&w, reenroll, 2, Some("pending"), "failed").await;
    env.kc.edit(&user, |u| {
        u.reset_pending = vec![prior.hyphenated().to_string()]
    });
    let out = run_idp_job(&w, &env, intent).await;
    assert_eq!(
        out,
        JobOutcome::Deferred(LeaseOutcome::Applied),
        "pemulihan lama final: ditimpa"
    );
    assert_eq!(intent_history(&w, intent).await, pending_only());

    // Batas harian: dua reset `succeeded` di atas + tiga lagi = 5 dalam 24 jam; niat berikut ditunda tanpa Keycloak.
    for _ in 0..3 {
        let extra = injected_reset_intent(&w, owner.account_id).await;
        intent_event(&w, extra, 2, Some("pending"), "succeeded").await;
    }
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    bind_hr(&w, &env, owner.account_id).await;
    let before = env.kc.calls().len();
    let logs = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(logs.clone()) as Arc<dyn LogSink>,
            Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
        );
    let log_guard = set_default_for_test(layer);
    let out = run_idp_job(&w, &env, intent).await;
    drop(log_guard);
    assert_eq!(out, JobOutcome::Deferred(LeaseOutcome::Applied));
    assert_eq!(env.kc.calls().len(), before, "tanpa panggilan Keycloak");
    assert_eq!(intent_history(&w, intent).await, pending_only());
    let limit: Vec<Value> = logs
        .lines()
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|l| l["message"] == "idp_wa_reset_daily_limit")
        .collect();
    assert_eq!(limit.len(), 1, "log batas harian");
    assert_eq!(limit[0]["intent_id"], intent.hyphenated().to_string());
    assert_eq!(env.kc.writes(), 0, "tanpa panggilan tulis");
    clear_idp_reset_window(&owner_db).await;
}

// ------------------------------------------------------------ worker IdP: urutan tulis reset dan reenroll (B5b, B6)

/// Log JSON proses worker selama `f` berjalan (pola test batas harian di atas).
async fn with_logs<F: std::future::Future>(f: F) -> (F::Output, Vec<Value>) {
    let logs = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(logs.clone()) as Arc<dyn LogSink>,
            Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let out = f.await;
    drop(guard);
    let lines = logs
        .lines()
        .iter()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .collect();
    (out, lines)
}

fn logs_named<'a>(lines: &'a [Value], message: &str) -> Vec<&'a Value> {
    lines.iter().filter(|l| l["message"] == message).collect()
}

/// Panggilan tiruan Keycloak untuk pengguna `user` sebagai "METODE sufiks-path".
fn kc_order(env: &ResetEnv, user: &str) -> Vec<String> {
    let base = format!("{KC_USERS}/{user}");
    env.kc
        .calls()
        .iter()
        .map(|(m, p)| format!("{m} {}", p.strip_prefix(&base).unwrap_or(p)))
        .collect()
}

fn kc_count(env: &ResetEnv, method: &str, suffix: &str) -> usize {
    env.kc
        .calls()
        .iter()
        .filter(|(m, p)| m == method && p.ends_with(suffix))
        .count()
}

/// Pencabutan sesi: (alasan, detik tersisa sampai `expires_at`) per sesi, urut sesuai `sessions`.
async fn revocations(w: &World, sessions: &[String]) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    for s in sessions {
        out.push(
            sqlx::query_as(
                "SELECT reason_code, extract(epoch FROM expires_at - now())::float8 \
                   FROM app.session_revocation WHERE idp_session_id = $1",
            )
            .bind(s)
            .fetch_one(&w.app)
            .await
            .unwrap(),
        );
    }
    out
}

/// Event audit akun `account` beraksi `action` (outbox).
async fn account_events(w: &World, account: Uuid, action: &str) -> Vec<Value> {
    sqlx::query_scalar(
        "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 \
          ORDER BY occurred_at, id",
    )
    .bind(account.hyphenated().to_string())
    .bind(action)
    .fetch_all(&w.relay)
    .await
    .unwrap()
}

/// Niat `send_wa_reenroll` satu-satunya untuk niat asal `origin`.
async fn reenroll_of(w: &World, origin: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar(
        "SELECT id FROM app.idp_provisioning_intent WHERE origin_intent_id = $1 AND operation = 'send_wa_reenroll'",
    )
    .bind(origin)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

async fn admission_tickets(w: &World, intent: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM app.idp_wa_reset_admission WHERE intent_id = $1")
        .bind(intent)
        .fetch_one(&w.app)
        .await
        .unwrap()
}

/// Niat `send_wa_reenroll` asal `origin` yang disisipkan langsung lewat `rs_app` (skenario `api` diretas) beserta status
/// `pending` dan jobnya.
async fn injected_reenroll(w: &World, account: Uuid, origin: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent \
             (id, account_id, idp_realm, operation, purpose, origin_intent_id, correlation_id) \
         VALUES ($1, $2, 'korporat', 'send_wa_reenroll', 'hr_access_recovery', $3, $4)",
    )
    .bind(id)
    .bind(account)
    .bind(origin)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    intent_event(w, id, 1, None, "pending").await;
    sqlx::query(
        "INSERT INTO app.idp_provisioning_intent_state (idp_provisioning_intent_id, status, version) \
         VALUES ($1, 'pending', 1)",
    )
    .bind(id)
    .execute(&w.app)
    .await
    .unwrap();
    let mut conn = w.app.acquire().await.unwrap();
    platform_jobs::enqueue(
        &mut *conn,
        &platform_jobs::NewJob::new(
            platform_jobs::JobType::new("idp_send_wa_reenroll").unwrap(),
            platform_jobs::JobPayload::new()
                .with_id("intent_id", id)
                .unwrap(),
            SystemClock.now(),
            platform_jobs::MaxAttempts::new(5).unwrap(),
        ),
    )
    .await
    .unwrap();
    id
}

/// Niat reset akun `account` yang disisipkan lalu diberi riwayat `succeeded` (asal reenroll yang lulus TD-264).
async fn settled_reset(w: &World, account: Uuid) -> Uuid {
    let origin = injected_reset_intent(w, account).await;
    intent_event(w, origin, 2, Some("pending"), "succeeded").await;
    origin
}

fn succeeded() -> Vec<(String, Option<String>)> {
    vec![
        ("pending".to_string(), None),
        ("succeeded".to_string(), None),
    ]
}

// trace: rancangan A32-T14 §2.5, §3.2, §3.3, §9 B5b dan B6; KEPUTUSAN-987, -1023, -1029, -1191, -1192; review keamanan
// S-2, S-4, S-13 (positif lalu NEGATIF): urutan tulis tepat GET, GET kredensial, PUT daftar izin, GET sesi, DELETE kode
// pemulihan, logout; pencabutan `factor_reset` per sesi tercatat SEBELUM setiap logout dengan TTL 360 detik; logout
// gagal 1 + 3 kali = `Retry`, pencabutan tetap ada; pengulangan sesudah PUT berhasil idempoten lalu selesai dengan
// diff penuh lulus, sesi kosong, niat `succeeded`, E-04 `wa_factor_reset` tanpa nilai nomor/email, tiket penerimaan,
// dan niat + job `idp_send_wa_reenroll`; job reenroll mengirim `[rs-wa-enroll]` 86400 detik lalu E-04
// `wa_reenroll_email_sent`; job reenroll yang diantrekan ulang = `intent_replayed` tanpa panggilan Keycloak.
// Merah dulu: cadangan/review/a32t14-p4-b5b-merah.log, a32t14-p4-b6-merah.log
#[tokio::test]
async fn reset_writes_follow_the_planned_order_then_send_the_reenroll_email() {
    use std::sync::atomic::Ordering as O;
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env_with(&w, true).await;
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;
    let sessions = vec![
        format!("sesi-a-{}", new_id().simple()),
        format!("sesi-b-{}", new_id().simple()),
    ];
    let recovery = env.kc.user(&user).recovery_id.unwrap();
    let create_attr = env.kc.user(&user).intent_attr;
    env.kc.edit(&user, |u| {
        u.sessions = sessions.clone();
        u.phone_pending = vec!["+620000000001".into()];
        u.required_actions = vec!["rs-wa-enroll".into()];
    });

    // Percobaan 1: logout gagal empat kali (satu + tiga ulang cepat).
    env.kc.logout_failures.store(4, O::SeqCst);
    let out = run_idp_job(&w, &env, intent).await;
    assert!(
        matches!(out, JobOutcome::Retry(ref c) if c.as_str() == "keycloak_unavailable"),
        "{out:?}"
    );
    let mut want = vec![
        "GET ".to_string(),
        "GET /credentials".to_string(),
        "PUT ".to_string(),
        "GET /sessions".to_string(),
        format!("DELETE /credentials/{recovery}"),
    ];
    want.extend(std::iter::repeat_n("POST /logout".to_string(), 4));
    assert_eq!(kc_order(&env, &user), want, "urutan tulis §2.5");
    assert_eq!(
        *env.kc.revoked_at_logout.lock().unwrap(),
        vec![2, 2, 2, 2],
        "pencabutan sebelum setiap logout"
    );
    for (reason, left) in revocations(&w, &sessions).await {
        assert_eq!(reason, "factor_reset");
        assert!((300.0..=361.0).contains(&left), "TTL 360 detik: {left}");
    }
    assert_eq!(intent_history(&w, intent).await, pending_only());
    assert_eq!(admission_tickets(&w, intent).await, 1, "tiket penerimaan");
    let u = env.kc.user(&user);
    assert!(u.phone.is_empty() && u.phone_pending.is_empty());
    assert_eq!(u.reset_pending, vec![intent.hyphenated().to_string()]);
    assert_eq!(u.intent_attr, create_attr, "rs_intent_id utuh");
    assert!(u.recovery_id.is_none() && u.required_actions.is_empty());
    assert_eq!(u.sessions.len(), 2, "logout belum berhasil");
    let puts: Vec<Value> = env
        .kc
        .bodies()
        .into_iter()
        .filter(|(m, p, _, _)| m == "PUT" && p == &format!("{KC_USERS}/{user}"))
        .map(|(_, _, _, b)| b)
        .collect();
    assert_eq!(puts.len(), 1);
    let mut keys: Vec<&String> = puts[0].as_object().unwrap().keys().collect();
    keys.sort();
    assert_eq!(
        keys,
        ["attributes", "email", "requiredActions"],
        "badan daftar izin"
    );
    assert_eq!(
        puts[0]["email"],
        json!("hr@example.com"),
        "email disalin dari GET awal"
    );
    assert_eq!(puts[0]["requiredActions"], json!([]));
    let attrs = puts[0]["attributes"].as_object().unwrap();
    assert!(!attrs.contains_key("rs_wa_phone") && !attrs.contains_key("rs_wa_phone_pending"));
    assert_eq!(
        attrs["rs_wa_reset_pending"],
        json!([intent.hyphenated().to_string()])
    );

    // Percobaan 2: pengulangan sesudah PUT berhasil = idempoten, lalu selesai.
    env.kc.clear();
    let out = run_idp_job(&w, &env, intent).await;
    assert_eq!(out, JobOutcome::Completed(LeaseOutcome::Applied));
    assert_eq!(
        kc_order(&env, &user),
        [
            "GET ",
            "GET /credentials",
            "PUT ",
            "GET /sessions",
            "POST /logout",
            "GET ",
            "GET /sessions"
        ],
        "tanpa DELETE kedua (kode pemulihan sudah hilang)"
    );
    assert_eq!(*env.kc.revoked_at_logout.lock().unwrap(), vec![2]);
    assert!(env.kc.user(&user).sessions.is_empty());
    assert_eq!(intent_history(&w, intent).await, succeeded());
    assert_eq!(admission_tickets(&w, intent).await, 1, "tiket tidak ganda");
    let events = account_events(&w, owner.account_id, "wa_factor_reset").await;
    assert_eq!(events.len(), 1);
    audit_support::assert_event_complete(&events[0], "e_04");
    let shown = events[0].to_string();
    for name in [
        "rs_wa_phone",
        "backup_codes",
        "idp_sessions",
        "rs_wa_reset_pending",
    ] {
        assert!(shown.contains(name), "{name}: {shown}");
    }
    assert!(
        !shown.contains("+6200") && !shown.contains("hr@example.com"),
        "{shown}"
    );
    let reenroll = reenroll_of(&w, intent).await;
    assert_eq!(reenroll.len(), 1, "satu niat reenroll");
    let reenroll = reenroll[0];
    assert_eq!(intent_history(&w, reenroll).await, pending_only());
    let job_type: String = sqlx::query_scalar(
        "SELECT job_type FROM app.job WHERE payload ->> 'intent_id' = $1 AND status = 'queued'",
    )
    .bind(reenroll.hyphenated().to_string())
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(job_type, "idp_send_wa_reenroll");

    // B6: email daftar ulang.
    env.kc.clear();
    let out = run_idp_job(&w, &env, reenroll).await;
    assert_eq!(out, JobOutcome::Completed(LeaseOutcome::Applied));
    assert_eq!(
        kc_order(&env, &user),
        ["GET ", "PUT /execute-actions-email"]
    );
    let sent = env.kc.bodies();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].2.as_deref(), Some("lifespan=86400"));
    assert_eq!(sent[0].3, json!(["rs-wa-enroll"]));
    assert_eq!(intent_history(&w, reenroll).await, succeeded());
    let events = account_events(&w, owner.account_id, "wa_reenroll_email_sent").await;
    assert_eq!(events.len(), 1);
    audit_support::assert_event_complete(&events[0], "e_04");

    // Job reenroll diantrekan ulang sesudah terminal: `intent_replayed`, nol panggilan Keycloak.
    env.kc.clear();
    let out = run_idp_job(&w, &env, reenroll).await;
    assert!(
        matches!(out, JobOutcome::Fail(ref c) if c.as_str() == "intent_replayed"),
        "{out:?}"
    );
    assert!(env.kc.calls().is_empty());
    assert_eq!(intent_history(&w, reenroll).await, succeeded());
}

// trace: rancangan A32-T14 §2.5 langkah 8, §9 B5b; KEPUTUSAN-987; review keamanan S-2 (NEGATIF): email atau `enabled`
// berubah di antara GET awal dan GET verifikasi = niat `failed` `reset_lost_update`, security log
// `idp_reset_lost_update` berisi NAMA kunci saja, satu PUT (tanpa tulis ulang), tanpa niat reenroll, E-10
// `wa_factor_reset_refused`.
// Merah dulu: cadangan/review/a32t14-p4-b5b-merah.log
#[tokio::test]
async fn reset_lost_update_fails_permanently_without_rewriting() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    let env = reset_env_with(&w, true).await;
    for (tamper, key) in [
        (KcTamper::EmailChanged, "email"),
        (KcTamper::Disabled, "enabled"),
    ] {
        clear_idp_reset_window(&owner_db).await;
        env.kc.clear();
        let (intent, owner) = executed_reset(&w, &owner_db).await;
        let user = bind_hr(&w, &env, owner.account_id).await;
        *env.kc.tamper.lock().unwrap() = tamper;
        let (out, lines) = with_logs(run_idp_job(&w, &env, intent)).await;
        *env.kc.tamper.lock().unwrap() = KcTamper::None;
        assert!(
            matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, ref c) if c.as_str() == "reset_lost_update"),
            "{key}: {out:?}"
        );
        assert_eq!(
            intent_history(&w, intent).await,
            vec![
                ("pending".to_string(), None),
                ("failed".to_string(), Some("reset_lost_update".to_string()))
            ]
        );
        assert_eq!(kc_count(&env, "PUT", &user), 1, "tanpa tulis ulang");
        assert!(reenroll_of(&w, intent).await.is_empty(), "tanpa reenroll");
        let lost = logs_named(&lines, "idp_reset_lost_update");
        assert_eq!(lost.len(), 1, "{key}");
        assert_eq!(lost[0]["intent_id"], intent.hyphenated().to_string());
        assert_eq!(lost[0]["security_relevant"], true);
        let shown = lost[0].to_string();
        assert!(shown.contains(key), "{shown}");
        assert!(
            !shown.contains("lain@example.com") && !shown.contains("+6200"),
            "{shown}"
        );
        let refused = account_events(&w, owner.account_id, "wa_factor_reset_refused").await;
        assert_eq!(refused.len(), 1);
        audit_support::assert_event_complete(&refused[0], "e_10");
    }
}

// trace: rancangan A32-T14 §2.5 langkah 8, §11.2, §9 B5b (NEGATIF): sesi Keycloak yang tersisa sesudah logout = job
// `Retry` `idp_sessions_remaining` dan niat tetap `pending`; security log `idp_wa_reset_sessions_remaining` baru ditulis
// mulai percobaan job ke-3.
// Merah dulu: cadangan/review/a32t14-p4-b5b-merah.log
#[tokio::test]
async fn sessions_remaining_after_logout_retry_and_alert_from_the_third_attempt() {
    use std::sync::atomic::Ordering as O;
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env_with(&w, true).await;
    let (intent, owner) = executed_reset(&w, &owner_db).await;
    let user = bind_hr(&w, &env, owner.account_id).await;
    let sid = format!("sesi-sisa-{}", new_id().simple());
    env.kc.edit(&user, |u| u.sessions = vec![sid.clone()]);
    env.kc.keep_sessions.store(true, O::SeqCst);
    for attempt in 1..=3 {
        let (out, lines) = with_logs(run_idp_job(&w, &env, intent)).await;
        assert!(
            matches!(out, JobOutcome::Retry(ref c) if c.as_str() == "idp_sessions_remaining"),
            "percobaan {attempt}: {out:?}"
        );
        let alerts = logs_named(&lines, "idp_wa_reset_sessions_remaining");
        assert_eq!(
            alerts.len(),
            usize::from(attempt == 3),
            "percobaan {attempt}"
        );
        if let Some(a) = alerts.first() {
            assert_eq!(a["intent_id"], intent.hyphenated().to_string());
            assert_eq!(a["security_relevant"], true);
        }
    }
    env.kc.keep_sessions.store(false, O::SeqCst);
    assert_eq!(intent_history(&w, intent).await, pending_only());
    assert_eq!(revocations(&w, &[sid]).await[0].0, "factor_reset");
}

// trace: rancangan A32-T14 §3.2 "Batas harian lapis IdP", §9 B5b; KEPUTUSAN-1191, TD-259; review DBA D1, review
// keamanan L-C (NEGATIF lalu positif): empat reset `succeeded` dalam 24 jam + satu reset yang sudah diterima tetapi
// belum selesai (tiket penerimaan, logout gagal) = lima; reset berikutnya ditunda tanpa panggilan Keycloak walaupun
// belum ada hasil `succeeded` kelima (sebelum TD-259 ditutup: lolos); reset yang sudah bertiket tetap diterima sebagai
// lanjutan dan selesai.
// Merah dulu: cadangan/review/a32t14-p4-b5b-merah.log
#[tokio::test]
async fn daily_limit_counts_admitted_resets_that_have_not_finished() {
    use std::sync::atomic::Ordering as O;
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env_with(&w, true).await;
    let (first, owner_a) = executed_reset(&w, &owner_db).await;
    let user_a = bind_hr(&w, &env, owner_a.account_id).await;
    for _ in 0..4 {
        let extra = injected_reset_intent(&w, owner_a.account_id).await;
        intent_event(&w, extra, 2, Some("pending"), "succeeded").await;
    }
    env.kc.logout_failures.store(4, O::SeqCst);
    let out = run_idp_job(&w, &env, first).await;
    assert!(matches!(out, JobOutcome::Retry(_)), "{out:?}");
    assert_eq!(admission_tickets(&w, first).await, 1);

    let (second, owner_b) = executed_reset(&w, &owner_db).await;
    bind_hr(&w, &env, owner_b.account_id).await;
    env.kc.clear();
    let out = run_idp_job(&w, &env, second).await;
    assert_eq!(out, JobOutcome::Deferred(LeaseOutcome::Applied));
    assert!(env.kc.calls().is_empty(), "tanpa panggilan Keycloak");
    assert_eq!(admission_tickets(&w, second).await, 0);
    assert_eq!(intent_history(&w, second).await, pending_only());

    // Lanjutan niat yang sudah bertiket: diterima walau jendela penuh, lalu selesai.
    let out = run_idp_job(&w, &env, first).await;
    assert_eq!(out, JobOutcome::Completed(LeaseOutcome::Applied));
    assert_eq!(intent_history(&w, first).await, succeeded());
    assert!(env.kc.user(&user_a).sessions.is_empty());
    clear_idp_reset_window(&owner_db).await;
}

// trace: rancangan A32-T14 §3.2, §9 B5a/B5b; review kode B5a (catatan `recovery_link_mismatch` lewat worker),
// KEPUTUSAN-985 (NEGATIF, lapis kedua di belakang FK komposit): tautan eksekusi yang menunjuk niat akun lain (FK
// `fk_car_execution_intent_id_hr_account_id` dilepas sesaat oleh pemilik skema untuk test ini lalu dipasang dan
// divalidasi ulang) = niat `rejected` `recovery_link_mismatch` tanpa panggilan Keycloak.
#[tokio::test]
async fn reset_job_refuses_an_execution_link_to_another_account() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_idp_reset_window(&owner_db).await;
    let env = reset_env_with(&w, true).await;
    let (linked, owner) = executed_reset(&w, &owner_db).await;
    bind_hr(&w, &env, owner.account_id).await;
    let client = w.client().await;
    let other = w.hr(client).await;
    bind_hr(&w, &env, other.account_id).await;
    let foreign = injected_reset_intent(&w, other.account_id).await;
    let swap = |from: Uuid, to: Uuid| {
        format!(
            "UPDATE app.corporate_access_recovery_execution SET intent_id = '{to}' WHERE intent_id = '{from}'"
        )
    };
    let to_foreign = swap(linked, foreign);
    owner_exec(
        &owner_db,
        &[
            "ALTER TABLE app.corporate_access_recovery_execution DROP CONSTRAINT fk_car_execution_intent_id_hr_account_id",
            "ALTER TABLE app.corporate_access_recovery_execution DISABLE TRIGGER tg_car_execution_reject_ud",
            &to_foreign,
            "ALTER TABLE app.corporate_access_recovery_execution ENABLE TRIGGER tg_car_execution_reject_ud",
            "ALTER TABLE app.corporate_access_recovery_execution ADD CONSTRAINT fk_car_execution_intent_id_hr_account_id \
               FOREIGN KEY (intent_id, hr_account_id) REFERENCES app.idp_provisioning_intent (id, account_id) NOT VALID",
        ],
    )
    .await;
    let out = run_idp_job(&w, &env, foreign).await;
    let back = swap(foreign, linked);
    owner_exec(
        &owner_db,
        &[
            "ALTER TABLE app.corporate_access_recovery_execution DISABLE TRIGGER tg_car_execution_reject_ud",
            &back,
            "ALTER TABLE app.corporate_access_recovery_execution ENABLE TRIGGER tg_car_execution_reject_ud",
            "ALTER TABLE app.corporate_access_recovery_execution VALIDATE CONSTRAINT fk_car_execution_intent_id_hr_account_id",
        ],
    )
    .await;
    assert!(
        matches!(out, JobOutcome::FailedInTx(LeaseOutcome::Applied, _)),
        "{out:?}"
    );
    assert_eq!(
        intent_history(&w, foreign).await,
        rejected("recovery_link_mismatch")
    );
    assert!(env.kc.calls().is_empty(), "tanpa panggilan Keycloak");
}

// trace: rancangan A32-T14 §3.3, §9 B6 H8; KEPUTUSAN-990, TD-264 (NEGATIF, skenario `api` diretas): niat reenroll yang
// disisipkan langsung ditolak tanpa `execute-actions-email` bila niat asal belum `succeeded` (H8), bukan niat
// `reset_wa_factor`, `rs_wa_reset_pending` Keycloak kosong atau berisi niat lain, atau nomor WhatsApp terverifikasi
// masih ada; riwayat terminal = `intent_replayed`; semua prasyarat lulus dengan sakelar tulis mati = ditunda tanpa email.
// Merah dulu: cadangan/review/a32t14-p4-b6-merah.log
#[tokio::test]
async fn reenroll_job_refuses_without_a_settled_reset_and_sends_no_email() {
    let _guard = WORKER_LOCK.lock().await;
    let w = world().await;
    let env = reset_env_with(&w, true).await;
    let client = w.client().await;
    let hr = w.hr(client).await;
    let user = bind_hr(&w, &env, hr.account_id).await;
    let create: Uuid = env.kc.user(&user).intent_attr[0].parse().unwrap();
    let emails = |env: &ResetEnv| kc_count(env, "PUT", "/execute-actions-email");

    // H8: niat asal reset masih `pending`.
    let origin = injected_reset_intent(&w, hr.account_id).await;
    let r = injected_reenroll(&w, hr.account_id, origin).await;
    run_idp_job(&w, &env, r).await;
    assert_eq!(intent_history(&w, r).await, rejected("origin_state"));
    // Niat asal bukan reset (niat create_user akun ini).
    let r = injected_reenroll(&w, hr.account_id, create).await;
    run_idp_job(&w, &env, r).await;
    assert_eq!(intent_history(&w, r).await, rejected("origin_state"));
    assert!(
        env.kc.calls().is_empty(),
        "prasyarat DB: tanpa panggilan Keycloak"
    );

    // Atribut Keycloak kosong, berisi niat lain, lalu nomor masih ada.
    env.kc.edit(&user, |u| u.phone.clear());
    for (pending, phone, reason) in [
        ("kosong", false, "reenroll_pending_mismatch"),
        ("niat lain", false, "reenroll_pending_mismatch"),
        ("niat asal", true, "wa_phone_present"),
    ] {
        let origin = settled_reset(&w, hr.account_id).await;
        env.kc.edit(&user, |u| {
            u.reset_pending = match pending {
                "kosong" => Vec::new(),
                "niat asal" => vec![origin.hyphenated().to_string()],
                _ => vec![new_id().hyphenated().to_string()],
            };
            u.phone = if phone {
                vec!["+620000000000".into()]
            } else {
                Vec::new()
            };
        });
        let r = injected_reenroll(&w, hr.account_id, origin).await;
        run_idp_job(&w, &env, r).await;
        assert_eq!(intent_history(&w, r).await, rejected(reason), "{reason}");
        // Riwayat terminal: job ulang = `intent_replayed`.
        let before = env.kc.calls().len();
        let out = run_idp_job(&w, &env, r).await;
        assert!(
            matches!(out, JobOutcome::Fail(ref c) if c.as_str() == "intent_replayed"),
            "{out:?}"
        );
        assert_eq!(env.kc.calls().len(), before);
    }
    assert_eq!(emails(&env), 0, "nol execute-actions-email");

    // Semua prasyarat lulus tetapi sakelar tulis mati (perakitan production sampai B8a): ditunda tanpa email.
    let off = reset_env(&w).await;
    off.kc.put(&user, env.kc.user(&user));
    let origin = settled_reset(&w, hr.account_id).await;
    off.kc.edit(&user, |u| {
        u.reset_pending = vec![origin.hyphenated().to_string()];
        u.phone.clear();
    });
    let r = injected_reenroll(&w, hr.account_id, origin).await;
    let out = run_idp_job(&w, &off, r).await;
    assert_eq!(out, JobOutcome::Deferred(LeaseOutcome::Applied));
    assert_eq!(intent_history(&w, r).await, pending_only());
    assert_eq!(emails(&off), 0);
    assert_eq!(off.kc.writes(), 0);
}

// ------------------------------------------------------------ pemberitahuan pemulihan (A32-T14 B8a, B8b)

/// Satu job pemberitahuan dijalankan pada satu waktu (job dipilih lewat `run_at` paling awal).
static NOTICE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const CANCEL_BASE: &str = "https://korporat.example.test/bantuan-akses/batal";

/// Tiruan SES: mencatat (alamat, teks) yang diserahkan; `fail_once` = alamat yang ditolak sementara satu kali.
#[derive(Default)]
struct FakeMailer {
    sent: std::sync::Mutex<Vec<(String, String)>>,
    fail_once: std::sync::Mutex<Option<String>>,
}

impl FakeMailer {
    fn sent(&self) -> Vec<(String, String)> {
        self.sent.lock().unwrap().clone()
    }
    fn to(&self, address: &str) -> Vec<String> {
        self.sent()
            .into_iter()
            .filter(|(a, _)| a == address)
            .map(|(_, t)| t)
            .collect()
    }
}

impl RecoveryNoticeMailer for FakeMailer {
    fn send<'a>(
        &'a self,
        to: &'a foundation::Sensitive<String>,
        message: &'a RecoveryNoticeMessage,
    ) -> NoticeMailFuture<'a> {
        Box::pin(async move {
            {
                let mut fail = self.fail_once.lock().unwrap();
                if fail.as_deref() == Some(to.expose().as_str()) {
                    *fail = None;
                    return Err(NoticeMailError::Temporary);
                }
            }
            assert_eq!(message.subject(), NOTICE_SUBJECT);
            self.sent
                .lock()
                .unwrap()
                .push((to.expose().clone(), message.text().to_owned()));
            Ok(())
        })
    }
}

fn notice_jobs(w: &World, env: &ResetEnv, mailer: &Arc<FakeMailer>) -> RecoveryNoticeJobs {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let addresses: Arc<dyn BoundEmailReader> = Arc::new(KeycloakBoundEmails::new(
        w.app.clone(),
        Arc::clone(&env.admin),
        Arc::clone(&clock),
    ));
    RecoveryNoticeJobs::new(
        w.app.clone(),
        Arc::clone(mailer) as Arc<dyn RecoveryNoticeMailer>,
        addresses,
        clock,
        RecoveryNoticeSettings::new(
            RecoveryTimings::MINIMUM,
            CancelUrl::parse(CANCEL_BASE, false).unwrap(),
        ),
    )
    .unwrap()
}

/// Job pemberitahuan terbaru permintaan untuk `kind`.
async fn notice_job_id(w: &World, request: Uuid, kind: &str) -> Uuid {
    sqlx::query_scalar(
        "SELECT id FROM app.job WHERE job_type = 'corporate_recovery_notice' AND payload ->> 'request_id' = $1 \
            AND payload ->> 'kind' = $2 ORDER BY created_at DESC LIMIT 1",
    )
    .bind(request.hyphenated().to_string())
    .bind(kind)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Menjalankan job pemberitahuan `job` (apa pun statusnya, dibuat antre dan paling awal jatuh tempo).
async fn run_notice_job(w: &World, jobs: &RecoveryNoticeJobs, job: Uuid) -> JobOutcome {
    sqlx::query(
        "UPDATE app.job SET status = 'queued', run_at = '2000-01-01T00:00:00Z', locked_by = NULL, \
                locked_until = NULL, finished_at = NULL WHERE id = $1",
    )
    .bind(job)
    .execute(&w.app)
    .await
    .unwrap();
    let types = RecoveryNoticeJobs::job_types().unwrap();
    let mut claimed = claim(
        &w.app,
        &ClaimRequest {
            worker: &WorkerId::new("corporate_recovery_notice_worker").unwrap(),
            job_types: &types,
            limit: 1,
            lease: time::Duration::seconds(300),
        },
        &SystemClock,
    )
    .await
    .unwrap();
    let c = claimed.pop().expect("job pemberitahuan jatuh tempo");
    assert_eq!(c.id().as_uuid(), job, "job yang dituju");
    jobs.handle(c).await
}

/// Mengikat `account` ke pengguna tiruan Keycloak dengan alamat `email`.
async fn bind_hr_email(w: &World, env: &ResetEnv, account: Uuid, email: &str) -> String {
    let user = bind_hr(w, env, account).await;
    env.kc.edit(&user, |u| u.email = email.to_owned());
    user
}

/// Baris pengiriman: (jenis, penerima, terkirim).
async fn deliveries(w: &World, request: Uuid) -> Vec<(String, Uuid, bool)> {
    sqlx::query_as(
        "SELECT kind, recipient_account_id, sent_at IS NOT NULL FROM app.corporate_access_recovery_notice_delivery \
          WHERE request_id = $1 ORDER BY kind, recipient_account_id",
    )
    .bind(request)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

async fn cancel_tokens(w: &World, request: Uuid) -> Vec<time::OffsetDateTime> {
    sqlx::query_scalar(
        "SELECT expires_at FROM app.corporate_access_recovery_cancel_token WHERE request_id = $1 ORDER BY created_at",
    )
    .bind(request)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

fn token_in(text: &str) -> String {
    let start = text.find("#t=").expect("tautan batal") + 3;
    text[start..]
        .split(char::is_whitespace)
        .next()
        .unwrap()
        .to_owned()
}

fn outcome_code(o: &JobOutcome) -> String {
    format!("{o:?}")
}

// trace: KEPUTUSAN-994 (dikoreksi, TD-263), KEPUTUSAN-1240, -1006, rancangan A32-T14 §4.1-§4.3, review keamanan S-6
// (NEGATIF dan positif): penerima `request_created`/`request_approved` = pemilik + HR aktif lain perusahaan yang sama;
// HR perusahaan lain dan HR `pending_activation` tidak menerima; alamat dari Keycloak terikat walau `account.email`
// diubah; email pemilik memuat tautan fragmen dengan masa berlaku per jenis; HR lain tanpa tautan; token dan alamat
// tidak di log; job yang dijalankan ulang tidak mengirim ulang
// Merah dulu: cadangan/review/a32t14-p5-b8-notice-mutasi-merah.log (mutasi matriks)
#[tokio::test]
async fn notice_recipients_follow_the_matrix_and_addresses_come_from_keycloak() {
    let _guard = NOTICE_LOCK.lock().await;
    let w = world().await;
    let env = reset_env(&w).await;
    let (request, client, owner, peer) = approved_j1_unnotified(&w).await;
    let pending = w.hr(client).await;
    sqlx::query("UPDATE app.account SET status = 'pending_activation' WHERE id = $1")
        .bind(pending.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let other_client = w.client().await;
    let outsider = w.hr(other_client).await;
    let owner_kc = format!("pemilik-{}@example.test", random_hex(4));
    let peer_kc = format!("rekan-{}@example.test", random_hex(4));
    bind_hr_email(&w, &env, owner.account_id, &owner_kc).await;
    bind_hr_email(&w, &env, peer.account_id, &peer_kc).await;
    bind_hr_email(&w, &env, pending.account_id, "tertunda@example.test").await;
    bind_hr_email(&w, &env, outsider.account_id, "luar@example.test").await;
    // Alamat aplikasi pemilik dialihkan: pemberitahuan tetap ke alamat Keycloak (S-6).
    sqlx::query("UPDATE app.account SET email = 'dialihkan@example.test' WHERE id = $1")
        .bind(owner.account_id)
        .execute(&w.app)
        .await
        .unwrap();
    let mailer = Arc::new(FakeMailer::default());
    let jobs = notice_jobs(&w, &env, &mailer);

    let created = notice_job_id(&w, request, "request_created").await;
    let (out, lines) = with_logs(run_notice_job(&w, &jobs, created)).await;
    assert_eq!(outcome_code(&out), "Succeeded");
    let mut to: Vec<String> = mailer.sent().into_iter().map(|(a, _)| a).collect();
    to.sort();
    let mut expected = vec![owner_kc.clone(), peer_kc.clone()];
    expected.sort();
    assert_eq!(to, expected, "pemilik dan HR aktif lain saja");
    let owner_text = mailer.to(&owner_kc).pop().unwrap();
    assert!(
        owner_text.contains(&format!("{CANCEL_BASE}#t=")),
        "{owner_text}"
    );
    let peer_text = mailer.to(&peer_kc).pop().unwrap();
    assert!(
        !peer_text.contains("#t=") && !peer_text.contains("http"),
        "{peer_text}"
    );
    let token = token_in(&owner_text);
    assert!(token.len() >= 40, "token acak");
    let logged = serde_json::to_string(&lines).unwrap();
    for secret in [&token, &owner_kc, &peer_kc] {
        assert!(!logged.contains(secret.as_str()), "rahasia di log");
    }
    let sent_logs = logs_named(&lines, NOTICE_LOG_SENT);
    assert_eq!(sent_logs.len(), 1);
    assert_eq!(sent_logs[0]["kind"], "request_created");
    assert_eq!(sent_logs[0]["sent"], 2);
    // Token `request_created` berlaku sampai request.created_at + kedaluwarsa (KEPUTUSAN-1240).
    let request_created_at: time::OffsetDateTime = sqlx::query_scalar(
        "SELECT created_at FROM app.corporate_access_recovery_request WHERE id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let tokens = cancel_tokens(&w, request).await;
    assert_eq!(tokens.len(), 1);
    assert_eq!(
        tokens[0],
        request_created_at + RecoveryTimings::MINIMUM.expiry
    );

    // Persetujuan: pemilik (tautan baru) dan HR aktif lain (tanpa tautan).
    let approved = notice_job_id(&w, request, "request_approved").await;
    let out = run_notice_job(&w, &jobs, approved).await;
    assert_eq!(outcome_code(&out), "Succeeded");
    assert_eq!(mailer.to(&owner_kc).len(), 2);
    assert_eq!(mailer.to(&peer_kc).len(), 2);
    let owner_approved = mailer.to(&owner_kc).pop().unwrap();
    assert_ne!(token_in(&owner_approved), token, "token per jenis");
    assert!(!mailer.to(&peer_kc).pop().unwrap().contains("#t="));
    let approval_created_at: time::OffsetDateTime = sqlx::query_scalar(
        "SELECT created_at FROM app.corporate_access_recovery_approval WHERE request_id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let tokens = cancel_tokens(&w, request).await;
    assert_eq!(tokens.len(), 2);
    assert_eq!(
        tokens[1],
        approval_created_at + RecoveryTimings::MINIMUM.waiting + APPROVED_TOKEN_GRACE
    );
    let rows = deliveries(&w, request).await;
    assert_eq!(rows.len(), 4, "dua jenis x dua penerima");
    assert!(rows.iter().all(|d| d.2));

    // Dijalankan ulang (at-least-once): tidak ada email atau token baru.
    let out = run_notice_job(&w, &jobs, created).await;
    assert_eq!(outcome_code(&out), "Succeeded");
    assert_eq!(mailer.sent().len(), 4);
    assert_eq!(cancel_tokens(&w, request).await.len(), 2);
    assert!(mailer.to("dialihkan@example.test").is_empty());
    assert!(mailer.to("tertunda@example.test").is_empty());
    assert!(mailer.to("luar@example.test").is_empty());
}

// trace: rancangan A32-T14 §4.3 butir 1-2, H9, review keamanan S-6 (NEGATIF): `kind` di luar daftar tertutup (termasuk
// `peer_rejected` lama), muatan dengan kunci tambahan, dan `kind` yang tidak sesuai riwayat status = job `failed` dengan
// security log, tanpa email dan tanpa baris pengiriman
// Merah dulu: cadangan/review/a32t14-p5-b8-notice-mutasi-merah.log (mutasi konsistensi kind)
#[tokio::test]
async fn notice_jobs_with_unknown_kind_extra_keys_or_a_mismatched_kind_fail_without_sending() {
    let _guard = NOTICE_LOCK.lock().await;
    let w = world().await;
    let env = reset_env(&w).await;
    let (request, _client, owner, peer) = approved_j1_unnotified(&w).await;
    bind_hr_email(&w, &env, owner.account_id, "pemilik-neg@example.test").await;
    bind_hr_email(&w, &env, peer.account_id, "rekan-neg@example.test").await;
    let mailer = Arc::new(FakeMailer::default());
    let jobs = notice_jobs(&w, &env, &mailer);
    let base = |kind: &str| {
        JobPayload::new()
            .with_code("kind", kind)
            .unwrap()
            .with_id("request_id", request)
            .unwrap()
    };
    let cases = [
        ("unknown_kind", base("request_unknown"), "invalid_payload"),
        (
            "legacy_peer_rejected",
            base("peer_rejected"),
            "invalid_payload",
        ),
        (
            "extra_key",
            base("request_created").with_code("extra", "x").unwrap(),
            "invalid_payload",
        ),
        (
            "missing_request",
            JobPayload::new()
                .with_code("kind", "request_created")
                .unwrap(),
            "invalid_payload",
        ),
        // Permintaan `approved` belum pernah dieksekusi atau dibatalkan.
        (
            "executed_mismatch",
            base("request_executed"),
            "kind_state_mismatch",
        ),
        (
            "cancelled_mismatch",
            base("request_cancelled"),
            "kind_state_mismatch",
        ),
        (
            "unknown_request",
            JobPayload::new()
                .with_code("kind", "request_created")
                .unwrap()
                .with_id("request_id", new_id())
                .unwrap(),
            "kind_state_mismatch",
        ),
    ];
    for (label, payload, reason) in cases {
        let job = NewJob::new(
            JobType::new("corporate_recovery_notice").unwrap(),
            payload,
            SystemClock.now(),
            MaxAttempts::new(3).unwrap(),
        );
        let id = match enqueue(&w.app, &job).await.unwrap() {
            EnqueueOutcome::Enqueued(id) => id.as_uuid(),
            EnqueueOutcome::Duplicate => panic!("tanpa kunci dedupe"),
        };
        let (out, lines) = with_logs(run_notice_job(&w, &jobs, id)).await;
        assert!(
            matches!(&out, JobOutcome::Fail(c) if c.as_str() == reason),
            "{label}: {out:?}"
        );
        let failed = logs_named(&lines, NOTICE_LOG_FAILED);
        assert_eq!(failed.len(), 1, "{label}");
        assert_eq!(failed[0]["reason"], reason, "{label}");
        assert_eq!(failed[0]["security_relevant"], true, "{label}");
    }
    assert!(mailer.sent().is_empty());
    assert!(deliveries(&w, request).await.is_empty());
    assert!(cancel_tokens(&w, request).await.is_empty());
}

// trace: rancangan A32-T14 §4.1 "Sumber alamat", B8b, KEPUTUSAN-1025 (NEGATIF): pemilik tanpa pengikatan Keycloak atau
// pengguna Keycloak tanpa email = dicoba ulang dan email pemilik tetap belum terkirim (eksekusi tertahan), HR lain tetap
// dikirimi; SES menolak sementara = `Retry`, lalu percobaan ulang mengirim ke penerima yang tersisa saja
#[tokio::test]
async fn notice_retries_on_missing_owner_address_and_temporary_ses_failure_without_duplicates() {
    let _guard = NOTICE_LOCK.lock().await;
    let w = world().await;
    let env = reset_env(&w).await;
    let (request, _client, owner, peer) = approved_j1_unnotified(&w).await;
    let peer_kc = format!("rekan-{}@example.test", random_hex(4));
    bind_hr_email(&w, &env, peer.account_id, &peer_kc).await;
    let mailer = Arc::new(FakeMailer::default());
    let jobs = notice_jobs(&w, &env, &mailer);
    let created = notice_job_id(&w, request, "request_created").await;
    let retry_reason = |o: &JobOutcome| match o {
        JobOutcome::Retry(c) => c.as_str().to_owned(),
        other => panic!("bukan Retry: {other:?}"),
    };

    // Pemilik belum terikat (tanpa niat `create_user` sukses): tidak dikirim ke `account.email`.
    let (out, lines) = with_logs(run_notice_job(&w, &jobs, created)).await;
    assert_eq!(retry_reason(&out), "address_not_bound");
    assert_eq!(mailer.to(&peer_kc).len(), 1);
    assert!(mailer.to(&owner.email).is_empty(), "bukan alamat aplikasi");
    let failed = logs_named(&lines, NOTICE_LOG_FAILED);
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["owner_unsent"], true);
    assert!(cancel_tokens(&w, request).await.is_empty(), "tanpa token");
    assert!(deliveries(&w, request).await.contains(&(
        "request_created".to_owned(),
        owner.account_id,
        false
    )));

    // Terikat tetapi pengguna Keycloak tanpa email: tetap dicoba ulang.
    let owner_user = bind_hr(&w, &env, owner.account_id).await;
    env.kc.edit(&owner_user, |u| u.email = String::new());
    let out = run_notice_job(&w, &jobs, created).await;
    retry_reason(&out);
    assert_eq!(mailer.sent().len(), 1, "HR lain tidak dikirim ulang");

    // Alamat ada, SES menolak sementara satu kali: `Retry`; percobaan berikut mengirim sekali ke pemilik saja.
    let owner_kc = format!("pemilik-{}@example.test", random_hex(4));
    env.kc.edit(&owner_user, |u| u.email = owner_kc.clone());
    *mailer.fail_once.lock().unwrap() = Some(owner_kc.clone());
    let out = run_notice_job(&w, &jobs, created).await;
    assert_eq!(retry_reason(&out), "mail_temporary");
    assert!(mailer.to(&owner_kc).is_empty());
    let out = run_notice_job(&w, &jobs, created).await;
    assert_eq!(outcome_code(&out), "Succeeded");
    assert_eq!(mailer.to(&owner_kc).len(), 1);
    assert_eq!(mailer.to(&peer_kc).len(), 1, "tanpa duplikat");
    assert!(deliveries(&w, request).await.iter().all(|d| d.2));
}

// trace: KEPUTUSAN-1025, rancangan A32-T14 §3.2, §4.1, B8a (NEGATIF lalu positif, satu kunci worker): eksekusi ditunda
// (`owner_notice_unsent`, tanpa transisi dan tanpa niat reset) selama email pemilik `request_created` atau
// `request_approved` belum tercatat terkirim, termasuk bila hanya HR lain yang sudah terkirim; konteks reset lapis IdP
// juga menolak tanpa prasyarat itu; email `request_executed` ke pemilik dan HR lain tanpa tautan atau token baru
// Merah dulu: cadangan/review/a32t14-p5-b8a-prasyarat-merah.log (prasyarat memerahkan 13 test eksekusi lama)
#[tokio::test]
async fn execution_waits_for_the_owner_notices_and_the_executed_notice_carries_no_link() {
    let _guard = WORKER_LOCK.lock().await;
    let _notice = NOTICE_LOCK.lock().await;
    let w = world().await;
    let owner_db = owner_pool().await;
    flag_on_since(&w, &owner_db, 48).await;
    clear_daily_window(&owner_db).await;
    let (request, _client, owner, peer) = approved_j1_unnotified(&w).await;
    backdate_approval(&owner_db, request, 25).await;
    let skipped = |lines: &[Value]| {
        lines
            .iter()
            .filter(|l| {
                l["message"] == "corporate_recovery_execute_skipped"
                    && l["request_id"] == request.hyphenated().to_string()
            })
            .map(|l| l["reason"].clone())
            .collect::<Vec<_>>()
    };

    // Tanpa email pemilik sama sekali.
    make_due(&w, request).await;
    let (_, lines) = with_logs(recovery_round(&w.app, &SystemClock, &worker_settings(true))).await;
    assert_eq!(skipped(&lines), vec![json!("owner_notice_unsent")]);
    assert_eq!(w.status(request).await, "approved");
    assert_eq!(execute_job(&w, request).await.0, "queued");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);

    // Hanya `request_created` pemilik, dan kedua jenis untuk HR lain: tetap ditunda.
    mark_owner_notices(&w, request, owner.account_id, &["request_created"]).await;
    mark_owner_notices(
        &w,
        request,
        peer.account_id,
        &["request_created", "request_approved"],
    )
    .await;
    make_due(&w, request).await;
    let (_, lines) = with_logs(recovery_round(&w.app, &SystemClock, &worker_settings(true))).await;
    assert_eq!(skipped(&lines), vec![json!("owner_notice_unsent")]);
    assert_eq!(w.status(request).await, "approved");
    assert_eq!(wa_reset_intents(&w, owner.account_id).await, 0);

    // Lengkap: dieksekusi.
    mark_owner_notices(&w, request, owner.account_id, &["request_approved"]).await;
    make_due(&w, request).await;
    let (_, lines) = with_logs(recovery_round(&w.app, &SystemClock, &worker_settings(true))).await;
    assert!(skipped(&lines).is_empty());
    assert_eq!(w.status(request).await, "executed");
    let intent = reset_intent(&w, owner.account_id).await;
    assert!(execution_context(&w, intent).await.is_some());

    // Konteks reset lapis IdP mensyaratkan hal yang sama (pertahanan berlapis): baris pemilik dihapus = ditolak.
    sqlx::query(
        "DELETE FROM app.corporate_access_recovery_notice_delivery WHERE request_id = $1 \
            AND recipient_account_id = $2 AND kind = 'request_approved'",
    )
    .bind(request)
    .bind(owner.account_id)
    .execute(&w.app)
    .await
    .unwrap();
    assert!(execution_context(&w, intent).await.is_none());
    mark_owner_notices(&w, request, owner.account_id, &["request_approved"]).await;
    assert!(execution_context(&w, intent).await.is_some());

    // Email `request_executed`: pemilik dan HR lain, tanpa tautan; tidak ada token batal untuk jenis ini.
    let env = reset_env(&w).await;
    let owner_kc = format!("pemilik-{}@example.test", random_hex(4));
    let peer_kc = format!("rekan-{}@example.test", random_hex(4));
    bind_hr_email(&w, &env, owner.account_id, &owner_kc).await;
    bind_hr_email(&w, &env, peer.account_id, &peer_kc).await;
    let mailer = Arc::new(FakeMailer::default());
    let jobs = notice_jobs(&w, &env, &mailer);
    let executed = notice_job_id(&w, request, "request_executed").await;
    let out = run_notice_job(&w, &jobs, executed).await;
    assert_eq!(outcome_code(&out), "Succeeded");
    for address in [&owner_kc, &peer_kc] {
        let texts = mailer.to(address);
        assert_eq!(texts.len(), 1, "satu email");
        assert!(!texts[0].contains("#t=") && !texts[0].contains("http"));
    }
    assert!(cancel_tokens(&w, request).await.is_empty(), "tanpa token");
}
