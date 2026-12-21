//! US-1405 "Pemantauan dan status integrasi per rekanan" (gateway integrasi, modul kritis T1 ADR-014; TC-US-1405-1..4)
//! lewat router produksi lengkap (`build_router`, Partner Integration API aktif) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`; audit outbox dibaca role relay). Tanpa variabel database test
//! GAGAL. Data sintetis; nama rekanan unik per test.
//!
//! Positif: pesan masuk yang diterima mencatat sinkron berhasil, yang ditolak mencatat galat dan awal rentetan gagal,
//! keberhasilan berikutnya mengakhiri rentetan; pemantauan menampilkan status, sinkron terakhir berhasil, dan galat 24
//! jam; Super Admin dan Verifikator mengubah status dengan alasan (E-10 tanpa teks alasan); pekerja menjadikan Aktif →
//! Terganggu tepat pada 30 menit tanpa sinkron berhasil (29 menit belum) dan memulihkannya setelah sinkron berhasil;
//! hitungan KPI-03/KPI-04 hanya rekanan Aktif berintegrasi Aktif termasuk RME minimalis.
//!
//! Negatif: Konten, Petugas PDP, dan Layanan Pelanggan `403` tanpa efek (TC-US-1405-4); realm pasien `401`; status
//! yang dilihat sudah berubah `409 3005` tanpa efek; Terganggu/Belum dan alasan kosong/terlalu panjang `422` tanpa
//! efek; rekanan tidak ada dan ID bukan UUID `404`; pekerja tidak mengubah rekanan Uji atau yang diaktifkan ulang
//! kurang dari 30 menit.
//!
//! Isolasi (DB dipakai bersama): pekerja dijalankan dengan jam tahun 1999 dan hanya rekanan test ini yang punya
//! rentetan gagal setua itu; semua pemeriksaan per rekanan, tanpa hitungan global.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::catalog::api as catalog;
use rs_backend::modules::integration_gateway::api::{
    HealthSweepSettings, PartnerApiServices, sweep_integration_health,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const LIST: &str = "/backoffice/v1/partner-integrations";
const CHANGES: &str = "/partner/v1/slot-changes";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(6)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let storage = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::new(SystemClock),
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(app.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_partner_api(PartnerApiServices::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }));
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

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

fn unique(prefix: &str) -> String {
    format!("{prefix} {}", new_id().simple())
}

impl World {
    fn admin_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.admin_bearer(sub)]).await
    }

    async fn put(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "PUT", path, &[&self.admin_bearer(sub)], body).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles` dan akses semua aplikasi; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-integrasi-{}", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) \
                 INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r \
                 CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), \
                 ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(*r)
            .execute(&self.app)
            .await
            .unwrap();
        }
        sub
    }

    /// Rekanan sintetis; mengembalikan (ID, nama tampil).
    async fn partner(
        &self,
        kind: &str,
        source: &str,
        lifecycle: &str,
        integration: &str,
        changed_at: OffsetDateTime,
    ) -> (Uuid, String) {
        let id = new_id();
        let name = unique("Klinik Integrasi Sintetis");
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, $3, 'Jl. Contoh No. 1', 'Sulawesi Selatan', 'Makassar', 'Asia/Makassar', $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(&name)
        .bind(kind)
        .bind(source)
        .bind(lifecycle)
        .bind(integration)
        .bind(changed_at)
        .execute(&self.app)
        .await
        .unwrap();
        (id, name)
    }

    /// Klien integrasi aktif rekanan `partner_id`; mengembalikan token client credentials realm `integrasi`.
    async fn client_token(&self, partner_id: Uuid) -> String {
        let client_id = new_id();
        let key_id = new_id();
        let idp_client_id = format!("uji-pantau-{}", new_id().simple());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(key_id)
        .bind(client_id)
        .execute(&self.app)
        .await
        .unwrap();
        // Amplop v1 sintetis (bukan rahasia sungguhan): versi 1 lalu 40 byte nol.
        let mut envelope = vec![1u8];
        envelope.extend_from_slice(&[0u8; 40]);
        sqlx::query(
            "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                                 secret_rotated_at, status) \
             VALUES ($1, $2, $3, $4, $5, now(), 'active')",
        )
        .bind(client_id)
        .bind(partner_id)
        .bind(&idp_client_id)
        .bind(envelope)
        .bind(key_id)
        .execute(&self.app)
        .await
        .unwrap();
        common::client_token(&self.keys.integrasi, &idp_client_id)
    }

    async fn send_slots(&self, token: &str, key: Option<&str>, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem {
            headers.push(h);
        }
        let text = body.to_string();
        common::request_with_body(self.addr, "POST", CHANGES, &headers, Some(text.as_bytes())).await
    }

    /// (status, alasan, waktu berubah) rekanan.
    async fn status_of(&self, id: Uuid) -> (String, Option<String>, OffsetDateTime) {
        sqlx::query_as(
            "SELECT integration_status, integration_status_reason, integration_status_changed_at \
               FROM app.partner WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// (sinkron terakhir berhasil, galat terakhir, awal rentetan gagal).
    async fn health_of(
        &self,
        id: Uuid,
    ) -> Option<(
        Option<OffsetDateTime>,
        Option<OffsetDateTime>,
        Option<OffsetDateTime>,
    )> {
        sqlx::query_as(
            "SELECT last_success_at, last_failure_at, failing_since FROM app.partner_integration_health \
              WHERE partner_id = $1",
        )
        .bind(id)
        .fetch_optional(&self.app)
        .await
        .unwrap()
    }

    async fn set_health(
        &self,
        id: Uuid,
        success: Option<OffsetDateTime>,
        failure: Option<OffsetDateTime>,
        failing_since: Option<OffsetDateTime>,
    ) {
        sqlx::query(
            "INSERT INTO app.partner_integration_health \
               (id, created_at, updated_at, partner_id, last_success_at, last_failure_at, failing_since) \
             VALUES ($1, now(), now(), $2, $3, $4, $5) \
             ON CONFLICT (partner_id) DO UPDATE SET last_success_at = EXCLUDED.last_success_at, \
               last_failure_at = EXCLUDED.last_failure_at, failing_since = EXCLUDED.failing_since",
        )
        .bind(new_id())
        .bind(id)
        .bind(success)
        .bind(failure)
        .bind(failing_since)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Event audit outbox untuk rekanan `id` (urut waktu).
    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn item(list: &Value, id: Uuid) -> &Value {
    list["data"]["partners"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["partner_id"] == json!(id.hyphenated().to_string()))
        .unwrap_or_else(|| panic!("rekanan {id} tidak ada di pemantauan"))
}

fn detail_path(id: Uuid) -> String {
    format!("{LIST}/{}", id.hyphenated())
}

fn status_path(id: Uuid) -> String {
    format!("{LIST}/{}/status", id.hyphenated())
}

fn slot(id: &str) -> Value {
    json!({
        "external_id": id, "service_external_id": "svc-umum",
        "start_at": "2027-03-01T09:00:00+08:00", "end_at": "2027-03-01T09:30:00+08:00",
        "capacity": 10, "available_count": 3
    })
}

// trace: US-1405 AC1 (status, sinkron terakhir berhasil, galat 24 jam), TC-US-1405-1; DD A18.6; T-32 (satu
// keberhasilan mengakhiri rentetan gagal)
#[tokio::test(flavor = "multi_thread")]
async fn partner_messages_drive_last_success_errors_and_the_failing_streak() {
    let w = world().await;
    let (id, name) = w
        .partner(
            "clinic",
            "own_system",
            "active",
            "active",
            SystemClock.now(),
        )
        .await;
    let token = w.client_token(id).await;
    assert_eq!(w.health_of(id).await, None);

    // Ditolak (tanpa Idempotency-Key, 400 1003): galat dan awal rentetan gagal.
    let r = w
        .send_slots(&token, None, &json!({"upserts": [slot("p-1")]}))
        .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let (success, failure, since) = w.health_of(id).await.unwrap();
    assert_eq!(success, None);
    assert!(failure.is_some());
    assert_eq!(since, failure);
    // Gagal kedua tidak memindahkan awal rentetan.
    let r = w
        .send_slots(&token, None, &json!({"upserts": [slot("p-1")]}))
        .await;
    assert_eq!(r.status, 400);
    let (_, failure2, since2) = w.health_of(id).await.unwrap();
    assert_eq!(since2, since);
    assert!(failure2 >= failure);

    let viewer = w.admin(&["verifier"]).await;
    let list = w.get(&viewer, LIST).await;
    assert_eq!(list.status, 200, "{}", list.body);
    common::assert_sukses("GET", "/backoffice/v1/partner-integrations");
    assert_eq!(list.header("cache-control"), Some("no-store"));
    assert_eq!(list.json()["data"]["disrupted_after_minutes"], 30);
    let listed = list.json();
    let row = item(&listed, id);
    assert_eq!(row["display_name"], json!(name));
    assert_eq!(row["integration_status"], "active");
    assert_eq!(row["error_count_24h"], 2);
    assert_eq!(row["last_success_at"], Value::Null);
    assert!(row["failing_since"].is_string());

    // Diterima: sinkron berhasil mengakhiri rentetan gagal.
    let r = w
        .send_slots(
            &token,
            Some(&format!("kunci-{}", new_id().simple())),
            &json!({"upserts": [slot("p-1")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (success, _, since) = w.health_of(id).await.unwrap();
    assert!(success.is_some());
    assert_eq!(since, None);

    let d = w.get(&viewer, &detail_path(id)).await;
    assert_eq!(d.status, 200, "{}", d.body);
    common::assert_sukses("GET", "/backoffice/v1/partner-integrations/{partner_id}");
    let data = &d.json()["data"];
    assert!(data["partner"]["last_success_at"].is_string());
    assert_eq!(data["partner"]["failing_since"], Value::Null);
    assert_eq!(data["partner"]["error_count_24h"], 2);
    let errors = data["recent_errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2);
    for e in errors {
        assert_eq!(e["direction"], "inbound");
        assert_eq!(e["message_type"], "slot_changes");
        assert_eq!(e["error_code"], "1003");
        assert_eq!(e["http_status"], 400);
    }
    assert_eq!(data["allowed_statuses"], json!(["testing", "inactive"]));
    // Pemantauan tidak mencatat audit baca (data badan usaha, tanpa data pribadi).
    assert!(w.events_of(id).await.is_empty());
}

// trace: US-1405 AC1 (ubah status dengan alasan, E-10), US-1401 AC2 (admin mengaktifkan setelah uji), TC-US-1405-1;
// KEPUTUSAN-2042 (Super Admin dan Verifikator)
#[tokio::test(flavor = "multi_thread")]
async fn super_admin_and_verifier_change_the_status_with_a_reason_audited_without_its_text() {
    let w = world().await;
    let (id, _) = w
        .partner("lab", "rme_minimal", "active", "testing", SystemClock.now())
        .await;
    let verifier = w.admin(&["verifier"]).await;
    let reason = format!("Semua skenario wajib lulus {}", new_id().simple());
    let r = w
        .put(
            &verifier,
            &status_path(id),
            &json!({"status": "active", "expected_status": "testing", "reason": format!("  {reason}  ")}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/partner-integrations/{partner_id}/status",
    );
    let data = &r.json()["data"];
    assert_eq!(data["partner"]["integration_status"], "active");
    assert_eq!(data["status_reason"], json!(reason));
    assert_eq!(data["allowed_statuses"], json!(["testing", "inactive"]));
    let (status, stored, _) = w.status_of(id).await;
    assert_eq!(status, "active");
    assert_eq!(stored.as_deref(), Some(reason.as_str()));

    let super_admin = w.admin(&["super_admin"]).await;
    let r = w
        .put(
            &super_admin,
            &status_path(id),
            &json!({"status": "inactive", "expected_status": "active", "reason": "Kontrak integrasi dihentikan"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.status_of(id).await.0, "inactive");

    let events = w.events_of(id).await;
    assert_eq!(events.len(), 2, "{events:?}");
    audit_support::assert_events_complete(&events, &["e_10"]);
    for (e, (from, to)) in events
        .iter()
        .zip([("testing", "active"), ("active", "inactive")])
    {
        assert_eq!(e["action_name"], "partner_integration_status_changed");
        assert_eq!(e["actor_type"], "account");
        assert_eq!(e["tenant_id"], json!(id.hyphenated().to_string()));
        let text = e.to_string();
        assert!(text.contains(from) && text.contains(to), "{text}");
        assert!(text.contains("integration_status_reason"), "{text}");
        assert!(
            !text.contains(&reason) && !text.contains("Kontrak integrasi"),
            "{text}"
        );
    }
}

// trace: US-1405 AC1 negatif (status berubah sejak dilihat, Terganggu hanya sistem, alasan wajib), KU-01
#[tokio::test(flavor = "multi_thread")]
async fn stale_or_invalid_status_changes_are_rejected_without_effect() {
    let w = world().await;
    let (id, _) = w
        .partner(
            "clinic",
            "own_system",
            "active",
            "testing",
            SystemClock.now(),
        )
        .await;
    let before = w.status_of(id).await;
    let admin = w.admin(&["super_admin"]).await;
    let put = |body: Value| {
        let w = &w;
        let admin = admin.clone();
        async move { w.put(&admin, &status_path(id), &body).await }
    };

    // Dilihat Belum, padahal sekarang Uji.
    let r =
        put(json!({"status": "active", "expected_status": "not_started", "reason": "Lulus uji"}))
            .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");
    // Memilih status yang sama.
    let r =
        put(json!({"status": "testing", "expected_status": "testing", "reason": "Ulang"})).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");

    for (body, field, code) in [
        (
            json!({"status": "disrupted", "expected_status": "testing", "reason": "x"}),
            "status",
            "not_allowed",
        ),
        (
            json!({"status": "not_started", "expected_status": "testing", "reason": "x"}),
            "status",
            "not_allowed",
        ),
        (
            json!({"status": "active", "expected_status": "testing", "reason": "   "}),
            "reason",
            "required",
        ),
        (
            json!({"status": "active", "expected_status": "testing", "reason": "x".repeat(501)}),
            "reason",
            "too_long",
        ),
    ] {
        let r = put(body).await;
        assert_eq!(r.status, 422, "{}", r.body);
        assert_eq!(rc(&r), "1001");
        let errs = r.json()["metadata"]["errors"].clone();
        assert!(
            errs.as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == field && e["code"] == code),
            "{errs}"
        );
    }
    let r =
        put(json!({"status": "active", "expected_status": "testing", "reason": "x", "extra": 1}))
            .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let r = w
        .put(
            &admin,
            &status_path(new_id()),
            &json!({"status": "active", "expected_status": "testing", "reason": "x"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w.get(&admin, &format!("{LIST}/bukan-uuid")).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w.get(&admin, &detail_path(new_id())).await;
    assert_eq!(r.status, 404, "{}", r.body);

    assert_eq!(w.status_of(id).await, before);
    assert!(w.events_of(id).await.is_empty());
}

// trace: TC-US-1405-4 (Konten, Petugas PDP ditolak), ADR-012 (sub-peran per endpoint), US-1405 AC1
#[tokio::test(flavor = "multi_thread")]
async fn other_sub_roles_and_other_realms_are_rejected_without_effect() {
    let w = world().await;
    let (id, _) = w
        .partner(
            "clinic",
            "own_system",
            "active",
            "testing",
            SystemClock.now(),
        )
        .await;
    let before = w.status_of(id).await;
    let body = json!({"status": "active", "expected_status": "testing", "reason": "Lulus uji"});
    for role in [
        "content",
        "privacy_officer",
        "customer_service",
        "finance",
        "auditor",
    ] {
        let sub = w.admin(&[role]).await;
        for r in [
            w.get(&sub, LIST).await,
            w.get(&sub, &detail_path(id)).await,
            w.put(&sub, &status_path(id), &body).await,
        ] {
            assert_eq!(r.status, 403, "{role}: {}", r.body);
            assert_eq!(rc(&r), "2003");
        }
    }
    let patient = format!(
        "Authorization: Bearer {}",
        token(
            &w.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            "uji-pasien-integrasi"
        )
    );
    let r = common::request_json(w.addr, "PUT", &status_path(id), &[&patient], &body).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(w.status_of(id).await, before);
    assert!(w.events_of(id).await.is_empty());
}

// trace: US-1405 AC2, TC-US-1405-2 (29 menit belum, 30 menit Terganggu), T-32, NFR-INT-03; KEPUTUSAN-2040/2041
#[tokio::test(flavor = "multi_thread")]
async fn the_sweep_disrupts_after_thirty_minutes_without_success_and_recovers_after_a_success() {
    let w = world().await;
    let start = datetime!(1999-01-01 00:00 UTC);
    let active_since = datetime!(1998-12-01 00:00 UTC);
    let (failing, _) = w
        .partner("clinic", "own_system", "active", "active", active_since)
        .await;
    let (testing, _) = w
        .partner("clinic", "own_system", "active", "testing", active_since)
        .await;
    // Diaktifkan ulang 10 menit sebelum batas: 30 menit dihitung sejak status Aktif.
    let (reactivated, _) = w
        .partner(
            "lab",
            "own_system",
            "active",
            "active",
            start + Duration::minutes(20),
        )
        .await;
    for id in [failing, testing, reactivated] {
        w.set_health(id, None, Some(start), Some(start)).await;
    }
    let settings = HealthSweepSettings::DEFAULT;

    let clock = FixedClock::new(start + Duration::minutes(29) + Duration::seconds(59));
    sweep_integration_health(&w.app, &clock, settings)
        .await
        .unwrap();
    assert_eq!(w.status_of(failing).await.0, "active");

    clock.set(start + Duration::minutes(30));
    let report = sweep_integration_health(&w.app, &clock, settings)
        .await
        .unwrap();
    assert!(report.disrupted >= 1, "{report:?}");
    let (status, reason, changed) = w.status_of(failing).await;
    assert_eq!(status, "disrupted");
    assert_eq!(reason, None);
    assert_eq!(changed, start + Duration::minutes(30));
    assert_eq!(w.status_of(testing).await.0, "testing");
    assert_eq!(w.status_of(reactivated).await.0, "active");
    // Putaran berikutnya tidak mengubah lagi.
    sweep_integration_health(&w.app, &clock, settings)
        .await
        .unwrap();
    assert_eq!(w.events_of(failing).await.len(), 1);

    // Admin tidak dapat memilih Terganggu, tetapi Terganggu dapat dinonaktifkan atau diuji ulang.
    let viewer = w.admin(&["verifier"]).await;
    let d = w.get(&viewer, &detail_path(failing)).await;
    assert_eq!(
        d.json()["data"]["allowed_statuses"],
        json!(["testing", "active", "inactive"])
    );

    // Masih gagal: tetap Terganggu.
    clock.set(start + Duration::minutes(40));
    sweep_integration_health(&w.app, &clock, settings)
        .await
        .unwrap();
    assert_eq!(w.status_of(failing).await.0, "disrupted");
    // Sinkron berhasil setelah menjadi Terganggu: pulih.
    w.set_health(
        failing,
        Some(start + Duration::minutes(41)),
        Some(start + Duration::minutes(35)),
        None,
    )
    .await;
    clock.set(start + Duration::minutes(42));
    sweep_integration_health(&w.app, &clock, settings)
        .await
        .unwrap();
    assert_eq!(w.status_of(failing).await.0, "active");

    let events = w.events_of(failing).await;
    assert_eq!(events.len(), 2, "{events:?}");
    audit_support::assert_events_complete(&events, &["e_10"]);
    assert_eq!(events[0]["action_name"], "partner_integration_disrupted");
    assert_eq!(events[1]["action_name"], "partner_integration_recovered");
    for e in &events {
        assert_eq!(e["actor_type"], "system");
    }
    assert!(w.events_of(testing).await.is_empty());
    assert!(w.events_of(reactivated).await.is_empty());
}

// trace: US-1405 AC3, TC-US-1405-3 (KPI-03/KPI-04 termasuk RME; Terganggu/Nonaktif tidak terhitung), AB-64
#[tokio::test(flavor = "multi_thread")]
async fn integrated_counts_include_rme_and_exclude_disrupted_inactive_and_non_active_partners() {
    let w = world().await;
    let now = SystemClock.now();
    let mut ids = Vec::new();
    for (kind, source, lifecycle, integration) in [
        ("clinic", "own_system", "active", "active"),
        ("clinic", "rme_minimal", "active", "active"),
        ("lab", "rme_minimal", "active", "active"),
        ("clinic", "own_system", "active", "disrupted"),
        ("lab", "own_system", "active", "inactive"),
        ("clinic", "own_system", "inactive", "active"),
        ("lab", "own_system", "active", "testing"),
    ] {
        ids.push(w.partner(kind, source, lifecycle, integration, now).await.0);
    }
    let counts = catalog::integrated_partner_counts(&w.app, Some(ids.as_slice()))
        .await
        .unwrap();
    assert_eq!((counts.clinics, counts.labs), (2, 1));
}
