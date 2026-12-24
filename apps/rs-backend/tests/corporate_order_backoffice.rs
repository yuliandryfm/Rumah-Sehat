//! Layar penjadwalan pesanan korporat di backoffice (US-1911 AC1, TD-738) dengan penanda klinik tanpa integrasi aktif
//! (TD-740(f)): `GET /backoffice/v1/corporate-orders` dan `GET /backoffice/v1/corporate-orders/{corporate_order_id}`.
//! Router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//!
//! Positif: Layanan Pelanggan melihat pesanan beberapa perusahaan dengan nama perusahaan, paket, klinik, dan status
//! integrasi klinik; hanya integrasi Aktif yang terkonfigurasi (URL webhook + klien integrasi aktif) yang
//! `forwarded_automatically = true` (Aktif tanpa konfigurasi dan terkonfigurasi tanpa status Aktif = `false`); saringan status; detail dengan zona
//! waktu klinik dan linimasa.
//!
//! Negatif: Keuangan dan Super Admin `403`, token HR (realm korporat) `401`, status/cursor/limit tidak sah `422`, pesanan
//! tidak ada atau ID rusak `404`, respons tanpa harga/invoice/peserta. Baris test diisolasi: daftar lintas perusahaan
//! hanya diperiksa untuk pesanan buatan test ini.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;

use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use files::random_hex;
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const LIST: &str = "/backoffice/v1/corporate-orders";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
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
    World { addr, keys, app }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

impl World {
    async fn get(&self, realm: &str, sub: &str, path: &str) -> Resp {
        let t = match realm {
            "admin" => token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub),
            _ => token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub),
        };
        common::request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {t}")],
        )
        .await
    }

    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-bo-pesanan-{}", id.simple());
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
            id,
            sub,
            format!("{sub}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query!(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
                new_id(),
                id,
                *r,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        sub
    }

    async fn company(&self) -> Company {
        let client = new_id();
        let legal_name = format!("PT Antrean Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Antrean No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-bo-pesanan-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
            hr_account,
            hr,
            format!("{hr}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            hr_account,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Company {
            client,
            hr_account,
            hr,
            legal_name,
        }
    }

    /// Pesanan Menunggu pembayaran di klinik baru berstatus integrasi `integration` (zona `time_zone`), lokasi on-site.
    async fn order(&self, c: &Company, integration: &str, time_zone: &str) -> (Uuid, String, Uuid) {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        let partner_name = format!("Klinik Antrean {}", random_hex(4));
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh Raya No. 10', 'Bali', 'Denpasar', $3, \
                     'own_system', 'active', $4, now())",
            partner,
            partner_name,
            time_zone,
            integration,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
            st,
            format!("mcu_{}", random_hex(4)),
            format!("Paket MCU Antrean {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
            offer,
            partner,
            st,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, onsite_address, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'onsite', 'Jl. Kantor Sintetis No. 5, Denpasar', 12)",
            order,
            c.hr_account,
            c.client,
            offer,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
            new_id(),
            order,
            c.hr_account,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
            order,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        (order, partner_name, partner)
    }

    /// Memberi pesanan `order` nomor `PK-<tanggal WIB hari ini>-<6 karakter acak>` (pola jalur konfirmasi,
    /// KEPUTUSAN-1930; CHECK tanggal = tanggal WIB `created_at`). Mengembalikan nomornya.
    async fn number(&self, order: Uuid, client: Uuid) -> String {
        const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
        let mut b = [0u8; 6];
        crypto::fill_random(&mut b).unwrap();
        let suffix: String = b
            .iter()
            .map(|x| char::from(ALPHABET[usize::from(*x) % 32]))
            .collect();
        sqlx::query_scalar::<_, String>(
            "INSERT INTO app.corporate_order_number (id, corporate_order_id, corporate_client_id, order_number) \
             VALUES ($1, $2, $3, 'PK-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $4) \
             RETURNING order_number",
        )
        .bind(new_id())
        .bind(order)
        .bind(client)
        .bind(suffix)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Konfigurasi keluar klinik: klien integrasi aktif dan URL webhook aktif (rahasia tiruan; pola
    /// `corporate_order_schedule.rs`).
    async fn integrate(&self, partner: Uuid) {
        let (client, key) = (new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
            key,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                                 secret_rotated_at, status) \
             VALUES ($1, $2, $3, $4, $5, now(), 'active')",
            client,
            partner,
            format!("uji-jadwal-{}", client.simple()),
            [vec![1u8], vec![0u8; 60]].concat(),
            key,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) \
             VALUES ($1, $2, 'webhook', 'https://klinik.example.com/webhook', true)",
            new_id(),
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Semua pesanan di daftar (mengikuti cursor) untuk saringan `query`, hanya yang ID-nya di `ids`.
    async fn find(&self, sub: &str, query: &str, ids: &[Uuid]) -> Vec<Value> {
        let wanted: Vec<String> = ids.iter().map(|i| i.hyphenated().to_string()).collect();
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..200 {
            let path = match &cursor {
                None => format!("{LIST}?limit=100{query}"),
                Some(c) => format!("{LIST}?limit=100{query}&cursor={c}"),
            };
            let r = self.get("admin", sub, &path).await;
            assert_eq!(r.status, 200, "{}", r.body);
            assert_eq!(r.header("cache-control"), Some("no-store"));
            let v = r.json();
            for item in v["data"]["items"].as_array().unwrap() {
                if wanted.contains(&item["corporate_order_id"].as_str().unwrap().to_string()) {
                    found.push(item.clone());
                }
            }
            if found.len() == wanted.len() || v["data"]["has_more"] != Value::Bool(true) {
                break;
            }
            cursor = v["data"]["next_cursor"].as_str().map(str::to_owned);
        }
        found
    }
}

// trace: TD-740(f) (penanda klinik tanpa integrasi aktif), US-1911 AC1 (layar penjadwalan, Layanan Pelanggan)
#[tokio::test]
async fn customer_service_sees_orders_with_the_clinic_integration_notice() {
    let w = world().await;
    let cs = w.admin(&["customer_service"]).await;
    let (a, b) = (w.company().await, w.company().await);
    let (active, active_partner, p) = w.order(&a, "active", "Asia/Jakarta").await;
    w.integrate(p).await;
    // Status Aktif tetapi tanpa URL webhook/klien integrasi aktif: enqueue US-1917 menjawab NotConfigured.
    let (unconfigured, _, _) = w.order(&a, "active", "Asia/Jakarta").await;
    // Terkonfigurasi tetapi status integrasi belum Aktif.
    let (not_started, _, p) = w.order(&a, "not_started", "Asia/Makassar").await;
    w.integrate(p).await;
    let (disrupted, _, _) = w.order(&b, "disrupted", "Asia/Jayapura").await;

    let items = w
        .find(&cs, "", &[active, unconfigured, not_started, disrupted])
        .await;
    assert_eq!(items.len(), 4, "pesanan dua perusahaan tampil");
    common::assert_sukses("GET", "/backoffice/v1/corporate-orders");
    let by_id = |id: Uuid| {
        items
            .iter()
            .find(|i| i["corporate_order_id"] == id.hyphenated().to_string())
            .unwrap()
            .clone()
    };
    let x = by_id(active);
    assert_eq!(x["company_legal_name"], a.legal_name.as_str());
    assert_eq!(x["corporate_client_id"], a.client.hyphenated().to_string());
    assert_eq!(x["partner_name"], active_partner.as_str());
    assert_eq!(x["status"], "awaiting_payment");
    assert_eq!(x["location_kind"], "onsite");
    assert_eq!(x["participant_count"], 12);
    assert_eq!(x["partner_integration"]["status"], "active");
    assert_eq!(x["partner_integration"]["outbound_configured"], true);
    assert_eq!(x["partner_integration"]["forwarded_automatically"], true);
    assert!(x["schedule_starts_at"].is_null());
    for (id, status, configured) in [
        (unconfigured, "active", false),
        (not_started, "not_started", true),
        (disrupted, "disrupted", false),
    ] {
        let x = by_id(id);
        assert_eq!(x["partner_integration"]["status"], status);
        assert_eq!(x["partner_integration"]["outbound_configured"], configured);
        assert_eq!(
            x["partner_integration"]["forwarded_automatically"], false,
            "{status}: tidak diteruskan otomatis"
        );
    }
    assert_eq!(
        by_id(disrupted)["company_legal_name"],
        b.legal_name.as_str()
    );
    // Tanpa harga, invoice, dan data peserta.
    for key in ["price", "invoice", "participant_selection", "total_idr"] {
        assert!(x.get(key).is_none(), "{key}");
    }

    // Saringan status: pesanan Menunggu pembayaran tidak ada di antrean menunggu jadwal.
    let ids = [active, unconfigured, not_started, disrupted];
    assert_eq!(w.find(&cs, "&status=awaiting_payment", &ids).await.len(), 4);
    assert!(
        w.find(&cs, "&status=paid_awaiting_schedule", &ids)
            .await
            .is_empty()
    );
}

// trace: TD-850 (cari pesanan korporat di Back Office menurut nomor; padanan TD-910 sisi HR), US-1911 AC1
#[tokio::test]
async fn customer_service_finds_orders_across_companies_by_number() {
    let w = world().await;
    let cs = w.admin(&["customer_service"]).await;
    let (a, b) = (w.company().await, w.company().await);
    let (oa, _, _) = w.order(&a, "not_started", "Asia/Jakarta").await;
    let (ob, _, _) = w.order(&b, "not_started", "Asia/Jakarta").await;
    let (unnumbered, _, _) = w.order(&a, "not_started", "Asia/Jakarta").await;
    let na = w.number(oa, a.client).await;
    let nb = w.number(ob, b.client).await;

    let ids = |r: &Resp| -> Vec<String> {
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["corporate_order_id"].as_str().unwrap().to_string())
            .collect()
    };
    // Nomor penuh menemukan tepat satu pesanan (perusahaan mana pun), dan nomornya ikut di responsnya.
    for (n, order) in [(&na, oa), (&nb, ob)] {
        let r = w.get("admin", &cs, &format!("{LIST}?q={n}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(ids(&r), [order.hyphenated().to_string()], "{}", r.body);
        assert_eq!(r.json()["data"]["items"][0]["order_number"], n.as_str());
    }
    // Akhiran huruf kecil dengan spasi di tepi, digabung dengan saringan status.
    let tail = nb[10..].to_ascii_lowercase();
    let r = w
        .get(
            "admin",
            &cs,
            &format!("{LIST}?q=%20{tail}%20&status=awaiting_payment"),
        )
        .await;
    assert_eq!(ids(&r), [ob.hyphenated().to_string()], "{}", r.body);
    // Saringan status lain: pesanan itu tidak ada (nomor tidak melonggarkan saringan).
    let r = w
        .get("admin", &cs, &format!("{LIST}?q={nb}&status=scheduled"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(ids(&r).is_empty());
    // Awalan bersama (tanggal hari ini) dengan halaman 1 item: kursor mempertahankan saringan; pesanan tanpa nomor
    // tidak pernah ikut.
    let prefix = &na[..9];
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..500 {
        let path = match &cursor {
            None => format!("{LIST}?q={prefix}&limit=100"),
            Some(c) => format!("{LIST}?q={prefix}&limit=100&cursor={c}"),
        };
        let r = w.get("admin", &cs, &path).await;
        assert_eq!(r.status, 200, "{}", r.body);
        seen.extend(ids(&r));
        if r.json()["data"]["has_more"] != Value::Bool(true) {
            break;
        }
        cursor = r.json()["data"]["next_cursor"].as_str().map(str::to_owned);
    }
    assert!(seen.contains(&oa.hyphenated().to_string()));
    assert!(seen.contains(&ob.hyphenated().to_string()));
    assert!(!seen.contains(&unnumbered.hyphenated().to_string()));
    // Nomor yang tidak ada = 200 kosong.
    let r = w
        .get("admin", &cs, &format!("{LIST}?q=PK-000000-000000"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(ids(&r).is_empty());
    // Kosong (hanya spasi) = tanpa saringan.
    let r = w.get("admin", &cs, &format!("{LIST}?q=%20%20")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Negatif isian: karakter pola, karakter di luar nomor, dan lebih dari 16 karakter = 422 1001 tanpa data.
    for bad in ["PK%25", "PK_1", "PK%2026", "PK-261220-7K3QXPX", "%C3%847K3"] {
        let r = w.get("admin", &cs, &format!("{LIST}?q={bad}")).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{bad}");
        assert!(!r.body.contains(&na), "{bad}");
    }
    // Peran lain tetap ditolak walau membawa `q`.
    let fin = w.admin(&["finance"]).await;
    let r = w.get("admin", &fin, &format!("{LIST}?q={na}")).await;
    assert_eq!(r.status, 403, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/corporate-orders");
    common::assert_gagal("GET", "/backoffice/v1/corporate-orders");
}

// trace: TD-740(f), US-1911 AC1 (detail dengan zona waktu klinik untuk isian jadwal, AB-40)
#[tokio::test]
async fn the_detail_shows_the_notice_time_zone_and_timeline() {
    let w = world().await;
    let cs = w.admin(&["customer_service"]).await;
    let c = w.company().await;
    let (order, partner_name, _) = w.order(&c, "testing", "Asia/Makassar").await;

    let path = format!("{LIST}/{order}");
    let r = w.get("admin", &cs, &path).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-orders/{corporate_order_id}",
    );
    let d = r.json()["data"].clone();
    assert_eq!(
        d["order"]["corporate_order_id"],
        order.hyphenated().to_string()
    );
    assert_eq!(d["order"]["partner_name"], partner_name.as_str());
    assert_eq!(d["order"]["company_legal_name"], c.legal_name.as_str());
    assert_eq!(
        d["order"]["onsite_address"],
        "Jl. Kantor Sintetis No. 5, Denpasar"
    );
    assert_eq!(d["order"]["partner_integration"]["status"], "testing");
    assert_eq!(
        d["order"]["partner_integration"]["forwarded_automatically"],
        false
    );
    assert_eq!(d["partner_time_zone"], "Asia/Makassar");
    assert!(d["schedule"].is_null());
    let history = d["status_history"].as_array().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["status"], "awaiting_payment");
    assert!(d.get("price").is_none() && d.get("invoice").is_none());

    // Tidak ada atau ID rusak: 404 yang sama.
    for p in [format!("{LIST}/{}", new_id()), format!("{LIST}/bukan-uuid")] {
        let r = w.get("admin", &cs, &p).await;
        assert_eq!(r.status, 404, "{p}");
        assert_eq!(rc(&r), "3001", "{p}");
    }
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-orders/{corporate_order_id}",
    );
}

// trace: US-1911 AC1 (hanya Layanan Pelanggan; Super Admin dan Keuangan ditolak), ADR-012 butir 1
#[tokio::test]
async fn other_roles_and_realms_are_rejected_and_bad_parameters_are_422() {
    let w = world().await;
    let c = w.company().await;
    let (order, _, _) = w.order(&c, "not_started", "Asia/Jakarta").await;
    let detail = format!("{LIST}/{order}");
    for roles in [&["finance"][..], &["super_admin"][..], &["verifier"][..]] {
        let sub = w.admin(roles).await;
        for p in [LIST, detail.as_str()] {
            let r = w.get("admin", &sub, p).await;
            assert_eq!(r.status, 403, "{roles:?} {p}");
        }
    }
    // HR perusahaan pemilik pesanan memakai token realm korporat: 401.
    for p in [LIST, detail.as_str()] {
        let r = w.get("korporat", &c.hr, p).await;
        assert_eq!(r.status, 401, "{p}");
    }
    let cs = w.admin(&["customer_service"]).await;
    for q in [
        "?status=lunas",
        "?cursor=rusak",
        "?limit=0",
        "?limit=101",
        "?tidak_dikenal=1",
    ] {
        let r = w.get("admin", &cs, &format!("{LIST}{q}")).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{q}");
    }
    common::assert_gagal("GET", "/backoffice/v1/corporate-orders");
}
