//! US-1920 "Batalkan pesanan sebelum dibayar" (CR-051 P6; T1 penagihan ADR-015, isolasi tenant ADR-028, audit ADR-009):
//! `POST /v1/corporate/orders/{corporate_order_id}/cancel` lewat proses `api` lengkap (router produksi, resolver akun dan
//! pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//! Tanpa variabel `RS_TEST_DB_*` test GAGAL. Skenario alokasi pembayaran memakai SeaweedFS efemeral (Docker) untuk
//! bukti transfer, seperti `corporate_bank_payments.rs`.
//!
//! Pesanan dan invoice dibuat langsung lewat SQL (pola `corporate_bank_payments.rs`): baris harga, margin, dan tarif
//! rujukan dihapus lunak sehingga berkas ini tidak meng-commit tarif PPN berlaku bersama (TD-380). Data sintetis;
//! rekening tujuan `TEST_ACCOUNT` adalah nomor dummy.
//!
//! Negatif yang dicakup: pesanan Lunas, Terjadwal, atau Selesai `409` `3005` (AC3); invoice dengan alokasi pembayaran
//! menunggu persetujuan atau Berlaku sebagian `409` `3133` (AC4); kiriman ulang dan kiriman bersamaan hanya satu
//! pembatalan tanpa event baru (AC5); rebutan dengan pembatalan + invoice pengganti oleh Keuangan dan dengan pencatatan
//! alokasi: tepat satu pihak berhasil (AC6); invoice pengganti yang sudah terbit ikut dibatalkan (AC6); pesanan
//! perusahaan lain, tidak ada, atau ID bukan UUID `404` `3001` (AC7); perusahaan Nonaktif `401` `2004`, Menunggu
//! verifikasi/Ditolak `403`, terhapus `401`, keanggotaan HR dicabut `401`, realm lain `401` (AC8); semuanya tanpa efek.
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
use files::{SeaweedFs, png, random_hex};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{BankAccount, CorporateBilling};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

const ORDERS: &str = "/v1/corporate/orders";
const HR_INVOICES: &str = "/v1/corporate/invoices";
const INVOICES: &str = "/backoffice/v1/corporate-invoices";
const ENTRIES: &str = "/backoffice/v1/bank-statement-entries";
const SLOTS: &str = "/backoffice/v1/bank-transfer-proof-upload-slots";
const ALLOCATIONS: &str = "/backoffice/v1/payment-allocations";
/// Rekening dummy test (bukan rekening sungguhan; KEPUTUSAN-1324).
const TEST_ACCOUNT: &str = "0000012345";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(12)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    _sw: Option<SeaweedFs>,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

/// Perusahaan sintetis dengan satu HR aktif.
struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

/// Pesanan Menunggu pembayaran beserta invoice Terbitnya.
#[derive(Clone, Copy)]
struct Order {
    id: Uuid,
    invoice: Uuid,
}

/// Proses `api` tanpa penyimpanan berkas (skenario tanpa bukti transfer).
async fn world() -> World {
    build(None).await
}

/// Proses `api` dengan SeaweedFS efemeral (skenario alokasi pembayaran yang butuh bukti transfer).
async fn world_with_files() -> World {
    build(Some(SeaweedFs::start().await)).await
}

async fn build(sw: Option<SeaweedFs>) -> World {
    let files = match &sw {
        Some(sw) => {
            let storage = sw
                .file_storage(UploadMethod::Post, Duration::from_secs(600))
                .await;
            sw.create_other_buckets(&storage).await;
            Arc::new(storage)
        }
        None => Arc::new(common::unused_file_storage()),
    };
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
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
    .with_corporate_billing(
        CorporateBilling::active(
            BankAccount::new("Bank Contoh Uji", "PT Ruang Sehat Uji", TEST_ACCOUNT).unwrap(),
            14,
        )
        .unwrap(),
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        _sw: sw,
        addr,
        keys,
        app,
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

fn cancel_path(order: Uuid) -> String {
    format!("{ORDERS}/{order}/cancel")
}

/// Tanggal kemarin menurut WIB (`YYYY-MM-DD`): tanggal valuta yang sah sepanjang hari.
fn yesterday_wib() -> String {
    let d = (files::now() + time::Duration::hours(7) - time::Duration::days(1)).date();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

fn invoice_suffix() -> String {
    // Alfabet nomor invoice KEPUTUSAN-107 (tanpa I, L, O, U, 0, 1); enam karakter acak.
    const ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(*x) % ALPHABET.len()]))
        .collect()
}

fn approve() -> Value {
    json!({"decision": "approve", "statement_checked": true})
}

/// Riwayat status pesanan atau invoice yang dibandingkan sebelum/sesudah percobaan yang ditolak.
type History = Vec<(i32, String, Option<String>, String)>;

impl World {
    fn hr_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    fn admin_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn cancel(&self, hr: &str, order: Uuid) -> Resp {
        common::request(
            self.addr,
            "POST",
            &cancel_path(order),
            &[&self.hr_bearer(hr)],
        )
        .await
    }

    async fn hr_get(&self, hr: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.hr_bearer(hr)]).await
    }

    async fn admin_post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.admin_bearer(sub)], body).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-batal-{}", id.simple());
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

    async fn company(&self, status: &str) -> Company {
        let client = new_id();
        let legal_name = format!("PT Batal Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Batal No. 1', '0210000000', $5, 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
            status,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-batal-{}", random_hex(8));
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

    /// HR aktif tambahan perusahaan `c`; mengembalikan subjek token.
    async fn hr_of(&self, c: &Company) -> String {
        let account = new_id();
        let hr = format!("hr-batal-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
            account,
            hr,
            format!("{hr}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            account,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        hr
    }

    /// Pesanan Menunggu pembayaran dengan harga terkunci, invoice Terbit Rp1.221.000, dan satu peserta beku (snapshot).
    async fn order(&self, c: &Company) -> Order {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Batal {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
            st,
            format!("lab_{}", random_hex(4)),
            format!("Paket Lab Batal {}", random_hex(4)),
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
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture pembatalan')",
            price,
            offer,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture pembatalan')",
            margin,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture pembatalan')",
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
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket Lab Batal', 'Klinik Batal', $7, 100000, $8, 'percent', 1000, \
                     10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, 1221000)",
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
             VALUES ($1, $2, $3, 1, 'Paket Lab Batal', 10, 110000, 1100000)",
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
        // Satu peserta beku (US-1906 AC2) untuk membuktikan snapshot tidak tersentuh pembatalan (US-1920 AC1).
        let participant = new_id();
        sqlx::query!(
            "INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date) \
             VALUES ($1, $2, $2, $3, 'Peserta Batal Satu', $4, DATE '1990-01-01')",
            participant,
            c.hr_account,
            c.client,
            format!("batal-{}@example.com", random_hex(6)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_participant \
                 (id, created_by, updated_by, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, \
                  email, birth_date) \
             SELECT $1, $2, $2, $3, $4, p.id, p.full_name, p.email, p.birth_date \
               FROM app.corporate_participant p WHERE p.id = $5",
            new_id(),
            c.hr_account,
            order,
            c.client,
            participant,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Order { id: order, invoice }
    }

    /// Memajukan status pesanan lewat SQL (penjadwalan dan penyelesaian belum ada di rilis ini).
    async fn advance_order(&self, order: Uuid, actor: Uuid, to: &str) {
        let (from, v): (String, i32) = sqlx::query_as(
            "SELECT status, version FROM app.corporate_order_state WHERE corporate_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, 'corporate_admin', $6, $7)",
            new_id(),
            order,
            v + 1,
            from,
            to,
            actor,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.corporate_order_state SET status = $2, version = $3 WHERE corporate_order_id = $1",
            order,
            to,
            v + 1,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    async fn order_history(&self, order: Uuid) -> History {
        sqlx::query!(
            "SELECT version, to_status, reason_code, actor_type FROM app.corporate_order_status_event \
              WHERE corporate_order_id = $1 ORDER BY version",
            order
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.version, r.to_status, r.reason_code, r.actor_type))
        .collect()
    }

    async fn invoice_history(&self, invoice: Uuid) -> History {
        sqlx::query!(
            "SELECT version, to_status, reason_code, actor_type FROM app.b2b_invoice_status_event \
              WHERE b2b_invoice_id = $1 ORDER BY version",
            invoice
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.version, r.to_status, r.reason_code, r.actor_type))
        .collect()
    }

    async fn order_state(&self, order: Uuid) -> (String, i32) {
        let r = sqlx::query!(
            "SELECT status, version FROM app.corporate_order_state WHERE corporate_order_id = $1",
            order
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.status, r.version)
    }

    async fn invoice_state(&self, invoice: Uuid) -> (String, i32) {
        let r = sqlx::query!(
            "SELECT status, version FROM app.b2b_invoice_state WHERE b2b_invoice_id = $1",
            invoice
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.status, r.version)
    }

    /// Invoice pesanan (termasuk pengganti), urut waktu terbit.
    async fn invoices_of(&self, order: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar!(
            "SELECT id FROM app.b2b_invoice WHERE corporate_order_id = $1 ORDER BY issued_at, id",
            order
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Baris transaksi pesanan sebagai JSON (pembanding immutabilitas ADR-004): pesanan, harga terkunci, invoice dan
    /// barisnya, serta snapshot peserta.
    async fn transaction_rows(&self, order: Uuid) -> Value {
        sqlx::query_scalar!(
            r#"SELECT jsonb_build_object(
                   'order', (SELECT to_jsonb(o) FROM app.corporate_order o WHERE o.id = $1),
                   'price', (SELECT to_jsonb(l) FROM app.corporate_order_price_lock l WHERE l.corporate_order_id = $1),
                   'invoices', (SELECT jsonb_agg(to_jsonb(i) ORDER BY i.id) FROM app.b2b_invoice i WHERE i.corporate_order_id = $1),
                   'lines', (SELECT jsonb_agg(to_jsonb(x) ORDER BY x.id) FROM app.b2b_invoice_line x
                              JOIN app.b2b_invoice i ON i.id = x.b2b_invoice_id WHERE i.corporate_order_id = $1),
                   'participants', (SELECT jsonb_agg(to_jsonb(p) ORDER BY p.id) FROM app.corporate_order_participant p
                                     WHERE p.corporate_order_id = $1)
               ) AS "rows!""#,
            order
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Event audit outbox untuk objek `id` (urut waktu).
    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Jumlah event pembatalan pesanan dan invoice untuk pesanan dan invoice-invoicenya.
    async fn cancel_event_count(&self, order: Order) -> usize {
        let mut n = actions(&self.events_of(order.id).await)
            .iter()
            .filter(|a| a.as_str() == "corporate_order_cancelled")
            .count();
        for inv in self.invoices_of(order.id).await {
            n += actions(&self.events_of(inv).await)
                .iter()
                .filter(|a| a.as_str() == "b2b_invoice_cancelled")
                .count();
        }
        n
    }

    /// Bukti transfer sintetis diunggah seperti klien; mengembalikan ID slot.
    async fn proof(&self, finance: &str) -> String {
        let bytes = png(16, 16);
        let r = self
            .admin_post(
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

    /// Mutasi Berlaku `amount` dari `payer`: dicatat `recorder`, disetujui `approver`; mengembalikan ID mutasi.
    async fn effective_entry(
        &self,
        recorder: &str,
        approver: &str,
        amount: i64,
        payer: &str,
    ) -> Uuid {
        let slot = self.proof(recorder).await;
        let r = self
            .admin_post(
                recorder,
                ENTRIES,
                &json!({
                    "value_date": yesterday_wib(),
                    "bank_reference": format!("BTL-{}", random_hex(5)),
                    "amount_idr": amount,
                    "payer_name": payer,
                    "payer_account_last4": "0918",
                    "transfer_note": "PELUNASAN UJI",
                    "upload_slot_id": slot,
                }),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let entry = uuid(&r.json()["data"]["id"]);
        let mut body = approve();
        body["expected_status"] = json!("pending_approval");
        body["expected_version"] = json!(1);
        let r = self
            .admin_post(approver, &format!("{ENTRIES}/{entry}/decision"), &body)
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        entry
    }

    async fn allocate(&self, sub: &str, entry: Uuid, invoice: Uuid, amount: i64) -> Resp {
        self.admin_post(
            sub,
            &format!("{ENTRIES}/{entry}/allocations"),
            &json!({
                "client_request_id": new_id().to_string(),
                "allocations": [{"b2b_invoice_id": invoice.to_string(), "amount_idr": amount}],
            }),
        )
        .await
    }
}

/// Pesanan, invoice, baris transaksi, dan event pembatalan tidak berubah sejak `rows` diambil.
async fn assert_unchanged(w: &World, o: Order, rows: &Value) {
    assert_eq!(w.order_state(o.id).await, ("awaiting_payment".into(), 1));
    assert_eq!(w.invoice_state(o.invoice).await, ("issued".into(), 1));
    assert_eq!(&w.transaction_rows(o.id).await, rows);
    assert_eq!(w.cancel_event_count(o).await, 0);
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-1920 AC1, AC5, AC9; KEPUTUSAN-1430, KEPUTUSAN-1434; ADR-004 (baris transaksi tidak diubah), ADR-005, ADR-009
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_cancels_an_unpaid_order_and_its_invoice_in_one_audited_transaction() {
    let w = world().await;
    let c = w.company("active").await;
    let o = w.order(&c).await;
    let before = w.transaction_rows(o.id).await;

    let r = w.cancel(&c.hr, o.id).await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
            .map(|(_, v)| v.as_str()),
        Some("no-store")
    );
    let d = &r.json()["data"];
    assert_eq!(d["corporate_order_id"], json!(o.id.to_string()));
    assert_eq!(d["status"], json!("cancelled"));
    assert_eq!(d["invoice"]["b2b_invoice_id"], json!(o.invoice.to_string()));
    assert_eq!(d["invoice"]["status"], json!("cancelled"));
    let steps: Vec<&str> = d["status_history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["status"].as_str().unwrap())
        .collect();
    assert_eq!(steps, ["awaiting_payment", "cancelled"]);
    common::assert_sukses("POST", "/v1/corporate/orders/{corporate_order_id}/cancel");

    // Satu transaksi: pesanan Dibatalkan oleh HR dengan alasan pembatalan perusahaan; invoice berlaku Dibatalkan dengan
    // alasan pembatalan pesanan; tanpa invoice pengganti.
    assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
    assert_eq!(
        w.order_history(o.id).await.last().cloned(),
        Some((
            2,
            "cancelled".into(),
            Some("cancelled_by_company".into()),
            "corporate_admin".into()
        ))
    );
    assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
    assert_eq!(
        w.invoice_history(o.invoice).await.last().cloned(),
        Some((
            2,
            "cancelled".into(),
            Some("order_cancelled".into()),
            "corporate_admin".into()
        ))
    );
    assert_eq!(w.invoices_of(o.id).await, [o.invoice]);
    // Baris pesanan, harga terkunci, invoice dan barisnya, serta snapshot peserta tidak berubah (ADR-004, AC1).
    assert_eq!(w.transaction_rows(o.id).await, before);

    // E-09 pesanan dan E-08 invoice, bertenant perusahaan, tanpa nominal, rekening, nama, dan nomor invoice.
    let order_events = w.events_of(o.id).await;
    let invoice_events = w.events_of(o.invoice).await;
    assert_eq!(actions(&order_events), ["corporate_order_cancelled"]);
    assert_eq!(actions(&invoice_events), ["b2b_invoice_cancelled"]);
    let all: Vec<Value> = order_events
        .iter()
        .chain(&invoice_events)
        .cloned()
        .collect();
    let number: String = sqlx::query_scalar!(
        "SELECT invoice_number FROM app.b2b_invoice WHERE id = $1",
        o.invoice
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    audit_support::assert_corporate_events_clean(
        &all,
        &["e_09", "e_08"],
        Some(&c.client.to_string()),
        &[TEST_ACCOUNT, "2345", "1221000", &c.legal_name, &number],
    );
    let dump = order_events[0].to_string();
    assert!(
        dump.contains("awaiting_payment") && dump.contains("cancelled_by_company"),
        "{dump}"
    );
    let dump = invoice_events[0].to_string();
    assert!(
        dump.contains("issued") && dump.contains("order_cancelled"),
        "{dump}"
    );

    // AC9: daftar dan detail pesanan serta daftar dan detail invoice menampilkan Dibatalkan.
    let r = w.hr_get(&c.hr, ORDERS).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let row = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["corporate_order_id"] == json!(o.id.to_string()))
        .cloned()
        .unwrap();
    assert_eq!(row["status"], json!("cancelled"));
    let r = w
        .hr_get(&c.hr, &format!("{HR_INVOICES}/{}", o.invoice))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("cancelled"));
    let r = w.hr_get(&c.hr, HR_INVOICES).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["b2b_invoice_id"] == json!(o.invoice.to_string())
                && x["status"] == json!("cancelled"))
    );
    // Detail pesanan membawa paket asal untuk pesanan pengganti (AC2, KEPUTUSAN-1435).
    let r = w.hr_get(&c.hr, &format!("{ORDERS}/{}", o.id)).await;
    let offer: Uuid = sqlx::query_scalar!(
        "SELECT partner_service_offer_id FROM app.corporate_order WHERE id = $1",
        o.id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        r.json()["data"]["catalog_item_id"],
        json!(offer.to_string())
    );

    // AC5: kiriman ulang setelah berhasil dijawab pesanan yang sama tanpa efek dan tanpa event baru.
    let r = w.cancel(&c.hr, o.id).await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("cancelled"));
    assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
    assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
    assert_eq!(w.cancel_event_count(o).await, 2);
    assert_eq!(w.transaction_rows(o.id).await, before);
}

// trace: US-1920 AC5 (kiriman ganda bersamaan: satu pembatalan pesanan dan satu pembatalan invoice), KU-05
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_double_submissions_cancel_exactly_once() {
    let w = world().await;
    let c = w.company("active").await;
    let o = w.order(&c).await;
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let (addr, bearer, path) = (w.addr, w.hr_bearer(&c.hr), cancel_path(o.id));
        tasks.push(tokio::spawn(async move {
            common::request(addr, "POST", &path, &[&bearer]).await
        }));
    }
    for t in tasks {
        let r = t.await.unwrap();
        assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
        assert_eq!(r.json()["data"]["status"], json!("cancelled"));
    }
    assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
    assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
    assert_eq!(w.order_history(o.id).await.len(), 2);
    assert_eq!(w.invoice_history(o.invoice).await.len(), 2);
    assert_eq!(w.cancel_event_count(o).await, 2);
}

// trace: US-1920 AC3 (Lunas, Terjadwal, Selesai ditolak 3005 tanpa efek; tanpa refund di rilis ini, PT-63)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn orders_past_awaiting_payment_are_refused_with_3005_without_effects() {
    let w = world().await;
    let c = w.company("active").await;
    for path in [
        &["paid_awaiting_schedule"][..],
        &["paid_awaiting_schedule", "scheduled"][..],
        &["paid_awaiting_schedule", "scheduled", "completed"][..],
    ] {
        let o = w.order(&c).await;
        for to in path {
            w.advance_order(o.id, c.hr_account, to).await;
        }
        let (orders, invoices, rows) = (
            w.order_history(o.id).await,
            w.invoice_history(o.invoice).await,
            w.transaction_rows(o.id).await,
        );
        let r = w.cancel(&c.hr, o.id).await;
        assert_eq!(
            (r.status, rc(&r)),
            (409, "3005".into()),
            "{path:?}: {}",
            r.body
        );
        assert_eq!(w.order_history(o.id).await, orders, "{path:?}");
        assert_eq!(w.invoice_history(o.invoice).await, invoices, "{path:?}");
        assert_eq!(w.transaction_rows(o.id).await, rows, "{path:?}");
        assert_eq!(w.cancel_event_count(o).await, 0, "{path:?}");
    }
}

// trace: US-1920 AC4 (alokasi menunggu persetujuan atau Berlaku sebagian: 3133 tanpa efek), AC6 (rebutan dengan
// pencatatan alokasi: tepat satu pihak berhasil), KEPUTUSAN-1434, US-1910 AC3
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invoices_with_payment_allocations_are_never_cancelled() {
    let w = world_with_files().await;
    let c = w.company("active").await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let o = w.order(&c).await;
    let entry = w.effective_entry(&a, &b, 1_000_000, &c.legal_name).await;

    // Alokasi sebagian menunggu persetujuan.
    let r = w.allocate(&a, entry, o.invoice, 500_000).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let allocation = uuid(&r.json()["data"]["b2b_payment_allocation_ids"][0]);
    let rows = w.transaction_rows(o.id).await;
    let r = w.cancel(&c.hr, o.id).await;
    assert_eq!((r.status, rc(&r)), (409, "3133".into()), "{}", r.body);
    assert_eq!(w.order_state(o.id).await, ("awaiting_payment".into(), 1));
    assert_eq!(w.invoice_state(o.invoice).await, ("issued".into(), 1));

    // Alokasi sebagian disetujui (Berlaku): invoice tetap Terbit dan pesanan tetap Menunggu pembayaran, tetap ditolak.
    let r = w
        .admin_post(
            &b,
            &format!("{ALLOCATIONS}/{allocation}/decision"),
            &json!({"decision": "approve", "statement_checked": true,
                    "expected_status": "pending_approval", "expected_version": 1}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.invoice_state(o.invoice).await, ("issued".into(), 1));
    let r = w.cancel(&c.hr, o.id).await;
    assert_eq!((r.status, rc(&r)), (409, "3133".into()), "{}", r.body);
    assert_eq!(w.order_state(o.id).await, ("awaiting_payment".into(), 1));
    assert_eq!(w.invoice_state(o.invoice).await, ("issued".into(), 1));
    assert_eq!(w.transaction_rows(o.id).await, rows);
    assert_eq!(w.cancel_event_count(o).await, 0);

    // Rebutan pembatalan dengan pencatatan alokasi pada pesanan lain: pihak yang mengunci invoice lebih dulu menang;
    // tidak pernah keduanya (invoice Dibatalkan beralokasi atau pesanan Dibatalkan dengan uang masuk).
    for _ in 0..4 {
        let o = w.order(&c).await;
        let (addr, bearer, path) = (w.addr, w.hr_bearer(&c.hr), cancel_path(o.id));
        let cancel =
            tokio::spawn(async move { common::request(addr, "POST", &path, &[&bearer]).await });
        let alloc = w.allocate(&a, entry, o.invoice, 1_000).await;
        let cancel = cancel.await.unwrap();
        match (cancel.status, alloc.status) {
            (200, 409) => {
                assert_eq!(rc(&alloc), "3143", "{}", alloc.body);
                assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
                assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
            }
            (409, 201) => {
                assert_eq!(rc(&cancel), "3133", "{}", cancel.body);
                assert_eq!(w.order_state(o.id).await, ("awaiting_payment".into(), 1));
                assert_eq!(w.invoice_state(o.invoice).await, ("issued".into(), 1));
            }
            other => panic!(
                "hasil rebutan tidak sah {other:?}: {} | {}",
                cancel.body, alloc.body
            ),
        }
    }
}

// trace: US-1920 AC6 (invoice pengganti yang sudah terbit ikut dibatalkan; rebutan dengan pembatalan + pengganti oleh
// Keuangan: tepat satu pihak berhasil dan yang lain 3005 tanpa efek, atau pengganti lebih dulu lalu pembatalan
// mengikuti rantai), US-1909 AC2, KEPUTUSAN-1325
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancellation_follows_the_replacement_chain_and_races_finance_safely() {
    let w = world().await;
    let c = w.company("active").await;
    let finance = w.admin(&["finance"]).await;

    // Keuangan sudah menerbitkan invoice pengganti: pembatalan pesanan membatalkan invoice pengganti itu.
    let o = w.order(&c).await;
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{}/replacement", o.invoice),
            &json!({"reason_code": "company_data_correction"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let replacement = uuid(&r.json()["data"]["b2b_invoice_id"]);
    let r = w.cancel(&c.hr, o.id).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["invoice"]["b2b_invoice_id"],
        json!(replacement.to_string())
    );
    assert_eq!(r.json()["data"]["invoice"]["status"], json!("cancelled"));
    assert_eq!(
        w.invoice_history(o.invoice).await.last().cloned(),
        Some((
            2,
            "cancelled".into(),
            Some("company_data_correction".into()),
            "rs_admin".into()
        ))
    );
    assert_eq!(
        w.invoice_history(replacement).await.last().cloned(),
        Some((
            2,
            "cancelled".into(),
            Some("order_cancelled".into()),
            "corporate_admin".into()
        ))
    );
    assert_eq!(w.invoices_of(o.id).await.len(), 2);

    // Invoice pesanan yang sudah Dibatalkan tidak dapat diganti Keuangan (3005).
    let r = w
        .admin_post(
            &finance,
            &format!("{INVOICES}/{replacement}/replacement"),
            &json!({"reason_code": "other"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);

    // Rebutan bersamaan.
    for _ in 0..4 {
        let o = w.order(&c).await;
        let (addr, bearer, path) = (w.addr, w.hr_bearer(&c.hr), cancel_path(o.id));
        let cancel =
            tokio::spawn(async move { common::request(addr, "POST", &path, &[&bearer]).await });
        let replace = w
            .admin_post(
                &finance,
                &format!("{INVOICES}/{}/replacement", o.invoice),
                &json!({"reason_code": "other"}),
            )
            .await;
        let cancel = cancel.await.unwrap();
        match (cancel.status, replace.status) {
            (200, 409) => {
                assert_eq!(rc(&replace), "3005", "{}", replace.body);
                assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
                assert_eq!(w.invoices_of(o.id).await, [o.invoice]);
                assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
            }
            (409, 201) => {
                assert_eq!(rc(&cancel), "3005", "{}", cancel.body);
                assert_eq!(w.order_state(o.id).await, ("awaiting_payment".into(), 1));
                let invoices = w.invoices_of(o.id).await;
                assert_eq!(invoices.len(), 2);
                assert_eq!(w.invoice_state(invoices[1]).await, ("issued".into(), 1));
            }
            // Pengganti sudah ter-commit sebelum pembatalan membaca invoice berlaku: pembatalan mengikuti ujung
            // rantai dan membatalkan invoice pengganti itu (urutan berurutan di atas, AC6); tidak ada invoice ketiga.
            (200, 201) => {
                let invoices = w.invoices_of(o.id).await;
                assert_eq!(invoices.len(), 2);
                assert_eq!(invoices[0], o.invoice);
                assert_eq!(uuid(&replace.json()["data"]["b2b_invoice_id"]), invoices[1]);
                assert_eq!(
                    cancel.json()["data"]["invoice"]["b2b_invoice_id"],
                    json!(invoices[1].to_string()),
                    "{}",
                    cancel.body
                );
                assert_eq!(w.order_state(o.id).await, ("cancelled".into(), 2));
                assert_eq!(w.invoice_state(o.invoice).await, ("cancelled".into(), 2));
                assert_eq!(
                    w.invoice_history(invoices[1]).await.last().cloned(),
                    Some((
                        2,
                        "cancelled".into(),
                        Some("order_cancelled".into()),
                        "corporate_admin".into()
                    ))
                );
            }
            other => panic!(
                "hasil rebutan tidak sah {other:?}: {} | {}",
                cancel.body, replace.body
            ),
        }
    }
}

// trace: US-1920 AC7 (pesanan perusahaan lain 404 tanpa efek, KU-03, US-1904 AC3), AC8 (perusahaan belum Aktif,
// Nonaktif, terhapus; HR dicabut), realm lain 401
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_companies_inactive_companies_and_revoked_hr_change_nothing() {
    let w = world().await;
    let a = w.company("active").await;
    let b = w.company("active").await;
    let o = w.order(&a).await;
    let rows = w.transaction_rows(o.id).await;

    // AC7: HR perusahaan B dengan ID pesanan A = 404 yang sama dengan pesanan tidak ada.
    let r = w.cancel(&b.hr, o.id).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    common::assert_gagal("POST", "/v1/corporate/orders/{corporate_order_id}/cancel");
    let missing = w.cancel(&b.hr, new_id()).await;
    assert_eq!((missing.status, rc(&missing)), (404, "3001".into()));
    let r = common::request(
        w.addr,
        "POST",
        &format!("{ORDERS}/bukan-uuid/cancel"),
        &[&w.hr_bearer(&b.hr)],
    )
    .await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    assert_unchanged(&w, o, &rows).await;

    // Realm lain dan tanpa token = 401.
    for bearer in [
        format!(
            "Authorization: Bearer {}",
            token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &a.hr)
        ),
        w.admin_bearer(&w.admin(&["finance"]).await),
    ] {
        let r = common::request(w.addr, "POST", &cancel_path(o.id), &[&bearer]).await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
    let r = common::request(w.addr, "POST", &cancel_path(o.id), &[]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_unchanged(&w, o, &rows).await;

    // AC8: status perusahaan selain Aktif ditolak middleware (Menunggu verifikasi/Ditolak 403, Nonaktif 401 2004).
    for (status, code) in [
        ("pending_verification", 403),
        ("rejected", 403),
        ("inactive", 401),
    ] {
        sqlx::query!(
            "UPDATE app.corporate_client SET status = $2 WHERE id = $1",
            a.client,
            status
        )
        .execute(&w.app)
        .await
        .unwrap();
        let r = w.cancel(&a.hr, o.id).await;
        assert_eq!(r.status, code, "{status}: {}", r.body);
        if status == "inactive" {
            assert_eq!(rc(&r), "2004", "{}", r.body);
        }
        assert_unchanged(&w, o, &rows).await;
    }
    sqlx::query!(
        "UPDATE app.corporate_client SET status = 'active' WHERE id = $1",
        a.client
    )
    .execute(&w.app)
    .await
    .unwrap();

    // HR yang keanggotaannya dicabut = 401 tanpa efek.
    sqlx::query!(
        "UPDATE app.corporate_member SET deleted_at = now(), deleted_by = $2, delete_reason = 'uji pencabutan' \
          WHERE account_id = $1",
        a.hr_account,
        b.hr_account,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.cancel(&a.hr, o.id).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_unchanged(&w, o, &rows).await;
    let second = w.hr_of(&a).await;

    // Perusahaan terhapus lunak = 401 (keanggotaan tidak berlaku lagi) tanpa efek.
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), deleted_by = $2, delete_reason = 'uji penghapusan' \
          WHERE id = $1",
        a.client,
        b.hr_account,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.cancel(&second, o.id).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_unchanged(&w, o, &rows).await;
}
