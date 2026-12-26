//! Gambar paket per jenis layanan (KEPUTUSAN-1471, TD-580) lewat proses `api` lengkap (router produksi, resolver akun
//! dan pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`) dan SeaweedFS efemeral (KEPUTUSAN-233). Tanpa variabel `RS_TEST_DB_*` atau Docker, test GAGAL. Data
//! sintetis.
//!
//! Dicakup: Super Admin memasang, mengganti, dan melepas gambar (E-14 dengan `image_file_id` lama dan baru, berkas lama
//! dihapus lunak, metadata dibuang), gambar tampil di katalog HR perusahaan Aktif dan disajikan backend dari bucket
//! privat. Negatif: sub-peran lain dan realm lain ditolak tanpa efek, jenis berkas/ukuran/isi palsu, slot milik akun
//! lain atau sudah dipakai, jenis layanan tidak ada atau terhapus, gambar lama, jenis bukan paket korporat, dan
//! perusahaan tidak Aktif.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request_raw, token,
};
use files::{
    METADATA_MARKER, SeaweedFs, contains, jpeg, png, png_with_metadata, random_hex, upload,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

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

/// Akun admin sintetis dengan sub-peran dan akses semua aplikasi Back Office; mengembalikan subjek Keycloak.
async fn admin(pool: &PgPool, roles: &[&str]) -> String {
    let id = new_id();
    let sub = format!("uji-admin-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, $4, now(), 'Admin Sintetis')",
        id,
        sub,
        format!("{sub}@example.com"),
        "active",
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

async fn insert_client(pool: &PgPool, status: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        id,
        format!("PT Gambar {}", random_hex(4)),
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
async fn insert_hr(pool: &PgPool, client_id: Uuid) -> String {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now())",
        account_id,
        subject,
        format!("{subject}@example.com"),
        "active",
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

/// Jenis berpaket kena PPN, rekanan Aktif bermargin, dan pilihan layanan berharga: tampil di katalog HR. `kind`
/// `None` = jenis bukan paket korporat (tidak tampil di katalog).
async fn priced_service(pool: &PgPool, kind: Option<&str>) -> Uuid {
    let st = new_id();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment) \
         VALUES ($1, $2, $3, 'Isi paket sintetis', $4, CASE WHEN $4::text IS NULL THEN NULL ELSE 'taxable' END)",
        st,
        format!("gbr_{}", random_hex(4)),
        format!("Paket Gambar {}", random_hex(3)),
        kind,
    )
    .execute(pool)
    .await
    .unwrap();
    let partner = new_id();
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'lab', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', $3, 'active', now())",
        partner,
        format!("Lab Gambar {}", random_hex(4)),
        "active",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, $3, $4, $5, now() + ($6::bigint * interval '1 second'))",
        new_id(),
        partner,
        "percent",
        Some(1000_i32),
        None::<i64>,
        0_i64,
    )
    .execute(pool)
    .await
    .unwrap();
    let offer = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
        offer,
        partner,
        st,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, max_participants, effective_from) \
         VALUES ($1, $2, $3, 10, 50, now() + ($4::bigint * interval '1 second'))",
        new_id(),
        offer,
        200_000_i64,
        0_i64,
    )
    .execute(pool)
    .await
    .unwrap();
    st
}

struct World {
    _sw: SeaweedFs,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await;
    sw.create_other_buckets(&storage).await;
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(storage);
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            // Jam sistem: object storage memeriksa waktu tanda tangan SigV4.
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(
                app.clone(),
                Arc::new(common::unused_file_storage()),
            ),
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
        _sw: sw,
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

    async fn admin_call(&self, sub: &str, method: &str, path: &str, body: Option<&Value>) -> Resp {
        let b = self.admin_bearer(sub);
        match body {
            Some(v) => common::request_json(self.addr, method, path, &[&b], v).await,
            None => common::request(self.addr, method, path, &[&b]).await,
        }
    }

    /// Slot + unggah lewat instruksi API; mengembalikan ID slot.
    async fn slot_with_upload(&self, sub: &str, st: Uuid, declared: &str, bytes: &[u8]) -> String {
        let r = self
            .admin_call(
                sub,
                "POST",
                &format!("/backoffice/v1/service-types/{st}/image-upload-slots"),
                Some(&json!({"content_type": declared, "size_bytes": bytes.len()})),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["method"], "post");
        let instruction = UploadInstruction::Post {
            url: d["url"].as_str().unwrap().to_string(),
            fields: d["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["value"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
        };
        let code = upload(&instruction, bytes);
        assert!((200..300).contains(&code), "unggah {code}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn set_image(&self, sub: &str, st: Uuid, slot: &str) -> Resp {
        self.admin_call(
            sub,
            "PUT",
            &format!("/backoffice/v1/service-types/{st}/image"),
            Some(&json!({ "upload_slot_id": slot })),
        )
        .await
    }

    async fn image_column(&self, st: Uuid) -> Option<Uuid> {
        sqlx::query_scalar!(
            "SELECT image_file_id FROM app.service_type WHERE id = $1",
            st
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Butir katalog HR untuk jenis layanan bernama `name`.
    async fn catalog_item(&self, hr: &str, name: &str) -> Value {
        let r = common::request(
            self.addr,
            "GET",
            "/v1/corporate/catalog",
            &[&self.hr_bearer(hr)],
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["service_name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} tidak ada di katalog"))
    }

    async fn service_name(&self, st: Uuid) -> String {
        sqlx::query_scalar!("SELECT name FROM app.service_type WHERE id = $1", st)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn events(&self, st: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            st.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

// trace: KEPUTUSAN-1471 (gambar paket diunggah Super Admin per jenis layanan, berlaku untuk semua rekanan), ADR-018,
// ADR-009 butir 2 (E-14 satu transaksi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_sets_replaces_and_removes_the_image_hr_sees_it_and_every_change_is_audited() {
    let w = world().await;
    let sa = admin(&w.app, &["super_admin"]).await;
    let st = priced_service(&w.app, Some("mass_mcu")).await;
    let name = w.service_name(st).await;
    let client = insert_client(&w.app, "active").await;
    let hr = insert_hr(&w.app, client).await;
    let image_path = format!("/backoffice/v1/service-types/{st}/image");

    // Belum ada gambar: katalog tanpa image_url, pratinjau 404.
    assert_eq!(w.catalog_item(&hr, &name).await["image_url"], Value::Null);
    assert_eq!(
        w.admin_call(&sa, "GET", &image_path, None).await.status,
        404
    );

    // Pasang PNG bermetadata.
    let slot = w
        .slot_with_upload(&sa, st, "image/png", &png_with_metadata(64, 36))
        .await;
    let r = w.set_image(&sa, st, &slot).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let first: Uuid = r.json()["data"]["image_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(w.image_column(st).await, Some(first));
    let f1 = files::stored_file(&w.app, first).await;
    assert_eq!(f1.bucket, "public_catalog");
    assert_eq!(f1.category, "service_type_image");
    assert_eq!(f1.mime_type, "image/png");
    assert!(f1.deleted_at.is_none());

    // Pratinjau Back Office: isi hasil kode ulang tanpa metadata, header aman.
    let (status, headers, bytes) =
        request_raw(w.addr, "GET", &image_path, &[&w.admin_bearer(&sa)]).await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "content-type"), Some("image/png"));
    assert_eq!(header(&headers, "x-content-type-options"), Some("nosniff"));
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    assert_eq!(
        header(&headers, "content-security-policy"),
        Some("default-src 'none'; sandbox")
    );
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    assert!(
        !contains(&bytes, METADATA_MARKER),
        "metadata tidak terbuang"
    );

    // HR perusahaan Aktif melihat path gambar di butir katalog dan dapat membacanya.
    let item = w.catalog_item(&hr, &name).await;
    let url = format!("/v1/corporate/service-type-images/{first}");
    assert_eq!(item["image_url"], url.as_str());
    let (status, headers, bytes) = request_raw(w.addr, "GET", &url, &[&w.hr_bearer(&hr)]).await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "content-type"), Some("image/png"));
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));

    // Ganti dengan JPG: gambar lama dihapus lunak dan tidak lagi disajikan.
    let slot = w
        .slot_with_upload(&sa, st, "image/jpeg", &jpeg(48, 27))
        .await;
    let r = w.set_image(&sa, st, &slot).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let second: Uuid = r.json()["data"]["image_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_ne!(first, second);
    assert!(files::stored_file(&w.app, first).await.deleted_at.is_some());
    let old = common::request(w.addr, "GET", &url, &[&w.hr_bearer(&hr)]).await;
    assert_eq!(old.status, 404);
    assert_eq!(old.json()["metadata"]["rc"], "3001");
    let url2 = format!("/v1/corporate/service-type-images/{second}");
    assert_eq!(w.catalog_item(&hr, &name).await["image_url"], url2.as_str());
    let (status, headers, bytes) = request_raw(w.addr, "GET", &url2, &[&w.hr_bearer(&hr)]).await;
    assert_eq!(status, 200);
    assert_eq!(header(&headers, "content-type"), Some("image/jpeg"));
    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));

    // Lepas: katalog kembali tanpa gambar; melepas lagi = 200 tanpa event baru.
    let r = w.admin_call(&sa, "DELETE", &image_path, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["image_id"], Value::Null);
    assert_eq!(w.image_column(st).await, None);
    assert!(
        files::stored_file(&w.app, second)
            .await
            .deleted_at
            .is_some()
    );
    assert_eq!(w.catalog_item(&hr, &name).await["image_url"], Value::Null);
    assert_eq!(
        common::request(w.addr, "GET", &url2, &[&w.hr_bearer(&hr)])
            .await
            .status,
        404
    );
    assert_eq!(
        w.admin_call(&sa, "DELETE", &image_path, None).await.status,
        200
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/service-types/{service_type_id}/image-upload-slots",
    );
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/service-types/{service_type_id}/image",
    );
    common::assert_sukses(
        "DELETE",
        "/backoffice/v1/service-types/{service_type_id}/image",
    );
    // GET gambar menjawab bita gambar (bukan amplop); jalur sukses dicek lewat `request_raw` di atas.

    // E-14: pasang (tanpa nilai lama), ganti (lama -> baru), lepas (lama -> kosong); tanpa kunci objek.
    let events = w.events(st).await;
    let summary: Vec<(String, Value, Value)> = events
        .iter()
        .map(|e| {
            (
                e["action_name"].as_str().unwrap().to_string(),
                e["before_values"]["image_file_id"].clone(),
                e["after_values"]["image_file_id"].clone(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                "service_type_image_set".to_string(),
                Value::Null,
                json!(first.hyphenated().to_string())
            ),
            (
                "service_type_image_set".to_string(),
                json!(first.hyphenated().to_string()),
                json!(second.hyphenated().to_string())
            ),
            (
                "service_type_image_removed".to_string(),
                json!(second.hyphenated().to_string()),
                Value::Null
            ),
        ]
    );
    for e in &events {
        audit_support::assert_event_complete(e, "e_14");
        assert_eq!(e["object_type"], "service_type");
        assert_eq!(e["actor_roles"], json!(["super_admin"]));
        assert!(
            !e.to_string().contains(&f1.object_key),
            "kunci objek tidak masuk audit"
        );
    }
}

// trace: KEPUTUSAN-577/578 (master hanya Super Admin), ADR-018 (jenis, ukuran, isi, pemilik slot), KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn image_writes_are_super_admin_only_and_bad_files_or_slots_change_nothing() {
    let w = world().await;
    let sa = admin(&w.app, &["super_admin"]).await;
    let other_sa = admin(&w.app, &["super_admin"]).await;
    let st = priced_service(&w.app, Some("mass_lab")).await;
    let slots = format!("/backoffice/v1/service-types/{st}/image-upload-slots");
    let image_path = format!("/backoffice/v1/service-types/{st}/image");

    // Sub-peran lain (termasuk Keuangan yang mengatur PPN di layar yang sama) ditolak 403; tanpa token 401; token realm
    // lain 401. Tidak ada efek.
    let finance = admin(&w.app, &["finance"]).await;
    let verifier = admin(&w.app, &["verifier"]).await;
    let good = png(32, 18);
    let slot = w.slot_with_upload(&sa, st, "image/png", &good).await;
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    for (m, p, b) in [
        (
            "POST",
            slots.clone(),
            Some(json!({"content_type": "image/png", "size_bytes": 10})),
        ),
        (
            "PUT",
            image_path.clone(),
            Some(json!({"upload_slot_id": slot})),
        ),
        ("DELETE", image_path.clone(), None),
    ] {
        for sub in [&finance, &verifier] {
            let r = w.admin_call(sub, m, &p, b.as_ref()).await;
            assert_eq!(r.status, 403, "{m} {p}: {}", r.body);
        }
        let r = match &b {
            Some(v) => common::request_json(w.addr, m, &p, &[], v).await,
            None => common::request(w.addr, m, &p, &[]).await,
        };
        assert_eq!(r.status, 401, "{m} {p}");
        let r = match &b {
            Some(v) => common::request_json(w.addr, m, &p, &[&pasien], v).await,
            None => common::request(w.addr, m, &p, &[&pasien]).await,
        };
        assert_eq!(r.status, 401, "{m} {p}");
    }
    common::assert_gagal(
        "POST",
        "/backoffice/v1/service-types/{service_type_id}/image-upload-slots",
    );
    common::assert_gagal(
        "PUT",
        "/backoffice/v1/service-types/{service_type_id}/image",
    );
    common::assert_gagal(
        "DELETE",
        "/backoffice/v1/service-types/{service_type_id}/image",
    );
    assert_eq!(w.image_column(st).await, None);
    assert!(w.events(st).await.is_empty());

    // Jenis/ukuran yang dinyatakan: ditolak sebelum slot terbit.
    let r = w
        .admin_call(
            &sa,
            "POST",
            &slots,
            Some(&json!({"content_type": "image/gif", "size_bytes": 10})),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let r = w
        .admin_call(
            &sa,
            "POST",
            &slots,
            Some(&json!({"content_type": "application/pdf", "size_bytes": 10})),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let r = w
        .admin_call(
            &sa,
            "POST",
            &slots,
            Some(&json!({"content_type": "image/png", "size_bytes": 5_242_881})),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
    // Jenis layanan tidak ada atau bukan UUID: 404.
    let missing = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e77);
    for p in [
        format!("/backoffice/v1/service-types/{missing}/image-upload-slots"),
        "/backoffice/v1/service-types/bukan-uuid/image-upload-slots".to_string(),
    ] {
        let r = w
            .admin_call(
                &sa,
                "POST",
                &p,
                Some(&json!({"content_type": "image/png", "size_bytes": 10})),
            )
            .await;
        assert_eq!(r.status, 404, "{p}: {}", r.body);
    }
    // Slot milik Super Admin lain = 404 (KU-03), slot bukan UUID = 404; slot tetap dapat dipakai pemiliknya.
    let r = w.set_image(&other_sa, st, &slot).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w.set_image(&sa, st, "x").await;
    assert_eq!(r.status, 404, "{}", r.body);
    // Isi palsu (teks dinyatakan PNG) = 415, tanpa perubahan.
    let fake = w
        .slot_with_upload(&sa, st, "image/png", b"bukan gambar, hanya teks sintetis")
        .await;
    let r = w.set_image(&sa, st, &fake).await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(w.image_column(st).await, None);
    // Pemilik slot berhasil memasang; slot sekali pakai.
    let r = w.set_image(&sa, st, &slot).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.set_image(&sa, st, &slot).await;
    assert_eq!(r.status, 404, "slot sekali pakai: {}", r.body);
    // Badan dengan field tak dikenal = 422.
    let r = w
        .admin_call(
            &sa,
            "PUT",
            &image_path,
            Some(&json!({"upload_slot_id": slot, "x": 1})),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Pratinjau dibaca admin bersub-peran apa pun (master hanya baca); jenis terhapus = 404 untuk semua jalur.
    let (status, _, _) =
        request_raw(w.addr, "GET", &image_path, &[&w.admin_bearer(&finance)]).await;
    assert_eq!(status, 200);
    let fresh = w.slot_with_upload(&sa, st, "image/png", &good).await;
    sqlx::query!(
        "UPDATE app.service_type SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        st
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        w.admin_call(&sa, "GET", &image_path, None).await.status,
        404
    );
    assert_eq!(w.set_image(&sa, st, &fresh).await.status, 404);
    assert_eq!(
        w.admin_call(&sa, "DELETE", &image_path, None).await.status,
        404
    );
    common::assert_gagal(
        "GET",
        "/backoffice/v1/service-types/{service_type_id}/image",
    );
}

// trace: KEPUTUSAN-1471 (gambar hanya untuk kartu katalog korporat), US-1905 AC4 (perusahaan tidak Aktif ditolak),
// ADR-027 butir 5 (bucket privat, disajikan backend hanya bila dipakai)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_reads_only_current_images_of_live_corporate_packages() {
    let w = world().await;
    let sa = admin(&w.app, &["super_admin"]).await;
    let package = priced_service(&w.app, Some("mass_vaccination")).await;
    let plain = priced_service(&w.app, None).await;
    let mut ids = Vec::new();
    for st in [package, plain] {
        let slot = w.slot_with_upload(&sa, st, "image/png", &png(20, 20)).await;
        let r = w.set_image(&sa, st, &slot).await;
        assert_eq!(r.status, 200, "{}", r.body);
        ids.push(r.json()["data"]["image_id"].as_str().unwrap().to_string());
    }
    let url = |id: &str| format!("/v1/corporate/service-type-images/{id}");
    let active = insert_client(&w.app, "active").await;
    let hr = insert_hr(&w.app, active).await;
    let hr_b = w.hr_bearer(&hr);
    assert_eq!(
        common::request(w.addr, "GET", &url(&ids[0]), &[&hr_b])
            .await
            .status,
        200
    );
    // Jenis bukan paket korporat: gambar ada (Back Office dapat melihat) tetapi tidak untuk HR.
    let r = common::request(w.addr, "GET", &url(&ids[1]), &[&hr_b]).await;
    assert_eq!(r.status, 404);
    assert_eq!(r.json()["metadata"]["rc"], "3001");
    let (status, _, _) = request_raw(
        w.addr,
        "GET",
        &format!("/backoffice/v1/service-types/{plain}/image"),
        &[&w.admin_bearer(&sa)],
    )
    .await;
    assert_eq!(status, 200);
    // ID tebakan dan bukan UUID: 404 yang sama.
    let guess = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e78).to_string();
    for p in [url(&guess), url("bukan-uuid")] {
        let r = common::request(w.addr, "GET", &p, &[&hr_b]).await;
        assert_eq!(r.status, 404, "{p}");
    }
    common::assert_gagal("GET", "/v1/corporate/service-type-images/{image_id}");
    // Perusahaan tidak Aktif: 403 (Menunggu verifikasi, Ditolak) atau 401 (Nonaktif); realm lain dan tanpa token 401.
    for (status, expected) in [
        ("pending_verification", 403),
        ("rejected", 403),
        ("inactive", 401),
    ] {
        let c = insert_client(&w.app, status).await;
        let h = insert_hr(&w.app, c).await;
        let r = common::request(w.addr, "GET", &url(&ids[0]), &[&w.hr_bearer(&h)]).await;
        assert_eq!(r.status, expected, "{status}: {}", r.body);
        assert!(
            !r.headers
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.starts_with("image/"))
        );
    }
    let r = common::request(w.addr, "GET", &url(&ids[0]), &[&w.admin_bearer(&sa)]).await;
    assert_eq!(r.status, 401);
    assert_eq!(
        common::request(w.addr, "GET", &url(&ids[0]), &[])
            .await
            .status,
        401
    );
    // Jenis paket dihapus lunak: gambarnya tidak lagi disajikan ke HR.
    sqlx::query!(
        "UPDATE app.service_type SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        package
    )
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        common::request(w.addr, "GET", &url(&ids[0]), &[&hr_b])
            .await
            .status,
        404
    );
}

// trace: ADR-003, ADR-008 (rujukan gambar: berkas yang sama tidak dapat dipakai dua jenis layanan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_stored_file_cannot_back_two_service_types() {
    let w = world().await;
    let sa = admin(&w.app, &["super_admin"]).await;
    let a = priced_service(&w.app, Some("mass_mcu")).await;
    let b = priced_service(&w.app, Some("mass_mcu")).await;
    let slot = w.slot_with_upload(&sa, a, "image/png", &png(16, 9)).await;
    assert_eq!(w.set_image(&sa, a, &slot).await.status, 200);
    let file = w.image_column(a).await;
    let r = sqlx::query!(
        "UPDATE app.service_type SET image_file_id = $2 WHERE id = $1",
        b,
        file
    )
    .execute(&w.app)
    .await;
    let e = r.expect_err("berkas yang sama untuk dua jenis layanan harus ditolak");
    assert_eq!(
        e.as_database_error().and_then(|d| d.constraint()),
        Some("uqp_service_type_image_file_id")
    );
}
