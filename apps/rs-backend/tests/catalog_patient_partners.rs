//! Pencarian klinik dan lab untuk aplikasi pasien `GET /patient/v1/partners` dan `GET /patient/v1/partners/{partner_id}`
//! (US-401 AC1, AC3 bagian backend) lewat HTTP sungguhan: router lengkap proses `api` (`build_router`: penegak
//! kebijakan, validator token realm uji, resolver akun dan penjaga sesi di atas PostgreSQL efemeral
//! `scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: hanya rekanan klinik/lab yang aktif (US-205) **dan** terintegrasi tampil (TC-US-401-1: nonaktif, menunggu
//! verifikasi, integrasi Belum/Uji/Terganggu/Nonaktif, terhapus, apotek, dan rekanan tanpa layanan tidak tampil);
//! paket korporat, layanan terhapus, dan jenis layanan master terhapus (TD-704) tidak tampil; harga bayar per layanan
//! sama dengan informasi biaya US-601 (KEPUTUSAN-2060: aturan margin menang, default, null bila tidak tersedia, tanpa
//! harga rekanan atau margin di respons); filter jenis, kota, dan nama layanan (tanpa lokasi perangkat,
//! AC3); teks pencarian tanpa wildcard; halaman berkursor; hasil kosong tanpa galat (TC-US-401-2); detail dengan
//! 404 seragam; negatif: tanpa token, token realm admin, parameter tidak valid. Data sintetis dengan kota unik per
//! test, sehingga rekanan test lain di database yang sama tidak terbaca.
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

use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::{new_admin, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::Value;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
    patient_token: String,
}

impl Fixture {
    async fn new() -> Self {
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
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(pool.clone());
        let denials = DenialSink::start(
            64,
            2,
            Some(Arc::new(AuditDenialRecorder::new(
                pool.clone(),
                Arc::new(SystemClock),
            ))),
        )
        .unwrap();
        let app = build_router(state, auth, directory.clone(), directory, denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        let patient = new_patient(&pool).await;
        let patient_token = common::token(&keys.pasien, PASIEN_ISS, PASIEN_AUD, &patient.subject);
        Self {
            pool,
            addr,
            keys,
            patient_token,
        }
    }

    async fn get(&self, path: &str) -> Resp {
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
         VALUES ($1, $2, $3, 'Deskripsi sintetis', $4)",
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

async fn soft_delete(pool: &PgPool, table: &str, id: Uuid) {
    let sql = match table {
        "partner" => {
            "UPDATE app.partner SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1"
        }
        "partner_service_offer" => {
            "UPDATE app.partner_service_offer SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1"
        }
        "service_type" => {
            "UPDATE app.service_type SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1"
        }
        other => panic!("tabel tidak dikenal: {other}"),
    };
    sqlx::query(sql).bind(id).execute(pool).await.unwrap();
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

/// Kunci satu layanan: tepat field yang dijanjikan kontrak, tanpa harga rekanan atau margin (AB-13).
fn assert_service_fields(service: &Value) {
    let mut keys: Vec<&str> = service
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
            "name",
            "patient_price_idr",
            "service_type_id"
        ],
        "{service}"
    );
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

fn names(r: &Resp) -> Vec<String> {
    items(r)
        .iter()
        .map(|i| i["display_name"].as_str().unwrap().to_string())
        .collect()
}

fn service_names(v: &Value) -> Vec<String> {
    v["services"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect()
}

fn enc(s: &str) -> String {
    s.replace(' ', "%20")
}

// trace: US-401 AC1, AC3, TC-US-401-1 (hanya rekanan aktif dan terintegrasi beserta layanan; cari kota tanpa lokasi)
#[tokio::test]
async fn search_lists_only_active_integrated_clinics_and_labs_with_their_services() {
    let f = Fixture::new().await;
    let city = unique("Kota Uji");
    let (darah_name, konsul_name) = (unique("Pemeriksaan darah"), unique("Konsultasi umum"));
    let darah = service_type(&f.pool, &darah_name, None).await;
    let konsul = service_type(&f.pool, &konsul_name, None).await;
    let corporate = service_type(
        &f.pool,
        &unique("Vaksinasi massal"),
        Some("mass_vaccination"),
    )
    .await;

    let a = partner(
        &f.pool,
        "A Klinik Sehat",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    offer(&f.pool, a, darah).await;
    offer(&f.pool, a, konsul).await;
    offer(&f.pool, a, corporate).await;
    let b = partner(&f.pool, "B Lab Prima", &city, "lab", "active", "active").await;
    let b_offer = offer(&f.pool, b, darah).await;

    // Tidak tampil: siklus hidup bukan aktif, integrasi bukan aktif, terhapus, bukan klinik/lab, tanpa layanan
    // pasien (hanya paket korporat, atau layanannya terhapus).
    for (name, kind, lifecycle, integration) in [
        ("C Nonaktif", "clinic", "inactive", "active"),
        ("D Menunggu", "clinic", "pending_verification", "active"),
        ("E Belum integrasi", "clinic", "active", "not_started"),
        ("F Uji integrasi", "lab", "active", "testing"),
        ("G Terganggu", "lab", "active", "disrupted"),
        ("H Integrasi nonaktif", "lab", "active", "inactive"),
        ("I Apotek", "pharmacy", "active", "active"),
    ] {
        let p = partner(&f.pool, name, &city, kind, lifecycle, integration).await;
        offer(&f.pool, p, darah).await;
    }
    let deleted = partner(&f.pool, "J Terhapus", &city, "clinic", "active", "active").await;
    offer(&f.pool, deleted, darah).await;
    soft_delete(&f.pool, "partner", deleted).await;
    let only_corporate = partner(
        &f.pool,
        "K Hanya korporat",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    offer(&f.pool, only_corporate, corporate).await;
    let removed = partner(
        &f.pool,
        "L Layanan dicabut",
        &city,
        "lab",
        "active",
        "active",
    )
    .await;
    let removed_offer = offer(&f.pool, removed, darah).await;
    soft_delete(&f.pool, "partner_service_offer", removed_offer).await;

    let r = f
        .get(&format!(
            "/patient/v1/partners?city={}",
            enc(&city.to_lowercase())
        ))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/partners");
    assert_eq!(names(&r), ["A Klinik Sehat", "B Lab Prima"], "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["has_more"], false);
    assert!(d["next_cursor"].is_null());

    let got = items(&r);
    let first = &got[0];
    assert_eq!(first["id"], a.to_string());
    assert_eq!(first["partner_type"], "clinic");
    assert_eq!(first["city_name"], city);
    assert_eq!(first["province_name"], "Sulawesi Selatan");
    assert_eq!(first["address_line"], "Jl. Contoh No. 1");
    assert_eq!(first["time_zone"], "Asia/Makassar");
    assert!((first["latitude"].as_f64().unwrap() - -5.147665).abs() < 1e-9);
    assert!((first["longitude"].as_f64().unwrap() - 119.432731).abs() < 1e-9);
    // Paket korporat tidak tampil; layanan pasien urut nama.
    assert_eq!(
        service_names(first),
        [konsul_name, darah_name],
        "{}",
        r.body
    );
    assert!(
        !r.body.contains("Vaksinasi massal"),
        "paket korporat bocor: {}",
        r.body
    );
    let b_service = &got[1]["services"][0];
    assert_eq!(b_service["id"], b_offer.to_string());
    assert_eq!(b_service["service_type_id"], darah.to_string());
    assert_eq!(b_service["description"], "Deskripsi sintetis");
    // Tepat field kontrak: harga bayar (null tanpa harga rekanan berlaku), tanpa harga rekanan atau margin (AB-13).
    assert_service_fields(b_service);
    assert!(b_service["patient_price_idr"].is_null(), "{}", r.body);
    for k in ["margin", "partner_price"] {
        assert!(!r.body.contains(k), "{k}: {}", r.body);
    }

    // Filter jenis rekanan.
    let r = f
        .get(&format!(
            "/patient/v1/partners?partner_type=lab&city={}",
            enc(&city)
        ))
        .await;
    assert_eq!(names(&r), ["B Lab Prima"], "{}", r.body);
}

// trace: US-401 AC1 (cari berdasarkan nama layanan/pemeriksaan; layanan di hasil hanya yang cocok)
#[tokio::test]
async fn search_by_service_name_keeps_only_matching_partners_and_services() {
    let f = Fixture::new().await;
    let city = unique("Kota Cari");
    let marker = new_id().simple().to_string();
    let hematologi = service_type(&f.pool, &format!("Hematologi {marker} lengkap"), None).await;
    let lain = service_type(&f.pool, &unique("Rontgen dada"), None).await;
    let a = partner(&f.pool, "A Klinik", &city, "clinic", "active", "active").await;
    offer(&f.pool, a, hematologi).await;
    offer(&f.pool, a, lain).await;
    let b = partner(&f.pool, "B Lab", &city, "lab", "active", "active").await;
    offer(&f.pool, b, lain).await;

    let q = marker.to_uppercase();
    let r = f
        .get(&format!("/patient/v1/partners?city={}&q={q}", enc(&city)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(names(&r), ["A Klinik"], "{}", r.body);
    assert_eq!(
        service_names(&items(&r)[0]),
        [format!("Hematologi {marker} lengkap")]
    );

    // Wildcard pengguna dicocokkan sebagai teks biasa: "%" tidak mencocokkan semua layanan.
    let r = f
        .get(&format!("/patient/v1/partners?city={}&q=%25", enc(&city)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&r).is_empty(), "{}", r.body);

    // Kota atau layanan yang tidak ada: daftar kosong tanpa galat (TC-US-401-2).
    let r = f
        .get(&format!(
            "/patient/v1/partners?city={}",
            enc(&unique("Kota Kosong"))
        ))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(items(&r).is_empty());
    assert_eq!(r.json()["data"]["has_more"], false);
}

// trace: coding-standards §2.5, ADR-034 butir 3 (halaman berkursor urut nama)
#[tokio::test]
async fn search_pages_with_cursor_in_name_order() {
    let f = Fixture::new().await;
    let city = unique("Kota Halaman");
    let s = service_type(&f.pool, &unique("Cek gula darah"), None).await;
    for name in ["C Klinik", "A Klinik", "B Klinik"] {
        let p = partner(&f.pool, name, &city, "clinic", "active", "active").await;
        offer(&f.pool, p, s).await;
    }
    let base = format!("/patient/v1/partners?city={}&limit=2", enc(&city));
    let r = f.get(&base).await;
    assert_eq!(names(&r), ["A Klinik", "B Klinik"], "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["has_more"], true);
    let cursor = d["next_cursor"].as_str().unwrap().to_string();
    assert_eq!(cursor, items(&r)[1]["id"].as_str().unwrap());

    let r = f.get(&format!("{base}&cursor={cursor}")).await;
    assert_eq!(names(&r), ["C Klinik"], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], false);
    assert!(r.json()["data"]["next_cursor"].is_null());
}

// trace: US-401 AC1 (detail rekanan beserta layanan), KU-03 (tidak ada dan tidak tampil dijawab sama)
#[tokio::test]
async fn detail_shows_visible_partner_and_hides_the_rest_with_one_not_found() {
    let f = Fixture::new().await;
    let city = unique("Kota Detail");
    let s = service_type(&f.pool, &unique("Paket cek kolesterol"), None).await;
    let corporate = service_type(&f.pool, &unique("MCU massal"), Some("mass_mcu")).await;
    let a = partner(&f.pool, "A Lab Detail", &city, "lab", "active", "active").await;
    let a_offer = offer(&f.pool, a, s).await;
    offer(&f.pool, a, corporate).await;

    let path = format!("/patient/v1/partners/{a}");
    let r = f.get(&path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/partners/{partner_id}");
    let d = r.json()["data"].clone();
    assert_eq!(d["id"], a.to_string());
    assert_eq!(d["display_name"], "A Lab Detail");
    assert_eq!(d["partner_type"], "lab");
    assert_eq!(d["time_zone"], "Asia/Makassar");
    let services = d["services"].as_array().unwrap();
    assert_eq!(services.len(), 1, "{}", r.body);
    assert_eq!(services[0]["id"], a_offer.to_string());

    let disrupted = partner(&f.pool, "B Terganggu", &city, "lab", "active", "disrupted").await;
    offer(&f.pool, disrupted, s).await;
    let inactive = partner(&f.pool, "C Nonaktif", &city, "clinic", "inactive", "active").await;
    offer(&f.pool, inactive, s).await;
    let pharmacy = partner(&f.pool, "D Apotek", &city, "pharmacy", "active", "active").await;
    offer(&f.pool, pharmacy, s).await;
    let no_service = partner(&f.pool, "E Kosong", &city, "clinic", "active", "active").await;
    for id in [disrupted, inactive, pharmacy, no_service, new_id()] {
        let r = f.get(&format!("/patient/v1/partners/{id}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{id}: {}",
            r.body
        );
    }
    let r = f.get("/patient/v1/partners/bukan-uuid").await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Rekanan yang kemudian dinonaktifkan tidak lagi tampil.
    sqlx::query("UPDATE app.partner SET lifecycle_status = 'inactive' WHERE id = $1")
        .bind(a)
        .execute(&f.pool)
        .await
        .unwrap();
    let r = f.get(&path).await;
    assert_eq!(r.status, 404, "{}", r.body);
}

fn service_price(partner: &Value, offer_id: Uuid) -> Value {
    partner["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == offer_id.to_string())
        .unwrap_or_else(|| panic!("layanan {offer_id} tidak ada: {partner}"))["patient_price_idr"]
        .clone()
}

// trace: US-401 AC1 (harga AB-10 di hasil dan detail), TC-US-401-1 (harga = rekanan + margin), KEPUTUSAN-2060
// (harga sama dengan informasi biaya US-601, KEPUTUSAN-1766), KEPUTUSAN-1310 (aturan menang; default bila tanpa
// aturan), KU-08 (tanpa harga berlaku atau rentang tidak mencakup 1 orang = null, rekanan tetap tampil), AB-13
#[tokio::test]
async fn services_carry_the_same_patient_price_as_price_info() {
    let f = Fixture::new().await;
    assert_seed_default_margin(&f.pool).await;
    let city = unique("Kota Harga Rekanan");
    let s = service_type(&f.pool, &unique("Profil lipid"), None).await;
    let s2 = service_type(&f.pool, &unique("Gula darah puasa"), None).await;
    let corporate = service_type(&f.pool, &unique("Lab massal"), Some("mass_lab")).await;

    // Aturan persen 10% menang atas default: 10.010 + 1.001 = 11.011. Layanan kedua tanpa harga rekanan = null.
    // Paket korporat rekanan yang sama berharga lebih murah, tidak tampil dan tidak dipakai.
    let a = partner(&f.pool, "A Aturan Persen", &city, "lab", "active", "active").await;
    margin_rule(&f.pool, a, Some(1_000), None, 0).await;
    let a_priced = offer(&f.pool, a, s).await;
    price_row(&f.pool, a_priced, 10_010, (1, 10), 0).await;
    let a_unpriced = offer(&f.pool, a, s2).await;
    let a_corporate = offer(&f.pool, a, corporate).await;
    price_row(&f.pool, a_corporate, 7_007, (1, 50), 0).await;
    // Aturan nominal Rp2.500: 10.010 + 2.500 = 12.510.
    let b = partner(
        &f.pool,
        "B Aturan Nominal",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    margin_rule(&f.pool, b, None, Some(2_500), 0).await;
    let b_offer = offer(&f.pool, b, s).await;
    price_row(&f.pool, b_offer, 10_010, (1, 10), 0).await;
    // Hanya aturan mendatang: default 5%, 10.010 × 5% = 500,5 -> 501: 10.511.
    let c = partner(&f.pool, "C Default", &city, "lab", "active", "active").await;
    margin_rule(&f.pool, c, Some(2_000), None, 3_600).await;
    let c_offer = offer(&f.pool, c, s).await;
    price_row(&f.pool, c_offer, 10_010, (1, 10), 0).await;
    // Harga berlaku sekarang hanya untuk grup (mulai 5 orang) walau harga lama mencakup 1 orang; harga hanya di masa
    // depan. Keduanya null dan rekanannya tetap tampil.
    let d = partner(&f.pool, "D Kini Grup", &city, "lab", "active", "active").await;
    let d_offer = offer(&f.pool, d, s).await;
    price_row(&f.pool, d_offer, 9_009, (1, 10), 0).await;
    price_row(&f.pool, d_offer, 9_009, (5, 10), 0).await;
    let e = partner(
        &f.pool,
        "E Harga Mendatang",
        &city,
        "lab",
        "active",
        "active",
    )
    .await;
    let e_offer = offer(&f.pool, e, s).await;
    price_row(&f.pool, e_offer, 9_009, (1, 10), 3_600).await;

    let r = f
        .get(&format!("/patient/v1/partners?city={}", enc(&city)))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/partners");
    assert_eq!(
        names(&r),
        [
            "A Aturan Persen",
            "B Aturan Nominal",
            "C Default",
            "D Kini Grup",
            "E Harga Mendatang"
        ],
        "{}",
        r.body
    );
    let got = items(&r);
    let want = [
        (0, a_priced, Value::from(11_011)),
        (0, a_unpriced, Value::Null),
        (1, b_offer, Value::from(12_510)),
        (2, c_offer, Value::from(10_511)),
        (3, d_offer, Value::Null),
        (4, e_offer, Value::Null),
    ];
    for (i, offer_id, price) in &want {
        assert_eq!(
            &service_price(&got[*i], *offer_id),
            price,
            "{offer_id}: {}",
            r.body
        );
    }
    for p in &got {
        for svc in p["services"].as_array().unwrap() {
            assert_service_fields(svc);
        }
    }
    for k in ["margin", "partner_price", "massal"] {
        assert!(!r.body.contains(k), "{k}: {}", r.body);
    }

    // Detail rekanan dan informasi biaya US-601 menampilkan harga yang sama untuk pilihan layanan yang sama.
    for (i, offer_id, price) in &want {
        let partner_id = got[*i]["id"].as_str().unwrap().to_string();
        let path = format!("/patient/v1/partners/{partner_id}");
        let detail = f.get(&path).await;
        assert_eq!(detail.status, 200, "{}", detail.body);
        assert_eq!(
            &service_price(&detail.json()["data"], *offer_id),
            price,
            "{}",
            detail.body
        );
        assert!(!detail.body.contains("margin"), "{}", detail.body);
        let info = f
            .get(&format!("/patient/v1/service-offers/{offer_id}"))
            .await;
        assert_eq!(info.status, 200, "{}", info.body);
        assert_eq!(
            &info.json()["data"]["patient_price_idr"],
            price,
            "{}",
            info.body
        );
    }
    common::assert_sukses("GET", "/patient/v1/partners/{partner_id}");

    // Filter jenis rekanan tetap membawa harga layanannya.
    let r = f
        .get(&format!(
            "/patient/v1/partners?city={}&partner_type=clinic",
            enc(&city)
        ))
        .await;
    assert_eq!(names(&r), ["B Aturan Nominal"], "{}", r.body);
    assert_eq!(service_price(&items(&r)[0], b_offer), Value::from(12_510));
}

// trace: US-401 AC1, TD-704 (jenis layanan master terhapus lunak tidak tampil; rekanan yang hanya punya layanan itu
// tidak tampil), ADR-003
#[tokio::test]
async fn soft_deleted_service_type_hides_its_services_and_partners() {
    let f = Fixture::new().await;
    let city = unique("Kota Master Dihapus");
    let kept_name = unique("Rontgen dada");
    let kept = service_type(&f.pool, &kept_name, None).await;
    let removed = service_type(&f.pool, &unique("Tes lama"), None).await;
    let a = partner(
        &f.pool,
        "A Klinik Campur",
        &city,
        "clinic",
        "active",
        "active",
    )
    .await;
    offer(&f.pool, a, kept).await;
    let a_removed = offer(&f.pool, a, removed).await;
    let b = partner(&f.pool, "B Hanya Lama", &city, "lab", "active", "active").await;
    offer(&f.pool, b, removed).await;
    soft_delete(&f.pool, "service_type", removed).await;

    let r = f
        .get(&format!("/patient/v1/partners?city={}", enc(&city)))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(names(&r), ["A Klinik Campur"], "{}", r.body);
    assert_eq!(
        service_names(&items(&r)[0]),
        std::slice::from_ref(&kept_name)
    );
    let detail = f.get(&format!("/patient/v1/partners/{a}")).await;
    assert_eq!(detail.status, 200, "{}", detail.body);
    assert_eq!(service_names(&detail.json()["data"]), [kept_name]);
    let hidden = f.get(&format!("/patient/v1/partners/{b}")).await;
    assert_eq!(
        (hidden.status, rc(&hidden).as_str()),
        (404, "3001"),
        "{}",
        hidden.body
    );
    let info = f
        .get(&format!("/patient/v1/service-offers/{a_removed}"))
        .await;
    assert_eq!(info.status, 404, "{}", info.body);
}

// trace: coding-standards §7.3 (parameter tidak valid ditolak 422 dengan field)
#[tokio::test]
async fn invalid_search_parameters_are_rejected() {
    let f = Fixture::new().await;
    let long = "a".repeat(101);
    let (long_city, long_q) = (format!("city={long}"), format!("q={long}"));
    for (query, field) in [
        ("partner_type=pharmacy", "$query"),
        ("limit=0", "limit"),
        ("limit=101", "limit"),
        ("cursor=bukan-uuid", "cursor"),
        (long_city.as_str(), "city"),
        (long_q.as_str(), "q"),
        ("unknown=1", "$query"),
    ] {
        let r = f.get(&format!("/patient/v1/partners?{query}")).await;
        assert_eq!(r.status, 422, "{query}: {}", r.body);
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{query}: {}",
            r.body
        );
    }
}

// trace: ADR-012 butir 1, KEPUTUSAN-120 (hanya akun pasien realm pasien)
#[tokio::test]
async fn non_patient_tokens_are_rejected() {
    let f = Fixture::new().await;
    let (_, admin_subject) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_subject);
    for path in [
        "/patient/v1/partners".to_string(),
        format!("/patient/v1/partners/{}", new_id()),
    ] {
        let none = request(f.addr, "GET", &path, &[]).await;
        common::assert_envelope("GET", &path, &none);
        assert_eq!(none.status, 401, "{path}: {}", none.body);
        let wrong = request(
            f.addr,
            "GET",
            &path,
            &[&format!("Authorization: Bearer {admin}")],
        )
        .await;
        common::assert_envelope("GET", &path, &wrong);
        assert_eq!(wrong.status, 401, "{path}: {}", wrong.body);
    }
}
