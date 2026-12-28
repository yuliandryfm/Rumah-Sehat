//! CR-047 Paket 2 "Kerangka pesanan korporat" (T1: isolasi tenant ADR-027/ADR-028, migrasi ADR-008): daftar dan
//! detail pesanan untuk HR (`GET /v1/corporate/orders`, `GET /v1/corporate/orders/{corporate_order_id}`) lewat proses
//! `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan), serta jalur tulis status UP-80
//! lewat `status_flow` (`corporate::api::record_corporate_order_status`), terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: pesanan perusahaan lain `404` `3001` identik dengan pesanan yang tidak ada dan tidak bocor di
//! daftar maupun detail (US-1904 AC3, KU-03); tanpa token, token realm lain, akun HR nonaktif, perusahaan Menunggu
//! verifikasi/Ditolak (`403`) dan Nonaktif (`401`); cursor dan limit tidak sah (`422`); transisi status di luar
//! UP-80 yang tertulis ditolak tanpa efek; proyeksi tidak dapat diikat ke perusahaan lain.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{CorrelationId, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    CorporateOrderStatus, OrderActor, OrderTransitionError, record_corporate_order_status,
};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const ORDERS: &str = "/v1/corporate/orders";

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

/// (akun, subjek Keycloak) HR realm `korporat` dengan keanggotaan di `client_id`.
async fn insert_hr(pool: &PgPool, client_id: Uuid, status: &str) -> (Uuid, String) {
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
    (account_id, subject)
}

/// Admin Ruang Sehat bersub-peran Keuangan; mengembalikan (akun, subjek).
async fn insert_admin(pool: &PgPool) -> (Uuid, String) {
    let id = new_id();
    let sub = format!("uji-admin-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        id,
        sub,
        format!("{sub}@example.com"),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'finance') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        id,
    )
    .execute(pool)
    .await
    .unwrap();
    (id, sub)
}

/// Pilihan layanan rekanan berjenis paket MCU; mengembalikan (pilihan layanan, rekanan, nama paket, nama rekanan).
async fn insert_offer(pool: &PgPool) -> (Uuid, Uuid, String, String) {
    let partner = new_id();
    let partner_name = format!("Klinik Uji {}", random_hex(4));
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
        partner,
        partner_name,
    )
    .execute(pool)
    .await
    .unwrap();
    let st = new_id();
    let service_name = format!("Paket MCU {}", random_hex(4));
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
        st,
        format!("mcu_{}", random_hex(4)),
        service_name,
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
    (offer, partner, service_name, partner_name)
}

/// Pesanan sintetis (baris `corporate_order` + status versi 1 lewat jalur tulis status) dalam satu transaksi.
async fn insert_order(
    pool: &PgPool,
    client: Uuid,
    hr_account: Uuid,
    offer: (Uuid, Uuid),
    onsite_address: Option<&str>,
    participants: i32,
) -> Uuid {
    let id = new_id();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                          location_kind, onsite_address, participant_count) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        id,
        hr_account,
        client,
        offer.0,
        offer.1,
        if onsite_address.is_some() {
            "onsite"
        } else {
            "partner_site"
        },
        onsite_address,
        participants,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let step = record_corporate_order_status(
        &mut tx,
        id,
        client,
        CorporateOrderStatus::AwaitingPayment,
        OrderActor::CorporateAdmin(hr_account),
        CorrelationId::new(),
    )
    .await
    .unwrap();
    assert_eq!(step.version, 1);
    tx.commit().await.unwrap();
    id
}

async fn transition(
    pool: &PgPool,
    order: Uuid,
    client: Uuid,
    to: CorporateOrderStatus,
    actor: OrderActor,
) -> Result<i32, OrderTransitionError> {
    let mut tx = pool.begin().await.unwrap();
    match record_corporate_order_status(&mut tx, order, client, to, actor, CorrelationId::new())
        .await
    {
        Ok(step) => {
            tx.commit().await.unwrap();
            Ok(step.version)
        }
        Err(e) => {
            tx.rollback().await.unwrap();
            Err(e)
        }
    }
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

/// Satu perusahaan Aktif dengan HR aktif.
struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

impl World {
    fn hr_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    async fn get(&self, hr: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.hr_bearer(hr)]).await
    }

    async fn company(&self, tag: &str) -> Company {
        let legal_name = format!("PT Pesanan {tag} {}", random_hex(4));
        let client = insert_client(&self.app, "active", &legal_name).await;
        let (hr_account, hr) = insert_hr(&self.app, client, "active").await;
        Company {
            client,
            hr_account,
            hr,
            legal_name,
        }
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["corporate_order_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: CR-047 Paket 2 (daftar + detail), US-1906 AC2 (Menunggu pembayaran), UP-80, US-1910 AC2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_lists_and_reads_own_orders_with_status_history() {
    let w = world().await;
    let a = w.company("A").await;
    let (offer, partner, service_name, partner_name) = insert_offer(&w.app).await;
    let first = insert_order(
        &w.app,
        a.client,
        a.hr_account,
        (offer, partner),
        Some("Jl. Kantor Uji No. 9"),
        25,
    )
    .await;
    let second = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 12).await;
    let (admin, _) = insert_admin(&w.app).await;
    assert_eq!(
        transition(
            &w.app,
            second,
            a.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            OrderActor::RsAdmin(admin),
        )
        .await,
        Ok(2)
    );

    let r = w.get(&a.hr, ORDERS).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let body = r.json();
    let items = body["data"]["items"].as_array().unwrap();
    assert_eq!(
        ids(&r),
        [second.to_string(), first.to_string()],
        "terbaru dulu"
    );
    assert_eq!(items[0]["status"], "paid_awaiting_schedule");
    assert_eq!(items[0]["location_kind"], "partner_site");
    assert_eq!(items[0]["participant_count"], 12);
    assert_eq!(items[1]["status"], "awaiting_payment");
    assert_eq!(items[1]["location_kind"], "onsite");
    assert_eq!(items[1]["service_name"], service_name.as_str());
    assert_eq!(items[1]["partner_name"], partner_name.as_str());
    assert_eq!(items[1]["package_kind"], "mass_mcu");
    assert_eq!(body["data"]["has_more"], false);
    assert!(body["data"]["next_cursor"].is_null());
    // Tanpa harga dan margin (harga terkunci dibuat Paket 3; AB-13).
    assert!(
        !r.body.contains("price") && !r.body.contains("margin"),
        "{}",
        r.body
    );
    common::assert_sukses("GET", "/v1/corporate/orders");

    let r = w.get(&a.hr, &format!("{ORDERS}/{second}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["corporate_order_id"], second.to_string());
    assert_eq!(d["status"], "paid_awaiting_schedule");
    assert!(d["onsite_address"].is_null());
    let history: Vec<&str> = d["status_history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["status"].as_str().unwrap())
        .collect();
    assert_eq!(history, ["awaiting_payment", "paid_awaiting_schedule"]);
    common::assert_sukses("GET", "/v1/corporate/orders/{corporate_order_id}");

    let r = w.get(&a.hr, &format!("{ORDERS}/{first}")).await;
    assert_eq!(r.json()["data"]["onsite_address"], "Jl. Kantor Uji No. 9");

    // Perusahaan tanpa pesanan: daftar kosong, bukan galat.
    let empty = w.company("Kosong").await;
    let r = w.get(&empty.hr, ORDERS).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(ids(&r).is_empty());
}

// trace: CR-047 Paket 2 (paginasi kursor, coding-standards §4 ADR-034 butir 3)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_pages_with_cursor_and_rejects_bad_parameters() {
    let w = world().await;
    let a = w.company("Halaman").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let mut created = Vec::new();
    for n in 1..=3 {
        created.push(insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, n).await);
    }
    created.reverse();
    let r = w.get(&a.hr, &format!("{ORDERS}?limit=2")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let page = r.json();
    assert_eq!(page["data"]["has_more"], true);
    let cursor = page["data"]["next_cursor"].as_str().unwrap().to_string();
    let r2 = w
        .get(&a.hr, &format!("{ORDERS}?limit=2&cursor={cursor}"))
        .await;
    assert_eq!(r2.status, 200, "{}", r2.body);
    assert_eq!(r2.json()["data"]["has_more"], false);
    let mut all = ids(&r);
    all.extend(ids(&r2));
    assert_eq!(all, created.iter().map(Uuid::to_string).collect::<Vec<_>>());

    for bad in [
        format!("{ORDERS}?limit=0"),
        format!("{ORDERS}?limit=101"),
        format!("{ORDERS}?cursor=bukan-kursor"),
        format!("{ORDERS}?corporate_client_id={}", a.client),
    ] {
        let r = w.get(&a.hr, &bad).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{bad}");
    }
}

/// Nomor pesanan `PK-<tanggal WIB hari ini>-<6 karakter acak>` untuk pesanan `order` (pola jalur konfirmasi,
/// KEPUTUSAN-1930; CHECK tanggal = tanggal WIB `created_at`). Mengembalikan nomornya.
async fn number_order(pool: &PgPool, order: Uuid, client: Uuid) -> String {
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
    .fetch_one(pool)
    .await
    .unwrap()
}

// trace: TD-910 (cari pesanan menurut nomor, TD-854), US-1904 AC3 dan KU-03 (isolasi tenant, negatif T1)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_finds_own_orders_by_number_and_never_another_companys() {
    let w = world().await;
    let a = w.company("Cari").await;
    let b = w.company("Cari Lain").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let a1 = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 3).await;
    let a2 = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 4).await;
    let unnumbered = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 5).await;
    let b1 = insert_order(&w.app, b.client, b.hr_account, (offer, partner), None, 6).await;
    let n1 = number_order(&w.app, a1, a.client).await;
    let n2 = number_order(&w.app, a2, a.client).await;
    let nb = number_order(&w.app, b1, b.client).await;

    // Nomor penuh dan akhiran berhuruf kecil (spasi di tepi dibuang) menemukan tepat pesanan itu.
    let r = w.get(&a.hr, &format!("{ORDERS}?q={n1}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(ids(&r), [a1.to_string()]);
    assert_eq!(r.json()["data"]["items"][0]["order_number"], n1.as_str());
    let tail = n2[10..].to_ascii_lowercase();
    let r = w.get(&a.hr, &format!("{ORDERS}?q=%20{tail}%20")).await;
    assert_eq!(ids(&r), [a2.to_string()], "{}", r.body);
    common::assert_sukses("GET", "/v1/corporate/orders");

    // Awalan bersama (tanggal hari ini) memuat semua pesanan bernomor A, terbaru dulu, berhalaman kursor yang
    // mempertahankan saringan; pesanan tanpa nomor dan pesanan B tidak pernah ikut.
    let prefix = &n1[..9];
    let p1 = w.get(&a.hr, &format!("{ORDERS}?q={prefix}&limit=1")).await;
    assert_eq!(ids(&p1), [a2.to_string()], "{}", p1.body);
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w
        .get(
            &a.hr,
            &format!("{ORDERS}?q={prefix}&limit=1&cursor={cursor}"),
        )
        .await;
    assert_eq!(ids(&p2), [a1.to_string()], "{}", p2.body);
    assert_eq!(p2.json()["data"]["has_more"], false);
    let all = w.get(&a.hr, ORDERS).await;
    assert!(ids(&all).contains(&unnumbered.to_string()));

    // Negatif isolasi: nomor pesanan B dicari HR A = daftar kosong 200 (sama dengan nomor yang tidak ada), tanpa bocor.
    let foreign = w.get(&a.hr, &format!("{ORDERS}?q={nb}")).await;
    assert_eq!(foreign.status, 200, "{}", foreign.body);
    assert!(ids(&foreign).is_empty());
    assert!(!foreign.body.contains(&b1.to_string()) && !foreign.body.contains(&nb));
    let missing = w.get(&a.hr, &format!("{ORDERS}?q=PK-000000-000000")).await;
    assert_eq!(foreign.json()["data"], missing.json()["data"]);
    // Pembanding positif: B menemukan pesanannya sendiri.
    let own = w.get(&b.hr, &format!("{ORDERS}?q={nb}")).await;
    assert_eq!(ids(&own), [b1.to_string()]);

    // Negatif isian: karakter pola, karakter di luar nomor, dan lebih dari 16 karakter = 422 1001 tanpa data.
    for bad in ["PK%25", "PK_1", "PK%2026", "PK-261220-7K3QXPX", "%C3%847K3"] {
        let r = w.get(&a.hr, &format!("{ORDERS}?q={bad}")).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{bad}");
        assert!(!r.body.contains(&n1), "{bad}");
    }
    common::assert_gagal("GET", "/v1/corporate/orders");
}

fn counts(r: &Resp) -> serde_json::Value {
    r.json()["data"]["status_counts"].clone()
}

// trace: TD-854 (tab status daftar pesanan, TD-501), KEPUTUSAN-2521 pola jumlah, US-1904 AC3 dan KU-03 (negatif T1)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_filters_orders_by_status_with_company_wide_counts_only() {
    let w = world().await;
    let a = w.company("Tab").await;
    let b = w.company("Tab Lain").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let (admin, _) = insert_admin(&w.app).await;
    let waiting = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 3).await;
    let paid = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 4).await;
    let paid_too = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 5).await;
    for o in [paid, paid_too] {
        assert_eq!(
            transition(
                &w.app,
                o,
                a.client,
                CorporateOrderStatus::PaidAwaitingSchedule,
                OrderActor::RsAdmin(admin),
            )
            .await,
            Ok(2)
        );
    }
    let n_paid = number_order(&w.app, paid, a.client).await;
    // Pesanan B yang Lunas: tidak pernah ikut daftar maupun jumlah A.
    let theirs = insert_order(&w.app, b.client, b.hr_account, (offer, partner), None, 9).await;
    assert_eq!(
        transition(
            &w.app,
            theirs,
            b.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            OrderActor::RsAdmin(admin),
        )
        .await,
        Ok(2)
    );
    let expected_a = serde_json::json!({
        "total": 3, "awaiting_payment": 1, "paid_awaiting_schedule": 2, "scheduled": 0,
        "completed": 0, "cancelled": 0, "closed_manually": 0
    });

    // Tanpa saringan: semua pesanan A dan jumlah seluruh perusahaan A.
    let all = w.get(&a.hr, ORDERS).await;
    assert_eq!(all.status, 200, "{}", all.body);
    assert_eq!(counts(&all), expected_a);
    common::assert_sukses("GET", "/v1/corporate/orders");

    // Saringan status: hanya status itu, terbaru dulu; jumlah tetap seluruh perusahaan (tidak ikut saringan).
    let r = w
        .get(&a.hr, &format!("{ORDERS}?status=paid_awaiting_schedule"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(ids(&r), [paid_too.to_string(), paid.to_string()]);
    assert_eq!(counts(&r), expected_a);
    let r = w
        .get(&a.hr, &format!("{ORDERS}?status=awaiting_payment"))
        .await;
    assert_eq!(ids(&r), [waiting.to_string()], "{}", r.body);
    let r = w.get(&a.hr, &format!("{ORDERS}?status=scheduled")).await;
    assert!(ids(&r).is_empty(), "{}", r.body);
    assert_eq!(counts(&r), expected_a);

    // Saringan status berhalaman kursor yang mempertahankan saringan.
    let p1 = w
        .get(
            &a.hr,
            &format!("{ORDERS}?status=paid_awaiting_schedule&limit=1"),
        )
        .await;
    assert_eq!(ids(&p1), [paid_too.to_string()], "{}", p1.body);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w
        .get(
            &a.hr,
            &format!("{ORDERS}?status=paid_awaiting_schedule&limit=1&cursor={cursor}"),
        )
        .await;
    assert_eq!(ids(&p2), [paid.to_string()], "{}", p2.body);
    assert_eq!(p2.json()["data"]["has_more"], false);
    assert_eq!(counts(&p2), expected_a);

    // Gabungan status + nomor: keduanya harus cocok.
    let r = w
        .get(
            &a.hr,
            &format!("{ORDERS}?status=paid_awaiting_schedule&q={n_paid}"),
        )
        .await;
    assert_eq!(ids(&r), [paid.to_string()], "{}", r.body);
    let r = w
        .get(
            &a.hr,
            &format!("{ORDERS}?status=awaiting_payment&q={n_paid}"),
        )
        .await;
    assert!(ids(&r).is_empty(), "{}", r.body);

    // Negatif isolasi: jumlah dan daftar A tidak memuat pesanan B; B melihat jumlahnya sendiri saja.
    for r in [
        &all,
        &w.get(&a.hr, &format!("{ORDERS}?status=paid_awaiting_schedule"))
            .await,
    ] {
        assert!(!r.body.contains(&theirs.to_string()));
        assert!(!r.body.contains(&b.client.to_string()));
    }
    let own = w
        .get(&b.hr, &format!("{ORDERS}?status=paid_awaiting_schedule"))
        .await;
    assert_eq!(ids(&own), [theirs.to_string()]);
    assert_eq!(counts(&own)["total"], 1);
    assert_eq!(counts(&own)["paid_awaiting_schedule"], 1);
    // Perusahaan tanpa pesanan: semua jumlah nol.
    let empty = w.company("Tab Kosong").await;
    let r = w
        .get(&empty.hr, &format!("{ORDERS}?status=awaiting_payment"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(counts(&r)["total"], 0);

    // Negatif isian: status di luar UP-80, mirip injeksi, berulang, kosong, atau sangat panjang = 422 1001 tanpa data.
    let long = "a".repeat(4096);
    for bad in [
        "status=paid".to_string(),
        "status=AWAITING_PAYMENT".to_string(),
        "status=awaiting_payment%27%20OR%20%271%27%3D%271".to_string(),
        "status=awaiting_payment&status=scheduled".to_string(),
        "status=".to_string(),
        format!("status={long}"),
    ] {
        let r = w.get(&a.hr, &format!("{ORDERS}?{bad}")).await;
        assert_eq!(r.status, 422, "{}: {}", &bad[..bad.len().min(40)], r.body);
        assert_eq!(rc(&r), "1001");
        assert!(!r.body.contains(&waiting.to_string()));
        assert!(r.json()["data"]["status_counts"].is_null());
    }
    common::assert_gagal("GET", "/v1/corporate/orders");
}

// trace: US-1904 AC3, KU-03, ADR-028 butir 1 (isolasi tenant), CR-047 Paket 2 (negatif T1)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_company_order_is_not_found_and_not_leaked() {
    let w = world().await;
    let a = w.company("Penyerang").await;
    let b = w.company("Korban").await;
    let (offer, partner, service_name, _) = insert_offer(&w.app).await;
    let mine = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 5).await;
    let theirs = insert_order(
        &w.app,
        b.client,
        b.hr_account,
        (offer, partner),
        Some("Jl. Rahasia Korban No. 7"),
        40,
    )
    .await;

    let foreign = w.get(&a.hr, &format!("{ORDERS}/{theirs}")).await;
    let unknown = w.get(&a.hr, &format!("{ORDERS}/{}", new_id())).await;
    let malformed = w.get(&a.hr, &format!("{ORDERS}/bukan-uuid")).await;
    for (label, r) in [
        ("milik B", &foreign),
        ("tidak ada", &unknown),
        ("bukan UUID", &malformed),
    ] {
        assert_eq!(r.status, 404, "{label}: {}", r.body);
        assert_eq!(rc(r), "3001", "{label}");
        assert_eq!(r.json()["data"], serde_json::json!({}), "{label}");
    }
    assert_eq!(
        foreign.body, unknown.body,
        "tidak dapat dibedakan dari pesanan yang tidak ada"
    );
    for marker in [
        theirs.to_string(),
        b.client.to_string(),
        b.legal_name.clone(),
        "Jl. Rahasia Korban".to_string(),
    ] {
        assert!(!foreign.body.contains(&marker), "bocor {marker}");
    }

    let list = w.get(&a.hr, ORDERS).await;
    assert_eq!(ids(&list), [mine.to_string()]);
    assert!(!list.body.contains(&theirs.to_string()));
    assert!(!list.body.contains("Jl. Rahasia Korban"));
    // Pembanding positif: B melihat pesanannya sendiri (bukti objek B benar-benar ada), tanpa pesanan A.
    let own = w.get(&b.hr, &format!("{ORDERS}/{theirs}")).await;
    assert_eq!(own.status, 200, "{}", own.body);
    assert_eq!(own.json()["data"]["service_name"], service_name.as_str());
    let list_b = w.get(&b.hr, ORDERS).await;
    assert_eq!(ids(&list_b), [theirs.to_string()]);
}

// trace: US-1905 AC4 pola (perusahaan tidak Aktif), ADR-011, ADR-027, coding-standards §7.3 skenario 1-4
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_wrong_realm_and_inactive_callers_are_rejected() {
    let w = world().await;
    let a = w.company("Sah").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let order = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 3).await;
    let detail = format!("{ORDERS}/{order}");
    let (_, admin_sub) = insert_admin(&w.app).await;
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub)
    );
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    for path in [ORDERS, detail.as_str()] {
        assert_eq!(
            common::request(w.addr, "GET", path, &[]).await.status,
            401,
            "{path}"
        );
        let r = common::request(w.addr, "GET", path, &[&admin]).await;
        assert_eq!(r.status, 401, "admin {path}: {}", r.body);
        assert!(!r.body.contains(&order.to_string()));
        assert_eq!(
            common::request(w.addr, "GET", path, &[&pasien])
                .await
                .status,
            401,
            "{path}"
        );
    }
    for (status, expected, label) in [
        ("pending_verification", 403, "Menunggu verifikasi"),
        ("rejected", 403, "Ditolak"),
        ("inactive", 401, "Nonaktif"),
    ] {
        let client = insert_client(&w.app, status, &format!("PT {label} {}", random_hex(3))).await;
        let (_, hr) = insert_hr(&w.app, client, "active").await;
        for path in [ORDERS, detail.as_str()] {
            let r = w.get(&hr, path).await;
            assert_eq!(r.status, expected, "{label} {path}: {}", r.body);
            assert!(!r.body.contains(&order.to_string()), "{label}");
        }
    }
    let (_, inactive_hr) = insert_hr(&w.app, a.client, "inactive").await;
    for path in [ORDERS, detail.as_str()] {
        assert_eq!(w.get(&inactive_hr, path).await.status, 401, "{path}");
    }
}

// trace: UP-80 (transisi lengkap setelah PT-63), ADR-008 butir 2-3, AB-36; KEPUTUSAN-1162, KEPUTUSAN-1164, TD-350
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_write_path_allows_only_documented_up80_transitions() {
    let w = world().await;
    let a = w.company("Status").await;
    let b = w.company("Lain").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let (admin, _) = insert_admin(&w.app).await;
    let order = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 8).await;
    let s = CorporateOrderStatus::AwaitingPayment;
    let history = |pool: PgPool| async move {
        sqlx::query_scalar!(
            "SELECT to_status FROM app.corporate_order_status_event WHERE corporate_order_id = $1 ORDER BY version",
            order,
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };

    let hr = OrderActor::CorporateAdmin(a.hr_account);
    let fin = OrderActor::RsAdmin(admin);

    // Pesanan tidak lahir dua kali; Terjadwal sebelum Lunas tidak sah (AB-83); Selesai belum punya transisi maupun
    // pelaku (PT-63), jadi ditolak tabel pelaku lebih dulu (gagal-tertutup). Dibatalkan hanya lewat use case pembatalan
    // pesanan yang ikut membatalkan invoice (US-1920, KEPUTUSAN-1434; `corporate_order_cancel.rs`), jadi jalur tulis
    // publik ini menolaknya untuk semua pelaku.
    for (to, actor) in [(s, hr), (CorporateOrderStatus::Scheduled, fin)] {
        assert_eq!(
            transition(&w.app, order, a.client, to, actor).await,
            Err(OrderTransitionError::NotAllowed),
            "{to:?}"
        );
    }
    for to in [
        CorporateOrderStatus::Completed,
        CorporateOrderStatus::Cancelled,
    ] {
        for actor in [hr, fin, OrderActor::System] {
            assert_eq!(
                transition(&w.app, order, a.client, to, actor).await,
                Err(OrderTransitionError::ActorNotAllowed),
                "{to:?} {actor:?}"
            );
        }
    }
    assert_eq!(history(w.app.clone()).await, ["awaiting_payment"]);
    // Status tidak dapat ditulis atas nama perusahaan lain: pesanan tidak ditemukan dari sudut B, tanpa efek.
    assert_eq!(
        transition(
            &w.app,
            order,
            b.client,
            s,
            OrderActor::CorporateAdmin(b.hr_account)
        )
        .await,
        Err(OrderTransitionError::OrderNotFound)
    );
    assert_eq!(
        transition(
            &w.app,
            order,
            b.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            fin
        )
        .await,
        Err(OrderTransitionError::OrderNotFound)
    );
    assert_eq!(history(w.app.clone()).await, ["awaiting_payment"]);

    assert_eq!(
        transition(
            &w.app,
            order,
            a.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            fin
        )
        .await,
        Ok(2)
    );
    assert_eq!(
        transition(
            &w.app,
            order,
            a.client,
            CorporateOrderStatus::Scheduled,
            fin
        )
        .await,
        Ok(3)
    );
    assert_eq!(
        transition(&w.app, order, a.client, s, hr).await,
        Err(OrderTransitionError::NotAllowed)
    );
    assert_eq!(
        history(w.app.clone()).await,
        ["awaiting_payment", "paid_awaiting_schedule", "scheduled"]
    );
    let state = sqlx::query!(
        "SELECT status, version, corporate_client_id FROM app.corporate_order_state WHERE corporate_order_id = $1",
        order,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (
            state.status.as_str(),
            state.version,
            state.corporate_client_id
        ),
        ("scheduled", 3, a.client)
    );
}

/// Baris `corporate_order` saja (tanpa status), untuk menguji versi 1 jalur tulis status.
async fn insert_order_row(
    pool: &PgPool,
    client: Uuid,
    hr_account: Uuid,
    offer: (Uuid, Uuid),
) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                          location_kind, participant_count) \
         VALUES ($1, $2, $3, $4, $5, 'partner_site', 5)",
        id,
        hr_account,
        client,
        offer.0,
        offer.1,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn event_count(pool: &PgPool, order: Uuid) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_order_status_event WHERE corporate_order_id = $1"#,
        order,
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

// trace: review CR-047 Paket 2 (code C1, keamanan CATATAN-1); ADR-028 butir 1; KEPUTUSAN-1164
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_write_path_rejects_wrong_client_on_new_order() {
    let w = world().await;
    let a = w.company("Pemilik").await;
    let b = w.company("Lain").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let ap = CorporateOrderStatus::AwaitingPayment;
    // Baris milik A, status versi 1 diminta atas nama B: tidak ditemukan (bukan kalah bersaing), nol baris riwayat.
    let fresh = insert_order_row(&w.app, a.client, a.hr_account, (offer, partner)).await;
    assert_eq!(
        transition(
            &w.app,
            fresh,
            b.client,
            ap,
            OrderActor::CorporateAdmin(b.hr_account)
        )
        .await,
        Err(OrderTransitionError::OrderNotFound)
    );
    assert_eq!(
        transition(
            &w.app,
            new_id(),
            a.client,
            ap,
            OrderActor::CorporateAdmin(a.hr_account)
        )
        .await,
        Err(OrderTransitionError::OrderNotFound)
    );
    assert_eq!(event_count(&w.app, fresh).await, 0);
    // Pesanan yang sudah berstatus pun tidak dapat dilanjutkan atas nama perusahaan lain.
    let (admin, _) = insert_admin(&w.app).await;
    assert_eq!(
        transition(
            &w.app,
            fresh,
            a.client,
            ap,
            OrderActor::CorporateAdmin(a.hr_account)
        )
        .await,
        Ok(1)
    );
    assert_eq!(
        transition(
            &w.app,
            fresh,
            b.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            OrderActor::RsAdmin(admin)
        )
        .await,
        Err(OrderTransitionError::OrderNotFound)
    );
    assert_eq!(event_count(&w.app, fresh).await, 1);
}

// trace: review CR-047 Paket 2 (code C1, keamanan CATATAN-1); US-1906 AC2 (HR perusahaan mengonfirmasi); ADR-028
// butir 1; KEPUTUSAN-1164
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_write_path_rejects_cross_tenant_or_non_hr_creator() {
    let w = world().await;
    let a = w.company("Pelaku").await;
    let b = w.company("Penyusup").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let (admin, _) = insert_admin(&w.app).await;
    let ap = CorporateOrderStatus::AwaitingPayment;
    let fresh = insert_order_row(&w.app, a.client, a.hr_account, (offer, partner)).await;
    // HR B tidak boleh menulis status pesanan A walau perusahaan yang dikirim benar (bukan anggota aktif A).
    assert_eq!(
        transition(
            &w.app,
            fresh,
            a.client,
            ap,
            OrderActor::CorporateAdmin(b.hr_account)
        )
        .await,
        Err(OrderTransitionError::ActorNotAllowed)
    );
    // Pesanan baru hanya oleh HR perusahaan itu, bukan admin atau sistem.
    for actor in [OrderActor::RsAdmin(admin), OrderActor::System] {
        assert_eq!(
            transition(&w.app, fresh, a.client, ap, actor).await,
            Err(OrderTransitionError::ActorNotAllowed),
            "{actor:?}"
        );
    }
    assert_eq!(event_count(&w.app, fresh).await, 0);
    assert_eq!(
        transition(
            &w.app,
            fresh,
            a.client,
            ap,
            OrderActor::CorporateAdmin(a.hr_account)
        )
        .await,
        Ok(1)
    );
}

// trace: review CR-047 Paket 2 (keamanan CATATAN-1); US-1910 AC2/AC6 (Keuangan, disetujui orang kedua), US-1922 AC1
// (sistem boleh ke Lunas, CR-057 Paket 3), US-1911 AC1
// (pihak penjadwal PT-63 [TIDAK DIKETAHUI], gagal-tertutup ke admin Ruang Sehat); KEPUTUSAN-1164
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_write_path_rejects_hr_or_system_marking_paid_or_scheduled() {
    let w = world().await;
    let a = w.company("Bayar").await;
    let (offer, partner, _, _) = insert_offer(&w.app).await;
    let (admin, _) = insert_admin(&w.app).await;
    let order = insert_order(&w.app, a.client, a.hr_account, (offer, partner), None, 5).await;
    // Sistem boleh ke Lunas sejak CR-057 Paket 3 (pelunasan payment gateway setelah cek status DOKU, US-1922 AC1;
    // `domain::only_documented_actors_may_move_an_order`); HR tetap ditolak.
    assert_eq!(
        transition(
            &w.app,
            order,
            a.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            OrderActor::CorporateAdmin(a.hr_account)
        )
        .await,
        Err(OrderTransitionError::ActorNotAllowed)
    );
    assert_eq!(event_count(&w.app, order).await, 1);
    assert_eq!(
        transition(
            &w.app,
            order,
            a.client,
            CorporateOrderStatus::PaidAwaitingSchedule,
            OrderActor::RsAdmin(admin)
        )
        .await,
        Ok(2)
    );
    for actor in [OrderActor::CorporateAdmin(a.hr_account), OrderActor::System] {
        assert_eq!(
            transition(
                &w.app,
                order,
                a.client,
                CorporateOrderStatus::Scheduled,
                actor
            )
            .await,
            Err(OrderTransitionError::ActorNotAllowed),
            "{actor:?}"
        );
    }
    assert_eq!(event_count(&w.app, order).await, 2);
}
