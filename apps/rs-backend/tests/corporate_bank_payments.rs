//! US-1910 "Pencatatan mutasi bank dan pelunasan" (BR-141; T1 pembayaran ADR-015, audit ADR-009, berkas ADR-018,
//! migrasi ADR-008): catat mutasi + bukti transfer, persetujuan orang kedua, alokasi ke invoice, pelunasan, dan pembalik
//! lewat proses `api` lengkap (router produksi, resolver akun sungguhan) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan SeaweedFS efemeral (Docker). Tanpa variabel `RS_TEST_DB_*`
//! atau Docker test GAGAL (tidak dilewati). Data sintetis; rekening tujuan `TEST_ACCOUNT` adalah nomor dummy.
//!
//! Pesanan dan invoice dibuat langsung lewat SQL (pola `corporate_isolation.rs`): baris harga, margin, dan tarif rujukan
//! dihapus lunak sehingga berkas ini tidak meng-commit tarif PPN berlaku bersama (TD-380).
//!
//! Negatif yang dicakup: mutasi ganda `3140`, alokasi melebihi sisa mutasi `3141` dan sisa tagihan `3142` (Q2 = b),
//! invoice Lunas atau Dibatalkan `3143`, pembalik setelah pesanan terjadwal `3144` (Q3 = A), pembalik mutasi atau
//! pembatalan invoice dengan alokasi hidup `3145`, lintas perusahaan tanpa konfirmasi `3146` (Q5 = A), menyetujui
//! catatan sendiri `3147`, mutasi belum Berlaku `3005`, kunci permintaan dipakai ulang dengan isi lain `3006`, mutasi
//! atau invoice tidak dikenal `404`, persetujuan tanpa cek rekening koran dan penolakan tanpa alasan `422`, sub-peran
//! salah `403`, realm korporat `401`; audit E-08 tanpa nomor rekening lengkap.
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

const ENTRIES: &str = "/backoffice/v1/bank-statement-entries";
const SLOTS: &str = "/backoffice/v1/bank-transfer-proof-upload-slots";
const ALLOCATIONS: &str = "/backoffice/v1/payment-allocations";
const APPROVALS: &str = "/backoffice/v1/finance-approvals";
const INVOICES: &str = "/backoffice/v1/corporate-invoices";
/// Rekening dummy test (bukan rekening sungguhan; KEPUTUSAN-1324).
const TEST_ACCOUNT: &str = "0000012345";
/// Total invoice sintetis [`World::invoice`]: 10 peserta x Rp110.000 + PPN 11% sintetis.
const INVOICE_TOTAL: i64 = 1_221_000;

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    _sw: SeaweedFs,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

/// Perusahaan sintetis dengan satu HR (pembuat pesanan).
struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await;
    sw.create_other_buckets(&storage).await;
    let files = Arc::new(storage);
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

/// Tanggal kemarin menurut WIB (`YYYY-MM-DD`): tanggal valuta yang sah sepanjang hari.
fn yesterday_wib() -> String {
    let d = (files::now() + time::Duration::hours(7) - time::Duration::days(1)).date();
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

impl World {
    fn admin_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.admin_bearer(sub)], body).await
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.admin_bearer(sub)]).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-keu-{}", id.simple());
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
        let legal_name = format!("PT Bayar Sintetis {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Bayar No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-bayar-{}", random_hex(8));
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

    /// Pesanan Menunggu pembayaran dengan invoice Terbit Rp1.221.000; mengembalikan (pesanan, invoice).
    async fn invoice(&self, c: &Company) -> (Uuid, Uuid) {
        self.invoice_with(c, true).await
    }

    /// Seperti [`Self::invoice`]; `with_line = false` = invoice tanpa baris (data anomali, TD-800/TD-851).
    async fn invoice_with(&self, c: &Company, with_line: bool) -> (Uuid, Uuid) {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Bayar {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
            st,
            format!("lab_{}", random_hex(4)),
            format!("Paket Lab Bayar {}", random_hex(4)),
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
             VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture pembayaran')",
            price,
            offer,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture pembayaran')",
            margin,
            partner,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
             VALUES ($1, 'ppn', 1100, now(), now(), 'fixture pembayaran')",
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
             VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket Lab Bayar', 'Klinik Bayar', $7, 100000, $8, 'percent', 1000, \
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
        if with_line {
            sqlx::query!(
                "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                                   unit_price_idr, amount_idr) \
                 VALUES ($1, $2, $3, 1, 'Baris Paket Lab Bayar', 10, 110000, 1100000)",
                new_id(),
                c.hr_account,
                invoice,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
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
        (order, invoice)
    }

    /// Slot bukti transfer + unggah PNG sintetis seperti klien; mengembalikan ID slot.
    async fn proof(&self, finance: &str) -> String {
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

    /// Mencatat mutasi `amount` dari `payer` dengan referensi `reference`; mengembalikan respons.
    async fn record(&self, finance: &str, reference: &str, amount: i64, payer: &str) -> Resp {
        let slot = self.proof(finance).await;
        self.post(
            finance,
            ENTRIES,
            &json!({
                "value_date": yesterday_wib(),
                "bank_reference": reference,
                "amount_idr": amount,
                "payer_name": payer,
                "payer_account_last4": "0918",
                "transfer_note": "PELUNASAN UJI",
                "upload_slot_id": slot,
            }),
        )
        .await
    }

    /// Mutasi Berlaku: dicatat `recorder`, disetujui `approver`; mengembalikan ID mutasi.
    async fn effective_entry(
        &self,
        recorder: &str,
        approver: &str,
        amount: i64,
        payer: &str,
    ) -> Uuid {
        let r = self
            .record(recorder, &format!("MLN-{}", random_hex(5)), amount, payer)
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let entry = uuid(&r.json()["data"]["id"]);
        let r = self.decide_entry(approver, entry, &approve()).await;
        assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
        entry
    }

    /// Keputusan atas mutasi. Tanpa `expected_*` di `body`, langkah terkini dipakai (penyetuju yang melihat layar
    /// terbaru); test langkah basi mengisinya sendiri.
    async fn decide_entry(&self, sub: &str, entry: Uuid, body: &Value) -> Resp {
        let (status, version) = self.entry_step(entry).await;
        let body = reviewed(body, &status, version);
        self.post(sub, &format!("{ENTRIES}/{entry}/decision"), &body)
            .await
    }

    /// Status dan versi proyeksi mutasi (`("pending_approval", 1)` bila belum ada).
    async fn entry_step(&self, entry: Uuid) -> (String, i32) {
        sqlx::query!(
            "SELECT status, version FROM app.bank_statement_entry_state WHERE bank_statement_entry_id = $1",
            entry
        )
        .fetch_optional(&self.app)
        .await
        .unwrap()
        .map_or(("pending_approval".to_string(), 1), |r| (r.status, r.version))
    }

    /// Status dan versi proyeksi alokasi (`("pending_approval", 1)` bila belum ada).
    async fn allocation_step(&self, allocation: Uuid) -> (String, i32) {
        sqlx::query!(
            "SELECT status, version FROM app.b2b_payment_allocation_state WHERE b2b_payment_allocation_id = $1",
            allocation
        )
        .fetch_optional(&self.app)
        .await
        .unwrap()
        .map_or(("pending_approval".to_string(), 1), |r| (r.status, r.version))
    }

    /// Jumlah alokasi (semua status) dari mutasi `entry`.
    async fn allocations_of_entry(&self, entry: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.b2b_payment_allocation_state WHERE bank_statement_entry_id = $1"#,
            entry
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Jumlah alokasi (semua status) ke invoice `invoice`.
    async fn allocations_of_invoice(&self, invoice: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.b2b_payment_allocation_state WHERE b2b_invoice_id = $1"#,
            invoice
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn allocate(&self, sub: &str, entry: Uuid, body: &Value) -> Resp {
        self.post(sub, &format!("{ENTRIES}/{entry}/allocations"), body)
            .await
    }

    /// Keputusan atas alokasi; `expected_*` seperti [`World::decide_entry`].
    async fn decide_allocation(&self, sub: &str, allocation: Uuid, body: &Value) -> Resp {
        let (status, version) = self.allocation_step(allocation).await;
        let body = reviewed(body, &status, version);
        self.post(sub, &format!("{ALLOCATIONS}/{allocation}/decision"), &body)
            .await
    }

    /// Alokasi `amount` ke `invoice` dicatat `recorder` lalu disetujui `approver`; mengembalikan (ID, status invoice).
    async fn effective_allocation(
        &self,
        recorder: &str,
        approver: &str,
        entry: Uuid,
        invoice: Uuid,
        amount: i64,
    ) -> (Uuid, String) {
        let r = self
            .allocate(recorder, entry, &allocation(invoice, amount))
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let id = uuid(&r.json()["data"]["b2b_payment_allocation_ids"][0]);
        let r = self.decide_allocation(approver, id, &approve()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        (
            id,
            r.json()["data"]["invoice_status"]
                .as_str()
                .unwrap()
                .to_string(),
        )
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

    async fn order_status(&self, order: Uuid) -> String {
        sqlx::query_scalar!(
            "SELECT status FROM app.corporate_order_state WHERE corporate_order_id = $1",
            order
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Memajukan pesanan Lunas ke Terjadwal (langkah penjadwalan belum ada di rilis ini; disimulasikan lewat SQL).
    async fn schedule(&self, order: Uuid, actor: Uuid) {
        let v: i32 = sqlx::query_scalar!(
            "SELECT version FROM app.corporate_order_state WHERE corporate_order_id = $1",
            order
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, 'paid_awaiting_schedule', 'scheduled', 'corporate_admin', $4, $5)",
            new_id(),
            order,
            v + 1,
            actor,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.corporate_order_state SET status = 'scheduled', version = $2 WHERE corporate_order_id = $1",
            order,
            v + 1,
        )
        .execute(&self.app)
        .await
        .unwrap();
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

/// `body` dengan langkah yang ditinjau (`expected_status`, `expected_version`) bila belum diisi.
fn reviewed(body: &Value, status: &str, version: i32) -> Value {
    let mut b = body.clone();
    if b.get("expected_version").is_none() {
        b["expected_version"] = json!(version);
    }
    if b.get("expected_status").is_none() {
        let s = if status == "reversal_pending" {
            "reversal_pending"
        } else {
            "pending_approval"
        };
        b["expected_status"] = json!(s);
    }
    b
}

fn allocation(invoice: Uuid, amount: i64) -> Value {
    json!({
        "client_request_id": new_id().to_string(),
        "allocations": [{"b2b_invoice_id": invoice.to_string(), "amount_idr": amount}],
    })
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-1910 AC1, AC1a, AC2, AC3 (Q2 = b), AC4, AC6, AC8; KEPUTUSAN-1540, -1541, -1542, -1547; BR-141
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_records_approves_allocates_and_settles_an_invoice_with_audit() {
    let w = world().await;
    let c = w.company().await;
    let (order, invoice) = w.invoice(&c).await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let reference = format!("MLN-{}", random_hex(5));

    // Catat: menunggu persetujuan; detail tanpa nomor rekening lengkap.
    let r = w
        .record(&a, &reference, INVOICE_TOTAL + 500_000, &c.legal_name)
        .await;
    assert_eq!((r.status, rc(&r)), (201, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("pending_approval"));
    let entry = uuid(&r.json()["data"]["id"]);
    let r = w.get(&a, &format!("{ENTRIES}/{entry}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(TEST_ACCOUNT), "{}", r.body);

    // Transfer yang sama (rekening, tanggal valuta, referensi) tidak dapat dicatat dua kali: 3140.
    let r = w.record(&b, &reference, 1_000, "PT LAIN").await;
    assert_eq!((r.status, rc(&r)), (409, "3140".into()), "{}", r.body);

    // Mutasi belum Berlaku tidak dapat dialokasikan: 3005.
    let r = w.allocate(&a, entry, &allocation(invoice, 1_000)).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);

    // Pencatat tidak boleh menyetujui catatannya sendiri: 3147. Persetujuan tanpa cek rekening koran: 422.
    let r = w.decide_entry(&a, entry, &approve()).await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    let r = w
        .decide_entry(&b, entry, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    // Antrean persetujuan: catatan A tampil untuk B sebagai bukan miliknya.
    let r = w.get(&b, APPROVALS).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let item = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == json!(entry.to_string()))
        .cloned()
        .unwrap_or_else(|| panic!("mutasi tidak di antrean: {}", r.body));
    assert_eq!(item["requested_by_me"], json!(false));
    let r = w.decide_entry(&b, entry, &approve()).await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("effective"));

    // Pengaturan rekening tujuan: aktif, hanya 4 digit terakhir.
    let r = w.get(&a, "/backoffice/v1/bank-statement-settings").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["active"], json!(true), "{}", r.body);
    assert_eq!(
        r.json()["data"]["account_last4"],
        json!("2345"),
        "{}",
        r.body
    );
    assert!(!r.body.contains(TEST_ACCOUNT), "{}", r.body);
    // Ringkasan dan daftar mutasi (cari referensi): mutasi Berlaku tampil dengan sisa penuh.
    let r = w.get(&a, "/backoffice/v1/bank-statement-summary").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(
        r.json()["data"]["unallocated_idr"].as_i64().unwrap() >= INVOICE_TOTAL + 500_000,
        "{}",
        r.body
    );
    let r = w.get(&a, &format!("{ENTRIES}?q={reference}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{}", r.body);
    assert_eq!(
        items[0]["bank_statement_entry_id"],
        json!(entry.to_string())
    );
    assert_eq!(items[0]["unallocated_idr"], json!(INVOICE_TOTAL + 500_000));
    assert!(!r.body.contains(TEST_ACCOUNT), "{}", r.body);
    // Invoice yang dapat menerima alokasi (cari nama perusahaan): sisa tagihan penuh.
    let r = w
        .get(
            &a,
            &format!(
                "/backoffice/v1/allocatable-invoices?q={}",
                c.legal_name.replace(' ', "%20")
            ),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let open = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["b2b_invoice_id"] == json!(invoice.to_string()))
        .cloned()
        .unwrap_or_else(|| panic!("invoice tidak dapat dialokasikan: {}", r.body));
    assert_eq!(open["remaining_idr"], json!(INVOICE_TOTAL), "{open}");

    // Q2 = b: alokasi melebihi sisa tagihan ditolak 3142 tanpa efek.
    let r = w
        .allocate(&a, entry, &allocation(invoice, INVOICE_TOTAL + 1))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3142".into()), "{}", r.body);

    // Kurang bayar: alokasi pertama membuat invoice dibayar sebagian (tetap Terbit, ditandai).
    let (first, status) = w
        .effective_allocation(&a, &b, entry, invoice, 221_000)
        .await;
    assert_eq!(status, "issued");
    let r = w.get(&a, &format!("{INVOICES}/{invoice}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(
        (
            &d["paid_idr"],
            &d["outstanding_idr"],
            &d["payment_progress"]
        ),
        (
            &json!(221_000),
            &json!(INVOICE_TOTAL - 221_000),
            &json!("partially_paid")
        ),
        "{d}"
    );
    assert_eq!(w.order_status(order).await, "awaiting_payment");

    // Kiriman ulang dengan kunci dan isi yang sama: alokasi yang sama (replayed); isi lain: 3006.
    let body = allocation(invoice, INVOICE_TOTAL - 221_000);
    let r = w.allocate(&a, entry, &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["b2b_payment_allocation_ids"][0]);
    let r = w.allocate(&a, entry, &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["replayed"], json!(true));
    assert_eq!(
        uuid(&r.json()["data"]["b2b_payment_allocation_ids"][0]),
        second
    );
    let mut other = body.clone();
    other["allocations"][0]["amount_idr"] = json!(1_000);
    let r = w.allocate(&a, entry, &other).await;
    assert_eq!((r.status, rc(&r)), (409, "3006".into()), "{}", r.body);

    // Pelunasan: total alokasi Berlaku = total invoice -> Lunas; pesanan "Lunas, menunggu jadwal".
    let r = w.decide_allocation(&a, second, &approve()).await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    let r = w.decide_allocation(&b, second, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["invoice_status"], json!("paid"));
    assert_eq!(w.invoice_state(invoice).await.0, "paid");
    assert_eq!(w.order_status(order).await, "paid_awaiting_schedule");

    // Invoice Lunas tidak menerima alokasi lagi: 3143. Sisa Rp500.000 tetap di mutasi, ditandai perlu tindak lanjut.
    let r = w.allocate(&a, entry, &allocation(invoice, 1)).await;
    assert_eq!((r.status, rc(&r)), (409, "3143".into()), "{}", r.body);
    let r = w.get(&a, &format!("{ENTRIES}/{entry}")).await;
    let d = r.json()["data"]["entry"].clone();
    assert_eq!(d["unallocated_idr"], json!(500_000), "{d}");
    assert_eq!(d["allocation_state"], json!("needs_follow_up"), "{d}");

    // Daftar invoice Keuangan menampilkan jumlah dibayar (invoice baru, terbaru di atas).
    let r = w.get(&a, &format!("{INVOICES}?limit=100")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let row = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["b2b_invoice_id"] == json!(invoice.to_string()))
        .cloned()
        .unwrap_or_else(|| panic!("invoice tidak di daftar: {}", r.body));
    assert_eq!(row["paid_idr"], json!(INVOICE_TOTAL), "{row}");
    assert_eq!(row["pending_idr"], json!(0), "{row}");

    // Bukti transfer: hanya Keuangan; E-05 tercatat sebelum URL terbit.
    let r = w
        .post(
            &a,
            &format!("{ENTRIES}/{entry}/proof-download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["url"].as_str().is_some(), "{}", r.body);

    // Audit: E-08 untuk mutasi dan alokasi, alokasi bertenant perusahaan, tanpa nomor rekening lengkap.
    let entry_events = w.events_of(entry).await;
    assert_eq!(
        actions(&entry_events),
        [
            "bank_statement_entry_recorded",
            "bank_statement_entry_approved"
        ]
    );
    for id in [first, second] {
        let ev = w.events_of(id).await;
        assert_eq!(
            actions(&ev),
            [
                "b2b_payment_allocation_recorded",
                "b2b_payment_allocation_approved"
            ]
        );
        audit_support::assert_corporate_events_clean(
            &ev,
            &["e_08"],
            Some(&c.client.to_string()),
            &[TEST_ACCOUNT, &c.legal_name],
        );
    }
    for e in &entry_events {
        assert_eq!(e["event_code"], json!("e_08"), "{e}");
        assert!(!e.to_string().contains(TEST_ACCOUNT), "{e}");
        assert!(!e.to_string().contains(&c.legal_name), "{e}");
    }
    let inv_events = w.events_of(invoice).await;
    assert!(
        actions(&inv_events).contains(&"b2b_invoice_paid".to_string()),
        "{inv_events:?}"
    );
    assert_eq!(actions(&w.events_of(order).await), ["corporate_order_paid"]);

    // Bukti envelope jalur sukses (API-STANDARD §5); jalur pembalik di test pembalik.
    common::assert_sukses("GET", "/backoffice/v1/bank-statement-settings");
    common::assert_sukses("GET", "/backoffice/v1/bank-statement-summary");
    common::assert_sukses("POST", "/backoffice/v1/bank-transfer-proof-upload-slots");
    common::assert_sukses("GET", "/backoffice/v1/bank-statement-entries");
    common::assert_sukses("POST", "/backoffice/v1/bank-statement-entries");
    common::assert_sukses(
        "GET",
        "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/decision",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/allocations",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/proof-download-url",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/decision",
    );
    common::assert_sukses("GET", "/backoffice/v1/finance-approvals");
    common::assert_sukses("GET", "/backoffice/v1/allocatable-invoices");
    common::assert_sukses("GET", "/backoffice/v1/corporate-invoices/{b2b_invoice_id}");
}

// trace: TD-851 (pola KEPUTUSAN-1931): invoice Terbit tanpa baris tetap muncul di pencarian invoice untuk alokasi dan
// detailnya dapat dibuka Keuangan, dengan nama layanan dari harga terkunci pesanan; invoice berbaris tetap memakai
// deskripsi baris ke-1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_finds_and_opens_an_invoice_without_lines() {
    let w = world().await;
    let c = w.company().await;
    let (_, bare) = w.invoice_with(&c, false).await;
    let (_, lined) = w.invoice(&c).await;
    let a = w.admin(&["finance"]).await;

    let r = w
        .get(
            &a,
            &format!(
                "/backoffice/v1/allocatable-invoices?q={}",
                c.legal_name.replace(' ', "%20")
            ),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let find = |id: Uuid| {
        items
            .iter()
            .find(|i| i["b2b_invoice_id"] == json!(id.to_string()))
            .cloned()
            .unwrap_or_else(|| panic!("invoice {id} tidak tercantum: {}", r.body))
    };
    let open = find(bare);
    assert_eq!(open["service_name"], json!("Paket Lab Bayar"), "{open}");
    assert_eq!(open["remaining_idr"], json!(INVOICE_TOTAL), "{open}");
    assert_eq!(find(lined)["service_name"], json!("Baris Paket Lab Bayar"));

    let r = w.get(&a, &format!("{INVOICES}/{bare}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["service_name"], json!("Paket Lab Bayar"));
    let r = w.get(&a, &format!("{INVOICES}/{lined}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["service_name"],
        json!("Baris Paket Lab Bayar")
    );
    // Negatif: invoice yang tidak ada tetap 404.
    let r = w.get(&a, &format!("{INVOICES}/{}", new_id())).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
}

// trace: US-1910 AC1a, AC2; Q2 = b; KEPUTUSAN-1547 (negatif: melebihi mutasi, referensi tidak dikenal, Dibatalkan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn allocations_beyond_the_entry_or_to_unknown_or_closed_invoices_are_refused() {
    let w = world().await;
    let c = w.company().await;
    let (_, invoice) = w.invoice(&c).await;
    let (_, second) = w.invoice(&c).await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let entry = w.effective_entry(&a, &b, 1_000, &c.legal_name).await;

    // AC1a: total alokasi tidak pernah melebihi sisa mutasi (satu baris atau gabungan).
    let r = w.allocate(&a, entry, &allocation(invoice, 1_500)).await;
    assert_eq!((r.status, rc(&r)), (409, "3141".into()), "{}", r.body);
    let r = w
        .allocate(
            &a,
            entry,
            &json!({
                "client_request_id": new_id().to_string(),
                "allocations": [
                    {"b2b_invoice_id": invoice.to_string(), "amount_idr": 600},
                    {"b2b_invoice_id": second.to_string(), "amount_idr": 600},
                ],
            }),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3141".into()), "{}", r.body);
    // Nominal nol/negatif, invoice ganda, dan daftar kosong: 422 per field.
    for bad in [
        json!([{"b2b_invoice_id": invoice.to_string(), "amount_idr": 0}]),
        json!([{"b2b_invoice_id": invoice.to_string(), "amount_idr": -5}]),
        json!([]),
        json!([
            {"b2b_invoice_id": invoice.to_string(), "amount_idr": 1},
            {"b2b_invoice_id": invoice.to_string(), "amount_idr": 1}
        ]),
    ] {
        let r = w
            .allocate(
                &a,
                entry,
                &json!({"client_request_id": new_id().to_string(), "allocations": bad}),
            )
            .await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
    }
    // Referensi tidak dikenal: mutasi atau invoice yang tidak ada 404 tanpa efek.
    let r = w.allocate(&a, new_id(), &allocation(invoice, 100)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    let r = w.allocate(&a, entry, &allocation(new_id(), 100)).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
    let r = w.get(&a, &format!("{ENTRIES}/{}", new_id())).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w.decide_allocation(&b, new_id(), &approve()).await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Alokasi hidup menahan pembatalan invoice (3145); invoice Dibatalkan tidak menerima alokasi (3143).
    let r = w.allocate(&a, entry, &allocation(invoice, 400)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w
        .post(
            &a,
            &format!("{INVOICES}/{invoice}/replacement"),
            &json!({"reason_code": "other"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3145".into()), "{}", r.body);
    assert_eq!(w.invoice_state(invoice).await, ("issued".into(), 1));
    sqlx::query!(
        "INSERT INTO app.b2b_invoice_status_event \
             (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 2, 'issued', 'cancelled', 'other', 'corporate_admin', $3, $4)",
        new_id(),
        second,
        c.hr_account,
        new_id(),
    )
    .execute(&w.app)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.b2b_invoice_state SET status = 'cancelled', version = 2 WHERE b2b_invoice_id = $1",
        second,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.allocate(&a, entry, &allocation(second, 100)).await;
    assert_eq!((r.status, rc(&r)), (409, "3143".into()), "{}", r.body);

    // Penolakan wajib alasan (422); ditolak dengan alasan: final, nominal kembali tersedia.
    let pending: Uuid = sqlx::query_scalar!(
        "SELECT b2b_payment_allocation_id FROM app.b2b_payment_allocation_state \
          WHERE bank_statement_entry_id = $1 AND status = 'pending_approval'",
        entry
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let r = w
        .decide_allocation(&b, pending, &json!({"decision": "reject"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .decide_allocation(
            &b,
            pending,
            &json!({"decision": "reject", "reason_code": "data_mismatch"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("rejected"));
    let r = w.decide_allocation(&b, pending, &approve()).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let r = w.allocate(&a, entry, &allocation(invoice, 1_000)).await;
    assert_eq!(r.status, 201, "{}", r.body);
}

// trace: US-1910 AC6, AC7, AC8; KEPUTUSAN-1540, -1545 (negatif: peran salah, realm lain)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_records_and_finance_or_super_admin_approves() {
    let w = world().await;
    let c = w.company().await;
    let finance = w.admin(&["finance"]).await;
    let r = w
        .record(
            &finance,
            &format!("MLN-{}", random_hex(5)),
            50_000,
            &c.legal_name,
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let entry = uuid(&r.json()["data"]["id"]);

    // Sub-peran selain Keuangan tidak mencatat, mengalokasikan, atau membuka bukti: 403. Super Admin juga (AC8).
    for roles in [&["super_admin"][..], &["verifier", "customer_service"][..]] {
        let sub = w.admin(roles).await;
        for (method, path) in [
            ("POST", SLOTS.to_string()),
            ("GET", ENTRIES.to_string()),
            ("GET", format!("{ENTRIES}/{entry}")),
            ("POST", format!("{ENTRIES}/{entry}/allocations")),
            ("POST", format!("{ENTRIES}/{entry}/proof-download-url")),
        ] {
            let r = if method == "GET" {
                w.get(&sub, &path).await
            } else {
                w.post(&sub, &path, &json!({})).await
            };
            assert_eq!(r.status, 403, "{roles:?} {method} {path}: {}", r.body);
        }
    }
    // Verifikator/CS tidak dapat menyetujui: 403.
    let cs = w.admin(&["customer_service"]).await;
    let r = w.decide_entry(&cs, entry, &approve()).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w.get(&cs, APPROVALS).await;
    assert_eq!(r.status, 403, "{}", r.body);
    // HR realm korporat: 401.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &c.hr)
    );
    let r = common::request(w.addr, "GET", ENTRIES, &[&hr]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    // Super Admin boleh menjadi orang kedua (KEPUTUSAN-1540).
    let sa = w.admin(&["super_admin"]).await;
    let r = w.decide_entry(&sa, entry, &approve()).await;
    assert_eq!((r.status, rc(&r)), (200, "0000".into()), "{}", r.body);
    assert!(
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.b2b_payment_allocation WHERE bank_statement_entry_id = $1"#,
            entry
        )
        .fetch_one(&w.app)
        .await
        .unwrap()
            == 0
    );
}

// trace: US-1910 Q5 = A (Telegram 2026-12-07); KEPUTUSAN-1550 (lintas perusahaan dengan konfirmasi, audit)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cross_company_allocation_needs_an_acknowledgement_recorded_in_audit() {
    let w = world().await;
    let (c1, c2) = (w.company().await, w.company().await);
    let (_, inv1) = w.invoice(&c1).await;
    let (_, inv2) = w.invoice(&c2).await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);

    // Pengirim = perusahaan invoice (bentuk badan usaha dan huruf diabaikan): tanpa konfirmasi.
    let payer = c1.legal_name.to_uppercase().replace("PT ", "");
    let entry = w.effective_entry(&a, &b, 10_000, &payer).await;
    let r = w.allocate(&a, entry, &allocation(inv1, 1_000)).await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Mutasi perusahaan 1 ke invoice perusahaan 2: 3146 tanpa konfirmasi, tanpa efek.
    let r = w.allocate(&a, entry, &allocation(inv2, 1_000)).await;
    assert_eq!((r.status, rc(&r)), (409, "3146".into()), "{}", r.body);
    // Dua perusahaan dalam satu kiriman juga perlu konfirmasi.
    let both = json!({
        "client_request_id": new_id().to_string(),
        "allocations": [
            {"b2b_invoice_id": inv1.to_string(), "amount_idr": 500},
            {"b2b_invoice_id": inv2.to_string(), "amount_idr": 500},
        ],
    });
    let r = w.allocate(&a, entry, &both).await;
    assert_eq!((r.status, rc(&r)), (409, "3146".into()), "{}", r.body);
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.b2b_payment_allocation WHERE b2b_invoice_id = $1"#,
        inv2
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 0);

    // Dengan konfirmasi: tercatat, kolom konfirmasi benar, dan audit memuat konfirmasinya.
    let mut body = allocation(inv2, 1_000);
    body["cross_company_acknowledged"] = json!(true);
    let r = w.allocate(&a, entry, &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let id = uuid(&r.json()["data"]["b2b_payment_allocation_ids"][0]);
    let ack: bool = sqlx::query_scalar!(
        "SELECT cross_company_acknowledged FROM app.b2b_payment_allocation WHERE id = $1",
        id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(ack);
    let ev = w.events_of(id).await;
    assert_eq!(ev.len(), 1);
    assert_eq!(ev[0]["tenant_id"], json!(c2.client.to_string()));
    assert!(
        ev[0].to_string().contains("cross_company_acknowledged"),
        "{}",
        ev[0]
    );
    audit_support::assert_corporate_events_clean(
        &ev,
        &["e_08"],
        Some(&c2.client.to_string()),
        &[TEST_ACCOUNT, &c1.legal_name, &c2.legal_name],
    );
}

// trace: US-1910 AC5, AC7; Q3 = A (Telegram 2026-12-07); KEPUTUSAN-1549 (pembalik setelah Lunas, negatif terjadwal)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reversals_reopen_a_paid_invoice_only_until_the_order_is_scheduled() {
    let w = world().await;
    let c = w.company().await;
    let (order, invoice) = w.invoice(&c).await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let entry = w
        .effective_entry(&a, &b, INVOICE_TOTAL, &c.legal_name)
        .await;
    let (alloc, status) = w
        .effective_allocation(&a, &b, entry, invoice, INVOICE_TOTAL)
        .await;
    assert_eq!(status, "paid");

    // Mutasi dengan alokasi hidup tidak dapat dibalik: 3145.
    let r = w
        .post(
            &a,
            &format!("{ENTRIES}/{entry}/reversal"),
            &json!({"reason_code": "wrong_entry_data"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3145".into()), "{}", r.body);

    // Pembalik alokasi invoice Lunas selama pesanan "Lunas, menunggu jadwal": diminta, ditolak (alasan wajib), diminta
    // lagi, disetujui orang kedua -> invoice Terbit, pesanan Menunggu pembayaran.
    let reverse = |id: Uuid| format!("{ALLOCATIONS}/{id}/reversal");
    let r = w
        .post(
            &a,
            &reverse(alloc),
            &json!({"reason_code": "wrong_invoice"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("reversal_pending"));
    let r = w
        .post(
            &a,
            &reverse(alloc),
            &json!({"reason_code": "wrong_invoice"}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    let r = w
        .decide_allocation(&b, alloc, &json!({"decision": "reject"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .decide_allocation(
            &b,
            alloc,
            &json!({"decision": "reject", "reason_code": "other"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("effective"));
    assert_eq!(w.invoice_state(invoice).await.0, "paid");
    let r = w
        .post(
            &a,
            &reverse(alloc),
            &json!({"reason_code": "wrong_invoice"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.decide_allocation(&a, alloc, &approve()).await;
    assert_eq!((r.status, rc(&r)), (409, "3147".into()), "{}", r.body);
    let r = w.decide_allocation(&b, alloc, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        (
            &r.json()["data"]["status"],
            &r.json()["data"]["invoice_status"]
        ),
        (&json!("reversed"), &json!("issued"))
    );
    assert_eq!(w.invoice_state(invoice).await.0, "issued");
    assert_eq!(w.order_status(order).await, "awaiting_payment");
    let inv_actions = actions(&w.events_of(invoice).await);
    assert!(
        inv_actions.ends_with(&[
            "b2b_invoice_paid".to_string(),
            "b2b_invoice_payment_reversed".to_string()
        ]),
        "{inv_actions:?}"
    );
    let order_actions = actions(&w.events_of(order).await);
    assert!(
        order_actions.ends_with(&[
            "corporate_order_paid".to_string(),
            "corporate_order_payment_reversed".to_string()
        ]),
        "{order_actions:?}"
    );

    // Dilunasi lagi, lalu pesanan terjadwal: pembalik ditolak 3144 tanpa efek.
    let (again, status) = w
        .effective_allocation(&a, &b, entry, invoice, INVOICE_TOTAL)
        .await;
    assert_eq!(status, "paid");
    w.schedule(order, c.hr_account).await;
    let r = w
        .post(&a, &reverse(again), &json!({"reason_code": "wrong_amount"}))
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3144".into()), "{}", r.body);
    assert_eq!(w.invoice_state(invoice).await.0, "paid");

    // Mutasi tanpa alokasi hidup dapat dibalik lewat orang kedua.
    let other = w.effective_entry(&a, &b, 5_000, &c.legal_name).await;
    let r = w
        .post(
            &a,
            &format!("{ENTRIES}/{other}/reversal"),
            &json!({"reason_code": "wrong_entry_data"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.decide_entry(&b, other, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("reversed"));
    let r = w.allocate(&a, other, &allocation(invoice, 1)).await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);

    common::assert_sukses(
        "POST",
        "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/reversal",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/reversal",
    );
}

// trace: BLOKIR-1 review keamanan US-1910 (keputusan terikat pada langkah yang ditinjau): "Setujui"/"Tolak" basi dari
// tab lama atau kiriman ulang sesudah pembalik diminta ditolak 3005 tanpa efek dan tanpa event, untuk mutasi dan alokasi.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_decisions_after_a_reversal_request_are_refused_without_events() {
    let w = world().await;
    let c = w.company().await;
    let (_, invoice) = w.invoice(&c).await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);
    let stale_approve = json!({
        "decision": "approve", "statement_checked": true,
        "expected_status": "pending_approval", "expected_version": 1,
    });
    let stale_reject = json!({
        "decision": "reject", "reason_code": "other",
        "expected_status": "pending_approval", "expected_version": 1,
    });

    // Mutasi: disetujui (v2), lalu pembalik diminta (v3). Keputusan atas langkah v1 tidak menyentuh pembalik.
    let entry = w.effective_entry(&a, &b, 5_000, &c.legal_name).await;
    let r = w
        .post(
            &a,
            &format!("{ENTRIES}/{entry}/reversal"),
            &json!({"reason_code": "wrong_entry_data"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let before = w.events_of(entry).await.len();
    for body in [&stale_approve, &stale_reject] {
        let r = w.decide_entry(&b, entry, body).await;
        assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    }
    // Status benar tetapi versi lama juga ditolak.
    let r = w
        .decide_entry(
            &b,
            entry,
            &json!({"decision": "approve", "expected_status": "reversal_pending", "expected_version": 2}),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    assert_eq!(
        w.entry_step(entry).await,
        ("reversal_pending".to_string(), 3)
    );
    assert_eq!(w.events_of(entry).await.len(), before);
    // Keputusan atas langkah yang benar berlaku.
    let r = w.decide_entry(&b, entry, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("reversed"));

    // Alokasi: disetujui (v2), lalu pembalik diminta (v3).
    let entry = w.effective_entry(&a, &b, 5_000, &c.legal_name).await;
    let (alloc, _) = w.effective_allocation(&a, &b, entry, invoice, 1_000).await;
    let r = w
        .post(
            &a,
            &format!("{ALLOCATIONS}/{alloc}/reversal"),
            &json!({"reason_code": "wrong_amount"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let before = w.events_of(alloc).await.len();
    for body in [&stale_approve, &stale_reject] {
        let r = w.decide_allocation(&b, alloc, body).await;
        assert_eq!((r.status, rc(&r)), (409, "3005".into()), "{}", r.body);
    }
    assert_eq!(
        w.allocation_step(alloc).await,
        ("reversal_pending".to_string(), 3)
    );
    assert_eq!(w.events_of(alloc).await.len(), before);
    // Tanpa langkah yang ditinjau: badan tidak sah (422), bukan keputusan atas langkah terkini.
    let r = w
        .post(
            &b,
            &format!("{ALLOCATIONS}/{alloc}/decision"),
            &json!({"decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w.decide_allocation(&b, alloc, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], json!("reversed"));
}

// trace: review US-1910 (kunci baris dan batas di bawah kiriman bersamaan): dua alokasi bersamaan yang bersama-sama
// melebihi sisa mutasi atau sisa invoice: tepat satu berhasil, yang lain 3141/3142; kunci permintaan yang sama dikirim
// bersamaan menghasilkan satu alokasi (yang lain jawaban ulang).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_allocations_never_exceed_the_entry_or_the_invoice() {
    let w = world().await;
    let c = w.company().await;
    let (a, b) = (w.admin(&["finance"]).await, w.admin(&["finance"]).await);

    // Sisa mutasi: mutasi Rp1.000, dua alokasi Rp600 ke dua invoice berbeda.
    let (_, inv1) = w.invoice(&c).await;
    let (_, inv2) = w.invoice(&c).await;
    let entry = w.effective_entry(&a, &b, 1_000, &c.legal_name).await;
    let (b1, b2) = (allocation(inv1, 600), allocation(inv2, 600));
    let (r1, r2) = tokio::join!(w.allocate(&a, entry, &b1), w.allocate(&a, entry, &b2));
    let mut codes = [(r1.status, rc(&r1)), (r2.status, rc(&r2))];
    codes.sort();
    assert_eq!(
        codes,
        [(201, "0000".into()), (409, "3141".into())],
        "{} | {}",
        r1.body,
        r2.body
    );
    assert_eq!(w.allocations_of_entry(entry).await, 1);

    // Sisa invoice: dua mutasi besar, dua alokasi sebesar total ke invoice yang sama.
    let (_, inv3) = w.invoice(&c).await;
    let e1 = w
        .effective_entry(&a, &b, INVOICE_TOTAL, &c.legal_name)
        .await;
    let e2 = w
        .effective_entry(&a, &b, INVOICE_TOTAL, &c.legal_name)
        .await;
    let (b1, b2) = (
        allocation(inv3, INVOICE_TOTAL),
        allocation(inv3, INVOICE_TOTAL),
    );
    let (r1, r2) = tokio::join!(w.allocate(&a, e1, &b1), w.allocate(&a, e2, &b2));
    let mut codes = [(r1.status, rc(&r1)), (r2.status, rc(&r2))];
    codes.sort();
    assert_eq!(
        codes,
        [(201, "0000".into()), (409, "3142".into())],
        "{} | {}",
        r1.body,
        r2.body
    );
    assert_eq!(w.allocations_of_invoice(inv3).await, 1);

    // Kunci permintaan sama, dikirim bersamaan: satu alokasi; yang lain jawaban ulang berisi ID yang sama.
    let (_, inv4) = w.invoice(&c).await;
    let e3 = w.effective_entry(&a, &b, 10_000, &c.legal_name).await;
    let body = allocation(inv4, 2_500);
    let (r1, r2) = tokio::join!(w.allocate(&a, e3, &body), w.allocate(&a, e3, &body));
    assert_eq!(
        (r1.status, r2.status),
        (201, 201),
        "{} | {}",
        r1.body,
        r2.body
    );
    let replayed = [&r1, &r2]
        .iter()
        .filter(|r| r.json()["data"]["replayed"] == json!(true))
        .count();
    assert_eq!(replayed, 1, "{} | {}", r1.body, r2.body);
    assert_eq!(
        r1.json()["data"]["b2b_payment_allocation_ids"],
        r2.json()["data"]["b2b_payment_allocation_ids"]
    );
    assert_eq!(w.allocations_of_entry(e3).await, 1);
}
