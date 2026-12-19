//! Layar kelola admin backoffice `/backoffice/v1/admin-accounts` (F1-T67, US-208 AC1–AC3, AC6, AC7) lewat HTTP
//! sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan, validator token realm `admin`,
//! `pasien`, dan `korporat`, resolver akun di atas PostgreSQL) dan `AdminAccounts` terpasang seperti di `serve`
//! (tanpa klien Keycloak, ADR-030).
//!
//! Skenario: daftar akun (isi, `is_self`, tanpa cache); hanya Super Admin (enam sub-peran lain 403, tanpa token
//! atau token realm lain 401, use case tidak terpasang 503); ganti sub-peran sukses dengan audit E-11 lengkap
//! dan bersih dari NIK/email; negatif: akun sendiri (AC3), Auditor terakhir (AC7), Auditor digabung (AC6),
//! sub-peran kosong/tidak dikenal/tidak berubah, Verifikator tanpa atau dengan NIK salah, akun nonaktif,
//! akun tidak ada, ID bukan UUID, badan rusak. Tanpa variabel database, test GAGAL.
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

use authz::{AdminSubRole, DenialSink};
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request, request_json, request_with_body,
};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::new_admin;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::identity::api::{AccountChangeListener, AdminAccounts, IdpNotConfigured};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

/// Test yang menyentuh Auditor (aturan "Auditor aktif terakhir") berjalan bergantian.
static AUDITORS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const LIST: &str = "/backoffice/v1/admin-accounts";
/// NIK staf sintetis berawalan `99` (bukan kode wilayah nyata).
const STAFF_NIK: &str = "9900000000000007";

fn secret_url(var: &str) -> String {
    EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"))
        .expose()
        .clone()
}

struct Fixture {
    addr: SocketAddr,
    keys: TestKeys,
    pool: PgPool,
    /// Pembaca `audit_outbox` (login relay).
    relay: PgPool,
}

impl Fixture {
    async fn new(configured: bool) -> Self {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&secret_url("RS_TEST_DB_APP_URL"))
            .await
            .unwrap();
        let keys = TestKeys::generate();
        let files = Arc::new(common::unused_file_storage());
        let mut state = AppState::new(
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
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        let directory = common::account_directory(pool.clone());
        if configured {
            let keyring = crypto::NikBlindIndexKeyring::new(vec![(
                1,
                crypto::secret_bytes(vec![7u8; crypto::BLIND_INDEX_KEY_LEN]),
            )])
            .unwrap();
            state = state.with_admin_accounts(
                AdminAccounts::new(
                    pool.clone(),
                    Arc::new(IdpNotConfigured),
                    Arc::clone(&directory) as Arc<dyn AccountChangeListener>,
                    Arc::new(SystemClock),
                )
                .with_staff_nik_index(Arc::new(keyring)),
            );
        }
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let denials = DenialSink::start(
            64,
            2,
            Some(Arc::new(AuditDenialRecorder::new(
                pool.clone(),
                Arc::new(SystemClock),
            ))),
        )
        .unwrap();
        let app = build_router(state, auth, directory.clone(), directory, denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        let relay = PgPoolOptions::new()
            .max_connections(2)
            .connect(&secret_url("RS_TEST_DB_RELAY_URL"))
            .await
            .unwrap();
        Self {
            addr,
            keys,
            pool,
            relay,
        }
    }

    /// Akun admin aktif dengan sub-peran `roles`; mengembalikan (ID akun, token).
    async fn admin(&self, roles: &[AdminSubRole]) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, roles).await;
        (
            id,
            common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        )
    }

    async fn get(&self, token: &str) -> Resp {
        request(
            self.addr,
            "GET",
            LIST,
            &[&format!("Authorization: Bearer {token}")],
        )
        .await
    }

    async fn create(&self, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            LIST,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn deactivate(&self, target: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            &format!("{LIST}/{target}/deactivate"),
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn status(&self, id: Uuid) -> String {
        sqlx::query_scalar!("SELECT status FROM app.account WHERE id = $1", id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    async fn put(&self, target: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "PUT",
            &format!("{LIST}/{target}/sub-roles"),
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }
}

impl Fixture {
    async fn put_apps(&self, target: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "PUT",
            &format!("{LIST}/{target}/apps"),
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }
}

/// Mencabut semua aplikasi `id` kecuali `keep` langsung di database (fixture CR-063).
async fn keep_only_apps(pool: &PgPool, id: Uuid, keep: &[&str]) {
    sqlx::query(
        "UPDATE app.rs_admin_app_access SET deleted_at = now(), delete_reason = 'uji', updated_at = now() \
         WHERE account_id = $1 AND deleted_at IS NULL AND NOT (app = ANY($2))",
    )
    .bind(id)
    .bind(keep)
    .execute(pool)
    .await
    .unwrap();
}

// trace: CR-063, KEPUTUSAN-1850 (ganti aplikasi lewat HTTP; NEGATIF: bukan Super Admin 403, Super Admin tanpa aplikasi
// Umum 403 2003 karena rute Kelola admin milik Umum, akun sendiri 409 3101, kosong/tidak dikenal 422, ID bukan UUID 404)
#[tokio::test]
async fn super_admin_changes_apps_and_the_route_requires_the_general_app() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (staff, staff_token) = f.admin(&[AdminSubRole::Content]).await;
    let target = staff.hyphenated().to_string();

    let r = f
        .put_apps(
            &target,
            &token,
            &json!({"apps": ["public_site", "general"]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["granted"], json!([]));
    assert_eq!(
        d["revoked"],
        json!([
            "patient_app",
            "practitioner_app",
            "corporate_web",
            "partner_portal"
        ])
    );
    common::assert_sukses("PUT", "/backoffice/v1/admin-accounts/{account_id}/apps");

    // Bukan Super Admin.
    let r = f
        .put_apps(
            &sa.hyphenated().to_string(),
            &staff_token,
            &json!({"apps": ["general"]}),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(code(&r), "2003");
    // Akun sendiri.
    let r = f
        .put_apps(
            &sa.hyphenated().to_string(),
            &token,
            &json!({"apps": ["general"]}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3101");
    // Kosong, tidak berubah, kode tidak dikenal.
    for (body, field_code) in [
        (json!({"apps": []}), "required"),
        (json!({"apps": ["general", "public_site"]}), "no_change"),
        (json!({"apps": ["semua"]}), "invalid_format"),
    ] {
        let r = f.put_apps(&target, &token, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
        assert!(
            field_codes(&r).iter().any(|c| c == field_code),
            "{body} {}",
            r.body
        );
    }
    let r = f
        .put_apps("bukan-uuid", &token, &json!({"apps": ["general"]}))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Super Admin tanpa aplikasi Umum: rute Kelola admin (aplikasi Umum) ditolak 403 walau sub-perannya benar.
    let (sa2, sa2_token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    keep_only_apps(&f.pool, sa2, &["patient_app"]).await;
    let r = f
        .put_apps(&target, &sa2_token, &json!({"apps": ["general"]}))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(code(&r), "2003");
    common::assert_gagal("PUT", "/backoffice/v1/admin-accounts/{account_id}/apps");
    let r = f.get(&sa2_token).await;
    assert_eq!(r.status, 403, "daftar admin juga milik Umum: {}", r.body);
    assert_eq!(
        active_apps(&f.pool, staff).await,
        ["general", "public_site"]
    );
}

async fn active_apps(pool: &PgPool, id: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT app FROM app.rs_admin_app_access WHERE account_id = $1 AND deleted_at IS NULL ORDER BY app",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn active_roles(pool: &PgPool, id: Uuid) -> Vec<String> {
    sqlx::query_scalar!(
        "SELECT sub_role FROM app.rs_admin_role WHERE account_id = $1 AND deleted_at IS NULL \
         ORDER BY sub_role",
        id
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn events(pool: &PgPool, id: Uuid) -> Vec<Value> {
    let all: Vec<Value> =
        sqlx::query_scalar!("SELECT payload FROM app.audit_outbox ORDER BY occurred_at, id")
            .fetch_all(pool)
            .await
            .unwrap();
    let id = id.to_string();
    all.into_iter()
        .filter(|p| p["object_id"].as_str() == Some(id.as_str()))
        .collect()
}

/// Event E-11 hasil gagal untuk objek `id` dengan kode alasan `reason`: lengkap menurut PRD §7.2, tanpa
/// email, nama, atau NIK, dan `actor_account_id` = pelaku.
async fn assert_rejection_audited(pool: &PgPool, id: Uuid, actor: Uuid, reason: &str) {
    let evs = events(pool, id).await;
    let hit: Vec<Value> = evs
        .into_iter()
        .filter(|e| {
            e["outcome"] == "failure"
                && e["outcome_reason_code"] == reason
                && e["action_name"] == "sub_role_change_rejected"
        })
        .collect();
    assert!(!hit.is_empty(), "event gagal {reason} tidak tercatat");
    audit_support::assert_events_complete(&hit, &["e_11"]);
    for e in &hit {
        assert_eq!(e["actor_account_id"], actor.hyphenated().to_string());
    }
    let text = serde_json::to_string(&hit).unwrap();
    assert!(!text.contains("@example.com") && !text.contains("Admin Sintetis"));
}

fn field_codes(r: &Resp) -> Vec<String> {
    r.json()["metadata"]["errors"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|e| e["code"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn super_admin_lists_accounts_with_roles_and_is_self() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (other, _) = f
        .admin(&[AdminSubRole::Finance, AdminSubRole::Content])
        .await;
    let r = f.get(&token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let data = r.json()["data"]["items"].as_array().unwrap().clone();
    let find = |id: Uuid| {
        data.iter()
            .find(|a| a["account_id"] == id.hyphenated().to_string())
            .unwrap_or_else(|| panic!("akun {id} tidak ada di daftar"))
            .clone()
    };
    let me = find(sa);
    assert_eq!(me["is_self"], true);
    assert_eq!(me["status"], "active");
    assert_eq!(me["sub_roles"], json!(["super_admin"]));
    // CR-063: aplikasi urut tampilan (fixture memegang semuanya).
    assert_eq!(
        me["apps"],
        json!([
            "patient_app",
            "practitioner_app",
            "corporate_web",
            "partner_portal",
            "public_site",
            "general"
        ])
    );
    let o = find(other);
    assert_eq!(o["is_self"], false);
    assert_eq!(
        o["sub_roles"],
        json!(["finance", "content"]),
        "urutan sub-peran PRD"
    );
    assert!(o["email"].as_str().unwrap().contains('@'));
    assert_eq!(o["full_name"], "Admin Sintetis");
    common::assert_sukses("GET", "/backoffice/v1/admin-accounts");
}

#[tokio::test]
async fn only_super_admin_can_list_or_change_and_misconfiguration_fails_closed() {
    let _serial = AUDITORS.lock().await;
    let f = Fixture::new(true).await;
    let (target, _) = f.admin(&[AdminSubRole::Content]).await;
    let target = target.hyphenated().to_string();
    let body = json!({"sub_roles": ["finance"]});
    for role in AdminSubRole::ALL
        .into_iter()
        .filter(|r| *r != AdminSubRole::SuperAdmin)
    {
        let (_, token) = f.admin(&[role]).await;
        assert_eq!(f.get(&token).await.status, 403, "{role}");
        let r = f.put(&target, &token, &body).await;
        assert_eq!(r.status, 403, "{role}");
        assert_eq!(code(&r), "2003");
    }
    // Tanpa token dan token realm lain: 401.
    assert_eq!(request(f.addr, "GET", LIST, &[]).await.status, 401);
    let (_, sub) = new_admin(&f.pool, &[AdminSubRole::SuperAdmin]).await;
    for (key, iss, aud) in [
        (&f.keys.pasien, PASIEN_ISS, PASIEN_AUD),
        (&f.keys.korporat, KORPORAT_ISS, KORPORAT_AUD),
    ] {
        let token = common::token(key, iss, aud, &sub);
        assert_eq!(f.get(&token).await.status, 401);
        assert_eq!(f.put(&target, &token, &body).await.status, 401);
    }
    assert_eq!(
        active_roles(&f.pool, target.parse().unwrap()).await,
        ["content"],
        "penolakan tanpa perubahan"
    );
    // Use case tidak terpasang: 503 (gagal tertutup), juga untuk Super Admin.
    let off = Fixture::new(false).await;
    let (_, token) = off.admin(&[AdminSubRole::SuperAdmin]).await;
    assert_eq!(off.get(&token).await.status, 503);
    assert_eq!(off.put(&target, &token, &body).await.status, 503);
}

#[tokio::test]
async fn super_admin_changes_sub_roles_with_clean_audit() {
    let f = Fixture::new(true).await;
    let (_sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (target, _) = f.admin(&[AdminSubRole::Content]).await;
    let r = f
        .put(
            &target.hyphenated().to_string(),
            &token,
            &json!({"sub_roles": ["finance", "customer_service"]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["granted"], json!(["customer_service", "finance"]));
    assert_eq!(d["revoked"], json!(["content"]));
    assert_eq!(
        active_roles(&f.pool, target).await,
        ["customer_service", "finance"]
    );
    let evs = events(&f.relay, target).await;
    audit_support::assert_events_complete(&evs, &["e_11"]);
    assert_eq!(evs.len(), 3);
    let text = serde_json::to_string(&evs).unwrap();
    assert!(!text.contains("@example.com"), "email tidak boleh di audit");
    for e in &evs {
        assert_eq!(e["source_component"], "backoffice");
        assert!(e["source_ip"].is_string(), "IP klien tercatat");
    }
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/admin-accounts/{account_id}/sub-roles",
    );
}

#[tokio::test]
async fn verifier_requires_staff_nik_and_nik_never_reaches_audit_or_response() {
    let f = Fixture::new(true).await;
    let (_sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (target, _) = f.admin(&[AdminSubRole::Content]).await;
    let t = target.hyphenated().to_string();
    // Tanpa NIK dan NIK salah bentuk: 422 per isian, tanpa perubahan.
    let r = f.put(&t, &token, &json!({"sub_roles": ["verifier"]})).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), ["required"]);
    let r = f
        .put(
            &t,
            &token,
            &json!({"sub_roles": ["verifier"], "staff_nik": "12345"}),
        )
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(field_codes(&r), ["invalid_format"]);
    assert!(
        !r.body.contains("12345"),
        "nilai NIK tidak dipantulkan: {}",
        r.body
    );
    assert_eq!(active_roles(&f.pool, target).await, ["content"]);
    // NIK sah: sukses; hanya blind index tersimpan.
    let r = f
        .put(
            &t,
            &token,
            &json!({"sub_roles": ["verifier"], "staff_nik": STAFF_NIK}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(STAFF_NIK));
    assert_eq!(active_roles(&f.pool, target).await, ["verifier"]);
    let stored = sqlx::query_scalar!(
        "SELECT staff_nik_bidx FROM app.account WHERE id = $1",
        target
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(stored.is_some());
    let evs = events(&f.relay, target).await;
    audit_support::assert_events_complete(&evs, &["e_11"]);
    assert!(!serde_json::to_string(&evs).unwrap().contains(STAFF_NIK));
    // Mencabut Verifikator mengosongkan blind index.
    let r = f.put(&t, &token, &json!({"sub_roles": ["content"]})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let stored = sqlx::query_scalar!(
        "SELECT staff_nik_bidx FROM app.account WHERE id = $1",
        target
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(stored.is_none());
}

#[tokio::test]
async fn business_rules_are_enforced_with_registered_codes() {
    let _serial = AUDITORS.lock().await;
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    // AC3: tidak mengubah sub-peran akun sendiri.
    let r = f
        .put(
            &sa.hyphenated().to_string(),
            &token,
            &json!({"sub_roles": ["super_admin", "content"]}),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3101"), "{}", r.body);
    assert_eq!(active_roles(&f.pool, sa).await, ["super_admin"]);
    assert_rejection_audited(&f.relay, sa, sa, "self_role_change").await;

    // AC7: Auditor aktif terakhir. Auditor uji dibuat dulu, lalu semua Auditor lain dinonaktifkan tepat sebelum
    // permintaan.
    // Biner test lain (proses terpisah, mutex `AUDITORS` tidak berlaku) dapat membuat Auditor aktif di antara
    // penonaktifan dan permintaan. Jawaban 200 hanya diterima sebagai "ulangi" bila memang ada Auditor aktif lain saat
    // itu; tanpa Auditor lain, 200 = aturan AC7 rusak dan test gagal.
    let mut attempt = 0;
    let (auditor, r) = loop {
        attempt += 1;
        let (auditor, _) = f.admin(&[AdminSubRole::Auditor]).await;
        sqlx::query!(
            "UPDATE app.account SET status = 'inactive', status_reason = 'uji', status_changed_at = now() \
             WHERE id <> $1 AND status = 'active' AND id IN (SELECT account_id FROM app.rs_admin_role \
                          WHERE sub_role = 'auditor' AND deleted_at IS NULL)",
            auditor
        )
        .execute(&f.pool)
        .await
        .unwrap();
        let r = f
            .put(
                &auditor.hyphenated().to_string(),
                &token,
                &json!({"sub_roles": ["content"]}),
            )
            .await;
        if r.status == 200 {
            let others = other_active_auditors(&f.pool, auditor).await;
            assert!(
                others > 0,
                "Auditor aktif terakhir boleh dicabut: {}",
                r.body
            );
            assert!(
                attempt < 5,
                "Auditor dari test lain terus muncul: {}",
                r.body
            );
            continue;
        }
        break (auditor, r);
    };
    assert_eq!((r.status, code(&r).as_str()), (409, "3103"), "{}", r.body);
    assert_eq!(active_roles(&f.pool, auditor).await, ["auditor"]);
    assert_rejection_audited(&f.relay, auditor, sa, "last_auditor").await;

    // AC6: Auditor tidak digabung sub-peran lain (pemisahan tugas).
    let (staff, _) = f.admin(&[AdminSubRole::Content]).await;
    let s = staff.hyphenated().to_string();
    let r = f
        .put(&s, &token, &json!({"sub_roles": ["auditor", "content"]}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), ["auditor_exclusive"]);
    assert!(r.body.contains("Pemisahan tugas"));
    assert_rejection_audited(&f.relay, staff, sa, "auditor_not_exclusive").await;

    // Kosong, tidak dikenal, tidak berubah, isian asing.
    let r = f.put(&s, &token, &json!({"sub_roles": []})).await;
    assert_eq!((r.status, field_codes(&r)), (422, vec!["required".into()]));
    for bad in [
        json!({"sub_roles": ["root"]}),
        json!({"sub_roles": "content"}),
        json!({}),
        json!({"sub_roles": ["content"], "status": "active"}),
    ] {
        let r = f.put(&s, &token, &bad).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(field_codes(&r), ["invalid_format"], "{bad}");
    }
    let r = f.put(&s, &token, &json!({"sub_roles": ["content"]})).await;
    assert_eq!(r.status, 422);
    assert_eq!(field_codes(&r), ["no_change"]);

    // Akun nonaktif ditolak; akun tidak ada dan ID bukan UUID = 404.
    let (gone, _) = f.admin(&[AdminSubRole::Content]).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_reason = 'uji', status_changed_at = now() \
         WHERE id = $1",
        gone
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f
        .put(
            &gone.hyphenated().to_string(),
            &token,
            &json!({"sub_roles": ["finance"]}),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    let r = f
        .put(
            &new_id().hyphenated().to_string(),
            &token,
            &json!({"sub_roles": ["finance"]}),
        )
        .await;
    assert_eq!(r.status, 404);
    let r = f
        .put("bukan-uuid", &token, &json!({"sub_roles": ["finance"]}))
        .await;
    assert_eq!(r.status, 404);
    assert_eq!(active_roles(&f.pool, staff).await, ["content"]);
    // Penolakan aturan hanya menulis event hasil gagal, tidak ada event perubahan sukses.
    let evs = events(&f.relay, staff).await;
    assert!(!evs.is_empty());
    assert!(evs.iter().all(|e| e["outcome"] == "failure"), "{evs:?}");
    audit_support::assert_events_complete(&evs, &["e_11"]);
}

#[tokio::test]
async fn malformed_bodies_are_rejected_before_any_change() {
    let f = Fixture::new(true).await;
    let (_, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (target, _) = f.admin(&[AdminSubRole::Content]).await;
    let path = format!("{LIST}/{}/sub-roles", target.hyphenated());
    let auth = format!("Authorization: Bearer {token}");
    let r = request_with_body(
        f.addr,
        "PUT",
        &path,
        &[&auth, "Content-Type: application/json"],
        Some(b"{bukan json"),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = request_with_body(
        f.addr,
        "PUT",
        &path,
        &[&auth, "Content-Type: text/plain"],
        Some(br#"{"sub_roles":["finance"]}"#),
    )
    .await;
    assert_eq!(r.status, 415);
    assert_eq!(active_roles(&f.pool, target).await, ["content"]);
}

/// Status untuk Super Admin yang sub-perannya sudah dicabut tetapi tokennya masih berlaku (penegak kebijakan
/// membaca sub-peran dari database: sub-peran tidak cocok = 403).
const DEMOTED_STATUS: u16 = 403;

#[tokio::test]
async fn demoted_super_admin_is_rejected_even_with_a_still_valid_token() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    // Sub-perannya dicabut di database sesudah token terbit (token tetap berlaku sampai kedaluwarsa).
    sqlx::query!(
        "UPDATE app.rs_admin_role SET deleted_at = now(), deleted_by = $1, delete_reason = 'uji' \
         WHERE account_id = $1",
        sa
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let (target, _) = f.admin(&[AdminSubRole::Content]).await;
    let r = f
        .put(
            &target.hyphenated().to_string(),
            &token,
            &json!({"sub_roles": ["finance"]}),
        )
        .await;
    assert_eq!(r.status, DEMOTED_STATUS, "{}", r.body);
    assert_eq!(active_roles(&f.pool, target).await, ["content"]);
    let r = f.get(&token).await;
    assert_eq!(r.status, DEMOTED_STATUS, "{}", r.body);
}

// ------------------------------------------------------------- US-208 AC1, AC2, AC5, AC7 (TD-102): buat dan nonaktifkan

fn unique_email(tag: &str) -> String {
    format!("{tag}-{}@example.com", &new_id().simple().to_string()[24..])
}

// trace: US-208 AC1, TD-102, ADR-030 langkah 5 (buat akun lewat HTTP: 201, undangan diproses worker, tanpa Keycloak di
// api; audit E-10/E-11 bersih dari email, nama, dan NIK)
#[tokio::test]
async fn super_admin_creates_an_admin_account_that_waits_for_the_idp_worker() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let mail = unique_email("staf-baru");
    let r = f
        .create(
            &token,
            &json!({"email": mail.to_uppercase(), "full_name": "Staf Baru Sintetis",
                    "sub_roles": ["verifier", "customer_service"], "apps": ["general"], "staff_nik": STAFF_NIK}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["status"], "pending_provisioning");
    let id: Uuid = d["account_id"].as_str().unwrap().parse().unwrap();
    assert!(!r.body.contains(STAFF_NIK));
    common::assert_sukses("POST", "/backoffice/v1/admin-accounts");
    assert_eq!(f.status(id).await, "pending_provisioning");
    let stored: String = sqlx::query_scalar!("SELECT email FROM app.account WHERE id = $1", id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    assert_eq!(stored, mail, "email disimpan huruf kecil");
    assert_eq!(
        active_roles(&f.pool, id).await,
        ["customer_service", "verifier"]
    );
    let intent: (String, String, String) = sqlx::query_as(
        "SELECT operation, purpose, idp_realm FROM app.idp_provisioning_intent WHERE account_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        intent,
        (
            "create_user".into(),
            "admin_invitation".into(),
            "admin".into()
        )
    );
    // Daftar menampilkan status "undangan diproses".
    let list = f.get(&token).await;
    let row = list.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account_id"] == id.hyphenated().to_string())
        .cloned()
        .unwrap();
    assert_eq!(row["status"], "pending_provisioning");
    let evs = events(&f.relay, id).await;
    audit_support::assert_events_complete(&evs, &["e_10", "e_11"]);
    let text = serde_json::to_string(&evs).unwrap();
    assert!(!text.contains(&mail) && !text.contains("Staf Baru") && !text.contains(STAFF_NIK));
    assert!(
        evs.iter()
            .all(|e| e["actor_account_id"] == sa.hyphenated().to_string())
    );

    // Email yang sama ditolak 422 tanpa akun kedua.
    let r = f
        .create(
            &token,
            &json!({"email": mail, "full_name": "Kembar", "sub_roles": ["content"], "apps": ["general"]}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(code(&r), "1001");
    assert_eq!(field_codes(&r), ["already_registered"]);
}

// trace: US-208 AC1, AC6, US-201 AC8 (negatif buat akun: bukan Super Admin, isian salah, Auditor digabung, NIK kurang,
// badan rusak, use case tidak terpasang)
#[tokio::test]
async fn admin_account_creation_rejects_non_super_admins_and_invalid_input_without_side_effects() {
    let f = Fixture::new(true).await;
    let (_sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let mail = unique_email("ditolak");
    let ok_body = json!({"email": mail, "full_name": "Ditolak", "sub_roles": ["content"], "apps": ["general"]});
    for role in AdminSubRole::ALL
        .into_iter()
        .filter(|r| *r != AdminSubRole::SuperAdmin)
    {
        let (_, t) = f.admin(&[role]).await;
        let r = f.create(&t, &ok_body).await;
        assert_eq!(r.status, 403, "{role}");
        assert_eq!(code(&r), "2003");
    }
    let cases = [
        (
            json!({"email": "bukan-email", "full_name": "X", "sub_roles": ["content"], "apps": ["general"]}),
            "invalid_format",
        ),
        (
            json!({"email": mail, "full_name": "  ", "sub_roles": ["content"], "apps": ["general"]}),
            "invalid",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": [], "apps": ["general"]}),
            "required",
        ),
        // CR-063: minimal satu aplikasi; aplikasi tidak dikenal = format tidak valid.
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["content"], "apps": []}),
            "required",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["content"]}),
            "invalid_format",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["content"], "apps": ["semua"]}),
            "invalid_format",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["auditor", "content"], "apps": ["general"]}),
            "auditor_exclusive",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["verifier"], "apps": ["general"]}),
            "required",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["verifier"], "apps": ["general"], "staff_nik": "123"}),
            "invalid_format",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["content"], "apps": ["general"], "role": "x"}),
            "invalid_format",
        ),
        (
            json!({"email": mail, "full_name": "X", "sub_roles": ["root"], "apps": ["general"]}),
            "invalid_format",
        ),
    ];
    for (body, field_code) in cases {
        let r = f.create(&token, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
        assert!(
            field_codes(&r).iter().any(|c| c == field_code),
            "{body} {}",
            r.body
        );
    }
    let raw = request_with_body(
        f.addr,
        "POST",
        LIST,
        &[
            &format!("Authorization: Bearer {token}"),
            "Content-Type: application/json",
        ],
        Some(b"{rusak"),
    )
    .await;
    assert_eq!(raw.status, 400);
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.account WHERE email = $1"#,
        mail
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 0, "penolakan tanpa akun");
    let off = Fixture::new(false).await;
    let (_, t) = off.admin(&[AdminSubRole::SuperAdmin]).await;
    assert_eq!(off.create(&t, &ok_body).await.status, 503);
}

// trace: US-208 AC2, AC5, TD-102 (nonaktifkan lewat HTTP: 200 + niat disable_user; negatif 3101, 3005 akun nonaktif
// atau undangan masih diproses, 403 bukan Super Admin, 404, 422 alasan kosong)
#[tokio::test]
async fn super_admin_deactivates_other_admins_with_registered_rejections() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (staff, staff_token) = f.admin(&[AdminSubRole::Content]).await;
    let target = staff.hyphenated().to_string();
    let reason = json!({"reason": "Kontrak kerja berakhir"});

    let r = f.deactivate(&target, &staff_token, &reason).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = f
        .deactivate(&sa.hyphenated().to_string(), &token, &reason)
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3101");
    let r = f
        .deactivate(&target, &token, &json!({"reason": "   "}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = f
        .deactivate(&target, &token, &json!({"reason": "x", "extra": 1}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(f.status(staff).await, "active");

    let r = f.deactivate(&target, &token, &reason).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["status"], "inactive");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/admin-accounts/{account_id}/deactivate",
    );
    assert_eq!(f.status(staff).await, "inactive");
    let intent: (String, String, String) = sqlx::query_as(
        "SELECT operation, purpose, idp_realm FROM app.idp_provisioning_intent WHERE account_id = $1",
    )
    .bind(staff)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        intent,
        (
            "disable_user".into(),
            "account_deactivation".into(),
            "admin".into()
        )
    );
    let evs = events(&f.relay, staff).await;
    audit_support::assert_events_complete(&evs, &["e_10"]);
    assert!(!serde_json::to_string(&evs).unwrap().contains("Kontrak"));

    let r = f.deactivate(&target, &token, &reason).await;
    assert_eq!(r.status, 409);
    assert_eq!(code(&r), "3005");
    let r = f
        .deactivate(&new_id().hyphenated().to_string(), &token, &reason)
        .await;
    assert_eq!(r.status, 404);
    let r = f.deactivate("bukan-uuid", &token, &reason).await;
    assert_eq!(r.status, 404);

    // Undangan yang masih diproses worker belum dapat dinonaktifkan (3005).
    let created = f
        .create(
            &token,
            &json!({"email": unique_email("diproses"), "full_name": "Diproses", "sub_roles": ["content"], "apps": ["general"]}),
        )
        .await;
    assert_eq!(created.status, 201, "{}", created.body);
    let fresh = created.json()["data"]["account_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = f.deactivate(&fresh, &token, &reason).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3005");
    assert_eq!(
        f.status(fresh.parse().unwrap()).await,
        "pending_provisioning"
    );
}

// trace: US-208 AC7 (Auditor aktif terakhir tidak dapat dinonaktifkan lewat HTTP, 3103)
#[tokio::test]
async fn last_active_auditor_cannot_be_deactivated_over_http() {
    let _serial = AUDITORS.lock().await;
    let f = Fixture::new(true).await;
    let (_sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    // Auditor uji dibuat dulu, lalu semua Auditor lain dinonaktifkan tepat sebelum permintaan. Auditor dari biner test
    // lain yang muncul di antaranya membuat 200 sah; itu hanya diterima sebagai "ulangi" bila memang ada Auditor aktif
    // lain (lihat `business_rules_are_enforced_with_registered_codes`).
    let mut attempt = 0;
    let (auditor, r) = loop {
        attempt += 1;
        let (auditor, _) = f.admin(&[AdminSubRole::Auditor]).await;
        sqlx::query!(
            "UPDATE app.account SET status = 'inactive', status_reason = 'uji', status_changed_at = now() \
             WHERE id <> $1 AND status = 'active' AND id IN (SELECT account_id FROM app.rs_admin_role \
                          WHERE sub_role = 'auditor' AND deleted_at IS NULL)",
            auditor
        )
        .execute(&f.pool)
        .await
        .unwrap();
        let r = f
            .deactivate(
                &auditor.hyphenated().to_string(),
                &token,
                &json!({"reason": "Pindah tugas"}),
            )
            .await;
        if r.status == 200 {
            let others = other_active_auditors(&f.pool, auditor).await;
            assert!(
                others > 0,
                "Auditor aktif terakhir boleh dinonaktifkan: {}",
                r.body
            );
            assert!(
                attempt < 5,
                "Auditor dari test lain terus muncul: {}",
                r.body
            );
            continue;
        }
        break (auditor, r);
    };
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3103");
    assert_eq!(f.status(auditor).await, "active");
}

/// Jumlah Auditor aktif selain `auditor` (untuk membedakan 200 sah karena Auditor dari biner test lain dari aturan
/// "Auditor aktif terakhir" yang rusak).
async fn other_active_auditors(pool: &PgPool, auditor: Uuid) -> i64 {
    sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM app.account a JOIN app.rs_admin_role r ON r.account_id = a.id \
         WHERE a.id <> $1 AND a.status = 'active' AND r.sub_role = 'auditor' AND r.deleted_at IS NULL",
        auditor
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn cancel_invitation(addr: SocketAddr, target: &str, token: &str) -> Resp {
    request(
        addr,
        "POST",
        &format!("{LIST}/{target}/cancel-invitation"),
        &[&format!("Authorization: Bearer {token}")],
    )
    .await
}

/// Keadaan akun untuk pembatalan undangan: (status, terhapus, alasan hapus, NIK staf masih tersimpan).
async fn invitation_row(pool: &PgPool, id: Uuid) -> (String, bool, Option<String>, bool) {
    sqlx::query_as(
        "SELECT status, deleted_at IS NOT NULL, delete_reason, staff_nik_bidx IS NOT NULL \
         FROM app.account WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

// trace: US-208 TD-653 (`[USER]` 2026-12-12 "A"): batal undangan lewat HTTP: hanya Super Admin (2003), undangan diproses
// dan terkirim dibatalkan (sub-peran dicabut, NIK staf dikosongkan, audit E-10/E-11 bersih), sudah dibatalkan/diterima/
// dinonaktifkan 3005 dengan audit hasil gagal, ID tidak ada atau bukan UUID 404, email bebas lagi sesudah pembatalan
#[tokio::test]
async fn super_admin_cancels_unaccepted_invitations_with_registered_rejections() {
    let f = Fixture::new(true).await;
    let (sa, token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (staff, staff_token) = f.admin(&[AdminSubRole::Content]).await;
    let mail = unique_email("batal");
    let created = f
        .create(
            &token,
            &json!({"email": mail, "full_name": "Undangan Batal Sintetis",
                    "sub_roles": ["verifier", "content"], "apps": ["general"], "staff_nik": STAFF_NIK}),
        )
        .await;
    assert_eq!(created.status, 201, "{}", created.body);
    let id: Uuid = created.json()["data"]["account_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let target = id.hyphenated().to_string();

    // NEGATIF: bukan Super Admin = 403 `2003` dari kebijakan rute, tanpa perubahan.
    let r = cancel_invitation(f.addr, &target, &staff_token).await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(code(&r), "2003");
    assert_eq!(
        invitation_row(&f.pool, id).await,
        ("pending_provisioning".into(), false, None, true)
    );
    assert_eq!(active_roles(&f.pool, id).await, ["content", "verifier"]);

    // Undangan yang masih diproses worker: dibatalkan dan dihapus lunak seketika.
    let r = cancel_invitation(f.addr, &target, &token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["status"], "invitation_cancelled");
    assert_eq!(r.json()["data"]["account_id"], target);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/admin-accounts/{account_id}/cancel-invitation",
    );
    assert_eq!(
        invitation_row(&f.pool, id).await,
        (
            "pending_provisioning".into(),
            true,
            Some("admin_invitation_cancelled".into()),
            false
        )
    );
    assert!(active_roles(&f.pool, id).await.is_empty());
    let evs = events(&f.relay, id).await;
    let cancel: Vec<Value> = evs
        .iter()
        .filter(|e| e["action_name"] == "admin_invitation_cancelled")
        .cloned()
        .collect();
    assert_eq!(cancel.len(), 1, "{cancel:?}");
    audit_support::assert_events_complete(&cancel, &["e_10"]);
    assert_eq!(cancel[0]["outcome"], "success");
    assert_eq!(cancel[0]["actor_account_id"], sa.hyphenated().to_string());
    let revoked = evs
        .iter()
        .filter(|e| e["action_name"] == "sub_role_revoked")
        .count();
    assert_eq!(revoked, 2);
    let text = serde_json::to_string(&evs).unwrap();
    assert!(!text.contains(&mail) && !text.contains("Undangan Batal") && !text.contains(STAFF_NIK));
    // Daftar tidak lagi memuat undangan yang dihapus.
    let list = f.get(&token).await;
    assert!(
        !list.body.contains(&target),
        "undangan dibatalkan tidak tampil"
    );

    // Sudah dibatalkan: 409 `3005`, hasil gagal tercatat (E-10, kode alasan, tanpa data pribadi).
    let r = cancel_invitation(f.addr, &target, &token).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3005");
    let failed: Vec<Value> = events(&f.relay, id)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "admin_invitation_cancelled" && e["outcome"] == "failure")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(
        failed[0]["outcome_reason_code"],
        "invitation_already_cancelled"
    );
    audit_support::assert_events_complete(&failed, &["e_10"]);

    // Email bebas lagi: undangan ulang ke alamat yang sama diterima.
    let again = f
        .create(
            &token,
            &json!({"email": mail, "full_name": "Undangan Ulang", "sub_roles": ["content"], "apps": ["general"]}),
        )
        .await;
    assert_eq!(again.status, 201, "{}", again.body);

    // Undangan yang sudah terkirim (menunggu aktivasi; akun lama tanpa niat create_user): nonaktif seketika, tampil
    // "dibatalkan" di daftar tanpa sub-peran, worker menonaktifkan pengguna Keycloak lewat niat disable_user.
    let (sent, _t) = f.admin(&[AdminSubRole::Finance]).await;
    sqlx::query("UPDATE app.account SET status = 'pending_activation' WHERE id = $1")
        .bind(sent)
        .execute(&f.pool)
        .await
        .unwrap();
    let r = cancel_invitation(f.addr, &sent.hyphenated().to_string(), &token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(f.status(sent).await, "inactive");
    assert!(active_roles(&f.pool, sent).await.is_empty());
    let row = f.get(&token).await.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|a| a["account_id"] == sent.hyphenated().to_string())
        .cloned()
        .unwrap();
    assert_eq!(row["status"], "invitation_cancelled");
    assert_eq!(row["sub_roles"], json!([]));
    let intent: (String, String) = sqlx::query_as(
        "SELECT operation, purpose FROM app.idp_provisioning_intent WHERE account_id = $1",
    )
    .bind(sent)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        intent,
        ("disable_user".into(), "account_deactivation".into())
    );
    let r = cancel_invitation(f.addr, &sent.hyphenated().to_string(), &token).await;
    assert_eq!((r.status, code(&r)), (409, "3005".to_string()));

    // NEGATIF: undangan sudah diterima (akun aktif) = 409 `3005`, sub-peran tetap.
    let r = cancel_invitation(f.addr, &staff.hyphenated().to_string(), &token).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3005");
    assert_eq!(f.status(staff).await, "active");
    assert_eq!(active_roles(&f.pool, staff).await, ["content"]);
    let accepted: Vec<Value> = events(&f.relay, staff)
        .await
        .into_iter()
        .filter(|e| e["outcome_reason_code"] == "invitation_already_accepted")
        .collect();
    assert_eq!(accepted.len(), 1);

    // NEGATIF: akun yang dinonaktifkan biasa = 3005; akun tidak ada dan ID bukan UUID = 404.
    let r = f
        .deactivate(
            &staff.hyphenated().to_string(),
            &token,
            &json!({"reason": "Kontrak kerja berakhir"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = cancel_invitation(f.addr, &staff.hyphenated().to_string(), &token).await;
    assert_eq!((r.status, code(&r)), (409, "3005".to_string()));
    let r = cancel_invitation(f.addr, &new_id().hyphenated().to_string(), &token).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = cancel_invitation(f.addr, "bukan-uuid", &token).await;
    assert_eq!(r.status, 404, "{}", r.body);
    // Super Admin sendiri (aktif) = undangan sudah diterima.
    let r = cancel_invitation(f.addr, &sa.hyphenated().to_string(), &token).await;
    assert_eq!((r.status, code(&r)), (409, "3005".to_string()));
    assert_eq!(f.status(sa).await, "active");
}
