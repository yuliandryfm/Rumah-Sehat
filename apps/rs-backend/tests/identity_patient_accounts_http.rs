//! US-207 AC1, AC3, AC4 (T1; BR-060, KU-10, ADR-030): kelola akun pasien backoffice lewat HTTP sungguhan (router lengkap
//! proses `api`: penegak kebijakan, validator token realm `admin`/`pasien`, resolver akun di atas PostgreSQL + Valkey).
//!
//! Skenario: cari akun pasien dengan email persis; Layanan Pelanggan menonaktifkan akun pasien (status, alasan, niat
//! `disable_user`, E-10 lengkap tanpa alasan atau email) lalu token pasien itu ditolak `401` `2004` pada permintaan
//! berikutnya (KU-10); Super Admin mengaktifkan kembali setelah penonaktifan selesai diproses (niat `enable_user`,
//! E-10) dan token pasien diterima lagi. Negatif: Verifikator, Keuangan, Konten, Auditor, Petugas PDP `403`; token
//! realm pasien `401`; alasan kosong atau isian tak dikenal `422`; akun tidak ada, bukan UUID, atau akun admin `404`;
//! akun yang sudah nonaktif atau pendaftaran belum selesai `409` `3005`; aktifkan kembali akun aktif, akun yang
//! penonaktifannya masih diproses worker IdP, akun yang penonaktifannya gagal atau ditolak worker IdP (review keamanan
//! US-207 BLOKIR-2: nonaktifkan lagi dulu), atau akun yang sudah dianonimkan `409` `3005`. AC3: pasien dengan pesanan
//! klinik/lab Terkonfirmasi atau Check-in ditolak `409` `3005` sampai pesanan Selesai; penonaktifan yang bertemu
//! konfirmasi pembayaran yang sedang memegang kunci akun menunggu lalu ditolak `3005` (TD-1880). Tanpa variabel
//! database, test GAGAL.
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
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::new_admin;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

const SEARCH: &str = "/backoffice/v1/patient-account-searches";
const DEACTIVATE: &str = "/backoffice/v1/patient-accounts/{account_id}/deactivate";
const REACTIVATE: &str = "/backoffice/v1/patient-accounts/{account_id}/reactivate";
const SESSION_LIST: &str = "/patient/v1/session-lists/{session_list_id}";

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
    relay: PgPool,
}

/// Akun pasien sintetis.
struct Patient {
    id: Uuid,
    subject: String,
    email: String,
}

impl Fixture {
    async fn new() -> Self {
        let pool = PgPoolOptions::new()
            .max_connections(10)
            .connect(&secret_url("RS_TEST_DB_APP_URL"))
            .await
            .unwrap();
        let keys = TestKeys::generate();
        let files = Arc::new(common::unused_file_storage());
        let directory = common::account_directory(pool.clone());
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
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_session_revocations(Arc::clone(&directory));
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

    async fn admin(&self, roles: &[AdminSubRole]) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, roles).await;
        (
            id,
            common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        )
    }

    async fn patient(&self, status: &str) -> Patient {
        let id = new_id();
        let subject = format!("uji-pasien-{}", id.simple());
        let email = format!("pasien.{}@contoh.invalid", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
             full_name) VALUES ($1, 'patient', 'pasien', $2, $3, $4, now(), 'Pasien Sintetis')",
        )
        .bind(id)
        .bind(&subject)
        .bind(&email)
        .bind(status)
        .execute(&self.pool)
        .await
        .unwrap();
        Patient { id, subject, email }
    }

    fn patient_token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn post(&self, path: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            path,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn change(&self, template: &str, target: &str, token: &str, reason: &str) -> Resp {
        let path = template.replace("{account_id}", target);
        let r = self.post(&path, token, &json!({ "reason": reason })).await;
        common::assert_envelope("POST", template, &r);
        r
    }

    /// Permintaan pasien berikutnya: daftar sesi acak (akun aktif = `404` `3001`; nonaktif = `401` `2004`).
    async fn patient_request(&self, p: &Patient) -> Resp {
        let path = SESSION_LIST.replace("{session_list_id}", &new_id().hyphenated().to_string());
        request(
            self.addr,
            "GET",
            &path,
            &[&format!("Authorization: Bearer {}", self.patient_token(p))],
        )
        .await
    }

    async fn status(&self, id: Uuid) -> (String, Option<String>) {
        sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT status, status_reason FROM app.account WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn intents(&self, account: Uuid) -> Vec<(Uuid, String, String, String)> {
        sqlx::query_as::<_, (Uuid, String, String, String)>(
            "SELECT id, operation, purpose, idp_realm FROM app.idp_provisioning_intent WHERE account_id = $1 \
             ORDER BY created_at, id",
        )
        .bind(account)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// Hasil worker IdP: niat `pending` → `succeeded` (riwayat v2 + proyeksi), seperti `IntentStatusStore`.
    async fn settle(&self, intent: Uuid) {
        self.finish(intent, "succeeded", None).await;
    }

    /// Hasil worker IdP `to` (`succeeded`, `failed`, `rejected`) dengan kode alasan untuk hasil gagal.
    async fn finish(&self, intent: Uuid, to: &str, reason: Option<&str>) {
        sqlx::query(
            "INSERT INTO app.idp_provisioning_intent_status_event \
               (id, idp_provisioning_intent_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'pending', $3, $4, 'system', $5)",
        )
        .bind(new_id())
        .bind(intent)
        .bind(to)
        .bind(reason)
        .bind(new_id())
        .execute(&self.pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.idp_provisioning_intent_state SET status = $2, version = 2, updated_at = now() \
             WHERE idp_provisioning_intent_id = $1 AND version = 1",
        )
        .bind(intent)
        .bind(to)
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// `deactivation_state` hasil pencarian akun `p`.
    async fn deactivation_state(&self, token: &str, p: &Patient) -> Value {
        let r = self.post(SEARCH, token, &json!({ "email": p.email })).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["items"][0]["deactivation_state"].clone()
    }

    /// Event audit atas objek `id` (ID akun pasien unik per test, aman dari test lain yang menulis bersamaan).
    async fn events(&self, id: Uuid) -> Vec<Value> {
        let id = id.hyphenated().to_string();
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload->>'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(&id)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

// trace: US-207 (cari akun pasien dengan email persis; hanya Super Admin dan Layanan Pelanggan)
#[tokio::test]
async fn customer_service_finds_a_patient_account_by_exact_email_only() {
    let f = Fixture::new().await;
    let (_cs, token) = f.admin(&[AdminSubRole::CustomerService]).await;
    let p = f.patient("active").await;

    let r = f
        .post(SEARCH, &token, &json!({ "email": p.email.to_uppercase() }))
        .await;
    common::assert_envelope("POST", SEARCH, &r);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/backoffice/v1/patient-account-searches");
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["account_id"], p.id.hyphenated().to_string());
    assert_eq!(items[0]["status"], "active");
    assert_eq!(items[0]["full_name"], "Pasien Sintetis");
    assert_eq!(items[0]["anonymized"], false);
    assert_eq!(items[0]["deactivation_state"], Value::Null);
    assert!(items[0].get("idp_subject").is_none());

    // Bagian email saja bukan pencarian (422); email lain tanpa akun = daftar kosong.
    let local = p.email.split('@').next().unwrap().to_string();
    let r = f.post(SEARCH, &token, &json!({ "email": local })).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = f
        .post(
            SEARCH,
            &token,
            &json!({ "email": format!("tidak.ada.{}@contoh.invalid", new_id().simple()) }),
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"]["items"], json!([]));

    for role in [
        AdminSubRole::Verifier,
        AdminSubRole::Finance,
        AdminSubRole::Content,
        AdminSubRole::Auditor,
        AdminSubRole::PrivacyOfficer,
    ] {
        let (_, t) = f.admin(&[role]).await;
        let r = f.post(SEARCH, &t, &json!({ "email": p.email })).await;
        assert_eq!(r.status, 403, "{role:?}: {}", r.body);
    }
    let r = f
        .post(SEARCH, &f.patient_token(&p), &json!({ "email": p.email }))
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
}

// trace: US-207 AC1, AC4, KU-10 (nonaktifkan dengan alasan: akses tertutup seketika; aktifkan kembali dengan alasan:
// akses pulih), E-10 lengkap tanpa alasan atau email
#[tokio::test]
async fn deactivation_closes_access_immediately_and_reactivation_restores_it() {
    let f = Fixture::new().await;
    let (cs, cs_token) = f.admin(&[AdminSubRole::CustomerService]).await;
    let (_sa, sa_token) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let p = f.patient("active").await;
    let target = p.id.hyphenated().to_string();

    // Sebelum: token pasien diterima (daftar sesi acak tidak ada = 404).
    let before = f.patient_request(&p).await;
    assert_eq!(before.status, 404, "{}", before.body);

    let r = f
        .change(
            DEACTIVATE,
            &target,
            &cs_token,
            "Laporan penyalahgunaan akun sintetis",
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["status"], "inactive");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/deactivate",
    );
    assert_eq!(
        f.status(p.id).await,
        (
            "inactive".to_string(),
            Some("Laporan penyalahgunaan akun sintetis".to_string())
        )
    );
    // KU-10 butir b: permintaan berikutnya dengan token sesi yang masih terbuka ditolak.
    let after = f.patient_request(&p).await;
    assert_eq!(after.status, 401, "{}", after.body);
    assert_eq!(rc(&after), "2004");

    let intents = f.intents(p.id).await;
    assert_eq!(intents.len(), 1);
    assert_eq!(
        (
            intents[0].1.as_str(),
            intents[0].2.as_str(),
            intents[0].3.as_str()
        ),
        ("disable_user", "account_deactivation", "pasien")
    );
    let evs = f.events(p.id).await;
    assert_eq!(evs.len(), 1, "{evs:?}");
    audit_support::assert_event_complete(&evs[0], "e_10");
    assert_eq!(evs[0]["action_name"], "patient_account_deactivated");
    assert_eq!(evs[0]["actor_account_id"], cs.hyphenated().to_string());
    let text = serde_json::to_string(&evs).unwrap();
    assert!(!text.contains("penyalahgunaan") && !text.contains(&p.email));

    // NEG: nonaktifkan lagi = 3005; aktifkan kembali sebelum worker selesai = 3005 tanpa perubahan.
    assert_eq!(f.deactivation_state(&cs_token, &p).await, "processing");
    let r = f.change(DEACTIVATE, &target, &cs_token, "Ulang").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    let r = f
        .change(REACTIVATE, &target, &sa_token, "Pasien terverifikasi ulang")
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    assert_eq!(f.status(p.id).await.0, "inactive");

    // Worker IdP selesai: aktifkan kembali berhasil.
    f.settle(intents[0].0).await;
    assert_eq!(f.deactivation_state(&cs_token, &p).await, "completed");
    let r = f.change(DEACTIVATE, &target, &cs_token, "Ulang").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    let r = f
        .change(REACTIVATE, &target, &sa_token, "Pasien terverifikasi ulang")
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "active");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/reactivate",
    );
    assert_eq!(f.status(p.id).await.0, "active");
    let intents = f.intents(p.id).await;
    assert_eq!(intents.len(), 2);
    assert_eq!(
        (intents[1].1.as_str(), intents[1].2.as_str()),
        ("enable_user", "account_reactivation")
    );
    let again = f.patient_request(&p).await;
    assert_eq!(again.status, 404, "{}", again.body);
    let evs = f.events(p.id).await;
    let last = evs.last().unwrap();
    audit_support::assert_event_complete(last, "e_10");
    assert_eq!(last["action_name"], "patient_account_reactivated");

    // NEG: aktifkan kembali akun yang sudah aktif = 3005.
    let r = f.change(REACTIVATE, &target, &cs_token, "Ulang").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
}

// trace: US-207 AC1 (siapa yang berhak, alasan wajib, sasaran harus akun pasien aktif), AC4 (data teranonimkan)
#[tokio::test]
async fn rejections_are_registered_and_change_nothing() {
    let f = Fixture::new().await;
    let (_cs, token) = f.admin(&[AdminSubRole::CustomerService]).await;
    let p = f.patient("active").await;
    let target = p.id.hyphenated().to_string();

    for role in [
        AdminSubRole::Verifier,
        AdminSubRole::Finance,
        AdminSubRole::Content,
        AdminSubRole::Auditor,
        AdminSubRole::PrivacyOfficer,
    ] {
        let (_, t) = f.admin(&[role]).await;
        let r = f.change(DEACTIVATE, &target, &t, "Alasan").await;
        assert_eq!(r.status, 403, "{role:?}: {}", r.body);
    }
    common::assert_gagal(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/deactivate",
    );
    let r = f
        .change(DEACTIVATE, &target, &f.patient_token(&p), "Alasan")
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = f.change(DEACTIVATE, &target, &token, "   ").await;
    assert_eq!(r.status, 422, "{}", r.body);
    let path = DEACTIVATE.replace("{account_id}", &target);
    let r = f
        .post(&path, &token, &json!({ "reason": "Alasan", "extra": 1 }))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = f
        .change(
            DEACTIVATE,
            &new_id().hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = f.change(DEACTIVATE, "bukan-uuid", &token, "Alasan").await;
    assert_eq!(r.status, 404, "{}", r.body);
    let (admin_target, _) = f.admin(&[AdminSubRole::Content]).await;
    let r = f
        .change(
            DEACTIVATE,
            &admin_target.hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    // TD-1530: akun tenaga kesehatan bukan sasaran penonaktifan/pengaktifan pasien (`health_worker.account_id` tetap
    // menunjuk akun aktif bertipe health_worker): 404 tanpa efek.
    let worker = new_id();
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
         full_name) VALUES ($1, 'health_worker', 'nakes', $2, $3, 'active', now(), 'Nakes Sintetis')",
    )
    .bind(worker)
    .bind(format!("uji-nakes-{}", worker.simple()))
    .bind(format!("nakes.{}@contoh.invalid", worker.simple()))
    .execute(&f.pool)
    .await
    .unwrap();
    for template in [DEACTIVATE, REACTIVATE] {
        let r = f
            .change(template, &worker.hyphenated().to_string(), &token, "Alasan")
            .await;
        assert_eq!(r.status, 404, "{}", r.body);
    }
    assert_eq!(f.status(worker).await, ("active".to_string(), None));
    assert!(f.intents(worker).await.is_empty());
    assert_eq!(f.status(p.id).await, ("active".to_string(), None));
    assert!(f.intents(p.id).await.is_empty());
    assert!(f.events(p.id).await.is_empty());

    // Pendaftaran belum selesai: tidak dapat dinonaktifkan (3005).
    let pending = f.patient("pending_activation").await;
    let r = f
        .change(
            DEACTIVATE,
            &pending.id.hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);

    // Akun nonaktif yang datanya sudah dianonimkan: tidak dapat diaktifkan kembali (3005).
    let gone = f.patient("inactive").await;
    sqlx::query("UPDATE app.account SET anonymized_at = now() WHERE id = $1")
        .bind(gone.id)
        .execute(&f.pool)
        .await
        .unwrap();
    let r = f
        .change(
            REACTIVATE,
            &gone.id.hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/reactivate",
    );
    assert_eq!(f.status(gone.id).await.0, "inactive");
}

// trace: US-207 AC4, review keamanan US-207 BLOKIR-2 (NEG: penonaktifan yang gagal atau ditolak worker IdP berarti sesi
// lama belum pasti dicabut, sehingga aktifkan kembali ditolak 3005 tanpa perubahan; jalan keluarnya nonaktifkan lagi:
// niat `disable_user` baru, status tetap `inactive`, E-10 `patient_account_deactivation_retried` tanpa alasan)
#[tokio::test]
async fn reactivation_is_refused_after_a_failed_or_rejected_deactivation_until_deactivated_again() {
    let f = Fixture::new().await;
    let (cs, cs_token) = f.admin(&[AdminSubRole::CustomerService]).await;
    for (outcome, code) in [
        ("failed", "keycloak_unavailable"),
        ("rejected", "account_state"),
    ] {
        let p = f.patient("active").await;
        let target = p.id.hyphenated().to_string();
        let r = f
            .change(
                DEACTIVATE,
                &target,
                &cs_token,
                "Laporan penyalahgunaan akun sintetis",
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let first = f.intents(p.id).await[0].0;
        f.finish(first, outcome, Some(code)).await;
        assert_eq!(
            f.deactivation_state(&cs_token, &p).await,
            "incomplete",
            "{outcome}"
        );

        // NEG: aktifkan kembali ditolak tanpa niat atau audit baru.
        let r = f
            .change(REACTIVATE, &target, &cs_token, "Pasien terverifikasi ulang")
            .await;
        assert_eq!(
            (r.status, rc(&r)),
            (409, "3005".to_string()),
            "{outcome}: {}",
            r.body
        );
        assert_eq!(f.status(p.id).await.0, "inactive");
        assert_eq!(f.intents(p.id).await.len(), 1);
        assert_eq!(f.events(p.id).await.len(), 1);

        // Nonaktifkan lagi: niat disable_user baru, status tetap nonaktif, alasan diganti.
        let r = f
            .change(
                DEACTIVATE,
                &target,
                &cs_token,
                "Ulang penonaktifan sintetis",
            )
            .await;
        assert_eq!(r.status, 200, "{outcome}: {}", r.body);
        assert_eq!(r.json()["data"]["status"], "inactive");
        assert_eq!(
            f.status(p.id).await,
            (
                "inactive".to_string(),
                Some("Ulang penonaktifan sintetis".to_string())
            )
        );
        let intents = f.intents(p.id).await;
        assert_eq!(intents.len(), 2);
        assert_eq!(
            (intents[1].1.as_str(), intents[1].2.as_str()),
            ("disable_user", "account_deactivation")
        );
        assert_eq!(f.deactivation_state(&cs_token, &p).await, "processing");
        let evs = f.events(p.id).await;
        assert_eq!(evs.len(), 2, "{evs:?}");
        let last = evs.last().unwrap();
        audit_support::assert_event_complete(last, "e_10");
        assert_eq!(last["action_name"], "patient_account_deactivation_retried");
        assert_eq!(last["actor_account_id"], cs.hyphenated().to_string());
        let text = serde_json::to_string(&evs).unwrap();
        assert!(!text.contains("penonaktifan sintetis") && !text.contains(&p.email));

        // Penonaktifan ulang tuntas: aktifkan kembali berhasil.
        f.settle(intents[1].0).await;
        let r = f
            .change(REACTIVATE, &target, &cs_token, "Pasien terverifikasi ulang")
            .await;
        assert_eq!(r.status, 200, "{outcome}: {}", r.body);
        assert_eq!(f.status(p.id).await.0, "active");
    }
}

/// Satu baris riwayat status pesanan sintetis (versi 1 juga membuat proyeksi). `actor` = (jenis, akun, rekanan).
async fn order_event(
    f: &Fixture,
    order: Uuid,
    version: i32,
    from: Option<&str>,
    to: &str,
    actor: (&str, Option<Uuid>, Option<Uuid>),
) {
    sqlx::query(
        "INSERT INTO app.order_status_event \
           (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
            actor_partner_id, correlation_id) \
         VALUES ($1, $2, 'clinic_registration', $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(new_id())
    .bind(order)
    .bind(version)
    .bind(from)
    .bind(to)
    .bind(actor.0)
    .bind(actor.1)
    .bind(actor.2)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();
    if version == 1 {
        sqlx::query(
            "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
        )
        .bind(order)
        .bind(to)
        .execute(&f.pool)
        .await
        .unwrap();
    } else {
        // Terkonfirmasi dari Menunggu pembayaran wajib punya tangkapan dana (US-802).
        if to == "confirmed" && from == Some("awaiting_payment") {
            common::patient_order_capture_fixture(order).await;
        }
        sqlx::query(
            "UPDATE app.order_state SET status = $2, version = $3, updated_at = now() \
              WHERE patient_order_id = $1 AND version = $3 - 1",
        )
        .bind(order)
        .bind(to)
        .bind(version)
        .execute(&f.pool)
        .await
        .unwrap();
    }
}

/// Pesanan pendaftaran klinik sintetis milik `p` (penerima layanan = pemilik akun) berstatus Menunggu pembayaran; hasilnya
/// (ID pesanan, ID rekanan) untuk melanjutkan status lewat [`order_event`].
async fn seed_awaiting_order(f: &Fixture, p: &Patient) -> (Uuid, Uuid) {
    let (patient_id, recipient, partner, service, offer, order) =
        (new_id(), new_id(), new_id(), new_id(), new_id(), new_id());
    sqlx::query(
        "INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) \
         VALUES ($1, $2, 'normal', now())",
    )
    .bind(patient_id)
    .bind(p.id)
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
         VALUES ($1, $2, true, 'Pasien Akun Sintetis', DATE '1990-01-01', 'female')",
    )
    .bind(recipient)
    .bind(patient_id)
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 9', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .bind(format!("Klinik Akun {}", partner.simple()))
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
    )
    .bind(service)
    .bind(format!("akun_{}", service.simple()))
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
    )
    .bind(offer)
    .bind(partner)
    .bind(service)
    .execute(&f.pool)
    .await
    .unwrap();
    let number = order.simple().to_string()[26..].to_uppercase();
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, 'clinic_registration', $4, $5, $6, $7)",
    )
    .bind(order)
    .bind(p.id)
    .bind(format!("RS-270110-{number}"))
    .bind(patient_id)
    .bind(recipient)
    .bind(partner)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();
    order_event(
        f,
        order,
        1,
        None,
        "awaiting_payment",
        ("patient", Some(p.id), None),
    )
    .await;
    (order, partner)
}

// trace: US-207 AC3 (penonaktifan pasien dengan pesanan terbayar yang belum selesai ditolak sampai pesanan selesai
// atau dibatalkan, UP-41), KEPUTUSAN-2661; NEG: Terkonfirmasi dan Check-in menahan 3005 tanpa efek (status, niat IdP,
// E-10), pesanan akun lain tidak menahan, Menunggu pembayaran dan Selesai tidak menahan
#[tokio::test]
async fn deactivation_is_refused_while_a_paid_order_is_open_and_allowed_when_it_ends() {
    let f = Fixture::new().await;
    let (_cs, token) = f.admin(&[AdminSubRole::CustomerService]).await;

    // Pesanan Menunggu pembayaran tidak menahan.
    let unpaid = f.patient("active").await;
    seed_awaiting_order(&f, &unpaid).await;
    let r = f
        .change(
            DEACTIVATE,
            &unpaid.id.hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Terkonfirmasi (dibayar): ditolak tanpa efek; pesanan akun lain tidak ikut menahan.
    let p = f.patient("active").await;
    let bystander = f.patient("active").await;
    let target = p.id.hyphenated().to_string();
    let (order, partner) = seed_awaiting_order(&f, &p).await;
    order_event(
        &f,
        order,
        2,
        Some("awaiting_payment"),
        "confirmed",
        ("system", None, None),
    )
    .await;
    let r = f.change(DEACTIVATE, &target, &token, "Alasan").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/deactivate",
    );
    assert_eq!(f.status(p.id).await, ("active".to_string(), None));
    assert!(f.intents(p.id).await.is_empty());
    assert!(f.events(p.id).await.is_empty());
    assert_eq!(
        f.patient_request(&p).await.status,
        404,
        "token tetap diterima"
    );
    let r = f
        .change(
            DEACTIVATE,
            &bystander.id.hyphenated().to_string(),
            &token,
            "Alasan",
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Check-in (belum selesai) tetap menahan.
    order_event(
        &f,
        order,
        3,
        Some("confirmed"),
        "checked_in",
        ("partner_system", None, Some(partner)),
    )
    .await;
    let r = f.change(DEACTIVATE, &target, &token, "Alasan").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    assert_eq!(f.status(p.id).await.0, "active");

    // Selesai melepas: penonaktifan berhasil dengan niat IdP.
    order_event(
        &f,
        order,
        4,
        Some("checked_in"),
        "completed",
        ("partner_system", None, Some(partner)),
    )
    .await;
    let r = f.change(DEACTIVATE, &target, &token, "Alasan").await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/patient-accounts/{account_id}/deactivate",
    );
    assert_eq!(f.status(p.id).await.0, "inactive");
    assert_eq!(f.intents(p.id).await.len(), 1);
}

// trace: TD-1880, TD-1584 (US-207 AC3, KEPUTUSAN-2960, arah "konfirmasi lebih dulu"): transaksi konfirmasi pembayaran
// yang belum di-commit sudah memegang kunci akun bersama lewat `identity::api::lock_patient_account_shared` (fungsi
// yang sama dengan `confirm_paid_in_tx`) dan memajukan pesanan ke Terkonfirmasi. Penonaktifan lewat endpoint dan
// layanan sungguhan menunggu kunci itu, lalu melihat pesanan terbayar dan ditolak `409` `3005` tanpa efek
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deactivation_waits_for_a_payment_confirmation_holding_the_account_and_then_sees_the_paid_order()
 {
    let f = Fixture::new().await;
    let (_cs, token) = f.admin(&[AdminSubRole::CustomerService]).await;
    let p = f.patient("active").await;
    let target = p.id.hyphenated().to_string();
    let (order, _partner) = seed_awaiting_order(&f, &p).await;
    // Tangkapan dana sudah tercatat (syarat Terkonfirmasi dari Menunggu pembayaran, US-802).
    common::patient_order_capture_fixture(order).await;

    let mut tx = f.pool.begin().await.unwrap();
    assert!(
        rs_backend::modules::identity::api::lock_patient_account_shared(&mut tx, p.id)
            .await
            .unwrap()
    );
    sqlx::query(
        "INSERT INTO app.order_status_event \
           (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 'clinic_registration', 2, 'awaiting_payment', 'confirmed', 'system', $3)",
    )
    .bind(new_id())
    .bind(order)
    .bind(new_id())
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.order_state SET status = 'confirmed', version = 2, updated_at = now() \
          WHERE patient_order_id = $1 AND version = 1",
    )
    .bind(order)
    .execute(&mut *tx)
    .await
    .unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();

    let deactivate = f.change(DEACTIVATE, &target, &token, "Alasan");
    let confirm = async {
        let mut waited = false;
        for _ in 0..200 {
            let blocked: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(holder)
            .fetch_one(&f.pool)
            .await
            .unwrap();
            if blocked > 0 {
                waited = true;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let during = f.status(p.id).await.0;
        tx.commit().await.unwrap();
        (waited, during)
    };
    let (r, (waited, during)) = tokio::join!(deactivate, confirm);
    assert!(waited, "penonaktifan tidak menunggu kunci akun konfirmasi");
    assert_eq!(during, "active");
    assert_eq!((r.status, rc(&r)), (409, "3005".to_string()), "{}", r.body);
    assert_eq!(f.status(p.id).await, ("active".to_string(), None));
    assert!(f.intents(p.id).await.is_empty());
    assert!(f.events(p.id).await.is_empty());
}
