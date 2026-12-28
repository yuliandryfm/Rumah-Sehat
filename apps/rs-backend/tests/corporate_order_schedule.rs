//! US-1911 "Penjadwalan setelah lunas": T1 penagihan (ADR-015, ADR-036), gateway integrasi (ADR-014), audit (ADR-009),
//! isolasi tenant (ADR-028). Proses `api` lengkap (router produksi) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Pelunasan memakai jalur sungguhan CR-057 Paket 3: HR membayar
//! lewat API, DOKU diganti tiruan [`FakeGateway`], notifikasi diproses `NotificationProcessor` dengan penerima kanal
//! korporat (pola `corporate_gateway_payments.rs`; fixture disalin karena berkas test tidak berbagi modul).
//!
//! Positif: pelunasan menulis "pesanan terbayar" ke outbox integrasi di transaksi yang sama (AC4) dan pekerja outbox
//! mengirimnya bertanda tangan dengan isi minimal tanpa data peserta; Layanan Pelanggan menetapkan jadwal (AC1) lalu
//! HR melihat jadwal di detail pesanan dan peserta tertaut melihatnya di aplikasi pasien (AC3); E-09 tercatat.
//!
//! Negatif: jadwal sebelum lunas `409 3175` (AC2) tanpa efek, jadwal kedua `409 3005`, waktu lampau `422 1001`, bukan
//! Layanan Pelanggan `403`, realm HR `401`, pesanan tidak ada/ID rusak `404`, HR perusahaan lain melihat `404 3001` yang
//! sama dengan tidak ada, pasien tidak tertaut tidak melihat pesanan, klinik tanpa integrasi aktif tidak mendapat baris
//! outbox tetapi invoice tetap Lunas.
//!
//! US-1917 (penerusan pesanan Terjadwal ke rekanan pelaksana): penjadwalan menulis `order_scheduled`; pekerja outbox
//! mengirim data peserta minimal ke rekanan pelaksana saja dengan E-17 tanpa isi; baris yang menunjuk rekanan lain
//! dihentikan tanpa dikirim (AC3); klinik tanpa integrasi aktif tidak mendapat baris (PT-74).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use files::random_hex;
use foundation::{Clock, CorrelationId, Idr, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    BankAccount, CorporateBilling, CorporateOrderComposer, CorporatePaymentSink, CorporatePayments,
};
use rs_backend::modules::integration_gateway::api::{
    AvailabilityOutcome, AvailabilityRequest, Delivery, DeliveryReceipt, DeliverySettings,
    DeliveryWorker, OutboundError, OutboundFuture, PartnerOutboundPort,
};
use rs_backend::modules::notification::api::{
    CorporateHrRecipientDirectory, CorporateNotificationJobs, IdentityRecipientDirectory,
    MailFuture, MailSender, NotificationJobs, corporate_worker_config, worker_config,
};
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PatientReceiptSource,
    PaymentGateway, PaymentInstruction, ProcessOutcome, SinkOutcome,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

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

/// Port keluar palsu: mencatat setiap pengiriman, selalu diterima.
#[derive(Default)]
struct FakePort {
    sent: Mutex<Vec<(Uuid, Uuid, Value)>>,
}

/// Satu port untuk semua test berkas ini: outbox dipakai bersama, jadi pekerja test lain dapat mengirim pesan test ini
/// lebih dulu; catatan kiriman tetap terkumpul di satu tempat (dicari per `event_id`).
fn shared_port() -> Arc<FakePort> {
    static PORT: std::sync::OnceLock<Arc<FakePort>> = std::sync::OnceLock::new();
    Arc::clone(PORT.get_or_init(|| Arc::new(FakePort::default())))
}

impl PartnerOutboundPort for FakePort {
    fn check_availability<'a>(
        &'a self,
        _partner_id: Uuid,
        _request: &'a AvailabilityRequest,
        _correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome> {
        Box::pin(async { Err(OutboundError::NotConfigured) })
    }

    fn send_order<'a>(&'a self, d: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        self.sent
            .lock()
            .unwrap()
            .push((d.event_id, d.partner_id, d.data.expose().clone()));
        Box::pin(async { Ok(DeliveryReceipt { http_status: 200 }) })
    }

    fn send_cancellation<'a>(&'a self, _d: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        Box::pin(async { Err(OutboundError::NotConfigured) })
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
    legal_name: String,
}

struct Billed {
    order: Uuid,
    invoice: Uuid,
    partner: Uuid,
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
    // Perlakuan PPN biaya layanan pembayaran (ADR-036 butir 4): baris berlaku bersama.
    sqlx::query(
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

fn schedule_path(order: impl std::fmt::Display) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/schedule")
}

fn order_path(order: Uuid) -> String {
    format!("/v1/corporate/orders/{order}")
}

const SERVICES_PATH: &str = "/patient/v1/corporate-services";

fn invoice_suffix() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

impl World {
    fn bearer(&self, realm: &str, sub: &str) -> String {
        let t = match realm {
            "admin" => token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub),
            "korporat" => token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub),
            _ => token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, sub),
        };
        format!("Authorization: Bearer {t}")
    }

    async fn get(&self, realm: &str, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(realm, sub)]).await
    }

    async fn put(&self, realm: &str, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "PUT", path, &[&self.bearer(realm, sub)], body).await
    }

    async fn post(&self, realm: &str, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(realm, sub)], body).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-jadwal-{}", id.simple());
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
        let legal_name = format!("PT Jadwal Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Jadwal No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-jadwal-{}", random_hex(8));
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

    /// Pesanan Menunggu pembayaran di klinik WITA + invoice Terbit Rp1.221.000; klinik siap dibayar lewat gateway
    /// (rekening settlement Aktif dan perjanjian korporat berlaku). Pola `corporate_gateway_payments.rs`.
    async fn invoice(&self, c: &Company) -> Billed {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh Raya No. 10', 'Bali', 'Denpasar', 'Asia/Makassar', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Jadwal {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
            st,
            format!("mcu_{}", random_hex(4)),
            format!("Paket MCU Jadwal {}", random_hex(4)),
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
        Billed {
            order,
            invoice,
            partner,
        }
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
            format!("SBA-JDW-{}", random_hex(6).to_uppercase()),
            file,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Klinik terintegrasi: klien integrasi aktif dan URL webhook aktif (rahasia tiruan; tidak dibuka saat antre).
    async fn integrate(&self, partner: Uuid) {
        let (client, key) = (new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
            key,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                                 secret_rotated_at, status) \
             VALUES ($1, $2, $3, $4, $5, now(), 'active')",
            client,
            partner,
            format!("uji-jadwal-{}", client.simple()),
            [vec![1u8], vec![0u8; 60]].concat(),
            key,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) \
             VALUES ($1, $2, 'webhook', 'https://klinik.example.com/webhook', true)",
            new_id(),
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// HR membayar invoice dengan QRIS lewat API, lalu notifikasi berhasil diproses job (cek status DOKU tiruan cocok).
    async fn pay(&self, c: &Company, b: &Billed) -> ProcessOutcome {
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
                &format!("/v1/corporate/invoices/{}/payment-attempts", b.invoice),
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

    async fn order_status(&self, order: Uuid) -> String {
        sqlx::query_scalar!(
            "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = $1",
            order,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn outbox_for(&self, order: Uuid) -> Vec<(Uuid, Uuid, String)> {
        sqlx::query_as(
            "SELECT event_id, partner_id, message_type FROM app.integration_outbox \
             WHERE entity_type = 'corporate_order' AND entity_id = $1",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn schedule_rows(&self, order: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_order_schedule WHERE corporate_order_id = $1"#,
            order,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Akun pasien yang menautkan undangan pesanan `order` (peserta beku + undangan + jawaban diterima). `linked` =
    /// false membuat peserta yang menolak undangan.
    async fn linked_patient(&self, c: &Company, order: Uuid, linked: bool) -> String {
        let (account, patient, recipient, participant, snapshot, invitation) =
            (new_id(), new_id(), new_id(), new_id(), new_id(), new_id());
        let sub = format!("pasien-jadwal-{}", random_hex(8));
        let email = format!("{sub}@example.com");
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
            account,
            sub,
            email,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.patient (id, account_id, processing_status) VALUES ($1, $2, 'normal')",
            patient,
            account,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, true, NULL, 'Peserta Jadwal', DATE '1990-01-01', 'female')",
            recipient,
            patient,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) \
             VALUES ($1, $2, 'Peserta Jadwal', $3, DATE '1990-01-01')",
            participant,
            c.client,
            email,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, \
                                                         corporate_participant_id, full_name, email, birth_date) \
             VALUES ($1, $2, $3, $4, 'Peserta Jadwal', $5, DATE '1990-01-01')",
            snapshot,
            order,
            c.client,
            participant,
            email,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, \
                                                  expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '7 days')",
            invitation,
            c.client,
            order,
            participant,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let (decision, care) = if linked {
            ("accepted", Some(recipient))
        } else {
            ("declined", None)
        };
        sqlx::query!(
            "INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, \
                                                           account_id, care_recipient_id) \
             VALUES ($1, $2, $3, $4, $5, $6)",
            new_id(),
            invitation,
            c.client,
            decision,
            account,
            care,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sub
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

fn future_start() -> String {
    // Tujuh hari dari sekarang pukul 09.00 WITA (UTC+8), dibulatkan ke menit.
    let at = SystemClock.now() + time::Duration::days(7);
    let local = at
        .to_offset(time::macros::offset!(+8))
        .replace_time(time::macros::time!(9:00));
    local
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

// trace: US-1911 AC1, AC2, AC3, AC4; AB-40, AB-83; ADR-014 butir 2-4; ADR-036 butir 7; KEPUTUSAN-1164 (pelaku admin
// Ruang Sehat); isolasi tenant ADR-028 (KU-03)
#[tokio::test]
async fn paid_order_is_forwarded_to_the_clinic_then_scheduled_and_visible_to_hr_and_linked_participants()
 {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c).await;
    w.integrate(b.partner).await;
    let cs = w.admin(&["customer_service"]).await;
    let start = future_start();

    // AC2: sebelum lunas ditolak 3175 tanpa efek.
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3175".into()), "{}", r.body);
    common::assert_gagal(
        "PUT",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule",
    );
    assert_eq!(w.order_status(b.order).await, "awaiting_payment");
    assert_eq!(w.schedule_rows(b.order).await, 0);
    assert!(w.outbox_for(b.order).await.is_empty());

    // AC4: pelunasan menulis "pesanan terbayar" ke outbox di transaksi yang sama.
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(w.order_status(b.order).await, "paid_awaiting_schedule");
    let outbox = w.outbox_for(b.order).await;
    assert_eq!(outbox.len(), 1, "{outbox:?}");
    let (event_id, partner_id, message_type) = outbox[0].clone();
    assert_eq!(
        (partner_id, message_type.as_str()),
        (b.partner, "order_paid")
    );

    // Pekerja outbox (ADR-014 butir 4) mengirimnya dengan penyusun pesanan korporat: isi minimal tanpa data peserta.
    let port = shared_port();
    let worker = DeliveryWorker::new(
        w.app.clone(),
        Arc::new(SystemClock) as Arc<dyn Clock>,
        Arc::clone(&port) as Arc<dyn PartnerOutboundPort>,
        Arc::new(CorporateOrderComposer),
        DeliverySettings::adr_014().unwrap(),
    );
    // Antrean bersama test lain: ulang sampai pesan ini terkirim (paling banyak beberapa putaran).
    for _ in 0..20 {
        if port.sent.lock().unwrap().iter().any(|s| s.0 == event_id) {
            break;
        }
        worker.run_once().await.unwrap();
    }
    let sent: Vec<(Uuid, Uuid, Value)> = port
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.0 == event_id)
        .cloned()
        .collect();
    assert_eq!(sent.len(), 1, "pesan pesanan terbayar terkirim sekali");
    let data = &sent[0].2;
    assert_eq!(sent[0].1, b.partner);
    assert_eq!(data["corporate_order_id"], json!(b.order.to_string()));
    assert_eq!(data["order_kind"], json!("corporate"));
    assert_eq!(data["payment_status"], json!("paid"));
    assert_eq!(data["billed_participants"], json!(10));
    assert_eq!(data["location"]["kind"], json!("partner_site"));
    let text = data.to_string();
    assert!(
        !text.contains(&c.legal_name) && !text.contains("Peserta"),
        "{text}"
    );
    let delivered: String =
        sqlx::query_scalar("SELECT status FROM app.integration_outbox WHERE event_id = $1")
            .bind(event_id)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(delivered, "delivered");

    // Peserta tertaut sebelum dijadwalkan: pesanan tampil tanpa jadwal (AC3).
    let participant = w.linked_patient(&c, b.order, true).await;
    let declined = w.linked_patient(&c, b.order, false).await;
    let r = w.get("pasien", &participant, SERVICES_PATH).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/corporate-services");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let items = r.json()["data"]["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["status"], json!("paid_awaiting_schedule"));
    assert!(items[0]["schedule"].is_null());

    // Negatif penetapan: bukan Layanan Pelanggan 403, realm HR 401, waktu lampau 422, ID tidak ada/rusak 404.
    for roles in [&["finance"][..], &["super_admin"][..], &["verifier"][..]] {
        let s = w.admin(roles).await;
        let r = w
            .put(
                "admin",
                &s,
                &schedule_path(b.order),
                &json!({"starts_at": start}),
            )
            .await;
        assert_eq!(
            (r.status, rc(&r)),
            (403, "2003".into()),
            "{roles:?} {}",
            r.body
        );
    }
    let r = w
        .put(
            "korporat",
            &c.hr,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": "2020-01-01T09:00:00+08:00"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        json!("starts_at")
    );
    for bad in [
        json!({"starts_at": "besok pagi"}),
        json!({"starts_at": start, "extra": 1}),
        json!({}),
    ] {
        let r = w.put("admin", &cs, &schedule_path(b.order), &bad).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{bad} {}", r.body);
    }
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let r = w
            .put(
                "admin",
                &cs,
                &schedule_path(&id),
                &json!({"starts_at": start}),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }
    assert_eq!(w.schedule_rows(b.order).await, 0);
    assert_eq!(w.order_status(b.order).await, "paid_awaiting_schedule");

    // AC1: Layanan Pelanggan menetapkan jadwal; pesanan Terjadwal; zona rekanan (WITA) dan alamat rekanan.
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], json!("scheduled"));
    assert_eq!(d["schedule"]["time_zone"], json!("Asia/Makassar"));
    assert_eq!(
        d["schedule"]["location_address"],
        json!("Jl. Contoh Raya No. 10, Denpasar, Bali")
    );
    let starts_at = d["schedule"]["starts_at"].as_str().unwrap().to_string();
    let parse = |s: &str| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert_eq!(parse(&starts_at), parse(&start));
    assert_eq!(w.order_status(b.order).await, "scheduled");

    // Jadwal kedua: 3005 tanpa efek (perubahan jadwal PT-63).
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.schedule_rows(b.order).await, 1);

    // AC1: HR melihat jadwal di detail pesanan; HR perusahaan lain 404 yang sama dengan tidak ada.
    let r = w.get("korporat", &c.hr, &order_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], json!("scheduled"));
    assert_eq!(d["schedule"]["starts_at"], json!(starts_at));
    assert_eq!(d["schedule"]["time_zone"], json!("Asia/Makassar"));
    let r = w.get("korporat", &other.hr, &order_path(b.order)).await;
    let missing = w.get("korporat", &other.hr, &order_path(new_id())).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()));
    assert_eq!((missing.status, rc(&missing)), (404, "3001".into()));
    assert_eq!(
        r.json()["metadata"]["message"],
        missing.json()["metadata"]["message"]
    );

    // AC3: peserta tertaut melihat jadwal; peserta yang menolak dan pasien lain tidak melihat pesanan ini.
    let r = w.get("pasien", &participant, SERVICES_PATH).await;
    let items = r.json()["data"]["items"].clone();
    assert_eq!(items[0]["status"], json!("scheduled"));
    assert_eq!(items[0]["company_name"], json!(c.legal_name));
    assert_eq!(items[0]["schedule"]["starts_at"], json!(starts_at));
    assert_eq!(items[0]["schedule"]["time_zone"], json!("Asia/Makassar"));
    assert_eq!(items[0]["location_kind"], json!("partner_site"));
    let r = w.get("pasien", &declined, SERVICES_PATH).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"], json!([]));
    let r = w.get("korporat", &c.hr, SERVICES_PATH).await;
    assert_eq!(
        r.status, 401,
        "realm HR tidak boleh membaca endpoint pasien"
    );

    // Audit: E-09 corporate_order_scheduled bertenant perusahaan, tanpa nilai mentah.
    let events = w.events_of(b.order).await;
    let scheduled: Vec<Value> = events
        .into_iter()
        .filter(|e| e["action_name"] == json!("corporate_order_scheduled"))
        .collect();
    assert_eq!(scheduled.len(), 1, "{scheduled:?}");
    let client = c.client.to_string();
    audit_support::assert_corporate_events_clean(
        &scheduled,
        &["e_09"],
        Some(&client),
        &[&c.legal_name, "Jl. Contoh Raya"],
    );

    // US-1917: penjadwalan juga mengantrekan `order_scheduled`; dikirim di sini supaya antrean bersama tidak
    // menyisakan baris tertunda bagi test pekerja outbox lain (isi diperiksa di test penerusan).
    let scheduled: Uuid = sqlx::query_scalar(
        "SELECT event_id FROM app.integration_outbox \
         WHERE entity_id = $1 AND message_type = 'order_scheduled'",
    )
    .bind(b.order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(drain_until(&w, &worker, scheduled).await, "delivered");
}

// trace: US-1911 AC4 (klinik tanpa integrasi aktif: PT-74 [TIDAK DIKETAHUI]); US-1922 AC1 (pelunasan tetap tersimpan)
#[tokio::test]
async fn a_clinic_without_an_active_integration_gets_no_outbox_row_but_the_invoice_is_still_paid() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    assert_eq!(w.order_status(b.order).await, "paid_awaiting_schedule");
    let invoice: String = sqlx::query_scalar!(
        "SELECT status FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
        b.invoice,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(invoice, "paid");
    assert!(w.outbox_for(b.order).await.is_empty());
}

// trace: US-1911 AC2 lapis DB (penjaga AB-83 tg_co_schedule_requires_paid): pesanan belum Terjadwal/Lunas ditolak walau
// aplikasi keliru
#[tokio::test]
async fn the_database_rejects_a_schedule_for_an_unpaid_order() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    let e = sqlx::query(
        "INSERT INTO app.corporate_order_schedule (id, created_by, corporate_order_id, corporate_client_id, starts_at, \
                                                   time_zone) \
         VALUES ($1, $2, $3, $4, now() + interval '7 days', 'Asia/Makassar')",
    )
    .bind(new_id())
    .bind(c.hr_account)
    .bind(b.order)
    .bind(c.client)
    .execute(&w.app)
    .await
    .unwrap_err();
    assert_eq!(
        e.as_database_error().and_then(|d| d.constraint()),
        Some("ck_co_schedule_order_scheduled")
    );
}

impl World {
    /// Peserta perusahaan + baris snapshot pesanan `order` (data sintetis). `deleted` = snapshot terhapus lunak.
    async fn order_participant(
        &self,
        c: &Company,
        order: Uuid,
        name: &str,
        employee_number: &str,
        deleted: bool,
    ) -> (Uuid, Uuid) {
        let (participant, snapshot) = (new_id(), new_id());
        let email = format!("peserta-{}@example.com", random_hex(6));
        sqlx::query!(
            "INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) \
             VALUES ($1, $2, $3, $4, DATE '1988-07-21')",
            participant,
            c.client,
            name,
            email,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_participant (id, corporate_order_id, corporate_client_id, \
                 corporate_participant_id, full_name, email, phone, birth_date, employee_number, deleted_at, \
                 delete_reason) \
             VALUES ($1, $2, $3, $4, $5, $6, '+6281234567890', DATE '1988-07-21', $7, \
                     CASE WHEN $8 THEN now() END, CASE WHEN $8 THEN 'uji hapus' END)",
        )
        .bind(snapshot)
        .bind(order)
        .bind(c.client)
        .bind(participant)
        .bind(name)
        .bind(&email)
        .bind(employee_number)
        .bind(deleted)
        .execute(&self.app)
        .await
        .unwrap();
        (participant, snapshot)
    }

    async fn outbox_status(&self, event_id: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM app.integration_outbox WHERE event_id = $1")
            .bind(event_id)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn e17_of(&self, order: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload->>'event_code' = 'e_17' \
               AND payload->>'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(order.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

/// Menjalankan pekerja outbox sampai `event_id` diproses (terkirim atau dihentikan); antrean dipakai bersama test lain.
async fn drain_until(w: &World, worker: &DeliveryWorker, event_id: Uuid) -> String {
    for _ in 0..40 {
        let status = w.outbox_status(event_id).await;
        if status != "pending" {
            return status;
        }
        worker.run_once().await.unwrap();
    }
    w.outbox_status(event_id).await
}

// trace: US-1917 AC1 (pesanan Terjadwal diteruskan lewat Partner Integration API dengan data peserta minimal, E-17
// tanpa isi), AC3 (negatif: rekanan lain tidak menerima data peserta pesanan itu, ADR-014 butir 3), ADR-014 butir 2,
// 4, 9; ADR-028 butir 5; threat model INT-07
#[tokio::test]
async fn a_scheduled_order_is_forwarded_to_its_clinic_with_minimal_participant_data_and_e17() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    let elsewhere = w.invoice(&w.company().await).await;
    w.integrate(b.partner).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let (budi, budi_ref) = w
        .order_participant(&c, b.order, "Budi Santoso Uji", "KRY-7781", false)
        .await;
    let (ani, ani_ref) = w
        .order_participant(&c, b.order, "Ani Lestari Uji", "KRY-7782", false)
        .await;
    let (_, gone_ref) = w
        .order_participant(&c, b.order, "Citra Terhapus Uji", "KRY-7783", true)
        .await;

    // Penjadwalan menulis `order_scheduled` di transaksi yang sama, dengan batas percobaan = waktu mulai.
    let cs = w.admin(&["customer_service"]).await;
    let start = future_start();
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    let rows: Vec<(Uuid, Uuid, Option<time::OffsetDateTime>)> = sqlx::query_as(
        "SELECT event_id, partner_id, deadline_at FROM app.integration_outbox \
         WHERE entity_type = 'corporate_order' AND entity_id = $1 AND message_type = 'order_scheduled'",
    )
    .bind(b.order)
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1, "{rows:?}");
    let (event_id, partner_id, deadline) = rows[0];
    assert_eq!(partner_id, b.partner);
    let parse = |s: &str| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
    };
    assert_eq!(deadline, Some(parse(&start)));

    // AC3 (negatif): baris outbox yang menunjuk rekanan lain untuk pesanan ini dihentikan tanpa dikirim.
    let foreign = new_id();
    sqlx::query(
        "INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, \
                                             available_at, attempt_count, status, correlation_id) \
         VALUES ($1, $2, $3, 'order_scheduled', 'corporate_order', $4, now(), 0, 'pending', $5)",
    )
    .bind(new_id())
    .bind(foreign)
    .bind(elsewhere.partner)
    .bind(b.order)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();

    let port = shared_port();
    let worker = DeliveryWorker::new(
        w.app.clone(),
        Arc::new(SystemClock) as Arc<dyn Clock>,
        Arc::clone(&port) as Arc<dyn PartnerOutboundPort>,
        Arc::new(CorporateOrderComposer),
        DeliverySettings::adr_014().unwrap(),
    );
    assert_eq!(drain_until(&w, &worker, event_id).await, "delivered");
    assert_eq!(drain_until(&w, &worker, foreign).await, "abandoned");
    let sent = port.sent.lock().unwrap().clone();
    assert!(
        !sent
            .iter()
            .any(|s| s.0 == foreign || s.1 == elsewhere.partner),
        "rekanan lain tidak boleh menerima data peserta"
    );
    let mine: Vec<&(Uuid, Uuid, Value)> = sent.iter().filter(|s| s.0 == event_id).collect();
    assert_eq!(mine.len(), 1);
    assert_eq!(mine[0].1, b.partner);

    // AC1: isi = pesanan, jadwal, lokasi, dan peserta minimal (nama, tanggal lahir, ID per pesanan); peserta terhapus
    // tidak ikut; email, HP, nomor induk karyawan, ID peserta perusahaan, dan nama perusahaan tidak dikirim.
    let data = &mine[0].2;
    assert_eq!(data["corporate_order_id"], json!(b.order.to_string()));
    assert_eq!(data["order_kind"], json!("corporate"));
    assert_eq!(data["schedule"]["time_zone"], json!("Asia/Makassar"));
    assert_eq!(
        parse(data["schedule"]["starts_at"].as_str().unwrap()),
        parse(&start)
    );
    assert_eq!(data["location"]["kind"], json!("partner_site"));
    assert_eq!(
        data["participants"],
        json!([
            {"participant_ref": ani_ref.to_string(), "full_name": "Ani Lestari Uji", "birth_date": "1988-07-21"},
            {"participant_ref": budi_ref.to_string(), "full_name": "Budi Santoso Uji", "birth_date": "1988-07-21"},
        ])
    );
    let text = data.to_string();
    for absent in [
        "@".to_string(),
        "+62".to_string(),
        "KRY-77".to_string(),
        "Citra".to_string(),
        gone_ref.to_string(),
        budi.to_string(),
        ani.to_string(),
        c.legal_name.clone(),
    ] {
        assert!(!text.contains(&absent), "{absent} bocor ke rekanan: {text}");
    }

    // E-17: satu event untuk kiriman yang diterima, rekanan pelaksana sebagai tenant, jenis data tanpa isi, subjek
    // peserta perusahaan; kiriman yang dihentikan tidak mengungkap apa pun.
    let events = w.e17_of(b.order).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_17");
    assert_eq!(e["action_name"], json!("partner_message_sent"));
    assert_eq!(e["disclosure_recipient"], json!("partner_system"));
    assert_eq!(
        e["disclosure_data_categories"],
        json!(["full_name", "birth_date"])
    );
    assert_eq!(e["tenant_id"], json!(b.partner.to_string()));
    assert_eq!(e["outcome"], json!("success"));
    let dump = e.to_string();
    for raw in ["Budi", "Ani Lestari", "1988-07-21", "KRY-77"] {
        assert!(!dump.contains(raw), "isi pesan bocor ke audit: {raw}");
    }
    assert!(
        dump.contains(&budi.to_string()) && dump.contains(&ani.to_string()),
        "{dump}"
    );
}

// trace: US-1917 AC1 (klinik tanpa integrasi aktif saat dijadwalkan: PT-74 [TIDAK DIKETAHUI]); jadwal tetap tersimpan
// tanpa baris outbox `order_scheduled`
#[tokio::test]
async fn scheduling_for_a_clinic_without_an_active_integration_queues_no_forwarding() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    w.order_participant(&c, b.order, "Dewi Uji", "KRY-7790", false)
        .await;
    let cs = w.admin(&["customer_service"]).await;
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": future_start()}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(w.order_status(b.order).await, "scheduled");
    assert!(w.outbox_for(b.order).await.is_empty());
}

// ------------------------------------------------------------------ perubahan jadwal (KEPUTUSAN-1791, PT-63 sebagian)

fn change_path(order: impl std::fmt::Display) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/schedule-changes")
}

fn backoffice_order_path(order: Uuid) -> String {
    format!("/backoffice/v1/corporate-orders/{order}")
}

/// Waktu mulai `days` hari dari sekarang pukul `hour`.00 WITA (UTC+8).
fn start_in(days: i64, hour: u8) -> String {
    let at = SystemClock.now() + time::Duration::days(days);
    let local = at
        .to_offset(time::macros::offset!(+8))
        .replace_time(time::Time::from_hms(hour, 0, 0).unwrap());
    local
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

fn same_instant(a: &Value, b: &str) -> bool {
    let p = |s: &str| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).unwrap()
    };
    a.as_str().map(p) == Some(p(b))
}

fn change_body(start: &str, reason: &str, expected: i64) -> Value {
    json!({"starts_at": start, "reason_code": reason, "expected_revision": expected})
}

impl World {
    async fn account_of(&self, sub: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM app.account WHERE idp_subject = $1")
            .bind(sub)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn change_rows(&self, order: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.corporate_order_schedule_change WHERE corporate_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn outbox_of_type(&self, order: Uuid, message_type: &str) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT event_id FROM app.integration_outbox \
             WHERE entity_type = 'corporate_order' AND entity_id = $1 AND message_type = $2 \
             ORDER BY created_at, id",
        )
        .bind(order)
        .bind(message_type)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Mengirim semua pesan keluar pesanan `order` berjenis `kinds` (antrean bersama tidak menyisakan baris tertunda).
    async fn deliver_all(&self, worker: &DeliveryWorker, order: Uuid, kinds: &[&str]) {
        for kind in kinds {
            for e in self.outbox_of_type(order, kind).await {
                assert_eq!(drain_until(self, worker, e).await, "delivered", "{kind}");
            }
        }
    }

    async fn forwarding_issue(&self, cs: &str, order: Uuid) -> Value {
        let r = self.get("admin", cs, &backoffice_order_path(order)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["order"]["forwarding_issue"].clone()
    }
}

fn delivery_worker(w: &World) -> DeliveryWorker {
    DeliveryWorker::new(
        w.app.clone(),
        Arc::new(SystemClock) as Arc<dyn Clock>,
        Arc::clone(&shared_port()) as Arc<dyn PartnerOutboundPort>,
        Arc::new(CorporateOrderComposer),
        DeliverySettings::adr_014().unwrap(),
    )
}

// trace: KEPUTUSAN-1791 ([USER] jawaban A: Layanan Pelanggan mengubah jadwal sesudah Terjadwal; jadwal ulang dicatat; HR
// dan peserta diberi tahu), US-1911 AC1 (HR dan peserta tertaut melihat jadwal), US-1917 AC1 (penerusan ke klinik
// terintegrasi), ADR-004 (baris baru, tanpa UPDATE), ADR-009 (E-09 tanpa teks bebas), isolasi tenant ADR-028
#[tokio::test]
async fn customer_service_reschedules_a_scheduled_order_and_hr_participants_and_the_clinic_are_told()
 {
    let w = world().await;
    let worker = delivery_worker(&w);
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c).await;
    w.integrate(b.partner).await;
    let cs = w.admin(&["customer_service"]).await;
    let moved = start_in(14, 10);
    let path = change_path(b.order);

    // Negatif status: belum Terjadwal (Menunggu pembayaran, lalu Lunas menunggu jadwal) = 409 3005 tanpa efek.
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "clinic_declined", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes",
    );
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "clinic_declined", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let participant = w.linked_patient(&c, b.order, true).await;
    let participant_account = w.account_of(&participant).await;
    let start = future_start();
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["schedule"]["revision"], json!(0));
    w.deliver_all(&worker, b.order, &["order_paid", "order_scheduled"])
        .await;
    // Dihitung sebelum perubahan jadwal: pekerja outbox test lain dapat mengirim `order_rescheduled` pesanan ini lebih
    // dulu, sehingga hitungan sesudah perubahan tidak stabil.
    let e17_before = w.e17_of(b.order).await.len();

    // Negatif peran: Keuangan, Verifikator, Super Admin 403; token HR 401; pesanan tidak ada/ID rusak 404.
    for roles in [&["finance"][..], &["super_admin"][..], &["verifier"][..]] {
        let s = w.admin(roles).await;
        let r = w
            .post(
                "admin",
                &s,
                &path,
                &change_body(&moved, "clinic_declined", 0),
            )
            .await;
        assert_eq!(
            (r.status, rc(&r)),
            (403, "2003".into()),
            "{roles:?} {}",
            r.body
        );
    }
    let r = w
        .post(
            "korporat",
            &c.hr,
            &path,
            &change_body(&moved, "clinic_declined", 0),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let r = w
            .post(
                "admin",
                &cs,
                &change_path(&id),
                &change_body(&moved, "clinic_declined", 0),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    }
    // Negatif isian: waktu lampau, sama dengan jadwal berlaku, revisi negatif; sebab tidak dikenal, field kurang/lebih.
    for (bad, field) in [
        (
            change_body("2020-01-01T09:00:00+08:00", "clinic_declined", 0),
            "starts_at",
        ),
        (change_body(&start, "clinic_declined", 0), "starts_at"),
        (
            change_body(&moved, "clinic_declined", -1),
            "expected_revision",
        ),
    ] {
        let r = w.post("admin", &cs, &path, &bad).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{bad} {}", r.body);
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            json!(field),
            "{bad}"
        );
    }
    for bad in [
        change_body(&moved, "other", 0),
        json!({"starts_at": moved, "reason_code": "company_request"}),
        json!({"starts_at": moved, "reason_code": "company_request", "expected_revision": 0, "reason": "teks"}),
        json!({"starts_at": "besok", "reason_code": "company_request", "expected_revision": 0}),
    ] {
        let r = w.post("admin", &cs, &path, &bad).await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{bad} {}", r.body);
    }
    // Revisi dari masa depan: 409 3005 tanpa efek.
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "clinic_declined", 1),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.change_rows(b.order).await, 0);

    // Perubahan: revisi 1, status tetap Terjadwal, jadwal baru di zona klinik.
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "clinic_declined", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/schedule-changes",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], json!("scheduled"));
    assert_eq!(d["schedule"]["revision"], json!(1));
    assert!(same_instant(&d["schedule"]["starts_at"], &moved), "{d}");
    assert_eq!(d["schedule"]["time_zone"], json!("Asia/Makassar"));
    assert!(d["schedule"]["changed_at"].is_string());
    assert_eq!(w.order_status(b.order).await, "scheduled");
    assert_eq!(w.change_rows(b.order).await, 1);

    // Pemutaran ulang idempoten: permintaan sama persis = 200 jadwal sama, tanpa baris, pesan, atau audit baru.
    let replay = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "clinic_declined", 0),
        )
        .await;
    assert_eq!(
        (replay.status, rc(&replay)),
        (200, "0000".into()),
        "{}",
        replay.body
    );
    assert_eq!(replay.json()["data"]["schedule"], d["schedule"]);
    assert_eq!(w.change_rows(b.order).await, 1);
    // Bukan pemutaran ulang (sebab lain dengan revisi usang): 3005.
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&moved, "company_request", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(
        w.outbox_of_type(b.order, "order_rescheduled").await.len(),
        1
    );

    // HR: jadwal baru dan perubahan tanpa sebab; HR perusahaan lain 404 yang sama dengan tidak ada.
    let r = w.get("korporat", &c.hr, &order_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let hr = r.json()["data"].clone();
    assert_eq!(hr["status"], json!("scheduled"));
    assert!(same_instant(&hr["schedule"]["starts_at"], &moved), "{hr}");
    assert_eq!(hr["schedule"]["revision"], json!(1));
    let changes = hr["schedule_changes"].as_array().unwrap().clone();
    assert_eq!(changes.len(), 1, "{hr}");
    assert_eq!(changes[0]["revision"], json!(1));
    assert!(same_instant(&changes[0]["previous_starts_at"], &start));
    assert!(same_instant(&changes[0]["starts_at"], &moved));
    assert!(changes[0].get("reason_code").is_none(), "{hr}");
    assert!(
        !r.body.contains("clinic_declined"),
        "sebab perubahan adalah catatan internal"
    );
    let r = w.get("korporat", &other.hr, &order_path(b.order)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()));

    // Backoffice: perubahan beserta sebabnya.
    let r = w.get("admin", &cs, &backoffice_order_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let bo = r.json()["data"].clone();
    assert_eq!(
        bo["schedule_changes"][0]["reason_code"],
        json!("clinic_declined")
    );
    assert_eq!(bo["schedule"]["revision"], json!(1));
    assert!(same_instant(&bo["order"]["schedule_starts_at"], &moved));

    // Peserta tertaut melihat jadwal baru dan menerima notifikasi (email + di dalam aplikasi).
    let r = w.get("pasien", &participant, SERVICES_PATH).await;
    let items = r.json()["data"]["items"].clone();
    assert!(
        same_instant(&items[0]["schedule"]["starts_at"], &moved),
        "{items}"
    );
    assert_eq!(items[0]["schedule"]["revision"], json!(1));
    let inbox: Vec<(String, Option<String>, Option<Uuid>)> = sqlx::query_as(
        "SELECT event_type, target_type, target_id FROM app.in_app_notification \
          WHERE recipient_account_id = $1 ORDER BY created_at, id",
    )
    .bind(participant_account)
    .fetch_all(&w.app)
    .await
    .unwrap();
    // Jadwal pertama (KEPUTUSAN-1809) lalu perubahan jadwal: masing-masing satu notifikasi.
    assert_eq!(
        inbox,
        vec![
            (
                "corporate_service_scheduled".to_string(),
                Some("corporate_service".to_string()),
                Some(b.order)
            ),
            (
                "corporate_service_rescheduled".to_string(),
                Some("corporate_service".to_string()),
                Some(b.order)
            )
        ]
    );
    let patient_mail: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app.job WHERE dedupe_key = $1")
            .bind(format!(
                "notification_email:corporate_service_rescheduled:{}:{}",
                b.order, participant_account
            ))
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(patient_mail, 1);
    // HR aktif: satu email per HR; payload hanya kode dan ID (tanpa jadwal atau sebab).
    let hr_jobs: Vec<String> =
        sqlx::query_scalar("SELECT payload::text FROM app.job WHERE dedupe_key = $1")
            .bind(format!(
                "notification_corporate_email:corporate_order_rescheduled:{}:{}",
                b.order, c.hr_account
            ))
            .fetch_all(&w.app)
            .await
            .unwrap();
    assert_eq!(hr_jobs.len(), 1);
    assert!(!hr_jobs[0].contains("clinic_declined") && !hr_jobs[0].contains("Makassar"));

    // Klinik terintegrasi: `order_rescheduled` berisi jadwal berlaku, revisi, dan data peserta minimal; E-17 tercatat.
    let event = w.outbox_of_type(b.order, "order_rescheduled").await[0];
    assert_eq!(drain_until(&w, &worker, event).await, "delivered");
    let sent: Vec<Value> = shared_port()
        .sent
        .lock()
        .unwrap()
        .iter()
        .filter(|s| s.0 == event)
        .map(|s| s.2.clone())
        .collect();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["schedule"]["revision"], json!(1));
    assert!(same_instant(&sent[0]["schedule"]["starts_at"], &moved));
    assert_eq!(sent[0]["participants"].as_array().unwrap().len(), 1);
    assert!(!sent[0].to_string().contains("clinic_declined"));
    assert_eq!(w.e17_of(b.order).await.len(), e17_before + 1);

    // Perubahan kedua dari revisi 1 (permintaan perusahaan).
    let again = start_in(21, 8);
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &change_body(&again, "company_request", 1),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["schedule"]["revision"], json!(2));
    assert_eq!(w.change_rows(b.order).await, 2);
    w.deliver_all(&worker, b.order, &["order_rescheduled"])
        .await;

    // Audit: dua E-09 corporate_order_rescheduled bertenant perusahaan, tanpa nilai mentah (nama, alamat).
    let events: Vec<Value> = w
        .events_of(b.order)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == json!("corporate_order_rescheduled"))
        .collect();
    assert_eq!(events.len(), 2, "{events:?}");
    let client = c.client.to_string();
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_09"],
        Some(&client),
        &[&c.legal_name, "Jl. Contoh Raya", "Peserta Jadwal"],
    );
}

// trace: US-1917 AC2 dan TD-740(a) (klinik menolak atau tidak menerima sampai batas waktu: pesanan ditandai untuk
// tindak lanjut Layanan Pelanggan, ADR-014 butir 4 "gagal terus 30 menit"), KEPUTUSAN-1791 (Layanan Pelanggan lalu
// mengubah jadwal; pesan perubahan yang diterima klinik menutup penanda)
#[tokio::test]
async fn an_undelivered_clinic_message_flags_the_order_until_a_later_message_is_delivered() {
    let w = world().await;
    let worker = delivery_worker(&w);
    let c = w.company().await;
    let b = w.invoice(&c).await;
    w.integrate(b.partner).await;
    let cs = w.admin(&["customer_service"]).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": future_start()}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    w.deliver_all(&worker, b.order, &["order_paid", "order_scheduled"])
        .await;
    assert!(w.forwarding_issue(&cs, b.order).await.is_null());

    // Klinik tidak menerima `order_scheduled` sampai jadwal mulai: pesan dihentikan, pesanan perlu tindak lanjut.
    let scheduled = w.outbox_of_type(b.order, "order_scheduled").await[0];
    sqlx::query("UPDATE app.integration_outbox SET status = 'abandoned' WHERE event_id = $1")
        .bind(scheduled)
        .execute(&w.app)
        .await
        .unwrap();
    assert_eq!(
        w.forwarding_issue(&cs, b.order).await,
        json!("delivery_abandoned")
    );
    // Penanda juga tampil di daftar (saringan Terjadwal; data bersama test lain, jadi dicari per halaman).
    let mut cursor: Option<String> = None;
    let found = loop {
        let list = match &cursor {
            Some(k) => {
                format!("/backoffice/v1/corporate-orders?status=scheduled&limit=100&cursor={k}")
            }
            None => "/backoffice/v1/corporate-orders?status=scheduled&limit=100".to_string(),
        };
        let r = w.get("admin", &cs, &list).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let page = r.json()["data"].clone();
        if let Some(item) = page["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["corporate_order_id"] == json!(b.order.to_string()))
        {
            break item.clone();
        }
        cursor = page["next_cursor"].as_str().map(str::to_string);
        assert!(cursor.is_some(), "pesanan tidak ditemukan di daftar");
    };
    assert_eq!(found["forwarding_issue"], json!("delivery_abandoned"));

    // Layanan Pelanggan mengubah jadwal setelah menghubungi klinik dan HR: pesan baru menunggu kirim, penanda hilang.
    let r = w
        .post(
            "admin",
            &cs,
            &change_path(b.order),
            &change_body(&start_in(10, 9), "clinic_declined", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert!(w.forwarding_issue(&cs, b.order).await.is_null());

    // Pesan perubahan gagal terus sedikitnya 30 menit (mis. klinik menolak dengan 4xx): perlu tindak lanjut.
    let rescheduled = w.outbox_of_type(b.order, "order_rescheduled").await[0];
    sqlx::query(
        // `available_at` dimajukan agar worker pengiriman test lain di biner ini tidak mengambil pesan ini; `status`
        // dipaksa `pending` karena worker itu bisa saja sudah mengirimnya sebelum baris ini berjalan.
        "UPDATE app.integration_outbox SET status = 'pending', first_failed_at = now() - interval '31 minutes', \
         available_at = now() + interval '1 day' WHERE event_id = $1",
    )
    .bind(rescheduled)
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        w.forwarding_issue(&cs, b.order).await,
        json!("delivery_failing")
    );

    // Pesan akhirnya diterima klinik: penanda hilang; antrean bersama tidak menyisakan baris tertunda.
    sqlx::query("UPDATE app.integration_outbox SET available_at = now() WHERE event_id = $1")
        .bind(rescheduled)
        .execute(&w.app)
        .await
        .unwrap();
    assert_eq!(drain_until(&w, &worker, rescheduled).await, "delivered");
    assert!(w.forwarding_issue(&cs, b.order).await.is_null());
}

// trace: KEPUTUSAN-1791 (klinik tanpa integrasi aktif: perubahan jadwal tetap tersimpan tanpa baris outbox; Layanan
// Pelanggan menghubungi klinik secara manual), PT-74
#[tokio::test]
async fn rescheduling_for_a_clinic_without_an_active_integration_queues_no_forwarding() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    let cs = w.admin(&["customer_service"]).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": future_start()}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &change_path(b.order),
            &change_body(&start_in(12, 13), "company_request", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["schedule"]["revision"], json!(1));
    assert!(w.outbox_for(b.order).await.is_empty());
    let r = w.get("admin", &cs, &backoffice_order_path(b.order)).await;
    let d = r.json()["data"].clone();
    assert_eq!(
        d["order"]["partner_integration"]["forwarded_automatically"],
        json!(false)
    );
    assert!(d["order"]["forwarding_issue"].is_null());
}

// ------------------------------------------------------------------ jadwal di Beranda dan daftar pesanan HR (TD-572, TD-351)

const HOME_PATH: &str = "/v1/corporate/home-summary";
const ORDERS_PATH: &str = "/v1/corporate/orders?limit=100";

impl World {
    /// Pesanan lunas lewat jalur sungguhan lalu dijadwalkan Layanan Pelanggan lewat API pada `start`.
    async fn scheduled_at(&self, c: &Company, cs: &str, start: &str) -> Billed {
        let b = self.invoice(c).await;
        assert_eq!(
            self.pay(c, &b).await,
            ProcessOutcome::Delivered {
                channel: "corporate",
                outcome: SinkOutcome::Applied
            }
        );
        let r = self
            .put(
                "admin",
                cs,
                &schedule_path(b.order),
                &json!({"starts_at": start}),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
        b
    }

    /// Pesanan lunas menjadi Terjadwal dengan saat mulai `secs_from_today` detik sesudah awal hari ini WITA. Jalur API menolak
    /// waktu lampau, jadi transisi dan jadwal ditulis langsung dengan bentuk yang sama dengan `schedule.rs` (penjaga
    /// `tg_co_schedule_*` tetap berlaku: pesanan Terjadwal dan invoice Lunas). Pola `corporate_attendance.rs`.
    async fn scheduled_directly(&self, c: &Company, cs: &str, secs_from_today: f64) -> Billed {
        let b = self.invoice(c).await;
        assert_eq!(
            self.pay(c, &b).await,
            ProcessOutcome::Delivered {
                channel: "corporate",
                outcome: SinkOutcome::Applied
            }
        );
        let admin = self.account_of(cs).await;
        let mut tx = self.app.begin().await.unwrap();
        let version: i32 = sqlx::query_scalar(
            "SELECT version FROM app.corporate_order_state WHERE corporate_order_id = $1 FOR UPDATE",
        )
        .bind(b.order)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, 'paid_awaiting_schedule', 'scheduled', 'rs_admin', $4, $5)",
        )
        .bind(new_id())
        .bind(b.order)
        .bind(version + 1)
        .bind(admin)
        .bind(new_id())
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_order_state SET status = 'scheduled', version = $2, updated_at = now() \
             WHERE corporate_order_id = $1",
        )
        .bind(b.order)
        .bind(version + 1)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_schedule \
                 (id, created_by, corporate_order_id, corporate_client_id, starts_at, time_zone) \
             VALUES ($1, $2, $3, $4, \
                     (date_trunc('day', now() AT TIME ZONE 'Asia/Makassar') AT TIME ZONE 'Asia/Makassar') \
                       + make_interval(secs => $5), 'Asia/Makassar')",
        )
        .bind(new_id())
        .bind(admin)
        .bind(b.order)
        .bind(c.client)
        .bind(secs_from_today)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        b
    }
}

/// Awal hari ini di WITA (hari pelaksanaan sedang berjalan, waktu mulai sudah lewat).
const TODAY_START_WITA: f64 = 0.0;
/// Detik terakhir kemarin di WITA (hari pelaksanaan sudah lewat).
const YESTERDAY_END_WITA: f64 = -1.0;

fn ids(items: &Value) -> Vec<String> {
    items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["corporate_order_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: TD-572 (jadwal terdekat Beranda, KEPUTUSAN-1439), TD-351/TD-573 (kolom Pelaksanaan daftar pesanan HR), AB-40
// (zona lokasi), KEPUTUSAN-1791 (jadwal berlaku sesudah perubahan), ADR-028 butir 1 (KU-03: perusahaan lain tidak
// terlihat dan tidak terhitung)
#[tokio::test]
async fn hr_home_and_order_list_show_the_effective_schedule_of_the_callers_orders_only() {
    let w = world().await;
    let cs = w.admin(&["customer_service"]).await;
    let a = w.company().await;
    let other = w.company().await;

    let far = w.scheduled_at(&a, &cs, &start_in(30, 9)).await;
    let near = w.scheduled_at(&a, &cs, &start_in(10, 9)).await;
    // Dijadwalkan 3 hari lagi lalu dipindah ke 20 hari lagi: yang berlaku jadwal sesudah perubahan.
    let moved = w.scheduled_at(&a, &cs, &start_in(3, 9)).await;
    let moved_to = start_in(20, 13);
    let r = w
        .post(
            "admin",
            &cs,
            &change_path(moved.order),
            &change_body(&moved_to, "company_request", 0),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    let today = w.scheduled_directly(&a, &cs, TODAY_START_WITA).await;
    let past = w.scheduled_directly(&a, &cs, YESTERDAY_END_WITA).await;
    let waiting = w.invoice(&a).await;
    assert_eq!(
        w.pay(&a, &waiting).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let unpaid = w.invoice(&a).await;
    let foreign = w.scheduled_at(&other, &cs, &start_in(1, 9)).await;

    // Beranda: hari ini (sudah mulai) tetap tampil sampai hari itu berakhir; kemarin tidak; terdekat dulu, maks. 3.
    let r = w.get("korporat", &a.hr, HOME_PATH).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", HOME_PATH);
    let up = r.json()["data"]["upcoming_schedules"].clone();
    assert_eq!(up["count"], json!(4), "{up}");
    assert_eq!(
        ids(&up["items"]),
        vec![
            today.order.to_string(),
            near.order.to_string(),
            moved.order.to_string()
        ]
    );
    let third = &up["items"][2];
    assert!(same_instant(&third["starts_at"], &moved_to), "{third}");
    assert_eq!(third["time_zone"], json!("Asia/Makassar"));
    assert_eq!(third["service_name"], json!("Paket MCU Jadwal"));
    assert_eq!(third["location_kind"], json!("partner_site"));
    assert_eq!(third["participant_count"], json!(10));
    for leak in [
        foreign.order.to_string(),
        far.order.to_string(),
        past.order.to_string(),
        other.legal_name.clone(),
    ] {
        assert!(!r.body.contains(&leak), "{leak}");
    }
    for forbidden in [
        "location_address",
        "full_name",
        "email",
        "birth_date",
        "attendance",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}");
    }

    // Daftar pesanan: jadwal berlaku per pesanan; belum dijadwalkan = kosong; perusahaan lain tidak ada.
    let r = w.get("korporat", &a.hr, ORDERS_PATH).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].clone();
    let by_id = |id: Uuid| {
        items
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["corporate_order_id"] == json!(id.to_string()))
            .cloned()
            .unwrap_or_else(|| panic!("pesanan {id} tidak ada di daftar"))
    };
    let m = by_id(moved.order);
    assert!(same_instant(&m["schedule_starts_at"], &moved_to), "{m}");
    assert_eq!(m["schedule_time_zone"], json!("Asia/Makassar"));
    assert!(same_instant(
        &by_id(near.order)["schedule_starts_at"],
        &start_in(10, 9)
    ));
    // Jadwal yang sudah lewat tetap tampil di daftar (riwayat pelaksanaan); hanya Beranda yang menyaringnya.
    assert!(by_id(past.order)["schedule_starts_at"].is_string());
    for id in [waiting.order, unpaid.order] {
        let i = by_id(id);
        assert!(i["schedule_starts_at"].is_null(), "{i}");
        assert!(i["schedule_time_zone"].is_null(), "{i}");
    }
    assert!(!r.body.contains(&foreign.order.to_string()));

    // Perusahaan lain hanya melihat jadwalnya sendiri.
    let r = w.get("korporat", &other.hr, HOME_PATH).await;
    let up = r.json()["data"]["upcoming_schedules"].clone();
    assert_eq!(up["count"], json!(1), "{}", r.body);
    assert_eq!(ids(&up["items"]), vec![foreign.order.to_string()]);
    for id in [today.order, near.order, moved.order] {
        assert!(!r.body.contains(&id.to_string()));
    }
}

// ------------------------------------------------------------------ pemberitahuan jadwal pertama (KEPUTUSAN-1809)

/// Pengirim email tiruan: mencatat penerima dan email yang dirender.
#[derive(Default)]
struct FakeMail {
    sent: Mutex<Vec<(String, RenderedEmail)>>,
}

impl MailSender for FakeMail {
    fn send<'a>(&'a self, to: &'a Sensitive<String>, mail: &'a RenderedEmail) -> MailFuture<'a> {
        Box::pin(async move {
            self.sent
                .lock()
                .unwrap()
                .push((to.expose().clone(), mail.clone()));
            Ok(())
        })
    }
}

fn mail_branding() -> Branding {
    Branding {
        app_link: AppLink::new("https://app.example.test/buka").unwrap(),
        support: SupportContact::new("bantuan@example.test").unwrap(),
    }
}

impl World {
    /// Job email (pasien dan HR) yang kunci deduplikasinya menunjuk pesanan `order`: (kunci, status, payload).
    async fn notice_jobs(&self, order: Uuid) -> Vec<(String, String, Value)> {
        sqlx::query_as(
            "SELECT dedupe_key, status, payload FROM app.job \
              WHERE job_type IN ('notification_email', 'notification_corporate_email') \
                AND dedupe_key LIKE '%:' || $1 || ':%' ORDER BY dedupe_key",
        )
        .bind(order.to_string())
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn inbox_of(&self, account: Uuid) -> Vec<(String, Option<String>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT event_type, target_type, target_id FROM app.in_app_notification \
              WHERE recipient_account_id = $1 ORDER BY created_at, id",
        )
        .bind(account)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn job_status(&self, key: &str) -> String {
        sqlx::query_scalar("SELECT status FROM app.job WHERE dedupe_key = $1")
            .bind(key)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }
}

/// Tanpa nominal: tidak ada "rp" yang diikuti angka atau spasi/titik.
fn has_amount(text: &str) -> bool {
    let hay = text.to_lowercase();
    hay.as_bytes().windows(3).any(|w| {
        w[0] == b'r' && w[1] == b'p' && (w[2].is_ascii_digit() || w[2] == b' ' || w[2] == b'.')
    })
}

// trace: US-1911 AC1 (HR dan peserta tertaut diberi tahu tanggal, jam dalam zona waktu lokasi AB-40; layanan hanya untuk
// HR, email peserta tanpa nama layanan mengikuti preseden US-1908),
// `[USER]` KEPUTUSAN-1809 (HR email; peserta tertaut email + di dalam aplikasi; pola KEPUTUSAN-1799), ADR-009 butir 2
// (dijadwalkan di transaksi beraudit penetapan jadwal), AB-73 (tanpa nominal dan catatan internal), isolasi tenant
// ADR-028. Negatif: penetapan ulang 3005 tidak menambah pemberitahuan; peserta yang menolak undangan, peserta pesanan
// perusahaan lain, dan HR perusahaan lain tidak diberi tahu.
#[tokio::test]
async fn the_first_schedule_notifies_hr_and_linked_participants_once_with_service_and_local_time() {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let b = w.invoice(&c).await;
    let ob = w.invoice(&other).await;
    // Klinik tanpa integrasi aktif: tanpa baris outbox, sehingga test ini tidak menjalankan pekerja outbox bersama.
    let cs = w.admin(&["customer_service"]).await;
    assert_eq!(
        w.pay(&c, &b).await,
        ProcessOutcome::Delivered {
            channel: "corporate",
            outcome: SinkOutcome::Applied
        }
    );
    let linked = w.linked_patient(&c, b.order, true).await;
    let linked_account = w.account_of(&linked).await;
    let declined = w.linked_patient(&c, b.order, false).await;
    let declined_account = w.account_of(&declined).await;
    let stranger = w.linked_patient(&other, ob.order, true).await;
    let stranger_account = w.account_of(&stranger).await;
    assert!(w.notice_jobs(b.order).await.is_empty());

    let start = future_start();
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);

    // Penetapan ulang (klik ganda, kirim ulang): 3005, transaksi batal, tanpa pemberitahuan tambahan.
    let r = w
        .put(
            "admin",
            &cs,
            &schedule_path(b.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);

    // Tepat satu email HR (perusahaan pemilik) dan satu email peserta tertaut; payload hanya kode dan ID.
    let patient_key = format!(
        "notification_email:corporate_service_scheduled:{}:{}",
        b.order, linked_account
    );
    let hr_key = format!(
        "notification_corporate_email:corporate_order_scheduled:{}:{}",
        b.order, c.hr_account
    );
    let jobs = w.notice_jobs(b.order).await;
    let keys: Vec<&str> = jobs.iter().map(|j| j.0.as_str()).collect();
    let mut expected = vec![hr_key.as_str(), patient_key.as_str()];
    expected.sort_unstable();
    assert_eq!(keys, expected, "{jobs:?}");
    for (_, _, payload) in &jobs {
        assert_eq!(payload["subject_id"], json!(b.order.to_string()));
        let text = payload.to_string();
        assert!(
            !text.contains("Makassar") && !text.contains("Paket MCU") && !text.contains("starts"),
            "{text}"
        );
    }
    let hr_payload = &jobs.iter().find(|j| j.0 == hr_key).unwrap().2;
    assert_eq!(
        hr_payload["corporate_client_id"],
        json!(c.client.to_string())
    );

    // Di dalam aplikasi: hanya peserta tertaut, satu baris menuju layanan korporatnya.
    assert_eq!(
        w.inbox_of(linked_account).await,
        vec![(
            "corporate_service_scheduled".to_string(),
            Some("corporate_service".to_string()),
            Some(b.order)
        )]
    );
    assert!(w.inbox_of(declined_account).await.is_empty());
    assert!(w.inbox_of(stranger_account).await.is_empty());
    for account in [declined_account, stranger_account, other.hr_account] {
        let n: i64 =
            sqlx::query_scalar("SELECT count(*) FROM app.job WHERE dedupe_key LIKE '%:' || $1")
                .bind(account.to_string())
                .fetch_one(&w.app)
                .await
                .unwrap();
        assert_eq!(n, 0, "{account}");
    }

    // Pekerja email: layanan dan jam dalam zona lokasi (WITA), tanpa nominal, alamat, atau nama perusahaan peserta.
    let mail = Arc::new(FakeMail::default());
    let clock = Arc::new(SystemClock) as Arc<dyn Clock>;
    let patient_jobs = NotificationJobs::new(
        w.app.clone(),
        Arc::new(IdentityRecipientDirectory::new(w.app.clone())),
        Arc::new(PatientReceiptSource::new(w.app.clone())),
        mail.clone(),
        mail_branding(),
        Arc::clone(&clock),
        worker_config().unwrap(),
    );
    let hr_jobs = CorporateNotificationJobs::new(
        w.app.clone(),
        Arc::new(CorporateHrRecipientDirectory::new(w.app.clone())),
        mail.clone(),
        mail_branding(),
        Arc::clone(&clock),
        corporate_worker_config().unwrap(),
    );
    // Antrean job dipakai bersama test lain; klaim diurutkan menurut `run_at`, jadi job milik test ini dimajukan agar
    // diambil lebih dulu (pola corporate_access_recovery_staff.rs).
    for key in [&patient_key, &hr_key] {
        sqlx::query("UPDATE app.job SET run_at = '2000-01-01T00:00:00Z' WHERE dedupe_key = $1 AND status = 'queued'")
            .bind(key)
            .execute(&w.app)
            .await
            .unwrap();
    }
    for _ in 0..50 {
        if w.job_status(&patient_key).await != "queued" && w.job_status(&hr_key).await != "queued" {
            break;
        }
        patient_jobs.round().await.unwrap();
        hr_jobs.round().await.unwrap();
    }
    assert_eq!(w.job_status(&patient_key).await, "succeeded");
    assert_eq!(w.job_status(&hr_key).await, "succeeded");
    let local = time::OffsetDateTime::parse(&start, &time::format_description::well_known::Rfc3339)
        .unwrap()
        .to_offset(time::macros::offset!(+8));
    let months = [
        "Januari",
        "Februari",
        "Maret",
        "April",
        "Mei",
        "Juni",
        "Juli",
        "Agustus",
        "September",
        "Oktober",
        "November",
        "Desember",
    ];
    let when = format!(
        "Waktu: {} {} {} 09.00 WITA",
        local.day(),
        months[usize::from(u8::from(local.month())) - 1],
        local.year()
    );
    let sent = mail.sent.lock().unwrap().clone();
    let to_patient: Vec<&RenderedEmail> = sent
        .iter()
        .filter(|s| s.0 == format!("{linked}@example.com"))
        .map(|s| &s.1)
        .collect();
    // HR juga menerima email invoice dari pelunasan: hanya email penjadwalan yang diperiksa.
    let to_hr: Vec<&RenderedEmail> = sent
        .iter()
        .filter(|s| {
            s.0 == format!("{}@example.com", c.hr)
                && s.1.subject == "Pesanan layanan korporat Anda sudah dijadwalkan"
        })
        .map(|s| &s.1)
        .collect();
    assert_eq!((to_patient.len(), to_hr.len()), (1, 1));
    assert_eq!(
        to_patient[0].subject,
        "Layanan korporat Anda sudah dijadwalkan"
    );
    assert_eq!(
        to_hr[0].subject,
        "Pesanan layanan korporat Anda sudah dijadwalkan"
    );
    for m in [to_patient[0], to_hr[0]] {
        assert!(m.text.contains(&when), "{when}\n{}", m.text);
        assert!(!has_amount(&m.text), "{}", m.text);
        let hay = m.text.to_lowercase();
        for banned in ["1.221.000", "jl. contoh raya", "invoice"] {
            assert!(!hay.contains(banned), "{banned}");
        }
    }
    // Nama layanan hanya di email HR; email peserta tanpa nama layanan atau istilah kesehatan (preseden US-1908).
    assert!(
        to_hr[0].text.contains("Layanan: Paket MCU Jadwal\r\n"),
        "{}",
        to_hr[0].text
    );
    for word in ["Layanan:", "Paket MCU", "MCU"] {
        assert!(!to_patient[0].text.contains(word), "{word}");
        assert!(!to_patient[0].html.contains(word), "{word}");
    }
    assert!(!to_patient[0].text.contains(&c.legal_name));
    assert!(
        !sent.iter().any(|s| s.0 == format!("{declined}@example.com")
            || s.0 == format!("{stranger}@example.com")
            || s.0 == format!("{}@example.com", other.hr))
    );
    assert!(w.outbox_for(b.order).await.is_empty());
}
