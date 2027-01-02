//! US-1914 "Ringkasan hasil untuk HR dengan persetujuan" (T1: persetujuan EP-16, isolasi tenant ADR-028, enkripsi
//! ADR-013, audit ADR-009; KEPUTUSAN-1789, KEPUTUSAN-1790): proses `api` lengkap (router produksi) terhadap PostgreSQL 18
//! sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dengan keyring DEK sungguhan (KEK tiruan). Pelunasan
//! memakai jalur sungguhan (fixture disalin dari `corporate_attendance.rs`; berkas test tidak berbagi modul). Peserta
//! memberi dan menarik persetujuan lewat API pasien sungguhan (US-1913); penautan undangan lewat SQL.
//!
//! Positif: Layanan Pelanggan mencatat kesimpulan dari laporan klinik (terenkripsi; respons tanpa nilai), HR melihat
//! kesimpulan HANYA untuk peserta yang persetujuannya aktif, koreksi = baris pengganti, penarikan berlaku pada
//! permintaan berikutnya (AC8), ekspor CSV mengikuti persetujuan saat unduh (AC5); E-05, E-09, E-12 tercatat bertenant
//! dan bersubjek tanpa nilai kesimpulan.
//!
//! Negatif: tanpa persetujuan, persetujuan ditarik, dan ringkasan belum ada dijawab SAMA (AC2); persetujuan dari akun
//! tertaut yang identitasnya belum "Disetujui", "Disetujui" atas nama/tanggal lahir lain, atau kembali "Menunggu
//! verifikasi" tidak membuka kesimpulan di daftar, detail, maupun ekspor, dan akun seperti itu tidak dapat memberi
//! persetujuan (gerbang AB-87, temuan keamanan B-1); percobaan detail yang
//! ditolak tercatat E-05 gagal; hasil lengkap tidak ada (AC3); admin sub-peran apa pun tidak dapat membaca (AC4);
//! tanpa agregat (AC7); perusahaan lain dan peserta pesanan lain `404 3001`; pesanan belum Terjadwal `409 3292`;
//! sebelum hari pelaksanaan `409 3293` (juga bila jadwal dimundurkan walau jadwal awal sudah lewat, dan penjaga database
//! menolak sisipan langsung; jadwal dimajukan membuka pencatatan, KEPUTUSAN-1791, TD-2760; jadwal dimundurkan dan
//! di-commit selagi pencatat menunggu kunci tetap 3293 lewat penjaga database, pola TD-2781); bukan Layanan Pelanggan `403`; realm salah `401`; isian rusak `422`; peserta
//! Tidak hadir, belum dicatat, atau dikoreksi menjadi Tidak hadir `422` `not_attended` untuk seluruh permintaan
//! (KEPUTUSAN-2813); peserta yang dihapus atau dianonimkan tanpa nama dan nomor induk di daftar, detail, dan ekspor
//! (KEPUTUSAN-3106). Kehadiran dicatat lewat endpoint Back Office sungguhan (pola `corporate_attendance.rs`).
//! Pemusnahan DEK lewat role pekerja privasi sungguhan (`RS_TEST_DB_PRIVACY_WORKER_URL`, TD-2481): ringkasan itu tampil
//! "Ringkasan tidak tersedia"; `rs_api` tidak dapat memusnahkan dan DEK yang dimusnahkan tidak dapat dipulihkan.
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

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use crypto::{Keyring, KeyringConfig, System};
use files::random_hex;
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
    legal_name: String,
}

struct Billed {
    order: Uuid,
    invoice: Uuid,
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
    .with_corporate_result_summary(Arc::new(keyring));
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
        Billed { order, invoice }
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

    /// Pesanan lunas menjadi Terjadwal dengan jadwal `offset` dari sekarang (`-1 day` = hari pelaksanaan sudah lewat). Jalur API menolak waktu
    /// lampau, jadi transisi dan jadwal ditulis langsung dengan bentuk yang sama dengan `schedule.rs` (penjaga
    /// `tg_co_schedule_*` tetap berlaku: pesanan Terjadwal dan invoice Lunas).
    async fn schedule_at(&self, c: &Company, b: &Billed, admin: Uuid, offset: &str) {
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
             VALUES ($1, $2, $3, $4, now() + $5::text::interval, 'Asia/Makassar')",
        )
        .bind(new_id())
        .bind(admin)
        .bind(b.order)
        .bind(c.client)
        .bind(offset)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    /// Seperti [`Self::schedule_at`], tetapi pesanan Terjadwal TANPA jadwal awal dan tanpa revisi (data rusak yang tidak
    /// dapat dibuat lewat API; TD-2816): hanya transisi status.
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

    /// Perusahaan, pesanan lunas berjadwal kemarin, dan Layanan Pelanggan.
    async fn scheduled_order(&self) -> (Company, Billed, String) {
        let c = self.company().await;
        let b = self.invoice(&c).await;
        self.pay(&c, &b).await;
        let (cs_id, cs) = self.admin(&["customer_service"]).await;
        self.schedule_at(&c, &b, cs_id, "-1 day").await;
        (c, b, cs)
    }
}

struct Patient {
    sub: String,
    account: Uuid,
    care_recipient: Uuid,
}

/// Versi teks persetujuan berbagi (seed migrasi 20261217600000, DRAF; draf diterima di lingkungan uji).
const TEXT_VERSION: &str = "01a2008d-7400-7000-8000-000000000d01";

fn path_list(order: Uuid) -> String {
    format!("/v1/corporate/orders/{order}/result-summaries")
}

fn path_detail(order: Uuid, participant: Uuid) -> String {
    format!("/v1/corporate/orders/{order}/result-summaries/{participant}")
}

fn path_export(order: Uuid) -> String {
    format!("/v1/corporate/orders/{order}/result-summary-export")
}

fn path_record(order: Uuid) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/result-summaries")
}

fn record(m: Member, conclusion: &str) -> Value {
    json!({"participant_ref": m.reference.hyphenated().to_string(), "conclusion": conclusion})
}

fn path_attendance(order: Uuid) -> String {
    format!("/backoffice/v1/corporate-orders/{order}/attendance")
}

impl World {
    async fn account(&self, kind: &str, realm: &str, sub: &str) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, $2, $3, $4, $5, 'active', now())",
        )
        .bind(id)
        .bind(kind)
        .bind(realm)
        .bind(sub)
        .bind(format!("{sub}@contoh.invalid"))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    /// Akun pasien dengan penerima layanan pemilik akun bernama `name` dan lahir `birth` (YYYY-MM-DD).
    async fn patient_as(&self, name: &str, birth: &str) -> Patient {
        let sub = format!("pasien-ringkasan-{}", random_hex(8));
        let account = self.account("patient", "pasien", &sub).await;
        let patient = new_id();
        sqlx::query(
            "INSERT INTO app.patient (id, account_id, processing_status) VALUES ($1, $2, 'normal')",
        )
        .bind(patient)
        .bind(account)
        .execute(&self.app)
        .await
        .unwrap();
        let care_recipient = new_id();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, true, NULL, $3, $4::date, 'female')",
        )
        .bind(care_recipient)
        .bind(patient)
        .bind(name)
        .bind(birth)
        .execute(&self.app)
        .await
        .unwrap();
        Patient {
            sub,
            account,
            care_recipient,
        }
    }

    /// Undangan peserta `m` yang diterima `p` (riwayat queued -> accepted), seperti `corporate_share_consent.rs`.
    async fn accepted(&self, c: &Company, order: Uuid, m: Member, p: &Patient) {
        let inv = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '3 days')",
        )
        .bind(inv)
        .bind(c.client)
        .bind(order)
        .bind(m.participant)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 1, 'queued', 'system', $3)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) \
             VALUES ($1, 'queued', 1, $2, $3, $4)",
        )
        .bind(inv)
        .bind(c.client)
        .bind(order)
        .bind(m.participant)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 2, 'queued', 'accepted', 'patient', $3, $4)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(p.account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_invitation_state SET status = 'accepted', version = 2, updated_at = now() \
             WHERE corporate_invitation_id = $1",
        )
        .bind(inv)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id) \
             VALUES ($1, $2, $3, 'accepted', $4, $5)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(c.client)
        .bind(p.account)
        .bind(p.care_recipient)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Peserta `m` tertaut ke akun pasien baru yang identitasnya "Disetujui" atas nama dan tanggal lahir snapshot `m`
    /// (syarat memberi persetujuan dan syarat HR membuka kesimpulan, gerbang AB-87 / temuan keamanan B-1).
    async fn linked(&self, c: &Company, order: Uuid, m: Member) -> Patient {
        let (name, birth): (String, String) = sqlx::query_as(
            "SELECT full_name, birth_date::text FROM app.corporate_order_participant WHERE id = $1",
        )
        .bind(m.reference)
        .fetch_one(&self.app)
        .await
        .unwrap();
        self.linked_as(c, order, m, &name, &birth, Some("approved"))
            .await
    }

    /// Peserta `m` tertaut ke akun pasien baru bernama `name`, lahir `birth`, dengan pengajuan identitas `status`
    /// (`None` = belum mengunggah).
    async fn linked_as(
        &self,
        c: &Company,
        order: Uuid,
        m: Member,
        name: &str,
        birth: &str,
        status: Option<&str>,
    ) -> Patient {
        let p = self.patient_as(name, birth).await;
        if let Some(st) = status {
            common::identity_request(&self.app, p.account, p.care_recipient, st).await;
        }
        self.accepted(c, order, m, &p).await;
        p
    }

    /// Bukti persetujuan `granted` yang tersimpan LANGSUNG (tanpa API) untuk penautan `p` ke peserta `m`: meniru
    /// persetujuan yang tercatat sebelum gerbang identitas ada (data lama), supaya gerbang baca diuji terpisah.
    async fn legacy_grant(&self, order: Uuid, m: Member, p: &Patient) {
        sqlx::query(
            "INSERT INTO app.corporate_share_consent_record \
               (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, \
                consent_text_version_id, action, channel, correlation_id) \
             SELECT $1, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id, i.id, $2, 'granted', \
                    'patient_app', $3 \
               FROM app.corporate_invitation i \
               JOIN app.corporate_invitation_response r ON r.corporate_invitation_id = i.id \
              WHERE i.corporate_order_id = $4 AND i.corporate_participant_id = $5 AND r.account_id = $6",
        )
        .bind(new_id())
        .bind(Uuid::parse_str(TEXT_VERSION).unwrap())
        .bind(new_id())
        .bind(order)
        .bind(m.participant)
        .bind(p.account)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// PUT persetujuan berbagi mentah (status dan kode diperiksa pemanggil).
    async fn consent_raw(&self, p: &Patient, order: Uuid, decision: &str) -> Resp {
        let t = token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.sub);
        common::request_json(
            self.addr,
            "PUT",
            &format!("/patient/v1/corporate-services/{order}/result-sharing-consent"),
            &[&format!("Authorization: Bearer {t}")],
            &json!({"consent_text_version_id": TEXT_VERSION, "decision": decision}),
        )
        .await
    }

    /// Keputusan persetujuan berbagi lewat API pasien (US-1913): `granted` atau `withdrawn`.
    async fn consent(&self, p: &Patient, order: Uuid, decision: &str) {
        let t = token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.sub);
        let r = common::request_json(
            self.addr,
            "PUT",
            &format!("/patient/v1/corporate-services/{order}/result-sharing-consent"),
            &[&format!("Authorization: Bearer {t}")],
            &json!({"consent_text_version_id": TEXT_VERSION, "decision": decision}),
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }

    /// Layanan Pelanggan `cs` mencatat kehadiran (`attended` atau `absent`) lewat endpoint Back Office sungguhan.
    async fn attend(&self, cs: &str, order: Uuid, rows: &[(Member, &str)]) {
        let records: Vec<Value> = rows
            .iter()
            .map(|(m, st)| json!({"participant_ref": m.reference.hyphenated().to_string(), "status": st}))
            .collect();
        let r = self
            .post(
                "admin",
                cs,
                &path_attendance(order),
                &json!({ "records": records }),
            )
            .await;
        assert_eq!(r.status, 200, "kehadiran: {}", r.body);
    }

    async fn summary_rows(&self, order: Uuid) -> Vec<(Uuid, Vec<u8>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT corporate_participant_id, summary_enc, previous_id FROM app.corporate_result_summary \
             WHERE corporate_order_id = $1 ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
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

/// Kesimpulan di daftar HR untuk `m`; `Value::Null` = "Ringkasan tidak tersedia".
fn conclusion_of(list: &Resp, m: Member) -> Value {
    list.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["participant_id"] == json!(m.participant.to_string()))
        .unwrap_or_else(|| panic!("peserta tidak ada: {}", list.body))["conclusion"]
        .clone()
}

// trace: US-1914 AC1, AC2, AC5, AC7, AC8; KEPUTUSAN-1789; ADR-028 butir 3 (persetujuan diperiksa saat baca);
// ADR-013 (isi terenkripsi); ADR-004 (koreksi = baris pengganti); ADR-009 (E-05, E-09, E-12)
#[tokio::test]
async fn hr_sees_conclusions_only_for_participants_with_active_consent() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let ani = w
        .member(&c, b.order, "Ani Ringkasan", Some("EMP-001"))
        .await;
    let bayu = w.member(&c, b.order, "Bayu Ringkasan", None).await;
    let citra = w.member(&c, b.order, "Citra Ringkasan", None).await;
    let dewi = w
        .member(&c, b.order, "=HYPERLINK(\"x\") Dewi", Some("-004"))
        .await;
    let eka = w.member(&c, b.order, "Eka Ringkasan", None).await;
    let ani_p = w.linked(&c, b.order, ani).await;
    let _bayu_p = w.linked(&c, b.order, bayu).await; // tertaut, tidak pernah memberi persetujuan
    let dewi_p = w.linked(&c, b.order, dewi).await;
    w.consent(&ani_p, b.order, "granted").await;
    w.consent(&dewi_p, b.order, "granted").await;
    w.consent(&dewi_p, b.order, "withdrawn").await; // ditarik sebelum HR membuka apa pun
    // KEPUTUSAN-2813: kesimpulan hanya untuk peserta Hadir.
    w.attend(
        &cs,
        b.order,
        &[
            (ani, "attended"),
            (bayu, "attended"),
            (citra, "attended"),
            (dewi, "attended"),
        ],
    )
    .await;

    // Layanan Pelanggan mencatat dari laporan klinik: ada untuk Ani, Bayu, Citra, Dewi; tidak untuk Eka.
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [
                record(ani, "fit_with_notes"), record(bayu, "temporarily_unfit"),
                record(citra, "fit"), record(dewi, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"], json!({"recorded_count": 4}));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-orders/{corporate_order_id}/result-summaries",
    );
    for needle in ["fit", "unfit", "temporarily"] {
        assert!(
            !r.body.contains(needle),
            "Back Office tidak boleh membaca nilai: {}",
            r.body
        );
    }
    // ADR-013: kesimpulan hanya ada terenkripsi (versi 1), bukan teks polos.
    let rows = w.summary_rows(b.order).await;
    assert_eq!(rows.len(), 4);
    for (_, enc, _) in &rows {
        assert_eq!(enc[0], 1);
        assert!(enc.len() >= 29);
        for plain in ["fit", "unfit", "notes", "temporarily"] {
            assert!(
                !enc.windows(plain.len()).any(|x| x == plain.as_bytes()),
                "isi tersimpan tanpa enkripsi"
            );
        }
    }

    // AC1: hanya Ani (persetujuan aktif); AC2: Bayu (tanpa persetujuan), Citra (tanpa undangan), Dewi (ditarik), Eka
    // (belum ada ringkasan) dijawab SAMA.
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/result-summaries",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(conclusion_of(&r, ani), json!("fit_with_notes"));
    for m in [bayu, citra, dewi, eka] {
        assert!(conclusion_of(&r, m).is_null(), "{}", r.body);
    }
    // AC7: tanpa jumlah, persentase, atau statistik; item hanya memuat kolom yang diizinkan.
    let d = &r.json()["data"];
    let mut keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["has_more", "items", "next_cursor"]);
    for i in d["items"].as_array().unwrap() {
        let mut k: Vec<&str> = i.as_object().unwrap().keys().map(String::as_str).collect();
        k.sort_unstable();
        assert_eq!(
            k,
            [
                "conclusion",
                "employee_number",
                "full_name",
                "participant_id",
                "registered"
            ]
        );
        assert_eq!(i["registered"], json!(true));
    }
    let text = r.body.to_lowercase();
    for banned in [
        "email",
        "phone",
        "birth_date",
        "count",
        "total",
        "percent",
        "attendance",
        "pdf",
        "diagnos",
    ] {
        assert!(!text.contains(banned), "daftar memuat {banned}: {}", r.body);
    }
    // Halaman: limit 1 memberi cursor yang membuka halaman berikutnya.
    let r1 = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=1", path_list(b.order)),
        )
        .await;
    assert_eq!(r1.status, 200, "{}", r1.body);
    assert_eq!(r1.json()["data"]["items"].as_array().unwrap().len(), 1);
    let cursor = r1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r2 = w
        .get(
            "korporat",
            &c.hr,
            &format!("{}?limit=1&cursor={cursor}", path_list(b.order)),
        )
        .await;
    assert_eq!(r2.status, 200, "{}", r2.body);

    // Detail: Ani terbuka; yang lain seragam (200, kesimpulan kosong), bentuk dan isi sama selain identitas.
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, ani.participant))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/result-summaries/{corporate_participant_id}",
    );
    assert_eq!(r.json()["data"]["conclusion"], json!("fit_with_notes"));
    assert_eq!(r.json()["data"]["employee_number"], json!("EMP-001"));
    let mut shapes = Vec::new();
    for m in [bayu, citra, dewi, eka] {
        let r = w
            .get("korporat", &c.hr, &path_detail(b.order, m.participant))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        let mut d = r.json()["data"].clone();
        assert!(d["conclusion"].is_null());
        d["participant_id"] = Value::Null;
        d["full_name"] = Value::Null;
        d["employee_number"] = Value::Null;
        shapes.push(d);
    }
    assert!(shapes.windows(2).all(|p| p[0] == p[1]), "{shapes:?}");

    // Koreksi dari laporan klinik: baris pengganti (tanpa UPDATE), HR melihat nilai baru.
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(ani, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = w.summary_rows(b.order).await;
    assert_eq!(rows.len(), 5);
    let ani_rows: Vec<_> = rows.iter().filter(|r| r.0 == ani.participant).collect();
    assert_eq!(ani_rows.len(), 2);
    assert!(
        ani_rows[0].2.is_none() && ani_rows[1].2.is_some(),
        "koreksi menunjuk baris sebelumnya"
    );
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(conclusion_of(&r, ani), json!("fit"));

    // AC5: ekspor CSV mengikuti persetujuan saat unduh; sel rumus dinetralkan; teks seragam untuk yang lain.
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/orders/{corporate_order_id}/result-summary-export",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let file = r.json()["data"].clone();
    assert!(
        file["file_name"]
            .as_str()
            .unwrap()
            .starts_with("ringkasan-")
    );
    assert_eq!(file["content_type"], json!("text/csv; charset=utf-8"));
    let csv = file["content"].as_str().unwrap().to_string();
    assert!(csv.starts_with('\u{FEFF}'));
    assert!(
        csv.contains("\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\""),
        "{csv}"
    );
    assert!(
        csv.contains("\"Ani Ringkasan\",\"EMP-001\",\"Fit\""),
        "{csv}"
    );
    assert!(
        csv.contains("\"'=HYPERLINK(\"\"x\"\") Dewi\",\"'-004\",\"Ringkasan tidak tersedia\""),
        "{csv}"
    );
    assert_eq!(csv.matches("Ringkasan tidak tersedia").count(), 4, "{csv}");
    for banned in ["Tidak fit", "dengan catatan"] {
        assert!(
            !csv.contains(banned),
            "ekspor membocorkan ringkasan tanpa persetujuan: {csv}"
        );
    }

    // AC8: persetujuan ditarik; URL yang sama (daftar, detail, ekspor) tidak lagi membuka apa pun.
    w.consent(&ani_p, b.order, "withdrawn").await;
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(conclusion_of(&r, ani).is_null());
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, ani.participant))
        .await;
    assert!(r.json()["data"]["conclusion"].is_null());
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    let content = r.json()["data"]["content"].as_str().unwrap().to_string();
    assert_eq!(content.matches("Ringkasan tidak tersedia").count(), 5);
    assert!(!content.contains("\"Fit\""), "{content}");
    // Diberikan lagi: berlaku ke depan; bukti per keputusan, jadi ringkasan yang ada terbuka kembali.
    w.consent(&ani_p, b.order, "granted").await;
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(conclusion_of(&r, ani), json!("fit"));

    // Audit: E-09 tanpa nilai kesimpulan, E-05 hanya bersubjek peserta yang dibuka (detail yang ditolak = gagal),
    // E-12 bersubjek semua baris berkas; semuanya bertenant dan tanpa nama.
    let client = c.client.to_string();
    let recorded = w
        .events_of(b.order, "corporate_result_summary_recorded")
        .await;
    assert_eq!(recorded.len(), 2, "{recorded:?}");
    audit_support::assert_corporate_events_clean(
        &recorded,
        &["e_09"],
        Some(&client),
        &[
            &c.legal_name,
            "Ani Ringkasan",
            "fit_with_notes",
            "temporarily_unfit",
        ],
    );
    let viewed = w
        .events_of(b.order, "corporate_result_summary_viewed")
        .await;
    let opened: Vec<&Value> = viewed
        .iter()
        .filter(|e| e["outcome"] == json!("success"))
        .collect();
    assert!(!opened.is_empty());
    for e in &opened {
        assert_eq!(subjects(e), vec![ani.participant.to_string()], "{e}");
    }
    let denied: Vec<&Value> = viewed
        .iter()
        .filter(|e| e["outcome"] == json!("failure"))
        .collect();
    assert!(
        !denied.is_empty(),
        "detail yang ditolak harus tercatat gagal: {viewed:?}"
    );
    for e in &denied {
        assert_eq!(e["event_code"], json!("e_05"));
        assert_eq!(
            e["outcome_reason_code"],
            json!("no_active_consent_or_summary")
        );
    }
    audit_support::assert_corporate_events_clean(
        &viewed,
        &["e_05"],
        Some(&client),
        &["Ani Ringkasan", "fit"],
    );
    let exported = w
        .events_of(b.order, "corporate_result_summary_exported")
        .await;
    assert_eq!(exported.len(), 2, "{exported:?}");
    audit_support::assert_corporate_events_clean(
        &exported,
        &["e_12"],
        Some(&client),
        &["Ani Ringkasan"],
    );
    assert_eq!(subjects(&exported[0]).len(), 5);
}

// trace: TD-1523 (DEK ekspor dibaca sekaligus; isi berkas, daftar, dan E-12 sama dengan sebelumnya); US-1914 AC5;
// ADR-013 (satu DEK per baris ringkasan); ADR-028 butir 1 (ekspor perusahaan lain tidak tercampur)
#[tokio::test]
async fn export_with_many_keys_is_unchanged_and_stays_within_the_tenant() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let ani = w.member(&c, b.order, "Ani Batch", Some("EMP-101")).await;
    let bayu = w.member(&c, b.order, "Bayu Batch", None).await;
    let citra = w.member(&c, b.order, "Citra Batch", Some("EMP-103")).await;
    let dodi = w.member(&c, b.order, "Dodi Batch", None).await;
    for m in [ani, bayu, citra] {
        let p = w.linked(&c, b.order, m).await;
        w.consent(&p, b.order, "granted").await;
    }
    let _dodi_p = w.linked(&c, b.order, dodi).await; // tanpa persetujuan
    w.attend(
        &cs,
        b.order,
        &[
            (ani, "attended"),
            (bayu, "attended"),
            (citra, "attended"),
            (dodi, "attended"),
        ],
    )
    .await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [
                record(ani, "fit"), record(bayu, "fit_with_notes"),
                record(citra, "temporarily_unfit"), record(dodi, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Perusahaan lain dengan ringkasan terbuka sendiri pada saat yang sama.
    let (oc, ob, ocs) = w.scheduled_order().await;
    let eka = w.member(&oc, ob.order, "Eka Lain", Some("EMP-901")).await;
    let eka_p = w.linked(&oc, ob.order, eka).await;
    w.consent(&eka_p, ob.order, "granted").await;
    w.attend(&ocs, ob.order, &[(eka, "attended")]).await;
    let r = w
        .post(
            "admin",
            &ocs,
            &path_record(ob.order),
            &json!({"records": [record(eka, "temporarily_unfit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // ADR-013: setiap baris ringkasan punya DEK sendiri (fixture multi-DEK).
    let keys: Vec<(Uuid,)> = sqlx::query_as(
        "SELECT data_key_id FROM app.corporate_result_summary WHERE corporate_order_id = $1",
    )
    .bind(b.order)
    .fetch_all(&w.app)
    .await
    .unwrap();
    let distinct: std::collections::HashSet<Uuid> = keys.iter().map(|k| k.0).collect();
    assert_eq!((keys.len(), distinct.len()), (4, 4));

    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["content"].as_str().unwrap(),
        "\u{FEFF}\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"\r\n\
         \"Ani Batch\",\"EMP-101\",\"Fit\"\r\n\
         \"Bayu Batch\",\"\",\"Fit dengan catatan\"\r\n\
         \"Citra Batch\",\"EMP-103\",\"Tidak fit sementara\"\r\n\
         \"Dodi Batch\",\"\",\"Ringkasan tidak tersedia\"\r\n",
        "{}",
        r.body
    );
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(conclusion_of(&r, ani), json!("fit"));
    assert_eq!(conclusion_of(&r, bayu), json!("fit_with_notes"));
    assert_eq!(conclusion_of(&r, citra), json!("temporarily_unfit"));
    assert!(conclusion_of(&r, dodi).is_null());

    let r = w.get("korporat", &oc.hr, &path_export(ob.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["content"].as_str().unwrap(),
        "\u{FEFF}\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"\r\n\
         \"Eka Lain\",\"EMP-901\",\"Tidak fit sementara\"\r\n",
        "{}",
        r.body
    );

    // E-12: satu kejadian per ekspor, bertenant, bersubjek semua baris berkas (tidak berubah).
    let exported = w
        .events_of(b.order, "corporate_result_summary_exported")
        .await;
    assert_eq!(exported.len(), 1, "{exported:?}");
    audit_support::assert_corporate_events_clean(
        &exported,
        &["e_12"],
        Some(&c.client.to_string()),
        &["Ani Batch", "fit"],
    );
    let mut got = subjects(&exported[0]);
    got.sort_unstable();
    let mut want: Vec<String> = [ani, bayu, citra, dodi]
        .iter()
        .map(|m| m.participant.to_string())
        .collect();
    want.sort_unstable();
    assert_eq!(got, want);
}

// trace: US-1914 AC2 (tanpa persetujuan: sama untuk daftar, detail, ekspor), AC3 (tanpa hasil lengkap), AC4 (admin tidak
// membaca), AC7 (tanpa agregat); ADR-028 butir 1 (tenant); KEPUTUSAN-1789; ADR-011 (realm)
#[tokio::test]
async fn summaries_are_closed_to_other_tenants_admins_and_full_results() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let ani = w.member(&c, b.order, "Ani Tertutup", None).await;
    let ani_p = w.linked(&c, b.order, ani).await;
    w.consent(&ani_p, b.order, "granted").await;
    w.attend(&cs, b.order, &[(ani, "attended")]).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(ani, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let other = w.company().await;

    // Perusahaan lain: 404 3001 sama dengan pesanan tidak ada, tanpa audit pembukaan.
    for path in [
        path_list(b.order),
        path_export(b.order),
        path_detail(b.order, ani.participant),
    ] {
        let r = w.get("korporat", &other.hr, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path} {}",
            r.body
        );
        assert!(!r.body.contains("fit"), "{}", r.body);
    }
    // Peserta pesanan lain / ID rusak / ID tidak ada di pesanan sendiri: 404.
    let (oc, ob, _) = w.scheduled_order().await;
    let foreign = w.member(&oc, ob.order, "Fajar Tertutup", None).await;
    for path in [
        path_detail(b.order, foreign.participant),
        path_detail(b.order, new_id()),
        format!("{}x", path_list(b.order)),
        format!("{}/bukan-uuid", path_list(b.order)),
    ] {
        let r = w.get("korporat", &c.hr, &path).await;
        assert_eq!(r.status, 404, "{path} {}", r.body);
    }
    assert!(
        w.events_of(b.order, "corporate_result_summary_viewed")
            .await
            .is_empty()
    );
    assert!(
        w.events_of(b.order, "corporate_result_summary_exported")
            .await
            .is_empty()
    );

    // AC4: admin sub-peran apa pun tidak membaca; tidak ada rute baca di Back Office; token admin di rute HR 401.
    for roles in [
        &["customer_service"][..],
        &["finance"],
        &["verifier"],
        &["super_admin"],
    ] {
        let (_, sub) = w.admin(roles).await;
        for path in [
            path_list(b.order),
            path_export(b.order),
            path_detail(b.order, ani.participant),
        ] {
            let r = w.get("admin", &sub, &path).await;
            assert_eq!(r.status, 401, "{roles:?} {path} {}", r.body);
            assert!(!r.body.contains("fit"));
        }
        let r = w.get("admin", &sub, &path_record(b.order)).await;
        assert!(
            matches!(r.status, 404 | 405),
            "tidak boleh ada rute baca Back Office: {} {}",
            r.status,
            r.body
        );
        assert!(!r.body.contains("fit"));
    }
    // Hanya Layanan Pelanggan yang menulis: sub-peran lain 403, realm HR 401, tanpa token 401.
    for roles in [&["finance"][..], &["verifier"], &["super_admin"]] {
        let (_, sub) = w.admin(roles).await;
        let r = w
            .post(
                "admin",
                &sub,
                &path_record(b.order),
                &json!({"records": [record(ani, "fit")]}),
            )
            .await;
        assert_eq!(r.status, 403, "{roles:?} {}", r.body);
    }
    let r = w
        .post(
            "korporat",
            &c.hr,
            &path_record(b.order),
            &json!({"records": [record(ani, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = common::request_json(
        w.addr,
        "POST",
        &path_record(b.order),
        &[],
        &json!({"records": [record(ani, "fit")]}),
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(
        w.summary_rows(b.order).await.len(),
        1,
        "penolakan tanpa efek"
    );

    // AC3: tidak ada hasil lengkap untuk HR, juga dengan persetujuan aktif.
    for suffix in [
        "results",
        "result",
        "result-summaries/full",
        "result-documents",
    ] {
        let r = w
            .get(
                "korporat",
                &c.hr,
                &format!("/v1/corporate/orders/{}/{suffix}", b.order),
            )
            .await;
        assert!(
            matches!(r.status, 404 | 422),
            "{suffix} {} {}",
            r.status,
            r.body
        );
        assert!(!r.body.contains("fit"));
    }

    // Tanpa token di rute HR: 401.
    for path in [path_list(b.order), path_export(b.order)] {
        let r = common::request(w.addr, "GET", &path, &[]).await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
}

// trace: US-1914 AC1 (pesanan Terjadwal/Selesai), KEPUTUSAN-1789 (sejak hari pelaksanaan), ADR-014 butir 4 (validasi
// seluruh permintaan), ADR-004 (penolakan tanpa efek)
#[tokio::test]
async fn recording_rejects_unscheduled_early_and_malformed_requests_without_effect() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let ani = w.member(&c, b.order, "Ani Validasi", None).await;
    let bad = |records: Value| json!({ "records": records });

    // Isian rusak: kesimpulan di luar tiga kode, berulang, bukan peserta pesanan ini, rujukan rusak, kosong, kelebihan,
    // field tidak dikenal (termasuk upaya menitipkan diagnosis).
    let (oc, ob, _) = w.scheduled_order().await;
    let foreign = w.member(&oc, ob.order, "Fajar Validasi", None).await;
    let many: Vec<Value> = (0..51).map(|_| record(ani, "fit")).collect();
    for (label, body) in [
        (
            "kesimpulan tidak dikenal",
            bad(json!([record(ani, "healthy")])),
        ),
        ("diagnosis", bad(json!([record(ani, "diabetes")]))),
        (
            "berulang",
            bad(json!([record(ani, "fit"), record(ani, "fit_with_notes")])),
        ),
        ("peserta pesanan lain", bad(json!([record(foreign, "fit")]))),
        (
            "rujukan rusak",
            bad(json!([{"participant_ref": "bukan-uuid", "conclusion": "fit"}])),
        ),
        ("kosong", bad(json!([]))),
        ("kelebihan", bad(Value::Array(many))),
        (
            "field asing",
            bad(
                json!([{"participant_ref": ani.reference.to_string(), "conclusion": "fit", "diagnosis": "x"}]),
            ),
        ),
        (
            "tanpa kesimpulan",
            bad(json!([{"participant_ref": ani.reference.to_string()}])),
        ),
    ] {
        let r = w.post("admin", &cs, &path_record(b.order), &body).await;
        assert_eq!(
            (r.status, rc(&r)),
            (422, "1001".into()),
            "{label}: {}",
            r.body
        );
    }
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(new_id()),
            &bad(json!([record(ani, "fit")])),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(w.summary_rows(b.order).await.is_empty());
    assert!(w.summary_rows(ob.order).await.is_empty());
    assert!(
        w.events_of(b.order, "corporate_result_summary_recorded")
            .await
            .is_empty()
    );

    // Pesanan belum dibayar: 409 3292 untuk HR dan Back Office.
    let unpaid = w.invoice(&c).await;
    let u1 = w.member(&c, unpaid.order, "Gita Validasi", None).await;
    for path in [
        path_list(unpaid.order),
        path_export(unpaid.order),
        path_detail(unpaid.order, u1.participant),
    ] {
        let r = w.get("korporat", &c.hr, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (409, "3292".into()),
            "{path} {}",
            r.body
        );
    }
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(unpaid.order),
            &bad(json!([record(u1, "fit")])),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3292".into()), "{}", r.body);

    // Terjadwal minggu depan: HR dapat membuka (kosong), pencatatan 409 3293 sampai hari pelaksanaan.
    let later = w.invoice(&c).await;
    w.pay(&c, &later).await;
    let (cs_id, _) = w.admin(&["customer_service"]).await;
    w.schedule_at(&c, &later, cs_id, "7 days").await;
    let l1 = w.member(&c, later.order, "Hana Validasi", None).await;
    let r = w.get("korporat", &c.hr, &path_list(later.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(conclusion_of(&r, l1).is_null());
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(later.order),
            &bad(json!([record(l1, "fit")])),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3293".into()), "{}", r.body);
    assert!(w.summary_rows(later.order).await.is_empty());
    assert!(w.summary_rows(unpaid.order).await.is_empty());
}

// trace: US-1914 AC2, AC8; TD-1901, TD-1908; KEPUTUSAN-2922, KEPUTUSAN-3106; ADR-028 butir 3. Peserta yang sudah dihapus
// atau dianonimkan (penanda pada baris snapshot pesanan): daftar, detail, dan ekspor tetap memuat barisnya (bukan 404)
// tetapi TANPA nama dan nomor induk (`registered: false`, CSV "Peserta tidak lagi terdaftar"); kesimpulan tidak pernah
// dibuka walau persetujuan terakhirnya `granted`; percobaan detail tercatat E-05 gagal. HR perusahaan lain tetap 404.
#[tokio::test]
async fn deleted_or_anonymized_participants_show_no_name_and_never_disclose() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let hapus = w
        .member(&c, b.order, "Hapus Ringkasan", Some("EMP-H1"))
        .await;
    let anonim = w
        .member(&c, b.order, "Anonim Ringkasan", Some("EMP-A1"))
        .await;
    let aktif = w
        .member(&c, b.order, "Aktif Ringkasan", Some("EMP-K1"))
        .await;
    let hapus_p = w.linked(&c, b.order, hapus).await;
    let anonim_p = w.linked(&c, b.order, anonim).await;
    let aktif_p = w.linked(&c, b.order, aktif).await;
    for p in [&hapus_p, &anonim_p, &aktif_p] {
        w.consent(p, b.order, "granted").await;
    }
    w.attend(
        &cs,
        b.order,
        &[
            (hapus, "attended"),
            (anonim, "attended"),
            (aktif, "attended"),
        ],
    )
    .await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(hapus, "fit"), record(anonim, "fit"), record(aktif, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, aktif.participant))
        .await;
    assert_eq!(r.json()["data"]["conclusion"], json!("fit"), "{}", r.body);

    // Peserta dihapus dan dianonimkan pada snapshot pesanan (penanda yang diisi pekerja privasi, TD-1840). Nama snapshot
    // sengaja dibiarkan apa adanya: server sendiri yang wajib tidak mengirimnya.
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

    let list = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(list.status, 200, "{}", list.body);
    let item_of = |r: &Resp, m: Member| -> Value {
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["participant_id"] == json!(m.participant.to_string()))
            .unwrap_or_else(|| panic!("peserta tidak ada: {}", r.body))
            .clone()
    };
    let secrets = ["Hapus Ringkasan", "EMP-H1", "Anonim Ringkasan", "EMP-A1"];
    for needle in secrets {
        assert!(
            !list.body.contains(needle),
            "daftar memuat {needle}: {}",
            list.body
        );
    }
    for m in [hapus, anonim] {
        let item = item_of(&list, m);
        assert_eq!(
            (
                &item["registered"],
                &item["full_name"],
                &item["employee_number"],
                &item["conclusion"]
            ),
            (&json!(false), &Value::Null, &Value::Null, &Value::Null),
            "{item}"
        );
        let detail = w
            .get("korporat", &c.hr, &path_detail(b.order, m.participant))
            .await;
        assert_eq!(detail.status, 200, "{}", detail.body);
        assert_eq!(
            detail.json()["data"],
            item,
            "detail harus sama dengan daftar"
        );
        for needle in secrets {
            assert!(
                !detail.body.contains(needle),
                "detail memuat {needle}: {}",
                detail.body
            );
        }
        assert!(!detail.body.contains("\"fit\""), "{}", detail.body);
    }
    let kept = item_of(&list, aktif);
    assert_eq!(
        (
            &kept["registered"],
            &kept["full_name"],
            &kept["employee_number"]
        ),
        (&json!(true), &json!("Aktif Ringkasan"), &json!("EMP-K1"))
    );
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, aktif.participant))
        .await;
    assert_eq!(r.json()["data"]["conclusion"], json!("fit"));
    assert_eq!(r.json()["data"]["registered"], json!(true));
    // Ekspor: dua baris itu "Peserta tidak lagi terdaftar" tanpa nomor induk dan "Ringkasan tidak tersedia".
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    assert_eq!(
        csv.matches("\"Peserta tidak lagi terdaftar\",\"\",\"Ringkasan tidak tersedia\"")
            .count(),
        2,
        "{csv}"
    );
    assert!(
        csv.contains("\"Aktif Ringkasan\",\"EMP-K1\",\"Fit\""),
        "{csv}"
    );
    for needle in secrets {
        assert!(!csv.contains(needle), "ekspor memuat {needle}: {csv}");
    }
    // Audit: percobaan detail yang ditolak tercatat gagal bersubjek peserta itu.
    let viewed = w
        .events_of(b.order, "corporate_result_summary_viewed")
        .await;
    let denied: Vec<Vec<String>> = viewed
        .iter()
        .filter(|e| e["outcome"] == json!("failure"))
        .map(subjects)
        .collect();
    assert_eq!(denied.len(), 2, "{viewed:?}");
    assert!(denied.contains(&vec![hapus.participant.to_string()]));
    assert!(denied.contains(&vec![anonim.participant.to_string()]));
    // Lintas tenant: HR perusahaan lain tetap 404 untuk ketiga kanal, termasuk detail peserta yang tidak lagi terdaftar.
    let other = w.company().await;
    for path in [
        path_list(b.order),
        path_export(b.order),
        path_detail(b.order, hapus.participant),
    ] {
        let r = w.get("korporat", &other.hr, &path).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path} {}",
            r.body
        );
    }
}

// trace: KEPUTUSAN-2813 (kesimpulan hanya untuk peserta Hadir), TD-1522; ADR-014 butir 4 (satu catatan salah menolak
// seluruh permintaan); ADR-004 (penolakan tanpa efek: tanpa baris atau E-09)
#[tokio::test]
async fn recording_accepts_only_participants_currently_attended() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let hadir = w.member(&c, b.order, "Hadir Kehadiran", None).await;
    let absen = w.member(&c, b.order, "Absen Kehadiran", None).await;
    let belum = w.member(&c, b.order, "Belum Kehadiran", None).await;
    let koreksi = w.member(&c, b.order, "Koreksi Kehadiran", None).await;
    w.attend(
        &cs,
        b.order,
        &[
            (hadir, "attended"),
            (absen, "absent"),
            (koreksi, "attended"),
        ],
    )
    .await;
    // Hadir lalu dikoreksi menjadi Tidak hadir: yang berlaku baris terakhir.
    w.attend(&cs, b.order, &[(koreksi, "absent")]).await;

    // Campuran: Hadir di posisi 0, lainnya ditolak per catatan; seluruh permintaan ditolak.
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [
                record(hadir, "fit"), record(absen, "fit"),
                record(belum, "fit_with_notes"), record(koreksi, "temporarily_unfit")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    let errors = r.json()["metadata"]["errors"].clone();
    let mut fields: Vec<(String, String)> = errors
        .as_array()
        .unwrap_or_else(|| panic!("tanpa galat per catatan: {}", r.body))
        .iter()
        .map(|e| {
            (
                e["field"].as_str().unwrap_or_default().to_string(),
                e["code"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            (
                "records[1].participant_ref".to_string(),
                "not_attended".to_string()
            ),
            (
                "records[2].participant_ref".to_string(),
                "not_attended".to_string()
            ),
            (
                "records[3].participant_ref".to_string(),
                "not_attended".to_string()
            ),
        ],
        "{}",
        r.body
    );
    // Tanpa efek: tanpa baris ringkasan atau E-09; respons tanpa nama peserta atau nilai.
    for needle in ["Absen", "Belum", "Koreksi", "fit"] {
        assert!(!r.body.contains(needle), "{needle}: {}", r.body);
    }
    assert!(w.summary_rows(b.order).await.is_empty());
    assert!(
        w.events_of(b.order, "corporate_result_summary_recorded")
            .await
            .is_empty()
    );
    // Satu peserta saja yang belum dicatat juga ditolak.
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(belum, "fit")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["code"],
        json!("not_attended")
    );

    // Hanya Hadir: diterima. Koreksi kehadiran kembali menjadi Hadir membuka pencatatan lagi.
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(hadir, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    w.attend(&cs, b.order, &[(koreksi, "attended")]).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(koreksi, "fit_with_notes")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = w.summary_rows(b.order).await;
    let mut who: Vec<Uuid> = rows.iter().map(|r| r.0).collect();
    who.sort_unstable();
    let mut want = vec![hadir.participant, koreksi.participant];
    want.sort_unstable();
    assert_eq!(who, want);
    assert_eq!(
        w.events_of(b.order, "corporate_result_summary_recorded")
            .await
            .len(),
        2
    );
}

// trace: TD-2760, KEPUTUSAN-1791, KEPUTUSAN-1789, US-1914 AC6. Hari layanan pencatatan ringkasan mengikuti jadwal
// berlaku (revisi terakhir perubahan jadwal) di aplikasi dan di penjaga database (migrasi `20261228500000`), ke dua
// arah: jadwal dimajukan membuka pencatatan sebelum tanggal jadwal awal, jadwal dimundurkan menutupnya walau tanggal
// jadwal awal sudah lewat (aplikasi `409 3293`, sisipan langsung role runtime ditolak `ck_co_result_summary_service_day`)
// untuk peserta tanpa kehadiran atau Tidak hadir, sedangkan peserta yang sudah tercatat Hadir langsung diproses
// (KEPUTUSAN-4032).
#[tokio::test]
async fn recording_follows_the_latest_schedule_revision_in_both_directions() {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;

    // Dimajukan: jadwal awal minggu depan, revisi 1 dua minggu lagi, revisi 2 kemarin.
    let earlier = w.invoice(&c).await;
    w.pay(&c, &earlier).await;
    w.schedule_at(&c, &earlier, cs_id, "7 days").await;
    let e1 = w.member(&c, earlier.order, "Indah Jadwal", None).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(earlier.order),
            &json!({"records": [record(e1, "fit")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3293".into()), "{}", r.body);
    w.move_schedule(&c, &earlier, cs_id, 14).await;
    w.move_schedule(&c, &earlier, cs_id, -1).await;
    w.attend(&cs, earlier.order, &[(e1, "attended")]).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(earlier.order),
            &json!({"records": [record(e1, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.summary_rows(earlier.order).await.len(), 1);

    // Dimundurkan: jadwal awal kemarin (kehadiran sebagian sudah dicatat), revisi 1 minggu depan. Keputusan owner
    // 2027-01-01: peserta yang sudah tercatat Hadir langsung diproses; peserta Tidak hadir dan tanpa kehadiran menunggu
    // hari jadwal baru (`409 3293`, juga bila dicampur dengan peserta Hadir), tanpa efek.
    let later = w.invoice(&c).await;
    w.pay(&c, &later).await;
    w.schedule_at(&c, &later, cs_id, "-1 day").await;
    let l1 = w.member(&c, later.order, "Kartika Jadwal", None).await;
    let l2 = w.member(&c, later.order, "Lukas Jadwal", None).await;
    let l3 = w.member(&c, later.order, "Mira Jadwal", None).await;
    w.attend(&cs, later.order, &[(l1, "attended"), (l2, "absent")])
        .await;
    w.move_schedule(&c, &later, cs_id, 7).await;
    for records in [
        json!([record(l3, "fit")]),
        json!([record(l2, "fit")]),
        json!([record(l1, "fit"), record(l3, "temporarily_unfit")]),
    ] {
        let r = w
            .post(
                "admin",
                &cs,
                &path_record(later.order),
                &json!({ "records": records }),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (409, "3293".into()), "{}", r.body);
    }
    assert!(w.summary_rows(later.order).await.is_empty());
    // Lapis kedua: sisipan langsung role runtime melewati aplikasi. Peserta tanpa kehadiran ditolak penjaga database;
    // peserta Hadir lolos penjaga (penjaga BEFORE INSERT berjalan sebelum FK DEK diperiksa: DEK yang tidak ada lalu
    // ditolak FK, bukti penjaga tidak menolak).
    for (m, constraint) in [
        (l3, "ck_co_result_summary_service_day"),
        (l2, "ck_co_result_summary_service_day"),
        (l1, "fk_co_result_summary_data_key_id_id"),
    ] {
        let err = sqlx::query(
            "INSERT INTO app.corporate_result_summary \
                 (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, \
                  recorded_by, correlation_id) \
             VALUES ($1, $2, $3, $4, decode(repeat('01', 40), 'hex'), $5, $6, $7)",
        )
        .bind(new_id())
        .bind(later.order)
        .bind(m.participant)
        .bind(c.client)
        .bind(new_id())
        .bind(cs_id)
        .bind(new_id())
        .execute(&w.app)
        .await
        .unwrap_err();
        let db = err.as_database_error().expect("galat database");
        assert_eq!(db.constraint(), Some(constraint), "{err}");
    }
    assert!(w.summary_rows(later.order).await.is_empty());
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(later.order),
            &json!({"records": [record(l1, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = w.summary_rows(later.order).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, l1.participant);
    // Koreksi ringkasan peserta Hadir juga sebelum hari baru (baris pengganti).
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(later.order),
            &json!({"records": [record(l1, "fit_with_notes")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.summary_rows(later.order).await.len(), 2);
}

// trace: TD-2816, TD-2817 (fungsi bersama app.fn_co_effective_schedule), US-1914, KEPUTUSAN-1789, KEPUTUSAN-1791
/// Pesanan Terjadwal tanpa jadwal awal dan tanpa revisi: HR tetap dapat membuka daftar (pesanan Terjadwal, kosong),
/// pencatatan Back Office `409 3293` (gerbang hari layanan diperiksa sebelum kehadiran), dan penjaga database menolak
/// sisipan langsung dengan `ck_co_result_summary_service_day`. Tanpa baris ringkasan.
#[tokio::test]
async fn a_scheduled_order_without_any_schedule_rejects_summaries_at_the_gate_and_the_guard() {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;
    let b = w.invoice(&c).await;
    w.pay(&c, &b).await;
    w.schedule_without_date(&b, cs_id).await;
    let m = w.member(&c, b.order, "Maya Tanpa Jadwal", None).await;

    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(conclusion_of(&r, m).is_null());
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(m, "fit")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3293".into()), "{}", r.body);

    // Penjaga BEFORE INSERT berjalan sebelum FK DEK diperiksa, jadi DEK tidak perlu ada.
    let err = sqlx::query(
        "INSERT INTO app.corporate_result_summary \
             (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, \
              recorded_by, correlation_id) \
         VALUES ($1, $2, $3, $4, decode(repeat('01', 40), 'hex'), $5, $6, $7)",
    )
    .bind(new_id())
    .bind(b.order)
    .bind(m.participant)
    .bind(c.client)
    .bind(new_id())
    .bind(cs_id)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap_err();
    let db = err.as_database_error().expect("galat database");
    assert_eq!(db.code().as_deref(), Some("23514"), "{err}");
    assert_eq!(
        db.constraint(),
        Some("ck_co_result_summary_service_day"),
        "{err}"
    );
    assert!(w.summary_rows(b.order).await.is_empty());
}

// trace: US-1914, KEPUTUSAN-1789, KEPUTUSAN-1791 (pola TD-2781), KEPUTUSAN-2813, KEPUTUSAN-4032
// (peserta yang sudah tercatat Hadir langsung diproses sebelum hari jadwal yang diundur)
/// Jadwal dimundurkan dan di-commit SAAT pencatat ringkasan menunggu kunci proyeksi pesanan. Gerbang aplikasi
/// (`att::lock_order_gate`) membaca jadwal dengan snapshot sebelum menunggu, jadi masih melihat jadwal lama (hari
/// layanan sudah tiba); penjaga database `fn_co_result_summary_guard` berjalan di pernyataan INSERT dengan snapshot baru.
/// Kedua lapis memakai syarat yang sama, jadi hasilnya konsisten: peserta tanpa kehadiran Hadir ditolak penjaga
/// (`ck_co_result_summary_service_day`), sedangkan ringkasan peserta yang sudah tercatat Hadir diterima (Back Office
/// `200`). Urutan dibuat pasti dengan transaksi eksplisit: pengubah jadwal memegang kunci, test menunggu sampai pencatat
/// terbukti menunggu (`pg_blocking_pids`), baru pengubah di-commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_schedule_postponed_while_the_recorder_waits_for_the_lock_stays_consistent_with_the_database_guard()
 {
    let w = world().await;
    let c = w.company().await;
    let (cs_id, cs) = w.admin(&["customer_service"]).await;
    let b = w.invoice(&c).await;
    w.pay(&c, &b).await;
    w.schedule_at(&c, &b, cs_id, "-1 day").await;
    let m = w.member(&c, b.order, "Lestari Ringkas", None).await;
    let n = w.member(&c, b.order, "Nadia Ringkas", None).await;
    w.attend(&cs, b.order, &[(m, "attended")]).await;

    // 1. Mekanisme di tingkat SQL: gerbang dengan kunci (bentuk sama dengan `attendance.rs::lock_order_gate`) yang
    //    menunggu pengubah jadwal mengembalikan jadwal lama, lalu penjaga database menilai jadwal baru: peserta tanpa
    //    kehadiran ditolak; peserta Hadir lolos penjaga (penjaga BEFORE INSERT berjalan sebelum FK DEK diperiksa, jadi
    //    DEK yang tidak ada ditolak FK sesudahnya).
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
    for (who, constraint) in [
        (n, "ck_co_result_summary_service_day"),
        (m, "fk_co_result_summary_data_key_id_id"),
    ] {
        sqlx::query("SAVEPOINT sisip")
            .execute(&mut *recorder)
            .await
            .unwrap();
        let err = sqlx::query(
            "INSERT INTO app.corporate_result_summary \
                 (id, corporate_order_id, corporate_participant_id, corporate_client_id, summary_enc, data_key_id, \
                  recorded_by, correlation_id) \
             VALUES ($1, $2, $3, $4, decode(repeat('01', 40), 'hex'), $5, $6, $7)",
        )
        .bind(new_id())
        .bind(b.order)
        .bind(who.participant)
        .bind(c.client)
        .bind(new_id())
        .bind(cs_id)
        .bind(new_id())
        .execute(&mut *recorder)
        .await
        .unwrap_err();
        let db = err.as_database_error().expect("galat database");
        assert_eq!(db.constraint(), Some(constraint), "{err}");
        sqlx::query("ROLLBACK TO SAVEPOINT sisip")
            .execute(&mut *recorder)
            .await
            .unwrap();
    }
    recorder.rollback().await.unwrap();

    // 2. Back Office: Layanan Pelanggan mencatat ringkasan peserta Hadir selagi jadwal dimundurkan: diterima.
    w.move_schedule(&c, &b, cs_id, -1).await;
    let (hold, holder) =
        common::pending_corporate_reschedule(&w.app, b.order, c.client, cs_id, 7).await;
    let body = json!({"records": [record(m, "fit")]});
    let path = path_record(b.order);
    let request = w.post("admin", &cs, &path, &body);
    let release = async {
        common::wait_until_blocked(&w.owner, holder).await;
        hold.commit().await.unwrap();
    };
    let (r, ()) = tokio::join!(request, release);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.summary_rows(b.order).await.len(), 1);

    // 3. Kehadiran peserta itu dikoreksi menjadi Tidak hadir selagi jadwal masih diundur (diterima: baris berlaku Hadir),
    //    lalu ringkasannya menunggu hari jadwal baru (`409 3293`, bukan `422`: hari layanan belum tiba).
    w.attend(&cs, b.order, &[(m, "absent")]).await;
    let r = w.post("admin", &cs, &path, &body).await;
    assert_eq!((r.status, rc(&r)), (409, "3293".into()), "{}", r.body);
    assert_eq!(w.summary_rows(b.order).await.len(), 1);
}

// trace: TD-2122, KEPUTUSAN-3106, US-1914 AC1, AC2. Daftar ringkasan dan ekspornya: peserta terdaftar urut nama, lalu
// peserta yang tidak lagi terdaftar urut ID peserta (bukan nama); cursor `limit=1` melintasi batas tanpa baris hilang
// atau berulang.
#[tokio::test]
async fn removed_participants_sort_after_registered_ones_in_result_summaries() {
    let w = world().await;
    let (c, b, _cs) = w.scheduled_order().await;
    // ID UUIDv7 naik menurut waktu pembuatan (jeda 2 md): "Zaki" (dianonimkan) ber-ID lebih kecil daripada "Aaron"
    // (dihapus) walau namanya di belakang.
    let mut made = Vec::new();
    for (name, emp) in [
        ("Zaki Ringkas", "EMP-R4"),
        ("Dewi Ringkas", "EMP-R3"),
        ("Budi Ringkas", "EMP-R2"),
        ("Aaron Ringkas", "EMP-R1"),
    ] {
        made.push(w.member(&c, b.order, name, Some(emp)).await);
        tokio::time::sleep(std::time::Duration::from_millis(2)).await;
    }
    let (zaki, dewi, budi, aaron) = (made[0], made[1], made[2], made[3]);
    assert!(zaki.participant < aaron.participant);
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
    let expected = vec![id(budi), id(dewi), id(zaki), id(aaron)];

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let url = match &cursor {
            None => format!("{}?limit=1", path_list(b.order)),
            Some(k) => format!("{}?limit=1&cursor={k}", path_list(b.order)),
        };
        let r = w.get("korporat", &c.hr, &url).await;
        assert_eq!(r.status, 200, "{url} {}", r.body);
        let d = r.json()["data"].clone();
        let items = d["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{url} {}", r.body);
        seen.push(items[0]["participant_id"].as_str().unwrap().to_string());
        if d["has_more"] == json!(false) {
            assert_eq!(d["next_cursor"], Value::Null);
            break;
        }
        cursor = Some(d["next_cursor"].as_str().unwrap().to_string());
    }
    assert_eq!(seen, expected);

    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    let lines: Vec<&str> = csv
        .trim_start_matches('\u{FEFF}')
        .split("\r\n")
        .filter(|l| !l.is_empty())
        .skip(1)
        .collect();
    assert_eq!(lines.len(), 4, "{csv}");
    assert!(lines[0].starts_with("\"Budi Ringkas\","), "{csv}");
    assert!(lines[1].starts_with("\"Dewi Ringkas\","), "{csv}");
    for l in &lines[2..] {
        assert!(
            l.starts_with("\"Peserta tidak lagi terdaftar\",\"\","),
            "{csv}"
        );
    }
}

// trace: TD-2481; ADR-013 butir 5 (pemusnahan DEK hanya oleh `rs_privacy_worker`, satu arah KEPUTUSAN-66); US-1914 AC2,
// AC5. DEK satu ringkasan dimusnahkan lewat role pekerja privasi sungguhan (login `rs_privacy_worker_login`), lalu
// ekspor, daftar, dan detail HR menyatakan "Ringkasan tidak tersedia" untuk peserta itu walau DEK-nya sempat di cache
// keyring. Negatif: role runtime `rs_api` tidak dapat memusnahkan DEK; DEK yang sudah dimusnahkan tidak dapat dipulihkan.
#[tokio::test]
async fn export_shows_a_summary_as_unavailable_after_its_key_is_destroyed_by_the_privacy_worker() {
    let w = world().await;
    let privacy = pool("RS_TEST_DB_PRIVACY_WORKER_URL").await;
    let (c, b, cs) = w.scheduled_order().await;
    let ani = w.member(&c, b.order, "Ani Musnah", Some("EMP-201")).await;
    let bayu = w.member(&c, b.order, "Bayu Musnah", Some("EMP-202")).await;
    for m in [ani, bayu] {
        let p = w.linked(&c, b.order, m).await;
        w.consent(&p, b.order, "granted").await;
    }
    w.attend(&cs, b.order, &[(ani, "attended"), (bayu, "attended")])
        .await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [record(ani, "fit"), record(bayu, "fit_with_notes")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Ekspor pertama membuka kedua DEK (cache keyring terisi).
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["content"].as_str().unwrap(),
        "\u{FEFF}\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"\r\n\
         \"Ani Musnah\",\"EMP-201\",\"Fit\"\r\n\
         \"Bayu Musnah\",\"EMP-202\",\"Fit dengan catatan\"\r\n",
        "{}",
        r.body
    );

    let bayu_key: Uuid = sqlx::query_scalar(
        "SELECT data_key_id FROM app.corporate_result_summary \
         WHERE corporate_order_id = $1 AND corporate_participant_id = $2",
    )
    .bind(b.order)
    .bind(bayu.participant)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let shred = "UPDATE app.data_key SET wrapped_dek = NULL, shredded_at = now(), shred_reason = 'erasure_request' \
                 WHERE id = $1";

    // Negatif: role runtime tidak punya hak UPDATE atas data_key (42501); DEK tetap utuh.
    let e = sqlx::query(shred)
        .bind(bayu_key)
        .execute(&w.app)
        .await
        .expect_err("rs_api tidak boleh memusnahkan DEK");
    assert_eq!(
        e.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("42501"),
        "{e}"
    );
    let shredded: Option<time::OffsetDateTime> =
        sqlx::query_scalar("SELECT shredded_at FROM app.data_key WHERE id = $1")
            .bind(bayu_key)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert!(shredded.is_none());

    // Pemusnahan lewat role pekerja privasi sungguhan.
    let n = sqlx::query(shred)
        .bind(bayu_key)
        .execute(&privacy)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(n, 1);

    // Negatif: satu arah; DEK yang sudah dimusnahkan tidak dapat dibungkus ulang, juga oleh pekerja privasi.
    let e = sqlx::query(
        "UPDATE app.data_key SET wrapped_dek = '\\x01'::bytea, shredded_at = NULL, shred_reason = NULL \
         WHERE id = $1",
    )
    .bind(bayu_key)
    .execute(&privacy)
    .await
    .expect_err("DEK yang dimusnahkan tidak boleh dipulihkan");
    assert_eq!(
        e.as_database_error().and_then(|d| d.code()).as_deref(),
        Some("42501"),
        "{e}"
    );

    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["content"].as_str().unwrap(),
        "\u{FEFF}\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"\r\n\
         \"Ani Musnah\",\"EMP-201\",\"Fit\"\r\n\
         \"Bayu Musnah\",\"EMP-202\",\"Ringkasan tidak tersedia\"\r\n",
        "{}",
        r.body
    );
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(conclusion_of(&r, ani), json!("fit"));
    assert!(conclusion_of(&r, bayu).is_null());
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, bayu.participant))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["conclusion"].is_null(), "{}", r.body);

    // E-12 per ekspor tetap bersubjek semua baris berkas, tanpa nilai kesimpulan.
    let exported = w
        .events_of(b.order, "corporate_result_summary_exported")
        .await;
    assert_eq!(exported.len(), 2, "{exported:?}");
    audit_support::assert_corporate_events_clean(
        &exported,
        &["e_12"],
        Some(&c.client.to_string()),
        &["Bayu Musnah", "fit_with_notes"],
    );
    assert_eq!(subjects(&exported[1]).len(), 2);
}

// trace: temuan keamanan B-1 (High) / AB-87: persetujuan berbagi hanya dihormati dari akun tertaut tunggal yang
// identitas terverifikasinya cocok dengan snapshot peserta, dihitung ulang setiap pembacaan (pola KEPUTUSAN-3823);
// US-1914 AC1, AC2, AC5; US-1913 AC2; ADR-028 butir 3; US-201; US-105 AC3 (ubah data diri = kembali menunggu)
#[tokio::test]
async fn consent_from_an_unverified_or_mismatched_account_never_opens_a_conclusion() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let cocok = w
        .member(&c, b.order, "Cocok Gerbang", Some("EMP-G01"))
        .await;
    let lain = w.member(&c, b.order, "Lain Gerbang", Some("EMP-G02")).await;
    let belum = w
        .member(&c, b.order, "Belum Gerbang", Some("EMP-G03"))
        .await;
    let mundur = w
        .member(&c, b.order, "Mundur Gerbang", Some("EMP-G04"))
        .await;
    let cocok_p = w.linked(&c, b.order, cocok).await;
    // Akun yang dikuasai HR (email snapshot diganti HR): identitas "Disetujui" atas nama HR sendiri.
    let lain_p = w
        .linked_as(
            &c,
            b.order,
            lain,
            "Rina Personalia",
            "1985-02-03",
            Some("approved"),
        )
        .await;
    // Nama dan tanggal lahir sama dengan snapshot, identitas masih menunggu verifikasi.
    let belum_p = w
        .linked_as(
            &c,
            b.order,
            belum,
            "Belum Gerbang",
            "1990-04-12",
            Some("pending"),
        )
        .await;
    let mundur_p = w.linked(&c, b.order, mundur).await;

    // Memberi persetujuan lewat API: hanya akun yang cocok (lain dan belum ditolak 404 3001 seragam, tanpa bukti).
    w.consent(&cocok_p, b.order, "granted").await;
    w.consent(&mundur_p, b.order, "granted").await;
    for (who, p) in [("tidak cocok", &lain_p), ("belum terverifikasi", &belum_p)] {
        let r = w.consent_raw(p, b.order, "granted").await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{who}: {}",
            r.body
        );
    }
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_share_consent_record WHERE corporate_order_id = $1",
    )
    .bind(b.order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 2);
    // Persetujuan lama yang tercatat sebelum gerbang ada (langsung di database) tetap tidak dihormati saat baca.
    w.legacy_grant(b.order, lain, &lain_p).await;
    w.legacy_grant(b.order, belum, &belum_p).await;

    let all = [cocok, lain, belum, mundur];
    w.attend(&cs, b.order, &all.map(|m| (m, "attended"))).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": all.map(|m| record(m, "temporarily_unfit"))}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Sebelum identitas Mundur kembali menunggu: Cocok dan Mundur terbuka; Lain dan Belum seragam tidak tersedia.
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(conclusion_of(&r, cocok), json!("temporarily_unfit"));
    assert_eq!(conclusion_of(&r, mundur), json!("temporarily_unfit"));
    for m in [lain, belum] {
        assert!(conclusion_of(&r, m).is_null(), "{}", r.body);
    }

    // Mundur mengubah data diri: identitas kembali "Menunggu verifikasi" (pengajuan baru menjadi permintaan efektif).
    common::identity_request(&w.app, mundur_p.account, mundur_p.care_recipient, "pending").await;
    // Memberi persetujuan (lagi) selama menunggu juga ditolak gerbang.
    let r = w.consent_raw(&mundur_p, b.order, "granted").await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Daftar, detail, dan ekspor: hanya Cocok; tiga lainnya seragam "Ringkasan tidak tersedia".
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(conclusion_of(&r, cocok), json!("temporarily_unfit"));
    for m in [lain, belum, mundur] {
        assert!(conclusion_of(&r, m).is_null(), "{}", r.body);
    }
    let mut shapes = Vec::new();
    for m in [lain, belum, mundur] {
        let r = w
            .get("korporat", &c.hr, &path_detail(b.order, m.participant))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let mut d = r.json()["data"].clone();
        assert!(d["conclusion"].is_null(), "{}", r.body);
        d["participant_id"] = Value::Null;
        d["full_name"] = Value::Null;
        d["employee_number"] = Value::Null;
        shapes.push(d);
    }
    assert!(shapes.windows(2).all(|p| p[0] == p[1]), "{shapes:?}");
    let r = w
        .get("korporat", &c.hr, &path_detail(b.order, cocok.participant))
        .await;
    assert_eq!(r.json()["data"]["conclusion"], json!("temporarily_unfit"));
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    assert_eq!(csv.matches("Tidak fit sementara").count(), 1, "{csv}");
    assert!(
        csv.contains("\"Cocok Gerbang\",\"EMP-G01\",\"Tidak fit sementara\""),
        "{csv}"
    );
    assert_eq!(csv.matches("Ringkasan tidak tersedia").count(), 3, "{csv}");

    // Disetujui kembali (pengajuan baru disetujui): persetujuan yang sudah ada terbuka lagi pada pembacaan berikutnya.
    common::identity_request(
        &w.app,
        mundur_p.account,
        mundur_p.care_recipient,
        "approved",
    )
    .await;
    let r = w.get("korporat", &c.hr, &path_list(b.order)).await;
    assert_eq!(conclusion_of(&r, mundur), json!("temporarily_unfit"));
}

// trace: TD-2871 (gerbang identitas ringkasan HR dibaca sekaligus untuk satu halaman/ekspor, semantik tidak berubah);
// KEPUTUSAN-4001 / US-1914 AC2b (tepat satu akun tertaut, persetujuan terkini dari penautan itu, identitas cocok saat
// dibaca); temuan keamanan B-1 / AB-87; US-1914 AC1, AC2, AC5; TD-618 (penautan ganda gagal-tertutup); ADR-028 butir 3
#[tokio::test]
async fn one_page_and_export_mixing_matched_unverified_mismatched_and_multi_linked_participants() {
    let w = world().await;
    let (c, b, cs) = w.scheduled_order().await;
    let names = [
        "Ani Campur",
        "Budi Campur",
        "Cici Campur",
        "Dedi Campur",
        "Euis Campur",
        "Fajar Campur",
        "Gita Campur",
        "Hadi Campur",
        "Indah Campur",
        "Joko Campur",
    ];
    let mut ms = Vec::new();
    for n in names {
        ms.push(w.member(&c, b.order, n, None).await);
    }
    let [ani, budi, cici, dedi, euis, fajar, gita, hadi, indah, joko] = ms[..] else {
        panic!("sepuluh peserta");
    };
    // Cocok dan memberi persetujuan lewat API: Ani, Budi, Cici.
    for m in [ani, budi, cici] {
        let p = w.linked(&c, b.order, m).await;
        w.consent(&p, b.order, "granted").await;
    }
    // Belum terverifikasi (menunggu; belum mengunggah) dengan persetujuan lama yang tersimpan langsung.
    let dedi_p = w
        .linked_as(
            &c,
            b.order,
            dedi,
            "Dedi Campur",
            "1990-04-12",
            Some("pending"),
        )
        .await;
    w.legacy_grant(b.order, dedi, &dedi_p).await;
    let euis_p = w
        .linked_as(&c, b.order, euis, "Euis Campur", "1990-04-12", None)
        .await;
    w.legacy_grant(b.order, euis, &euis_p).await;
    // Tidak cocok: akun yang dikuasai HR (nama lain) dan tanggal lahir berbeda.
    let fajar_p = w
        .linked_as(
            &c,
            b.order,
            fajar,
            "Rina Personalia",
            "1985-02-03",
            Some("approved"),
        )
        .await;
    w.legacy_grant(b.order, fajar, &fajar_p).await;
    let gita_p = w
        .linked_as(
            &c,
            b.order,
            gita,
            "Gita Campur",
            "1990-04-13",
            Some("approved"),
        )
        .await;
    w.legacy_grant(b.order, gita, &gita_p).await;
    // Tertaut ganda (data menyimpang TD-618: jawaban `accepted` kedua di undangan lain): akun pertama cocok dan memberi
    // persetujuan lewat API, akun kedua juga cocok; tetap tidak dihormati HR karena tidak tepat satu akun tertaut.
    let hadi_p = w.linked(&c, b.order, hadi).await;
    w.consent(&hadi_p, b.order, "granted").await;
    let hadi_kedua = w.patient_as("Hadi Campur", "1990-04-12").await;
    common::identity_request(
        &w.app,
        hadi_kedua.account,
        hadi_kedua.care_recipient,
        "approved",
    )
    .await;
    w.stray_link(&c, b.order, hadi, &hadi_kedua).await;
    // Tertaut ganda campuran: akun cocok memberi, akun kedua belum mengunggah identitas.
    let indah_p = w.linked(&c, b.order, indah).await;
    w.consent(&indah_p, b.order, "granted").await;
    let indah_kedua = w.patient_as("Indah Campur", "1990-04-12").await;
    w.stray_link(&c, b.order, indah, &indah_kedua).await;
    // Cocok tanpa persetujuan.
    let _joko_p = w.linked(&c, b.order, joko).await;

    let all = [ani, budi, cici, dedi, euis, fajar, gita, hadi, indah, joko];
    w.attend(&cs, b.order, &all.map(|m| (m, "attended"))).await;
    let r = w
        .post(
            "admin",
            &cs,
            &path_record(b.order),
            &json!({"records": [
                record(ani, "fit"), record(budi, "fit_with_notes"), record(cici, "temporarily_unfit"),
                record(dedi, "fit"), record(euis, "fit"), record(fajar, "fit"), record(gita, "fit"),
                record(hadi, "fit"), record(indah, "fit"), record(joko, "fit")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Satu halaman berisi semua peserta: hanya Ani, Budi, Cici terbuka.
    let page = format!("{}?limit=100", path_list(b.order));
    let r = w.get("korporat", &c.hr, &page).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 10);
    assert_eq!(conclusion_of(&r, ani), json!("fit"));
    assert_eq!(conclusion_of(&r, budi), json!("fit_with_notes"));
    assert_eq!(conclusion_of(&r, cici), json!("temporarily_unfit"));
    for m in [dedi, euis, fajar, gita, hadi, indah, joko] {
        assert!(conclusion_of(&r, m).is_null(), "{}", r.body);
    }
    // E-05 daftar: subjek hanya tiga peserta yang terbuka; tanpa nama, tanggal lahir, atau kesimpulan.
    let viewed = w
        .events_of(b.order, "corporate_result_summary_viewed")
        .await;
    assert_eq!(viewed.len(), 1, "{viewed:?}");
    let mut got = subjects(&viewed[0]);
    got.sort_unstable();
    let mut want: Vec<String> = [ani, budi, cici]
        .iter()
        .map(|m| m.participant.to_string())
        .collect();
    want.sort_unstable();
    assert_eq!(got, want);
    audit_support::assert_corporate_events_clean(
        &viewed,
        &["e_05"],
        Some(&c.client.to_string()),
        &["Ani Campur", "Rina Personalia", "1990-04-12", "fit"],
    );

    // Detail setiap peserta tertutup: bentuk jawaban sama persis (tanpa petunjuk alasan).
    let mut shapes = Vec::new();
    for m in [dedi, euis, fajar, gita, hadi, indah, joko] {
        let r = w
            .get("korporat", &c.hr, &path_detail(b.order, m.participant))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let mut d = r.json()["data"].clone();
        assert!(d["conclusion"].is_null(), "{}", r.body);
        d["participant_id"] = Value::Null;
        d["full_name"] = Value::Null;
        d["employee_number"] = Value::Null;
        shapes.push(d);
    }
    assert!(shapes.windows(2).all(|p| p[0] == p[1]), "{shapes:?}");

    // Ekspor CSV: isi sama dengan daftar.
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["content"].as_str().unwrap(),
        "\u{FEFF}\"Nama\",\"Nomor induk karyawan\",\"Ringkasan\"\r\n\
         \"Ani Campur\",\"\",\"Fit\"\r\n\
         \"Budi Campur\",\"\",\"Fit dengan catatan\"\r\n\
         \"Cici Campur\",\"\",\"Tidak fit sementara\"\r\n\
         \"Dedi Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Euis Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Fajar Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Gita Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Hadi Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Indah Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n\
         \"Joko Campur\",\"\",\"Ringkasan tidak tersedia\"\r\n",
        "{}",
        r.body
    );

    // Persetujuan Dedi yang tersimpan berlaku sendiri sesudah identitasnya disetujui; daftar dan ekspor ikut.
    common::identity_request(&w.app, dedi_p.account, dedi_p.care_recipient, "approved").await;
    let r = w.get("korporat", &c.hr, &page).await;
    assert_eq!(conclusion_of(&r, dedi), json!("fit"));
    for m in [euis, fajar, gita, hadi, indah, joko] {
        assert!(conclusion_of(&r, m).is_null(), "{}", r.body);
    }
    let r = w.get("korporat", &c.hr, &path_export(b.order)).await;
    let csv = r.json()["data"]["content"].as_str().unwrap().to_string();
    assert!(csv.contains("\"Dedi Campur\",\"\",\"Fit\"\r\n"), "{csv}");
    assert_eq!(csv.matches("Ringkasan tidak tersedia").count(), 6, "{csv}");
}

impl World {
    /// Penautan menyimpang (TD-618): undangan kedua untuk peserta `m` dengan jawaban `accepted` oleh `p`, tanpa proyeksi
    /// status (indeks unik `uqp_corp_inv_state_accepted` mencegahnya lewat jalur normal). Meniru data lama yang membuat
    /// peserta punya lebih dari satu akun tertaut.
    async fn stray_link(&self, c: &Company, order: Uuid, m: Member, p: &Patient) {
        let inv = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '3 days')",
        )
        .bind(inv)
        .bind(c.client)
        .bind(order)
        .bind(m.participant)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id) \
             VALUES ($1, $2, $3, 'accepted', $4, $5)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(c.client)
        .bind(p.account)
        .bind(p.care_recipient)
        .execute(&self.app)
        .await
        .unwrap();
    }
}
