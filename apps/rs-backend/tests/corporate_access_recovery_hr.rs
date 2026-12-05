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
    .with_corporate_recovery(CorporateRecoveryServices::new(
        Arc::new(keyring),
        false,
        RecoveryTimings::MINIMUM,
    ));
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
    assert_eq!(notices, vec!["peer_rejected".to_owned()]);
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
