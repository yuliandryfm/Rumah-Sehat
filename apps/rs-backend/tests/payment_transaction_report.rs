//! Laporan transaksi pasien Keuangan (US-811 AC1 dan AC3 bagian pasien; T1 pembayaran ADR-015) lewat router produksi
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*`
//! test GAGAL.
//!
//! Pesanan sintetis ditulis langsung lewat tabel (pola `payment_refund_queue`): pesanan "Menunggu pembayaran", harga
//! terkunci per percobaan, tangkapan dana, lalu konfirmasi sistem (`payment_captured`) pada waktu yang ditentukan test.
//! Isolasi (DB dipakai bersama secara paralel): setiap test memakai rekanan sendiri dan memfilter dengan `partner_id`.
//!
//! Skenario: Keuangan melihat transaksi terbaru dulu dengan komponen harga dari harga terkunci percobaan yang DIBAYAR
//! (bukan percobaan lain), pesanan belum dibayar dan kedaluwarsa tidak tampil, periode dalam hari WIB, filter jenis dan
//! status, paginasi, ringkasan seluruh hasil, tanpa data pasien. Ekspor: CSV dalam amplop JSON dengan formula
//! dinetralkan, E-12 tercatat tanpa isi baris. Negatif: sub-peran lain dan Super Admin (ekspor) `403`, realm lain `401`,
//! parameter tidak valid `422`, semuanya tanpa data; ekspor melewati batas per akun atau slot bersamaan penuh `429` tanpa
//! isi dan tanpa event E-12 (TD-1622). Data tidak konsisten `500` (tangkapan tanpa harga terkunci yang cocok)
//! diuji sebagai unit di `transaction_report.rs` karena tabel tangkapan dan harga terkunci tidak dapat diubah (ADR-004).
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
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::payment::api::{
    PATIENT_TRANSACTION_EXPORT_BUDGET, PatientTransactionExportLimits,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;

const REPORT: &str = "/backoffice/v1/patient-transactions";
const SUMMARY: &str = "/backoffice/v1/patient-transactions/summary";
const EXPORT: &str = "/backoffice/v1/patient-transactions/export";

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
    relay: PgPool,
}

async fn world() -> World {
    world_with(PatientTransactionExportLimits::standard()).await
}

/// Seperti [`world`] dengan batas ekspor sendiri (TD-1622).
async fn world_with(limits: PatientTransactionExportLimits) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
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
    )
    .with_patient_transaction_export_limits(limits);
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        owner,
        relay,
    }
}

/// Rekanan sintetis beserta harga, margin, dan pemilik pesanan.
struct Fx {
    account: Uuid,
    patient: Uuid,
    recipient: Uuid,
    partner: Uuid,
    partner_name: String,
    price: Uuid,
    rule: Uuid,
}

/// Satu pesanan terbayar yang diminta test.
struct Spec<'a> {
    kind: &'a str,
    final_status: &'a str,
    paid_at: OffsetDateTime,
    method: &'a str,
    partner_price: i64,
    margin: i64,
    transaction_fee: i64,
    mdr: Option<i64>,
    /// Percobaan lebih awal yang tidak dibayar, dengan total berbeda (harga terkunci lain).
    earlier_unpaid_attempt: Option<i64>,
}

impl Spec<'_> {
    fn total(&self) -> i64 {
        self.partner_price + self.margin + self.transaction_fee
    }
}

struct Paid {
    order_number: String,
}

impl World {
    /// Admin Ruang Sehat aktif dengan sub-peran `roles` dan akses semua aplikasi; mengembalikan (ID akun, subjek token).
    async fn admin(&self, roles: &[&str]) -> (Uuid, String) {
        let id = new_id();
        let sub = format!("uji-laporan-{}", id.simple());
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
        (id, sub)
    }

    fn bearer(&self, sub: &str) -> Option<String> {
        Some(format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        ))
    }

    async fn get(&self, bearer: Option<String>, path: &str, query: &str) -> Resp {
        let path = format!("{path}{query}");
        match bearer {
            Some(b) => common::request(self.addr, "GET", &path, &[&b]).await,
            None => common::request(self.addr, "GET", &path, &[]).await,
        }
    }

    /// Pasien, penerima layanan, dan rekanan klinik baru dengan nama `partner_name`.
    async fn fixture(&self, partner_name: &str) -> Fx {
        let (account, patient, recipient, partner, service, offer, price, rule) = (
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
        );
        let sub = format!("pasien-laporan-{}", random_hex(8));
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
             VALUES ($1, $2, true, 'Pasien Laporan Sintetis', DATE '1990-01-01', 'female')",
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
        .bind(partner_name)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
        )
        .bind(service)
        .bind(format!("laporan_{}", random_hex(6)))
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
        Fx {
            account,
            patient,
            recipient,
            partner,
            partner_name: partner_name.to_string(),
            price,
            rule,
        }
    }

    /// Tarif metode yang dikunci (berlaku tahun 2999: tidak pernah tampil sebagai metode berlaku).
    async fn method_fee(&self, method: &str) -> (Uuid, String) {
        let id = new_id();
        let code = if method == "QRIS" {
            "QRIS".to_string()
        } else {
            format!("{method}{}", random_code(6))
        };
        let (fee_type, percent, charged) = if method == "QRIS" {
            ("percent", Some(70_i32), "partner_share")
        } else {
            ("none", None, "patient")
        };
        sqlx::query(
            "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, \
                 charged_to, effective_from) \
             VALUES ($1, 'patient', $2, 'Fixture', $3, $4, $5, \
                     TIMESTAMPTZ '2999-01-01 00:00:00+00' + make_interval(secs => $6))",
        )
        .bind(id)
        .bind(&code)
        .bind(fee_type)
        .bind(percent)
        .bind(charged)
        .bind(f64::from(u32::from_str_radix(&random_hex(3), 16).unwrap()))
        .execute(&self.owner)
        .await
        .unwrap();
        (id, code)
    }

    #[allow(clippy::too_many_arguments)]
    async fn lock(
        &self,
        fx: &Fx,
        order: Uuid,
        method: &str,
        partner_price: i64,
        margin: i64,
        fee: i64,
        mdr: Option<i64>,
    ) -> (Uuid, String) {
        let (fee_id, code) = self.method_fee(method).await;
        let lock = new_id();
        sqlx::query(
            "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, \
                 margin_rule_id, margin_type, margin_percent_bp, service_partner_total_idr, \
                 service_margin_total_idr, service_price_total_idr, shipping_fee_idr, payment_method_fee_id, \
                 payment_method_code, transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr) \
             VALUES ($1, $2, $3, $4, $5, 'percent', 1000, $6, $7, $6 + $7, 0, $8, $9, $10, $11, $12, \
                     $6 + $7 + $10)",
        )
        .bind(lock)
        .bind(fx.account)
        .bind(order)
        .bind(fx.price)
        .bind(fx.rule)
        .bind(partner_price)
        .bind(margin)
        .bind(fee_id)
        .bind(&code)
        .bind(fee)
        .bind(mdr)
        .bind(partner_price - mdr.unwrap_or(0))
        .execute(&self.owner)
        .await
        .unwrap();
        (lock, code)
    }

    async fn attempt(&self, fx: &Fx, order: Uuid, lock: Uuid, code: &str, amount: i64) -> Uuid {
        let attempt = new_id();
        sqlx::query(
            "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, \
                 idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, \
                 due_minutes, expires_at) \
             VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                     'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 60, \
                     now() + interval '1 hour')",
        )
        .bind(attempt)
        .bind(fx.account)
        .bind(order)
        .bind(lock)
        .bind(new_id())
        .bind(random_code(6))
        .bind(code)
        .bind(amount)
        .execute(&self.owner)
        .await
        .unwrap();
        attempt
    }

    async fn event(
        &self,
        order: Uuid,
        kind: &str,
        version: i32,
        from: Option<&str>,
        to: &str,
        at: OffsetDateTime,
    ) {
        let reason = (to == "confirmed").then_some("payment_captured");
        let actor = match to {
            "awaiting_payment" | "cancelled_by_patient" => "patient",
            _ => "system",
        };
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, created_at, patient_order_id, order_kind, version, from_status, to_status, reason_code, \
                actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, \
                     (SELECT o.created_by FROM app.patient_order o WHERE o.id = $3 AND $9 = 'patient'), $10)",
        )
        .bind(new_id())
        .bind(at)
        .bind(order)
        .bind(kind)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(reason)
        .bind(actor)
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

    /// Pesanan "Menunggu pembayaran" milik pasien `fx` beserta riwayat awalnya.
    async fn open_order(&self, fx: &Fx, kind: &str) -> Uuid {
        let order = new_id();
        sqlx::query(
            "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, \
                                            care_recipient_id, partner_id, client_request_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(order)
        .bind(fx.account)
        .bind(format!("RS-910101-{}", random_code(6)))
        .bind(kind)
        .bind(fx.patient)
        .bind(fx.recipient)
        .bind(fx.partner)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        self.event(
            order,
            kind,
            1,
            None,
            "awaiting_payment",
            datetime!(2091-01-01 00:00 UTC),
        )
        .await;
        order
    }

    async fn order_number(&self, order: Uuid) -> String {
        sqlx::query_scalar("SELECT order_number FROM app.patient_order WHERE id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Pesanan terbayar: percobaan (opsional satu yang gagal dibayar lebih dulu), tangkapan, konfirmasi sistem pada
    /// `paid_at`, lalu status akhir `final_status` (`confirmed` atau `cancelled_by_patient`).
    async fn paid(&self, fx: &Fx, s: &Spec<'_>) -> Paid {
        let order = self.open_order(fx, s.kind).await;
        if let Some(total) = s.earlier_unpaid_attempt {
            let (lock, code) = self
                .lock(fx, order, "QRIS", total - 10_000, 10_000, 0, Some(1))
                .await;
            self.attempt(fx, order, lock, &code, total).await;
        }
        let (lock, code) = self
            .lock(
                fx,
                order,
                s.method,
                s.partner_price,
                s.margin,
                s.transaction_fee,
                s.mdr,
            )
            .await;
        let attempt = self.attempt(fx, order, lock, &code, s.total()).await;
        let receipt = new_id();
        sqlx::query(
            "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, \
                 received_at, outcome) VALUES ($1, $2, $3, $4, now(), 'captured')",
        )
        .bind(receipt)
        .bind(attempt)
        .bind(order)
        .bind(s.total())
        .execute(&self.owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, \
                 amount_idr) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(new_id())
        .bind(order)
        .bind(receipt)
        .bind(attempt)
        .bind(s.total())
        .execute(&self.owner)
        .await
        .unwrap();
        self.event(
            order,
            s.kind,
            2,
            Some("awaiting_payment"),
            "confirmed",
            s.paid_at,
        )
        .await;
        if s.final_status != "confirmed" {
            self.event(
                order,
                s.kind,
                3,
                Some("confirmed"),
                s.final_status,
                s.paid_at + time::Duration::hours(1),
            )
            .await;
        }
        Paid {
            order_number: self.order_number(order).await,
        }
    }

    /// Pesanan yang tidak pernah dibayar: percobaan tanpa tangkapan lalu kedaluwarsa.
    async fn expired_unpaid(&self, fx: &Fx) -> Paid {
        let order = self.open_order(fx, "clinic_registration").await;
        let (lock, code) = self
            .lock(fx, order, "QRIS", 100_000, 10_000, 0, Some(700))
            .await;
        self.attempt(fx, order, lock, &code, 110_000).await;
        self.event(
            order,
            "clinic_registration",
            2,
            Some("awaiting_payment"),
            "expired",
            datetime!(2091-06-01 04:00 UTC),
        )
        .await;
        Paid {
            order_number: self.order_number(order).await,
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

fn numbers(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .map(|i| i["order"]["order_number"].as_str().unwrap().to_string())
        .collect()
}

fn spec<'a>(kind: &'a str, status: &'a str, at: OffsetDateTime) -> Spec<'a> {
    Spec {
        kind,
        final_status: status,
        paid_at: at,
        method: "QRIS",
        partner_price: 100_000,
        margin: 10_000,
        transaction_fee: 0,
        mdr: Some(700),
        earlier_unpaid_attempt: None,
    }
}

// trace: US-811 AC1 (laporan transaksi: total, bagian rekanan, margin, MDR atau biaya transaksi; periode WIB; filter
// rekanan, jenis layanan, status), US-811 AC1 (ringkasan seluruh hasil), AB-42 (WIB), AB-13/AB-22 (bagian rekanan =
// harga rekanan dikurangi MDR)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sees_paid_orders_with_the_paid_price_lock_filters_and_summary() {
    let w = world().await;
    let (_, finance) = w.admin(&["finance"]).await;
    let fx = w
        .fixture(&format!("Klinik Laporan {}", random_hex(4)))
        .await;
    let other = w.fixture(&format!("Klinik Lain {}", random_hex(4))).await;
    let pid = fx.partner.hyphenated().to_string();

    // A: 1 Jun 10:00 WIB, QRIS dengan MDR.
    let a = w
        .paid(
            &fx,
            &spec(
                "clinic_registration",
                "confirmed",
                datetime!(2091-06-01 03:00 UTC),
            ),
        )
        .await;
    // B: 2 Jun 00:30 WIB (= 1 Jun 17:30 UTC): hari WIB berikutnya; lab, virtual account dengan biaya transaksi,
    // lalu dibatalkan pasien.
    let b = w
        .paid(
            &fx,
            &Spec {
                method: "VIRTUAL_ACCOUNT_",
                partner_price: 200_000,
                margin: 20_000,
                transaction_fee: 4_440,
                mdr: None,
                ..spec(
                    "lab_registration",
                    "cancelled_by_patient",
                    datetime!(2091-06-01 17:30 UTC),
                )
            },
        )
        .await;
    // C: percobaan pertama tidak dibayar dengan harga terkunci lain (total 99.000); percobaan kedua yang dibayar.
    let c = w
        .paid(
            &fx,
            &Spec {
                earlier_unpaid_attempt: Some(99_000),
                ..spec(
                    "clinic_registration",
                    "confirmed",
                    datetime!(2091-06-02 05:00 UTC),
                )
            },
        )
        .await;
    // D: kedaluwarsa tanpa pembayaran; F: rekanan lain.
    let d = w.expired_unpaid(&fx).await;
    let f = w
        .paid(
            &other,
            &spec(
                "clinic_registration",
                "confirmed",
                datetime!(2091-06-02 06:00 UTC),
            ),
        )
        .await;

    let q = format!("?partner_id={pid}");
    let r = w.get(w.bearer(&finance), REPORT, &q).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/patient-transactions");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let got = items(&r);
    assert_eq!(
        numbers(&got),
        [&c, &b, &a].map(|p| p.order_number.clone()).to_vec(),
        "terbaru dulu; belum dibayar dan rekanan lain tidak tampil"
    );
    assert!(!r.body.contains(&d.order_number) && !r.body.contains(&f.order_number));
    // C memakai harga terkunci percobaan yang dibayar (110.000), bukan percobaan pertama (99.000).
    assert_eq!(got[0]["total_idr"], 110_000, "{}", r.body);
    assert_eq!(got[0]["partner_price_idr"], 100_000);
    assert_eq!(got[0]["margin_idr"], 10_000);
    assert_eq!(got[0]["mdr_idr"], 700);
    assert_eq!(got[0]["partner_share_idr"], 99_300);
    assert_eq!(got[0]["payment_method_code"], "QRIS");
    assert_eq!(got[0]["gateway_provider"], "doku_simulation");
    assert_eq!(got[0]["paid_at"], "2091-06-02T05:00:00Z");
    assert_eq!(got[0]["order"]["partner_name"], fx.partner_name.as_str());
    assert_eq!(got[0]["order"]["order_kind"], "clinic_registration");
    assert_eq!(got[0]["order"]["status"], "confirmed");
    assert_eq!(got[0]["order"]["partner_id"], pid.as_str());
    // B: biaya transaksi dibebankan ke pasien, tanpa MDR; status kini dibatalkan.
    assert_eq!(got[1]["total_idr"], 224_440);
    assert_eq!(got[1]["transaction_fee_idr"], 4_440);
    assert_eq!(got[1]["shipping_fee_idr"], 0);
    assert!(got[1]["mdr_idr"].is_null(), "{}", r.body);
    assert_eq!(got[1]["partner_share_idr"], 200_000);
    assert_eq!(got[1]["order"]["order_kind"], "lab_registration");
    assert_eq!(got[1]["order"]["status"], "cancelled_by_patient");
    assert!(
        got[1]["payment_method_code"]
            .as_str()
            .unwrap()
            .starts_with("VIRTUAL_ACCOUNT_")
    );
    // Setiap transaksi: bagian rekanan + MDR = harga rekanan; harga rekanan + margin + biaya = total.
    for t in &got {
        let n = |k: &str| t[k].as_i64().unwrap();
        assert_eq!(
            n("partner_price_idr")
                + n("margin_idr")
                + n("transaction_fee_idr")
                + n("shipping_fee_idr"),
            n("total_idr")
        );
        assert_eq!(
            n("partner_share_idr") + t["mdr_idr"].as_i64().unwrap_or(0),
            n("partner_price_idr")
        );
    }
    // Tanpa data pasien atau penerima layanan.
    for forbidden in [
        "Pasien Laporan Sintetis",
        "pasien-laporan-",
        "patient_id",
        "care_recipient",
        "@example.com",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}");
    }

    // Periode dalam hari WIB (AB-42): 1 Jun WIB hanya A; 2 Jun WIB memuat B (00:30 WIB) dan C.
    let day1 = w
        .get(
            w.bearer(&finance),
            REPORT,
            &format!("{q}&from=2091-06-01&to=2091-06-01"),
        )
        .await;
    assert_eq!(numbers(&items(&day1)), vec![a.order_number.clone()]);
    let day2 = w
        .get(
            w.bearer(&finance),
            REPORT,
            &format!("{q}&from=2091-06-02&to=2091-06-02"),
        )
        .await;
    assert_eq!(
        numbers(&items(&day2)),
        [c.order_number.clone(), b.order_number.clone()]
    );
    let none = w
        .get(w.bearer(&finance), REPORT, &format!("{q}&from=2091-06-03"))
        .await;
    assert_eq!(none.status, 200, "{}", none.body);
    assert!(items(&none).is_empty());

    // Filter jenis dan status.
    let lab = w
        .get(
            w.bearer(&finance),
            REPORT,
            &format!("{q}&order_kind=lab_registration"),
        )
        .await;
    assert_eq!(numbers(&items(&lab)), vec![b.order_number.clone()]);
    let cancelled = w
        .get(
            w.bearer(&finance),
            REPORT,
            &format!("{q}&status=cancelled_by_patient"),
        )
        .await;
    assert_eq!(numbers(&items(&cancelled)), vec![b.order_number.clone()]);
    let confirmed = w
        .get(w.bearer(&finance), REPORT, &format!("{q}&status=confirmed"))
        .await;
    assert_eq!(
        numbers(&items(&confirmed)),
        [c.order_number.clone(), a.order_number.clone()]
    );

    // Paginasi cursor tanpa duplikat.
    let p1 = w
        .get(w.bearer(&finance), REPORT, &format!("{q}&limit=2"))
        .await;
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w
        .get(
            w.bearer(&finance),
            REPORT,
            &format!("{q}&limit=2&cursor={cursor}"),
        )
        .await;
    assert_eq!(numbers(&items(&p2)), vec![a.order_number.clone()]);
    assert_eq!(p2.json()["data"]["has_more"], false);

    // Ringkasan seluruh hasil filter (bukan satu halaman).
    let s = w.get(w.bearer(&finance), SUMMARY, &q).await;
    assert_eq!(s.status, 200, "{}", s.body);
    common::assert_sukses("GET", "/backoffice/v1/patient-transactions/summary");
    assert_eq!(
        s.json()["data"],
        json!({
            "transaction_count": 3,
            "total_idr": 110_000 + 224_440 + 110_000,
            "partner_price_idr": 100_000 + 200_000 + 100_000,
            "margin_idr": 10_000 + 20_000 + 10_000,
            "shipping_fee_idr": 0,
            "transaction_fee_idr": 4_440,
            "mdr_idr": 1_400,
            "partner_share_idr": 99_300 + 200_000 + 99_300
        })
    );
    let s1 = w
        .get(
            w.bearer(&finance),
            SUMMARY,
            &format!("{q}&from=2091-06-01&to=2091-06-01"),
        )
        .await;
    assert_eq!(s1.json()["data"]["transaction_count"], 1);
    assert_eq!(s1.json()["data"]["total_idr"], 110_000);

    // Super Admin membaca daftar dan ringkasan (TC-US-811-2).
    let (_, sa) = w.admin(&["super_admin"]).await;
    let r = w.get(w.bearer(&sa), REPORT, &q).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.get(w.bearer(&sa), SUMMARY, &q).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

// trace: US-811 AC3 (ekspor CSV, formula dinetralkan SRC-407, event E-12 siapa/kapan/filter/jumlah baris tanpa isi baris;
// TC-US-811-5), ADR-034 butir 5 (isi CSV dalam amplop JSON)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_exports_the_filtered_transactions_as_safe_csv_and_the_export_is_recorded() {
    let w = world().await;
    let (finance_id, finance) = w.admin(&["finance"]).await;
    let fx = w.fixture("=HYPERLINK(\"http://x.test\")").await;
    let a = w
        .paid(
            &fx,
            &spec(
                "clinic_registration",
                "confirmed",
                datetime!(2091-06-01 03:00 UTC),
            ),
        )
        .await;
    let pid = fx.partner.hyphenated().to_string();

    let r = w
        .get(
            w.bearer(&finance),
            EXPORT,
            &format!(
                "?partner_id={pid}&from=2091-06-01&to=2091-06-01&order_kind=clinic_registration"
            ),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/patient-transactions/export");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["row_count"], 1);
    let filename = d["filename"].as_str().unwrap();
    assert!(
        filename.starts_with("transaksi-pasien-") && filename.ends_with("Z.csv"),
        "{filename}"
    );
    let csv = d["csv"].as_str().unwrap();
    assert!(csv.starts_with('\u{FEFF}'));
    let lines: Vec<&str> = csv.trim_end().split("\r\n").collect();
    assert_eq!(lines.len(), 2, "{csv}");
    assert!(lines[0].contains("\"nomor_pesanan\"") && lines[0].contains("\"total_dibayar_idr\""));
    // Nama rekanan berawalan `=` dinetralkan; kutip digandakan.
    assert!(
        lines[1].contains("\"'=HYPERLINK(\"\"http://x.test\"\")\""),
        "{}",
        lines[1]
    );
    assert!(lines[1].contains(&format!("\"{}\"", a.order_number)));
    assert!(
        lines[1].contains("\"2091-06-01 10:00:00\""),
        "WIB: {}",
        lines[1]
    );
    assert!(lines[1].ends_with("\"110000\""), "{}", lines[1]);

    // E-12: siapa, kapan, filter, dan jumlah baris; tanpa isi baris.
    let events: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM app.audit_outbox \
          WHERE payload ->> 'action_name' = 'patient_transactions_exported' AND payload::text LIKE $1 \
          ORDER BY occurred_at, id",
    )
    .bind(format!("%{}%", finance_id.hyphenated()))
    .fetch_all(&w.relay)
    .await
    .unwrap();
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_event_complete(&events[0], "e_12");
    let text = events[0].to_string();
    for expected in [
        "period_from",
        "period_to",
        "partner_id",
        "order_kind",
        "row_count",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(
        !text.contains(&a.order_number),
        "isi baris tidak boleh masuk event: {text}"
    );
    assert!(!text.contains("HYPERLINK"), "{text}");

    // Ekspor kedua = event kedua (setiap unduhan tercatat).
    let again = w
        .get(w.bearer(&finance), EXPORT, &format!("?partner_id={pid}"))
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.audit_outbox \
          WHERE payload ->> 'action_name' = 'patient_transactions_exported' AND payload::text LIKE $1",
    )
    .bind(format!("%{}%", finance_id.hyphenated()))
    .fetch_one(&w.relay)
    .await
    .unwrap();
    assert_eq!(n, 2);

    // Filter tanpa hasil: berkas hanya judul, tetap tercatat dengan 0 baris.
    let empty = w
        .get(
            w.bearer(&finance),
            EXPORT,
            &format!("?partner_id={pid}&from=2091-07-01"),
        )
        .await;
    assert_eq!(empty.json()["data"]["row_count"], 0, "{}", empty.body);
}

// trace: US-811 AC1/AC3 negatif, TC-US-811-2 (peran lain ditolak), KU-03 (realm lain), data tidak konsisten fail-closed
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_roles_realms_and_bad_parameters_get_nothing() {
    let w = world().await;
    for roles in [
        &["verifier"][..],
        &["customer_service"][..],
        &["auditor"][..],
        &["content"][..],
        &["privacy_officer"][..],
    ] {
        let (_, sub) = w.admin(roles).await;
        for path in [REPORT, SUMMARY, EXPORT] {
            let r = w.get(w.bearer(&sub), path, "").await;
            assert_eq!(r.status, 403, "{roles:?} {path}: {}", r.body);
            assert_eq!(r.json()["data"], json!({}), "{roles:?} {path}");
        }
    }
    // Super Admin membaca tetapi tidak mengekspor (AC3 "Keuangan mengekspor").
    let (_, sa) = w.admin(&["super_admin"]).await;
    let r = w.get(w.bearer(&sa), EXPORT, "").await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(r.json()["data"], json!({}));
    common::assert_gagal("GET", "/backoffice/v1/patient-transactions/export");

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
        for path in [REPORT, SUMMARY, EXPORT] {
            let r = w.get(bearer.clone(), path, "").await;
            assert_eq!(r.status, 401, "{path}: {}", r.body);
        }
    }
    common::assert_gagal("GET", "/backoffice/v1/patient-transactions");
    common::assert_gagal("GET", "/backoffice/v1/patient-transactions/summary");

    let (_, finance) = w.admin(&["finance"]).await;
    let nil = "00000000-0000-0000-0000-000000000000";
    for q in [
        "?from=2091-6-1".to_string(),
        "?from=".to_string(),
        "?to=bukan-tanggal".to_string(),
        "?from=2091-06-02&to=2091-06-01".to_string(),
        "?from=2090-01-01&to=2091-01-02".to_string(),
        "?partner_id=x".to_string(),
        "?order_kind=clinic".to_string(),
        "?status=awaiting_payment".to_string(),
        "?status=expired".to_string(),
        "?cursor=x".to_string(),
        format!("?cursor=1.2.{nil}"),
        "?limit=0".to_string(),
        "?limit=101".to_string(),
        "?patient_id=1".to_string(),
    ] {
        let r = w.get(w.bearer(&finance), REPORT, &q).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{q}");
        assert_eq!(r.json()["data"], json!({}), "{q}");
    }
    // Ringkasan dan ekspor memakai filter yang sama (cursor dan limit bukan parameternya).
    for path in [SUMMARY, EXPORT] {
        for q in ["?from=2091-6-1", "?status=expired", "?limit=5", "?cursor=x"] {
            let r = w.get(w.bearer(&finance), path, q).await;
            assert_eq!(r.status, 422, "{path}{q}: {}", r.body);
        }
    }
    common::assert_gagal("GET", "/backoffice/v1/patient-transactions");
}

/// Banyak event E-12 ekspor laporan transaksi milik akun `account`.
async fn export_events(w: &World, account: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.audit_outbox \
          WHERE payload ->> 'action_name' = 'patient_transactions_exported' AND payload::text LIKE $1",
    )
    .bind(format!("%{}%", account.hyphenated()))
    .fetch_one(&w.relay)
    .await
    .unwrap()
}

// trace: US-811 AC3 negatif, TD-1622 (batas laju ekspor per akun; pola acquire_export Audit Log)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn export_over_the_per_account_budget_is_429_without_csv_or_event() {
    let w = world_with(PatientTransactionExportLimits::new(
        RateBudget {
            per_source: 2,
            global: 100,
        },
        2,
    ))
    .await;
    let (finance_id, finance) = w.admin(&["finance"]).await;
    let (other_id, other) = w.admin(&["finance"]).await;
    let fx = w.fixture("Klinik Batas Ekspor").await;
    w.paid(
        &fx,
        &spec(
            "clinic_registration",
            "confirmed",
            datetime!(2092-06-01 03:00 UTC),
        ),
    )
    .await;
    let q = format!("?partner_id={}", fx.partner.hyphenated());

    for _ in 0..2 {
        let r = w.get(w.bearer(&finance), EXPORT, &q).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    // Ketiga dalam satu menit: 429 1006, tanpa CSV dan tanpa event; permintaan tidak valid pun dihitung.
    for query in [q.as_str(), "?from=bukan-tanggal"] {
        let r = w.get(w.bearer(&finance), EXPORT, query).await;
        assert_eq!(r.status, 429, "{query}: {}", r.body);
        assert_eq!(rc(&r), "1006", "{query}");
        assert_eq!(r.json()["data"], json!({}), "{query}");
        assert_eq!(r.header("cache-control"), Some("no-store"));
        assert!(!r.body.contains("nomor_pesanan"), "{}", r.body);
    }
    common::assert_gagal("GET", "/backoffice/v1/patient-transactions/export");
    assert_eq!(export_events(&w, finance_id).await, 2);
    // Daftar dan ringkasan tidak memakai anggaran ekspor.
    for path in [REPORT, SUMMARY] {
        let r = w.get(w.bearer(&finance), path, &q).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
    }
    // Akun Keuangan lain punya anggaran sendiri.
    let r = w.get(w.bearer(&other), EXPORT, &q).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(export_events(&w, other_id).await, 1);
}

// trace: US-811 AC3 negatif, TD-1622 (slot ekspor bersamaan penuh = 429, tidak menunggu dan tidak membaca database)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn export_without_a_free_slot_is_429_and_super_admin_is_still_403() {
    let w = world_with(PatientTransactionExportLimits::new(
        PATIENT_TRANSACTION_EXPORT_BUDGET,
        0,
    ))
    .await;
    let (finance_id, finance) = w.admin(&["finance"]).await;
    let r = w.get(w.bearer(&finance), EXPORT, "").await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(rc(&r), "1006");
    assert_eq!(r.json()["data"], json!({}));
    assert_eq!(export_events(&w, finance_id).await, 0);
    // Kebijakan peran tetap didahulukan: Super Admin tetap 403, bukan 429.
    let (_, sa) = w.admin(&["super_admin"]).await;
    let r = w.get(w.bearer(&sa), EXPORT, "").await;
    assert_eq!(r.status, 403, "{}", r.body);
}

// trace: US-811 AC3 negatif, TD-1622, review p21 (peran diperiksa sebelum batas: non-Keuangan selalu 403 dan tidak
// menghabiskan anggaran global milik Keuangan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn non_finance_exports_are_always_403_and_never_drain_the_finance_budget() {
    let w = world_with(PatientTransactionExportLimits::new(
        RateBudget {
            per_source: 2,
            global: 3,
        },
        2,
    ))
    .await;
    let (_, sa) = w.admin(&["super_admin"]).await;
    let (_, cs) = w.admin(&["customer_service"]).await;
    for who in [&sa, &cs] {
        for i in 0..6 {
            let r = w.get(w.bearer(who), EXPORT, "").await;
            assert_eq!(r.status, 403, "percobaan {i}: {}", r.body);
        }
    }
    let (finance_id, finance) = w.admin(&["finance"]).await;
    let fx = w.fixture("Klinik Peran Ekspor").await;
    w.paid(
        &fx,
        &spec(
            "clinic_registration",
            "confirmed",
            datetime!(2092-06-02 03:00 UTC),
        ),
    )
    .await;
    let q = format!("?partner_id={}", fx.partner.hyphenated());
    let r = w.get(w.bearer(&finance), EXPORT, &q).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(export_events(&w, finance_id).await, 1);
}
