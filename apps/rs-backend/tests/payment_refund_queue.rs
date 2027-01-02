//! Antrean Keuangan dana pasien yang perlu dikembalikan secara manual (TD-1205, TD-749(c) bagian manual,
//! KEPUTUSAN-2029; T1 pembayaran ADR-015) lewat router produksi terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Penerimaan dana sintetis ditulis langsung lewat tabel (pola `common::patient_order_capture_fixture`): pesanan
//! "Menunggu pembayaran" milik pasien baru, harga terkunci dan percobaan sebagai role migrasi, lalu penerimaan dengan
//! hasil penilaian tertentu. Jalur penilaian sungguhan (`assess_receipt`) diuji di `payment_patient_registration`.
//! Isolasi (DB dipakai bersama secara paralel): penerimaan test ini dicatat pada tahun 2091, sehingga selalu di urutan
//! teratas antrean (terbaru dulu) dan test lain tidak menyisip di antaranya.
//!
//! Skenario: Keuangan melihat RF-12, RF-13, RF-14 terbaru dulu dengan referensi pembayaran, nominal, metode, nomor
//! pesanan, rekanan, dan status pesanan; penerimaan `captured` tidak tampil; tanpa data pasien; filter per kasus;
//! paginasi cursor tanpa duplikat. Negatif: Super Admin, Verifikator, Layanan Pelanggan `403`; token pasien, korporat,
//! dan tanpa token `401`; kasus, cursor, jumlah item, dan parameter tidak dikenal `422`; semuanya tanpa data.
//!
//! Refund dana ini (US-806, US-802 AC3; TD-1605): Keuangan membuat refund RF-14 seluruh dana (juga RF-12 yang belum
//! punya refund) sekali saja, kiriman ulang dan permintaan bersamaan tanpa refund kedua, antrean menampilkan refund-nya,
//! E-08 lengkap; hanya Keuangan (`403` lain, `401` realm lain), penerimaan tidak dikenal atau `captured` `404`; refund
//! RF-14 otomatis oleh sistem sesudah PB-16 habis (kalender hari kerja, hari libur tidak dihitung), tidak sebelum batas,
//! dan tidak atas dana yang sudah di-refund Keuangan. Isolasi: dana refund Keuangan dicatat Mei 2091 (di bawah baris
//! test antrean Juni 2091), dana PB-16 Maret 2090 dengan jam aplikasi tetap 2090 sehingga putaran tidak menyentuh dana
//! test lain di berkas ini.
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
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;

const QUEUE: &str = "/backoffice/v1/patient-refund-queue";

fn refund_path(receipt: impl std::fmt::Display) -> String {
    format!("{QUEUE}/{receipt}/refund")
}
const PRICE: i64 = 110_000;

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Karakter alfabet nomor pesanan (tanpa I, L, O, U).
fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    owner: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let files = Arc::new(common::unused_file_storage());
    let keys = TestKeys::generate();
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
    World {
        addr,
        keys,
        app,
        owner,
    }
}

/// Satu pesanan sintetis beserta penerimaan dananya.
struct Funds {
    order_id: Uuid,
    order_number: String,
    partner_name: String,
    receipt_id: Uuid,
    gateway_order_ref: String,
}

impl World {
    /// Admin Ruang Sehat aktif dengan sub-peran `roles` dan akses semua aplikasi; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-refund-{}", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                      full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) \
                            RETURNING account_id) \
                 INSERT INTO app.rs_admin_app_access (id, account_id, app) \
                 SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), \
                        ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) \
                        AS v(app) \
                 ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(*r)
            .execute(&self.app)
            .await
            .unwrap();
        }
        sub
    }

    async fn get(&self, bearer: Option<String>, query: &str) -> Resp {
        let path = format!("{QUEUE}{query}");
        match bearer {
            Some(b) => common::request(self.addr, "GET", &path, &[&b]).await,
            None => common::request(self.addr, "GET", &path, &[]).await,
        }
    }

    fn admin_bearer(&self, sub: &str) -> Option<String> {
        Some(format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        ))
    }

    /// Pesanan pendaftaran klinik "Menunggu pembayaran" milik pasien baru, dengan harga terkunci dan satu percobaan
    /// per penerimaan; penerimaan `outcomes` (hasil, nominal) dicatat pada `recorded_at` berurutan +1 detik.
    async fn funds(&self, outcomes: &[(&str, i64)], recorded_at: OffsetDateTime) -> Vec<Funds> {
        let (account, patient, recipient, partner, service, offer, order) = (
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
        );
        let sub = format!("pasien-refund-{}", random_hex(8));
        let partner_name = format!("Klinik Refund {}", random_hex(4));
        let order_number = format!("RS-910101-{}", random_code(6));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
        )
        .bind(account)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) \
             VALUES ($1, $2, 'normal', now())",
        )
        .bind(patient)
        .bind(account)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
             VALUES ($1, $2, true, 'Pasien Refund Sintetis', DATE '1990-01-01', 'female')",
        )
        .bind(recipient)
        .bind(patient)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 5', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(&partner_name)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
        )
        .bind(service)
        .bind(format!("refund_{}", random_hex(6)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
             VALUES ($1, $2, $3, true)",
        )
        .bind(offer)
        .bind(partner)
        .bind(service)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, \
                                            care_recipient_id, partner_id, client_request_id) \
             VALUES ($1, $2, $3, 'clinic_registration', $4, $5, $6, $7)",
        )
        .bind(order)
        .bind(account)
        .bind(&order_number)
        .bind(patient)
        .bind(recipient)
        .bind(partner)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        self.order_event(order, 1, None, "awaiting_payment", Some(account))
            .await;

        let (price, rule, fee) = (new_id(), new_id(), new_id());
        let code = format!("VIRTUAL_ACCOUNT_REFUND{}", random_code(6));
        sqlx::query(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from) \
             VALUES ($1, $2, 100000, 1, 1, TIMESTAMPTZ '2000-01-01 00:00:00+00')",
        )
        .bind(price)
        .bind(offer)
        .execute(&self.owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
             VALUES ($1, $2, 'percent', 1000, TIMESTAMPTZ '2000-01-01 00:00:00+00')",
        )
        .bind(rule)
        .bind(partner)
        .execute(&self.owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
                 effective_from) \
             VALUES ($1, 'patient', $2, 'Fixture', 'none', 'patient', TIMESTAMPTZ '2999-01-01 00:00:00+00')",
        )
        .bind(fee)
        .bind(&code)
        .execute(&self.owner)
        .await
        .unwrap();

        let mut out = Vec::new();
        for (i, (outcome, amount)) in outcomes.iter().enumerate() {
            let (lock, attempt, receipt) = (new_id(), new_id(), new_id());
            let suffix = random_code(6);
            sqlx::query(
                "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, \
                     margin_rule_id, margin_type, margin_percent_bp, service_partner_total_idr, \
                     service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, \
                     payment_method_code, transaction_fee_idr, expected_partner_share_idr, total_idr) \
                 VALUES ($1, $2, $3, $4, $5, 'percent', 1000, 100000, 10000, $6, 0, $7, $8, 0, 100000, $6)",
            )
            .bind(lock)
            .bind(account)
            .bind(order)
            .bind(price)
            .bind(rule)
            .bind(PRICE)
            .bind(fee)
            .bind(&code)
            .execute(&self.owner)
            .await
            .unwrap();
            let gateway_order_ref: String = sqlx::query_scalar(
                "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, \
                     idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, \
                     due_minutes, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                         'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 60, \
                         now() + interval '1 hour') \
                 RETURNING gateway_order_ref",
            )
            .bind(attempt)
            .bind(account)
            .bind(order)
            .bind(lock)
            .bind(new_id())
            .bind(&suffix)
            .bind(&code)
            .bind(PRICE)
            .fetch_one(&self.owner)
            .await
            .unwrap();
            let at = recorded_at + time::Duration::seconds(i64::try_from(i).unwrap());
            sqlx::query(
                "INSERT INTO app.payment_receipt (id, created_at, payment_attempt_id, patient_order_id, \
                     gateway_transaction_ref, amount_received_idr, received_at, outcome) \
                 VALUES ($1, $2, $3, $4, $5, $6, $2, $7)",
            )
            .bind(receipt)
            .bind(at)
            .bind(attempt)
            .bind(order)
            .bind(format!("TRX-{}", random_hex(4)))
            .bind(*amount)
            .bind(*outcome)
            .execute(&self.owner)
            .await
            .unwrap();
            out.push(Funds {
                order_id: order,
                order_number: order_number.clone(),
                partner_name: partner_name.clone(),
                receipt_id: receipt,
                gateway_order_ref,
            });
        }
        out
    }

    /// Riwayat dan proyeksi status pesanan (pola `ordering_appointment_reminder`).
    async fn order_event(
        &self,
        order: Uuid,
        version: i32,
        from: Option<&str>,
        to: &str,
        actor_account: Option<Uuid>,
    ) {
        let actor = if actor_account.is_some() {
            "patient"
        } else {
            "system"
        };
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
                correlation_id) \
             VALUES ($1, $2, 'clinic_registration', $3, $4, $5, $6, $7, $8)",
        )
        .bind(new_id())
        .bind(order)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(actor)
        .bind(actor_account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        if version == 1 {
            sqlx::query(
                "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
            )
            .bind(order)
            .bind(to)
            .execute(&self.app)
            .await
            .unwrap();
        } else {
            sqlx::query(
                "UPDATE app.order_state SET status = $2, version = $3, updated_at = now() \
                  WHERE patient_order_id = $1 AND version = $3 - 1",
            )
            .bind(order)
            .bind(to)
            .bind(version)
            .execute(&self.app)
            .await
            .unwrap();
        }
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().unwrap().clone()
}

fn receipt_ids(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|i| i["payment_receipt_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: TD-1205 (antrean Keuangan RF-12/RF-13/RF-14, KEPUTUSAN-2029), US-802 AC3 (RF-14 masuk antrean Keuangan),
// US-802 AC5 (RF-13), US-802 AC6 (RF-12), PRD §3.5 (nominal refund = seluruh dana diterima)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sees_uncaptured_funds_newest_first_without_patient_data() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let base = datetime!(2091-06-01 03:00 UTC);

    // Pesanan A: nominal berbeda (RF-14) lalu kedaluwarsa oleh sistem.
    let a = w.funds(&[("amount_mismatch", 100_000)], base).await;
    w.order_event(a[0].order_id, 2, Some("awaiting_payment"), "expired", None)
        .await;
    // Pesanan B: dana sesudah kedaluwarsa (RF-13).
    let b = w
        .funds(
            &[("late_unavailable", PRICE)],
            base + time::Duration::minutes(1),
        )
        .await;
    w.order_event(b[0].order_id, 2, Some("awaiting_payment"), "expired", None)
        .await;
    // Pesanan C: dana yang tertangkap (bukan antrean) lalu pembayaran ganda (RF-12).
    let c = w
        .funds(
            &[("captured", PRICE), ("duplicate", PRICE)],
            base + time::Duration::minutes(2),
        )
        .await;

    let r = w.get(w.admin_bearer(&finance), "?limit=3").await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/patient-refund-queue");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let got = items(&r);
    assert_eq!(
        receipt_ids(&got),
        [&c[1], &b[0], &a[0]]
            .map(|f| f.receipt_id.hyphenated().to_string())
            .to_vec(),
        "terbaru dulu, penerimaan captured tidak tampil"
    );
    let dup = &got[0];
    assert_eq!(dup["refund_case"], "rf_12");
    assert_eq!(dup["amount_received_idr"], PRICE);
    assert_eq!(dup["expected_amount_idr"], PRICE);
    assert_eq!(dup["gateway_provider"], "doku_simulation");
    assert_eq!(dup["gateway_order_ref"], c[1].gateway_order_ref.as_str());
    assert!(
        dup["payment_method_code"]
            .as_str()
            .unwrap()
            .starts_with("VIRTUAL_ACCOUNT_REFUND")
    );
    assert_eq!(dup["order"]["order_number"], c[1].order_number.as_str());
    assert_eq!(dup["order"]["order_kind"], "clinic_registration");
    assert_eq!(dup["order"]["status"], "awaiting_payment");
    assert_eq!(dup["order"]["partner_name"], c[1].partner_name.as_str());
    assert_eq!(got[1]["refund_case"], "rf_13");
    assert_eq!(got[1]["order"]["status"], "expired");
    let mismatch = &got[2];
    assert_eq!(mismatch["refund_case"], "rf_14");
    assert_eq!(mismatch["amount_received_idr"], 100_000);
    assert_eq!(mismatch["expected_amount_idr"], PRICE);
    assert_eq!(
        mismatch["order"]["order_id"],
        a[0].order_id.hyphenated().to_string()
    );

    // Tanpa data pasien atau penerima layanan di respons (hanya rujukan keuangan).
    for forbidden in [
        "Pasien Refund Sintetis",
        "pasien-refund-",
        "patient_id",
        "care_recipient",
        "@example.com",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}");
    }

    // Paginasi cursor: halaman 1 item, lanjut dari cursor, tanpa duplikat.
    let p1 = w.get(w.admin_bearer(&finance), "?limit=2").await;
    assert_eq!(p1.status, 200, "{}", p1.body);
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w
        .get(
            w.admin_bearer(&finance),
            &format!("?limit=1&cursor={cursor}"),
        )
        .await;
    assert_eq!(p2.status, 200, "{}", p2.body);
    assert_eq!(
        receipt_ids(&items(&p2)),
        [a[0].receipt_id.hyphenated().to_string()]
    );

    // Filter per kasus: hanya RF-14, milik test ini paling atas.
    let f = w
        .get(w.admin_bearer(&finance), "?refund_case=rf_14&limit=100")
        .await;
    assert_eq!(f.status, 200, "{}", f.body);
    let only = items(&f);
    assert!(
        only.iter().all(|i| i["refund_case"] == "rf_14"),
        "{}",
        f.body
    );
    assert_eq!(
        only[0]["payment_receipt_id"],
        a[0].receipt_id.hyphenated().to_string()
    );
    let f13 = w
        .get(w.admin_bearer(&finance), "?refund_case=rf_13&limit=1")
        .await;
    assert_eq!(
        receipt_ids(&items(&f13)),
        [b[0].receipt_id.hyphenated().to_string()]
    );
}

// trace: TD-1205 negatif (hanya Keuangan; realm lain 401; parameter tidak valid 422 tanpa data)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_reads_the_queue_and_bad_parameters_are_rejected() {
    let w = world().await;
    for roles in [
        &["super_admin"][..],
        &["verifier"][..],
        &["customer_service"][..],
        &["auditor"][..],
    ] {
        let sub = w.admin(roles).await;
        let r = w.get(w.admin_bearer(&sub), "").await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        assert_eq!(r.json()["data"], json!({}), "{roles:?}");
    }
    let sub = format!("bukan-admin-{}", random_hex(6));
    for bearer in [
        Some(format!(
            "Authorization: Bearer {}",
            token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub)
        )),
        Some(format!(
            "Authorization: Bearer {}",
            token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &sub)
        )),
        None,
    ] {
        let r = w.get(bearer, "").await;
        assert_eq!(r.status, 401, "{}", r.body);
    }

    let finance = w.admin(&["finance"]).await;
    let nil = "00000000-0000-0000-0000-000000000000";
    for q in [
        "?refund_case=rf_01".to_string(),
        "?refund_case=captured".to_string(),
        "?refund_case=".to_string(),
        "?cursor=x".to_string(),
        format!("?cursor=1.2.{nil}"),
        "?limit=0".to_string(),
        "?limit=101".to_string(),
        "?limit=abc".to_string(),
        "?patient_id=1".to_string(),
    ] {
        let r = w.get(w.admin_bearer(&finance), &q).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{q}");
        assert_eq!(r.json()["data"], json!({}), "{q}");
    }
}

impl World {
    async fn post(&self, bearer: Option<String>, path: &str) -> Resp {
        match bearer {
            Some(b) => common::request(self.addr, "POST", path, &[&b]).await,
            None => common::request(self.addr, "POST", path, &[]).await,
        }
    }

    async fn account_of(&self, sub: &str) -> Uuid {
        sqlx::query_scalar(
            "SELECT id FROM app.account WHERE idp_realm = 'admin' AND idp_subject = $1",
        )
        .bind(sub)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Refund penerimaan `receipt`: (id, kasus, kelompok, nominal, pembuat, status, jumlah kewajiban rekanan).
    async fn receipt_refunds(
        &self,
        receipt: Uuid,
    ) -> Vec<(Uuid, String, String, i64, Option<Uuid>, String, i64)> {
        sqlx::query_as(
            "SELECT r.id, r.refund_case, r.liability_group, r.amount_idr, r.created_by, s.status, \
                    (SELECT count(*) FROM app.partner_obligation o WHERE o.refund_id = r.id) \
               FROM app.refund r JOIN app.refund_state s ON s.refund_id = r.id \
              WHERE r.payment_receipt_id = $1",
        )
        .bind(receipt)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Riwayat status refund: (versi, status tujuan, jenis pelaku, akun pelaku).
    async fn history(&self, refund: Uuid) -> Vec<(i32, String, String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT version, to_status, actor_type, actor_account_id FROM app.refund_status_event \
              WHERE refund_id = $1 ORDER BY version",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi di dalam aplikasi "refund dibuat" untuk pemilik pesanan `order`.
    async fn refund_notices(&self, order: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.in_app_notification n \
               JOIN app.patient p ON p.account_id = n.recipient_account_id \
               JOIN app.patient_order o ON o.patient_id = p.id \
              WHERE o.id = $1 AND n.event_type = 'refund_created' AND n.target_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn refund_created_event(&self, refund: Uuid) -> Value {
        let relay = pool("RS_TEST_DB_RELAY_URL").await;
        let events: Vec<Value> = sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(refund.hyphenated().to_string())
        .fetch_all(&relay)
        .await
        .unwrap();
        events
            .into_iter()
            .find(|e| e["action_name"] == "refund_created")
            .unwrap_or_else(|| panic!("E-08 refund dibuat tidak ada untuk {refund}"))
    }
}

// trace: US-802 AC3 (Keuangan memeriksa dan membuat refund RF-14 seluruh nominal yang diterima), US-806 AC1/AC2
// (refund sekali; RF-12 atas dana lama yang belum punya refund), PRD §3.5 RF-12/RF-14 (penyebab platform), AB-34
// (tanpa kewajiban rekanan), AB-36, E-08, TD-1605
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_refunds_unconfirmed_funds_once_and_the_queue_shows_the_refund() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let finance_id = w.account_of(&finance).await;
    let base = datetime!(2091-05-01 03:00 UTC);
    let a = w.funds(&[("amount_mismatch", PRICE + 1)], base).await;
    w.order_event(a[0].order_id, 2, Some("awaiting_payment"), "expired", None)
        .await;
    let receipt = a[0].receipt_id;

    let r = w
        .post(w.admin_bearer(&finance), &refund_path(receipt))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/patient-refund-queue/{payment_receipt_id}/refund",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(
        (
            &d["refund_case"],
            &d["status"],
            &d["amount_idr"],
            &d["replayed"]
        ),
        (
            &json!("rf_14"),
            &json!("processing"),
            &json!(PRICE + 1),
            &json!(false)
        ),
        "{d}"
    );
    let refund: Uuid = d["refund_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(
        w.receipt_refunds(receipt).await,
        [(
            refund,
            "rf_14".to_string(),
            "platform_cause".to_string(),
            PRICE + 1,
            Some(finance_id),
            "processing".to_string(),
            0
        )]
    );
    assert_eq!(
        w.history(refund).await,
        [(
            1,
            "processing".to_string(),
            "rs_admin".to_string(),
            Some(finance_id)
        )]
    );
    assert_eq!(w.refund_notices(a[0].order_id).await, 1);
    let event = w.refund_created_event(refund).await;
    audit_support::assert_event_complete(&event, "e_08");
    assert!(
        event
            .to_string()
            .contains(&finance_id.hyphenated().to_string()),
        "{event}"
    );

    // Kiriman ulang: refund yang sama, tanpa efek.
    let again = w
        .post(w.admin_bearer(&finance), &refund_path(receipt))
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(again.json()["data"]["refund_id"], d["refund_id"]);
    assert_eq!(again.json()["data"]["replayed"], true);
    assert_eq!(w.receipt_refunds(receipt).await.len(), 1);
    assert_eq!(w.refund_notices(a[0].order_id).await, 1);

    // Antrean menampilkan refund-nya.
    let f = w
        .get(w.admin_bearer(&finance), "?refund_case=rf_14&limit=100")
        .await;
    assert_eq!(f.status, 200, "{}", f.body);
    let row = items(&f)
        .into_iter()
        .find(|i| i["payment_receipt_id"] == receipt.hyphenated().to_string())
        .unwrap_or_else(|| panic!("dana tidak ada di antrean: {}", f.body));
    assert_eq!(
        row["refund"],
        json!({"refund_id": d["refund_id"], "status": "processing"})
    );

    // Dana ganda lama (tercatat sebelum refund otomatis ada): Keuangan dapat membuat RF-12; kasus dari penilaian dana.
    let c = w
        .funds(
            &[("captured", PRICE), ("duplicate", PRICE + 4_000)],
            base + time::Duration::minutes(1),
        )
        .await;
    let r = w
        .post(w.admin_bearer(&finance), &refund_path(c[1].receipt_id))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["refund_case"], "rf_12");
    assert_eq!(r.json()["data"]["amount_idr"], PRICE + 4_000);
    let listed = w
        .get(w.admin_bearer(&finance), "?refund_case=rf_12&limit=100")
        .await;
    let dup = items(&listed)
        .into_iter()
        .find(|i| i["payment_receipt_id"] == c[1].receipt_id.hyphenated().to_string())
        .unwrap();
    assert_eq!(dup["refund"]["refund_id"], r.json()["data"]["refund_id"]);

    // Negatif: penerimaan captured, tidak dikenal, atau ID rusak = 404 tanpa refund.
    for path in [
        refund_path(c[0].receipt_id),
        refund_path(new_id()),
        refund_path("bukan-uuid"),
    ] {
        let r = w.post(w.admin_bearer(&finance), &path).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{path}: {}",
            r.body
        );
        assert_eq!(r.json()["data"], json!({}));
    }
    assert!(w.receipt_refunds(c[0].receipt_id).await.is_empty());
}

// trace: US-806 AC2 (satu refund per dana walau diminta bersamaan), negatif TD-1205/US-808 (hanya Keuangan; realm lain
// 401; tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_creates_a_refund_and_concurrent_requests_create_one() {
    let w = world().await;
    let a = w
        .funds(
            &[("amount_mismatch", PRICE - 1)],
            datetime!(2091-05-02 03:00 UTC),
        )
        .await;
    let receipt = a[0].receipt_id;
    for roles in [
        &["super_admin"][..],
        &["verifier"][..],
        &["customer_service"][..],
        &["auditor"][..],
    ] {
        let sub = w.admin(roles).await;
        let r = w.post(w.admin_bearer(&sub), &refund_path(receipt)).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        assert_eq!(r.json()["data"], json!({}), "{roles:?}");
    }
    let sub = format!("bukan-admin-{}", random_hex(6));
    for bearer in [
        Some(format!(
            "Authorization: Bearer {}",
            token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub)
        )),
        None,
    ] {
        let r = w.post(bearer, &refund_path(receipt)).await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
    assert!(w.receipt_refunds(receipt).await.is_empty());

    // Dua Keuangan bersamaan: satu refund, satu jawaban baru dan satu kiriman ulang.
    let (f1, f2) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let path = refund_path(receipt);
    let (r1, r2) = tokio::join!(
        w.post(w.admin_bearer(&f1), &path),
        w.post(w.admin_bearer(&f2), &path)
    );
    assert_eq!(
        (r1.status, r2.status),
        (200, 200),
        "{} / {}",
        r1.body,
        r2.body
    );
    assert_eq!(
        r1.json()["data"]["refund_id"],
        r2.json()["data"]["refund_id"]
    );
    let mut replayed = [
        r1.json()["data"]["replayed"].as_bool().unwrap(),
        r2.json()["data"]["replayed"].as_bool().unwrap(),
    ];
    replayed.sort_unstable();
    assert_eq!(replayed, [false, true]);
    assert_eq!(w.receipt_refunds(receipt).await.len(), 1);
    assert_eq!(w.refund_notices(a[0].order_id).await, 1);
}

// trace: US-802 AC3 ("bila PB-16 habis tanpa tindakan Keuangan, refund RF-14 dibuat otomatis"), PRD §3.7 (hari kerja
// berakhir 23.59 WIB hari kerja ke-N sesudah hari kejadian; hari libur tidak dihitung), UP-37, US-806 AC2 (tanpa refund
// kedua atas dana yang sudah di-refund Keuangan), E-08
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rf_14_is_refunded_automatically_once_pb_16_elapses() {
    use rs_backend::modules::payment::api::refund_overdue_amount_mismatch;
    let w = world().await;
    // Kalender 2090-03-01..2090-05-15: 2090-03-06 libur, lainnya hari kerja (PB-16 bawaan = 1 hari kerja).
    let first = time::macros::date!(2090 - 03 - 01);
    for i in 0..76 {
        let d = first + time::Duration::days(i);
        sqlx::query(
            "INSERT INTO app.workday_calendar (id, calendar_date, is_workday, description) \
             VALUES ($1, $2, $3, 'Kalender uji PB-16') \
             ON CONFLICT (calendar_date) WHERE deleted_at IS NULL DO NOTHING",
        )
        .bind(new_id())
        .bind(d)
        .bind(d != time::macros::date!(2090 - 03 - 06))
        .execute(&w.app)
        .await
        .unwrap();
    }
    // Dana diterima Senin 2090-03-05 10.00 WIB; batas = 2090-03-07 23.59.59 WIB (03-06 libur).
    let received = datetime!(2090-03-05 03:00 UTC);
    let auto = w.funds(&[("amount_mismatch", PRICE + 2)], received).await;
    let manual = w.funds(&[("amount_mismatch", PRICE + 3)], received).await;
    let finance = w.admin(&["finance"]).await;
    let r = w
        .post(w.admin_bearer(&finance), &refund_path(manual[0].receipt_id))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let manual_refund = r.json()["data"]["refund_id"].clone();

    let due = datetime!(2090-03-07 16:59:59 UTC);
    refund_overdue_amount_mismatch(&w.app, &FixedClock::new(due), 1_000)
        .await
        .unwrap();
    assert!(
        w.receipt_refunds(auto[0].receipt_id).await.is_empty(),
        "tepat pada batas PB-16 belum lewat"
    );

    let after = due + time::Duration::seconds(1);
    let n = refund_overdue_amount_mismatch(&w.app, &FixedClock::new(after), 1_000)
        .await
        .unwrap();
    assert!(n >= 1, "{n}");
    let refunds = w.receipt_refunds(auto[0].receipt_id).await;
    assert_eq!(refunds.len(), 1, "{refunds:?}");
    let (refund, case, group, amount, created_by, status, obligations) = refunds[0].clone();
    assert_eq!(
        (
            case.as_str(),
            group.as_str(),
            amount,
            created_by,
            status.as_str(),
            obligations
        ),
        ("rf_14", "platform_cause", PRICE + 2, None, "processing", 0)
    );
    assert_eq!(
        w.history(refund).await,
        [(1, "processing".to_string(), "system".to_string(), None)]
    );
    assert_eq!(w.refund_notices(auto[0].order_id).await, 1);
    audit_support::assert_event_complete(&w.refund_created_event(refund).await, "e_08");
    // Dana yang sudah di-refund Keuangan tetap satu refund (milik Keuangan).
    let m = w.receipt_refunds(manual[0].receipt_id).await;
    assert_eq!(m.len(), 1);
    assert_eq!(json!(m[0].0.hyphenated().to_string()), manual_refund);

    // Putaran berikutnya: tanpa refund kedua.
    refund_overdue_amount_mismatch(&w.app, &FixedClock::new(after), 1_000)
        .await
        .unwrap();
    assert_eq!(w.receipt_refunds(auto[0].receipt_id).await.len(), 1);
    assert_eq!(w.refund_notices(auto[0].order_id).await, 1);
}
