//! Cari dan pilih tenaga kesehatan untuk aplikasi pasien `GET /patient/v1/health-workers`,
//! `GET /patient/v1/health-workers/{health_worker_id}`, dan `GET /patient/v1/health-workers/{health_worker_id}/slots`
//! (US-303 AC1-AC3) lewat HTTP sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan, validator
//! token realm uji, resolver akun dan penjaga sesi di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime
//! `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: hanya tenaga kesehatan siap melayani (AB-54) dengan slot di masa depan yang tampil; negatif per syarat
//! (menunggu/ditolak verifikasi, terhapus, akun nonaktif, SIP berakhir atau belum disetujui, STR belum disetujui,
//! klinik nonaktif atau belum terintegrasi, tanpa tarif, tarif baru berlaku nanti, hanya slot lampau/terhapus, profesi
//! bertanda PPN `taxable` atau belum ditandai, TD-1204); harga
//! = tarif berlaku terbaru + margin klinik; kartu tanpa data pribadi lain, tarif rekanan, dan margin; filter jenis dan
//! nama; urutan slot terdekat lalu nama lalu ID dan halaman berkursor (termasuk cursor tenaga kesehatan
//! yang tidak lagi tampil); hasil kosong tanpa galat; kartu dan slot dengan 404 seragam; parameter tidak valid; token
//! bukan pasien. Data sintetis dengan token nama unik per test, sehingga tenaga kesehatan test lain di database yang
//! sama tidak terbaca.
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
        // Tanda PPN per profesi (KEPUTUSAN-2287; hanya `exempt` dapat dipesan dan ditawarkan, TD-1204). Nilai dokter
        // dan psikolog sama dengan `ordering_consultation_booking.rs` (database efemeral bersama; baris yang sudah ada
        // tidak diubah). Tenaga medis sengaja tanpa tanda (belum ditandai Keuangan).
        for (profession, tax) in [
            ("doctor", "exempt"),
            ("psychologist", "taxable"),
            ("physiotherapist", "exempt"),
        ] {
            sqlx::query(
                "INSERT INTO app.consultation_tax_treatment (id, profession, tax_treatment) VALUES ($1, $2, $3) \
                 ON CONFLICT (profession) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(profession)
            .bind(tax)
            .execute(&pool)
            .await
            .unwrap();
        }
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

/// Token nama unik per test (huruf saja, supaya pencarian nama tidak memakai wildcard).
fn token() -> String {
    new_id()
        .simple()
        .to_string()
        .chars()
        .map(|c| {
            if c.is_ascii_digit() {
                (b'a' + (c as u8 - b'0')) as char
            } else {
                c
            }
        })
        .collect()
}

/// Klinik rekanan sintetis dengan margin rekanan 10% (aturan rekanan menang atas margin default, KEPUTUSAN-1310).
async fn clinic(pool: &PgPool, name: &str, lifecycle: &str, integration: &str) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 1', 'Sulawesi Selatan', 'Kota Makassar', 'Asia/Makassar', \
                 'own_system', $3, $4, now())",
    )
    .bind(id)
    .bind(name)
    .bind(lifecycle)
    .bind(integration)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, fixed_idr, effective_from) \
         VALUES ($1, $2, 'percent', 1000, NULL, clock_timestamp())",
    )
    .bind(new_id())
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn stored_file(pool: &PgPool) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.stored_file \
           (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'health_worker_license_document', 'image/jpeg', 1024, '\\x00', now())",
    )
    .bind(id)
    .bind(format!("uji/{}", files::random_hex(12)))
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Bentuk tenaga kesehatan sintetis.
#[derive(Clone, Copy)]
struct Shape {
    profession: &'static str,
    verification: &'static str,
    account_status: &'static str,
    /// Umur SIP dalam hari dari hari ini WIB (negatif = sudah berakhir).
    sip_days: i32,
    sip_review: &'static str,
    str_review: &'static str,
}

const READY: Shape = Shape {
    profession: "doctor",
    verification: "approved",
    account_status: "active",
    sip_days: 365,
    sip_review: "approved",
    str_review: "approved",
};

/// Tenaga kesehatan sintetis bernama `name` di klinik `partner`; mengembalikan ID profil.
async fn health_worker(pool: &PgPool, partner: Uuid, name: &str, s: Shape) -> Uuid {
    let account = new_id();
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'health_worker', 'nakes', $2, $3, $4, now(), $5)",
    )
    .bind(account)
    .bind(format!("sub-nakes-{}", account.simple()))
    .bind(format!("nakes-{}@contoh.invalid", account.simple()))
    .bind(s.account_status)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, \
                                        approved_at) \
         VALUES ($1, $2, $3, $4, $5, $6, CASE WHEN $6 = 'approved' THEN now() END)",
    )
    .bind(id)
    .bind(account)
    .bind(partner)
    .bind(name)
    .bind(s.profession)
    .bind(s.verification)
    .execute(pool)
    .await
    .unwrap();
    for (kind, review, days) in [
        ("str", s.str_review, None),
        ("sip", s.sip_review, Some(s.sip_days)),
    ] {
        let decided = review != "pending";
        sqlx::query(
            "INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, \
                                                    expires_on, file_id, review_status, reviewed_at, reviewed_by, \
                                                    rejection_reason) \
             VALUES ($1, $2, $3, 'NOMOR-SINTETIS', (now() AT TIME ZONE 'Asia/Jakarta')::date + $4::int, $5, $6, \
                     CASE WHEN $7 THEN now() END, CASE WHEN $7 THEN $8::uuid END, \
                     CASE WHEN $6 = 'rejected' THEN 'Alasan sintetis' END)",
        )
        .bind(new_id())
        .bind(id)
        .bind(kind)
        .bind(days)
        .bind(stored_file(pool).await)
        .bind(review)
        .bind(decided)
        .bind(account)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

/// Tarif jenis `mode` yang berlaku `offset_secs` detik dari sekarang (jam database).
async fn rate(pool: &PgPool, hw: Uuid, mode: &str, fee_idr: i64, minutes: i32, offset_secs: i64) {
    sqlx::query(
        "INSERT INTO app.consultation_rate (id, health_worker_id, consultation_mode, fee_idr, duration_minutes, \
                                            effective_from) \
         VALUES ($1, $2, $3, $4, $5, clock_timestamp() + ($6::bigint * interval '1 second'))",
    )
    .bind(new_id())
    .bind(hw)
    .bind(mode)
    .bind(fee_idr)
    .bind(minutes)
    .bind(offset_secs)
    .execute(pool)
    .await
    .unwrap();
}

/// Slot jenis `mode` yang mulai `start_hours` jam dari sekarang (negatif = lampau), lama 30 menit.
async fn slot(pool: &PgPool, hw: Uuid, mode: &str, start_hours: i32) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
         VALUES ($1, $2, $3, date_trunc('minute', now()) + make_interval(hours => $4), \
                 date_trunc('minute', now()) + make_interval(hours => $4, mins => 30))",
    )
    .bind(id)
    .bind(hw)
    .bind(mode)
    .bind(start_hours)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn slot_start(pool: &PgPool, id: Uuid) -> String {
    let t: time::OffsetDateTime =
        sqlx::query_scalar("SELECT start_at FROM app.consultation_slot WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// Tenaga kesehatan siap melayani dengan tarif chat dan slot chat 2 jam lagi.
async fn ready(pool: &PgPool, partner: Uuid, name: &str, profession: &'static str) -> Uuid {
    let hw = health_worker(
        pool,
        partner,
        name,
        Shape {
            profession,
            ..READY
        },
    )
    .await;
    rate(pool, hw, "chat", 50_000, 30, 0).await;
    slot(pool, hw, "chat", 2).await;
    hw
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
        .map(|i| i["full_name"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-303 AC1, AC2, AB-54, AB-10, US-301 AC2/AC3/AC5 (siap melayani, harga = tarif berlaku + margin, kartu)
#[tokio::test]
async fn search_shows_only_ready_health_workers_with_future_slots_and_priced_card() {
    let f = Fixture::new().await;
    let t = token();
    let clinic_name = format!("Klinik Sehat {t}");
    let k = clinic(&f.pool, &clinic_name, "active", "active").await;

    // dr. A: chat (tarif lama lalu baru, keduanya sudah berlaku) dan video; slot lampau dan terhapus diabaikan.
    let a = health_worker(&f.pool, k, &format!("dr. A {t}"), READY).await;
    rate(&f.pool, a, "chat", 60_000, 30, 0).await;
    rate(&f.pool, a, "chat", 75_000, 30, 0).await;
    rate(&f.pool, a, "chat", 1_000_000, 30, 3_600).await; // berlaku nanti: belum dipakai (US-301 AC3)
    rate(&f.pool, a, "video", 100_000, 45, 0).await;
    slot(&f.pool, a, "chat", -2).await;
    let deleted = slot(&f.pool, a, "video", 1).await;
    sqlx::query(
        "UPDATE app.consultation_slot SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(deleted)
    .execute(&f.pool)
    .await
    .unwrap();
    let a_chat = slot(&f.pool, a, "chat", 5).await;
    let a_video = slot(&f.pool, a, "video", 3).await;

    // B: fisioterapis, SIP berakhir hari ini (masih berlaku menurut tanggal WIB).
    let b = health_worker(
        &f.pool,
        k,
        &format!("B Fisio {t}"),
        Shape {
            profession: "physiotherapist",
            sip_days: 0,
            ..READY
        },
    )
    .await;
    rate(&f.pool, b, "video", 120_000, 60, 0).await;
    slot(&f.pool, b, "video", 4).await;

    // Tidak tampil (US-303 AC1, AB-54, US-202 AC2, US-204 AC2, US-205 AC2, US-207 AC1, US-301 AC2).
    let inactive_clinic = clinic(
        &f.pool,
        &format!("Klinik Nonaktif {t}"),
        "inactive",
        "active",
    )
    .await;
    let unintegrated = clinic(&f.pool, &format!("Klinik Uji {t}"), "active", "testing").await;
    for (label, partner, shape) in [
        (
            "X Menunggu",
            k,
            Shape {
                verification: "pending",
                ..READY
            },
        ),
        (
            "X Ditolak",
            k,
            Shape {
                verification: "rejected",
                ..READY
            },
        ),
        (
            "X AkunNonaktif",
            k,
            Shape {
                account_status: "inactive",
                ..READY
            },
        ),
        (
            "X SipBerakhir",
            k,
            Shape {
                sip_days: -1,
                ..READY
            },
        ),
        (
            "X SipMenunggu",
            k,
            Shape {
                sip_review: "pending",
                ..READY
            },
        ),
        (
            "X StrMenunggu",
            k,
            Shape {
                str_review: "pending",
                ..READY
            },
        ),
        ("X KlinikNonaktif", inactive_clinic, READY),
        ("X KlinikBelumTerintegrasi", unintegrated, READY),
        // Tanda PPN profesi bukan `exempt` (KEPUTUSAN-2287, TD-1204): pemesanan `3213`, jadi tidak ditawarkan.
        (
            "X PsikologKenaPpn",
            k,
            Shape {
                profession: "psychologist",
                ..READY
            },
        ),
        (
            "X TenagaMedisBelumDitandai",
            k,
            Shape {
                profession: "medical_staff",
                ..READY
            },
        ),
    ] {
        let hw = health_worker(&f.pool, partner, &format!("{label} {t}"), shape).await;
        rate(&f.pool, hw, "chat", 50_000, 30, 0).await;
        slot(&f.pool, hw, "chat", 2).await;
    }
    let no_rate = health_worker(&f.pool, k, &format!("X TanpaTarif {t}"), READY).await;
    slot(&f.pool, no_rate, "chat", 2).await;
    let rate_later = health_worker(&f.pool, k, &format!("X TarifNanti {t}"), READY).await;
    rate(&f.pool, rate_later, "chat", 50_000, 30, 3_600).await;
    slot(&f.pool, rate_later, "chat", 2).await;
    let past_only = health_worker(&f.pool, k, &format!("X SlotLampau {t}"), READY).await;
    rate(&f.pool, past_only, "chat", 50_000, 30, 0).await;
    slot(&f.pool, past_only, "chat", -1).await;
    let other_mode = health_worker(&f.pool, k, &format!("X SlotJenisLain {t}"), READY).await;
    rate(&f.pool, other_mode, "chat", 50_000, 30, 0).await;
    slot(&f.pool, other_mode, "video", 2).await;
    let removed = ready(&f.pool, k, &format!("X Terhapus {t}"), "doctor").await;
    sqlx::query(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(removed)
    .execute(&f.pool)
    .await
    .unwrap();

    let path = format!("/patient/v1/health-workers?q={t}");
    let r = f.get(&path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/health-workers");
    // Urut slot terdekat (KEPUTUSAN-2023): dr. A (video 3 jam lagi) sebelum B (4 jam lagi) walau namanya lebih akhir.
    assert_eq!(names(&r), [format!("dr. A {t}"), format!("B Fisio {t}")]);
    assert_eq!(r.json()["data"]["has_more"], false, "{}", r.body);

    let list = items(&r);
    let card_a = &list[0];
    assert_eq!(card_a["id"], a.hyphenated().to_string());
    assert_eq!(card_a["profession"], "doctor");
    assert_eq!(card_a["clinic"]["id"], k.hyphenated().to_string());
    assert_eq!(card_a["clinic"]["display_name"], clinic_name);
    assert_eq!(card_a["clinic"]["city_name"], "Kota Makassar");
    let modes = card_a["modes"].as_array().unwrap();
    assert_eq!(modes.len(), 2, "{card_a}");
    assert_eq!(modes[0]["mode"], "chat");
    assert_eq!(
        modes[0]["price_idr"], 82_500,
        "tarif berlaku terbaru 75.000 + margin 10%"
    );
    assert_eq!(modes[0]["duration_minutes"], 30);
    assert_eq!(
        modes[0]["next_slot_start_at"],
        slot_start(&f.pool, a_chat).await
    );
    assert_eq!(modes[1]["mode"], "video");
    assert_eq!(modes[1]["price_idr"], 110_000);
    assert_eq!(modes[1]["duration_minutes"], 45);
    assert_eq!(
        modes[1]["next_slot_start_at"],
        slot_start(&f.pool, a_video).await
    );
    assert_eq!(
        card_a["next_slot_start_at"],
        slot_start(&f.pool, a_video).await
    );
    // Kartu tanpa data pribadi lain, tarif rekanan, dan margin (AB-13).
    let mut keys: Vec<&str> = card_a
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "clinic",
            "full_name",
            "id",
            "modes",
            "next_slot_start_at",
            "profession"
        ]
    );
    for forbidden in [
        "NOMOR-SINTETIS",
        "account",
        "fee_idr",
        "margin",
        "@contoh.invalid",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}: {}", r.body);
    }
    let card_b = &list[1];
    assert_eq!(card_b["profession"], "physiotherapist");
    assert_eq!(card_b["modes"].as_array().unwrap().len(), 1);
    assert_eq!(card_b["modes"][0]["price_idr"], 132_000);

    // Filter jenis (AC1).
    let r = f
        .get(&format!(
            "/patient/v1/health-workers?q={t}&profession=physiotherapist"
        ))
        .await;
    assert_eq!(names(&r), [format!("B Fisio {t}")]);
    let r = f
        .get(&format!(
            "/patient/v1/health-workers?q={t}&profession=psychologist"
        ))
        .await;
    assert_eq!(
        (r.status, items(&r).len()),
        (200, 0),
        "AC3: kosong bukan galat (psikolog kena PPN tidak ditawarkan)"
    );
    // Pencarian nama tidak peka huruf besar/kecil, sebagai teks biasa.
    let r = f
        .get(&format!(
            "/patient/v1/health-workers?q=DR.%20A%20{}",
            t.to_uppercase()
        ))
        .await;
    assert_eq!(names(&r), [format!("dr. A {t}")]);
    let r = f.get(&format!("/patient/v1/health-workers?q=%25{t}")).await;
    assert_eq!(items(&r).len(), 0, "{}", r.body);
}

/// Titik acuan waktu slot: menit penuh sehari dari sekarang (jam database), supaya slot yang sama cepat benar-benar sama.
async fn base_time(pool: &PgPool) -> time::OffsetDateTime {
    sqlx::query_scalar("SELECT date_trunc('minute', now()) + interval '1 day'")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Slot jenis `mode` yang mulai tepat `at`, lama 30 menit.
async fn slot_at(pool: &PgPool, hw: Uuid, mode: &str, at: time::OffsetDateTime) {
    sqlx::query(
        "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
         VALUES ($1, $2, $3, $4, $4 + interval '30 minutes')",
    )
    .bind(new_id())
    .bind(hw)
    .bind(mode)
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
}

fn rfc3339(t: time::OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

/// Tenaga kesehatan siap melayani dengan tarif chat 50.000 dan satu slot chat `minutes` menit setelah `base`.
async fn ready_at(
    pool: &PgPool,
    partner: Uuid,
    name: &str,
    base: time::OffsetDateTime,
    minutes: i64,
) -> Uuid {
    let hw = health_worker(pool, partner, name, READY).await;
    rate(pool, hw, "chat", 50_000, 30, 0).await;
    slot_at(pool, hw, "chat", base + time::Duration::minutes(minutes)).await;
    hw
}

fn ids(r: &Resp) -> Vec<String> {
    items(r)
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect()
}

/// Semua halaman `path` dengan `limit`; setiap halaman tidak kosong, `has_more` benar kecuali halaman terakhir.
async fn all_pages(f: &Fixture, path: &str, limit: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..50 {
        let page = match &cursor {
            Some(c) => format!("{path}&limit={limit}&cursor={c}"),
            None => format!("{path}&limit={limit}"),
        };
        let r = f.get(&page).await;
        assert_eq!(r.status, 200, "{page}: {}", r.body);
        let got = ids(&r);
        assert!(!got.is_empty() && got.len() <= limit, "{page}: {}", r.body);
        out.extend(got);
        if r.json()["data"]["has_more"] == false {
            assert!(r.json()["data"]["next_cursor"].is_null(), "{}", r.body);
            return out;
        }
        cursor = Some(
            r.json()["data"]["next_cursor"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    panic!("halaman tidak berakhir: {path}");
}

// trace: KEPUTUSAN-2023 (urut slot kosong terdekat di antara jenis yang dapat dipesan, lalu nama, lalu ID), US-303
// AC1/AC2, US-301 AC2/AC5 (jenis tanpa tarif atau tanpa harga tidak ikut kunci urutan)
#[tokio::test]
async fn search_orders_by_nearest_bookable_slot_then_name_then_id() {
    let f = Fixture::new().await;
    let t = token();
    let base = base_time(&f.pool).await;
    let at = |m: i64| base + time::Duration::minutes(m);
    let k = clinic(&f.pool, &format!("Klinik Urut {t}"), "active", "active").await;

    let zeta = ready_at(&f.pool, k, &format!("Zeta {t}"), base, 60).await;
    let beta = ready_at(&f.pool, k, &format!("Beta {t}"), base, 120).await;
    // Alfa: hanya video, slot sama cepat dengan Beta -> nama memutus seri.
    let alfa = health_worker(&f.pool, k, &format!("Alfa {t}"), READY).await;
    rate(&f.pool, alfa, "video", 50_000, 30, 0).await;
    slot_at(&f.pool, alfa, "video", at(120)).await;
    // Nama dan slot sama persis -> ID memutus seri.
    let mut same = [
        ready_at(&f.pool, k, &format!("Sama {t}"), base, 180).await,
        ready_at(&f.pool, k, &format!("Sama {t}"), base, 180).await,
    ];
    same.sort_unstable();
    // Mahal: tarif chat tidak dapat diberi harga (melewati batas Rupiah setelah margin) -> slot chat 30 menit lagi
    // tidak ikut; kuncinya slot video.
    let mahal = health_worker(&f.pool, k, &format!("Mahal {t}"), READY).await;
    rate(&f.pool, mahal, "chat", 999_999_999_999, 30, 0).await;
    slot_at(&f.pool, mahal, "chat", at(30)).await;
    rate(&f.pool, mahal, "video", 50_000, 30, 0).await;
    slot_at(&f.pool, mahal, "video", at(240)).await;
    // Awal: slot video 10 menit lagi tanpa tarif video -> kuncinya slot chat.
    let awal = ready_at(&f.pool, k, &format!("Awal {t}"), base, 300).await;
    slot_at(&f.pool, awal, "video", at(10)).await;
    // Antara: akun nonaktif, seri dengan Alfa/Beta dan namanya di antara keduanya -> gugur setelah SQL.
    let antara = health_worker(
        &f.pool,
        k,
        &format!("Antara {t}"),
        Shape {
            account_status: "inactive",
            ..READY
        },
    )
    .await;
    rate(&f.pool, antara, "chat", 50_000, 30, 0).await;
    slot_at(&f.pool, antara, "chat", at(120)).await;

    let expected: Vec<String> = [zeta, alfa, beta, same[0], same[1], mahal, awal]
        .iter()
        .map(|i| i.hyphenated().to_string())
        .collect();
    let path = format!("/patient/v1/health-workers?q={t}");
    let r = f.get(&format!("{path}&limit=100")).await;
    assert_eq!(ids(&r), expected, "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], false);
    let slots: Vec<String> = items(&r)
        .iter()
        .map(|i| i["next_slot_start_at"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        slots,
        [60, 120, 120, 180, 180, 240, 300].map(|m| rfc3339(at(m)))
    );
    let mahal_card = &items(&r)[5];
    assert_eq!(
        mahal_card["modes"].as_array().unwrap().len(),
        1,
        "{mahal_card}"
    );
    assert_eq!(mahal_card["modes"][0]["mode"], "video");
    let awal_card = &items(&r)[6];
    assert_eq!(
        awal_card["modes"].as_array().unwrap().len(),
        1,
        "{awal_card}"
    );
    assert_eq!(awal_card["modes"][0]["mode"], "chat");

    // Halaman berurutan untuk beberapa ukuran: tanpa ganda, tanpa celah, termasuk melewati baris yang gugur.
    for limit in [1, 2, 3, 6, 7] {
        assert_eq!(all_pages(&f, &path, limit).await, expected, "limit {limit}");
    }
    // Filter jenis tetap memakai urutan yang sama.
    let r = f.get(&format!("{path}&profession=doctor")).await;
    assert_eq!(ids(&r), expected, "{}", r.body);
}

// trace: KEPUTUSAN-2023 (cursor membawa posisi utuh: tenaga kesehatan cursor yang tidak lagi tampil tidak membuat
// halaman berikutnya kosong)
#[tokio::test]
async fn search_cursor_survives_hidden_health_worker() {
    let f = Fixture::new().await;
    let t = token();
    let base = base_time(&f.pool).await;
    let k = clinic(&f.pool, &format!("Klinik Kursor {t}"), "active", "active").await;
    let c1 = ready_at(&f.pool, k, &format!("C1 {t}"), base, 60).await;
    let c2 = ready_at(&f.pool, k, &format!("C2 {t}"), base, 120).await;
    let c3 = ready_at(&f.pool, k, &format!("C3 {t}"), base, 180).await;
    let path = format!("/patient/v1/health-workers?q={t}&limit=1");

    let r = f.get(&path).await;
    assert_eq!(ids(&r), [c1.hyphenated().to_string()], "{}", r.body);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    // C1 terhapus di antara dua halaman.
    sqlx::query(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(c1)
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.get(&format!("{path}&cursor={cursor}")).await;
    assert_eq!(ids(&r), [c2.hyphenated().to_string()], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    // C2 kehilangan slotnya (terhapus) di antara dua halaman: cursor tetap berlaku.
    sqlx::query(
        "UPDATE app.consultation_slot SET deleted_at = now(), delete_reason = 'uji' WHERE health_worker_id = $1",
    )
    .bind(c2)
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.get(&format!("{path}&cursor={cursor}")).await;
    assert_eq!(ids(&r), [c3.hyphenated().to_string()], "{}", r.body);
    assert_eq!(r.json()["data"]["has_more"], false);
}

// trace: US-303 AC2 (kartu dan jadwal), US-304 AC1 (slot yang dapat dipilih), KU-03 (404 seragam)
#[tokio::test]
async fn detail_and_slots_follow_the_same_visibility() {
    let f = Fixture::new().await;
    let t = token();
    let k = clinic(&f.pool, &format!("Klinik Detail {t}"), "active", "active").await;
    let a = health_worker(&f.pool, k, &format!("dr. Detail {t}"), READY).await;
    rate(&f.pool, a, "chat", 75_000, 30, 0).await;
    rate(&f.pool, a, "video", 100_000, 45, 0).await;
    let c1 = slot(&f.pool, a, "chat", 3).await;
    let v1 = slot(&f.pool, a, "video", 1).await;
    let c2 = slot(&f.pool, a, "chat", 6).await;
    slot(&f.pool, a, "chat", -1).await;

    let path = format!("/patient/v1/health-workers/{a}");
    let r = f.get(&path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/health-workers/{health_worker_id}");
    assert_eq!(r.json()["data"]["full_name"], format!("dr. Detail {t}"));
    assert_eq!(r.json()["data"]["modes"].as_array().unwrap().len(), 2);

    let r = f.get(&format!("{path}/slots")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/health-workers/{health_worker_id}/slots");
    let ids: Vec<String> = items(&r)
        .iter()
        .map(|s| s["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(ids, [v1, c1, c2].map(|i| i.hyphenated().to_string()));
    assert_eq!(items(&r)[0]["mode"], "video");
    assert_eq!(items(&r)[0]["start_at"], slot_start(&f.pool, v1).await);

    let r = f.get(&format!("{path}/slots?mode=chat&limit=1")).await;
    assert_eq!(items(&r)[0]["id"], c1.hyphenated().to_string());
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = f
        .get(&format!("{path}/slots?mode=chat&limit=1&cursor={cursor}"))
        .await;
    assert_eq!(items(&r)[0]["id"], c2.hyphenated().to_string());
    assert_eq!(r.json()["data"]["has_more"], false);

    // Jenis tanpa tarif tidak dapat dipesan: slotnya tidak ditawarkan (US-301 AC2).
    let b = health_worker(&f.pool, k, &format!("dr. ChatSaja {t}"), READY).await;
    rate(&f.pool, b, "chat", 75_000, 30, 0).await;
    slot(&f.pool, b, "chat", 2).await;
    slot(&f.pool, b, "video", 3).await;
    let r = f
        .get(&format!("/patient/v1/health-workers/{b}/slots?mode=video"))
        .await;
    assert_eq!((r.status, items(&r).len()), (200, 0), "{}", r.body);
    let r = f
        .get(&format!("/patient/v1/health-workers/{b}/slots"))
        .await;
    assert_eq!(items(&r).len(), 1, "{}", r.body);

    // NEG: tidak siap melayani, tidak ada, atau ID bukan UUID = 404 3001 yang sama.
    let pending = health_worker(
        &f.pool,
        k,
        &format!("dr. Menunggu {t}"),
        Shape {
            verification: "pending",
            ..READY
        },
    )
    .await;
    rate(&f.pool, pending, "chat", 75_000, 30, 0).await;
    slot(&f.pool, pending, "chat", 2).await;
    for id in [
        pending.hyphenated().to_string(),
        new_id().hyphenated().to_string(),
        "bukan-uuid".into(),
    ] {
        for p in [
            format!("/patient/v1/health-workers/{id}"),
            format!("/patient/v1/health-workers/{id}/slots"),
        ] {
            let r = f.get(&p).await;
            assert_eq!(
                (r.status, rc(&r).as_str()),
                (404, "3001"),
                "{p}: {}",
                r.body
            );
        }
    }
    common::assert_gagal("GET", "/patient/v1/health-workers/{health_worker_id}");
    common::assert_gagal("GET", "/patient/v1/health-workers/{health_worker_id}/slots");
}

// trace: coding-standards §2.5, US-303 AC1 (parameter tidak valid 422 1001)
#[tokio::test]
async fn invalid_parameters_are_rejected() {
    let f = Fixture::new().await;
    let long_q = format!("q={}", "a".repeat(101));
    for (query, field) in [
        ("profession=bidan", "$query"),
        ("limit=0", "limit"),
        ("limit=101", "limit"),
        ("cursor=bukan-uuid", "cursor"),
        // Cursor lama (UUID saja) dan cursor rusak ditolak, bukan halaman kosong (KEPUTUSAN-2023).
        ("cursor=0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b", "cursor"),
        (
            "cursor=1893895200000000.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.%2A%2A",
            "cursor",
        ),
        (long_q.as_str(), "q"),
        ("unknown=1", "$query"),
    ] {
        let r = f.get(&format!("/patient/v1/health-workers?{query}")).await;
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
    common::assert_gagal("GET", "/patient/v1/health-workers");
    let r = f
        .get(&format!(
            "/patient/v1/health-workers/{}/slots?mode=phone",
            new_id()
        ))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
}

// trace: ADR-012 butir 1, KEPUTUSAN-120 (hanya akun pasien realm pasien)
#[tokio::test]
async fn non_patient_tokens_are_rejected() {
    let f = Fixture::new().await;
    let (_, admin_subject) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_subject);
    for path in [
        "/patient/v1/health-workers".to_string(),
        format!("/patient/v1/health-workers/{}", new_id()),
        format!("/patient/v1/health-workers/{}/slots", new_id()),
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
