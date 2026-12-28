//! US-1926 AC4-AC5 "Nomor faktur pajak klinik" (CR-057 Paket 4A): T1 penagihan (ADR-015, ADR-036 butir 4), audit E-08
//! (ADR-009), data transaksi immutable (ADR-004). Proses `api` lengkap (router produksi) terhadap PostgreSQL 18 sekali
//! pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Invoice dilunasi lewat jalur sungguhan CR-057 Paket 3: HR
//! membayar lewat API, DOKU diganti tiruan [`FakeGateway`], notifikasi diproses `NotificationProcessor` dengan penerima
//! kanal korporat (fixture disalin dari `corporate_order_schedule.rs`; berkas test tidak berbagi modul).
//!
//! Positif: Keuangan mencatat nomor faktur atas invoice Lunas; nomor tampil di detail Keuangan, detail HR, dan PDF
//! unduhan HR; koreksi lewat pembalik (baris asal tetap) lalu nomor baru; E-08 bertenant perusahaan tanpa nomor faktur.
//!
//! Negatif: invoice belum Lunas `409 3005` (AC5), nomor kedua `409 3260`, pembalik ulang `409 3005`, pembalik atas
//! baris pembalik atau nomor invoice lain `404`, bukan Keuangan `403` (AC5), realm HR `401`, invoice tidak ada/ID rusak
//! `404`, nomor terlalu panjang, karakter lain, dan tanggal masa depan `422`; semuanya tanpa baris baru.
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
use foundation::{Clock, Idr, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    BankAccount, CorporateBilling, CorporatePaymentSink, CorporatePayments,
};
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PaymentGateway,
    PaymentInstruction, ProcessOutcome, SinkOutcome,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const TEST_ACCOUNT: &str = "0000054321";
const INVOICE_TOTAL: i64 = 1_221_000;
/// Waktu berlaku tetap tarif QRIS uji (sama dengan `corporate_gateway_payments.rs`; baris bersama idempoten).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";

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

/// Tiruan DOKU Checkout minimal: instruksi selalu terbit; cek status menyatakan dibayar penuh.
struct FakeGateway;

impl PaymentGateway for FakeGateway {
    fn provider(&self) -> &'static str {
        "doku"
    }

    fn create_payment<'a>(
        &'a self,
        request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(async move {
            Ok(CreatedPayment {
                gateway_session_ref: format!("sesi-{}", request.idempotency_key.simple()),
                instruction: PaymentInstruction::RedirectUrl(Sensitive::new(format!(
                    "https://sandbox.doku.com/checkout-link-v2/{}",
                    request.payment_ref.as_str()
                ))),
                expires_at: None,
                replayed: false,
            })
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
            Ok(GatewayStatusReport {
                payment_ref: r.clone(),
                status: GatewayPaymentStatus::Paid,
                amount: Some(Idr::new(INVOICE_TOTAL)),
                transaction_ref: Some(format!("trx-{}", random_hex(4))),
            })
        })
    }
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    owner: PgPool,
    relay: PgPool,
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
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
    sqlx::query(
        // Binary test lain di DB yang sama bisa menyisipkan baris `payment_fee` dengan now() yang sama persis
        // (UQ parsial fee_kind + effective_from); baris itu juga `taxable`, jadi cukup dilewati.
        "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
         VALUES ($1, 'payment_fee', 'taxable', now()) \
         ON CONFLICT (fee_kind, effective_from) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .execute(&app)
    .await
    .unwrap();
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
    )
    .with_corporate_billing(
        CorporateBilling::active(
            BankAccount::new("Bank Contoh Uji", "PT Ruang Sehat Uji", TEST_ACCOUNT).unwrap(),
            14,
        )
        .unwrap(),
    )
    .with_corporate_payments(
        CorporatePayments::new(
            app.clone(),
            Arc::new(SystemClock),
            Arc::new(FakeGateway) as Arc<dyn PaymentGateway>,
            60,
        )
        .unwrap(),
    );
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

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn refs_path(invoice: impl std::fmt::Display) -> String {
    format!("/backoffice/v1/corporate-invoices/{invoice}/tax-invoice-refs")
}

fn reversal_path(invoice: impl std::fmt::Display, r: impl std::fmt::Display) -> String {
    format!("/backoffice/v1/corporate-invoices/{invoice}/tax-invoice-refs/{r}/reversal")
}

fn invoice_suffix() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

/// Nomor faktur sintetis unik per test (bentuk lama `010.000-YY.xxxxxxxx`, bukan nomor sungguhan).
fn tax_number() -> String {
    format!("010.000-26.{}", random_hex(4).to_uppercase())
}

/// Tanggal hari ini WIB (`YYYY-MM-DD`).
fn today_wib() -> String {
    let d = SystemClock
        .now()
        .to_offset(time::macros::offset!(+7))
        .date();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

fn tomorrow_wib() -> String {
    let d = (SystemClock.now() + time::Duration::days(1))
        .to_offset(time::macros::offset!(+7))
        .date();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

impl World {
    fn bearer(&self, realm: &str, sub: &str) -> String {
        let t = match realm {
            "admin" => token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub),
            _ => token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub),
        };
        format!("Authorization: Bearer {t}")
    }

    async fn get(&self, realm: &str, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(realm, sub)]).await
    }

    async fn post(&self, realm: &str, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(realm, sub)], body).await
    }

    async fn post_empty(&self, realm: &str, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "POST", path, &[&self.bearer(realm, sub)]).await
    }

    async fn record(&self, sub: &str, invoice: impl std::fmt::Display, number: &str) -> Resp {
        self.post(
            "admin",
            sub,
            &refs_path(invoice),
            &json!({ "tax_invoice_number": number, "tax_invoice_date": today_wib() }),
        )
        .await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-faktur-{}", id.simple());
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
            id,
            sub,
            format!("{sub}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query!(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
                new_id(),
                id,
                *r,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        sub
    }

    async fn company(&self) -> Company {
        let client = new_id();
        let legal_name = format!("PT Faktur Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Faktur No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-faktur-{}", random_hex(8));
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
        }
    }

    /// Pesanan Menunggu pembayaran + invoice Terbit Rp1.221.000; klinik siap dibayar lewat gateway (rekening settlement
    /// Aktif dan perjanjian korporat berlaku). Pola `corporate_order_schedule.rs`.
    async fn invoice(&self, c: &Company) -> Uuid {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh Raya No. 10', 'Bali', 'Denpasar', 'Asia/Makassar', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Faktur {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
            st,
            format!("mcu_{}", random_hex(4)),
            format!("Paket MCU Faktur {}", random_hex(4)),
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
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture jadwal')",
            price,
            offer,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture jadwal')",
            margin,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture jadwal')",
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
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Jadwal', 'Klinik Jadwal', $7, 100000, $8, 'percent', \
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
             VALUES ($1, $2, $3, 1, 'Paket MCU Jadwal', 10, 110000, 1100000)",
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
        self.settlement_account(partner, c.hr_account).await;
        sqlx::query!(
            "INSERT INTO app.partner_corporate_agreement (id, partner_id, in_effect, effective_from) \
             VALUES ($1, $2, true, now())",
            new_id(),
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        invoice
    }

    /// Rekening settlement Aktif klinik (baris sintetis; DEK dan dokumen kepemilikan tiruan).
    async fn settlement_account(&self, partner: Uuid, created_by: Uuid) {
        let (file, key, account) = (new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'partner_bank_document', 'application/pdf', 10, $3, now())",
            file,
            format!("uji-jadwal-{}", random_hex(8)),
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
            format!("SBA-FKT-{}", random_hex(6).to_uppercase()),
            file,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// HR membayar invoice dengan QRIS lewat API, lalu notifikasi berhasil diproses job (invoice menjadi Lunas).
    async fn pay(&self, c: &Company, invoice: Uuid) -> ProcessOutcome {
        let fee: Uuid = sqlx::query_scalar(
            "SELECT id FROM app.payment_method_fee WHERE segment = 'corporate' AND method_code = 'QRIS' \
               AND effective_from = $1::timestamptz AND deleted_at IS NULL",
        )
        .bind(QRIS_FROM)
        .fetch_one(&self.owner)
        .await
        .unwrap();
        let r = self
            .post(
                "korporat",
                &c.hr,
                &format!("/v1/corporate/invoices/{invoice}/payment-attempts"),
                &json!({
                    "idempotency_key": new_id().hyphenated().to_string(),
                    "method_code": "QRIS",
                    "payment_method_fee_id": fee.hyphenated().to_string(),
                    "fee_idr": 0,
                }),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let attempt: Uuid = r.json()["data"]["attempt"]["b2b_payment_attempt_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let reference: String = sqlx::query_scalar(
            "SELECT gateway_order_ref FROM app.b2b_payment_attempt WHERE id = $1",
        )
        .bind(attempt)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let id = new_id();
        sqlx::query!(
            "INSERT INTO app.payment_gateway_notification \
                 (id, gateway_event_id, event_type, gateway_payment_ref, amount_idr, payload_sanitized) \
             VALUES ($1, $2, 'payment_succeeded', $3, $4, '{}'::jsonb)",
            id,
            format!("doku:{}", new_id()),
            reference,
            INVOICE_TOTAL,
        )
        .execute(&self.app)
        .await
        .unwrap();
        NotificationProcessor::new(
            self.app.clone(),
            Arc::new(FakeGateway) as Arc<dyn PaymentGateway>,
        )
        .with_corporate_sink(Arc::new(CorporatePaymentSink::new(
            self.app.clone(),
            Arc::new(SystemClock),
        )))
        .process(id)
        .await
    }

    /// Invoice Lunas baru milik perusahaan baru.
    async fn paid_invoice(&self) -> (Company, Uuid) {
        let c = self.company().await;
        let invoice = self.invoice(&c).await;
        assert_eq!(
            self.pay(&c, invoice).await,
            ProcessOutcome::Delivered {
                channel: "corporate",
                outcome: SinkOutcome::Applied
            }
        );
        assert_eq!(self.invoice_status(invoice).await, "paid");
        (c, invoice)
    }

    async fn invoice_status(&self, invoice: Uuid) -> String {
        sqlx::query_scalar!(
            "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
            invoice,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn ref_rows(&self, invoice: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.b2b_invoice_tax_invoice_ref WHERE b2b_invoice_id = $1"#,
            invoice,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn ref_id(r: &Resp) -> Uuid {
    r.json()["data"]["tax_invoice_ref_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

// trace: US-1926 AC4 (dicatat Keuangan di Back Office, tampil di layar HR dan unduhan, E-08, koreksi lewat pembalik),
// ADR-004 (baris asal tidak diubah), ADR-005/PRD §7.3 (nomor faktur tidak masuk audit), KEPUTUSAN-1637
#[tokio::test]
async fn finance_records_and_corrects_a_tax_invoice_number_shown_to_hr_with_e08() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let (c, invoice) = w.paid_invoice().await;
    let hr_detail = format!("/v1/corporate/invoices/{invoice}");
    let before = w.get("korporat", &c.hr, &hr_detail).await;
    assert_eq!(before.status, 200, "{}", before.body);
    assert!(before.json()["data"]["tax_invoice"].is_null());

    // Mencatat (nomor dipangkas spasi tepinya).
    let first = tax_number();
    let r = w.record(&finance, invoice, &format!("  {first} ")).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs",
    );
    let d = &r.json()["data"];
    assert_eq!(d["tax_invoice_number"], first.as_str());
    assert_eq!(d["tax_invoice_date"], today_wib().as_str());
    assert_eq!(d["status"], "active");
    assert_eq!(d["recorded_by_me"], true);
    assert!(d["reversed_at"].is_null());
    let first_id = ref_id(&r);

    // Detail Keuangan, detail HR, dan PDF HR memuat nomor berlaku.
    let fin = w
        .get(
            "admin",
            &finance,
            &format!("/backoffice/v1/corporate-invoices/{invoice}"),
        )
        .await;
    assert_eq!(fin.status, 200, "{}", fin.body);
    let refs = fin.json()["data"]["tax_invoice_refs"].clone();
    assert_eq!(refs.as_array().unwrap().len(), 1);
    assert_eq!(refs[0]["tax_invoice_ref_id"], first_id.to_string().as_str());
    assert_eq!(refs[0]["status"], "active");
    let hr = w.get("korporat", &c.hr, &hr_detail).await;
    assert_eq!(
        hr.json()["data"]["tax_invoice"]["tax_invoice_number"],
        first.as_str()
    );
    assert_eq!(
        hr.json()["data"]["tax_invoice"]["tax_invoice_date"],
        today_wib().as_str()
    );
    let (status, _, pdf) = common::request_raw(
        w.addr,
        "GET",
        &format!("{hr_detail}/document"),
        &[&w.bearer("korporat", &c.hr)],
    )
    .await;
    assert_eq!(status, 200);
    assert!(pdf.windows(first.len()).any(|x| x == first.as_bytes()));

    // Nomor kedua selama nomor pertama berlaku: 3260 tanpa efek.
    let r = w.record(&finance, invoice, &tax_number()).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3260");
    assert_eq!(w.ref_rows(invoice).await, 1);

    // Koreksi: pembalik, lalu pembalik ulang ditolak 3005 tanpa efek.
    let r = w
        .post_empty("admin", &finance, &reversal_path(invoice, first_id))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-invoices/{b2b_invoice_id}/tax-invoice-refs/{tax_invoice_ref_id}/reversal",
    );
    assert_eq!(r.json()["data"]["status"], "reversed");
    assert_eq!(r.json()["data"]["tax_invoice_number"], first.as_str());
    assert_eq!(r.json()["data"]["reversed_by_me"], true);
    let r2 = w
        .post_empty("admin", &finance, &reversal_path(invoice, first_id))
        .await;
    assert_eq!(r2.status, 409, "{}", r2.body);
    assert_eq!(rc(&r2), "3005");
    assert_eq!(w.ref_rows(invoice).await, 2);
    let hr = w.get("korporat", &c.hr, &hr_detail).await;
    assert!(hr.json()["data"]["tax_invoice"].is_null());

    // Pembalik atas baris pembalik = tidak ada (404), tanpa efek.
    let reversal_row: Uuid = sqlx::query_scalar!(
        "SELECT id FROM app.b2b_invoice_tax_invoice_ref WHERE reverses_id = $1",
        first_id,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let r = w
        .post_empty("admin", &finance, &reversal_path(invoice, reversal_row))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.ref_rows(invoice).await, 2);

    // Nomor baru sesudah koreksi; baris asal lama tetap utuh.
    let second = tax_number();
    let r = w.record(&finance, invoice, &second).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second_id = ref_id(&r);
    let old: String = sqlx::query_scalar!(
        r#"SELECT tax_invoice_number AS "n!" FROM app.b2b_invoice_tax_invoice_ref WHERE id = $1"#,
        first_id,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(old, first);
    let hr = w.get("korporat", &c.hr, &hr_detail).await;
    assert_eq!(
        hr.json()["data"]["tax_invoice"]["tax_invoice_number"],
        second.as_str()
    );
    let fin = w
        .get(
            "admin",
            &finance,
            &format!("/backoffice/v1/corporate-invoices/{invoice}"),
        )
        .await;
    let refs = fin.json()["data"]["tax_invoice_refs"].clone();
    assert_eq!(refs.as_array().unwrap().len(), 2);
    assert_eq!(
        refs[0]["tax_invoice_ref_id"],
        second_id.to_string().as_str()
    );
    assert_eq!(refs[0]["status"], "active");
    assert_eq!(refs[1]["status"], "reversed");

    // E-08: pencatatan (dua) dan pembalik (satu), bertenant perusahaan, tanpa nomor faktur.
    let mut events = w.events_of(first_id).await;
    events.extend(w.events_of(second_id).await);
    events.extend(w.events_of(reversal_row).await);
    let actions: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "b2b_tax_invoice_ref_recorded",
            "b2b_tax_invoice_ref_recorded",
            "b2b_tax_invoice_ref_reversed"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_08"],
        Some(&c.client.to_string()),
        &[&first, &second],
    );
    let reversed = &events[2];
    assert!(
        reversed.to_string().contains(&first_id.to_string()),
        "pembalik merujuk baris asal: {reversed}"
    );
}

// trace: US-1926 AC5 (belum Lunas 3005 tanpa efek; bukan Keuangan dan HR 403/401), isolasi baris per invoice,
// validasi nomor dan tanggal (format [TIDAK DIKETAHUI] PT-73: hanya panjang dan karakter)
#[tokio::test]
async fn invalid_requests_are_rejected_without_effect() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let verifier = w.admin(&["verifier"]).await;
    let super_admin = w.admin(&["super_admin"]).await;

    // Invoice belum Lunas (Terbit): 3005 tanpa baris.
    let unpaid_company = w.company().await;
    let unpaid = w.invoice(&unpaid_company).await;
    let r = w.record(&finance, unpaid, &tax_number()).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");
    assert_eq!(w.ref_rows(unpaid).await, 0);

    let (c, invoice) = w.paid_invoice().await;
    // Bukan Keuangan (termasuk Super Admin): 403. HR (realm korporat) di rute backoffice: 401.
    for sub in [&verifier, &super_admin] {
        let r = w.record(sub, invoice, &tax_number()).await;
        assert_eq!(r.status, 403, "{}", r.body);
    }
    let r = w
        .post(
            "korporat",
            &c.hr,
            &refs_path(invoice),
            &json!({ "tax_invoice_number": tax_number(), "tax_invoice_date": today_wib() }),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    // Invoice tidak ada atau ID rusak: 404.
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let r = w.record(&finance, &id, &tax_number()).await;
        assert_eq!(r.status, 404, "{}", r.body);
    }
    // Isian tidak valid: 422 per isian.
    let cases = [
        (
            json!({ "tax_invoice_number": "7".repeat(65), "tax_invoice_date": today_wib() }),
            "tax_invoice_number",
        ),
        (
            json!({ "tax_invoice_number": "010 000 26", "tax_invoice_date": today_wib() }),
            "tax_invoice_number",
        ),
        (
            json!({ "tax_invoice_number": "   ", "tax_invoice_date": today_wib() }),
            "tax_invoice_number",
        ),
        (
            json!({ "tax_invoice_number": tax_number(), "tax_invoice_date": tomorrow_wib() }),
            "tax_invoice_date",
        ),
        (
            json!({ "tax_invoice_number": tax_number(), "tax_invoice_date": "15-12-2026" }),
            "tax_invoice_date",
        ),
        (
            json!({ "tax_invoice_number": tax_number(), "tax_invoice_date": today_wib(), "lain": 1 }),
            "$body",
        ),
    ];
    for (body, field) in cases {
        let r = w.post("admin", &finance, &refs_path(invoice), &body).await;
        assert_eq!(r.status, 422, "{body}: {}", r.body);
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{body}: {}",
            r.body
        );
    }
    assert_eq!(w.ref_rows(invoice).await, 0);

    // Nomor 64 karakter diterima (batas).
    let r = w.record(&finance, invoice, &"7".repeat(64)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let id = ref_id(&r);

    // Pembalik: bukan Keuangan 403; nomor invoice lain atau tidak ada 404; tanpa efek.
    let r = w
        .post_empty("admin", &verifier, &reversal_path(invoice, id))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let (_, other_invoice) = w.paid_invoice().await;
    for (inv, rid) in [
        (other_invoice.to_string(), id.to_string()),
        (invoice.to_string(), new_id().to_string()),
        (invoice.to_string(), "bukan-uuid".to_string()),
    ] {
        let r = w
            .post_empty("admin", &finance, &reversal_path(&inv, &rid))
            .await;
        assert_eq!(r.status, 404, "{inv} {rid}: {}", r.body);
    }
    assert_eq!(w.ref_rows(invoice).await, 1);
    assert_eq!(w.ref_rows(other_invoice).await, 0);
}

// trace: US-1926 AC4 (satu nomor berlaku per invoice; dua pencatatan bersamaan berurutan lewat kunci invoice)
#[tokio::test]
async fn concurrent_recordings_leave_exactly_one_active_number() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let (_, invoice) = w.paid_invoice().await;
    let (n1, n2) = (tax_number(), tax_number());
    let (a, b) = tokio::join!(
        w.record(&finance, invoice, &n1),
        w.record(&finance, invoice, &n2)
    );
    let mut statuses = [a.status, b.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409], "{} / {}", a.body, b.body);
    let loser = if a.status == 409 { &a } else { &b };
    assert_eq!(rc(loser), "3260");
    assert_eq!(w.ref_rows(invoice).await, 1);
}
