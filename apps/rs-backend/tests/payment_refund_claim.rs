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
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use crypto::{DataKeyring, Keyring, KeyringConfig, System};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime, UtcOffset};

const CLAIMS: &str = "/patient/v1/refund-claims";
const ELIGIBILITY: &str = "/patient/v1/refund-claim-eligibility";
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
}

async fn world() -> World {
    world_with(true).await
}

/// `keyring = false`: endpoint klaim tanpa keyring DEK terpasang (harus 503).
async fn world_with(keyring: bool) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let files = Arc::new(common::unused_file_storage());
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
         SELECT $1, c.patient_order_id, c.payment_receipt_id, c.payment_attempt_id, 'rf_07', 'platform_cause', $3 \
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
