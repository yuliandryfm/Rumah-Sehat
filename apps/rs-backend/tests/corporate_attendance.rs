//! US-1912 "Rekap kehadiran untuk HR" dan US-1917 AC4 bagian kehadiran (KEPUTUSAN-1788): isolasi tenant (ADR-028),
//! gateway integrasi (ADR-014), audit (ADR-009), data transaksi immutable (ADR-004). Proses `api` lengkap (router
//! produksi, Partner Integration API aktif) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role
//! runtime `rs_api`). Pelunasan memakai jalur sungguhan (HR membayar lewat API, DOKU tiruan, notifikasi diproses
//! `NotificationProcessor`; fixture disalin dari `corporate_order_schedule.rs` karena berkas test tidak berbagi modul).
//!
//! Positif: klinik pelaksana mengirim kehadiran dengan `participant_ref` (kiriman ulang = respons sama tanpa efek
//! kedua), Layanan Pelanggan mengoreksi dan melengkapi dari laporan klinik (baris pengganti, tanpa UPDATE), HR melihat
//! jumlah hadir/tidak hadir/belum dicatat dan daftar peserta tanpa data hasil, lalu mengunduh CSV dengan sel rumus
//! dinetralkan; E-05, E-09, E-12 tercatat bertenant dan bersubjek.
//!
//! Negatif: perusahaan lain `404 3001`; rujukan peserta pesanan rekanan lain `422` tanpa efek; token palsu, realm lain,
//! tanpa kunci idempotensi, kunci sama isi berbeda `409 3006`; pesanan belum Terjadwal `409 3290`; sebelum hari
//! pelaksanaan `409 3291` (juga bila jadwal dimundurkan walau jadwal awal sudah lewat, dan penjaga database menolak
//! sisipan langsung; jadwal dimajukan membuka pencatatan, KEPUTUSAN-1791; jadwal dimundurkan dan di-commit selagi
//! pencatat menunggu kunci tetap 3291 lewat penjaga database, TD-2781); bukan Layanan Pelanggan `403`; realm HR di
//! Back Office `401`; rujukan berulang atau di luar pesanan `422`.
//!
//! Jadwal diubah sesudah sebagian peserta tercatat (`[USER]` KEPUTUSAN-4006, TD-2781 butir (c)): perubahan diterima,
//! juga saat pencatat memegang kunci; kehadiran yang sudah tercatat tetap berlaku di rekap, ekspor, dan Back Office;
//! peserta tanpa kehadiran atau Tidak hadir menunggu hari pelaksanaan jadwal baru (`409 3291`), peserta yang sudah
//! tercatat Hadir langsung diproses (koreksi diterima, juga lewat Partner Integration API dan saat balapan kunci).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;

use authn::testing::TestRealmKey;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, request_with_body, token,
};
use files::random_hex;
use foundation::{Clock, Idr, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    BankAccount, CorporateBilling, CorporatePaymentSink, CorporatePayments,
};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PaymentGateway,
    PaymentInstruction, ProcessOutcome, SinkOutcome,
};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const TEST_ACCOUNT: &str = "0000054321";
const INVOICE_TOTAL: i64 = 1_221_000;
/// Waktu berlaku tetap tarif QRIS uji (sama dengan `corporate_gateway_payments.rs`; baris bersama idempoten).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
const PARTNER_PATH: &str = "/partner/v1/corporate-attendance";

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
    legal_name: String,
}

struct Billed {
    order: Uuid,
    invoice: Uuid,
    partner: Uuid,
}

/// Peserta pesanan: ID peserta perusahaan dan `participant_ref` (ID baris snapshot).
#[derive(Clone, Copy)]
struct Member {
    participant: Uuid,
    reference: Uuid,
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
    )
    .with_partner_api(PartnerApiServices::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }));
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

fn recap_path(order: Uuid) -> String {
    format!("/v1/corporate/orders/{order}/attendance")
}

fn export_path(order: Uuid) -> String {
    format!("/v1/corporate/orders/{order}/attendance-export")
}

fn backoffice_path(order: Uuid) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/attendance")
}

fn invoice_suffix() -> String {
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn record(m: Member, status: &str) -> Value {
    json!({"participant_ref": m.reference.hyphenated().to_string(), "status": status})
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

    async fn put(&self, realm: &str, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "PUT", path, &[&self.bearer(realm, sub)], body).await
    }

    /// Pesan rekanan dengan token `bearer` (tanpa awalan) dan kunci idempotensi opsional.
    async fn partner(&self, bearer: &str, key: Option<&str>, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {bearer}");
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem {
            headers.push(h);
        }
        let text = body.to_string();
        request_with_body(
            self.addr,
            "POST",
            PARTNER_PATH,
            &headers,
            Some(text.as_bytes()),
        )
        .await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan (ID akun, subjek token).
    async fn admin(&self, roles: &[&str]) -> (Uuid, String) {
        let id = new_id();
        let sub = format!("uji-hadir-{}", id.simple());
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
        let legal_name = format!("PT Hadir Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Hadir No. 1', '0210000000', 'active', 'self_registered')",
        )
        .bind(client)
        .bind(&legal_name)
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-hadir-{}", random_hex(8));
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

    /// Pesanan Menunggu pembayaran di klinik WITA + invoice Terbit Rp1.221.000; klinik siap dibayar lewat gateway.
    /// Klinik belum terintegrasi saat dibayar (tidak ada baris outbox yang tertinggal di antrean bersama).
    async fn invoice(&self, c: &Company) -> Billed {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh Raya No. 10', 'Bali', 'Denpasar', 'Asia/Makassar', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Klinik Hadir {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
        )
        .bind(st)
        .bind(format!("mcu_{}", random_hex(4)))
        .bind(format!("Paket MCU Hadir {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
        )
        .bind(offer)
        .bind(partner)
        .bind(st)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'partner_site', 10)",
        )
        .bind(order)
        .bind(c.hr_account)
        .bind(c.client)
        .bind(offer)
        .bind(partner)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
        )
        .bind(new_id())
        .bind(order)
        .bind(c.hr_account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
        )
        .bind(order)
        .bind(c.client)
        .execute(&self.app)
        .await
        .unwrap();
        let (price, margin, rate, invoice) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture hadir')",
        )
        .bind(price)
        .bind(offer)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture hadir')",
        )
        .bind(margin)
        .bind(partner)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture hadir')",
        )
        .bind(rate)
        .execute(&self.app)
        .await
        .unwrap();
        let mut tax_tx = self.app.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_price_lock \
                 (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, \
                  service_name, partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, \
                  margin_type, margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
                  billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
                  partner_tax_idr, platform_tax_idr, total_idr) \
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Hadir', 'Klinik Hadir', $7, 100000, $8, 'percent', \
                     1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, \
                     1221000)",
        )
        .bind(new_id())
        .bind(c.hr_account)
        .bind(order)
        .bind(new_id())
        .bind(offer)
        .bind(partner)
        .bind(price)
        .bind(margin)
        .bind(rate)
        .execute(&mut *tax_tx)
        .await
        .unwrap();
        common::fixture_tax_lock(&mut tax_tx, order).await;
        tax_tx.commit().await.unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_invoice \
                 (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date, \
                  payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name, \
                  bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr) \
             SELECT $1, $2, 'IV-' || to_char(d.day, 'YYMMDD') || '-' || $3, c.id, $4, now(), d.day, 14, d.day + 14, \
                    c.legal_name, c.npwp, c.office_address, 'Bank Contoh Uji', 'PT Ruang Sehat Uji', $6, \
                    1100000, 'taxable', 1100, 121000, 1221000 \
             FROM app.corporate_client c, (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS day) d \
             WHERE c.id = $5",
        )
        .bind(invoice)
        .bind(c.hr_account)
        .bind(invoice_suffix())
        .bind(order)
        .bind(c.client)
        .bind(TEST_ACCOUNT)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                               unit_price_idr, amount_idr) \
             VALUES ($1, $2, $3, 1, 'Paket MCU Hadir', 10, 110000, 1100000)",
        )
        .bind(new_id())
        .bind(c.hr_account)
        .bind(invoice)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_invoice_status_event \
                 (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'issued', 'corporate_admin', $3, $4)",
        )
        .bind(new_id())
        .bind(invoice)
        .bind(c.hr_account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
             VALUES ($1, 'issued', 1, $2)",
        )
        .bind(invoice)
        .bind(c.client)
        .execute(&self.app)
        .await
        .unwrap();
        self.settlement_account(partner, c.hr_account).await;
        sqlx::query(
            "INSERT INTO app.partner_corporate_agreement (id, partner_id, in_effect, effective_from) \
             VALUES ($1, $2, true, now())",
        )
        .bind(new_id())
        .bind(partner)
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
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'partner_bank_document', 'application/pdf', 10, $3, now())",
        )
        .bind(file)
        .bind(format!("uji-hadir-{}", random_hex(8)))
        .bind(random_hex(32).into_bytes()[..32].to_vec())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'partner_bank_account', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(key)
        .bind(account)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_bank_account \
                 (id, created_by, partner_id, bank_code, account_holder_name, account_number_enc, account_number_last4, \
                  data_key_id, gateway_recipient_ref, ownership_document_file_id, approval_status) \
             VALUES ($1, $2, $3, 'Bank Sintetis', 'PT Klinik Sintetis', $4, '1234', $5, $6, $7, 'active')",
        )
        .bind(account)
        .bind(created_by)
        .bind(partner)
        .bind([vec![1u8], vec![0u8; 28]].concat())
        .bind(key)
        .bind(format!("SBA-HDR-{}", random_hex(6).to_uppercase()))
        .bind(file)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Klien integrasi aktif rekanan `partner` (rahasia tiruan); mengembalikan token klien realm `integrasi`. Tanpa URL
    /// webhook: tidak ada pesan keluar yang diantrekan untuk klinik ini.
    async fn integrate(&self, partner: Uuid) -> String {
        let (client, key) = (new_id(), new_id());
        let idp = format!("uji-hadir-{}", client.simple());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(key)
        .bind(client)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                                 secret_rotated_at, status) \
             VALUES ($1, $2, $3, $4, $5, now(), 'active')",
        )
        .bind(client)
        .bind(partner)
        .bind(&idp)
        .bind([vec![1u8], vec![0u8; 60]].concat())
        .bind(key)
        .execute(&self.app)
        .await
        .unwrap();
        common::client_token(&self.keys.integrasi, &idp)
    }

    /// HR membayar invoice dengan QRIS lewat API, lalu notifikasi berhasil diproses job.
    async fn pay(&self, c: &Company, b: &Billed) {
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
        let outcome = NotificationProcessor::new(
            self.app.clone(),
            Arc::new(FakeGateway) as Arc<dyn PaymentGateway>,
        )
        .with_corporate_sink(Arc::new(CorporatePaymentSink::new(
            self.app.clone(),
            Arc::new(SystemClock),
        )))
        .process(id)
        .await;
        assert_eq!(
            outcome,
            ProcessOutcome::Delivered {
                channel: "corporate",
                outcome: SinkOutcome::Applied
            }
        );
    }

    /// Pesanan lunas menjadi Terjadwal dengan jadwal kemarin (hari pelaksanaan sudah lewat). Jalur API menolak waktu
    /// lampau, jadi transisi dan jadwal ditulis langsung dengan bentuk yang sama dengan `schedule.rs` (penjaga
    /// `tg_co_schedule_*` tetap berlaku: pesanan Terjadwal dan invoice Lunas).
    async fn schedule_yesterday(&self, c: &Company, b: &Billed, admin: Uuid) {
        self.schedule_in_days(c, b, admin, -1).await;
    }

    /// Seperti [`Self::schedule_in_days`], tetapi pesanan Terjadwal TANPA jadwal awal dan tanpa revisi (data rusak yang
    /// tidak dapat dibuat lewat API; TD-2816): hanya transisi status. Penjaga database dan gerbang aplikasi wajib
    /// memperlakukannya sebagai "hari layanan belum tiba".
    async fn schedule_without_date(&self, b: &Billed, admin: Uuid) {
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
        tx.commit().await.unwrap();
    }

    /// Seperti [`Self::schedule_yesterday`], dengan jadwal awal `days` hari dari sekarang (negatif = lampau).
    async fn schedule_in_days(&self, c: &Company, b: &Billed, admin: Uuid, days: i32) {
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
             VALUES ($1, $2, $3, $4, now() + make_interval(days => $5), 'Asia/Makassar')",
        )
        .bind(new_id())
        .bind(admin)
        .bind(b.order)
        .bind(c.client)
        .bind(days)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    /// Perubahan jadwal berikutnya (revisi terakhir + 1, KEPUTUSAN-1791) ke `days` hari dari sekarang, ditulis langsung
    /// dengan bentuk yang sama dengan `schedule_change.rs` (penjaga `tg_co_schedule_change_guard` tetap berlaku: pesanan
    /// Terjadwal, invoice Lunas, revisi berurutan dari jadwal berlaku). Jalur API menolak waktu lampau.
    async fn move_schedule(&self, c: &Company, b: &Billed, admin: Uuid, days: i32) {
        let mut conn = self.app.acquire().await.unwrap();
        common::move_corporate_schedule_on(&mut conn, b.order, c.client, admin, days).await;
    }

    /// Peserta perusahaan `c` di snapshot pesanan `order` (data sintetis; email ada supaya status undangan terisi).
    async fn member(&self, c: &Company, order: Uuid, name: &str, employee: Option<&str>) -> Member {
        let (participant, reference) = (new_id(), new_id());
        let email = format!("peserta-{}@example.com", participant.simple());
        sqlx::query(
            "INSERT INTO app.corporate_participant \
               (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date, employee_number) \
             VALUES ($1, $2, $2, $3, $4, $5, DATE '1990-04-12', $6)",
        )
        .bind(participant)
        .bind(c.hr_account)
        .bind(c.client)
        .bind(name)
        .bind(&email)
        .bind(employee)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order_participant \
               (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date, \
                employee_number) \
             VALUES ($1, $2, $3, $4, $5, $6, DATE '1990-04-12', $7)",
        )
        .bind(reference)
        .bind(order)
        .bind(c.client)
        .bind(participant)
        .bind(name)
        .bind(&email)
        .bind(employee)
        .execute(&self.app)
        .await
        .unwrap();
        Member {
            participant,
            reference,
        }
    }

    async fn attendance_rows(&self, order: Uuid) -> Vec<(Uuid, String, String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT corporate_participant_id, status, source, previous_id FROM app.corporate_order_attendance \
             WHERE corporate_order_id = $1 ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, order: Uuid, action: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 ORDER BY occurred_at, id",
        )
        .bind(order.to_string())
        .bind(action)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Perusahaan, pesanan lunas berjadwal kemarin, klinik terintegrasi (token klien), dan Layanan Pelanggan.
    async fn scheduled_order(&self) -> (Company, Billed, String, String) {
        let c = self.company().await;
        let b = self.invoice(&c).await;
        self.pay(&c, &b).await;
        let (cs_id, cs) = self.admin(&["customer_service"]).await;
        self.schedule_yesterday(&c, &b, cs_id).await;
        let partner_token = self.integrate(b.partner).await;
        (c, b, partner_token, cs)
    }
}

fn subjects(e: &Value) -> Vec<String> {
    e["subjects"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| s["subject_id"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

// trace: US-1912 AC1, AC2, AC3, AC5, AC6; US-1917 AC4; KEPUTUSAN-1788; ADR-004 (koreksi = baris pengganti);
// ADR-014 butir 3, 4 (idempotensi); ADR-009 (E-05, E-09, E-12)
#[tokio::test]
async fn clinic_and_customer_service_record_attendance_and_hr_sees_the_recap_and_csv() {
    let w = world().await;
    let (c, b, partner, cs) = w.scheduled_order().await;
    let p1 = w.member(&c, b.order, "Budi Hadir", Some("EMP-001")).await;
    let p2 = w.member(&c, b.order, "Citra Hadir", None).await;
    let p3 = w
        .member(&c, b.order, "=HYPERLINK(\"x\") Dewi", Some("-001"))
        .await;

    // AC1: sebelum ada catatan, semua peserta "belum dicatat".
    let r = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(
        d["counts"],
        json!({"total": 3, "attended": 0, "absent": 0, "not_recorded": 3})
    );
    assert_eq!(d["items"].as_array().unwrap().len(), 3);
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/attendance",
    );

    // US-1917 AC4: klinik pelaksana mengirim kehadiran dengan participant_ref.
    let key = format!("hadir-{}", random_hex(6));
    let body = json!({"records": [record(p1, "attended"), record(p2, "absent")]});
    let first = w.partner(&partner, Some(&key), &body).await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.json()["data"]["recorded_count"], json!(2));
    assert_eq!(first.json()["data"]["unchanged_count"], json!(0));
    common::assert_sukses("POST", "/partner/v1/corporate-attendance");
    // Kiriman ulang: respons tersimpan, tanpa efek kedua.
    let again = w.partner(&partner, Some(&key), &body).await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(again.json()["data"], first.json()["data"]);
    // Kunci sama, isi berbeda: 409 3006 tanpa efek.
    let other = json!({"records": [record(p1, "absent")]});
    let r = w.partner(&partner, Some(&key), &other).await;
    assert_eq!((r.status, rc(&r)), (409, "3006".into()), "{}", r.body);
    assert_eq!(w.attendance_rows(b.order).await.len(), 2);
    // Pesan tanpa perubahan dengan kunci baru: sukses, tanpa baris.
    let r = w
        .partner(
            &partner,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(p1, "attended")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["unchanged_count"], json!(1));

    // Layanan Pelanggan melihat daftar dengan participant_ref dan pencatatnya.
    let r = w.get("admin", &cs, &backoffice_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/attendance",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["recordable"], json!(true));
    let row = d["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["participant_ref"] == json!(p1.reference.to_string()))
        .unwrap()
        .clone();
    assert_eq!(row["attendance_status"], json!("attended"));
    assert_eq!(row["recorded_by"], json!("partner"));
    assert_eq!(row["birth_date"], json!("1990-04-12"));

    // Koreksi dari laporan klinik: baris pengganti, bukan UPDATE.
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(p2, "attended"), record(p3, "absent")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"],
        json!({"recorded_count": 2, "unchanged_count": 0})
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/attendance",
    );
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(p2, "attended"), record(p3, "absent")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"],
        json!({"recorded_count": 0, "unchanged_count": 2})
    );
    let rows = w.attendance_rows(b.order).await;
    assert_eq!(rows.len(), 4, "{rows:?}");
    let p2_rows: Vec<_> = rows.iter().filter(|r| r.0 == p2.participant).collect();
    assert_eq!(p2_rows.len(), 2);
    assert_eq!(
        (p2_rows[0].1.as_str(), p2_rows[0].2.as_str()),
        ("absent", "partner")
    );
    assert_eq!(
        (p2_rows[1].1.as_str(), p2_rows[1].2.as_str()),
        ("attended", "backoffice")
    );
    assert!(p2_rows[1].3.is_some(), "koreksi menunjuk baris sebelumnya");

    // AC1, AC2, AC5: HR melihat jumlah dan daftar tanpa kontak maupun data hasil.
    let r = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(
        d["counts"],
        json!({"total": 3, "attended": 2, "absent": 1, "not_recorded": 0})
    );
    let items = d["items"].as_array().unwrap();
    let budi = items
        .iter()
        .find(|i| i["participant_id"] == json!(p1.participant.to_string()))
        .unwrap();
    assert_eq!(budi["employee_number"], json!("EMP-001"));
    assert_eq!(budi["attendance_status"], json!("attended"));
    assert!(budi["attendance_recorded_at"].is_string());
    assert!(budi["invitation"]["status"].is_string());
    let text = r.body.to_lowercase();
    for banned in ["email", "phone", "birth_date", "result", "summary", "@"] {
        assert!(!text.contains(banned), "rekap memuat {banned}: {}", r.body);
    }
    // Halaman: limit 1 memberi cursor yang membuka halaman berikutnya.
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=1", recap_path(b.order)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=1&cursor={cursor}", recap_path(b.order)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 1);
    assert_ne!(
        r.json()["data"]["items"][0]["participant_id"],
        json!(cursor)
    );

    // AC3, AC6: isi CSV tanpa cache (amplop JSON, ADR-034), sel rumus dinetralkan.
    let r = w.get("korporat", &c.hr, &export_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/attendance-export",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let file = r.json()["data"].clone();
    assert!(
        file["file_name"]
            .as_str()
            .unwrap()
            .starts_with("kehadiran-")
    );
    assert_eq!(file["content_type"], json!("text/csv; charset=utf-8"));
    let csv = file["content"].as_str().unwrap().to_string();
    assert!(csv.starts_with('\u{FEFF}'));
    assert!(
        csv.contains("\"Nama\",\"Nomor induk karyawan\",\"Status undangan\",\"Status kehadiran\"")
    );
    assert!(
        csv.contains("\"'=HYPERLINK(\"\"x\"\") Dewi\",\"'-001\""),
        "{csv}"
    );
    assert!(csv.contains("\"Budi Hadir\",\"EMP-001\""), "{csv}");
    assert!(csv.contains("\"Tidak hadir\""));
    assert!(!csv.contains('@'));

    // Audit: E-09 per pencatat dan status, E-05 per pembukaan, E-12 per unduhan; bertenant, bersubjek, tanpa nama.
    let client = c.client.to_string();
    let recorded = w.events_of(b.order, "corporate_attendance_recorded").await;
    // Rekanan: attended (p1) + absent (p2); Back Office: attended (p2) + absent (p3).
    assert_eq!(recorded.len(), 4, "{recorded:?}");
    audit_support::assert_corporate_events_clean(
        &recorded,
        &["e_09"],
        Some(&client),
        &[&c.legal_name, "Budi Hadir", "Citra Hadir", "HYPERLINK"],
    );
    let all: Vec<String> = recorded.iter().flat_map(subjects).collect();
    for m in [p1, p2, p3] {
        assert!(all.contains(&m.participant.to_string()), "{all:?}");
    }
    let viewed = w.events_of(b.order, "corporate_attendance_viewed").await;
    assert!(viewed.len() >= 4, "{viewed:?}");
    audit_support::assert_corporate_events_clean(
        &viewed,
        &["e_05"],
        Some(&client),
        &["Budi Hadir"],
    );
    let exported = w.events_of(b.order, "corporate_attendance_exported").await;
    assert_eq!(exported.len(), 1, "{exported:?}");
    audit_support::assert_corporate_events_clean(
        &exported,
        &["e_12"],
        Some(&client),
        &["Budi Hadir"],
    );
    assert_eq!(subjects(&exported[0]).len(), 3);
}

// trace: US-1912 AC4 (perusahaan lain 404), US-1917 AC3 (rekanan lain), ADR-014 butir 3-4, KEPUTUSAN-1788 (pesanan
// Terjadwal, hari pelaksanaan, Layanan Pelanggan); ADR-011 (realm)
#[tokio::test]
async fn attendance_rejects_other_tenants_other_partners_wrong_roles_and_early_or_unscheduled_orders()
 {
    let w = world().await;
    let (c, b, partner, cs) = w.scheduled_order().await;
    let p1 = w.member(&c, b.order, "Eka Hadir", None).await;
    let other = w.company().await;

    // Perusahaan lain: 404 3001 sama dengan pesanan tidak ada, tanpa audit pembukaan.
    for path in [recap_path(b.order), export_path(b.order)] {
        let r = w.get("korporat", &other.hr, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path} {}",
            r.body
        );
        let r = w.get("korporat", &c.hr, &format!("{path}x")).await;
        assert_eq!(r.status, 404, "{}", r.body);
    }
    assert!(
        w.events_of(b.order, "corporate_attendance_viewed")
            .await
            .is_empty()
    );
    assert!(
        w.events_of(b.order, "corporate_attendance_exported")
            .await
            .is_empty()
    );

    // Rekanan lain (pesanan perusahaan lain, juga Terjadwal) tidak dapat mencatat peserta pesanan rekanan ini.
    let (oc, ob, other_partner, _) = w.scheduled_order().await;
    let foreign = w.member(&oc, ob.order, "Fajar Hadir", None).await;
    let r = w
        .partner(
            &other_partner,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(foreign, "attended"), record(p1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let errors = r.json()["metadata"]["errors"].clone();
    assert_eq!(errors.as_array().unwrap().len(), 1, "{errors}");
    assert_eq!(errors[0]["field"], json!("records[1].participant_ref"));
    assert_eq!(errors[0]["code"], json!("unknown_participant_ref"));
    assert!(w.attendance_rows(b.order).await.is_empty());
    assert!(
        w.attendance_rows(ob.order).await.is_empty(),
        "seluruh pesan ditolak"
    );

    // Token palsu, realm HR, tanpa kunci idempotensi, rujukan berulang.
    let body = json!({"records": [record(p1, "attended")]});
    let forged = common::client_token(
        &TestRealmKey::generate("kid-integrasi").unwrap(),
        "uji-hadir-palsu",
    );
    let r = w.partner(&forged, Some("k-palsu"), &body).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let hr_token = token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &c.hr);
    let r = w.partner(&hr_token, Some("k-hr"), &body).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w.partner(&partner, None, &body).await;
    assert_eq!((r.status, rc(&r)), (400, "1003".into()), "{}", r.body);
    let r = w
        .partner(
            &partner,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(p1, "attended"), record(p1, "absent")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let r = w
        .partner(
            &partner,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [{"participant_ref": p1.reference.to_string(), "status": "result_ready"}]}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(w.attendance_rows(b.order).await.is_empty());

    // Back Office: bukan Layanan Pelanggan 403, realm HR 401; rujukan di luar pesanan dan berulang 422.
    for roles in [&["finance"][..], &["super_admin"][..], &["verifier"][..]] {
        let (_, s) = w.admin(roles).await;
        let r = w.get("admin", &s, &backoffice_path(b.order)).await;
        assert_eq!(r.status, 403, "{roles:?} {}", r.body);
        let r = w.post("admin", &s, &backoffice_path(b.order), &body).await;
        assert_eq!(r.status, 403, "{roles:?} {}", r.body);
    }
    let r = w
        .post("korporat", &c.hr, &backoffice_path(b.order), &body)
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(foreign, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(p1, "attended"), record(p1, "absent")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let r = w
        .post("admin", &cs, &backoffice_path(new_id()), &body)
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(w.attendance_rows(b.order).await.is_empty());

    // Pesanan belum dibayar: 409 3290 untuk HR, Back Office, dan rekanan.
    let unpaid = w.invoice(&c).await;
    let u1 = w.member(&c, unpaid.order, "Gita Hadir", None).await;
    let unpaid_token = w.integrate(unpaid.partner).await;
    let r = w.get("korporat", &c.hr, &recap_path(unpaid.order)).await;
    assert_eq!((r.status, rc(&r)), (409, "3290".into()), "{}", r.body);
    let r = w.get("korporat", &c.hr, &export_path(unpaid.order)).await;
    assert_eq!((r.status, rc(&r)), (409, "3290".into()), "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(unpaid.order),
            &json!({"records": [record(u1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3290".into()), "{}", r.body);
    let r = w
        .partner(
            &unpaid_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(u1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3290".into()), "{}", r.body);

    // Terjadwal minggu depan: rekap terbuka, pencatatan 409 3291 sampai hari pelaksanaan.
    let later = w.invoice(&c).await;
    w.pay(&c, &later).await;
    let start = (SystemClock.now() + time::Duration::days(7))
        .replace_time(time::macros::time!(2:00))
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let r = w
        .put(
            "admin",
            &cs,
            &format!("/backoffice/v1/corporate-orders/{}/schedule", later.order),
            &json!({"starts_at": start}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let l1 = w.member(&c, later.order, "Hana Hadir", None).await;
    let later_token = w.integrate(later.partner).await;
    let r = w.get("korporat", &c.hr, &recap_path(later.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.get("admin", &cs, &backoffice_path(later.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recordable"], json!(false));
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(later.order),
            &json!({"records": [record(l1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    let r = w
        .partner(
            &later_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(l1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    assert!(w.attendance_rows(later.order).await.is_empty());
}

/// Hari layanan mengikuti jadwal berlaku (revisi terakhir perubahan jadwal, KEPUTUSAN-1791) di aplikasi dan di penjaga
/// database (migrasi `20261227450000`), ke dua arah: jadwal dimajukan membuka pencatatan sebelum tanggal jadwal awal,
/// jadwal dimundurkan menutupnya walau tanggal jadwal awal sudah lewat.
#[tokio::test]
async fn attendance_follows_the_latest_schedule_revision_in_both_directions() {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;

    // Dimajukan: jadwal awal minggu depan, revisi 1 dua minggu lagi, revisi 2 kemarin.
    let earlier = w.invoice(&c).await;
    w.pay(&c, &earlier).await;
    w.schedule_in_days(&c, &earlier, cs_id, 7).await;
    let e1 = w.member(&c, earlier.order, "Indah Hadir", None).await;
    let e2 = w.member(&c, earlier.order, "Joko Hadir", None).await;
    let earlier_token = w.integrate(earlier.partner).await;
    let r = w.get("admin", &cs, &backoffice_path(earlier.order)).await;
    assert_eq!(r.json()["data"]["recordable"], json!(false), "{}", r.body);
    w.move_schedule(&c, &earlier, cs_id, 14).await;
    w.move_schedule(&c, &earlier, cs_id, -1).await;
    let r = w.get("admin", &cs, &backoffice_path(earlier.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recordable"], json!(true), "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(earlier.order),
            &json!({"records": [record(e1, "attended")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .partner(
            &earlier_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(e2, "absent")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.attendance_rows(earlier.order).await.len(), 2);

    // Dimundurkan: jadwal awal kemarin, revisi 1 minggu depan.
    let later = w.invoice(&c).await;
    w.pay(&c, &later).await;
    w.schedule_yesterday(&c, &later, cs_id).await;
    let l1 = w.member(&c, later.order, "Kartika Hadir", None).await;
    let later_token = w.integrate(later.partner).await;
    w.move_schedule(&c, &later, cs_id, 7).await;
    let r = w.get("admin", &cs, &backoffice_path(later.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recordable"], json!(false), "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(later.order),
            &json!({"records": [record(l1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    let r = w
        .partner(
            &later_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(l1, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    // Lapis kedua: sisipan langsung role runtime melewati aplikasi tetap ditolak penjaga database.
    let err = sqlx::query(
        "INSERT INTO app.corporate_order_attendance \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
              correlation_id) \
         VALUES ($1, $2, $3, $4, 'attended', 'backoffice', $5, $6)",
    )
    .bind(new_id())
    .bind(later.order)
    .bind(l1.participant)
    .bind(c.client)
    .bind(cs_id)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap_err();
    let db = err.as_database_error().expect("galat database");
    assert_eq!(db.code().as_deref(), Some("23514"), "{err}");
    assert_eq!(
        db.constraint(),
        Some("ck_co_attendance_service_day"),
        "{err}"
    );
    assert!(w.attendance_rows(later.order).await.is_empty());
}

// trace: TD-2816, TD-2817 (fungsi bersama app.fn_co_effective_schedule), KEPUTUSAN-1788, KEPUTUSAN-1791
/// Pesanan Terjadwal tanpa jadwal awal dan tanpa revisi: fungsi jadwal berlaku tidak mengembalikan baris, gerbang
/// aplikasi menjawab `409 3291` di Back Office dan Partner Integration API (Back Office menampilkan `recordable: false`),
/// penjaga database menolak sisipan langsung dengan `ck_co_attendance_service_day`, dan penjaga perubahan jadwal menolak
/// revisi 1 dengan `ck_co_schedule_change_sequence` (tidak ada jadwal berlaku yang dapat diubah). Tanpa baris.
#[tokio::test]
async fn a_scheduled_order_without_any_schedule_is_rejected_by_the_gate_and_every_guard() {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;
    let b = w.invoice(&c).await;
    w.pay(&c, &b).await;
    w.schedule_without_date(&b, cs_id).await;
    let m = w.member(&c, b.order, "Maya Tanpa Jadwal", None).await;
    let partner_token = w.integrate(b.partner).await;

    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM app.fn_co_effective_schedule($1, $2)")
        .bind(b.order)
        .bind(c.client)
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert_eq!(rows, 0, "tanpa jadwal awal dan tanpa revisi = tanpa baris");

    let r = w.get("admin", &cs, &backoffice_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recordable"], json!(false), "{}", r.body);
    let body = json!({"records": [record(m, "attended")]});
    let r = w.post("admin", &cs, &backoffice_path(b.order), &body).await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    let r = w
        .partner(
            &partner_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &body,
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);

    for (source, recorded_by, partner_id) in [
        ("backoffice", Some(cs_id), None),
        ("partner", None, Some(b.partner)),
    ] {
        let err = sqlx::query(
            "INSERT INTO app.corporate_order_attendance \
                 (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
                  partner_id, correlation_id) \
             VALUES ($1, $2, $3, $4, 'attended', $5, $6, $7, $8)",
        )
        .bind(new_id())
        .bind(b.order)
        .bind(m.participant)
        .bind(c.client)
        .bind(source)
        .bind(recorded_by)
        .bind(partner_id)
        .bind(new_id())
        .execute(&w.app)
        .await
        .unwrap_err();
        let db = err.as_database_error().expect("galat database");
        assert_eq!(db.code().as_deref(), Some("23514"), "{source}: {err}");
        assert_eq!(
            db.constraint(),
            Some("ck_co_attendance_service_day"),
            "{source}: {err}"
        );
    }
    assert!(w.attendance_rows(b.order).await.is_empty());

    let err = sqlx::query(
        "INSERT INTO app.corporate_order_schedule_change \
             (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, \
              time_zone, reason_code) \
         VALUES ($1, $2, $3, $4, 1, now() + interval '7 days', now() - interval '1 day', 'Asia/Makassar', \
                 'company_request')",
    )
    .bind(new_id())
    .bind(cs_id)
    .bind(b.order)
    .bind(c.client)
    .execute(&w.app)
    .await
    .unwrap_err();
    let db = err.as_database_error().expect("galat database");
    assert_eq!(db.code().as_deref(), Some("23514"), "{err}");
    assert_eq!(
        db.constraint(),
        Some("ck_co_schedule_change_sequence"),
        "{err}"
    );
}

/// TD-2781: jadwal dimundurkan dan di-commit SAAT pencatat kehadiran menunggu kunci proyeksi pesanan. Gerbang aplikasi
/// (`lock_order_gate`) membaca jadwal dengan snapshot sebelum menunggu, jadi masih melihat jadwal lama (hari layanan
/// sudah tiba); penjaga database `fn_co_attendance_guard` berjalan di pernyataan INSERT dengan snapshot baru dan
/// menolak. Jawabannya tetap `409 3291` (bukan `3005`/`9003`) di Back Office dan Partner Integration API, tanpa baris.
/// Urutan dibuat pasti dengan transaksi eksplisit: pengubah jadwal memegang kunci, test menunggu sampai pencatat
/// terbukti menunggu (`pg_blocking_pids`), baru pengubah di-commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_postponed_while_the_recorder_waits_for_the_lock_is_rejected_by_the_database_guard()
 {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;
    let b = w.invoice(&c).await;
    w.pay(&c, &b).await;
    w.schedule_yesterday(&c, &b, cs_id).await;
    let m = w.member(&c, b.order, "Lestari Hadir", None).await;
    let partner_token = w.integrate(b.partner).await;

    // 1. Mekanisme di tingkat SQL: gerbang dengan kunci (bentuk sama dengan `attendance.rs::lock_order_gate`) yang
    //    menunggu pengubah jadwal mengembalikan jadwal lama, lalu sisipan ditolak penjaga database.
    let (hold, holder) =
        common::pending_corporate_reschedule(&w.app, b.order, c.client, cs_id, 7).await;
    let mut recorder = w.app.begin().await.unwrap();
    let gate = async {
        common::locked_corporate_gate_service_day_reached(&mut recorder, b.order, c.client).await
    };
    let release = async {
        common::wait_until_blocked(&w.owner, holder).await;
        hold.commit().await.unwrap();
    };
    let (reached, ()) = tokio::join!(gate, release);
    assert_eq!(
        reached,
        Some(true),
        "gerbang membaca jadwal lama (snapshot sebelum menunggu)"
    );
    let err = sqlx::query(
        "INSERT INTO app.corporate_order_attendance \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
              correlation_id) \
         VALUES ($1, $2, $3, $4, 'attended', 'backoffice', $5, $6)",
    )
    .bind(new_id())
    .bind(b.order)
    .bind(m.participant)
    .bind(c.client)
    .bind(cs_id)
    .bind(new_id())
    .execute(&mut *recorder)
    .await
    .unwrap_err();
    let db = err.as_database_error().expect("galat database");
    assert_eq!(db.code().as_deref(), Some("23514"), "{err}");
    assert_eq!(
        db.constraint(),
        Some("ck_co_attendance_service_day"),
        "{err}"
    );
    recorder.rollback().await.unwrap();

    // 2. Back Office: Layanan Pelanggan mencatat selagi jadwal dimundurkan.
    w.move_schedule(&c, &b, cs_id, -1).await;
    let (hold, holder) =
        common::pending_corporate_reschedule(&w.app, b.order, c.client, cs_id, 7).await;
    let body = json!({"records": [record(m, "attended")]});
    let path = backoffice_path(b.order);
    let request = w.post("admin", &cs, &path, &body);
    let release = async {
        common::wait_until_blocked(&w.owner, holder).await;
        hold.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(request, release);
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    assert!(w.attendance_rows(b.order).await.is_empty());

    // 3. Partner Integration API: klinik pelaksana mengirim selagi jadwal dimundurkan.
    w.move_schedule(&c, &b, cs_id, -1).await;
    let (hold, holder) =
        common::pending_corporate_reschedule(&w.app, b.order, c.client, cs_id, 7).await;
    let key = format!("hadir-{}", random_hex(6));
    let request = w.partner(&partner_token, Some(&key), &body);
    let release = async {
        common::wait_until_blocked(&w.owner, holder).await;
        hold.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(request, release);
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    assert!(w.attendance_rows(b.order).await.is_empty());

    // Jadwal kembali ke hari layanan yang sudah tiba: pencatatan berjalan (penolakan tadi bukan kunci yang macet).
    w.move_schedule(&c, &b, cs_id, -1).await;
    let r = w.post("admin", &cs, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.attendance_rows(b.order).await.len(), 1);
}

/// Waktu mulai `days` hari dari sekarang pukul 09.00 WITA (UTC+8), RFC 3339 (isian perubahan jadwal Back Office).
fn start_in(days: i64) -> String {
    (SystemClock.now() + time::Duration::days(days))
        .to_offset(time::macros::offset!(+8))
        .replace_time(time::Time::from_hms(9, 0, 0).unwrap())
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

fn reschedule_path(order: Uuid) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/schedule-changes")
}

// trace: TD-2781 butir (c), `[USER]` KEPUTUSAN-4006 (jadwal tetap boleh diubah sesudah sebagian peserta tercatat hadir;
// kehadiran yang sudah tercatat tidak dibatalkan), KEPUTUSAN-4032 (peserta yang sudah Hadir
// langsung diproses sebelum hari jadwal yang diundur), KEPUTUSAN-1791, KEPUTUSAN-3880, KEPUTUSAN-3940, US-1912 AC1, AC2;
// ADR-004 (tanpa UPDATE/DELETE kehadiran)
/// Sebagian peserta sudah tercatat (Hadir dan Tidak hadir), lalu Layanan Pelanggan mengubah jadwal lewat Back Office:
/// 1. perubahan diterima (`200`), termasuk yang di-commit SAAT pencatat kehadiran memegang kunci proyeksi pesanan
///    (perubahan jadwal menunggu, lalu berhasil; kehadiran yang baru di-commit ikut sah);
/// 2. kehadiran yang sudah tercatat tetap berlaku apa adanya: baris tidak bertambah atau berkurang, rekap HR dan
///    ekspor tidak berubah, daftar Back Office tetap menampilkan statusnya;
/// 3. sebelum hari pelaksanaan jadwal baru, peserta tanpa kehadiran dan peserta Tidak hadir menunggu (`409 3291` di
///    Back Office dan Partner Integration API, penjaga database menolak sisipan langsung, negatif tanpa efek), sedangkan
///    peserta yang sudah tercatat Hadir langsung diproses: koreksinya diterima (KEPUTUSAN-4032);
/// 4. jadwal dimundurkan SAAT pencatat menunggu kunci: peserta tanpa kehadiran ditolak `3291`, koreksi peserta Hadir
///    diterima, kehadiran lama tetap;
/// 5. hari pelaksanaan jadwal baru tiba: peserta sisanya dicatat dan kehadiran lama tetap berlaku (bukan diganti).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_changed_after_partial_attendance_keeps_the_recorded_attendance() {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;
    let b = w.invoice(&c).await;
    w.pay(&c, &b).await;
    w.schedule_yesterday(&c, &b, cs_id).await;
    let hadir = w.member(&c, b.order, "Maya Hadir", Some("EMP-M1")).await;
    let absen = w.member(&c, b.order, "Nanda Hadir", Some("EMP-N1")).await;
    let susul = w.member(&c, b.order, "Oki Hadir", Some("EMP-O1")).await;
    let lambat = w.member(&c, b.order, "Putri Hadir", Some("EMP-P1")).await;
    let partner_token = w.integrate(b.partner).await;
    let path = backoffice_path(b.order);
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &json!({"records": [record(hadir, "attended")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .partner(
            &partner_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [record(absen, "absent")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // 1. Pencatat kehadiran memegang kunci proyeksi pesanan (bentuk `lock_order_gate` lalu sisipan); perubahan jadwal
    //    Back Office menunggu kunci itu, lalu diterima sesudah kehadiran di-commit (tidak ada larangan karena kehadiran).
    let mut recorder = w.app.begin().await.unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *recorder)
        .await
        .unwrap();
    assert_eq!(
        common::locked_corporate_gate_service_day_reached(&mut recorder, b.order, c.client).await,
        Some(true)
    );
    sqlx::query(
        "INSERT INTO app.corporate_order_attendance \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
              correlation_id) \
         VALUES ($1, $2, $3, $4, 'attended', 'backoffice', $5, $6)",
    )
    .bind(new_id())
    .bind(b.order)
    .bind(susul.participant)
    .bind(c.client)
    .bind(cs_id)
    .bind(new_id())
    .execute(&mut *recorder)
    .await
    .unwrap();
    let body =
        json!({"starts_at": start_in(7), "reason_code": "company_request", "expected_revision": 0});
    let change = reschedule_path(b.order);
    let reschedule = w.post("admin", &cs, &change, &body);
    let release = async {
        common::wait_until_blocked(&w.owner, holder).await;
        recorder.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(reschedule, release);
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        w.events_of(b.order, "corporate_order_rescheduled")
            .await
            .len(),
        1
    );

    // 2. Kehadiran yang sudah tercatat tetap berlaku.
    let before = w.attendance_rows(b.order).await;
    assert_eq!(before.len(), 3, "{before:?}");
    assert!(before.iter().all(|row| row.3.is_none()), "{before:?}");
    let counts = json!({"total": 4, "attended": 2, "absent": 1, "not_recorded": 1});
    let recap = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(recap.status, 200, "{}", recap.body);
    assert_eq!(recap.json()["data"]["counts"], counts, "{}", recap.body);
    for (m, status) in [(hadir, "attended"), (absen, "absent"), (susul, "attended")] {
        assert_eq!(
            item_of(&recap, "participant_id", m)["attendance_status"],
            json!(status),
            "{}",
            recap.body
        );
    }
    let export = w.get("korporat", &c.hr, &export_path(b.order)).await;
    assert_eq!(export.status, 200, "{}", export.body);
    let csv = export.json()["data"]["content"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(csv.contains("\"Maya Hadir\",\"EMP-M1\","), "{csv}");
    assert_eq!(csv.matches(",\"Hadir\"").count(), 2, "{csv}");
    let list = w.get("admin", &cs, &path).await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert_eq!(
        list.json()["data"]["recordable"],
        json!(false),
        "{}",
        list.body
    );
    assert_eq!(list.json()["data"]["counts"], counts, "{}", list.body);

    // 3. Sebelum hari pelaksanaan jadwal baru (KEPUTUSAN-4032): peserta tanpa kehadiran dan peserta Tidak
    //    hadir menunggu (`409 3291` di Back Office dan Partner Integration API, tanpa efek, termasuk permintaan campuran
    //    dengan peserta Hadir); peserta yang sudah tercatat Hadir langsung diproses (koreksi diterima).
    let confirmed = |m: Member| json!({"participant_ref": m.reference.hyphenated().to_string(), "status": "attended", "identity_confirmed": true});
    for records in [
        json!([record(lambat, "attended")]),
        json!([record(absen, "attended")]),
        json!([confirmed(susul), record(lambat, "absent")]),
    ] {
        let body = json!({ "records": records });
        let r = w.post("admin", &cs, &path, &body).await;
        assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
        let r = w
            .partner(
                &partner_token,
                Some(&format!("hadir-{}", random_hex(6))),
                &body,
            )
            .await;
        assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    }
    let err = sqlx::query(
        "INSERT INTO app.corporate_order_attendance \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, status, source, recorded_by, \
              correlation_id) \
         VALUES ($1, $2, $3, $4, 'attended', 'backoffice', $5, $6)",
    )
    .bind(new_id())
    .bind(b.order)
    .bind(lambat.participant)
    .bind(c.client)
    .bind(cs_id)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap_err();
    let db = err.as_database_error().expect("galat database");
    assert_eq!(
        db.constraint(),
        Some("ck_co_attendance_service_day"),
        "{err}"
    );
    assert_eq!(w.attendance_rows(b.order).await, before);
    // Klinik pelaksana mengonfirmasi identitas peserta Hadir, lalu Layanan Pelanggan mengoreksi peserta Hadir lain menjadi
    // Tidak hadir: keduanya diterima sebelum hari baru (baris pengganti, ADR-004).
    let r = w
        .partner(
            &partner_token,
            Some(&format!("hadir-{}", random_hex(6))),
            &json!({"records": [confirmed(susul)]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &json!({"records": [record(hadir, "absent")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    // Kini Tidak hadir: koreksi berikutnya menunggu hari jadwal baru.
    let r = w
        .post(
            "admin",
            &cs,
            &path,
            &json!({"records": [record(hadir, "attended")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3291".into()), "{}", r.body);
    let corrected = w.attendance_rows(b.order).await;
    assert_eq!(corrected.len(), 5, "{corrected:?}");
    assert_eq!(corrected[..3], before[..], "{corrected:?}");
    let recap = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(
        recap.json()["data"]["counts"],
        json!({"total": 4, "attended": 1, "absent": 2, "not_recorded": 1}),
        "{}",
        recap.body
    );

    // 4. Jadwal dimajukan ke kemarin lalu dimundurkan lagi SAAT pencatat menunggu kunci: gerbang aplikasi melihat jadwal
    //    lama, penjaga database melihat jadwal baru. Peserta tanpa kehadiran ditolak `3291`; koreksi peserta Hadir tetap
    //    diterima (aplikasi dan penjaga database memakai syarat yang sama).
    for (body, expected) in [
        (json!({"records": [record(lambat, "attended")]}), 409),
        (
            json!({"records": [{"participant_ref": susul.reference.hyphenated().to_string(), "status": "attended", "identity_confirmed": false}]}),
            200,
        ),
    ] {
        w.move_schedule(&c, &b, cs_id, -1).await;
        let (hold, pending) =
            common::pending_corporate_reschedule(&w.app, b.order, c.client, cs_id, 7).await;
        let request = w.post("admin", &cs, &path, &body);
        let release = async {
            common::wait_until_blocked(&w.owner, pending).await;
            hold.commit().await.unwrap();
        };
        let (r, ()) = tokio::join!(request, release);
        assert_eq!(r.status, expected, "{}", r.body);
        if expected == 409 {
            assert_eq!(rc(&r), "3291", "{}", r.body);
        }
    }
    let raced = w.attendance_rows(b.order).await;
    assert_eq!(raced.len(), corrected.len() + 1, "{raced:?}");
    assert_eq!(raced[..corrected.len()], corrected[..], "{raced:?}");

    // 5. Hari pelaksanaan jadwal terbaru tiba: peserta sisanya dicatat; kehadiran lama tidak diganti.
    w.move_schedule(&c, &b, cs_id, -1).await;
    let body = json!({"records": [record(lambat, "attended")]});
    let r = w.post("admin", &cs, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let after = w.attendance_rows(b.order).await;
    assert_eq!(after.len(), raced.len() + 1, "{after:?}");
    assert_eq!(after[..raced.len()], raced[..], "{after:?}");
    let recap = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(
        recap.json()["data"]["counts"],
        json!({"total": 4, "attended": 2, "absent": 2, "not_recorded": 0}),
        "{}",
        recap.body
    );
}

fn item_of(r: &Resp, key: &str, m: Member) -> Value {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i[key] == json!(m.participant.to_string()))
        .unwrap_or_else(|| panic!("peserta tidak ada: {}", r.body))
        .clone()
}

// trace: US-1912 AC2, AC3, AC4; US-1906 AC2 (tab Peserta); TD-2081; KEPUTUSAN-3106; ADR-028 butir 3. Peserta yang baris
// snapshot pesanannya dihapus atau dianonimkan: rekap kehadiran, ekspor CSV, dan tab Peserta (dengan dan tanpa saringan)
// tetap memuat barisnya (jumlah dan status tidak berubah) tetapi TANPA nama, nomor induk, kontak, dan kirim ulang
// undangan (`registered: false`, CSV "Peserta tidak lagi terdaftar"). Daftar Back Office tidak berubah (DTO terpisah).
// HR perusahaan lain tetap 404.
#[tokio::test]
async fn deleted_or_anonymized_participants_appear_without_name_in_every_hr_view() {
    let w = world().await;
    let (c, b, _partner, cs) = w.scheduled_order().await;
    let hapus = w.member(&c, b.order, "Hapus Hadir", Some("EMP-H2")).await;
    let anonim = w.member(&c, b.order, "Anonim Hadir", Some("EMP-A2")).await;
    let aktif = w.member(&c, b.order, "Aktif Hadir", Some("EMP-K2")).await;
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(hapus, "attended"), record(anonim, "absent"), record(aktif, "attended")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Penanda yang diisi pekerja privasi (TD-1840). Nama, email, dan nomor induk snapshot sengaja dibiarkan: server
    // sendiri yang wajib tidak mengirimnya.
    sqlx::query(
        "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' WHERE id = $1",
    )
    .bind(hapus.reference)
    .execute(&w.owner)
    .await
    .unwrap();
    sqlx::query("UPDATE app.corporate_order_participant SET anonymized_at = now() WHERE id = $1")
        .bind(anonim.reference)
        .execute(&w.owner)
        .await
        .unwrap();
    // Nama, nomor induk, dan email lengkap (helper `member`) peserta yang tidak lagi terdaftar.
    let secrets = [
        "Hapus Hadir".to_string(),
        "EMP-H2".to_string(),
        "Anonim Hadir".to_string(),
        "EMP-A2".to_string(),
        format!("peserta-{}@example.com", hapus.participant.simple()),
        format!("peserta-{}@example.com", anonim.participant.simple()),
    ];
    let leaks = |body: &str| -> Vec<String> {
        secrets
            .iter()
            .filter(|s| body.contains(s.as_str()))
            .cloned()
            .collect()
    };

    // Rekap kehadiran: baris dan jumlah tetap, nama dan nomor induk tidak dikirim.
    let recap = w.get("korporat", &c.hr, &recap_path(b.order)).await;
    assert_eq!(recap.status, 200, "{}", recap.body);
    assert_eq!(
        recap.json()["data"]["counts"],
        json!({"total": 3, "attended": 2, "absent": 1, "not_recorded": 0})
    );
    assert!(leaks(&recap.body).is_empty(), "rekap: {}", recap.body);
    for (m, status) in [(hapus, "attended"), (anonim, "absent")] {
        let i = item_of(&recap, "participant_id", m);
        assert_eq!(
            (
                &i["registered"],
                &i["full_name"],
                &i["employee_number"],
                &i["attendance_status"]
            ),
            (&json!(false), &Value::Null, &Value::Null, &json!(status)),
            "{i}"
        );
    }
    let kept = item_of(&recap, "participant_id", aktif);
    assert_eq!(
        (
            &kept["registered"],
            &kept["full_name"],
            &kept["employee_number"]
        ),
        (&json!(true), &json!("Aktif Hadir"), &json!("EMP-K2"))
    );

    // Ekspor CSV: "Peserta tidak lagi terdaftar" tanpa nomor induk; status kehadiran tetap.
    let r = w.get("korporat", &c.hr, &export_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    let gone: Vec<&str> = csv
        .split("\r\n")
        .filter(|l| l.starts_with("\"Peserta tidak lagi terdaftar\",\"\","))
        .collect();
    assert_eq!(gone.len(), 2, "{csv}");
    assert!(gone.iter().any(|l| l.ends_with(",\"Hadir\"")), "{csv}");
    assert!(
        gone.iter().any(|l| l.ends_with(",\"Tidak hadir\"")),
        "{csv}"
    );
    assert!(csv.contains("\"Aktif Hadir\",\"EMP-K2\","), "{csv}");
    assert!(leaks(&csv).is_empty(), "ekspor: {csv}");

    // Tab Peserta pesanan: tanpa nama, kontak tersamar, nomor induk, dan kirim ulang; status undangan tetap.
    let path = format!("/v1/corporate/orders/{}/participants", b.order);
    let list = w.get("korporat", &c.hr, &path).await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert_eq!(list.json()["data"]["invitation_counts"]["total"], json!(3));
    assert!(leaks(&list.body).is_empty(), "tab Peserta: {}", list.body);
    for m in [hapus, anonim] {
        let i = item_of(&list, "corporate_participant_id", m);
        assert_eq!(
            (
                &i["registered"],
                &i["full_name"],
                &i["employee_number"],
                &i["email_masked"],
                &i["phone_masked"],
                &i["invitation"]["resend_available"],
            ),
            (
                &json!(false),
                &Value::Null,
                &Value::Null,
                &Value::Null,
                &Value::Null,
                &json!(false)
            ),
            "{i}"
        );
        assert!(i["invitation"]["status"].is_string(), "{i}");
    }
    let kept = item_of(&list, "corporate_participant_id", aktif);
    assert_eq!(
        (
            &kept["registered"],
            &kept["full_name"],
            &kept["employee_number"]
        ),
        (&json!(true), &json!("Aktif Hadir"), &json!("EMP-K2"))
    );
    assert!(kept["email_masked"].is_string(), "{kept}");
    // Saringan status undangan memakai query lain (CTE): penanda yang sama berlaku.
    let status = item_of(&list, "corporate_participant_id", hapus)["invitation"]["status"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{path}?invitation_status={status}"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let i = item_of(&r, "corporate_participant_id", hapus);
    assert_eq!(
        (&i["registered"], &i["full_name"], &i["email_masked"]),
        (&json!(false), &Value::Null, &Value::Null),
        "{i}"
    );
    assert!(leaks(&r.body).is_empty(), "saringan: {}", r.body);

    // Back Office tidak berubah: data pencocokan laporan klinik tetap memuat nama snapshot (DTO terpisah).
    let r = w.get("admin", &cs, &backoffice_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.body.contains("Hapus Hadir") && r.body.contains("Anonim Hadir"),
        "{}",
        r.body
    );

    // Lintas tenant: tetap 404 untuk ketiga kanal HR, tanpa data apa pun.
    let other = w.company().await;
    for p in [recap_path(b.order), export_path(b.order), path.clone()] {
        let r = w.get("korporat", &other.hr, &p).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{p} {}", r.body);
        assert!(leaks(&r.body).is_empty(), "{p}: {}", r.body);
    }
}

/// Menelusuri daftar `path` dengan `limit=1` sampai habis: nilai `key` setiap butir, urut halaman. Setiap halaman
/// berisi tepat satu butir; halaman terakhir tanpa cursor.
async fn walk(w: &World, realm: &str, sub: &str, path: &str, key: &str) -> Vec<String> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..20 {
        let url = match &cursor {
            None => format!("{path}{sep}limit=1"),
            Some(c) => format!("{path}{sep}limit=1&cursor={c}"),
        };
        let r = w.get(realm, sub, &url).await;
        assert_eq!(r.status, 200, "{url} {}", r.body);
        let d = r.json()["data"].clone();
        let items = d["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{url} {}", r.body);
        seen.push(items[0][key].as_str().unwrap().to_string());
        if d["has_more"] == json!(false) {
            assert_eq!(d["next_cursor"], Value::Null, "{url}");
            return seen;
        }
        cursor = Some(d["next_cursor"].as_str().unwrap().to_string());
    }
    panic!("daftar {path} tidak selesai dalam 20 halaman");
}

// trace: TD-2122, KEPUTUSAN-3106, KEPUTUSAN-3202, US-1912 AC1, AC3; US-1906 AC2 (tab Peserta). Di setiap daftar HR
// (rekap kehadiran, tab Peserta dengan dan tanpa saringan, ekspor CSV) peserta terdaftar urut nama, lalu peserta yang
// tidak lagi terdaftar urut ID peserta, bukan nama: posisi barisnya tidak membocorkan huruf awal nama. Cursor `limit=1`
// tetap benar saat melintasi batas terdaftar -> tidak lagi terdaftar (tanpa baris hilang atau berulang). Daftar Back
// Office tetap urut nama untuk semua baris.
#[tokio::test]
async fn removed_participants_sort_after_registered_ones_by_id_not_name() {
    let w = world().await;
    let (c, b, _partner, cs) = w.scheduled_order().await;
    // Urutan pembuatan sengaja berbeda dari urutan nama: ID UUIDv7 naik menurut waktu pembuatan (jeda 2 md), jadi
    // "Zaki" (dianonimkan) ber-ID lebih kecil daripada "Aaron" (dihapus) walau namanya di belakang.
    let mut made = Vec::new();
    for (name, emp) in [
        ("Zaki Urut", "EMP-U4"),
        ("Dewi Urut", "EMP-U3"),
        ("Budi Urut", "EMP-U2"),
        ("Aaron Urut", "EMP-U1"),
    ] {
        made.push(w.member(&c, b.order, name, Some(emp)).await);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let (zaki, dewi, budi, aaron) = (made[0], made[1], made[2], made[3]);
    assert!(zaki.participant < aaron.participant);
    let r = w
        .post(
            "admin",
            &cs,
            &backoffice_path(b.order),
            &json!({"records": [record(zaki, "attended"), record(aaron, "absent"), record(budi, "attended")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    sqlx::query("UPDATE app.corporate_order_participant SET anonymized_at = now() WHERE id = $1")
        .bind(zaki.reference)
        .execute(&w.owner)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' WHERE id = $1",
    )
    .bind(aaron.reference)
    .execute(&w.owner)
    .await
    .unwrap();
    let id = |m: Member| m.participant.to_string();
    // Terdaftar urut nama (Budi, Dewi), lalu tidak lagi terdaftar urut ID (Zaki, Aaron) — bukan urut nama (Aaron, Zaki).
    let expected = vec![id(budi), id(dewi), id(zaki), id(aaron)];

    let recap = walk(
        &w,
        "korporat",
        &c.hr,
        &recap_path(b.order),
        "participant_id",
    )
    .await;
    assert_eq!(recap, expected, "rekap kehadiran");
    let tab = format!("/v1/corporate/orders/{}/participants", b.order);
    let peserta = walk(&w, "korporat", &c.hr, &tab, "corporate_participant_id").await;
    assert_eq!(peserta, expected, "tab Peserta");
    // Saringan status undangan (query CTE): semua peserta beremail tanpa undangan = belum dikirim.
    let filtered = walk(
        &w,
        "korporat",
        &c.hr,
        &format!("{tab}?invitation_status=not_sent"),
        "corporate_participant_id",
    )
    .await;
    assert_eq!(filtered, expected, "tab Peserta tersaring");
    // Cursor peserta yang tidak lagi terdaftar membuka halaman berikutnya dengan kunci ID (bukan nama).
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=3", recap_path(b.order)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["items"][2]["participant_id"],
        json!(id(zaki))
    );
    let after_zaki = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=5&cursor={after_zaki}", recap_path(b.order)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rest: Vec<Value> = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["participant_id"].clone())
        .collect();
    assert_eq!(rest, vec![json!(id(aaron))]);

    // Ekspor CSV: urutan sama; baris tidak lagi terdaftar dikenali dari status kehadirannya saja.
    let r = w.get("korporat", &c.hr, &export_path(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    let lines: Vec<&str> = csv
        .trim_start_matches('\u{FEFF}')
        .split("\r\n")
        .filter(|l| !l.is_empty())
        .skip(1)
        .collect();
    assert_eq!(lines.len(), 4, "{csv}");
    assert!(lines[0].starts_with("\"Budi Urut\",\"EMP-U2\","), "{csv}");
    assert!(lines[1].starts_with("\"Dewi Urut\",\"EMP-U3\","), "{csv}");
    assert!(
        lines[2].starts_with("\"Peserta tidak lagi terdaftar\",\"\",")
            && lines[2].ends_with(",\"Hadir\""),
        "{csv}"
    );
    assert!(
        lines[3].starts_with("\"Peserta tidak lagi terdaftar\",\"\",")
            && lines[3].ends_with(",\"Tidak hadir\""),
        "{csv}"
    );

    // Back Office tidak berubah (KEPUTUSAN-3202): urut nama untuk semua baris, cursor tetap benar.
    let refs = walk(
        &w,
        "admin",
        &cs,
        &backoffice_path(b.order),
        "participant_ref",
    )
    .await;
    let r = |m: Member| m.reference.to_string();
    assert_eq!(
        refs,
        vec![r(aaron), r(budi), r(dewi), r(zaki)],
        "Back Office"
    );
}

// ------------------------------------------------------------------ kursor posisi utuh (TD-2240, TD-2181)

/// Perubahan baris snapshot di tengah penelusuran (penanda yang kelak diisi pekerja privasi, TD-1840).
#[derive(Clone, Copy)]
enum Change {
    /// `deleted_at` diisi; nama tidak berubah.
    Delete,
    /// `anonymized_at` diisi dan nama ditimpa (penimpaan TD-1840 disimulasikan).
    Anonymize(&'static str),
}

impl World {
    async fn change(&self, m: Member, c: Change) {
        match c {
            Change::Delete => sqlx::query(
                "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' \
                 WHERE id = $1",
            )
            .bind(m.reference),
            Change::Anonymize(name) => sqlx::query(
                "UPDATE app.corporate_order_participant SET anonymized_at = now(), full_name = $2 WHERE id = $1",
            )
            .bind(m.reference)
            .bind(name),
        }
        .execute(&self.owner)
        .await
        .unwrap();
    }

    /// Mengembalikan baris snapshot ke keadaan terdaftar dengan nama `name` (penyiapan ulang antar-penelusuran).
    async fn restore(&self, m: Member, name: &str) {
        sqlx::query(
            "UPDATE app.corporate_order_participant \
             SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL, anonymized_at = NULL, full_name = $2 \
             WHERE id = $1",
        )
        .bind(m.reference)
        .bind(name)
        .execute(&self.owner)
        .await
        .unwrap();
    }

    /// `data.next_cursor` halaman pertama `limit=1` daftar `path`.
    async fn first_cursor(&self, realm: &str, sub: &str, path: &str) -> String {
        let r = self.get(realm, sub, &format!("{path}?limit=1")).await;
        assert_eq!(r.status, 200, "{path} {}", r.body);
        r.json()["data"]["next_cursor"]
            .as_str()
            .unwrap()
            .to_string()
    }
}

/// Semua peserta kembali terdaftar dengan nama asal, lalu `removed` sudah tidak lagi terdaftar sebelum penelusuran.
async fn reset(w: &World, made: &[(Member, &str)], removed: &[(Member, Change)]) {
    for (m, name) in made {
        w.restore(*m, name).await;
    }
    for (m, c) in removed {
        w.change(*m, *c).await;
    }
}

/// Seperti [`walk`], tetapi tepat sesudah halaman yang butirnya `target_key` diterima, baris `target` diubah dengan
/// `change` (baris kursor berubah di tengah penelusuran). Mengembalikan `(nilai key, registered)` setiap butir;
/// `registered` = `None` untuk daftar tanpa field itu.
#[allow(clippy::too_many_arguments)]
async fn walk_changing(
    w: &World,
    realm: &str,
    sub: &str,
    path: &str,
    key: &str,
    target: Member,
    target_key: &str,
    change: Change,
) -> Vec<(String, Option<bool>)> {
    let sep = if path.contains('?') { '&' } else { '?' };
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    let mut changed = false;
    for _ in 0..30 {
        let url = match &cursor {
            None => format!("{path}{sep}limit=1"),
            Some(c) => format!("{path}{sep}limit=1&cursor={c}"),
        };
        let r = w.get(realm, sub, &url).await;
        assert_eq!(r.status, 200, "{url} {}", r.body);
        let d = r.json()["data"].clone();
        let items = d["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{url} {}", r.body);
        let value = items[0][key].as_str().unwrap().to_string();
        seen.push((value.clone(), items[0]["registered"].as_bool()));
        if !changed && value == target_key {
            w.change(target, change).await;
            changed = true;
        }
        if d["has_more"] == json!(false) {
            assert_eq!(d["next_cursor"], Value::Null, "{url}");
            assert!(
                changed,
                "{path}: baris {target_key} tidak pernah menjadi kursor"
            );
            return seen;
        }
        cursor = Some(d["next_cursor"].as_str().unwrap().to_string());
    }
    panic!("daftar {path} tidak selesai dalam 30 halaman");
}

/// Galat kursor tidak sah: `422` `1001` dengan field `cursor` `invalid_format` (kode yang sudah ada).
fn assert_cursor_rejected(r: &Resp, what: &str) {
    assert_eq!(
        (r.status, rc(r)),
        (422, "1001".into()),
        "{what}: {}",
        r.body
    );
    let e = &r.json()["metadata"]["errors"][0];
    assert_eq!(
        (e["field"].as_str(), e["code"].as_str()),
        (Some("cursor"), Some("invalid_format")),
        "{what}: {}",
        r.body
    );
}

// trace: TD-2240, TD-2181, KEPUTUSAN-3262, KEPUTUSAN-3106, KEPUTUSAN-3202; US-1912 AC1, US-1906 AC2, US-1914 (daftar
// HR), US-1917 AC4 (Back Office). Baris kursor yang dihapus atau dianonimkan di tengah penelusuran tidak melewatkan
// baris apa pun dan tidak mengulang baris lain, di bagian terdaftar maupun tidak lagi terdaftar, di setiap daftar
// snapshot (rekap kehadiran, tab Peserta dengan dan tanpa saringan, ringkasan hasil, Back Office). Dengan kursor lama
// (hanya ID, kunci urut dibaca ulang) kasus bagian terdaftar melewatkan Citra, Dodi, dan Rina, dan kasus Back Office
// dengan anonimisasi mengulang Ani.
#[tokio::test]
async fn changing_the_cursor_row_mid_paging_neither_skips_nor_repeats_rows() {
    let w = world().await;
    let (c, b, _partner, cs) = w.scheduled_order().await;
    // ID UUIDv7 naik menurut urutan pembuatan (jeda 2 md): Rina < Ani < Budi < Citra < Dodi < Sari.
    let names = [
        "Rina Lama",
        "Ani Urut",
        "Budi Urut",
        "Citra Urut",
        "Dodi Urut",
        "Sari Lama",
    ];
    let mut made = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let m = w
            .member(&c, b.order, name, Some(&format!("EMP-K{i}")))
            .await;
        made.push((m, *name));
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let m = |i: usize| made[i].0;
    let (rina, ani, budi, citra, dodi, sari) = (m(0), m(1), m(2), m(3), m(4), m(5));
    assert!(rina.participant < ani.participant && dodi.participant < sari.participant);
    // Dua peserta sudah tidak lagi terdaftar sebelum penelusuran mulai.
    let removed = [
        (rina, Change::Anonymize("Rina Lama")),
        (sari, Change::Delete),
    ];
    let id = |m: Member| m.participant.to_string();
    let tab = format!("/v1/corporate/orders/{}/participants", b.order);
    let hr_lists = [
        (recap_path(b.order), "participant_id"),
        (tab.clone(), "corporate_participant_id"),
        (
            format!("{tab}?invitation_status=not_sent"),
            "corporate_participant_id",
        ),
        (
            format!("/v1/corporate/orders/{}/result-summaries", b.order),
            "participant_id",
        ),
    ];
    for (path, key) in &hr_lists {
        for change in [Change::Delete, Change::Anonymize("Aaa Anonim")] {
            // Bagian terdaftar: Budi menjadi kursor lalu berubah. Citra, Dodi, lalu bagian tidak lagi terdaftar (urut
            // ID: Rina, Budi, Sari) tetap muncul. Budi muncul kedua kalinya karena barisnya sendiri pindah ke bagian
            // tidak lagi terdaftar (kini tanpa nama), bukan karena kursor; tidak ada baris lain yang berulang.
            reset(&w, &made, &removed).await;
            let got =
                walk_changing(&w, "korporat", &c.hr, path, key, budi, &id(budi), change).await;
            let ids: Vec<String> = got.iter().map(|(k, _)| k.clone()).collect();
            assert_eq!(
                ids,
                vec![
                    id(ani),
                    id(budi),
                    id(citra),
                    id(dodi),
                    id(rina),
                    id(budi),
                    id(sari)
                ],
                "{path}: bagian terdaftar"
            );
            if got[0].1.is_some() {
                let flags: Vec<Option<bool>> = got.iter().map(|(_, f)| *f).collect();
                let (t, f) = (Some(true), Some(false));
                assert_eq!(flags, vec![t, t, t, t, f, f, f], "{path}");
            }

            // Bagian tidak lagi terdaftar: Rina (kursor) berubah lagi; Sari tetap muncul, tanpa baris berulang.
            reset(&w, &made, &removed).await;
            let got =
                walk_changing(&w, "korporat", &c.hr, path, key, rina, &id(rina), change).await;
            let ids: Vec<String> = got.iter().map(|(k, _)| k.clone()).collect();
            assert_eq!(
                ids,
                vec![id(ani), id(budi), id(citra), id(dodi), id(rina), id(sari)],
                "{path}: bagian tidak lagi terdaftar"
            );
        }
    }

    // Back Office (urut nama untuk semua baris): Budi menjadi kursor lalu dianonimkan dengan nama yang kini berada di
    // depan. Kursor lama membaca ulang kunci "aaa anonim" dan mengulang Ani; kursor baru melanjutkan dari "budi urut".
    // Hapus tidak mengubah nama, jadi posisinya tetap.
    for change in [Change::Anonymize("Aaa Anonim"), Change::Delete] {
        reset(&w, &made, &removed).await;
        let got = walk_changing(
            &w,
            "admin",
            &cs,
            &backoffice_path(b.order),
            "participant_ref",
            budi,
            &budi.reference.to_string(),
            change,
        )
        .await;
        let refs: Vec<String> = got.into_iter().map(|(k, _)| k).collect();
        let r = |m: Member| m.reference.to_string();
        assert_eq!(
            refs,
            vec![r(ani), r(budi), r(citra), r(dodi), r(rina), r(sari)],
            "Back Office"
        );
    }
}

/// Isi kursor dibungkus ulang base64url tanpa padding; hanya untuk test perusakan.
fn reencode(plain: &str) -> String {
    use base64::Engine;
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(plain.as_bytes())
}

/// Isi kursor (base64url tanpa padding dibuka).
fn open_cursor(text: &str) -> String {
    use base64::Engine;
    String::from_utf8(
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(text)
            .unwrap(),
    )
    .unwrap()
}

// trace: TD-2240 negatif, ADR-028 (isolasi tenant). Kursor yang dirusak (versi, jenis urutan, pesanan, bagian, kunci
// nama, ID peserta di luar snapshot, base64 rusak), bentuk lama berisi ID peserta saja, kursor HR di daftar Back Office
// dan sebaliknya, serta kursor pesanan perusahaan lain ditolak `422` `cursor` tanpa data; kursor perusahaan lain di
// pesanan pemiliknya tetap `404` lebih dulu.
#[tokio::test]
async fn tampered_foreign_or_legacy_cursors_are_rejected() {
    let w = world().await;
    let (c, b, _partner, cs) = w.scheduled_order().await;
    let ani = w.member(&c, b.order, "Ani Kursor", Some("EMP-C1")).await;
    let _budi = w.member(&c, b.order, "Budi Kursor", Some("EMP-C2")).await;
    let tab = format!("/v1/corporate/orders/{}/participants", b.order);
    let summaries = format!("/v1/corporate/orders/{}/result-summaries", b.order);
    let hr_lists = [recap_path(b.order), tab.clone(), summaries.clone()];
    let good = w
        .first_cursor("korporat", &c.hr, &recap_path(b.order))
        .await;
    let plain = open_cursor(&good);
    let parts: Vec<&str> = plain.splitn(6, '.').collect();
    assert_eq!(parts.len(), 6, "{plain}");
    assert_eq!(parts[2], b.order.simple().to_string());
    assert_eq!(parts[4], ani.participant.simple().to_string());
    // Kursor sah dari satu daftar HR berlaku di daftar HR lain pesanan yang sama (urutan sama).
    for path in &hr_lists {
        let r = w
            .get("korporat", &c.hr, &format!("{path}?limit=1&cursor={good}"))
            .await;
        assert_eq!(r.status, 200, "{path} {}", r.body);
    }
    let with = |i: usize, v: &str| {
        let mut p: Vec<String> = parts.iter().map(|s| (*s).to_string()).collect();
        p[i] = v.to_string();
        reencode(&p.join("."))
    };
    let stranger = new_id().simple().to_string();
    let tampered = [
        ("versi", with(0, "s9")),
        ("jenis urutan", with(1, "b")),
        ("pesanan lain", with(2, &stranger)),
        ("bagian tidak lagi terdaftar berkunci nama", with(3, "1")),
        ("bagian tak dikenal", with(3, "7")),
        ("peserta di luar snapshot", with(4, &stranger)),
        ("kunci nama kosong", with(5, "")),
        ("kunci nama terlalu panjang", with(5, &"a".repeat(401))),
        ("base64 rusak", format!("{good}!")),
        ("base64 berpadding", format!("{good}=")),
        ("bentuk lama ID saja", ani.participant.to_string()),
    ];
    for path in &hr_lists {
        for (what, cur) in &tampered {
            let r = w
                .get("korporat", &c.hr, &format!("{path}?limit=1&cursor={cur}"))
                .await;
            assert_cursor_rejected(&r, &format!("{path} {what}"));
            assert!(!r.body.contains("Kursor"), "{what}: {}", r.body);
        }
    }
    // Kursor HR tidak berlaku di daftar Back Office (urutan berbeda), dan sebaliknya.
    let r = w
        .get(
            "admin",
            &cs,
            &format!("{}?limit=1&cursor={good}", backoffice_path(b.order)),
        )
        .await;
    assert_cursor_rejected(&r, "kursor HR di Back Office");
    let bo = w
        .first_cursor("admin", &cs, &backoffice_path(b.order))
        .await;
    let r = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=1&cursor={bo}", recap_path(b.order)),
        )
        .await;
    assert_cursor_rejected(&r, "kursor Back Office di rekap HR");

    // Lintas tenant: perusahaan lain dengan pesanan berjadwal sendiri.
    let (c2, b2, _p2, _cs2) = w.scheduled_order().await;
    let _xena = w.member(&c2, b2.order, "Xena Lain", Some("EMP-X1")).await;
    let _yuni = w.member(&c2, b2.order, "Yuni Lain", Some("EMP-X2")).await;
    let hr_lists2 = [
        recap_path(b2.order),
        format!("/v1/corporate/orders/{}/participants", b2.order),
        format!("/v1/corporate/orders/{}/result-summaries", b2.order),
    ];
    // Kursor pesanan perusahaan A dipakai HR perusahaan B di pesanannya sendiri: 422, tanpa data A.
    for path in &hr_lists2 {
        let r = w
            .get("korporat", &c2.hr, &format!("{path}?limit=1&cursor={good}"))
            .await;
        assert_cursor_rejected(&r, &format!("{path} kursor perusahaan lain"));
        assert!(!r.body.contains("Kursor"), "{}", r.body);
    }
    // Kursor milik B dipakai HR B di pesanan A: 404 lebih dulu (kepemilikan), apa pun kursornya.
    let foreign = w
        .first_cursor("korporat", &c2.hr, &recap_path(b2.order))
        .await;
    for path in &hr_lists {
        let r = w
            .get(
                "korporat",
                &c2.hr,
                &format!("{path}?limit=1&cursor={foreign}"),
            )
            .await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path} {}",
            r.body
        );
        assert!(!r.body.contains("Kursor"), "{}", r.body);
    }
    // Kursor B yang ID pesanannya dipalsukan menjadi pesanan A, dipakai HR A di pesanan A: peserta B di luar snapshot A.
    let fp = open_cursor(&foreign);
    let mut fparts: Vec<String> = fp.splitn(6, '.').map(str::to_string).collect();
    fparts[2] = b.order.simple().to_string();
    let forged = reencode(&fparts.join("."));
    for path in &hr_lists {
        let r = w
            .get(
                "korporat",
                &c.hr,
                &format!("{path}?limit=1&cursor={forged}"),
            )
            .await;
        assert_cursor_rejected(&r, &format!("{path} peserta perusahaan lain"));
        assert!(!r.body.contains("Xena"), "{}", r.body);
    }
}
