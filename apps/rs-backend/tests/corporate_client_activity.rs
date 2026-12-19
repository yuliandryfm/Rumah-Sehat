//! US-1916 AC1 "(setelah pemesanan tersedia) pesanan dan invoice" (TD-643; T1 otorisasi dan isolasi data): panel
//! Daftar perusahaan Verifikator membaca `GET /backoffice/v1/corporate-clients/{corporate_client_id}/orders` dan
//! `.../invoices` lewat proses `api` lengkap (router produksi, resolver akun sungguhan) terhadap PostgreSQL 18 sekali
//! pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Data sintetis saja.
//!
//! Positif: hanya pesanan dan invoice perusahaan yang diminta (perusahaan lain tidak ikut), terbaru dulu, paginasi
//! kursor, status invoice yang dilihat (Terbit lewat jatuh tempo = `overdue`, Dibatalkan tetap tampil), perusahaan tanpa
//! pesanan = daftar kosong; isi tanpa harga, alamat on-site, NPWP, rekening, atau data peserta.
//!
//! Negatif (AC3, ADR-012): Keuangan, Layanan Pelanggan, dan Super Admin `403`; token HR realm `korporat` (termasuk HR
//! perusahaan itu sendiri) dan tanpa token `401`; perusahaan tidak ada, terhapus lunak, atau ID rusak `404` `3001`;
//! cursor/limit/parameter tidak dikenal `422` `1001`.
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

const ORDERS: &str = "/backoffice/v1/corporate-clients/{corporate_client_id}/orders";
const INVOICES: &str = "/backoffice/v1/corporate-clients/{corporate_client_id}/invoices";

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

fn orders_of(client: Uuid) -> String {
    ORDERS.replace("{corporate_client_id}", &client.hyphenated().to_string())
}

fn invoices_of(client: Uuid) -> String {
    INVOICES.replace("{corporate_client_id}", &client.hyphenated().to_string())
}

fn ids(r: &Resp, key: &str) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i[key].as_str().unwrap().to_string())
        .collect()
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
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

    async fn admin(&self, role: &str) -> String {
        let id = new_id();
        let sub = format!("uji-bo-aktivitas-{}", id.simple());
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
        sqlx::query!(
            "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            new_id(),
            id,
            role,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sub
    }

    async fn company(&self) -> Company {
        let client = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Antrean No. 1', '0210000000', 'active', 'self_registered')",
            client,
            format!("PT Aktivitas Sintetis {}", random_hex(4).to_uppercase()),
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-bo-aktivitas-{}", random_hex(8));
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
        }
    }

    /// Pesanan Menunggu pembayaran on-site di klinik baru (pola `corporate_order_backoffice.rs`). Mengembalikan ID.
    async fn order(&self, c: &Company) -> Uuid {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        let (price, margin, rate) = (new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh Raya No. 10', 'Bali', 'Denpasar', $3, \
                     'own_system', 'active', $4, now())",
            partner,
            format!("Klinik Antrean {}", random_hex(4)),
            "Asia/Jakarta",
            "not_started",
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
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture aktivitas')",
            price,
            offer,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, \
                                          delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture aktivitas')",
            margin,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture aktivitas')",
            rate,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, onsite_address, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'onsite', 'Jl. Kantor Sintetis No. 5, Denpasar', 10)",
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
        // Harga terkunci 10 peserta sama dengan nominal invoice fixture (`ck_b2b_invoice_amounts_match_price_lock`),
        // dengan kunci pajak per pihak di transaksi yang sama (pola `corporate_home.rs`).
        let mut tax_tx = self.app.begin().await.unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_price_lock \
                 (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, \
                  service_name, partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, \
                  margin_type, margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
                  billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
                  partner_tax_idr, platform_tax_idr, total_idr) \
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Antrean', 'Klinik Antrean', $7, 100000, $8, 'percent', \
                     1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, \
                     1221000)",
            new_id(),
            c.hr_account,
            order,
            new_id(),
            offer,
            partner,
            price,
            margin,
            rate,
        )
        .execute(&mut *tax_tx)
        .await
        .unwrap();
        common::fixture_tax_lock(&mut tax_tx, order).await;
        tax_tx.commit().await.unwrap();
        order
    }

    /// Invoice Terbit untuk `order` dengan tanggal terbit `issue_offset` hari dari hari ini (WIB), jatuh tempo +14 hari
    /// (pola `corporate_home.rs`). Mengembalikan (ID, nomor).
    async fn invoice(&self, c: &Company, order: Uuid, issue_offset: i32) -> (Uuid, String) {
        let (pool, client, hr) = (&self.app, c.client, c.hr_account);
        let id = new_id();
        let number: String = sqlx::query_scalar!(
            r#"INSERT INTO app.b2b_invoice
                 (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date,
                  payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name,
                  bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr)
               SELECT $1, $2, 'IV-' || to_char(d.day, 'YYMMDD') || '-' || $3, c.id, $4, now(), d.day, 14, d.day + 14,
                      c.legal_name, c.npwp, c.office_address, 'Bank Contoh Beranda', 'PT Ruang Sehat Beranda',
                      '0000054321', 1100000, 'taxable', 1100, 121000, 1221000
               FROM app.corporate_client c,
                    (SELECT ((now() AT TIME ZONE 'Asia/Jakarta')::date + $5::int) AS day) d
               WHERE c.id = $6
               RETURNING invoice_number"#,
            id,
            hr,
            random_hex(3).to_uppercase(),
            order,
            issue_offset,
            client,
        )
        .fetch_one(pool)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                               unit_price_idr, amount_idr) \
             VALUES ($1, $2, $3, 1, 'Paket MCU Beranda', 10, 110000, 1100000)",
            new_id(),
            hr,
            id,
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_status_event \
                 (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'issued', 'corporate_admin', $3, $4)",
            new_id(),
            id,
            hr,
            new_id(),
        )
        .execute(pool)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
             VALUES ($1, 'issued', 1, $2)",
            id,
            client,
        )
        .execute(pool)
        .await
        .unwrap();
        (id, number)
    }

    async fn cancel_invoice(&self, invoice: Uuid) {
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_status_event \
                 (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'issued', 'cancelled', 'other', 'system', $3)",
            new_id(),
            invoice,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.b2b_invoice_state SET status = 'cancelled', version = 2 WHERE b2b_invoice_id = $1",
            invoice,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }
}

// trace: US-1916 AC1 (pesanan dan invoice per perusahaan di panel Daftar perusahaan, tanpa ringkasan/hasil peserta)
#[tokio::test]
async fn verifier_sees_only_the_orders_and_invoices_of_the_requested_company() {
    let w = world().await;
    let verifier = w.admin("verifier").await;
    let (a, b) = (w.company().await, w.company().await);
    let older = w.order(&a).await;
    let middle = w.order(&a).await;
    let newer = w.order(&a).await;
    let other = w.order(&b).await;
    // Terbit 20 hari lalu (jatuh tempo +14 sudah lewat), satu yang dibatalkan, dan terbit hari ini.
    let (overdue, overdue_no) = w.invoice(&a, older, -20).await;
    let (cancelled, _) = w.invoice(&a, middle, -1).await;
    w.cancel_invoice(cancelled).await;
    let (issued, issued_no) = w.invoice(&a, newer, 0).await;
    let (b_invoice, _) = w.invoice(&b, other, 0).await;

    let r = w.get("admin", &verifier, &orders_of(a.client)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/orders",
    );
    assert_eq!(
        ids(&r, "corporate_order_id"),
        [newer, middle, older].map(|i| i.hyphenated().to_string()),
        "hanya pesanan perusahaan A, terbaru dulu"
    );
    let x = r.json()["data"]["items"][0].clone();
    assert_eq!(x["status"], "awaiting_payment");
    assert_eq!(x["location_kind"], "onsite");
    assert_eq!(x["participant_count"], 10);
    assert!(
        x["service_name"]
            .as_str()
            .unwrap()
            .starts_with("Paket MCU Antrean")
    );
    assert!(
        x["partner_name"]
            .as_str()
            .unwrap()
            .starts_with("Klinik Antrean")
    );
    assert!(x["schedule_starts_at"].is_null());
    // Tanpa harga, alamat on-site, data peserta, ringkasan, atau hasil (AC1).
    for key in [
        "onsite_address",
        "price",
        "locked_price",
        "total_idr",
        "participants",
        "participant_selection",
        "result",
        "summary",
    ] {
        assert!(x.get(key).is_none(), "{key}");
    }
    assert!(
        !r.body.contains("Jl. Kantor Sintetis"),
        "alamat on-site tidak tampil"
    );

    let r = w.get("admin", &verifier, &invoices_of(a.client)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/invoices",
    );
    assert_eq!(
        ids(&r, "b2b_invoice_id"),
        [issued, cancelled, overdue].map(|i| i.hyphenated().to_string()),
        "hanya invoice perusahaan A, terbaru dulu; invoice perusahaan B {b_invoice} tidak ikut"
    );
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items[0]["invoice_number"], issued_no.as_str());
    assert_eq!(items[0]["status"], "issued");
    assert_eq!(items[0]["total_idr"], 1_221_000);
    assert_eq!(
        items[0]["corporate_order_id"],
        newer.hyphenated().to_string()
    );
    assert_eq!(items[1]["status"], "cancelled");
    assert_eq!(items[2]["invoice_number"], overdue_no.as_str());
    assert_eq!(items[2]["status"], "overdue", "Terbit lewat jatuh tempo");
    for key in [
        "bank_name",
        "bank_account_number",
        "company_npwp",
        "company_office_address",
        "lines",
    ] {
        assert!(items[0].get(key).is_none(), "{key}");
    }
    assert!(!r.body.contains("0000054321"), "rekening tidak tampil");

    // Paginasi kursor: satu per halaman sampai habis, urutan sama.
    for (base, want) in [
        (orders_of(a.client), vec![newer, middle, older]),
        (invoices_of(a.client), vec![issued, cancelled, overdue]),
    ] {
        let key = if base.ends_with("/orders") {
            "corporate_order_id"
        } else {
            "b2b_invoice_id"
        };
        let mut got = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..5 {
            let path = match &cursor {
                None => format!("{base}?limit=1"),
                Some(c) => format!("{base}?limit=1&cursor={c}"),
            };
            let r = w.get("admin", &verifier, &path).await;
            assert_eq!(r.status, 200, "{path}: {}", r.body);
            got.extend(ids(&r, key));
            let d = r.json()["data"].clone();
            if d["has_more"] != Value::Bool(true) {
                assert!(d["next_cursor"].is_null());
                break;
            }
            cursor = d["next_cursor"].as_str().map(str::to_owned);
        }
        assert_eq!(
            got,
            want.iter()
                .map(|i| i.hyphenated().to_string())
                .collect::<Vec<_>>(),
            "{base}"
        );
    }

    // Perusahaan B hanya melihat miliknya sendiri.
    let r = w.get("admin", &verifier, &orders_of(b.client)).await;
    assert_eq!(
        ids(&r, "corporate_order_id"),
        [other.hyphenated().to_string()]
    );
    let r = w.get("admin", &verifier, &invoices_of(b.client)).await;
    assert_eq!(
        ids(&r, "b2b_invoice_id"),
        [b_invoice.hyphenated().to_string()]
    );
}

// trace: US-1916 AC1 (perusahaan tanpa pesanan: daftar kosong, bukan galat)
#[tokio::test]
async fn a_company_without_orders_has_empty_lists() {
    let w = world().await;
    let verifier = w.admin("verifier").await;
    let c = w.company().await;
    for path in [orders_of(c.client), invoices_of(c.client)] {
        let r = w.get("admin", &verifier, &path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        let d = r.json()["data"].clone();
        assert_eq!(d["items"], Value::Array(Vec::new()), "{path}");
        assert_eq!(d["has_more"], false, "{path}");
    }
}

// trace: US-1916 AC3 (sub-peran tanpa hak 403), ADR-012 butir 1, ADR-003 (perusahaan terhapus tidak tampil)
#[tokio::test]
async fn other_roles_realms_unknown_companies_and_bad_parameters_are_rejected() {
    let w = world().await;
    let c = w.company().await;
    let order = w.order(&c).await;
    w.invoice(&c, order, 0).await;
    let paths = [orders_of(c.client), invoices_of(c.client)];

    for role in ["finance", "customer_service", "super_admin", "content"] {
        let sub = w.admin(role).await;
        for p in &paths {
            let r = w.get("admin", &sub, p).await;
            assert_eq!(r.status, 403, "{role} {p}");
            assert!(!r.body.contains("IV-"), "{role} {p}: tanpa isi");
        }
    }
    // HR perusahaan itu sendiri dengan token realm korporat dan permintaan tanpa token: 401.
    for p in &paths {
        let r = w.get("korporat", &c.hr, p).await;
        assert_eq!(r.status, 401, "HR {p}");
        let r = common::request(w.addr, "GET", p, &[]).await;
        assert_eq!(r.status, 401, "tanpa token {p}");
    }

    let verifier = w.admin("verifier").await;
    let deleted = w.company().await;
    let deleted_order = w.order(&deleted).await;
    w.invoice(&deleted, deleted_order, 0).await;
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        deleted.client,
    )
    .execute(&w.app)
    .await
    .unwrap();
    for target in [
        new_id().hyphenated().to_string(),
        deleted.client.hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        for tpl in [ORDERS, INVOICES] {
            let p = tpl.replace("{corporate_client_id}", &target);
            let r = w.get("admin", &verifier, &p).await;
            assert_eq!(r.status, 404, "{p}: {}", r.body);
            assert_eq!(rc(&r), "3001", "{p}");
            assert_eq!(r.header("cache-control"), Some("no-store"));
        }
    }
    // Penanda literal untuk pemindai cakupan amplop (ADR-034 butir 1): kedua endpoint terbukti di jalur gagal di atas.
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/orders",
    );
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/invoices",
    );

    for q in ["?cursor=rusak", "?limit=0", "?limit=101", "?status=issued"] {
        for p in &paths {
            let r = w.get("admin", &verifier, &format!("{p}{q}")).await;
            assert_eq!(r.status, 422, "{p}{q}: {}", r.body);
            assert_eq!(rc(&r), "1001", "{p}{q}");
        }
    }
}
