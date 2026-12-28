//! US-1925 "Catatan penyelesaian kasus khusus dan penutupan manual pesanan" (CR-057 Paket 5B): T1 uang (ADR-015,
//! ADR-036 butir 8), enkripsi (ADR-013), berkas (ADR-018), audit (ADR-009), isolasi tenant (ADR-028). Proses `api`
//! lengkap (router produksi) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan
//! SeaweedFS efemeral (Docker). Pelunasan memakai jalur sungguhan CR-057 Paket 3 (HR membayar lewat API, DOKU tiruan,
//! notifikasi diproses penerima kanal korporat; fixture disalin dari `corporate_order_schedule.rs`). Data sintetis.
//!
//! Positif: Keuangan mencatat catatan penyelesaian beserta bukti (AC1), Keuangan lain menyetujui (AC2), pembalik
//! merujuk catatan asal (AC4), bukti dibuka lewat URL berumur pendek dengan E-05 (AC3); pengajuan penutupan (AC5)
//! disetujui Keuangan lain: pesanan "Ditutup manual" dengan pelaku penyetuju, invoice tetap Lunas, pesan ke klinik di
//! outbox, email HR terjadwal, E-08 dan E-09 bertenant (AC6); HR melihat status tanpa alasan, pesanan tidak dapat
//! dijadwalkan atau dibatalkan (AC9).
//!
//! Negatif: pencatat/pengaju memutuskan sendiri `3147`; bukan Keuangan (termasuk Super Admin) `403`; alasan kosong atau
//! lebih dari 1.000 karakter `1001`; pesanan Menunggu pembayaran atau sudah Ditutup manual `3156`; pengajuan kedua
//! `3157`; status berubah di antara pengajuan dan persetujuan `3156` tanpa efek (AC8); keputusan kedua `3005`; pembalik
//! atas catatan yang belum disetujui atau pembalik kedua `3005`; ringkasan dan alasan tidak tersimpan sebagai teks
//! terbuka dan tidak masuk audit.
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

use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use crypto::{Keyring, KeyringConfig, System};
use files::{SeaweedFs, png, random_hex};
use foundation::{Clock, Idr, Sensitive, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    BankAccount, CorporateBilling, CorporatePaymentSink, CorporatePayments,
};
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PaymentGateway,
    PaymentInstruction, ProcessOutcome,
};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

const TEST_ACCOUNT: &str = "0000054321";
const INVOICE_TOTAL: i64 = 1_221_000;
/// Waktu berlaku tetap tarif QRIS uji (sama dengan `corporate_gateway_payments.rs`; baris bersama idempoten).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
const NOTES: &str = "/backoffice/v1/manual-settlement-notes";
const CASES: &str = "/backoffice/v1/manual-settlement-cases";
const CLOSURES: &str = "/backoffice/v1/corporate-order-manual-closures";
const SLOTS: &str = "/backoffice/v1/bank-transfer-proof-upload-slots";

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
    _sw: SeaweedFs,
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
    number: String,
    partner: Uuid,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await;
    sw.create_other_buckets(&storage).await;
    let files = Arc::new(storage);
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
        "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from) \
         VALUES ($1, 'payment_fee', 'taxable', now()) \
         ON CONFLICT (fee_kind, effective_from) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .execute(&app)
    .await
    .unwrap();
    let keys = TestKeys::generate();
    let keyring = Keyring::new(
        TestKek,
        KeyringConfig {
            system: System::RuangSehat,
            cache_ttl: time::Duration::minutes(5),
            cache_capacity: 64,
        },
        Arc::new(SystemClock) as Arc<dyn Clock>,
    )
    .unwrap();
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
    )
    .with_manual_settlement(Arc::new(keyring));
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        _sw: sw,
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

fn uuid(v: &Value) -> Uuid {
    v.as_str().unwrap().parse().unwrap()
}

fn invoice_suffix() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn future_start() -> String {
    let at = SystemClock.now() + time::Duration::days(7);
    let local = at
        .to_offset(time::macros::offset!(+8))
        .replace_time(time::macros::time!(9:00));
    local
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

impl World {
    fn bearer(&self, realm: &str, sub: &str) -> String {
        let t = match realm {
            "admin" => token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub),
            _ => token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub),
        };
        format!("Authorization: Bearer {t}")
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer("admin", sub)]).await
    }

    async fn post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer("admin", sub)], body).await
    }

    async fn hr_get(&self, c: &Company, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer("korporat", &c.hr)]).await
    }

    async fn hr_post(&self, c: &Company, path: &str, body: &Value) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            path,
            &[&self.bearer("korporat", &c.hr)],
            body,
        )
        .await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan (ID akun, subjek token).
    async fn admin(&self, roles: &[&str]) -> (Uuid, String) {
        let id = new_id();
        let sub = format!("uji-tutup-{}", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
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
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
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

    async fn company(&self) -> Company {
        let client = new_id();
        let legal_name = format!("PT Tutup Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Tutup No. 1', '0210000000', 'active', 'self_registered')",
        )
        .bind(client)
        .bind(&legal_name)
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-tutup-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
        )
        .bind(hr_account)
        .bind(&hr)
        .bind(format!("{hr}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        )
        .bind(new_id())
        .bind(hr_account)
        .bind(client)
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

    /// Pesanan Menunggu pembayaran + invoice Terbit Rp1.221.000 di klinik yang siap dibayar lewat gateway (pola
    /// `corporate_order_schedule.rs`).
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
        let number: String =
            sqlx::query_scalar("SELECT invoice_number FROM app.b2b_invoice WHERE id = $1")
                .bind(invoice)
                .fetch_one(&self.app)
                .await
                .unwrap();
        Billed {
            order,
            invoice,
            number,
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

    /// HR membayar invoice dengan QRIS lewat API, lalu notifikasi berhasil diproses (pesanan "Lunas, menunggu jadwal").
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
            .hr_post(
                c,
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
        sqlx::query(
            "INSERT INTO app.payment_gateway_notification \
                 (id, gateway_event_id, event_type, gateway_payment_ref, amount_idr, payload_sanitized) \
             VALUES ($1, $2, 'payment_succeeded', $3, $4, '{}'::jsonb)",
        )
        .bind(id)
        .bind(format!("doku:{}", new_id()))
        .bind(reference)
        .bind(INVOICE_TOTAL)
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

    /// Pesanan Lunas, menunggu jadwal milik `c`.
    async fn paid(&self, c: &Company) -> Billed {
        let b = self.invoice(c).await;
        self.pay(c, &b).await;
        assert_eq!(self.order_state(b.order).await.0, "paid_awaiting_schedule");
        b
    }

    async fn order_state(&self, order: Uuid) -> (String, i32) {
        sqlx::query_as(
            "SELECT status, version FROM app.corporate_order_state WHERE corporate_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn invoice_state(&self, invoice: Uuid) -> (String, i32) {
        sqlx::query_as(
            "SELECT status, version FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
        )
        .bind(invoice)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn last_order_actor(&self, order: Uuid) -> (String, Option<Uuid>) {
        sqlx::query_as(
            "SELECT actor_type, actor_account_id FROM app.corporate_order_status_event \
             WHERE corporate_order_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn outbox_types(&self, order: Uuid) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT message_type FROM app.integration_outbox \
             WHERE entity_type = 'corporate_order' AND entity_id = $1 ORDER BY message_type",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn count(&self, sql: &'static str, id: Uuid) -> i64 {
        sqlx::query_scalar(sql)
            .bind(id)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Bukti diunggah lewat slot bukti transfer Keuangan; mengembalikan ID slot.
    async fn evidence(&self, finance: &str) -> String {
        let bytes = png(16, 16);
        let r = self
            .post(
                finance,
                SLOTS,
                &json!({"content_type": "image/png", "size_bytes": bytes.len()}),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
        let instruction = UploadInstruction::Post {
            url: d["url"].as_str().unwrap().to_string(),
            fields: d["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["value"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
        };
        let provider = files::upload(&instruction, &bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    /// Event audit outbox untuk objek `id` (urut waktu).
    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

// trace: US-1925 AC5, AC6, AC7, AC9 (penutupan manual empat mata; invoice tetap Lunas; klinik dan HR diberi tahu; HR
// tanpa alasan; tidak dapat dijadwalkan atau dibatalkan)
#[tokio::test]
async fn approved_manual_closure_closes_the_order_and_leaves_the_invoice_paid() {
    let w = world().await;
    let c = w.company().await;
    let b = w.invoice(&c).await;
    w.integrate(b.partner).await;
    let unpaid = w.invoice(&c).await;
    let (_, f1) = w.admin(&["finance"]).await;
    let (f2_id, f2) = w.admin(&["finance"]).await;
    let (_, cs) = w.admin(&["customer_service"]).await;
    let (_, sa) = w.admin(&["super_admin"]).await;
    w.pay(&c, &b).await;
    assert_eq!(w.order_state(b.order).await.0, "paid_awaiting_schedule");
    let invoice_before = w.invoice_state(b.invoice).await;
    assert_eq!(invoice_before.0, "paid");
    let reason = format!(
        "Klinik tidak dapat melaksanakan, dana dikembalikan di luar aplikasi {}",
        random_hex(4)
    );

    // AC7: bukan Keuangan (termasuk Super Admin) 403 tanpa efek; alasan kosong atau >1.000 karakter 1001.
    for who in [&cs, &sa] {
        let r = w
            .post(
                who,
                CLOSURES,
                &json!({"invoice_number": b.number, "reason": reason}),
            )
            .await;
        assert_eq!(r.status, 403, "{}", r.body);
    }
    for bad in [String::new(), "   ".into(), "a".repeat(1001)] {
        let r = w
            .post(
                &f1,
                CLOSURES,
                &json!({"invoice_number": b.number, "reason": bad}),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    }
    common::assert_gagal("POST", "/backoffice/v1/corporate-order-manual-closures");
    // AC8: pesanan Menunggu pembayaran 3156.
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": unpaid.number, "reason": reason}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3156".into()), "{}", r.body);
    assert_eq!(
        w.count(
            "SELECT count(*) FROM app.corporate_order_manual_closure WHERE corporate_order_id = $1",
            b.order
        )
        .await,
        0
    );

    // AC5: pengajuan menunggu persetujuan; status pesanan belum berubah.
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": b.number, "reason": reason}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/corporate-order-manual-closures");
    let closure = uuid(&r.json()["data"]["id"]);
    assert_eq!(r.json()["data"]["status"], json!("pending_approval"));
    assert_eq!(w.order_state(b.order).await.0, "paid_awaiting_schedule");
    // Alasan tersimpan terenkripsi, bukan teks terbuka.
    let enc: Vec<u8> = sqlx::query_scalar(
        "SELECT reason_enc FROM app.corporate_order_manual_closure WHERE id = $1",
    )
    .bind(closure)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(!String::from_utf8_lossy(&enc).contains(&reason));
    // AC8: pengajuan kedua 3157.
    let r = w
        .post(
            &f2,
            CLOSURES,
            &json!({"invoice_number": b.number, "reason": reason}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3157".into()), "{}", r.body);

    // Daftar dan detail (alasan hanya di detail, hanya Keuangan).
    let r = w.get(&f2, CLOSURES).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/corporate-order-manual-closures");
    let row = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(closure.to_string()))
        .cloned()
        .unwrap();
    assert_eq!(row["requested_by_me"], json!(false));
    assert_eq!(row["invoice_number"], json!(b.number));
    assert!(row.get("reason").is_none(), "{row}");
    let detail_path = format!("{CLOSURES}/{closure}");
    let r = w.get(&f2, &detail_path).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-order-manual-closures/{closure_id}",
    );
    assert_eq!(r.json()["data"]["reason"], json!(reason));
    let r = w.get(&cs, &detail_path).await;
    assert_eq!(r.status, 403, "{}", r.body);
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-order-manual-closures/{closure_id}",
    );

    // AC7: pengaju memutuskan sendiri 3147 tanpa efek; bukan Keuangan 403.
    let decision = format!("{CLOSURES}/{closure}/decision");
    let r = w
        .post(&f1, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-order-manual-closures/{closure_id}/decision",
    );
    let r = w
        .post(&sa, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(w.order_state(b.order).await.0, "paid_awaiting_schedule");

    // AC6: Keuangan lain menyetujui.
    let r = w
        .post(&f2, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-order-manual-closures/{closure_id}/decision",
    );
    assert_eq!(r.json()["data"]["status"], json!("approved"));
    assert_eq!(r.json()["data"]["order_status"], json!("closed_manually"));
    assert_eq!(w.order_state(b.order).await.0, "closed_manually");
    assert_eq!(
        w.last_order_actor(b.order).await,
        ("rs_admin".to_string(), Some(f2_id))
    );
    assert_eq!(w.invoice_state(b.invoice).await, invoice_before);
    assert!(
        w.outbox_types(b.order)
            .await
            .contains(&"order_cancelled".to_string())
    );
    // Pesan outbox uji tidak boleh tertinggal `pending` di database bersama: worker pengiriman di
    // `integration_gateway_outbound.rs` mengambil semua baris jatuh tempo dan hitungannya akan meleset.
    sqlx::query(
        "UPDATE app.integration_outbox SET status = 'abandoned' \
         WHERE entity_type = 'corporate_order' AND entity_id = $1",
    )
    .bind(b.order)
    .execute(&w.app)
    .await
    .unwrap();
    // Email ke HR aktif tanpa nominal: satu job per HR.
    let hr_jobs: i64 = sqlx::query_scalar("SELECT count(*) FROM app.job WHERE dedupe_key = $1")
        .bind(format!(
            "notification_corporate_email:corporate_order_closed_manually:{}:{}",
            b.order, c.hr_account
        ))
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert_eq!(hr_jobs, 1);

    // Keputusan kedua 3005; pengajuan baru atas pesanan Ditutup manual 3156.
    let r = w.post(&f2, &decision, &json!({"decision": "reject"})).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": b.number, "reason": reason}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3156".into()), "{}", r.body);

    // AC9: tidak dapat dijadwalkan atau dibatalkan; HR melihat "Ditutup manual" tanpa alasan.
    let r = common::request_json(
        w.addr,
        "PUT",
        &format!("/backoffice/v1/corporate-orders/{}/schedule", b.order),
        &[&w.bearer("admin", &cs)],
        &json!({"starts_at": future_start()}),
    )
    .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let r = w
        .hr_post(
            &c,
            &format!("/v1/corporate/orders/{}/cancel", b.order),
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.order_state(b.order).await.0, "closed_manually");
    let r = w
        .hr_get(&c, &format!("/v1/corporate/orders/{}", b.order))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["status"],
        json!("closed_manually"),
        "{}",
        r.body
    );
    assert!(!r.body.contains(&reason));
    let r = w.hr_get(&c, "/v1/corporate/orders").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.body.contains("closed_manually"), "{}", r.body);
    assert!(!r.body.contains(&reason));

    // Audit: E-08 pengajuan dan persetujuan, E-09 pesanan; bertenant, tanpa alasan atau nama perusahaan.
    let ev = w.events_of(closure).await;
    assert_eq!(
        actions(&ev),
        [
            "corporate_order_manual_closure_requested",
            "corporate_order_manual_closure_approved"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &ev,
        &["e_08"],
        Some(&c.client.to_string()),
        &[&reason, &c.legal_name],
    );
    let order_ev: Vec<Value> = w
        .events_of(b.order)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == json!("corporate_order_closed_manually"))
        .collect();
    assert_eq!(order_ev.len(), 1);
    audit_support::assert_corporate_events_clean(
        &order_ev,
        &["e_09"],
        Some(&c.client.to_string()),
        &[&reason, &c.legal_name],
    );
}

// trace: US-1925 AC6 (penolakan tidak mengubah pesanan), AC8 (status berubah di antara pengajuan dan persetujuan = 3156)
#[tokio::test]
async fn approval_is_refused_when_the_order_changed_and_rejection_leaves_it_untouched() {
    let w = world().await;
    let c = w.company().await;
    let b = w.paid(&c).await;
    let (_, f1) = w.admin(&["finance"]).await;
    let (_, f2) = w.admin(&["finance"]).await;
    let (_, cs) = w.admin(&["customer_service"]).await;
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": b.number, "reason": "Kasus diselesaikan di luar aplikasi"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let closure = uuid(&r.json()["data"]["id"]);
    // Pesanan dijadwalkan sesudah pengajuan.
    let r = common::request_json(
        w.addr,
        "PUT",
        &format!("/backoffice/v1/corporate-orders/{}/schedule", b.order),
        &[&w.bearer("admin", &cs)],
        &json!({"starts_at": future_start()}),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let before = w.order_state(b.order).await;
    assert_eq!(before.0, "scheduled");
    let decision = format!("{CLOSURES}/{closure}/decision");
    let r = w
        .post(&f2, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3156".into()), "{}", r.body);
    assert_eq!(w.order_state(b.order).await, before);
    assert_eq!(
        w.count(
            "SELECT count(*) FROM app.corporate_order_manual_closure_decision \
             WHERE corporate_order_manual_closure_id = $1",
            closure
        )
        .await,
        0
    );
    // Penolakan: status pesanan tidak berubah, E-08 penolakan tercatat.
    let r = w.post(&f2, &decision, &json!({"decision": "reject"})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("rejected"));
    assert_eq!(w.order_state(b.order).await, before);
    let ev = w.events_of(closure).await;
    assert_eq!(
        actions(&ev),
        [
            "corporate_order_manual_closure_requested",
            "corporate_order_manual_closure_rejected"
        ]
    );
    // Sesudah ditolak, pengajuan baru dari status Terjadwal boleh.
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": b.number, "reason": "Pengajuan ulang dari Terjadwal"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["order_status"], json!("scheduled"));
}

// trace: US-1925 AC1, AC2, AC3, AC4 (catatan immutable menunggu orang kedua; empat mata; bukti hanya Keuangan + E-05;
// koreksi berupa pembalik yang merujuk catatan asal)
#[tokio::test]
async fn settlement_notes_need_a_second_finance_and_are_corrected_by_reversal() {
    let w = world().await;
    let c = w.company().await;
    let b = w.paid(&c).await;
    let other = w.paid(&c).await;
    let (_, f1) = w.admin(&["finance"]).await;
    let (_, f2) = w.admin(&["finance"]).await;
    let (_, cs) = w.admin(&["customer_service"]).await;
    let order_before = w.order_state(b.order).await;
    let invoice_before = w.invoice_state(b.invoice).await;
    let summary = format!(
        "Refund sebagian ditransfer manual ke perusahaan, referensi bank {}",
        random_hex(3)
    );
    let note_body = |slot: &str| {
        json!({
            "case_kind": "post_payment_settlement",
            "invoice_number": b.number,
            "amount_idr": 500000,
            "counterparty_kind": "company",
            "summary": summary,
            "upload_slot_id": slot,
        })
    };

    // Antrean kasus Keuangan (penerimaan dana selain capturable).
    let r = w.get(&f1, CASES).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/manual-settlement-cases");
    assert!(r.json()["data"]["items"].is_array());

    // AC2: bukan Keuangan 403; isian tidak valid 422 tanpa efek.
    let slot = w.evidence(&f1).await;
    let r = w.post(&cs, NOTES, &note_body(&slot)).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let mut bad = note_body(&slot);
    bad["summary"] = json!(" ");
    bad["invoice_number"] = json!("IV-TIDAK-ADA");
    let r = w.post(&f1, NOTES, &bad).await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    common::assert_gagal("POST", "/backoffice/v1/manual-settlement-notes");
    let mut unknown = note_body(&slot);
    unknown["invoice_number"] = json!("IV-TIDAK-ADA");
    let r = w.post(&f1, NOTES, &unknown).await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);

    // AC1: catatan tersimpan menunggu persetujuan; invoice dan pesanan tidak berubah.
    let r = w.post(&f1, NOTES, &note_body(&slot)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/manual-settlement-notes");
    let note = uuid(&r.json()["data"]["id"]);
    assert_eq!(r.json()["data"]["status"], json!("pending_approval"));
    assert_eq!(w.order_state(b.order).await, order_before);
    assert_eq!(w.invoice_state(b.invoice).await, invoice_before);
    let enc: Vec<u8> =
        sqlx::query_scalar("SELECT summary_enc FROM app.b2b_manual_settlement_note WHERE id = $1")
            .bind(note)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert!(!String::from_utf8_lossy(&enc).contains(&summary));

    // Catatan tanpa invoice (split gagal) untuk negatif pembalik.
    let slot2 = w.evidence(&f2).await;
    let r = w
        .post(
            &f2,
            NOTES,
            &json!({
                "case_kind": "split_failed",
                "amount_idr": 1100000,
                "counterparty_kind": "partner",
                "summary": "Bagian klinik ditransfer manual",
                "upload_slot_id": slot2,
            }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let loose = uuid(&r.json()["data"]["id"]);

    // AC2: pencatat memutuskan sendiri 3147; Keuangan lain menyetujui; keputusan kedua 3005.
    let decision = format!("{NOTES}/{note}/decision");
    let r = w
        .post(&f1, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/decision",
    );
    let r = w
        .post(&cs, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w
        .post(&f2, &decision, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/decision",
    );
    assert_eq!(r.json()["data"]["status"], json!("approved"));
    let r = w.post(&f2, &decision, &json!({"decision": "reject"})).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(w.order_state(b.order).await, order_before);
    assert_eq!(w.invoice_state(b.invoice).await, invoice_before);

    // Daftar dan detail (ringkasan hanya di detail).
    let r = w.get(&f2, NOTES).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/manual-settlement-notes");
    assert!(!r.body.contains(&summary));
    let r = w.get(&f2, &format!("{NOTES}/{note}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/manual-settlement-notes/{note_id}");
    assert_eq!(r.json()["data"]["summary"], json!(summary));
    assert_eq!(r.json()["data"]["note"]["invoice_number"], json!(b.number));
    assert_eq!(r.json()["data"]["note"]["created_by_me"], json!(false));
    assert_eq!(r.json()["data"]["note"]["decided_by_me"], json!(true));
    let r = w.get(&cs, &format!("{NOTES}/{note}")).await;
    assert_eq!(r.status, 403, "{}", r.body);
    common::assert_gagal("GET", "/backoffice/v1/manual-settlement-notes/{note_id}");

    // AC3: bukti hanya Keuangan; E-05 tercatat atas berkas.
    let evidence_path = format!("{NOTES}/{note}/evidence-download-url");
    let r = w.post(&cs, &evidence_path, &json!({})).await;
    assert_eq!(r.status, 403, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/evidence-download-url",
    );
    let r = w.post(&f2, &evidence_path, &json!({})).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/evidence-download-url",
    );
    assert!(r.json()["data"]["url"].as_str().is_some(), "{}", r.body);
    let file: Uuid = sqlx::query_scalar(
        "SELECT evidence_stored_file_id FROM app.b2b_manual_settlement_note WHERE id = $1",
    )
    .bind(note)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let e05: Vec<Value> = w
        .events_of(file)
        .await
        .into_iter()
        .filter(|e| e["event_code"] == json!("e_05"))
        .collect();
    assert_eq!(e05.len(), 1, "{e05:?}");
    audit_support::assert_events_complete(&e05, &["e_05"]);

    // AC4: pembalik atas catatan yang belum disetujui 3005; atas catatan disetujui 201 menunggu; pembalik kedua 3005.
    let slot3 = w.evidence(&f1).await;
    let r = w
        .post(
            &f1,
            &format!("{NOTES}/{loose}/reversal"),
            &json!({"summary": "Koreksi", "upload_slot_id": slot3}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/reversal",
    );
    let r = w
        .post(
            &f2,
            &format!("{NOTES}/{note}/reversal"),
            &json!({"summary": "Nominal salah catat, dikoreksi", "upload_slot_id": slot3}),
        )
        .await;
    // Slot milik Keuangan lain: 404 seperti slot tidak ada (KU-03).
    assert_eq!(r.status, 404, "{}", r.body);
    let slot4 = w.evidence(&f2).await;
    let r = w
        .post(
            &f2,
            &format!("{NOTES}/{note}/reversal"),
            &json!({"summary": "Nominal salah catat, dikoreksi", "upload_slot_id": slot4}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/manual-settlement-notes/{note_id}/reversal",
    );
    let reversal = uuid(&r.json()["data"]["id"]);
    let r = w
        .post(
            &f1,
            &format!("{NOTES}/{note}/reversal"),
            &json!({"summary": "Koreksi kedua", "upload_slot_id": slot3}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let (amount, reverses): (i64, Option<Uuid>) = sqlx::query_as(
        "SELECT amount_idr, reverses_id FROM app.b2b_manual_settlement_note WHERE id = $1",
    )
    .bind(reversal)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!((amount, reverses), (500_000, Some(note)));
    let r = w
        .post(
            &f2,
            &format!("{NOTES}/{reversal}/decision"),
            &json!({"decision": "approve"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    let r = w
        .post(
            &f1,
            &format!("{NOTES}/{reversal}/decision"),
            &json!({"decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.get(&f1, &format!("{NOTES}/{note}")).await;
    assert_eq!(
        r.json()["data"]["note"]["reversal"],
        json!({"id": reversal.to_string(), "status": "approved"})
    );

    // AC5: pengajuan penutupan boleh merujuk catatan; catatan yang tidak ada 1001.
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": other.number, "reason": "Rujuk catatan", "manual_settlement_note_id": new_id().to_string()}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let r = w
        .post(
            &f1,
            CLOSURES,
            &json!({"invoice_number": other.number, "reason": "Rujuk catatan", "manual_settlement_note_id": note.to_string()}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Audit: E-08 tanpa ringkasan; catatan bertenant perusahaan, catatan tanpa invoice tanpa tenant.
    let ev = w.events_of(note).await;
    assert_eq!(
        actions(&ev),
        [
            "manual_settlement_note_recorded",
            "manual_settlement_note_approved"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &ev,
        &["e_08"],
        Some(&c.client.to_string()),
        &[&summary, &c.legal_name],
    );
    let ev = w.events_of(reversal).await;
    assert_eq!(
        actions(&ev),
        [
            "manual_settlement_note_reversal_recorded",
            "manual_settlement_note_reversal_approved"
        ]
    );
    let ev = w.events_of(loose).await;
    assert_eq!(actions(&ev), ["manual_settlement_note_recorded"]);
    audit_support::assert_corporate_events_clean(&ev, &["e_08"], None, &["ditransfer manual"]);
}
