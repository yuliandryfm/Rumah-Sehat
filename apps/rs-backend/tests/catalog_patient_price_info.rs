//! Informasi biaya MCU dan pemeriksaan lab untuk aplikasi pasien `GET /patient/v1/service-offers` dan
//! `GET /patient/v1/service-offers/{offer_id}` (US-601 AC1-AC3, US-602 bagian backend) lewat HTTP sungguhan: router
//! lengkap proses `api` (`build_router`) di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime `rs_api`.
//! Tanpa variabel database, test GAGAL.
//!
//! Skenario: tanpa login (US-601 AC1 "termasuk yang belum masuk") dan dengan token pasien hasilnya sama; satu item per
//! layanan per rekanan dengan syarat tampil US-401 (KEPUTUSAN-1745: rekanan nonaktif, belum terintegrasi, terganggu,
//! terhapus, apotek, pilihan layanan terhapus, dan paket korporat tidak tampil); perbandingan satu layanan antar-rekanan
//! (`service_type_id`); filter kota, nama layanan, jenis rekanan; harga bayar = harga rekanan berlaku + margin berlaku
//! untuk satu orang (KEPUTUSAN-1766: aturan rekanan menang, tanpa itu margin default; tanpa harga berlaku, rentang
//! peserta yang tidak mencakup 1 orang, atau harga mendatang = `null`, KU-08), harga paket korporat tidak pernah
//! dipakai, tanpa membocorkan harga rekanan atau margin; urutan harga terendah dengan harga tidak tersedia di akhir;
//! halaman berkursor tanpa oracle baris tersembunyi; rincian dengan 404 seragam; parameter tidak valid; batas laju per
//! IP. Data sintetis dengan kota dan nama layanan unik per test.
//!
//! Margin default adalah satu deret bersama berisi nilai awal migrasi 500 bp; test ini hanya membacanya dan tidak
//! pernah meng-commit baris default (aturan yang sama dengan `corporate_order_confirm.rs`). Skenario "tanpa margin sama
//! sekali" karena itu diuji di unit test `patient_price` (fungsi harga yang sama dipakai endpoint).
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

use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::new_patient;
use rs_backend::app::{AppServices, AppState};
use rs_backend::rate_limit::{RateBudget, RateLimiter};
use serde_json::Value;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;

const ROOMY: RateBudget = RateBudget {
    per_source: 10_000,
    global: 10_000,
};

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    patient_token: String,
}

impl Fixture {
    async fn new(budget: RateBudget) -> Self {
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let storage = Arc::new(common::unused_file_storage());
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::new(SystemClock),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: Arc::new(RateLimiter::new(budget)),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let addr = common::spawn_app(
            state,
            auth,
            common::account_directory(pool.clone()),
            common::account_directory(pool.clone()),
        )
        .await;
        let patient = new_patient(&pool).await;
        let patient_token = common::token(&keys.pasien, PASIEN_ISS, PASIEN_AUD, &patient.subject);
        Self {
            pool,
            addr,
            patient_token,
        }
    }

    /// Tanpa login.
    async fn get(&self, path: &str) -> Resp {
        let r = request(self.addr, "GET", path, &[]).await;
        common::assert_envelope("GET", path, &r);
        r
    }

    /// Dengan token pasien (aplikasi yang sudah masuk memakai endpoint yang sama).
    async fn get_as_patient(&self, path: &str) -> Resp {
        let r = request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {}", self.patient_token)],
        )
        .await;
        common::assert_envelope("GET", path, &r);
        r
    }
}

fn unique(prefix: &str) -> String {
    format!("{prefix} {}", new_id().simple())
}

/// Rekanan sintetis di kota `city`.
async fn partner(
    pool: &PgPool,
    name: &str,
    city: &str,
    kind: &str,
    lifecycle: &str,
    integration: &str,
) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, latitude, longitude, system_source, lifecycle_status, \
                                  integration_status, integration_status_changed_at) \
         VALUES ($1, $2, $2, $3, 'Jl. Contoh No. 1', 'Sulawesi Selatan', $4, 'Asia/Makassar', -5.147665, 119.432731, \
                 'own_system', $5, $6, now())",
    )
    .bind(id)
    .bind(name)
    .bind(kind)
    .bind(city)
    .bind(lifecycle)
    .bind(integration)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Jenis layanan master; `package_kind` terisi = paket korporat.
async fn service_type(pool: &PgPool, name: &str, package_kind: Option<&str>) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name, description, package_kind) \
         VALUES ($1, $2, $3, 'Isi paket sintetis', $4)",
    )
    .bind(id)
    .bind(format!("uji_{}", &new_id().simple().to_string()[20..]))
    .bind(name)
    .bind(package_kind)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn offer(pool: &PgPool, partner_id: Uuid, service_type_id: Uuid) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
    )
    .bind(id)
    .bind(partner_id)
    .bind(service_type_id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Harga rekanan berlaku sekarang untuk satu pilihan layanan, rentang peserta 1-10 (master CR-047 C8).
async fn partner_price(pool: &PgPool, offer_id: Uuid, price_idr: i64) {
    price_row(pool, offer_id, price_idr, (1, 10), 0).await;
}

/// Baris harga rekanan dengan rentang peserta `range` yang berlaku `offset_secs` detik dari sekarang.
async fn price_row(
    pool: &PgPool,
    offer_id: Uuid,
    price_idr: i64,
    range: (i32, i32),
    offset_secs: i64,
) {
    sqlx::query(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp() + ($6::bigint * interval '1 second'))",
    )
    .bind(new_id())
    .bind(offer_id)
    .bind(price_idr)
    .bind(range.0)
    .bind(range.1)
    .bind(offset_secs)
    .execute(pool)
    .await
    .unwrap();
}

/// `margin_rule` rekanan (persen dalam basis poin atau nominal Rupiah) yang berlaku `offset_secs` detik dari sekarang.
async fn margin_rule(
    pool: &PgPool,
    partner_id: Uuid,
    percent_bp: Option<i32>,
    fixed_idr: Option<i64>,
    offset_secs: i64,
) {
    let kind = if percent_bp.is_some() {
        "percent"
    } else {
        "fixed"
    };
    sqlx::query(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp() + ($6::bigint * interval '1 second'))",
    )
    .bind(new_id())
    .bind(partner_id)
    .bind(kind)
    .bind(percent_bp)
    .bind(fixed_idr)
    .bind(offset_secs)
    .execute(pool)
    .await
    .unwrap();
}

/// Prasyarat: margin default berlaku adalah nilai awal migrasi 500 bp (deret bersama yang tidak diubah test mana pun).
async fn assert_seed_default_margin(pool: &PgPool) {
    let bp: i32 = sqlx::query_scalar(
        "SELECT percent_bp FROM app.default_margin \
          WHERE deleted_at IS NULL AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(bp, 500, "margin default berlaku bukan nilai awal migrasi");
}

/// Kunci satu item: tepat field yang dijanjikan kontrak, tanpa harga rekanan atau margin (AB-13).
fn assert_exact_fields(item: &Value) {
    let mut keys: Vec<&str> = item
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "bookable",
            "description",
            "id",
            "partner",
            "patient_price_idr",
            "service_name",
            "service_type_id"
        ],
        "{item}"
    );
    let mut keys: Vec<&str> = item["partner"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "address_line",
            "city_name",
            "display_name",
            "id",
            "latitude",
            "longitude",
            "partner_type",
            "province_name",
            "time_zone"
        ],
        "{item}"
    );
}

async fn soft_delete(pool: &PgPool, table: &str, id: Uuid) {
    let sql = match table {
        "partner" => {
            "UPDATE app.partner SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1"
        }
        "partner_service_offer" => {
            "UPDATE app.partner_service_offer SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1"
        }
        other => panic!("tabel tidak dikenal: {other}"),
    };
    sqlx::query(sql).bind(id).execute(pool).await.unwrap();
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().cloned().unwrap()
}

/// `(nama layanan, nama rekanan)` per item, sesuai urutan respons.
fn rows(r: &Resp) -> Vec<(String, String)> {
    items(r)
        .iter()
        .map(|i| {
            (
                i["service_name"].as_str().unwrap().to_string(),
                i["partner"]["display_name"].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

fn enc(s: &str) -> String {
    s.replace(' ', "%20")
}

/// Status, kode respons, dan data, tanpa `correlation_id` (untuk membandingkan dua jawaban).
fn answer(r: &Resp) -> (u16, String, Value) {
    (r.status, rc(r), r.json()["data"].clone())
}

// trace: US-601 AC1, AC3, TC-US-601-1 (tanpa login; tiap rekanan penyedia tampil; syarat tampil US-401; harga KU-08)
#[tokio::test]
async fn search_lists_each_visible_partner_offer_without_login() {
    let f = Fixture::new(ROOMY).await;
    let city = unique("Kota Biaya");
    let marker = new_id().simple().to_string();
    let darah_name = format!("Hematologi {marker} lengkap");
    let mcu_name = format!("Paket MCU {marker} dasar");
    let darah = service_type(&f.pool, &darah_name, None).await;
    let mcu = service_type(&f.pool, &mcu_name, None).await;
    let corporate = service_type(
        &f.pool,
        &format!("MCU massal {marker} karyawan"),
        Some("mass_mcu"),
    )
    .await;

    let a = partner(&f.pool, "A Lab Prima", &city, "lab", "active", "active").await;
    let a_darah = offer(&f.pool, a, darah).await;
    offer(&f.pool, a, mcu).await;
    offer(&f.pool, a, corporate).await;
    let b = partner(
        &f.pool,
        "B Klinik Sehat",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    let b_darah = offer(&f.pool, b, darah).await;
    // Harga rekanan (rentang 1-10 peserta) tanpa margin_rule: margin default 5% (KEPUTUSAN-1310). Harga rekanan
    // sendiri tidak ditampilkan dan tidak bocor.
    assert_seed_default_margin(&f.pool).await;
    partner_price(&f.pool, a_darah, 123_457).await;
    partner_price(&f.pool, b_darah, 98_765).await;

    // Tidak tampil: siklus hidup bukan aktif, integrasi bukan aktif, terhapus, apotek, pilihan layanan dicabut.
    for (name, kind, lifecycle, integration) in [
        ("C Nonaktif", "clinic", "inactive", "active"),
        ("D Menunggu", "clinic", "pending_verification", "active"),
        ("E Belum integrasi", "lab", "active", "not_started"),
        ("F Uji integrasi", "lab", "active", "testing"),
        ("G Terganggu", "lab", "active", "disrupted"),
        ("H Apotek", "pharmacy", "active", "active"),
    ] {
        let p = partner(&f.pool, name, &city, kind, lifecycle, integration).await;
        offer(&f.pool, p, darah).await;
    }
    let deleted = partner(&f.pool, "I Terhapus", &city, "lab", "active", "active").await;
    offer(&f.pool, deleted, darah).await;
    soft_delete(&f.pool, "partner", deleted).await;
    let removed = partner(&f.pool, "J Dicabut", &city, "lab", "active", "active").await;
    let removed_offer = offer(&f.pool, removed, darah).await;
    soft_delete(&f.pool, "partner_service_offer", removed_offer).await;

    let path = format!(
        "/patient/v1/service-offers?city={}",
        enc(&city.to_lowercase())
    );
    let r = f.get(&path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/service-offers");
    assert_eq!(
        rows(&r),
        [
            (darah_name.clone(), "A Lab Prima".to_string()),
            (darah_name.clone(), "B Klinik Sehat".to_string()),
            (mcu_name.clone(), "A Lab Prima".to_string()),
        ],
        "{}",
        r.body
    );
    assert_eq!(r.json()["data"]["has_more"], false);
    assert!(r.json()["data"]["next_cursor"].is_null());
    assert!(
        !r.body.contains("massal"),
        "paket korporat bocor: {}",
        r.body
    );

    let got = items(&r);
    let first = &got[0];
    assert_eq!(first["id"], a_darah.to_string());
    assert_eq!(first["service_type_id"], darah.to_string());
    assert_eq!(first["description"], "Isi paket sintetis");
    assert_eq!(first["partner"]["id"], a.to_string());
    assert_eq!(first["partner"]["partner_type"], "lab");
    assert_eq!(first["partner"]["city_name"], city);
    assert_eq!(first["partner"]["province_name"], "Sulawesi Selatan");
    assert_eq!(first["partner"]["address_line"], "Jl. Contoh No. 1");
    assert_eq!(first["partner"]["time_zone"], "Asia/Makassar");
    // Harga bayar = harga rekanan + 5% dibulatkan setengah ke atas (AB-11a): 123.457 + 6.172,85 -> 129.630;
    // 98.765 + 4.938,25 -> 103.703. Paket MCU tanpa harga rekanan: kosong (KU-08), bukan 0.
    let prices: Vec<Value> = got.iter().map(|i| i["patient_price_idr"].clone()).collect();
    assert_eq!(
        prices,
        [Value::from(129_630), Value::from(103_703), Value::Null],
        "{}",
        r.body
    );
    for i in &got {
        assert_exact_fields(i);
    }
    for leak in [
        "123457",
        "98765",
        "margin",
        "partner_price",
        "min_participants",
    ] {
        assert!(!r.body.contains(leak), "{leak}: {}", r.body);
    }

    // Pengguna yang sudah masuk melihat hasil yang sama.
    let logged_in = f.get_as_patient(&path).await;
    assert_eq!(answer(&logged_in), answer(&r));

    // Bandingkan satu layanan antar-rekanan.
    let r = f
        .get(&format!(
            "/patient/v1/service-offers?city={}&service_type_id={darah}",
            enc(&city)
        ))
        .await;
    let ids: Vec<String> = items(&r)
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        [a_darah.to_string(), b_darah.to_string()],
        "{}",
        r.body
    );

    // Cari nama pemeriksaan/paket (tanpa membedakan huruf besar/kecil) dan jenis rekanan.
    let r = f
        .get(&format!(
            "/patient/v1/service-offers?city={}&q=PAKET%20MCU%20{}",
            enc(&city),
            marker.to_uppercase()
        ))
        .await;
    assert_eq!(
        rows(&r),
        [(mcu_name, "A Lab Prima".to_string())],
        "{}",
        r.body
    );
    let r = f
        .get(&format!(
            "/patient/v1/service-offers?city={}&partner_type=clinic",
            enc(&city)
        ))
        .await;
    assert_eq!(
        rows(&r),
        [(darah_name, "B Klinik Sehat".to_string())],
        "{}",
        r.body
    );

    // Wildcard pengguna dicocokkan sebagai teks biasa; jenis layanan atau kota tanpa penyedia = daftar kosong.
    for q in [
        format!("city={}&q=%25", enc(&city)),
        format!("city={}&service_type_id={corporate}", enc(&city)),
        format!("city={}&service_type_id={}", enc(&city), new_id()),
        format!("city={}", enc(&unique("Kota Kosong"))),
    ] {
        let r = f.get(&format!("/patient/v1/service-offers?{q}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (200, "0000"),
            "{q}: {}",
            r.body
        );
        assert!(items(&r).is_empty(), "{q}: {}", r.body);
    }
}

// trace: US-601 AC1 (urutan stabil), coding-standards §2.5 (halaman berkursor)
#[tokio::test]
async fn search_pages_with_cursor_and_hidden_cursor_reveals_nothing() {
    let f = Fixture::new(ROOMY).await;
    let city = unique("Kota Halaman Biaya");
    let s = service_type(&f.pool, &unique("Cek gula darah"), None).await;
    for name in ["C Lab", "A Lab", "B Lab"] {
        let p = partner(&f.pool, name, &city, "lab", "active", "active").await;
        offer(&f.pool, p, s).await;
    }
    let hidden_partner = partner(&f.pool, "D Nonaktif", &city, "lab", "inactive", "active").await;
    let hidden_offer = offer(&f.pool, hidden_partner, s).await;

    let base = format!("/patient/v1/service-offers?city={}&limit=2", enc(&city));
    let r = f.get(&base).await;
    let partners: Vec<String> = rows(&r).into_iter().map(|(_, p)| p).collect();
    assert_eq!(partners, ["A Lab", "B Lab"], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(cursor, items(&r)[1]["id"].as_str().unwrap());

    let r = f.get(&format!("{base}&cursor={cursor}")).await;
    let partners: Vec<String> = rows(&r).into_iter().map(|(_, p)| p).collect();
    assert_eq!(partners, ["C Lab"], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], false);

    // Cursor pilihan layanan tersembunyi dan cursor asing dijawab sama: halaman kosong.
    let hidden = f.get(&format!("{base}&cursor={hidden_offer}")).await;
    let foreign = f.get(&format!("{base}&cursor={}", new_id())).await;
    assert_eq!(answer(&hidden), answer(&foreign));
    assert!(items(&hidden).is_empty(), "{}", hidden.body);
}

// trace: US-601 AC2, US-602 AC1/AC2 (rincian layanan terpilih; pengenal tetap untuk pendaftaran), KU-03
#[tokio::test]
async fn detail_shows_visible_offer_and_hides_the_rest_with_one_not_found() {
    let f = Fixture::new(ROOMY).await;
    let city = unique("Kota Rincian Biaya");
    let s = service_type(&f.pool, &unique("Paket MCU lengkap"), None).await;
    let corporate = service_type(
        &f.pool,
        &unique("Vaksinasi massal"),
        Some("mass_vaccination"),
    )
    .await;
    let a = partner(
        &f.pool,
        "A Klinik Rincian",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    let a_offer = offer(&f.pool, a, s).await;
    let corporate_offer = offer(&f.pool, a, corporate).await;

    let path = format!("/patient/v1/service-offers/{a_offer}");
    let r = f.get(&path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/service-offers/{offer_id}");
    let d = r.json()["data"].clone();
    assert_eq!(d["id"], a_offer.to_string());
    assert_eq!(d["service_type_id"], s.to_string());
    assert_eq!(d["description"], "Isi paket sintetis");
    assert_eq!(d["partner"]["id"], a.to_string());
    assert_eq!(d["partner"]["display_name"], "A Klinik Rincian");
    assert_eq!(d["partner"]["partner_type"], "clinic");
    // Tanpa harga rekanan berlaku: harga tidak tersedia (KU-08).
    assert!(d["patient_price_idr"].is_null(), "{}", r.body);
    assert_exact_fields(&d);
    // Dibuka ulang setelah masuk (US-602 AC2): layanan yang sama.
    let again = f.get_as_patient(&path).await;
    assert_eq!(answer(&again), answer(&r));

    let disrupted = partner(&f.pool, "B Terganggu", &city, "lab", "active", "disrupted").await;
    let inactive = partner(&f.pool, "C Nonaktif", &city, "clinic", "inactive", "active").await;
    let pharmacy = partner(&f.pool, "D Apotek", &city, "pharmacy", "active", "active").await;
    let deleted = partner(&f.pool, "E Terhapus", &city, "lab", "active", "active").await;
    let mut hidden = vec![corporate_offer, new_id()];
    for p in [disrupted, inactive, pharmacy, deleted] {
        hidden.push(offer(&f.pool, p, s).await);
    }
    soft_delete(&f.pool, "partner", deleted).await;
    let removed = offer(
        &f.pool,
        partner(&f.pool, "F Dicabut", &city, "lab", "active", "active").await,
        s,
    )
    .await;
    soft_delete(&f.pool, "partner_service_offer", removed).await;
    hidden.push(removed);

    let expected = answer(
        &f.get(&format!("/patient/v1/service-offers/{}", new_id()))
            .await,
    );
    assert_eq!((expected.0, expected.1.as_str()), (404, "3001"));
    for id in hidden {
        let r = f.get(&format!("/patient/v1/service-offers/{id}")).await;
        assert_eq!(answer(&r), expected, "{id}: {}", r.body);
    }
    let r = f.get("/patient/v1/service-offers/bukan-uuid").await;
    assert_eq!(answer(&r), expected, "{}", r.body);

    // Rekanan yang kemudian dinonaktifkan tidak lagi tampil.
    sqlx::query("UPDATE app.partner SET integration_status = 'disrupted' WHERE id = $1")
        .bind(a)
        .execute(&f.pool)
        .await
        .unwrap();
    let r = f.get(&path).await;
    assert_eq!(answer(&r), expected, "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/service-offers/{offer_id}");
}

/// Harga bayar satu item dari daftar menurut ID pilihan layanan.
fn price_of(r: &Resp, offer_id: Uuid) -> Value {
    items(r)
        .into_iter()
        .find(|i| i["id"] == offer_id.to_string())
        .unwrap_or_else(|| panic!("{offer_id} tidak ada: {}", r.body))["patient_price_idr"]
        .clone()
}

// trace: KEPUTUSAN-1766 (harga rekanan non-paket yang mencakup 1 orang + margin berlaku), KEPUTUSAN-1310 (aturan
// rekanan menang termasuk nominal; tanpa aturan berlaku dipakai default), AB-11a, AB-13 (tanpa harga rekanan/margin di
// respons), KU-08 (tanpa harga berlaku atau rentang tidak mencakup 1 orang = null), TD-431
#[tokio::test]
async fn price_is_partner_price_plus_effective_margin_and_never_the_corporate_package_price() {
    let f = Fixture::new(ROOMY).await;
    assert_seed_default_margin(&f.pool).await;
    let city = unique("Kota Harga");
    let s = service_type(&f.pool, &unique("Profil lipid"), None).await;
    let corporate = service_type(&f.pool, &unique("Lab massal"), Some("mass_lab")).await;

    // Aturan persen 10% berlaku menang atas default: 10.010 + 1.001 = 11.011. Paket korporat rekanan yang sama
    // berharga lebih murah tetapi tidak pernah dipakai dan tidak tampil.
    let rule_pct = partner(&f.pool, "A Aturan Persen", &city, "lab", "active", "active").await;
    margin_rule(&f.pool, rule_pct, Some(1_000), None, 0).await;
    let o_rule_pct = offer(&f.pool, rule_pct, s).await;
    partner_price(&f.pool, o_rule_pct, 10_010).await;
    let o_corporate = offer(&f.pool, rule_pct, corporate).await;
    price_row(&f.pool, o_corporate, 7_007, (1, 50), 0).await;
    // Aturan nominal Rp2.500 per orang: 10.010 + 2.500 = 12.510.
    let rule_fixed = partner(
        &f.pool,
        "B Aturan Nominal",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    margin_rule(&f.pool, rule_fixed, None, Some(2_500), 0).await;
    let o_rule_fixed = offer(&f.pool, rule_fixed, s).await;
    partner_price(&f.pool, o_rule_fixed, 10_010).await;
    // Tanpa aturan berlaku (hanya aturan mendatang 20%): default 5%, 10.010 × 5% = 500,5 -> 501: 10.511.
    let default_only = partner(&f.pool, "C Default", &city, "lab", "active", "active").await;
    margin_rule(&f.pool, default_only, Some(2_000), None, 3_600).await;
    let o_default = offer(&f.pool, default_only, s).await;
    partner_price(&f.pool, o_default, 10_010).await;
    // Harga lama digantikan harga baru yang berlaku: yang dipakai harga terbaru (20.000 + 5% = 21.000).
    let replaced = partner(&f.pool, "D Harga Baru", &city, "lab", "active", "active").await;
    let o_replaced = offer(&f.pool, replaced, s).await;
    price_row(&f.pool, o_replaced, 15_015, (1, 10), 0).await;
    partner_price(&f.pool, o_replaced, 20_000).await;
    // Harga tidak tersedia: tanpa baris harga; rentang peserta mulai 2 orang (harga paket, bukan per orang); harga
    // hanya berlaku di masa depan; harga berlaku sekarang tidak mencakup 1 orang walau harga lama mencakupnya.
    let no_price = partner(&f.pool, "E Tanpa Harga", &city, "lab", "active", "active").await;
    let o_no_price = offer(&f.pool, no_price, s).await;
    let group = partner(&f.pool, "F Rentang Grup", &city, "lab", "active", "active").await;
    let o_group = offer(&f.pool, group, s).await;
    price_row(&f.pool, o_group, 9_009, (2, 10), 0).await;
    let future = partner(
        &f.pool,
        "G Harga Mendatang",
        &city,
        "lab",
        "active",
        "active",
    )
    .await;
    let o_future = offer(&f.pool, future, s).await;
    price_row(&f.pool, o_future, 9_009, (1, 10), 3_600).await;
    let regrouped = partner(&f.pool, "H Kini Grup", &city, "lab", "active", "active").await;
    let o_regrouped = offer(&f.pool, regrouped, s).await;
    price_row(&f.pool, o_regrouped, 9_009, (1, 10), 0).await;
    price_row(&f.pool, o_regrouped, 9_009, (5, 10), 0).await;

    let r = f
        .get(&format!("/patient/v1/service-offers?city={}", enc(&city)))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(items(&r).len(), 8, "{}", r.body);
    for (offer_id, want) in [
        (o_rule_pct, Value::from(11_011)),
        (o_rule_fixed, Value::from(12_510)),
        (o_default, Value::from(10_511)),
        (o_replaced, Value::from(21_000)),
        (o_no_price, Value::Null),
        (o_group, Value::Null),
        (o_future, Value::Null),
        (o_regrouped, Value::Null),
    ] {
        assert_eq!(price_of(&r, offer_id), want, "{offer_id}: {}", r.body);
        // Rincian menampilkan harga yang sama dengan daftar.
        let d = f
            .get(&format!("/patient/v1/service-offers/{offer_id}"))
            .await;
        assert_eq!(d.status, 200, "{}", d.body);
        assert_eq!(d.json()["data"]["patient_price_idr"], want, "{}", d.body);
        assert_exact_fields(&d.json()["data"]);
        assert!(!d.body.contains("margin"), "{}", d.body);
    }
    for i in items(&r) {
        assert_exact_fields(&i);
    }
    assert!(!r.body.contains("margin"), "{}", r.body);
    assert!(
        !r.body.contains("massal"),
        "paket korporat bocor: {}",
        r.body
    );
    let corporate_detail = f
        .get(&format!("/patient/v1/service-offers/{o_corporate}"))
        .await;
    assert_eq!(corporate_detail.status, 404, "{}", corporate_detail.body);
}

// trace: US-601 AC1 (diurutkan dari harga terendah; harga tidak tersedia di akhir), coding-standards §2.5 (halaman
// berkursor pada urutan yang sama)
#[tokio::test]
async fn price_sort_lists_lowest_first_with_unavailable_last_and_pages_by_cursor() {
    let f = Fixture::new(ROOMY).await;
    assert_seed_default_margin(&f.pool).await;
    let city = unique("Kota Urut Harga");
    let s = service_type(&f.pool, &unique("Cek kolesterol"), None).await;
    // (rekanan, harga rekanan); margin default 5%: 30.000 -> 31.500, 10.000 -> 10.500, 20.000 -> 21.000.
    let mut by_name = Vec::new();
    for (name, price) in [
        ("A Tanpa Harga", None),
        ("B Mahal", Some(30_000)),
        ("C Murah", Some(10_000)),
        ("D Tanpa Harga", None),
        ("E Sedang", Some(20_000)),
    ] {
        let p = partner(&f.pool, name, &city, "lab", "active", "active").await;
        let o = offer(&f.pool, p, s).await;
        if let Some(v) = price {
            partner_price(&f.pool, o, v).await;
        }
        by_name.push(name.to_string());
    }
    let hidden_partner = partner(&f.pool, "F Nonaktif", &city, "lab", "inactive", "active").await;
    let hidden_offer = offer(&f.pool, hidden_partner, s).await;
    partner_price(&f.pool, hidden_offer, 1_000).await;

    // Urutan bawaan tetap nama (tanpa `sort` dan `sort=name`).
    for q in ["", "&sort=name"] {
        let r = f
            .get(&format!(
                "/patient/v1/service-offers?city={}{q}",
                enc(&city)
            ))
            .await;
        let partners: Vec<String> = rows(&r).into_iter().map(|(_, p)| p).collect();
        assert_eq!(partners, by_name, "{q}: {}", r.body);
    }

    let base = format!(
        "/patient/v1/service-offers?city={}&sort=price_asc&limit=2",
        enc(&city)
    );
    let mut seen = Vec::new();
    let mut prices = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..3 {
        let path = match &cursor {
            Some(c) => format!("{base}&cursor={c}"),
            None => base.clone(),
        };
        let r = f.get(&path).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        for i in items(&r) {
            seen.push(i["partner"]["display_name"].as_str().unwrap().to_string());
            prices.push(i["patient_price_idr"].clone());
        }
        cursor = r.json()["data"]["next_cursor"].as_str().map(str::to_string);
        assert_eq!(r.json()["data"]["has_more"], cursor.is_some(), "{}", r.body);
        if cursor.is_none() {
            break;
        }
    }
    assert!(cursor.is_none());
    assert_eq!(
        seen,
        [
            "C Murah",
            "E Sedang",
            "B Mahal",
            "A Tanpa Harga",
            "D Tanpa Harga"
        ]
    );
    assert_eq!(
        prices,
        [
            Value::from(10_500),
            Value::from(21_000),
            Value::from(31_500),
            Value::Null,
            Value::Null
        ]
    );

    // Cursor pilihan layanan tersembunyi dan cursor asing dijawab sama: halaman kosong.
    let hidden = f.get(&format!("{base}&cursor={hidden_offer}")).await;
    let foreign = f.get(&format!("{base}&cursor={}", new_id())).await;
    assert_eq!(answer(&hidden), answer(&foreign));
    assert!(items(&hidden).is_empty(), "{}", hidden.body);
}

// trace: coding-standards §7.3 (parameter tidak valid ditolak 422 dengan field), ADR-027 butir 5 (batas laju)
#[tokio::test]
async fn invalid_parameters_are_rejected_and_requests_are_rate_limited() {
    let f = Fixture::new(ROOMY).await;
    let long = "a".repeat(101);
    let (long_city, long_q) = (format!("city={long}"), format!("q={long}"));
    for (query, field) in [
        ("partner_type=pharmacy", "$query"),
        ("limit=0", "limit"),
        ("limit=101", "limit"),
        ("cursor=bukan-uuid", "cursor"),
        ("service_type_id=bukan-uuid", "service_type_id"),
        (long_city.as_str(), "city"),
        (long_q.as_str(), "q"),
        ("unknown=1", "$query"),
        ("sort=price_desc", "$query"),
    ] {
        let r = f.get(&format!("/patient/v1/service-offers?{query}")).await;
        assert_eq!(r.status, 422, "{query}: {}", r.body);
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{query}: {}",
            r.body
        );
    }
    common::assert_gagal("GET", "/patient/v1/service-offers");

    let tight = Fixture::new(RateBudget {
        per_source: 1,
        global: 10_000,
    })
    .await;
    assert_eq!(
        tight.get("/patient/v1/service-offers?limit=1").await.status,
        200
    );
    let r = tight.get("/patient/v1/service-offers?limit=1").await;
    assert_eq!(r.status, 429, "{}", r.body);
    let r = tight
        .get(&format!("/patient/v1/service-offers/{}", new_id()))
        .await;
    assert_eq!(r.status, 429, "{}", r.body);
}
