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
//! bersamaan tidak menerbitkan invoice atau email kedua; invoice perusahaan lain tidak terlihat; sejak US-1909 AC7
//! (CR-057 Paket 4A) invoice terbit atas nama klinik tanpa rekening tujuan, juga tanpa rekening di konfigurasi; pembatalan + invoice pengganti oleh
//! Keuangan saja (sub-peran lain `403`, HR `401`) menjaga invoice lama tetap identik, dan pembatalan bersamaan hanya
//! menghasilkan satu pengganti. Rekening uji `TEST_ACCOUNT` adalah nomor dummy, bukan rekening sungguhan.
//!
//! CR-051 P4 (US-1906 AC1, AC1b-AC1e, AC2, AC4): jumlah peserta tidak lagi dari klien; ringkasan dan konfirmasi membawa
//! pilihan grup (atau semua peserta) dan sidik himpunan dari `POST /v1/corporate/order-participant-previews`. Peserta
//! sintetis (`Peserta Konfirmasi N`, email `@example.com`, tanpa NIK). Negatif: grup perusahaan lain (sendiri atau
//! dicampur) `404` di pratinjau/ringkasan/konfirmasi, grup terhapus `404`, grup kosong dan pilihan nol `422`, data
//! peserta diubah, keluar dari grup, peserta dihapus, atau anggota bertambah sejak pratinjau `409` `3131` tanpa pesanan
//! dan snapshot, sidik rekaan `3131`, daftar peserta pesanan perusahaan lain `404`.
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
const PREVIEWS: &str = "/v1/corporate/order-participant-previews";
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
    account: Uuid,
}

/// Satu grup peserta sintetis baru beserta anggotanya (CR-051 P4).
struct Roster {
    group: Uuid,
    members: Vec<Uuid>,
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
        Company {
            client,
            hr,
            account,
        }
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
        // CR-057 Paket 1B: klinik PKP sintetis (NPWP dummy nol), berlaku sekarang.
        sqlx::query!(
            "INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) \
             VALUES ($1, $2, true, '0000000000000000', now())",
            new_id(),
            partner,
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
        if *g {
            self.rate(rate_bp).await;
        } else {
            self.no_rate_is_refused().await;
            self.rate(rate_bp).await;
            self.missing_platform_tax_settings_are_refused().await;
            self.platform_tax().await;
            *g = true;
        }
        g
    }

    /// Profil pajak Ruang Sehat (PKP, NPWP dummy nol) dan biaya platform kena PPN yang berlaku sekarang, di-commit sekali
    /// oleh pemegang pertama [`RATES`] (deret bersama; aturan urutan sama dengan tarif, TD-380). Nilai sintetis.
    async fn platform_tax(&self) {
        sqlx::query!(
            "INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from) \
             VALUES ($1, true, '0000000000000000', now())",
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
             VALUES ($1, 'platform_fee', 'taxable', now())",
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    // trace: US-1926 AC1/AC2, KEPUTUSAN-1628 (pengaturan pajak belum lengkap -> 3122, tidak pernah 0% diam-diam)
    async fn missing_platform_tax_settings_are_refused(&self) {
        let effective: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.platform_tax_profile WHERE deleted_at IS NULL AND effective_from <= now()"#
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        assert_eq!(
            effective, 0,
            "prasyarat: belum ada profil pajak Ruang Sehat berlaku"
        );
        let a = self.company("active").await;
        let five = self.roster(&a, 5).await;
        let p = self
            .package(100_000, 1_000, (1, 50), Some("taxable"), true)
            .await;
        let r = self
            .preview(&a.hr, &p, &json!({"all_participants": true}))
            .await;
        assert_eq!((r.status, rc(&r)), (409, "3122".into()), "{}", r.body);
        let r = self
            .post(
                &a.hr,
                ORDERS,
                &confirm_body(&p, five.group, &new_id().to_string(), &"a".repeat(64)),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (409, "3122".into()), "{}", r.body);
        assert_eq!(self.orders_of(a.client).await, 0);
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
        let five = self.roster(&a, 5).await;
        for treatment in ["taxable", "exempt"] {
            let p = self
                .package(100_000, 1_000, (1, 50), Some(treatment), true)
                .await;
            let r = self
                .preview(&a.hr, &p, &json!({"all_participants": true}))
                .await;
            assert_eq!(
                (r.status, rc(&r)),
                (409, "3122".into()),
                "{treatment}: {}",
                r.body
            );
            let r = self
                .post(&a.hr, QUOTES, &group_body(&p, five.group, &"a".repeat(64)))
                .await;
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
                    &confirm_body(&p, five.group, &new_id().to_string(), &"a".repeat(64)),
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

    /// `n` peserta sintetis baru perusahaan `c` dalam satu grup baru (email `@example.com`, tanpa NIK).
    async fn roster(&self, c: &Company, n: i32) -> Roster {
        let group = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name) \
             VALUES ($1, $2, $2, $3, $4)",
            group,
            c.account,
            c.client,
            format!("Grup Konfirmasi {}", random_hex(6)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let members: Vec<Uuid> = (0..n).map(|_| new_id()).collect();
        let links: Vec<Uuid> = (0..n).map(|_| new_id()).collect();
        sqlx::query!(
            "INSERT INTO app.corporate_participant \
               (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date) \
             SELECT t.id, $2, $2, $3, 'Peserta Konfirmasi ' || t.ord, \
                    'konfirmasi-' || replace(t.id::text, '-', '') || '@example.com', DATE '1990-01-01' \
               FROM unnest($1::uuid[]) WITH ORDINALITY AS t(id, ord)",
            &members,
            c.account,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_participant_group_member \
               (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id) \
             SELECT t.link, $3, $3, $4, $5, t.id FROM unnest($1::uuid[], $2::uuid[]) AS t(id, link)",
            &members,
            &links,
            c.account,
            c.client,
            group,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Roster { group, members }
    }

    /// Pratinjau peserta paket `p` untuk pilihan `selection` (isian `participant_group_ids`/`all_participants`).
    async fn preview(&self, hr: &str, p: &Package, selection: &Value) -> Resp {
        let mut body = selection.clone();
        body["catalog_item_id"] = json!(p.offer.to_string());
        self.post(hr, PREVIEWS, &body).await
    }

    /// Sidik himpunan grup `group` dari pratinjau paket `p`.
    async fn set_version(&self, hr: &str, p: &Package, group: Uuid) -> String {
        let r = self
            .preview(
                hr,
                p,
                &json!({"participant_group_ids": [group.to_string()]}),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["participant_set_version"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// Isian ringkasan untuk `n` peserta baru perusahaan `c` (grup baru, sidik dari pratinjau).
    async fn quote_body(&self, c: &Company, p: &Package, n: i32) -> Value {
        let r = self.roster(c, n).await;
        let v = self.set_version(&c.hr, p, r.group).await;
        group_body(p, r.group, &v)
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

    /// Pesanan tanpa proyeksi status, tanpa harga terkunci, atau tanpa nomor pesanan (TD-573) (harus selalu 0: satu
    /// transaksi).
    async fn incomplete_orders_of(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_order o
                LEFT JOIN app.corporate_order_state s ON s.corporate_order_id = o.id
                LEFT JOIN app.corporate_order_price_lock l ON l.corporate_order_id = o.id
                LEFT JOIN app.corporate_order_number n ON n.corporate_order_id = o.id
               WHERE o.corporate_client_id = $1
                 AND (s.corporate_order_id IS NULL OR l.id IS NULL OR n.id IS NULL)"#,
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

/// Isian ringkasan untuk grup `group` dengan sidik himpunan `set_version` (tanpa pratinjau).
fn group_body(p: &Package, group: Uuid, set_version: &str) -> Value {
    json!({
        "catalog_item_id": p.offer.to_string(),
        "location_kind": "partner_site",
        "participant_group_ids": [group.to_string()],
        "participant_set_version": set_version,
    })
}

fn confirm_body(p: &Package, group: Uuid, quote_id: &str, version: &str) -> Value {
    let mut b = group_body(p, group, &"a".repeat(64));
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
    let roster = w.roster(&a, 8).await;
    let mut body = group_body(
        &p,
        roster.group,
        &w.set_version(&a.hr, &p, roster.group).await,
    );
    body["location_kind"] = json!("onsite");
    body["onsite_address"] = json!(format!("  {address}  "));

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
    // CR-057 Paket 1B (US-1906 AC1 Q3 = A, KEPUTUSAN-1624): ringkasan merinci harga klinik + biaya platform dan PPN
    // per pihak seperti invoice, dengan nama badan klinik sebagai penerbit. Data internal (ID harga/margin/profil
    // pajak, NPWP, status PKP mentah) tetap tidak keluar.
    assert_eq!(
        (
            &q["partner_unit_price_idr"],
            &q["platform_fee_unit_idr"],
            &q["issuer_name"]
        ),
        (&json!(100_000), &json!(10_000), &json!(p.partner_name))
    );
    assert_eq!(
        q["partner_tax"],
        json!({"status": "charged", "tax_base_idr": 1_000_000, "tax_idr": 110_000})
    );
    assert_eq!(
        q["platform_tax"],
        json!({"status": "charged", "tax_base_idr": 100_000, "tax_idr": 11_000})
    );
    let lower = r.body.to_lowercase();
    for leak in [
        "margin",
        "partner_service_price",
        "tax_profile",
        "npwp",
        "is_pkp",
    ] {
        assert!(
            !lower.contains(leak),
            "ringkasan membocorkan {leak}: {}",
            r.body
        );
    }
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
    // CR-057 Paket 1B (US-1926 AC2): PPN per pihak terkunci bersama harga, sama dengan ringkasan.
    let tl = sqlx::query!(
        "SELECT partner_is_pkp, platform_is_pkp, partner_tax_treatment, platform_tax_treatment, \
                partner_tax_base_idr, platform_tax_base_idr, partner_tax_idr, platform_tax_idr \
           FROM app.corporate_order_tax_lock WHERE corporate_order_id = $1",
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (
            tl.partner_is_pkp,
            tl.platform_is_pkp,
            tl.partner_tax_treatment.as_str(),
            tl.platform_tax_treatment.as_str()
        ),
        (true, true, "taxable", "taxable")
    );
    assert_eq!(
        (
            tl.partner_tax_base_idr,
            tl.platform_tax_base_idr,
            tl.partner_tax_idr,
            tl.platform_tax_idr
        ),
        (1_000_000, 100_000, 110_000, 11_000)
    );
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
                  (i.bank_name IS NULL AND i.bank_account_holder IS NULL AND i.bank_account_number IS NULL) AS "no_bank!",
                  s.partner_id AS "issuer_partner_id!", s.issuer_legal_name AS "issuer_legal_name!",
                  s.issuer_address AS "issuer_address!", s.issuer_npwp, s.created_by AS issuer_created_by,
                  ln.line_no, ln.description, ln.quantity, ln.unit_price_idr, ln.amount_idr,
                  (SELECT count(*) FROM app.b2b_invoice_line x WHERE x.b2b_invoice_id = i.id) AS "lines!"
             FROM app.b2b_invoice i
             JOIN app.corporate_order_price_lock l ON l.corporate_order_id = i.corporate_order_id
             JOIN app.corporate_client c ON c.id = i.corporate_client_id
             JOIN app.b2b_invoice_line ln ON ln.b2b_invoice_id = i.id
             LEFT JOIN app.b2b_invoice_issuer s ON s.b2b_invoice_id = i.id AND s.corporate_client_id = i.corporate_client_id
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
    // US-1909 AC1, AC7 (ADR-036 butir 3): tanpa rekening tujuan walau rekening transfer manual dikonfigurasi; klinik
    // harga terkunci disalin sebagai penerbit (nama badan, alamat lengkap, NPWP profil pajak terkunci).
    assert!(stored.no_bank, "invoice baru tanpa rekening tujuan");
    assert_eq!(stored.issuer_legal_name, p.partner_name);
    assert_eq!(
        stored.issuer_address,
        "Jl. Uji No. 2, Jakarta Selatan, DKI Jakarta"
    );
    assert_eq!(stored.issuer_npwp.as_deref(), Some("0000000000000000"));
    assert_eq!(stored.issuer_created_by, Some(a.account));
    let lock_partner: Uuid = sqlx::query_scalar!(
        "SELECT partner_id FROM app.corporate_order_price_lock WHERE corporate_order_id = $1",
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(stored.issuer_partner_id, lock_partner);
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
    // Klinik penerbit hanya ID-nya; tanpa rekening (US-1909 AC7).
    assert!(
        events[1].to_string().contains(&lock_partner.to_string()),
        "ID klinik penerbit tercatat: {}",
        events[1]
    );
    assert!(
        !events[1].to_string().contains("bank_account"),
        "tanpa rekening: {}",
        events[1]
    );
    common::assert_sukses("POST", "/v1/corporate/order-quotes");
    common::assert_sukses("POST", "/v1/corporate/orders");
}

// trace: US-1906 AC1, ADR-036 butir 3, review B-1 CR-057 Paket 1: PPN klinik yang tidak dikenakan tampil netral bagi HR;
// klinik bukan PKP dan layanan dibebaskan tidak dapat dibedakan dan respons tidak memuat kata PKP
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_pkp_and_exempt_partner_tax_look_the_same_to_hr() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let not_pkp = w
        .package(100_000, 1_000, (10, 50), Some("taxable"), false)
        .await;
    // Profil pajak klinik terbaru: bukan PKP (menggantikan profil PKP bawaan fixture).
    sqlx::query(
        "INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from) \
         SELECT $1, p.id, false, NULL, clock_timestamp() FROM app.partner p WHERE p.display_name = $2",
    )
    .bind(new_id())
    .bind(&not_pkp.partner_name)
    .execute(&w.app)
    .await
    .unwrap();
    let exempt = w
        .package(100_000, 1_000, (10, 50), Some("exempt"), false)
        .await;
    let roster = w.roster(&a, 10).await;
    let mut seen = Vec::new();
    for p in [&not_pkp, &exempt] {
        let body = group_body(
            p,
            roster.group,
            &w.set_version(&a.hr, p, roster.group).await,
        );
        let r = w.post(&a.hr, QUOTES, &body).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!r.body.to_lowercase().contains("pkp"), "{}", r.body);
        let q = r.json()["data"].clone();
        assert_eq!(
            q["partner_tax"],
            json!({"status": "not_charged", "tax_base_idr": 0, "tax_idr": 0})
        );
        // PPN Ruang Sehat atas biaya platform tetap dikenakan (perlakuan biaya kena PPN).
        assert_eq!(q["platform_tax"]["status"], "charged");
        seen.push(q["partner_tax"].clone());
    }
    assert_eq!(seen[0], seen[1]);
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
    let body = w.quote_body(&a, &p, 4).await;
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
    let body = w.quote_body(&a, &z, 4).await;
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
    let body = w.quote_body(&a, &p, 20).await;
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
    let other = confirm_from(&w.quote_body(&a, &p, 21).await, &q);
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
    let body = w.quote_body(&a, &p, 30).await;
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
    // Layanan bebas PPN: PPN klinik nol; biaya platform kena PPN sintetis (US-1926 AC1, perlakuan per jenis biaya), jadi
    // dasar = margin x ditagih dan tarif tetap dicatat.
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
        (
            &json!("taxable"),
            &json!(225_000),
            &json!(24_750),
            &json!(1_100)
        )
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
    let body = w.quote_body(&a, &p, 25).await;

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

    let b41 = w.quote_body(&a, &p, 41).await;
    let r = w.post(&a.hr, QUOTES, &b41).await;
    assert_eq!((r.status, rc(&r)), (409, "3121".into()), "{}", r.body);
    let q40 = w.quote(&a.hr, &w.quote_body(&a, &p, 40).await).await;
    assert_eq!(q40["billed_at_minimum"], json!(false));
    let r = w.post(&a.hr, ORDERS, &confirm_from(&b41, &q40)).await;
    assert_eq!((r.status, rc(&r)), (409, "3121".into()), "{}", r.body);

    // Layanan belum ditandai PPN: tersembunyi seperti paket yang tidak ada.
    let untagged = w.package(100_000, 1_000, (1, 40), None, true).await;
    let missing = Package {
        offer: new_id(),
        service_type: new_id(),
        service_name: String::new(),
        partner_name: String::new(),
    };
    let five = w.roster(&a, 5).await;
    for pkg in [&untagged, &missing] {
        let r = w
            .post(&a.hr, QUOTES, &group_body(pkg, five.group, &"a".repeat(64)))
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
        let r = w
            .preview(
                &a.hr,
                pkg,
                &json!({"participant_group_ids": [five.group.to_string()]}),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }

    // On-site tidak tersedia, alamat wajib/terlarang, jumlah dan ID tidak sah, field tidak dikenal: 422.
    let v = "a".repeat(64);
    let g = five.group.to_string();
    let cases = [
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "onsite", "onsite_address": "Jl. A", "participant_group_ids": [g], "participant_set_version": v}),
        json!({"catalog_item_id": untagged.offer.to_string(), "location_kind": "onsite", "participant_group_ids": [g], "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "onsite_address": "Jl. A", "participant_group_ids": [g], "participant_set_version": v}),
        json!({"catalog_item_id": "bukan-uuid", "location_kind": "partner_site", "participant_group_ids": [g], "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": [g], "participant_set_version": v, "corporate_client_id": a.client.to_string()}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "rumah", "participant_group_ids": [g], "participant_set_version": v}),
        // Pilihan peserta: jumlah dari klien tidak dikenal (AC1d), tanpa pilihan, keduanya, kosong, bukan UUID,
        // `false`, lebih dari 50 grup, sidik bukan sidik.
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": [g], "participant_set_version": v, "participant_count": 5}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "all_participants": true, "participant_group_ids": [g], "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": [], "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": ["bukan-uuid"], "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "all_participants": false, "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": (0..51).map(|_| new_id().to_string()).collect::<Vec<_>>(), "participant_set_version": v}),
        json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": [g], "participant_set_version": "bukan-sidik"}),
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
        .post(&a.hr, ORDERS, &json!({"catalog_item_id": p.offer.to_string(), "location_kind": "partner_site", "participant_group_ids": [g], "participant_set_version": v}))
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
    let body = w.quote_body(&a, &p, 10).await;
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

// trace: US-1909 AC1, AC7 (CR-057, ADR-036 butir 3): rekening transfer manual di konfigurasi tidak lagi syarat; tanpa
// rekening, konfirmasi dan invoice pengganti tetap terbit atas nama klinik tanpa rekening tujuan (dulu `3124`,
// KEPUTUSAN-1321), US-1906 AC2 (setiap pesanan terkonfirmasi punya invoice)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invoices_are_issued_without_a_configured_bank_account() {
    let _g = world().await.rates(1_100).await;
    let w = world_with(None).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let d = w.order(&a.hr, &w.quote_body(&a, &p, 10).await).await;
    let order: Uuid = d["corporate_order_id"].as_str().unwrap().parse().unwrap();
    let original: Uuid = d["invoice"]["b2b_invoice_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let finance = w.admin(&["finance"]).await;
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{original}/replacement"),
            &json!({"reason_code": "other"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement",
    );
    let invoices = w.invoices_of(order).await;
    assert_eq!(invoices.len(), 2);
    for id in invoices {
        let row = sqlx::query!(
            r#"SELECT (i.bank_name IS NULL AND i.bank_account_number IS NULL) AS "no_bank!",
                      s.issuer_legal_name AS "issuer!", i.payment_term_days
                 FROM app.b2b_invoice i
                 JOIN app.b2b_invoice_issuer s ON s.b2b_invoice_id = i.id
                WHERE i.id = $1"#,
            id
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert!(row.no_bank);
        assert_eq!(row.issuer, p.partner_name);
        assert_eq!(row.payment_term_days, 14);
        // TD-870: detail Keuangan menampilkan klinik penerbit dan tanpa rekening tujuan.
        let r = w.admin_get(&finance, &format!("{INVOICES}/{id}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["issuer_legal_name"], json!(p.partner_name));
        assert!(d["destination_bank_name"].is_null(), "{d}");
        assert!(d["destination_account_last4"].is_null(), "{d}");
    }
    common::assert_sukses("GET", "/backoffice/v1/corporate-invoices/{b2b_invoice_id}");
}

// trace: TD-872 butir 2, US-1909 AC1 (alamat klinik terpanjang yang diizinkan data master tetap tersalin sebagai penerbit;
// konfirmasi pesanan dan unduhan PDF tidak gagal), US-1906 AC2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn longest_clinic_address_is_copied_and_the_order_still_confirms() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    // Batas terpanjang data master rekanan (ck_partner_*_length): baris alamat 500 setelah btrim (ditambah spasi tepi),
    // kota 100, provinsi 100, kode pos 16. Data sintetis.
    let line = "A".repeat(500);
    let city = "K".repeat(100);
    let province = "P".repeat(100);
    let postal = "9".repeat(16);
    sqlx::query!(
        "UPDATE app.partner p SET address_line = $2, city_name = $3, province_name = $4, postal_code = $5 \
           FROM app.partner_service_offer o WHERE o.id = $1 AND p.id = o.partner_id",
        p.offer,
        format!("   {line}   "),
        city,
        province,
        postal,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let d = w.order(&a.hr, &w.quote_body(&a, &p, 10).await).await;
    let invoice: Uuid = d["invoice"]["b2b_invoice_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let expected = format!("{line}, {city}, {province} {postal}");
    assert_eq!(expected.chars().count(), 721);
    let stored = sqlx::query_scalar!(
        "SELECT issuer_address FROM app.b2b_invoice_issuer WHERE b2b_invoice_id = $1",
        invoice
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(stored, expected);
    let r = w.get(&a.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["issuer"]["address"], json!(expected));
    // Isolasi tenant (ADR-028, KU-03): HR perusahaan lain tidak melihat invoice ini maupun alamat penerbitnya.
    let other = w.company("active").await;
    let r = w.get(&other.hr, &format!("{HR_INVOICES}/{invoice}")).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(!r.body.contains(&line), "{}", r.body);
    let (status, _, body) = w
        .get_raw(&a.hr, &format!("{HR_INVOICES}/{invoice}/document"))
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert!(body.starts_with(b"%PDF-1.4"));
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
    let d = w.order(&a.hr, &w.quote_body(&a, &p, 12).await).await;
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
    let d = w.order(&a.hr, &w.quote_body(&a, &p, 5).await).await;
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
async fn ordered_invoice(w: &World, c: &Company, participants: i32) -> (Uuid, Uuid, String, i64) {
    let p = w
        .package(10_010, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let d = w
        .order(&c.hr, &w.quote_body(c, &p, participants).await)
        .await;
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
// KEPUTUSAN-1372; CR-057 Paket 4A (US-1909 AC1 invoice atas nama klinik dengan rincian per pihak, AC7 tanpa rekening)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_lists_opens_and_downloads_own_invoice_with_e12() {
    let w = world().await;
    let _g = w.rates(1_000).await;
    let a = w.company("active").await;
    let (legal_name, npwp) = w.company_identity(a.client).await;
    let (order, invoice, number, total) = ordered_invoice(&w, &a, 4).await;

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
    // US-1909 AC1: klinik penerbit (nama badan, alamat, NPWP) dan rincian per pihak dari harga terkunci: harga klinik
    // 10.010 + biaya platform 1.001 per peserta x 4; PPN 10% klinik 4.004, Ruang Sehat 400,4 -> 400.
    let issuer_name = sqlx::query_scalar!(
        "SELECT p.legal_name FROM app.corporate_order_price_lock l JOIN app.partner p ON p.id = l.partner_id \
         WHERE l.corporate_order_id = $1",
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        d["issuer"],
        json!({"legal_name": issuer_name, "address": "Jl. Uji No. 2, Jakarta Selatan, DKI Jakarta",
               "npwp": "0000000000000000"})
    );
    assert_eq!(
        d["breakdown"],
        json!({
            "partner_unit_price_idr": 10_010, "billed_participants": 4, "partner_amount_idr": 40_040,
            "platform_fee_unit_idr": 1_001, "platform_fee_amount_idr": 4_004,
            "partner_tax": {"status": "charged", "tax_idr": 4_004},
            "platform_tax": {"status": "charged", "tax_idr": 400}
        })
    );
    // US-1909 AC7: tanpa rekening tujuan dalam bentuk apa pun.
    assert!(d.get("bank_account").is_none(), "{d}");
    assert!(
        !by_id.body.contains(TEST_ACCOUNT) && !by_id.body.contains("bank"),
        "{}",
        by_id.body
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
    // Istilah margin dan alasan PPN (status PKP) tidak pernah ada (AB-13 pengecualian korporat, review B-1 CR-057).
    assert!(
        !by_id.body.contains("margin") && !by_id.body.to_lowercase().contains("pkp"),
        "{}",
        by_id.body
    );

    // Unduh: PDF lampiran no-store berisi nomor, NPWP, status, penerbit, dan PPN per pihak, tanpa rekening; E-12 tercatat
    // sekali per unduhan.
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
        issuer_name.as_str(),
        "Terbit",
        "Diterbitkan oleh",
        "Biaya platform Ruang Sehat",
        r"PPN klinik \(10%\)",
        "Rincian tagihan",
        "Dokumen ini bukan Faktur Pajak.",
    ] {
        assert!(text.contains(s), "{s}");
    }
    assert!(
        !text.contains(TEST_ACCOUNT) && !text.to_lowercase().contains("rekening"),
        "PDF tanpa rekening"
    );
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
    let (_, invoice, number, _) = ordered_invoice(&w, &a, 3).await;
    // CR-057 Paket 4A: klinik penerbit invoice A (nama badan dan alamat) juga tidak boleh bocor ke HR B.
    let issuer_name: String = sqlx::query_scalar!(
        "SELECT issuer_legal_name FROM app.b2b_invoice_issuer WHERE b2b_invoice_id = $1",
        invoice
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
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
            issuer_name.as_str(),
            "Jl. Uji No. 2",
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
    let (order, invoice, number, _) = ordered_invoice(&w, &a, 2).await;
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
    let (_, first, _, _) = ordered_invoice(&w, &a, 1).await;
    let (_, second, _, _) = ordered_invoice(&w, &a, 2).await;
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
    // CR-055: `status` kini filter sah (issued|paid|overdue|cancelled); nilai di luar itu dan parameter asing tetap 422.
    for q in [
        "?limit=0",
        "?cursor=x",
        "?status=draft",
        "?status=",
        "?company=x",
    ] {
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
    let (_, invoice, _, _) = ordered_invoice(&w, &a, 5).await;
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
    let (order, invoice, _, _) = ordered_invoice(&w, &a, 2).await;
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
        let (_, invoice, number, _) = ordered_invoice(&w, &a, 1).await;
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

// ---------------------------------------------------------------------------------------------------------------------
// TD-573 (KEPUTUSAN-1883): nomor pesanan PK-YYMMDD-XXXXXX.
// ---------------------------------------------------------------------------------------------------------------------

/// Nomor pesanan sah: `PK-` + 6 digit + `-` + 6 karakter alfabet 32 (tanpa I, L, O, U).
fn is_order_number(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() == 16
        && n.starts_with("PK-")
        && b[3..9].iter().all(u8::is_ascii_digit)
        && b[9] == b'-'
        && b[10..]
            .iter()
            .all(|c| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(c))
}

// trace: TD-573, KEPUTUSAN-1883 (nomor terbit bersama pesanan di transaksi konfirmasi, tanggal WIB jam database, tampil
// di daftar dan detail HR; ulangan KU-05 tidak menerbitkan nomor kedua; perusahaan lain tidak melihatnya)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn confirmed_order_gets_one_pk_number_shown_only_to_its_company() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(50_000, 500, (1, 100), Some("taxable"), false)
        .await;
    let body = w.quote_body(&a, &p, 4).await;
    let q = w.quote(&a.hr, &body).await;
    let confirm = confirm_from(&body, &q);
    let first = w.post(&a.hr, ORDERS, &confirm).await;
    assert_eq!(first.status, 201, "{}", first.body);
    let d = first.json()["data"].clone();
    let order: Uuid = d["corporate_order_id"].as_str().unwrap().parse().unwrap();
    let number = d["order_number"].as_str().unwrap().to_string();
    assert!(is_order_number(&number), "{number}");

    // Satu baris nomor, tenant pesanan, tanggal = tanggal WIB pesanan dibuat (jam database transaksi yang sama).
    let row = sqlx::query!(
        r#"SELECT n.order_number, n.corporate_client_id, n.created_by,
                  n.created_at = o.created_at AS "same_time!",
                  to_char(o.created_at AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') AS "day!"
           FROM app.corporate_order_number n JOIN app.corporate_order o ON o.id = n.corporate_order_id
           WHERE n.corporate_order_id = $1"#,
        order
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(row.len(), 1);
    assert_eq!(row[0].order_number, number);
    assert_eq!(row[0].corporate_client_id, a.client);
    assert_eq!(row[0].created_by, Some(a.account));
    assert!(row[0].same_time);
    assert_eq!(&number[3..9], row[0].day.as_str());

    // Ulangan konfirmasi (KU-05): pesanan dan nomor yang sama, tanpa baris nomor kedua.
    let again = w.post(&a.hr, ORDERS, &confirm).await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(again.json()["data"]["order_number"], json!(number));
    assert_eq!(w.incomplete_orders_of(a.client).await, 0);

    // Daftar dan detail HR perusahaan pemilik memuat nomor yang sama.
    let list = w.get(&a.hr, ORDERS).await;
    assert_eq!(list.status, 200, "{}", list.body);
    common::assert_sukses("GET", "/v1/corporate/orders");
    let items = list.json()["data"]["items"].as_array().unwrap().clone();
    let item = items
        .iter()
        .find(|i| i["corporate_order_id"] == json!(order.to_string()))
        .unwrap();
    assert_eq!(item["order_number"], json!(number));
    let detail = w.get(&a.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!(detail.status, 200, "{}", detail.body);
    common::assert_sukses("GET", "/v1/corporate/orders/{corporate_order_id}");
    assert_eq!(detail.json()["data"]["order_number"], json!(number));

    // Perusahaan lain: tidak ada di daftarnya, detail 404 tanpa nomor (ADR-028 butir 1, KU-03).
    let other = w.get(&b.hr, ORDERS).await;
    assert_eq!(other.status, 200, "{}", other.body);
    assert!(!other.body.contains(&number), "{}", other.body);
    let other = w.get(&b.hr, &format!("{ORDERS}/{order}")).await;
    assert_eq!(
        (other.status, rc(&other)),
        (404, "3001".into()),
        "{}",
        other.body
    );
    assert!(!other.body.contains(&number));
    common::assert_gagal("GET", "/v1/corporate/orders/{corporate_order_id}");
}

// trace: TD-573 (nomor unik global; aplikasi tidak dapat mengubah, menghapus, atau memindahkan nomor ke perusahaan lain)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn order_numbers_are_unique_immutable_and_bound_to_the_order_company() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(50_000, 500, (1, 100), Some("taxable"), false)
        .await;
    let d1 = w.order(&a.hr, &w.quote_body(&a, &p, 2).await).await;
    let d2 = w.order(&a.hr, &w.quote_body(&a, &p, 3).await).await;
    let (n1, n2) = (
        d1["order_number"].as_str().unwrap().to_string(),
        d2["order_number"].as_str().unwrap().to_string(),
    );
    assert_ne!(n1, n2);
    let o2: Uuid = d2["corporate_order_id"].as_str().unwrap().parse().unwrap();
    // Pesanan tanpa nomor milik A (baris fixture di transaksi yang di-ROLLBACK, bukan jalur produksi) untuk menguji
    // constraint satu per satu; setiap percobaan di savepoint sendiri.
    let mut tx = w.app.begin().await.unwrap();
    let bare = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                          location_kind, participant_count) \
         SELECT $1, created_by, corporate_client_id, partner_service_offer_id, partner_id, 'partner_site', 1 \
         FROM app.corporate_order WHERE id = $2",
        bare,
        o2,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let today: String = sqlx::query_scalar!(
        r#"SELECT to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') AS "d!""#
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    for (order, client, number, expected) in [
        // Nomor pesanan lain (UQ nomor global).
        (bare, a.client, n1.clone(), "uq_co_number_order_number"),
        // Nomor kedua untuk pesanan yang sudah bernomor (UQ pesanan).
        (
            o2,
            a.client,
            format!("PK-{today}-ZZZZZZ"),
            "uq_co_number_corporate_order_id",
        ),
        // Pesanan A dengan perusahaan B, atau pesanan yang tidak ada (FK komposit tenant).
        (
            bare,
            b.client,
            format!("PK-{today}-YYYYYY"),
            "fk_co_number_order_client",
        ),
        (
            new_id(),
            a.client,
            format!("PK-{today}-XXXXXX"),
            "fk_co_number_order_client",
        ),
        // Format salah dan tanggal tidak sama dengan tanggal WIB created_at (CHECK).
        (
            bare,
            a.client,
            format!("pk-{today}-XXXXXX"),
            "ck_co_number_order_number",
        ),
        (
            bare,
            a.client,
            format!("PK-{today}-XXXXXI"),
            "ck_co_number_order_number",
        ),
        (
            bare,
            a.client,
            "PK-000101-XXXXXX".into(),
            "ck_co_number_date",
        ),
    ] {
        let mut sp = sqlx::Connection::begin(&mut *tx).await.unwrap();
        let e = sqlx::query!(
            "INSERT INTO app.corporate_order_number (id, corporate_order_id, corporate_client_id, order_number) \
             VALUES ($1, $2, $3, $4)",
            new_id(),
            order,
            client,
            number,
        )
        .execute(&mut *sp)
        .await
        .unwrap_err();
        let name = e
            .as_database_error()
            .and_then(|d| d.constraint().map(str::to_owned))
            .unwrap_or_else(|| e.to_string());
        assert_eq!(name, expected, "{number}");
        sp.rollback().await.unwrap();
    }
    // Nomor sah untuk pesanan tanpa nomor diterima (kontrol positif), lalu semuanya dibatalkan.
    let mut sp = sqlx::Connection::begin(&mut *tx).await.unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_number (id, corporate_order_id, corporate_client_id, order_number) \
         VALUES ($1, $2, $3, $4)",
        new_id(),
        bare,
        a.client,
        format!("PK-{today}-WWWWWW"),
    )
    .execute(&mut *sp)
    .await
    .unwrap();
    sp.rollback().await.unwrap();
    tx.rollback().await.unwrap();
    // Role runtime tidak dapat mengubah atau menghapus nomor (kelas T, ADR-004).
    for sql in [
        "UPDATE app.corporate_order_number SET order_number = order_number",
        "DELETE FROM app.corporate_order_number",
    ] {
        let e = sqlx::raw_sql(sql).execute(&w.app).await.unwrap_err();
        assert!(e.to_string().contains("permission denied"), "{sql}: {e}");
    }
    let stored: String = sqlx::query_scalar!(
        "SELECT order_number FROM app.corporate_order_number WHERE corporate_order_id = $1",
        o2
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(stored, n2);
}

// ---------------------------------------------------------------------------------------------------------------------
// CR-051 P4 (US-1906 AC1, AC1b-AC1e, AC2, AC4): pilihan peserta grup, pratinjau, sidik himpunan, snapshot peserta.
// ---------------------------------------------------------------------------------------------------------------------

/// Peserta `id` ditambahkan ke grup `group` milik perusahaan `c`.
async fn add_member(w: &World, c: &Company, group: Uuid, id: Uuid) {
    sqlx::query!(
        "INSERT INTO app.corporate_participant_group_member \
           (id, created_by, updated_by, corporate_client_id, corporate_participant_group_id, corporate_participant_id) \
         VALUES ($1, $2, $2, $3, $4, $5)",
        new_id(),
        c.account,
        c.client,
        group,
        id,
    )
    .execute(&w.app)
    .await
    .unwrap();
}

async fn soft_delete(w: &World, c: &Company, table: &str, id: Uuid) {
    let done = match table {
        "corporate_participant" => sqlx::query!(
            "UPDATE app.corporate_participant SET deleted_at = now(), deleted_by = $2, \
               delete_reason = 'Uji hapus', version = version + 1 WHERE id = $1",
            id,
            c.account,
        )
        .execute(&w.app)
        .await
        .unwrap(),
        _ => sqlx::query!(
            "UPDATE app.corporate_participant_group SET deleted_at = now(), deleted_by = $2, \
               delete_reason = 'Uji hapus', version = version + 1 WHERE id = $1",
            id,
            c.account,
        )
        .execute(&w.app)
        .await
        .unwrap(),
    };
    assert_eq!(done.rows_affected(), 1);
}

async fn rename_participant(w: &World, id: Uuid, name: &str) {
    sqlx::query!(
        "UPDATE app.corporate_participant SET full_name = $2, version = version + 1, updated_at = now() WHERE id = $1",
        id,
        name,
    )
    .execute(&w.app)
    .await
    .unwrap();
}

fn groups_sel(groups: &[Uuid]) -> Value {
    json!({"participant_group_ids": groups.iter().map(Uuid::to_string).collect::<Vec<_>>()})
}

/// Isian ringkasan pilihan `sel` dengan sidik `version`.
fn sel_body(p: &Package, sel: &Value, version: &Value) -> Value {
    let mut b = sel.clone();
    b["catalog_item_id"] = json!(p.offer.to_string());
    b["location_kind"] = json!("partner_site");
    b["participant_set_version"] = version.clone();
    b
}

async fn snapshot_count(w: &World, order: &str) -> (i64, i64) {
    let order: Uuid = order.parse().unwrap();
    let r = sqlx::query!(
        r#"SELECT (SELECT count(*) FROM app.corporate_order_participant WHERE corporate_order_id = $1) AS "p!",
                  (SELECT count(*) FROM app.corporate_order_group_snapshot WHERE corporate_order_id = $1) AS "g!""#,
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    (r.p, r.g)
}

async fn snapshots_of(w: &World, client: Uuid) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_order_participant WHERE corporate_client_id = $1"#,
        client
    )
    .fetch_one(&w.app)
    .await
    .unwrap()
}

// trace: US-1906 AC1b (gabungan unik, orang di dua grup sekali, grup asal), AC1e (penanda minimal/maksimal), AC1d
// (jumlah dari server), AC2 (snapshot beku), KEPUTUSAN-1422 (kontak tersamar), CR-051 P4
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn preview_unions_groups_and_confirmation_freezes_the_participant_snapshot() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (6, 50), Some("taxable"), false)
        .await;
    let g1 = w.roster(&a, 3).await;
    let g2 = w.roster(&a, 2).await;
    // Orang di dua grup dihitung sekali; peserta terhapus dan peserta tanpa grup tidak ikut pilihan grup.
    add_member(&w, &a, g2.group, g1.members[0]).await;
    let gone = w.roster(&a, 1).await;
    add_member(&w, &a, g1.group, gone.members[0]).await;
    soft_delete(&w, &a, "corporate_participant", gone.members[0]).await;
    let loner = w.roster(&a, 1).await;
    let sel = groups_sel(&[g1.group, g2.group]);

    let r = w.preview(&a.hr, &p, &sel).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.headers
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case("cache-control") && v == "no-store")
    );
    let pv = r.json()["data"].clone();
    assert_eq!(pv["participant_count"], json!(5), "{pv}");
    assert_eq!(
        (
            &pv["min_participants"],
            &pv["max_participants"],
            &pv["count_status"]
        ),
        (&json!(6), &json!(50), &json!("below_minimum"))
    );
    assert_eq!(pv["groups"].as_array().unwrap().len(), 2);
    let items = pv["items"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    let shared = items
        .iter()
        .find(|i| i["corporate_participant_id"] == json!(g1.members[0].to_string()))
        .unwrap();
    assert_eq!(
        shared["group_names"].as_array().unwrap().len(),
        2,
        "{shared}"
    );
    assert!(
        shared["email_masked"]
            .as_str()
            .unwrap()
            .starts_with("k***@"),
        "{shared}"
    );
    assert!(
        !r.body.contains("konfirmasi-"),
        "kontak tidak tersamar: {}",
        r.body
    );
    assert!(!r.body.contains(&gone.members[0].to_string()));
    assert!(!r.body.contains(&loner.members[0].to_string()));

    // Halaman: limit 2 lalu cursor; urutan dan jumlah sama; sidik tidak berubah antar-halaman.
    let mut seen = Vec::new();
    let mut page = sel.clone();
    page["limit"] = json!(2);
    loop {
        let r = w.preview(&a.hr, &p, &page).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let d = r.json()["data"].clone();
        assert_eq!(d["participant_set_version"], pv["participant_set_version"]);
        for i in d["items"].as_array().unwrap() {
            seen.push(i["corporate_participant_id"].clone());
        }
        match d["next_cursor"].as_str() {
            Some(c) => page["cursor"] = json!(c),
            None => break,
        }
    }
    let first: Vec<Value> = items
        .iter()
        .map(|i| i["corporate_participant_id"].clone())
        .collect();
    assert_eq!(seen, first);
    // Semua peserta: termasuk peserta tanpa grup, tanpa peserta terhapus, sidik berbeda.
    let all = w
        .preview(&a.hr, &p, &json!({"all_participants": true}))
        .await
        .json()["data"]
        .clone();
    assert_eq!(all["participant_count"], json!(6), "{all}");
    assert_eq!(all["count_status"], json!("within_range"));
    assert_ne!(
        all["participant_set_version"],
        pv["participant_set_version"]
    );
    assert_eq!(all["groups"], json!([]));

    // Ringkasan dan konfirmasi dengan sidik pratinjau: jumlah 5 dari server, ditagih minimal 6.
    let body = sel_body(&p, &sel, &pv["participant_set_version"]);
    let q = w.quote(&a.hr, &body).await;
    assert_eq!(
        (
            &q["participant_count"],
            &q["billed_participants"],
            &q["participant_set_version"]
        ),
        (&json!(5), &json!(6), &pv["participant_set_version"])
    );
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let d = r.json()["data"].clone();
    let order = d["corporate_order_id"].as_str().unwrap().to_string();
    assert_eq!(d["participant_count"], json!(5));
    assert_eq!(d["participant_selection"]["kind"], json!("groups"), "{d}");
    assert_eq!(
        d["participant_selection"]["groups"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(snapshot_count(&w, &order).await, (5, 2));
    // Salinan sama dengan master saat konfirmasi; NIK tidak disalin (CR-051 §6, K-2 nonaktif).
    let copied: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_order_participant s
             JOIN app.corporate_participant m ON m.id = s.corporate_participant_id
            WHERE s.corporate_order_id = $1 AND s.full_name = m.full_name AND s.email IS NOT DISTINCT FROM m.email
              AND s.birth_date = m.birth_date AND s.nik_enc IS NULL AND s.nik_last4 IS NULL
              AND s.created_by = $2"#,
        order.parse::<Uuid>().unwrap(),
        a.account,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(copied, 5);
    // E-09 mencatat jumlah, bukan nama atau email peserta.
    let events = w.events(a.client).await;
    assert!(
        !events
            .iter()
            .any(|e| e.to_string().contains("Peserta Konfirmasi")
                || e.to_string().contains("@example.com")),
        "{events:?}"
    );

    // Master berubah sesudah konfirmasi: daftar peserta pesanan tetap salinan saat konfirmasi.
    rename_participant(&w, g1.members[1], "Nama Baru Sesudah Konfirmasi").await;
    add_member(&w, &a, g1.group, loner.members[0]).await;
    let path = format!("{ORDERS}/{order}/participants");
    let r = w.get(&a.hr, &path).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let list = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(list.len(), 5);
    assert!(
        !r.body.contains("Nama Baru") && !r.body.contains("konfirmasi-"),
        "{}",
        r.body
    );
    assert!(!r.body.contains(&loner.members[0].to_string()));
    let r = w.get(&a.hr, &format!("{path}?limit=2")).await;
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 2);
    assert_eq!(r.json()["data"]["has_more"], json!(true), "{}", r.body);
    let detail = w.get(&a.hr, &format!("{ORDERS}/{order}")).await.json()["data"].clone();
    assert_eq!(detail["participant_selection"], d["participant_selection"]);

    // Perusahaan lain: daftar peserta pesanan A = 404 yang sama dengan tidak ada; ID rusak = 404.
    let r = w.get(&b.hr, &path).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    assert!(!r.body.contains("Peserta Konfirmasi"));
    let r = w
        .get(&a.hr, &format!("{ORDERS}/{}/participants", new_id()))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .get(&a.hr, &format!("{ORDERS}/bukan-uuid/participants"))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w.get(&a.hr, &format!("{path}?cursor=bukan")).await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_sukses("POST", "/v1/corporate/order-participant-previews");
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/participants",
    );
}

// trace: US-1906 AC4 (daftar peserta berubah sejak pratinjau = 3131 tanpa efek), CR-051 P4, KEPUTUSAN-1221 (pola)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn membership_change_since_preview_is_refused_with_3131_without_effects() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let g = w.roster(&a, 3).await;
    let extra = w.roster(&a, 1).await;
    let sel = groups_sel(&[g.group]);
    let v1 = w.set_version(&a.hr, &p, g.group).await;

    // Anggota bertambah sesudah pratinjau: ringkasan 3131.
    add_member(&w, &a, g.group, extra.members[0]).await;
    let r = w.post(&a.hr, QUOTES, &sel_body(&p, &sel, &json!(v1))).await;
    assert_eq!((r.status, rc(&r)), (409, "3131".into()), "{}", r.body);

    // Pratinjau ulang lalu ringkasan; sebelum konfirmasi: data peserta diubah, anggota dihapus, peserta dihapus.
    for what in ["ubah data", "keluar dari grup", "peserta dihapus"] {
        let v = w.set_version(&a.hr, &p, g.group).await;
        let body = sel_body(&p, &sel, &json!(v));
        let q = w.quote(&a.hr, &body).await;
        match what {
            "ubah data" => rename_participant(&w, g.members[0], "Peserta Diubah").await,
            "keluar dari grup" => {
                sqlx::query!(
                    "UPDATE app.corporate_participant_group_member SET deleted_at = now(), deleted_by = $3, \
                       delete_reason = 'removed_from_group' \
                     WHERE corporate_participant_group_id = $1 AND corporate_participant_id = $2",
                    g.group,
                    g.members[1],
                    a.account,
                )
                .execute(&w.app)
                .await
                .unwrap();
            }
            _ => soft_delete(&w, &a, "corporate_participant", g.members[2]).await,
        }
        let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
        assert_eq!(
            (r.status, rc(&r)),
            (409, "3131".into()),
            "{what}: {}",
            r.body
        );
        assert_eq!(w.orders_of(a.client).await, 0, "{what}");
        assert_eq!(snapshots_of(&w, a.client).await, 0, "{what}");
        assert!(w.events(a.client).await.is_empty(), "{what}");
    }

    // Sidik rekaan berformat sah = 3131; pratinjau terbaru lalu konfirmasi berhasil dengan himpunan terbaru.
    let r = w
        .post(&a.hr, QUOTES, &sel_body(&p, &sel, &json!("0".repeat(64))))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3131".into()), "{}", r.body);
    let v = w.set_version(&a.hr, &p, g.group).await;
    let body = sel_body(&p, &sel, &json!(v));
    let d = w.order(&a.hr, &body).await;
    // Tersisa: anggota 0 (diubah) dan peserta tambahan; anggota 1 keluar, anggota 2 dihapus.
    assert_eq!(d["participant_count"], json!(2), "{d}");
    let order = d["corporate_order_id"].as_str().unwrap();
    assert_eq!(snapshot_count(&w, order).await, (2, 1));
    let r = w
        .get(&a.hr, &format!("{ORDERS}/{order}/participants"))
        .await;
    assert!(r.body.contains("Peserta Diubah"), "{}", r.body);
}

// trace: US-1906 AC1c (grup perusahaan lain = 404 untuk seluruh permintaan, grup terhapus = pilih ulang, grup kosong
// tidak dapat dipilih), KEPUTUSAN-1424, KU-03, KU-04, ADR-027
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_deleted_or_empty_groups_are_refused_without_effects() {
    let w = world().await;
    let _g = w.rates(1_100).await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let p = w
        .package(100_000, 1_000, (1, 100), Some("taxable"), false)
        .await;
    let mine = w.roster(&a, 2).await;
    let theirs = w.roster(&b, 2).await;
    let their_version = w.set_version(&b.hr, &p, theirs.group).await;

    // Grup B saja atau dicampur grup A: 404 3001 di pratinjau, ringkasan, dan konfirmasi; nama/peserta B tidak keluar.
    for sel in [
        groups_sel(&[theirs.group]),
        groups_sel(&[mine.group, theirs.group]),
    ] {
        let r = w.preview(&a.hr, &p, &sel).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
        assert!(!r.body.contains("Peserta Konfirmasi"), "{}", r.body);
        let body = sel_body(&p, &sel, &json!(their_version));
        let r = w.post(&a.hr, QUOTES, &body).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
        let mut c = body.clone();
        c["quote_id"] = json!(new_id().to_string());
        c["quote_version"] = json!("a".repeat(64));
        let r = w.post(&a.hr, ORDERS, &c).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }
    // Tidak ada grup sama sekali: 404 yang sama.
    let r = w.preview(&a.hr, &p, &groups_sel(&[new_id()])).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    // Grup terhapus sesudah pratinjau: 404 (pilih ulang).
    let v = w.set_version(&a.hr, &p, mine.group).await;
    let body = sel_body(&p, &groups_sel(&[mine.group]), &json!(v));
    let q = w.quote(&a.hr, &body).await;
    soft_delete(&w, &a, "corporate_participant_group", mine.group).await;
    let r = w.post(&a.hr, ORDERS, &confirm_from(&body, &q)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    let r = w.preview(&a.hr, &p, &groups_sel(&[mine.group])).await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Grup kosong: 422 empty_group; perusahaan tanpa peserta aktif + semua peserta: 422 empty_selection.
    let empty = w.roster(&a, 0).await;
    let r = w.preview(&a.hr, &p, &groups_sel(&[empty.group])).await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["code"],
        json!("empty_group"),
        "{}",
        r.body
    );
    let c = w.company("active").await;
    let r = w
        .preview(&c.hr, &p, &json!({"all_participants": true}))
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["code"],
        json!("empty_selection"),
        "{}",
        r.body
    );
    let r = w
        .post(
            &c.hr,
            QUOTES,
            &sel_body(
                &p,
                &json!({"all_participants": true}),
                &json!("a".repeat(64)),
            ),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Isian pratinjau tidak sah: 422 per isian.
    for bad in [
        json!({"catalog_item_id": p.offer.to_string()}),
        json!({"catalog_item_id": p.offer.to_string(), "all_participants": true, "limit": 0}),
        json!({"catalog_item_id": p.offer.to_string(), "all_participants": true, "limit": 101}),
        json!({"catalog_item_id": p.offer.to_string(), "all_participants": true, "cursor": "bukan"}),
        json!({"catalog_item_id": "bukan-uuid", "all_participants": true}),
        json!({"catalog_item_id": p.offer.to_string(), "all_participants": true, "corporate_client_id": b.client.to_string()}),
    ] {
        let r = w.post(&a.hr, PREVIEWS, &bad).await;
        assert_eq!(
            (r.status, rc(&r)),
            (422, "1001".into()),
            "{bad}: {}",
            r.body
        );
    }

    // Belum Aktif 403, tanpa token 401.
    let pending = w.company("pending_verification").await;
    let all = json!({"catalog_item_id": p.offer.to_string(), "all_participants": true});
    assert_eq!(w.post(&pending.hr, PREVIEWS, &all).await.status, 403);
    assert_eq!(
        common::request_json(w.addr, "POST", PREVIEWS, &[], &all)
            .await
            .status,
        401
    );
    assert_eq!(w.orders_of(a.client).await, 0);
    assert_eq!(snapshots_of(&w, a.client).await, 0);
    assert!(w.events(a.client).await.is_empty());
    assert!(w.events(b.client).await.is_empty());
}
