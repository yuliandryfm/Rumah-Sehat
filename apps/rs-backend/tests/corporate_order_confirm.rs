//! CR-047 Paket 3 "Ringkasan + konfirmasi + harga terkunci" (T1: harga ADR-015, isolasi tenant ADR-027/ADR-028,
//! audit ADR-009, migrasi ADR-008): `POST /v1/corporate/order-quotes` dan `POST /v1/corporate/orders` lewat proses
//! `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data dan tarif
//! sintetis (bukan tarif PPN sungguhan; tarif diisi Keuangan, KEPUTUSAN-673).
//!
//! Tarif PPN satu deret untuk seluruh platform (KEPUTUSAN-683) dan proses `api` membaca deret yang sudah di-commit,
//! sehingga test di berkas ini meng-commit tarif yang berlaku sekarang. Aturan urutan (TD-380): (1) setiap test di
//! berkas ini memegang [`RATES`] selama bekerja, sehingga tarif yang dibaca konfirmasi adalah tarif yang dipasang test
//! itu sendiri; (2) pemegang pertama menjalankan skenario "tarif belum diatur" (`3122`) sebelum tarif apa pun di-commit;
//! (3) berkas test lain tidak meng-commit tarif yang berlaku sekarang (`catalog_tax_rate.rs` memakai waktu jauh di masa
//! depan, `catalog_corporate_quote.rs` selalu ROLLBACK), dan biner test dijalankan berurutan oleh cargo menurut nama.
//! Akibat FK harga terkunci ke `tax_rate`, `catalog_corporate_quote.rs` (mengosongkan deret di transaksinya) harus
//! berjalan sebelum berkas ini di database yang sama; urutan nama cargo menjamin itu (`catalog_*` < `corporate_*`).
//! Hal yang sama berlaku untuk deret margin default `default_margin` (KEPUTUSAN-1310): harga
//! terkunci ber-FK ke baris default, dan `catalog_corporate_quote.rs` mengosongkan deret itu di transaksinya; tidak
//! ada test yang meng-commit baris default (deret bersama berisi nilai awal migrasi 500 bp).
//!
//! Negatif yang dicakup: tarif belum diatur `3122`, peserta melebihi maksimal `3121`, layanan belum ditandai PPN
//! tersembunyi `404` `3001`, on-site tidak tersedia `422`, harga berubah atau tarif berubah antara ringkasan dan
//! konfirmasi `3123` tanpa pesanan, versi ringkasan rekaan `3123`, konfirmasi ganda berurutan dan bersamaan hanya satu
//! pesanan (KU-05), `quote_id` dipakai ulang dengan isian berbeda atau oleh perusahaan lain `3006`, pesanan perusahaan
//! lain `404` `3001`, field tidak dikenal `422`, tanpa token/realm lain `401`, perusahaan belum Aktif `403`.
//!
//! CR-047 Paket 5a (US-1906 AC2, US-1909 AC2): konfirmasi menerbitkan tepat satu invoice B2B di transaksi yang sama
//! dan satu email `InvoiceIssued` (TD-421 butir 4); nominal invoice sama dengan harga terkunci; replay dan konfirmasi
//! bersamaan tidak menerbitkan invoice atau email kedua; invoice perusahaan lain tidak terlihat; penagihan tidak aktif
//! (rekening kosong) menolak konfirmasi dan pembatalan `409` `3124` tanpa efek; pembatalan + invoice pengganti oleh
//! Keuangan saja (sub-peran lain `403`, HR `401`) menjaga invoice lama tetap identik, dan pembatalan bersamaan hanya
//! menghasilkan satu pengganti. Rekening uji `TEST_ACCOUNT` adalah nomor dummy, bukan rekening sungguhan.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{BankAccount, CorporateBilling};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::sync::{Mutex, MutexGuard};

const QUOTES: &str = "/v1/corporate/order-quotes";
const ORDERS: &str = "/v1/corporate/orders";
const INVOICES: &str = "/backoffice/v1/corporate-invoices";
/// Rekening dummy test (bukan rekening sungguhan; KEPUTUSAN-1324).
const TEST_ACCOUNT: &str = "0000012345";

/// Penjaga deret tarif bersama (lihat dokumentasi berkas). `true` = skenario tanpa tarif sudah dijalankan.
static RATES: Mutex<bool> = Mutex::const_new(false);

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(12)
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

/// Satu perusahaan dengan HR aktif.
struct Company {
    client: Uuid,
    hr: String,
}

/// Paket siap dipesan: pilihan layanan, rekanan, jenis layanan, dan nama yang terlihat HR.
struct Package {
    offer: Uuid,
    service_type: Uuid,
    service_name: String,
    partner_name: String,
}

fn test_billing() -> CorporateBilling {
    CorporateBilling::active(
        BankAccount::new("Bank Contoh Uji", "PT Ruang Sehat Uji", TEST_ACCOUNT).unwrap(),
        14,
    )
    .unwrap()
}

async fn world() -> World {
    world_with(Some(test_billing())).await
}

/// `billing = None` = penagihan tidak aktif (rekening belum dikonfigurasi, KEPUTUSAN-1321).
async fn world_with(billing: Option<CorporateBilling>) -> World {
    world_with_clock(billing, Arc::new(SystemClock)).await
}

/// Proses `api` dengan jam aplikasi `clock` (CR-047 Paket 5b): status Lewat jatuh tempo dan tanggal invoice dihitung dari
/// jam aplikasi, sedangkan harga berlaku-mulai dibaca dari jam database dan token dari jam sistem, sehingga jam aplikasi
/// boleh digeser tanpa memengaruhi katalog atau login.
async fn world_with_clock(billing: Option<CorporateBilling>, clock: Arc<dyn Clock>) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock,
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    let state = match billing {
        Some(b) => state.with_corporate_billing(b),
        None => state,
    };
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
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    async fn post(&self, hr: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(hr)], body).await
    }

    async fn get(&self, hr: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(hr)]).await
    }

    async fn company(&self, status: &str) -> Company {
        let client = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
            client,
            format!("PT Konfirmasi {}", random_hex(4)),
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
            status,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let account = new_id();
        let hr = format!("hr-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
            account,
            hr,
            format!("{hr}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            account,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Company { client, hr }
    }

    /// Paket rekanan Aktif bermargin persen, harga rekanan dan kapasitas berlaku sekarang.
    async fn package(
        &self,
        partner_price: i64,
        margin_bp: i32,
        capacity: (i32, i32),
        treatment: Option<&str>,
        onsite: bool,
    ) -> Package {
        self.package_with(partner_price, Some(margin_bp), capacity, treatment, onsite)
            .await
    }

    /// Seperti [`Self::package`]; `margin_bp = None` = rekanan tanpa margin_rule (memakai margin default).
    async fn package_with(
        &self,
        partner_price: i64,
        margin_bp: Option<i32>,
        (min, max): (i32, i32),
        treatment: Option<&str>,
        onsite: bool,
    ) -> Package {
        let partner = new_id();
        let partner_name = format!("Klinik Konfirmasi {}", random_hex(4));
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            partner_name,
        )
        .execute(&self.app)
        .await
        .unwrap();
        if let Some(margin_bp) = margin_bp {
            sqlx::query!(
                "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
                 VALUES ($1, $2, 'percent', $3, now())",
                new_id(),
                partner,
                margin_bp,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        let service_type = new_id();
        let service_name = format!("Paket MCU Konfirmasi {}", random_hex(4));
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, description, package_kind, tax_treatment) \
             VALUES ($1, $2, $3, 'Isi paket sintetis', 'mass_mcu', $4)",
            service_type,
            format!("mcu_{}", random_hex(4)),
            service_name,
            treatment,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let offer = new_id();
        sqlx::query!(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
             VALUES ($1, $2, $3, $4)",
            offer,
            partner,
            service_type,
            onsite,
        )
        .execute(&self.app)
        .await
        .unwrap();
        self.price(offer, partner_price, min, max).await;
        Package {
            offer,
            service_type,
            service_name,
            partner_name,
        }
    }

    /// Harga rekanan baru yang berlaku sekarang (menggantikan harga sebelumnya).
    async fn price(&self, offer: Uuid, partner_price: i64, min: i32, max: i32) {
        sqlx::query!(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from) \
             VALUES ($1, $2, $3, $4, $5, now())",
            new_id(),
            offer,
            partner_price,
            min,
            max,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Tarif PPN baru yang berlaku sekarang (hanya dipanggil sambil memegang [`RATES`]).
    async fn rate(&self, rate_bp: i32) {
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from) VALUES ($1, 'ppn', $2, now())",
            new_id(),
            rate_bp,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Memegang deret tarif; pemegang pertama membuktikan `3122` sebelum tarif apa pun di-commit, lalu setiap
    /// pemegang memasang tarif `rate_bp` miliknya.
    async fn rates(&self, rate_bp: i32) -> MutexGuard<'static, bool> {
        let mut g = RATES.lock().await;
        if !*g {
            self.no_rate_is_refused().await;
            *g = true;
        }
        self.rate(rate_bp).await;
        g
    }

    // trace: KEPUTUSAN-673 butir 5, KEPUTUSAN-682, KEPUTUSAN-1142, TD-342 (TaxRateNotSet -> 3122)
    async fn no_rate_is_refused(&self) {
        let effective: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.tax_rate WHERE deleted_at IS NULL AND effective_from <= now()"#
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        assert_eq!(
            effective, 0,
            "prasyarat TD-380: belum ada tarif berlaku sebelum skenario tanpa tarif"
        );
        let a = self.company("active").await;
        for treatment in ["taxable", "exempt"] {
            let p = self
                .package(100_000, 1_000, (1, 50), Some(treatment), true)
                .await;
            let r = self.post(&a.hr, QUOTES, &quote_body(&p, 5)).await;
            assert_eq!(
                (r.status, rc(&r)),
                (409, "3122".into()),
                "{treatment}: {}",
                r.body
            );
            let r = self
                .post(
                    &a.hr,
                    ORDERS,
                    &confirm_body(&p, 5, &new_id().to_string(), &"a".repeat(64)),
                )
                .await;
            assert_eq!(
                (r.status, rc(&r)),
                (409, "3122".into()),
                "{treatment}: {}",
                r.body
            );
        }
        assert_eq!(self.orders_of(a.client).await, 0);
    }

    async fn orders_of(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_order WHERE corporate_client_id = $1"#,
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Pesanan tanpa proyeksi status atau tanpa harga terkunci (harus selalu 0: satu transaksi).
    async fn incomplete_orders_of(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_order o
                LEFT JOIN app.corporate_order_state s ON s.corporate_order_id = o.id
                LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
               WHERE o.corporate_client_id = $1 AND (s.corporate_order_id IS NULL OR l.id IS NULL)"#,
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events(&self, client: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id"#,
            client.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Kutip lalu kembalikan `data` ringkasan.
    async fn quote(&self, hr: &str, body: &Value) -> Value {
        let r = self.post(hr, QUOTES, body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"].clone()
    }
    /// Ringkasan lalu konfirmasi; mengembalikan `data` detail pesanan (201).
    async fn order(&self, hr: &str, body: &Value) -> Value {
        let q = self.quote(hr, body).await;
        let r = self.post(hr, ORDERS, &confirm_from(body, &q)).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"].clone()
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-admin-{}", id.simple());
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
                "INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3)",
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

    async fn admin_post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        let bearer = format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        );
        common::request_json(self.addr, "POST", path, &[&bearer], body).await
    }

    /// Invoice pesanan `order` (termasuk pengganti), urut waktu terbit.
    async fn invoices_of(&self, order: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar!(
            "SELECT id FROM app.b2b_invoice WHERE corporate_order_id = $1 ORDER BY issued_at, id",
            order
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn invoices_of_client(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.b2b_invoice WHERE corporate_client_id = $1"#,
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Job email `corporate_invoice_issued` untuk invoice `invoice` (status apa pun).
    async fn invoice_jobs(&self, invoice: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.job
               WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE $1"#,
            format!("%:corporate_invoice_issued:{}:%", invoice.hyphenated()),
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Menandai job email invoice selesai (gagal final), sehingga deduplikasi antrean tidak lagi berlaku (TD-421 butir 4).
    async fn finish_invoice_jobs(&self, invoice: Uuid) {
        sqlx::query!(
            "UPDATE app.job SET status = 'failed', finished_at = now(), locked_until = NULL, last_error = 'test_done' \
             WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE $1",
            format!("%:corporate_invoice_issued:{}:%", invoice.hyphenated()),
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Baris invoice lengkap sebagai JSON (pembanding immutabilitas).
    async fn invoice_row(&self, invoice: Uuid) -> Value {
        sqlx::query_scalar!(
            r#"SELECT to_jsonb(i) AS "row!" FROM app.b2b_invoice i WHERE id = $1"#,
            invoice
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn invoice_state(&self, invoice: Uuid) -> (String, i32) {
        let r = sqlx::query!(
            "SELECT status, version FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
            invoice
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.status, r.version)
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn quote_body(p: &Package, participants: i32) -> Value {
    json!({
        "catalog_item_id": p.offer.to_string(),
        "location_kind": "partner_site",
        "participant_count": participants,
    })
}

fn confirm_body(p: &Package, participants: i32, quote_id: &str, version: &str) -> Value {
    let mut b = quote_body(p, participants);
    b["quote_id"] = json!(quote_id);
    b["quote_version"] = json!(version);
    b
}

/// Badan konfirmasi dari ringkasan `q` dan isian `body` yang sama.
fn confirm_from(body: &Value, q: &Value) -> Value {
    let mut b = body.clone();
    b["quote_id"] = q["quote_id"].clone();
    b["quote_version"] = q["quote_version"].clone();
    b
}

// trace: US-1906 AC1-AC2, KEPUTUSAN-736, KEPUTUSAN-737, KEPUTUSAN-675/676, AB-81, AB-13, TD-352, TD-353, TD-354,
// KEPUTUSAN-1220, KEPUTUSAN-1221
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_quotes_then_confirms_one_order_with_locked_price_and_audit() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (10, 50), Some("taxable"), true)
        .await;
    let address = "Jl. Kantor Konfirmasi No. 7, Jakarta";
    let body = json!({
        "catalog_item_id": p.offer.to_string(),
        "location_kind": "onsite",
        "onsite_address": format!("  {address}  "),
        "participant_count": 8,
    });

    // Ringkasan: jumlah ditagih = minimal paket, PPN baris terpisah, tanpa margin/harga rekanan/pembagian PPN.
    let r = w.post(&a.hr, QUOTES, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store")
    );
    let q = r.json()["data"].clone();
    assert_eq!(q["service_name"], json!(p.service_name));
    assert_eq!(q["partner_name"], json!(p.partner_name));
    assert_eq!(q["package_kind"], json!("mass_mcu"));
    assert_eq!(q["onsite_address"], json!(address));
    assert_eq!(
        (
            &q["participant_count"],
            &q["billed_participants"],
            &q["billed_at_minimum"],
            &q["min_participants"],
            &q["max_participants"]
        ),
        (&json!(8), &json!(10), &json!(true), &json!(10), &json!(50))
    );
    assert_eq!(
        (
            &q["unit_price_idr"],
            &q["subtotal_idr"],
            &q["tax_treatment"],
            &q["tax_rate_bp"],
            &q["tax_base_idr"],
            &q["tax_idr"],
            &q["total_idr"]
        ),
        (
            &json!(110_000),
            &json!(1_100_000),
            &json!("taxable"),
            &json!(1_100),
            &json!(1_100_000),
            &json!(121_000),
            &json!(1_221_000)
        )
    );
    let lower = r.body.to_lowercase();
    for leak in [
        "margin",
        "partner_unit",
        "partner_tax",
        "platform_tax",
        "partner_service_price",
    ] {
        assert!(
            !lower.contains(leak),
            "ringkasan membocorkan {leak}: {}",
            r.body
        );
    }
    assert!(
        q.as_object()
            .unwrap()
            .values()
            .all(|v| *v != json!(100_000)),
        "harga rekanan per peserta tidak boleh keluar: {q}"
    );
    // Ringkasan tidak menulis apa pun; setiap ringkasan memakai quote_id baru dan versi yang sama.
    assert_eq!(w.orders_of(a.client).await, 0);
    let q2 = w.quote(&a.hr, &body).await;
    assert_ne!(q2["quote_id"], q["quote_id"]);
    assert_eq!(q2["quote_version"], q["quote_version"]);

    // Konfirmasi: 201, pesanan Menunggu pembayaran v1 dengan harga terkunci.
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    let d = r.json()["data"].clone();
    let order: Uuid = d["corporate_order_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(d["status"], json!("awaiting_payment"));
    assert_eq!(d["service_name"], json!(p.service_name));
    assert_eq!(d["onsite_address"], json!(address));
    assert_eq!(d["participant_count"], json!(8));
    assert_eq!(d["status_history"].as_array().unwrap().len(), 1);
    let price = &d["price"];
    assert_eq!(
        (
            &price["unit_price_idr"],
            &price["billed_participants"],
            &price["subtotal_idr"],
            &price["tax_idr"],
            &price["total_idr"]
        ),
        (
            &json!(110_000),
            &json!(10),
            &json!(1_100_000),
            &json!(121_000),
            &json!(1_221_000)
        )
    );
    assert!(!r.body.to_lowercase().contains("margin"), "{}", r.body);
    // Invoice terbit di konfirmasi yang sama (US-1906 AC2, US-1909 AC1): nomor IV-YYMMDD-XXXXXX, Terbit, total = harga
    // terkunci; respons tanpa NPWP dan nomor rekening.
    let inv = &d["invoice"];
    assert_eq!(inv["status"], json!("issued"), "{}", r.body);
    assert_eq!(inv["total_idr"], json!(1_221_000));
    let number = inv["invoice_number"].as_str().unwrap().to_string();
    assert!(
        number.len() == 16
            && number.starts_with("IV-")
            && number[3..9].bytes().all(|b| b.is_ascii_digit())
            && number[10..]
                .bytes()
                .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b)),
        "{number}"
    );
    assert!(
        !r.body.contains(TEST_ACCOUNT) && !r.body.contains("NPWP"),
        "{}",
        r.body
    );

    // Baris tersimpan: status v1 + proyeksi + harga terkunci beserta salinan internal (AB-81).
    let quote_id: Uuid = q["quote_id"].as_str().unwrap().parse().unwrap();
    let lock = sqlx::query!(
        r#"SELECT l.quote_id, l.partner_unit_price_idr, l.margin_type, l.margin_percent_bp, l.unit_margin_idr,
                  l.billed_participants, l.tax_rate_bp, l.tax_idr, l.partner_tax_idr, l.platform_tax_idr,
                  l.total_idr, l.service_name, l.partner_name,
                  s.status AS "state_status", s.version AS "state_version",
                  (SELECT count(*) FROM app.corporate_order_status_event e
                    WHERE e.corporate_order_id = l.corporate_order_id) AS "events!"
             FROM app.corporate_order_price_lock l
             JOIN app.corporate_order_state s ON s.corporate_order_id = l.corporate_order_id
            WHERE l.corporate_order_id = $1"#,
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(lock.quote_id, quote_id);
    assert_eq!(
        (
            lock.partner_unit_price_idr,
            lock.margin_type.as_str(),
            lock.margin_percent_bp,
            lock.unit_margin_idr
        ),
        (100_000, "percent", Some(1_000), 10_000)
    );
    assert_eq!(
        (
            lock.billed_participants,
            lock.tax_rate_bp,
            lock.tax_idr,
            lock.partner_tax_idr,
            lock.platform_tax_idr,
            lock.total_idr
        ),
        (10, 1_100, 121_000, 110_000, 11_000, 1_221_000)
    );
    assert_eq!(
        (lock.state_status.as_str(), lock.state_version, lock.events),
        ("awaiting_payment", 1, 1)
    );

    // Nama master berubah sesudah konfirmasi: daftar dan detail tetap menampilkan salinan saat konfirmasi (TD-353).
    sqlx::query!(
        "UPDATE app.service_type SET name = $2 WHERE id = $1",
        p.service_type,
        format!("Nama Baru {}", random_hex(4))
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.get(&a.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["service_name"], json!(p.service_name));
    assert_eq!(r.json()["data"]["price"]["total_idr"], json!(1_221_000));
    let r = w.get(&a.hr, ORDERS).await;
    assert_eq!(
        r.json()["data"]["items"][0]["service_name"],
        json!(p.service_name)
    );
    assert!(!r.body.contains("price"), "daftar tanpa harga: {}", r.body);

    // Invoice tersimpan: nominal = harga terkunci (AB-81), salinan data perusahaan dan rekening dari konfigurasi,
    // jatuh tempo = tanggal terbit WIB + 14 hari kalender (KEPUTUSAN-1322), satu baris tanpa peserta (AB-87), Terbit v1.
    let invoices = w.invoices_of(order).await;
    assert_eq!(invoices.len(), 1);
    let stored = sqlx::query!(
        r#"SELECT i.invoice_number, i.corporate_client_id, i.replaces_invoice_id, i.payment_term_days,
                  (i.due_date = i.issue_date + 14) AS "due_ok!",
                  (i.issue_date = (i.issued_at AT TIME ZONE 'Asia/Jakarta')::date) AS "wib_ok!",
                  (i.subtotal_idr, i.tax_treatment, i.tax_rate_bp, i.tax_idr, i.total_idr)
                    = (l.subtotal_idr, l.tax_treatment, l.tax_rate_bp, l.tax_idr, l.total_idr) AS "amounts_ok!",
                  i.company_legal_name = c.legal_name AND i.company_npwp = c.npwp
                    AND i.company_office_address = c.office_address AS "company_ok!",
                  i.bank_name, i.bank_account_holder, i.bank_account_number,
                  ln.line_no, ln.description, ln.quantity, ln.unit_price_idr, ln.amount_idr,
                  (SELECT count(*) FROM app.b2b_invoice_line x WHERE x.b2b_invoice_id = i.id) AS "lines!"
             FROM app.b2b_invoice i
             JOIN app.corporate_order_price_lock l ON l.corporate_order_id = i.corporate_order_id
             JOIN app.corporate_client c ON c.id = i.corporate_client_id
             JOIN app.b2b_invoice_line ln ON ln.b2b_invoice_id = i.id
            WHERE i.id = $1"#,
        invoices[0]
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(stored.invoice_number, number);
    assert_eq!(stored.corporate_client_id, a.client);
    assert!(stored.replaces_invoice_id.is_none());
    assert_eq!(stored.payment_term_days, 14);
    assert!(stored.due_ok && stored.wib_ok && stored.amounts_ok && stored.company_ok);
    assert_eq!(
        (
            stored.bank_name.as_str(),
            stored.bank_account_holder.as_str(),
            stored.bank_account_number.as_str()
        ),
        ("Bank Contoh Uji", "PT Ruang Sehat Uji", TEST_ACCOUNT)
    );
    assert_eq!(
        (
            stored.lines,
            stored.line_no,
            stored.description.as_str(),
            stored.quantity,
            stored.unit_price_idr,
            stored.amount_idr
        ),
        (1, 1, p.service_name.as_str(), 10, 110_000, 1_100_000)
    );
    assert_eq!(w.invoice_state(invoices[0]).await, ("issued".into(), 1));
    assert!(inv["due_date"].as_str().unwrap() > inv["issue_date"].as_str().unwrap());
    // Satu email invoice terjadwal untuk satu-satunya HR aktif (TD-421 butir 1, KEPUTUSAN-1291).
    assert_eq!(w.invoice_jobs(invoices[0]).await, 1);

    // E-09 pesanan dan E-08 invoice, bertenant, tanpa alamat, nama, NPWP, atau nomor rekening lengkap.
    let npwp: String = sqlx::query_scalar!(
        "SELECT npwp FROM app.corporate_client WHERE id = $1",
        a.client
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let events = w.events(a.client).await;
    assert_eq!(events.len(), 2, "{events:?}");
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_09", "e_08"],
        Some(&a.client.to_string()),
        &[
            address,
            &p.service_name,
            &p.partner_name,
            &npwp,
            TEST_ACCOUNT,
            &number,
        ],
    );
    assert_eq!(events[0]["action_name"], json!("corporate_order_confirmed"));
    assert_eq!(events[0]["object_id"], json!(order.to_string()));
    assert_eq!(events[1]["action_name"], json!("b2b_invoice_issued"));
    assert_eq!(events[1]["object_id"], json!(invoices[0].to_string()));
    assert!(
        events[1].to_string().contains("2345"),
        "4 digit terakhir rekening tercatat: {}",
        events[1]
    );
    common::assert_sukses("POST", "/v1/corporate/order-quotes");
    common::assert_sukses("POST", "/v1/corporate/orders");
}

// trace: KEPUTUSAN-1310, KEPUTUSAN-1311 (`[USER]` 2026-12-06 margin default 5% bila tidak ada margin_rule
// berlaku), KEPUTUSAN-1312 (harga terkunci mencatat sumber default), AB-11a (dibulatkan per peserta setengah ke atas),
// AB-81, AB-13
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn package_without_margin_rule_is_quoted_and_locked_with_the_default_margin() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let default_id: Uuid = sqlx::query_scalar!(
        "SELECT id FROM app.default_margin \
          WHERE deleted_at IS NULL AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1"
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    // Harga rekanan 10.010, default 5% = 500,5 -> 501: 10.511 per peserta; 4 peserta = 42.044; PPN 10% = 4.204,4 ->
    // 4.204; mitra 40.040 × 10% = 4.004; Ruang Sehat 200.
    let p = w
        .package_with(10_010, None, (1, 50), Some("taxable"), false)
        .await;
    let body = quote_body(&p, 4);
    let q = w.quote(&a.hr, &body).await;
    assert_eq!(
        (
            &q["unit_price_idr"],
            &q["subtotal_idr"],
            &q["tax_idr"],
            &q["total_idr"]
        ),
        (
            &json!(10_511),
            &json!(42_044),
            &json!(4_204),
            &json!(46_248)
        )
    );
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    assert!(!r.body.to_lowercase().contains("margin"), "{}", r.body);
    let order: Uuid = r.json()["data"]["corporate_order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let lock = sqlx::query!(
        "SELECT margin_rule_id, default_margin_id, margin_type, margin_percent_bp, margin_fixed_idr, \
                unit_margin_idr, unit_price_idr, partner_tax_idr, platform_tax_idr, total_idr \
           FROM app.corporate_order_price_lock WHERE corporate_order_id = $1",
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (lock.margin_rule_id, lock.default_margin_id),
        (None, Some(default_id))
    );
    assert_eq!(
        (
            lock.margin_type.as_str(),
            lock.margin_percent_bp,
            lock.margin_fixed_idr,
            lock.unit_margin_idr,
            lock.unit_price_idr
        ),
        ("percent", Some(500), None, 501, 10_511)
    );
    assert_eq!(
        (lock.partner_tax_idr, lock.platform_tax_idr, lock.total_idr),
        (4_004, 200, 46_248)
    );

    // margin_rule berlaku 0% untuk rekanan lain: aturan menang, harga terkunci bersumber margin_rule (default tidak
    // dipakai walau nilainya lebih besar).
    let z = w
        .package_with(10_010, Some(0), (1, 50), Some("taxable"), false)
        .await;
    let body = quote_body(&z, 4);
    let q = w.quote(&a.hr, &body).await;
    assert_eq!(q["unit_price_idr"], json!(10_010));
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    let order: Uuid = r.json()["data"]["corporate_order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let lock = sqlx::query!(
        r#"SELECT margin_rule_id IS NOT NULL AS "from_rule!", default_margin_id, margin_percent_bp,
                  unit_margin_idr FROM app.corporate_order_price_lock WHERE corporate_order_id = $1"#,
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (
            lock.from_rule,
            lock.default_margin_id,
            lock.margin_percent_bp,
            lock.unit_margin_idr
        ),
        (true, None, Some(0), 0)
    );
}

// trace: KU-05, KEPUTUSAN-1220 (konfirmasi ganda berurutan = pesanan yang sama; isian berbeda = 3006)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_confirmation_returns_the_same_order_and_other_input_is_refused() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(50_000, 500, (1, 100), Some("taxable"), false)
        .await;
    let body = quote_body(&p, 20);
    let q = w.quote(&a.hr, &body).await;
    let confirm = confirm_from(&body, &q);

    let first = w.post(&a.hr, ORDERS, &confirm).await;
    assert_eq!(first.status, 201, "{}", first.body);
    let again = w.post(&a.hr, ORDERS, &confirm).await;
    assert_eq!(
        (again.status, rc(&again)),
        (200, "0000".into()),
        "{}",
        again.body
    );
    assert_eq!(
        again.json()["data"]["corporate_order_id"],
        first.json()["data"]["corporate_order_id"]
    );

    // Isian berbeda dengan quote_id yang sama, dan quote_id milik perusahaan lain: 3006 tanpa pesanan baru.
    let mut other = confirm.clone();
    other["participant_count"] = json!(21);
    let r = w.post(&a.hr, ORDERS, &other).await;
    assert_eq!((r.status, rc(&r)), (409, "3006".into()), "{}", r.body);
    let r = w.post(&b.hr, ORDERS, &confirm).await;
    assert_eq!((r.status, rc(&r)), (409, "3006".into()), "{}", r.body);
    assert!(
        !r.body
            .contains(first.json()["data"]["corporate_order_id"].as_str().unwrap())
    );
    assert_eq!(w.orders_of(a.client).await, 1);
    assert_eq!(w.orders_of(b.client).await, 0);
    assert_eq!(w.events(a.client).await.len(), 2);
    assert!(w.events(b.client).await.is_empty());

    // TD-421 butir 4 (KEPUTUSAN-1328): satu invoice dan satu email per pesanan, juga setelah job email selesai
    // (deduplikasi antrean tidak berlaku lagi) lalu konfirmasi dikirim ulang.
    let order: Uuid = first.json()["data"]["corporate_order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let invoices = w.invoices_of(order).await;
    assert_eq!(invoices.len(), 1);
    assert_eq!(w.invoice_jobs(invoices[0]).await, 1);
    w.finish_invoice_jobs(invoices[0]).await;
    let replay = w.post(&a.hr, ORDERS, &confirm).await;
    assert_eq!(replay.status, 200, "{}", replay.body);
    assert_eq!(
        replay.json()["data"]["invoice"]["b2b_invoice_id"],
        json!(invoices[0].to_string())
    );
    assert_eq!(w.invoices_of(order).await.len(), 1);
    assert_eq!(w.invoice_jobs(invoices[0]).await, 1);
    assert_eq!(w.events(a.client).await.len(), 2);
    assert_eq!(w.invoices_of_client(b.client).await, 0);
}

// trace: KU-05, TD-352 (titik simpan + E-09 dalam transaksi yang sama), TD-354 (tanpa pesanan tanpa proyeksi)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_confirmations_of_one_quote_create_exactly_one_order() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(75_000, 1_000, (1, 100), Some("exempt"), false)
        .await;
    let body = quote_body(&p, 30);
    let q = w.quote(&a.hr, &body).await;
    let confirm = confirm_from(&body, &q);
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let (addr, bearer, c) = (w.addr, w.bearer(&a.hr), confirm.clone());
        tasks.push(tokio::spawn(async move {
            common::request_json(addr, "POST", ORDERS, &[&bearer], &c).await
        }));
    }
    let mut ids = Vec::new();
    let mut created = 0;
    for t in tasks {
        let r = t.await.unwrap();
        assert!(matches!(r.status, 200 | 201), "{} {}", r.status, r.body);
        created += usize::from(r.status == 201);
        ids.push(r.json()["data"]["corporate_order_id"].clone());
    }
    assert_eq!(created, 1);
    assert!(ids.iter().all(|i| *i == ids[0]), "{ids:?}");
    assert_eq!(w.orders_of(a.client).await, 1);
    assert_eq!(w.incomplete_orders_of(a.client).await, 0);
    assert_eq!(w.events(a.client).await.len(), 2);
    // Tepat satu invoice dan satu email untuk konfirmasi bersamaan (KU-05, TD-421 butir 4).
    let order: Uuid = ids[0].as_str().unwrap().parse().unwrap();
    let invoices = w.invoices_of(order).await;
    assert_eq!(invoices.len(), 1);
    assert_eq!(w.invoices_of_client(a.client).await, 1);
    assert_eq!(w.invoice_jobs(invoices[0]).await, 1);
    // Bebas PPN: dasar dan PPN nol, tarif tetap dicatat.
    let r = w
        .get(&a.hr, &format!("{ORDERS}/{}", ids[0].as_str().unwrap()))
        .await;
    let price = &r.json()["data"]["price"];
    assert_eq!(
        (
            &price["tax_treatment"],
            &price["tax_base_idr"],
            &price["tax_idr"],
            &price["tax_rate_bp"]
        ),
        (&json!("exempt"), &json!(0), &json!(0), &json!(1_100))
    );
}

// trace: US-1906 AC1 (harga terkini), KEPUTUSAN-1221 (harga/tarif berubah = 3123), AB-81
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn price_or_rate_change_between_quote_and_confirm_is_refused_without_an_order() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let body = quote_body(&p, 25);

    // Harga rekanan berubah.
    let q = w.quote(&a.hr, &body).await;
    w.price(p.offer, 120_000, 1, 100).await;
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (409, "3123".into()), "{}", r.body);

    // Tarif PPN berubah.
    let q = w.quote(&a.hr, &body).await;
    w.rate(1_200).await;
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (409, "3123".into()), "{}", r.body);

    // Versi rekaan (format sah, nilai lain) dan versi bukan sidik: 3123 dan 422.
    let q = w.quote(&a.hr, &body).await;
    let mut forged = confirm_from(&body, &q);
    forged["quote_version"] = json!("0".repeat(64));
    let r = w.post(&a.hr, ORDERS, &forged).await;
    assert_eq!((r.status, rc(&r)), (409, "3123".into()), "{}", r.body);
    forged["quote_version"] = json!("bukan-sidik");
    let r = w.post(&a.hr, ORDERS, &forged).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.orders_of(a.client).await, 0);
    assert!(w.events(a.client).await.is_empty());

    // Ringkasan terbaru lalu konfirmasi ulang: berhasil dengan harga baru (quote_id yang ditolak tidak terpakai).
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["price"]["unit_price_idr"], json!(132_000));
    assert_eq!(r.json()["data"]["price"]["tax_rate_bp"], json!(1_200));
}

// trace: KEPUTUSAN-1143 (3121), KEPUTUSAN-1149 (belum ditandai = tersembunyi), KEPUTUSAN-737, US-1906 AC1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_or_unavailable_orders_are_refused_per_field_or_code() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (5, 40), Some("taxable"), false)
        .await;

    let r = w.post(&a.hr, QUOTES, &quote_body(&p, 41)).await;
    assert_eq!((r.status, rc(&r)), (409, "3121".into()), "{}", r.body);
    let q40 = w.quote(&a.hr, &quote_body(&p, 40)).await;
    assert_eq!(q40["billed_at_minimum"], json!(false));
    let r = w
        .post(&a.hr, ORDERS, &confirm_from(&quote_body(&p, 41), &q40))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3121".into()), "{}", r.body);

    // Layanan belum ditandai PPN: tersembunyi seperti paket yang tidak ada.
    let untagged = w.package(100_000, 1_000, (1, 40), None, true).await;
    let missing = Package {
        offer: new_id(),
        service_type: new_id(),
        service_name: String::new(),
        partner_name: String::new(),
    };
    for pkg in [&untagged, &missing] {
        let r = w.post(&a.hr, QUOTES, &quote_body(pkg, 5)).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }

    // On-site tidak tersedia, alamat wajib/terlarang, jumlah dan ID tidak sah, field tidak dikenal: 422.
    let cases = [
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "onsite", "onsite_address": "Jl. A", "participant_count": 5}),
        json!({"catalog_item_id": untagged.offer.to_string(), "location_kind": "onsite", "participant_count": 5}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "onsite_address": "Jl. A", "participant_count": 5}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_count": 0}),
        json!({"catalog_item_id": "bukan-uuid", "location_kind": "partner_site", "participant_count": 5}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_count": 5, "corporate_client_id": a.client.to_string()}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "rumah", "participant_count": 5}),
    ];
    for c in &cases {
        let r = w.post(&a.hr, QUOTES, c).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{c}: {}", r.body);
    }
    let r = w.post(&a.hr, QUOTES, &cases[0]).await;
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        json!("location_kind"),
        "{}",
        r.body
    );
    let r = w
        .post(&a.hr, ORDERS, &json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_count": 5}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.orders_of(a.client).await, 0);
}

// trace: US-1904 AC3, KU-03 (isolasi tenant), ADR-027, policy hr_orders
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_companies_and_unauthorised_callers_get_nothing() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let body = quote_body(&p, 10);
    let q = w.quote(&a.hr, &body).await;
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let order = r.json()["data"]["corporate_order_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Perusahaan lain: pesanan A tidak ada baginya, daftar kosong.
    let number = r.json()["data"]["invoice"]["invoice_number"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w.get(&b.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    assert!(!r.body.contains(&number), "{}", r.body);
    let r = w.get(&b.hr, ORDERS).await;
    assert!(!r.body.contains(&order) && !r.body.contains(&number));
    assert_eq!(w.invoices_of_client(b.client).await, 0);

    // Perusahaan belum Aktif 403; tanpa token dan token realm lain 401; tanpa efek.
    let pending = w.company("pending_verification").await;
    for path in [QUOTES, ORDERS] {
        let r = w.post(&pending.hr, path, &confirm_from(&body, &q)).await;
        assert_eq!(r.status, 403, "{path}: {}", r.body);
        let r = common::request_json(w.addr, "POST", path, &[], &body).await;
        assert_eq!(r.status, 401, "{path}: {}", r.body);
        let pasien = format!(
            "Authorization: Bearer {}",
            token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &a.hr)
        );
        let r = common::request_json(w.addr, "POST", path, &[&pasien], &body).await;
        assert_eq!(r.status, 401, "{path}: {}", r.body);
    }
    assert_eq!(w.orders_of(pending.client).await, 0);
    assert_eq!(w.orders_of(a.client).await, 1);
}

// trace: KEPUTUSAN-1321 (keputusan orkestrator Q3 = A: rekening kosong = penagihan tidak aktif, konfirmasi 3124 tanpa
// efek), US-1906 AC2 (setiap pesanan terkonfirmasi punya invoice), PT-59
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmation_is_refused_without_effects_while_billing_is_inactive() {
    // Penjaga tarif lewat proses dengan penagihan aktif: skenario "tarif belum diatur" (3122) milik pemegang pertama
    // diperiksa di dalam transaksi konfirmasi, sesudah pemeriksaan penagihan (TD-380).
    let _g = world().await.rates(1_100).await;
    let w = world_with(None).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let body = quote_body(&p, 10);
    // Ringkasan tetap tersedia (tidak menulis apa pun).
    let q = w.quote(&a.hr, &body).await;
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (409, "3124".into()), "{}", r.body);
    assert_eq!(w.orders_of(a.client).await, 0);
    assert_eq!(w.invoices_of_client(a.client).await, 0);
    assert!(w.events(a.client).await.is_empty());
    let jobs: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.job
           WHERE job_type = 'notification_corporate_email' AND payload ->> 'corporate_client_id' = $1"#,
        a.client.hyphenated().to_string()
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(jobs, 0);
    // Pembatalan invoice oleh Keuangan juga ditolak 3124 saat penagihan tidak aktif (sebelum membaca invoice).
    let finance = w.admin(&["finance"]).await;
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{}/replacement", new_id()),
            &json!({"reason_code": "other"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3124".into()), "{}", r.body);
}

// trace: US-1909 AC2 ([USER] 2026-12-06 Q4 = A: Keuangan saja, tanpa orang kedua, hanya Terbit/Lewat jatuh tempo,
// nominal dari harga terkunci yang sama, data perusahaan dan rekening disalin ulang, jatuh tempo dihitung ulang, email
// ke HR), ADR-004 (invoice lama immutable), KEPUTUSAN-1325..1327, TD-421 butir 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_cancels_an_invoice_and_issues_a_replacement_keeping_the_original_immutable() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(80_000, 500, (1, 100), Some("taxable"), false)
        .await;
    let d = w.order(&a.hr, &quote_body(&p, 12)).await;
    let order: Uuid = d["corporate_order_id"].as_str().unwrap().parse().unwrap();
    let original: Uuid = d["invoice"]["b2b_invoice_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let before = w.invoice_row(original).await;
    let path = format!("{INVOICES}/{original}/replacement");
    let reason = json!({"reason_code": "company_data_correction"});

    // Negatif otorisasi: sub-peran selain Keuangan (termasuk Super Admin) 403, HR realm korporat 401; tanpa efek.
    for roles in [&["super_admin"][..], &["verifier", "customer_service"][..]] {
        let sub = w.admin(roles).await;
        let r = w.admin_post(&sub, &path, &reason).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
    }
    let r = w.post(&a.hr, &path, &reason).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let finance = w.admin(&["finance"]).await;
    // Alasan di luar daftar dan field tidak dikenal 422; ID tidak ada atau bukan UUID 404.
    for bad in [
        json!({"reason_code": "salah_ketik"}),
        json!({}),
        json!({"reason_code": "other", "note": "x"}),
    ] {
        let r = w.admin_post(&finance, &path, &bad).await;
        assert_eq!(
            (r.status, rc(&r)),
            (422, "1001".into()),
            "{bad}: {}",
            r.body
        );
    }
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let r = w
            .admin_post(&finance, &format!("{INVOICES}/{id}/replacement"), &reason)
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }
    assert_eq!(w.invoice_state(original).await, ("issued".into(), 1));
    assert_eq!(w.invoices_of(order).await.len(), 1);

    // Data perusahaan dikoreksi lalu Keuangan membatalkan + menerbitkan pengganti.
    let new_name = format!("PT Konfirmasi Koreksi {}", random_hex(4));
    sqlx::query!(
        "UPDATE app.corporate_client SET legal_name = $2 WHERE id = $1",
        a.client,
        new_name
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.admin_post(&finance, &path, &reason).await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    let rep = r.json()["data"].clone();
    assert_eq!(rep["cancelled_invoice_id"], json!(original.to_string()));
    assert_eq!(rep["status"], json!("issued"));
    assert_eq!(rep["total_idr"], d["invoice"]["total_idr"]);
    assert_ne!(rep["invoice_number"], d["invoice"]["invoice_number"]);
    assert!(!r.body.contains(TEST_ACCOUNT), "{}", r.body);
    let replacement: Uuid = rep["b2b_invoice_id"].as_str().unwrap().parse().unwrap();

    // Invoice lama: baris identik (ADR-004), status Dibatalkan v2 dengan kode alasan dan pelaku Keuangan.
    assert_eq!(w.invoice_row(original).await, before);
    assert_eq!(w.invoice_state(original).await, ("cancelled".into(), 2));
    let ev = sqlx::query!(
        "SELECT e.from_status, e.reason_code, e.actor_type, a.idp_subject \
           FROM app.b2b_invoice_status_event e JOIN app.account a ON a.id = e.actor_account_id \
          WHERE e.b2b_invoice_id = $1 AND e.version = 2",
        original
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (
            ev.from_status.as_deref(),
            ev.reason_code.as_deref(),
            ev.actor_type.as_str(),
            ev.idp_subject.as_deref()
        ),
        (
            Some("issued"),
            Some("company_data_correction"),
            "rs_admin",
            Some(finance.as_str())
        )
    );
    // Pengganti: merujuk invoice lama, nominal sama (harga terkunci), nama perusahaan baru, jatuh tempo dari tanggal
    // terbit pengganti, Terbit v1, satu email ke HR.
    let new = sqlx::query!(
        r#"SELECT replaces_invoice_id, company_legal_name, total_idr, (due_date = issue_date + 14) AS "due_ok!"
             FROM app.b2b_invoice WHERE id = $1"#,
        replacement
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(new.replaces_invoice_id, Some(original));
    assert_eq!(new.company_legal_name, new_name);
    assert_eq!(json!(new.total_idr), d["invoice"]["total_idr"]);
    assert!(new.due_ok);
    assert_eq!(w.invoice_state(replacement).await, ("issued".into(), 1));
    assert_eq!(w.invoice_jobs(replacement).await, 1);
    assert_eq!(w.invoice_jobs(original).await, 1);
    // Status pesanan tidak berubah; detail HR menampilkan invoice pengganti.
    let r = w.get(&a.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!(r.json()["data"]["status"], json!("awaiting_payment"));
    assert_eq!(
        r.json()["data"]["invoice"]["b2b_invoice_id"],
        json!(replacement.to_string())
    );

    // Invoice yang sudah Dibatalkan tidak dapat dibatalkan lagi (3005, tanpa pengganti kedua).
    let r = w.admin_post(&finance, &path, &reason).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.invoices_of(order).await.len(), 2);

    // Audit: E-08 pembatalan (status sebelum/sesudah, alasan) dan penerbitan pengganti, bertenant, tanpa nilai mentah.
    let events = w.events(a.client).await;
    let actions: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "corporate_order_confirmed",
            "b2b_invoice_issued",
            "b2b_invoice_cancelled",
            "b2b_invoice_issued"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_09", "e_08"],
        Some(&a.client.to_string()),
        &[&new_name, TEST_ACCOUNT],
    );
    assert_eq!(events[2]["object_id"], json!(original.to_string()));
    assert_eq!(events[3]["object_id"], json!(replacement.to_string()));

    // Pengganti dapat dikoreksi lagi (rantai lurus): pengganti kedua merujuk pengganti pertama.
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{replacement}/replacement"),
            &json!({"reason_code": "bank_account_change"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(w.invoices_of(order).await.len(), 3);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement",
    );
}

// trace: US-1909 AC2, KEPUTUSAN-1325 (dua pembatalan bersamaan: tepat satu pengganti, AB-36)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_replacements_of_one_invoice_issue_exactly_one_replacement() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(60_000, 1_000, (1, 100), Some("exempt"), false)
        .await;
    let d = w.order(&a.hr, &quote_body(&p, 5)).await;
    let order: Uuid = d["corporate_order_id"].as_str().unwrap().parse().unwrap();
    let original = d["invoice"]["b2b_invoice_id"].as_str().unwrap().to_string();
    let finance = w.admin(&["finance"]).await;
    let bearer = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, &finance)
    );
    let path = format!("{INVOICES}/{original}/replacement");
    let mut tasks = Vec::new();
    for _ in 0..5 {
        let (addr, bearer, path) = (w.addr, bearer.clone(), path.clone());
        tasks.push(tokio::spawn(async move {
            common::request_json(
                addr,
                "POST",
                &path,
                &[&bearer],
                &json!({"reason_code": "other"}),
            )
            .await
        }));
    }
    let mut created = 0;
    for t in tasks {
        let r = t.await.unwrap();
        match r.status {
            201 => created += 1,
            409 => assert_eq!(rc(&r), "3005", "{}", r.body),
            s => panic!("{s}: {}", r.body),
        }
    }
    assert_eq!(created, 1);
    assert_eq!(w.invoices_of(order).await.len(), 2);
}

// ===== CR-047 Paket 5b: daftar, detail, unduhan, isolasi, Lewat jatuh tempo, kanal turunan, TD-443, TD-445 =====

const HR_INVOICES: &str = "/v1/corporate/invoices";

impl World {
    async fn get_raw(&self, hr: &str, path: &str) -> (u16, Vec<(String, String)>, Vec<u8>) {
        common::request_raw(self.addr, "GET", path, &[&self.bearer(hr)]).await
    }

    async fn admin_get(&self, sub: &str, path: &str) -> Resp {
        let bearer = format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        );
        common::request(self.addr, "GET", path, &[&bearer]).await
    }

    /// Nama badan usaha dan NPWP perusahaan (penanda kebocoran).
    async fn company_identity(&self, client: Uuid) -> (String, String) {
        let r = sqlx::query!(
            "SELECT legal_name, npwp FROM app.corporate_client WHERE id = $1",
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.legal_name, r.npwp)
    }

    /// Event E-12 unduhan invoice untuk objek `invoice` (tenant apa pun).
    async fn download_events(&self, invoice: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'action_name' = 'b2b_invoice_downloaded' AND payload ->> 'object_id' = $1
               ORDER BY occurred_at, id"#,
            invoice.hyphenated().to_string(),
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

/// Pesanan baru dari paket kena PPN; mengembalikan (pesanan, ID invoice, nomor invoice, total).
async fn ordered_invoice(w: &World, hr: &str, participants: i32) -> (Uuid, Uuid, String, i64) {
    let p = w
        .package(10_010, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let d = w.order(hr, &quote_body(&p, participants)).await;
    (
        d["corporate_order_id"].as_str().unwrap().parse().unwrap(),
        d["invoice"]["b2b_invoice_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap(),
        d["invoice"]["invoice_number"].as_str().unwrap().to_string(),
        d["invoice"]["total_idr"].as_i64().unwrap(),
    )
}

// trace: US-1909 AC1 (semua isian), AC3 (unduhan hanya data perusahaannya, E-12), KR-27, KR-28, KEPUTUSAN-1370,
// KEPUTUSAN-1372; jawaban orkestrator Q4 (nomor rekening lengkap dari salinan invoice)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_lists_opens_and_downloads_own_invoice_with_e12() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (legal_name, npwp) = w.company_identity(a.client).await;
    let (order, invoice, number, total) = ordered_invoice(&w, &a.hr, 4).await;

    // Daftar: invoice tampil dengan status Terbit, tanggal, dan total; tanpa NPWP dan rekening.
    let r = w.get(&a.hr, HR_INVOICES).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{}", r.body);
    let it = &items[0];
    assert_eq!(it["b2b_invoice_id"], json!(invoice.to_string()));
    assert_eq!(it["invoice_number"], json!(number));
    assert_eq!(it["corporate_order_id"], json!(order.to_string()));
    assert_eq!(it["status"], json!("issued"));
    assert_eq!(it["total_idr"], json!(total));
    assert!(it["replaces_invoice_number"].is_null());
    assert!(
        !r.body.contains(TEST_ACCOUNT) && !r.body.contains(&npwp),
        "{}",
        r.body
    );
    common::assert_sukses("GET", "/v1/corporate/invoices");

    // Detail dengan ID dan dengan nomor: isian AC1 lengkap dan sama.
    let by_id = w.get(&a.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    assert_eq!(by_id.status, 200, "{}", by_id.body);
    common::assert_sukses("GET", "/v1/corporate/invoices/{b2b_invoice_id}");
    let by_number = w.get(&a.hr, &format!("{HR_INVOICES}/{number}")).await;
    assert_eq!(by_number.status, 200, "{}", by_number.body);
    assert_eq!(by_id.json()["data"], by_number.json()["data"]);
    let d = by_id.json()["data"].clone();
    assert_eq!(d["invoice_number"], json!(number));
    assert_eq!(d["corporate_order_id"], json!(order.to_string()));
    assert_eq!(d["status"], json!("issued"));
    assert_eq!(d["company"]["legal_name"], json!(legal_name));
    assert_eq!(d["company"]["npwp"], json!(npwp));
    assert_eq!(d["company"]["office_address"], json!("Jl. Uji No. 1"));
    assert_eq!(d["payment_term_days"], json!(14));
    assert_eq!(d["tax_treatment"], json!("taxable"));
    assert_eq!(d["tax_rate_bp"], json!(1_000));
    assert_eq!(
        d["bank_account"],
        json!({"bank_name": "Bank Contoh Uji", "account_holder": "PT Ruang Sehat Uji", "account_number": TEST_ACCOUNT})
    );
    let lines = d["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["quantity"], json!(4));
    assert_eq!(
        lines[0]["amount_idr"].as_i64().unwrap(),
        lines[0]["unit_price_idr"].as_i64().unwrap() * 4
    );
    assert_eq!(
        d["subtotal_idr"].as_i64().unwrap() + d["tax_idr"].as_i64().unwrap(),
        total
    );
    assert_eq!(d["total_idr"], json!(total));
    let issue = d["issue_date"].as_str().unwrap().replace('-', "");
    assert_eq!(&number[3..9], &issue[2..]);
    assert!(d["replaces"].is_null() && d["replaced_by"].is_null());
    // Margin dan harga rekanan tidak pernah ada (AB-13).
    assert!(
        !by_id.body.contains("margin") && !by_id.body.contains("partner"),
        "{}",
        by_id.body
    );

    // Unduh: PDF lampiran no-store berisi nomor, NPWP, status, pajak, dan rekening; E-12 tercatat sekali per unduhan.
    assert!(w.download_events(invoice).await.is_empty());
    let (status, headers, body) = w
        .get_raw(&a.hr, &format!("{HR_INVOICES}/{invoice}/document"))
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(header(&headers, "content-type"), Some("application/pdf"));
    assert_eq!(
        header(&headers, "content-disposition"),
        Some(format!("attachment; filename=\"invoice-{number}.pdf\"").as_str())
    );
    assert_eq!(header(&headers, "cache-control"), Some("no-store"));
    assert_eq!(header(&headers, "x-content-type-options"), Some("nosniff"));
    assert!(body.starts_with(b"%PDF-1.4"));
    let text = String::from_utf8_lossy(&body).into_owned();
    for s in [
        number.as_str(),
        npwp.as_str(),
        TEST_ACCOUNT,
        "Terbit",
        r"Pajak PPN \(10%\)",
        "Rincian tagihan",
    ] {
        assert!(text.contains(s), "{s}");
    }
    let (status, _, by_number_pdf) = w
        .get_raw(&a.hr, &format!("{HR_INVOICES}/{number}/document"))
        .await;
    assert_eq!(status, 200);
    assert!(by_number_pdf.starts_with(b"%PDF-1.4"));
    let downloads = w.download_events(invoice).await;
    assert_eq!(downloads.len(), 2);
    for e in &downloads {
        assert_eq!(e["event_code"], json!("e_12"));
        assert_eq!(e["object_id"], json!(invoice.to_string()));
    }
    audit_support::assert_corporate_events_clean(
        &downloads,
        &["e_12"],
        Some(&a.client.to_string()),
        &[&legal_name, &npwp, TEST_ACCOUNT, &number],
    );
}

// trace: US-1909 AC4 (negatif isolasi: ID atau nomor perusahaan lain = 404), AC3 (tanpa berkas dan tanpa E-12),
// ADR-028 butir 1, KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_company_gets_404_by_id_or_number_without_file_or_audit() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let (legal_name, npwp) = w.company_identity(a.client).await;
    let (_, invoice, number, _) = ordered_invoice(&w, &a.hr, 3).await;
    let unknown = w.get(&b.hr, &format!("{HR_INVOICES}/{}", new_id())).await;
    assert_eq!((unknown.status, rc(&unknown)), (404, "3001".into()));
    let unknown_message = unknown.json()["metadata"]["message"].clone();
    for path in [
        format!("{HR_INVOICES}/{invoice}"),
        format!("{HR_INVOICES}/{number}"),
        format!("{HR_INVOICES}/{invoice}/document"),
        format!("{HR_INVOICES}/{number}/document"),
        format!("{HR_INVOICES}/{}", number.to_lowercase()),
        format!("{HR_INVOICES}/bukan-invoice/document"),
    ] {
        let r = w.get(&b.hr, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path}: {}",
            r.body
        );
        assert_eq!(r.json()["metadata"]["message"], unknown_message, "{path}");
        assert!(
            r.header("content-type")
                .is_some_and(|c| c.starts_with("application/json")),
            "{path}"
        );
        for marker in [
            legal_name.as_str(),
            npwp.as_str(),
            number.as_str(),
            TEST_ACCOUNT,
        ] {
            assert!(!r.body.contains(marker), "{path}: {marker}");
        }
    }
    common::assert_gagal("GET", "/v1/corporate/invoices/{b2b_invoice_id}");
    // Daftar B tidak memuat invoice A; tidak ada catatan unduhan atas invoice A.
    let r = w.get(&b.hr, HR_INVOICES).await;
    assert_eq!(r.status, 200);
    assert!(!r.body.contains(&number), "{}", r.body);
    assert!(w.download_events(invoice).await.is_empty());
    // Tanpa token / token realm lain: 401.
    let r = common::request(w.addr, "GET", &format!("{HR_INVOICES}/{invoice}"), &[]).await;
    assert_eq!(r.status, 401);
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &a.hr)
    );
    let r = common::request(
        w.addr,
        "GET",
        &format!("{HR_INVOICES}/{invoice}/document"),
        &[&pasien],
    )
    .await;
    assert_eq!(r.status, 401);
    assert!(w.download_events(invoice).await.is_empty());
    // Parameter daftar tidak sah dan ID perusahaan yang diselipkan di kueri: 422.
    for q in [
        "?limit=0".to_string(),
        "?limit=101".to_string(),
        "?cursor=x".to_string(),
        format!("?corporate_client_id={}", a.client),
    ] {
        let r = w.get(&b.hr, &format!("{HR_INVOICES}{q}")).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{q}: {}", r.body);
    }
}

// trace: US-1909 AC5 ("Lewat jatuh tempo" sesudah akhir hari jatuh tempo WIB; akibat bagi pesanan [TIDAK DIKETAHUI]
// PT-63, TD-470), KEPUTUSAN-1322, KEPUTUSAN-1371
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn issued_invoice_reads_overdue_after_the_due_day_without_changing_the_order() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (order, invoice, number, _) = ordered_invoice(&w, &a.hr, 2).await;
    let d = w
        .get(&a.hr, &format!("{HR_INVOICES}/{invoice}"))
        .await
        .json()["data"]
        .clone();
    let parts: Vec<i32> = d["due_date"]
        .as_str()
        .unwrap()
        .split('-')
        .map(|p| p.parse().unwrap())
        .collect();
    let due = time::Date::from_calendar_date(
        parts[0],
        time::Month::try_from(u8::try_from(parts[1]).unwrap()).unwrap(),
        u8::try_from(parts[2]).unwrap(),
    )
    .unwrap();
    // 23:59:59 WIB hari jatuh tempo = masih Terbit; 00:00:00 WIB hari berikutnya = Lewat jatuh tempo.
    let clock = Arc::new(FixedClock::new(
        due.with_hms(16, 59, 59).unwrap().assume_utc(),
    ));
    let late = world_with_clock(Some(test_billing()), clock.clone()).await;
    let r = late.get(&a.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    assert_eq!(r.json()["data"]["status"], json!("issued"), "{}", r.body);
    clock.set(due.with_hms(17, 0, 0).unwrap().assume_utc());
    let r = late.get(&a.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    assert_eq!(r.json()["data"]["status"], json!("overdue"), "{}", r.body);
    let r = late.get(&a.hr, HR_INVOICES).await;
    assert_eq!(r.json()["data"]["items"][0]["status"], json!("overdue"));
    // Detail pesanan menampilkan status invoice yang sama; status pesanan tidak berubah (PT-63).
    let r = late.get(&a.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!(r.json()["data"]["invoice"]["status"], json!("overdue"));
    assert_eq!(r.json()["data"]["status"], json!("awaiting_payment"));
    let (status, _, pdf) = late
        .get_raw(&a.hr, &format!("{HR_INVOICES}/{number}/document"))
        .await;
    assert_eq!(status, 200);
    assert!(String::from_utf8_lossy(&pdf).contains("Lewat jatuh tempo"));
    // Status tersimpan tetap Terbit (tidak ada transisi yang dikarang); Keuangan melihat Lewat jatuh tempo.
    assert_eq!(w.invoice_state(invoice).await, ("issued".into(), 1));
    let finance = w.admin(&["finance"]).await;
    let r = late
        .admin_get(&finance, &format!("{INVOICES}?limit=100"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/corporate-invoices");
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let mine: Vec<&Value> = items
        .iter()
        .filter(|i| i["b2b_invoice_id"] == json!(invoice.to_string()))
        .collect();
    assert_eq!(mine.len(), 1, "{}", r.body);
    assert_eq!(mine[0]["status"], json!("overdue"));
    assert_eq!(mine[0]["corporate_client_id"], json!(a.client.to_string()));
    // Invoice Lewat jatuh tempo tetap dapat dibatalkan + diganti Keuangan.
    let r = late
        .admin_post(
            &finance,
            &format!("{INVOICES}/{invoice}/replacement"),
            &json!({"reason_code": "other"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("issued"));
}

// trace: daftar invoice Keuangan (TD-441): hanya sub-peran Keuangan, tanpa NPWP dan rekening, cursor berhalaman
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_lists_invoices_across_companies_without_terbatas_data() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (_, npwp) = w.company_identity(a.client).await;
    let (_, first, _, _) = ordered_invoice(&w, &a.hr, 1).await;
    let (_, second, _, _) = ordered_invoice(&w, &a.hr, 2).await;
    for roles in [&["super_admin"][..], &["verifier", "customer_service"][..]] {
        let sub = w.admin(roles).await;
        let r = w.admin_get(&sub, INVOICES).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
    }
    common::assert_gagal("GET", "/backoffice/v1/corporate-invoices");
    let r = w.get(&a.hr, INVOICES).await;
    assert_eq!(r.status, 401);
    let finance = w.admin(&["finance"]).await;
    // Berhalaman dua item lewat cursor sampai habis: tiap invoice muncul sekali, terbaru dulu (invoice test lain dengan jam
    // aplikasi digeser ikut terdaftar, jadi yang diuji urutan relatif kedua invoice ini).
    let mut seen: Vec<String> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let q = match &cursor {
            Some(c) => format!("{INVOICES}?limit=2&cursor={c}"),
            None => format!("{INVOICES}?limit=2"),
        };
        let r = w.admin_get(&finance, &q).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        assert!(!r.body.contains(&npwp) && !r.body.contains(TEST_ACCOUNT));
        let page = r.json()["data"].clone();
        let items = page["items"].as_array().unwrap();
        assert!(items.len() <= 2);
        for i in items {
            seen.push(i["b2b_invoice_id"].as_str().unwrap().to_string());
        }
        match page["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    let pos = |id: Uuid| {
        let s = id.to_string();
        let all: Vec<usize> = seen
            .iter()
            .enumerate()
            .filter(|(_, v)| **v == s)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(all.len(), 1, "{s} muncul {} kali", all.len());
        all[0]
    };
    assert!(pos(second) < pos(first));
    for q in ["?limit=0", "?cursor=x", "?status=issued"] {
        let r = w.admin_get(&finance, &format!("{INVOICES}{q}")).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{q}: {}", r.body);
    }
}

// trace: US-1909 AC6 (negatif kanal turunan, AB-87: baris invoice tidak menyebut peserta dan tidak dapat dikaitkan ke
// peserta), ADR-028 butir 3, ADR-029 butir 5
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invoice_lines_cannot_name_or_link_to_participants() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (_, invoice, _, _) = ordered_invoice(&w, &a.hr, 5).await;
    // Struktur: baris invoice hanya uraian paket, jumlah, dan harga; tanpa kolom atau FK menuju data orang.
    let cols: Vec<String> = sqlx::query_scalar!(
        r#"SELECT column_name::text AS "c!" FROM information_schema.columns
           WHERE table_schema = 'app' AND table_name = 'b2b_invoice_line' ORDER BY column_name"#
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(
        cols,
        [
            "amount_idr",
            "b2b_invoice_id",
            "created_at",
            "created_by",
            "description",
            "id",
            "line_no",
            "quantity",
            "unit_price_idr"
        ]
    );
    let fk_targets: Vec<String> = sqlx::query_scalar!(
        r#"SELECT DISTINCT confrelid::regclass::text AS "t!" FROM pg_constraint
           WHERE contype = 'f' AND conrelid IN ('app.b2b_invoice'::regclass, 'app.b2b_invoice_line'::regclass,
                                                 'app.b2b_invoice_status_event'::regclass,
                                                 'app.b2b_invoice_state'::regclass)
           ORDER BY 1"#
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert!(!fk_targets.is_empty());
    for t in &fk_targets {
        assert!(
            !t.contains("participant") && !t.contains("patient") && !t.contains("care_recipient"),
            "{fk_targets:?}"
        );
    }
    // Isi: baris di detail hanya kunci yang diizinkan; uraian = nama paket, tanpa nama atau email orang.
    let r = w.get(&a.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    let lines = r.json()["data"]["lines"].as_array().unwrap().clone();
    assert!(!lines.is_empty());
    for l in &lines {
        let mut keys: Vec<&str> = l.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "amount_idr",
                "description",
                "line_no",
                "quantity",
                "unit_price_idr"
            ]
        );
        assert!(
            l["description"]
                .as_str()
                .unwrap()
                .starts_with("Paket MCU Konfirmasi")
        );
    }
    assert!(!r.body.contains("@example.com"), "{}", r.body);
}

// trace: TD-443 (keputusan orkestrator Q3 = A: perusahaan terhapus = 409 3125 tanpa pembatalan dan tanpa pengganti; invoice
// lama tetap berlaku), KEPUTUSAN-1373, US-1909 AC2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replacement_for_a_soft_deleted_company_is_refused_without_effects() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (order, invoice, _, _) = ordered_invoice(&w, &a.hr, 2).await;
    let before = w.invoice_row(invoice).await;
    let events_before = w.events(a.client).await.len();
    let finance = w.admin(&["finance"]).await;
    let finance_id: Uuid =
        sqlx::query_scalar!("SELECT id FROM app.account WHERE idp_subject = $1", finance)
            .fetch_one(&w.app)
            .await
            .unwrap();
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), deleted_by = $2, delete_reason = 'uji TD-443' \
         WHERE id = $1",
        a.client,
        finance_id
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{invoice}/replacement"),
            &json!({"reason_code": "company_data_correction"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3125".into()), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["message"],
        json!(
            "Perusahaan sudah dihapus sehingga invoice tidak dapat diganti. Invoice lama tetap berlaku"
        )
    );
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement",
    );
    // Tanpa efek: invoice lama identik dan tetap Terbit v1, tanpa pengganti, tanpa job email baru, tanpa event audit.
    assert_eq!(w.invoice_row(invoice).await, before);
    assert_eq!(w.invoice_state(invoice).await, ("issued".into(), 1));
    assert_eq!(w.invoices_of(order).await, vec![invoice]);
    assert_eq!(w.invoice_jobs(invoice).await, 1);
    assert_eq!(w.events(a.client).await.len(), events_before);
}

// trace: TD-445 (nomor invoice, issue_date, dan due_date konsisten di sekitar tengah malam WIB, CHECK
// ck_b2b_invoice_invoice_number_date), KEPUTUSAN-1320, KEPUTUSAN-1322, ADR-017
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invoice_number_and_dates_follow_the_wib_day_around_midnight() {
    let base = world().await;
    let _g = base.rates(1_000).await;
    let a = base.company("active").await;
    // 31 Desember 2026 23:59:59,999999 WIB dan 1 Januari 2027 00:00:00 WIB (pergantian hari dan tahun).
    let cases = [
        (
            time::macros::datetime!(2026-12-31 16:59:59.999999 UTC),
            "IV-261231-",
            "2026-12-31",
            "2027-01-14",
        ),
        (
            time::macros::datetime!(2026-12-31 17:00:00 UTC),
            "IV-270101-",
            "2027-01-01",
            "2027-01-15",
        ),
    ];
    for (at, prefix, issue, due) in cases {
        let w = world_with_clock(Some(test_billing()), Arc::new(FixedClock::new(at))).await;
        let (_, invoice, number, _) = ordered_invoice(&w, &a.hr, 1).await;
        assert!(number.starts_with(prefix), "{at}: {number}");
        let row = sqlx::query!(
            r#"SELECT issue_date::text AS "issue!", due_date::text AS "due!", issued_at
               FROM app.b2b_invoice WHERE id = $1"#,
            invoice
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!((row.issue.as_str(), row.due.as_str()), (issue, due), "{at}");
        assert_eq!(row.issued_at, at);
        let d = w
            .get(&a.hr, &format!("{HR_INVOICES}/{invoice}"))
            .await
            .json()["data"]
            .clone();
        assert_eq!(
            (d["issue_date"].as_str(), d["due_date"].as_str()),
            (Some(issue), Some(due))
        );
    }
}
