//! US-1915 "Hasil lengkap untuk peserta" (T1: isolasi tenant ADR-028, berkas klinis ADR-018, enkripsi ADR-013, gateway
//! ADR-014, audit ADR-009; UP-87 `[USER] C21-P4`): klinik pelaksana mengirim hasil lab peserta pesanan korporat lewat
//! alur US-901 (`POST /partner/v1/corporate-lab-results`, sasaran `participant_ref`), dan peserta melihat serta
//! mengunduhnya di aplikasi pasien dengan perilaku US-902 (`GET /patient/v1/corporate-lab-results`, rute versi US-902).
//! Proses `api` lengkap (router produksi, Partner Integration API aktif) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`), SeaweedFS efemeral (Docker), dan keyring DEK sungguhan (KEK
//! tiruan). Pelunasan memakai jalur sungguhan (fixture disalin dari `corporate_result_summary.rs`; berkas test tidak
//! berbagi modul); penautan undangan lewat SQL; kehadiran lewat endpoint Back Office dan Partner API sungguhan.
//!
//! Positif: hasil diterima untuk peserta tertaut, ditahan sampai kehadiran berlaku Hadir dengan konfirmasi identitas
//! (AC4), lalu tampil hanya di akun tertaut (daftar, nilai, unduh PDF dengan E-12), koreksi = versi baru dan notifikasi
//! hanya setelah dirilis; konfirmasi identitas lewat Back Office dan lewat pesan kehadiran klinik. TD-2701: hasil yang
//! ditahan diberitahukan ("tersedia", kotak notifikasi + email, tanpa nilai) tepat satu kali saat dirilis, termasuk saat
//! pencatatan diulang, dikoreksi bolak-balik, atau dicatat bersamaan; rilis saat diterima tetap satu pemberitahuan;
//! hasil yang masih ditahan (Hadir tanpa konfirmasi, Tidak hadir) dan peserta lain tidak diberi tahu.
//!
//! Negatif (aturan-kerja §1 T1): akun pasien lain (`404 3001` seragam + E-05 gagal), HR dan akun perusahaan (realm
//! `korporat` ditolak di rute pasien, dan tidak ada rute HR yang mengembalikan nilai hasil lengkap), admin Ruang Sehat
//! (ditolak), kehadiran tanpa konfirmasi identitas / Tidak hadir / belum dicatat / dikoreksi menjadi Tidak hadir (hasil
//! ditahan), peserta belum tertaut atau tertaut ganda (`409 3225` tanpa efek, PT-71 bawaan aman), peserta dihapus
//! (penerimaan `422`), peserta pesanan klinik lain (`422` sama), pesanan belum Terjadwal (`409 3225`), konfirmasi
//! identitas untuk peserta Tidak hadir (`422`).
//!
//! Temuan keamanan P-1: hasil hanya dirilis ke akun tertaut yang identitasnya "Disetujui" (US-201) dengan nama dan
//! tanggal lahir sama dengan snapshot peserta. Akun HR yang tertaut lewat email karyawan tetapi identitasnya orang lain,
//! dan akun yang identitasnya belum disetujui, tidak mendapat daftar, nilai, unduhan, maupun pemberitahuan; identitas
//! yang kemudian disetujui merilis hasil, dan identitas yang kembali menunggu verifikasi menahannya lagi. Penautan test
//! lain memakai akun terverifikasi yang cocok dengan snapshot (`World::linked`).
//!
//! Peserta dihapus atau dianonimkan dari pesanan (TD-2704, KEPUTUSAN-3963): hasil yang sudah
//! dirilis tetap tampil di akun pasien tertaut dan DEK wadahnya tidak dimusnahkan; HR perusahaan itu tidak lagi melihat
//! ringkasan maupun nama peserta, HR perusahaan lain tetap `404`; hasil yang masih ditahan tetap ditahan karena
//! kehadirannya tidak dapat dicatat lagi (`422`), dan koreksi dari klinik ditolak (`422`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod corporate_documents_support;
mod files;
mod identity_support;
mod valkey_support;

use authz::DenialSink;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request_with_body, token,
};
use corporate_documents_support::{StubInspector, pdf};
use crypto::{DataKeyring, Keyring, KeyringConfig, System};
use files::{SeaweedFs, random_hex};
use foundation::{Clock, Idr, Sensitive, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::corporate::api::{
    BankAccount, CorporateBilling, CorporatePaymentSink, CorporatePayments,
};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayPaymentStatus, GatewayStatusReport, NotificationProcessor, PaymentGateway,
    PaymentInstruction, ProcessOutcome, SinkOutcome,
};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use tokio::net::TcpListener;

const TEST_ACCOUNT: &str = "0000054321";
const INVOICE_TOTAL: i64 = 1_221_000;
/// Waktu berlaku tetap tarif QRIS uji (sama dengan `corporate_gateway_payments.rs`; baris bersama idempoten).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
const FILES: &str = "/partner/v1/lab-result-files";
const RESULTS: &str = "/partner/v1/corporate-lab-results";
const ATTENDANCE: &str = "/partner/v1/corporate-attendance";
const LIST: &str = "/patient/v1/corporate-lab-results";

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
    partner: Uuid,
}

/// Peserta pesanan: ID peserta perusahaan dan `participant_ref` (ID baris snapshot).
#[derive(Clone, Copy)]
struct Member {
    participant: Uuid,
    reference: Uuid,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, std::time::Duration::from_secs(600))
        .await
        .with_pdf_inspector(Arc::new(StubInspector));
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
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let keyring = Arc::new(
        Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::clone(&clock),
        )
        .unwrap(),
    );
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock),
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
    .with_corporate_result_summary(Arc::clone(&keyring) as Arc<dyn DataKeyring>)
    .with_partner_api(PartnerApiServices::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }))
    .with_lab_results(keyring as Arc<dyn DataKeyring>);
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let denials = DenialSink::start(
        64,
        2,
        Some(Arc::new(AuditDenialRecorder::new(
            app.clone(),
            Arc::new(SystemClock),
        ))),
    )
    .unwrap();
    let router = build_router(state, auth, directory.clone(), directory, denials).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        router
            .serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
    });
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

    /// Akun pasien beserta penerima layanannya (identitas belum diunggah).
    async fn patient(&self) -> Patient {
        self.patient_as("Pasien Ringkasan", "1990-01-01").await
    }

    /// Akun pasien dengan penerima layanan pemilik bernama `name`, lahir `birth` (`YYYY-MM-DD`), identitas belum diunggah.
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
             VALUES ($1, $2, true, NULL, $3, $4::text::date, 'female')",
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

    /// Peserta `m` tertaut ke akun pasien baru milik peserta itu sendiri: identitas "Disetujui" dengan nama dan tanggal
    /// lahir snapshot (syarat rilis, temuan P-1).
    async fn linked(&self, c: &Company, order: Uuid, m: Member) -> Patient {
        let p = self.verified_as_snapshot(m).await;
        self.accepted(c, order, m, &p).await;
        p
    }

    /// Akun pasien baru dengan identitas "Disetujui" bernama dan berlahir sama dengan baris snapshot `m`.
    async fn verified_as_snapshot(&self, m: Member) -> Patient {
        let (name, birth): (String, String) = sqlx::query_as(
            "SELECT full_name, birth_date::text FROM app.corporate_order_participant WHERE id = $1",
        )
        .bind(m.reference)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let p = self.patient_as(&name, &birth).await;
        common::identity_request(&self.app, p.account, p.care_recipient, "approved").await;
        p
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
}

fn idem() -> String {
    format!("uji-hasil-korporat-{}", random_hex(8))
}

fn detail_path(version: Uuid) -> String {
    format!("/patient/v1/lab-result-versions/{version}")
}

fn download_path(version: Uuid) -> String {
    format!("/patient/v1/lab-result-versions/{version}/download-url")
}

/// Nilai sintetis dengan penanda unik per test (dicari di setiap respons HR).
fn values(marker: &str) -> Value {
    json!([
        {"code_system": "http://loinc.org", "code": "718-7", "display": format!("Hemoglobin {marker}"),
         "value": format!("13,{marker}"), "unit": "g/dL", "reference_range": "12-16"},
        {"display": format!("Golongan darah {marker}"), "value": "O"}
    ])
}

fn result_body(m: Member, external: &str, tests: Option<Value>, slot: Option<&str>) -> Value {
    let mut b = json!({"participant_ref": m.reference.hyphenated().to_string(), "external_result_id": external});
    if let Some(t) = tests {
        b["tests"] = t;
    }
    if let Some(s) = slot {
        b["upload_slot_id"] = json!(s);
    }
    b
}

/// Mengambil isi URL unduh lewat curl.
fn fetch(url: &str) -> Vec<u8> {
    let out = Command::new("curl")
        .args(["-s", "-f", url])
        .output()
        .unwrap();
    assert!(out.status.success(), "unduh URL gagal");
    out.stdout
}

impl World {
    fn patient_bearer(&self, p: &Patient) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.sub)
        )
    }

    async fn patient_get(&self, p: &Patient, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.patient_bearer(p)]).await
    }

    async fn patient_download(&self, p: &Patient, version: Uuid) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            &download_path(version),
            &[&self.patient_bearer(p)],
            &json!({}),
        )
        .await
    }

    /// Klien integrasi aktif rekanan `partner` (rahasia tiruan); token klien realm `integrasi`.
    async fn integrate(&self, partner: Uuid) -> String {
        let (client, key) = (new_id(), new_id());
        let idp = format!("uji-hasil-korporat-{}", client.simple());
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

    async fn partner_post(
        &self,
        bearer: &str,
        path: &str,
        key: Option<&str>,
        body: &Value,
    ) -> Resp {
        let auth = format!("Authorization: Bearer {bearer}");
        let idem_header = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers: Vec<&str> = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem_header {
            headers.push(h.as_str());
        }
        let bytes = serde_json::to_vec(body).unwrap();
        request_with_body(self.addr, "POST", path, &headers, Some(&bytes)).await
    }

    /// Hasil peserta dari klinik (kunci idempotensi baru).
    async fn send(&self, bearer: &str, body: &Value) -> Resp {
        self.partner_post(bearer, RESULTS, Some(&idem()), body)
            .await
    }

    /// Slot rekanan + unggah `bytes` (PDF); mengembalikan ID slot.
    async fn uploaded(&self, bearer: &str, bytes: &[u8]) -> String {
        let r = self
            .partner_post(
                bearer,
                FILES,
                None,
                &json!({"content_type": "application/pdf", "size_bytes": bytes.len()}),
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
        assert!(
            (200..300).contains(&files::upload(&instruction, bytes)),
            "unggah ke object storage gagal"
        );
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    /// Layanan Pelanggan mencatat kehadiran `(peserta, status, identitas dicocokkan)` lewat Back Office.
    async fn attend_id(&self, cs: &str, order: Uuid, rows: &[(Member, &str, bool)]) -> Resp {
        let records: Vec<Value> = rows
            .iter()
            .map(|(m, st, id)| {
                json!({"participant_ref": m.reference.hyphenated().to_string(), "status": st,
                       "identity_confirmed": id})
            })
            .collect();
        self.post(
            "admin",
            cs,
            &path_attendance(order),
            &json!({ "records": records }),
        )
        .await
    }

    /// `(hasil, versi, nomor versi)` hasil peserta `m` pesanan `order`, versi naik.
    async fn versions_of(&self, order: Uuid, m: Member) -> Vec<(Uuid, Uuid, i32)> {
        sqlx::query_as(
            "SELECT r.id, v.id, v.version FROM app.lab_result r JOIN app.lab_result_version v ON v.lab_result_id = r.id \
              WHERE r.corporate_order_id = $1 AND r.corporate_participant_id = $2 ORDER BY r.created_at, v.version",
        )
        .bind(order)
        .bind(m.participant)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn result_events(&self, result: Uuid, action: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 ORDER BY occurred_at, id",
        )
        .bind(result.to_string())
        .bind(action)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// E-05 hasil gagal atas hasil `result` (ditulis asinkron oleh perekam penolakan).
    async fn denied(&self, result: Uuid, want: usize) -> Vec<Value> {
        let mut rows: Vec<Value> = Vec::new();
        for _ in 0..50 {
            rows = sqlx::query_scalar(
                "SELECT payload FROM app.audit_outbox \
                  WHERE payload ->> 'object_id' = $1 AND payload ->> 'event_code' = 'e_05' \
                    AND payload ->> 'outcome' = 'failure'",
            )
            .bind(result.to_string())
            .fetch_all(&self.relay)
            .await
            .unwrap();
            if rows.len() >= want {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        rows
    }

    async fn notices(&self, result: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type FROM app.in_app_notification \
              WHERE target_id = $1 ORDER BY created_at, id",
        )
        .bind(result)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Job email "hasil lab tersedia" untuk hasil `result` (kunci deduplikasi memuat kode kejadian dan ID hasil).
    async fn available_emails(&self, result: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.job WHERE dedupe_key LIKE '%:lab_result_available:' || $1 || ':%'",
        )
        .bind(result.hyphenated().to_string())
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Baris penanda rilis hasil `result` (TD-2701).
    async fn release_marks(&self, result: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.lab_result_release_notice WHERE lab_result_id = $1",
        )
        .bind(result)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Klinik pelaksana mengirim kehadiran satu peserta (kunci idempotensi baru).
    async fn attend_partner(&self, clinic: &str, m: Member, status: &str, identity: bool) -> Resp {
        self.partner_post(
            clinic,
            ATTENDANCE,
            Some(&idem()),
            &json!({"records": [{"participant_ref": m.reference.to_string(), "status": status,
                                 "identity_confirmed": identity}]}),
        )
        .await
    }

    /// Perusahaan, pesanan lunas berjadwal kemarin, Layanan Pelanggan, dan token klinik pelaksana terintegrasi.
    async fn ready(&self) -> (Company, Billed, String, String) {
        let (c, b, cs) = self.scheduled_order().await;
        let clinic = self.integrate(b.partner).await;
        (c, b, cs, clinic)
    }
}

fn items(r: &Resp) -> Vec<Value> {
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["data"]["items"].as_array().unwrap().clone()
}

// trace: US-1915 AC1 (alur US-901, perilaku US-902), AC4 (rilis setelah Hadir + konfirmasi identitas, UP-87); US-901
// AC3 (koreksi = versi baru); ADR-018 butir 3 (URL unduh berumur pendek, no-store); ADR-009 (E-06, E-12); AB-73
// (notifikasi tanpa nilai, hanya setelah dirilis)
#[tokio::test]
async fn participant_sees_full_results_only_after_identity_confirmed_attendance() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let ani = w.member(&c, b.order, "Ani Hasil", Some("EMP-101")).await;
    let p = w.linked(&c, b.order, ani).await;
    let marker = random_hex(3);

    // Klinik mengirim PDF + nilai sebelum kehadiran dicatat: diterima, tetapi ditahan.
    let slot = w.uploaded(&clinic, &pdf("hasil-ani")).await;
    let key = idem();
    let body = result_body(ani, "MCU-ANI-1", Some(values(&marker)), Some(&slot));
    let r = w.partner_post(&clinic, RESULTS, Some(&key), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("POST", "/partner/v1/corporate-lab-results");
    let d = &r.json()["data"];
    assert_eq!(d["participant_ref"], json!(ani.reference.to_string()));
    assert_eq!(d["version"], json!(1));
    assert!(d.get("order_number").is_none(), "{d}");
    // Kiriman ulang: jawaban sama tanpa versi kedua.
    let again = w.partner_post(&clinic, RESULTS, Some(&key), &body).await;
    assert_eq!(again.json()["data"], r.json()["data"]);
    let rows = w.versions_of(b.order, ani).await;
    assert_eq!(rows.len(), 1);
    let (result, v1, _) = rows[0];
    let received = w.result_events(result, "lab_result_received").await;
    assert_eq!(received.len(), 1);
    audit_support::assert_event_complete(&received[0], "e_06");
    assert!(
        !received[0].to_string().contains(&marker),
        "nilai bocor ke audit"
    );
    assert!(
        w.notices(result).await.is_empty(),
        "hasil ditahan tidak memberi tahu"
    );

    // AC4 negatif: belum dicatat, Hadir tanpa konfirmasi identitas = tidak tampil, detail 404.
    assert!(items(&w.patient_get(&p, LIST).await).is_empty());
    common::assert_sukses("GET", "/patient/v1/corporate-lab-results");
    let r = w.patient_get(&p, &detail_path(v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", false)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&w.patient_get(&p, LIST).await).is_empty());
    let r = w.patient_download(&p, v1).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Back Office menampilkan status konfirmasi identitas (tanpa nilai hasil).
    let r = w.get("admin", &cs, &path_attendance(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["items"][0]["identity_confirmed"],
        json!(false)
    );
    assert!(!r.body.contains(&marker));

    // Klinik menyatakan identitas dicocokkan lewat pesan kehadiran: hasil dirilis.
    let r = w
        .partner_post(
            &clinic,
            ATTENDANCE,
            Some(&idem()),
            &json!({"records": [{"participant_ref": ani.reference.to_string(), "status": "attended",
                                 "identity_confirmed": true}]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recorded_count"], json!(1));
    let list = w.patient_get(&p, LIST).await;
    assert_eq!(list.header("cache-control"), Some("no-store"));
    let got = items(&list);
    assert_eq!(got.len(), 1, "{}", list.body);
    assert_eq!(got[0]["id"], json!(result.to_string()));
    assert_eq!(got[0]["corporate_order_id"], json!(b.order.to_string()));
    assert_eq!(got[0]["company_name"], json!(c.legal_name));
    assert_eq!(got[0]["versions"][0]["has_pdf"], json!(true));
    assert_eq!(got[0]["versions"][0]["has_values"], json!(true));
    assert!(!list.body.contains(&marker), "daftar tanpa nilai");

    // Nilai satu versi (milik sendiri: tanpa E-05), unduh PDF dengan E-12 sebelum URL terbit.
    let r = w.patient_get(&p, &detail_path(v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        r.json()["data"]["tests"][0]["display"],
        json!(format!("Hemoglobin {marker}"))
    );
    assert_eq!(r.json()["data"]["tests"][1]["code"], Value::Null);
    let r = w.patient_download(&p, v1).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        fetch(r.json()["data"]["url"].as_str().unwrap()),
        pdf("hasil-ani")
    );
    let downloaded = w.result_events(result, "lab_result_downloaded").await;
    assert_eq!(downloaded.len(), 1);
    audit_support::assert_event_complete(&downloaded[0], "e_12");
    assert!(
        downloaded[0]
            .to_string()
            .contains(&p.care_recipient.to_string())
    );

    // Koreksi = versi baru beralasan; hasil sudah dirilis sehingga peserta diberi tahu (tanpa nilai).
    let mut corr = result_body(ani, "MCU-ANI-1", Some(values(&marker)), None);
    corr["correction_reason"] = json!("Koreksi satuan");
    let r = w.send(&clinic, &corr).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["version"], json!(2));
    let got = items(&w.patient_get(&p, LIST).await);
    let flags: Vec<(i64, bool)> = got[0]["versions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| {
            (
                v["version"].as_i64().unwrap(),
                v["corrected"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(flags, vec![(2, false), (1, true)]);
    // TD-2701: rilis lewat pesan kehadiran memberi tahu "tersedia", lalu koreksi memberi tahu "dikoreksi".
    let notices = w.notices(result).await;
    assert_eq!(
        notices,
        vec![
            (p.account, "lab_result_available".to_string()),
            (p.account, "lab_result_corrected".to_string())
        ]
    );

    // Kehadiran dikoreksi menjadi Tidak hadir: hasil ditahan lagi pada permintaan berikutnya.
    let r = w.attend_id(&cs, b.order, &[(ani, "absent", false)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&w.patient_get(&p, LIST).await).is_empty());
    let r = w.patient_get(&p, &detail_path(v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Konfirmasi identitas lewat Back Office: dirilis lagi, tanpa pemberitahuan kedua (TD-2701).
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(items(&w.patient_get(&p, LIST).await).len(), 1);
    assert_eq!(w.notices(result).await.len(), 2);
}

// trace: US-1915 AC2 (KU-03), ADR-028 butir 3 (hasil lengkap tanpa jalur baca HR/admin), US-1914 AC3, invarian kanal
// turunan (KEPUTUSAN-266); ADR-009 (E-05 hasil gagal)
#[tokio::test]
async fn full_results_are_closed_to_other_patients_hr_and_backoffice() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let ani = w.member(&c, b.order, "Ani Tertutup", Some("EMP-201")).await;
    let p = w.linked(&c, b.order, ani).await;
    let marker = random_hex(3);
    let r = w
        .send(
            &clinic,
            &result_body(ani, "MCU-TTP-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result, v1, _) = w.versions_of(b.order, ani).await[0];
    // Persetujuan berbagi aktif pun tidak membuka hasil lengkap ke HR (US-1914 AC3).
    w.consent(&p, b.order, "granted").await;

    // Akun pasien lain: daftar kosong, detail dan unduh 404 sama dengan versi yang tidak ada, E-05 gagal tercatat.
    let other = w.patient().await;
    assert!(items(&w.patient_get(&other, LIST).await).is_empty());
    let foreign = w.patient_get(&other, &detail_path(v1)).await;
    let unknown = w.patient_get(&other, &detail_path(new_id())).await;
    let download = w.patient_download(&other, v1).await;
    for r in [&foreign, &unknown, &download] {
        assert_eq!((r.status, rc(r).as_str()), (404, "3001"), "{}", r.body);
        assert!(!r.body.contains(&marker));
    }
    assert_eq!(foreign.json()["metadata"], unknown.json()["metadata"]);
    let denied = w.denied(result, 2).await;
    assert_eq!(denied.len(), 2, "{denied:?}");
    audit_support::assert_event_complete(&denied[0], "e_05");
    assert!(
        denied[0]
            .to_string()
            .contains(&p.care_recipient.to_string())
    );
    assert!(
        w.result_events(result, "lab_result_downloaded")
            .await
            .is_empty()
    );

    // HR dan akun perusahaan (realm korporat): rute pasien ditolak.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &c.hr)
    );
    for path in [LIST.to_string(), detail_path(v1)] {
        let r = common::request(w.addr, "GET", &path, &[&hr]).await;
        assert!(matches!(r.status, 401 | 403), "{path}: {}", r.body);
        assert!(!r.body.contains(&marker));
    }
    let r = common::request_json(w.addr, "POST", &download_path(v1), &[&hr], &json!({})).await;
    assert!(matches!(r.status, 401 | 403), "{}", r.body);

    // Tidak ada rute HR yang mengembalikan nilai hasil lengkap: ringkasan (dengan persetujuan aktif), rekap kehadiran,
    // ekspor, dan detail peserta hanya berisi data non-hasil.
    let hr_paths = [
        format!("/v1/corporate/orders/{}/result-summaries", b.order),
        format!(
            "/v1/corporate/orders/{}/result-summaries/{}",
            b.order, ani.participant
        ),
        format!("/v1/corporate/orders/{}/result-summary-export", b.order),
        format!("/v1/corporate/orders/{}/attendance", b.order),
        format!("/v1/corporate/orders/{}/attendance-export", b.order),
        format!("/v1/corporate/orders/{}", b.order),
        format!("/v1/corporate/orders/{}/participants", b.order),
        format!("/v1/corporate/participants/{}", ani.participant),
        "/v1/corporate/participants".to_string(),
        "/v1/corporate/home-summary".to_string(),
    ];
    for path in &hr_paths {
        let r = w.get("korporat", &c.hr, path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        for leaked in [
            marker.as_str(),
            "Hemoglobin",
            "reference_range",
            "lab-result",
            &v1.to_string(),
        ] {
            assert!(
                !r.body.contains(leaked),
                "{path} membocorkan {leaked}: {}",
                r.body
            );
        }
    }
    // Kontrak web korporat tidak memuat bentuk hasil lab lengkap.
    let korporat = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../openapi/korporat.json"
    ))
    .unwrap();
    for leaked in ["lab-result", "LabTest", "reference_range", "LabResult"] {
        assert!(
            !korporat.contains(leaked),
            "openapi/korporat.json memuat {leaked}"
        );
    }

    // Admin Ruang Sehat sub-peran apa pun: rute pasien ditolak (realm admin), Back Office tanpa nilai.
    let (_, admin) = w
        .admin(&[
            "customer_service",
            "verifier",
            "finance",
            "privacy_officer",
            "super_admin",
        ])
        .await;
    let admin_bearer = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin)
    );
    let r = common::request(w.addr, "GET", &detail_path(v1), &[&admin_bearer]).await;
    assert!(matches!(r.status, 401 | 403), "{}", r.body);
    let r = w.get("admin", &cs, &path_attendance(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&marker));
    // Klinik (realm integrasi) juga tidak dapat membaca hasil lewat rute pasien.
    let r = common::request(
        w.addr,
        "GET",
        &detail_path(v1),
        &[&format!("Authorization: Bearer {clinic}")],
    )
    .await;
    assert!(matches!(r.status, 401 | 403), "{}", r.body);
    // Pemilik tetap dapat membaca.
    assert_eq!(w.patient_get(&p, &detail_path(v1)).await.status, 200);
}

// trace: US-1915 AC1 (ADR-014 butir 3: jawaban sama untuk rujukan tak dikenal), AC3 (PT-71 `[TIDAK DIKETAHUI]`,
// bawaan aman: peserta belum tertaut ditolak tanpa efek), AC4 (konfirmasi identitas hanya untuk Hadir); peserta dihapus
#[tokio::test]
async fn intake_rejects_unlinked_deleted_foreign_and_unscheduled_participants() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let unlinked = w.member(&c, b.order, "Budi Belum Tertaut", None).await;
    let dewi = w.member(&c, b.order, "Dewi Dihapus", None).await;
    let dewi_account = w.linked(&c, b.order, dewi).await;

    // Belum tertaut: 409 3225, tanpa hasil tersimpan.
    let r = w
        .send(
            &clinic,
            &result_body(unlinked, "MCU-X-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3225"), "{}", r.body);
    assert!(w.versions_of(b.order, unlinked).await.is_empty());
    common::assert_gagal("POST", "/partner/v1/corporate-lab-results");

    // Rujukan bukan UUID dan rujukan tak dikenal: 422 dengan field participant_ref.
    let mut bad = result_body(unlinked, "MCU-X-1", Some(values(&marker)), None);
    bad["participant_ref"] = json!("bukan-uuid");
    let r = w.send(&clinic, &bad).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        json!("participant_ref")
    );
    let ghost = Member {
        participant: new_id(),
        reference: new_id(),
    };
    let r = w
        .send(
            &clinic,
            &result_body(ghost, "MCU-X-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["code"],
        json!("unknown_participant_ref")
    );

    // Peserta pesanan klinik lain: jawaban sama dengan rujukan tak dikenal (ADR-014 butir 3).
    let (c2, b2, _cs2, other_clinic) = w.ready().await;
    let eko = w.member(&c2, b2.order, "Eko Klinik Lain", None).await;
    w.linked(&c2, b2.order, eko).await;
    let r = w
        .send(
            &clinic,
            &result_body(eko, "MCU-X-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["code"],
        json!("unknown_participant_ref")
    );
    assert!(w.versions_of(b2.order, eko).await.is_empty());
    // Klinik pelaksananya sendiri diterima.
    let r = w
        .send(
            &other_clinic,
            &result_body(eko, "MCU-X-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Pesanan belum Terjadwal (lunas, menunggu jadwal): 409 3225.
    let c3 = w.company().await;
    let b3 = w.invoice(&c3).await;
    w.pay(&c3, &b3).await;
    let fajar = w.member(&c3, b3.order, "Fajar Belum Jadwal", None).await;
    w.linked(&c3, b3.order, fajar).await;
    let clinic3 = w.integrate(b3.partner).await;
    let r = w
        .send(
            &clinic3,
            &result_body(fajar, "MCU-X-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3225"), "{}", r.body);

    // Konfirmasi identitas untuk peserta Tidak hadir: 422 per field di Back Office dan pesan klinik.
    let r = w.attend_id(&cs, b.order, &[(dewi, "absent", true)]).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        json!("records[0].identity_confirmed")
    );
    let r = w
        .partner_post(
            &clinic,
            ATTENDANCE,
            Some(&idem()),
            &json!({"records": [{"participant_ref": dewi.reference.to_string(), "status": "absent",
                                 "identity_confirmed": true}]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);

    // Hasil yang sudah dirilis TETAP tampil setelah baris snapshot peserta dihapus (KEPUTUSAN-3963);
    // hasil baru untuk peserta itu ditolak 422.
    let r = w
        .send(
            &clinic,
            &result_body(dewi, "MCU-DW-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.attend_id(&cs, b.order, &[(dewi, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, v1, _) = w.versions_of(b.order, dewi).await[0];
    assert_eq!(items(&w.patient_get(&dewi_account, LIST).await).len(), 1);
    sqlx::query(
        "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' WHERE id = $1",
    )
    .bind(dewi.reference)
    .execute(&w.owner)
    .await
    .unwrap();
    assert_eq!(items(&w.patient_get(&dewi_account, LIST).await).len(), 1);
    let r = w.patient_get(&dewi_account, &detail_path(v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .send(
            &clinic,
            &result_body(dewi, "MCU-DW-2", Some(values(&marker)), None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
}

// trace: TD-2704 (KEPUTUSAN-3963: hasil lab peserta korporat tetap tampil di akun pasien sesudah
// peserta dihapus atau dianonimkan dari pesanan; hanya kaitan perusahaan dan akses HR yang dicabut; DEK hasil tidak
// dimusnahkan karena itu), KEPUTUSAN-3106 (HR: tanpa nama, tanpa ringkasan), ADR-028 butir 1 dan 3 (tenant, tanpa jalur
// baca HR), ADR-013; KEPUTUSAN-3964 (hasil yang masih ditahan tetap ditahan, koreksi ditolak)
#[tokio::test]
async fn removed_or_anonymized_participants_keep_released_results_while_hr_loses_access() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let hapus = w.member(&c, b.order, "Hapus Hasil", Some("EMP-HH1")).await;
    let anonim = w.member(&c, b.order, "Anonim Hasil", Some("EMP-AH1")).await;
    let tahan = w.member(&c, b.order, "Tahan Hasil", Some("EMP-TH1")).await;
    let hapus_p = w.linked(&c, b.order, hapus).await;
    let anonim_p = w.linked(&c, b.order, anonim).await;
    let tahan_p = w.linked(&c, b.order, tahan).await;
    for (m, external) in [
        (hapus, "MCU-HH-1"),
        (anonim, "MCU-AH-1"),
        (tahan, "MCU-TH-1"),
    ] {
        let slot = w.uploaded(&clinic, &pdf(external)).await;
        let r = w
            .send(
                &clinic,
                &result_body(m, external, Some(values(&marker)), Some(&slot)),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    for p in [&hapus_p, &anonim_p, &tahan_p] {
        w.consent(p, b.order, "granted").await;
    }
    // Dua peserta dirilis; satu Hadir tanpa konfirmasi identitas (ditahan).
    let r = w
        .attend_id(
            &cs,
            b.order,
            &[
                (hapus, "attended", true),
                (anonim, "attended", true),
                (tahan, "attended", false),
            ],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .post(
            "admin",
            &cs,
            &format!(
                "/backoffice/v1/corporate-orders/{}/result-summaries",
                b.order
            ),
            &json!({"records": [
                {"participant_ref": hapus.reference.to_string(), "conclusion": "fit"},
                {"participant_ref": anonim.reference.to_string(), "conclusion": "fit"}
            ]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let summary_list = format!("/v1/corporate/orders/{}/result-summaries", b.order);
    let summary_export = format!("/v1/corporate/orders/{}/result-summary-export", b.order);
    let summary_of = |m: Member| {
        format!(
            "/v1/corporate/orders/{}/result-summaries/{}",
            b.order, m.participant
        )
    };
    // Sebelum dihapus: HR melihat kesimpulan (persetujuan aktif), pasien melihat hasilnya.
    for m in [hapus, anonim] {
        let r = w.get("korporat", &c.hr, &summary_of(m)).await;
        assert_eq!(r.json()["data"]["conclusion"], json!("fit"), "{}", r.body);
    }
    for p in [&hapus_p, &anonim_p] {
        assert_eq!(items(&w.patient_get(p, LIST).await).len(), 1);
    }
    let (h_result, h_v1, _) = w.versions_of(b.order, hapus).await[0];
    let (a_result, a_v1, _) = w.versions_of(b.order, anonim).await[0];
    let (_, t_v1, _) = w.versions_of(b.order, tahan).await[0];

    // Penanda yang diisi pekerja privasi (TD-1840) pada snapshot pesanan: dihapus, dianonimkan, dan dihapus selagi ditahan.
    for m in [hapus, tahan] {
        sqlx::query(
            "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' WHERE id = $1",
        )
        .bind(m.reference)
        .execute(&w.owner)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE app.corporate_order_participant SET anonymized_at = now() WHERE id = $1")
        .bind(anonim.reference)
        .execute(&w.owner)
        .await
        .unwrap();

    // Pasien: hasil yang sudah dirilis tetap tampil (daftar, nilai, unduh PDF).
    for (p, result, v1) in [(&hapus_p, h_result, h_v1), (&anonim_p, a_result, a_v1)] {
        let got = items(&w.patient_get(p, LIST).await);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0]["id"], json!(result.to_string()));
        let r = w.patient_get(p, &detail_path(v1)).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(
            r.json()["data"]["tests"][0]["display"],
            json!(format!("Hemoglobin {marker}"))
        );
        let r = w.patient_download(p, v1).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    // Akun pasien lain tetap 404 untuk hasil peserta yang sudah dihapus atau dianonimkan.
    let other_patient = w.patient().await;
    for v1 in [h_v1, a_v1] {
        let r = w.patient_get(&other_patient, &detail_path(v1)).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }

    // Hasil yang masih ditahan saat peserta dihapus tetap ditahan: kehadirannya tidak dapat dicatat lagi lewat Back
    // Office maupun klinik (422 tanpa efek), dan pasien tetap 404.
    let r = w
        .attend_id(&cs, b.order, &[(tahan, "attended", true)])
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.attend_partner(&clinic, tahan, "attended", true).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert!(items(&w.patient_get(&tahan_p, LIST).await).is_empty());
    let r = w.patient_get(&tahan_p, &detail_path(t_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    // Koreksi dari klinik untuk peserta yang dihapus ditolak 422 tanpa versi baru.
    let mut corr = result_body(hapus, "MCU-HH-1", Some(values(&marker)), None);
    corr["correction_reason"] = json!("Koreksi satuan");
    let r = w.send(&clinic, &corr).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(w.versions_of(b.order, hapus).await.len(), 1);

    // HR perusahaan yang sama: peserta tampil tanpa nama dan tanpa kesimpulan di daftar dan detail; tidak ada rute HR
    // yang membawa nama, kesimpulan, nilai, atau ID hasil peserta itu.
    let secrets = [
        "Hapus Hasil",
        "EMP-HH1",
        "Anonim Hasil",
        "EMP-AH1",
        "Tahan Hasil",
        "EMP-TH1",
    ];
    let list = w.get("korporat", &c.hr, &summary_list).await;
    assert_eq!(list.status, 200, "{}", list.body);
    for m in [hapus, anonim, tahan] {
        let item = list.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["participant_id"] == json!(m.participant.to_string()))
            .unwrap_or_else(|| panic!("peserta tidak ada: {}", list.body))
            .clone();
        assert_eq!(
            (&item["registered"], &item["full_name"], &item["conclusion"]),
            (&json!(false), &Value::Null, &Value::Null),
            "{item}"
        );
        let detail = w.get("korporat", &c.hr, &summary_of(m)).await;
        assert_eq!(detail.status, 200, "{}", detail.body);
        assert_eq!(detail.json()["data"], item);
    }
    let mut hr_paths = vec![
        summary_list.clone(),
        summary_export.clone(),
        summary_of(hapus),
        summary_of(anonim),
        format!("/v1/corporate/orders/{}/attendance", b.order),
        format!("/v1/corporate/orders/{}/attendance-export", b.order),
        format!("/v1/corporate/orders/{}/participants", b.order),
    ];
    let leaks = [
        marker.clone(),
        "\"fit\"".to_string(),
        "Fit".to_string(),
        h_v1.to_string(),
        a_v1.to_string(),
        h_result.to_string(),
        a_result.to_string(),
    ];
    for path in &hr_paths {
        let r = w.get("korporat", &c.hr, path).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        for leaked in leaks.iter().map(String::as_str).chain(secrets) {
            assert!(
                !r.body.contains(leaked),
                "{path} membocorkan {leaked}: {}",
                r.body
            );
        }
    }
    // Back Office: rekap kehadiran tanpa nilai hasil.
    let r = w.get("admin", &cs, &path_attendance(b.order)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&marker));

    // HR perusahaan lain: 404 3001 untuk daftar, ekspor, dan detail peserta yang dihapus/dianonimkan.
    let other = w.company().await;
    hr_paths.truncate(4);
    for path in &hr_paths {
        let r = w.get("korporat", &other.hr, path).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{path}: {}",
            r.body
        );
        assert!(!r.body.contains(&marker));
    }

    // Tidak ada DEK hasil yang dimusnahkan karena penghapusan atau anonimisasi peserta.
    let (results, shredded): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE k.shredded_at IS NOT NULL OR k.wrapped_dek IS NULL \
                                            OR k.shred_reason IS NOT NULL) \
           FROM app.lab_result r JOIN app.data_key k ON k.id = r.data_key_id WHERE r.corporate_order_id = $1",
    )
    .bind(b.order)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!((results, shredded), (3, 0));
}

// trace: TD-2701 (pemberitahuan saat hasil yang ditahan dirilis), US-1915 AC4, UP-87; AB-73 (notifikasi tanpa nilai);
// ADR-028 butir 2 (hanya akun tertaut)
#[tokio::test]
async fn held_result_release_notifies_linked_account_exactly_once() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let ani = w.member(&c, b.order, "Ani Ditahan", None).await;
    let budi = w.member(&c, b.order, "Budi Tetap Ditahan", None).await;
    let p = w.linked(&c, b.order, ani).await;
    let pb = w.linked(&c, b.order, budi).await;
    for (m, ext) in [(ani, "MCU-TA-1"), (budi, "MCU-TB-1")] {
        let r = w
            .send(&clinic, &result_body(m, ext, Some(values(&marker)), None))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let (result, _, _) = w.versions_of(b.order, ani).await[0];
    let (budi_result, _, _) = w.versions_of(b.order, budi).await[0];

    // Masih ditahan (belum dicatat, lalu Hadir tanpa konfirmasi identitas): tanpa pemberitahuan dan tanpa penanda.
    assert!(w.notices(result).await.is_empty());
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", false)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(w.notices(result).await.is_empty());
    assert_eq!(w.available_emails(result).await, 0);
    assert_eq!(w.release_marks(result).await, 0);

    // Hadir + identitas dikonfirmasi: tepat satu pemberitahuan "tersedia" ke akun tertaut (kotak notifikasi + email).
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.notices(result).await,
        vec![(p.account, "lab_result_available".to_string())]
    );
    assert_eq!(w.available_emails(result).await, 1);
    assert_eq!(w.release_marks(result).await, 1);
    // Tanpa nilai hasil di notifikasi maupun job email (AB-73).
    let stored: Vec<String> = sqlx::query_scalar(
        "SELECT params::text FROM app.in_app_notification WHERE target_id = $1 \
         UNION ALL SELECT payload::text FROM app.job WHERE dedupe_key LIKE '%' || $2 || '%'",
    )
    .bind(result)
    .bind(result.hyphenated().to_string())
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(stored.len(), 2);
    assert!(stored.iter().all(|s| !s.contains(&marker)), "{stored:?}");
    // Peserta lain yang masih ditahan tidak ikut diberi tahu.
    assert!(w.notices(budi_result).await.is_empty());
    let budi_inbox: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.in_app_notification WHERE recipient_account_id = $1",
    )
    .bind(pb.account)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(budi_inbox, 0);

    // Pencatatan ulang yang sama (Back Office dan pesan klinik dengan kunci baru) tidak menulis apa pun.
    let r = w.attend_id(&cs, b.order, &[(ani, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.attend_partner(&clinic, ani, "attended", true).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recorded_count"], json!(0));
    // Koreksi bolak-balik (Tidak hadir -> Hadir dikonfirmasi lewat klinik): dirilis lagi tanpa pemberitahuan kedua.
    let r = w.attend_id(&cs, b.order, &[(ani, "absent", false)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.attend_partner(&clinic, ani, "attended", true).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["recorded_count"], json!(1));
    assert_eq!(items(&w.patient_get(&p, LIST).await).len(), 1);
    assert_eq!(w.notices(result).await.len(), 1);
    assert_eq!(w.available_emails(result).await, 1);
    assert_eq!(w.release_marks(result).await, 1);

    // Negatif: peserta yang dicatat Tidak hadir (tanpa konfirmasi identitas) tetap ditahan: tanpa pemberitahuan dan
    // tanpa penanda.
    let cici = w.member(&c, b.order, "Cici Tidak Hadir", None).await;
    let pc = w.linked(&c, b.order, cici).await;
    let r = w
        .send(
            &clinic,
            &result_body(cici, "MCU-TC-1", Some(values(&marker)), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (cici_result, _, _) = w.versions_of(b.order, cici).await[0];
    let r = w.attend_partner(&clinic, cici, "absent", false).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(w.notices(cici_result).await.is_empty());
    assert_eq!(w.available_emails(cici_result).await, 0);
    assert_eq!(w.release_marks(cici_result).await, 0);
    assert!(items(&w.patient_get(&pc, LIST).await).is_empty());
}

// trace: TD-2701 (tepat satu pemberitahuan saat pencatat kehadiran bersamaan), US-1915 AC4
#[tokio::test]
async fn concurrent_release_notifies_once() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let eko = w.member(&c, b.order, "Eko Bersamaan", None).await;
    let p = w.linked(&c, b.order, eko).await;
    let r = w
        .send(
            &clinic,
            &result_body(eko, "MCU-TE-1", Some(values(&random_hex(3))), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result, _, _) = w.versions_of(b.order, eko).await[0];

    // Back Office dan klinik mencatat Hadir + identitas dikonfirmasi bersamaan: pencatat berurutan lewat kunci pesanan;
    // yang kalah menjawab tanpa perubahan atau konflik sementara, tidak pernah pemberitahuan kedua.
    let rows = [(eko, "attended", true)];
    let (r1, r2, r3, r4) = tokio::join!(
        w.attend_id(&cs, b.order, &rows),
        w.attend_partner(&clinic, eko, "attended", true),
        w.attend_id(&cs, b.order, &rows),
        w.attend_partner(&clinic, eko, "attended", true),
    );
    let statuses = [r1.status, r2.status, r3.status, r4.status];
    assert!(statuses.contains(&200), "{statuses:?}");
    assert!(
        statuses.iter().all(|s| *s == 200 || *s == 409),
        "{statuses:?}"
    );
    assert_eq!(
        w.notices(result).await,
        vec![(p.account, "lab_result_available".to_string())]
    );
    assert_eq!(w.available_emails(result).await, 1);
    assert_eq!(w.release_marks(result).await, 1);
}

// trace: TD-2701 (perilaku rilis saat diterima tidak berubah), US-1915 AC4
#[tokio::test]
async fn result_released_at_receipt_notifies_once_across_attendance_corrections() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let dedi = w.member(&c, b.order, "Dedi Langsung Rilis", None).await;
    let p = w.linked(&c, b.order, dedi).await;
    let r = w.attend_id(&cs, b.order, &[(dedi, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Kehadiran sudah dikonfirmasi saat hasil diterima: satu pemberitahuan "tersedia" seperti sebelumnya.
    let r = w
        .send(
            &clinic,
            &result_body(dedi, "MCU-TD-1", Some(values(&random_hex(3))), None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result, _, _) = w.versions_of(b.order, dedi).await[0];
    assert_eq!(
        w.notices(result).await,
        vec![(p.account, "lab_result_available".to_string())]
    );
    assert_eq!(w.available_emails(result).await, 1);
    assert_eq!(w.release_marks(result).await, 1);

    // Koreksi kehadiran lalu konfirmasi ulang: tidak memberi tahu lagi.
    let r = w.attend_id(&cs, b.order, &[(dedi, "absent", false)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.attend_id(&cs, b.order, &[(dedi, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.notices(result).await.len(), 1);
    assert_eq!(w.available_emails(result).await, 1);
    assert_eq!(w.release_marks(result).await, 1);
}

// trace: temuan keamanan P-1 (HR memasang emailnya sendiri untuk karyawan lalu menautkan akun pasiennya: hasil lengkap
// tidak boleh mengalir ke akun itu), ADR-028 butir 3 (HR tidak pernah membaca hasil lengkap), US-1915 AC2, AC4, UP-87,
// PT-66 `[USER]`, US-201 (identitas "Disetujui"), US-105 AC3 (ubah nama mengembalikan ke "Menunggu verifikasi")
#[tokio::test]
async fn results_are_released_only_to_a_verified_identity_matching_the_participant() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let korban = w.member(&c, b.order, "Dewi Karyawan", None).await;
    let belum = w.member(&c, b.order, "Gita Belum Verifikasi", None).await;
    let cocok = w.member(&c, b.order, "Hana Cocok-Sekali", None).await;
    // Akun HR: email undangan karyawan diganti HR ke emailnya sendiri, sehingga penautan lolos syarat email; identitas
    // akun itu "Disetujui" atas nama HR sendiri. Penautan dibuat lewat SQL (sama dengan akun yang lolos syarat email).
    let hr_pasien = w.patient_as("Rina Personalia", "1985-02-03").await;
    common::identity_request(
        &w.app,
        hr_pasien.account,
        hr_pasien.care_recipient,
        "approved",
    )
    .await;
    w.accepted(&c, b.order, korban, &hr_pasien).await;
    // Akun dengan nama dan tanggal lahir yang sama tetapi identitas belum disetujui (menunggu verifikasi).
    let belum_p = w.patient_as("Gita Belum Verifikasi", "1990-04-12").await;
    common::identity_request(&w.app, belum_p.account, belum_p.care_recipient, "pending").await;
    w.accepted(&c, b.order, belum, &belum_p).await;
    // Akun peserta sebenarnya: identitas disetujui; kapitalisasi dan tanda hubung boleh berbeda dari snapshot.
    let cocok_p = w.patient_as("hana cocok sekali", "1990-04-12").await;
    common::identity_request(&w.app, cocok_p.account, cocok_p.care_recipient, "approved").await;
    w.accepted(&c, b.order, cocok, &cocok_p).await;

    for (m, ext) in [
        (korban, "MCU-P1-K"),
        (belum, "MCU-P1-B"),
        (cocok, "MCU-P1-C"),
    ] {
        // Dengan PDF, supaya penolakan unduh di bawah bukan karena hasil tanpa PDF.
        let slot = w.uploaded(&clinic, &pdf(ext)).await;
        let r = w
            .send(
                &clinic,
                &result_body(m, ext, Some(values(&marker)), Some(&slot)),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let (k_result, k_v1, _) = w.versions_of(b.order, korban).await[0];
    let (b_result, b_v1, _) = w.versions_of(b.order, belum).await[0];
    let (c_result, c_v1, _) = w.versions_of(b.order, cocok).await[0];

    // Klinik mencocokkan orang yang hadir dengan snapshot (karyawan sebenarnya hadir): Hadir + identitas dikonfirmasi.
    let r = w
        .attend_id(
            &cs,
            b.order,
            &[
                (korban, "attended", true),
                (belum, "attended", true),
                (cocok, "attended", true),
            ],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Akun HR (email sama, identitas terverifikasi orang lain): tidak mendapat apa pun, tanpa pemberitahuan dan penanda.
    assert!(items(&w.patient_get(&hr_pasien, LIST).await).is_empty());
    let r = w.patient_get(&hr_pasien, &detail_path(k_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(!r.body.contains(&marker));
    let r = w.patient_download(&hr_pasien, k_v1).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(w.notices(k_result).await.is_empty());
    assert_eq!(w.available_emails(k_result).await, 0);
    assert_eq!(w.release_marks(k_result).await, 0);

    // Akun belum terverifikasi (nama dan tanggal lahir sama): tidak mendapat apa pun.
    assert!(items(&w.patient_get(&belum_p, LIST).await).is_empty());
    let r = w.patient_get(&belum_p, &detail_path(b_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w.patient_download(&belum_p, b_v1).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(w.notices(b_result).await.is_empty());
    assert_eq!(w.release_marks(b_result).await, 0);

    // Akun terverifikasi yang cocok: hasil tampil (daftar, nilai, unduh) dan diberi tahu tepat sekali.
    let got = items(&w.patient_get(&cocok_p, LIST).await);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["id"], json!(c_result.to_string()));
    let r = w.patient_get(&cocok_p, &detail_path(c_v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["tests"][0]["display"],
        json!(format!("Hemoglobin {marker}"))
    );
    let r = w.patient_download(&cocok_p, c_v1).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.notices(c_result).await,
        vec![(cocok_p.account, "lab_result_available".to_string())]
    );

    // Akun pasien lain: 404 seragam untuk ketiganya.
    let other = w.patient().await;
    for v in [k_v1, b_v1, c_v1] {
        let r = w.patient_get(&other, &detail_path(v)).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }

    // Identitas yang kemudian disetujui dan cocok: hasil tampil pada pembacaan berikutnya (gerbang dihitung ulang).
    common::identity_request(&w.app, belum_p.account, belum_p.care_recipient, "approved").await;
    assert_eq!(items(&w.patient_get(&belum_p, LIST).await).len(), 1);
    let r = w.patient_get(&belum_p, &detail_path(b_v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Identitas kembali "Menunggu verifikasi" (mis. ubah nama, US-105 AC3): hasil ditahan lagi.
    common::identity_request(&w.app, cocok_p.account, cocok_p.care_recipient, "pending").await;
    assert!(items(&w.patient_get(&cocok_p, LIST).await).is_empty());
    let r = w.patient_get(&cocok_p, &detail_path(c_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Akun HR tetap tidak mendapat apa pun, juga sesudah koreksi kehadiran dikonfirmasi ulang lewat klinik.
    let r = w.attend_partner(&clinic, korban, "attended", true).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(items(&w.patient_get(&hr_pasien, LIST).await).is_empty());
    assert_eq!(w.release_marks(k_result).await, 0);
}

// trace: KEPUTUSAN-4007 `[USER]` (akun pasien yang terhubung ke perusahaan wajib verifikasi identitas dengan swafoto
// memegang KTP), TD-2849, KEPUTUSAN-3993, ADR-028 butir 3, US-1915 AC4. NEGATIF: identitas "Disetujui", nama dan
// tanggal lahir cocok, kehadiran Hadir + dikonfirmasi, tetapi pengajuan yang disetujui TANPA swafoto: daftar, detail,
// dan unduh 404 seragam, tanpa pemberitahuan dan penanda rilis; pengajuan ulang dengan swafoto yang disetujui membuka
// hasil pada pembacaan berikutnya (gerbang dihitung ulang).
#[tokio::test]
async fn results_are_withheld_from_an_approved_identity_without_a_ktp_selfie() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let m = w.member(&c, b.order, "Intan Tanpa Swafoto", None).await;
    let p = w.patient_as("Intan Tanpa Swafoto", "1990-04-12").await;
    common::identity_request_without_selfie(&w.app, p.account, p.care_recipient, "approved").await;
    w.accepted(&c, b.order, m, &p).await;
    let slot = w.uploaded(&clinic, &pdf("MCU-SWA")).await;
    let r = w
        .send(
            &clinic,
            &result_body(m, "MCU-SWA", Some(values(&marker)), Some(&slot)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result, v1, _) = w.versions_of(b.order, m).await[0];
    let r = w.attend_id(&cs, b.order, &[(m, "attended", true)]).await;
    assert_eq!(r.status, 200, "{}", r.body);

    assert!(items(&w.patient_get(&p, LIST).await).is_empty());
    let r = w.patient_get(&p, &detail_path(v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(!r.body.contains(&marker));
    let r = w.patient_download(&p, v1).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(w.notices(result).await.is_empty());
    assert_eq!(w.release_marks(result).await, 0);

    common::identity_request(&w.app, p.account, p.care_recipient, "approved").await;
    assert_eq!(items(&w.patient_get(&p, LIST).await).len(), 1);
    let r = w.patient_get(&p, &detail_path(v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

/// Nama dan tanggal lahir (`YYYY-MM-DD`) baris snapshot peserta `m`.
async fn snapshot_identity(w: &World, m: Member) -> (String, String) {
    sqlx::query_as(
        "SELECT full_name, birth_date::text FROM app.corporate_order_participant WHERE id = $1",
    )
    .bind(m.reference)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

// trace: temuan keamanan P-1, review DBA k33 BLOKIR-1 (identitas "Disetujui" yang membawa nama/tanggal lahir orang
// lain lewat ajukan ulang -> ubah profil selagi Menunggu -> batal), ADR-028 butir 3, US-1915 AC4, US-106 AC5, US-201.
// NEGATIF: akun HR dengan email karyawan memakai urutan itu untuk menyalin nama dan tanggal lahir karyawan ke profilnya;
// daftar, detail, dan unduh tetap 404, tanpa pemberitahuan dan tanpa penanda rilis (yang dibaca gerbang adalah nilai
// yang dipaku saat pengajuan yang disetujui).
#[tokio::test]
async fn an_approved_identity_never_inherits_profile_edits_made_during_a_cancelled_resubmission() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let korban = w.member(&c, b.order, "Dewi Karyawan", None).await;
    let (name, birth) = snapshot_identity(&w, korban).await;
    let hr_pasien = w.patient_as("Rina Personalia", "1985-02-03").await;
    common::identity_request(
        &w.app,
        hr_pasien.account,
        hr_pasien.care_recipient,
        "approved",
    )
    .await;
    common::approved_identity_then_profile_swapped(
        &w.app,
        hr_pasien.account,
        hr_pasien.care_recipient,
        &name,
        &birth,
    )
    .await;
    w.accepted(&c, b.order, korban, &hr_pasien).await;

    let slot = w.uploaded(&clinic, &pdf("MCU-B1-K")).await;
    let r = w
        .send(
            &clinic,
            &result_body(korban, "MCU-B1-K", Some(values(&marker)), Some(&slot)),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (k_result, k_v1, _) = w.versions_of(b.order, korban).await[0];
    let r = w
        .attend_id(&cs, b.order, &[(korban, "attended", true)])
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    assert!(items(&w.patient_get(&hr_pasien, LIST).await).is_empty());
    let r = w.patient_get(&hr_pasien, &detail_path(k_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(!r.body.contains(&marker));
    let r = w.patient_download(&hr_pasien, k_v1).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(w.notices(k_result).await.is_empty());
    assert_eq!(w.available_emails(k_result).await, 0);
    assert_eq!(w.release_marks(k_result).await, 0);
}

// trace: review DBA k33 BLOKIR-2, TD-2704 (KEPUTUSAN-3963: hasil yang sudah dirilis tetap
// tampil sesudah peserta dianonimkan), TD-1840 (pekerja privasi menimpa nama dan tanggal lahir snapshot), temuan P-1,
// KEPUTUSAN-3964. NEGATIF: hasil yang belum pernah dirilis (tanpa penanda) tetap ditahan, termasuk hasil yang tampil
// hanya karena identitas disetujui sesudah kehadiran dicatat (tanpa penanda, gagal-tertutup).
#[tokio::test]
async fn anonymized_participants_keep_marked_results_and_never_release_unmarked_ones() {
    let w = world().await;
    let (c, b, cs, clinic) = w.ready().await;
    let marker = random_hex(3);
    let rilis = w.member(&c, b.order, "Rilis Anonim", None).await;
    let susul = w.member(&c, b.order, "Susul Anonim", None).await;
    let tahan = w.member(&c, b.order, "Tahan Anonim", None).await;
    let rilis_p = w.linked(&c, b.order, rilis).await;
    let tahan_p = w.linked(&c, b.order, tahan).await;
    // Identitas akun peserta "susul" masih Menunggu saat kehadiran dicatat (hasil ditahan, tanpa penanda).
    let (name, birth) = snapshot_identity(&w, susul).await;
    let susul_p = w.patient_as(&name, &birth).await;
    common::identity_request(&w.app, susul_p.account, susul_p.care_recipient, "pending").await;
    w.accepted(&c, b.order, susul, &susul_p).await;
    for (m, ext) in [
        (rilis, "MCU-B2-R"),
        (susul, "MCU-B2-S"),
        (tahan, "MCU-B2-T"),
    ] {
        let slot = w.uploaded(&clinic, &pdf(ext)).await;
        let r = w
            .send(
                &clinic,
                &result_body(m, ext, Some(values(&marker)), Some(&slot)),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let r = w
        .attend_id(
            &cs,
            b.order,
            &[
                (rilis, "attended", true),
                (susul, "attended", true),
                (tahan, "attended", false),
            ],
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (r_result, r_v1, _) = w.versions_of(b.order, rilis).await[0];
    let (s_result, s_v1, _) = w.versions_of(b.order, susul).await[0];
    let (t_result, t_v1, _) = w.versions_of(b.order, tahan).await[0];
    assert_eq!(w.release_marks(r_result).await, 1);
    assert_eq!(w.release_marks(s_result).await, 0);
    assert_eq!(w.release_marks(t_result).await, 0);
    // Identitas "susul" disetujui sesudahnya: hasil tampil pada pembacaan berikutnya, tetap tanpa penanda.
    common::identity_request(&w.app, susul_p.account, susul_p.care_recipient, "approved").await;
    assert_eq!(items(&w.patient_get(&susul_p, LIST).await).len(), 1);
    assert_eq!(w.release_marks(s_result).await, 0);

    // Pekerja privasi (TD-1840): menimpa nama dan tanggal lahir snapshot lalu menandai anonim.
    for m in [rilis, susul, tahan] {
        sqlx::query(
            "UPDATE app.corporate_order_participant \
                SET full_name = 'Anonim', birth_date = '1900-01-01', anonymized_at = now() WHERE id = $1",
        )
        .bind(m.reference)
        .execute(&w.owner)
        .await
        .unwrap();
    }

    // Hasil berpenanda rilis tetap tampil (daftar, nilai, unduh).
    let got = items(&w.patient_get(&rilis_p, LIST).await);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0]["id"], json!(r_result.to_string()));
    let r = w.patient_get(&rilis_p, &detail_path(r_v1)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["tests"][0]["display"],
        json!(format!("Hemoglobin {marker}"))
    );
    let r = w.patient_download(&rilis_p, r_v1).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Tanpa penanda: ditahan (daftar kosong, detail dan unduh 404), tanpa penanda dan pemberitahuan baru.
    for (p, result, v1) in [(&susul_p, s_result, s_v1), (&tahan_p, t_result, t_v1)] {
        assert!(items(&w.patient_get(p, LIST).await).is_empty());
        let r = w.patient_get(p, &detail_path(v1)).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
        assert!(!r.body.contains(&marker));
        let r = w.patient_download(p, v1).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
        assert_eq!(w.release_marks(result).await, 0);
        assert!(w.notices(result).await.is_empty());
    }
    // Akun pasien lain tetap 404 untuk hasil berpenanda.
    let other = w.patient().await;
    let r = w.patient_get(&other, &detail_path(r_v1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
}
