//! Paket 2 Web Korporat (T1: isolasi tenant ADR-027/ADR-028): kerangka member area HR `GET /v1/corporate/me` (TD-500)
//! dan ringkasan Beranda `GET /v1/corporate/home-summary` (KEPUTUSAN-1439, isi ringkasan disetujui user "A"
//! 2026-12-07) lewat proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan) terhadap
//! PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test
//! GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: angka perusahaan lain tidak pernah ikut dihitung dan tidak bocor (KU-03, ADR-028 butir 1);
//! ID perusahaan lain di query diabaikan; tanpa token, token realm lain, akun HR nonaktif, keanggotaan dicabut;
//! perusahaan Menunggu verifikasi/Ditolak (`me` 200, ringkasan `403`) dan Nonaktif (`401` `2004`).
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
use foundation::{Clock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

const ME: &str = "/v1/corporate/me";
const SUMMARY: &str = "/v1/corporate/home-summary";
/// Total harga terkunci satu pesanan fixture: 10 peserta x Rp110.000 + PPN 11% (pola harness isolasi).
const ORDER_TOTAL: i64 = 1_221_000;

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

/// (akun, subjek Keycloak, keanggotaan) HR realm `korporat` dengan keanggotaan di `client_id`.
async fn insert_hr(
    pool: &PgPool,
    client_id: Uuid,
    status: &str,
    full_name: Option<&str>,
) -> (Uuid, String, Uuid) {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now(), $5)",
        account_id,
        subject,
        format!("{subject}@example.com"),
        status,
        full_name,
    )
    .execute(pool)
    .await
    .unwrap();
    let member = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        member,
        account_id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    (account_id, subject, member)
}

/// Rekanan, paket, pilihan layanan, harga, margin, dan tarif PPN sintetis untuk harga terkunci; baris harga, margin, dan
/// tarif dihapus lunak supaya tidak tampil di katalog dan tidak menjadi tarif berlaku bersama (pola harness isolasi).
struct Offer {
    offer: Uuid,
    partner: Uuid,
    price: Uuid,
    margin: Uuid,
    rate: Uuid,
}

async fn insert_offer(pool: &PgPool) -> Offer {
    let (partner, st, offer, price, margin, rate) =
        (new_id(), new_id(), new_id(), new_id(), new_id(), new_id());
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
        partner,
        format!("Klinik Beranda {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
        st,
        format!("mcu_{}", random_hex(4)),
        format!("Paket MCU Beranda {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
        offer,
        partner,
        st,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture beranda')",
        price,
        offer,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture beranda')",
        margin,
        partner,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, 'ppn', 1100, now(), now(), 'fixture beranda')",
        rate,
    )
    .execute(pool)
    .await
    .unwrap();
    Offer {
        offer,
        partner,
        price,
        margin,
        rate,
    }
}

/// Pesanan Menunggu pembayaran (status versi 1) dengan harga terkunci 10 peserta, dibuat `days_ago` hari lalu.
async fn insert_order(pool: &PgPool, client: Uuid, hr: Uuid, o: &Offer, days_ago: i64) -> Uuid {
    let at = SystemClock.now() - Duration::days(days_ago);
    insert_order_at(pool, client, hr, o, at).await
}

/// Seperti [`insert_order`], dengan waktu dibuat `created_at` persis (uji batas tahun WIB).
async fn insert_order_at(
    pool: &PgPool,
    client: Uuid,
    hr: Uuid,
    o: &Offer,
    created_at: OffsetDateTime,
) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_at, created_by, corporate_client_id, partner_service_offer_id, \
                                          partner_id, location_kind, participant_count) \
         VALUES ($1, $2, $3, $4, $5, $6, 'partner_site', 10)",
        id,
        created_at,
        hr,
        client,
        o.offer,
        o.partner,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_status_event \
             (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
        new_id(),
        id,
        hr,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
         VALUES ($1, 'awaiting_payment', 1, $2)",
        id,
        client,
    )
    .execute(pool)
    .await
    .unwrap();
    let mut tax_tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_price_lock \
             (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, service_name, \
              partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, margin_type, \
              margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
              billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
              partner_tax_idr, platform_tax_idr, total_idr) \
         VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Beranda', 'Klinik Beranda', $7, 100000, $8, 'percent', \
                 1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, \
                 1221000)",
        new_id(),
        hr,
        id,
        new_id(),
        o.offer,
        o.partner,
        o.price,
        o.margin,
        o.rate,
    )
    .execute(&mut *tax_tx)
    .await
    .unwrap();
    common::fixture_tax_lock(&mut tax_tx, id).await;
    tax_tx.commit().await.unwrap();
    id
}

/// Memajukan status pesanan satu versi langsung di tabel (riwayat + proyeksi); hanya untuk menyiapkan data hitungan.
async fn advance_order(pool: &PgPool, order: Uuid, from: &str, to: &str, version: i32) {
    sqlx::query!(
        "INSERT INTO app.corporate_order_status_event \
             (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, 'system', $6)",
        new_id(),
        order,
        version,
        from,
        to,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.corporate_order_state SET status = $2, version = $3 WHERE corporate_order_id = $1",
        order,
        to,
        version,
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Invoice Terbit untuk `order` dengan tanggal terbit `issue_offset` hari dari hari ini (WIB), jatuh tempo +14 hari.
/// Mengembalikan (ID, nomor).
async fn insert_invoice(
    pool: &PgPool,
    client: Uuid,
    hr: Uuid,
    order: Uuid,
    issue_offset: i32,
) -> (Uuid, String) {
    insert_invoice_with(pool, client, hr, order, issue_offset, true).await
}

/// Seperti [`insert_invoice`]; `with_line = false` membuat invoice tanpa baris (skema tidak mewajibkan baris, TD-574).
async fn insert_invoice_with(
    pool: &PgPool,
    client: Uuid,
    hr: Uuid,
    order: Uuid,
    issue_offset: i32,
    with_line: bool,
) -> (Uuid, String) {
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
    if with_line {
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                               unit_price_idr, amount_idr) \
             VALUES ($1, $2, $3, 1, 'Baris Invoice Beranda', 10, 110000, 1100000)",
            new_id(),
            hr,
            id,
        )
        .execute(pool)
        .await
        .unwrap();
    }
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

async fn cancel_invoice(pool: &PgPool, invoice: Uuid) {
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_status_event \
             (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
         VALUES ($1, $2, 2, 'issued', 'cancelled', 'other', 'system', $3)",
        new_id(),
        invoice,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.b2b_invoice_state SET status = 'cancelled', version = 2 WHERE b2b_invoice_id = $1",
        invoice,
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_participant(pool: &PgPool, client: Uuid, hr: Uuid, deleted: bool) {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_participant \
           (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date) \
         VALUES ($1, $2, $2, $3, 'Peserta Beranda', $4, DATE '1990-01-01')",
        id,
        hr,
        client,
        format!("beranda-{}@example.com", id.simple()),
    )
    .execute(pool)
    .await
    .unwrap();
    if deleted {
        sqlx::query!(
            "UPDATE app.corporate_participant SET deleted_at = now(), deleted_by = $2, \
               delete_reason = 'Uji hapus', version = version + 1 \
             WHERE id = $1",
            id,
            hr,
        )
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn insert_group(pool: &PgPool, client: Uuid, hr: Uuid, deleted: bool) {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_participant_group (id, created_by, updated_by, corporate_client_id, name) \
         VALUES ($1, $2, $2, $3, $4)",
        id,
        hr,
        client,
        format!("Grup Beranda {}", random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    if deleted {
        sqlx::query!(
            "UPDATE app.corporate_participant_group SET deleted_at = now(), deleted_by = $2, \
               delete_reason = 'Uji hapus', version = version + 1 \
             WHERE id = $1",
            id,
            hr,
        )
        .execute(pool)
        .await
        .unwrap();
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

impl World {
    async fn get(&self, sub: &str, path: &str) -> Resp {
        let bearer = format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        );
        common::request(self.addr, "GET", path, &[&bearer]).await
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn data(r: &Resp) -> Value {
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    r.json()["data"].clone()
}

/// Perusahaan Aktif berisi data Beranda: HR bernama + HR kedua aktif + HR undangan + HR nonaktif; 4 pesanan tahun ini
/// (2 Menunggu pembayaran berinvoice: satu lewat jatuh tempo, satu belum; 1 Lunas, menunggu jadwal; 1 Dibatalkan) dan 1
/// pesanan tahun lalu; invoice Dibatalkan tidak dihitung; 3 peserta aktif + 1 terhapus; 2 grup aktif + 1 terhapus.
struct Seeded {
    hr_sub: String,
    legal_name: String,
    overdue_number: String,
    upcoming_number: String,
    cancelled_number: String,
}

async fn seed_company(w: &World, tag: &str) -> Seeded {
    let legal_name = format!("PT Beranda {tag} {}", random_hex(4));
    let client = insert_client(&w.app, "active", &legal_name).await;
    let (hr, hr_sub, _) = insert_hr(&w.app, client, "active", Some("Rina Kartika")).await;
    insert_hr(&w.app, client, "active", Some("Agus Pratama")).await;
    insert_hr(&w.app, client, "pending_activation", None).await;
    insert_hr(&w.app, client, "inactive", Some("HR Nonaktif")).await;
    let o = insert_offer(&w.app).await;

    let overdue = insert_order(&w.app, client, hr, &o, 0).await;
    let (_, overdue_number) = insert_invoice(&w.app, client, hr, overdue, -20).await;
    let upcoming = insert_order(&w.app, client, hr, &o, 0).await;
    let (_, upcoming_number) = insert_invoice(&w.app, client, hr, upcoming, -1).await;
    let paid = insert_order(&w.app, client, hr, &o, 0).await;
    advance_order(
        &w.app,
        paid,
        "awaiting_payment",
        "paid_awaiting_schedule",
        2,
    )
    .await;
    let cancelled = insert_order(&w.app, client, hr, &o, 0).await;
    let (cancelled_invoice, cancelled_number) =
        insert_invoice(&w.app, client, hr, cancelled, -2).await;
    cancel_invoice(&w.app, cancelled_invoice).await;
    advance_order(&w.app, cancelled, "awaiting_payment", "cancelled", 2).await;
    // Pesanan tahun lalu: ikut hitungan status, tidak ikut nilai pesanan tahun ini.
    let last_year = insert_order(&w.app, client, hr, &o, 400).await;
    advance_order(
        &w.app,
        last_year,
        "awaiting_payment",
        "paid_awaiting_schedule",
        2,
    )
    .await;
    advance_order(&w.app, last_year, "paid_awaiting_schedule", "scheduled", 3).await;

    for deleted in [false, false, false, true] {
        insert_participant(&w.app, client, hr, deleted).await;
    }
    for deleted in [false, false, true] {
        insert_group(&w.app, client, hr, deleted).await;
    }
    Seeded {
        hr_sub,
        legal_name,
        overdue_number,
        upcoming_number,
        cancelled_number,
    }
}

// trace: KEPUTUSAN-1439 (dasbor Beranda), ringkasan "A" (perlu tindakan + ringkasan), BR-143 (tanpa hasil pemeriksaan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn summary_counts_only_the_callers_company() {
    let w = world().await;
    let a = seed_company(&w, "A").await;
    let b = seed_company(&w, "B").await;

    let r = w.get(&a.hr_sub, SUMMARY).await;
    let d = data(&r);
    common::assert_sukses("GET", "/v1/corporate/home-summary");
    let unpaid = &d["unpaid_invoices"];
    assert_eq!(unpaid["count"], 2, "{}", r.body);
    assert_eq!(unpaid["total_idr"], 2 * ORDER_TOTAL);
    assert_eq!(unpaid["overdue_count"], 1);
    let items = unpaid["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    // Jatuh tempo terdekat dulu: invoice lewat jatuh tempo (terbit 20 hari lalu) di depan.
    assert_eq!(items[0]["invoice_number"], a.overdue_number.as_str());
    assert_eq!(items[0]["status"], "overdue");
    assert_eq!(items[1]["invoice_number"], a.upcoming_number.as_str());
    assert_eq!(items[1]["status"], "issued");
    assert_eq!(unpaid["nearest_due_date"], items[0]["due_date"]);
    assert_eq!(items[0]["total_idr"], ORDER_TOTAL);
    assert_eq!(items[0]["service_name"], "Baris Invoice Beranda");
    assert!(
        !r.body.contains(&a.cancelled_number),
        "invoice Dibatalkan tidak tampil"
    );

    assert_eq!(d["orders"]["awaiting_payment"], 2);
    assert_eq!(d["orders"]["paid_awaiting_schedule"], 1);
    assert_eq!(d["orders"]["scheduled"], 1);
    assert_eq!(d["orders"]["completed"], 0);
    assert_eq!(d["orders"]["cancelled"], 1);
    // Tahun ini: Menunggu pembayaran x2 + Lunas x1; Dibatalkan dan pesanan tahun lalu tidak dihitung.
    assert_eq!(d["order_value_this_year"]["total_idr"], 3 * ORDER_TOTAL);
    let as_of = d["as_of_date"].as_str().unwrap();
    assert_eq!(
        d["order_value_this_year"]["year"]
            .as_i64()
            .unwrap()
            .to_string(),
        as_of[..4]
    );
    assert_eq!(d["participants"]["active_count"], 3);
    assert_eq!(d["participants"]["group_count"], 2);
    // HR aktif: dua akun aktif; undangan dan akun nonaktif tidak dihitung.
    assert_eq!(d["hr_team"]["active_count"], 2);

    // Tidak ada data perusahaan B, dan tidak ada data pribadi atau kesehatan di ringkasan.
    for leak in [
        &b.legal_name,
        &b.overdue_number,
        &b.upcoming_number,
        &a.legal_name,
    ] {
        assert!(!r.body.contains(leak.as_str()), "{leak}");
    }
    for forbidden in [
        "email",
        "phone",
        "birth_date",
        "full_name",
        "result",
        "diagnos",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}");
    }

    // B melihat angkanya sendiri saja (pembanding: data kedua perusahaan identik bentuknya, nomor berbeda).
    let rb = w.get(&b.hr_sub, SUMMARY).await;
    let db = data(&rb);
    assert_eq!(db["unpaid_invoices"]["count"], 2);
    assert_eq!(db["participants"]["active_count"], 3);
    for leak in [&a.overdue_number, &a.upcoming_number] {
        assert!(!rb.body.contains(leak.as_str()), "{leak}");
    }
}

// trace: ADR-028 butir 1 (perusahaan dari sesi, bukan permintaan), KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn company_id_in_query_is_ignored() {
    let w = world().await;
    let a = seed_company(&w, "Q-A").await;
    let victim_name = format!("PT Korban {}", random_hex(4));
    let victim = insert_client(&w.app, "active", &victim_name).await;
    let (victim_hr, _, victim_member) = insert_hr(&w.app, victim, "active", Some("Korban")).await;
    for _ in 0..5 {
        insert_participant(&w.app, victim, victim_hr, false).await;
    }
    for path in [ME, SUMMARY] {
        let plain = w.get(&a.hr_sub, path).await;
        let injected = w
            .get(
                &a.hr_sub,
                &format!("{path}?corporate_client_id={victim}&corporate_member_id={victim_member}"),
            )
            .await;
        assert_eq!(injected.status, 200, "{path}: {}", injected.body);
        assert_eq!(data(&plain), data(&injected), "{path}");
        assert!(!injected.body.contains(&victim_name), "{path}");
        assert!(!injected.body.contains(&victim.to_string()), "{path}");
    }
    let d = data(&w.get(&a.hr_sub, SUMMARY).await);
    assert_eq!(d["participants"]["active_count"], 3);
}

// trace: TD-500 (kartu perusahaan + identitas HR), US-1901 AC6 (perusahaan belum Aktif melihat profilnya sendiri)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn me_returns_company_and_hr_name_for_every_reachable_status() {
    let w = world().await;
    let a = seed_company(&w, "ME").await;
    let r = w.get(&a.hr_sub, ME).await;
    let d = data(&r);
    common::assert_sukses("GET", "/v1/corporate/me");
    assert_eq!(d["company"]["legal_name"], a.legal_name.as_str());
    assert_eq!(d["company"]["status"], "active");
    assert_eq!(d["hr"]["full_name"], "Rina Kartika");
    // Tanpa email, tanpa ID perusahaan/akun.
    assert!(!r.body.contains("@example.com"));
    assert!(!r.body.contains("corporate_client_id"));

    for (status, expected) in [
        ("pending_verification", "pending_verification"),
        ("rejected", "rejected"),
    ] {
        let name = format!("PT Status {status} {}", random_hex(3));
        let client = insert_client(&w.app, status, &name).await;
        let (_, sub, _) = insert_hr(&w.app, client, "active", None).await;
        let d = data(&w.get(&sub, ME).await);
        assert_eq!(d["company"]["legal_name"], name.as_str(), "{status}");
        assert_eq!(d["company"]["status"], expected);
        // HR undangan tanpa nama: kosong, bukan dikarang.
        assert!(d["hr"]["full_name"].is_null(), "{status}");
    }
}

// trace: KEPUTUSAN-1439 (perusahaan belum Aktif tetap Beranda lama), US-1916 AC2, KU-10, ADR-027 butir 2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_other_realm_and_non_active_callers_are_refused() {
    let w = world().await;
    let a = seed_company(&w, "NEG").await;
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, "uji-admin-beranda")
    );
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien-beranda")
    );
    for path in [ME, SUMMARY] {
        assert_eq!(
            common::request(w.addr, "GET", path, &[]).await.status,
            401,
            "{path}"
        );
        for h in [&admin, &pasien] {
            let r = common::request(w.addr, "GET", path, &[h]).await;
            assert_eq!(r.status, 401, "{path}: {}", r.body);
            assert!(!r.body.contains(&a.legal_name));
        }
    }
    for status in ["pending_verification", "rejected"] {
        let client = insert_client(&w.app, status, &format!("PT {status} {}", random_hex(3))).await;
        let (_, sub, _) = insert_hr(&w.app, client, "active", Some("HR Belum Aktif")).await;
        let r = w.get(&sub, SUMMARY).await;
        assert_eq!(r.status, 403, "{status}: {}", r.body);
        assert_eq!(rc(&r), "2003", "{status}");
    }
    let inactive_name = format!("PT Nonaktif {}", random_hex(3));
    let inactive = insert_client(&w.app, "inactive", &inactive_name).await;
    let (_, sub, _) = insert_hr(&w.app, inactive, "active", Some("HR Nonaktif")).await;
    for path in [ME, SUMMARY] {
        let r = w.get(&sub, path).await;
        assert_eq!(r.status, 401, "{path}: {}", r.body);
        assert_eq!(rc(&r), "2004", "{path}");
        assert!(!r.body.contains(&inactive_name));
    }
    // Akun HR nonaktif dan keanggotaan dicabut di perusahaan Aktif.
    let client = insert_client(&w.app, "active", &format!("PT Cabut {}", random_hex(3))).await;
    let (_, inactive_hr, _) = insert_hr(&w.app, client, "inactive", Some("HR Nonaktif")).await;
    let (revoked_account, revoked_hr, member) =
        insert_hr(&w.app, client, "active", Some("HR Dicabut")).await;
    sqlx::query!(
        "UPDATE app.corporate_member SET deleted_at = now(), deleted_by = $2, delete_reason = 'uji_cabut' \
         WHERE id = $1",
        member,
        revoked_account,
    )
    .execute(&w.app)
    .await
    .unwrap();
    for path in [ME, SUMMARY] {
        assert_eq!(w.get(&inactive_hr, path).await.status, 401, "{path}");
        assert_eq!(w.get(&revoked_hr, path).await.status, 401, "{path}");
    }
}

// trace: KEPUTUSAN-1439 (keadaan kosong Beranda perusahaan Aktif baru)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_active_company_gets_zeroes_not_errors() {
    let w = world().await;
    let client = insert_client(&w.app, "active", &format!("PT Baru {}", random_hex(3))).await;
    let (_, sub, _) = insert_hr(&w.app, client, "active", Some("HR Baru")).await;
    let d = data(&w.get(&sub, SUMMARY).await);
    assert_eq!(d["unpaid_invoices"]["count"], 0);
    assert_eq!(d["unpaid_invoices"]["total_idr"], 0);
    assert!(d["unpaid_invoices"]["nearest_due_date"].is_null());
    assert_eq!(d["unpaid_invoices"]["items"].as_array().unwrap().len(), 0);
    for s in [
        "awaiting_payment",
        "paid_awaiting_schedule",
        "scheduled",
        "completed",
        "cancelled",
    ] {
        assert_eq!(d["orders"][s], 0, "{s}");
    }
    assert_eq!(d["order_value_this_year"]["total_idr"], 0);
    assert_eq!(d["participants"]["active_count"], 0);
    assert_eq!(d["participants"]["group_count"], 0);
    assert_eq!(d["hr_team"]["active_count"], 1);
}

const WIB: UtcOffset = match UtcOffset::from_hms(7, 0, 0) {
    Ok(o) => o,
    Err(_) => UtcOffset::UTC,
};

/// Perusahaan Aktif kosong dengan satu HR aktif dan satu paket fixture: (sub HR, ID perusahaan, ID HR, paket).
async fn bare_company(w: &World, tag: &str) -> (String, Uuid, Uuid, Offer) {
    let client = insert_client(&w.app, "active", &format!("PT {tag} {}", random_hex(3))).await;
    let (hr, sub, _) = insert_hr(&w.app, client, "active", Some("HR Batas")).await;
    let o = insert_offer(&w.app).await;
    (sub, client, hr, o)
}

// trace: TD-574 (batas tahun WIB 31 Des 23:30), KEPUTUSAN-1439 (nilai pesanan tahun ini = tahun kalender WIB)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn order_value_this_year_starts_at_midnight_wib_on_january_first() {
    let w = world().await;
    let (sub, client, hr, o) = bare_company(&w, "Batas Tahun").await;
    let year = SystemClock.now().to_offset(WIB).year();
    let start = Date::from_calendar_date(year, time::Month::January, 1)
        .unwrap()
        .midnight()
        .assume_offset(WIB);
    // 31 Desember tahun lalu 23:30 WIB (16:30 UTC): masih tahun lalu.
    insert_order_at(&w.app, client, hr, &o, start - Duration::minutes(30)).await;
    // 31 Desember tahun lalu 23:59:59 WIB: tahun lalu.
    insert_order_at(&w.app, client, hr, &o, start - Duration::seconds(1)).await;
    // 1 Januari 00:00:00 WIB (17:00 UTC tanggal 31 Desember): tahun ini walau tanggal UTC-nya masih tahun lalu.
    insert_order_at(&w.app, client, hr, &o, start).await;

    let d = data(&w.get(&sub, SUMMARY).await);
    assert_eq!(d["order_value_this_year"]["year"], i64::from(year));
    assert_eq!(d["order_value_this_year"]["total_idr"], ORDER_TOTAL);
    // Ketiganya tetap dihitung di jumlah pesanan per status (tidak dibatasi tahun).
    assert_eq!(d["orders"]["awaiting_payment"], 3);
}

// trace: TD-574 (invoice Terbit jatuh tempo kemarin), KEPUTUSAN-1371/KEPUTUSAN-1561 (lewat jatuh tempo bila
// due_date < hari ini WIB; jatuh tempo hari ini belum lewat)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invoice_is_overdue_from_the_day_after_its_due_date() {
    let w = world().await;
    let (sub, client, hr, o) = bare_company(&w, "Jatuh Tempo").await;
    let due_today = insert_order(&w.app, client, hr, &o, 0).await;
    let (_, due_today_number) = insert_invoice(&w.app, client, hr, due_today, -14).await;
    let due_yesterday = insert_order(&w.app, client, hr, &o, 0).await;
    let (_, due_yesterday_number) = insert_invoice(&w.app, client, hr, due_yesterday, -15).await;

    let d = data(&w.get(&sub, SUMMARY).await);
    let unpaid = &d["unpaid_invoices"];
    assert_eq!(unpaid["count"], 2);
    assert_eq!(unpaid["overdue_count"], 1);
    let items = unpaid["items"].as_array().unwrap();
    assert_eq!(items[0]["invoice_number"], due_yesterday_number.as_str());
    assert_eq!(items[0]["status"], "overdue");
    assert_eq!(items[1]["invoice_number"], due_today_number.as_str());
    assert_eq!(items[1]["status"], "issued");
    // Tanggal WIB hari ini dari jam test (sama dengan jam server di proses yang sama).
    let as_of = SystemClock.now().to_offset(WIB).date();
    assert_eq!(d["as_of_date"], as_of.to_string());
    assert_eq!(items[1]["due_date"], as_of.to_string());
    assert_eq!(
        items[0]["due_date"],
        (as_of - Duration::days(1)).to_string()
    );
    assert_eq!(unpaid["nearest_due_date"], items[0]["due_date"]);
}

// trace: TD-574 (daftar dan total invoice belum dibayar memakai himpunan yang sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invoice_without_lines_is_listed_with_the_locked_service_name() {
    let w = world().await;
    let (sub, client, hr, o) = bare_company(&w, "Tanpa Baris").await;
    let order = insert_order(&w.app, client, hr, &o, 0).await;
    let (_, number) = insert_invoice_with(&w.app, client, hr, order, 0, false).await;

    let d = data(&w.get(&sub, SUMMARY).await);
    let unpaid = &d["unpaid_invoices"];
    assert_eq!(unpaid["count"], 1);
    assert_eq!(unpaid["total_idr"], ORDER_TOTAL);
    let items = unpaid["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "jumlah di kartu sama dengan isi daftar");
    assert_eq!(items[0]["invoice_number"], number.as_str());
    // Nama layanan dari harga terkunci pesanan (fixture `insert_order`), bukan kosong.
    assert_eq!(items[0]["service_name"], "Paket MCU Beranda");
}

// trace: TD-800 (pola KEPUTUSAN-1880): invoice tanpa baris tetap tercantum di daftar Tagihan HR dan detailnya dapat
// dibuka; baris ke-1 disusun ulang dari harga terkunci pesanan (nilai sama dengan yang ditulis saat terbit); perusahaan
// lain tetap 404
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invoice_without_lines_is_listed_and_opens_in_tagihan() {
    let w = world().await;
    let (sub, client, hr, o) = bare_company(&w, "Tagihan Tanpa Baris").await;
    let (other_sub, _, _, _) = bare_company(&w, "Tagihan Lain").await;
    let order = insert_order(&w.app, client, hr, &o, 0).await;
    let (invoice, number) = insert_invoice_with(&w.app, client, hr, order, 0, false).await;

    let list = data(&w.get(&sub, "/v1/corporate/invoices").await);
    common::assert_sukses("GET", "/v1/corporate/invoices");
    let items = list["items"].as_array().unwrap();
    let item = items
        .iter()
        .find(|i| i["invoice_number"] == number.as_str())
        .expect("invoice tanpa baris tercantum");
    assert_eq!(item["service_name"], "Paket MCU Beranda");
    assert_eq!(item["total_idr"], ORDER_TOTAL);

    let d = data(
        &w.get(&sub, &format!("/v1/corporate/invoices/{invoice}"))
            .await,
    );
    common::assert_sukses("GET", "/v1/corporate/invoices/{b2b_invoice_id}");
    let lines = d["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["line_no"], 1);
    assert_eq!(lines[0]["description"], "Paket MCU Beranda");
    assert_eq!(lines[0]["quantity"], 10);
    assert_eq!(lines[0]["unit_price_idr"], 110_000);
    assert_eq!(lines[0]["amount_idr"], 1_100_000);
    assert_eq!(d["subtotal_idr"], 1_100_000);

    // Isolasi tetap: perusahaan lain tidak melihatnya di daftar dan detailnya 404.
    let other = w.get(&other_sub, "/v1/corporate/invoices").await;
    assert_eq!(other.status, 200);
    assert!(!other.body.contains(&number));
    let other = w
        .get(&other_sub, &format!("/v1/corporate/invoices/{invoice}"))
        .await;
    assert_eq!(
        (other.status, rc(&other)),
        (404, "3001".into()),
        "{}",
        other.body
    );
    assert!(!other.body.contains(&number));
    common::assert_gagal("GET", "/v1/corporate/invoices/{b2b_invoice_id}");
}

// trace: TD-573 (pesanan tanpa baris nomor, mis. data lama: `order_number` kosong, bukan galat)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_without_a_number_row_is_listed_with_an_empty_number() {
    let w = world().await;
    let (sub, client, hr, o) = bare_company(&w, "Tanpa Nomor").await;
    let order = insert_order(&w.app, client, hr, &o, 0).await;
    let list = data(&w.get(&sub, "/v1/corporate/orders").await);
    let items = list["items"].as_array().unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["corporate_order_id"], order.to_string());
    assert!(items[0]["order_number"].is_null(), "{}", items[0]);
    let d = data(&w.get(&sub, &format!("/v1/corporate/orders/{order}")).await);
    assert!(d["order_number"].is_null(), "{d}");
}
