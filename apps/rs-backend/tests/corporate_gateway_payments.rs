//! CR-057 Paket 3 "Pilih metode dan bayar invoice" (US-1921) dan "Pelunasan otomatis dari payment gateway" (US-1922):
//! T1 pembayaran (ADR-015, ADR-036), audit (ADR-009), isolasi tenant (ADR-028). Proses `api` lengkap (router produksi)
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`); DOKU diganti tiruan
//! [`FakeGateway`] (port `PaymentGateway`); tarif Paket 1C sungguhan (`app.payment_method_fee`, ditulis sebagai role
//! migrasi supaya dapat berlaku sejak lampau). Pelunasan lewat `NotificationProcessor` sungguhan dengan penerima kanal
//! korporat; notifikasi dimasukkan lewat SQL seperti hasil rute notifikasi yang sudah memverifikasi HMAC (Paket 2).
//!
//! Tarif dipakai bersama test lain: QRIS (MDR 0,7%, sintetis, bukan tarif DOKU sungguhan PT-36) ditulis sekali pada waktu
//! berlaku tetap di masa lampau dengan nilai yang sama di setiap run; virtual account memakai kode acak per test.
//!
//! DOKU tiruan untuk demo (KEPUTUSAN-1773): [`world_sim`] memasang `DokuSimulation` sungguhan; hasil pilihan halaman bayar
//! tiruan berjalan lewat penerimaan notifikasi bertanda tangan, pemroses notifikasi, dan cek status yang sama.
//!
//! Negatif: notifikasi tanpa cek status yang cocok (palsu), nominal berbeda, notifikasi ganda (dobel bayar), percobaan
//! kedua selama instruksi aktif `3152`, kunci dipakai ulang dengan isi lain `3006`, biaya berubah `3155`, metode tanpa
//! PPN biaya layanan `3150`, rekening klinik tidak aktif / perjanjian tidak berlaku `3151`, invoice dibatalkan `3153`,
//! pembatalan pesanan dan invoice pengganti Keuangan selama instruksi aktif `3152`, perusahaan lain `404`, DOKU timeout `4001` lalu kiriman ulang,
//! DOKU menolak `4002`, dua pembayaran bersamaan (hanya satu instruksi), simulasi saat mode simulasi mati `404`,
//! referensi simulasi perusahaan lain `404`, hasil simulasi kedua `409 3005`.
//!
//! Ganti metode selama belum dibayar (owner 2026-12-18): percobaan aktif yang dirujuk dibatalkan `method_switched` oleh
//! HR; rujukan salah `3152`, perusahaan lain `404`, invoice Lunas `3153`. Dana ke instruksi lama melunasi invoice yang
//! belum dibayar dan menutup instruksi pengganti `invoice_paid` (owner 2026-12-18 jawaban B, notifikasi maupun
//! rekonsiliasi); dana ke instruksi kedua sesudah Lunas, atau dua notifikasi bersamaan, hanya satu yang melunasi dan yang
//! lain dicatat untuk Keuangan; nominal berbeda tidak melunasi.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;

use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use files::random_hex;
use foundation::{FixedClock, Idr, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    ActualFeeSource, BankAccount, CaptureFee, CorporateBilling, CorporatePaymentSink,
    CorporatePayments, scheduled_reconciliation,
};
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, DokuSimulation, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PaymentGateway,
    PaymentInstruction, ProcessOutcome, SinkOutcome,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const TEST_ACCOUNT: &str = "0000012345";
const INVOICE_TOTAL: i64 = 1_221_000;
/// Bagian klinik sintetis: 10 × Rp100.000 + PPN klinik Rp110.000.
const PARTNER_PART: i64 = 1_110_000;
/// MDR QRIS sintetis (bukan tarif sungguhan).
const QRIS_MDR: i64 = 8_547;
/// Biaya VA sintetis (bukan tarif sungguhan).
const VA_FEE: i64 = 4_000;
/// Waktu berlaku tetap tarif QRIS uji (sama di setiap run, sehingga baris bersama tidak bergantung urutan test).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
/// Halaman bayar tiruan uji.
const SIM_PAGE: &str = "http://localhost:3002/tagihan/simulasi-pembayaran";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ok,
    Timeout,
    Rejected,
}

/// Tiruan DOKU Checkout: mencatat permintaan, jawaban ulang untuk `Request-Id` yang sama, cek status dari peta.
struct FakeGateway {
    mode: Mutex<Mode>,
    creates: Mutex<Vec<CreatePayment>>,
    status: Mutex<HashMap<String, (GatewayPaymentStatus, Option<i64>)>>,
}

impl FakeGateway {
    fn new() -> Self {
        Self {
            mode: Mutex::new(Mode::Ok),
            creates: Mutex::new(Vec::new()),
            status: Mutex::new(HashMap::new()),
        }
    }

    fn set_mode(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
    }

    fn set_status(&self, reference: &str, s: GatewayPaymentStatus, amount: Option<i64>) {
        self.status
            .lock()
            .unwrap()
            .insert(reference.to_string(), (s, amount));
    }

    fn creates(&self) -> Vec<CreatePayment> {
        self.creates.lock().unwrap().clone()
    }
}

impl PaymentGateway for FakeGateway {
    fn provider(&self) -> &'static str {
        "doku"
    }

    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(async move {
            let mode = *self.mode.lock().unwrap();
            let mut creates = self.creates.lock().unwrap();
            let replayed = creates
                .iter()
                .any(|c| c.idempotency_key == request.idempotency_key);
            creates.push(request.clone());
            match mode {
                Mode::Timeout => Err(GatewayError::Timeout),
                Mode::Rejected => Err(GatewayError::Rejected),
                Mode::Ok => Ok(CreatedPayment {
                    gateway_session_ref: format!("sesi-{}", request.idempotency_key.simple()),
                    instruction: PaymentInstruction::RedirectUrl(Sensitive::new(format!(
                        "https://sandbox.doku.com/checkout-link-v2/{}",
                        request.payment_ref.as_str()
                    ))),
                    expires_at: None,
                    replayed,
                }),
            }
        })
    }

    fn cancel_payment<'a>(&'a self, _r: &'a GatewayOrderRef) -> GatewayFuture<'a, ()> {
        Box::pin(async { Err(GatewayError::Unsupported) })
    }

    fn payment_status<'a>(
        &'a self,
        r: &'a GatewayOrderRef,
    ) -> GatewayFuture<'a, GatewayStatusReport> {
        Box::pin(async move {
            let (status, amount) = self
                .status
                .lock()
                .unwrap()
                .get(r.as_str())
                .copied()
                .unwrap_or((GatewayPaymentStatus::Pending, None));
            Ok(GatewayStatusReport {
                payment_ref: r.clone(),
                status,
                amount: amount.map(Idr::new),
                transaction_ref: Some(format!("trx-{}", random_hex(4))),
            })
        })
    }
}

/// Tarif Paket 1C uji: QRIS bersama dan satu virtual account acak per dunia (ditulis sebagai role migrasi).
struct Fees {
    owner: PgPool,
    va_code: String,
}

impl Fees {
    async fn new() -> Self {
        let owner = pool("RS_TEST_DB_OWNER_URL").await;
        sqlx::query(
            "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, \
                 charged_to, effective_from) \
             VALUES ($1, 'corporate', 'QRIS', 'QRIS', 'percent', 70, 'partner_share', $2::timestamptz) \
             ON CONFLICT (segment, method_code, effective_from) WHERE deleted_at IS NULL DO NOTHING",
        )
        .bind(new_id())
        .bind(QRIS_FROM)
        .execute(&owner)
        .await
        .unwrap();
        // Hanya huruf: kode audit menolak deret angka panjang, jadi digit heksadesimal dipetakan ke G-P.
        let suffix: String = random_hex(5)
            .to_uppercase()
            .chars()
            .map(|c| match c.to_digit(10) {
                Some(d) => char::from(b'G' + d as u8),
                None => c,
            })
            .collect();
        let va_code = format!("VIRTUAL_ACCOUNT_UJI{suffix}");
        let f = Self { owner, va_code };
        f.set_va_fee(VA_FEE, "1 hour").await;
        f
    }

    /// Tarif VA baru yang berlaku sejak `ago` lalu (lebih baru dari tarif sebelumnya bila `ago` lebih pendek).
    async fn set_va_fee(&self, fee: i64, ago: &str) {
        sqlx::query(
            "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, \
                 charged_to, effective_from) \
             VALUES ($1, 'corporate', $2, 'Virtual Account Uji', 'fixed', $3, 'payer', now() - $4::interval)",
        )
        .bind(new_id())
        .bind(&self.va_code)
        .bind(fee)
        .bind(ago)
        .execute(&self.owner)
        .await
        .unwrap();
    }

    async fn change_va_fee(&self, fee: i64) {
        self.set_va_fee(fee, "1 second").await;
    }

    async fn qris_id(&self) -> Uuid {
        sqlx::query_scalar(
            "SELECT id FROM app.payment_method_fee WHERE segment = 'corporate' AND method_code = 'QRIS' \
               AND effective_from = $1::timestamptz AND deleted_at IS NULL",
        )
        .bind(QRIS_FROM)
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }
}

/// Laporan biaya aktual penyedia tiruan (US-1924 AC4): hanya referensi yang diisi test; lainnya belum tersedia.
#[derive(Default)]
struct FeeReport(Mutex<HashMap<String, i64>>);

impl FeeReport {
    fn set(&self, reference: &str, fee: i64) {
        self.0.lock().unwrap().insert(reference.to_string(), fee);
    }
}

impl ActualFeeSource for FeeReport {
    fn actual_fee<'a>(&'a self, capture: &'a CaptureFee) -> GatewayFuture<'a, Option<Idr>> {
        let fee = self
            .0
            .lock()
            .unwrap()
            .get(capture.payment_ref.as_str())
            .copied()
            .map(Idr::new);
        Box::pin(async move { Ok(fee) })
    }
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
    gateway: Arc<FakeGateway>,
    fees: Fees,
    fee_report: Arc<FeeReport>,
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

struct Billed {
    order: Uuid,
    invoice: Uuid,
    partner: Uuid,
}

async fn world() -> World {
    world_with(Payments::Fake).await
}

/// Dunia dengan DOKU tiruan untuk demo (KEPUTUSAN-1773).
async fn world_sim() -> World {
    world_with(Payments::Simulation).await
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Payments {
    Off,
    Fake,
    Simulation,
}

async fn world_with(payments: Payments) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let gateway = Arc::new(FakeGateway::new());
    let fees = Fees::new().await;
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
    )
    .with_corporate_billing(
        CorporateBilling::active(
            BankAccount::new("Bank Contoh Uji", "PT Ruang Sehat Uji", TEST_ACCOUNT).unwrap(),
            14,
        )
        .unwrap(),
    );
    let clock = Arc::new(SystemClock);
    let fee_report = Arc::new(FeeReport::default());
    let state = match payments {
        Payments::Off => state,
        Payments::Fake => state.with_corporate_payments(
            CorporatePayments::new(
                app.clone(),
                clock,
                Arc::clone(&gateway) as Arc<dyn PaymentGateway>,
                60,
            )
            .unwrap()
            .with_fee_source(Arc::clone(&fee_report) as Arc<dyn ActualFeeSource>),
        ),
        Payments::Simulation => state.with_corporate_payments(
            CorporatePayments::simulated(
                app.clone(),
                clock,
                Arc::new(DokuSimulation::new(app.clone(), SIM_PAGE).unwrap()),
                60,
            )
            .unwrap(),
        ),
    };
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
        gateway,
        fees,
        fee_report,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn options_path(invoice: Uuid) -> String {
    format!("/v1/corporate/invoices/{invoice}/payment-options")
}

fn attempts_path(invoice: Uuid) -> String {
    format!("/v1/corporate/invoices/{invoice}/payment-attempts")
}

fn resume_path(invoice: Uuid) -> String {
    format!("/v1/corporate/invoices/{invoice}/payment-instruction-resumes")
}

fn method<'a>(options: &'a Value, code: &str) -> &'a Value {
    options["data"]["methods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["method_code"] == json!(code))
        .unwrap_or_else(|| panic!("metode {code} tidak ditawarkan: {options}"))
}

fn pay_body(m: &Value, key: Uuid) -> Value {
    json!({
        "idempotency_key": key.hyphenated().to_string(),
        "method_code": m["method_code"],
        "payment_method_fee_id": m["payment_method_fee_id"],
        "fee_idr": m["fee_idr"],
    })
}

impl World {
    fn hr_bearer(&self, c: &Company) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &c.hr)
        )
    }

    async fn hr_get(&self, c: &Company, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.hr_bearer(c)]).await
    }

    async fn hr_post(&self, c: &Company, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.hr_bearer(c)], body).await
    }

    async fn options(&self, c: &Company, invoice: Uuid) -> Value {
        let r = self.hr_get(c, &options_path(invoice)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()
    }

    async fn company(&self) -> Company {
        let client = new_id();
        let legal_name = format!("PT Gateway Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Gateway No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-gw-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
            hr_account,
            hr,
            format!("{hr}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            hr_account,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Company {
            client,
            hr_account,
            hr,
            legal_name,
        }
    }

    /// Pesanan Menunggu pembayaran + invoice Terbit Rp1.221.000 (pola `corporate_bank_payments.rs`). Klinik siap dibayar
    /// lewat gateway bila `ready`: rekening settlement Aktif dan perjanjian korporat berlaku.
    async fn invoice(&self, c: &Company, ready: bool) -> Billed {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Gateway {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
            st,
            format!("lab_{}", random_hex(4)),
            format!("Paket Lab Gateway {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
            offer,
            partner,
            st,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'partner_site', 10)",
            order,
            c.hr_account,
            c.client,
            offer,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
            new_id(),
            order,
            c.hr_account,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
            order,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let (price, margin, rate, invoice) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture gateway')",
            price,
            offer,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture gateway')",
            margin,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture gateway')",
            rate,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let mut tax_tx = self.app.begin().await.unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_price_lock \
                 (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, \
                  service_name, partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, \
                  margin_type, margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
                  billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
                  partner_tax_idr, platform_tax_idr, total_idr) \
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket Lab Gateway', 'Klinik Gateway', $7, 100000, $8, 'percent', \
                     1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, \
                     1221000)",
            new_id(),
            c.hr_account,
            order,
            new_id(),
            offer,
            partner,
            price,
            margin,
            rate,
        )
        .execute(&mut *tax_tx)
        .await
        .unwrap();
        common::fixture_tax_lock(&mut tax_tx, order).await;
        tax_tx.commit().await.unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice \
                 (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date, \
                  payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name, \
                  bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr) \
             SELECT $1, $2, 'IV-' || to_char(d.day, 'YYMMDD') || '-' || $3, c.id, $4, now(), d.day, 14, d.day + 14, \
                    c.legal_name, c.npwp, c.office_address, 'Bank Contoh Uji', 'PT Ruang Sehat Uji', $6, \
                    1100000, 'taxable', 1100, 121000, 1221000 \
             FROM app.corporate_client c, (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS day) d \
             WHERE c.id = $5",
            invoice,
            c.hr_account,
            invoice_suffix(),
            order,
            c.client,
            TEST_ACCOUNT,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                               unit_price_idr, amount_idr) \
             VALUES ($1, $2, $3, 1, 'Paket Lab Gateway', 10, 110000, 1100000)",
            new_id(),
            c.hr_account,
            invoice,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_status_event \
                 (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'issued', 'corporate_admin', $3, $4)",
            new_id(),
            invoice,
            c.hr_account,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
             VALUES ($1, 'issued', 1, $2)",
            invoice,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        if ready {
            self.settlement_account(partner, c.hr_account).await;
            self.agreement(partner, true).await;
        }
        Billed {
            order,
            invoice,
            partner,
        }
    }

    /// Rekening settlement Aktif klinik (baris sintetis; DEK dan dokumen kepemilikan tiruan).
    async fn settlement_account(&self, partner: Uuid, created_by: Uuid) -> String {
        let (file, key, account) = (new_id(), new_id(), new_id());
        let settlement_ref = format!("SBA-UJI-{}", random_hex(6).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'partner_bank_document', 'application/pdf', 10, $3, now())",
            file,
            format!("uji-gateway-{}", random_hex(8)),
            random_hex(32).into_bytes()[..32].to_vec(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'partner_bank_account', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
            key,
            account,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_bank_account \
                 (id, created_by, partner_id, bank_code, account_holder_name, account_number_enc, account_number_last4, \
                  data_key_id, gateway_recipient_ref, ownership_document_file_id, approval_status) \
             VALUES ($1, $2, $3, 'Bank Sintetis', 'PT Klinik Sintetis', $4, '1234', $5, $6, $7, 'active')",
            account,
            created_by,
            partner,
            [vec![1u8], vec![0u8; 28]].concat(),
            key,
            settlement_ref,
            file,
        )
        .execute(&self.app)
        .await
        .unwrap();
        settlement_ref
    }

    async fn agreement(&self, partner: Uuid, in_effect: bool) {
        sqlx::query!(
            "INSERT INTO app.partner_corporate_agreement (id, partner_id, in_effect, effective_from) \
             VALUES ($1, $2, $3, now())",
            new_id(),
            partner,
            in_effect,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Perlakuan PPN biaya layanan pembayaran (ADR-036 butir 4). Baris berlaku bersama (tidak dapat dihapus lunak, kunci
    /// baris berlaku); test yang bergantung pada ketiadaannya memeriksa keadaan dulu.
    async fn payment_fee_tax(&self) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
             VALUES ($1, 'payment_fee', 'taxable', now()) \
             ON CONFLICT (fee_kind, effective_from) WHERE deleted_at IS NULL DO NOTHING",
            )
        .bind(id)
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn attempt_ref(&self, attempt: &str) -> String {
        sqlx::query_scalar!(
            "SELECT gateway_order_ref FROM app.b2b_payment_attempt WHERE id = $1",
            attempt.parse::<Uuid>().unwrap(),
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi pembayaran berhasil yang sudah lolos verifikasi HMAC (Paket 2), lalu diproses job.
    async fn notify(&self, reference: &str, amount: i64) -> ProcessOutcome {
        let id = new_id();
        sqlx::query!(
            "INSERT INTO app.payment_gateway_notification \
                 (id, gateway_event_id, event_type, gateway_payment_ref, amount_idr, payload_sanitized) \
             VALUES ($1, $2, 'payment_succeeded', $3, $4, '{}'::jsonb)",
            id,
            format!("doku:{}", new_id()),
            reference,
            amount,
        )
        .execute(&self.app)
        .await
        .unwrap();
        NotificationProcessor::new(
            self.app.clone(),
            Arc::clone(&self.gateway) as Arc<dyn PaymentGateway>,
        )
        .with_corporate_sink(Arc::new(CorporatePaymentSink::new(
            self.app.clone(),
            Arc::new(SystemClock),
        )))
        .process(id)
        .await
    }

    async fn statuses(&self, b: &Billed) -> (String, String) {
        let inv = sqlx::query_scalar!(
            "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
            b.invoice,
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        let ord = sqlx::query_scalar!(
            "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = $1",
            b.order,
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (inv, ord)
    }

    async fn counts(&self, invoice: Uuid) -> (i64, i64, i64) {
        let r = sqlx::query!(
            r#"SELECT (SELECT count(*) FROM app.b2b_payment_attempt WHERE b2b_invoice_id = $1) AS "attempts!",
                      (SELECT count(*) FROM app.b2b_payment_receipt WHERE b2b_invoice_id = $1) AS "receipts!",
                      (SELECT count(*) FROM app.b2b_payment_capture WHERE b2b_invoice_id = $1) AS "captures!""#,
            invoice,
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.attempts, r.receipts, r.captures)
    }

    async fn events_of(&self, id: &str) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id,
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

/// Nama constraint galat database (lapis penjaga), atau teks galat lain.
fn constraint_of(e: &sqlx::Error) -> String {
    e.as_database_error()
        .and_then(|d| d.constraint())
        .map_or_else(|| e.to_string(), str::to_owned)
}

/// Fixture SQL jalur transfer manual US-1910 (data lama; rutenya tidak terpasang selama flag mati, ADR-036 butir 11)
/// dan percobaan sintetis. Ditulis sebagai `rs_app` sehingga semua trigger penjaga berjalan.
impl World {
    async fn admin_account(&self) -> Uuid {
        let id = new_id();
        let sub = format!("uji-keu-gw-{}", id.simple());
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
        id
    }

    /// Mutasi bank Berlaku (dicatat `a`, disetujui `b`).
    async fn effective_entry(&self, a: Uuid, b: Uuid, amount: i64) -> Uuid {
        let (file, entry) = (new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'partner_bank_document', 'application/pdf', 10, $3, now())",
        )
        .bind(file)
        .bind(format!("uji-gw-bukti-{}", random_hex(8)))
        .bind(random_hex(32).into_bytes()[..32].to_vec())
        .execute(&self.app)
        .await
        .unwrap();
        let reference = format!("BTL-GW-{}", random_hex(5).to_uppercase());
        sqlx::query(
            "INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, \
                 value_date, bank_reference, amount_idr, payer_name, payer_account_last4, proof_stored_file_id) \
             VALUES ($1, $2, 'Bank Contoh Uji', $3, CURRENT_DATE - 1, $4, $5, 'PT Pengirim Sintetis', '0918', $6)",
        )
        .bind(entry)
        .bind(a)
        .bind(TEST_ACCOUNT)
        .bind(&reference)
        .bind(amount)
        .bind(file)
        .execute(&self.app)
        .await
        .unwrap();
        for (version, from, to, actor, checked) in [
            (1, None, "pending_approval", a, false),
            (2, Some("pending_approval"), "effective", b, true),
        ] {
            sqlx::query(
                "INSERT INTO app.bank_statement_entry_status_event \
                     (id, bank_statement_entry_id, version, from_status, to_status, statement_checked, actor_account_id, \
                      correlation_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(new_id())
            .bind(entry)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(checked)
            .bind(actor)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
            if version == 1 {
                sqlx::query(
                    "INSERT INTO app.bank_statement_entry_state \
                         (bank_statement_entry_id, status, version, destination_account_number, value_date, bank_reference) \
                     VALUES ($1, 'pending_approval', 1, $2, CURRENT_DATE - 1, $3)",
                )
                .bind(entry)
                .bind(TEST_ACCOUNT)
                .bind(&reference)
                .execute(&self.app)
                .await
                .unwrap();
            } else {
                sqlx::query(
                    "UPDATE app.bank_statement_entry_state SET status = 'effective', version = 2 \
                     WHERE bank_statement_entry_id = $1",
                )
                .bind(entry)
                .execute(&self.app)
                .await
                .unwrap();
            }
        }
        entry
    }

    /// Alokasi menunggu persetujuan (dicatat `a`); galat = nama constraint penolak.
    async fn allocate_sql(
        &self,
        c: &Company,
        a: Uuid,
        entry: Uuid,
        invoice: Uuid,
        amount: i64,
    ) -> Result<Uuid, String> {
        let id = new_id();
        let mut tx = self.app.begin().await.unwrap();
        let steps = async {
            sqlx::query(
                "INSERT INTO app.b2b_payment_allocation (id, created_by, client_request_id, bank_statement_entry_id, \
                     b2b_invoice_id, corporate_client_id, amount_idr, cross_company_acknowledged) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, false)",
            )
            .bind(id)
            .bind(a)
            .bind(new_id())
            .bind(entry)
            .bind(invoice)
            .bind(c.client)
            .bind(amount)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO app.b2b_payment_allocation_status_event \
                     (id, b2b_payment_allocation_id, version, to_status, actor_account_id, correlation_id) \
                 VALUES ($1, $2, 1, 'pending_approval', $3, $4)",
            )
            .bind(new_id())
            .bind(id)
            .bind(a)
            .bind(new_id())
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO app.b2b_payment_allocation_state \
                     (b2b_payment_allocation_id, status, version, bank_statement_entry_id, b2b_invoice_id, amount_idr) \
                 VALUES ($1, 'pending_approval', 1, $2, $3, $4)",
            )
            .bind(id)
            .bind(entry)
            .bind(invoice)
            .bind(amount)
            .execute(&mut *tx)
            .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;
        match steps {
            Ok(()) => {
                tx.commit().await.unwrap();
                Ok(id)
            }
            Err(e) => Err(constraint_of(&e)),
        }
    }

    /// Persetujuan alokasi oleh `b` (menunggu -> Berlaku); galat = nama constraint penolak.
    async fn approve_allocation_sql(&self, allocation: Uuid, b: Uuid) -> Result<(), String> {
        let mut tx = self.app.begin().await.unwrap();
        let steps = async {
            sqlx::query(
                "INSERT INTO app.b2b_payment_allocation_status_event \
                     (id, b2b_payment_allocation_id, version, from_status, to_status, actor_account_id, correlation_id) \
                 VALUES ($1, $2, 2, 'pending_approval', 'effective', $3, $4)",
            )
            .bind(new_id())
            .bind(allocation)
            .bind(b)
            .bind(new_id())
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE app.b2b_payment_allocation_state SET status = 'effective', version = 2 \
                 WHERE b2b_payment_allocation_id = $1",
            )
            .bind(allocation)
            .execute(&mut *tx)
            .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;
        match steps {
            Ok(()) => {
                tx.commit().await.unwrap();
                Ok(())
            }
            Err(e) => Err(constraint_of(&e)),
        }
    }

    /// Percobaan QRIS sebesar total invoice yang ditulis langsung (status `created`). `expires_in_minutes` negatif =
    /// sudah lewat masa berlaku (dana gateway yang tiba terlambat); positif = masih aktif. Galat = nama constraint penolak.
    async fn attempt_sql(
        &self,
        c: &Company,
        invoice: Uuid,
        expires_in_minutes: i32,
    ) -> Result<String, String> {
        let id = new_id();
        let qris_fee = self.fees.qris_id().await;
        let reference: String = sqlx::query_scalar(
            "SELECT 'KP-' || to_char((now() - interval '2 minutes') AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $1",
        )
        .bind(invoice_suffix())
        .fetch_one(&self.app)
        .await
        .unwrap();
        let mut tx = self.app.begin().await.unwrap();
        let steps = async {
            sqlx::query(
                "INSERT INTO app.b2b_payment_attempt (id, created_at, created_by, b2b_invoice_id, corporate_client_id, \
                     idempotency_key, gateway_provider, gateway_order_ref, method_code, payment_method_fee_id, \
                     invoice_amount_idr, fee_idr, amount_idr, qris_mdr_idr, due_minutes, expires_at) \
                 VALUES ($1, now() - interval '2 minutes', $2, $3, $4, $5, 'doku', $6, 'QRIS', $7, $8, 0, $8, $10, 60, \
                         now() + make_interval(mins => $9))",
            )
            .bind(id)
            .bind(c.hr_account)
            .bind(invoice)
            .bind(c.client)
            .bind(new_id())
            .bind(&reference)
            .bind(qris_fee)
            .bind(INVOICE_TOTAL)
            .bind(expires_in_minutes)
            .bind(QRIS_MDR)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO app.b2b_payment_attempt_status_event \
                     (id, b2b_payment_attempt_id, version, to_status, actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, 1, 'created', 'corporate_admin', $3, $4)",
            )
            .bind(new_id())
            .bind(id)
            .bind(c.hr_account)
            .bind(new_id())
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "INSERT INTO app.b2b_payment_attempt_state \
                     (b2b_payment_attempt_id, status, version, b2b_invoice_id, corporate_client_id) \
                 VALUES ($1, 'created', 1, $2, $3)",
            )
            .bind(id)
            .bind(invoice)
            .bind(c.client)
            .execute(&mut *tx)
            .await?;
            Ok::<(), sqlx::Error>(())
        }
        .await;
        match steps {
            Ok(()) => {
                tx.commit().await.unwrap();
                Ok(reference)
            }
            Err(e) => Err(constraint_of(&e)),
        }
    }

    /// Penerimaan `capturable` yang ditulis langsung (melewati penilaian aplikasi) lalu tangkapan; galat = nama
    /// constraint penolak tangkapan.
    async fn forced_capture_sql(
        &self,
        c: &Company,
        invoice: Uuid,
        reference: &str,
    ) -> Result<(), String> {
        let attempt: Uuid = sqlx::query_scalar(
            "SELECT id FROM app.b2b_payment_attempt WHERE gateway_order_ref = $1",
        )
        .bind(reference)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let (notification, receipt) = (new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.payment_gateway_notification \
                 (id, gateway_event_id, event_type, gateway_payment_ref, amount_idr, payload_sanitized) \
             VALUES ($1, $2, 'payment_succeeded', $3, $4, '{}'::jsonb)",
        )
        .bind(notification)
        .bind(format!("doku:{}", new_id()))
        .bind(reference)
        .bind(INVOICE_TOTAL)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_payment_receipt (id, b2b_payment_attempt_id, b2b_invoice_id, corporate_client_id, \
                 payment_gateway_notification_id, confirmation_source, amount_idr, status_check_confirmed_at, \
                 assessment) \
             VALUES ($1, $2, $3, $4, $5, 'notification', $6, now(), 'capturable')",
        )
        .bind(receipt)
        .bind(attempt)
        .bind(invoice)
        .bind(c.client)
        .bind(notification)
        .bind(INVOICE_TOTAL)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_payment_capture (id, b2b_payment_receipt_id, b2b_payment_attempt_id, b2b_invoice_id, \
                 corporate_client_id, invoice_amount_idr) VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(new_id())
        .bind(receipt)
        .bind(attempt)
        .bind(invoice)
        .bind(c.client)
        .bind(INVOICE_TOTAL)
        .execute(&self.app)
        .await
        .map(|_| ())
        .map_err(|e| constraint_of(&e))
    }

    async fn assessment_of(&self, reference: &str) -> String {
        sqlx::query_scalar(
            "SELECT r.assessment FROM app.b2b_payment_receipt r \
             JOIN app.b2b_payment_attempt a ON a.id = r.b2b_payment_attempt_id WHERE a.gateway_order_ref = $1",
        )
        .bind(reference)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

fn invoice_suffix() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap_or_default().to_string())
        .collect()
}

// trace: US-1921 AC1-AC3, AC6, AC9; US-1922 AC1, AC2, AC5; US-1920 AC10; US-1909 AC8; ADR-036 butir 1, 6, 7
#[tokio::test]
async fn hr_pays_with_qris_and_the_invoice_is_settled_only_after_the_status_check() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let tax = w.payment_fee_tax().await;

    // Pilihan: QRIS tanpa biaya (MDR dipotong dari bagian klinik), VA dengan biaya HR.
    let o = w.options(&c, b.invoice).await;
    common::assert_sukses(
        "GET",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-options",
    );
    assert_eq!(o["data"]["payable"], json!(true), "{o}");
    assert_eq!(o["data"]["invoice_amount_idr"], json!(INVOICE_TOTAL));
    let qris = method(&o, "QRIS").clone();
    assert_eq!(
        (qris["fee_idr"].clone(), qris["amount_idr"].clone()),
        (json!(0), json!(INVOICE_TOTAL))
    );
    let va = method(&o, &w.fees.va_code);
    assert_eq!(va["amount_idr"], json!(INVOICE_TOTAL + VA_FEE));
    assert!(o["data"]["attempt"].is_null());

    // Bayar QRIS: satu instruksi dengan split FIX bagian klinik.
    let key = new_id();
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, key))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    let attempt = d["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(d["attempt"]["status"], json!("instruction_issued"));
    assert!(
        d["redirect_url"]
            .as_str()
            .unwrap()
            .starts_with("https://sandbox.doku.com/")
    );
    let creates = w.gateway.creates();
    assert_eq!(creates.len(), 1);
    let sent = &creates[0];
    assert_eq!(sent.idempotency_key, key);
    assert_eq!(sent.amount, Idr::new(INVOICE_TOTAL));
    assert_eq!(sent.method.as_str(), "QRIS");
    assert!(sent.due_minutes.get() <= 60);
    assert_eq!(sent.settlement.len(), 1);
    assert_eq!(
        sent.settlement[0].value(),
        Idr::new(PARTNER_PART - QRIS_MDR)
    );
    assert!(
        sent.settlement[0]
            .bank_account_settlement_id()
            .starts_with("SBA-UJI-")
    );
    let reference = w.attempt_ref(&attempt).await;
    assert_eq!(sent.payment_ref.as_str(), reference);
    assert!(reference.starts_with("KP-"));

    // Kiriman ulang dengan kunci sama: instruksi sama (Request-Id sama ke DOKU), tanpa percobaan kedua.
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, key))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["b2b_payment_attempt_id"],
        json!(attempt)
    );
    assert_eq!(w.gateway.creates()[1].idempotency_key, key);
    // Kunci lain selama instruksi aktif: 3152. Kunci sama dengan isi lain: 3006.
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(va, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3152".into()), "{}", r.body);
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(va, key))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3006".into()), "{}", r.body);
    // Lanjutkan instruksi: tautan sama.
    let r = w.hr_post(&c, &resume_path(b.invoice), &json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes",
    );
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
    // Pembatalan pesanan selama instruksi aktif: 3152 (US-1920 AC10).
    let r = w
        .hr_post(
            &c,
            &format!("/v1/corporate/orders/{}/cancel", b.order),
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3152".into()), "{}", r.body);
    common::assert_gagal("POST", "/v1/corporate/orders/{corporate_order_id}/cancel");
    // Invoice pengganti oleh Keuangan selama instruksi aktif: 3152 tanpa efek (US-1909 AC8, TD-871); invoice tetap
    // Terbit, pesanan tetap Menunggu pembayaran, tanpa invoice kedua.
    let finance = w.admin_with(&["finance"]).await;
    let r = common::request_json(
        w.addr,
        "POST",
        &format!(
            "/backoffice/v1/corporate-invoices/{}/replacement",
            b.invoice
        ),
        &[&finance],
        &json!({"reason_code": "other"}),
    )
    .await;
    assert_eq!((r.status, rc(&r)), (409, "3152".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/replacement",
    );
    assert_eq!(
        w.statuses(&b).await,
        ("issued".to_string(), "awaiting_payment".to_string())
    );
    let invoices: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.b2b_invoice WHERE corporate_order_id = $1"#,
        b.order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(invoices, 1);

    // Notifikasi palsu (DOKU belum mencatat pembayaran): bukan Lunas.
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert!(matches!(out, ProcessOutcome::RetryLater(_)), "{out:?}");
    w.gateway.set_status(
        &reference,
        GatewayPaymentStatus::Paid,
        Some(INVOICE_TOTAL - 1),
    );
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert!(matches!(out, ProcessOutcome::Rejected(_)), "{out:?}");
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));

    // Cek status cocok: Lunas, pesanan Lunas menunggu jadwal.
    w.gateway
        .set_status(&reference, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    // Notifikasi ganda untuk dana yang sama (Request-Id lain): tanpa efek.
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::AlreadyApplied
        }
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 1));
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["payable"], json!(false));
    assert!(o["data"]["methods"].as_array().unwrap().is_empty());
    assert_eq!(o["data"]["attempt"]["status"], json!("captured"));
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);

    // Email Lunas ke HR aktif (satu job per HR).
    let jobs = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.job WHERE dedupe_key = $1"#,
        format!(
            "notification_corporate_email:corporate_invoice_paid:{}:{}",
            b.invoice, c.hr_account
        ),
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(jobs, 1);

    // Audit E-08/E-09 bertenant, tanpa rekening, URL, atau referensi DOKU.
    let ev = w.events_of(&attempt).await;
    assert_eq!(
        actions(&ev),
        [
            "b2b_payment_attempt_created",
            "b2b_payment_instruction_issued",
            "b2b_payment_attempt_captured"
        ]
    );
    let inv_ev = w.events_of(&b.invoice.hyphenated().to_string()).await;
    let ord_ev = w.events_of(&b.order.hyphenated().to_string()).await;
    assert!(actions(&inv_ev).contains(&"b2b_invoice_paid".to_string()));
    assert!(actions(&ord_ev).contains(&"corporate_order_paid".to_string()));
    let mut all = ev.clone();
    all.extend(
        inv_ev
            .into_iter()
            .filter(|e| e["action_name"] == json!("b2b_invoice_paid")),
    );
    all.extend(
        ord_ev
            .into_iter()
            .filter(|e| e["action_name"] == json!("corporate_order_paid")),
    );
    let client = c.client.to_string();
    audit_support::assert_corporate_events_clean(
        &all,
        &["e_08", "e_09"],
        Some(&client),
        &[TEST_ACCOUNT, &c.legal_name, &reference, "SBA-UJI-"],
    );
    let _ = tax;
}

// trace: US-1922 AC4 (nominal berbeda tidak mengubah status), ADR-036 butir 7
#[tokio::test]
async fn funds_with_a_different_amount_are_recorded_for_finance_without_settling() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let qris = method(&o, "QRIS").clone();
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;
    w.gateway
        .set_status(&reference, GatewayPaymentStatus::Paid, Some(1_000));
    let out = w.notify(&reference, 1_000).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 0));
    let assessment = sqlx::query_scalar!(
        "SELECT assessment FROM app.b2b_payment_receipt WHERE b2b_invoice_id = $1",
        b.invoice,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(assessment, "amount_mismatch");
    // Referensi yang tidak dikenal: ditolak tanpa efek.
    let out = w.notify("KP-270101-ZZZZZZ", 1_000).await;
    assert!(
        matches!(
            out,
            ProcessOutcome::Delivered {
                outcome: SinkOutcome::Refused(_),
                ..
            } | ProcessOutcome::RetryLater(_)
        ),
        "{out:?}"
    );
}

// trace: US-1921 AC8 (gagal-tertutup), ADR-036 butir 2 dan 4, US-1921 AC9 (biaya berubah)
#[tokio::test]
async fn payment_fails_closed_when_the_clinic_tax_or_fee_is_not_ready() {
    let w = world().await;
    let c = w.company().await;

    // Klinik tanpa rekening Aktif dan perjanjian: tanpa metode, pembuatan 3151.
    let b = w.invoice(&c, false).await;
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["payable"], json!(true));
    assert!(o["data"]["methods"].as_array().unwrap().is_empty(), "{o}");
    let fake = json!({"idempotency_key": new_id().to_string(), "method_code": "QRIS",
                      "payment_method_fee_id": new_id().to_string(), "fee_idr": 0});
    let r = w.hr_post(&c, &attempts_path(b.invoice), &fake).await;
    assert_eq!((r.status, rc(&r)), (409, "3151".into()), "{}", r.body);
    // Rekening Aktif tetapi perjanjian tidak berlaku: tetap tanpa metode.
    w.settlement_account(b.partner, c.hr_account).await;
    w.agreement(b.partner, false).await;
    let o = w.options(&c, b.invoice).await;
    assert!(o["data"]["methods"].as_array().unwrap().is_empty(), "{o}");
    assert_eq!(w.counts(b.invoice).await, (0, 0, 0));

    // Klinik siap, PPN biaya layanan belum diisi: hanya QRIS; VA 3150.
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let codes: Vec<&str> = o["data"]["methods"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["method_code"].as_str().unwrap())
        .collect();
    if !codes.contains(&w.fees.va_code.as_str()) {
        let va = json!({"idempotency_key": new_id().to_string(), "method_code": w.fees.va_code,
                        "payment_method_fee_id": new_id().to_string(), "fee_idr": VA_FEE});
        let r = w.hr_post(&c, &attempts_path(b.invoice), &va).await;
        assert_eq!((r.status, rc(&r)), (409, "3150".into()), "{}", r.body);
    }
    // Biaya berubah sejak ditampilkan: 3155 tanpa percobaan.
    let tax = w.payment_fee_tax().await;
    let o = w.options(&c, b.invoice).await;
    let va = method(&o, &w.fees.va_code).clone();
    w.fees.change_va_fee(VA_FEE + 500).await;
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&va, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3155".into()), "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (0, 0, 0));
    let _ = tax;

    // Isian tidak sah: 422.
    let r = w
        .hr_post(
            &c,
            &attempts_path(b.invoice),
            &json!({"idempotency_key": "x", "method_code": "QRIS",
                  "payment_method_fee_id": new_id().to_string(), "fee_idr": 0}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts",
    );
}

// trace: US-1927 AC1 (tarif baru dipakai percobaan baru; percobaan yang sudah dibuat tetap memakai biaya terkuncinya),
// ADR-015 butir 5 (nominal dikunci saat percobaan dibuat), ADR-036 butir 5
#[tokio::test]
async fn an_existing_attempt_keeps_its_locked_fee_after_the_rate_changes() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let tax = w.payment_fee_tax().await;
    let locked = INVOICE_TOTAL + VA_FEE;
    let new_fee = VA_FEE + 1_500;

    // HR memilih VA dengan tarif yang berlaku saat itu.
    let o = w.options(&c, b.invoice).await;
    let va = method(&o, &w.fees.va_code).clone();
    assert_eq!(
        (va["fee_idr"].clone(), va["amount_idr"].clone()),
        (json!(VA_FEE), json!(locked))
    );
    let key = new_id();
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&va, key))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["method_display_name"],
        json!("Virtual Account Uji")
    );
    let attempt = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;

    // Keuangan menetapkan tarif VA baru sesudah percobaan dibuat.
    w.fees.change_va_fee(new_fee).await;

    // Tarif baru ditawarkan untuk percobaan baru; percobaan yang ada tetap dengan biaya dan nominal terkuncinya.
    let o = w.options(&c, b.invoice).await;
    let offered = method(&o, &w.fees.va_code);
    assert_eq!(
        (offered["fee_idr"].clone(), offered["amount_idr"].clone()),
        (json!(new_fee), json!(INVOICE_TOTAL + new_fee))
    );
    assert_ne!(
        offered["payment_method_fee_id"],
        va["payment_method_fee_id"]
    );
    let a = &o["data"]["attempt"];
    assert_eq!(a["b2b_payment_attempt_id"], json!(attempt));
    assert_eq!(
        (a["fee_idr"].clone(), a["amount_idr"].clone()),
        (json!(VA_FEE), json!(locked))
    );

    // Kiriman ulang dengan kunci dan isian lama: jawaban ulang percobaan yang sama, bukan 3155 biaya berubah.
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&va, key))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["b2b_payment_attempt_id"],
        json!(attempt)
    );
    // Melanjutkan instruksi: DOKU tetap menerima nominal terkunci.
    let r = w.hr_post(&c, &resume_path(b.invoice), &json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let creates = w.gateway.creates();
    assert_eq!(creates.len(), 3);
    assert!(
        creates
            .iter()
            .all(|p| p.amount == Idr::new(locked) && p.idempotency_key == key),
        "{creates:?}"
    );
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));

    // Dana sebesar nominal terkunci melunasi invoice; biaya terkunci di baris percobaan tidak berubah.
    w.gateway
        .set_status(&reference, GatewayPaymentStatus::Paid, Some(locked));
    let out = w.notify(&reference, locked).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    let row: (i64, i64) =
        sqlx::query_as("SELECT fee_idr, amount_idr FROM app.b2b_payment_attempt WHERE id = $1")
            .bind(attempt.parse::<Uuid>().unwrap())
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(row, (VA_FEE, locked));
    let _ = tax;
}

// trace: US-1921 AC4 (invoice dibatalkan), ADR-028 (perusahaan lain 404), layanan tidak dipasang 3151
#[tokio::test]
async fn cancelled_or_foreign_invoices_cannot_be_paid() {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let qris = method(&o, "QRIS").clone();
    // Perusahaan lain: 404 untuk ketiga rute, tanpa efek.
    let r = w.hr_get(&other, &options_path(b.invoice)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    common::assert_gagal(
        "GET",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-options",
    );
    let r = w
        .hr_post(
            &other,
            &attempts_path(b.invoice),
            &pay_body(&qris, new_id()),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    let r = w.hr_post(&other, &resume_path(b.invoice), &json!({})).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-instruction-resumes",
    );
    assert!(w.gateway.creates().is_empty());
    // Tanpa instruksi aktif: lanjutkan = 3005.
    let r = w.hr_post(&c, &resume_path(b.invoice), &json!({})).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    // HR membatalkan pesanan: invoice Dibatalkan, tidak dapat dibayar.
    let r = w
        .hr_post(
            &c,
            &format!("/v1/corporate/orders/{}/cancel", b.order),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["payable"], json!(false));
    assert!(o["data"]["methods"].as_array().unwrap().is_empty());
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (0, 0, 0));

    // Layanan pembayaran tidak dipasang: tanpa metode, pembuatan 3151.
    let w2 = world_with(Payments::Off).await;
    let c2 = w2.company().await;
    let b2 = w2.invoice(&c2, true).await;
    let o = w2.options(&c2, b2.invoice).await;
    assert!(o["data"]["methods"].as_array().unwrap().is_empty());
    let r = w2
        .hr_post(&c2, &attempts_path(b2.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3151".into()), "{}", r.body);
}

// trace: ADR-015 butir 5 (percobaan dicatat sebelum DOKU), US-1921 AC6/AC7 (DOKU timeout lalu kiriman ulang)
#[tokio::test]
async fn gateway_timeouts_keep_the_attempt_and_a_retry_with_the_same_key_reuses_it() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let qris = method(&o, "QRIS").clone();
    let key = new_id();
    w.gateway.set_mode(Mode::Timeout);
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, key))
        .await;
    assert_eq!((r.status, rc(&r)), (504, "4001".into()), "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["attempt"]["status"], json!("created"));
    w.gateway.set_mode(Mode::Ok);
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, key))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
    let creates = w.gateway.creates();
    assert_eq!(creates.len(), 2);
    assert_eq!(creates[0].payment_ref, creates[1].payment_ref);

    // DOKU menolak (4xx): percobaan gagal, kunci baru boleh dicoba.
    let b = w.invoice(&c, true).await;
    w.gateway.set_mode(Mode::Rejected);
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (502, "4002".into()), "{}", r.body);
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["attempt"]["status"], json!("failed"));
    w.gateway.set_mode(Mode::Ok);
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (2, 0, 0));
}

// trace: ADR-036 butir 6 (satu instruksi aktif per invoice), US-1921 AC6 (konkurensi)
#[tokio::test]
async fn concurrent_payments_create_a_single_active_instruction() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let qris = method(&o, "QRIS").clone();
    let path = attempts_path(b.invoice);
    let (b1, b2) = (pay_body(&qris, new_id()), pay_body(&qris, new_id()));
    let (r1, r2) = tokio::join!(w.hr_post(&c, &path, &b1), w.hr_post(&c, &path, &b2));
    let mut statuses = [(r1.status, rc(&r1)), (r2.status, rc(&r2))];
    statuses.sort();
    assert_eq!(
        statuses[0],
        (200, "0000".into()),
        "{} | {}",
        r1.body,
        r2.body
    );
    assert!(
        matches!(statuses[1].1.as_str(), "3152" | "3005"),
        "{} | {}",
        r1.body,
        r2.body
    );
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
}

/// Isian bayar QRIS tanpa membaca pilihan (invoice yang tidak dapat dibayar tidak menawarkan metode).
async fn qris_body(w: &World, key: Uuid) -> Value {
    let fee = w.fees.qris_id().await;
    json!({
        "idempotency_key": key.hyphenated().to_string(),
        "method_code": "QRIS",
        "payment_method_fee_id": fee.hyphenated().to_string(),
        "fee_idr": 0,
    })
}

// trace: ADR-036 butir 11, KEPUTUSAN-1635 (kanal tunggal: transfer manual US-1910 dan payment gateway tidak pernah
// bersama atas satu invoice), US-1921 AC4, US-1922 AC4; review keamanan CR-057 P3 BLOKIR-1 (lunas dua kali)
#[tokio::test]
async fn manual_allocations_and_gateway_payments_never_settle_one_invoice_twice() {
    let w = world().await;
    let c = w.company().await;
    let (a, b) = (w.admin_account().await, w.admin_account().await);
    let entry = w.effective_entry(a, b, 10 * INVOICE_TOTAL).await;

    // 1. Alokasi manual menunggu persetujuan lebih dulu: HR tidak dapat membayar lewat gateway (aplikasi 3153 dan
    //    lapis database), tanpa percobaan.
    let b1 = w.invoice(&c, true).await;
    w.allocate_sql(&c, a, entry, b1.invoice, INVOICE_TOTAL)
        .await
        .unwrap();
    let o = w.options(&c, b1.invoice).await;
    assert_eq!(o["data"]["payable"], json!(false), "{o}");
    assert_eq!(o["data"]["methods"], json!([]), "{o}");
    let r = w
        .hr_post(
            &c,
            &attempts_path(b1.invoice),
            &qris_body(&w, new_id()).await,
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);
    assert_eq!(
        w.attempt_sql(&c, b1.invoice, 30).await,
        Err("ck_b2b_pay_attempt_no_allocations".into())
    );
    assert_eq!(w.counts(b1.invoice).await, (0, 0, 0));
    assert!(w.gateway.creates().is_empty());

    // 2. Gateway lebih dulu: selama instruksi aktif dan sesudah Lunas lewat tangkapan, alokasi manual ditolak; HR tidak
    //    dapat mengambil ulang tautan invoice Lunas.
    let b2 = w.invoice(&c, true).await;
    let o = w.options(&c, b2.invoice).await;
    let qris = method(&o, "QRIS").clone();
    let r = w
        .hr_post(&c, &attempts_path(b2.invoice), &pay_body(&qris, new_id()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        w.allocate_sql(&c, a, entry, b2.invoice, INVOICE_TOTAL)
            .await,
        Err("ck_b2b_pay_alloc_gateway_payment".into())
    );
    let reference = w.attempt_ref(&attempt).await;
    w.gateway
        .set_status(&reference, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b2).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(
        w.allocate_sql(&c, a, entry, b2.invoice, 1_000).await,
        Err("ck_b2b_pay_alloc_gateway_payment".into())
    );
    let r = w.hr_post(&c, &resume_path(b2.invoice), &json!({})).await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);
    assert_eq!(w.counts(b2.invoice).await, (1, 1, 1));

    // 3. Urutan terbalik: percobaan lama yang sudah lewat masa berlaku, lalu alokasi sebagian disetujui (Berlaku), lalu
    //    dana gateway penuh tiba terlambat: dicatat untuk Keuangan, tidak melunasi, invoice tetap Terbit.
    let b3 = w.invoice(&c, true).await;
    let late = w.attempt_sql(&c, b3.invoice, -1).await.unwrap();
    let partial = w
        .allocate_sql(&c, a, entry, b3.invoice, 500_000)
        .await
        .unwrap();
    w.approve_allocation_sql(partial, b).await.unwrap();
    w.gateway
        .set_status(&late, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let out = w.notify(&late, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(w.assessment_of(&late).await, "manual_transfer_present");
    assert_eq!(
        w.statuses(&b3).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b3.invoice).await, (1, 1, 0));

    // 4. Lapis database: penerimaan `capturable` yang dipaksa (melewati penilaian aplikasi) tetap tidak dapat menjadi
    //    tangkapan selama ada alokasi hidup.
    let b4 = w.invoice(&c, true).await;
    let forced = w.attempt_sql(&c, b4.invoice, -1).await.unwrap();
    w.allocate_sql(&c, a, entry, b4.invoice, INVOICE_TOTAL)
        .await
        .unwrap();
    assert_eq!(
        w.forced_capture_sql(&c, b4.invoice, &forced).await,
        Err("ck_b2b_pay_capture_no_allocations".into())
    );
    assert_eq!(
        w.statuses(&b4).await,
        ("issued".into(), "awaiting_payment".into())
    );
}

// trace: US-1921 AC6 (klik ganda serentak dengan kunci idempotensi sama = satu percobaan, jawaban sama, bukan 3152)
#[tokio::test]
async fn a_concurrent_double_click_with_the_same_key_is_a_replay() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let qris = method(&o, "QRIS").clone();
    let path = attempts_path(b.invoice);
    let body = pay_body(&qris, new_id());
    let (r1, r2) = tokio::join!(w.hr_post(&c, &path, &body), w.hr_post(&c, &path, &body));
    assert_eq!(
        (r1.status, r2.status),
        (200, 200),
        "{} | {}",
        r1.body,
        r2.body
    );
    let id = |r: &Resp| r.json()["data"]["attempt"]["b2b_payment_attempt_id"].clone();
    assert_eq!(id(&r1), id(&r2));
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
}

fn sim_path(reference: &str) -> String {
    format!("/v1/corporate/payment-simulations/{reference}")
}

fn sim_outcome_path(reference: &str) -> String {
    format!("/v1/corporate/payment-simulations/{reference}/outcomes")
}

impl World {
    /// Membayar QRIS lewat HR; mengembalikan (ID percobaan, referensi `KP-`, tautan halaman bayar).
    async fn pay_qris(&self, c: &Company, invoice: Uuid) -> (String, String, String) {
        let o = self.options(c, invoice).await;
        let qris = method(&o, "QRIS").clone();
        let r = self
            .hr_post(c, &attempts_path(invoice), &pay_body(&qris, new_id()))
            .await;
        assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
        let d = r.json()["data"].clone();
        let attempt = d["attempt"]["b2b_payment_attempt_id"]
            .as_str()
            .unwrap()
            .to_string();
        let reference = self.attempt_ref(&attempt).await;
        (
            attempt,
            reference,
            d["redirect_url"].as_str().unwrap().to_string(),
        )
    }

    async fn simulate(&self, c: &Company, reference: &str, outcome: &str) -> Resp {
        self.hr_post(
            c,
            &sim_outcome_path(reference),
            &json!({ "outcome": outcome }),
        )
        .await
    }

    /// Notifikasi simulasi tersimpan untuk referensi: (jenis kejadian, status transaksi DOKU tiruan).
    async fn sim_notifications(&self, reference: &str) -> Vec<(String, String)> {
        sqlx::query_as(
            "SELECT event_type, coalesce(payload_sanitized ->> 'transaction_status', '') \
             FROM app.payment_gateway_notification \
             WHERE gateway_payment_ref = $1 AND starts_with(gateway_event_id, 'doku:SIM-') \
             ORDER BY created_at, id",
        )
        .bind(reference)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn attempt_status(&self, attempt: &str) -> (String, String) {
        sqlx::query_as(
            "SELECT s.status, a.gateway_provider FROM app.b2b_payment_attempt a \
             JOIN app.b2b_payment_attempt_state s ON s.b2b_payment_attempt_id = a.id WHERE a.id = $1",
        )
        .bind(attempt.parse::<Uuid>().unwrap())
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

// trace: KEPUTUSAN-1773 (DOKU tiruan: halaman bayar SIMULASI, hasil berhasil lewat notifikasi bertanda tangan + cek
// status yang sama dengan DOKU asli), US-1921 AC2, US-1922 AC1, AC2; ADR-028 (referensi perusahaan lain 404)
#[tokio::test]
async fn simulated_doku_settles_the_invoice_through_the_signed_notification_path() {
    let w = world_sim().await;
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c, true).await;
    let (attempt, reference, url) = w.pay_qris(&c, b.invoice).await;
    assert_eq!(url, format!("{SIM_PAGE}/{reference}"));
    assert_eq!(
        w.attempt_status(&attempt).await,
        ("instruction_issued".into(), "doku_simulation".into())
    );

    // Halaman bayar tiruan: rincian milik perusahaan sendiri; perusahaan lain dan referensi asing 404.
    let r = w.hr_get(&c, &sim_path(&reference)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/payment-simulations/{gateway_order_ref}",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["gateway_order_ref"], json!(reference));
    assert_eq!(
        d["b2b_invoice_id"],
        json!(b.invoice.hyphenated().to_string())
    );
    assert_eq!(d["attempt"]["amount_idr"], json!(INVOICE_TOTAL));
    assert_eq!(d["attempt"]["status"], json!("instruction_issued"));
    assert_eq!(d["method_display_name"], json!("QRIS"));
    for path in [
        sim_path(&reference),
        sim_path("KP-270101-ZZZZZZ"),
        sim_path("bukan-ref"),
    ] {
        let r = w.hr_get(&other, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path}: {}",
            r.body
        );
    }
    common::assert_gagal(
        "GET",
        "/v1/corporate/payment-simulations/{gateway_order_ref}",
    );
    let r = w.simulate(&other, &reference, "paid").await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    // Isian tidak dikenal atau hasil tidak dikenal: 422, tanpa notifikasi.
    let r = w
        .hr_post(
            &c,
            &sim_outcome_path(&reference),
            &json!({"outcome": "paid", "amount_idr": 1}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w.simulate(&c, &reference, "lunas").await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes",
    );
    assert!(w.sim_notifications(&reference).await.is_empty());

    // Berhasil: notifikasi bertanda tangan tersimpan, cek status cocok, invoice Lunas.
    let r = w.simulate(&c, &reference, "paid").await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/payment-simulations/{gateway_order_ref}/outcomes",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["attempt"]["status"], json!("captured"));
    assert_eq!(
        w.sim_notifications(&reference).await,
        [("payment_succeeded".to_string(), "SUCCESS".to_string())]
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 1));
    // Hasil kedua: pembayaran tidak lagi menunggu (tanpa notifikasi baru).
    let r = w.simulate(&c, &reference, "failed").await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.sim_notifications(&reference).await.len(), 1);
    let ev = w.events_of(&attempt).await;
    assert_eq!(
        actions(&ev),
        [
            "b2b_payment_attempt_created",
            "b2b_payment_instruction_issued",
            "b2b_payment_attempt_captured"
        ]
    );
}

// trace: KEPUTUSAN-1773 (hasil gagal dan kedaluwarsa), US-1922 AC6 (notifikasi gagal menutup percobaan; HR dapat memilih
// metode lagi), US-1922 AC1 (gagal tidak pernah melunasi)
#[tokio::test]
async fn simulated_failure_or_expiry_closes_the_attempt_without_settling() {
    let w = world_sim().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;

    let (attempt, reference, _) = w.pay_qris(&c, b.invoice).await;
    let r = w.simulate(&c, &reference, "failed").await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["attempt"]["status"], json!("failed"));
    assert_eq!(
        w.sim_notifications(&reference).await,
        [("payment_failed".to_string(), "FAILED".to_string())]
    );
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT reason_code FROM app.b2b_payment_attempt_status_event \
         WHERE b2b_payment_attempt_id = $1 AND to_status = 'failed'",
    )
    .bind(attempt.parse::<Uuid>().unwrap())
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(reason.as_deref(), Some("gateway_failed"));
    assert!(
        actions(&w.events_of(&attempt).await).contains(&"b2b_payment_attempt_failed".to_string())
    );

    // HR memilih metode lagi: percobaan baru, lalu kedaluwarsa.
    let (attempt2, reference2, _) = w.pay_qris(&c, b.invoice).await;
    assert_ne!(reference2, reference);
    let r = w.simulate(&c, &reference2, "expired").await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["attempt"]["status"], json!("expired"));
    assert_eq!(
        w.attempt_status(&attempt2).await,
        ("expired".into(), "doku_simulation".into())
    );
    assert_eq!(
        w.sim_notifications(&reference2).await,
        [("unrecognized".to_string(), "EXPIRED".to_string())]
    );
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b.invoice).await, (2, 0, 0));
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["payable"], json!(true));
    assert_eq!(o["data"]["attempt"]["status"], json!("expired"));
}

// trace: TD-1741 (judul panel VA halaman bayar tiruan memakai nama metode yang dilihat HR, bukan nama turunan kode);
// TD-1821 (percobaan membawa nama metode terkunci sendiri: tetap benar walau daftar metode sekarang berganti nama)
// ADR-015 butir 5 (tarif terkunci pada percobaan: nama tampilan baru dari Keuangan tidak mengubah percobaan yang ada)
#[tokio::test]
async fn the_simulation_page_shows_the_method_name_the_hr_chose() {
    let w = world_sim().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let o = w.options(&c, b.invoice).await;
    let va = method(&o, &w.fees.va_code).clone();
    assert_eq!(va["display_name"], json!("Virtual Account Uji"));
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&va, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["method_display_name"],
        json!("Virtual Account Uji")
    );
    let attempt = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;

    // Keuangan menetapkan tarif VA baru dengan nama lain sesudah HR memilih metode.
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, \
             charged_to, effective_from) \
         VALUES ($1, 'corporate', $2, 'Virtual Account Uji Baru', 'fixed', $3, 'payer', now() - interval '1 second')",
    )
    .bind(new_id())
    .bind(&w.fees.va_code)
    .bind(VA_FEE)
    .execute(&w.fees.owner)
    .await
    .unwrap();

    // Daftar metode sekarang memakai nama baru, tetapi percobaan lama tetap memakai nama yang dipilih HR (TD-1821).
    let o = w.options(&c, b.invoice).await;
    assert_eq!(
        method(&o, &w.fees.va_code)["display_name"],
        json!("Virtual Account Uji Baru")
    );
    assert_eq!(
        o["data"]["attempt"]["method_display_name"],
        json!("Virtual Account Uji")
    );

    let r = w.hr_get(&c, &sim_path(&reference)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["method_display_name"], json!("Virtual Account Uji"));
    assert_eq!(
        d["attempt"]["method_display_name"],
        json!("Virtual Account Uji")
    );
    assert_eq!(d["attempt"]["method_code"], json!(w.fees.va_code));
    let r = w.simulate(&c, &reference, "paid").await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        r.json()["data"]["method_display_name"],
        json!("Virtual Account Uji")
    );
}

// trace: KEPUTUSAN-1773 (tanpa mode simulasi, halaman bayar tiruan tidak ada: 404 seperti rute tidak dikenal; percobaan
// DOKU sungguhan tidak dapat "dibayar" lewat simulasi)
#[tokio::test]
async fn simulation_routes_are_not_found_outside_simulation_mode() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let (attempt, reference, _) = w.pay_qris(&c, b.invoice).await;
    assert_eq!(
        w.attempt_status(&attempt).await,
        ("instruction_issued".into(), "doku".into())
    );
    let r = w.hr_get(&c, &sim_path(&reference)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    let r = w.simulate(&c, &reference, "paid").await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    assert!(w.sim_notifications(&reference).await.is_empty());
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    let off = world_with(Payments::Off).await;
    let c2 = off.company().await;
    let r = off.hr_get(&c2, &sim_path(&reference)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
}

// ----------------------------------------------------------------------------------- US-1924 rekonsiliasi harian

const RECON_PATH: &str = "/backoffice/v1/corporate-payment-reconciliations";

impl World {
    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan header bearer.
    async fn admin_with(&self, roles: &[&str]) -> String {
        let id = self.admin_account().await;
        for r in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(*r)
            .execute(&self.app)
            .await
            .unwrap();
        }
        let sub = format!("uji-keu-gw-{}", id.simple());
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
        )
    }

    async fn reconcile(&self, bearer: &str) -> Resp {
        common::request_json(self.addr, "POST", RECON_PATH, &[bearer], &json!({})).await
    }

    async fn receipt_source(&self, reference: &str) -> (String, bool) {
        sqlx::query_as(
            "SELECT r.confirmation_source, r.payment_gateway_notification_id IS NULL \
             FROM app.b2b_payment_receipt r \
             JOIN app.b2b_payment_attempt a ON a.id = r.b2b_payment_attempt_id WHERE a.gateway_order_ref = $1",
        )
        .bind(reference)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Nilai uang yang dikunci saat bayar dan tidak boleh berubah oleh rekonsiliasi (AC4): total invoice, nominal dan
    /// biaya percobaan, MDR QRIS, dan bagian klinik di instruksi split.
    async fn locked_money(&self, invoice: Uuid) -> (i64, i64, i64, i64, i64) {
        sqlx::query_as(
            "SELECT v.total_idr, a.amount_idr, a.fee_idr, a.qris_mdr_idr, \
                    (SELECT coalesce(sum(l.value_idr), 0)::int8 FROM app.b2b_fund_split_instruction_line l \
                      WHERE l.b2b_payment_attempt_id = a.id) \
             FROM app.b2b_invoice v JOIN app.b2b_payment_attempt a ON a.b2b_invoice_id = v.id WHERE v.id = $1",
        )
        .bind(invoice)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn attempt_id_of(&self, reference: &str) -> String {
        let id: Uuid = sqlx::query_scalar(
            "SELECT id FROM app.b2b_payment_attempt WHERE gateway_order_ref = $1",
        )
        .bind(reference)
        .fetch_one(&self.app)
        .await
        .unwrap();
        id.hyphenated().to_string()
    }
}

/// Item putaran untuk percobaan `attempt` dan jenis pemeriksaan `kind` (hanya baris milik test ini yang diperiksa;
/// putaran juga memeriksa percobaan test lain di database yang sama).
fn recon_item<'a>(detail: &'a Value, attempt: &str, kind: &str) -> Option<&'a Value> {
    detail["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["b2b_payment_attempt_id"] == json!(attempt) && i["check_kind"] == json!(kind))
}

// trace: US-1924 AC1 (cek status percobaan belum final, temuan untuk Keuangan), AC4 (selisih biaya hanya ditandai),
// ADR-036 butir 8, TD-2502 (nama metode dari tarif terkunci); negatif: bukan Keuangan 403 (termasuk Super Admin), tanpa
// login 401, putaran tidak ada 404, nama tarif yang berlaku sesudah HR memilih tidak dipakai
#[tokio::test]
async fn finance_runs_the_reconciliation_and_reads_the_findings() {
    let w = world().await;
    let c = w.company().await;
    // Percobaan aktif yang belum dibayar.
    let b1 = w.invoice(&c, true).await;
    let (pending, _, _) = w.pay_qris(&c, b1.invoice).await;
    // Percobaan yang gagal menurut penyedia.
    let b2 = w.invoice(&c, true).await;
    let failed_ref = w.attempt_sql(&c, b2.invoice, 60).await.unwrap();
    w.gateway
        .set_status(&failed_ref, GatewayPaymentStatus::Failed, None);
    let failed = w.attempt_id_of(&failed_ref).await;
    // Tangkapan hari ini dengan biaya aktual DOKU berbeda dari MDR terkunci.
    let b3 = w.invoice(&c, true).await;
    let (captured, cap_ref, _) = w.pay_qris(&c, b3.invoice).await;
    w.gateway
        .set_status(&cap_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let out = w.notify(&cap_ref, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    w.fee_report.set(&cap_ref, QRIS_MDR + 440);
    let money_before = w.locked_money(b3.invoice).await;
    // TD-2502: percobaan VA yang belum dibayar; sesudah HR memilih, tarif VA baru dengan nama tampilan lain berlaku.
    // Nama metode di laporan = nama tarif terkunci percobaan (yang dilihat HR), bukan nama tarif yang berlaku sekarang.
    let b4 = w.invoice(&c, true).await;
    let o = w.options(&c, b4.invoice).await;
    let va = method(&o, &w.fees.va_code).clone();
    let r = w
        .hr_post(&c, &attempts_path(b4.invoice), &pay_body(&va, new_id()))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    let va_attempt = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, \
             charged_to, effective_from) \
         VALUES ($1, 'corporate', $2, 'Virtual Account Baru Uji', 'fixed', $3, 'payer', now() - interval '1 second')",
    )
    .bind(new_id())
    .bind(&w.fees.va_code)
    .bind(VA_FEE + 1_000)
    .execute(&w.fees.owner)
    .await
    .unwrap();

    // Negatif: tanpa login 401; bukan Keuangan 403 (Super Admin, Layanan Pelanggan, tanpa sub-peran).
    let r = common::request_json(w.addr, "POST", RECON_PATH, &[], &json!({})).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let roles: [&[&str]; 3] = [&["super_admin"], &["customer_service"], &[]];
    for role in roles {
        let other = w.admin_with(role).await;
        let r = w.reconcile(&other).await;
        assert_eq!(r.status, 403, "{role:?} {}", r.body);
        let r = common::request(w.addr, "GET", RECON_PATH, &[&other]).await;
        assert_eq!(r.status, 403, "{role:?} {}", r.body);
        let path = format!("{RECON_PATH}/{}", new_id());
        let r = common::request(w.addr, "GET", &path, &[&other]).await;
        assert_eq!(r.status, 403, "{role:?} {}", r.body);
    }

    let finance = w.admin_with(&["finance"]).await;
    let r = w.reconcile(&finance).await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/corporate-payment-reconciliations");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    let run_id = d["run"]["reconciliation_run_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(d["run"]["trigger_kind"], json!("manual"));
    assert_eq!(d["run"]["gateway_provider"], json!("doku"));
    assert_eq!(d["run"]["journal_matching_available"], json!(false));
    assert_eq!(d["run"]["split_report_available"], json!(false));
    assert!(d["run"]["warning_count"].as_i64().unwrap() >= 1, "{d}");

    let i = recon_item(&d, &pending, "status_check").unwrap();
    assert_eq!(
        (
            &i["finding"],
            &i["severity"],
            &i["gateway_status"],
            &i["attempt_status"]
        ),
        (
            &json!("gateway_pending"),
            &json!("info"),
            &json!("pending"),
            &json!("instruction_issued")
        )
    );
    assert_eq!(i["invoice_number"].as_str().unwrap().len(), 16);
    assert_eq!(i["company_legal_name"], json!(c.legal_name));
    assert_eq!(
        (&i["method_code"], &i["method_name"]),
        (&json!("QRIS"), &json!("QRIS"))
    );
    let i = recon_item(&d, &va_attempt, "status_check").unwrap();
    assert_eq!(
        (&i["method_code"], &i["method_name"]),
        (&json!(w.fees.va_code), &json!("Virtual Account Uji"))
    );
    let i = recon_item(&d, &failed, "status_check").unwrap();
    assert_eq!(
        (&i["finding"], &i["severity"], &i["gateway_status"]),
        (&json!("gateway_not_paid"), &json!("info"), &json!("failed"))
    );
    // Percobaan yang sudah lunas tidak dicek status lagi; tangkapannya dibandingkan biayanya.
    assert!(recon_item(&d, &captured, "status_check").is_none());
    let i = recon_item(&d, &captured, "capture").unwrap();
    assert_eq!(
        (&i["finding"], &i["severity"]),
        (&json!("fee_difference"), &json!("warning"))
    );
    assert_eq!(
        (
            &i["locked_fee_idr"],
            &i["actual_fee_idr"],
            &i["fee_difference_idr"]
        ),
        (&json!(QRIS_MDR), &json!(QRIS_MDR + 440), &json!(440))
    );
    assert!(i["gateway_status"].is_null());
    // AC4: tagihan HR, biaya, MDR, dan bagian klinik tidak berubah; status tetap Lunas.
    assert_eq!(w.locked_money(b3.invoice).await, money_before);
    assert_eq!(
        w.statuses(&b3).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(
        w.statuses(&b1).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b1.invoice).await, (1, 0, 0));
    assert_eq!(w.counts(b2.invoice).await, (1, 0, 0));

    // Daftar dan detail.
    let r = common::request(w.addr, "GET", RECON_PATH, &[&finance]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/corporate-payment-reconciliations");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert!(
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["reconciliation_run_id"] == json!(run_id))
    );
    let path = format!("{RECON_PATH}/{run_id}");
    let r = common::request(w.addr, "GET", &path, &[&finance]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-payment-reconciliations/{reconciliation_run_id}",
    );
    assert_eq!(r.json()["data"]["run"], d["run"]);
    // Detail yang dibaca ulang memuat nama metode yang sama (TD-2502).
    let detail = r.json()["data"].clone();
    let i = recon_item(&detail, &va_attempt, "status_check").unwrap();
    assert_eq!(i["method_name"], json!("Virtual Account Uji"));
    assert_eq!(
        recon_item(&detail, &captured, "capture").unwrap()["method_name"],
        json!("QRIS")
    );
    for missing in [new_id().to_string(), "bukan-uuid".to_string()] {
        let path = format!("{RECON_PATH}/{missing}");
        let r = common::request(w.addr, "GET", &path, &[&finance]).await;
        assert_eq!(r.status, 404, "{}", r.body);
    }

    // Audit E-08 oleh Keuangan, tanpa referensi DOKU, nama perusahaan, atau nominal.
    let ev = w.events_of(&run_id).await;
    assert_eq!(actions(&ev), ["b2b_payment_reconciliation_recorded"]);
    audit_support::assert_event_complete(&ev[0], "e_08");
    assert_eq!(ev[0]["actor_type"], json!("account"), "{}", ev[0]);
    let text = ev[0].to_string();
    for banned in [cap_ref.as_str(), failed_ref.as_str(), c.legal_name.as_str()] {
        assert!(!text.contains(banned), "{banned}: {text}");
    }
}

// trace: US-1924 AC2 (dana tanpa notifikasi diproses idempoten seperti US-1922, tanpa pelunasan ganda), US-1922 AC4
// (nominal berbeda tidak mengubah status), ADR-036 butir 8 (peringatan tinggi)
#[tokio::test]
async fn funds_found_by_the_status_check_settle_once_and_a_late_notification_is_a_no_op() {
    let w = world().await;
    let c = w.company().await;
    let finance = w.admin_with(&["finance"]).await;
    // Dana masuk di DOKU, notifikasi tidak pernah tiba.
    let b = w.invoice(&c, true).await;
    let (attempt, reference, _) = w.pay_qris(&c, b.invoice).await;
    w.gateway
        .set_status(&reference, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    // Dana dengan nominal berbeda.
    let b2 = w.invoice(&c, true).await;
    let (attempt2, reference2, _) = w.pay_qris(&c, b2.invoice).await;
    w.gateway
        .set_status(&reference2, GatewayPaymentStatus::Paid, Some(1_000));
    // Dana dikembalikan.
    let b3 = w.invoice(&c, true).await;
    let refunded_ref = w.attempt_sql(&c, b3.invoice, 60).await.unwrap();
    w.gateway
        .set_status(&refunded_ref, GatewayPaymentStatus::Refunded, None);
    let refunded = w.attempt_id_of(&refunded_ref).await;

    let r = w.reconcile(&finance).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let d = r.json()["data"].clone();
    assert!(d["run"]["high_count"].as_i64().unwrap() >= 3, "{d}");
    let i = recon_item(&d, &attempt, "status_check").unwrap();
    assert_eq!(
        (
            &i["finding"],
            &i["severity"],
            &i["gateway_status"],
            &i["gateway_amount_idr"]
        ),
        (
            &json!("settled_without_notification"),
            &json!("high"),
            &json!("paid"),
            &json!(INVOICE_TOTAL)
        )
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 1));
    assert_eq!(
        w.receipt_source(&reference).await,
        ("status_check".into(), true)
    );
    let i = recon_item(&d, &attempt2, "status_check").unwrap();
    assert_eq!(
        (&i["finding"], &i["severity"], &i["gateway_amount_idr"]),
        (
            &json!("receipt_without_notification"),
            &json!("high"),
            &json!(1_000)
        )
    );
    assert_eq!(
        w.statuses(&b2).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b2.invoice).await, (1, 1, 0));
    assert_eq!(w.assessment_of(&reference2).await, "amount_mismatch");
    let i = recon_item(&d, &refunded, "status_check").unwrap();
    assert_eq!(
        (&i["finding"], &i["severity"], &i["gateway_status"]),
        (
            &json!("gateway_refunded"),
            &json!("high"),
            &json!("refunded")
        )
    );
    assert_eq!(w.counts(b3.invoice).await, (1, 0, 0));

    // Notifikasi yang tiba terlambat untuk dana yang sama: tanpa efek (tanpa pelunasan ganda).
    let out = w.notify(&reference, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::AlreadyApplied
        }
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 1));

    // Putaran berikutnya: percobaan berpenerimaan tidak dicek ulang; tangkapan tanpa laporan biaya = belum tersedia.
    let r = w.reconcile(&finance).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let d = r.json()["data"].clone();
    assert!(recon_item(&d, &attempt, "status_check").is_none());
    assert!(recon_item(&d, &attempt2, "status_check").is_none());
    let i = recon_item(&d, &attempt, "capture").unwrap();
    assert_eq!(
        (
            &i["finding"],
            &i["severity"],
            &i["actual_fee_idr"],
            &i["fee_difference_idr"]
        ),
        (
            &json!("fee_unavailable"),
            &json!("info"),
            &Value::Null,
            &Value::Null
        )
    );
    assert_eq!(w.counts(b.invoice).await, (1, 1, 1));

    // Audit pelunasan lewat rekonsiliasi: bertenant, sumber konfirmasi tercatat, tanpa referensi DOKU.
    let ev = w.events_of(&attempt).await;
    assert!(actions(&ev).contains(&"b2b_payment_attempt_captured".to_string()));
    assert!(ev.iter().any(|e| e.to_string().contains("status_check")));
    let client = c.client.to_string();
    audit_support::assert_corporate_events_clean(
        &ev,
        &["e_08", "e_09"],
        Some(&client),
        &[TEST_ACCOUNT, &c.legal_name, &reference, "SBA-UJI-"],
    );
}

// trace: US-1924 AC1 (job harian satu kali per tanggal bisnis = kemarin WIB, aktor sistem; putaran bersamaan tidak
// menggandakan)
#[tokio::test]
async fn scheduled_run_is_recorded_once_per_business_date() {
    let w = world().await;
    // Tanggal acak jauh di depan supaya tanggal bisnis tidak dipakai test lain di database yang sama.
    let mut b = [0u8; 2];
    crypto::fill_random(&mut b).unwrap();
    let day = i64::from(u16::from_le_bytes(b) % 20_000);
    let at = time::macros::datetime!(2040-01-01 03:00 UTC) + time::Duration::days(day);
    let clock = Arc::new(FixedClock::new(at));
    let payments = CorporatePayments::new(
        w.app.clone(),
        Arc::clone(&clock) as Arc<dyn foundation::Clock>,
        Arc::clone(&w.gateway) as Arc<dyn PaymentGateway>,
        60,
    )
    .unwrap();
    let s = scheduled_reconciliation(&w.app, clock.as_ref(), &payments)
        .await
        .unwrap()
        .expect("putaran pertama tercatat");
    // 03.00 UTC = 10.00 WIB; tanggal bisnis = kemarin WIB.
    let today_wib = at
        .to_offset(time::UtcOffset::from_hms(7, 0, 0).unwrap())
        .date();
    assert_eq!(s.business_date, today_wib.previous_day().unwrap());
    assert_eq!(
        scheduled_reconciliation(&w.app, clock.as_ref(), &payments)
            .await
            .unwrap(),
        None
    );
    // Dua putaran bersamaan untuk hari berikutnya: tepat satu tercatat (UQ parsial per tanggal bisnis).
    clock.set(at + time::Duration::days(1));
    let (x, y) = tokio::join!(
        scheduled_reconciliation(&w.app, clock.as_ref(), &payments),
        scheduled_reconciliation(&w.app, clock.as_ref(), &payments)
    );
    let recorded = [x.unwrap(), y.unwrap()];
    assert_eq!(recorded.iter().filter(|r| r.is_some()).count(), 1);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.b2b_payment_reconciliation_run \
         WHERE trigger_kind = 'scheduled' AND business_date = ANY($1)",
    )
    .bind(vec![s.business_date, today_wib])
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 2);
    let ev = w.events_of(&s.id.hyphenated().to_string()).await;
    assert_eq!(actions(&ev), ["b2b_payment_reconciliation_recorded"]);
    audit_support::assert_event_complete(&ev[0], "e_08");
    assert_eq!(ev[0]["actor_type"], json!("system"), "{}", ev[0]);
}

// trace: US-1924 (gagal-tertutup): tanpa pembayaran gateway terpasang, Jalankan sekarang = 409 3151 tanpa efek
#[tokio::test]
async fn manual_reconciliation_fails_closed_without_gateway_payments() {
    let w = world_with(Payments::Off).await;
    let finance = w.admin_with(&["finance"]).await;
    let r = w.reconcile(&finance).await;
    assert_eq!((r.status, rc(&r)), (409, "3151".into()), "{}", r.body);
    common::assert_gagal("POST", "/backoffice/v1/corporate-payment-reconciliations");
}

fn switch_body(m: &Value, key: Uuid, replaces: &str) -> Value {
    let mut b = pay_body(m, key);
    b["replaces_b2b_payment_attempt_id"] = json!(replaces);
    b
}

impl World {
    /// Percobaan pemilik tangkapan invoice `invoice`.
    async fn captured_attempt(&self, invoice: Uuid) -> String {
        let id: Uuid = sqlx::query_scalar(
            "SELECT b2b_payment_attempt_id FROM app.b2b_payment_capture WHERE b2b_invoice_id = $1",
        )
        .bind(invoice)
        .fetch_one(&self.app)
        .await
        .unwrap();
        id.hyphenated().to_string()
    }

    /// Job email "invoice Lunas" untuk HR perusahaan `c` (satu per HR per invoice).
    async fn paid_email_jobs(&self, b: &Billed, c: &Company) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.job WHERE dedupe_key = $1")
            .bind(format!(
                "notification_corporate_email:corporate_invoice_paid:{}:{}",
                b.invoice, c.hr_account
            ))
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Event Lunas invoice (E-08) dan pesanan (E-09) untuk `b`, masing-masing tepat satu.
    async fn paid_events(&self, b: &Billed) -> Vec<Value> {
        let mut out: Vec<Value> = self
            .events_of(&b.invoice.hyphenated().to_string())
            .await
            .into_iter()
            .filter(|e| e["action_name"] == json!("b2b_invoice_paid"))
            .collect();
        assert_eq!(out.len(), 1, "{out:?}");
        let ord: Vec<Value> = self
            .events_of(&b.order.hyphenated().to_string())
            .await
            .into_iter()
            .filter(|e| e["action_name"] == json!("corporate_order_paid"))
            .collect();
        assert_eq!(ord.len(), 1, "{ord:?}");
        out.extend(ord);
        out
    }

    /// Ganti metode ke QRIS lewat HR; mengembalikan (ID percobaan baru, referensi `KP-`-nya).
    async fn switch_to_qris(&self, c: &Company, invoice: Uuid, old: &str) -> (String, String) {
        let o = self.options(c, invoice).await;
        let qris = method(&o, "QRIS").clone();
        let r = self
            .hr_post(
                c,
                &attempts_path(invoice),
                &switch_body(&qris, new_id(), old),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
        let new = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
            .as_str()
            .unwrap()
            .to_string();
        let reference = self.attempt_ref(&new).await;
        (new, reference)
    }

    /// Notifikasi sampai tercatat (konflik kunci baris = coba lagi, seperti job notifikasi).
    async fn notify_until_done(&self, reference: &str, amount: i64) -> SinkOutcome {
        for _ in 0..20 {
            match self.notify(reference, amount).await {
                ProcessOutcome::Delivered { outcome, .. } => return outcome,
                ProcessOutcome::RetryLater(_) => {
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                other => panic!("{other:?}"),
            }
        }
        panic!("notifikasi tidak tercatat");
    }

    /// Status, alasan, jenis pelaku, dan akun pelaku perubahan status terakhir percobaan `attempt`.
    async fn last_attempt_event(
        &self,
        attempt: &str,
    ) -> (String, Option<String>, String, Option<Uuid>) {
        sqlx::query_as(
            "SELECT to_status, reason_code, actor_type, actor_account_id \
             FROM app.b2b_payment_attempt_status_event WHERE b2b_payment_attempt_id = $1 \
             ORDER BY version DESC LIMIT 1",
        )
        .bind(attempt.parse::<Uuid>().unwrap())
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

// trace: owner 2026-12-18 "selama belum dibayar bisa melakukan ubah metode pembayaran" (menggantikan larangan US-1921
// AC6; pola US-802 AC4 pasien); ADR-036 butir 6 dan 7; ADR-009 (audit), ADR-028 (perusahaan lain 404). Negatif: rujukan
// percobaan yang salah 3152, rujukan bukan UUID 422, perusahaan lain 404, kunci lama sesudah ganti 3005, invoice Lunas
// tidak dapat ganti metode 3153. Owner 2026-12-18 jawaban B (TD-756(d)): dana ke instruksi lama melunasi seperti
// tangkapan biasa dan menutup instruksi baru; dana ke instruksi baru sesudahnya = dana kedua untuk Keuangan.
#[tokio::test]
async fn hr_switches_the_payment_method_and_funds_to_the_old_instruction_settle_the_invoice() {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c, true).await;
    let tax = w.payment_fee_tax().await;
    let o = w.options(&c, b.invoice).await;
    let va = method(&o, &w.fees.va_code).clone();
    let qris = method(&o, "QRIS").clone();
    let old_key = new_id();
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, old_key))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    let old = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let old_ref = w.attempt_ref(&old).await;
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["attempt"]["status"], json!("instruction_issued"));
    let creates_before = w.gateway.creates().len();

    // Perusahaan lain dengan rujukan percobaan yang benar: 404 tanpa efek.
    let r = w
        .hr_post(
            &other,
            &attempts_path(b.invoice),
            &switch_body(&va, new_id(), &old),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    // Rujukan percobaan yang bukan percobaan aktif (tab lain sudah mengganti): 3152 tanpa efek.
    let r = w
        .hr_post(
            &c,
            &attempts_path(b.invoice),
            &switch_body(&va, new_id(), &new_id().hyphenated().to_string()),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3152".into()), "{}", r.body);
    // Rujukan bukan UUID: 422.
    let r = w
        .hr_post(
            &c,
            &attempts_path(b.invoice),
            &switch_body(&va, new_id(), "bukan-uuid"),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (1, 0, 0));
    assert_eq!(w.gateway.creates().len(), creates_before);
    assert_eq!(w.last_attempt_event(&old).await.0, "instruction_issued");

    // Ganti ke VA: instruksi lama dibatalkan oleh HR dan instruksi baru terbit di satu transaksi.
    let key = new_id();
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &switch_body(&va, key, &old))
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/invoices/{b2b_invoice_id}/payment-attempts",
    );
    let d = r.json()["data"].clone();
    let new = d["attempt"]["b2b_payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(new, old);
    assert_eq!(d["attempt"]["status"], json!("instruction_issued"));
    assert_eq!(d["attempt"]["method_code"], json!(w.fees.va_code));
    assert_eq!(d["attempt"]["amount_idr"], json!(INVOICE_TOTAL + VA_FEE));
    let new_ref = w.attempt_ref(&new).await;
    assert_ne!(new_ref, old_ref);
    assert_eq!(
        w.last_attempt_event(&old).await,
        (
            "cancelled".into(),
            Some("method_switched".into()),
            "corporate_admin".into(),
            Some(c.hr_account)
        )
    );
    assert_eq!(w.counts(b.invoice).await, (2, 0, 0));
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["attempt"]["b2b_payment_attempt_id"], json!(new));
    assert_eq!(o["data"]["payable"], json!(true));

    // Kiriman ulang dengan kunci sama: instruksi baru yang sama (Request-Id sama ke DOKU), tanpa percobaan ketiga.
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &switch_body(&va, key, &old))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["b2b_payment_attempt_id"],
        json!(new)
    );
    assert_eq!(w.gateway.creates().last().unwrap().idempotency_key, key);
    // Kunci percobaan lama: instruksi yang dibatalkan tidak diterbitkan ulang (3005).
    let r = w
        .hr_post(&c, &attempts_path(b.invoice), &pay_body(&qris, old_key))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    // Lanjutkan pembayaran: instruksi baru.
    let r = w.hr_post(&c, &resume_path(b.invoice), &json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["attempt"]["b2b_payment_attempt_id"],
        json!(new)
    );
    assert_eq!(w.counts(b.invoice).await, (2, 0, 0));

    // Dana tetap dibayarkan ke instruksi lama (DOKU Checkout tidak dapat membatalkannya) selagi invoice belum dibayar:
    // melunasi lewat jalur tangkapan yang sama (percobaan lama `captured`, invoice Lunas, pesanan Lunas menunggu jadwal,
    // email Lunas), dan instruksi baru ditutup sistem `invoice_paid`.
    w.gateway
        .set_status(&old_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let out = w.notify(&old_ref, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.counts(b.invoice).await, (2, 1, 1));
    assert_eq!(w.assessment_of(&old_ref).await, "capturable");
    assert_eq!(w.captured_attempt(b.invoice).await, old);
    assert_eq!(
        w.last_attempt_event(&old).await,
        ("captured".into(), None, "system".into(), None)
    );
    assert_eq!(
        w.last_attempt_event(&new).await,
        (
            "cancelled".into(),
            Some("invoice_paid".into()),
            "system".into(),
            None
        )
    );
    assert_eq!(w.paid_email_jobs(&b, &c).await, 1);
    // Detail tagihan menampilkan percobaan yang melunasi, bukan instruksi baru yang ditutup.
    let o = w.options(&c, b.invoice).await;
    assert_eq!(o["data"]["payable"], json!(false));
    assert_eq!(o["data"]["attempt"]["b2b_payment_attempt_id"], json!(old));
    assert_eq!(o["data"]["attempt"]["status"], json!("captured"));
    // Notifikasi ulang untuk dana yang sama: tanpa efek.
    let out = w.notify(&old_ref, INVOICE_TOTAL).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::AlreadyApplied
        }
    );
    assert_eq!(w.counts(b.invoice).await, (2, 1, 1));
    // Lanjutkan instruksi baru sesudah Lunas: 3153.
    let r = w.hr_post(&c, &resume_path(b.invoice), &json!({})).await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);

    // HR tetap membayar instruksi baru juga: dana kedua untuk invoice Lunas, antrean Keuangan tanpa ubah status.
    w.gateway.set_status(
        &new_ref,
        GatewayPaymentStatus::Paid,
        Some(INVOICE_TOTAL + VA_FEE),
    );
    let out = w.notify(&new_ref, INVOICE_TOTAL + VA_FEE).await;
    assert_eq!(
        out,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.counts(b.invoice).await, (2, 2, 1));
    assert_eq!(w.assessment_of(&new_ref).await, "duplicate_after_capture");
    assert_eq!(w.last_attempt_event(&new).await.0, "cancelled");
    assert_eq!(w.captured_attempt(b.invoice).await, old);
    assert_eq!(w.paid_email_jobs(&b, &c).await, 1);

    // Invoice Lunas: ganti metode ditolak 3153 tanpa efek.
    let r = w
        .hr_post(
            &c,
            &attempts_path(b.invoice),
            &switch_body(&qris, new_id(), &new),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3153".into()), "{}", r.body);
    assert_eq!(w.counts(b.invoice).await, (2, 2, 1));

    // Audit E-08/E-09 bertenant: pembatalan oleh HR beserta alasannya, tangkapan lewat instruksi lama, penutupan
    // instruksi baru oleh sistem, Lunas invoice dan pesanan; tanpa referensi DOKU dan rekening.
    let ev = w.events_of(&old).await;
    assert_eq!(
        actions(&ev),
        [
            "b2b_payment_attempt_created",
            "b2b_payment_instruction_issued",
            "b2b_payment_attempt_cancelled",
            "b2b_payment_attempt_captured"
        ]
    );
    assert_eq!(ev[2]["actor_type"], json!("account"), "{}", ev[2]);
    assert!(ev[2].to_string().contains("method_switched"), "{}", ev[2]);
    let new_ev = w.events_of(&new).await;
    assert_eq!(
        actions(&new_ev),
        [
            "b2b_payment_attempt_created",
            "b2b_payment_instruction_issued",
            "b2b_payment_attempt_cancelled",
            "b2b_payment_receipt_recorded"
        ]
    );
    assert_eq!(new_ev[2]["actor_type"], json!("system"), "{}", new_ev[2]);
    assert!(
        new_ev[2].to_string().contains("invoice_paid"),
        "{}",
        new_ev[2]
    );
    assert!(
        new_ev[3].to_string().contains("duplicate_after_capture"),
        "{}",
        new_ev[3]
    );
    let mut all = ev.clone();
    all.extend(new_ev);
    all.extend(w.paid_events(&b).await);
    let client = c.client.to_string();
    audit_support::assert_corporate_events_clean(
        &all,
        &["e_08", "e_09"],
        Some(&client),
        &[TEST_ACCOUNT, &c.legal_name, &old_ref, &new_ref, "SBA-UJI-"],
    );
    let _ = tax;
}

// trace: owner 2026-12-18 jawaban B (TD-756(d)), US-1924 AC1/AC2: instruksi lama yang dibayar tanpa notifikasi ditemukan
// rekonsiliasi dan melunasi invoice yang belum dibayar lewat penerima kanal yang sama (instruksi baru ditutup); putaran
// berikutnya menemukan dana kedua ke instruksi baru sebagai penerimaan untuk Keuangan tanpa pelunasan ganda
#[tokio::test]
async fn reconciliation_settles_with_funds_paid_to_a_switched_instruction() {
    let w = world().await;
    let c = w.company().await;
    let finance = w.admin_with(&["finance"]).await;
    let b = w.invoice(&c, true).await;
    let (old, old_ref, _) = w.pay_qris(&c, b.invoice).await;
    let (new, new_ref) = w.switch_to_qris(&c, b.invoice, &old).await;
    w.gateway
        .set_status(&old_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));

    let r = w.reconcile(&finance).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let d = r.json()["data"].clone();
    let i = recon_item(&d, &old, "status_check").unwrap();
    assert_eq!(
        (&i["attempt_status"], &i["finding"], &i["gateway_status"]),
        (
            &json!("cancelled"),
            &json!("settled_without_notification"),
            &json!("paid")
        ),
        "{i}"
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.counts(b.invoice).await, (2, 1, 1));
    assert_eq!(w.assessment_of(&old_ref).await, "capturable");
    assert_eq!(w.captured_attempt(b.invoice).await, old);
    assert_eq!(
        w.receipt_source(&old_ref).await,
        ("status_check".into(), true)
    );
    assert_eq!(
        w.last_attempt_event(&new).await,
        (
            "cancelled".into(),
            Some("invoice_paid".into()),
            "system".into(),
            None
        )
    );
    assert_eq!(w.paid_email_jobs(&b, &c).await, 1);

    // Instruksi baru yang ditutup tetap dicek; dananya dana kedua untuk Keuangan.
    w.gateway
        .set_status(&new_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    let r = w.reconcile(&finance).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let d = r.json()["data"].clone();
    let i = recon_item(&d, &new, "status_check").unwrap();
    assert_eq!(
        (&i["attempt_status"], &i["finding"]),
        (&json!("cancelled"), &json!("receipt_without_notification")),
        "{i}"
    );
    assert_eq!(w.counts(b.invoice).await, (2, 2, 1));
    assert_eq!(w.assessment_of(&new_ref).await, "duplicate_after_capture");
    assert_eq!(w.captured_attempt(b.invoice).await, old);
}

// trace: owner 2026-12-18 jawaban B (TD-756(d)), ADR-036 butir 7 (satu tangkapan per invoice), ADR-028 (isolasi
// perusahaan): kedua instruksi dibayar dan notifikasinya diproses bersamaan = tepat satu yang melunasi, yang lain dana
// kedua untuk Keuangan; invoice perusahaan lain dengan instruksi aktif tidak tersentuh
#[tokio::test]
async fn concurrent_notifications_for_the_old_and_new_instruction_settle_exactly_once() {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let ob = w.invoice(&other, true).await;
    let (other_attempt, _, _) = w.pay_qris(&other, ob.invoice).await;
    for _ in 0..3 {
        let b = w.invoice(&c, true).await;
        let (old, old_ref, _) = w.pay_qris(&c, b.invoice).await;
        let (new, new_ref) = w.switch_to_qris(&c, b.invoice, &old).await;
        w.gateway
            .set_status(&old_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
        w.gateway
            .set_status(&new_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
        let (a, n) = tokio::join!(
            w.notify_until_done(&old_ref, INVOICE_TOTAL),
            w.notify_until_done(&new_ref, INVOICE_TOTAL)
        );
        assert_eq!((a, n), (SinkOutcome::Applied, SinkOutcome::Applied));
        assert_eq!(
            w.statuses(&b).await,
            ("paid".into(), "paid_awaiting_schedule".into())
        );
        assert_eq!(w.counts(b.invoice).await, (2, 2, 1));
        let winner = w.captured_attempt(b.invoice).await;
        let (win_ref, lose, lose_ref) = if winner == old {
            (&old_ref, &new, &new_ref)
        } else {
            assert_eq!(winner, new);
            (&new_ref, &old, &old_ref)
        };
        assert_eq!(w.assessment_of(win_ref).await, "capturable");
        assert_eq!(w.assessment_of(lose_ref).await, "duplicate_after_capture");
        assert_eq!(w.last_attempt_event(&winner).await.0, "captured");
        assert_eq!(w.last_attempt_event(lose).await.0, "cancelled");
        assert_eq!(w.paid_email_jobs(&b, &c).await, 1);
        assert_eq!(w.paid_events(&b).await.len(), 2);
        // Ulangan setelahnya: tanpa efek.
        assert_eq!(
            w.notify_until_done(&old_ref, INVOICE_TOTAL).await,
            SinkOutcome::AlreadyApplied
        );
        assert_eq!(w.counts(b.invoice).await, (2, 2, 1));
    }
    assert_eq!(
        w.statuses(&ob).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(
        w.last_attempt_event(&other_attempt).await.0,
        "instruction_issued"
    );
    assert_eq!(w.counts(ob.invoice).await, (1, 0, 0));
}

// trace: owner 2026-12-18 jawaban B (nominal harus sama dengan nominal terkunci instruksi lama), US-1922 AC4, ADR-036
// butir 7: dana ke instruksi lama dengan nominal berbeda tidak melunasi dan instruksi baru tetap aktif
#[tokio::test]
async fn funds_with_a_different_amount_to_a_switched_instruction_do_not_settle() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let (old, old_ref, _) = w.pay_qris(&c, b.invoice).await;
    let (new, new_ref) = w.switch_to_qris(&c, b.invoice, &old).await;
    w.gateway.set_status(
        &old_ref,
        GatewayPaymentStatus::Paid,
        Some(INVOICE_TOTAL - 1_000),
    );
    assert_eq!(
        w.notify_until_done(&old_ref, INVOICE_TOTAL - 1_000).await,
        SinkOutcome::Applied
    );
    assert_eq!(
        w.statuses(&b).await,
        ("issued".into(), "awaiting_payment".into())
    );
    assert_eq!(w.counts(b.invoice).await, (2, 1, 0));
    assert_eq!(w.assessment_of(&old_ref).await, "amount_mismatch");
    assert_eq!(w.last_attempt_event(&old).await.0, "cancelled");
    assert_eq!(w.last_attempt_event(&new).await.0, "instruction_issued");
    assert_eq!(w.paid_email_jobs(&b, &c).await, 0);
    // Instruksi baru tetap dapat melunasi.
    w.gateway
        .set_status(&new_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    assert_eq!(
        w.notify_until_done(&new_ref, INVOICE_TOTAL).await,
        SinkOutcome::Applied
    );
    assert_eq!(
        w.statuses(&b).await,
        ("paid".into(), "paid_awaiting_schedule".into())
    );
    assert_eq!(w.captured_attempt(b.invoice).await, new);
}

impl World {
    /// Menulis satu perubahan status percobaan langsung (lapis database, role runtime) di transaksi yang selalu
    /// dibatalkan, sehingga baris yang diterima tidak tertinggal; galat = nama constraint.
    async fn raw_attempt_event(
        &self,
        attempt: &str,
        version: i32,
        (from, to): (&str, &str),
        reason: &str,
        hr: Option<Uuid>,
    ) -> Result<(), String> {
        let mut tx = self.app.begin().await.unwrap();
        let r = sqlx::query(
            "INSERT INTO app.b2b_payment_attempt_status_event \
                 (id, b2b_payment_attempt_id, version, from_status, to_status, reason_code, actor_type, \
                  actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(new_id())
        .bind(attempt.parse::<Uuid>().unwrap())
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(reason)
        .bind(if hr.is_some() {
            "corporate_admin"
        } else {
            "system"
        })
        .bind(hr)
        .bind(new_id())
        .execute(&mut *tx)
        .await
        .map(|_| ())
        .map_err(|e| constraint_of(&e));
        tx.rollback().await.unwrap();
        r
    }
}

// trace: owner 2026-12-18 (ganti metode) dan jawaban B (TD-756(d)), ADR-036 butir 6, ADR-008 (lapis database):
// `cancelled` hanya oleh HR dengan alasan `method_switched` atau oleh sistem dengan alasan `invoice_paid`; dari
// `cancelled` hanya ke `captured`, dan hanya bila pembatalannya karena ganti metode
#[tokio::test]
async fn the_database_limits_cancellation_reasons_and_capture_after_a_switch() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c, true).await;
    let (old, _, _) = w.pay_qris(&c, b.invoice).await;
    // Versi 2 = instruction_issued. Pasangan pelaku/alasan yang sah diterima (transaksi dibatalkan), selain itu ditolak.
    for (reason, hr) in [
        ("method_switched", Some(c.hr_account)),
        ("invoice_paid", None),
    ] {
        assert_eq!(
            w.raw_attempt_event(&old, 3, ("instruction_issued", "cancelled"), reason, hr)
                .await,
            Ok(()),
            "{reason}"
        );
    }
    for (reason, hr) in [
        ("method_switched", None),
        ("invoice_paid", Some(c.hr_account)),
        ("instruction_expired", Some(c.hr_account)),
        ("order_paid", None),
    ] {
        assert_eq!(
            w.raw_attempt_event(&old, 3, ("instruction_issued", "cancelled"), reason, hr)
                .await,
            Err("ck_b2b_pay_attempt_status_event_cancelled".into()),
            "{reason}"
        );
    }
    // Ganti metode lewat API: percobaan lama hanya dapat maju ke captured (dana ke instruksi lama), tidak ke yang lain.
    let (new, _) = w.switch_to_qris(&c, b.invoice, &old).await;
    assert_eq!(
        w.raw_attempt_event(&old, 4, ("cancelled", "captured"), "gateway_paid", None)
            .await,
        Ok(())
    );
    for to in ["expired", "instruction_issued", "failed", "cancelled"] {
        assert_eq!(
            w.raw_attempt_event(&old, 4, ("cancelled", to), "invoice_paid", None)
                .await,
            Err("ck_b2b_pay_attempt_status_event_version_chain".into()),
            "{to}"
        );
    }
    // Instruksi baru ditutup karena invoice dilunasi lewat instruksi lama: tidak pernah dapat tertangkap.
    let old_ref = w.attempt_ref(&old).await;
    w.gateway
        .set_status(&old_ref, GatewayPaymentStatus::Paid, Some(INVOICE_TOTAL));
    assert_eq!(
        w.notify_until_done(&old_ref, INVOICE_TOTAL).await,
        SinkOutcome::Applied
    );
    assert_eq!(
        w.last_attempt_event(&new).await,
        (
            "cancelled".into(),
            Some("invoice_paid".into()),
            "system".into(),
            None
        )
    );
    assert_eq!(
        w.raw_attempt_event(&new, 4, ("cancelled", "captured"), "gateway_paid", None)
            .await,
        Err("ck_b2b_pay_attempt_status_event_version_chain".into())
    );
    // Percobaan yang sudah tertangkap final.
    assert_eq!(
        w.raw_attempt_event(&old, 5, ("captured", "cancelled"), "invoice_paid", None)
            .await,
        Err("ck_b2b_pay_attempt_status_event_version_chain".into())
    );
}
