//! US-805 (pasien membatalkan pendaftaran klinik/lab yang sudah dibayar), US-806 (refund otomatis RF-01), US-808
//! (eksekusi dan status refund, PB-19) dan kewajiban rekanan AB-34; T1 pembayaran (ADR-015, ADR-004) lewat router
//! produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel
//! `RS_TEST_DB_*` test GAGAL. Pesanan "Terkonfirmasi" ditulis langsung lewat tabel (pola `ordering_registration_
//! attendance`) dengan harga terkunci sungguhan (harga rekanan 100.000, margin 10%, biaya VA 4.000); jalur pembayaran
//! sungguhan diuji di `payment_patient_registration`. Penyedia refund memakai `SimulatedRefundGateway` (KEPUTUSAN-1777:
//! DOKU asli belum tersedia). Semua test berjalan serial (`SERIAL`): sapuan PB-19 dan pekerja refund bekerja atas semua
//! refund di database bersama.
//!
//! Positif: syarat pembatalan (RF-01: 110.000 = harga layanan tanpa biaya transaksi), pembatalan dengan konfirmasi
//! nominal, refund "Diproses" dengan kewajiban rekanan 100.000 "Terbuka", E-08/E-09 lengkap tanpa referensi penyedia,
//! penahanan slot dilepas, kiriman ulang tanpa efek, eksekusi "Berhasil" dengan kunci idempotensi, RF-02 (di dalam
//! PB-01, konfirmasi 0), gagal lalu diproses ulang Keuangan, "Diterima" lalu dikonfirmasi, "Perlu dicek" (PB-19) lalu
//! dikonfirmasi penyedia.
//! Negatif: token tidak ada 401, pasien lain dan ID bukan UUID 404 `3001`; belum bayar, Check-in, dibatalkan sistem
//! `3005`; jadwal sudah mulai `3231`; nominal salah (termasuk menyertakan biaya transaksi) `3230`; badan salah
//! 400/415/422; PB-01 saat harga dikunci tidak ada = 503 tanpa efek; TD-1608: PB-01 dibaca dari salinan di harga
//! terkunci (perubahan PB-01 sesudahnya tidak berpengaruh; salinan hilang atau lingkup lain = 503 tanpa membaca riwayat),
//! dan migrasi pengisian menyalin nilai yang berlaku saat harga dikunci, sekali; dua pembatalan bersamaan = satu refund; refund
//! ganda, refund RF-01 untuk pesanan yang tidak dibatalkan, nominal melebihi harga layanan, ubah/hapus refund, status
//! dan catatan eksekusi di luar tabel transisi, dan kewajiban melebihi refund ditolak database; "Gagal" yang belum
//! diproses ulang dan refund "Perlu dicek" tidak pernah dikirim ulang ke penyedia (AB-35). Pengerasan (migrasi
//! 20261225400000): putaran eksekusi menurut `round_version` (dispatch putaran lain, hasil tanpa dispatch ditolak;
//! TD-1610), kewajiban melebihi harga rekanan terkunci dan rujukan bukti teks bebas ditolak (TD-1612, TD-1613), refund
//! yang baru dikirim instans lain tidak ditanyakan dan "kunci tidak dikenal penyedia" baru Gagal sesudah masa tenggang
//! (TD-1614), notifikasi pasien refund gagal/berhasil (TD-1603) dan "refund dibuat" di transaksi pembatalan (TD-1801).
//! Notifikasi yang gagal ditulis (trigger penolak
//! sempit) tidak me-rollback transisi: job pengiriman ulang lalu terkirim sekali, atau jejak `undelivered` di audit
//! bila antrean juga gagal (TD-1905).
//! TD-1782: syarat pembatalan dan pembatalan pesanan akun lain = 404 `3001` identik dengan ID yang tidak ada, dicatat
//! E-05 hasil gagal (perekam penolakan sungguhan).
//! TD-1041: ringkasan pembayaran pesanan yang sudah dibayar menampilkan aturan pembatalan dari salinan PB-01 di harga
//! terkunci (bukan nilai sekarang); salinan hilang atau berlingkup lain = `cancellation_policy` null dengan 200.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use authz::{DenialAuditor, DenialSink};
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::payment::api::{
    GatewayError, GatewayFuture, REFUND_NOTIFICATION_JOB_TYPE, RefundAnswer, RefundGateway,
    RefundRequest, RefundSettings, RefundStep, SimulatedRefund, SimulatedRefundGateway,
    confirm_with_provider, execute_refund, flag_stale_refunds, requeue_failed_refund,
    retry_refund_notifications, sweep_refunds,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

const BOOK: &str = "/patient/v1/clinic-lab-registrations";
const SERVICE_IDR: i64 = 110_000;
const PARTNER_IDR: i64 = 100_000;
const MARGIN_IDR: i64 = 10_000;
const FEE_IDR: i64 = 4_000;
/// Masa tenggang "kunci tidak dikenal penyedia" bawaan pekerja (TD-1614).
const GRACE: std::time::Duration = RefundSettings::DEFAULT.unknown_grace;

/// Satu baris salinan parameter harga terkunci: (ID parameter, kode, lingkup, nilai, satuan, created_at, created_by).
type Snapshot = (
    Uuid,
    String,
    String,
    i64,
    String,
    OffsetDateTime,
    Option<Uuid>,
);

/// Satu baris riwayat status refund: (versi, dari, ke, jenis pelaku, alasan).
type HistoryRow = (i32, Option<String>, String, String, Option<String>);

/// Salinan PB-01 harga terkunci `$3` (DD A8.8, TD-1608): baris riwayat `business_parameter` lingkup jenis pesanan yang
/// berlaku pada `created_at` harga terkunci, sama dengan pemilih `platform::business_parameter_at`. Tanpa nilai berlaku =
/// tanpa baris.
const PB01_SNAPSHOT_FROM_HISTORY: &str = "INSERT INTO app.order_parameter_snapshot (id, created_by, order_price_lock_id, \
         business_parameter_id, param_code, scope_key, value_number, unit) \
     SELECT $1, $2, l.id, p.id, p.param_code, p.scope_key, p.value_number, p.unit \
       FROM app.order_price_lock l JOIN app.patient_order o ON o.id = l.patient_order_id \
       JOIN LATERAL (SELECT b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b \
                      WHERE b.param_code = 'pb_01' AND b.scope_key = o.order_kind AND b.deleted_at IS NULL \
                        AND b.effective_from <= l.created_at ORDER BY b.effective_from DESC LIMIT 1) p ON true \
      WHERE l.id = $3";

/// Migrasi pengisian salinan PB-01 pesanan lama (TD-1608); pernyataannya diambil di antara penanda dan dijalankan test.
const BACKFILL_MIGRATION: &str = include_str!(
    "../../../db/migrations/app/20261228620000_ordering_registration_pb01_snapshot.sql"
);

/// Waktu berlaku baris PB-01 klinik masa lalu buatan test (sebelum nilai awal migrasi, sesudah waktu kunci 3.650 hari
/// lalu yang dipakai skenario "tanpa nilai berlaku").
const PAST_PB01_FROM: &str = "2020-01-01T00:00:00Z";
/// Nilai PB-01 klinik masa lalu itu (jam); berbeda dari nilai sekarang supaya pembaca yang salah terlihat.
const PAST_PB01_HOURS: i64 = 6;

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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    AwaitingPayment,
    Confirmed,
    CheckedIn,
    CancelledBySystem,
}

struct Order {
    id: Uuid,
    account: Uuid,
    partner: Uuid,
    token: String,
    start: OffsetDateTime,
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    owner: PgPool,
    relay: PgPool,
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
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    // Penolakan atas pesanan akun lain ditulis E-05 hasil gagal oleh perekam sungguhan (TD-1782, KU-03).
    let recorder: Arc<dyn DenialAuditor> =
        Arc::new(AuditDenialRecorder::new(app.clone(), Arc::new(SystemClock)));
    let denials = DenialSink::start(64, 1, Some(recorder)).unwrap();
    let addr =
        common::spawn_app_with_denials(state, auth, directory.clone(), directory, denials).await;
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

    /// Pasien baru dengan satu pendaftaran klinik berjadwal `start` dan status `fate`. Pesanan yang pernah dibayar
    /// punya harga terkunci (harga rekanan 100.000 + margin 10% + biaya VA 4.000), percobaan, penerimaan, dan
    /// tangkapan dana yang sungguhan; `lock_at` = waktu penguncian harga (bawaan sekarang). Harga terkunci membawa salinan
    /// PB-01 (DD A8.8, TD-1608) dari riwayat parameter yang berlaku pada `lock_at`, sama dengan yang ditulis jalur
    /// pembayaran dan migrasi pengisian; tanpa nilai berlaku pada waktu itu = tanpa salinan.
    async fn order(&self, start: OffsetDateTime, fate: Fate) -> Order {
        self.order_with(start, fate, None, true).await
    }

    async fn order_locked_at(
        &self,
        start: OffsetDateTime,
        fate: Fate,
        lock_at: Option<OffsetDateTime>,
    ) -> Order {
        self.order_with(start, fate, lock_at, true).await
    }

    /// Seperti [`Self::order_locked_at`]; `snapshot = false` = harga terkunci tanpa salinan PB-01 (pesanan sebelum
    /// TD-1608 yang belum diisi migrasi, atau salinan yang hilang).
    async fn order_with(
        &self,
        start: OffsetDateTime,
        fate: Fate,
        lock_at: Option<OffsetDateTime>,
        snapshot: bool,
    ) -> Order {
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

        if fate != Fate::AwaitingPayment {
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
            .bind(lock_at)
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
            if snapshot {
                sqlx::query(PB01_SNAPSHOT_FROM_HISTORY)
                    .bind(new_id())
                    .bind(account)
                    .bind(lock)
                    .execute(&self.owner)
                    .await
                    .unwrap();
            }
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
            match fate {
                Fate::CheckedIn => {
                    self.event(
                        id,
                        3,
                        Some("confirmed"),
                        "checked_in",
                        "partner_system",
                        None,
                        Some(partner),
                    )
                    .await;
                }
                Fate::CancelledBySystem => {
                    self.event(
                        id,
                        3,
                        Some("confirmed"),
                        "cancelled_by_system",
                        "system",
                        None,
                        None,
                    )
                    .await;
                }
                Fate::AwaitingPayment | Fate::Confirmed => {}
            }
        }
        Order {
            id,
            account,
            partner,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            start,
        }
    }

    fn bearer(o: &Order) -> String {
        format!("Authorization: Bearer {}", o.token)
    }

    async fn get(&self, token: Option<&str>, path: &str) -> Resp {
        let auth = token.map(|t| format!("Authorization: Bearer {t}"));
        let headers: Vec<&str> = auth.as_deref().into_iter().collect();
        common::request(self.addr, "GET", path, &headers).await
    }

    async fn terms(&self, o: &Order) -> Resp {
        self.get(
            Some(&o.token),
            &format!("{BOOK}/{}/cancellation-terms", o.id),
        )
        .await
    }

    /// Ringkasan pembayaran pesanan `o` (US-801 AC1/AC3): harus 200; `data`.
    async fn payment_options(&self, o: &Order) -> Value {
        let r = self
            .get(Some(&o.token), &format!("{BOOK}/{}/payment-options", o.id))
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        r.json()["data"].clone()
    }

    async fn detail(&self, o: &Order) -> Value {
        let r = self.get(Some(&o.token), &format!("{BOOK}/{}", o.id)).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        r.json()["data"].clone()
    }

    async fn cancel_paid(&self, o: &Order, accepted: i64) -> Resp {
        self.cancel_paid_as(&o.token, o.id, &json!({ "accepted_refund_idr": accepted }))
            .await
    }

    /// Event E-05 di `audit_outbox` untuk objek `object`.
    async fn e05_of_object(&self, object: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
              WHERE payload ->> 'event_code' = 'e_05' AND payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(object.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Penerima layanan pesanan `order`.
    async fn recipient_of(&self, order: Uuid) -> Uuid {
        sqlx::query_scalar("SELECT care_recipient_id FROM app.patient_order WHERE id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn cancel_paid_as(&self, token: &str, order: Uuid, body: &Value) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            &format!("{BOOK}/{order}/cancel-paid"),
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn status(&self, order: Uuid) -> (String, String) {
        sqlx::query_as(
            "SELECT s.status, e.actor_type FROM app.order_state s \
               JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version \
              WHERE s.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn holds(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.inventory_hold WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn refund_count(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.refund WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Refund pesanan: (id, kasus, kelompok, nominal, created_by).
    async fn refund(&self, order: Uuid) -> (Uuid, String, String, i64, Option<Uuid>) {
        sqlx::query_as(
            "SELECT id, refund_case, liability_group, amount_idr, created_by FROM app.refund \
              WHERE patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn refund_state(&self, refund: Uuid) -> (String, i32) {
        sqlx::query_as("SELECT status, version FROM app.refund_state WHERE refund_id = $1")
            .bind(refund)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Riwayat status refund: (versi, dari, ke, jenis pelaku, alasan).
    async fn refund_history(&self, refund: Uuid) -> Vec<HistoryRow> {
        sqlx::query_as(
            "SELECT version, from_status, to_status, actor_type, reason_code FROM app.refund_status_event \
              WHERE refund_id = $1 ORDER BY version",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Catatan eksekusi: (nomor, fase, hasil, kode galat).
    async fn attempts(&self, refund: Uuid) -> Vec<(i16, String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT attempt_no, phase, outcome, error_code FROM app.refund_execution_attempt \
              WHERE refund_id = $1 ORDER BY attempt_no",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi pasien atas pesanan `order`: (penerima, kejadian, tujuan) di kotak notifikasi dan kunci deduplikasi job
    /// email, urut waktu (TD-1603).
    /// Pemberitahuan hasil refund saja: "refund dibuat" (TD-1801) sudah tertulis di transaksi pembatalan sebelum
    /// transisi apa pun, jadi uji jalur notifikasi hasil (TD-1905) mengabaikannya.
    async fn outcome_notices(&self, order: Uuid) -> (Vec<(Uuid, String, String)>, Vec<String>) {
        let (inbox, mail) = self.notices(order).await;
        (
            inbox
                .into_iter()
                .filter(|n| n.1 != "refund_created")
                .collect(),
            mail.into_iter()
                .filter(|m| !m.contains(":refund_created:"))
                .collect(),
        )
    }

    async fn notices(&self, order: Uuid) -> (Vec<(Uuid, String, String)>, Vec<String>) {
        let inbox = sqlx::query_as(
            "SELECT recipient_account_id, event_type, target_type FROM app.in_app_notification \
              WHERE target_id = $1 AND event_type LIKE 'refund_%' ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.owner)
        .await
        .unwrap();
        let mail = sqlx::query_scalar(
            "SELECT dedupe_key FROM app.job WHERE job_type = 'notification_email' \
                AND dedupe_key LIKE 'notification_email:refund_%' AND dedupe_key LIKE $1 ORDER BY created_at, id",
        )
        .bind(format!("%:{}:%", order.hyphenated()))
        .fetch_all(&self.owner)
        .await
        .unwrap();
        (inbox, mail)
    }

    /// Versi putaran (`round_version`) setiap catatan eksekusi, urut nomor (TD-1610).
    async fn rounds(&self, refund: Uuid) -> Vec<i32> {
        sqlx::query_scalar(
            "SELECT round_version FROM app.refund_execution_attempt \
              WHERE refund_id = $1 ORDER BY attempt_no",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Instans lain baru menulis `dispatch` untuk putaran saat ini dan panggilan penyedianya masih berjalan (TD-1614).
    async fn dispatch_in_flight(&self, refund: Uuid) {
        sqlx::query(
            "INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, round_version, phase, outcome) \
             SELECT $1, s.refund_id, 1, s.version, 'dispatch', 'unknown' FROM app.refund_state s \
              WHERE s.refund_id = $2",
        )
        .bind(new_id())
        .bind(refund)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Kewajiban rekanan: (id, rekanan, kelompok, nominal, status).
    async fn obligations(&self, refund: Uuid) -> Vec<(Uuid, Uuid, String, i64, String)> {
        sqlx::query_as(
            "SELECT o.id, o.partner_id, o.liability_group, o.amount_idr, s.status \
               FROM app.partner_obligation o JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id \
              WHERE o.refund_id = $1 ORDER BY o.id",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Baris PB-01 klinik masa lalu ([`PAST_PB01_FROM`], [`PAST_PB01_HOURS`]); dibuat sekali (pemilik skema boleh
    /// memundurkan waktu berlaku, `util.fn_effective_row_no_backdate('rs_migration')`). Tidak mengubah nilai sekarang.
    async fn past_pb_01(&self) -> Uuid {
        sqlx::query(
            "INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) \
             VALUES ($1, 'pb_01', 'clinic_registration', $2, 'hour', $3::timestamptz) ON CONFLICT DO NOTHING",
        )
        .bind(new_id())
        .bind(PAST_PB01_HOURS)
        .bind(PAST_PB01_FROM)
        .execute(&self.owner)
        .await
        .unwrap();
        sqlx::query_scalar(
            "SELECT id FROM app.business_parameter WHERE param_code = 'pb_01' AND scope_key = 'clinic_registration' \
                AND deleted_at IS NULL AND effective_from = $1::timestamptz AND value_number = $2",
        )
        .bind(PAST_PB01_FROM)
        .bind(PAST_PB01_HOURS)
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }

    /// Baris PB-01 klinik yang berlaku sekarang: (ID, nilai jam).
    async fn current_pb_01(&self) -> (Uuid, i64) {
        sqlx::query_as(
            "SELECT id, value_number FROM app.business_parameter \
              WHERE param_code = 'pb_01' AND scope_key = 'clinic_registration' AND deleted_at IS NULL \
                AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
        )
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }

    /// Harga terkunci pesanan `order` (satu per pesanan fixture).
    async fn lock_of(&self, order: Uuid) -> (Uuid, OffsetDateTime) {
        sqlx::query_as(
            "SELECT id, created_at FROM app.order_price_lock WHERE patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.owner)
        .await
        .unwrap()
    }

    /// Salinan parameter harga terkunci `lock`: (ID parameter, kode, lingkup, nilai, satuan, created_at, created_by).
    async fn snapshots(&self, lock: Uuid) -> Vec<Snapshot> {
        sqlx::query_as(
            "SELECT business_parameter_id, param_code, scope_key, value_number, unit, created_at, created_by \
               FROM app.order_parameter_snapshot WHERE order_price_lock_id = $1 ORDER BY param_code, scope_key",
        )
        .bind(lock)
        .fetch_all(&self.owner)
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

    /// Pasien membatalkan pesanan yang sudah dibayar (nominal sesuai syarat) dan mengembalikan refund-nya.
    async fn cancelled_with_refund(&self) -> (Order, Uuid) {
        let o = self
            .order(now() + Duration::hours(72), Fate::Confirmed)
            .await;
        let r = self.cancel_paid(&o, SERVICE_IDR).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let (refund, ..) = self.refund(o.id).await;
        (o, refund)
    }

    /// Akun Keuangan sintetis (pelaku memproses ulang refund).
    async fn finance_account(&self) -> Uuid {
        let id = new_id();
        let sub = format!("uji-keuangan-{}", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                      full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Keuangan Sintetis')",
        )
        .bind(id)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }
}

/// Pernyataan: `result` ditolak database dengan salah satu constraint `constraints` (nama constraint atau potongan pesan).
fn refuse(
    label: &str,
    result: Result<sqlx::postgres::PgQueryResult, sqlx::Error>,
    constraints: &[&str],
) {
    let e = result.expect_err(label);
    let db = e
        .as_database_error()
        .unwrap_or_else(|| panic!("{label}: {e}"));
    assert!(
        constraints
            .iter()
            .any(|c| db.constraint() == Some(*c) || db.message().contains(c)),
        "{label}: {db:?}"
    );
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

// trace: US-805 AC1 (nominal refund tampil dan harus dikonfirmasi), AC2 (status "Dibatalkan pasien", slot dilepas,
// refund RF-01 otomatis, E-08 dan E-09), US-806 AC1 (refund dibuat tanpa persetujuan manual, kewajiban per pihak
// tercatat), AC2 (refund kedua tidak dibuat), AC3 (harga layanan tanpa biaya transaksi non-QRIS; kewajiban rekanan =
// harga rekanan penuh), US-808 AC1 (Diproses lalu Berhasil lewat penyedia, kunci idempotensi = ID refund), AB-17 (PB-01
// saat harga dikunci), AB-31/ADR-004 (refund tidak diubah, hanya status baru), KU-05 (kiriman ulang tanpa efek)
#[tokio::test]
async fn patient_cancels_a_paid_registration_and_gets_a_refund_that_is_executed() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let id = o.id.hyphenated().to_string();

    // Syarat pembatalan: RF-01, harga layanan tanpa biaya transaksi, batas = jadwal - PB-01 (24 jam).
    let r = w.terms(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/patient/v1/clinic-lab-registrations/{order_id}/cancellation-terms",
    );
    let t = r.json()["data"].clone();
    assert_eq!(t["order_id"], id.as_str());
    assert_eq!(t["can_cancel"], true, "{t}");
    assert_eq!(t["refund"]["eligible"], true, "{t}");
    assert_eq!(t["refund"]["amount_idr"], SERVICE_IDR, "{t}");
    assert_eq!(t["refund"]["window_hours"], 24, "{t}");
    let cutoff = OffsetDateTime::parse(
        t["refund"]["cutoff_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert_eq!(cutoff, o.start - Duration::hours(24));
    let allowed = ["eligible", "amount_idr", "window_hours", "cutoff_at"];
    assert!(
        t["refund"]
            .as_object()
            .unwrap()
            .keys()
            .all(|k| allowed.contains(&k.as_str())),
        "rincian harga rekanan, margin, atau biaya bocor: {t}"
    );

    // Detail: pesanan terbayar boleh dibatalkan sesudah bayar, bukan lewat /cancel; tanpa refund.
    let d = w.detail(&o).await;
    assert_eq!(d["status"], "confirmed");
    assert_eq!(d["can_cancel"], false, "{d}");
    assert_eq!(d["can_cancel_paid"], true, "{d}");
    assert!(d["refund"].is_null(), "{d}");
    assert_eq!(d["total_paid_idr"], SERVICE_IDR + FEE_IDR);
    assert_eq!(w.holds(o.id).await, 1);

    // Pembatalan dengan konfirmasi nominal.
    let r = w.cancel_paid(&o, SERVICE_IDR).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/patient/v1/clinic-lab-registrations/{order_id}/cancel-paid",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "cancelled_by_patient");
    assert_eq!(d["can_cancel"], false, "{d}");
    assert_eq!(d["can_cancel_paid"], false, "{d}");
    assert!(d["check_in_code"].is_null(), "{d}");
    assert_eq!(d["refund"]["status"], "processing", "{d}");
    assert_eq!(d["refund"]["amount_idr"], SERVICE_IDR, "{d}");
    assert_eq!(d["total_paid_idr"], SERVICE_IDR + FEE_IDR, "{d}");
    assert_eq!(
        w.status(o.id).await,
        ("cancelled_by_patient".to_string(), "patient".to_string())
    );
    assert_eq!(w.holds(o.id).await, 0, "penahanan slot dilepas");

    // Refund RF-01 Diproses; kewajiban rekanan = harga rekanan penuh, Terbuka (AB-34).
    let (refund, case, group, amount, created_by) = w.refund(o.id).await;
    assert_eq!(
        (case.as_str(), group.as_str(), amount, created_by),
        ("rf_01", "patient_cancellation", SERVICE_IDR, None)
    );
    assert_eq!(w.refund_state(refund).await, ("processing".to_string(), 1));
    assert_eq!(
        w.refund_history(refund).await,
        vec![(
            1,
            None,
            "processing".to_string(),
            "system".to_string(),
            None
        )]
    );
    let obligations = w.obligations(refund).await;
    assert_eq!(obligations.len(), 1);
    let (obligation, partner, group, amount, status) = obligations[0].clone();
    assert_eq!(
        (partner, group.as_str(), amount, status.as_str()),
        (o.partner, "patient_cancellation", PARTNER_IDR, "open")
    );

    // Audit: E-09 pesanan, E-08 refund dan kewajiban; tanpa nominal harga rekanan dan referensi penyedia.
    let events = w.events_of(o.id).await;
    let cancelled = action_of(&events, "patient_order_cancelled_paid");
    audit_support::assert_event_complete(cancelled, "e_09");
    assert_eq!(
        cancelled["actor_account_id"],
        o.account.hyphenated().to_string()
    );
    assert_eq!(cancelled["tenant_id"], o.partner.hyphenated().to_string());
    let refund_events = w.events_of(refund).await;
    let created = action_of(&refund_events, "refund_created");
    audit_support::assert_event_complete(created, "e_08");
    assert_eq!(created["tenant_id"], o.partner.hyphenated().to_string());
    assert!(!created.to_string().contains("PP-"), "{created}");
    let recorded = &w.events_of(obligation).await;
    audit_support::assert_event_complete(
        action_of(recorded, "partner_obligation_recorded"),
        "e_08",
    );
    // TD-1801: pasien diberi tahu "refund dibuat" (email dan kotak notifikasi, tujuan = pesanan) di transaksi
    // pembatalan; tanpa nominal di kotak notifikasi.
    let created_notice = || {
        (
            vec![(
                o.account,
                "refund_created".to_string(),
                "patient_order".to_string(),
            )],
            vec![format!(
                "notification_email:refund_created:{}:{}",
                o.id.hyphenated(),
                o.account.hyphenated()
            )],
        )
    };
    assert_eq!(w.notices(o.id).await, created_notice());

    // Kiriman ulang: pesanan yang sama tanpa efek, tanpa refund atau event kedua.
    let before = (
        w.events_of(o.id).await.len(),
        w.events_of(refund).await.len(),
    );
    let again = w.cancel_paid(&o, SERVICE_IDR).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["status"], "cancelled_by_patient");
    assert_eq!(w.refund_count(o.id).await, 1);
    assert_eq!(
        (
            w.events_of(o.id).await.len(),
            w.events_of(refund).await.len()
        ),
        before
    );
    assert_eq!(
        w.notices(o.id).await,
        created_notice(),
        "kiriman ulang tidak memberi tahu lagi"
    );

    // Eksekusi: satu panggilan penyedia dengan kunci idempotensi = ID refund; "Berhasil".
    let gateway = SimulatedRefundGateway::new(vec![SimulatedRefund::Succeed]);
    let step = execute_refund(&w.app, &SystemClock, &gateway, refund)
        .await
        .unwrap();
    assert_eq!(step, RefundStep::Succeeded);
    assert_eq!(w.refund_state(refund).await, ("succeeded".to_string(), 2));
    let attempts = w.attempts(refund).await;
    assert_eq!(
        attempts
            .iter()
            .map(|a| (a.0, a.1.as_str(), a.2.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "dispatch", "unknown"), (2, "result", "succeeded")]
    );
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, refund)
            .await
            .unwrap(),
        RefundStep::Skipped,
        "refund yang sudah berhasil tidak dikirim lagi"
    );
    assert_eq!((gateway.calls(), gateway.distinct_refunds()), (1, 1));
    let refund_events = w.events_of(refund).await;
    audit_support::assert_event_complete(action_of(&refund_events, "refund_dispatched"), "e_08");
    let succeeded = action_of(&refund_events, "refund_succeeded");
    audit_support::assert_event_complete(succeeded, "e_08");
    assert!(!succeeded.to_string().contains("SIMRF-"), "{succeeded}");
    let d = w.detail(&o).await;
    assert_eq!(d["refund"]["status"], "succeeded", "{d}");

    // Riwayat pesanan memuat refund yang sama.
    let r = w.get(Some(&o.token), BOOK).await;
    let listed = r.json()["data"]["items"].as_array().unwrap().clone();
    let mine = listed
        .iter()
        .find(|i| i["order_id"] == id.as_str())
        .unwrap();
    assert_eq!(mine["refund"]["status"], "succeeded", "{mine}");
}

// trace: US-805 AC3 (RF-02: kurang dari PB-01 tidak ada refund; tetap "Dibatalkan pasien" dan slot dilepas), AC1
// (konfirmasi nominal: nominal lain ditolak 3230 tanpa efek), TC-US-805-3
#[tokio::test]
async fn cancelling_inside_pb_01_needs_a_confirmation_of_zero_and_creates_no_refund() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(2), Fate::Confirmed).await;

    let r = w.terms(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let t = r.json()["data"].clone();
    assert_eq!(t["can_cancel"], true, "{t}");
    assert_eq!(t["refund"]["eligible"], false, "{t}");
    assert_eq!(t["refund"]["amount_idr"], 0, "{t}");

    // Mengonfirmasi nominal refund yang tidak berlaku (layar basi) atau menyertakan biaya transaksi: 3230 tanpa efek.
    let events_before = w.events_of(o.id).await.len();
    for wrong in [SERVICE_IDR, SERVICE_IDR + FEE_IDR, 1] {
        let r = w.cancel_paid(&o, wrong).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3230"), "{}", r.body);
        assert_eq!(w.status(o.id).await.0, "confirmed");
    }
    assert_eq!((w.holds(o.id).await, w.refund_count(o.id).await), (1, 0));
    assert_eq!(w.events_of(o.id).await.len(), events_before);

    // Konfirmasi tanpa refund: dibatalkan, slot dilepas, tanpa refund dan tanpa event refund.
    let r = w.cancel_paid(&o, 0).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "cancelled_by_patient");
    assert!(d["refund"].is_null(), "{d}");
    assert_eq!(w.status(o.id).await.0, "cancelled_by_patient");
    assert_eq!((w.holds(o.id).await, w.refund_count(o.id).await), (0, 0));
    let events = w.events_of(o.id).await;
    audit_support::assert_event_complete(
        action_of(&events, "patient_order_cancelled_paid"),
        "e_09",
    );
    let refund_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.audit_outbox WHERE payload ->> 'action_name' = 'refund_created' \
            AND payload ->> 'tenant_id' = $1",
    )
    .bind(o.partner.hyphenated().to_string())
    .fetch_one(&w.relay)
    .await
    .unwrap();
    assert_eq!(refund_events, 0);
    // TD-1801: tanpa refund tidak ada pemberitahuan "refund dibuat".
    assert_eq!(w.notices(o.id).await, (vec![], vec![]));

    // Nominal tanpa refund tidak dapat diubah menjadi refund sesudahnya: pesanan sudah dibatalkan (kiriman ulang).
    let again = w.cancel_paid(&o, SERVICE_IDR).await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    assert_eq!(w.refund_count(o.id).await, 0);
}

// trace: US-805 AC4 (tombol batal tidak tersedia: Check-in, status akhir; belum dibayar), KU-03 (pesanan pasien lain =
// 404), 3231 (jadwal sudah mulai), ADR-034 (badan salah), AB-17 (PB-01 tak ada saat harga dikunci = gagal-tertutup)
#[tokio::test]
async fn paid_cancellation_is_refused_outside_its_rules_without_any_effect() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let path = format!("{BOOK}/{}/cancel-paid", o.id);
    let terms_path = format!("{BOOK}/{}/cancellation-terms", o.id);

    // Tanpa token 401.
    let r = common::request_json(
        w.addr,
        "POST",
        &path,
        &[],
        &json!({"accepted_refund_idr": 0}),
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w.get(None, &terms_path).await;
    assert_eq!(r.status, 401, "{}", r.body);
    // Pasien lain dan ID bukan UUID: 404 3001 dengan jawaban sama.
    let stranger = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let theirs = w
        .cancel_paid_as(
            &stranger.token,
            o.id,
            &json!({"accepted_refund_idr": SERVICE_IDR}),
        )
        .await;
    let none = w
        .cancel_paid_as(
            &stranger.token,
            new_id(),
            &json!({"accepted_refund_idr": SERVICE_IDR}),
        )
        .await;
    assert_eq!(
        (theirs.status, rc(&theirs).as_str()),
        (404, "3001"),
        "{}",
        theirs.body
    );
    assert_eq!(
        theirs.json()["metadata"]["message"],
        none.json()["metadata"]["message"]
    );
    let r = w.get(Some(&stranger.token), &terms_path).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/bukan-uuid/cancel-paid"),
        &[&World::bearer(&o)],
        &json!({"accepted_refund_idr": 0}),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    // Badan salah: tanpa content-type 415, JSON rusak 400, field hilang/tak dikenal/di luar rentang 422.
    let r = common::request_with_body(
        w.addr,
        "POST",
        &path,
        &[&World::bearer(&o)],
        Some(br#"{"accepted_refund_idr": 0}"#),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let r = common::request_with_body(
        w.addr,
        "POST",
        &path,
        &[&World::bearer(&o), "Content-Type: application/json"],
        Some(b"{"),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    for body in [
        json!({}),
        json!({"accepted_refund_idr": -1}),
        json!({"accepted_refund_idr": 1_000_000_000_000_i64}),
        json!({"accepted_refund_idr": "110000"}),
        json!({"accepted_refund_idr": SERVICE_IDR, "extra": 1}),
    ] {
        let r = w.cancel_paid_as(&o.token, o.id, &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{body}: {}",
            r.body
        );
    }
    // Pesanan "Terkonfirmasi" tetap tidak dapat dibatalkan lewat /cancel (khusus sebelum bayar).
    let r = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/{}/cancel", o.id),
        &[&World::bearer(&o)],
        &json!({}),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.status(o.id).await.0, "confirmed");
    assert_eq!((w.holds(o.id).await, w.refund_count(o.id).await), (1, 0));

    // Status yang tidak dapat dibatalkan sesudah bayar (AC4): belum dibayar, Check-in, dibatalkan sistem.
    for fate in [
        Fate::AwaitingPayment,
        Fate::CheckedIn,
        Fate::CancelledBySystem,
    ] {
        let x = w.order(now() + Duration::hours(72), fate).await;
        let r = w.terms(&x).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
        assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);
        let d = w.detail(&x).await;
        assert_eq!(d["can_cancel_paid"], false, "{d}");
        let status_before = w.status(x.id).await;
        let r = w.cancel_paid(&x, 0).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
        let r = w.cancel_paid(&x, SERVICE_IDR).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
        assert_eq!(w.status(x.id).await, status_before);
        assert_eq!(w.refund_count(x.id).await, 0);
    }

    // Jadwal sudah mulai: 3231; hak refund atas ketidakhadiran pihak lain (RF-04/05/18) tidak hilang.
    let started = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let r = w.terms(&started).await;
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    assert_eq!(w.detail(&started).await["can_cancel_paid"], false);
    for accepted in [0, SERVICE_IDR] {
        let r = w.cancel_paid(&started, accepted).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3231"), "{}", r.body);
    }
    assert_eq!(w.status(started.id).await.0, "confirmed");
    assert_eq!(
        (w.holds(started.id).await, w.refund_count(started.id).await),
        (1, 0)
    );

    // PB-01 yang berlaku saat harga dikunci tidak ada (harga dikunci sebelum parameter pertama, sehingga tidak ada
    // salinan PB-01 di harga terkunci): gagal-tertutup 503, bukan memakai nilai sekarang (AB-17); tanpa efek.
    let old = w
        .order_locked_at(
            now() + Duration::hours(72),
            Fate::Confirmed,
            Some(now() - Duration::days(3_650)),
        )
        .await;
    let r = w.terms(&old).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    let r = w.cancel_paid(&old, SERVICE_IDR).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert_eq!(w.status(old.id).await.0, "confirmed");
    assert_eq!(
        (w.holds(old.id).await, w.refund_count(old.id).await),
        (1, 0)
    );

    // Semua penolakan tanpa efek pada pesanan pertama.
    let events = w.events_of(o.id).await;
    assert_eq!(action_count(&events, "patient_order_cancelled_paid"), 0);
    common::assert_gagal(
        "POST",
        "/patient/v1/clinic-lab-registrations/{order_id}/cancel-paid",
    );
    common::assert_gagal(
        "GET",
        "/patient/v1/clinic-lab-registrations/{order_id}/cancellation-terms",
    );
}

// trace: AB-17 dan US-812 AC2 (nilai PB-01 saat pembayaran dibuat yang berlaku, bukan nilai sesudahnya), US-805 AC1,
// US-806 AC1 (RF-01), TD-1608 (salinan PB-01 di harga terkunci, DD A8.8): negatif = perubahan PB-01 sesudah harga
// dikunci tidak berpengaruh, salinan hilang = 503 tanpa efek dan tanpa jatuh ke riwayat parameter; salinan berlingkup
// lain ditolak database (TD-2805, ck_order_parameter_snapshot_pb01_scope)
#[tokio::test]
async fn a_later_pb_01_change_never_changes_an_already_locked_registration() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let past = w.past_pb_01().await;
    let (current, current_hours) = w.current_pb_01().await;
    // Skenario hanya bermakna bila nilai sekarang lebih panjang dari sisa waktu 12 jam (seed PRD §3.7: 24 jam).
    assert!(current_hours > 12, "PB-01 sekarang {current_hours} jam");

    // Harga dikunci saat PB-01 klinik masih 6 jam; sesudahnya PB-01 berubah menjadi nilai sekarang.
    let o = w
        .order_locked_at(
            now() + Duration::hours(12),
            Fate::Confirmed,
            Some(now() - Duration::days(400)),
        )
        .await;
    let (lock, _) = w.lock_of(o.id).await;
    let snap = w.snapshots(lock).await;
    assert_eq!(snap.len(), 1, "{snap:?}");
    assert_eq!(
        (snap[0].0, snap[0].1.as_str(), snap[0].2.as_str(), snap[0].3),
        (past, "pb_01", "clinic_registration", PAST_PB01_HOURS)
    );
    let r = w.terms(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let t = r.json()["data"].clone();
    assert_eq!(t["refund"]["eligible"], true, "{t}");
    assert_eq!(t["refund"]["window_hours"], PAST_PB01_HOURS, "{t}");
    assert_eq!(t["refund"]["amount_idr"], SERVICE_IDR, "{t}");
    let r = w.cancel_paid(&o, SERVICE_IDR).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["refund"]["amount_idr"], SERVICE_IDR);
    assert_eq!(w.refund_count(o.id).await, 1);

    // Pembanding: pesanan yang dikunci sekarang membawa nilai sekarang, sehingga 12 jam sebelum jadwal tanpa refund.
    let fresh = w.order(now() + Duration::hours(12), Fate::Confirmed).await;
    let (fresh_lock, _) = w.lock_of(fresh.id).await;
    let fresh_snap = w.snapshots(fresh_lock).await;
    assert_eq!(fresh_snap.len(), 1, "{fresh_snap:?}");
    assert_eq!((fresh_snap[0].0, fresh_snap[0].3), (current, current_hours));
    let t = w.terms(&fresh).await.json()["data"].clone();
    assert_eq!(t["refund"]["eligible"], false, "{t}");
    assert_eq!(t["refund"]["window_hours"], current_hours, "{t}");
    assert_eq!(t["refund"]["amount_idr"], 0, "{t}");

    // Salinan PB-01 hilang walaupun riwayat punya nilai pada waktu kunci: 503 tanpa efek (tidak membaca riwayat).
    let missing = w
        .order_with(now() + Duration::hours(72), Fate::Confirmed, None, false)
        .await;
    // Salinan PB-01 berlingkup jenis pesanan lain (lab) untuk pesanan klinik: ditolak database (TD-2805), sehingga
    // pesanan itu tanpa salinan dan juga 503 tanpa efek.
    let wrong = w
        .order_with(now() + Duration::hours(72), Fate::Confirmed, None, false)
        .await;
    let (wrong_lock, _) = w.lock_of(wrong.id).await;
    let err = sqlx::query(
        "INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, \
             scope_key, value_number, unit) \
         SELECT $1, $2, b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b \
          WHERE b.param_code = 'pb_01' AND b.scope_key = 'lab_registration' AND b.deleted_at IS NULL \
            AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1",
    )
    .bind(new_id())
    .bind(wrong_lock)
    .execute(&w.owner)
    .await
    .expect_err("salinan PB-01 berlingkup lain ditolak database (TD-2805)");
    assert_pb01_scope_rejected(&err);
    for bad in [&missing, &wrong] {
        let r = w.terms(bad).await;
        assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
        for accepted in [0, SERVICE_IDR] {
            let r = w.cancel_paid(bad, accepted).await;
            assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
        }
        assert_eq!(w.status(bad.id).await.0, "confirmed");
        assert_eq!(
            (w.holds(bad.id).await, w.refund_count(bad.id).await),
            (1, 0)
        );
        let events = w.events_of(bad.id).await;
        assert_eq!(action_count(&events, "patient_order_cancelled_paid"), 0);
    }
}

// trace: US-801 AC3 (aturan pembatalan di ringkasan pembayaran), AB-17 dan US-812 AC2 (nilai PB-01 saat pembayaran
// dibuat yang mengikat), TD-1041 paruh pertama (sesudah bayar dari salinan di harga terkunci, TD-1608), KEPUTUSAN-2321
// (nilai tidak tersedia = `null` + log, bukan 500). Negatif: nilai sekarang tidak pernah bocor ke pesanan yang sudah
// dibayar; salinan hilang, berlingkup lain, atau tidak pernah ada = `cancellation_policy` null dengan 200
#[tokio::test]
async fn payment_options_after_payment_show_the_locked_pb_01_never_the_current_value() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    w.past_pb_01().await;
    let (_, current_hours) = w.current_pb_01().await;
    assert_ne!(current_hours, PAST_PB01_HOURS);
    let rfc = &time::format_description::well_known::Rfc3339;
    let cutoff = |policy: &Value| {
        OffsetDateTime::parse(policy["refund_cutoff_at"].as_str().unwrap(), rfc).unwrap()
    };
    let start = now() + Duration::hours(72);

    // Dibayar saat PB-01 klinik masih 6 jam; PB-01 sesudahnya berubah ke nilai sekarang. Ringkasan memakai 6 jam,
    // sama dengan syarat pembatalan sesudah bayar.
    for fate in [Fate::Confirmed, Fate::CheckedIn] {
        let o = w
            .order_locked_at(start, fate, Some(now() - Duration::days(400)))
            .await;
        let d = w.payment_options(&o).await;
        let policy = &d["cancellation_policy"];
        assert_eq!(policy["refund_window_hours"], PAST_PB01_HOURS, "{d}");
        assert_ne!(policy["refund_window_hours"], current_hours, "{d}");
        assert_eq!(cutoff(policy), o.start - Duration::hours(PAST_PB01_HOURS));
        assert_eq!(policy["refund_cutoff_passed"], false, "{d}");
        assert_eq!(d["payable"], false, "{d}");
        if fate == Fate::Confirmed {
            let t = w.terms(&o).await.json()["data"].clone();
            assert_eq!(
                t["refund"]["window_hours"], policy["refund_window_hours"],
                "{t}"
            );
        }
    }

    // Dibayar sekarang: salinan = nilai sekarang; batas yang sudah lewat tampil apa adanya (RF-02).
    let near = w.order(now() + Duration::hours(1), Fate::Confirmed).await;
    let policy = w.payment_options(&near).await["cancellation_policy"].clone();
    assert_eq!(policy["refund_window_hours"], current_hours, "{policy}");
    assert_eq!(cutoff(&policy), near.start - Duration::hours(current_hours));
    assert_eq!(policy["refund_cutoff_passed"], true, "{policy}");

    // Sebelum bayar tidak berubah: PB-01 yang berlaku sekarang.
    let waiting = w.order(start, Fate::AwaitingPayment).await;
    let policy = w.payment_options(&waiting).await["cancellation_policy"].clone();
    assert_eq!(policy["refund_window_hours"], current_hours, "{policy}");
    assert_eq!(
        cutoff(&policy),
        waiting.start - Duration::hours(current_hours)
    );

    // Salinan hilang (riwayat punya nilai pada waktu kunci), salinan berlingkup lain (lab untuk pesanan klinik; ditolak
    // database sejak TD-2805, sehingga tanpa salinan), dan harga dikunci sebelum ada PB-01: 200 dengan aturan
    // pembatalan null, tanpa jatuh ke nilai sekarang atau riwayat.
    let missing = w.order_with(start, Fate::Confirmed, None, false).await;
    let wrong = w.order_with(start, Fate::Confirmed, None, false).await;
    let (wrong_lock, _) = w.lock_of(wrong.id).await;
    let err = sqlx::query(
        "INSERT INTO app.order_parameter_snapshot (id, order_price_lock_id, business_parameter_id, param_code, \
             scope_key, value_number, unit) \
         SELECT $1, $2, b.id, b.param_code, b.scope_key, b.value_number, b.unit FROM app.business_parameter b \
          WHERE b.param_code = 'pb_01' AND b.scope_key = 'lab_registration' AND b.deleted_at IS NULL \
            AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1",
    )
    .bind(new_id())
    .bind(wrong_lock)
    .execute(&w.owner)
    .await
    .expect_err("salinan PB-01 berlingkup lain ditolak database (TD-2805)");
    assert_pb01_scope_rejected(&err);
    let before_any = w
        .order_locked_at(start, Fate::Confirmed, Some(now() - Duration::days(3_650)))
        .await;
    for bad in [&missing, &wrong, &before_any] {
        let d = w.payment_options(bad).await;
        assert_eq!(d["cancellation_policy"], Value::Null, "{d}");
        assert_eq!(d["order_id"], bad.id.hyphenated().to_string(), "{d}");
        // Hanya membaca: pesanan tetap "Terkonfirmasi" tanpa refund.
        assert_eq!(w.status(bad.id).await.0, "confirmed");
        assert_eq!(w.refund_count(bad.id).await, 0);
    }
}

/// Penolakan database atas salinan PB-01 yang lingkupnya bukan jenis pesanan harga terkunci (TD-2805, migrasi
/// 20261229100000): `check_violation` dengan constraint bernama `ck_order_parameter_snapshot_pb01_scope`.
fn assert_pb01_scope_rejected(err: &sqlx::Error) {
    let db = err.as_database_error().expect("galat database");
    assert_eq!(
        (db.code().as_deref(), db.constraint()),
        (
            Some("23514"),
            Some("ck_order_parameter_snapshot_pb01_scope")
        ),
        "{err}"
    );
}

/// Pernyataan pengisian di antara penanda migrasi TD-1608.
fn backfill_statement() -> &'static str {
    let start = BACKFILL_MIGRATION
        .find("-- pengisian-pb01-mulai")
        .expect("penanda mulai");
    let body = &BACKFILL_MIGRATION[start..];
    let body = &body[body.find('\n').expect("baris penanda mulai") + 1..];
    let end = body
        .find("-- pengisian-pb01-selesai")
        .expect("penanda selesai");
    body[..end].trim().trim_end_matches(';')
}

// trace: TD-1608 (migrasi pengisian salinan PB-01 pesanan lama, DD A8.8), AB-17 (nilai saat harga dikunci), ADR-004
// (hanya baris baru, tanpa mengubah baris lama): salinan = baris riwayat yang berlaku saat harga dikunci (bukan nilai
// sekarang), tanpa nilai berlaku = tanpa salinan (tetap 503), salinan yang sudah ada tidak digandakan, idempoten
#[tokio::test]
async fn the_backfill_migration_copies_the_pb_01_value_in_force_at_lock_time_once() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let past = w.past_pb_01().await;
    let (current, current_hours) = w.current_pb_01().await;
    let start = now() + Duration::hours(72);

    // Pesanan lama tanpa salinan: dikunci saat PB-01 6 jam, dikunci sekarang, dan dikunci sebelum ada PB-01.
    let old = w
        .order_with(
            start,
            Fate::Confirmed,
            Some(now() - Duration::days(400)),
            false,
        )
        .await;
    let recent = w.order_with(start, Fate::Confirmed, None, false).await;
    let before_any = w
        .order_with(
            start,
            Fate::Confirmed,
            Some(now() - Duration::days(3_650)),
            false,
        )
        .await;
    // Pesanan yang sudah membawa salinan dari jalur pembayaran.
    let copied = w.order(start, Fate::Confirmed).await;
    let locks = [
        w.lock_of(old.id).await,
        w.lock_of(recent.id).await,
        w.lock_of(before_any.id).await,
        w.lock_of(copied.id).await,
    ];
    let copied_before = w.snapshots(locks[3].0).await;
    assert_eq!(copied_before.len(), 1);
    for (lock, _) in &locks[..3] {
        assert!(w.snapshots(*lock).await.is_empty());
    }
    let r = w.terms(&recent).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);

    let first = sqlx::query(backfill_statement())
        .execute(&w.owner)
        .await
        .unwrap();
    assert!(first.rows_affected() >= 2, "{}", first.rows_affected());

    let want = [
        (old.id, locks[0], past, PAST_PB01_HOURS),
        (recent.id, locks[1], current, current_hours),
    ];
    for (order, (lock, locked_at), parameter, hours) in want {
        let snap = w.snapshots(lock).await;
        assert_eq!(
            snap,
            vec![(
                parameter,
                "pb_01".to_string(),
                "clinic_registration".to_string(),
                hours,
                "hour".to_string(),
                locked_at,
                None
            )],
            "{order}"
        );
    }
    assert!(w.snapshots(locks[2].0).await.is_empty());
    assert_eq!(w.snapshots(locks[3].0).await, copied_before);

    // Hasil pembatalan mengikuti nilai saat harga dikunci; pesanan tanpa nilai berlaku tetap gagal-tertutup.
    let t = w.terms(&old).await.json()["data"].clone();
    assert_eq!(t["refund"]["window_hours"], PAST_PB01_HOURS, "{t}");
    let t = w.terms(&recent).await.json()["data"].clone();
    assert_eq!(t["refund"]["window_hours"], current_hours, "{t}");
    let r = w.terms(&before_any).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);

    // Idempoten: putaran kedua tidak menulis apa pun.
    let second = sqlx::query(backfill_statement())
        .execute(&w.owner)
        .await
        .unwrap();
    assert_eq!(second.rows_affected(), 0);
}

// trace: AB-36/US-806 AC2 (satu refund per pesanan), ADR-015 butir 5-6 (pesanan dikunci), KU-05
#[tokio::test]
async fn two_simultaneous_cancellations_create_exactly_one_refund() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let (a, b) = tokio::join!(
        w.cancel_paid(&o, SERVICE_IDR),
        w.cancel_paid(&o, SERVICE_IDR)
    );
    for r in [&a, &b] {
        assert_eq!((r.status, rc(r).as_str()), (200, "0000"), "{}", r.body);
        assert_eq!(r.json()["data"]["status"], "cancelled_by_patient");
    }
    assert_eq!(w.refund_count(o.id).await, 1);
    let (refund, ..) = w.refund(o.id).await;
    assert_eq!(w.obligations(refund).await.len(), 1);
    let events = w.events_of(o.id).await;
    assert_eq!(action_count(&events, "patient_order_cancelled_paid"), 1);
    let history = w.refund_history(refund).await;
    assert_eq!(history.len(), 1);
}

// trace: US-808 AC2 (gagal -> "Gagal", antrean Keuangan, pasien: sedang ditangani, Keuangan dapat memproses ulang),
// AB-32, ADR-015 butir 6 (kunci idempotensi = ID refund; percobaan ulang tidak menggandakan refund)
#[tokio::test]
async fn a_failed_refund_waits_for_finance_and_is_requeued_with_the_same_idempotency_key() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, refund) = w.cancelled_with_refund().await;
    let gateway =
        SimulatedRefundGateway::new(vec![SimulatedRefund::Fail, SimulatedRefund::Succeed]);

    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, refund)
            .await
            .unwrap(),
        RefundStep::Failed
    );
    assert_eq!(w.refund_state(refund).await, ("failed".to_string(), 2));
    assert_eq!(
        w.attempts(refund).await,
        vec![
            (1, "dispatch".to_string(), "unknown".to_string(), None),
            (
                2,
                "result".to_string(),
                "failed".to_string(),
                Some("refund_rejected".to_string())
            ),
        ]
    );
    // TD-1603: pasien diberi tahu lewat email dan kotak notifikasi (refund sedang ditangani), tujuan = pesanan; sesudah
    // pemberitahuan "refund dibuat" dari transaksi pembatalan (TD-1801).
    let (inbox, mail) = w.notices(o.id).await;
    assert_eq!(
        inbox,
        vec![
            (
                o.account,
                "refund_created".to_string(),
                "patient_order".to_string()
            ),
            (
                o.account,
                "refund_failed".to_string(),
                "patient_order".to_string()
            )
        ]
    );
    assert_eq!(
        mail,
        vec![
            format!(
                "notification_email:refund_created:{}:{}",
                o.id.hyphenated(),
                o.account.hyphenated()
            ),
            format!(
                "notification_email:refund_failed:{}:{}",
                o.id.hyphenated(),
                o.account.hyphenated()
            )
        ]
    );
    // Pasien: "sedang ditangani" (bukan "Gagal"); tanpa kode galat penyedia.
    let d = w.detail(&o).await;
    assert_eq!(d["refund"]["status"], "handling", "{d}");
    assert!(!d.to_string().contains("refund_rejected"), "{d}");
    // Tidak dikirim ulang sebelum Keuangan memprosesnya: eksekusi dan sapuan melewatinya.
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, refund)
            .await
            .unwrap(),
        RefundStep::Skipped
    );
    assert_eq!(gateway.calls_for(refund), 1);
    let report = sweep_refunds(
        &w.app,
        &SystemClock,
        Some(&gateway),
        RefundSettings::DEFAULT,
    )
    .await
    .unwrap();
    assert_eq!(w.refund_state(refund).await.0, "failed", "{report:?}");
    assert_eq!(gateway.calls_for(refund), 1);

    // Keuangan memproses ulang: hanya refund "Gagal".
    let finance = w.finance_account().await;
    let correlation = foundation::CorrelationId::new();
    let actor = |id: Uuid| {
        audit::Actor::account(
            id,
            audit::Code::new("rs_admin").unwrap(),
            vec![audit::Code::new("finance").unwrap()],
        )
    };
    let context = || {
        audit::AuditContext::new(
            correlation,
            audit::Source::component(audit::SourceComponent::Backoffice)
                .ip("203.0.113.9".parse().unwrap()),
        )
    };
    assert!(
        requeue_failed_refund(
            &w.app,
            &SystemClock,
            refund,
            finance,
            actor(finance),
            context(),
            correlation
        )
        .await
        .unwrap()
    );
    assert_eq!(w.refund_state(refund).await, ("processing".to_string(), 3));
    let history = w.refund_history(refund).await;
    assert_eq!(
        history[2],
        (
            3,
            Some("failed".to_string()),
            "processing".to_string(),
            "rs_admin".to_string(),
            Some("finance_requeue".to_string())
        )
    );
    let events = w.events_of(refund).await;
    audit_support::assert_event_complete(action_of(&events, "refund_requeued"), "e_08");
    assert_eq!(
        action_of(&events, "refund_requeued")["actor_account_id"],
        finance.hyphenated().to_string()
    );
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, refund)
            .await
            .unwrap(),
        RefundStep::Succeeded
    );
    assert_eq!(w.refund_state(refund).await, ("succeeded".to_string(), 4));
    // Kunci idempotensi sama: satu refund di penyedia walau dua panggilan.
    assert_eq!(gateway.calls_for(refund), 2);
    assert_eq!(w.attempts(refund).await.len(), 4);
    // Putaran = versi riwayat saat Diproses dimulai (TD-1610): putaran pertama v1, setelah Keuangan v3.
    assert_eq!(w.rounds(refund).await, vec![1, 1, 3, 3]);
    // TD-1603: berhasil juga diberitahukan; memproses ulang oleh Keuangan tidak memberi tahu.
    let (inbox, mail) = w.notices(o.id).await;
    let kinds: Vec<&str> = inbox.iter().map(|n| n.1.as_str()).collect();
    assert_eq!(
        kinds,
        ["refund_created", "refund_failed", "refund_succeeded"]
    );
    assert_eq!(mail.len(), 3, "{mail:?}");
    // Memproses ulang refund yang sudah berhasil atau tidak ada: tanpa efek.
    for target in [refund, new_id()] {
        assert!(
            !requeue_failed_refund(
                &w.app,
                &SystemClock,
                target,
                finance,
                actor(finance),
                context(),
                correlation
            )
            .await
            .unwrap()
        );
    }
    assert_eq!(w.refund_state(refund).await.0, "succeeded");
}

// trace: US-808 AC4 (Diproses lebih dari PB-19 tanpa konfirmasi -> "Perlu dicek", antrean Keuangan, tidak dieksekusi
// ulang sebelum status penyedia diketahui), AB-35; hasil tidak diketahui dan "diterima" tidak dianggap berhasil
#[tokio::test]
async fn unconfirmed_refunds_become_needs_review_after_pb_19_and_are_never_sent_again() {
    let _serial = SERIAL.lock().await;
    let w = world().await;

    // Penyedia tidak menjawab (hasil tidak diketahui): tetap Diproses, tidak dikirim ulang, lalu Perlu dicek.
    let (o1, r1) = w.cancelled_with_refund().await;
    let timeout = SimulatedRefundGateway::new(vec![SimulatedRefund::Timeout]);
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &timeout, r1)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    assert_eq!(w.refund_state(r1).await, ("processing".to_string(), 1));
    assert_eq!(
        w.attempts(r1).await,
        vec![
            (1, "dispatch".to_string(), "unknown".to_string(), None),
            (
                2,
                "result".to_string(),
                "unknown".to_string(),
                Some("gateway_timeout".to_string())
            ),
        ]
    );
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &timeout, r1)
            .await
            .unwrap(),
        RefundStep::Skipped,
        "satu pengiriman per putaran Diproses"
    );
    assert_eq!(timeout.calls(), 1);
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &timeout, r1, GRACE)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    assert_eq!(w.detail(&o1).await["refund"]["status"], "processing");

    // Penyedia menerima tetapi belum final.
    let (_o2, r2) = w.cancelled_with_refund().await;
    let accept = SimulatedRefundGateway::new(vec![SimulatedRefund::AcceptThenSucceed]);
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &accept, r2)
            .await
            .unwrap(),
        RefundStep::Accepted
    );
    assert_eq!(w.refund_state(r2).await.0, "processing");
    assert_eq!(
        w.attempts(r2).await[1],
        (2, "result".to_string(), "accepted".to_string(), None)
    );

    // Belum melewati PB-19 (48 jam): tidak ditandai.
    let soon = FixedClock::new(now() + Duration::hours(47));
    assert_eq!(flag_stale_refunds(&w.app, &soon, 100).await.unwrap(), 0);
    assert_eq!(w.refund_state(r1).await.0, "processing");
    // Lewat PB-19: kedua refund "Perlu dicek" oleh sistem (E-08, alasan pb_19_elapsed).
    let late = FixedClock::new(now() + Duration::hours(49));
    let flagged = flag_stale_refunds(&w.app, &late, 100).await.unwrap();
    assert!(flagged >= 2, "{flagged}");
    for r in [r1, r2] {
        assert_eq!(w.refund_state(r).await, ("needs_review".to_string(), 2));
        let h = w.refund_history(r).await;
        assert_eq!(
            h[1],
            (
                2,
                Some("processing".to_string()),
                "needs_review".to_string(),
                "system".to_string(),
                Some("pb_19_elapsed".to_string())
            )
        );
        let events = w.events_of(r).await;
        audit_support::assert_event_complete(action_of(&events, "refund_needs_review"), "e_08");
    }
    assert_eq!(w.detail(&o1).await["refund"]["status"], "handling");
    // Ditandai sekali saja.
    assert_eq!(flag_stale_refunds(&w.app, &late, 100).await.unwrap(), 0);

    // AB-35: tidak dieksekusi ulang dan tidak dapat diproses ulang Keuangan sebelum status penyedia diketahui.
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &timeout, r1)
            .await
            .unwrap(),
        RefundStep::Skipped
    );
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &accept, r2)
            .await
            .unwrap(),
        RefundStep::Skipped
    );
    assert_eq!((timeout.calls(), accept.calls()), (1, 1));
    let finance = w.finance_account().await;
    let correlation = foundation::CorrelationId::new();
    let requeued = requeue_failed_refund(
        &w.app,
        &SystemClock,
        r2,
        finance,
        audit::Actor::account(
            finance,
            audit::Code::new("rs_admin").unwrap(),
            vec![audit::Code::new("finance").unwrap()],
        ),
        audit::AuditContext::new(
            correlation,
            audit::Source::component(audit::SourceComponent::Backoffice)
                .ip("203.0.113.9".parse().unwrap()),
        ),
        correlation,
    )
    .await
    .unwrap();
    assert!(!requeued);
    assert_eq!(w.refund_state(r2).await.0, "needs_review");

    // Status penyedia ditanyakan: hasil tidak diketahui tetap Perlu dicek; "diterima" menunggu; lalu berhasil.
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &timeout, r1, GRACE)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    assert_eq!(w.refund_state(r1).await.0, "needs_review");
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &accept, r2, GRACE)
            .await
            .unwrap(),
        RefundStep::Accepted
    );
    assert_eq!(w.refund_state(r2).await.0, "needs_review");
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &accept, r2, GRACE)
            .await
            .unwrap(),
        RefundStep::Succeeded
    );
    assert_eq!(w.refund_state(r2).await, ("succeeded".to_string(), 3));
    assert_eq!(
        w.refund_history(r2).await[2].4.as_deref(),
        Some("provider_confirmed")
    );
    // Sudah final: jawaban penyedia berikutnya tanpa efek.
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &accept, r2, GRACE)
            .await
            .unwrap(),
        RefundStep::Skipped
    );
    // Tanpa penyedia terpasang sapuan hanya menandai PB-19 (Keuangan menangani manual, KEPUTUSAN-2029).
    let report = sweep_refunds(&w.app, &late, None, RefundSettings::DEFAULT)
        .await
        .unwrap();
    assert_eq!((report.dispatched, report.settled), (0, 0));
    assert_eq!(w.refund_state(r1).await.0, "needs_review");
}

/// Penyedia yang selalu galat (menguji pemetaan galat penyedia ke status refund).
struct ErrGateway(GatewayError);

impl RefundGateway for ErrGateway {
    fn provider(&self) -> &'static str {
        "err"
    }
    fn refund<'a>(&'a self, _: &'a RefundRequest) -> GatewayFuture<'a, RefundAnswer> {
        Box::pin(async move { Err(self.0) })
    }
    fn refund_status(&self, _: Uuid) -> GatewayFuture<'_, RefundAnswer> {
        Box::pin(async move { Err(self.0) })
    }
}

// trace: US-808 AC1-AC2 (galat penyedia yang pasti = Gagal; galat transport = hasil tidak diketahui)
/// Penyedia yang tidak mengenal kunci apa pun dan menghitung pertanyaan status (TD-1614).
#[derive(Default)]
struct UnknownKeyGateway {
    asked: std::sync::Mutex<Vec<Uuid>>,
}

impl UnknownKeyGateway {
    /// Pertanyaan status untuk kunci `key` (database bersama: refund test lain juga dapat ditanyakan).
    fn asked_for(&self, key: Uuid) -> usize {
        self.asked
            .lock()
            .unwrap()
            .iter()
            .filter(|k| **k == key)
            .count()
    }
}

impl RefundGateway for UnknownKeyGateway {
    fn provider(&self) -> &'static str {
        "unknown_key"
    }
    fn refund<'a>(&'a self, _: &'a RefundRequest) -> GatewayFuture<'a, RefundAnswer> {
        Box::pin(async move { Err(GatewayError::Unavailable) })
    }
    fn refund_status(&self, key: Uuid) -> GatewayFuture<'_, RefundAnswer> {
        self.asked.lock().unwrap().push(key);
        Box::pin(async move { Ok(RefundAnswer::NotFound) })
    }
}

// trace: TD-1614 (konfirmasi tidak menanyakan refund yang baru dikirim instans lain; masa tenggang sebelum "kunci tidak
// dikenal penyedia" dianggap Gagal), AB-35, US-808 AC2
#[tokio::test]
async fn an_unknown_key_at_the_provider_fails_only_after_the_grace_period_and_in_flight_dispatches_are_left_alone()
 {
    let _serial = SERIAL.lock().await;
    let w = world().await;

    // 1. Instans lain baru menulis dispatch dan masih memanggil penyedia: sapuan tidak mengirim ulang dan tidak
    //    menanyakan statusnya selama masa tenggang.
    let (_o, in_flight) = w.cancelled_with_refund().await;
    w.dispatch_in_flight(in_flight).await;
    let gateway = UnknownKeyGateway::default();
    let report = sweep_refunds(
        &w.app,
        &SystemClock,
        Some(&gateway),
        RefundSettings::DEFAULT,
    )
    .await
    .unwrap();
    assert_eq!(
        w.refund_state(in_flight).await,
        ("processing".to_string(), 1)
    );
    assert_eq!(w.attempts(in_flight).await.len(), 1, "{report:?}");
    assert_eq!(
        gateway.asked_for(in_flight),
        0,
        "dispatch muda tanpa hasil tidak ditanyakan"
    );

    // 2. Hasil panggilan tidak diketahui (galat transport) lalu penyedia menjawab "tidak dikenal": dalam masa tenggang
    //    tetap Diproses, tanpa event status baru.
    let (o, unknown) = w.cancelled_with_refund().await;
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, unknown)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &gateway, unknown, GRACE)
            .await
            .unwrap(),
        RefundStep::Unknown
    );
    assert_eq!(w.refund_state(unknown).await, ("processing".to_string(), 1));
    assert_eq!(w.refund_history(unknown).await.len(), 1);
    assert_eq!(w.detail(&o).await["refund"]["status"], "processing");

    // 3. Sesudah masa tenggang (tenggang 0 = dispatch sudah lebih tua): "tidak dikenal" = Gagal (antrean Keuangan) dengan
    //    alasan refund_not_found; dispatch tanpa hasil yang melewati tenggang juga ditanyakan.
    let no_grace = RefundSettings {
        unknown_grace: std::time::Duration::ZERO,
        ..RefundSettings::DEFAULT
    };
    let report = sweep_refunds(&w.app, &SystemClock, Some(&gateway), no_grace)
        .await
        .unwrap();
    assert_eq!(report.dispatched, 0, "{report:?}");
    for r in [in_flight, unknown] {
        assert_eq!(w.refund_state(r).await, ("failed".to_string(), 2), "{r}");
        let h = w.refund_history(r).await;
        assert_eq!(
            (h[1].3.as_str(), h[1].4.as_deref()),
            ("system", Some("refund_not_found"))
        );
        let events = w.events_of(r).await;
        audit_support::assert_event_complete(action_of(&events, "refund_failed"), "e_08");
    }
    assert_eq!(
        (gateway.asked_for(in_flight), gateway.asked_for(unknown)),
        (1, 2)
    );
    // Tidak pernah dikirim ulang oleh sapuan: catatan tetap seperti semula.
    assert_eq!(w.attempts(in_flight).await.len(), 1);
    assert_eq!(w.attempts(unknown).await.len(), 2);
}

#[tokio::test]
async fn provider_errors_map_to_failed_or_unknown_and_the_sweep_runs_the_whole_cycle() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let mut seen = Vec::new();
    for (error, expected, state) in [
        (GatewayError::Rejected, RefundStep::Failed, "failed"),
        (GatewayError::Unsupported, RefundStep::Failed, "failed"),
        (GatewayError::Unavailable, RefundStep::Unknown, "processing"),
        (
            GatewayError::InvalidResponse,
            RefundStep::Unknown,
            "processing",
        ),
    ] {
        let (_o, refund) = w.cancelled_with_refund().await;
        let step = execute_refund(&w.app, &SystemClock, &ErrGateway(error), refund)
            .await
            .unwrap();
        assert_eq!(step, expected, "{error}");
        assert_eq!(w.refund_state(refund).await.0, state, "{error}");
        let attempts = w.attempts(refund).await;
        assert_eq!(attempts[1].3.as_deref(), Some(error.as_str()));
        seen.push(refund);
    }

    // Sapuan lengkap: refund baru dikirim dan berhasil; yang sudah dikirim ditanyakan (Diterima -> Berhasil).
    let (_o, fresh) = w.cancelled_with_refund().await;
    let (_o, accepted) = w.cancelled_with_refund().await;
    let gateway = SimulatedRefundGateway::new(vec![
        SimulatedRefund::AcceptThenSucceed,
        SimulatedRefund::Succeed,
    ]);
    // Urutan antrean: yang lebih lama dikirim lebih dulu.
    let report = sweep_refunds(
        &w.app,
        &SystemClock,
        Some(&gateway),
        RefundSettings::DEFAULT,
    )
    .await
    .unwrap();
    assert!(report.dispatched >= 2, "{report:?}");
    assert_eq!(report.failed, 0, "{report:?}");
    // Refund yang galat transport di atas tidak dikirim ulang oleh sapuan (hanya ditanyakan statusnya, AB-35): tetap
    // dua catatan eksekusi (dispatch dan result).
    for r in &seen[2..] {
        assert_eq!(w.attempts(*r).await.len(), 2, "{r}");
    }
    // Yang "Diterima" menjadi berhasil pada pertanyaan status berikutnya; lainnya sudah berhasil.
    let report2 = sweep_refunds(
        &w.app,
        &SystemClock,
        Some(&gateway),
        RefundSettings::DEFAULT,
    )
    .await
    .unwrap();
    assert_eq!(report2.dispatched, 0, "{report2:?}");
    assert_eq!(w.refund_state(fresh).await.0, "succeeded");
    assert_eq!(w.refund_state(accepted).await.0, "succeeded");
    assert_eq!(gateway.distinct_refunds(), gateway.calls());
}

// trace: ADR-004 (transaksi immutable), ADR-008 (jalur tulis status), AB-35, AB-36, US-806 AC2/AC3, AB-34 (kewajiban
// tidak melebihi refund), US-808 AC5 (penandaan Selesai wajib rujukan bukti): lapis database menolak pelanggaran
// walau aplikasi keliru
#[tokio::test]
async fn the_database_refuses_refunds_the_rules_do_not_allow() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (cancelled, refund) = w.cancelled_with_refund().await;
    let live = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    // Pesanan dibatalkan tanpa refund (RF-02) untuk uji nominal.
    let no_refund = w.order(now() + Duration::hours(2), Fate::Confirmed).await;
    let r = w.cancel_paid(&no_refund, 0).await;
    assert_eq!(r.status, 200, "{}", r.body);

    let insert_refund = |order: Uuid, case: &'static str, group: &'static str, amount: i64| {
        let app = w.app.clone();
        async move {
            sqlx::query(
                "INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, \
                     liability_group, amount_idr) \
                 SELECT $1, c.patient_order_id, c.payment_receipt_id, c.payment_attempt_id, $3, $4, $5 \
                   FROM app.payment_capture c WHERE c.patient_order_id = $2",
            )
            .bind(new_id())
            .bind(order)
            .bind(case)
            .bind(group)
            .bind(amount)
            .execute(&app)
            .await
        }
    };
    // RF-01 hanya untuk pesanan yang dibatalkan pasien.
    refuse(
        "rf_01 pesanan tidak dibatalkan",
        insert_refund(live.id, "rf_01", "patient_cancellation", SERVICE_IDR).await,
        &["ck_refund_rf_01_order_cancelled"],
    );
    // Satu refund per penerimaan dana dan per pesanan.
    refuse(
        "refund kedua",
        insert_refund(cancelled.id, "rf_01", "patient_cancellation", SERVICE_IDR).await,
        &[
            "uq_refund_payment_receipt_id",
            "uqp_refund_patient_order_id",
        ],
    );
    // Nominal: paling banyak harga layanan (tanpa biaya transaksi) dan tidak melebihi dana diterima.
    refuse(
        "rf_01 menyertakan biaya transaksi",
        insert_refund(
            no_refund.id,
            "rf_01",
            "patient_cancellation",
            SERVICE_IDR + FEE_IDR,
        )
        .await,
        &["ck_refund_rf_01_service_price"],
    );
    refuse(
        "rf_01 melebihi harga layanan",
        insert_refund(
            no_refund.id,
            "rf_01",
            "patient_cancellation",
            SERVICE_IDR + 1,
        )
        .await,
        &["ck_refund_rf_01_service_price"],
    );
    refuse(
        "melebihi dana diterima",
        insert_refund(
            no_refund.id,
            "rf_01",
            "patient_cancellation",
            SERVICE_IDR + FEE_IDR + 1,
        )
        .await,
        &["ck_refund_within_received"],
    );
    refuse(
        "nominal nol",
        insert_refund(no_refund.id, "rf_01", "patient_cancellation", 0).await,
        &["ck_refund_amount_idr"],
    );
    refuse(
        "kasus dan kelompok tidak cocok",
        insert_refund(no_refund.id, "rf_01", "platform_cause", SERVICE_IDR).await,
        &["ck_refund_rf_01_patient_cancellation"],
    );
    refuse(
        "rf_12 atas penerimaan captured",
        insert_refund(no_refund.id, "rf_12", "platform_cause", SERVICE_IDR).await,
        &["ck_refund_receipt_outcome"],
    );
    // Transaksi tidak diubah atau dihapus (ADR-004): role aplikasi tanpa hak UPDATE/DELETE, dan trigger penolak
    // menolak walau pemilik skema mencoba (jalur migrasi pun tidak mengubah baris T).
    for sql in [
        "UPDATE app.refund SET amount_idr = 1 WHERE id = $1",
        "DELETE FROM app.refund WHERE id = $1",
        "UPDATE app.partner_obligation SET amount_idr = 1 WHERE refund_id = $1",
    ] {
        refuse(
            sql,
            sqlx::query(sql).bind(refund).execute(&w.app).await,
            &["permission denied"],
        );
        refuse(
            sql,
            sqlx::query(sql).bind(refund).execute(&w.owner).await,
            &["immutable_violation"],
        );
    }
    // Riwayat status mengikuti tabel transisi dan rantai versi.
    let event = |version: i32, from: &'static str, to: &'static str| {
        let app = w.app.clone();
        async move {
            sqlx::query(
                "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, \
                     correlation_id) VALUES ($1, $2, $3, $4, $5, 'system', $6)",
            )
            .bind(new_id())
            .bind(refund)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(new_id())
            .execute(&app)
            .await
        }
    };
    refuse(
        "processing ke processing",
        event(2, "processing", "processing").await,
        &["ck_refund_status_event_version_chain"],
    );
    refuse(
        "versi melompat",
        event(3, "processing", "succeeded").await,
        &["ck_refund_status_event_version_chain"],
    );
    refuse(
        "dari status yang bukan terkini",
        event(2, "failed", "processing").await,
        &["ck_refund_status_event_version_chain"],
    );
    refuse(
        "proyeksi melompat tanpa riwayat",
        sqlx::query(
            "UPDATE app.refund_state SET status = 'succeeded', version = 3 WHERE refund_id = $1",
        )
        .bind(refund)
        .execute(&w.app)
        .await,
        &["ck_refund_state_forward_only"],
    );
    // Catatan eksekusi: satu dispatch per putaran (round_version = versi proyeksi, TD-1610), bernomor berurutan.
    let attempt = |no: i16, phase: &'static str, outcome: &'static str, round: i32| {
        let app = w.app.clone();
        async move {
            sqlx::query(
                "INSERT INTO app.refund_execution_attempt (id, refund_id, attempt_no, phase, outcome, round_version) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(new_id())
            .bind(refund)
            .bind(no)
            .bind(phase)
            .bind(outcome)
            .bind(round)
            .execute(&app)
            .await
        }
    };
    refuse(
        "nomor melompat",
        attempt(2, "dispatch", "unknown", 1).await,
        &["ck_refund_execution_attempt_sequence"],
    );
    refuse(
        "hasil sebelum putaran dikirim",
        attempt(1, "result", "unknown", 1).await,
        &["ck_refund_execution_attempt_result_round"],
    );
    refuse(
        "dispatch untuk putaran selain versi proyeksi",
        attempt(1, "dispatch", "unknown", 2).await,
        &["ck_refund_execution_attempt_dispatch"],
    );
    attempt(1, "dispatch", "unknown", 1).await.unwrap();
    refuse(
        "dispatch kedua pada putaran yang sama",
        attempt(2, "dispatch", "unknown", 1).await,
        &["ck_refund_execution_attempt_dispatch"],
    );
    // Kewajiban rekanan: rekanan pesanan dan tidak melebihi refund; selesai wajib rujukan bukti.
    let (obligation, ..) = w.obligations(refund).await[0].clone();
    let other_partner: Uuid =
        sqlx::query_scalar("SELECT partner_id FROM app.patient_order WHERE id = $1")
            .bind(live.id)
            .fetch_one(&w.app)
            .await
            .unwrap();
    refuse(
        "kewajiban untuk rekanan lain",
        sqlx::query(
            "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
             VALUES ($1, $2, $3, 'patient_cancellation', 1)",
        )
        .bind(new_id())
        .bind(refund)
        .bind(other_partner)
        .execute(&w.app)
        .await,
        &["ck_partner_obligation_matches_refund"],
    );
    refuse(
        "kewajiban melebihi refund",
        sqlx::query(
            "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
             VALUES ($1, $2, $3, 'patient_cancellation', $4)",
        )
        .bind(new_id())
        .bind(refund)
        .bind(cancelled.partner)
        .bind(SERVICE_IDR + 1)
        .execute(&w.app)
        .await,
        &["ck_partner_obligation_matches_refund"],
    );
    refuse(
        "kewajiban melebihi harga rekanan terkunci (TD-1612)",
        sqlx::query(
            "INSERT INTO app.partner_obligation (id, refund_id, partner_id, liability_group, amount_idr) \
             VALUES ($1, $2, $3, 'patient_cancellation', $4)",
        )
        .bind(new_id())
        .bind(refund)
        .bind(cancelled.partner)
        .bind(PARTNER_IDR + 1)
        .execute(&w.app)
        .await,
        &["ck_partner_obligation_partner_price"],
    );
    let settle = |evidence: Option<&'static str>,
                  from: Option<&'static str>,
                  to: &'static str,
                  version: i32| {
        let app = w.app.clone();
        async move {
            sqlx::query(
                "INSERT INTO app.partner_obligation_status_event (id, partner_obligation_id, version, from_status, \
                     to_status, evidence_reference, actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, 'rs_admin', $7, $8)",
            )
            .bind(new_id())
            .bind(obligation)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(evidence)
            .bind(
                sqlx::query_scalar::<_, Uuid>("SELECT id FROM app.account WHERE account_type = 'rs_admin' LIMIT 1")
                    .fetch_one(&app)
                    .await
                    .unwrap(),
            )
            .bind(new_id())
            .execute(&app)
            .await
        }
    };
    w.finance_account().await;
    refuse(
        "selesai tanpa rujukan bukti",
        settle(None, Some("open"), "settled", 2).await,
        &["ck_partner_obligation_status_event_evidence"],
    );
    refuse(
        "rujukan bukti berupa teks bebas (TD-1613)",
        settle(
            Some("bukti transfer ke rekanan"),
            Some("open"),
            "settled",
            2,
        )
        .await,
        &["ck_partner_obligation_status_event_evidence_reference"],
    );
    settle(Some("BUKTI-TRF-001"), Some("open"), "settled", 2)
        .await
        .unwrap();
    refuse(
        "kembali Terbuka",
        settle(None, Some("settled"), "open", 3).await,
        &["ck_partner_obligation_status_event_version_chain"],
    );
}

/// Penyuntikan galat paling sempit (pola `support_complaints`): trigger lewat role pemilik yang menolak INSERT ke
/// `table` hanya bila `condition` (SQL atas `NEW`) benar; dilepas lewat [`release_fault`].
async fn inject_fault(owner: &PgPool, table: &str, condition: &str) -> (String, String) {
    let suffix = new_id().simple().to_string();
    let func = format!("app.fn_uji_tolak_{suffix}");
    let trig = format!("tg_uji_tolak_{suffix}");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION {func}() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN \
           IF {condition} THEN RAISE EXCEPTION 'uji: penulisan ditolak'; END IF; RETURN NEW; END $f$"
    )))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER {trig} BEFORE INSERT ON {table} FOR EACH ROW EXECUTE FUNCTION {func}()"
    )))
    .execute(owner)
    .await
    .unwrap();
    (format!("{trig} ON {table}"), func)
}

async fn release_fault(owner: &PgPool, (trigger, func): (String, String)) {
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP TRIGGER {trigger}")))
        .execute(owner)
        .await
        .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP FUNCTION {func}()")))
        .execute(owner)
        .await
        .unwrap();
}

/// Job notifikasi refund tertunda (TD-1905): (kunci deduplikasi, status, jumlah percobaan).
async fn notification_jobs(owner: &PgPool, refund: Uuid) -> Vec<(String, String, i16)> {
    sqlx::query_as(
        "SELECT dedupe_key, status, attempt_count FROM app.job \
          WHERE job_type = $1 AND payload ->> 'refund_id' = $2 ORDER BY created_at, id",
    )
    .bind(REFUND_NOTIFICATION_JOB_TYPE)
    .bind(refund.hyphenated().to_string())
    .fetch_all(owner)
    .await
    .unwrap()
}

// trace: TD-1905 (T1 negatif: notifikasi gagal ditulis tidak me-rollback transisi dan catatan hasil; job pengiriman
// ulang tersimpan bersama transisi, dicoba ulang dengan backoff, lalu terkirim tepat sekali), TD-1603, US-808 AC1
#[tokio::test]
async fn a_failing_notification_never_rolls_back_the_refund_and_is_sent_later_exactly_once() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, refund) = w.cancelled_with_refund().await;
    let fault = inject_fault(
        &w.owner,
        "app.in_app_notification",
        &format!(
            "NEW.target_id = '{}'::uuid AND NEW.event_type LIKE 'refund_%'",
            o.id
        ),
    )
    .await;
    let gateway = SimulatedRefundGateway::new(vec![SimulatedRefund::Succeed]);
    let step = execute_refund(&w.app, &SystemClock, &gateway, refund).await;
    // Masih gagal selama trigger terpasang: pekerja mencoba ulang tanpa mengirim notifikasi setengah.
    let later = FixedClock::new(now() + Duration::hours(2));
    let first_retry = retry_refund_notifications(&w.app, &later, 100).await;
    let state = w.refund_state(refund).await;
    let attempts = w.attempts(refund).await;
    let notices_during = w.outcome_notices(o.id).await;
    let jobs_during = notification_jobs(&w.owner, refund).await;
    release_fault(&w.owner, fault).await;

    // Transisi dan catatan hasil tetap tercatat walau notifikasi gagal.
    assert_eq!(step.unwrap(), RefundStep::Succeeded);
    assert_eq!(state, ("succeeded".to_string(), 2));
    assert_eq!(
        attempts.iter().map(|a| a.1.as_str()).collect::<Vec<_>>(),
        ["dispatch", "result"]
    );
    // Email dan kotak notifikasi batal bersama (tanpa setengah terkirim); jejaknya = job pengiriman ulang.
    assert_eq!(notices_during, (vec![], vec![]));
    let key = format!("refund_outcome_notification:{}:2", refund.hyphenated());
    assert_eq!(jobs_during, vec![(key.clone(), "queued".to_string(), 1)]);
    assert!(first_retry.unwrap().requeued >= 1);
    let events = w.events_of(refund).await;
    let succeeded = action_of(&events, "refund_succeeded");
    audit_support::assert_event_complete(succeeded, "e_08");
    assert_eq!(
        succeeded["after_values"]["notification"], "deferred",
        "{succeeded}"
    );

    // Sesudah gangguan hilang: dikirim sekali (backoff dilewati dengan jam maju), lalu tidak pernah lagi.
    let much_later = FixedClock::new(now() + Duration::days(1));
    let report = retry_refund_notifications(&w.app, &much_later, 100)
        .await
        .unwrap();
    assert!(report.succeeded >= 1, "{report:?}");
    let (inbox, mail) = w.outcome_notices(o.id).await;
    assert_eq!(
        inbox,
        vec![(
            o.account,
            "refund_succeeded".to_string(),
            "patient_order".to_string()
        )]
    );
    assert_eq!(mail.len(), 1, "{mail:?}");
    assert_eq!(
        notification_jobs(&w.owner, refund).await,
        vec![(key, "succeeded".to_string(), 2)]
    );
    retry_refund_notifications(&w.app, &much_later, 100)
        .await
        .unwrap();
    assert_eq!(w.outcome_notices(o.id).await.0.len(), 1);
}

// trace: TD-1905 (T1 negatif: notifikasi dan antrean pengiriman ulang sama-sama gagal = konfirmasi penyedia tetap
// tercatat, jejak `undelivered` di event audit; job untuk versi status yang sudah lewat tidak memberi tahu), AB-35
#[tokio::test]
async fn an_undeliverable_notification_still_records_the_confirmation_and_leaves_an_audit_trace() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, refund) = w.cancelled_with_refund().await;
    let gateway = SimulatedRefundGateway::new(vec![SimulatedRefund::AcceptThenSucceed]);
    assert_eq!(
        execute_refund(&w.app, &SystemClock, &gateway, refund)
            .await
            .unwrap(),
        RefundStep::Accepted
    );
    let no_grace = std::time::Duration::ZERO;
    assert_eq!(
        confirm_with_provider(&w.app, &SystemClock, &gateway, refund, no_grace)
            .await
            .unwrap(),
        RefundStep::Accepted
    );
    let inbox_fault = inject_fault(
        &w.owner,
        "app.in_app_notification",
        &format!("NEW.target_id = '{}'::uuid", o.id),
    )
    .await;
    let job_fault = inject_fault(
        &w.owner,
        "app.job",
        &format!(
            "NEW.job_type = '{REFUND_NOTIFICATION_JOB_TYPE}' AND NEW.payload ->> 'refund_id' = '{refund}'"
        ),
    )
    .await;
    let step = confirm_with_provider(&w.app, &SystemClock, &gateway, refund, no_grace).await;
    let state = w.refund_state(refund).await;
    let notices = w.outcome_notices(o.id).await;
    let jobs = notification_jobs(&w.owner, refund).await;
    release_fault(&w.owner, job_fault).await;
    release_fault(&w.owner, inbox_fault).await;

    assert_eq!(step.unwrap(), RefundStep::Succeeded);
    assert_eq!(state, ("succeeded".to_string(), 2));
    assert_eq!(notices, (vec![], vec![]));
    assert!(jobs.is_empty(), "{jobs:?}");
    let events = w.events_of(refund).await;
    let succeeded = action_of(&events, "refund_succeeded");
    audit_support::assert_event_complete(succeeded, "e_08");
    assert_eq!(
        succeeded["after_values"]["notification"], "undelivered",
        "{succeeded}"
    );

    // Job untuk versi status yang sudah lewat (mis. Gagal lalu diproses ulang Keuangan) selesai tanpa notifikasi.
    let stale_key = format!("refund_outcome_notification:{}:1", refund.hyphenated());
    sqlx::query(
        "INSERT INTO app.job (id, job_type, payload, status, run_at, attempt_count, max_attempts, dedupe_key) \
         VALUES ($1, $2, jsonb_build_object('refund_id', $3::text, 'status_version', 'v1'), 'queued', now(), 0, 6, $4)",
    )
    .bind(new_id())
    .bind(REFUND_NOTIFICATION_JOB_TYPE)
    .bind(refund.hyphenated().to_string())
    .bind(&stale_key)
    .execute(&w.owner)
    .await
    .unwrap();
    retry_refund_notifications(&w.app, &FixedClock::new(now() + Duration::minutes(1)), 100)
        .await
        .unwrap();
    assert_eq!(
        notification_jobs(&w.owner, refund).await,
        vec![(stale_key, "succeeded".to_string(), 1)]
    );
    assert_eq!(w.outcome_notices(o.id).await, (vec![], vec![]));
}

// trace: TD-2020 (T1 negatif: job notifikasi refund yang habis percobaannya menjadi `failed` sekali dan memicu satu log
// peringatan `refund_notification_job_failed` tanpa ID refund; putaran sesudahnya tidak menjalankan ulang job itu dan
// tidak memicu peringatan lagi; tanpa notifikasi setengah terkirim), KEPUTUSAN-3081
#[tokio::test]
async fn an_exhausted_refund_notification_job_fails_once_and_raises_one_alert() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, refund) = w.cancelled_with_refund().await;
    let fault = inject_fault(
        &w.owner,
        "app.in_app_notification",
        &format!(
            "NEW.target_id = '{}'::uuid AND NEW.event_type LIKE 'refund_%'",
            o.id
        ),
    )
    .await;
    let gateway = SimulatedRefundGateway::new(vec![SimulatedRefund::Succeed]);
    let step = execute_refund(&w.app, &SystemClock, &gateway, refund).await;
    // Sisa satu percobaan (5 dari 6 sudah dipakai): percobaan berikutnya yang gagal menjadikan job `failed`.
    sqlx::query(
        "UPDATE app.job SET attempt_count = max_attempts - 1 \
          WHERE job_type = $1 AND payload ->> 'refund_id' = $2 AND status = 'queued'",
    )
    .bind(REFUND_NOTIFICATION_JOB_TYPE)
    .bind(refund.hyphenated().to_string())
    .execute(&w.owner)
    .await
    .unwrap();
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let later = FixedClock::new(now() + Duration::hours(2));
    let exhausted = retry_refund_notifications(&w.app, &later, 100).await;
    let after_exhausted = app.text();
    let jobs = notification_jobs(&w.owner, refund).await;
    release_fault(&w.owner, fault).await;
    // Gangguan sudah hilang: job `failed` tidak diambil lagi, tanpa peringatan baru dan tanpa notifikasi.
    let much_later = FixedClock::new(now() + Duration::days(1));
    let next = retry_refund_notifications(&w.app, &much_later, 100).await;
    let after_next = app.text();
    drop(guard);

    assert_eq!(step.unwrap(), RefundStep::Succeeded);
    let report = exhausted.unwrap();
    assert!(report.failed >= 1, "{report:?}");
    let key = format!("refund_outcome_notification:{}:2", refund.hyphenated());
    assert_eq!(jobs, vec![(key.clone(), "failed".to_string(), 6)]);
    let alerts: Vec<&str> = after_exhausted
        .lines()
        .filter(|l| l.contains("\"refund_notification_job_failed\""))
        .collect();
    assert_eq!(alerts.len(), 1, "{after_exhausted}");
    assert!(alerts[0].contains("\"level\":\"error\""), "{}", alerts[0]);
    assert!(
        alerts[0].contains(&format!("\"failed\":{}", report.failed)),
        "{}",
        alerts[0]
    );
    assert!(
        !alerts[0].contains(&refund.hyphenated().to_string()),
        "{}",
        alerts[0]
    );
    assert_eq!(next.unwrap().failed, 0);
    assert_eq!(
        after_next
            .matches("\"refund_notification_job_failed\"")
            .count(),
        1,
        "{after_next}"
    );
    assert_eq!(
        notification_jobs(&w.owner, refund).await,
        vec![(key, "failed".to_string(), 6)]
    );
    assert_eq!(w.outcome_notices(o.id).await, (vec![], vec![]));
    assert!(sec.text().trim().is_empty(), "{}", sec.text());
}

// trace: TD-1782; KU-03 (syarat pembatalan dan pembatalan sesudah bayar untuk pesanan akun lain dijawab 404 3001 identik
// dengan ID yang tidak ada), E-05 hasil gagal atas pesanan itu (objek `patient_order`, subjek penerima layanannya,
// pelaku akun pemanggil; pola KEPUTUSAN-2862) satu per percobaan; ID yang tidak ada dan pemilik tidak mencatat apa
// pun; pesanan pemilik tidak berubah
#[tokio::test]
async fn another_accounts_cancellation_attempts_are_not_found_and_recorded_as_failed_e05() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let stranger = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let missing = new_id();
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };

    // Pemilik membaca syaratnya sendiri: tanpa E-05 gagal.
    let r = w.terms(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    let terms_of = |id: Uuid| format!("{BOOK}/{id}/cancellation-terms");
    let foreign = w.get(Some(&stranger.token), &terms_of(o.id)).await;
    let none = w.get(Some(&stranger.token), &terms_of(missing)).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));
    let body = json!({"accepted_refund_idr": SERVICE_IDR});
    let foreign = w.cancel_paid_as(&stranger.token, o.id, &body).await;
    let none = w.cancel_paid_as(&stranger.token, missing, &body).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));

    // Dua percobaan = dua E-05 hasil gagal (ditulis antrean penolakan di latar belakang).
    let mut events = Vec::new();
    for _ in 0..100 {
        events = w.e05_of_object(o.id).await;
        if events.len() >= 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 2, "{events:?}");
    let subject = w.recipient_of(o.id).await;
    for e in &events {
        audit_support::assert_event_complete(e, "e_05");
        assert_eq!(e["outcome"], "failure", "{e}");
        assert_eq!(e["outcome_reason_code"], "access_denied", "{e}");
        assert_eq!(e["object_type"], "patient_order", "{e}");
        assert_eq!(
            e["actor_account_id"],
            stranger.account.hyphenated().to_string()
        );
        assert_eq!(
            e["subjects"][0]["subject_id"],
            subject.hyphenated().to_string()
        );
    }
    // ID yang tidak ada tidak dicatat; pesanan pemilik tetap Terkonfirmasi tanpa refund, penahanan utuh.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(w.e05_of_object(missing).await.is_empty());
    assert_eq!(w.e05_of_object(o.id).await.len(), 2);
    assert_eq!(w.status(o.id).await.0, "confirmed");
    assert_eq!((w.holds(o.id).await, w.refund_count(o.id).await), (1, 0));
    assert_eq!(w.notices(o.id).await, (vec![], vec![]));
}

/// Kunci proyeksi status pesanan `order` dipegang transaksi pemilik skema sampai transaksi itu di-rollback; mengembalikan
/// transaksi dan PID backend pemegang kunci.
async fn hold_order_lock(
    w: &World,
    order: Uuid,
) -> (sqlx::Transaction<'static, sqlx::Postgres>, i32) {
    let mut tx = w.owner.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM app.order_state WHERE patient_order_id = $1 FOR UPDATE")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    (tx, pid)
}

/// Jumlah backend yang sedang menunggu kunci milik `holder` (`pg_blocking_pids`).
async fn blocked_by(w: &World, holder: i32) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity a WHERE $1 = ANY (pg_blocking_pids(a.pid))",
    )
    .bind(holder)
    .fetch_one(&w.owner)
    .await
    .unwrap()
}

// trace: TD-1940 (pembatalan sesudah bayar), TD-2100 (pembatalan sebelum bayar); pola TD-1309: pemilik ada di kueri kunci,
// sehingga akun lain mendapat 404 3001 seketika walau pesanan pemiliknya sedang dikunci transaksi lain, tidak pernah
// menunggu kunci itu (pg_blocking_pids), dan pesanan pemilik tidak berubah; pemilik tetap dapat membatalkan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_accounts_cancellations_never_lock_the_owners_order() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let paid = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let unpaid = w
        .order(now() + Duration::hours(72), Fate::AwaitingPayment)
        .await;
    let stranger = w.order(now() + Duration::hours(72), Fate::Confirmed).await;

    let auth = World::bearer(&stranger);
    let headers = [auth.as_str()];
    for (o, path, body) in [
        (
            &paid,
            format!("{BOOK}/{}/cancel-paid", paid.id),
            json!({"accepted_refund_idr": SERVICE_IDR}),
        ),
        (&unpaid, format!("{BOOK}/{}/cancel", unpaid.id), json!({})),
    ] {
        let before = w.status(o.id).await;
        let (lock, holder) = hold_order_lock(&w, o.id).await;
        let watch = async {
            // Selama permintaan akun lain berjalan, tidak ada backend yang menunggu kunci pesanan pemilik.
            let mut waited = 0_i64;
            for _ in 0..20 {
                waited = waited.max(blocked_by(&w, holder).await);
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            waited
        };
        let request = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            common::request_json(w.addr, "POST", &path, &headers, &body),
        );
        let (r, waited) = tokio::join!(request, watch);
        let r = r.unwrap_or_else(|_| panic!("{path}: akun lain menunggu kunci pesanan pemiliknya"));
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{path}: {}",
            r.body
        );
        assert_eq!(
            waited, 0,
            "{path}: akun lain menunggu kunci pesanan pemiliknya"
        );
        lock.rollback().await.unwrap();
        assert_eq!(w.status(o.id).await, before, "{path}");
    }
    assert_eq!(w.refund_count(paid.id).await, 0);
    assert_eq!(w.holds(unpaid.id).await, 1);

    // Pemilik tetap dapat membatalkan keduanya.
    let r = w.cancel_paid(&paid, SERVICE_IDR).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let r = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/{}/cancel", unpaid.id),
        &[&World::bearer(&unpaid)],
        &json!({}),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "cancelled_by_patient");
}

// trace: TD-1941; KU-03 (detail pendaftaran akun lain = 404 3001 identik dengan ID yang tidak ada), E-05 hasil gagal
// atas pesanan itu (objek `patient_order`, subjek penerima layanannya, pelaku akun pemanggil; pola KEPUTUSAN-2862);
// ID yang tidak ada, ID bukan UUID, dan detail milik sendiri tidak mencatat E-05 hasil gagal
#[tokio::test]
async fn another_accounts_registration_detail_is_not_found_and_recorded_as_failed_e05() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let stranger = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let missing = new_id();
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };

    // Pemilik membuka detailnya sendiri.
    assert_eq!(w.detail(&o).await["status"], "confirmed");

    let foreign = w
        .get(Some(&stranger.token), &format!("{BOOK}/{}", o.id))
        .await;
    let none = w
        .get(Some(&stranger.token), &format!("{BOOK}/{missing}"))
        .await;
    let malformed = w
        .get(Some(&stranger.token), &format!("{BOOK}/bukan-uuid"))
        .await;
    for r in [&foreign, &none, &malformed] {
        assert_eq!((r.status, rc(r).as_str()), (404, "3001"), "{}", r.body);
        assert_eq!(r.header("cache-control"), foreign.header("cache-control"));
    }
    assert_eq!(strip(&foreign), strip(&none));
    assert!(!foreign.body.contains(&o.id.to_string()));

    let failures = |events: Vec<Value>| -> Vec<Value> {
        events
            .into_iter()
            .filter(|e| e["outcome"] == "failure")
            .collect()
    };
    let mut events = Vec::new();
    for _ in 0..100 {
        events = failures(w.e05_of_object(o.id).await);
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_05");
    assert_eq!(e["outcome_reason_code"], "access_denied", "{e}");
    assert_eq!(e["object_type"], "patient_order", "{e}");
    assert_eq!(
        e["actor_account_id"],
        stranger.account.hyphenated().to_string()
    );
    assert_eq!(
        e["subjects"][0]["subject_id"],
        w.recipient_of(o.id).await.hyphenated().to_string()
    );
    // ID yang tidak ada tidak dicatat; tetap satu catatan gagal; pesanan pemilik tidak berubah.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(w.e05_of_object(missing).await.is_empty());
    assert_eq!(failures(w.e05_of_object(o.id).await).len(), 1);
    assert!(failures(w.e05_of_object(stranger.id).await).is_empty());
    assert_eq!(w.status(o.id).await.0, "confirmed");
}

// trace: TD-2101; KU-03 (pembatalan sebelum bayar atas pesanan akun lain = 404 3001 identik dengan ID yang tidak ada),
// E-05 hasil gagal atas pesanan itu (objek `patient_order`, subjek penerima layanannya, pelaku akun pemanggil; pola
// KEPUTUSAN-2862); ID yang tidak ada dan pembatalan oleh pemiliknya sendiri tidak mencatat E-05 hasil gagal
#[tokio::test]
async fn another_accounts_unpaid_cancellation_is_not_found_and_recorded_as_failed_e05() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w
        .order(now() + Duration::hours(72), Fate::AwaitingPayment)
        .await;
    let stranger = w.order(now() + Duration::hours(72), Fate::Confirmed).await;
    let missing = new_id();
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };
    let failures = |events: Vec<Value>| -> Vec<Value> {
        events
            .into_iter()
            .filter(|e| e["outcome"] == "failure")
            .collect()
    };
    let auth = World::bearer(&stranger);
    let before = w.status(o.id).await;

    let foreign = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/{}/cancel", o.id),
        &[auth.as_str()],
        &json!({}),
    )
    .await;
    let none = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/{missing}/cancel"),
        &[auth.as_str()],
        &json!({}),
    )
    .await;
    for r in [&foreign, &none] {
        assert_eq!((r.status, rc(r).as_str()), (404, "3001"), "{}", r.body);
        assert_eq!(r.header("cache-control"), foreign.header("cache-control"));
    }
    assert_eq!(strip(&foreign), strip(&none));
    assert!(!foreign.body.contains(&o.id.to_string()));

    let mut events = Vec::new();
    for _ in 0..100 {
        events = failures(w.e05_of_object(o.id).await);
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_05");
    assert_eq!(e["outcome_reason_code"], "access_denied", "{e}");
    assert_eq!(e["object_type"], "patient_order", "{e}");
    assert_eq!(
        e["actor_account_id"],
        stranger.account.hyphenated().to_string()
    );
    assert_eq!(
        e["subjects"][0]["subject_id"],
        w.recipient_of(o.id).await.hyphenated().to_string()
    );
    // Pesanan pemilik tidak berubah dan penahanannya tetap ada.
    assert_eq!(w.status(o.id).await, before);
    assert_eq!(w.holds(o.id).await, 1);

    // Pemilik membatalkan pesanannya sendiri: berhasil, tanpa E-05 hasil gagal tambahan.
    let own = common::request_json(
        w.addr,
        "POST",
        &format!("{BOOK}/{}/cancel", o.id),
        &[&World::bearer(&o)],
        &json!({}),
    )
    .await;
    assert_eq!(
        (own.status, rc(&own).as_str()),
        (200, "0000"),
        "{}",
        own.body
    );
    assert_eq!(own.json()["data"]["status"], "cancelled_by_patient");

    // ID yang tidak ada tidak dicatat; tetap satu catatan gagal atas pesanan itu.
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(w.e05_of_object(missing).await.is_empty());
    assert_eq!(failures(w.e05_of_object(o.id).await).len(), 1);
    assert!(failures(w.e05_of_object(stranger.id).await).is_empty());
}
