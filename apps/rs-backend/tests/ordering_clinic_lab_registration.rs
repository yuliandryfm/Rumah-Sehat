//! Pesan pendaftaran klinik/lab (US-402; detail dan riwayat dasar US-403/US-406) lewat HTTP sungguhan (`build_router`
//! lengkap: penegak kebijakan, validator token realm `pasien`, resolver akun dan penjaga sesi di atas PostgreSQL efemeral,
//! role runtime `rs_api`). Port keluar ke rekanan diganti adaptor palsu (hanya di test): menahan slot dengan harga
//! tertentu, menjawab tidak tersedia, gagal, atau tidak pernah menjawab.
//!
//! Skenario: pemesanan berhasil (pesanan, status, appointment, salinan harga tanpa PPN, penahanan sampai PB-07, E-09),
//! identitas belum disetujui `3207` tanpa efek dan tanpa panggilan rekanan, penerima layanan akun lain `3001`, pilihan
//! layanan tidak tampil `3001`, rekanan belum terhubung KU-08 tanpa efek, rekanan habis waktu `4001`, slot diambil orang
//! lain `3208`, harga berubah (tampilan maupun jawaban rekanan) `3209`, kiriman ulang idempoten dan `3006`, pasien lain
//! tidak dapat membaca pesanan, dan riwayat terfilter. Tanpa variabel database, test GAGAL (tidak dilewati).
//!
//! Gerbang persetujuan (US-104 AC5, US-1601 AC2, US-1603 AC6; TD-736, TD-708): akun "Persetujuan ditarik" `3221` dan
//! "Pemrosesan dibatasi" `3222`, versi teks berlaku belum disetujui `3220` (juga versi baru setelah tanggal
//! berlakunya), semuanya tanpa efek dan tanpa panggilan rekanan; perubahan yang terjadi selama pemeriksaan rekanan
//! tertangkap pemeriksaan ulang di transaksi. Pesanan terdampak penarikan (US-1601 AC3) lewat
//! `GET /patient/v1/consents/withdrawal-impact`. Anggota keluarga dengan pesanan terjadwal terbayar yang belum selesai
//! tidak dapat dihapus (`DELETE /patient/v1/family-members/{care_recipient_id}`, US-109 AC2, `3219`).
//!
//! Pasien uji menyetujui versi teks `patient_data_processing` yang berlaku menurut jam sistem (versi seed). Versi uji
//! gerbang versi baru berlaku 2201 (jam aplikasi tetap), rentang yang tidak dipakai test berkas lain (2090-2099,
//! 2301-2999), dan tidak menjadi versi berlaku bagi test yang memakai jam sistem.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use foundation::{Clock, CorrelationId, FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::integration_gateway::api::{
    AvailabilityOutcome, AvailabilityRequest, CheckItem, Delivery, DeliveryReceipt, ItemQuote,
    OutboundError, OutboundFuture, PartnerHold, PartnerOutboundPort,
};
use rs_backend::modules::ordering::api::RegistrationOutbound;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use time::macros::datetime;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PATH: &str = "/patient/v1/clinic-lab-registrations";
const IMPACT: &str = "/patient/v1/consents/withdrawal-impact";
const PARTNER_PRICE: i64 = 100_000;
/// Margin rekanan 10% (sintetis) → harga bayar 110.000.
const MARGIN_BP: i32 = 1_000;
const PRICE: i64 = 110_000;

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

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Perilaku adaptor palsu.
#[derive(Clone, Copy)]
enum Mode {
    /// Menahan dengan harga rekanan per unit ini.
    Hold(i64),
    /// Tidak tersedia (KU-09).
    Unavailable,
    /// Gagal dengan galat ini.
    Fail(OutboundError),
    /// Tidak pernah menjawab (batas waktu pemanggil).
    Hang,
}

/// Perubahan persetujuan yang dijalankan adaptor palsu selama pemeriksaan sinkron (sesudah pemeriksaan awal, sebelum
/// transaksi pemesanan), untuk menguji pemeriksaan ulang di transaksi.
#[derive(Clone, Copy)]
enum Interfere {
    /// Status pemrosesan pasien diubah ke nilai ini.
    Status(Uuid, &'static str),
    /// Bukti `withdrawn` untuk setiap butir wajib versi seed milik pasien (status pemrosesan tetap `normal`).
    WithdrawRequired(Uuid),
}

struct FakeOutbound {
    mode: Mutex<Mode>,
    calls: Mutex<Vec<(Uuid, AvailabilityRequest)>>,
    interfere: Mutex<Option<Interfere>>,
    app: PgPool,
}

impl FakeOutbound {
    fn set(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
    }

    fn interfere(&self, i: Option<Interfere>) {
        *self.interfere.lock().unwrap() = i;
    }

    fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }
}

impl PartnerOutboundPort for FakeOutbound {
    fn check_availability<'a>(
        &'a self,
        partner_id: Uuid,
        request: &'a AvailabilityRequest,
        _correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome> {
        let mode = *self.mode.lock().unwrap();
        self.calls
            .lock()
            .unwrap()
            .push((partner_id, request.clone()));
        let interfere = *self.interfere.lock().unwrap();
        let app = self.app.clone();
        Box::pin(async move {
            match interfere {
                Some(Interfere::Status(patient, status)) => {
                    set_processing_status(&app, patient, status).await;
                }
                Some(Interfere::WithdrawRequired(patient)) => {
                    record_seed_consent(&app, patient, "withdrawn").await;
                }
                None => {}
            }
            match mode {
                Mode::Hold(price) => Ok(AvailabilityOutcome::Held {
                    hold: PartnerHold::restore(
                        partner_id,
                        &format!("hold-{}", random_hex(4)),
                        request.hold_until,
                    )
                    .unwrap(),
                    quotes: vec![ItemQuote {
                        available: true,
                        unit_price_idr: Some(price),
                    }],
                }),
                Mode::Unavailable => Ok(AvailabilityOutcome::Unavailable {
                    quotes: vec![ItemQuote {
                        available: false,
                        unit_price_idr: None,
                    }],
                }),
                Mode::Fail(e) => Err(e),
                Mode::Hang => std::future::pending().await,
            }
        })
    }

    fn send_order<'a>(&'a self, _delivery: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        Box::pin(async { Err(OutboundError::NotConfigured) })
    }

    fn send_cancellation<'a>(
        &'a self,
        _delivery: &'a Delivery,
    ) -> OutboundFuture<'a, DeliveryReceipt> {
        Box::pin(async { Err(OutboundError::NotConfigured) })
    }
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
    fake: Arc<FakeOutbound>,
}

struct Patient {
    account_id: Uuid,
    patient_id: Uuid,
    token: String,
    owner: Uuid,
}

/// Status pemrosesan pasien langsung di tabel (jalur tulis sungguhan diuji di `privacy_consent_withdrawal`).
async fn set_processing_status(app: &PgPool, patient: Uuid, status: &str) {
    sqlx::query(
        "UPDATE app.patient SET processing_status = $2, processing_status_changed_at = now() WHERE id = $1",
    )
    .bind(patient)
    .bind(status)
    .execute(app)
    .await
    .unwrap();
}

/// Butir wajib versi `patient_data_processing` yang berlaku pada `at` (urutan sama dengan `privacy` repo).
async fn required_items_at(app: &PgPool, at: OffsetDateTime) -> Vec<(Uuid, Uuid)> {
    sqlx::query_as(
        "SELECT i.consent_text_version_id, i.id FROM app.consent_item i \
          WHERE i.deleted_at IS NULL AND i.is_required AND i.consent_text_version_id = \
                (SELECT v.id FROM app.consent_text_version v \
                  WHERE v.consent_type = 'patient_data_processing' AND v.deleted_at IS NULL \
                    AND v.published_at IS NOT NULL AND v.effective_from <= $1 \
                  ORDER BY v.effective_from DESC, v.id DESC LIMIT 1)",
    )
    .bind(at)
    .fetch_all(app)
    .await
    .unwrap()
}

/// Bukti tingkat pasien (role `rs_app`: INSERT saja, ADR-004).
async fn record_consent(app: &PgPool, patient: Uuid, version: Uuid, item: Uuid, action: &str) {
    sqlx::query(
        "INSERT INTO app.consent_record \
           (id, patient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, 'patient_app', $6)",
    )
    .bind(new_id())
    .bind(patient)
    .bind(version)
    .bind(item)
    .bind(action)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
}

/// Bukti `action` untuk setiap butir wajib versi yang berlaku menurut jam sistem (versi seed).
async fn record_seed_consent(app: &PgPool, patient: Uuid, action: &str) {
    let items = required_items_at(app, SystemClock.now()).await;
    assert!(!items.is_empty(), "versi teks berlaku tanpa butir wajib");
    for (version, item) in items {
        record_consent(app, patient, version, item, action).await;
    }
}

struct Offer {
    partner_id: Uuid,
    offer_id: Uuid,
    slot: String,
}

async fn world(with_port: bool) -> World {
    world_with(with_port, Arc::new(SystemClock)).await
}

/// Aplikasi dengan jam aplikasi `clock`; token tetap divalidasi dengan jam sistem.
async fn world_with(with_port: bool, clock: Arc<dyn Clock>) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let fake = Arc::new(FakeOutbound {
        mode: Mutex::new(Mode::Hold(PARTNER_PRICE)),
        calls: Mutex::new(Vec::new()),
        interfere: Mutex::new(None),
        app: app.clone(),
    });
    let mut state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock,
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    if with_port {
        state = state.with_registration_outbound(RegistrationOutbound {
            port: Arc::clone(&fake) as Arc<dyn PartnerOutboundPort>,
            timeout: Duration::from_millis(300),
        });
    }
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
        fake,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl World {
    /// Pasien dengan pemilik akun berstatus identitas `identity` (`None` = belum pernah mengajukan) yang sudah
    /// menyetujui versi teks persetujuan yang berlaku (US-104 AC5).
    async fn patient(&self, identity: Option<&str>) -> Patient {
        let p = self.patient_without_consent(identity).await;
        record_seed_consent(&self.app, p.patient_id, "granted").await;
        p
    }

    /// Pasien tanpa bukti persetujuan apa pun.
    async fn patient_without_consent(&self, identity: Option<&str>) -> Patient {
        let (account_id, patient, owner) = (new_id(), new_id(), new_id());
        let sub = format!("pasien-pesan-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
        )
        .bind(account_id)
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
        .bind(account_id)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
             VALUES ($1, $2, true, 'Pasien Pesan Sintetis', DATE '1990-01-01', 'female')",
        )
        .bind(owner)
        .bind(patient)
        .execute(&self.app)
        .await
        .unwrap();
        if let Some(status) = identity {
            self.identity(account_id, owner, status).await;
        }
        Patient {
            account_id,
            patient_id: patient,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            owner,
        }
    }

    /// Pengajuan identitas sintetis berstatus `status` sebagai permintaan efektif penerima layanan (jalur tulis yang
    /// sama dengan Verifikator; pengajuan dan keputusan sungguhan diuji di `profile_identity_*`).
    async fn identity(&self, account_id: Uuid, recipient: Uuid, status: &str) {
        let (key, doc, request, file) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'identity_document', $2, '\\x01', 'uji')",
        )
        .bind(key)
        .bind(doc)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
        )
        .bind(file)
        .bind(format!("uji/{}", random_hex(12)))
        .execute(&self.app)
        .await
        .unwrap();
        let mut bidx = [0u8; 32];
        crypto::fill_random(&mut bidx).unwrap();
        let mut nik_enc = vec![1u8];
        nik_enc.extend(std::iter::repeat_n(7u8, 40));
        sqlx::query(
            "INSERT INTO app.identity_document (id, care_recipient_id, document_type, nik_enc, nik_bidx, \
                                                nik_bidx_key_version, nik_last4, data_key_id, file_id) \
             VALUES ($1, $2, 'ktp', $3, $4, 1, '1234', $5, $6)",
        )
        .bind(doc)
        .bind(recipient)
        .bind(nik_enc)
        .bind(bidx.to_vec())
        .bind(key)
        .bind(file)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.identity_verification_request (id, care_recipient_id, identity_document_id, trigger_type) \
             VALUES ($1, $2, $3, 'document_submitted')",
        )
        .bind(request)
        .bind(recipient)
        .bind(doc)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.identity_verification_request_status_event \
               (id, identity_verification_request_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'pending', 'patient', $3, $4)",
        )
        .bind(new_id())
        .bind(request)
        .bind(account_id)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let mut version = 1;
        if status != "pending" {
            let reason = (status == "rejected").then_some("photo_unreadable");
            sqlx::query(
                "INSERT INTO app.identity_verification_request_status_event \
                   (id, identity_verification_request_id, version, from_status, to_status, reason_code, actor_type, \
                    correlation_id) \
                 VALUES ($1, $2, 2, 'pending', $3, $4, 'rs_admin', $5)",
            )
            .bind(new_id())
            .bind(request)
            .bind(status)
            .bind(reason)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
            version = 2;
        }
        sqlx::query(
            "INSERT INTO app.identity_verification_request_state (identity_verification_request_id, status, version) \
             VALUES ($1, $2, $3)",
        )
        .bind(request)
        .bind(status)
        .bind(version)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.care_recipient SET latest_verification_request_id = $1 WHERE id = $2",
        )
        .bind(request)
        .bind(recipient)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Klinik aktif terintegrasi dengan satu pilihan layanan berharga 1 orang, margin rekanan 10%, dan satu slot besok.
    async fn offer(&self, lifecycle: &str) -> Offer {
        self.offer_at(lifecycle, None).await
    }

    /// Seperti [`World::offer`], dengan slot mulai `start` (`None` = besok menurut jam database).
    async fn offer_at(&self, lifecycle: &str, start: Option<OffsetDateTime>) -> Offer {
        self.offer_with(lifecycle, start, Some("exempt"), (1, 1))
            .await
    }

    /// Seperti [`World::offer_at`], dengan perlakuan PPN jenis layanan `tax` (`None` = belum ditandai Keuangan) dan
    /// rentang peserta harga rekanan `range` (rentang tanpa 1 orang = harga bayar tidak tersedia, KEPUTUSAN-1766).
    async fn offer_with(
        &self,
        lifecycle: &str,
        start: Option<OffsetDateTime>,
        tax: Option<&str>,
        range: (i32, i32),
    ) -> Offer {
        let (partner_id, service, offer_id) = (new_id(), new_id(), new_id());
        let name = format!("Klinik Pesan {}", random_hex(4));
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', $3, 'active', now())",
        )
        .bind(partner_id)
        .bind(&name)
        .bind(lifecycle)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name, tax_treatment) \
             VALUES ($1, $2, 'Konsultasi dokter umum', $3)",
        )
        .bind(service)
        .bind(format!("pesan_{}", random_hex(6)))
        .bind(tax)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
             VALUES ($1, $2, $3, true)",
        )
        .bind(offer_id)
        .bind(partner_id)
        .bind(service)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                    max_participants, effective_from) \
             VALUES ($1, $2, $3, $4, $5, now())",
        )
        .bind(new_id())
        .bind(offer_id)
        .bind(PARTNER_PRICE)
        .bind(range.0)
        .bind(range.1)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
             VALUES ($1, $2, 'percent', $3, now())",
        )
        .bind(new_id())
        .bind(partner_id)
        .bind(MARGIN_BP)
        .execute(&self.app)
        .await
        .unwrap();
        let slot = self
            .slot(
                partner_id,
                &offer_id.hyphenated().to_string(),
                start,
                Some(2),
            )
            .await;
        Offer {
            partner_id,
            offer_id,
            slot,
        }
    }

    /// Slot rekanan `partner_id` untuk `service_external_id` (KEPUTUSAN-2061: ID pilihan layanan Ruang Sehat) mulai
    /// `start` (`None` = besok menurut jam database) dengan sisa kuota salinan `available`. Mengembalikan ID slot di
    /// sistem rekanan.
    async fn slot(
        &self,
        partner_id: Uuid,
        service_external_id: &str,
        start: Option<OffsetDateTime>,
        available: Option<i32>,
    ) -> String {
        let slot = format!("slot-{}", random_hex(4));
        sqlx::query(
            "INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, \
                                           capacity, available_count, synced_at) \
             VALUES ($1, $2, $3, $4, COALESCE($5, now() + interval '1 day'), \
                     COALESCE($5, now() + interval '1 day') + interval '30 minutes', 'Asia/Jakarta', 4, $6, now())",
        )
        .bind(new_id())
        .bind(partner_id)
        .bind(service_external_id)
        .bind(&slot)
        .bind(start)
        .bind(available)
        .execute(&self.app)
        .await
        .unwrap();
        slot
    }

    async fn book(&self, p: &Patient, key: &str, body: &Value) -> Resp {
        let r = common::request_json(
            self.addr,
            "POST",
            PATH,
            &[
                &format!("Authorization: Bearer {}", p.token),
                &format!("Idempotency-Key: {key}"),
            ],
            body,
        )
        .await;
        common::assert_envelope("POST", PATH, &r);
        r
    }

    async fn get(&self, p: &Patient, path: &str) -> Resp {
        let r = common::request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {}", p.token)],
        )
        .await;
        let spec = path.split('?').next().unwrap();
        let spec = if spec == PATH {
            PATH.to_string()
        } else {
            format!("{PATH}/{{order_id}}")
        };
        common::assert_envelope("GET", &spec, &r);
        r
    }

    /// Jumlah baris pemesanan milik akun pasien di semua tabel modul (bukti "tanpa efek").
    async fn writes(&self, account: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT (SELECT count(*) FROM app.patient_order o JOIN app.patient p ON p.id = o.patient_id \
                      WHERE p.account_id = $1) \
                  + (SELECT count(*) FROM app.order_status_event e JOIN app.patient_order o ON o.id = e.patient_order_id \
                      JOIN app.patient p ON p.id = o.patient_id WHERE p.account_id = $1) \
                  + (SELECT count(*) FROM app.inventory_hold h JOIN app.patient_order o ON o.id = h.patient_order_id \
                      JOIN app.patient p ON p.id = o.patient_id WHERE p.account_id = $1)",
        )
        .bind(account)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events(&self, order: &str) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(order)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn body(cr: Uuid, o: &Offer, price: i64) -> Value {
    json!({
        "care_recipient_id": cr.hyphenated().to_string(),
        "service_offer_id": o.offer_id.hyphenated().to_string(),
        "slot_id": o.slot,
        "quoted_price_idr": price,
    })
}

fn key() -> String {
    new_id().hyphenated().to_string()
}

// trace: US-402 AC1 (slot ditahan selama PB-07, ringkasan harga, AB-16), AB-15, KEPUTUSAN-1766, PB-07, E-09 (PRD US-402
// Audit), US-403 AC1 (kode check-in hanya setelah Terkonfirmasi), US-406 (riwayat), KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_books_a_clinic_slot_held_awaiting_payment_with_audit() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let o = w.offer("active").await;
    let before = foundation::Clock::now(&SystemClock);

    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "awaiting_payment");
    assert_eq!(d["kind"], "clinic_registration");
    assert_eq!(d["price_idr"], PRICE);
    assert_eq!(d["tax_pending"], true);
    assert_eq!(d["check_in_code"], Value::Null);
    assert_eq!(d["service_name"], "Konsultasi dokter umum");
    assert_eq!(
        d["partner"]["partner_id"],
        o.partner_id.hyphenated().to_string()
    );
    assert_eq!(d["time_zone"], "Asia/Jakarta");
    assert!(d["order_number"].as_str().unwrap().starts_with("RS-"));
    assert!(d.get("unit_partner_price_idr").is_none() && d.get("margin").is_none());
    // PB-07 = 30 menit (parameter bisnis berlaku): batas bayar = penahanan.
    let due = OffsetDateTime::parse(
        d["payment_due_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let held = due - before;
    assert!(
        held >= time::Duration::minutes(30) && held < time::Duration::minutes(31),
        "{held}"
    );

    // Satu pemeriksaan sinkron ke rekanan pemilik pilihan layanan, kunci = Idempotency-Key, slot dari salinan A7.4.
    {
        let calls = w.fake.calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        let (partner, req) = &calls[0];
        assert_eq!(*partner, o.partner_id);
        assert_eq!(req.hold_until, due);
        assert!(matches!(
            req.items.as_slice(),
            [CheckItem::Slot { service_external_id, slot_external_id }]
                if *service_external_id == o.offer_id.hyphenated().to_string()
                    && *slot_external_id == o.slot
        ));
    }

    // Isi tabel: status v1 oleh pasien, salinan harga lengkap tanpa PPN, penahanan rekanan.
    let order: Uuid = d["order_id"].as_str().unwrap().parse().unwrap();
    let (status, version, actor): (String, i32, String) = sqlx::query_as(
        "SELECT s.status, s.version, e.actor_type FROM app.order_state s \
           JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version \
          WHERE s.patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (status.as_str(), version, actor.as_str()),
        ("awaiting_payment", 1, "patient")
    );
    let (pp, margin, total, bp, tax): (i64, i64, i64, Option<i32>, bool) = sqlx::query_as(
        "SELECT unit_partner_price_idr, unit_margin_idr, unit_price_idr, margin_percent_bp, tax_pending \
           FROM app.order_price_quote WHERE patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (pp, margin, total, bp, tax),
        (PARTNER_PRICE, 10_000, PRICE, Some(MARGIN_BP), true)
    );
    let (hold_ref, hold_until): (String, OffsetDateTime) = sqlx::query_as(
        "SELECT partner_hold_ref, expires_at FROM app.inventory_hold WHERE patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(hold_ref.starts_with("hold-"));
    assert_eq!(hold_until, due);

    // E-09 lengkap: subjek penerima layanan, tenant rekanan, tanpa harga.
    let events = w.events(&order.hyphenated().to_string()).await;
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_event_complete(&events[0], "e_09");
    assert_eq!(events[0]["action_name"], "patient_order_created");
    assert_eq!(
        events[0]["tenant_id"],
        o.partner_id.hyphenated().to_string()
    );
    assert!(!events[0].to_string().contains(&PRICE.to_string()));

    // Detail dan riwayat milik pemanggil.
    let r = w.get(&p, &format!("{PATH}/{order}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["order_id"], d["order_id"]);
    let r = w
        .get(
            &p,
            &format!(
                "{PATH}?care_recipient_id={}&status=awaiting_payment",
                p.owner
            ),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["order_id"], d["order_id"]);
    let r = w.get(&p, &format!("{PATH}?status=confirmed")).await;
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 0);
    common::assert_sukses("POST", "/patient/v1/clinic-lab-registrations");
    common::assert_sukses("GET", "/patient/v1/clinic-lab-registrations");
    common::assert_sukses("GET", "/patient/v1/clinic-lab-registrations/{order_id}");
}

// trace: US-107 AC1 (TD-720 kode 3207), US-402 AC1 "Given penerima layanan terverifikasi"; tanpa efek dan tanpa
// pemeriksaan ke rekanan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unverified_recipient_is_refused_3207_without_any_write_or_partner_call() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    for identity in [None, Some("pending"), Some("rejected")] {
        let p = w.patient(identity).await;
        let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3207"),
            "{identity:?}: {}",
            r.body
        );
        assert_eq!(w.writes(p.account_id).await, 0);
    }
    assert_eq!(w.fake.calls(), 0);
}

// trace: KU-03 (penerima layanan akun lain = 404 identik), US-401/US-601 syarat tampil (pilihan layanan tidak tampil
// = 404), coding-standards §7.3 skenario negatif
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_recipient_and_hidden_offer_are_not_found() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let other = w.patient(Some("approved")).await;
    let o = w.offer("active").await;

    let foreign = w.book(&p, &key(), &body(other.owner, &o, PRICE)).await;
    let missing = w.book(&p, &key(), &body(new_id(), &o, PRICE)).await;
    assert_eq!(
        (foreign.status, rc(&foreign).as_str()),
        (404, "3001"),
        "{}",
        foreign.body
    );
    assert_eq!(
        foreign.json()["metadata"]["message"],
        missing.json()["metadata"]["message"]
    );

    let hidden = w.offer("inactive").await;
    let r = w.book(&p, &key(), &body(p.owner, &hidden, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 0);
}

// trace: KU-08 (rekanan belum terhubung / habis waktu 5 detik / jawaban salah → tanpa pesanan), ADR-014 butir 2 dan 5
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partner_not_configured_timeout_or_failure_writes_nothing() {
    let _g = SERIAL.lock().await;
    // Tanpa port terpasang (proses `serve` saat ini) = rekanan belum terhubung.
    let bare = world(false).await;
    let p = bare.patient(Some("approved")).await;
    let o = bare.offer("active").await;
    let r = bare.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert_eq!(bare.writes(p.account_id).await, 0);

    let w = world(true).await;
    // Token ditandatangani kunci realm uji per proses aplikasi: pasien baru untuk aplikasi kedua.
    let p = w.patient(Some("approved")).await;
    w.fake.set(Mode::Fail(OutboundError::NotConfigured));
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    w.fake.set(Mode::Hang);
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (504, "4001"), "{}", r.body);
    w.fake
        .set(Mode::Fail(OutboundError::Rejected { status: 500 }));
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (502, "4002"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 3);
}

// trace: KU-09 (slot diambil orang lain → 3208), AB-15 (harga berubah → 3209, tanpa pesanan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slot_taken_and_price_changes_are_conflicts_without_writes() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let o = w.offer("active").await;

    w.fake.set(Mode::Unavailable);
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);

    // Harga di layar sudah usang: ditolak sebelum menghubungi rekanan.
    w.fake.set(Mode::Hold(PARTNER_PRICE));
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE - 1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3209"), "{}", r.body);
    assert_eq!(w.fake.calls(), 1);

    // Rekanan menjawab harga baru: harga bayar berbeda dari yang ditampilkan.
    w.fake.set(Mode::Hold(PARTNER_PRICE + 5_000));
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3209"), "{}", r.body);

    // Slot yang tidak ada di salinan jadwal rekanan.
    let mut gone = body(p.owner, &o, PRICE);
    gone["slot_id"] = json!("slot-tidak-ada");
    w.fake.set(Mode::Hold(PARTNER_PRICE));
    let r = w.book(&p, &key(), &gone).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 2);
}

// trace: KEPUTUSAN-2061 (slot hanya milik pilihan layanan yang dipesan; slot layanan lain di rekanan yang sama atau
// rekanan lain = 3208), KU-09 (slot lewat atau kuota salinan 0 = 3208), TD-980(b); tanpa efek dan tanpa pemeriksaan ke
// rekanan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slots_of_another_service_or_partner_past_or_full_are_3208_before_any_partner_call() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let o = w.offer("active").await;
    let other = w.offer("active").await;
    let other_service = w
        .slot(
            o.partner_id,
            &other.offer_id.hyphenated().to_string(),
            None,
            Some(2),
        )
        .await;
    let legacy = w.slot(o.partner_id, "svc-umum", None, Some(2)).await;
    let past = w
        .slot(
            o.partner_id,
            &o.offer_id.hyphenated().to_string(),
            Some(SystemClock.now() - time::Duration::hours(1)),
            Some(2),
        )
        .await;
    let full = w
        .slot(
            o.partner_id,
            &o.offer_id.hyphenated().to_string(),
            None,
            Some(0),
        )
        .await;
    for (what, slot) in [
        ("slot rekanan lain", other.slot.as_str()),
        ("slot layanan lain di rekanan sama", other_service.as_str()),
        ("slot ID layanan rekanan lama", legacy.as_str()),
        ("slot lewat", past.as_str()),
        ("kuota salinan habis", full.as_str()),
    ] {
        let mut b = body(p.owner, &o, PRICE);
        b["slot_id"] = json!(slot);
        let r = w.book(&p, &key(), &b).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3208"),
            "{what}: {}",
            r.body
        );
    }
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 0);
}

// trace: KEPUTUSAN-2062, KEPUTUSAN-2063 (layanan belum ditandai PPN, "Kena PPN", atau tanpa harga bayar satu orang =
// 3213 sebelum slot ditahan; sebelumnya tanpa harga = 9003), KEPUTUSAN-669, KEPUTUSAN-1140; tanpa efek dan tanpa
// pemeriksaan ke rekanan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn services_that_cannot_be_booked_are_refused_3213_before_holding_a_slot() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    for (what, tax, range) in [
        ("belum ditandai Keuangan", None, (1, 1)),
        ("kena PPN", Some("taxable"), (1, 1)),
        ("tanpa harga satu orang", Some("exempt"), (2, 10)),
    ] {
        let o = w.offer_with("active", None, tax, range).await;
        let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3213"),
            "{what}: {}",
            r.body
        );
    }
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 0);
}

// trace: KU-05 (kiriman ulang dengan kunci sama → pesanan yang sama tanpa efek; isi berbeda → 3006), header wajib
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn resubmission_is_idempotent_and_key_reuse_with_other_content_is_3006() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let o = w.offer("active").await;
    let k = key();

    let first = w.book(&p, &k, &body(p.owner, &o, PRICE)).await;
    assert_eq!(first.status, 201, "{}", first.body);
    let again = w.book(&p, &k, &body(p.owner, &o, PRICE)).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(
        again.json()["data"]["order_id"],
        first.json()["data"]["order_id"]
    );
    assert_eq!(w.fake.calls(), 1);
    let order = first.json()["data"]["order_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(w.events(&order).await.len(), 1);

    let mut other = body(p.owner, &o, PRICE);
    other["slot_id"] = json!("slot-lain");
    let r = w.book(&p, &k, &other).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3006"), "{}", r.body);

    // Tanpa header atau bukan UUID: 1003.
    let r = common::request_json(
        w.addr,
        "POST",
        PATH,
        &[&format!("Authorization: Bearer {}", p.token)],
        &body(p.owner, &o, PRICE),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"), "{}", r.body);
    let r = w.book(&p, "bukan-uuid", &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 3);
}

// trace: KU-03 (pesanan pasien lain = 404 identik dengan tidak ada), US-406 (riwayat hanya milik pemanggil)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_patient_cannot_read_the_order() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let p = w.patient(Some("approved")).await;
    let other = w.patient(Some("approved")).await;
    let o = w.offer("active").await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let order = r.json()["data"]["order_id"].as_str().unwrap().to_string();

    let theirs = w.get(&other, &format!("{PATH}/{order}")).await;
    let none = w.get(&other, &format!("{PATH}/{}", new_id())).await;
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
    let r = w.get(&other, PATH).await;
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 0);
    let r = w
        .get(&other, &format!("{PATH}?care_recipient_id={}", p.owner))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
}

impl World {
    async fn impact(&self, bearer: Option<&str>) -> Resp {
        let auth = bearer.map(|t| format!("Authorization: Bearer {t}"));
        let headers: Vec<&str> = auth.iter().map(String::as_str).collect();
        let r = common::request(self.addr, "GET", IMPACT, &headers).await;
        common::assert_envelope("GET", IMPACT, &r);
        r
    }

    /// Pesanan `order` menjadi "Terkonfirmasi" lewat jalur tulis status (versi 2, pelaku sistem; pembayaran belum ada).
    async fn confirm(&self, order: Uuid) {
        let kind: String =
            sqlx::query_scalar("SELECT order_kind FROM app.patient_order WHERE id = $1")
                .bind(order)
                .fetch_one(&self.app)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, $3, 2, 'awaiting_payment', 'confirmed', 'system', $4)",
        )
        .bind(new_id())
        .bind(order)
        .bind(kind)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        // Sejak US-802 slice 2 Terkonfirmasi dari Menunggu pembayaran wajib punya tangkapan dana.
        common::patient_order_capture_fixture(order).await;
        sqlx::query(
            "UPDATE app.order_state SET status = 'confirmed', version = 2, updated_at = now() \
              WHERE patient_order_id = $1 AND version = 1",
        )
        .bind(order)
        .execute(&self.app)
        .await
        .unwrap();
    }
}

// trace: US-1601 AC2 ("pemesanan baru ditolak" saat Persetujuan ditarik → 3221), US-1603 AC6 (Pemrosesan dibatasi,
// efek sama → 3222), TD-708; TC-US-1601-3; tanpa efek dan tanpa pemeriksaan ke rekanan; persetujuan kembali memulihkan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_or_restricted_account_cannot_book_and_nothing_is_written() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    for (status, code) in [("consent_withdrawn", "3221"), ("restricted", "3222")] {
        let p = w.patient(Some("approved")).await;
        set_processing_status(&w.app, p.patient_id, status).await;
        let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, code),
            "{status}: {}",
            r.body
        );
        assert_eq!(w.writes(p.account_id).await, 0, "{status}");
        // Gerbang akun diperiksa sebelum data penerima layanan dibaca.
        let r = w.book(&p, &key(), &body(new_id(), &o, PRICE)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, code),
            "{status}: {}",
            r.body
        );
    }
    assert_eq!(w.fake.calls(), 0);

    // Kembali normal (persetujuan diberikan kembali): pemesanan berjalan.
    let p = w.patient(Some("approved")).await;
    set_processing_status(&w.app, p.patient_id, "consent_withdrawn").await;
    set_processing_status(&w.app, p.patient_id, "normal").await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(w.fake.calls(), 1);
    common::assert_gagal("POST", "/patient/v1/clinic-lab-registrations");
}

// trace: US-104 AC5 (tidak menyetujui → layanan tidak dapat dipesan), TD-736 (3220); butir wajib belum pernah
// disetujui atau sudah ditarik = belum disetujui; tanpa efek dan tanpa pemeriksaan ke rekanan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_without_current_consent_is_refused_3220_without_writes() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;

    let never = w.patient_without_consent(Some("approved")).await;
    let r = w.book(&never, &key(), &body(never.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.writes(never.account_id).await, 0);

    // Butir wajib ditarik (bukti terakhir `withdrawn`) meski status pemrosesan masih normal.
    let withdrawn = w.patient(Some("approved")).await;
    record_seed_consent(&w.app, withdrawn.patient_id, "withdrawn").await;
    let r = w
        .book(&withdrawn, &key(), &body(withdrawn.owner, &o, PRICE))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.writes(withdrawn.account_id).await, 0);

    // Bukti untuk penerima layanan (bukan tingkat pasien) tidak dihitung sebagai persetujuan pasien.
    let recipient_only = w.patient_without_consent(Some("approved")).await;
    for (version, item) in required_items_at(&w.app, SystemClock.now()).await {
        sqlx::query(
            "INSERT INTO app.consent_record \
               (id, patient_id, care_recipient_id, consent_text_version_id, consent_item_id, action, channel, \
                correlation_id) \
             VALUES ($1, $2, $3, $4, $5, 'granted', 'patient_app', $6)",
        )
        .bind(new_id())
        .bind(recipient_only.patient_id)
        .bind(recipient_only.owner)
        .bind(version)
        .bind(item)
        .bind(new_id())
        .execute(&w.app)
        .await
        .unwrap();
    }
    let r = w
        .book(
            &recipient_only,
            &key(),
            &body(recipient_only.owner, &o, PRICE),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.writes(recipient_only.account_id).await, 0);
    assert_eq!(w.fake.calls(), 0);

    // Disetujui kembali: pemesanan berjalan.
    record_seed_consent(&w.app, withdrawn.patient_id, "granted").await;
    let r = w
        .book(&withdrawn, &key(), &body(withdrawn.owner, &o, PRICE))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
}

// trace: US-104 AC4 ("Setelah tanggal berlaku, pasien diminta menyetujui versi baru sebelum dapat memesan"), AC5,
// TC-US-104-9; versi berlaku menurut jam aplikasi (KEPUTUSAN-131); butir opsional tidak menentukan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_consent_version_must_be_accepted_before_booking_after_its_effective_date() {
    let _g = SERIAL.lock().await;
    let effective = datetime!(2201-01-01 00:00:00 UTC);
    let clock = Arc::new(FixedClock::new(datetime!(2201-06-01 00:00:00 UTC)));
    let w = world_with(true, clock).await;
    let version = new_id();
    let sections: Vec<_> = rs_backend::modules::privacy::api::REQUIRED_SECTIONS
        .iter()
        .map(|c| json!({"code": c, "title": format!("Judul {c}"), "body": "Isi sintetis"}))
        .collect();
    let content = json!({
        "format": "rs-consent-text/1",
        "sections": sections,
        "contact": {"title": "Kontak", "body": "Kontak sintetis"},
    });
    sqlx::query(
        "INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from) \
         VALUES ($1, 'patient_data_processing', $2, $3, $4)",
    )
    .bind(version)
    .bind(format!("uji-pesan-{}", version.simple()))
    .bind(content.to_string())
    .bind(effective)
    .execute(&w.app)
    .await
    .unwrap();
    let (required, optional) = (new_id(), new_id());
    for (item, code, req, order) in [
        (required, "data_processing", true, 1_i16),
        (optional, "marketing", false, 2_i16),
    ] {
        sqlx::query(
            "INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, \
                                           sort_order) \
             VALUES ($1, $2, $3, 'Butir sintetis', $4, $4, $5)",
        )
        .bind(item)
        .bind(version)
        .bind(code)
        .bind(req)
        .bind(order)
        .execute(&w.app)
        .await
        .unwrap();
    }
    sqlx::query(
        "UPDATE app.consent_text_version SET published_at = $2, updated_at = $2 WHERE id = $1",
    )
    .bind(version)
    .bind(effective - time::Duration::days(30))
    .execute(&w.app)
    .await
    .unwrap();

    let o = w
        .offer_at("active", Some(datetime!(2201-06-02 02:00:00 UTC)))
        .await;
    // Pasien hanya menyetujui versi lama (seed): ditolak sebelum menghubungi rekanan.
    let p = w.patient(Some("approved")).await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 0);

    // Butir opsional saja tidak cukup.
    record_consent(&w.app, p.patient_id, version, optional, "granted").await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.fake.calls(), 0);

    // Butir wajib versi baru disetujui: gerbang lolos dan pemesanan berjalan.
    record_consent(&w.app, p.patient_id, version, required, "granted").await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(w.fake.calls(), 1);
    // TD-2520: waktu event "Menunggu pembayaran" = jam aplikasi (2201), bukan jam DB.
    let order: Uuid = r.json()["data"]["order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let at: time::OffsetDateTime = sqlx::query_scalar(
        "SELECT created_at FROM app.order_status_event WHERE patient_order_id = $1 AND version = 1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(at, datetime!(2201-06-01 00:00:00 UTC));
}

// trace: TD-736/TD-708 pemeriksaan ulang di transaksi pemesanan (pola US-107 `service_eligibility_in_tx`): penarikan
// yang terjadi selama pemeriksaan sinkron ke rekanan tetap menghentikan pemesanan tanpa menulis apa pun
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consent_change_during_partner_check_is_caught_inside_the_transaction() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;

    let p = w.patient(Some("approved")).await;
    w.fake
        .interfere(Some(Interfere::Status(p.patient_id, "consent_withdrawn")));
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3221"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, 0);
    assert_eq!(w.fake.calls(), 1);

    let q = w.patient(Some("approved")).await;
    w.fake
        .interfere(Some(Interfere::WithdrawRequired(q.patient_id)));
    let r = w.book(&q, &key(), &body(q.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.writes(q.account_id).await, 0);
    assert_eq!(w.fake.calls(), 2);
    w.fake.interfere(None);
}

// trace: US-1601 AC3 (sebelum konfirmasi penarikan: pesanan terjadwal terbayar akan dibatalkan dengan aturan
// pembatalan pasien), TC-US-1601-4, TD-709; hanya milik pemanggil (KU-03); hanya baca
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawal_impact_lists_only_the_callers_confirmed_registrations() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    let p = w.patient(Some("approved")).await;
    let other = w.patient(Some("approved")).await;

    // Belum ada pesanan: daftar kosong.
    let r = w.impact(Some(&p.token)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["affected_orders"], json!([]));

    let mut orders = Vec::new();
    for who in [&p, &p, &other] {
        let r = w.book(who, &key(), &body(who.owner, &o, PRICE)).await;
        assert_eq!(r.status, 201, "{}", r.body);
        orders.push(r.json()["data"].clone());
    }
    let id = |d: &Value| -> Uuid { d["order_id"].as_str().unwrap().parse().unwrap() };
    // Satu pesanan pemanggil terkonfirmasi (terbayar), satu masih menunggu pembayaran; pesanan pasien lain
    // terkonfirmasi.
    w.confirm(id(&orders[0])).await;
    w.confirm(id(&orders[2])).await;

    let r = w.impact(Some(&p.token)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["affected_orders"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(items.len(), 1, "{items:?}");
    let it = &items[0];
    assert_eq!(it["order_id"], orders[0]["order_id"]);
    assert_eq!(it["order_number"], orders[0]["order_number"]);
    assert_eq!(it["kind"], "clinic_registration");
    assert_eq!(it["care_recipient_id"], p.owner.hyphenated().to_string());
    assert_eq!(it["service_name"], "Konsultasi dokter umum");
    assert_eq!(it["scheduled_start_at"], orders[0]["scheduled_start_at"]);
    assert_eq!(it["time_zone"], "Asia/Jakarta");
    assert_eq!(it["effect"], "cancelled_with_patient_cancellation_rules");
    // Hanya baca: status pesanan tidak berubah.
    let status: String =
        sqlx::query_scalar("SELECT status FROM app.order_state WHERE patient_order_id = $1")
            .bind(id(&orders[0]))
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(status, "confirmed");

    let r = w.impact(Some(&other.token)).await;
    let theirs = r.json()["data"]["affected_orders"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0]["order_id"], orders[2]["order_id"]);
    common::assert_sukses("GET", "/patient/v1/consents/withdrawal-impact");

    // Negatif: tanpa token 401; akun pasien tanpa data pasien 404.
    let r = w.impact(None).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    let bare = new_id();
    let bare_sub = format!("pasien-tanpa-data-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
    )
    .bind(bare)
    .bind(&bare_sub)
    .bind(format!("{bare_sub}@example.com"))
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .impact(Some(&token(
            &w.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &bare_sub,
        )))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/consents/withdrawal-impact");
}

const FAMILY_MEMBER: &str = "/patient/v1/family-members/{care_recipient_id}";

impl World {
    /// Anggota keluarga dewasa sintetis milik `p` berstatus identitas "Disetujui" (jalur tambah sungguhan diuji di
    /// `profile_family_members`).
    async fn family_member(&self, p: &Patient) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, created_by, updated_by, patient_id, is_account_owner, relationship, \
                                             full_name, birth_date, sex) \
             VALUES ($1, $2, $2, $3, false, 'spouse', 'Anggota Keluarga Sintetis', DATE '1992-03-03', 'male')",
        )
        .bind(id)
        .bind(p.account_id)
        .bind(p.patient_id)
        .execute(&self.app)
        .await
        .unwrap();
        self.identity(p.account_id, id, "approved").await;
        id
    }

    /// Transisi status pesanan `from` → `to` sebagai versi `version` lewat jalur tulis status (pelaku `actor`).
    async fn advance(&self, order: Uuid, version: i32, from: &str, to: &str, actor: &str) {
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_partner_id, \
                correlation_id) \
             SELECT $1, o.id, o.order_kind, $3, $4, $5, $6, \
                    CASE WHEN $6 = 'partner_system' THEN o.partner_id END, $7 \
               FROM app.patient_order o WHERE o.id = $2",
        )
        .bind(new_id())
        .bind(order)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(actor)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let n = sqlx::query(
            "UPDATE app.order_state SET status = $3, version = $2, updated_at = now() \
              WHERE patient_order_id = $1 AND version = $2 - 1",
        )
        .bind(order)
        .bind(version)
        .bind(to)
        .execute(&self.app)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(n, 1);
    }

    async fn delete_member(&self, token: Option<&str>, member: Uuid) -> Resp {
        let auth = token.map(|t| format!("Authorization: Bearer {t}"));
        let headers: Vec<&str> = auth.iter().map(String::as_str).collect();
        let path = format!("/patient/v1/family-members/{member}");
        let r = common::request(self.addr, "DELETE", &path, &headers).await;
        common::assert_envelope("DELETE", FAMILY_MEMBER, &r);
        r
    }

    async fn member_deleted(&self, member: Uuid) -> bool {
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM app.care_recipient WHERE id = $1")
            .bind(member)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Nama aksi event audit atas objek anggota keluarga `member`.
    async fn member_actions(&self, member: Uuid) -> Vec<String> {
        self.events(&member.hyphenated().to_string())
            .await
            .iter()
            .filter_map(|e| e["action_name"].as_str().map(str::to_string))
            .collect()
    }

    /// Pesan pendaftaran untuk penerima layanan `member` milik `p`; mengembalikan ID pesanan.
    async fn book_for(&self, p: &Patient, o: &Offer, member: Uuid) -> Uuid {
        let r = self.book(p, &key(), &body(member, o, PRICE)).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["order_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }
}

// trace: US-109 AC2 (anggota keluarga dengan pesanan terjadwal terbayar yang belum selesai tidak dapat dihapus sampai
// pesanan selesai atau dibatalkan; 3219 tanpa efek), TD-734(a), US-109 AC3 (tanpa pesanan aktif = soft delete), KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn family_member_with_paid_scheduled_order_cannot_be_deleted_until_it_ends() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    let p = w.patient(Some("approved")).await;
    let other = w.patient(Some("approved")).await;

    // Terkonfirmasi (sudah dibayar) → ditolak 3219, tanpa efek dan tanpa event; tetap tampil.
    let paid = w.family_member(&p).await;
    let order = w.book_for(&p, &o, paid).await;
    w.confirm(order).await;
    let r = w.delete_member(Some(&p.token), paid).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3219"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["message"],
        "Anggota keluarga ini masih punya pesanan terjadwal yang sudah dibayar. Hapus setelah pesanan selesai atau dibatalkan"
    );
    assert_eq!(r.json()["data"], json!({}));
    assert!(!w.member_deleted(paid).await);
    assert!(w.member_actions(paid).await.is_empty());
    common::assert_gagal("DELETE", FAMILY_MEMBER);

    // Negatif relasi: akun lain = 404 (KU-03) walau anggota keluarga punya pesanan; tanpa token = 401.
    let r = w.delete_member(Some(&other.token), paid).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w.delete_member(None, paid).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    assert!(!w.member_deleted(paid).await);

    // Check-in (belum selesai) tetap menahan; Selesai melepas.
    w.advance(order, 3, "confirmed", "checked_in", "partner_system")
        .await;
    let r = w.delete_member(Some(&p.token), paid).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3219"), "{}", r.body);
    assert!(!w.member_deleted(paid).await);
    w.advance(order, 4, "checked_in", "completed", "partner_system")
        .await;
    let r = w.delete_member(Some(&p.token), paid).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.member_deleted(paid).await);
    let actions = w.member_actions(paid).await;
    assert!(
        actions.contains(&"family_member_deleted".to_string()),
        "{actions:?}"
    );
    common::assert_sukses("DELETE", FAMILY_MEMBER);
    // Riwayat pesanan anggota keluarga yang dihapus tetap tersimpan (US-109 AC3).
    let r = w.get(&p, &format!("{PATH}/{order}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "completed");

    // Pesanan terkonfirmasi yang dibatalkan tidak menahan penghapusan.
    let cancelled = w.family_member(&p).await;
    let order = w.book_for(&p, &o, cancelled).await;
    w.confirm(order).await;
    let r = w.delete_member(Some(&p.token), cancelled).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3219"), "{}", r.body);
    w.advance(order, 3, "confirmed", "cancelled_by_system", "system")
        .await;
    let r = w.delete_member(Some(&p.token), cancelled).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.member_deleted(cancelled).await);

    // Pesanan yang belum dibayar (Menunggu pembayaran) tidak menahan penghapusan (AC2 hanya pesanan terbayar).
    let unpaid = w.family_member(&p).await;
    w.book_for(&p, &o, unpaid).await;
    let r = w.delete_member(Some(&p.token), unpaid).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.member_deleted(unpaid).await);

    // Pesanan terbayar penerima layanan lain di akun yang sama (pemilik akun) tidak menahan anggota keluarga lain.
    let owners = w.book_for(&p, &o, p.owner).await;
    w.confirm(owners).await;
    let free = w.family_member(&p).await;
    let r = w.delete_member(Some(&p.token), free).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.member_deleted(free).await);
}

// trace: US-406 AC1/AC2 (TC-US-406-1, TC-US-406-2: riwayat dengan beberapa status, filter hanya status itu, urutan
// terbaru dulu, halaman berkursor tanpa duplikat), US-403 AC1/AC3 (TC-US-403-3: kode check-in 8 karakter hanya saat
// "Terkonfirmasi"; Check-in, Selesai, Tidak hadir, dibatalkan, dan kedaluwarsa = tanpa kode, yaitu tidak berlaku), KU-03
// (riwayat dan kursor pasien lain tidak tampil); parameter tidak valid = 422
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_filters_each_status_pages_without_duplicates_and_code_is_valid_only_when_confirmed()
 {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    let p = w.patient(Some("approved")).await;
    let other = w.patient(Some("approved")).await;

    // Enam pesanan satu pasien, masing-masing berakhir di status berbeda; satu pesanan pasien lain.
    let mut ids = Vec::new();
    for _ in 0..6 {
        ids.push(w.book_for(&p, &o, p.owner).await);
    }
    let theirs = w.book_for(&other, &o, other.owner).await;
    w.confirm(ids[0]).await; // confirmed
    w.confirm(ids[1]).await;
    w.advance(ids[1], 3, "confirmed", "checked_in", "partner_system")
        .await;
    w.confirm(ids[2]).await;
    w.advance(ids[2], 3, "confirmed", "checked_in", "partner_system")
        .await;
    w.advance(ids[2], 4, "checked_in", "completed", "partner_system")
        .await;
    w.confirm(ids[3]).await;
    w.advance(ids[3], 3, "confirmed", "patient_no_show", "system")
        .await;
    w.confirm(ids[4]).await;
    w.advance(
        ids[4],
        3,
        "confirmed",
        "cancelled_by_partner",
        "partner_system",
    )
    .await;
    // ids[5] tetap "Menunggu pembayaran"; satu pesanan lagi kedaluwarsa.
    let expired = w.book_for(&p, &o, p.owner).await;
    w.advance(expired, 2, "awaiting_payment", "expired", "system")
        .await;
    w.confirm(theirs).await;

    let expected = [
        (ids[0], "confirmed"),
        (ids[1], "checked_in"),
        (ids[2], "completed"),
        (ids[3], "patient_no_show"),
        (ids[4], "cancelled_by_partner"),
        (ids[5], "awaiting_payment"),
        (expired, "expired"),
    ];
    let sid = |u: Uuid| u.hyphenated().to_string();

    // AC2: setiap filter status hanya menampilkan pesanan berstatus itu (milik pemanggil saja).
    for (id, status) in expected {
        let r = w.get(&p, &format!("{PATH}?status={status}")).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let items = r.json()["data"]["items"].as_array().unwrap().clone();
        assert_eq!(items.len(), 1, "{status}: {items:?}");
        assert_eq!(items[0]["order_id"], sid(id).as_str());
        assert_eq!(items[0]["status"], status);
        // US-403 AC3: kode hanya saat Terkonfirmasi, di daftar maupun detail.
        let d = w.get(&p, &format!("{PATH}/{}", sid(id))).await;
        assert_eq!(d.json()["data"]["status"], status, "{}", d.body);
        for code in [
            &items[0]["check_in_code"],
            &d.json()["data"]["check_in_code"],
        ] {
            if status == "confirmed" {
                assert_eq!(code.as_str().map(str::len), Some(8), "{status}: {code}");
            } else {
                assert!(code.is_null(), "{status}: {code}");
            }
        }
        // AC1: rekanan, layanan, jadwal, nama penerima, dan total pembayaran ada di setiap baris.
        assert!(items[0]["partner"]["name"].is_string(), "{}", items[0]);
        assert_eq!(items[0]["service_name"], "Konsultasi dokter umum");
        assert!(items[0]["scheduled_start_at"].is_string());
        assert!(items[0]["care_recipient_name"].is_string());
        assert_eq!(
            items[0]["total_paid_idr"].is_null(),
            matches!(status, "awaiting_payment" | "expired"),
            "{status}: {}",
            items[0]
        );
    }
    let r = w.get(&other, &format!("{PATH}?status=confirmed")).await;
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["order_id"], sid(theirs).as_str());
    let r = w
        .get(&p, &format!("{PATH}?status=cancelled_by_patient"))
        .await;
    assert_eq!(r.json()["data"]["items"], json!([]));

    // AC1: tanpa filter = semua milik pemanggil, terbaru dulu; halaman berkursor tanpa duplikat dan tanpa celah.
    let mut want: Vec<String> = expected.iter().map(|(id, _)| sid(*id)).collect();
    want.sort_by(|a, b| b.cmp(a)); // UUIDv7 naik menurut waktu buat
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let q = cursor
            .as_ref()
            .map_or(String::new(), |c| format!("&cursor={c}"));
        let r = w.get(&p, &format!("{PATH}?limit=3{q}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let d = r.json()["data"].clone();
        seen.extend(
            d["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|i| i["order_id"].as_str().unwrap().to_string()),
        );
        match d["next_cursor"].as_str() {
            Some(c) => cursor = Some(c.to_string()),
            None => break,
        }
    }
    assert_eq!(seen.len(), 7, "{seen:?}");
    assert_eq!(seen, want);

    // Negatif: kursor milik pasien lain tidak membocorkan apa pun (daftar kosong); parameter tidak valid = 422.
    let r = w
        .get(&other, &format!("{PATH}?cursor={}", sid(ids[0])))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"], json!([]));
    for bad in [
        "status=bogus",
        "limit=0",
        "limit=101",
        "cursor=bukan-uuid",
        "care_recipient_id=bukan-uuid",
    ] {
        let r = w.get(&p, &format!("{PATH}?{bad}")).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
    }
    common::assert_sukses("GET", "/patient/v1/clinic-lab-registrations");
    common::assert_sukses("GET", "/patient/v1/clinic-lab-registrations/{order_id}");
}

// trace: TC-US-107-5 (US-107 AC1, TD-1582; identitas turun ke "Menunggu verifikasi" setelah ubah nama, US-105 AC3, saat
// ada pesanan terbayar); NEG: pesanan baru diblokir 3207 tanpa efek dan tanpa panggilan rekanan, sedangkan pesanan yang
// sudah terbayar tetap Terkonfirmasi, tetap tampil dengan kode check-in, dan tetap dapat berjalan sampai Selesai
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_order_stays_valid_when_identity_drops_while_new_bookings_are_blocked() {
    let _g = SERIAL.lock().await;
    let w = world(true).await;
    let o = w.offer("active").await;
    let p = w.patient(Some("approved")).await;
    let paid = w.book_for(&p, &o, p.owner).await;
    w.confirm(paid).await;
    let sid = paid.hyphenated().to_string();
    let calls = w.fake.calls();

    // Identitas penerima layanan turun ke Menunggu verifikasi (permintaan efektif baru berstatus pending).
    w.identity(p.account_id, p.owner, "pending").await;

    // Pesanan baru diblokir 3207 tanpa menulis apa pun dan tanpa memanggil rekanan.
    let writes = w.writes(p.account_id).await;
    let r = w.book(&p, &key(), &body(p.owner, &o, PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3207"), "{}", r.body);
    assert_eq!(w.writes(p.account_id).await, writes);
    assert_eq!(w.fake.calls(), calls);

    // Pesanan terbayar tetap berlaku: Terkonfirmasi, kode check-in tetap tampil.
    let d = w.get(&p, &format!("{PATH}/{sid}")).await;
    assert_eq!((d.status, rc(&d).as_str()), (200, "0000"), "{}", d.body);
    assert_eq!(d.json()["data"]["status"], "confirmed", "{}", d.body);
    assert_eq!(
        d.json()["data"]["check_in_code"].as_str().map(str::len),
        Some(8),
        "{}",
        d.body
    );
    let list = w.get(&p, &format!("{PATH}?status=confirmed")).await;
    assert_eq!(list.json()["data"]["items"].as_array().unwrap().len(), 1);

    // Layanan berjalan sampai Selesai tanpa terpengaruh status identitas.
    w.advance(paid, 3, "confirmed", "checked_in", "partner_system")
        .await;
    w.advance(paid, 4, "checked_in", "completed", "partner_system")
        .await;
    let d = w.get(&p, &format!("{PATH}/{sid}")).await;
    assert_eq!(d.json()["data"]["status"], "completed", "{}", d.body);
}
