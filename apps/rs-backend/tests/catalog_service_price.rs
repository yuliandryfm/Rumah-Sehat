//! CR-047 C8 dan US-1905 (T1: harga dan margin, ADR-015): master jenis layanan, pilihan layanan dan harga rekanan
//! oleh staf Ruang Sehat (KEPUTUSAN-547), dan katalog paket korporat untuk HR, lewat proses `api` lengkap (router
//! produksi, resolver akun dan pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: master hanya dapat ditulis Super Admin (KEPUTUSAN-577), sub-peran tak berhak tidak dapat
//! mengubah harga, perusahaan tidak Aktif ditolak (AC4),
//! rekanan nonaktif, paket terhapus, dan paket tanpa tanda PPN tersembunyi (AC3, KU-04, KEPUTUSAN-1149),
//! rekanan tanpa margin_rule memakai margin default (KEPUTUSAN-1310, merevisi US-809 AC3), harga dan margin tidak
//! bocor ke HR (AB-13),
//! riwayat harga tidak dapat diubah di database, dan katalog tidak memuat data perusahaan lain (ADR-028).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use authz::AdminSubRole;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const SERVICE_TYPES: &str = "/backoffice/v1/service-types";
const PARTNERS: &str = "/backoffice/v1/partners";
const CATALOG: &str = "/v1/corporate/catalog";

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

/// Akun admin sintetis dengan sub-peran; mengembalikan subjek Keycloak.
async fn admin(pool: &PgPool, status: &str, roles: &[&str]) -> String {
    let id = new_id();
    let sub = format!("uji-admin-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, $4, now(), 'Admin Sintetis')",
        id,
        sub,
        format!("{sub}@example.com"),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    for r in roles {
        sqlx::query!(
            "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            new_id(),
            id,
            *r,
        )
        .execute(pool)
        .await
        .unwrap();
    }
    sub
}

async fn insert_client(pool: &PgPool, status: &str, name: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        id,
        name,
        format!("NIB{}", random_hex(8)),
        format!("NPWP{}", random_hex(8)),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Subjek Keycloak HR (akun realm `korporat` dengan keanggotaan di `client_id`).
async fn insert_hr(pool: &PgPool, client_id: Uuid, status: &str) -> String {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now())",
        account_id,
        subject,
        format!("{subject}@example.com"),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        new_id(),
        account_id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    subject
}

async fn insert_partner(pool: &PgPool, name: &str, lifecycle: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'lab', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', $3, 'active', now())",
        id,
        name,
        lifecycle,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Margin berlaku `offset_secs` detik dari sekarang (0 = segera; positif = mendatang).
async fn insert_margin(
    pool: &PgPool,
    partner: Uuid,
    percent_bp: Option<i32>,
    fixed_idr: Option<i64>,
    offset_secs: i64,
) -> Uuid {
    let id = new_id();
    let kind = if percent_bp.is_some() {
        "percent"
    } else {
        "fixed"
    };
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, $3, $4, $5, now() + ($6::bigint * interval '1 second'))",
        id,
        partner,
        kind,
        percent_bp,
        fixed_idr,
        offset_secs,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Jenis berpaket ditandai kena PPN supaya dapat tampil di katalog HR (KEPUTUSAN-1149); test yang menguji paket
/// tanpa tanda mengosongkannya sendiri.
async fn insert_service_type(pool: &PgPool, code: &str, name: &str, kind: Option<&str>) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment) \
         VALUES ($1, $2, $3, 'Isi paket sintetis', $4, CASE WHEN $4::text IS NULL THEN NULL ELSE 'taxable' END)",
        id,
        code,
        name,
        kind,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn insert_offer(pool: &PgPool, partner: Uuid, service_type: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
        id,
        partner,
        service_type,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn insert_price(pool: &PgPool, offer: Uuid, price: i64, offset_secs: i64) {
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         VALUES ($1, $2, $3, 10, 50, now() + ($4::bigint * interval '1 second'))",
        new_id(),
        offer,
        price,
        offset_secs,
    )
    .execute(pool)
    .await
    .unwrap();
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
    let files = Arc::new(common::unused_file_storage());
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
    fn admin_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    fn hr_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    async fn call(&self, method: &str, path: &str, bearer: &str, body: Option<&Value>) -> Resp {
        match body {
            Some(b) => common::request_json(self.addr, method, path, &[bearer], b).await,
            None => common::request(self.addr, method, path, &[bearer]).await,
        }
    }

    async fn admin_call(&self, sub: &str, method: &str, path: &str, body: Option<&Value>) -> Resp {
        self.call(method, path, &self.admin_bearer(sub), body).await
    }

    async fn catalog(&self, hr: &str) -> Resp {
        self.call("GET", CATALOG, &self.hr_bearer(hr), None).await
    }

    /// Event audit untuk objek `id`, urut waktu.
    async fn events(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Setelan siap pakai: master berjenis paket, rekanan Aktif bermargin, pilihan layanan berharga. Mengembalikan
    /// (HR Aktif, rekanan, jenis layanan, pilihan layanan).
    async fn priced_package(&self, margin_bp: i32, price: i64) -> (String, Uuid, Uuid, Uuid) {
        let client = insert_client(
            &self.app,
            "active",
            &format!("PT Katalog {}", random_hex(4)),
        )
        .await;
        let hr = insert_hr(&self.app, client, "active").await;
        let partner =
            insert_partner(&self.app, &format!("Lab Uji {}", random_hex(4)), "active").await;
        insert_margin(&self.app, partner, Some(margin_bp), None, 0).await;
        let st = insert_service_type(
            &self.app,
            &format!("mcu_{}", random_hex(3)),
            &format!("Paket MCU {}", random_hex(3)),
            Some("mass_mcu"),
        )
        .await;
        let offer = insert_offer(&self.app, partner, st).await;
        insert_price(&self.app, offer, price, 0).await;
        (hr, partner, st, offer)
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().unwrap().clone()
}

fn find_item(list: &[Value], offer: Uuid) -> Option<&Value> {
    list.iter()
        .find(|i| i["catalog_item_id"] == offer.hyphenated().to_string())
}

// ---------------------------------------------------------------- master jenis layanan

// trace: KEPUTUSAN-577 (hanya Super Admin yang menulis master; sub-peran lain 403 dan tercatat di security log)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_super_admin_can_write_the_master_other_sub_roles_are_denied_without_effect() {
    let w = world().await;
    let code_name = format!("tertolak_{}", random_hex(3));
    let body = json!({"code": code_name, "name": "Tidak boleh dibuat", "package_kind": "mass_lab"});
    let st =
        insert_service_type(&w.app, &format!("ada_{}", random_hex(3)), "Sudah ada", None).await;
    for role in AdminSubRole::ALL {
        let sub = admin(&w.app, "active", &[role.as_str()]).await;
        if role == AdminSubRole::SuperAdmin {
            // Penulisan Super Admin diuji di test berikutnya; di sini hanya baca (semua admin boleh).
            assert_eq!(
                w.admin_call(&sub, "GET", SERVICE_TYPES, None).await.status,
                200
            );
            continue;
        }
        let r = w.admin_call(&sub, "POST", SERVICE_TYPES, Some(&body)).await;
        assert_eq!(r.status, 403, "{role}: {}", r.body);
        assert_eq!(code(&r), "2003", "{role}");
        let r = w
            .admin_call(
                &sub,
                "PUT",
                &format!("{SERVICE_TYPES}/{st}"),
                Some(&json!({"name": "Diubah"})),
            )
            .await;
        assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{role}");
        let r = w
            .admin_call(
                &sub,
                "POST",
                &format!("{SERVICE_TYPES}/{st}/delete"),
                Some(&json!({"delete_reason": "tidak boleh"})),
            )
            .await;
        assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{role}");
        // Membaca daftar master tetap boleh untuk admin mana pun.
        assert_eq!(
            w.admin_call(&sub, "GET", SERVICE_TYPES, None).await.status,
            200
        );
    }
    // Ditolak = tidak ada efek: tidak ada baris baru, nama tidak berubah, tidak terhapus, tanpa event.
    let created = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.service_type WHERE code = $1"#,
        code_name
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(created, 0);
    let row = sqlx::query!(
        "SELECT name, deleted_at FROM app.service_type WHERE id = $1",
        st
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.name, "Sudah ada");
    assert!(row.deleted_at.is_none());
    assert!(w.events(st).await.is_empty());
}

// trace: CR-047 C8 (master jenis layanan), ADR-003 (soft delete), E-14, E-16, KU-04
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_manages_master_with_audit_and_soft_delete() {
    let w = world().await;
    let manager = admin(&w.app, "active", &["super_admin"]).await;
    let verifier = admin(&w.app, "active", &["verifier"]).await;
    let code_name = format!("mcu_dasar_{}", random_hex(2));

    // Sub-peran lain (Verifikator) ditolak.
    let body = json!({"code": code_name, "name": "  Paket MCU dasar  ", "description": "Isi paket", "package_kind": "mass_mcu"});
    let r = w
        .admin_call(&verifier, "POST", SERVICE_TYPES, Some(&body))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{}", r.body);

    let r = w
        .admin_call(&manager, "POST", SERVICE_TYPES, Some(&body))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let created = r.json()["data"].clone();
    assert_eq!(created["name"], "Paket MCU dasar");
    assert_eq!(created["package_kind"], "mass_mcu");
    let id: Uuid = created["service_type_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Kode ganda = 409 3501; kode salah format dan isian tak dikenal = 422.
    let r = w
        .admin_call(&manager, "POST", SERVICE_TYPES, Some(&body))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3501"), "{}", r.body);
    for bad in [
        json!({"code": "Salah-Format", "name": "x"}),
        json!({"code": "ok_kode", "name": "   "}),
        json!({"code": "ok_kode", "name": "x", "package_kind": "bukan_jenis"}),
        json!({"code": "ok_kode", "name": "x", "tambahan": 1}),
    ] {
        let r = w
            .admin_call(&manager, "POST", SERVICE_TYPES, Some(&bad))
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }

    // Ubah tanpa perubahan nilai: sukses tanpa event baru (aksi tanpa perubahan tidak menulis audit).
    let r = w
        .admin_call(
            &manager,
            "PUT",
            &format!("{SERVICE_TYPES}/{id}"),
            Some(&json!({"name": "Paket MCU dasar", "description": "Isi paket", "package_kind": "mass_mcu"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.events(id).await.len(), 1);

    // Ubah: nama berganti dan jenis paket dicabut; E-14 mencatat perubahan.
    let r = w
        .admin_call(
            &manager,
            "PUT",
            &format!("{SERVICE_TYPES}/{id}"),
            Some(&json!({"name": "Paket MCU lengkap", "description": "Isi paket"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["name"], "Paket MCU lengkap");
    assert!(r.json()["data"]["package_kind"].is_null());

    // Hapus lunak wajib beralasan, lalu hilang dari daftar dan tidak dapat diubah lagi.
    let delete = format!("{SERVICE_TYPES}/{id}/delete");
    let r = w
        .admin_call(
            &manager,
            "POST",
            &delete,
            Some(&json!({"delete_reason": "  "})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .admin_call(
            &manager,
            "POST",
            &delete,
            Some(&json!({"delete_reason": "Tidak lagi dipakai"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let list = w.admin_call(&manager, "GET", SERVICE_TYPES, None).await;
    assert!(
        !list.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["service_type_id"] == id.hyphenated().to_string())
    );
    let r = w
        .admin_call(
            &manager,
            "PUT",
            &format!("{SERVICE_TYPES}/{id}"),
            Some(&json!({"name": "Setelah hapus"})),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .admin_call(
            &manager,
            "POST",
            &delete,
            Some(&json!({"delete_reason": "lagi"})),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    // Kode yang dihapus dapat dipakai lagi (UQp hanya atas baris belum terhapus).
    let again = w
        .admin_call(&manager, "POST", SERVICE_TYPES, Some(&body))
        .await;
    assert_eq!(again.status, 201, "{}", again.body);

    let events = w.events(id).await;
    let kinds: Vec<(&str, &str)> = events
        .iter()
        .map(|e| {
            (
                e["event_code"].as_str().unwrap(),
                e["action_name"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        [
            ("e_14", "service_type_created"),
            ("e_14", "service_type_updated"),
            ("e_16", "service_type_deleted")
        ]
    );
    for e in &events {
        audit_support::assert_event_complete(e, e["event_code"].as_str().unwrap());
        assert_eq!(e["actor_account_type"], "rs_admin");
        assert!(
            !e.to_string().contains("Paket MCU"),
            "nama bebas tidak masuk audit: {e}"
        );
    }
    assert_eq!(events[1]["before_values"]["package_kind"], "mass_mcu");
    assert!(events[1]["after_values"]["package_kind"].is_null());
    common::assert_sukses("GET", "/backoffice/v1/service-types");
    common::assert_sukses("POST", "/backoffice/v1/service-types");
    common::assert_sukses("PUT", "/backoffice/v1/service-types/{service_type_id}");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/service-types/{service_type_id}/delete",
    );
}

// ---------------------------------------------------------------- pilihan layanan dan harga rekanan

fn service_path(partner: Uuid, st: Uuid) -> String {
    format!("{PARTNERS}/{partner}/services/{st}")
}

// trace: KEPUTUSAN-547 (harga diisi staf lewat Backoffice), KEPUTUSAN-578 (Super Admin), DD §0.8, E-14, ADR-015
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_selects_service_and_prices_with_history_and_audit() {
    let w = world().await;
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let partner = insert_partner(
        &w.app,
        &format!("Klinik Uji {}", random_hex(3)),
        "pending_verification",
    )
    .await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let path = service_path(partner, st);

    let list = w
        .admin_call(
            &super_admin,
            "GET",
            &format!("{PARTNERS}/{partner}/services"),
            None,
        )
        .await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert!(items(&list).is_empty());

    // Pilih layanan dan isi harga (rekanan masih menunggu verifikasi: onboarding).
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &path,
            Some(&json!({"price_idr": 250_000, "min_participants": 10, "max_participants": 50, "onsite_available": true})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["price_idr"], 250_000);
    assert_eq!(d["onsite_available"], true);
    let offer: Uuid = d["offer_id"].as_str().unwrap().parse().unwrap();

    // Permintaan identik tidak mengubah apa pun (tanpa baris harga baru, tanpa event baru).
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &path,
            Some(&json!({"price_idr": 250_000, "min_participants": 10, "max_participants": 50, "onsite_available": true})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.events(offer).await.len(), 1);

    // Harga berubah = baris baru; riwayat tetap (2 baris), harga berlaku yang terbaru.
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &path,
            Some(&json!({"price_idr": 300_000, "min_participants": 10, "max_participants": 50, "onsite_available": true})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["price_idr"], 300_000);
    // Hanya on-site berubah: event tanpa field harga.
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &path,
            Some(&json!({"price_idr": 300_000, "min_participants": 10, "max_participants": 50, "onsite_available": false})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let history = sqlx::query_scalar!(
        r#"SELECT price_idr AS "price!" FROM app.partner_service_price
           WHERE partner_service_offer_id = $1 ORDER BY effective_from"#,
        offer
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(history, [250_000, 300_000]);

    let events = w.events(offer).await;
    let names: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "partner_service_selected",
            "partner_service_price_changed",
            "partner_service_updated"
        ]
    );
    for e in &events {
        audit_support::assert_event_complete(e, "e_14");
    }
    assert!(events[0]["before_values"]["price_idr"].is_null());
    assert_eq!(events[0]["after_values"]["price_idr"], 250_000);
    assert_eq!(events[0]["after_values"]["min_participants"], 10);
    assert_eq!(events[0]["after_values"]["max_participants"], 50);
    assert_eq!(events[1]["before_values"]["price_idr"], 250_000);
    assert_eq!(events[1]["after_values"]["price_idr"], 300_000);
    assert!(
        events[2]["changed_fields"]
            .to_string()
            .contains("onsite_available")
    );
    assert!(
        !events[2]["changed_fields"]
            .to_string()
            .contains("price_idr")
    );

    // Daftar rekanan dan layanan rekanan mencerminkan data; tanpa margin_rule rekanan memakai margin default berlaku
    // (nilai awal migrasi, KEPUTUSAN-1310), jadi dianggap bermargin.
    let partners = w.admin_call(&super_admin, "GET", PARTNERS, None).await;
    let me = items(&partners)
        .into_iter()
        .find(|p| p["partner_id"] == partner.hyphenated().to_string())
        .unwrap();
    assert_eq!(me["margin_configured"], true);
    assert!(!partners.body.contains("percent"));
    let list = w
        .admin_call(
            &super_admin,
            "GET",
            &format!("{PARTNERS}/{partner}/services"),
            None,
        )
        .await;
    let one = &items(&list)[0];
    assert_eq!(one["price_idr"], 300_000);
    assert!(one["code"].as_str().unwrap().starts_with("lab_"));
    common::assert_sukses("GET", "/backoffice/v1/partners");
    common::assert_sukses("GET", "/backoffice/v1/partners/{partner_id}/services");
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/partners/{partner_id}/services/{service_type_id}",
    );
}

// trace: US-1905 (negatif harga), AB-80, US-205 (rekanan harus ada), KU-04
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn price_input_is_validated_and_unknown_or_deleted_objects_are_not_found() {
    let w = world().await;
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let path = service_path(partner, st);
    let ok_body = json!({"price_idr": 1000, "min_participants": 10, "max_participants": 50, "onsite_available": false});

    for bad in [
        json!({"price_idr": -1, "min_participants": 10, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": 1_000_000_000_000_i64, "min_participants": 10, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": 1.5, "min_participants": 10, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": "1000", "min_participants": 10, "max_participants": 50, "onsite_available": false}),
        json!({"onsite_available": false}),
        json!({"price_idr": 1000}),
        json!({"price_idr": 1000, "min_participants": 10, "max_participants": 50, "onsite_available": false, "margin_percent_bp": 500}),
        json!({"price_idr": 1000, "min_participants": 0, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": -3, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 10, "max_participants": 9, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 10, "max_participants": 100_001, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 10, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 10.5, "max_participants": 50, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 2147483648_i64, "max_participants": 2147483648_i64, "onsite_available": false}),
        json!({"price_idr": 1000, "min_participants": 10, "max_participants": 4294967306_i64, "onsite_available": false}),
    ] {
        let r = w.admin_call(&super_admin, "PUT", &path, Some(&bad)).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }
    let offers = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.partner_service_offer WHERE partner_id = $1"#,
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        offers, 0,
        "masukan tidak sah tidak meninggalkan pilihan layanan"
    );

    // Harga batas atas dan nol sah.
    for price in [0_i64, 999_999_999_999] {
        let r = w
            .admin_call(
                &super_admin,
                "PUT",
                &path,
                Some(&json!({"price_idr": price, "min_participants": 10, "max_participants": 50, "onsite_available": false})),
            )
            .await;
        assert_eq!(r.status, 200, "{price}: {}", r.body);
    }

    let missing = new_id();
    for p in [
        service_path(missing, st),
        service_path(partner, missing),
        format!("{PARTNERS}/bukan-uuid/services/{st}"),
        format!("{PARTNERS}/{partner}/services/bukan-uuid"),
    ] {
        let r = w.admin_call(&super_admin, "PUT", &p, Some(&ok_body)).await;
        assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{p}");
    }
    let r = w
        .admin_call(
            &super_admin,
            "GET",
            &format!("{PARTNERS}/{missing}/services"),
            None,
        )
        .await;
    assert_eq!(r.status, 404);

    // Jenis layanan yang sudah dihapus tidak dapat dipilih lagi.
    let manager = admin(&w.app, "active", &["super_admin"]).await;
    let r = w
        .admin_call(
            &manager,
            "POST",
            &format!("{SERVICE_TYPES}/{st}/delete"),
            Some(&json!({"delete_reason": "usang"})),
        )
        .await;
    // Masih dipilih rekanan (PUT harga batas atas di atas): hapus ditolak 409 3503, tidak ada efek.
    assert_eq!((r.status, code(&r).as_str()), (409, "3503"), "{}", r.body);
    let still = sqlx::query_scalar!(
        "SELECT deleted_at IS NULL AS \"aktif!\" FROM app.service_type WHERE id = $1",
        st
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(still);
    assert!(w.events(st).await.is_empty());
    // Setelah pilihan dicabut, hapus berhasil dan jenis itu tidak dapat dipilih lagi.
    let r = w
        .admin_call(
            &super_admin,
            "POST",
            &format!("{}/remove", service_path(partner, st)),
            Some(&json!({"delete_reason": "berhenti"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .admin_call(
            &manager,
            "POST",
            &format!("{SERVICE_TYPES}/{st}/delete"),
            Some(&json!({"delete_reason": "usang"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .admin_call(&super_admin, "PUT", &path, Some(&ok_body))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Badan bukan JSON = 415.
    let bearer = w.admin_bearer(&super_admin);
    let r = common::request_with_body(
        w.addr,
        "PUT",
        &path,
        &[bearer.as_str(), "Content-Type: text/plain"],
        Some(b"x"),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
}

// trace: US-209-pola (default deny), KEPUTUSAN-578, coding-standards §7.3 (lima skenario penolakan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_backoffice_endpoint_rejects_missing_tokens_other_realms_inactive_and_unauthorised_roles()
 {
    let w = world().await;
    let verifier = admin(&w.app, "active", &["verifier"]).await;
    let finance = admin(&w.app, "active", &["finance"]).await;
    let content = admin(&w.app, "active", &["content"]).await;
    let service_desk = admin(&w.app, "active", &["customer_service"]).await;
    let auditor = admin(&w.app, "active", &["auditor"]).await;
    let pdp = admin(&w.app, "active", &["privacy_officer"]).await;
    let inactive = admin(&w.app, "inactive", &["verifier"]).await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let price_body = json!({"price_idr": 5000, "min_participants": 10, "max_participants": 50, "onsite_available": false});
    let price_endpoints: Vec<(&str, String, Value)> = vec![
        ("GET", PARTNERS.to_string(), Value::Null),
        ("GET", format!("{PARTNERS}/{partner}/services"), Value::Null),
        ("PUT", service_path(partner, st), price_body.clone()),
        (
            "POST",
            format!("{}/remove", service_path(partner, st)),
            json!({"delete_reason": "x"}),
        ),
    ];
    let master_write: Vec<(&str, String, Value)> = vec![
        (
            "POST",
            SERVICE_TYPES.to_string(),
            json!({"code": "uji_x", "name": "x"}),
        ),
        ("PUT", format!("{SERVICE_TYPES}/{st}"), json!({"name": "x"})),
        (
            "POST",
            format!("{SERVICE_TYPES}/{st}/delete"),
            json!({"delete_reason": "x"}),
        ),
    ];
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    let hr_realm = w.hr_bearer("uji-hr");
    let wrong_aud = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, "rs-portal-api", &verifier)
    );
    let mut everything = price_endpoints.clone();
    everything.extend(master_write.clone());
    everything.push(("GET", SERVICE_TYPES.to_string(), Value::Null));
    for (m, p, b) in &everything {
        let body = if b.is_null() { None } else { Some(b) };
        for (bearer, label) in [
            (None, "tanpa token"),
            (Some(pasien.clone()), "realm pasien"),
            (Some(hr_realm.clone()), "realm korporat"),
            (Some(wrong_aud.clone()), "audience lain"),
            (Some(w.admin_bearer(&inactive)), "akun nonaktif"),
        ] {
            let r = match &bearer {
                Some(h) => w.call(m, p, h, body).await,
                None => match body {
                    Some(b) => common::request_json(w.addr, m, p, &[], b).await,
                    None => common::request(w.addr, m, p, &[]).await,
                },
            };
            assert_eq!(r.status, 401, "{m} {p} {label}: {}", r.body);
            assert_eq!(r.header("content-type"), Some("application/json"));
        }
    }
    // Harga, daftar rekanan, dan layanan rekanan: hanya Super Admin (KEPUTUSAN-578). Sub-peran lain (termasuk
    // Verifikator dan Keuangan) 403 dan tidak mengubah data.
    for (m, p, b) in &price_endpoints {
        let body = if b.is_null() { None } else { Some(b) };
        for (sub, label) in [
            (&verifier, "Verifikator"),
            (&finance, "Keuangan"),
            (&content, "Konten"),
            (&service_desk, "Layanan Pelanggan"),
            (&auditor, "Auditor"),
            (&pdp, "Petugas PDP"),
        ] {
            let r = w.admin_call(sub, m, p, body).await;
            assert_eq!(r.status, 403, "{m} {p} {label}: {}", r.body);
            assert_eq!(code(&r), "2003", "{m} {p} {label}");
        }
    }
    let offers = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.partner_service_offer WHERE partner_id = $1"#,
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(offers, 0, "penolakan tidak meninggalkan efek");
    // Penulisan master: hanya Super Admin (KEPUTUSAN-577); sub-peran lain 403 tanpa efek.
    for (m, p, b) in &master_write {
        for (sub, label) in [
            (&verifier, "Verifikator"),
            (&finance, "Keuangan"),
            (&content, "Konten"),
            (&service_desk, "Layanan Pelanggan"),
            (&auditor, "Auditor"),
            (&pdp, "Petugas PDP"),
        ] {
            let r = w.admin_call(sub, m, p, Some(b)).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (403, "2003"),
                "{m} {p} {label}"
            );
        }
    }
}

/// Kode SQLSTATE dan pesan galat database dari hasil query (kosong bila sukses atau bukan galat database).
fn db_failure<T>(r: &Result<T, sqlx::Error>) -> (String, String) {
    match r {
        Err(e) => match e.as_database_error() {
            Some(d) => (
                d.code().map(|c| c.to_string()).unwrap_or_default(),
                d.message().to_string(),
            ),
            None => ("bukan-galat-database".into(), e.to_string()),
        },
        Ok(_) => (String::new(), String::new()),
    }
}

// trace: ADR-015, DD §0.8 butir 2 (baris harga berlaku tidak dapat diubah atau dihapus lunak), ADR-004
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn effective_price_rows_cannot_be_changed_deleted_or_backdated_in_the_database() {
    let w = world().await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let offer = insert_offer(&w.app, partner, st).await;
    insert_price(&w.app, offer, 1000, 0).await;

    let r = sqlx::query!(
        "UPDATE app.partner_service_price SET price_idr = 1 WHERE partner_service_offer_id = $1",
        offer
    )
    .execute(&w.app)
    .await;
    let (state, msg) = db_failure(&r);
    assert_eq!(state, "42501", "UPDATE harga berlaku: {msg}");
    assert!(msg.contains("effective_row_locked"), "{msg}");
    let r = sqlx::query!(
        "UPDATE app.partner_service_price SET deleted_at = now(), delete_reason = 'x' \
         WHERE partner_service_offer_id = $1",
        offer
    )
    .execute(&w.app)
    .await;
    let (state, msg) = db_failure(&r);
    assert_eq!(state, "42501", "hapus lunak harga berlaku: {msg}");
    assert!(msg.contains("effective_row_locked"), "{msg}");
    let r = sqlx::query!(
        "DELETE FROM app.partner_service_price WHERE partner_service_offer_id = $1",
        offer
    )
    .execute(&w.app)
    .await;
    assert_eq!(
        db_failure(&r).0,
        "42501",
        "DELETE tidak diberikan ke rs_app"
    );
    // Harga bertanggal mundur ditolak.
    let r = sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         VALUES ($1, $2, 2000, 10, 50, now() - interval '1 day')",
        new_id(),
        offer
    )
    .execute(&w.app)
    .await;
    let (state, msg) = db_failure(&r);
    assert_eq!(state, "42501", "{msg}");
    assert!(msg.contains("effective_row_backdated"), "{msg}");
    // Harga negatif dan di atas batas ditolak CHECK.
    for bad in [-5_i64, 1_000_000_000_000] {
        let r = sqlx::query!(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
             VALUES ($1, $2, $3, 10, 50, now())",
            new_id(),
            offer,
            bad
        )
        .execute(&w.app)
        .await;
        let (state, msg) = db_failure(&r);
        assert_eq!(state, "23514", "{bad}: {msg}");
        assert!(msg.contains("ck_partner_service_price_price_idr"), "{msg}");
    }
    // Harga mendatang boleh disisip dan, selama belum berlaku, boleh dibatalkan (hapus lunak); setelah itu tetap
    // satu-satunya harga berlaku adalah 1000.
    insert_price(&w.app, offer, 3000, 3600).await;
    let r = sqlx::query!(
        "UPDATE app.partner_service_price SET deleted_at = now(), delete_reason = 'batal' \
         WHERE partner_service_offer_id = $1 AND price_idr = 3000",
        offer
    )
    .execute(&w.app)
    .await;
    assert!(r.is_ok(), "harga mendatang dapat dibatalkan: {r:?}");
    let aktif = sqlx::query_scalar!(
        "SELECT price_idr FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL",
        offer
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(aktif, [1000]);
    // Hal yang sama untuk margin (margin_rule, A6.1), termasuk batas atas nominal.
    let margin = insert_margin(&w.app, partner, Some(500), None, 0).await;
    let r = sqlx::query!(
        "UPDATE app.margin_rule SET percent_bp = 9000 WHERE id = $1",
        margin
    )
    .execute(&w.app)
    .await;
    let (state, msg) = db_failure(&r);
    assert_eq!(state, "42501", "{msg}");
    assert!(msg.contains("effective_row_locked"), "{msg}");
    let r = sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, fixed_idr, effective_from) \
         VALUES ($1, $2, 'fixed', 1000000000000, now() + interval '1 day')",
        new_id(),
        partner
    )
    .execute(&w.app)
    .await;
    assert_eq!(db_failure(&r).0, "23514", "margin nominal di atas batas");
}

// trace: review keamanan F3 (KEPUTUSAN-571): kolom identitas pilihan layanan dan kode jenis layanan tidak berubah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identity_columns_of_offers_and_service_types_cannot_be_changed() {
    let w = world().await;
    let p1 = insert_partner(&w.app, &format!("Lab A {}", random_hex(3)), "active").await;
    let p2 = insert_partner(&w.app, &format!("Lab B {}", random_hex(3)), "active").await;
    let s1 = insert_service_type(&w.app, &format!("sa_{}", random_hex(3)), "Layanan A", None).await;
    let s2 = insert_service_type(&w.app, &format!("sb_{}", random_hex(3)), "Layanan B", None).await;
    let offer = insert_offer(&w.app, p1, s1).await;
    for (label, r) in [
        (
            "pindah rekanan",
            sqlx::query!(
                "UPDATE app.partner_service_offer SET partner_id = $2 WHERE id = $1",
                offer,
                p2
            )
            .execute(&w.app)
            .await,
        ),
        (
            "pindah jenis layanan",
            sqlx::query!(
                "UPDATE app.partner_service_offer SET service_type_id = $2 WHERE id = $1",
                offer,
                s2
            )
            .execute(&w.app)
            .await,
        ),
        (
            "ganti kode jenis layanan",
            sqlx::query!(
                "UPDATE app.service_type SET code = 'kode_baru' WHERE id = $1",
                s1
            )
            .execute(&w.app)
            .await,
        ),
    ] {
        let (state, msg) = db_failure(&r);
        assert_eq!(state, "42501", "{label}: {msg}");
        assert!(msg.contains("immutable_column"), "{label}: {msg}");
    }
    // Kolom lain tetap dapat diubah (on-site, nama) dan hapus lunak berjalan.
    let r = sqlx::query!(
        "UPDATE app.partner_service_offer SET onsite_available = false, updated_at = now() WHERE id = $1",
        offer
    )
    .execute(&w.app)
    .await;
    assert!(r.is_ok(), "{r:?}");
    let r = sqlx::query!(
        "UPDATE app.service_type SET name = 'Layanan A2' WHERE id = $1",
        s1
    )
    .execute(&w.app)
    .await;
    assert!(r.is_ok(), "{r:?}");
    // Batas CHECK: package_kind tak dikenal ditolak 23514.
    let r = sqlx::query!(
        "UPDATE app.service_type SET package_kind = 'lain' WHERE id = $1",
        s1
    )
    .execute(&w.app)
    .await;
    assert_eq!(db_failure(&r).0, "23514");
}

// trace: KEPUTUSAN-576 (peserta minimum dan maksimum per paket, berubah bersama harga di riwayat berlaku-mulai)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn participant_range_is_part_of_the_price_history_and_checked_in_the_database() {
    let w = world().await;
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let path = service_path(partner, st);
    let put = |min: i64, max: i64| json!({"price_idr": 5000, "min_participants": min, "max_participants": max, "onsite_available": false});
    let r = w
        .admin_call(&super_admin, "PUT", &path, Some(&put(10, 50)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["min_participants"], 10);
    assert_eq!(r.json()["data"]["max_participants"], 50);
    let offer: Uuid = r.json()["data"]["offer_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // Harga sama, kapasitas berubah: baris riwayat baru dan event hanya memuat field kapasitas yang berubah.
    let r = w
        .admin_call(&super_admin, "PUT", &path, Some(&put(10, 80)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["max_participants"], 80);
    // Permintaan identik: tanpa baris dan tanpa event.
    let r = w
        .admin_call(&super_admin, "PUT", &path, Some(&put(10, 80)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = sqlx::query!(
        "SELECT min_participants, max_participants FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL ORDER BY effective_from",
        offer
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    let pairs: Vec<(i32, i32)> = rows
        .iter()
        .map(|r| (r.min_participants, r.max_participants))
        .collect();
    assert_eq!(pairs, [(10, 50), (10, 80)]);
    let events = w.events(offer).await;
    assert_eq!(events.len(), 2);
    let changed = events[1]["changed_fields"].to_string();
    assert!(changed.contains("max_participants"), "{changed}");
    assert!(
        !changed.contains("price_idr") && !changed.contains("min_participants"),
        "{changed}"
    );
    assert_eq!(events[1]["before_values"]["max_participants"], 50);
    assert_eq!(events[1]["after_values"]["max_participants"], 80);
    for e in &events {
        audit_support::assert_event_complete(e, "e_14");
    }
    // Server menolak kapasitas tidak sah dan tidak menulis apa pun.
    for (min, max) in [(0, 10), (10, 9), (5, 100_001), (-1, 5)] {
        let r = w
            .admin_call(&super_admin, "PUT", &path, Some(&put(min, max)))
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{min}-{max}: {}",
            r.body
        );
    }
    assert_eq!(w.events(offer).await.len(), 2);
    // Database menolak sendiri (pertahanan terakhir): min 0, max < min, max di atas batas = 23514.
    for (min, max, constraint) in [
        (0_i32, 10_i32, "ck_partner_service_price_min_participants"),
        (10, 9, "ck_partner_service_price_max_participants"),
        (1, 100_001, "ck_partner_service_price_max_participants"),
    ] {
        let r = sqlx::query!(
            "INSERT INTO app.partner_service_price \
               (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
             VALUES ($1, $2, 1, $3, $4, now() + interval '1 day')",
            new_id(),
            offer,
            min,
            max
        )
        .execute(&w.app)
        .await;
        let (state, msg) = db_failure(&r);
        assert_eq!(state, "23514", "{min}-{max}: {msg}");
        assert!(msg.contains(constraint), "{msg}");
    }
}

// trace: review DBA F-01 (harga bersamaan: audit sama dengan harga berlaku, tanpa riwayat tertulis ulang), KEPUTUSAN-570
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_price_changes_keep_history_and_audit_consistent_with_the_effective_price() {
    let w = Arc::new(world().await);
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let path = service_path(partner, st);
    // Awal: pilihan layanan ada dengan harga 1000.
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &path,
            Some(&json!({"price_idr": 1000, "min_participants": 10, "max_participants": 50, "onsite_available": false})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let offer: Uuid = r.json()["data"]["offer_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    // Dua belas perubahan bersamaan dengan harga berbeda; setiap jawaban 200 atau 409 3502.
    let mut tasks = Vec::new();
    for i in 0..12_i64 {
        let w = Arc::clone(&w);
        let super_admin = super_admin.clone();
        let path = path.clone();
        tasks.push(tokio::spawn(async move {
            let r = w
                .admin_call(
                    &super_admin,
                    "PUT",
                    &path,
                    Some(&json!({"price_idr": 2000 + i, "min_participants": 10, "max_participants": 50, "onsite_available": false})),
                )
                .await;
            (r.status, code(&r), 2000 + i)
        }));
    }
    let mut accepted = Vec::new();
    for t in tasks {
        let (status, rc, price) = t.await.unwrap();
        match status {
            200 => accepted.push(price),
            409 => assert_eq!(rc, "3502"),
            other => panic!("status tak terduga {other}"),
        }
    }
    assert!(!accepted.is_empty());
    // Harga berlaku di database = harga di event audit terakhir; riwayat berurutan dan tanpa waktu berlaku ganda.
    let rows = sqlx::query!(
        "SELECT price_idr, effective_from FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL ORDER BY effective_from",
        offer
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    let times: Vec<_> = rows.iter().map(|r| r.effective_from).collect();
    let mut dedup = times.clone();
    dedup.dedup();
    assert_eq!(times, dedup, "tidak ada waktu berlaku ganda");
    let current: i64 = sqlx::query_scalar!(
        "SELECT price_idr FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL AND effective_from <= clock_timestamp() \
         ORDER BY effective_from DESC LIMIT 1",
        offer
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let events = w.events(offer).await;
    assert_eq!(rows.len(), events.len(), "satu event per baris harga");
    for e in &events {
        audit_support::assert_event_complete(e, "e_14");
    }
    let last = events.last().unwrap();
    assert_eq!(last["after_values"]["price_idr"], current);
    // Rantai audit sambung: before event ke-n = after event ke-(n-1), urutan sama dengan riwayat harga.
    for pair in events.windows(2) {
        assert_eq!(
            pair[1]["before_values"]["price_idr"], pair[0]["after_values"]["price_idr"],
            "{pair:?}"
        );
    }
    let history: Vec<i64> = rows.iter().map(|r| r.price_idr).collect();
    let audited: Vec<i64> = events
        .iter()
        .map(|e| e["after_values"]["price_idr"].as_i64().unwrap())
        .collect();
    assert_eq!(history, audited, "riwayat harga = urutan event audit");
}

// trace: review DBA F-01: transaksi yang dimulai lebih awal tidak menulis harga bertanggal lebih lama dari harga yang
// sudah di-commit transaksi lain (now() = awal transaksi akan menyembunyikan atau menimpa harga baru itu).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transaction_started_earlier_does_not_backdate_its_price_behind_a_committed_one() {
    use sqlx::Connection;
    let w = world().await;
    let partner = insert_partner(&w.app, &format!("Lab Uji {}", random_hex(3)), "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("lab_{}", random_hex(3)),
        "Panel lab",
        Some("mass_lab"),
    )
    .await;
    let offer = insert_offer(&w.app, partner, st).await;
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap();
    let mut t1 = sqlx::PgConnection::connect(url.expose()).await.unwrap();
    let mut tx1 = t1.begin().await.unwrap();
    // T1 mulai (now() terkunci di sini) dan membaca harga berlaku: belum ada.
    sqlx::query_scalar!("SELECT now() AS \"t!\"")
        .fetch_one(&mut *tx1)
        .await
        .unwrap();
    // T2 selesai lebih dulu: harga P2 di-commit.
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         VALUES ($1, $2, 2222, 10, 50, clock_timestamp())",
        new_id(),
        offer
    )
    .execute(&w.app)
    .await
    .unwrap();
    // T1 melanjutkan dengan pernyataan yang sama seperti aplikasi: harga P1 harus berlaku SESUDAH P2.
    let inserted = sqlx::query!(
        "INSERT INTO app.partner_service_price \
           (id, created_by, updated_by, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         SELECT $1, NULL, NULL, $2, 1111, 10, 50, clock_timestamp() \
          WHERE NOT EXISTS (SELECT 1 FROM app.partner_service_price x \
                             WHERE x.partner_service_offer_id = $2 AND x.deleted_at IS NULL \
                               AND x.effective_from >= clock_timestamp())",
        new_id(),
        offer
    )
    .execute(&mut *tx1)
    .await
    .unwrap();
    assert_eq!(inserted.rows_affected(), 1);
    tx1.commit().await.unwrap();
    let eff = sqlx::query_scalar!(
        "SELECT price_idr FROM app.partner_service_price \
         WHERE partner_service_offer_id = $1 AND deleted_at IS NULL AND effective_from <= clock_timestamp() \
         ORDER BY effective_from DESC LIMIT 1",
        offer
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        eff, 1111,
        "P1 ditulis terakhir dan berlaku; bukan tersembunyi di belakang P2"
    );
    // Bila baris yang lebih baru (mis. harga mendatang) sudah ada, penyisipan ditolak (0 baris => 409 di aplikasi).
    insert_price(&w.app, offer, 4444, 3600).await;
    let none = sqlx::query!(
        "INSERT INTO app.partner_service_price \
           (id, created_by, updated_by, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         SELECT $1, NULL, NULL, $2, 5555, 10, 50, clock_timestamp() \
          WHERE NOT EXISTS (SELECT 1 FROM app.partner_service_price x \
                             WHERE x.partner_service_offer_id = $2 AND x.deleted_at IS NULL \
                               AND x.effective_from >= clock_timestamp())",
        new_id(),
        offer
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(none.rows_affected(), 0);
}

// trace: ADR-003, KU-04, E-16
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_partner_service_hides_it_from_the_catalogue_and_is_audited() {
    let w = world().await;
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let (hr, partner, st, offer) = w.priced_package(1000, 100_000).await;
    assert!(find_item(&items(&w.catalog(&hr).await), offer).is_some());

    let remove = format!("{}/remove", service_path(partner, st));
    let r = w
        .admin_call(
            &super_admin,
            "POST",
            &remove,
            Some(&json!({"delete_reason": " "})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .admin_call(
            &super_admin,
            "POST",
            &remove,
            Some(&json!({"delete_reason": "Rekanan berhenti melayani"})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(find_item(&items(&w.catalog(&hr).await), offer).is_none());
    let r = w
        .admin_call(
            &super_admin,
            "POST",
            &remove,
            Some(&json!({"delete_reason": "lagi"})),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let events = w.events(offer).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_code"], "e_16");
    audit_support::assert_event_complete(&events[0], "e_16");
    assert!(
        !events[0].to_string().contains("berhenti"),
        "alasan bebas tidak masuk audit"
    );
    // Dipilih lagi menghasilkan pilihan baru (harga baru) dan muncul kembali.
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &service_path(partner, st),
            Some(&json!({"price_idr": 120_000, "min_participants": 10, "max_participants": 50, "onsite_available": true})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let new_offer: Uuid = r.json()["data"]["offer_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(new_offer, offer);
    let list = items(&w.catalog(&hr).await);
    assert!(find_item(&list, new_offer).is_some());
    assert!(find_item(&list, offer).is_none());
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partners/{partner_id}/services/{service_type_id}/remove",
    );
}

// ---------------------------------------------------------------- katalog korporat (US-1905)

// trace: US-1905 AC1, AC2, AB-13, AB-80, AB-11a (harga satu angka dihitung server; margin dan harga rekanan tidak tampil)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_company_sees_server_priced_catalogue_without_margin_or_partner_price() {
    let w = world().await;
    // Persen: 10% dari 100.000 = 110.000. Pembulatan setengah ke atas: 1% dari 150 = 1,5 -> 152.
    let (hr, partner_a, _, offer_a) = w.priced_package(1000, 100_000).await;
    let (_, _, _, offer_b) = w.priced_package(100, 150).await;
    // Nominal: 50.000 + 7.500 = 57.500, dan margin 0 sah.
    let partner_c =
        insert_partner(&w.app, &format!("Lab Nominal {}", random_hex(3)), "active").await;
    insert_margin(&w.app, partner_c, None, Some(7_500), 0).await;
    let st_c = insert_service_type(
        &w.app,
        &format!("vk_{}", random_hex(3)),
        "Vaksin influenza",
        Some("mass_vaccination"),
    )
    .await;
    let offer_c = insert_offer(&w.app, partner_c, st_c).await;
    insert_price(&w.app, offer_c, 50_000, 0).await;
    let partner_d = insert_partner(&w.app, &format!("Lab Nol {}", random_hex(3)), "active").await;
    insert_margin(&w.app, partner_d, Some(0), None, 0).await;
    let st_d = insert_service_type(
        &w.app,
        &format!("lb_{}", random_hex(3)),
        "Panel lab nol",
        Some("mass_lab"),
    )
    .await;
    let offer_d = insert_offer(&w.app, partner_d, st_d).await;
    insert_price(&w.app, offer_d, 80_000, 0).await;

    let r = w.catalog(&hr).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let list = items(&r);
    let price = |offer: Uuid| find_item(&list, offer).unwrap()["unit_price_idr"].clone();
    assert_eq!(price(offer_a), 110_000);
    assert_eq!(price(offer_b), 152);
    assert_eq!(price(offer_c), 57_500);
    assert_eq!(price(offer_d), 80_000);
    let a = find_item(&list, offer_a).unwrap();
    assert_eq!(a["package_kind"], "mass_mcu");
    assert_eq!(a["onsite_available"], true);
    assert!(
        a["service_description"]
            .as_str()
            .unwrap()
            .contains("Isi paket")
    );
    assert_eq!(a["partner_province"], "DKI Jakarta");
    // Hanya kunci yang diharapkan: tanpa margin, harga rekanan, atau ID rekanan (AB-13).
    let keys: std::collections::BTreeSet<&str> =
        a.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "catalog_item_id",
            "image_url",
            "max_participants",
            "min_participants",
            "onsite_available",
            "package_kind",
            "partner_city",
            "partner_name",
            "partner_province",
            "service_description",
            "service_name",
            "unit_price_idr"
        ]
        .into_iter()
        .collect()
    );
    assert_eq!(a["min_participants"], 10);
    assert_eq!(a["max_participants"], 50);
    assert!(!r.body.contains("margin"));
    assert!(!r.body.contains(&partner_a.to_string()));
    assert!(!r.body.contains("partner_price"));
    // Urutan deterministik per jenis paket.
    let kinds: Vec<&str> = list
        .iter()
        .map(|i| i["package_kind"].as_str().unwrap())
        .collect();
    let mut sorted = kinds.clone();
    sorted.sort_unstable();
    assert_eq!(kinds, sorted);
    common::assert_sukses("GET", "/v1/corporate/catalog");
}

// trace: KEPUTUSAN-1149 (Q3 = A: paket tanpa tanda PPN tersembunyi dari katalog HR; master backoffice tetap), TD-340
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn package_without_tax_mark_is_hidden_from_hr_but_listed_in_backoffice() {
    let w = world().await;
    let manager = admin(&w.app, "active", &["super_admin"]).await;
    let (hr, _, st, offer) = w.priced_package(1000, 100_000).await;
    assert!(find_item(&items(&w.catalog(&hr).await), offer).is_some());

    sqlx::query!(
        "UPDATE app.service_type SET tax_treatment = NULL WHERE id = $1",
        st
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.catalog(&hr).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(find_item(&items(&r), offer).is_none(), "{}", r.body);
    assert!(!r.body.contains(&offer.hyphenated().to_string()));
    // Lewat ID pun tidak dapat dipesan: ringkasan harga menolak sebelum melihat tarif (KEPUTUSAN-1142).
    let mut conn = w.app.acquire().await.unwrap();
    assert!(matches!(
        rs_backend::modules::catalog::api::corporate_quote(&mut conn, offer, 12).await,
        Err(
            rs_backend::modules::catalog::api::CorporateQuoteError::Rejected(
                rs_backend::modules::catalog::api::QuoteRejection::TaxTreatmentNotSet
            )
        )
    ));
    drop(conn);

    // Master backoffice tetap menampilkan semua jenis layanan, dengan tanda kosong.
    let list = w.admin_call(&manager, "GET", SERVICE_TYPES, None).await;
    assert_eq!(list.status, 200, "{}", list.body);
    let row = items(&list)
        .into_iter()
        .find(|i| i["service_type_id"] == st.hyphenated().to_string())
        .unwrap();
    assert!(row["tax_treatment"].is_null(), "{row}");
}

// trace: US-1905 AC4 (negatif), ADR-028 butir 1, KU-10
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn company_that_is_not_active_cannot_open_the_catalogue() {
    let w = world().await;
    let (_, _, _, offer) = w.priced_package(1000, 100_000).await;
    for (status, expected, label) in [
        ("pending_verification", 403, "Menunggu verifikasi"),
        ("rejected", 403, "Ditolak"),
        ("inactive", 401, "Nonaktif"),
    ] {
        let client = insert_client(&w.app, status, &format!("PT {label} {}", random_hex(3))).await;
        let hr = insert_hr(&w.app, client, "active").await;
        let r = w.catalog(&hr).await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        assert!(
            !r.body.contains(&offer.to_string()),
            "{label}: tanpa data katalog"
        );
        assert!(!r.body.contains("unit_price_idr"), "{label}");
    }
    // Akun HR nonaktif walau perusahaan Aktif; admin Ruang Sehat dan pasien tidak dapat membaca (realm lain).
    let client = insert_client(&w.app, "active", &format!("PT Aktif {}", random_hex(3))).await;
    let inactive_hr = insert_hr(&w.app, client, "inactive").await;
    assert_eq!(w.catalog(&inactive_hr).await.status, 401);
    let admin_sub = admin(&w.app, "active", &["super_admin", "finance"]).await;
    let r = w
        .call("GET", CATALOG, &w.admin_bearer(&admin_sub), None)
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    assert_eq!(w.call("GET", CATALOG, &pasien, None).await.status, 401);
    assert_eq!(
        common::request(w.addr, "GET", CATALOG, &[]).await.status,
        401
    );
    // Perusahaan dihapus lunak = keanggotaan tidak ada: 401.
    let gone = insert_client(&w.app, "active", &format!("PT Hapus {}", random_hex(3))).await;
    let gone_hr = insert_hr(&w.app, gone, "active").await;
    assert_eq!(w.catalog(&gone_hr).await.status, 200);
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        gone
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(w.catalog(&gone_hr).await.status, 401);
}

// trace: US-1905 AC3, KU-04, US-205 AC2 (rekanan nonaktif tidak tampil)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_packages_and_inactive_partners_are_hidden() {
    let w = world().await;
    let (hr, partner, st, offer) = w.priced_package(1000, 100_000).await;
    assert!(find_item(&items(&w.catalog(&hr).await), offer).is_some());

    // Rekanan nonaktif, menunggu verifikasi, ditolak, atau dihapus lunak: tersembunyi.
    for lifecycle in ["inactive", "pending_verification", "rejected"] {
        sqlx::query!(
            "UPDATE app.partner SET lifecycle_status = $2 WHERE id = $1",
            partner,
            lifecycle
        )
        .execute(&w.app)
        .await
        .unwrap();
        assert!(
            find_item(&items(&w.catalog(&hr).await), offer).is_none(),
            "{lifecycle} harus tersembunyi"
        );
    }
    sqlx::query!(
        "UPDATE app.partner SET lifecycle_status = 'active' WHERE id = $1",
        partner
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert!(find_item(&items(&w.catalog(&hr).await), offer).is_some());
    sqlx::query!(
        "UPDATE app.partner SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        partner
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert!(
        find_item(&items(&w.catalog(&hr).await), offer).is_none(),
        "rekanan terhapus"
    );
    sqlx::query!("UPDATE app.partner SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = $1", partner)
        .execute(&w.app)
        .await
        .unwrap();

    // Jenis layanan di master dihapus, atau bukan paket korporat (package_kind kosong): tersembunyi.
    sqlx::query!(
        "UPDATE app.service_type SET package_kind = NULL WHERE id = $1",
        st
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert!(
        find_item(&items(&w.catalog(&hr).await), offer).is_none(),
        "bukan paket korporat"
    );
    sqlx::query!(
        "UPDATE app.service_type SET package_kind = 'mass_mcu' WHERE id = $1",
        st
    )
    .execute(&w.app)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.service_type SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        st
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert!(
        find_item(&items(&w.catalog(&hr).await), offer).is_none(),
        "paket terhapus"
    );
}

// trace: KEPUTUSAN-1310, KEPUTUSAN-1311 (`[USER]` 2026-12-06 margin default 5%, hanya bila tidak ada
// margin_rule berlaku; margin_rule berlaku termasuk 0% menang), AB-11a (persen dibulatkan per peserta setengah ke atas),
// PT-62; harga rekanan mendatang tetap tersembunyi (KEPUTUSAN-552). Deret default bersama berisi nilai awal migrasi
// 500 bp; tidak ada test yang meng-commit baris default (catalog_corporate_quote.rs selalu ROLLBACK).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partner_without_margin_rule_uses_the_default_margin_and_an_effective_rule_wins() {
    let w = world().await;
    let client = insert_client(&w.app, "active", &format!("PT Margin {}", random_hex(3))).await;
    let hr = insert_hr(&w.app, client, "active").await;
    let st = insert_service_type(
        &w.app,
        &format!("mcu_{}", random_hex(3)),
        "Paket MCU",
        Some("mass_mcu"),
    )
    .await;

    // Tanpa margin_rule sama sekali: default 5% (100.000 + 5.000).
    let no_margin =
        insert_partner(&w.app, &format!("Tanpa Margin {}", random_hex(3)), "active").await;
    let offer_nm = insert_offer(&w.app, no_margin, st).await;
    insert_price(&w.app, offer_nm, 100_000, 0).await;
    // Pembulatan default per peserta: 10.010 × 5% = 500,5 -> 501 (tepat setengah ke atas, AB-11a).
    let half = insert_partner(&w.app, &format!("Setengah {}", random_hex(3)), "active").await;
    let offer_half = insert_offer(&w.app, half, st).await;
    insert_price(&w.app, offer_half, 10_010, 0).await;
    // margin_rule baru berlaku mendatang: belum berlaku, jadi default.
    let future_margin = insert_partner(
        &w.app,
        &format!("Margin Mendatang {}", random_hex(3)),
        "active",
    )
    .await;
    insert_margin(&w.app, future_margin, Some(2_000), None, 3600).await;
    let offer_fm = insert_offer(&w.app, future_margin, st).await;
    insert_price(&w.app, offer_fm, 100_000, 0).await;
    // margin_rule mendatang dibatalkan (hapus lunak): default.
    let cancelled =
        insert_partner(&w.app, &format!("Margin Batal {}", random_hex(3)), "active").await;
    let cancelled_rule = insert_margin(&w.app, cancelled, Some(2_000), None, 3600).await;
    sqlx::query!(
        "UPDATE app.margin_rule SET deleted_at = now(), delete_reason = 'batal' WHERE id = $1",
        cancelled_rule
    )
    .execute(&w.app)
    .await
    .unwrap();
    let offer_ca = insert_offer(&w.app, cancelled, st).await;
    insert_price(&w.app, offer_ca, 100_000, 0).await;
    // margin_rule berlaku 10%: aturan menang atas default.
    let ruled = insert_partner(&w.app, &format!("Aturan {}", random_hex(3)), "active").await;
    insert_margin(&w.app, ruled, Some(1_000), None, 0).await;
    let offer_rule = insert_offer(&w.app, ruled, st).await;
    insert_price(&w.app, offer_rule, 100_000, 0).await;
    // margin_rule berlaku 0% (US-809 AC3 nilai 0 sah): aturan menang, default tidak dipakai.
    let zero = insert_partner(&w.app, &format!("Nol {}", random_hex(3)), "active").await;
    insert_margin(&w.app, zero, Some(0), None, 0).await;
    let offer_zero = insert_offer(&w.app, zero, st).await;
    insert_price(&w.app, offer_zero, 100_000, 0).await;
    // margin_rule nominal berlaku: aturan menang.
    let fixed = insert_partner(&w.app, &format!("Nominal {}", random_hex(3)), "active").await;
    insert_margin(&w.app, fixed, None, Some(1), 0).await;
    let offer_fixed = insert_offer(&w.app, fixed, st).await;
    insert_price(&w.app, offer_fixed, 100_000, 0).await;
    // Harga rekanan baru berlaku mendatang: tetap tersembunyi walau ada default.
    let future_price = insert_partner(
        &w.app,
        &format!("Harga Mendatang {}", random_hex(3)),
        "active",
    )
    .await;
    let offer_fp = insert_offer(&w.app, future_price, st).await;
    insert_price(&w.app, offer_fp, 100_000, 3600).await;

    let list = items(&w.catalog(&hr).await);
    for (offer, price, label) in [
        (offer_nm, 105_000, "tanpa margin_rule = default 5%"),
        (offer_half, 10_511, "default dibulatkan setengah ke atas"),
        (offer_fm, 105_000, "margin_rule mendatang = default"),
        (offer_ca, 105_000, "margin_rule dibatalkan = default"),
        (offer_rule, 110_000, "margin_rule 10% menang"),
        (offer_zero, 100_000, "margin_rule 0% menang"),
        (offer_fixed, 100_001, "margin_rule nominal menang"),
    ] {
        let item = find_item(&list, offer).unwrap_or_else(|| panic!("{label}: harus tampil"));
        assert_eq!(item["unit_price_idr"], price, "{label}");
    }
    assert!(
        find_item(&list, offer_fp).is_none(),
        "harga mendatang harus tersembunyi"
    );
}

// trace: KEPUTUSAN-547 (staf mengubah harga), ADR-015 (harga dihitung server saat dibaca), AB-80
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn price_change_by_staff_changes_the_catalogue_price_for_the_next_read() {
    let w = world().await;
    let super_admin = admin(&w.app, "active", &["super_admin"]).await;
    let (hr, partner, st, offer) = w.priced_package(1000, 100_000).await;
    assert_eq!(
        find_item(&items(&w.catalog(&hr).await), offer).unwrap()["unit_price_idr"],
        110_000
    );
    let r = w
        .admin_call(
            &super_admin,
            "PUT",
            &service_path(partner, st),
            Some(&json!({"price_idr": 200_000, "min_participants": 10, "max_participants": 50, "onsite_available": true})),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        find_item(&items(&w.catalog(&hr).await), offer).unwrap()["unit_price_idr"],
        220_000
    );
}

// trace: ADR-028 butir 1, KOR-07 (isolasi tenant): katalog tidak memuat data perusahaan mana pun
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn catalogue_is_the_same_for_every_company_and_carries_no_tenant_data() {
    let w = world().await;
    let (hr_a, _, _, offer) = w.priced_package(1000, 100_000).await;
    let name_b = format!("PT Pesaing {}", random_hex(4));
    let client_b = insert_client(&w.app, "active", &name_b).await;
    let hr_b = insert_hr(&w.app, client_b, "active").await;
    let a = w.catalog(&hr_a).await;
    let b = w.catalog(&hr_b).await;
    assert_eq!(a.status, 200);
    assert_eq!(b.status, 200);
    let price_of = |r: &Resp| find_item(&items(r), offer).unwrap()["unit_price_idr"].clone();
    assert_eq!(price_of(&a), price_of(&b));
    assert!(!a.body.contains(&name_b));
    assert!(!a.body.contains(&client_b.to_string()));
    assert!(!b.body.contains(&client_b.to_string()));
    // Parameter perusahaan di query tidak mengubah apa pun: perusahaan selalu dari keanggotaan sesi.
    let r = w
        .call(
            "GET",
            &format!("{CATALOG}?corporate_client_id={client_b}"),
            &w.hr_bearer(&hr_a),
            None,
        )
        .await;
    assert_eq!(r.status, 200);
    assert!(!r.body.contains(&client_b.to_string()));
}
