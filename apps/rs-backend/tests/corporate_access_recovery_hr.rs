//! Test integrasi pemulihan akses HR, bagian member area HR (A32-T13b; rancangan §3.4; KEPUTUSAN-905, -910,
//! -919, -933, -945, -948, -949): daftar permintaan terbuka (identitas akun dari DB, bukan isian pemohon), jawaban
//! rekan dengan autentikasi ulang `auth_time` (401 2008 sesudah objek terbukti milik perusahaan), syarat saksi,
//! penolakan rekan menghentikan permintaan, dan pembatalan lewat sesi. Database efemeral, data sintetis.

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
use common::{KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token_with_auth_time};
use crypto::{Keyring, KeyringConfig, System};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{CorporateRecoveryServices, RecoveryTimings};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const LIST: &str = "/v1/corporate/access-recovery-requests";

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

async fn world() -> World {
    world_with(false).await
}

/// `enabled` = flag `CORPORATE_RECOVERY_ENABLED` (pengajuan publik untuk test kuota); waktu minimum dipendekkan.
async fn world_with(enabled: bool) -> World {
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
    // Flag mati: rute HR tetap berjalan (KEPUTUSAN-914), sekaligus membuktikan flag tidak menutupnya.
    .with_corporate_recovery(
        CorporateRecoveryServices::new(Arc::new(keyring), enabled, RecoveryTimings::MINIMUM)
            .with_limits(
                RateBudget {
                    per_source: 100,
                    global: 100,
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

impl World {
    async fn client(&self) -> Uuid {
        let id = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji No. 2', '0210000002', 'active', 'self_registered')",
            id,
            format!("PT Pulih HR {}", random_hex(4)),
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn hr(&self, client: Uuid, full_name: Option<&str>) -> Hr {
        let account_id = new_id();
        let subject = format!("hr-pulih-{}", random_hex(8));
        let email = format!("{subject}@example.com");
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now(), $4)",
            account_id,
            subject,
            email,
            full_name,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            account_id,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Hr {
            account_id,
            subject,
            email,
        }
    }

    /// Permintaan terbuka (status `new`) untuk `hr` langsung di DB; nama pemohon terenkripsi palsu (tidak pernah
    /// dibuka jalur HR).
    async fn open_request(&self, client: Uuid, hr: &Hr) -> Uuid {
        let (id, key) = (new_id(), new_id());
        let member: Uuid = sqlx::query_scalar!(
            "SELECT id FROM app.corporate_member WHERE account_id = $1 AND deleted_at IS NULL",
            hr.account_id
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        let mut tx = self.app.begin().await.unwrap();
        sqlx::query!(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'corporate_access_recovery', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
            key,
            id,
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_access_recovery_request \
                 (id, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, requester_name_enc, data_key_id) \
             VALUES ($1, $2, $3, $4, 'public_form', 'lost_number', decode(repeat('01', 30), 'hex'), $5)",
            id,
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
            id,
            new_id(),
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_access_recovery_request_state (request_id, status, version, hr_account_id, corporate_client_id) \
             VALUES ($1, 'new', 1, $2, $3)",
            id,
            hr.account_id,
            client,
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    }

    fn header(&self, hr: &Hr, auth_age_secs: Option<i64>) -> String {
        let auth_time = auth_age_secs.map(|age| SystemClock.now().unix_timestamp() - age);
        format!(
            "Authorization: Bearer {}",
            token_with_auth_time(
                &self.keys.korporat,
                KORPORAT_ISS,
                KORPORAT_AUD,
                &hr.subject,
                auth_time
            )
        )
    }

    async fn list(&self, hr: &Hr) -> Resp {
        common::request(self.addr, "GET", LIST, &[&self.header(hr, Some(10))]).await
    }

    async fn respond(&self, hr: &Hr, request: Uuid, answer: &str, auth_age: Option<i64>) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            &format!("{LIST}/{request}/peer-responses"),
            &[&self.header(hr, auth_age)],
            &json!({ "response": answer }),
        )
        .await
    }

    async fn cancel(&self, hr: &Hr, request: Uuid) -> Resp {
        common::request(
            self.addr,
            "POST",
            &format!("{LIST}/{request}/cancel"),
            &[&self.header(hr, Some(10))],
        )
        .await
    }

    async fn state(&self, request: Uuid) -> (String, Option<String>) {
        let r = sqlx::query!(
            "SELECT s.status, (SELECT e.reason_code FROM app.corporate_access_recovery_request_status_event e \
                                WHERE e.request_id = s.request_id ORDER BY e.version DESC LIMIT 1) AS reason \
               FROM app.corporate_access_recovery_request_state s WHERE s.request_id = $1",
            request,
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.status, r.reason)
    }

    async fn peer_responses(&self, request: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query!(
            "SELECT hr_account_id, response FROM app.corporate_access_recovery_peer_response \
              WHERE request_id = $1 ORDER BY created_at, id",
            request,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.hr_account_id, r.response))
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

    /// Menandai permintaan `request` milik `hr` dieksekusi `age` lalu (fixture syarat saksi): riwayat langsung
    /// lewat pemilik skema tidak diperlukan karena syarat dibaca dari riwayat `executed`.
    async fn executed_history(&self, client: Uuid, hr: &Hr) {
        let request = self.open_request(client, hr).await;
        // Riwayat `executed` tanpa proyeksi executed (trigger lantai masa tunggu hanya pada proyeksi); proyeksi
        // dibatalkan supaya akun tidak punya permintaan terbuka.
        let mut tx = self.app.begin().await.unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_access_recovery_request_status_event \
                 (id, request_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'approved', 'executed', 'system', $3)",
            new_id(),
            request,
            new_id(),
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_access_recovery_request_status_event \
                 (id, request_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 3, 'new', 'cancelled', 'system', $3)",
            new_id(),
            request,
            new_id(),
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.corporate_access_recovery_request_state SET status = 'cancelled', version = 3 WHERE request_id = $1",
            request,
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

// trace: rancangan §3.4, R2.6, KEPUTUSAN-919: rekan melihat permintaan HR lain dengan identitas akun dari DB (nama
// akun atau email tersamar), pemilik melihat permintaannya sendiri; perusahaan lain tidak terlihat
#[tokio::test]
async fn list_shows_peer_requests_with_account_identity_and_own_open_requests_only_in_own_company()
{
    let w = world().await;
    let (client, other) = (w.client().await, w.client().await);
    let named = w.hr(client, Some("Budi Pemohon")).await;
    let unnamed = w.hr(client, None).await;
    let peer = w.hr(client, Some("Rekan Saksi")).await;
    let outsider = w.hr(other, None).await;
    let r1 = w.open_request(client, &named).await;
    let r2 = w.open_request(client, &unnamed).await;
    let r3 = w.open_request(other, &outsider).await;

    let r = w.list(&peer).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("GET", LIST, &r);
    common::assert_sukses("GET", "/v1/corporate/access-recovery-requests");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    let rows = d["awaiting_my_response"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{d}");
    assert_eq!(rows[0]["request_id"], r1.to_string());
    assert_eq!(rows[0]["requester"], "Budi Pemohon");
    assert_eq!(rows[1]["request_id"], r2.to_string());
    let masked = rows[1]["requester"].as_str().unwrap();
    assert_eq!(masked, "h***@example.com");
    assert!(!r.body.contains(&unnamed.email) && !r.body.contains(&r3.to_string()));
    assert!(d["my_open_requests"].as_array().unwrap().is_empty());

    let r = w.list(&named).await;
    let d = &r.json()["data"];
    assert_eq!(d["my_open_requests"][0]["request_id"], r1.to_string());
    assert_eq!(d["my_open_requests"][0]["status"], "new");
    assert_eq!(d["awaiting_my_response"].as_array().unwrap().len(), 1);
}

// trace: rancangan §3.4 (J1), KEPUTUSAN-905: konfirmasi rekan tercatat tanpa mengubah status, hilang dari daftar
// rekan, dan jawaban kedua ditolak 409 3005
#[tokio::test]
async fn peer_confirmation_is_recorded_once_and_audited_without_changing_status() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;

    let r = w.respond(&peer, request, "confirm", Some(30)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/access-recovery-requests/{request_id}/peer-responses",
    );
    assert_eq!(w.state(request).await.0, "new");
    assert_eq!(
        w.peer_responses(request).await,
        vec![(peer.account_id, "confirm".to_owned())]
    );
    let list = w.list(&peer).await.json();
    assert!(
        list["data"]["awaiting_my_response"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    let again = w.respond(&peer, request, "reject", Some(30)).await;
    assert_eq!((again.status, code(&again).as_str()), (409, "3005"));
    assert_eq!(w.state(request).await.0, "new");

    let events = w.tenant_events(client).await;
    assert_corporate_events_clean(
        &events,
        &["e_04"],
        Some(&client.to_string()),
        &[&owner.email, &peer.email],
    );
    let e = events
        .iter()
        .find(|e| e["action_name"] == "corporate_access_recovery_peer_responded")
        .unwrap();
    assert_eq!(e["actor_account_id"], peer.account_id.to_string());
}

// trace: KEPUTUSAN-933, rancangan §3.4: penolakan satu rekan menghentikan permintaan seketika (peer_rejected)
#[tokio::test]
async fn peer_rejection_stops_the_request_immediately() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    let r = w.respond(&peer, request, "reject", Some(30)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(request).await,
        ("rejected".to_owned(), Some("peer_rejected".to_owned()))
    );
    let notices: Vec<String> = sqlx::query_scalar!(
        r#"SELECT payload ->> 'kind' AS "kind!" FROM app.job
            WHERE job_type = 'corporate_recovery_notice' AND payload ->> 'request_id' = $1"#,
        request.to_string(),
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    // A32-T14 B8a: `kind` daftar tertutup; penolakan rekan = `request_rejected`
    assert_eq!(notices, vec!["request_rejected".to_owned()]);
}

// trace: KEPUTUSAN-910/945, ADR-011 butir 9 (NEGATIF): auth_time tidak ada, lebih tua dari 5 menit, atau jauh di
// masa depan = 401 2008 tanpa efek
#[tokio::test]
async fn peer_response_without_recent_authentication_is_refused_with_2008_and_no_effect() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    for age in [None, Some(5 * 60 + 5), Some(-120)] {
        let r = w.respond(&peer, request, "reject", age).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2008"),
            "{age:?} {}",
            r.body
        );
        assert_eq!(r.header("cache-control"), Some("no-store"));
    }
    assert!(w.peer_responses(request).await.is_empty());
    assert_eq!(w.state(request).await.0, "new");
    // Sesi tetap berlaku untuk rute lain (BFF hanya memicu login ulang).
    assert_eq!(w.list(&peer).await.status, 200);
}

// trace: rancangan §3.4, KU-03 (NEGATIF): objek perusahaan lain dan permintaan milik sendiri = 404 3001, diperiksa
// SEBELUM autentikasi ulang (2008 tidak membocorkan keberadaan objek); ID bukan UUID = 404
#[tokio::test]
async fn foreign_own_and_malformed_requests_are_404_before_the_reauthentication_check() {
    let w = world().await;
    let (client, other) = (w.client().await, w.client().await);
    let owner = w.hr(client, None).await;
    let attacker = w.hr(other, None).await;
    let request = w.open_request(client, &owner).await;
    for (hr, id) in [
        (&attacker, request.to_string()),
        (&owner, request.to_string()),
        (&owner, new_id().to_string()),
        (&owner, "bukan-uuid".to_owned()),
    ] {
        for age in [None, Some(10)] {
            let r = common::request_json(
                w.addr,
                "POST",
                &format!("{LIST}/{id}/peer-responses"),
                &[&w.header(hr, age)],
                &json!({ "response": "reject" }),
            )
            .await;
            assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{id} {age:?}");
        }
    }
    let r = w.cancel(&attacker, request).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"));
    assert_eq!(w.state(request).await.0, "new");
    assert!(w.peer_responses(request).await.is_empty());
}

// trace: KEPUTUSAN-905/948 (NEGATIF): rekan yang punya permintaan terbuka sendiri atau baru dipulihkan bukan saksi
// (409 3117, E-04 gagal), tanpa jawaban tersimpan
#[tokio::test]
async fn peers_with_their_own_open_or_recent_recovery_are_not_witnesses() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let busy = w.hr(client, None).await;
    let recovered = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    w.open_request(client, &busy).await;
    w.executed_history(client, &recovered).await;
    for peer in [&busy, &recovered] {
        let r = w.respond(peer, request, "confirm", Some(10)).await;
        assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    }
    assert!(w.peer_responses(request).await.is_empty());
    let refusals: Vec<Value> = w
        .tenant_events(client)
        .await
        .into_iter()
        .filter(|e| e["outcome_reason_code"] == "peer_not_eligible")
        .collect();
    assert_eq!(refusals.len(), 2, "{refusals:?}");
}

// trace: rancangan §3.4: pemilik (owner_session) atau rekan (peer_cancelled) membatalkan; status final = 409 3005;
// pembatalan pemilik lewat sesi tidak menghabiskan kuota (sama dengan token)
#[tokio::test]
async fn owner_or_peer_cancels_by_session_and_final_requests_conflict() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    let mine = w.open_request(client, &owner).await;
    let r = w.cancel(&owner, mine).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/access-recovery-requests/{request_id}/cancel",
    );
    assert_eq!(
        w.state(mine).await,
        ("cancelled".to_owned(), Some("owner_session".to_owned()))
    );
    let again = w.cancel(&owner, mine).await;
    assert_eq!((again.status, code(&again).as_str()), (409, "3005"));

    let theirs = w.open_request(client, &owner).await;
    let r = w.cancel(&peer, theirs).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(theirs).await,
        ("cancelled".to_owned(), Some("peer_cancelled".to_owned()))
    );
    let events = w.tenant_events(client).await;
    assert_corporate_events_clean(
        &events,
        &["e_04"],
        Some(&client.to_string()),
        &[&owner.email, &peer.email],
    );
}

impl World {
    /// Admin Ruang Sehat sintetis dengan sub-peran `role` (aktor verifikasi/persetujuan fixture).
    async fn staff(&self, role: &str) -> Uuid {
        let id = new_id();
        let subject = format!("uji-adm-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&subject)
        .bind(format!("{subject}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query("WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING")
            .bind(new_id())
            .bind(id)
            .bind(role)
            .execute(&self.app)
            .await
            .unwrap();
        id
    }

    /// Memajukan permintaan `request` (status `new`) lewat J1 dengan bukti terikat (KEPUTUSAN-931): konfirmasi
    /// `witness`, verifikasi `confirmed` oleh Layanan Pelanggan, dan bila `approve` persetujuan Verifikator beserta
    /// job `car_execute` antre.
    async fn advance_j1(
        &self,
        client: Uuid,
        owner: &Hr,
        witness: &Hr,
        request: Uuid,
        approve: bool,
    ) {
        let cs = self.staff("customer_service").await;
        let verifier = self.staff("verifier").await;
        let member: Uuid = sqlx::query_scalar(
            "SELECT id FROM app.corporate_member WHERE account_id = $1 AND deleted_at IS NULL",
        )
        .bind(witness.account_id)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let key: Uuid = sqlx::query_scalar(
            "SELECT data_key_id FROM app.corporate_access_recovery_request WHERE id = $1",
        )
        .bind(request)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let (peer, verification, approval) = (new_id(), new_id(), new_id());
        let mut tx = self.app.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_access_recovery_peer_response \
                 (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response) \
             VALUES ($1, $2, $3, $4, $5, $6, 'confirm')",
        )
        .bind(peer)
        .bind(request)
        .bind(owner.account_id)
        .bind(witness.account_id)
        .bind(member)
        .bind(client)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_access_recovery_verification \
                 (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verified_by, route, \
                  outcome, peer_response_id, peer_response, office_phone_called, requester_confirmed_in_person, data_key_id) \
             VALUES ($1, $2, $3, $4, '00000000-0000-0000-0000-000000000000', $5, 'j1', 'confirmed', $6, 'confirm', \
                     false, false, $7)",
        )
        .bind(verification)
        .bind(request)
        .bind(client)
        .bind(owner.account_id)
        .bind(cs)
        .bind(peer)
        .bind(key)
        .execute(&mut *tx)
        .await
        .unwrap();
        for (version, from, to) in [
            (2, "new", "awaiting_verification"),
            (3, "awaiting_verification", "verified"),
        ] {
            sqlx::query(
                "INSERT INTO app.corporate_access_recovery_request_status_event \
                     (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, $3, $4, $5, 'rs_admin', $6, $7)",
            )
            .bind(new_id())
            .bind(request)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(cs)
            .bind(new_id())
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        sqlx::query(
            "UPDATE app.corporate_access_recovery_request_state SET status = 'awaiting_verification', version = 2 \
              WHERE request_id = $1",
        )
        .bind(request)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_access_recovery_request_state SET status = 'verified', version = 3, \
                    verification_id = $2, verification_outcome = 'confirmed' WHERE request_id = $1",
        )
        .bind(request)
        .bind(verification)
        .execute(&mut *tx)
        .await
        .unwrap();
        if approve {
            sqlx::query(
                "INSERT INTO app.corporate_access_recovery_approval \
                     (id, request_id, corporate_client_id, requester_account_id, request_created_by_key, verification_id, \
                      verified_by, route, outcome, approved_by, registrant_match) \
                 VALUES ($1, $2, $3, $4, '00000000-0000-0000-0000-000000000000', $5, $6, 'j1', 'confirmed', $7, false)",
            )
            .bind(approval)
            .bind(request)
            .bind(client)
            .bind(owner.account_id)
            .bind(verification)
            .bind(cs)
            .bind(verifier)
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.corporate_access_recovery_request_status_event \
                     (id, request_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, 4, 'verified', 'approved', 'rs_admin', $3, $4)",
            )
            .bind(new_id())
            .bind(request)
            .bind(verifier)
            .bind(new_id())
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE app.corporate_access_recovery_request_state SET status = 'approved', version = 4, \
                        approval_id = $2 WHERE request_id = $1",
            )
            .bind(request)
            .bind(approval)
            .execute(&mut *tx)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.job (id, job_type, payload, run_at, status, attempt_count, max_attempts, dedupe_key) \
                 VALUES ($1, 'corporate_recovery_execute', jsonb_build_object('request_id', $2::text), \
                         now() + interval '1 day', 'queued', 0, 5, $3)",
            )
            .bind(new_id())
            .bind(request.to_string())
            .bind(format!("car_execute:{}", request.hyphenated()))
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        tx.commit().await.unwrap();
    }

    async fn execute_job_status(&self, request: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM app.job WHERE dedupe_key = $1")
            .bind(format!("car_execute:{}", request.hyphenated()))
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn refusals(&self, client: Uuid) -> usize {
        self.tenant_events(client)
            .await
            .into_iter()
            .filter(|e| e["outcome_reason_code"] == "peer_not_eligible")
            .count()
    }
}

// trace: `[USER]` Q-06 A (KEPUTUSAN-920), KEPUTUSAN-951, review keamanan 16e605c H-1 (NEGATIF): HR yang diundang
// SESUDAH permintaan dibuat tidak dapat mengonfirmasi (409 3117, E-04 peer_not_eligible, tanpa baris); lapis DB
// menolak penyisipan langsung (23514); penolakan oleh HR yang sama tetap diterima (R2.1)
#[tokio::test]
async fn hr_invited_after_the_request_cannot_confirm_but_can_reject() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    let late = w.hr(client, None).await;
    let r = w.respond(&late, request, "confirm", Some(10)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    assert!(w.peer_responses(request).await.is_empty());
    assert_eq!(w.refusals(client).await, 1);
    // Lapis DB: rs_app menyisipkan konfirmasi dari keanggotaan yang lebih baru dari permintaan.
    let member: Uuid = sqlx::query_scalar(
        "SELECT id FROM app.corporate_member WHERE account_id = $1 AND deleted_at IS NULL",
    )
    .bind(late.account_id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let e = sqlx::query(
        "INSERT INTO app.corporate_access_recovery_peer_response \
             (id, request_id, requester_account_id, hr_account_id, corporate_member_id, corporate_client_id, response) \
         VALUES ($1, $2, $3, $4, $5, $6, 'confirm')",
    )
    .bind(new_id())
    .bind(request)
    .bind(owner.account_id)
    .bind(late.account_id)
    .bind(member)
    .bind(client)
    .execute(&w.app)
    .await
    .unwrap_err();
    let db = e.as_database_error().unwrap();
    assert_eq!(
        (db.code().as_deref(), db.constraint()),
        (Some("23514"), Some("ck_car_peer_response_witness_tenure"))
    );
    let r = w.respond(&late, request, "reject", Some(10)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(request).await,
        ("rejected".to_owned(), Some("peer_rejected".to_owned()))
    );
}

// trace: review keamanan/DBA 44b9a51 M-1 (a), KEPUTUSAN-966 (NEGATIF): `rs_app` menyisipkan akun HR + keanggotaan
// SESUDAH permintaan dengan `created_at` dan `recorded_at` dimundurkan 30 hari; jam server menang, jadi aplikasi
// menolak konfirmasinya (409 3117, tanpa baris) dan `recorded_at` tersimpan = jam server
#[tokio::test]
async fn backdated_membership_inserted_after_the_request_cannot_confirm() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    let account_id = new_id();
    let subject = format!("hr-mundur-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
    )
    .bind(account_id)
    .bind(&subject)
    .bind(format!("{subject}@example.com"))
    .execute(&w.app)
    .await
    .unwrap();
    let member = new_id();
    sqlx::query(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at, recorded_at) \
         VALUES ($1, $2, $3, now() - interval '30 days', now() - interval '30 days')",
    )
    .bind(member)
    .bind(account_id)
    .bind(client)
    .execute(&w.app)
    .await
    .unwrap();
    let fresh: bool = sqlx::query_scalar(
        "SELECT m.recorded_at > r.recorded_at FROM app.corporate_member m, app.corporate_access_recovery_request r \
          WHERE m.id = $1 AND r.id = $2",
    )
    .bind(member)
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(
        fresh,
        "recorded_at keanggotaan = jam server, bukan nilai pemanggil"
    );
    let late = Hr {
        account_id,
        subject,
        email: String::new(),
    };
    let r = w.respond(&late, request, "confirm", Some(10)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3117"), "{}", r.body);
    assert!(w.peer_responses(request).await.is_empty());
}

// trace: rancangan R2.1, review keamanan 16e605c M-1: rekan yang punya permintaan terbuka sendiri (bukan saksi) tetap
// dapat MENOLAK, dan permintaan berhenti dengan tanda selidiki `peer_rejected` (R2.2)
#[tokio::test]
async fn peer_with_own_open_request_can_still_reject() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let busy = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    w.open_request(client, &busy).await;
    let r = w.respond(&busy, request, "reject", Some(10)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(request).await,
        ("rejected".to_owned(), Some("peer_rejected".to_owned()))
    );
    assert_eq!(w.refusals(client).await, 0);
}

// trace: rancangan R2.2, review keamanan 16e605c L-1 (NEGATIF): konfirmasi sesudah `verified` = 409 3005 tanpa baris
#[tokio::test]
async fn confirmation_after_verification_is_a_status_conflict() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let witness = w.hr(client, None).await;
    let late_peer = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    w.advance_j1(client, &owner, &witness, request, false).await;
    let r = w.respond(&late_peer, request, "confirm", Some(10)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(
        w.peer_responses(request).await.len(),
        1,
        "hanya konfirmasi fixture"
    );
    assert_eq!(w.state(request).await.0, "verified");
}

// trace: rancangan R2.2, KEPUTUSAN-933/947, review kode 16e605c F4: penolakan rekan saat `approved` = `cancelled`
// `peer_rejected` dan job `car_execute` antre menjadi `cancelled` di transaksi yang sama
#[tokio::test]
async fn peer_rejection_of_an_approved_request_cancels_it_and_its_execute_job() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let witness = w.hr(client, None).await;
    let other = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    w.advance_j1(client, &owner, &witness, request, true).await;
    assert_eq!(w.execute_job_status(request).await, "queued");
    let r = w.respond(&other, request, "reject", Some(10)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(request).await,
        ("cancelled".to_owned(), Some("peer_rejected".to_owned()))
    );
    assert_eq!(w.execute_job_status(request).await, "cancelled");
    // A32-T14 B8a: pemberitahuan pembatalan memakai `kind` daftar tertutup `request_cancelled`
    let kinds: Vec<String> = sqlx::query_scalar!(
        r#"SELECT payload ->> 'kind' AS "kind!" FROM app.job
            WHERE job_type = 'corporate_recovery_notice' AND payload ->> 'request_id' = $1"#,
        request.to_string(),
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert!(kinds.iter().any(|k| k == "request_cancelled"), "{kinds:?}");
    assert!(!kinds.iter().any(|k| k == "peer_rejected"), "{kinds:?}");
}

// trace: rancangan R2.0, KEPUTUSAN-949/952, review kode 16e605c F5 dan keamanan L-2: tiga permintaan yang dihentikan
// pemilik lewat sesi atau rekan (`owner_session`, `peer_cancelled`, `peer_rejected`) tidak menghabiskan kuota 3 per
// 30 hari: pengajuan keempat tetap tersimpan
#[tokio::test]
async fn owner_and_peer_stops_do_not_consume_the_account_quota() {
    let w = world_with(true).await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    // Tiga pembatalan pemilik lewat sesi (review kode F5), lalu tiga penghentian oleh rekan (L-2).
    for _ in 0..3 {
        let mine = w.open_request(client, &owner).await;
        assert_eq!(w.cancel(&owner, mine).await.status, 200);
    }
    for reject in [false, true, false] {
        let r = w.open_request(client, &owner).await;
        let resp = if reject {
            w.respond(&peer, r, "reject", Some(10)).await
        } else {
            w.cancel(&peer, r).await
        };
        assert_eq!(resp.status, 200, "{}", resp.body);
    }
    let r = common::request_json(
        w.addr,
        "POST",
        "/v1/public/corporate-access-recovery-requests",
        &[],
        &json!({ "email": owner.email, "requester_name": "Pemilik", "reason_code": "lost_number" }),
    )
    .await;
    assert_eq!(r.status, 202, "{}", r.body);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_access_recovery_request WHERE hr_account_id = $1",
    )
    .bind(owner.account_id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        n, 7,
        "pengajuan ketujuh tersimpan (tidak ada yang dihitung kuota)"
    );
}

// trace: coding-standards §5.1 (opsional review kode 16e605c): badan jawaban rekan rusak = 422 tanpa efek
#[tokio::test]
async fn malformed_peer_response_body_is_422_without_effect() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, None).await;
    let peer = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;
    let r = w.respond(&peer, request, "maybe", Some(10)).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    assert!(w.peer_responses(request).await.is_empty());
}

// trace: rancangan A32-T15 K-11, P6b, ADR-032 7.3 (masa tunggu: pembatalan oleh HR aktif lain): butir rekan memuat
// `status`; permintaan terbuka yang sudah dikonfirmasi pemanggil pindah ke `confirmed_by_me` sampai final, dan rekan itu
// dapat membatalkannya (termasuk saat `approved`) sebagai `peer_cancelled`
#[tokio::test]
async fn confirmed_by_me_lists_open_requests_the_caller_confirmed_and_allows_peer_cancel() {
    let w = world().await;
    let client = w.client().await;
    let owner = w.hr(client, Some("Budi Pemohon")).await;
    let owner2 = w.hr(client, None).await;
    let witness = w.hr(client, None).await;
    let request = w.open_request(client, &owner).await;

    let d = w.list(&witness).await.json()["data"].clone();
    assert_eq!(
        d["awaiting_my_response"][0]["request_id"],
        request.to_string()
    );
    assert_eq!(d["awaiting_my_response"][0]["status"], "new");
    assert!(d["confirmed_by_me"].as_array().unwrap().is_empty(), "{d}");

    let r = w.respond(&witness, request, "confirm", Some(10)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.list(&witness).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("GET", LIST, &r);
    let d = &r.json()["data"];
    assert!(
        d["awaiting_my_response"].as_array().unwrap().is_empty(),
        "{d}"
    );
    let confirmed = d["confirmed_by_me"].as_array().unwrap();
    assert_eq!(confirmed.len(), 1, "{d}");
    assert_eq!(confirmed[0]["request_id"], request.to_string());
    assert_eq!(confirmed[0]["requester"], "Budi Pemohon");
    assert_eq!(confirmed[0]["status"], "new");
    assert!(confirmed[0]["created_at"].is_string());

    // Masa tunggu (`approved`): status ikut, rekan yang sudah konfirmasi masih dapat membatalkan.
    // Pemohon kedua: satu akun hanya boleh punya satu permintaan terbuka (uqp_car_state_open_hr_account_id).
    let late = w.open_request(client, &owner2).await;
    w.advance_j1(client, &owner2, &witness, late, true).await;
    let d = w.list(&witness).await.json()["data"].clone();
    let statuses: Vec<(String, String)> = d["confirmed_by_me"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["request_id"].as_str().unwrap().to_owned(),
                c["status"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        statuses,
        vec![
            (request.to_string(), "new".to_owned()),
            (late.to_string(), "approved".to_owned())
        ]
    );
    let r = w.cancel(&witness, late).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.state(late).await,
        ("cancelled".to_owned(), Some("peer_cancelled".to_owned()))
    );
    // Permintaan final tidak muncul lagi.
    let d = w.list(&witness).await.json()["data"].clone();
    let ids: Vec<&str> = d["confirmed_by_me"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["request_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![request.to_string().as_str()]);
}

// trace: rancangan A32-T15 P6b (NEGATIF), review keamanan rancangan §6 K-11: `confirmed_by_me` tidak memuat permintaan
// perusahaan lain, permintaan yang belum dijawab atau ditolak pemanggil, permintaan milik pemanggil sendiri, atau
// permintaan final
#[tokio::test]
async fn confirmed_by_me_excludes_foreign_unanswered_rejected_own_and_final_requests() {
    let w = world().await;
    let (a, b) = (w.client().await, w.client().await);
    let owner_a = w.hr(a, None).await;
    let owner_a2 = w.hr(a, None).await;
    let peer_a = w.hr(a, None).await;
    let bystander_a = w.hr(a, None).await;
    let owner_b = w.hr(b, None).await;
    let peer_b = w.hr(b, None).await;
    let confirmed_a = w.open_request(a, &owner_a).await;
    let rejected_a = w.open_request(a, &owner_a2).await;
    let request_b = w.open_request(b, &owner_b).await;

    assert_eq!(
        w.respond(&peer_a, confirmed_a, "confirm", Some(10))
            .await
            .status,
        200
    );
    assert_eq!(
        w.respond(&peer_a, rejected_a, "reject", Some(10))
            .await
            .status,
        200
    );
    assert_eq!(
        w.respond(&peer_b, request_b, "confirm", Some(10))
            .await
            .status,
        200
    );
    // Dibuat sesudah konfirmasi (rekan dengan permintaan terbuka sendiri bukan saksi, KEPUTUSAN-905).
    let own_peer_a = w.open_request(a, &peer_a).await;

    // Rekan A: hanya konfirmasinya sendiri di perusahaan A; tolak (final) dan milik sendiri tidak masuk.
    let r = w.list(&peer_a).await;
    let d = &r.json()["data"];
    let ids: Vec<&str> = d["confirmed_by_me"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["request_id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![confirmed_a.to_string().as_str()], "{d}");
    assert!(!r.body.contains(&request_b.to_string()));
    assert!(!r.body.contains(&rejected_a.to_string()));
    assert_eq!(
        d["my_open_requests"][0]["request_id"],
        own_peer_a.to_string()
    );

    // Rekan B tidak melihat konfirmasi A, dan A tidak melihat konfirmasi B.
    let r = w.list(&peer_b).await;
    let d = &r.json()["data"];
    assert_eq!(d["confirmed_by_me"][0]["request_id"], request_b.to_string());
    assert_eq!(d["confirmed_by_me"].as_array().unwrap().len(), 1);
    assert!(!r.body.contains(&confirmed_a.to_string()));

    // HR yang belum menjawab: permintaan tetap di `awaiting_my_response`, bukan `confirmed_by_me`.
    let d = w.list(&bystander_a).await.json()["data"].clone();
    assert!(d["confirmed_by_me"].as_array().unwrap().is_empty(), "{d}");
    assert!(
        d["awaiting_my_response"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["request_id"] == confirmed_a.to_string())
    );

    // Pemilik: permintaannya sendiri hanya di `my_open_requests`.
    let d = w.list(&owner_a).await.json()["data"].clone();
    assert!(d["confirmed_by_me"].as_array().unwrap().is_empty(), "{d}");

    // Final: sesudah pemilik membatalkan, konfirmasi rekan tidak lagi tampil.
    assert_eq!(w.cancel(&owner_a, confirmed_a).await.status, 200);
    let d = w.list(&peer_a).await.json()["data"].clone();
    assert!(d["confirmed_by_me"].as_array().unwrap().is_empty(), "{d}");
}

// trace: review keamanan A32-T15 bagian 3 R-1, KEPUTUSAN-1080 (NEGATIF): daftar tidak memotong permintaan terbuka
// perusahaan. Dengan 51 permintaan terbuka (fixture langsung di DB, melewati kuota tiga terbuka per perusahaan yang
// hanya ditegakkan saat pengajuan), permintaan `approved` terbaru tetap tampil di `confirmed_by_me` rekan yang sudah
// mengonfirmasinya, sehingga rekan itu masih dapat membatalkannya selama masa tunggu
#[tokio::test]
async fn newest_approved_request_stays_listed_for_its_witness_beyond_fifty_open_requests() {
    let w = world().await;
    let client = w.client().await;
    let witness = w.hr(client, None).await;
    let bystander = w.hr(client, None).await;
    let mut owners = Vec::new();
    for _ in 0..51 {
        owners.push(w.hr(client, None).await);
    }
    let mut requests = Vec::new();
    for owner in &owners {
        requests.push(w.open_request(client, owner).await);
    }
    let newest = *requests.last().unwrap();
    let newest_owner = owners.last().unwrap().clone();
    w.advance_j1(client, &newest_owner, &witness, newest, true)
        .await;
    assert_eq!(w.state(newest).await.0, "approved");

    let r = w.list(&witness).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    let confirmed: Vec<(&str, &str)> = d["confirmed_by_me"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["request_id"].as_str().unwrap(),
                c["status"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        confirmed,
        vec![(newest.to_string().as_str(), "approved")],
        "permintaan approved terbaru terpotong dari daftar rekan yang mengonfirmasinya"
    );
    assert_eq!(
        d["awaiting_my_response"].as_array().unwrap().len(),
        50,
        "{d}"
    );
    // HR yang belum menjawab melihat seluruh 51 permintaan, termasuk yang terbaru.
    let d = w.list(&bystander).await.json()["data"].clone();
    let awaiting = d["awaiting_my_response"].as_array().unwrap();
    assert_eq!(awaiting.len(), 51, "{d}");
    assert_eq!(awaiting[50]["request_id"], newest.to_string());

    assert_eq!(w.cancel(&witness, newest).await.status, 200);
    assert_eq!(
        w.state(newest).await,
        ("cancelled".to_owned(), Some("peer_cancelled".to_owned()))
    );
}
