//! Jadwal tersedia satu layanan klinik/lab untuk aplikasi pasien `GET /patient/v1/service-offers/{offer_id}/slots`
//! (US-401 AC1 jadwal berlabel zona waktu rekanan, AB-40; dasar pilih slot US-402 AC1; KEPUTUSAN-2061; TD-980(a)) dan
//! penanda `bookable` layanan di katalog pasien (KEPUTUSAN-2062/2063) lewat HTTP sungguhan: router lengkap proses
//! `api` (`build_router`: penegak kebijakan, validator token realm uji, resolver akun dan penjaga sesi di atas
//! PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: hanya slot rekanan pemilik layanan dengan `service_external_id` = ID pilihan layanan yang tampil (slot
//! layanan lain di rekanan yang sama dan slot rekanan lain dengan teks layanan yang sama tidak tampil), slot lewat,
//! terhapus, dan kuota salinan 0 tidak tampil, kuota tidak dikirim (`null`) tampil; urut waktu mulai; halaman
//! berkursor yang membawa posisi utuh (slot cursor terhapus di antara halaman tidak menggeser halaman); 404 seragam
//! untuk layanan yang tidak tampil (rekanan nonaktif/belum terintegrasi, layanan terhapus, paket korporat, ID asing,
//! bukan UUID); cursor dan limit tidak valid 422; tanpa token dan token realm admin 401. Data sintetis unik per test.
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
        common::assert_envelope("GET", path.split('?').next().unwrap(), &r);
        r
    }

    async fn slots(&self, offer_id: impl std::fmt::Display, query: &str) -> Resp {
        self.get(&format!(
            "/patient/v1/service-offers/{offer_id}/slots{query}"
        ))
        .await
    }
}

fn unique(prefix: &str) -> String {
    format!("{prefix} {}", new_id().simple())
}

/// Rekanan sintetis berzona waktu `Asia/Makassar`.
async fn partner(pool: &PgPool, kind: &str, lifecycle: &str, integration: &str) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, $3, 'Jl. Contoh No. 1', 'Sulawesi Selatan', $4, 'Asia/Makassar', 'own_system', $5, $6, \
                 now())",
    )
    .bind(id)
    .bind(unique("Rekanan Jadwal"))
    .bind(kind)
    .bind(unique("Kota Jadwal"))
    .bind(lifecycle)
    .bind(integration)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Jenis layanan master dengan perlakuan PPN `tax` (`None` = belum ditandai Keuangan); `package_kind` terisi = paket
/// korporat.
async fn service_type(pool: &PgPool, tax: Option<&str>, package_kind: Option<&str>) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name, package_kind, tax_treatment) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(id)
    .bind(format!("jadwal_{}", &new_id().simple().to_string()[20..]))
    .bind(unique("Layanan jadwal"))
    .bind(package_kind)
    .bind(tax)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Pilihan layanan; `price` = harga rekanan untuk 1 orang (margin rekanan 10%), `None` = tanpa harga.
async fn offer(pool: &PgPool, partner_id: Uuid, service_type_id: Uuid, price: Option<i64>) -> Uuid {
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
    if let Some(p) = price {
        sqlx::query(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from) \
             VALUES ($1, $2, $3, 1, 1, now())",
        )
        .bind(new_id())
        .bind(id)
        .bind(p)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
             SELECT $1, $2, 'percent', 1000, now() \
              WHERE NOT EXISTS (SELECT 1 FROM app.margin_rule WHERE partner_id = $2)",
        )
        .bind(new_id())
        .bind(partner_id)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

/// Slot rekanan untuk `service_external_id` mulai `start_min` menit dari sekarang (negatif = sudah lewat), 30 menit,
/// sisa kuota `available`. Mengembalikan ID slot di sistem rekanan.
async fn slot(
    pool: &PgPool,
    partner_id: Uuid,
    service_external_id: &str,
    start_min: i64,
    available: Option<i32>,
) -> String {
    let external = format!("slot-{}", &new_id().simple().to_string()[16..]);
    sqlx::query(
        "INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, \
                                       capacity, available_count, synced_at) \
         VALUES ($1, $2, $3, $4, date_trunc('minute', now()) + ($5::bigint * interval '1 minute'), \
                 date_trunc('minute', now()) + (($5::bigint + 30) * interval '1 minute'), 'Asia/Makassar', 4, $6, \
                 now())",
    )
    .bind(new_id())
    .bind(partner_id)
    .bind(service_external_id)
    .bind(&external)
    .bind(start_min)
    .bind(available)
    .execute(pool)
    .await
    .unwrap();
    external
}

async fn delete_slot(pool: &PgPool, partner_id: Uuid, external_id: &str) {
    sqlx::query(
        "UPDATE app.partner_slot SET deleted_at = now(), delete_reason = 'removed_by_partner' \
          WHERE partner_id = $1 AND external_id = $2",
    )
    .bind(partner_id)
    .bind(external_id)
    .execute(pool)
    .await
    .unwrap();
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

fn slot_ids(r: &Resp) -> Vec<String> {
    items(r)
        .iter()
        .map(|i| i["slot_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-401 AC1 (jadwal tersedia dalam zona waktu rekanan berlabel, AB-40), US-402 AC1 (dasar pilih slot),
// KEPUTUSAN-2061 (slot dipetakan ke ID pilihan layanan; selain itu tidak tampil), KU-09 (kuota salinan habis tidak
// ditawarkan), ADR-012 butir 4 (slot rekanan lain tidak terbaca)
#[tokio::test]
async fn lists_future_open_slots_of_the_offer_only_in_start_order() {
    let f = Fixture::new().await;
    let p = partner(&f.pool, "clinic", "active", "active").await;
    let st = service_type(&f.pool, Some("exempt"), None).await;
    let other_st = service_type(&f.pool, Some("exempt"), None).await;
    let o = offer(&f.pool, p, st, Some(100_000)).await;
    let other_service = offer(&f.pool, p, other_st, Some(100_000)).await;
    let key = o.to_string();

    let later = slot(&f.pool, p, &key, 180, Some(2)).await;
    let first = slot(&f.pool, p, &key, 60, None).await;
    let mid = slot(&f.pool, p, &key, 120, Some(1)).await;
    // Tidak tampil: lewat, kuota habis, terhapus, layanan lain di rekanan sama, rekanan lain dengan teks layanan
    // yang sama, dan `service_external_id` lama yang bukan ID pilihan layanan.
    slot(&f.pool, p, &key, -30, Some(3)).await;
    slot(&f.pool, p, &key, 90, Some(0)).await;
    let removed = slot(&f.pool, p, &key, 100, Some(3)).await;
    delete_slot(&f.pool, p, &removed).await;
    slot(&f.pool, p, &other_service.to_string(), 70, Some(3)).await;
    let q = partner(&f.pool, "clinic", "active", "active").await;
    slot(&f.pool, q, &key, 80, Some(3)).await;
    slot(&f.pool, p, "svc-umum", 85, Some(3)).await;

    let r = f.slots(o, "").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/service-offers/{offer_id}/slots");
    assert_eq!(slot_ids(&r), [first.clone(), mid, later], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], false, "{}", r.body);
    assert!(r.json()["data"]["next_cursor"].is_null(), "{}", r.body);
    let s = &items(&r)[0];
    let mut keys: Vec<&str> = s.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "available_count",
            "end_at",
            "slot_id",
            "start_at",
            "time_zone"
        ],
        "{s}"
    );
    assert_eq!(s["time_zone"], "Asia/Makassar");
    assert!(s["available_count"].is_null(), "{s}");
    assert_eq!(items(&r)[1]["available_count"], 1);
    for k in ["start_at", "end_at"] {
        let v = s[k].as_str().unwrap();
        assert!(v.ends_with('Z'), "{k}: {v}");
        time::OffsetDateTime::parse(v, &time::format_description::well_known::Rfc3339).unwrap();
    }

    // Layanan tanpa slot: daftar kosong, bukan galat.
    let r = f.slots(other_service, "").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(slot_ids(&r).len(), 1, "{}", r.body);
    let empty = offer(&f.pool, p, service_type(&f.pool, None, None).await, None).await;
    let r = f.slots(empty, "").await;
    assert_eq!((r.status, items(&r).len()), (200, 0), "{}", r.body);
}

// trace: coding-standards §2.5 (halaman berkursor), review T1 CR-035 DBA 3 (kursor membawa posisi utuh: slot cursor
// yang dihapus rekanan di antara halaman tidak menggeser halaman berikutnya)
#[tokio::test]
async fn pages_with_a_cursor_that_carries_the_full_position() {
    let f = Fixture::new().await;
    let p = partner(&f.pool, "lab", "active", "active").await;
    let o = offer(
        &f.pool,
        p,
        service_type(&f.pool, Some("exempt"), None).await,
        Some(50_000),
    )
    .await;
    let key = o.to_string();
    let mut want = Vec::new();
    for m in [60, 120, 180, 240, 300] {
        want.push(slot(&f.pool, p, &key, m, Some(1)).await);
    }
    // Dua slot pada jam yang sama: urutan diputus ID internal, tetap stabil antarhalaman.
    let twin = slot(&f.pool, p, &key, 300, Some(1)).await;
    want.push(twin);

    let r = f.slots(o, "?limit=2").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(slot_ids(&r), want[..2], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    // Slot terakhir halaman pertama dihapus rekanan: halaman berikutnya tetap mulai sesudah posisinya.
    delete_slot(&f.pool, p, &want[1]).await;
    let mut got = Vec::new();
    let mut next = Some(cursor);
    while let Some(c) = next {
        let r = f.slots(o, &format!("?limit=2&cursor={c}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        got.extend(slot_ids(&r));
        next = r.json()["data"]["next_cursor"].as_str().map(str::to_string);
    }
    assert_eq!(got[..2], want[2..4], "{got:?}");
    // Dua slot berjam sama: keduanya tepat sekali (urutan di antara keduanya menurut ID internal).
    let mut same_time = want[4..].to_vec();
    let mut last = got[2..].to_vec();
    last.sort();
    same_time.sort();
    assert_eq!(last, same_time, "{got:?}");
}

// trace: KU-03, ADR-012 butir 4 (layanan yang tidak tampil = 404 seragam), US-401/US-601 syarat tampil (sama dengan
// pemesanan US-402)
#[tokio::test]
async fn hidden_offers_answer_one_uniform_not_found() {
    let f = Fixture::new().await;
    let st = service_type(&f.pool, Some("exempt"), None).await;
    let mut hidden = Vec::new();
    for (kind, lifecycle, integration) in [
        ("clinic", "inactive", "active"),
        ("clinic", "active", "testing"),
        ("clinic", "active", "disrupted"),
        ("pharmacy", "active", "active"),
    ] {
        let p = partner(&f.pool, kind, lifecycle, integration).await;
        let o = offer(&f.pool, p, st, Some(10_000)).await;
        slot(&f.pool, p, &o.to_string(), 60, Some(1)).await;
        hidden.push(o.to_string());
    }
    let p = partner(&f.pool, "clinic", "active", "active").await;
    let deleted = offer(&f.pool, p, st, Some(10_000)).await;
    sqlx::query(
        "UPDATE app.partner_service_offer SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(deleted)
    .execute(&f.pool)
    .await
    .unwrap();
    hidden.push(deleted.to_string());
    let package = service_type(&f.pool, Some("exempt"), Some("mass_lab")).await;
    let corporate = offer(&f.pool, p, package, Some(10_000)).await;
    slot(&f.pool, p, &corporate.to_string(), 60, Some(1)).await;
    hidden.push(corporate.to_string());
    hidden.push(new_id().to_string());
    hidden.push("bukan-uuid".to_string());

    let mut messages = Vec::new();
    for o in &hidden {
        let r = f.slots(o, "").await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{o}: {}",
            r.body
        );
        messages.push(r.json()["metadata"]["message"].clone());
    }
    messages.dedup();
    assert_eq!(messages.len(), 1, "{messages:?}");
    common::assert_gagal("GET", "/patient/v1/service-offers/{offer_id}/slots");
}

// trace: coding-standards §7.3 (parameter tidak valid 422 dengan field; cursor rusak ditolak, bukan diabaikan)
#[tokio::test]
async fn malformed_cursor_and_limit_are_rejected() {
    let f = Fixture::new().await;
    let p = partner(&f.pool, "clinic", "active", "active").await;
    let o = offer(
        &f.pool,
        p,
        service_type(&f.pool, Some("exempt"), None).await,
        Some(10_000),
    )
    .await;
    let bare_uuid = format!("cursor={}", new_id());
    for (query, field) in [
        ("cursor=bukan-kursor", "cursor"),
        (bare_uuid.as_str(), "cursor"),
        ("cursor=1795000000123456.bukan-uuid", "cursor"),
        (
            "cursor=99999999999999999999999.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
            "cursor",
        ),
        ("limit=0", "limit"),
        ("limit=101", "limit"),
        ("limit=x", "$query"),
        ("unknown=1", "$query"),
    ] {
        let r = f.slots(o, &format!("?{query}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{query}: {}",
            r.body
        );
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{query}: {}",
            r.body
        );
    }
}

// trace: ADR-012 butir 1, KEPUTUSAN-120 (hanya akun pasien realm pasien), coding-standards §7.3 butir 1-2
#[tokio::test]
async fn non_patient_tokens_are_rejected() {
    let f = Fixture::new().await;
    let (_, admin_subject) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_subject);
    let path = format!("/patient/v1/service-offers/{}/slots", new_id());
    let none = request(f.addr, "GET", &path, &[]).await;
    common::assert_envelope("GET", &path, &none);
    assert_eq!(none.status, 401, "{}", none.body);
    let wrong = request(
        f.addr,
        "GET",
        &path,
        &[&format!("Authorization: Bearer {admin}")],
    )
    .await;
    common::assert_envelope("GET", &path, &wrong);
    assert_eq!(wrong.status, 401, "{}", wrong.body);
}

fn bookable_of(partner: &Value, offer_id: Uuid) -> Value {
    partner["services"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == offer_id.to_string())
        .unwrap_or_else(|| panic!("layanan {offer_id} tidak ada: {partner}"))["bookable"]
        .clone()
}

// trace: KEPUTUSAN-2062, KEPUTUSAN-2063 (dapat dipesan = harga tersedia dan "Bebas PPN"; belum ditandai Keuangan atau
// "Kena PPN" = tidak dapat dipesan tetapi tetap tampil), TD-729(3), KEPUTUSAN-1140
#[tokio::test]
async fn catalog_services_flag_whether_they_can_be_booked() {
    let f = Fixture::new().await;
    let p = partner(&f.pool, "clinic", "active", "active").await;
    let exempt = offer(
        &f.pool,
        p,
        service_type(&f.pool, Some("exempt"), None).await,
        Some(100_000),
    )
    .await;
    let unmarked = offer(
        &f.pool,
        p,
        service_type(&f.pool, None, None).await,
        Some(100_000),
    )
    .await;
    let taxable = offer(
        &f.pool,
        p,
        service_type(&f.pool, Some("taxable"), None).await,
        Some(100_000),
    )
    .await;
    let unpriced = offer(
        &f.pool,
        p,
        service_type(&f.pool, Some("exempt"), None).await,
        None,
    )
    .await;
    let want = [
        (exempt, true, Value::from(110_000)),
        (unmarked, false, Value::from(110_000)),
        (taxable, false, Value::from(110_000)),
        (unpriced, false, Value::Null),
    ];

    let r = f.get(&format!("/patient/v1/partners/{p}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    for (o, bookable, _) in &want {
        assert_eq!(
            bookable_of(&d, *o),
            Value::from(*bookable),
            "{o}: {}",
            r.body
        );
    }
    // Informasi biaya US-601 (tanpa login) membawa penanda yang sama.
    for (o, bookable, price) in &want {
        let r = request(
            f.addr,
            "GET",
            &format!("/patient/v1/service-offers/{o}"),
            &[],
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(
            r.json()["data"]["bookable"],
            Value::from(*bookable),
            "{}",
            r.body
        );
        assert_eq!(&r.json()["data"]["patient_price_idr"], price, "{}", r.body);
    }
}
