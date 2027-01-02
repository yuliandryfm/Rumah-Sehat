//! US-807 bagian 1 (klaim refund pasien: penanda kelayakan, pengajuan RF-07 pendaftaran klinik/lab, daftar, detail
//! beserta batas keputusan PB-05) lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`,
//! role runtime `rs_api`). T1 klaim dan refund (ADR-015), enkripsi alasan klaim (ADR-013). Tanpa variabel `RS_TEST_DB_*`
//! test GAGAL. Pesanan ditulis langsung lewat tabel (pola `payment_refund_cancellation`) dengan tangkapan dana sungguhan.
//! Semua test berjalan serial (`SERIAL`): kalender hari kerja dipakai bersama.
//!
//! Positif: penanda tersedia dari jadwal mulai sampai PB-15 setelah jadwal berakhir; pengajuan 201 "Diajukan" dengan
//! alasan terenkripsi DEK wadah `claim`, riwayat versi 1, proyeksi, E-08 lengkap (tenant rekanan, subjek penerima
//! layanan, tanpa alasan); daftar dan detail (alasan terbaca); batas keputusan `null` tanpa kalender lalu terhitung dari
//! kalender yang diisi kemudian (dihitung saat dibaca); Check-in, Selesai sama dengan Terkonfirmasi.
//! Negatif: tanpa token 401; ID bukan UUID 404; pesanan/klaim akun lain 404 `3001` identik dengan ID yang tidak ada dan
//! dicatat E-05 hasil gagal; jadwal belum mulai, batas PB-15 lewat, belum dibayar, dibatalkan sistem, sudah punya refund,
//! kasus selain RF-07 = `3237` tanpa efek; klaim kedua dan dua pengajuan bersamaan = satu klaim, lainnya `3238`; badan
//! 400/415/422; keyring belum terpasang 503; database menolak bentuk riwayat yang salah, penolakan tanpa
//! alasan, dan ubah/hapus klaim.
//!
//! US-807 bagian 2 (keputusan Back Office, AC3-AC5; TD-2853, TD-2858):
//! Positif: Layanan Pelanggan melihat antrean dan detail (E-05 sebelum alasan dibaca, pratinjau refund seluruh
//! pembayaran), menyetujui = refund RF-07 penyebab platform dengan `claim_id`, kewajiban rekanan = bagiannya, pasien diberi
//! tahu, E-08; menolak dengan kode alasan aktif dan keterangan terenkripsi = pasien membaca alasan dan diberi tahu; job
//! eskalasi menandai klaim lewat PB-05 sekali; Super Admin memutuskan klaim tereskalasi.
//! Negatif: keputusan kedua `3204`; pesanan yang sudah punya refund lain `3241` tanpa efek (klaim tetap dapat ditolak);
//! Layanan Pelanggan atas klaim tereskalasi dan Super Admin atas klaim belum tereskalasi `3242`; Keuangan `403`;
//! penolakan tanpa kode/keterangan, kode tidak dikenal, persetujuan berketerangan `422` tanpa efek; klaim tidak ada 404.
//!
//! US-807 sisa (TD-2892 bukti klaim, TD-2893 acuan retensi, TD-2894 email eskalasi):
//! Positif: foto bukti lewat slot unggah (SeaweedFS efemeral) saat pengajuan dan sesudahnya, berkas `claim_evidence`
//! berwadah klaim milik pasien, E-08 `evidence_count`; pasien membuka fotonya tanpa E-05, Layanan Pelanggan dengan E-05
//! lengkap; keputusan menulis acuan retensi `claim` sekali; eskalasi mengantre email ke setiap Super Admin aktif dan
//! pekerja email admin mengirimnya tanpa rincian klaim.
//! Negatif: klaim/foto akun lain 404 (E-05 gagal), foto klaim lain lewat klaim sendiri 404, slot dipakai ulang 404, isi
//! bukan foto 415, lebih dari 5 foto 422, klaim sudah diputuskan 3204, Keuangan 403; klaim Diajukan tanpa acuan
//! retensi; Super Admin yang dicabut sebelum kirim tidak menerima email (`recipient_unavailable`), Layanan Pelanggan,
//! Auditor, dan Keuangan tidak diantre.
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

use authz::{DenialAuditor, DenialSink};
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use crypto::{DataKeyring, Keyring, KeyringConfig, System};
use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::{Clock, Sensitive, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::notification::api::{
    AdminIdentityRecipientDirectory, AdminNotificationJobs, MailError, MailFuture, MailSender,
    admin_worker_config,
};
use rs_backend::modules::platform::api::UploadInstruction;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, UtcOffset};

const CLAIMS: &str = "/patient/v1/refund-claims";
const ADMIN_CLAIMS: &str = "/backoffice/v1/refund-claims";
const REJECTION_REASONS: &str = "/backoffice/v1/refund-claim-rejection-reasons";
/// Keterangan penolakan sintetis.
const NOTE: &str = "Catatan sistem menunjukkan check-in berhasil dan layanan diterima";
const ELIGIBILITY: &str = "/patient/v1/refund-claim-eligibility";
const EVIDENCE_SLOTS: &str = "/patient/v1/refund-claim-evidence-upload-slots";
const SERVICE_IDR: i64 = 110_000;
const PARTNER_IDR: i64 = 100_000;
const MARGIN_IDR: i64 = 10_000;
const FEE_IDR: i64 = 4_000;
/// Alasan klaim sintetis.
const REASON: &str = "Aplikasi galat saat check-in sehingga layanan tidak dapat diterima";

/// Satu baris riwayat status klaim: (versi, dari, ke, jenis pelaku, akun pelaku).
type HistoryRow = (i32, Option<String>, String, String, Option<Uuid>);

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

fn ts(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

/// Jawaban tanpa `correlation_id` (untuk membandingkan 404 milik orang lain dengan tidak ada).
fn strip(r: &Resp) -> Value {
    let mut v = r.json();
    v["metadata"]["correlation_id"] = Value::Null;
    v
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    AwaitingPayment,
    Confirmed,
    CheckedIn,
    Completed,
    CancelledBySystem,
}

struct Order {
    id: Uuid,
    account: Uuid,
    partner: Uuid,
    recipient: Uuid,
    token: String,
    start: OffsetDateTime,
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    owner: PgPool,
    relay: PgPool,
    /// SeaweedFS efemeral (hanya world berkas, TD-2892); dihentikan saat World dibuang.
    _sw: Option<files::SeaweedFs>,
}

async fn world() -> World {
    world_with(true).await
}

/// `keyring = false`: endpoint klaim tanpa keyring DEK terpasang (harus 503).
async fn world_with(keyring: bool) -> World {
    build_world(keyring, None).await
}

/// World dengan object storage sungguhan (SeaweedFS efemeral, Docker) untuk foto bukti klaim (TD-2892).
async fn world_files() -> World {
    let sw = files::SeaweedFs::start().await;
    let storage = sw
        .file_storage(
            rs_backend::modules::platform::api::UploadMethod::Post,
            std::time::Duration::from_secs(600),
        )
        .await;
    sw.create_other_buckets(&storage).await;
    build_world(true, Some((sw, Arc::new(storage)))).await
}

async fn build_world(
    keyring: bool,
    storage: Option<(
        files::SeaweedFs,
        Arc<rs_backend::modules::platform::api::FileStorage>,
    )>,
) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let (sw, files) = match storage {
        Some((sw, f)) => (Some(sw), f),
        None => (None, Arc::new(common::unused_file_storage())),
    };
    let keys = TestKeys::generate();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let mut state = AppState::new(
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
    );
    if keyring {
        let k = Arc::new(
            Keyring::new(
                TestKek,
                KeyringConfig {
                    system: System::RuangSehat,
                    cache_ttl: Duration::minutes(5),
                    cache_capacity: 64,
                },
                Arc::clone(&clock),
            )
            .unwrap(),
        );
        state = state.with_refund_claims(k as Arc<dyn DataKeyring>);
    }
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let recorder: Arc<dyn DenialAuditor> =
        Arc::new(AuditDenialRecorder::new(app.clone(), Arc::new(SystemClock)));
    let denials = DenialSink::start(64, 1, Some(recorder)).unwrap();
    let addr =
        common::spawn_app_with_denials(state, auth, directory.clone(), directory, denials).await;
    let w = World {
        addr,
        keys,
        app,
        owner,
        relay,
        _sw: sw,
    };
    // Pengajuan membutuhkan kalender hari kerja yang mencakup batas PB-05 (KEPUTUSAN-3972).
    w.seed_calendar(CALENDAR_DAYS).await;
    w
}

/// Panjang kalender sintetis bawaan (hari mulai besok), di atas jendela pencarian hari kerja 60 hari.
const CALENDAR_DAYS: i64 = 70;

impl World {
    /// Satu transisi status pesanan; pelaku `patient` membawa akun, `partner_system` membawa rekanan.
    async fn event(
        &self,
        o: (Uuid, Uuid, Uuid),
        version: i32,
        from: Option<&str>,
        to: &str,
        actor: &str,
    ) {
        let (order, account, partner) = o;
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
        .bind((actor == "patient").then_some(account))
        .bind((actor == "partner_system").then_some(partner))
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

    /// Pasien baru dengan satu pendaftaran klinik berjadwal `start` (30 menit) dan status `fate`. Pesanan yang pernah
    /// dibayar punya harga terkunci, percobaan, penerimaan, dan tangkapan dana sungguhan.
    async fn order(&self, start: OffsetDateTime, fate: Fate) -> Order {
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
        let sub = format!("pasien-klaim-{}", random_hex(8));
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
             VALUES ($1, $2, true, 'Pasien Klaim Sintetis', DATE '1990-01-01', 'female')",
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
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 9', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Klinik Klaim {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
        )
        .bind(service_type)
        .bind(format!("klaim_{}", random_hex(6)))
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
        let ids = (id, account, partner);
        self.event(ids, 1, None, "awaiting_payment", "patient")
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

        if fate != Fate::AwaitingPayment {
            let (price, rule, fee) = (new_id(), new_id(), new_id());
            let code = format!("VIRTUAL_ACCOUNT_KLAIM{}", random_code(6));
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
            let (lock, attempt, receipt) = (new_id(), new_id(), new_id());
            let total = SERVICE_IDR + FEE_IDR;
            sqlx::query(
                "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, \
                     partner_service_price_id, margin_rule_id, margin_type, margin_percent_bp, \
                     service_partner_total_idr, service_margin_total_idr, service_price_total_idr, shipping_fee_idr, \
                     payment_method_fee_id, payment_method_code, transaction_fee_idr, expected_partner_share_idr, \
                     total_idr) \
                 VALUES ($1, $2, $3, $4, $5, 'percent', 1000, $6, $7, $8, 0, $9, $10, $11, $6, $12)",
            )
            .bind(lock)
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
            self.event(ids, 2, Some("awaiting_payment"), "confirmed", "system")
                .await;
            match fate {
                Fate::CheckedIn => {
                    self.event(ids, 3, Some("confirmed"), "checked_in", "partner_system")
                        .await;
                }
                Fate::Completed => {
                    self.event(ids, 3, Some("confirmed"), "checked_in", "partner_system")
                        .await;
                    self.event(ids, 4, Some("checked_in"), "completed", "partner_system")
                        .await;
                }
                Fate::CancelledBySystem => {
                    self.event(ids, 3, Some("confirmed"), "cancelled_by_system", "system")
                        .await;
                }
                Fate::AwaitingPayment | Fate::Confirmed => {}
            }
        }
        Order {
            id,
            account,
            partner,
            recipient,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            start,
        }
    }

    async fn get(&self, token: Option<&str>, path: &str) -> Resp {
        let auth = token.map(|t| format!("Authorization: Bearer {t}"));
        let headers: Vec<&str> = auth.as_deref().into_iter().collect();
        common::request(self.addr, "GET", path, &headers).await
    }

    async fn eligibility(&self, token: &str, order: Uuid) -> Resp {
        self.get(Some(token), &format!("{ELIGIBILITY}/{order}"))
            .await
    }

    async fn submit_body(&self, token: &str, body: &Value) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            CLAIMS,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn submit(&self, o: &Order) -> Resp {
        self.submit_body(
            &o.token,
            &json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07", "description": format!("  {REASON}\n")}),
        )
        .await
    }

    async fn claims_of(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.claim WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.owner)
            .await
            .unwrap()
    }

    async fn claim_keys(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.data_key WHERE container_type = 'claim'")
            .fetch_one(&self.owner)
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

    /// E-05 hasil gagal atas objek `object`, ditunggu sampai `n` (ditulis antrean penolakan di latar belakang).
    async fn e05_of(&self, object: Uuid, n: usize) -> Vec<Value> {
        let mut events = Vec::new();
        for _ in 0..100 {
            events = sqlx::query_scalar(
                "SELECT payload FROM app.audit_outbox \
                  WHERE payload ->> 'event_code' = 'e_05' AND payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
            )
            .bind(object.hyphenated().to_string())
            .fetch_all(&self.relay)
            .await
            .unwrap();
            if events.len() >= n {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        events
    }

    /// Kalender hari kerja sintetis untuk `days` hari mulai besok (WIB): besok libur, sisanya hari kerja.
    async fn seed_calendar(&self, days: i64) {
        let today = now().to_offset(wib()).date();
        for i in 1..=days {
            let d = today + Duration::days(i);
            sqlx::query(
                "INSERT INTO app.workday_calendar (id, calendar_date, is_workday, description) \
                 VALUES ($1, $2, $3, 'Kalender uji') \
                 ON CONFLICT (calendar_date) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(d)
            .bind(i != 1)
            .execute(&self.app)
            .await
            .unwrap();
        }
    }

    /// Jumlah baris E-08 klaim di outbox (untuk memastikan pengajuan yang ditolak tidak meninggalkan jejak audit).
    async fn claim_audits(&self) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.audit_outbox WHERE payload ->> 'action_name' = 'refund_claim_submitted'",
        )
        .fetch_one(&self.relay)
        .await
        .unwrap()
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan header otorisasi dan ID akun.
    async fn admin(&self, roles: &[&str]) -> (String, Uuid) {
        let id = new_id();
        let sub = format!("uji-klaim-admin-{}", id.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                      full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Klaim Sintetis')",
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

    async fn admin_get(&self, auth: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[auth]).await
    }

    async fn decide(&self, auth: &str, claim: Uuid, body: &Value) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            &format!("{ADMIN_CLAIMS}/{claim}/decision"),
            &[auth],
            body,
        )
        .await
    }

    /// Pesanan Terkonfirmasi yang jadwalnya sudah mulai beserta klaim RF-07 yang baru diajukan lewat API.
    async fn submitted_claim(&self) -> (Order, Uuid) {
        let o = self
            .order(now() - Duration::hours(1), Fate::Confirmed)
            .await;
        let r = self.submit(&o).await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        let id = r.json()["data"]["id"].as_str().unwrap().parse().unwrap();
        (o, id)
    }

    /// Klaim RF-07 Diajukan yang batas keputusannya sudah lewat, ditulis langsung (klaim immutable; tanpa DEK asli:
    /// hanya untuk jalur yang tidak membuka alasan).
    async fn overdue_claim(&self, o: &Order) -> Uuid {
        let (claim, key) = (new_id(), new_id());
        let patient: Uuid =
            sqlx::query_scalar("SELECT patient_id FROM app.patient_order WHERE id = $1")
                .bind(o.id)
                .fetch_one(&self.owner)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'claim', $2, '\\x00', 'uji')",
        )
        .bind(key)
        .bind(claim)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.claim (id, created_at, created_by, patient_id, patient_order_id, claim_case, \
                                    description_enc, data_key_id, decision_due_at) \
             VALUES ($1, now() - interval '50 minutes', $2, $3, $4, 'rf_07', '\\x01' || decode(repeat('00', 40), 'hex'), \
                     $5, now() - interval '1 minute')",
        )
        .bind(claim)
        .bind(o.account)
        .bind(patient)
        .bind(o.id)
        .bind(key)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, \
                                                 actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, NULL, 'submitted', 'patient', $3, $4)",
        )
        .bind(new_id())
        .bind(claim)
        .bind(o.account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.claim_state (claim_id, status, version) VALUES ($1, 'submitted', 1)",
        )
        .bind(claim)
        .execute(&self.app)
        .await
        .unwrap();
        claim
    }

    async fn claim_state(&self, claim: Uuid) -> (String, i32) {
        sqlx::query_as("SELECT status, version FROM app.claim_state WHERE claim_id = $1")
            .bind(claim)
            .fetch_one(&self.owner)
            .await
            .unwrap()
    }

    async fn refunds_of(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.refund WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.owner)
            .await
            .unwrap()
    }

    async fn audit_actions(&self, object: Uuid) -> Vec<String> {
        self.events_of(object)
            .await
            .iter()
            .map(|e| e["action_name"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    async fn notifications_of(&self, account: Uuid) -> Vec<(String, Option<String>, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT event_type, target_type, target_id FROM app.in_app_notification \
              WHERE recipient_account_id = $1 ORDER BY created_at, id",
        )
        .bind(account)
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    async fn clear_calendar(&self) {
        sqlx::query(
            "UPDATE app.workday_calendar SET deleted_at = now(), delete_reason = 'uji selesai' \
              WHERE deleted_at IS NULL",
        )
        .execute(&self.app)
        .await
        .unwrap();
    }
}

fn wib() -> UtcOffset {
    UtcOffset::from_hms(7, 0, 0).unwrap()
}

// trace: US-807 AC1 (pengajuan dalam batas PB-15 setelah jadwal berakhir, status "Diajukan", pasien melihat batas
// keputusan PB-05), AC2 (klaim kedua ditolak, KU-05), KEPUTUSAN-58 (kalender tanpa asumsi), ADR-013 (alasan
// terenkripsi DEK wadah klaim), ADR-009 (E-08 di transaksi yang sama), coding-standards §5 (no-store)
#[tokio::test]
async fn patient_submits_a_claim_and_sees_its_status_and_decision_deadline() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let deadline = o.start + Duration::minutes(30) + Duration::hours(48);

    // Penanda: tersedia, kasus RF-07, batas pengajuan = jadwal berakhir + PB-15 (48 jam).
    let r = w.eligibility(&o.token, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["available"], true, "{d}");
    assert_eq!(d["claim_case"], "rf_07", "{d}");
    assert_eq!(d["submission_deadline"], ts(deadline), "{d}");
    assert!(d["existing_claim_id"].is_null(), "{d}");
    common::assert_sukses("GET", "/patient/v1/refund-claim-eligibility/{order_id}");

    // Pengajuan: 201 Diajukan dengan batas keputusan PB-05. Kalender uji: besok libur, lalu hari kerja; PB-05 = 3 hari
    // kerja = 23.59.59 WIB hari keempat setelah tanggal pengajuan.
    let r = w.submit(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/patient/v1/refund-claims");
    let c = r.json()["data"].clone();
    let claim: Uuid = c["id"].as_str().unwrap().parse().unwrap();
    assert_eq!(c["status"], "submitted", "{c}");
    assert_eq!(c["claim_case"], "rf_07", "{c}");
    assert_eq!(c["patient_order_id"], o.id.hyphenated().to_string());
    assert_eq!(c["order_kind"], "clinic_registration");
    assert_eq!(c["care_recipient_id"], o.recipient.hyphenated().to_string());
    let submitted: OffsetDateTime =
        OffsetDateTime::parse(c["created_at"].as_str().unwrap(), &Rfc3339).unwrap();
    let due = (submitted.to_offset(wib()).date() + Duration::days(4))
        .with_hms(23, 59, 59)
        .unwrap()
        .assume_offset(wib());
    let due_of = |v: &Value| {
        OffsetDateTime::parse(v["decision_due_at"].as_str().unwrap(), &Rfc3339).unwrap()
    };
    assert_eq!(due_of(&c), due, "{c}");
    assert!(!r.body.contains("galat saat check-in"), "{}", r.body);

    // Baris: alasan terenkripsi (bukan teks asli), DEK wadah klaim, riwayat versi 1 oleh pasien, proyeksi.
    let (enc, container_type, container_id): (Vec<u8>, String, Uuid) = sqlx::query_as(
        "SELECT c.description_enc, k.container_type, k.container_id FROM app.claim c \
           JOIN app.data_key k ON k.id = c.data_key_id WHERE c.id = $1",
    )
    .bind(claim)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!((container_type.as_str(), container_id), ("claim", claim));
    assert!(
        !String::from_utf8_lossy(&enc).contains("check-in"),
        "alasan tersimpan tanpa enkripsi"
    );
    let history: Vec<HistoryRow> = sqlx::query_as(
        "SELECT version, from_status, to_status, actor_type, actor_account_id FROM app.claim_status_event \
          WHERE claim_id = $1 ORDER BY version",
    )
    .bind(claim)
    .fetch_all(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        history,
        vec![(
            1,
            None,
            "submitted".to_string(),
            "patient".to_string(),
            Some(o.account)
        )]
    );
    let state: (String, i32) =
        sqlx::query_as("SELECT status, version FROM app.claim_state WHERE claim_id = $1")
            .bind(claim)
            .fetch_one(&w.owner)
            .await
            .unwrap();
    assert_eq!(state, ("submitted".to_string(), 1));
    let stored: OffsetDateTime =
        sqlx::query_scalar("SELECT decision_due_at FROM app.claim WHERE id = $1")
            .bind(claim)
            .fetch_one(&w.owner)
            .await
            .unwrap();
    assert_eq!(stored, due, "batas keputusan disimpan saat pengajuan");

    // E-08 lengkap: tenant rekanan, subjek penerima layanan, tanpa alasan.
    let events = w.events_of(claim).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_08");
    assert_eq!(e["action_name"], "refund_claim_submitted", "{e}");
    assert_eq!(e["object_type"], "refund_claim", "{e}");
    assert_eq!(e["tenant_id"], o.partner.hyphenated().to_string(), "{e}");
    assert_eq!(e["actor_account_id"], o.account.hyphenated().to_string());
    assert_eq!(
        e["subjects"][0]["subject_id"],
        o.recipient.hyphenated().to_string()
    );
    assert!(!e.to_string().contains("check-in"), "{e}");

    // Detail dan daftar: alasan terbaca (dipangkas), satu klaim.
    let detail = format!("{CLAIMS}/{claim}");
    let r = w.get(Some(&o.token), &detail).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("GET", "/patient/v1/refund-claims/{claim_id}");
    let d = r.json()["data"].clone();
    assert_eq!(d["description"], REASON, "{d}");
    assert_eq!(d["status"], "submitted");
    assert_eq!(due_of(&d), due, "{d}");
    let r = w.get(Some(&o.token), CLAIMS).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("GET", "/patient/v1/refund-claims");
    let page = r.json()["data"].clone();
    assert_eq!(page["items"].as_array().unwrap().len(), 1, "{page}");
    assert_eq!(page["items"][0]["id"], claim.hyphenated().to_string());
    assert!(page["items"][0].get("description").is_none(), "{page}");
    assert_eq!(page["has_more"], false);
    assert_eq!(due_of(&page["items"][0]), due, "{page}");

    // Kalender diubah sesudah pengajuan (hari kerja pertama dan kedua menjadi libur): batas keputusan klaim yang sudah
    // diajukan tidak bergeser (KEPUTUSAN-3972).
    let day0 = submitted.to_offset(wib()).date();
    sqlx::query(
        "UPDATE app.workday_calendar SET is_workday = false, description = 'Libur uji' \
          WHERE deleted_at IS NULL AND calendar_date IN ($1, $2)",
    )
    .bind(day0 + Duration::days(2))
    .bind(day0 + Duration::days(3))
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.get(Some(&o.token), &detail).await;
    assert_eq!(due_of(&r.json()["data"]), due, "{}", r.body);
    let r = w.get(Some(&o.token), CLAIMS).await;
    assert_eq!(due_of(&r.json()["data"]["items"][0]), due, "{}", r.body);

    // Penanda setelah diklaim: tidak tersedia, menunjuk klaim yang ada; klaim kedua 3238 tanpa efek.
    let r = w.eligibility(&o.token, o.id).await;
    let d = r.json()["data"].clone();
    assert_eq!(d["available"], false, "{d}");
    assert_eq!(d["existing_claim_id"], claim.hyphenated().to_string());
    let keys = w.claim_keys().await;
    let r = w.submit(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3238"), "{}", r.body);
    assert_eq!(w.claims_of(o.id).await, 1);
    assert_eq!(
        w.claim_keys().await,
        keys,
        "DEK tidak dibuat untuk klaim yang ditolak"
    );
    // Kalender bawaan dipulihkan untuk test berikutnya.
    w.clear_calendar().await;
    w.seed_calendar(CALENDAR_DAYS).await;
}

// trace: KEPUTUSAN-3972 (batas keputusan disimpan saat pengajuan; PB-05 atau kalender belum tersedia = 9003),
// KEPUTUSAN-58 (kalender tanpa asumsi hari kerja mingguan), KEPUTUSAN-125 (DEK tidak dibuat bila pengajuan gagal)
#[tokio::test]
async fn submission_is_unavailable_without_a_workday_calendar_and_leaves_no_trace() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let keys = w.claim_keys().await;
    let audits = w.claim_audits().await;

    // Kalender kosong, lalu kalender yang berhenti sebelum hari kerja ke-3 (besok libur, lusa kerja): 9003 tanpa efek.
    for days in [0, 2] {
        w.clear_calendar().await;
        w.seed_calendar(days).await;
        let r = w.submit(&o).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (503, "9003"),
            "kalender {days} hari: {}",
            r.body
        );
        assert_eq!(w.claims_of(o.id).await, 0, "kalender {days} hari");
        assert_eq!(
            w.claim_keys().await,
            keys,
            "DEK tidak dibuat (kalender {days} hari)"
        );
        assert_eq!(
            w.claim_audits().await,
            audits,
            "tanpa E-08 (kalender {days} hari)"
        );
    }
    // Penanda kelayakan tetap tersedia: kalender hanya syarat pengajuan, bukan syarat hak klaim.
    let r = w.eligibility(&o.token, o.id).await;
    assert_eq!(r.json()["data"]["available"], true, "{}", r.body);

    // Kalender dipulihkan: pengajuan yang sama berhasil.
    w.clear_calendar().await;
    w.seed_calendar(CALENDAR_DAYS).await;
    let r = w.submit(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(w.claims_of(o.id).await, 1);
}

// trace: US-807 AC1 (di luar batas pengajuan, tombol klaim tidak tersedia); KEPUTUSAN-3974 status yang boleh diklaim
// RF-07 (sudah dibayar, belum berujung refund lain); KU-05 (tanpa efek)
#[tokio::test]
async fn orders_outside_the_claim_rules_are_not_available_and_leave_no_trace() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let keys = w.claim_keys().await;
    let not_started = w.order(now() + Duration::hours(2), Fate::Confirmed).await;
    let elapsed = w.order(now() - Duration::hours(49), Fate::Completed).await;
    let unpaid = w
        .order(now() - Duration::hours(1), Fate::AwaitingPayment)
        .await;
    let cancelled = w
        .order(now() - Duration::hours(1), Fate::CancelledBySystem)
        .await;
    let refunded = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    sqlx::query(
        "INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, \
             liability_group, amount_idr) \
         SELECT $1, c.patient_order_id, c.payment_receipt_id, c.payment_attempt_id, 'rf_05', 'partner_cause', $3 \
           FROM app.payment_capture c WHERE c.patient_order_id = $2",
    )
    .bind(new_id())
    .bind(refunded.id)
    .bind(SERVICE_IDR)
    .execute(&w.app)
    .await
    .unwrap();
    for (name, o) in [
        ("belum mulai", &not_started),
        ("batas PB-15 lewat", &elapsed),
        ("belum dibayar", &unpaid),
        ("dibatalkan sistem", &cancelled),
        ("sudah punya refund", &refunded),
    ] {
        let r = w.eligibility(&o.token, o.id).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (200, "0000"),
            "{name}: {}",
            r.body
        );
        let d = r.json()["data"].clone();
        assert_eq!(d["available"], false, "{name}: {d}");
        assert!(d["claim_case"].is_null(), "{name}: {d}");
        assert!(d["submission_deadline"].is_null(), "{name}: {d}");
        let r = w.submit(o).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3237"),
            "{name}: {}",
            r.body
        );
        assert_eq!(w.claims_of(o.id).await, 0, "{name}");
    }
    // Kasus selain RF-07 untuk pendaftaran klinik/lab: 3237.
    let ok = w.order(now() - Duration::hours(1), Fate::CheckedIn).await;
    let r = w
        .submit_body(
            &ok.token,
            &json!({"patient_order_id": ok.id.hyphenated().to_string(), "claim_case": "rf_10", "description": REASON}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3237"), "{}", r.body);
    assert_eq!(w.claim_keys().await, keys, "DEK tidak dibuat");
    assert!(w.events_of(ok.id).await.is_empty());
    // Check-in dan Selesai dalam batas = dapat diklaim.
    let r = w.submit(&ok).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let done = w.order(now() - Duration::hours(40), Fate::Completed).await;
    let r = w.submit(&done).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
}

// trace: US-807 AC2 (satu klaim per pesanan, KU-05), AB-36 (pengajuan bersamaan: satu berhasil)
#[tokio::test]
async fn concurrent_submissions_create_exactly_one_claim() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let (a, b, c) = tokio::join!(w.submit(&o), w.submit(&o), w.submit(&o));
    let mut outcomes: Vec<(u16, String)> = [a, b, c].iter().map(|r| (r.status, rc(r))).collect();
    outcomes.sort();
    assert_eq!(
        outcomes,
        vec![
            (201, "0000".to_string()),
            (409, "3238".to_string()),
            (409, "3238".to_string())
        ]
    );
    assert_eq!(w.claims_of(o.id).await, 1);
}

// trace: KU-03 (pesanan dan klaim akun lain dijawab 404 3001 identik dengan ID yang tidak ada), E-05 hasil gagal atas
// objek itu (pola TD-1782), 401 tanpa token, ID bukan UUID 404
#[tokio::test]
async fn another_accounts_orders_and_claims_are_not_found_and_recorded_as_failed_e05() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let stranger = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let r = w.submit(&o).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let claim: Uuid = r.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let missing = new_id();

    let foreign = w.eligibility(&stranger.token, o.id).await;
    let none = w.eligibility(&stranger.token, missing).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));
    let body = |id: Uuid| json!({"patient_order_id": id.hyphenated().to_string(), "claim_case": "rf_07", "description": REASON});
    let foreign = w.submit_body(&stranger.token, &body(o.id)).await;
    let none = w.submit_body(&stranger.token, &body(missing)).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));
    let foreign = w
        .get(Some(&stranger.token), &format!("{CLAIMS}/{claim}"))
        .await;
    let none = w
        .get(Some(&stranger.token), &format!("{CLAIMS}/{missing}"))
        .await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));
    // Daftar milik orang asing tidak memuat klaim pemilik; cursor milik orang lain = halaman kosong.
    let r = w
        .get(Some(&stranger.token), &format!("{CLAIMS}?cursor={claim}"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["items"].as_array().unwrap().is_empty());
    assert_eq!(w.claims_of(o.id).await, 1);

    let order_denials = w.e05_of(o.id, 2).await;
    assert_eq!(order_denials.len(), 2, "{order_denials:?}");
    let claim_denials = w.e05_of(claim, 1).await;
    assert_eq!(claim_denials.len(), 1, "{claim_denials:?}");
    for (e, object_type) in order_denials
        .iter()
        .map(|e| (e, "patient_order"))
        .chain(claim_denials.iter().map(|e| (e, "refund_claim")))
    {
        audit_support::assert_event_complete(e, "e_05");
        assert_eq!(e["outcome"], "failure", "{e}");
        assert_eq!(e["outcome_reason_code"], "access_denied", "{e}");
        assert_eq!(e["object_type"], object_type, "{e}");
        assert_eq!(
            e["actor_account_id"],
            stranger.account.hyphenated().to_string()
        );
        assert_eq!(
            e["subjects"][0]["subject_id"],
            o.recipient.hyphenated().to_string()
        );
    }
    assert!(w.e05_of(missing, 1).await.is_empty());

    // Tanpa token 401; ID bukan UUID 404.
    let r = w.get(None, CLAIMS).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w.get(Some(&o.token), &format!("{CLAIMS}/bukan-uuid")).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w
        .get(Some(&o.token), &format!("{ELIGIBILITY}/bukan-uuid"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
}

// trace: ADR-034 (400/415/422 tanpa efek), coding-standards §5.1 (batas halaman), US-807 AC1 (alasan wajib), ADR-013
// (tanpa keyring = 503, bukan menyimpan tanpa enkripsi)
#[tokio::test]
async fn malformed_requests_and_missing_keyring_are_refused_without_effect() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let auth = format!("Authorization: Bearer {}", o.token);
    for (name, body) in [
        (
            "alasan kosong",
            json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07", "description": "   "}),
        ),
        (
            "alasan terlalu panjang",
            json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07", "description": "a".repeat(2001)}),
        ),
        (
            "karakter kendali",
            json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07", "description": "a\u{7}b"}),
        ),
        (
            "ID pesanan bukan UUID",
            json!({"patient_order_id": "x", "claim_case": "rf_07", "description": REASON}),
        ),
        (
            "kasus tidak dikenal",
            json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_99", "description": REASON}),
        ),
        (
            "field tidak dikenal",
            json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07", "description": REASON, "amount_idr": 1}),
        ),
    ] {
        let r = w.submit_body(&o.token, &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{name}: {}",
            r.body
        );
    }
    let r = common::request_with_body(
        w.addr,
        "POST",
        CLAIMS,
        &[&auth, "Content-Type: application/json"],
        Some(b"{bukan json"),
    )
    .await;
    assert_eq!(r.status, 400, "{}", r.body);
    let r = common::request_with_body(
        w.addr,
        "POST",
        CLAIMS,
        &[&auth, "Content-Type: text/plain"],
        Some(b"teks"),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
    for q in ["limit=0", "limit=101", "cursor=bukan-uuid", "lain=1"] {
        let r = w.get(Some(&o.token), &format!("{CLAIMS}?{q}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{q}: {}",
            r.body
        );
    }
    assert_eq!(w.claims_of(o.id).await, 0);

    // Tanpa keyring DEK: 503 tanpa efek.
    let bare = world_with(false).await;
    let o2 = bare
        .order(now() - Duration::hours(1), Fate::Confirmed)
        .await;
    let r = bare.submit(&o2).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert_eq!(bare.claims_of(o2.id).await, 0);
}

fn constraint_of(r: Result<sqlx::postgres::PgQueryResult, sqlx::Error>) -> String {
    match r {
        Ok(_) => panic!("database menerima baris yang seharusnya ditolak"),
        Err(sqlx::Error::Database(e)) => e
            .constraint()
            .map(str::to_string)
            .unwrap_or_else(|| e.message().to_string()),
        Err(e) => panic!("{e}"),
    }
}

// trace: ADR-004 (klaim dan riwayatnya immutable), ADR-008 (bentuk riwayat), US-807 AC4
// (penolakan wajib alasan): lapis database menolak walau aplikasi keliru
#[tokio::test]
async fn the_database_refuses_claims_the_rules_do_not_allow() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let r = w.submit(&o).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let claim: Uuid = r.json()["data"]["id"].as_str().unwrap().parse().unwrap();

    // Riwayat: versi 2 oleh pasien, penolakan tanpa alasan.
    let event = |to: &'static str, actor: &'static str, reason: Option<&'static str>| {
        let app = w.app.clone();
        let account = o.account;
        async move {
            sqlx::query(
                "INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, reason_code, \
                     actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, 2, 'submitted', $3, $4, $5, $6, $7)",
            )
            .bind(new_id())
            .bind(claim)
            .bind(to)
            .bind(reason)
            .bind(actor)
            .bind(account)
            .bind(new_id())
            .execute(&app)
            .await
        }
    };
    let c = constraint_of(event("approved", "patient", None).await);
    assert!(c.starts_with("ck_claim_status_event"), "{c}");
    let c = constraint_of(event("rejected", "rs_admin", None).await);
    assert!(c.starts_with("ck_claim_status_event"), "{c}");

    // Ubah/hapus klaim dan riwayatnya ditolak (ADR-004).
    for sql in [
        "UPDATE app.claim SET claim_case = 'rf_06' WHERE id = $1",
        "DELETE FROM app.claim WHERE id = $1",
        "UPDATE app.claim_status_event SET to_status = 'approved' WHERE claim_id = $1",
        "DELETE FROM app.claim_status_event WHERE claim_id = $1",
    ] {
        let r = sqlx::query(sql).bind(claim).execute(&w.app).await;
        assert!(r.is_err(), "{sql}");
    }
    assert_eq!(w.claims_of(o.id).await, 1);
}

// trace: US-807 AC3 (Layanan Pelanggan menyetujui: refund sesuai matriks, kewajiban per pihak AB-34, pasien diberi tahu),
// PRD §3.5 RF-07 (seluruh pembayaran, penyebab platform), DD A14.1 (`refund.claim_id`), AB-36 (keputusan kedua ditolak),
// KEPUTUSAN-580 (E-05 sebelum alasan dibaca), ADR-009 (E-08 di transaksi yang sama)
#[tokio::test]
async fn customer_service_approves_a_claim_and_a_platform_cause_refund_is_created() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, claim) = w.submitted_claim().await;
    let (cs, cs_id) = w.admin(&["customer_service"]).await;

    // Antrean: klaim Diajukan, belum tereskalasi, tanpa alasan pasien.
    let r = w.admin_get(&cs, ADMIN_CLAIMS).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("GET", "/backoffice/v1/refund-claims");
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let item = items
        .iter()
        .find(|i| i["claim_id"] == claim.hyphenated().to_string())
        .expect("klaim ada di antrean")
        .clone();
    assert_eq!(item["status"], "submitted", "{item}");
    assert_eq!(item["escalated"], false, "{item}");
    assert_eq!(item["order"]["order_id"], o.id.hyphenated().to_string());
    assert!(!r.body.contains("galat saat check-in"), "{}", r.body);

    // Detail: alasan terbaca, pratinjau refund = seluruh pembayaran, kewajiban rekanan = harga rekanan (non-QRIS).
    let r = w.admin_get(&cs, &format!("{ADMIN_CLAIMS}/{claim}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/refund-claims/{claim_id}");
    let d = r.json()["data"].clone();
    assert_eq!(d["description"], REASON, "{d}");
    assert_eq!(d["order_refunded"], false, "{d}");
    assert_eq!(
        d["refund_preview"]["amount_idr"],
        SERVICE_IDR + FEE_IDR,
        "{d}"
    );
    assert_eq!(
        d["refund_preview"]["liability_group"], "platform_cause",
        "{d}"
    );
    assert_eq!(
        d["refund_preview"]["partner_obligation_idr"], PARTNER_IDR,
        "{d}"
    );
    assert!(d["decision"].is_null(), "{d}");
    assert_eq!(d["evidence"], json!([]), "{d}");
    // TD-2893: klaim Diajukan belum beracuan retensi (acuan = status akhir).
    assert_eq!(w.retention_anchor(claim).await, None);
    let opened: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_opened")
        .collect();
    assert_eq!(opened.len(), 1, "E-05 membuka detail");
    audit_support::assert_event_complete(&opened[0], "e_05");
    assert_eq!(
        opened[0]["actor_account_id"],
        cs_id.hyphenated().to_string()
    );
    assert!(!opened[0].to_string().contains("galat saat check-in"));

    // Setuju: 200 Disetujui, refund RF-07 seluruh pembayaran.
    let r = w.decide(&cs, claim, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/backoffice/v1/refund-claims/{claim_id}/decision");
    let out = r.json()["data"].clone();
    assert_eq!(out["status"], "approved", "{out}");
    assert_eq!(out["refund_amount_idr"], SERVICE_IDR + FEE_IDR, "{out}");
    // TD-2893: keputusan menulis acuan retensi wadah `claim` sekali (pemutus tercatat).
    assert_eq!(
        w.retention_anchor(claim).await,
        Some(("claim".to_string(), Some(cs_id)))
    );
    let refund: Uuid = out["refund_id"].as_str().unwrap().parse().unwrap();

    let (case, group, amount, claim_of, created_by, status): (
        String,
        String,
        i64,
        Option<Uuid>,
        Option<Uuid>,
        String,
    ) = sqlx::query_as(
        "SELECT r.refund_case, r.liability_group, r.amount_idr, r.claim_id, r.created_by, s.status \
               FROM app.refund r JOIN app.refund_state s ON s.refund_id = r.id WHERE r.id = $1",
    )
    .bind(refund)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        (
            case.as_str(),
            group.as_str(),
            amount,
            claim_of,
            created_by,
            status.as_str()
        ),
        (
            "rf_07",
            "platform_cause",
            SERVICE_IDR + FEE_IDR,
            Some(claim),
            Some(cs_id),
            "processing"
        )
    );
    let (ob_partner, ob_group, ob_amount, ob_status): (Uuid, String, i64, String) = sqlx::query_as(
        "SELECT p.partner_id, p.liability_group, p.amount_idr, s.status FROM app.partner_obligation p \
           JOIN app.partner_obligation_state s ON s.partner_obligation_id = p.id WHERE p.refund_id = $1",
    )
    .bind(refund)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        (ob_partner, ob_group.as_str(), ob_amount, ob_status.as_str()),
        (o.partner, "platform_cause", PARTNER_IDR, "open")
    );
    assert_eq!(w.claim_state(claim).await, ("approved".to_string(), 2));
    let history: Vec<HistoryRow> = sqlx::query_as(
        "SELECT version, from_status, to_status, actor_type, actor_account_id FROM app.claim_status_event \
          WHERE claim_id = $1 ORDER BY version",
    )
    .bind(claim)
    .fetch_all(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        history[1],
        (
            2,
            Some("submitted".into()),
            "approved".into(),
            "rs_admin".into(),
            Some(cs_id)
        )
    );

    // E-08 keputusan (rujukan refund, tenant rekanan, subjek penerima layanan) dan refund dibuat.
    let decided: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_approved")
        .collect();
    assert_eq!(decided.len(), 1);
    audit_support::assert_event_complete(&decided[0], "e_08");
    let e = decided[0].to_string();
    assert!(e.contains(&refund.hyphenated().to_string()), "{e}");
    assert!(e.contains(&o.partner.hyphenated().to_string()), "{e}");
    assert!(e.contains(&o.recipient.hyphenated().to_string()), "{e}");
    assert!(
        w.audit_actions(refund)
            .await
            .contains(&"refund_created".to_string())
    );
    // Pasien diberi tahu "refund dibuat" (entitas pesanan).
    assert!(w.notifications_of(o.account).await.contains(&(
        "refund_created".into(),
        Some("patient_order".into()),
        Some(o.id)
    )));

    // Pasien melihat klaim Disetujui beserta waktu keputusan, tanpa alasan penolakan.
    let r = w.get(Some(&o.token), &format!("{CLAIMS}/{claim}")).await;
    let pd = r.json()["data"].clone();
    assert_eq!(pd["status"], "approved", "{pd}");
    assert!(pd["decision"]["decided_at"].is_string(), "{pd}");
    assert!(pd["decision"]["reason_code"].is_null(), "{pd}");
    assert!(pd["decision"]["note"].is_null(), "{pd}");

    // Keputusan kedua (setuju atau tolak) = 3204 tanpa refund kedua.
    let again = w.decide(&cs, claim, &json!({"decision": "approve"})).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (409, "3204"),
        "{}",
        again.body
    );
    let reject = w
        .decide(
            &cs,
            claim,
            &json!({"decision": "reject", "reason_code": "other", "note": NOTE}),
        )
        .await;
    assert_eq!(
        (reject.status, rc(&reject).as_str()),
        (409, "3204"),
        "{}",
        reject.body
    );
    assert_eq!(w.refunds_of(o.id).await, 1);
    // Klaim tidak ada: 404; ID bukan UUID: 404.
    let r = w
        .decide(&cs, new_id(), &json!({"decision": "approve"}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}/bukan-uuid"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
}

// trace: US-807 AC4 (penolakan wajib alasan; pasien diberi tahu alasannya; klaim baru tidak dapat diajukan), DD A14.7
// (note_enc wadah klaim), A6.7 (kode alasan aktif), ADR-013
#[tokio::test]
async fn rejection_requires_an_active_reason_and_a_note_and_the_patient_reads_it() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, claim) = w.submitted_claim().await;
    let (cs, _) = w.admin(&["customer_service"]).await;

    let r = w.admin_get(&cs, REJECTION_REASONS).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/refund-claim-rejection-reasons");
    let codes: Vec<String> = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["code"].as_str().unwrap().to_string())
        .collect();
    assert!(codes.contains(&"other".to_string()), "{codes:?}");
    assert!(
        codes.contains(&"not_platform_failure".to_string()),
        "{codes:?}"
    );

    // Isian tidak sah: 422 tanpa efek (klaim tetap Diajukan, tanpa riwayat versi 2, tanpa notifikasi).
    let before = w.notifications_of(o.account).await.len();
    for body in [
        json!({"decision": "reject", "note": NOTE}),
        json!({"decision": "reject", "reason_code": "other"}),
        json!({"decision": "reject", "reason_code": "other", "note": "   "}),
        json!({"decision": "reject", "reason_code": "bukan_kode_aktif", "note": NOTE}),
        json!({"decision": "approve", "note": NOTE}),
        json!({"decision": "maybe"}),
        json!({"decision": "approve", "extra": true}),
    ] {
        let r = w.decide(&cs, claim, &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{body} {}",
            r.body
        );
        assert!(!r.body.contains("Catatan sistem"), "{}", r.body);
    }
    assert_eq!(w.claim_state(claim).await, ("submitted".to_string(), 1));
    assert_eq!(w.notifications_of(o.account).await.len(), before);

    // Tolak: 200 Ditolak, keterangan terenkripsi DEK wadah klaim.
    let r = w
        .decide(
            &cs,
            claim,
            &json!({"decision": "reject", "reason_code": "other", "note": format!("  {NOTE} ")}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let out = r.json()["data"].clone();
    assert_eq!(out["status"], "rejected", "{out}");
    assert!(
        out["refund_id"].is_null() && out["refund_amount_idr"].is_null(),
        "{out}"
    );
    let (code, enc, note_key, claim_key): (String, Vec<u8>, Uuid, Uuid) = sqlx::query_as(
        "SELECT e.reason_code, e.note_enc, e.note_data_key_id, c.data_key_id FROM app.claim_status_event e \
           JOIN app.claim c ON c.id = e.claim_id WHERE e.claim_id = $1 AND e.version = 2",
    )
    .bind(claim)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(code, "other");
    assert_eq!(note_key, claim_key);
    // TD-2893: penolakan juga status akhir = acuan retensi wadah `claim`.
    assert_eq!(
        w.retention_anchor(claim).await.map(|(c, _)| c),
        Some("claim".to_string())
    );
    assert_eq!(enc[0], 1);
    assert!(!String::from_utf8_lossy(&enc).contains("check-in berhasil"));
    assert_eq!(w.refunds_of(o.id).await, 0);
    let rejected: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_rejected")
        .collect();
    assert_eq!(rejected.len(), 1);
    audit_support::assert_event_complete(&rejected[0], "e_08");
    assert!(rejected[0].to_string().contains("\"other\""));
    assert!(!rejected[0].to_string().contains("check-in berhasil"));
    // Pasien diberi tahu (entitas klaim) dan membaca alasannya di detail klaim.
    assert!(w.notifications_of(o.account).await.contains(&(
        "refund_claim_rejected".into(),
        Some("refund_claim".into()),
        Some(claim)
    )));
    let r = w.get(Some(&o.token), &format!("{CLAIMS}/{claim}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let pd = r.json()["data"].clone();
    assert_eq!(pd["status"], "rejected", "{pd}");
    assert_eq!(pd["decision"]["reason_code"], "other", "{pd}");
    assert_eq!(
        pd["decision"]["reason_label"], "Alasan lain (lihat keterangan)",
        "{pd}"
    );
    assert_eq!(pd["decision"]["note"], NOTE, "{pd}");
    // Admin juga membaca keputusan di detail.
    let r = w.admin_get(&cs, &format!("{ADMIN_CLAIMS}/{claim}")).await;
    let d = r.json()["data"].clone();
    assert_eq!(d["decision"]["note"], NOTE, "{d}");
    assert!(d["refund_preview"].is_null(), "{d}");
    // Klaim baru untuk pesanan yang sama tidak dapat diajukan (KEPUTUSAN-50).
    let r = w.submit(&o).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3238"), "{}", r.body);
    // Antrean Ditolak memuat klaim ini.
    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}?status=rejected&limit=100"))
        .await;
    assert!(
        r.body.contains(&claim.hyphenated().to_string()),
        "{}",
        r.body
    );
    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}?status=escalated"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
}

// trace: TD-2853 (refund lain diperiksa ulang di bawah kunci, kode jelas bukan 500 dari UQ), US-807 AC3, AB-36
#[tokio::test]
async fn approval_is_refused_without_effect_when_the_order_already_has_another_refund() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, claim) = w.submitted_claim().await;
    let (cs, _) = w.admin(&["customer_service"]).await;
    // Refund otomatis lain tercatat sesudah klaim diajukan (mis. rekanan membatalkan, RF-05 penyebab rekanan; RF-04
    // dijaga trigger fn_refund_guard untuk pesanan "Tenaga kesehatan tidak hadir" saja, migrasi 20261230100000).
    let (receipt, attempt): (Uuid, Uuid) = sqlx::query_as(
        "SELECT payment_receipt_id, payment_attempt_id FROM app.payment_capture WHERE patient_order_id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, \
                                 liability_group, amount_idr) VALUES ($1, $2, $3, $4, 'rf_05', 'partner_cause', $5)",
    )
    .bind(new_id())
    .bind(o.id)
    .bind(receipt)
    .bind(attempt)
    .bind(SERVICE_IDR + FEE_IDR)
    .execute(&w.app)
    .await
    .unwrap();

    let r = w.admin_get(&cs, &format!("{ADMIN_CLAIMS}/{claim}")).await;
    let d = r.json()["data"].clone();
    assert_eq!(d["order_refunded"], true, "{d}");
    assert!(d["refund_preview"].is_null(), "{d}");

    let r = w.decide(&cs, claim, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3241"), "{}", r.body);
    assert_eq!(w.claim_state(claim).await, ("submitted".to_string(), 1));
    assert_eq!(w.refunds_of(o.id).await, 1);
    assert!(
        !w.audit_actions(claim)
            .await
            .contains(&"refund_claim_approved".to_string())
    );
    // Klaim tetap dapat ditolak dengan keterangan yang sesuai.
    let r = w
        .decide(
            &cs,
            claim,
            &json!({"decision": "reject", "reason_code": "other", "note": NOTE}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
}

// trace: US-807 AC5, AB-33 (PB-05 habis: ditandai terlambat dan dieskalasi ke Super Admin, tanpa disetujui atau ditolak
// otomatis), AC3 (Super Admin memutuskan klaim tereskalasi), wireframe C03, ADR-012 (Keuangan 403)
#[tokio::test]
async fn overdue_claims_are_escalated_once_and_decided_only_by_super_admin() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;
    let claim = w.overdue_claim(&o).await;
    let (cs, cs_id) = w.admin(&["customer_service"]).await;
    let (sa, sa_id) = w.admin(&["super_admin"]).await;
    let (_, sa_revoked) = w.admin(&["super_admin"]).await;
    let (_, auditor) = w.admin(&["auditor"]).await;
    let (finance, _) = w.admin(&["finance"]).await;

    // Sebelum job berjalan, klaim sudah tereskalasi menurut jam server: Layanan Pelanggan 3242 tanpa efek.
    let r = w.decide(&cs, claim, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3242"), "{}", r.body);
    assert_eq!(w.claim_state(claim).await, ("submitted".to_string(), 1));
    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}?escalated=true&limit=100"))
        .await;
    let item = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["claim_id"] == claim.hyphenated().to_string())
        .cloned()
        .expect("klaim tereskalasi tampil");
    assert_eq!(item["escalated"], true, "{item}");
    assert!(item["escalated_at"].is_null(), "{item}");
    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}?escalated=false&limit=100"))
        .await;
    assert!(
        !r.body.contains(&claim.hyphenated().to_string()),
        "{}",
        r.body
    );

    // Job eskalasi: satu tanda per klaim, E-08 oleh sistem; putaran kedua tanpa efek. Status klaim tetap Diajukan.
    let settings = rs_backend::modules::payment::api::RefundSettings::DEFAULT;
    let report =
        rs_backend::modules::payment::api::sweep_refunds(&w.app, &SystemClock, None, settings)
            .await
            .unwrap();
    assert!(report.escalated >= 1, "{}", report.escalated);
    rs_backend::modules::payment::api::sweep_refunds(&w.app, &SystemClock, None, settings)
        .await
        .unwrap();
    let marks: i64 =
        sqlx::query_scalar("SELECT count(*) FROM app.claim_escalation WHERE claim_id = $1")
            .bind(claim)
            .fetch_one(&w.owner)
            .await
            .unwrap();
    assert_eq!(marks, 1);
    assert_eq!(w.claim_state(claim).await, ("submitted".to_string(), 1));
    let escalations: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_escalated")
        .collect();
    assert_eq!(escalations.len(), 1);
    audit_support::assert_event_complete(&escalations[0], "e_08");
    assert!(
        escalations[0].to_string().contains("\"queued\""),
        "{}",
        escalations[0]
    );

    // TD-2894: email eskalasi diantre sekali per Super Admin aktif (bukan Layanan Pelanggan, Auditor, Keuangan), hanya
    // kode kejadian dan dua ID di payload; penerima diperiksa ulang saat kirim.
    let queued = w.admin_email_jobs(claim).await;
    assert!(
        queued.contains(&sa_id) && queued.contains(&sa_revoked),
        "{queued:?}"
    );
    assert!(
        !queued.contains(&cs_id) && !queued.contains(&auditor),
        "{queued:?}"
    );
    assert_eq!(
        queued.len(),
        queued
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
    );
    let payload: Value = sqlx::query_scalar(
        "SELECT payload FROM app.job WHERE job_type = 'notification_admin_email' AND payload ->> 'subject_id' = $1           AND payload ->> 'account_id' = $2",
    )
    .bind(claim.hyphenated().to_string())
    .bind(sa_id.hyphenated().to_string())
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        payload["event"], "admin_refund_claim_escalated",
        "{payload}"
    );
    assert_eq!(payload.as_object().unwrap().len(), 3, "{payload}");
    sqlx::query(
        "UPDATE app.rs_admin_role SET deleted_at = now(), delete_reason = 'uji_cabut' WHERE account_id = $1",
    )
    .bind(sa_revoked)
    .execute(&w.app)
    .await
    .unwrap();
    let mail = Arc::new(FakeMail::default());
    let worker = admin_worker(&w.app, Arc::clone(&mail));
    for _ in 0..500 {
        if worker.round().await.unwrap().claimed == 0 {
            break;
        }
    }
    let sa_email = format!("uji-klaim-admin-{}@example.com", sa_id.simple());
    let sent: Vec<(String, String, String)> = mail
        .sent
        .lock()
        .unwrap()
        .iter()
        .map(|(to, m)| (to.clone(), m.subject.to_string(), m.text.clone()))
        .collect();
    let to_sa: Vec<_> = sent.iter().filter(|(to, _, _)| *to == sa_email).collect();
    assert_eq!(to_sa.len(), 1, "{sent:?}");
    assert_eq!(
        to_sa[0].1,
        "Klaim refund terlambat diputuskan dan dieskalasi ke Super Admin"
    );
    assert!(!to_sa[0].2.contains(&o.id.hyphenated().to_string()));
    assert!(!to_sa[0].2.contains("galat saat check-in"));
    let revoked_email = format!("uji-klaim-admin-{}@example.com", sa_revoked.simple());
    assert!(
        !sent.iter().any(|(to, _, _)| *to == revoked_email),
        "{sent:?}"
    );
    let (status, error): (String, Option<String>) = sqlx::query_as(
        "SELECT status, last_error FROM app.job WHERE job_type = 'notification_admin_email'            AND payload ->> 'subject_id' = $1 AND payload ->> 'account_id' = $2",
    )
    .bind(claim.hyphenated().to_string())
    .bind(sa_revoked.hyphenated().to_string())
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), error.as_deref()),
        ("failed", Some("recipient_unavailable"))
    );

    // Keuangan tidak punya akses (403); Layanan Pelanggan tetap 3242; Super Admin memutuskan.
    let r = w
        .decide(&finance, claim, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w.admin_get(&finance, ADMIN_CLAIMS).await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w.decide(&cs, claim, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3242"), "{}", r.body);
    let r = w.decide(&sa, claim, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let (created_by, claim_of): (Option<Uuid>, Option<Uuid>) =
        sqlx::query_as("SELECT created_by, claim_id FROM app.refund WHERE patient_order_id = $1")
            .bind(o.id)
            .fetch_one(&w.owner)
            .await
            .unwrap();
    assert_eq!((created_by, claim_of), (Some(sa_id), Some(claim)));
    let approved: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_approved")
        .collect();
    assert!(
        approved[0].to_string().contains("\"escalated\""),
        "{}",
        approved[0]
    );

    // Super Admin tanpa sub-peran Layanan Pelanggan tidak memutuskan klaim yang belum tereskalasi.
    let (_, fresh) = w.submitted_claim().await;
    let r = w.decide(&sa, fresh, &json!({"decision": "approve"})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3242"), "{}", r.body);
    assert_eq!(w.claim_state(fresh).await, ("submitted".to_string(), 1));
}

// trace: DD A14.1 (refund.claim_id), A14.7 (rantai versi), A14.10 (eskalasi), US-807 AC3-AC5, ADR-004
#[tokio::test]
async fn the_database_refuses_claim_refunds_and_escalations_the_rules_do_not_allow() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (o, claim) = w.submitted_claim().await;
    let (receipt, attempt): (Uuid, Uuid) = sqlx::query_as(
        "SELECT payment_receipt_id, payment_attempt_id FROM app.payment_capture WHERE patient_order_id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    let refund = |case: &'static str, group: &'static str, claim_id: Option<Uuid>| {
        sqlx::query(
            "INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, \
                                     liability_group, amount_idr, claim_id) VALUES ($1, $2, $3, $4, $5, $6, 1000, $7)",
        )
        .bind(new_id())
        .bind(o.id)
        .bind(receipt)
        .bind(attempt)
        .bind(case)
        .bind(group)
        .bind(claim_id)
    };
    // Klaim belum Disetujui: refund atas klaim ditolak trigger; RF-07 tanpa klaim ditolak CHECK.
    let got = constraint_of(
        refund("rf_07", "platform_cause", Some(claim))
            .execute(&w.app)
            .await,
    );
    assert!(got.contains("ck_refund_claim_approved"), "{got}");
    let got = constraint_of(
        refund("rf_07", "platform_cause", None)
            .execute(&w.app)
            .await,
    );
    assert!(got.contains("ck_refund_claim_id"), "{got}");
    // Rantai versi riwayat: versi lompat ditolak.
    let (_, admin_id) = w.admin(&["customer_service"]).await;
    let event = |version: i32, to: &'static str| {
        sqlx::query(
            "INSERT INTO app.claim_status_event (id, claim_id, version, from_status, to_status, actor_type, \
                                                 actor_account_id, correlation_id) \
             VALUES ($1, $2, $3, 'submitted', $4, 'rs_admin', $5, $6)",
        )
        .bind(new_id())
        .bind(claim)
        .bind(version)
        .bind(to)
        .bind(admin_id)
        .bind(new_id())
    };
    let got = constraint_of(event(3, "approved").execute(&w.app).await);
    assert!(got.contains("ck_claim_status_event_version_chain"), "{got}");
    // Sesudah klaim Disetujui: kasus bukan klaim membawa klaim, RF-07 bukan penyebab platform, dan kasus klaim lain
    // (tidak cocok dengan kasus klaim) ditolak.
    event(2, "approved").execute(&w.app).await.unwrap();
    sqlx::query("UPDATE app.claim_state SET status = 'approved', version = 2 WHERE claim_id = $1")
        .bind(claim)
        .execute(&w.app)
        .await
        .unwrap();
    for (case, group, constraint) in [
        ("rf_05", "partner_cause", "ck_refund_claim_id"),
        ("rf_07", "partner_cause", "ck_refund_rf_07_platform_cause"),
        (
            "rf_06",
            "partner_cause",
            "fk_refund_claim_id_patient_order_id_refund_case",
        ),
    ] {
        let got = constraint_of(refund(case, group, Some(claim)).execute(&w.app).await);
        assert!(got.contains(constraint), "{case} {group}: {got}");
    }
    // Satu refund per klaim.
    refund("rf_07", "platform_cause", Some(claim))
        .execute(&w.app)
        .await
        .unwrap();
    let got = constraint_of(
        refund("rf_07", "platform_cause", Some(claim))
            .execute(&w.app)
            .await,
    );
    assert!(got.starts_with("uq"), "{got}");
    // Keputusan kedua (versi 3) ditolak rantai versi.
    let got = constraint_of(event(3, "rejected").execute(&w.app).await);
    assert!(got.starts_with("ck_claim_status_event"), "{got}");
    // Eskalasi klaim yang belum lewat batas keputusan ditolak; eskalasi tidak dapat diubah.
    let got = constraint_of(
        sqlx::query(
            "INSERT INTO app.claim_escalation (id, created_at, claim_id) VALUES ($1, now(), $2)",
        )
        .bind(new_id())
        .bind(claim)
        .execute(&w.app)
        .await,
    );
    assert!(
        got.contains("ck_claim_escalation_overdue_submitted"),
        "{got}"
    );
    let got = constraint_of(
        sqlx::query("DELETE FROM app.claim_escalation WHERE claim_id = $1")
            .bind(claim)
            .execute(&w.app)
            .await,
    );
    assert!(got.contains("permission denied"), "{got}");
}

// trace: US-807 AC3 (antrean klaim berpaginasi kursor, ADR-034 butir 3): klaim kursor yang diputuskan admin lain di antara
// dua halaman tetap menjadi acuan posisi, halaman berikutnya tidak kosong
#[tokio::test]
async fn the_next_queue_page_survives_the_cursor_claim_being_decided() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (_, first) = w.submitted_claim().await;
    let (_, second) = w.submitted_claim().await;
    let (cs, _) = w.admin(&["customer_service"]).await;

    // Halaman limit=1 sampai bertemu klaim pertama (antrean bersama test lain); kursornya = klaim itu sendiri.
    let mut cursor: Option<String> = None;
    let mut found = false;
    for _ in 0..500 {
        let path = match &cursor {
            Some(c) => format!("{ADMIN_CLAIMS}?limit=1&cursor={c}"),
            None => format!("{ADMIN_CLAIMS}?limit=1"),
        };
        let r = w.admin_get(&cs, &path).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let data = r.json()["data"].clone();
        let items = data["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 1, "{data}");
        if items[0]["claim_id"] == first.hyphenated().to_string() {
            assert_eq!(data["has_more"], true, "{data}");
            assert_eq!(
                data["next_cursor"],
                first.hyphenated().to_string(),
                "{data}"
            );
            found = true;
            break;
        }
        cursor = data["next_cursor"].as_str().map(str::to_string);
        assert!(
            cursor.is_some(),
            "klaim pertama tidak ditemukan di antrean: {data}"
        );
    }
    assert!(found);

    // Klaim kursor diputuskan sebelum halaman berikutnya diminta.
    let r = w
        .decide(
            &cs,
            first,
            &json!({"decision": "reject", "reason_code": "other", "note": NOTE}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    let r = w
        .admin_get(&cs, &format!("{ADMIN_CLAIMS}?limit=1&cursor={first}"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let data = r.json()["data"].clone();
    let items = data["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{data}");
    assert_eq!(
        items[0]["claim_id"],
        second.hyphenated().to_string(),
        "{data}"
    );
}

// trace: US-807 AC3, AB-36 (satu keputusan per klaim, satu refund per klaim), KU-05 (permintaan bersamaan): dua keputusan
// paralel atas klaim yang sama, tepat satu berhasil dan yang lain 3204 tanpa efek
#[tokio::test]
async fn concurrent_decisions_on_one_claim_have_exactly_one_winner() {
    let _serial = SERIAL.lock().await;
    let w = world().await;
    let (cs_a, _) = w.admin(&["customer_service"]).await;
    let (cs_b, _) = w.admin(&["customer_service"]).await;
    let approve = json!({"decision": "approve"});
    let reject = json!({"decision": "reject", "reason_code": "other", "note": NOTE});

    for (label, a, b) in [
        ("setuju lawan setuju", &approve, &approve),
        ("setuju lawan tolak", &approve, &reject),
    ] {
        let (o, claim) = w.submitted_claim().await;
        let (ra, rb) = tokio::join!(w.decide(&cs_a, claim, a), w.decide(&cs_b, claim, b));
        let outcomes = [
            (
                ra.status,
                rc(&ra),
                a["decision"].as_str().unwrap().to_string(),
            ),
            (
                rb.status,
                rc(&rb),
                b["decision"].as_str().unwrap().to_string(),
            ),
        ];
        let winners: Vec<&(u16, String, String)> =
            outcomes.iter().filter(|(s, _, _)| *s == 200).collect();
        assert_eq!(winners.len(), 1, "{label}: {} | {}", ra.body, rb.body);
        for (status, code, _) in outcomes.iter().filter(|(s, _, _)| *s != 200) {
            assert_eq!(*status, 409, "{label}: {} | {}", ra.body, rb.body);
            assert!(
                code == "3204" || code == "3241",
                "{label}: {} | {}",
                ra.body,
                rb.body
            );
        }
        let won = winners[0].2.as_str();
        let refunds = w.refunds_of(o.id).await;
        let expected_status = if won == "approve" {
            "approved"
        } else {
            "rejected"
        };
        assert_eq!(
            w.claim_state(claim).await,
            (expected_status.to_string(), 2),
            "{label}"
        );
        assert_eq!(refunds, i64::from(won == "approve"), "{label}");
        let decisions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.claim_status_event WHERE claim_id = $1 AND version = 2",
        )
        .bind(claim)
        .fetch_one(&w.owner)
        .await
        .unwrap();
        assert_eq!(decisions, 1, "{label}");
        let decided = w
            .audit_actions(claim)
            .await
            .into_iter()
            .filter(|a| a == "refund_claim_approved" || a == "refund_claim_rejected")
            .count();
        assert_eq!(decided, 1, "{label}");
    }
}

/// Pengirim email tiruan: mencatat kiriman.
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
            Ok::<(), MailError>(())
        })
    }
}

/// Pekerja email admin Ruang Sehat dengan direktori sungguhan (penerima diperiksa ulang saat kirim).
fn admin_worker(app: &PgPool, mail: Arc<FakeMail>) -> AdminNotificationJobs {
    AdminNotificationJobs::new(
        app.clone(),
        Arc::new(AdminIdentityRecipientDirectory::new(app.clone())),
        mail,
        Branding {
            app_link: AppLink::new("https://backoffice.example.test").unwrap(),
            support: SupportContact::new("bantuan@example.test").unwrap(),
        },
        Arc::new(SystemClock),
        admin_worker_config().unwrap(),
    )
}

impl World {
    /// Acuan retensi DEK klaim `claim` (kategori, pencatat) bila sudah ditulis (TD-2893).
    async fn retention_anchor(&self, claim: Uuid) -> Option<(String, Option<Uuid>)> {
        sqlx::query_as(
            "SELECT a.retention_category, a.created_by FROM app.data_key_retention_anchor a \
               JOIN app.claim c ON c.data_key_id = a.data_key_id WHERE c.id = $1",
        )
        .bind(claim)
        .fetch_optional(&self.owner)
        .await
        .unwrap()
    }

    /// Akun penerima job email admin eskalasi klaim `claim` (TD-2894).
    async fn admin_email_jobs(&self, claim: Uuid) -> Vec<Uuid> {
        sqlx::query_scalar(
            "SELECT (payload ->> 'account_id')::uuid FROM app.job WHERE job_type = 'notification_admin_email' \
              AND payload ->> 'event' = 'admin_refund_claim_escalated' AND payload ->> 'subject_id' = $1",
        )
        .bind(claim.hyphenated().to_string())
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    async fn post(&self, auth: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[auth], body).await
    }

    /// Slot foto bukti untuk pemilik `token` lalu berkas `bytes` diunggah; mengembalikan ID slot.
    async fn upload_evidence(&self, token: &str, declared: &str, bytes: &[u8]) -> String {
        let r = self
            .post(
                &format!("Authorization: Bearer {token}"),
                EVIDENCE_SLOTS,
                &json!({"content_type": declared, "size_bytes": bytes.len()}),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["method"], "post");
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
        let provider = files::upload(&instruction, bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn add_evidence(&self, token: &str, claim: Uuid, slots: &[&str]) -> Resp {
        self.post(
            &format!("Authorization: Bearer {token}"),
            &format!("{CLAIMS}/{claim}/evidence"),
            &json!({ "evidence_upload_slot_ids": slots }),
        )
        .await
    }

    /// Berkas foto bukti klaim `claim`: (bucket, kategori, jenis wadah, ID wadah, pemilik).
    async fn evidence_files(&self, claim: Uuid) -> Vec<(String, String, String, Uuid, Uuid)> {
        sqlx::query_as(
            "SELECT f.bucket, f.category, f.container_type, f.container_id, f.owner_account_id \
               FROM app.claim_evidence e JOIN app.stored_file f ON f.id = e.file_id \
              WHERE e.claim_id = $1 ORDER BY e.created_at, e.id",
        )
        .bind(claim)
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    async fn evidence_file_id(&self, evidence: &str) -> Uuid {
        sqlx::query_scalar("SELECT file_id FROM app.claim_evidence WHERE id = $1")
            .bind(evidence.parse::<Uuid>().unwrap())
            .fetch_one(&self.owner)
            .await
            .unwrap()
    }
}

fn evidence_ids(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-807 AC1 ("alasan dan bukti"), DD A14.9, ADR-018 butir 2-4 (slot, validasi isi, wadah retensi `claim`),
// US-807 "Audit: E-05 (membuka bukti)", E-08; TD-2892
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_attaches_evidence_and_staff_open_it_with_e05() {
    let _serial = SERIAL.lock().await;
    let w = world_files().await;
    let o = w.order(now() - Duration::hours(1), Fate::Confirmed).await;

    // Pengajuan dengan satu foto bukti.
    let s1 = w
        .upload_evidence(&o.token, "image/jpeg", &files::jpeg_with_exif(8, 8))
        .await;
    common::assert_sukses("POST", "/patient/v1/refund-claim-evidence-upload-slots");
    let r = w
        .submit_body(
            &o.token,
            &json!({"patient_order_id": o.id.hyphenated().to_string(), "claim_case": "rf_07",
                    "description": REASON, "evidence_upload_slot_ids": [s1]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let claim: Uuid = r.json()["data"]["id"].as_str().unwrap().parse().unwrap();
    let first = evidence_ids(&r.json()["data"]["evidence"]);
    assert_eq!(first.len(), 1, "{}", r.body);
    let submitted: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_submitted")
        .collect();
    assert!(
        submitted[0].to_string().contains("evidence_count"),
        "{}",
        submitted[0]
    );

    // Sesudah pengajuan: foto kedua (PNG) selama klaim Diajukan; E-08 jumlah bukti 1 -> 2.
    let s2 = w
        .upload_evidence(&o.token, "image/png", &files::png(8, 8))
        .await;
    let r = w.add_evidence(&o.token, claim, &[&s2]).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/patient/v1/refund-claims/{claim_id}/evidence");
    let all = evidence_ids(&r.json()["data"]["items"]);
    assert_eq!(all.len(), 2, "{}", r.body);
    assert_eq!(all[0], first[0]);
    let added: Vec<Value> = w
        .events_of(claim)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == "refund_claim_evidence_added")
        .collect();
    assert_eq!(added.len(), 1);
    audit_support::assert_event_complete(&added[0], "e_08");
    assert_eq!(
        added[0]["actor_account_id"],
        o.account.hyphenated().to_string()
    );
    let stored = w.evidence_files(claim).await;
    assert_eq!(stored.len(), 2);
    for (bucket, category, container, container_id, owner) in &stored {
        assert_eq!(
            (bucket.as_str(), category.as_str(), container.as_str()),
            ("claim_evidence", "claim_evidence_photo", "claim")
        );
        assert_eq!((*container_id, *owner), (claim, o.account));
    }

    // Detail pasien memuat bukti; pasien membuka fotonya sendiri tanpa E-05.
    let r = w.get(Some(&o.token), &format!("{CLAIMS}/{claim}")).await;
    assert_eq!(
        evidence_ids(&r.json()["data"]["evidence"]),
        all,
        "{}",
        r.body
    );
    let path = |side: &str, e: &str| format!("{side}/{claim}/evidence/{e}/download-url");
    let me = format!("Authorization: Bearer {}", o.token);
    let r = w.post(&me, &path(CLAIMS, &all[0]), &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/patient/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url",
    );
    assert!(
        r.json()["data"]["url"]
            .as_str()
            .unwrap()
            .starts_with("http")
    );
    let file0 = w.evidence_file_id(&all[0]).await;
    assert!(w.events_of(file0).await.is_empty(), "pemilik tanpa E-05");

    // Layanan Pelanggan: detail memuat bukti, URL unduh dicatat E-05 dengan subjek penerima layanan.
    let (cs, cs_id) = w.admin(&["customer_service"]).await;
    let r = w.admin_get(&cs, &format!("{ADMIN_CLAIMS}/{claim}")).await;
    assert_eq!(
        evidence_ids(&r.json()["data"]["evidence"]),
        all,
        "{}",
        r.body
    );
    let r = w.post(&cs, &path(ADMIN_CLAIMS, &all[1]), &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/refund-claims/{claim_id}/evidence/{evidence_id}/download-url",
    );
    let file1 = w.evidence_file_id(&all[1]).await;
    let opened = w.events_of(file1).await;
    assert_eq!(opened.len(), 1, "E-05 staf membuka bukti");
    audit_support::assert_event_complete(&opened[0], "e_05");
    assert_eq!(
        opened[0]["actor_account_id"],
        cs_id.hyphenated().to_string()
    );
    assert!(
        opened[0]
            .to_string()
            .contains(&o.recipient.hyphenated().to_string())
    );

    // Keuangan 403; bukti milik klaim lain lewat klaim ini 404.
    let (finance, _) = w.admin(&["finance"]).await;
    let r = w
        .post(&finance, &path(ADMIN_CLAIMS, &all[1]), &json!({}))
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let (o2, claim2) = w.submitted_claim().await;
    let r = w
        .post(
            &cs,
            &format!("{ADMIN_CLAIMS}/{claim2}/evidence/{}/download-url", all[1]),
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Pasien lain: klaim dan foto milik pasien ini 404 identik (E-05 gagal tercatat), foto klaim lain lewat klaimnya
    // sendiri 404; slot pasien lain tidak dapat dipakai.
    let other = format!("Authorization: Bearer {}", o2.token);
    let r = w.post(&other, &path(CLAIMS, &all[0]), &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w
        .post(
            &other,
            &format!("{CLAIMS}/{claim2}/evidence/{}/download-url", all[0]),
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let s3 = w
        .upload_evidence(&o.token, "image/jpeg", &files::jpeg(8, 8))
        .await;
    let r = w.add_evidence(&o2.token, claim, &[&s3]).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w.add_evidence(&o2.token, claim2, &[&s3]).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    // E-05 berhasil staf membuka detail (1) + dua penolakan pasien lain atas klaim ini.
    assert!(
        w.e05_of(claim, 3).await.len() >= 3,
        "E-05 gagal atas klaim akun lain"
    );

    // Slot dipakai ulang 404; isi bukan foto 415; lebih dari sisa kuota 5 foto 422; semuanya tanpa bukti baru.
    let r = w.add_evidence(&o.token, claim, &[&s1]).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let fake = w
        .upload_evidence(&o.token, "image/jpeg", b"bukan gambar sintetis")
        .await;
    let r = w.add_evidence(&o.token, claim, &[&fake]).await;
    assert_eq!(r.status, 415, "{}", r.body);
    let four: Vec<String> = (0..4).map(|_| new_id().to_string()).collect();
    let refs: Vec<&str> = four.iter().map(String::as_str).collect();
    let r = w.add_evidence(&o.token, claim, &refs).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.add_evidence(&o.token, claim, &[]).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(w.evidence_files(claim).await.len(), 2);

    // Sesudah keputusan: bukti tidak dapat ditambah (3204) dan slot tetap tidak terpakai.
    let r = w
        .decide(
            &cs,
            claim,
            &json!({"decision": "reject", "reason_code": "other", "note": NOTE}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let r = w.add_evidence(&o.token, claim, &[&s3]).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3204"), "{}", r.body);
    assert_eq!(w.evidence_files(claim).await.len(), 2);
}
