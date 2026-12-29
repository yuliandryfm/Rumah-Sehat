//! TD-1942 (sisa TD-1602, TD-1400): tindak lanjut Keuangan di Back Office atas refund pasien dan kewajiban rekanan
//! (US-808 AC2, AC4, AC5; AB-32, AB-35; KEPUTUSAN-2029; T1 refund dan kewajiban rekanan, ADR-015, ADR-004, ADR-005)
//! lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//! Tanpa variabel `RS_TEST_DB_*` test GAGAL. Refund dibuat lewat pembatalan pasien sungguhan (`cancel-paid`) atas
//! pesanan "Terkonfirmasi" yang ditulis langsung lewat tabel (fixture `payment_refund_cancellation`); "Gagal" dan
//! "Perlu dicek" dari mesin refund sungguhan (`SimulatedRefundGateway`, `flag_stale_refunds`). Semua test serial
//! (`SERIAL`): sapuan PB-19 bekerja atas semua refund di database bersama.
//!
//! Positif: antrean butuh tindakan (Gagal dan Perlu dicek, paling lama dulu, cursor) dengan aksi sah per baris; proses
//! ulang Gagal → Diproses (E-08, kiriman ulang tanpa efek); transfer manual Perlu dicek → Berhasil dengan rujukan bukti
//! (riwayat `rs_admin`, pasien diberi tahu, E-08 tanpa isi rujukan, kiriman ulang tanpa efek); kewajiban rekanan
//! Terbuka → Selesai dengan rujukan bukti (E-08, kiriman ulang tanpa efek, daftar Selesai).
//! Negatif: sub-peran selain Keuangan `403`, token pasien/korporat dan tanpa token `401`; proses ulang refund yang bukan
//! Gagal (Diproses sejak dibuat, Perlu dicek) `3005`; transfer manual atas Gagal `3005`, atas refund yang pernah dikirim
//! ke payment gateway `3232` (juga ditolak penjaga DB), nominal berbeda, rujukan kosong/berspasi/menyerupai nomor
//! rekening `422`, rujukan lain sesudah dicatat `3005`; kewajiban tanpa rujukan `422`, rujukan lain sesudah Selesai
//! `3005`; ID tidak ada atau bukan UUID `404`; parameter tidak dikenal `422`.
//! TD-1800: pembalik tanpa riwayat status; kewajiban yang sudah dibalik tidak dapat ditandai Selesai (`3005` dan
//! penjaga DB); penerbitan tanpa rujukan pengganti sesudah dibalik ditolak; kedua arah berurutan di bawah kunci proyeksi.
//! TD-2740 (keputusan owner P1/P2 2026-12-28): Keuangan membalik langsung kewajiban Terbuka; kewajiban Selesai hanya
//! lewat pengajuan Keuangan beralasan (terenkripsi, tanpa isi di audit) yang disetujui Super Admin lain (pemisahan tugas
//! di aplikasi `3235` dan DB); satu kewajiban pengganti per kewajiban yang dibalik (`3236` dan UQ parsial) dan penerbitan
//! ulang hanya sekali per refund dan rekanan: pengganti yang dibalik (Terbuka langsung, Selesai lewat persetujuan) tidak
//! dapat diganti lagi (`3236` dan `ck_partner_obligation_reissue_once`); semua langkah E-08; pelunasan dan pembalikan lewat API berurutan di kunci proyeksi (TD-2780 butir 1 dan 3).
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
use crypto::{
    CryptoError, GeneratedDek, KeyEncryptionKey, Keyring, KeyringConfig, SecretBytes, System,
    secret_bytes,
};
use foundation::{Clock, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::payment::api::{
    RefundStep, SimulatedRefund, SimulatedRefundGateway, execute_refund, flag_stale_refunds,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

const BOOK: &str = "/patient/v1/clinic-lab-registrations";
const REFUNDS: &str = "/backoffice/v1/refunds";
const OBLIGATIONS: &str = "/backoffice/v1/partner-obligations";
const SERVICE_IDR: i64 = 110_000;
const PARTNER_IDR: i64 = 100_000;
const MARGIN_IDR: i64 = 10_000;
const FEE_IDR: i64 = 4_000;

/// Semua test berjalan satu per satu (lihat dokumentasi berkas).
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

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

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Karakter alfabet nomor pesanan dan kode (tanpa I, L, O, U).
fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn now() -> OffsetDateTime {
    SystemClock.now()
}

/// Satu baris riwayat status refund: (versi, dari, ke, jenis pelaku, alasan, rujukan bukti).
type HistoryRow = (
    i32,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
);

struct Order {
    id: Uuid,
    account: Uuid,
    partner: Uuid,
    token: String,
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    owner: PgPool,
    relay: PgPool,
}

/// KEK uji (bentuk produksi = OpenBao Transit, diuji di `crates/crypto/tests`).
struct TestKek;

impl KeyEncryptionKey for TestKek {
    async fn generate_dek(&self) -> Result<GeneratedDek, CryptoError> {
        let mut dek = vec![0u8; crypto::DEK_LEN];
        crypto::fill_random(&mut dek)?;
        let hex: String = dek.iter().map(|b| format!("{b:02x}")).collect();
        Ok(GeneratedDek {
            plaintext: secret_bytes(dek),
            wrapped: Sensitive::new(format!("uji:{hex}")),
            kek_ref: "uji-kek:v1".to_string(),
        })
    }

    async fn unwrap_dek(&self, wrapped: &str, kek_ref: &str) -> Result<SecretBytes, CryptoError> {
        if kek_ref != "uji-kek:v1" {
            return Err(CryptoError::KekMismatch);
        }
        let hex = wrapped
            .strip_prefix("uji:")
            .ok_or(CryptoError::MalformedWrappedKey)?;
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| CryptoError::MalformedWrappedKey)?;
        Ok(secret_bytes(bytes))
    }
}

async fn world() -> World {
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
    .with_obligation_correction(Arc::new(
        Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::new(SystemClock) as Arc<dyn Clock>,
        )
        .unwrap(),
    ));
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

impl World {
    #[allow(clippy::too_many_arguments)] // satu baris riwayat status lengkap
    async fn event(
        &self,
        order: Uuid,
        version: i32,
        from: Option<&str>,
        to: &str,
        actor: &str,
        account: Option<Uuid>,
        partner: Option<Uuid>,
    ) {
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
                actor_partner_id, correlation_id) \
             VALUES ($1, $2, 'clinic_registration', $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(new_id())
        .bind(order)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(actor)
        .bind(account)
        .bind(partner)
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

    /// Pasien baru dengan satu pendaftaran klinik "Terkonfirmasi" berjadwal `start`: harga terkunci (harga rekanan
    /// 100.000 + margin 10% + biaya VA 4.000), percobaan, penerimaan, dan tangkapan dana yang sungguhan.
    async fn order(&self, start: OffsetDateTime) -> Order {
        // PostgreSQL menyimpan mikrodetik: jadwal dipotong supaya perbandingan dengan jawaban API tepat.
        let start = start
            .replace_nanosecond(start.nanosecond() / 1_000 * 1_000)
            .unwrap();
        let (account, patient, recipient, partner, service_type, offer, id) = (
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
            new_id(),
        );
        let sub = format!("pasien-batal-{}", random_hex(8));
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
             VALUES ($1, $2, true, 'Pasien Batal Sintetis', DATE '1990-01-01', 'female')",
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
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 8', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Klinik Batal {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
        )
        .bind(service_type)
        .bind(format!("batal_{}", random_hex(6)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
             VALUES ($1, $2, $3, true)",
        )
        .bind(offer)
        .bind(partner)
        .bind(service_type)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                            partner_id, client_request_id) \
             VALUES ($1, $2, $3, 'clinic_registration', $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(account)
        .bind(format!("RS-050101-{}", random_code(6)))
        .bind(patient)
        .bind(recipient)
        .bind(partner)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        self.event(
            id,
            1,
            None,
            "awaiting_payment",
            "patient",
            Some(account),
            None,
        )
        .await;
        sqlx::query(
            "INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
                                          partner_service_external_id, partner_slot_external_id, service_name_snapshot, \
                                          scheduled_start_at, scheduled_end_at, time_zone, check_in_code) \
             VALUES ($1, $2, 'clinic_registration', $3, $4, 'svc-umum', $5, 'Pemeriksaan umum', $6, $7, \
                     'Asia/Jakarta', $8)",
        )
        .bind(new_id())
        .bind(id)
        .bind(partner)
        .bind(offer)
        .bind(format!("slot-{}", random_hex(4)))
        .bind(start)
        .bind(start + Duration::minutes(30))
        .bind(random_code(8))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.inventory_hold (id, expires_at, hold_kind, patient_order_id, partner_id, \
                                             partner_slot_external_id, quantity, partner_hold_ref) \
             VALUES ($1, now() + interval '2 hours', 'partner_slot', $2, $3, $4, 1, $5)",
        )
        .bind(new_id())
        .bind(id)
        .bind(partner)
        .bind(format!("slot-{}", random_hex(4)))
        .bind(format!("hold-{}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();

        // Harga, margin, dan tarif (kelas berlaku-mulai: hanya role migrasi), lalu salinan harga pemesanan.
        let (price, rule, fee) = (new_id(), new_id(), new_id());
        let code = format!("VIRTUAL_ACCOUNT_BATAL{}", random_code(6));
        sqlx::query(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from) \
             VALUES ($1, $2, $3, 1, 1, TIMESTAMPTZ '2000-01-01 00:00:00+00')",
        )
        .bind(price)
        .bind(offer)
        .bind(PARTNER_IDR)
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
        sqlx::query(
            "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
                 effective_from) \
             VALUES ($1, 'patient', $2, 'Fixture', 'none', 'patient', TIMESTAMPTZ '2999-01-01 00:00:00+00')",
        )
        .bind(fee)
        .bind(&code)
        .execute(&self.owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, \
                 partner_service_price_id, margin_rule_id, margin_type, margin_percent_bp, unit_partner_price_idr, \
                 unit_margin_idr, unit_price_idr, tax_pending) \
             VALUES ($1, $2, $3, $4, $5, 'percent', 1000, $6, $7, $8, true)",
        )
        .bind(new_id())
        .bind(id)
        .bind(offer)
        .bind(price)
        .bind(rule)
        .bind(PARTNER_IDR)
        .bind(MARGIN_IDR)
        .bind(SERVICE_IDR)
        .execute(&self.owner)
        .await
        .unwrap();

        {
            let (lock, attempt, receipt) = (new_id(), new_id(), new_id());
            let total = SERVICE_IDR + FEE_IDR;
            sqlx::query(
                "INSERT INTO app.order_price_lock (id, created_at, created_by, patient_order_id, \
                     partner_service_price_id, margin_rule_id, margin_type, margin_percent_bp, \
                     service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, \
                     payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, \
                     total_idr) \
                 VALUES ($1, COALESCE($2, now()), $3, $4, $5, $6, 'percent', 1000, $7, $8, $9, 0, $10, $11, $12, $7, \
                         $13)",
            )
            .bind(lock)
            .bind(None::<OffsetDateTime>)
            .bind(account)
            .bind(id)
            .bind(price)
            .bind(rule)
            .bind(PARTNER_IDR)
            .bind(MARGIN_IDR)
            .bind(SERVICE_IDR)
            .bind(fee)
            .bind(&code)
            .bind(FEE_IDR)
            .bind(total)
            .execute(&self.owner)
            .await
            .unwrap();
            // Salinan PB-01 harga terkunci (DD A8.8, TD-1608) seperti jalur pembayaran: nilai yang berlaku saat dikunci.
            sqlx::query(
                "INSERT INTO app.order_parameter_snapshot (id, created_by, order_price_lock_id, \
                     business_parameter_id, param_code, scope_key, value_number, unit) \
                 SELECT $1, $2, l.id, p.id, p.param_code, p.scope_key, p.value_number, p.unit \
                   FROM app.order_price_lock l JOIN app.patient_order o ON o.id = l.patient_order_id \
                   JOIN LATERAL (SELECT b.id, b.param_code, b.scope_key, b.value_number, b.unit \
                                   FROM app.business_parameter b \
                                  WHERE b.param_code = 'pb_01' AND b.scope_key = o.order_kind \
                                    AND b.deleted_at IS NULL AND b.effective_from <= l.created_at \
                                  ORDER BY b.effective_from DESC LIMIT 1) p ON true \
                  WHERE l.id = $3",
            )
            .bind(new_id())
            .bind(account)
            .bind(lock)
            .execute(&self.owner)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, \
                     idempotency_key, gateway_provider, gateway_order_ref, payment_method_code, amount_idr, \
                     due_minutes, expires_at) \
                 VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                         'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 1, \
                         now() + interval '1 second')",
            )
            .bind(attempt)
            .bind(account)
            .bind(id)
            .bind(lock)
            .bind(new_id())
            .bind(random_code(6))
            .bind(&code)
            .bind(total)
            .execute(&self.owner)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, \
                     received_at, outcome) VALUES ($1, $2, $3, $4, now(), 'captured')",
            )
            .bind(receipt)
            .bind(attempt)
            .bind(id)
            .bind(total)
            .execute(&self.owner)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, \
                     amount_idr) VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(new_id())
            .bind(id)
            .bind(receipt)
            .bind(attempt)
            .bind(total)
            .execute(&self.owner)
            .await
            .unwrap();
            self.event(
                id,
                2,
                Some("awaiting_payment"),
                "confirmed",
                "system",
                None,
                None,
            )
            .await;
        }
        Order {
            id,
            account,
            partner,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
        }
    }

    /// Pasien membatalkan pesanan yang sudah dibayar (nominal sesuai syarat) dan mengembalikan refund RF-01-nya.
    async fn cancelled_with_refund(&self) -> (Order, Uuid) {
        let o = self.order(now() + Duration::hours(72)).await;
        let r = common::request_json(
            self.addr,
            "POST",
            &format!("{BOOK}/{}/cancel-paid", o.id),
            &[&format!("Authorization: Bearer {}", o.token)],
            &json!({ "accepted_refund_idr": SERVICE_IDR }),
        )
        .await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let refund: Uuid =
            sqlx::query_scalar("SELECT id FROM app.refund WHERE patient_order_id = $1")
                .bind(o.id)
                .fetch_one(&self.app)
                .await
                .unwrap();
        (o, refund)
    }

    /// Refund "Gagal" lewat penyedia tiruan yang menolak.
    async fn failed_refund(&self) -> (Order, Uuid) {
        let (o, refund) = self.cancelled_with_refund().await;
        let gateway = SimulatedRefundGateway::new(vec![SimulatedRefund::Fail]);
        assert_eq!(
            execute_refund(&self.app, &SystemClock, &gateway, refund)
                .await
                .unwrap(),
            RefundStep::Failed
        );
        (o, refund)
    }

    /// Semua refund "Diproses" menjadi "Perlu dicek" (PB-19 lewat, jam 49 jam ke depan).
    async fn flag_all(&self) {
        let late = FixedClock::new(now() + Duration::hours(49));
        flag_stale_refunds(&self.app, &late, 1_000).await.unwrap();
    }

    async fn refund_state(&self, refund: Uuid) -> (String, i32) {
        sqlx::query_as("SELECT status, version FROM app.refund_state WHERE refund_id = $1")
            .bind(refund)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn refund_history(&self, refund: Uuid) -> Vec<HistoryRow> {
        sqlx::query_as(
            "SELECT version, from_status, to_status, actor_type, reason_code, evidence_reference \
               FROM app.refund_status_event WHERE refund_id = $1 ORDER BY version",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn obligation(&self, refund: Uuid) -> (Uuid, String) {
        sqlx::query_as(
            "SELECT o.id, s.status FROM app.partner_obligation o \
               JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id WHERE o.refund_id = $1",
        )
        .bind(refund)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Notifikasi pasien di kotak notifikasi atas pesanan `order` (kejadian refund), urut waktu.
    async fn refund_notices(&self, order: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type FROM app.in_app_notification \
              WHERE target_id = $1 AND event_type LIKE 'refund_%' ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles` dan akses semua aplikasi; mengembalikan header otorisasi.
    async fn admin(&self, roles: &[&str]) -> String {
        self.admin_with_id(roles).await.0
    }

    /// Seperti [`World::admin`], beserta ID akunnya.
    async fn admin_with_id(&self, roles: &[&str]) -> (String, Uuid) {
        let id = new_id();
        let sub = format!("uji-refund-keuangan-{}", id.simple());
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
        (
            format!(
                "Authorization: Bearer {}",
                token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
            ),
            id,
        )
    }

    async fn get(&self, auth: Option<&str>, path: &str) -> Resp {
        let headers: Vec<&str> = auth.into_iter().collect();
        let r = common::request(self.addr, "GET", path, &headers).await;
        common::assert_envelope("GET", path.split('?').next().unwrap_or(path), &r);
        r
    }

    async fn post(&self, auth: Option<&str>, path: &str, body: Option<&Value>) -> Resp {
        let headers: Vec<&str> = auth.into_iter().collect();
        let r = match body {
            Some(b) => common::request_json(self.addr, "POST", path, &headers, b).await,
            None => common::request(self.addr, "POST", path, &headers).await,
        };
        common::assert_envelope("POST", path, &r);
        r
    }

    /// Baris antrean refund `refund` (menelusuri semua halaman `query`), bila ada.
    async fn find_action(&self, auth: &str, query: &str, refund: Uuid) -> Option<Value> {
        self.find_in(auth, REFUNDS, query, "refund_id", refund)
            .await
    }

    async fn find_obligation(&self, auth: &str, query: &str, id: Uuid) -> Option<Value> {
        self.find_in(auth, OBLIGATIONS, query, "partner_obligation_id", id)
            .await
    }

    async fn find_in(
        &self,
        auth: &str,
        base: &str,
        query: &str,
        key: &str,
        id: Uuid,
    ) -> Option<Value> {
        let mut cursor: Option<String> = None;
        let mut seen = std::collections::HashSet::new();
        loop {
            let mut path = format!("{base}?limit=100{query}");
            if let Some(c) = &cursor {
                path.push_str(&format!("&cursor={c}"));
            }
            let r = self.get(Some(auth), &path).await;
            assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
            let data = r.json()["data"].clone();
            for item in data["items"].as_array().unwrap() {
                let item_id = item[key].as_str().unwrap().to_string();
                assert!(
                    seen.insert(item_id.clone()),
                    "duplikat antarhalaman {item_id}"
                );
                if item_id == id.hyphenated().to_string() {
                    return Some(item.clone());
                }
            }
            if data["has_more"] != true {
                return None;
            }
            cursor = data["next_cursor"].as_str().map(str::to_owned);
        }
    }
}

fn action_of<'a>(events: &'a [Value], action: &str) -> &'a Value {
    events
        .iter()
        .find(|e| e["action_name"] == action)
        .unwrap_or_else(|| panic!("event {action} tidak ada: {events:?}"))
}

fn action_count(events: &[Value], action: &str) -> usize {
    events.iter().filter(|e| e["action_name"] == action).count()
}

// trace: US-808 AC2 (Gagal masuk antrean Keuangan dan dapat diproses ulang), AB-32, AB-35 ("Perlu dicek" tidak
// dieksekusi ulang), ADR-015 butir 6 (kunci idempotensi refund tetap), TD-1942 (antrean butuh tindakan, requeue ganda
// idempoten, E-08)
#[tokio::test]
async fn finance_sees_the_action_queue_and_requeues_a_failed_refund_once() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let (o, failed) = w.failed_refund().await;
    let (_o2, fresh) = w.cancelled_with_refund().await;

    // Antrean bawaan memuat Gagal; Diproses tidak tampil.
    let item = w
        .find_action(&finance, "", failed)
        .await
        .expect("Gagal di antrean");
    common::assert_sukses("GET", "/backoffice/v1/refunds");
    assert_eq!(item["status"], "failed", "{item}");
    assert_eq!(item["refund_case"], "rf_01");
    assert_eq!(item["amount_idr"], SERVICE_IDR);
    assert_eq!(item["reason_code"], "refund_rejected");
    assert_eq!(item["sent_to_provider"], true);
    assert_eq!(item["requeue_allowed"], true);
    assert_eq!(item["manual_transfer_allowed"], false);
    assert_eq!(item["partner_obligation"]["amount_idr"], PARTNER_IDR);
    assert_eq!(item["partner_obligation"]["status"], "open");
    assert!(
        item["order"]["order_number"]
            .as_str()
            .unwrap()
            .starts_with("RS-")
    );
    let text = item.to_string();
    for forbidden in ["Pasien Batal Sintetis", "@example.com", "care_recipient"] {
        assert!(!text.contains(forbidden), "{forbidden}: {text}");
    }
    assert!(w.find_action(&finance, "", fresh).await.is_none());
    assert!(
        w.find_action(&finance, "&status=needs_review", failed)
            .await
            .is_none()
    );
    assert!(
        w.find_action(&finance, "&status=failed", failed)
            .await
            .is_some()
    );

    // Proses ulang: Diproses oleh Keuangan, alasan finance_requeue, E-08.
    let path = format!("{REFUNDS}/{failed}/requeue");
    let r = w.post(Some(&finance), &path, None).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/refunds/{refund_id}/requeue");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "processing", "{d}");
    assert_eq!(d["replayed"], false);
    assert_eq!(w.refund_state(failed).await, ("processing".to_string(), 3));
    let history = w.refund_history(failed).await;
    assert_eq!(
        history.last().unwrap(),
        &(
            3,
            Some("failed".to_string()),
            "processing".to_string(),
            "rs_admin".to_string(),
            Some("finance_requeue".to_string()),
            None
        )
    );

    // Kiriman ulang (klik ganda): jawaban sama, tanpa riwayat atau event baru.
    let again = w.post(Some(&finance), &path, None).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["status"], "processing");
    assert_eq!(again.json()["data"]["replayed"], true);
    assert_eq!(w.refund_history(failed).await.len(), 3);
    let events = w.events_of(failed).await;
    assert_eq!(action_count(&events, "refund_requeued"), 1);
    let e = action_of(&events, "refund_requeued");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    assert!(w.find_action(&finance, "", failed).await.is_none());

    // Refund Diproses sejak dibuat (tidak pernah Gagal): 3005 tanpa efek.
    let r = w
        .post(Some(&finance), &format!("{REFUNDS}/{fresh}/requeue"), None)
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.refund_state(fresh).await, ("processing".to_string(), 1));

    // AB-35: "Perlu dicek" tidak dapat diproses ulang.
    w.flag_all().await;
    assert_eq!(w.refund_state(fresh).await.0, "needs_review");
    let r = w
        .post(Some(&finance), &format!("{REFUNDS}/{fresh}/requeue"), None)
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.refund_state(fresh).await, ("needs_review".to_string(), 2));

    // Tidak ada atau bukan UUID: 404.
    for id in [new_id().hyphenated().to_string(), "bukan-uuid".to_string()] {
        let r = w
            .post(Some(&finance), &format!("{REFUNDS}/{id}/requeue"), None)
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }
}

// trace: TD-1942, KEPUTUSAN-2029 (Keuangan mengembalikan dana manual sebelum adaptor DOKU), PRD §3.6 ("Perlu dicek →
// Berhasil" saat status diketahui), AB-35 (refund yang pernah dikirim ke penyedia tidak dicatat manual), US-808 AC4,
// TD-1603 (pasien diberi tahu), ADR-005 (rujukan bukti bukan nomor rekening; E-08 tanpa isinya), ADR-004 (baris
// riwayat baru, bukan UPDATE)
#[tokio::test]
async fn finance_records_a_manual_transfer_only_for_needs_review_refunds_never_sent_to_the_provider()
 {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let (o, manual) = w.cancelled_with_refund().await;
    let (_o2, sent) = w.cancelled_with_refund().await;
    let timeout = SimulatedRefundGateway::new(vec![SimulatedRefund::Timeout]);
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &timeout, sent)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    let (_o3, failed) = w.failed_refund().await;
    w.flag_all().await;
    assert_eq!(
        w.refund_state(manual).await,
        ("needs_review".to_string(), 2)
    );
    assert_eq!(w.refund_state(sent).await.0, "needs_review");

    let item = w
        .find_action(&finance, "&status=needs_review", manual)
        .await
        .expect("Perlu dicek di antrean");
    assert_eq!(item["reason_code"], "pb_19_elapsed");
    assert_eq!(
        (
            &item["sent_to_provider"],
            &item["manual_transfer_allowed"],
            &item["requeue_allowed"]
        ),
        (&json!(false), &json!(true), &json!(false))
    );
    let item = w.find_action(&finance, "", sent).await.unwrap();
    assert_eq!(
        (&item["sent_to_provider"], &item["manual_transfer_allowed"]),
        (&json!(true), &json!(false))
    );

    let body = |evidence: &str, amount: i64| json!({ "evidence_reference": evidence, "transferred_amount_idr": amount });
    let path = format!("{REFUNDS}/{manual}/manual-transfer");

    // Sudah dikirim ke payment gateway: 3232 tanpa efek.
    let r = w
        .post(
            Some(&finance),
            &format!("{REFUNDS}/{sent}/manual-transfer"),
            Some(&body("TRF-270305-0001", SERVICE_IDR)),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3232"), "{}", r.body);
    assert_eq!(w.refund_state(sent).await.0, "needs_review");
    // Gagal: 3005 (hanya Perlu dicek; Gagal diproses ulang).
    let r = w
        .post(
            Some(&finance),
            &format!("{REFUNDS}/{failed}/manual-transfer"),
            Some(&body("TRF-270305-0002", SERVICE_IDR)),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // Isian tidak valid: 422 tanpa efek.
    for (b, field, code) in [
        (
            body("TRF-270305-0003", SERVICE_IDR + FEE_IDR),
            "transferred_amount_idr",
            "amount_mismatch",
        ),
        (
            body("TRF-270305-0003", 1),
            "transferred_amount_idr",
            "amount_mismatch",
        ),
        (
            body("1234567890123", SERVICE_IDR),
            "evidence_reference",
            "account_number_like",
        ),
        (
            body("REK-0123456789", SERVICE_IDR),
            "evidence_reference",
            "account_number_like",
        ),
        (
            body("TRF 0003", SERVICE_IDR),
            "evidence_reference",
            "invalid_format",
        ),
        (body("   ", SERVICE_IDR), "evidence_reference", "required"),
        (
            json!({ "evidence_reference": "TRF-1" }),
            "$body",
            "invalid_format",
        ),
        (
            json!({ "evidence_reference": "TRF-1", "transferred_amount_idr": SERVICE_IDR, "account_number": "1" }),
            "$body",
            "invalid_format",
        ),
    ] {
        let r = w.post(Some(&finance), &path, Some(&b)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{b}: {}",
            r.body
        );
        let errors = r.json()["metadata"]["errors"].clone();
        assert_eq!(errors[0]["field"], field, "{b}: {errors}");
        assert_eq!(errors[0]["code"], code, "{b}: {errors}");
    }
    assert_eq!(
        w.refund_state(manual).await,
        ("needs_review".to_string(), 2)
    );

    // Dicatat: Berhasil oleh Keuangan dengan rujukan bukti di baris riwayat baru.
    let r = w
        .post(
            Some(&finance),
            &path,
            Some(&body(" TRF-270305-0042 ", SERVICE_IDR)),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/refunds/{refund_id}/manual-transfer");
    let d = r.json()["data"].clone();
    assert_eq!(
        (&d["status"], &d["replayed"]),
        (&json!("succeeded"), &json!(false)),
        "{d}"
    );
    assert_eq!(w.refund_state(manual).await, ("succeeded".to_string(), 3));
    assert_eq!(
        w.refund_history(manual).await.last().unwrap(),
        &(
            3,
            Some("needs_review".to_string()),
            "succeeded".to_string(),
            "rs_admin".to_string(),
            Some("finance_manual_transfer".to_string()),
            Some("TRF-270305-0042".to_string())
        )
    );
    // Pasien sudah diberi tahu saat refund dibuat (TD-1801) dan kini diberi tahu refund berhasil; tampilan pasien
    // "succeeded".
    assert_eq!(
        w.refund_notices(o.id).await,
        vec![
            (o.account, "refund_created".to_string()),
            (o.account, "refund_succeeded".to_string())
        ]
    );
    let detail = common::request(
        w.addr,
        "GET",
        &format!("{BOOK}/{}", o.id),
        &[&format!("Authorization: Bearer {}", o.token)],
    )
    .await;
    assert_eq!(
        detail.json()["data"]["refund"]["status"],
        "succeeded",
        "{}",
        detail.body
    );
    // E-08 lengkap tanpa isi rujukan bukti.
    let events = w.events_of(manual).await;
    let e = action_of(&events, "refund_manual_transfer_recorded");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    assert!(!e.to_string().contains("TRF-270305-0042"), "{e}");
    assert!(e.to_string().contains("evidence_reference"), "{e}");

    // Kiriman ulang dengan rujukan sama: tanpa efek; rujukan lain: 3005.
    let again = w
        .post(
            Some(&finance),
            &path,
            Some(&body("TRF-270305-0042", SERVICE_IDR)),
        )
        .await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["replayed"], true);
    let other = w
        .post(
            Some(&finance),
            &path,
            Some(&body("TRF-270305-0043", SERVICE_IDR)),
        )
        .await;
    assert_eq!(
        (other.status, rc(&other).as_str()),
        (409, "3005"),
        "{}",
        other.body
    );
    assert_eq!(w.refund_history(manual).await.len(), 3);
    assert_eq!(
        action_count(
            &w.events_of(manual).await,
            "refund_manual_transfer_recorded"
        ),
        1
    );
    assert_eq!(
        w.refund_notices(o.id).await.len(),
        2,
        "kiriman ulang tidak menambah pemberitahuan"
    );
    assert!(w.find_action(&finance, "", manual).await.is_none());

    // Penjaga DB (pertahanan berlapis, role runtime): transfer manual atas refund yang pernah dikirim, rujukan tanpa
    // alasan transfer manual, dan transfer manual oleh sistem ditolak.
    let correlation = new_id();
    for (label, sql, refund) in [
        (
            "dispatched",
            "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, \
                 evidence_reference, actor_type, actor_account_id, correlation_id) \
             SELECT $1, $2, s.version + 1, 'needs_review', 'succeeded', 'finance_manual_transfer', 'TRF-1', \
                    'rs_admin', (SELECT id FROM app.account WHERE account_type = 'rs_admin' LIMIT 1), $3 \
               FROM app.refund_state s WHERE s.refund_id = $2",
            sent,
        ),
        (
            "evidence_without_reason",
            "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, \
                 evidence_reference, actor_type, correlation_id) \
             SELECT $1, $2, s.version + 1, 'needs_review', 'failed', 'provider_confirmed', 'TRF-1', 'system', $3 \
               FROM app.refund_state s WHERE s.refund_id = $2",
            sent,
        ),
        (
            "manual_by_system",
            "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, reason_code, \
                 evidence_reference, actor_type, correlation_id) \
             SELECT $1, $2, s.version + 1, 'needs_review', 'succeeded', 'finance_manual_transfer', 'TRF-1', \
                    'system', $3 \
               FROM app.refund_state s WHERE s.refund_id = $2",
            sent,
        ),
    ] {
        let e = sqlx::query(sql)
            .bind(new_id())
            .bind(refund)
            .bind(correlation)
            .execute(&w.app)
            .await
            .expect_err(label);
        let db = e
            .as_database_error()
            .unwrap_or_else(|| panic!("{label}: {e}"));
        assert_eq!(db.code().as_deref(), Some("23514"), "{label}: {db:?}");
    }
    assert_eq!(w.refund_state(sent).await.0, "needs_review");
}

// trace: US-808 AC5 (Keuangan menandai kewajiban rekanan "Selesai" dengan rujukan bukti; tanpa rujukan ditolak; E-08),
// AB-35, AC3 (kewajiban Terbuka tampil di daftar Keuangan), ADR-005, TD-1942
#[tokio::test]
async fn finance_settles_a_partner_obligation_with_evidence() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let (o, refund) = w.cancelled_with_refund().await;
    let (obligation, status) = w.obligation(refund).await;
    assert_eq!(status, "open");

    let item = w
        .find_obligation(&finance, "", obligation)
        .await
        .expect("kewajiban Terbuka di daftar bawaan");
    common::assert_sukses("GET", "/backoffice/v1/partner-obligations");
    assert_eq!(item["status"], "open", "{item}");
    assert_eq!(item["amount_idr"], PARTNER_IDR);
    assert_eq!(item["liability_group"], "patient_cancellation");
    assert_eq!(item["refund_id"], refund.hyphenated().to_string());
    assert_eq!(item["refund_status"], "processing");
    assert_eq!(item["partner_id"], o.partner.hyphenated().to_string());
    assert!(item["evidence_reference"].is_null());
    assert!(
        w.find_obligation(&finance, "&status=settled", obligation)
            .await
            .is_none()
    );

    let path = format!("{OBLIGATIONS}/{obligation}/settlement");
    // Tanpa rujukan bukti atau rujukan tidak sah: 422 tanpa efek.
    for (b, field, code) in [
        (json!({}), "$body", "invalid_format"),
        (
            json!({ "evidence_reference": "" }),
            "evidence_reference",
            "required",
        ),
        (
            json!({ "evidence_reference": "PLN 1" }),
            "evidence_reference",
            "invalid_format",
        ),
        (
            json!({ "evidence_reference": "0123456789" }),
            "evidence_reference",
            "account_number_like",
        ),
    ] {
        let r = w.post(Some(&finance), &path, Some(&b)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{b}: {}",
            r.body
        );
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], field, "{b}");
        assert_eq!(r.json()["metadata"]["errors"][0]["code"], code, "{b}");
    }
    assert_eq!(w.obligation(refund).await.1, "open");

    let r = w
        .post(
            Some(&finance),
            &path,
            Some(&json!({ "evidence_reference": "PLN-270310-0007" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-obligations/{partner_obligation_id}/settlement",
    );
    let d = r.json()["data"].clone();
    assert_eq!(
        (&d["status"], &d["replayed"]),
        (&json!("settled"), &json!(false)),
        "{d}"
    );
    assert_eq!(w.obligation(refund).await.1, "settled");
    let (actor, evidence): (String, Option<String>) = sqlx::query_as(
        "SELECT actor_type, evidence_reference FROM app.partner_obligation_status_event \
          WHERE partner_obligation_id = $1 AND version = 2",
    )
    .bind(obligation)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (actor.as_str(), evidence.as_deref()),
        ("rs_admin", Some("PLN-270310-0007"))
    );
    let events = w.events_of(obligation).await;
    let e = action_of(&events, "partner_obligation_settled");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    assert!(!e.to_string().contains("PLN-270310-0007"), "{e}");

    let item = w
        .find_obligation(&finance, "&status=settled", obligation)
        .await
        .expect("kewajiban Selesai");
    assert_eq!(item["evidence_reference"], "PLN-270310-0007");
    assert!(w.find_obligation(&finance, "", obligation).await.is_none());

    // Kiriman ulang dengan rujukan sama: tanpa efek; rujukan lain: 3005; tidak ada / bukan UUID: 404.
    let again = w
        .post(
            Some(&finance),
            &path,
            Some(&json!({ "evidence_reference": "PLN-270310-0007" })),
        )
        .await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["replayed"], true);
    let other = w
        .post(
            Some(&finance),
            &path,
            Some(&json!({ "evidence_reference": "PLN-270310-0008" })),
        )
        .await;
    assert_eq!(
        (other.status, rc(&other).as_str()),
        (409, "3005"),
        "{}",
        other.body
    );
    assert_eq!(
        action_count(&w.events_of(obligation).await, "partner_obligation_settled"),
        1
    );
    for id in [new_id().hyphenated().to_string(), "x".to_string()] {
        let r = w
            .post(
                Some(&finance),
                &format!("{OBLIGATIONS}/{id}/settlement"),
                Some(&json!({ "evidence_reference": "PLN-1" })),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }
}

/// Constraint yang menolak `res` (galat database); panik bila berhasil atau bukan galat database.
fn refused_by(label: &str, res: Result<sqlx::postgres::PgQueryResult, sqlx::Error>) -> String {
    let e = res.expect_err(label);
    let db = e
        .as_database_error()
        .unwrap_or_else(|| panic!("{label}: {e}"));
    db.constraint()
        .map(str::to_string)
        .unwrap_or_else(|| panic!("{label}: tanpa constraint: {db:?}"))
}

/// Baris pembalik kewajiban `obligation` (menyalin refund, rekanan, kelompok penanggung, dan nominal; ADR-004).
async fn reverse_obligation(
    conn: &mut sqlx::PgConnection,
    obligation: Uuid,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, \
                                             reverses_partner_obligation_id) \
         SELECT $1, o.refund_id, o.partner_id, o.liability_group, o.amount_idr, o.id \
           FROM app.partner_obligation o WHERE o.id = $2",
    )
    .bind(new_id())
    .bind(obligation)
    .execute(conn)
    .await
}

/// Baris riwayat "Selesai" versi 2 untuk kewajiban `obligation` oleh sistem, langsung ke tabel (melewati aplikasi).
async fn settle_row(
    conn: &mut sqlx::PgConnection,
    obligation: Uuid,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, \
             to_status, evidence_reference, actor_type, correlation_id) \
         VALUES ($1, $2, 2, 'open', 'settled', 'PLN-UJI-1', 'system', $3)",
    )
    .bind(new_id())
    .bind(obligation)
    .bind(new_id())
    .execute(conn)
    .await
}

// trace: TD-1800 (alur koreksi kewajiban rekanan: pembalik langsung hanya atas kewajiban Terbuka, pembalik tanpa
// riwayat status, kewajiban yang sudah dibalik tidak dapat ditandai Selesai, penerbitan tanpa rujukan pengganti sesudah
// dibalik ditolak; kedua arah berurutan di bawah kunci proyeksi), ADR-004, ADR-015 butir 6, DD A14.11-A14.13
#[tokio::test]
async fn reversed_obligations_stay_closed_and_settled_obligations_cannot_be_reversed() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let mut conn = w.app.acquire().await.unwrap();

    // Pembalik atas kewajiban Terbuka diterima; kewajiban asal hilang dari daftar Keuangan.
    let (_, refund) = w.cancelled_with_refund().await;
    let (reversed, status) = w.obligation(refund).await;
    assert_eq!(status, "open");
    reverse_obligation(&mut conn, reversed).await.unwrap();
    let reversal: Uuid = sqlx::query_scalar(
        "SELECT id FROM app.partner_obligation WHERE reverses_partner_obligation_id = $1",
    )
    .bind(reversed)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(w.find_obligation(&finance, "", reversed).await.is_none());

    // NEG: Keuangan menandai kewajiban yang sudah dibalik Selesai = 3005 tanpa efek; penjaga DB juga menolak.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{reversed}/settlement"),
            Some(&json!({ "evidence_reference": "PLN-UJI-1" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(
        refused_by(
            "Selesai sesudah dibalik",
            settle_row(&mut conn, reversed).await
        ),
        "ck_partner_obligation_status_event_reversed"
    );
    assert_eq!(w.obligation(refund).await.1, "open");
    assert_eq!(
        action_count(&w.events_of(reversed).await, "partner_obligation_settled"),
        0
    );
    // NEG: pembalik tidak punya riwayat status maupun proyeksi.
    assert_eq!(
        refused_by(
            "riwayat untuk baris pembalik",
            sqlx::query(
                "INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, \
                     to_status, actor_type, correlation_id) VALUES ($1, $2, 1, NULL, 'open', 'system', $3)",
            )
            .bind(new_id())
            .bind(reversal)
            .bind(new_id())
            .execute(&mut *conn)
            .await,
        ),
        "ck_partner_obligation_status_event_reversal_row"
    );
    let states: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.partner_obligation_state WHERE partner_obligation_id = $1",
    )
    .bind(reversal)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(states, 0);
    // NEG: penerbitan ulang kewajiban untuk refund dan rekanan yang sama ditolak dengan galat jelas (bawaan aman).
    assert_eq!(
        refused_by(
            "penerbitan ulang sesudah dibalik",
            sqlx::query(
                "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
                 SELECT $1, o.refund_id, o.partner_id, o.liability_group, o.amount_idr \
                   FROM app.partner_obligation o WHERE o.id = $2",
            )
            .bind(new_id())
            .bind(reversed)
            .execute(&mut *conn)
            .await,
        ),
        "ck_partner_obligation_reissue_after_reversal"
    );
    // NEG: pembalik kedua tetap ditolak UQ parsial.
    assert_eq!(
        refused_by(
            "pembalik kedua",
            reverse_obligation(&mut conn, reversed).await
        ),
        "uqp_partner_obligation_reverses_partner_obligation_id"
    );

    // NEG: kewajiban yang sudah Selesai (lewat Keuangan) tidak dapat dibalik.
    let (_, refund) = w.cancelled_with_refund().await;
    let (settled, _) = w.obligation(refund).await;
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{settled}/settlement"),
            Some(&json!({ "evidence_reference": "PLN-UJI-2" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        refused_by(
            "pembalik atas kewajiban Selesai tanpa pengajuan disetujui",
            reverse_obligation(&mut conn, settled).await
        ),
        "ck_partner_obligation_reversal_approved"
    );
    drop(conn);

    // Kunci: pembalik yang belum di-commit menahan pelunasan; sesudah commit pelunasan ditolak.
    let (_, refund) = w.cancelled_with_refund().await;
    let (racing, _) = w.obligation(refund).await;
    let mut first = w.app.begin().await.unwrap();
    reverse_obligation(&mut first, racing).await.unwrap();
    let app = w.app.clone();
    let waiting = tokio::spawn(async move {
        let mut c = app.acquire().await.unwrap();
        settle_row(&mut c, racing).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!waiting.is_finished(), "pelunasan menunggu kunci pembalik");
    first.commit().await.unwrap();
    assert_eq!(
        refused_by(
            "pelunasan sesudah pembalik di-commit",
            waiting.await.unwrap()
        ),
        "ck_partner_obligation_status_event_reversed"
    );

    // Arah sebaliknya: pelunasan yang belum di-commit menahan pembalik; sesudah commit pembalik ditolak.
    let (_, refund) = w.cancelled_with_refund().await;
    let (racing, _) = w.obligation(refund).await;
    let mut first = w.app.begin().await.unwrap();
    settle_row(&mut first, racing).await.unwrap();
    let app = w.app.clone();
    let waiting = tokio::spawn(async move {
        let mut c = app.acquire().await.unwrap();
        reverse_obligation(&mut c, racing).await
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!waiting.is_finished(), "pembalik menunggu kunci pelunasan");
    first.commit().await.unwrap();
    assert_eq!(
        refused_by(
            "pembalik sesudah pelunasan di-commit",
            waiting.await.unwrap()
        ),
        "ck_partner_obligation_reversal_approved"
    );
}

// trace: TD-1942 negatif (hanya Keuangan, KEPUTUSAN-2701; realm lain 401 termasuk akun pasien; parameter tidak dikenal
// 422), ADR-012 (default deny)
#[tokio::test]
async fn only_finance_may_use_refund_follow_up_and_patients_cannot_call_it() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, refund) = w.failed_refund().await;
    let (obligation, _) = w.obligation(refund).await;
    let settle = json!({ "evidence_reference": "PLN-1" });
    let manual = json!({ "evidence_reference": "TRF-1", "transferred_amount_idr": SERVICE_IDR });
    let calls: Vec<(&str, String, Option<&Value>)> = vec![
        ("GET", REFUNDS.to_string(), None),
        ("POST", format!("{REFUNDS}/{refund}/requeue"), None),
        (
            "POST",
            format!("{REFUNDS}/{refund}/manual-transfer"),
            Some(&manual),
        ),
        ("GET", OBLIGATIONS.to_string(), None),
        (
            "POST",
            format!("{OBLIGATIONS}/{obligation}/settlement"),
            Some(&settle),
        ),
    ];
    let sub = format!("bukan-admin-{}", random_hex(6));
    let patient = format!("Authorization: Bearer {}", o.token);
    let stranger = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub)
    );
    let corporate = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &sub)
    );
    let mut admins = Vec::new();
    for roles in [
        &["super_admin"][..],
        &["verifier"][..],
        &["customer_service"][..],
        &["auditor"][..],
    ] {
        admins.push((roles, w.admin(roles).await));
    }
    for (method, path, body) in &calls {
        for (roles, auth) in &admins {
            let r = match *method {
                "GET" => w.get(Some(auth), path).await,
                _ => w.post(Some(auth), path, *body).await,
            };
            assert_eq!(
                (r.status, rc(&r).as_str()),
                (403, "2003"),
                "{roles:?} {method} {path}: {}",
                r.body
            );
        }
        for auth in [
            Some(patient.as_str()),
            Some(stranger.as_str()),
            Some(corporate.as_str()),
            None,
        ] {
            let r = match *method {
                "GET" => w.get(auth, path).await,
                _ => w.post(auth, path, *body).await,
            };
            assert_eq!(r.status, 401, "{method} {path}: {}", r.body);
        }
    }
    // Tanpa efek: refund tetap Gagal, kewajiban tetap Terbuka.
    assert_eq!(w.refund_state(refund).await.0, "failed");
    assert_eq!(w.obligation(refund).await.1, "open");

    let finance = w.admin(&["finance"]).await;
    let nil = "00000000-0000-0000-0000-000000000000";
    for (base, q) in [
        (REFUNDS, "?status=processing".to_string()),
        (REFUNDS, "?status=succeeded".to_string()),
        (REFUNDS, "?status=".to_string()),
        (REFUNDS, "?cursor=x".to_string()),
        (REFUNDS, format!("?cursor=1.2.{nil}")),
        (REFUNDS, "?limit=0".to_string()),
        (REFUNDS, "?limit=101".to_string()),
        (REFUNDS, "?patient_id=1".to_string()),
        (OBLIGATIONS, "?status=closed".to_string()),
        (OBLIGATIONS, "?limit=abc".to_string()),
        (OBLIGATIONS, "?partner_id=1".to_string()),
    ] {
        let r = w.get(Some(&finance), &format!("{base}{q}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{base}{q}: {}",
            r.body
        );
    }
    // Keuangan berhak: proses ulang berhasil (pemeriksaan sub-peran tidak menolak pemilik hak).
    let r = w
        .post(Some(&finance), &format!("{REFUNDS}/{refund}/requeue"), None)
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
}

// ------------------------------------------------------------------------------------------------ TD-2740

const REVERSAL_REQUESTS: &str = "/backoffice/v1/partner-obligation-reversal-requests";
const REASON: &str = "Rekanan mentransfer ke rekening yang salah, menurut Ibu Sintetis";

impl World {
    /// Kewajiban rekanan refund baru yang ditandai Selesai oleh Keuangan `finance`.
    async fn settled_obligation(&self, finance: &str) -> (Order, Uuid, Uuid) {
        let (o, refund) = self.cancelled_with_refund().await;
        let (obligation, _) = self.obligation(refund).await;
        let r = self
            .post(
                Some(finance),
                &format!("{OBLIGATIONS}/{obligation}/settlement"),
                Some(&json!({ "evidence_reference": format!("PLN-{}", random_code(6)) })),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        (o, refund, obligation)
    }

    /// Mengajukan pembalikan kewajiban `obligation` dengan alasan [`REASON`]; mengembalikan ID pengajuan.
    async fn request_reversal(&self, finance: &str, obligation: Uuid) -> Uuid {
        let r = self
            .post(
                Some(finance),
                &format!("{OBLIGATIONS}/{obligation}/reversal-requests"),
                Some(&json!({ "reason": REASON })),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        Uuid::parse_str(r.json()["data"]["reversal_request_id"].as_str().unwrap()).unwrap()
    }

    async fn reversal_of(&self, obligation: Uuid) -> Option<(Uuid, Option<Uuid>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT id, partner_obligation_reversal_request_id, created_by FROM app.partner_obligation \
              WHERE reverses_partner_obligation_id = $1",
        )
        .bind(obligation)
        .fetch_optional(&self.app)
        .await
        .unwrap()
    }

    async fn find_request(&self, auth: &str, query: &str, id: Uuid) -> Option<Value> {
        self.find_in(auth, REVERSAL_REQUESTS, query, "reversal_request_id", id)
            .await
    }
}

/// Keputusan langsung ke tabel (melewati aplikasi) untuk menguji penjaga DB.
async fn decision_row(
    conn: &mut sqlx::PgConnection,
    request: Uuid,
    requested_by: Uuid,
    decided_by: Uuid,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO app.partner_obligation_reversal_decision \
             (id, partner_obligation_reversal_request_id, decision, requested_by, decided_by) \
         VALUES ($1, $2, 'approved', $3, $4)",
    )
    .bind(new_id())
    .bind(request)
    .bind(requested_by)
    .bind(decided_by)
    .execute(conn)
    .await
}

/// Kewajiban pengganti langsung ke tabel (melewati aplikasi) untuk menguji penjaga DB.
async fn replacement_row(
    conn: &mut sqlx::PgConnection,
    obligation: Uuid,
    amount: i64,
) -> Result<sqlx::postgres::PgQueryResult, sqlx::Error> {
    sqlx::query(
        "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, \
                                             reissues_partner_obligation_id) \
         SELECT $1, o.refund_id, o.partner_id, o.liability_group, $3, o.id \
           FROM app.partner_obligation o WHERE o.id = $2",
    )
    .bind(new_id())
    .bind(obligation)
    .bind(amount)
    .execute(conn)
    .await
}

// trace: TD-2740 (pembalikan langsung kewajiban Terbuka oleh Keuangan, E-08, kiriman ulang tanpa efek), keputusan owner
// P2 2026-12-28 (pengganti satu kali, merujuk kewajiban lama; kedua kalinya ditolak 3236 dan UQ parsial; pengganti atas
// kewajiban yang belum dibalik ditolak 3236 dan penjaga DB), TD-2780 butir 2 (UQ parsial terbitan pertama), ADR-004
#[tokio::test]
async fn finance_reverses_an_open_obligation_and_reissues_one_replacement() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (finance, finance_id) = w.admin_with_id(&["finance"]).await;
    let (o, refund) = w.cancelled_with_refund().await;
    let (obligation, _) = w.obligation(refund).await;
    let (_, other_refund) = w.cancelled_with_refund().await;
    let (still_open, _) = w.obligation(other_refund).await;
    let mut conn = w.app.acquire().await.unwrap();

    // NEG: pengganti atas kewajiban yang belum dibalik = 3236 (aplikasi) dan penjaga DB.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{still_open}/reissue"),
            Some(&json!({ "amount_idr": 90_000 })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3236"), "{}", r.body);
    assert_eq!(
        refused_by(
            "pengganti atas kewajiban yang belum dibalik",
            replacement_row(&mut conn, still_open, 90_000).await
        ),
        "ck_partner_obligation_reissue_reversed"
    );

    // Pembalikan langsung kewajiban Terbuka.
    let path = format!("{OBLIGATIONS}/{obligation}/reversal");
    let r = w.post(Some(&finance), &path, None).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal",
    );
    let d = r.json()["data"].clone();
    assert_eq!(d["replayed"], false, "{d}");
    let (reversal, request, created_by) = w.reversal_of(obligation).await.expect("baris pembalik");
    assert_eq!(
        d["reversal_partner_obligation_id"],
        reversal.hyphenated().to_string()
    );
    assert_eq!((request, created_by), (None, Some(finance_id)));
    let events = w.events_of(obligation).await;
    let e = action_of(&events, "partner_obligation_reversed");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    // Kiriman ulang: tanpa efek, pembalik sama, tanpa event baru.
    let again = w.post(Some(&finance), &path, None).await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    assert_eq!(again.json()["data"]["replayed"], true);
    assert_eq!(
        again.json()["data"]["reversal_partner_obligation_id"],
        reversal.hyphenated().to_string()
    );
    assert_eq!(
        action_count(
            &w.events_of(obligation).await,
            "partner_obligation_reversed"
        ),
        1
    );
    // Daftar: hilang dari Terbuka, tampil di Dibalik tanpa pengganti.
    assert!(w.find_obligation(&finance, "", obligation).await.is_none());
    let item = w
        .find_obligation(&finance, "&status=reversed", obligation)
        .await
        .expect("kewajiban Dibalik");
    assert_eq!(
        (
            &item["reversed"],
            &item["replacement_partner_obligation_id"]
        ),
        (&json!(true), &Value::Null)
    );

    // NEG: nominal di luar batas atau melebihi harga rekanan terkunci = 422 tanpa efek.
    let reissue = format!("{OBLIGATIONS}/{obligation}/reissue");
    for (amount, code) in [(0, "out_of_range"), (PARTNER_IDR + 1, "exceeds_limit")] {
        let r = w
            .post(
                Some(&finance),
                &reissue,
                Some(&json!({ "amount_idr": amount })),
            )
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{amount}: {}",
            r.body
        );
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], "amount_idr");
        assert_eq!(r.json()["metadata"]["errors"][0]["code"], code);
    }

    // Pengganti 90.000 lahir Terbuka dan merujuk kewajiban lama.
    let r = w
        .post(
            Some(&finance),
            &reissue,
            Some(&json!({ "amount_idr": 90_000 })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-obligations/{partner_obligation_id}/reissue",
    );
    let d = r.json()["data"].clone();
    let replacement = Uuid::parse_str(d["partner_obligation_id"].as_str().unwrap()).unwrap();
    assert_eq!(
        (&d["status"], &d["amount_idr"], &d["replayed"]),
        (&json!("open"), &json!(90_000), &json!(false)),
        "{d}"
    );
    let (reissues, actor, account): (Option<Uuid>, String, Option<Uuid>) = sqlx::query_as(
        "SELECT o.reissues_partner_obligation_id, e.actor_type, e.actor_account_id \
           FROM app.partner_obligation o \
           JOIN app.partner_obligation_status_event e ON e.partner_obligation_id = o.id AND e.version = 1 \
          WHERE o.id = $1",
    )
    .bind(replacement)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (reissues, actor.as_str(), account),
        (Some(obligation), "rs_admin", Some(finance_id))
    );
    let events = w.events_of(replacement).await;
    let e = action_of(&events, "partner_obligation_reissued");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    let item = w
        .find_obligation(&finance, "", replacement)
        .await
        .expect("pengganti Terbuka");
    assert_eq!(
        item["reissues_partner_obligation_id"],
        obligation.hyphenated().to_string()
    );
    let item = w
        .find_obligation(&finance, "&status=reversed", obligation)
        .await
        .unwrap();
    assert_eq!(
        item["replacement_partner_obligation_id"],
        replacement.hyphenated().to_string()
    );

    // Kiriman ulang dengan nominal sama = 200 tanpa efek; NEG nominal lain = 3236; NEG DB pengganti kedua = UQ parsial.
    let again = w
        .post(
            Some(&finance),
            &reissue,
            Some(&json!({ "amount_idr": 90_000 })),
        )
        .await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    assert_eq!(again.json()["data"]["replayed"], true);
    assert_eq!(
        again.json()["data"]["partner_obligation_id"],
        replacement.hyphenated().to_string()
    );
    let other = w
        .post(
            Some(&finance),
            &reissue,
            Some(&json!({ "amount_idr": 80_000 })),
        )
        .await;
    assert_eq!(
        (other.status, rc(&other).as_str()),
        (409, "3236"),
        "{}",
        other.body
    );
    assert_eq!(
        refused_by(
            "pengganti kedua",
            replacement_row(&mut conn, obligation, 80_000).await
        ),
        "uqp_partner_obligation_reissues_partner_obligation_id"
    );
    // NEG: kewajiban baru tanpa rujukan pengganti sesudah dibalik tetap ditolak.
    assert_eq!(
        refused_by(
            "kewajiban baru tanpa rujukan pengganti",
            sqlx::query(
                "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
                 SELECT $1, o.refund_id, o.partner_id, o.liability_group, 1 FROM app.partner_obligation o \
                  WHERE o.id = $2",
            )
            .bind(new_id())
            .bind(obligation)
            .execute(&mut *conn)
            .await,
        ),
        "ck_partner_obligation_reissue_after_reversal"
    );
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.partner_obligation \
          WHERE refund_id = $1 AND reissues_partner_obligation_id IS NOT NULL",
    )
    .bind(refund)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(rows, 1);
    drop(conn);

    // Refund dengan kewajiban pengganti: antrean Keuangan menampilkan pengganti (tanpa baris ganda) dan transfer manual
    // tetap berjalan (fakta refund memilih kewajiban terbitan pertama untuk tenant).
    w.flag_all().await;
    let item = w
        .find_action(&finance, "&status=needs_review", refund)
        .await
        .expect("refund Perlu dicek");
    assert_eq!(
        item["partner_obligation"]["partner_obligation_id"],
        replacement.hyphenated().to_string()
    );
    let r = w
        .post(
            Some(&finance),
            &format!("{REFUNDS}/{refund}/manual-transfer"),
            Some(&json!({
                "evidence_reference": "TRF-UJI-PENGGANTI",
                "transferred_amount_idr": SERVICE_IDR
            })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    // Pengganti dilunasi seperti kewajiban biasa.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{replacement}/settlement"),
            Some(&json!({ "evidence_reference": "PLN-PENGGANTI-1" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    // Pengganti Selesai tetap dapat diajukan dan dibalik lewat persetujuan Super Admin (review DBA N6 positif) ...
    let super_admin = w.admin(&["super_admin"]).await;
    let replacement_request = w.request_reversal(&finance, replacement).await;
    let r = w
        .post(
            Some(&super_admin),
            &format!("{REVERSAL_REQUESTS}/{replacement_request}/decision"),
            Some(&json!({ "decision": "approve" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.reversal_of(replacement).await.is_some());
    // ... tetapi NEG: penerbitan ulang hanya sekali per refund dan rekanan (keputusan owner 2026-12-28, review DBA N4):
    // pengganti yang dibalik tidak dapat diganti lagi = 3236 (aplikasi) dan penjaga DB.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{replacement}/reissue"),
            Some(&json!({ "amount_idr": 80_000 })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3236"), "{}", r.body);
    let mut conn = w.app.acquire().await.unwrap();
    assert_eq!(
        refused_by(
            "pengganti atas pengganti Selesai yang dibalik",
            replacement_row(&mut conn, replacement, 80_000).await
        ),
        "ck_partner_obligation_reissue_once"
    );
    drop(conn);
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.partner_obligation \
          WHERE refund_id = $1 AND reissues_partner_obligation_id IS NOT NULL",
    )
    .bind(refund)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(rows, 1);
}

// trace: keputusan owner P1 2026-12-28 (kewajiban Selesai dibalik hanya lewat pengajuan Keuangan beralasan yang
// disetujui Super Admin lain; ditolak di aplikasi 3233 DAN penjaga DB), pemisahan tugas (3235 dan CHECK/FK DB, security
// log), sudah diputuskan 3204, satu pengajuan menunggu 3234, alasan terenkripsi dan tidak masuk audit (ADR-005,
// ADR-013), E-08 di setiap langkah, TD-2780 butir 3 (kunci sebelum pembalik)
#[tokio::test]
async fn settled_obligation_is_reversed_only_through_an_approved_request_by_another_super_admin() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (finance, finance_id) = w.admin_with_id(&["finance"]).await;
    let (super_admin, super_admin_id) = w.admin_with_id(&["super_admin"]).await;
    let (both, both_id) = w.admin_with_id(&["finance", "super_admin"]).await;
    let (o, _, settled) = w.settled_obligation(&finance).await;
    let mut conn = w.app.acquire().await.unwrap();

    // NEG: pembalikan langsung kewajiban Selesai = 3233 tanpa efek; penjaga DB juga menolak tanpa pengajuan.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{settled}/reversal"),
            None,
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3233"), "{}", r.body);
    assert_eq!(
        refused_by(
            "pembalik Selesai tanpa pengajuan",
            reverse_obligation(&mut conn, settled).await
        ),
        "ck_partner_obligation_reversal_approved"
    );
    assert!(w.reversal_of(settled).await.is_none());

    // NEG: alasan kosong/terlalu panjang 422; pengajuan atas kewajiban Terbuka 3005.
    let request_path = format!("{OBLIGATIONS}/{settled}/reversal-requests");
    for (b, code) in [
        (json!({ "reason": "   " }), "required"),
        (json!({ "reason": "a".repeat(1_001) }), "too_long"),
    ] {
        let r = w.post(Some(&finance), &request_path, Some(&b)).await;
        assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
        assert_eq!(r.json()["metadata"]["errors"][0]["code"], code);
    }
    let (_, open_refund) = w.cancelled_with_refund().await;
    let (open, _) = w.obligation(open_refund).await;
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{open}/reversal-requests"),
            Some(&json!({ "reason": REASON })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // Pengajuan menunggu; kedua kalinya 3234.
    let request = w.request_reversal(&finance, settled).await;
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal-requests",
    );
    let r = w
        .post(
            Some(&finance),
            &request_path,
            Some(&json!({ "reason": REASON })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3234"), "{}", r.body);
    // Alasan tersimpan terenkripsi (bukan teks biasa) dan tidak pernah masuk audit.
    let enc: Vec<u8> = sqlx::query_scalar(
        "SELECT reason_enc FROM app.partner_obligation_reversal_request WHERE id = $1",
    )
    .bind(request)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(!String::from_utf8_lossy(&enc).contains("rekening yang salah"));
    let events = w.events_of(request).await;
    let e = action_of(&events, "partner_obligation_reversal_requested");
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string());
    assert!(!e.to_string().contains("rekening yang salah"), "{e}");

    // Daftar menunggu dibaca Keuangan dan Super Admin beserta alasan terdekripsi.
    let item = w
        .find_request(&finance, "", request)
        .await
        .expect("pengajuan menunggu");
    common::assert_sukses("GET", "/backoffice/v1/partner-obligation-reversal-requests");
    assert_eq!(
        (&item["status"], &item["reason"], &item["requested_by_me"]),
        (&json!("pending_approval"), &json!(REASON), &json!(true)),
        "{item}"
    );
    assert_eq!(item["amount_idr"], PARTNER_IDR);
    let item = w.find_request(&super_admin, "", request).await.unwrap();
    assert_eq!(item["requested_by_me"], false);

    // NEG DB: pembalik yang merujuk pengajuan yang belum disetujui ditolak; keputusan oleh bukan Super Admin ditolak;
    // keputusan oleh pengaju ditolak.
    assert_eq!(
        refused_by(
            "pembalik dengan pengajuan menunggu",
            sqlx::query(
                "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr, \
                     reverses_partner_obligation_id, partner_obligation_reversal_request_id) \
                 SELECT $1, o.refund_id, o.partner_id, o.liability_group, o.amount_idr, o.id, $3 \
                   FROM app.partner_obligation o WHERE o.id = $2",
            )
            .bind(new_id())
            .bind(settled)
            .bind(request)
            .execute(&mut *conn)
            .await,
        ),
        "ck_partner_obligation_reversal_approved"
    );
    let (_, verifier_id) = w.admin_with_id(&["verifier"]).await;
    assert_eq!(
        refused_by(
            "keputusan oleh bukan Super Admin",
            decision_row(&mut conn, request, finance_id, verifier_id).await
        ),
        "ck_po_rev_dec_decider_super_admin"
    );
    assert_eq!(
        refused_by(
            "keputusan oleh pengaju Keuangan (penjaga Super Admin lebih dulu; empat mata diuji di bawah)",
            decision_row(&mut conn, request, finance_id, finance_id).await
        ),
        "ck_po_rev_dec_decider_super_admin"
    );

    // NEG: Keuangan tidak dapat memutuskan (403); keputusan tidak dikenal 422.
    let decision_path = format!("{REVERSAL_REQUESTS}/{request}/decision");
    let r = w
        .post(
            Some(&finance),
            &decision_path,
            Some(&json!({ "decision": "approve" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (403, "2003"), "{}", r.body);
    let r = w
        .post(
            Some(&super_admin),
            &decision_path,
            Some(&json!({ "decision": "approved" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);

    // Super Admin lain menyetujui: keputusan + pembalik yang merujuk pengajuan di transaksi yang sama.
    let r = w
        .post(
            Some(&super_admin),
            &decision_path,
            Some(&json!({ "decision": "approve" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-obligation-reversal-requests/{reversal_request_id}/decision",
    );
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "approved", "{d}");
    let (reversal, via, created_by) = w.reversal_of(settled).await.expect("pembalik");
    assert_eq!(
        d["reversal_partner_obligation_id"],
        reversal.hyphenated().to_string()
    );
    assert_eq!((via, created_by), (Some(request), Some(super_admin_id)));
    let events = w.events_of(request).await;
    audit_support::assert_event_complete(
        action_of(&events, "partner_obligation_reversal_approved"),
        "e_08",
    );
    let events = w.events_of(settled).await;
    let e = action_of(&events, "partner_obligation_reversed");
    audit_support::assert_event_complete(e, "e_08");
    assert!(!e.to_string().contains("rekening yang salah"), "{e}");
    // NEG: diputuskan lagi = 3204; kewajiban yang sudah dibalik tidak dapat diajukan lagi.
    let r = w
        .post(
            Some(&super_admin),
            &decision_path,
            Some(&json!({ "decision": "reject" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3204"), "{}", r.body);
    let r = w
        .post(
            Some(&finance),
            &request_path,
            Some(&json!({ "reason": REASON })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    let item = w
        .find_request(&super_admin, "&status=approved", request)
        .await
        .expect("pengajuan disetujui");
    assert_eq!(item["decided_by"], super_admin_id.hyphenated().to_string());
    // Pengganti atas kewajiban Selesai yang sudah dibalik diizinkan sekali.
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{settled}/reissue"),
            Some(&json!({ "amount_idr": PARTNER_IDR })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let replacement =
        Uuid::parse_str(r.json()["data"]["partner_obligation_id"].as_str().unwrap()).unwrap();
    // Pengganti Terbuka dapat dibalik langsung oleh Keuangan, tetapi NEG tidak dapat diganti lagi (sekali; 3236 dan DB).
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{replacement}/reversal"),
            None,
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let r = w
        .post(
            Some(&finance),
            &format!("{OBLIGATIONS}/{replacement}/reissue"),
            Some(&json!({ "amount_idr": PARTNER_IDR })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3236"), "{}", r.body);
    assert_eq!(
        refused_by(
            "pengganti atas pengganti Terbuka yang dibalik",
            replacement_row(&mut conn, replacement, PARTNER_IDR).await
        ),
        "ck_partner_obligation_reissue_once"
    );

    // Pemisahan tugas: akun Keuangan sekaligus Super Admin tidak dapat memutuskan pengajuannya sendiri (3235).
    let (_, _, own) = w.settled_obligation(&both).await;
    let own_request = w.request_reversal(&both, own).await;
    let r = w
        .post(
            Some(&both),
            &format!("{REVERSAL_REQUESTS}/{own_request}/decision"),
            Some(&json!({ "decision": "approve" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3235"), "{}", r.body);
    assert!(w.reversal_of(own).await.is_none());
    assert_eq!(
        action_count(
            &w.events_of(own_request).await,
            "partner_obligation_reversal_approved"
        ),
        0
    );
    assert_eq!(
        refused_by(
            "keputusan oleh pengaju yang juga Super Admin",
            decision_row(&mut conn, own_request, both_id, both_id).await
        ),
        "ck_po_rev_dec_four_eyes"
    );

    // Ditolak: kewajiban tetap Selesai dan belum dibalik; pengajuan baru boleh sesudahnya.
    let r = w
        .post(
            Some(&super_admin),
            &format!("{REVERSAL_REQUESTS}/{own_request}/decision"),
            Some(&json!({ "decision": "reject" })),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "rejected");
    assert!(r.json()["data"]["reversal_partner_obligation_id"].is_null());
    assert!(w.reversal_of(own).await.is_none());
    audit_support::assert_event_complete(
        action_of(
            &w.events_of(own_request).await,
            "partner_obligation_reversal_rejected",
        ),
        "e_08",
    );
    let again = w.request_reversal(&finance, own).await;
    assert_ne!(again, own_request);
    drop(conn);
}

// trace: TD-2780 butir 1 dan 3, KEPUTUSAN-3861 (pelunasan dan pembalikan lewat API berurutan di kunci proyeksi; yang
// kalah mendapat 409 yang jelas, bukan 500)
#[tokio::test]
async fn settlement_and_reversal_through_the_api_wait_for_each_other() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;

    // Pembalik yang belum di-commit menahan pelunasan lewat API; sesudah commit pelunasan = 3005.
    let (_, refund) = w.cancelled_with_refund().await;
    let (racing, _) = w.obligation(refund).await;
    let mut first = w.app.begin().await.unwrap();
    reverse_obligation(&mut first, racing).await.unwrap();
    let (addr, auth) = (w.addr, finance.clone());
    let waiting = tokio::spawn(async move {
        common::request_json(
            addr,
            "POST",
            &format!("{OBLIGATIONS}/{racing}/settlement"),
            &[&auth],
            &json!({ "evidence_reference": "PLN-BALAP-1" }),
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(!waiting.is_finished(), "pelunasan menunggu kunci pembalik");
    first.commit().await.unwrap();
    let r = waiting.await.unwrap();
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.obligation(refund).await.1, "open");

    // Pelunasan yang belum di-commit menahan pembalikan lewat API; sesudah commit pembalikan = 3233.
    let (_, refund) = w.cancelled_with_refund().await;
    let (racing, _) = w.obligation(refund).await;
    let mut first = w.app.begin().await.unwrap();
    settle_row(&mut first, racing).await.unwrap();
    sqlx::query(
        "UPDATE app.partner_obligation_state SET status = 'settled', version = 2, updated_at = now() \
          WHERE partner_obligation_id = $1",
    )
    .bind(racing)
    .execute(&mut *first)
    .await
    .unwrap();
    let (addr, auth) = (w.addr, finance.clone());
    let waiting = tokio::spawn(async move {
        common::request(
            addr,
            "POST",
            &format!("{OBLIGATIONS}/{racing}/reversal"),
            &[&auth],
        )
        .await
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    assert!(
        !waiting.is_finished(),
        "pembalikan menunggu kunci pelunasan"
    );
    first.commit().await.unwrap();
    let r = waiting.await.unwrap();
    assert_eq!((r.status, rc(&r).as_str()), (409, "3233"), "{}", r.body);
    assert!(w.reversal_of(racing).await.is_none());
}

// trace: keputusan owner P1 2026-12-28 dan ADR-012 (default deny): pembalikan, pengajuan, dan pengganti hanya Keuangan;
// daftar pengajuan Keuangan dan Super Admin; keputusan hanya Super Admin; realm lain 401; parameter tidak dikenal 422
#[tokio::test]
async fn obligation_correction_endpoints_follow_sub_roles() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let super_admin = w.admin(&["super_admin"]).await;
    let (o, _, settled) = w.settled_obligation(&finance).await;
    let request = w.request_reversal(&finance, settled).await;
    let reason = json!({ "reason": REASON });
    let decide = json!({ "decision": "approve" });
    let reissue = json!({ "amount_idr": 1 });
    // (metode, path, badan, sub-peran yang berhak)
    let calls: Vec<(&str, String, Option<&Value>, &[&str])> = vec![
        (
            "POST",
            format!("{OBLIGATIONS}/{settled}/reversal"),
            None,
            &["finance"],
        ),
        (
            "POST",
            format!("{OBLIGATIONS}/{settled}/reversal-requests"),
            Some(&reason),
            &["finance"],
        ),
        (
            "GET",
            REVERSAL_REQUESTS.to_string(),
            None,
            &["finance", "super_admin"],
        ),
        (
            "POST",
            format!("{REVERSAL_REQUESTS}/{request}/decision"),
            Some(&decide),
            &["super_admin"],
        ),
        (
            "POST",
            format!("{OBLIGATIONS}/{settled}/reissue"),
            Some(&reissue),
            &["finance"],
        ),
    ];
    let mut admins = vec![
        ("finance", finance.clone()),
        ("super_admin", super_admin.clone()),
    ];
    for role in ["verifier", "customer_service", "auditor"] {
        admins.push((role, w.admin(&[role]).await));
    }
    let sub = format!("bukan-admin-{}", random_hex(6));
    let patient = format!("Authorization: Bearer {}", o.token);
    let corporate = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &sub)
    );
    for (method, path, body, allowed) in &calls {
        for (role, auth) in &admins {
            if allowed.contains(role) {
                continue;
            }
            let r = match *method {
                "GET" => w.get(Some(auth), path).await,
                _ => w.post(Some(auth), path, *body).await,
            };
            assert_eq!(
                (r.status, rc(&r).as_str()),
                (403, "2003"),
                "{role} {method} {path}: {}",
                r.body
            );
        }
        for auth in [Some(patient.as_str()), Some(corporate.as_str()), None] {
            let r = match *method {
                "GET" => w.get(auth, path).await,
                _ => w.post(auth, path, *body).await,
            };
            assert_eq!(r.status, 401, "{method} {path}: {}", r.body);
        }
    }
    // Tanpa efek: pengajuan masih menunggu, kewajiban belum dibalik.
    assert!(w.reversal_of(settled).await.is_none());
    let item = w.find_request(&finance, "", request).await.unwrap();
    assert_eq!(item["status"], "pending_approval");
    for q in ["?status=pending", "?limit=0", "?cursor=x", "?partner_id=1"] {
        let r = w
            .get(Some(&finance), &format!("{REVERSAL_REQUESTS}{q}"))
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{q}: {}",
            r.body
        );
    }
    // ID tidak ada atau bukan UUID: 404.
    for id in [new_id().hyphenated().to_string(), "x".to_string()] {
        let r = w
            .post(
                Some(&finance),
                &format!("{OBLIGATIONS}/{id}/reversal"),
                None,
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
        let r = w
            .post(
                Some(&super_admin),
                &format!("{REVERSAL_REQUESTS}/{id}/decision"),
                Some(&decide),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }
}
