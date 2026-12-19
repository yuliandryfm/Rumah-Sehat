//! Profil sesi admin `GET /backoffice/v1/me` (TD-89(a), KEPUTUSAN-620) lewat HTTP sungguhan: router lengkap
//! proses `api` (`build_router`: penegak kebijakan, validator token realm `admin`, `pasien`, dan `korporat` dengan
//! kunci realm uji, resolver akun dan penjaga sesi modul identity di atas PostgreSQL efemeral).
//!
//! Skenario: setiap sub-peran memperoleh sub-perannya sendiri (dan gabungan bila lebih dari satu); tanpa token,
//! token rusak, token realm lain, atau subjek tak dikenal `401`; akun nonaktif `401`; sub-peran yang dicabut
//! langsung tercermin (database sumber kebenaran, M-13); admin tanpa sub-peran `403`; respons `no-store` dan
//! tidak memuat ID akun maupun subjek Keycloak; hanya GET. Tanpa variabel database, test GAGAL.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;
mod identity_support;
mod valkey_support;

use authz::AdminSubRole;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request,
};
use foundation::{SystemClock, Uuid};
use identity_support::new_admin;
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const ME: &str = "/backoffice/v1/me";

struct Fixture {
    addr: SocketAddr,
    keys: TestKeys,
    pool: PgPool,
}

impl Fixture {
    async fn new() -> Self {
        let url = EnvSource::from_process()
            .required_secret("RS_TEST_DB_APP_URL")
            .unwrap_or_else(|_| {
                panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat scripts/db-ephemeral.sh")
            })
            .expose()
            .clone();
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .connect(&url)
            .await
            .unwrap();
        let keys = TestKeys::generate();
        let files = Arc::new(common::unused_file_storage());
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
        );
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(pool.clone());
        let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
        Self { addr, keys, pool }
    }

    fn token(&self, subject: &str) -> String {
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, subject)
    }

    async fn get(&self, bearer: &str) -> Resp {
        request(
            self.addr,
            "GET",
            ME,
            &[&format!("Authorization: Bearer {bearer}")],
        )
        .await
    }
}

/// Semua aplikasi Back Office, urut tampilan (fixture admin memegang semuanya, CR-063).
const ALL_APPS: [&str; 6] = [
    "patient_app",
    "practitioner_app",
    "corporate_web",
    "partner_portal",
    "public_site",
    "general",
];

async fn revoke_apps_except(pool: &PgPool, account_id: Uuid, keep: &[&str]) {
    sqlx::query(
        "UPDATE app.rs_admin_app_access SET deleted_at = now(), delete_reason = 'uji pencabutan', updated_at = now() \
         WHERE account_id = $1 AND deleted_at IS NULL AND NOT (app = ANY($2))",
    )
    .bind(account_id)
    .bind(keep)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn apps_follow_the_database_and_me_needs_no_app() {
    // trace: CR-063, KEPUTUSAN-1850 (profil memuat aplikasi Back Office urut tampilan; pencabutan langsung tercermin;
    // NEGATIF: admin tanpa aplikasi tetap dapat membaca profilnya sendiri, `apps` kosong, supaya BFF menampilkan
    // "belum ada aplikasi" alih-alih sesi berakhir)
    let f = Fixture::new().await;
    let (id, sub) = new_admin(&f.pool, &[AdminSubRole::Verifier]).await;
    let t = f.token(&sub);
    assert_eq!(f.get(&t).await.json()["data"]["apps"], json!(ALL_APPS));
    revoke_apps_except(&f.pool, id, &["general", "patient_app"]).await;
    assert_eq!(
        f.get(&t).await.json()["data"]["apps"],
        json!(["patient_app", "general"])
    );
    revoke_apps_except(&f.pool, id, &[]).await;
    let r = f.get(&t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["apps"], json!([]));
}

async fn revoke_role(pool: &PgPool, account_id: Uuid, role: AdminSubRole) {
    sqlx::query!(
        "UPDATE app.rs_admin_role SET deleted_at = now(), delete_reason = 'uji pencabutan', updated_at = now() \
         WHERE account_id = $1 AND sub_role = $2 AND deleted_at IS NULL",
        account_id,
        role.as_str(),
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn every_sub_role_receives_exactly_its_own_sub_roles() {
    // trace: TD-89(a) (menu backoffice sesuai sub-peran), PRD §3.1 [UP-18], KEPUTUSAN-620
    let f = Fixture::new().await;
    for role in AdminSubRole::ALL {
        let (id, sub) = new_admin(&f.pool, &[role]).await;
        let r = f.get(&f.token(&sub)).await;
        assert_eq!(r.status, 200, "{role:?}: {}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"), "{role:?}");
        let v = r.json();
        assert_eq!(v["metadata"]["rc"], "0000");
        assert_eq!(
            v["data"],
            json!({ "email": format!("{sub}@example.com"), "sub_roles": [role.as_str()], "apps": ALL_APPS }),
            "{role:?}"
        );
        // Tidak membocorkan ID akun internal maupun subjek Keycloak selain di email sintetis.
        assert!(!r.body.contains(&id.hyphenated().to_string()));
    }
    // Lebih dari satu sub-peran: semuanya, urut kode.
    let (_, sub) = new_admin(&f.pool, &[AdminSubRole::Verifier, AdminSubRole::Content]).await;
    let v = f.get(&f.token(&sub)).await.json();
    assert_eq!(v["data"]["sub_roles"], json!(["content", "verifier"]));
    common::assert_sukses("GET", "/backoffice/v1/me");
}

#[tokio::test]
async fn without_token_or_with_another_realm_is_rejected_401() {
    // trace: TD-89(a), coding-standards §7.3 butir 2 (realm lain 401), ADR-011
    let f = Fixture::new().await;
    assert_eq!(request(f.addr, "GET", ME, &[]).await.status, 401);
    let pasien = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien");
    let korporat = common::token(&f.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "uji-hr");
    let tak_dikenal = f.token("uji-akun-tak-dikenal");
    // Token realm pasien yang bersubjek sama dengan admin sungguhan pun ditolak.
    let (_, sub) = new_admin(&f.pool, &[AdminSubRole::SuperAdmin]).await;
    let pasien_sama = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub);
    for bearer in [
        "bukan.token.sah",
        pasien.as_str(),
        korporat.as_str(),
        tak_dikenal.as_str(),
        pasien_sama.as_str(),
    ] {
        let r = f.get(bearer).await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert!(!r.body.contains("sub_roles"));
        assert!(!r.body.contains("@example.com"));
    }
}

#[tokio::test]
async fn deactivated_account_is_rejected_401() {
    // trace: TD-89(a), KU-10 (akun nonaktif langsung ditolak)
    let f = Fixture::new().await;
    let (id, sub) = new_admin(&f.pool, &[AdminSubRole::Content]).await;
    let t = f.token(&sub);
    assert_eq!(f.get(&t).await.status, 200);
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now(), updated_at = now() \
         WHERE id = $1 AND account_type = 'rs_admin'",
        id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.get(&t).await;
    assert_eq!(r.status, 401);
    assert!(!r.body.contains("sub_roles"));
}

#[tokio::test]
async fn revoked_sub_role_is_reflected_immediately() {
    // trace: TD-89(a), M-13 (database sumber kebenaran sub-peran, bukan klaim token), ADR-011 butir 8
    //
    // Cara test ini menghindari cache akun 30 detik: fixture memakai `common::account_directory`, yang Valkey-nya
    // menunjuk alamat tak terjangkau, sehingga resolver middleware selalu memakai jalur cadangan PostgreSQL (RT-18)
    // dan tidak ada entri cache yang dapat basi. Dua lapis yang diuji berbeda: (1) isi respons `sub_roles` selalu
    // bacaan segar handler (`repo::admin_profile`), langsung tercermin juga di production; (2) gerbang kebijakan
    // (403 setelah sub-peran terakhir dicabut) di production mengikuti cache resolver: langsung bila penulis status
    // menyegarkan cache (`refresh_account`), paling lambat TTL 30 detik bila penyegaran gagal (TD-110 butir 3).
    let f = Fixture::new().await;
    let (id, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor, AdminSubRole::SuperAdmin]).await;
    let t = f.token(&sub);
    let v = f.get(&t).await.json();
    assert_eq!(v["data"]["sub_roles"], json!(["auditor", "super_admin"]));

    revoke_role(&f.pool, id, AdminSubRole::SuperAdmin).await;
    let v: Value = f.get(&t).await.json();
    assert_eq!(v["data"]["sub_roles"], json!(["auditor"]));

    // Sub-peran terakhir dicabut: admin tanpa sub-peran tidak lolos kebijakan (403), BFF menampilkan menu
    // untuk semua admin saja.
    revoke_role(&f.pool, id, AdminSubRole::Auditor).await;
    let r = f.get(&t).await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert!(!r.body.contains("sub_roles"));
}

#[tokio::test]
async fn only_get_is_routed() {
    // trace: TD-89(a) (hanya baca), KU-03 (metode lain 404)
    let f = Fixture::new().await;
    let (_, sub) = new_admin(&f.pool, &[AdminSubRole::SuperAdmin]).await;
    let t = f.token(&sub);
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let r = request(f.addr, method, ME, &[&format!("Authorization: Bearer {t}")]).await;
        assert_eq!(r.status, 404, "{method}");
    }
}
