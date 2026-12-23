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
use foundation::{SystemClock, Uuid, new_id};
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
