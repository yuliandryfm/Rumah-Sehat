//! Pembayaran pesanan pendaftaran klinik/lab oleh pasien (US-802 slice 2, US-801 AC1/AC5, US-402 AC2) lewat HTTP
//! sungguhan (`build_router` lengkap, role runtime `rs_api`, PostgreSQL efemeral) dengan DOKU tiruan (KEPUTUSAN-1797).
//! Pesanan dibuat lewat rute pemesanan sungguhan (adaptor rekanan palsu menahan slot); rekanan uji tidak punya
//! integrasi webhook, jadi pesan "pesanan terbayar" tidak ditulis ke outbox (penanganan manual tim RS) dan test tidak
//! meninggalkan baris tertunda di `app.integration_outbox`.
//!
//! Skenario: ringkasan pembayaran (QRIS tanpa biaya transaksi, VA dengan biaya, AB-12), bayar QRIS lewat halaman
//! simulasi → pesanan "Terkonfirmasi" satu kali (notifikasi ganda tanpa efek) dengan E-08/E-09; kiriman ulang idempoten
//! dan `3006`; total berubah `3212`; metode tidak tersedia `3211`; layanan belum bebas PPN `3213` (sudah saat memesan,
//! KEPUTUSAN-2063, dan saat membayar bila perlakuan PPN berubah sesudah pemesanan); tanpa layanan
//! pembayaran `3213`; batas bayar habis `3210`; pesanan pasien lain `404` sebelum isian dinilai; berganti metode
//! menutup instruksi lama; hasil gagal membuka pilihan metode lagi; nominal berbeda → pesanan "Kedaluwarsa" tanpa
//! capture; job kedaluwarsa PB-07 (TD-749 butir d) menjadikan pesanan "Kedaluwarsa", menutup instruksi, melepas
//! penahanan slot, idempoten, dan dana terlambat tetap `late_unavailable`; bukti pembayaran (US-804 AC1) hanya untuk
//! pemilik pesanan yang sudah dibayar; pembayaran berhasil memberi tahu pemilik pesanan sekali lewat email berisi bukti
//! lengkap dan di dalam aplikasi (TD-750 butir a, matriks EP-10), tidak untuk nominal berbeda atau kedaluwarsa; gerbang
//! persetujuan pembayaran (TD-739): akun "Persetujuan ditarik" `3221`, "Pemrosesan dibatasi" `3222`, versi berlaku
//! belum disetujui `3220` tanpa efek dan tanpa metode di ringkasan, kiriman ulang tetap idempoten, dan penarikan yang
//! di-commit selama pembayaran menunggu kunci persetujuan menang; pasien membatalkan pesanan "Menunggu pembayaran"
//! (KEPUTUSAN-2240): penahanan dilepas, kiriman ulang tanpa efek, status lain `3005`, pesanan pasien lain `404`,
//! instruksi yang masih berlaku `3227`, instruksi lewat masa berlaku ditutup sistem, dana sesudahnya
//! `late_unavailable`; refund otomatis RF-13 (dana terlambat) dan RF-12 (dana ganda untuk pesanan yang sudah dibayar)
//! sekali saja walau notifikasi berulang (US-806 AC1/AC2). Tanpa variabel database, test GAGAL (tidak dilewati).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use email_template::{AppLink, Branding, RenderedEmail, SupportContact};
use foundation::Sensitive;
use foundation::{Clock, CorrelationId, FixedClock, Idr, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::integration_gateway::api::{
    AvailabilityOutcome, AvailabilityRequest, Delivery, DeliveryReceipt, ItemQuote, OutboundError,
    OutboundFuture, PartnerHold, PartnerOutboundPort,
};
use rs_backend::modules::notification::api::{
    IdentityRecipientDirectory, MailFuture, MailSender, NotificationJobs, PaymentReceiptSource,
    worker_config,
};
use rs_backend::modules::ordering::api::RegistrationOutbound;
use rs_backend::modules::payment::api::{
    CreatePayment, CreatedPayment, DokuSimulation, GatewayError, GatewayFuture, GatewayOrderRef,
    GatewayStatusReport, NotificationProcessor, PatientPaymentSink, PatientPayments,
    PatientReceiptSource, PaymentGateway, ProcessOutcome, SimulatedOutcome, SinkOutcome,
    UnpaidExpiry, expire_unpaid_registration, sweep_unpaid_registrations,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const BOOK: &str = "/patient/v1/clinic-lab-registrations";
const PARTNER_PRICE: i64 = 100_000;
/// Margin rekanan 10% (sintetis) → harga layanan 110.000.
const MARGIN_BP: i32 = 1_000;
const PRICE: i64 = 110_000;
/// Biaya VA pasien sintetis (bukan tarif sungguhan).
const VA_FEE: i64 = 4_000;
/// Waktu berlaku tetap tarif QRIS pasien uji (baris bersama, tidak bergantung urutan test).
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
/// Halaman bayar tiruan uji.
const SIM_PAGE: &str = "http://localhost:3000/bayar/simulasi";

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

/// Rekanan palsu: selalu menahan slot dengan harga rekanan [`PARTNER_PRICE`].
struct HoldingPartner;

impl PartnerOutboundPort for HoldingPartner {
    fn check_availability<'a>(
        &'a self,
        partner_id: Uuid,
        request: &'a AvailabilityRequest,
        _correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome> {
        Box::pin(async move {
            Ok(AvailabilityOutcome::Held {
                hold: PartnerHold::restore(
                    partner_id,
                    &format!("hold-{}", random_hex(4)),
                    request.hold_until,
                )
                .unwrap(),
                quotes: vec![ItemQuote {
                    available: true,
                    unit_price_idr: Some(PARTNER_PRICE),
                }],
            })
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
    owner: PgPool,
    va_code: String,
}

struct Patient {
    account_id: Uuid,
    patient_id: Uuid,
    token: String,
    owner: Uuid,
}

/// Pengirim email tiruan: mencatat (alamat, email).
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
            Ok(())
        })
    }
}

struct Order {
    id: Uuid,
    partner_id: Uuid,
}

/// Tarif pasien uji: QRIS bersama (MDR dipotong dari bagian klinik) dan satu VA acak per dunia (dibebankan ke pasien).
async fn patient_fees(owner: &PgPool) -> String {
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, \
             charged_to, effective_from) \
         VALUES ($1, 'patient', 'QRIS', 'QRIS', 'percent', 70, 'partner_share', $2::timestamptz) \
         ON CONFLICT (segment, method_code, effective_from) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .bind(QRIS_FROM)
    .execute(owner)
    .await
    .unwrap();
    // Huruf saja: kode metode tercatat di audit sebagai kode (paling banyak 4 digit, crates/audit code.rs).
    let mut b = [0u8; 10];
    crypto::fill_random(&mut b).unwrap();
    let letters: String = b.iter().map(|x| char::from(b'A' + x % 26)).collect();
    let va_code = format!("VIRTUAL_ACCOUNT_UJI{letters}");
    set_va_fee(owner, &va_code, VA_FEE, "1 hour").await;
    va_code
}

async fn set_va_fee(owner: &PgPool, code: &str, fee: i64, ago: &str) {
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, fixed_idr, \
             charged_to, effective_from) \
         VALUES ($1, 'patient', $2, 'Virtual Account Uji', 'fixed', $3, 'patient', now() - $4::interval)",
    )
    .bind(new_id())
    .bind(code)
    .bind(fee)
    .bind(ago)
    .execute(owner)
    .await
    .unwrap();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Payments {
    Off,
    Simulation,
}

async fn world(payments: Payments) -> World {
    world_with(payments, Arc::new(SystemClock)).await
}

/// Aplikasi dengan jam aplikasi `clock`; token tetap divalidasi dengan jam sistem.
async fn world_with(payments: Payments, clock: Arc<dyn Clock>) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let va_code = patient_fees(&owner).await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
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
    .with_registration_outbound(RegistrationOutbound {
        port: Arc::new(HoldingPartner) as Arc<dyn PartnerOutboundPort>,
        timeout: Duration::from_millis(500),
    });
    let state = match payments {
        Payments::Off => state,
        Payments::Simulation => state.with_patient_payments(
            PatientPayments::simulated(
                app.clone(),
                clock,
                Arc::new(DokuSimulation::new(app.clone(), SIM_PAGE).unwrap()),
                60,
            )
            .unwrap(),
        ),
    };
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
        owner,
        va_code,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn options_path(order: Uuid) -> String {
    format!("{BOOK}/{order}/payment-options")
}

fn attempts_path(order: Uuid) -> String {
    format!("{BOOK}/{order}/payment-attempts")
}

fn method<'a>(options: &'a Value, code: &str) -> &'a Value {
    options["methods"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["method_code"] == code)
        .unwrap_or_else(|| panic!("metode {code} tidak ditawarkan: {options}"))
}

fn pay_body(m: &Value) -> Value {
    json!({
        "method_code": m["method_code"],
        "payment_method_fee_id": m["payment_method_fee_id"],
        "total_idr": m["total_idr"],
    })
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap_or_default().to_string())
        .collect()
}

impl World {
    /// Pasien dengan identitas disetujui dan persetujuan versi seed (syarat pemesanan US-402, US-104 AC5).
    async fn patient(&self) -> Patient {
        let (account_id, patient, owner) = (new_id(), new_id(), new_id());
        let sub = format!("pasien-bayar-{}", random_hex(8));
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
             VALUES ($1, $2, true, 'Pasien Bayar Sintetis', DATE '1990-01-01', 'female')",
        )
        .bind(owner)
        .bind(patient)
        .execute(&self.app)
        .await
        .unwrap();
        self.approved_identity(account_id, owner).await;
        self.seed_consent(patient).await;
        Patient {
            account_id,
            patient_id: patient,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            owner,
        }
    }

    async fn seed_consent(&self, patient: Uuid) {
        let items: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT i.consent_text_version_id, i.id FROM app.consent_item i \
              WHERE i.deleted_at IS NULL AND i.is_required AND i.consent_text_version_id = \
                    (SELECT v.id FROM app.consent_text_version v \
                      WHERE v.consent_type = 'patient_data_processing' AND v.deleted_at IS NULL \
                        AND v.published_at IS NOT NULL AND v.effective_from <= now() \
                      ORDER BY v.effective_from DESC, v.id DESC LIMIT 1)",
        )
        .fetch_all(&self.app)
        .await
        .unwrap();
        assert!(!items.is_empty(), "versi teks berlaku tanpa butir wajib");
        for (version, item) in items {
            sqlx::query(
                "INSERT INTO app.consent_record \
                   (id, patient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
                 VALUES ($1, $2, $3, $4, 'granted', 'patient_app', $5)",
            )
            .bind(new_id())
            .bind(patient)
            .bind(version)
            .bind(item)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
        }
    }

    /// Pengajuan identitas sintetis disetujui (jalur tulis sungguhan diuji di `profile_identity_*`).
    async fn approved_identity(&self, account_id: Uuid, recipient: Uuid) {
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
        sqlx::query(
            "INSERT INTO app.identity_verification_request_status_event \
               (id, identity_verification_request_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'pending', 'approved', 'rs_admin', $3)",
        )
        .bind(new_id())
        .bind(request)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.identity_verification_request_state (identity_verification_request_id, status, version) \
             VALUES ($1, 'approved', 2)",
        )
        .bind(request)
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

    /// Klinik aktif tanpa integrasi webhook (KEPUTUSAN rekanan tanpa integrasi = manual) dengan satu pilihan layanan,
    /// margin 10%, satu slot besok, dan perlakuan PPN `tax` (`None` = belum ditandai Keuangan).
    async fn offer(&self, tax: Option<&str>) -> (Uuid, Uuid, String) {
        let (partner_id, service, offer_id) = (new_id(), new_id(), new_id());
        let name = format!("Klinik Bayar {}", random_hex(4));
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner_id)
        .bind(&name)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query("INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Konsultasi dokter umum')")
            .bind(service)
            .bind(format!("bayar_{}", random_hex(6)))
            .execute(&self.app)
            .await
            .unwrap();
        if let Some(t) = tax {
            sqlx::query("UPDATE app.service_type SET tax_treatment = $2 WHERE id = $1")
                .bind(service)
                .bind(t)
                .execute(&self.owner)
                .await
                .unwrap();
        }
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
             VALUES ($1, $2, $3, 1, 1, now())",
        )
        .bind(new_id())
        .bind(offer_id)
        .bind(PARTNER_PRICE)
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
        let slot = format!("slot-{}", random_hex(4));
        sqlx::query(
            "INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, \
                                           capacity, available_count, synced_at) \
             VALUES ($1, $2, $3, $4, now() + interval '1 day', now() + interval '1 day 30 minutes', \
                     'Asia/Jakarta', 4, 2, now())",
        )
        .bind(new_id())
        .bind(partner_id)
        .bind(offer_id.hyphenated().to_string())
        .bind(&slot)
        .execute(&self.app)
        .await
        .unwrap();
        (partner_id, offer_id, slot)
    }

    /// Memesan `slot` pilihan layanan `offer_id` untuk penerima layanan `recipient` lewat rute pemesanan sungguhan.
    async fn book(&self, p: &Patient, recipient: Uuid, offer_id: Uuid, slot: &str) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            BOOK,
            &[
                &format!("Authorization: Bearer {}", p.token),
                &format!("Idempotency-Key: {}", new_id()),
            ],
            &json!({
                "care_recipient_id": recipient.hyphenated().to_string(),
                "service_offer_id": offer_id.hyphenated().to_string(),
                "slot_id": slot,
                "quoted_price_idr": PRICE,
            }),
        )
        .await
    }

    /// Pesanan "Menunggu pembayaran" lewat rute pemesanan sungguhan.
    async fn order(&self, p: &Patient, tax: Option<&str>) -> Order {
        self.order_for(p, p.owner, tax).await
    }

    /// Pesanan "Menunggu pembayaran" untuk penerima layanan `recipient` milik `p`.
    async fn order_for(&self, p: &Patient, recipient: Uuid, tax: Option<&str>) -> Order {
        let (partner_id, offer_id, slot) = self.offer(tax).await;
        let r = self.book(p, recipient, offer_id, &slot).await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        Order {
            id: r.json()["data"]["order_id"]
                .as_str()
                .unwrap()
                .parse()
                .unwrap(),
            partner_id,
        }
    }

    async fn get(&self, p: &Patient, path: &str) -> Resp {
        let r = common::request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {}", p.token)],
        )
        .await;
        common::assert_envelope("GET", path, &r);
        r
    }

    async fn post(&self, p: &Patient, path: &str, key: Option<Uuid>, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {}", p.token);
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str()];
        if let Some(h) = idem.as_deref() {
            headers.push(h);
        }
        let r = common::request_json(self.addr, "POST", path, &headers, body).await;
        common::assert_envelope("POST", path, &r);
        r
    }

    async fn options(&self, p: &Patient, order: Uuid) -> Value {
        let r = self.get(p, &options_path(order)).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r.json()["data"].clone()
    }

    async fn pay(&self, p: &Patient, order: Uuid, key: Uuid, body: &Value) -> Resp {
        self.post(p, &attempts_path(order), Some(key), body).await
    }

    async fn simulate(&self, p: &Patient, reference: &str, outcome: &str) -> Resp {
        self.post(
            p,
            &format!("/patient/v1/payment-simulations/{reference}/outcomes"),
            None,
            &json!({ "outcome": outcome }),
        )
        .await
    }

    async fn attempt_ref(&self, attempt: &str) -> String {
        sqlx::query_scalar("SELECT gateway_order_ref FROM app.payment_attempt WHERE id = $1")
            .bind(attempt.parse::<Uuid>().unwrap())
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn attempt_status(&self, attempt: &str) -> (String, Option<String>) {
        sqlx::query_as(
            "SELECT s.status, e.reason_code FROM app.payment_attempt_state s \
               JOIN app.payment_attempt_status_event e \
                 ON e.payment_attempt_id = s.payment_attempt_id AND e.version = s.version \
              WHERE s.payment_attempt_id = $1",
        )
        .bind(attempt.parse::<Uuid>().unwrap())
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn order_status(&self, order: Uuid) -> (String, String) {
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

    /// (percobaan, penerimaan dana, capture) untuk pesanan.
    async fn counts(&self, order: Uuid) -> (i64, i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM app.payment_attempt WHERE patient_order_id = $1), \
                    (SELECT count(*) FROM app.payment_receipt r JOIN app.payment_attempt a ON a.id = r.payment_attempt_id \
                      WHERE a.patient_order_id = $1), \
                    (SELECT count(*) FROM app.payment_capture WHERE patient_order_id = $1)",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// (notifikasi di dalam aplikasi, job email) "Pembayaran berhasil dan bukti bayar" pesanan `order` untuk akun
    /// `account` (matriks EP-10, US-804 AC1).
    async fn payment_notices(&self, account: Uuid, order: Uuid) -> (i64, i64) {
        sqlx::query_as(
            "SELECT (SELECT count(*) FROM app.in_app_notification WHERE recipient_account_id = $1 \
                       AND event_type = 'payment_succeeded' AND template_code = 'payment_succeeded' \
                       AND target_type = 'patient_order' AND target_id = $2), \
                    (SELECT count(*) FROM app.job WHERE job_type = 'notification_email' \
                       AND payload = jsonb_build_object('event', 'payment_succeeded', 'account_id', $1::text, \
                                                        'subject_id', $2::text))",
        )
        .bind(account)
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn outbox_rows(&self, partner: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.integration_outbox WHERE partner_id = $1")
            .bind(partner)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn events_of(&self, id: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Refund pesanan `order` urut dibuat: (id, kasus, kelompok penanggung, nominal, pembuat, status kini, jumlah
    /// kewajiban rekanan).
    async fn refunds(
        &self,
        order: Uuid,
    ) -> Vec<(Uuid, String, String, i64, Option<Uuid>, String, i64)> {
        sqlx::query_as(
            "SELECT r.id, r.refund_case, r.liability_group, r.amount_idr, r.created_by, s.status, \
                    (SELECT count(*) FROM app.partner_obligation o WHERE o.refund_id = r.id) \
               FROM app.refund r JOIN app.refund_state s ON s.refund_id = r.id \
              WHERE r.patient_order_id = $1 ORDER BY r.created_at, r.id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi di dalam aplikasi "refund dibuat" pesanan `order` untuk akun `account` (US-806 AC1, matriks EP-10).
    async fn refund_created_notices(&self, account: Uuid, order: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.in_app_notification WHERE recipient_account_id = $1 \
               AND event_type = 'refund_created' AND target_type = 'patient_order' AND target_id = $2",
        )
        .bind(account)
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Riwayat status refund: (versi, status tujuan, jenis pelaku).
    async fn refund_history(&self, refund: Uuid) -> Vec<(i32, String, String)> {
        sqlx::query_as(
            "SELECT version, to_status, actor_type FROM app.refund_status_event WHERE refund_id = $1 ORDER BY version",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi DOKU tiruan langsung (nominal bebas), lalu diproses dengan penerima kanal pasien.
    async fn notify_and_process(&self, reference: &str, amount: i64) -> ProcessOutcome {
        let sim = Arc::new(DokuSimulation::new(self.app.clone(), SIM_PAGE).unwrap());
        let ingested = sim
            .notify(
                &SystemClock,
                &GatewayOrderRef::parse(reference).unwrap(),
                Idr::new(amount),
                SimulatedOutcome::Paid,
            )
            .await
            .unwrap();
        self.process(&sim, ingested.notification_id).await
    }

    async fn process(&self, sim: &Arc<DokuSimulation>, notification: Uuid) -> ProcessOutcome {
        NotificationProcessor::new(self.app.clone(), Arc::clone(sim) as Arc<dyn PaymentGateway>)
            .with_patient_sink(Arc::new(PatientPaymentSink::new(
                self.app.clone(),
                Arc::new(SystemClock),
            )))
            .process(notification)
            .await
    }
}

// trace: US-801 AC1 (rincian harga, biaya metode, total oleh server), AB-12 (QRIS Rp0 bagi pasien, MDR dari bagian
// klinik), US-802 AC1 (bayar lewat payment gateway, nominal = total), AC2 (pesanan Terkonfirmasi sekali saja), US-402
// AC2 (status pesanan setelah bayar), AB-17 (harga dikunci saat bayar), E-08, E-09, KEPUTUSAN-1797, US-801 AC3 (batas
// pembatalan PB-01 di ringkasan sebelum membayar, nilai terkunci sesudah dibayar, TD-1041)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_pays_with_qris_via_simulation_and_the_order_is_confirmed_once() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;

    let opts = w.options(&p, o.id).await;
    assert_eq!(opts["payable"], true, "{opts}");
    assert_eq!(opts["service_price_idr"], PRICE);
    assert_eq!(opts["tax_idr"], 0);
    assert_eq!(opts["shipping_fee_idr"], 0);
    assert!(opts["payment_due_at"].is_string());
    assert_eq!(opts["attempt"], Value::Null);
    let qris = method(&opts, "QRIS").clone();
    assert_eq!(
        (&qris["transaction_fee_idr"], &qris["total_idr"]),
        (&json!(0), &json!(PRICE))
    );
    let va = method(&opts, &w.va_code).clone();
    assert_eq!(
        (&va["transaction_fee_idr"], &va["total_idr"]),
        (&json!(VA_FEE), &json!(PRICE + VA_FEE))
    );
    assert!(opts.get("expected_mdr_idr").is_none() && qris.get("expected_mdr_idr").is_none());
    // US-801 AC3: batas pembatalan berbayar-kembali = mulai jadwal − PB-01 berlaku untuk jenis pesanan ini.
    let (hours, start): (i64, time::OffsetDateTime) = sqlx::query_as(
        "SELECT (SELECT b.value_number FROM app.business_parameter b \
                  WHERE b.param_code = 'pb_01' AND b.scope_key = o.order_kind AND b.deleted_at IS NULL \
                    AND b.effective_from <= now() ORDER BY b.effective_from DESC LIMIT 1), a.scheduled_start_at \
           FROM app.patient_order o JOIN app.appointment a ON a.patient_order_id = o.id WHERE o.id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let rfc = &time::format_description::well_known::Rfc3339;
    let policy = &opts["cancellation_policy"];
    assert_eq!(policy["refund_window_hours"], hours, "{opts}");
    assert_eq!(
        time::OffsetDateTime::parse(policy["refund_cutoff_at"].as_str().unwrap(), rfc).unwrap(),
        start - time::Duration::hours(hours)
    );
    // Slot uji dimulai tepat 1 hari sesudah dibuat dan PB-01 = 24 jam, jadi batasnya sudah lewat saat ringkasan dibuka
    // (RF-02: pembatalan tanpa refund). Nilai PB-01 lain menurut jam server.
    let expect_passed = SystemClock.now() > start - time::Duration::hours(hours);
    assert_eq!(policy["refund_cutoff_passed"], expect_passed, "{opts}");

    let key = new_id();
    let r = w.pay(&p, o.id, key, &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    let attempt = d["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(d["attempt"]["status"], "pending");
    assert_eq!(d["attempt"]["amount_idr"], PRICE);
    let reference = w.attempt_ref(&attempt).await;
    assert!(reference.starts_with("PP-"), "{reference}");
    assert_eq!(d["payment_url"], format!("{SIM_PAGE}/{reference}"));

    // Harga terkunci (AB-17): bagian klinik = harga rekanan − MDR QRIS; pasien tidak membayar biaya QRIS (AB-12).
    let (fee, mdr, share, total): (i64, Option<i64>, i64, i64) = sqlx::query_as(
        "SELECT l.transaction_fee_idr, l.expected_mdr_idr, l.expected_partner_share_idr, l.total_idr \
           FROM app.order_price_lock l JOIN app.payment_attempt a ON a.order_price_lock_id = l.id WHERE a.id = $1",
    )
    .bind(attempt.parse::<Uuid>().unwrap())
    .fetch_one(&w.app)
    .await
    .unwrap();
    let mdr = mdr.expect("MDR QRIS tercatat");
    assert_eq!((fee, total, share), (0, PRICE, PARTNER_PRICE - mdr));
    assert!(mdr > 0);
    // TD-1608 (DD A8.8, AB-17, US-812 AC2): PB-01 lingkup jenis pesanan disalin bersama harga terkunci, persis baris
    // riwayat parameter yang berlaku saat harga dikunci; satu-satunya salinan untuk pendaftaran klinik/lab.
    let snapshot: Vec<(String, bool, i64, String, bool)> = sqlx::query_as(
        "SELECT s.param_code, s.scope_key = o.order_kind, s.value_number, s.unit, \
                s.business_parameter_id = (SELECT b.id FROM app.business_parameter b \
                                            WHERE b.param_code = 'pb_01' AND b.scope_key = o.order_kind \
                                              AND b.deleted_at IS NULL AND b.effective_from <= l.created_at \
                                            ORDER BY b.effective_from DESC LIMIT 1) \
           FROM app.order_parameter_snapshot s \
           JOIN app.order_price_lock l ON l.id = s.order_price_lock_id \
           JOIN app.patient_order o ON o.id = l.patient_order_id \
           JOIN app.payment_attempt a ON a.order_price_lock_id = l.id \
          WHERE a.id = $1",
    )
    .bind(attempt.parse::<Uuid>().unwrap())
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(
        snapshot,
        vec![("pb_01".to_string(), true, hours, "hour".to_string(), true)]
    );

    // Kiriman ulang dengan kunci dan isian sama = instruksi yang sama; isian berbeda = 3006.
    let again = w.pay(&p, o.id, key, &pay_body(&qris)).await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    assert_eq!(
        again.json()["data"]["attempt"]["payment_attempt_id"],
        attempt.as_str()
    );
    let other = w.pay(&p, o.id, key, &pay_body(&va)).await;
    assert_eq!(
        (other.status, rc(&other).as_str()),
        (409, "3006"),
        "{}",
        other.body
    );
    assert_eq!(w.counts(o.id).await, (1, 0, 0));

    // Halaman bayar simulasi: rincian, lalu hasil "berhasil" lewat notifikasi + cek status yang sama dengan DOKU asli.
    let view = w
        .get(&p, &format!("/patient/v1/payment-simulations/{reference}"))
        .await;
    assert_eq!((view.status, rc(&view).as_str()), (200, "0000"));
    assert_eq!(
        view.json()["data"]["order_id"],
        o.id.hyphenated().to_string()
    );
    let paid = w.simulate(&p, &reference, "paid").await;
    assert_eq!(
        (paid.status, rc(&paid).as_str()),
        (200, "0000"),
        "{}",
        paid.body
    );
    assert_eq!(paid.json()["data"]["attempt"]["status"], "succeeded");
    assert_eq!(
        w.order_status(o.id).await,
        ("confirmed".to_string(), "system".to_string())
    );
    assert_eq!(w.counts(o.id).await, (1, 1, 1));
    assert_eq!(w.attempt_status(&attempt).await.0, "succeeded");

    // Notifikasi ganda (Request-Id berbeda) tidak mengonfirmasi dua kali (US-802 AC2).
    match w.notify_and_process(&reference, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::AlreadyApplied,
        } => {}
        other => panic!("notifikasi ganda: {other:?}"),
    }
    assert_eq!(w.counts(o.id).await, (1, 1, 1));
    // Pemilik pesanan diberi tahu sekali (email dan di dalam aplikasi), walau notifikasi penyedia berulang.
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (1, 1));
    // Halaman simulasi tidak dapat dipakai lagi; pesanan tidak lagi dapat dibayar.
    let late = w.simulate(&p, &reference, "paid").await;
    assert_eq!((late.status, rc(&late).as_str()), (409, "3210"));
    let after = w.options(&p, o.id).await;
    assert_eq!(after["payable"], false);
    assert_eq!(after["methods"], json!([]));
    assert_eq!(after["payment_due_at"], Value::Null);
    assert_eq!(after["attempt"]["status"], "succeeded");
    // Sesudah dibayar, aturan pembatalan memakai salinan PB-01 di harga terkunci yang dibayar (AB-17, TD-1041), yang di
    // sini sama dengan nilai sebelum membayar; perubahan PB-01 sesudahnya diuji di `payment_refund_cancellation`.
    let locked = &after["cancellation_policy"];
    assert_eq!(locked["refund_window_hours"], hours, "{after}");
    assert_eq!(
        locked["refund_cutoff_at"], policy["refund_cutoff_at"],
        "{after}"
    );
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3210"));

    // Rekanan tanpa integrasi: tidak ada pesan outbox (tindak lanjut manual tim RS).
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);

    // Audit: E-08 untuk percobaan, E-09 untuk pesanan; payload lengkap tanpa tautan atau rahasia penyedia.
    let attempt_events = w.events_of(&attempt).await;
    let acts = actions(&attempt_events);
    for a in [
        "payment_attempt_created",
        "payment_instruction_issued",
        "payment_attempt_succeeded",
    ] {
        assert!(acts.iter().any(|x| x == a), "{a} tidak ada: {acts:?}");
    }
    for e in &attempt_events {
        if e["event_code"] == "e_08" {
            audit_support::assert_event_complete(e, "e_08");
        }
        let text = e.to_string();
        assert!(
            !text.contains(SIM_PAGE) && !text.contains("payment_url"),
            "{text}"
        );
    }
    let order_events = w.events_of(&o.id.hyphenated().to_string()).await;
    let paid_event = order_events
        .iter()
        .find(|e| e["action_name"] == "patient_order_paid")
        .unwrap_or_else(|| panic!("E-09 pesanan terbayar tidak ada: {order_events:?}"));
    audit_support::assert_event_complete(paid_event, "e_09");
    common::assert_sukses(
        "GET",
        "/patient/v1/clinic-lab-registrations/{order_id}/payment-options",
    );
    common::assert_sukses(
        "POST",
        "/patient/v1/clinic-lab-registrations/{order_id}/payment-attempts",
    );
    common::assert_sukses("GET", "/patient/v1/payment-simulations/{gateway_order_ref}");
    common::assert_sukses(
        "POST",
        "/patient/v1/payment-simulations/{gateway_order_ref}/outcomes",
    );
}

// trace: US-801 AC5 (total berubah = minta persetujuan ulang), US-802 AC1 (metode yang tersedia saja), KU-03 (pesanan
// pasien lain 404 tanpa efek), KEPUTUSAN-669 (layanan belum bebas PPN: gagal-tertutup), KEPUTUSAN-2063 (ditolak
// sejak memesan), KU-05 (idempotensi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn payment_requests_fail_closed_without_effect() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let stranger = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    let va = method(&opts, &w.va_code).clone();

    // Pesanan pasien lain: 404 untuk ringkasan, bayar (bahkan dengan isian rusak), dan path bukan UUID.
    let r = w.get(&stranger, &options_path(o.id)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w
        .post(&stranger, &attempts_path(o.id), None, &json!({"x": 1}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w.pay(&stranger, o.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w
        .get(&p, &format!("{BOOK}/bukan-uuid/payment-options"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    // Isian: tanpa Idempotency-Key 1003; field tidak dikenal 1001; total di luar batas 1001.
    let r = w.post(&p, &attempts_path(o.id), None, &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"));
    let mut extra = pay_body(&va);
    extra["amount_idr"] = json!(1);
    let r = w.pay(&p, o.id, new_id(), &extra).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"));
    let mut zero = pay_body(&va);
    zero["total_idr"] = json!(0);
    let r = w.pay(&p, o.id, new_id(), &zero).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"));

    // Metode tidak ditawarkan 3211; total berbeda atau tarif lama 3212.
    let mut unknown = pay_body(&va);
    unknown["method_code"] = json!("VIRTUAL_ACCOUNT_TIDAK_ADA");
    let r = w.pay(&p, o.id, new_id(), &unknown).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3211"), "{}", r.body);
    let mut wrong_total = pay_body(&va);
    wrong_total["total_idr"] = json!(PRICE);
    let r = w.pay(&p, o.id, new_id(), &wrong_total).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3212"));
    set_va_fee(&w.owner, &w.va_code, VA_FEE + 1_000, "1 second").await;
    let r = w.pay(&p, o.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3212"));
    let fresh = w.options(&p, o.id).await;
    assert_eq!(
        method(&fresh, &w.va_code)["total_idr"],
        PRICE + VA_FEE + 1_000
    );
    assert_eq!(w.counts(o.id).await, (0, 0, 0));

    // Layanan yang belum ditandai bebas PPN tidak dapat dipesan: 3213 saat memesan, tanpa pesanan (KEPUTUSAN-2063).
    for tax in [None, Some("taxable")] {
        let (_, offer_id, slot) = w.offer(tax).await;
        let r = w.book(&p, p.owner, offer_id, &slot).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3213"), "{}", r.body);
        let orders: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.appointment WHERE partner_service_offer_id = $1",
        )
        .bind(offer_id)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(orders, 0);
    }

    // Perlakuan PPN berubah sesudah pemesanan (pertahanan berlapis pembayaran): tidak ada metode, bayar 3213 (PPN
    // pasien belum diputuskan, KEPUTUSAN-669).
    for tax in [None, Some("taxable")] {
        let (partner_id, offer_id, slot) = w.offer(Some("exempt")).await;
        let r = w.book(&p, p.owner, offer_id, &slot).await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        let t: Uuid = r.json()["data"]["order_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        sqlx::query(
            "UPDATE app.service_type SET tax_treatment = $2 \
              WHERE id = (SELECT service_type_id FROM app.partner_service_offer WHERE id = $1)",
        )
        .bind(offer_id)
        .bind(tax)
        .execute(&w.owner)
        .await
        .unwrap();
        let t = Order { id: t, partner_id };
        let topts = w.options(&p, t.id).await;
        assert_eq!(
            (
                &topts["payable"],
                &topts["methods"],
                &topts["service_price_idr"]
            ),
            (&json!(false), &json!([]), &Value::Null)
        );
        let r = w.pay(&p, t.id, new_id(), &pay_body(&va)).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3213"), "{}", r.body);
        assert_eq!(w.counts(t.id).await, (0, 0, 0));
    }

    // Tanpa layanan pembayaran terpasang: tidak ditawari metode, bayar 3213, halaman simulasi 404.
    let off = world(Payments::Off).await;
    let q = off.patient().await;
    let n = off.order(&q, Some("exempt")).await;
    let nopts = off.options(&q, n.id).await;
    assert_eq!(
        (&nopts["payable"], &nopts["methods"]),
        (&json!(false), &json!([]))
    );
    let r = off.pay(&q, n.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3213"));
    let r = off
        .get(&q, "/patient/v1/payment-simulations/PP-270301-ABCDEF")
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    // Batas bayar (PB-07) habis menurut jam aplikasi: 3210 tanpa efek.
    let later = world_with(
        Payments::Simulation,
        Arc::new(FixedClock::new(
            SystemClock.now() + time::Duration::minutes(45),
        )),
    )
    .await;
    let lp = Patient {
        account_id: p.account_id,
        patient_id: p.patient_id,
        token: token(
            &later.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &sqlx::query_scalar::<_, String>(
                "SELECT a.idp_subject FROM app.account a JOIN app.patient p ON p.account_id = a.id WHERE p.id = $1",
            )
            .bind(p.patient_id)
            .fetch_one(&w.app)
            .await
            .unwrap(),
        ),
        owner: p.owner,
    };
    let lopts = later.options(&lp, o.id).await;
    assert_eq!(lopts["payable"], false);
    let r = later
        .pay(
            &lp,
            o.id,
            new_id(),
            &pay_body(&fresh_va(&fresh, &w.va_code)),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3210"), "{}", r.body);
    assert_eq!(w.counts(o.id).await, (0, 0, 0));
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
}

fn fresh_va(options: &Value, code: &str) -> Value {
    method(options, code).clone()
}

// trace: US-802 AC4 (berganti metode menutup instruksi lama; gagal/kedaluwarsa = pilih metode lagi), KEPUTUSAN-1797
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn switching_method_or_a_failed_payment_lets_the_patient_choose_again() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    let (qris, va) = (
        method(&opts, "QRIS").clone(),
        method(&opts, &w.va_code).clone(),
    );

    let r = w.pay(&p, o.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let first = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let first_ref = w.attempt_ref(&first).await;

    // Berganti ke QRIS: instruksi VA ditutup (method_switched) dan tidak dapat dibayar lewat halaman simulasi.
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let second = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_ne!(first, second);
    assert_eq!(
        w.attempt_status(&first).await,
        ("cancelled".to_string(), Some("method_switched".to_string()))
    );
    let r = w.simulate(&p, &first_ref, "paid").await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3210"));

    // Hasil gagal: percobaan gagal, pesanan tetap menunggu pembayaran, metode lain dapat dipilih.
    let second_ref = w.attempt_ref(&second).await;
    let r = w.simulate(&p, &second_ref, "failed").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["attempt"]["status"], "failed");
    assert_eq!(
        w.attempt_status(&second).await,
        ("failed".to_string(), Some("gateway_failed".to_string()))
    );
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    let again = w.options(&p, o.id).await;
    assert_eq!(again["payable"], true);
    assert_eq!(again["attempt"]["status"], "failed");
    let r = w.pay(&p, o.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let third = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Kedaluwarsa: percobaan kedaluwarsa, pesanan tetap menunggu pembayaran.
    let r = w
        .simulate(&p, &w.attempt_ref(&third).await, "expired")
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["attempt"]["status"], "expired");
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    assert_eq!(w.counts(o.id).await, (3, 0, 0));

    // Isian hasil simulasi tidak dikenal = 1001; pasien lain tidak melihat halaman simulasi (404).
    let r = w.simulate(&p, &second_ref, "refunded").await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"));
    let stranger = w.patient().await;
    let r = w
        .get(
            &stranger,
            &format!("/patient/v1/payment-simulations/{second_ref}"),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w.simulate(&stranger, &second_ref, "paid").await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    let events = w.events_of(&first).await;
    assert!(
        actions(&events)
            .iter()
            .any(|a| a == "payment_attempt_cancelled"),
        "{events:?}"
    );
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
}

// trace: US-802 AC3 (nominal berbeda: tidak dikonfirmasi, pesanan Kedaluwarsa, dana untuk antrean Keuangan RF-14)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn funds_with_a_different_amount_expire_the_order_without_capture() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    let r = w
        .pay(&p, o.id, new_id(), &pay_body(method(&opts, "QRIS")))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;

    match w.notify_and_process(&reference, PRICE - 1).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("nominal berbeda: {other:?}"),
    }
    assert_eq!(w.counts(o.id).await, (1, 1, 0));
    assert_eq!(
        w.order_status(o.id).await,
        ("expired".to_string(), "system".to_string())
    );
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM app.payment_receipt WHERE payment_attempt_id = $1")
            .bind(attempt.parse::<Uuid>().unwrap())
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(outcome, "amount_mismatch");
    // Tidak dibayar dengan benar: tidak ada "Pembayaran berhasil" (email maupun di dalam aplikasi).
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (0, 0));
    let after = w.options(&p, o.id).await;
    assert_eq!(
        (&after["payable"], &after["methods"]),
        (&json!(false), &json!([]))
    );
    // TD-1041 (negatif): ada penerimaan dana tetapi tanpa tangkapan, jadi pesanan tidak pernah dibayar: tanpa aturan
    // pembatalan (bukan nilai sekarang dan bukan salinan harga terkunci percobaan yang ditolak).
    assert_eq!(after["cancellation_policy"], Value::Null, "{after}");
    let events = w.events_of(&o.id.hyphenated().to_string()).await;
    let expired = events
        .iter()
        .find(|e| e["action_name"] == "patient_order_expired")
        .unwrap_or_else(|| panic!("E-09 pesanan kedaluwarsa tidak ada: {events:?}"));
    audit_support::assert_event_complete(expired, "e_09");
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
    // KEPUTUSAN-2320: penahanan slot dilepas di transaksi yang sama dengan "Kedaluwarsa" (sama dengan jalur PB-07),
    // dan slot yang sama dapat dipesan lagi oleh pasien lain.
    assert_eq!(w.holds(o.id).await, 0);
    let (offer, slot): (Uuid, String) = sqlx::query_as(
        "SELECT partner_service_offer_id, partner_slot_external_id FROM app.appointment WHERE patient_order_id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let q = w.patient().await;
    let r = common::request_json(
        w.addr,
        "POST",
        BOOK,
        &[
            &format!("Authorization: Bearer {}", q.token),
            &format!("Idempotency-Key: {}", new_id()),
        ],
        &json!({
            "care_recipient_id": q.owner.hyphenated().to_string(),
            "service_offer_id": offer.hyphenated().to_string(),
            "slot_id": slot,
            "quoted_price_idr": PRICE,
        }),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let again: Uuid = r.json()["data"]["order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(w.holds(again).await, 1);
}

/// Penyedia tiruan yang mencatat pembatalan instruksi (job kedaluwarsa); panggilan lain tidak dipakai test ini.
#[derive(Default)]
struct RecordingGateway {
    cancelled: Mutex<Vec<String>>,
}

impl PaymentGateway for RecordingGateway {
    fn provider(&self) -> &'static str {
        "doku_simulation"
    }

    fn create_payment<'a>(
        &'a self,
        _request: &'a CreatePayment,
    ) -> GatewayFuture<'a, CreatedPayment> {
        Box::pin(async { Err(GatewayError::Unavailable) })
    }

    fn cancel_payment<'a>(&'a self, payment_ref: &'a GatewayOrderRef) -> GatewayFuture<'a, ()> {
        Box::pin(async move {
            self.cancelled
                .lock()
                .unwrap()
                .push(payment_ref.as_str().to_string());
            Ok(())
        })
    }

    fn payment_status<'a>(
        &'a self,
        _payment_ref: &'a GatewayOrderRef,
    ) -> GatewayFuture<'a, GatewayStatusReport> {
        Box::pin(async { Err(GatewayError::Unavailable) })
    }
}

impl World {
    /// Penahanan slot pesanan `order` dimundurkan sehingga PB-07 sudah habis satu jam lalu (kelas O, `rs_app` boleh
    /// mengubah). Hanya pesanan test ini yang dimundurkan, jadi penyapuan dengan jam sistem tidak menyentuh pesanan
    /// test lain.
    async fn elapse_hold(&self, order: Uuid) {
        let n = sqlx::query(
            "UPDATE app.inventory_hold SET created_at = now() - interval '2 hours', \
                    expires_at = now() - interval '1 hour' WHERE patient_order_id = $1",
        )
        .bind(order)
        .execute(&self.app)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(n, 1);
    }

    async fn holds(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.inventory_hold WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// (versi status pesanan, alasan transisi terakhir).
    async fn order_reason(&self, order: Uuid) -> (i32, Option<String>) {
        sqlx::query_as(
            "SELECT s.version, e.reason_code FROM app.order_state s \
               JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version \
              WHERE s.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn receipt(&self, p: &Patient, order: Uuid) -> Resp {
        self.get(p, &format!("{BOOK}/{order}/payment-receipt"))
            .await
    }

    async fn paid_with(&self, p: &Patient, order: Uuid, m: &Value) -> String {
        let r = self.pay(p, order, new_id(), &pay_body(m)).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let reference = self
            .attempt_ref(
                r.json()["data"]["attempt"]["payment_attempt_id"]
                    .as_str()
                    .unwrap(),
            )
            .await;
        let r = self.simulate(p, &reference, "paid").await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        reference
    }
}

// trace: TD-749 butir d; US-402 AC1 dan US-802 AC4 (PB-07 habis = Kedaluwarsa oleh sistem, slot dilepas, instruksi
// ditutup), PRD §3.6 (transisi sistem), US-802 AC5 (dana sesudah PB-07 tidak mengonfirmasi: late_unavailable; RF-13 dan
// cek ulang slot di TD-749), AB-36 (transisi yang tidak sah lagi tanpa efek), E-08, E-09
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpaid_registrations_expire_after_the_slot_hold_and_late_funds_stay_unconfirmed() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    let qris = method(&opts, "QRIS").clone();
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;

    // Pembanding: pesanan yang PB-07-nya belum habis, dan pesanan terbayar yang penahanannya sudah lewat.
    let fresh = w.order(&p, Some("exempt")).await;
    let paid = w.order(&p, Some("exempt")).await;
    let popts = w.options(&p, paid.id).await;
    w.paid_with(&p, paid.id, method(&popts, "QRIS")).await;
    w.elapse_hold(paid.id).await;
    for other in [fresh.id, paid.id] {
        assert_eq!(
            expire_unpaid_registration(&w.app, &SystemClock, other)
                .await
                .unwrap(),
            UnpaidExpiry::Skipped
        );
    }
    assert_eq!(w.order_status(fresh.id).await.0, "awaiting_payment");
    assert_eq!(w.order_status(paid.id).await.0, "confirmed");
    assert_eq!((w.holds(fresh.id).await, w.holds(paid.id).await), (1, 1));

    // PB-07 habis: satu putaran menjadikan pesanan Kedaluwarsa, menutup instruksi, dan melepas penahanan slot.
    w.elapse_hold(o.id).await;
    let gateway = RecordingGateway::default();
    let report = sweep_unpaid_registrations(
        &w.app,
        &SystemClock,
        Some(&gateway as &dyn PaymentGateway),
        1_000,
    )
    .await
    .unwrap();
    assert!(report.expired >= 1, "{report:?}");
    assert_eq!(
        w.order_status(o.id).await,
        ("expired".to_string(), "system".to_string())
    );
    let (version, reason) = w.order_reason(o.id).await;
    assert_eq!(reason.as_deref(), Some("pb_07_elapsed"));
    assert_eq!(
        w.attempt_status(&attempt).await,
        ("expired".to_string(), Some("pb_07_elapsed".to_string()))
    );
    assert_eq!(w.holds(o.id).await, 0);
    assert!(
        gateway.cancelled.lock().unwrap().contains(&reference),
        "instruksi tidak dibatalkan di penyedia"
    );
    assert_eq!(w.order_status(fresh.id).await.0, "awaiting_payment");
    assert_eq!(w.order_status(paid.id).await.0, "confirmed");

    // Audit: E-09 pesanan dan E-08 percobaan oleh sistem, payload lengkap.
    let order_events = w.events_of(&o.id.hyphenated().to_string()).await;
    let expired = order_events
        .iter()
        .find(|e| e["action_name"] == "patient_order_expired")
        .unwrap_or_else(|| panic!("E-09 kedaluwarsa tidak ada: {order_events:?}"));
    audit_support::assert_event_complete(expired, "e_09");
    let attempt_events = w.events_of(&attempt).await;
    let closed = attempt_events
        .iter()
        .find(|e| e["action_name"] == "payment_attempt_expired")
        .unwrap_or_else(|| panic!("E-08 percobaan kedaluwarsa tidak ada: {attempt_events:?}"));
    audit_support::assert_event_complete(closed, "e_08");
    let audit_count = order_events.len() + attempt_events.len();

    // Ulang (putaran berikutnya atau instans worker lain): tanpa efek.
    assert_eq!(
        expire_unpaid_registration(&w.app, &SystemClock, o.id)
            .await
            .unwrap(),
        UnpaidExpiry::Skipped
    );
    sweep_unpaid_registrations(&w.app, &SystemClock, None, 1_000)
        .await
        .unwrap();
    assert_eq!(w.order_reason(o.id).await.0, version);
    assert_eq!(
        w.events_of(&o.id.hyphenated().to_string()).await.len() + w.events_of(&attempt).await.len(),
        audit_count
    );

    // Pasien: tidak dapat dibayar lagi; bukti pembayaran belum ada.
    let after = w.options(&p, o.id).await;
    assert_eq!(
        (
            &after["payable"],
            &after["payment_due_at"],
            &after["attempt"]["status"]
        ),
        (&json!(false), &Value::Null, &json!("expired"))
    );
    // TD-1041: kedaluwarsa tanpa dibayar = tanpa aturan pembatalan.
    assert_eq!(after["cancellation_policy"], Value::Null, "{after}");
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3210"));
    let r = w.receipt(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3214"), "{}", r.body);

    // Dana yang datang sesudahnya tidak mengonfirmasi pesanan (late_unavailable, antrean Keuangan).
    match w.notify_and_process(&reference, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("dana terlambat: {other:?}"),
    }
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM app.payment_receipt WHERE payment_attempt_id = $1")
            .bind(attempt.parse::<Uuid>().unwrap())
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(outcome, "late_unavailable");
    assert_eq!(w.counts(o.id).await, (1, 1, 0));
    assert_eq!(w.order_status(o.id).await.0, "expired");
    // Kedaluwarsa dan dana terlambat (tanpa capture): tidak ada "Pembayaran berhasil" (matriks EP-10).
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (0, 0));
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
    assert_eq!(w.outbox_rows(paid.partner_id).await, 0);

    // US-806 AC1, PRD §3.5 RF-13: refund seluruh pembayaran dibuat otomatis oleh sistem di transaksi yang sama,
    // kelompok penyebab platform, tanpa kewajiban rekanan (dana tidak pernah menjadi pembayaran pesanan); pasien diberi
    // tahu "refund dibuat"; E-08 lengkap.
    let refunds = w.refunds(o.id).await;
    assert_eq!(refunds.len(), 1, "{refunds:?}");
    let (refund_id, case, group, amount, created_by, status, obligations) = refunds[0].clone();
    assert_eq!(
        (
            case.as_str(),
            group.as_str(),
            amount,
            created_by,
            status.as_str(),
            obligations
        ),
        ("rf_13", "platform_cause", PRICE, None, "processing", 0)
    );
    assert_eq!(
        w.refund_history(refund_id).await,
        [(1, "processing".to_string(), "system".to_string())]
    );
    assert_eq!(w.refund_created_notices(p.account_id, o.id).await, 1);
    let refund_events = w.events_of(&refund_id.hyphenated().to_string()).await;
    let created = refund_events
        .iter()
        .find(|e| e["action_name"] == "refund_created")
        .unwrap_or_else(|| panic!("E-08 refund dibuat tidak ada: {refund_events:?}"));
    audit_support::assert_event_complete(created, "e_08");
    // Notifikasi berulang untuk dana yang sama (idempoten): tanpa penerimaan, refund, atau pemberitahuan kedua.
    match w.notify_and_process(&reference, PRICE).await {
        ProcessOutcome::Delivered {
            outcome: SinkOutcome::AlreadyApplied,
            ..
        } => {}
        other => panic!("dana terlambat ulang: {other:?}"),
    }
    assert_eq!(w.counts(o.id).await, (1, 1, 0));
    assert_eq!(w.refunds(o.id).await.len(), 1);
    assert_eq!(w.refund_created_notices(p.account_id, o.id).await, 1);
}

// trace: US-806 AC1/AC2, US-802 AC6 (dana untuk percobaan lain atas pesanan yang sudah dibayar = RF-12, refund dibuat
// langsung tanpa menunggu rekonsiliasi), PRD §3.5 RF-12 (seluruh pembayaran ganda, penyebab platform), AB-34 (rekanan
// tidak menerima bagian dari dana ganda), AB-36 (RF-12 dikecualikan dari satu refund per pesanan), E-08
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_payment_for_a_paid_registration_is_refunded_automatically_once() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    let (qris, va) = (
        method(&opts, "QRIS").clone(),
        method(&opts, &w.va_code).clone(),
    );
    // Instruksi VA lama digantikan QRIS; QRIS dibayar, lalu dana VA lama tetap masuk (tidak dapat dibatalkan di penyedia).
    let r = w.pay(&p, o.id, new_id(), &pay_body(&va)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let old_ref = w
        .attempt_ref(
            r.json()["data"]["attempt"]["payment_attempt_id"]
                .as_str()
                .unwrap(),
        )
        .await;
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let new_ref = w
        .attempt_ref(
            r.json()["data"]["attempt"]["payment_attempt_id"]
                .as_str()
                .unwrap(),
        )
        .await;
    match w.notify_and_process(&new_ref, PRICE).await {
        ProcessOutcome::Delivered {
            outcome: SinkOutcome::Applied,
            ..
        } => {}
        other => panic!("bayar QRIS: {other:?}"),
    }
    assert_eq!(w.order_status(o.id).await.0, "confirmed");
    assert!(
        w.refunds(o.id).await.is_empty(),
        "pembayaran pertama tidak di-refund"
    );

    match w.notify_and_process(&old_ref, PRICE + VA_FEE).await {
        ProcessOutcome::Delivered {
            outcome: SinkOutcome::Applied,
            ..
        } => {}
        other => panic!("dana ganda: {other:?}"),
    }
    let outcome: String = sqlx::query_scalar(
        "SELECT r.outcome FROM app.payment_receipt r JOIN app.payment_attempt a ON a.id = r.payment_attempt_id \
          WHERE a.gateway_order_ref = $1",
    )
    .bind(&old_ref)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(outcome, "duplicate");
    assert_eq!(w.order_status(o.id).await.0, "confirmed");
    assert_eq!(w.counts(o.id).await, (2, 2, 1));
    let refunds = w.refunds(o.id).await;
    assert_eq!(refunds.len(), 1, "{refunds:?}");
    let (refund_id, case, group, amount, created_by, status, obligations) = refunds[0].clone();
    assert_eq!(
        (
            case.as_str(),
            group.as_str(),
            amount,
            created_by,
            status.as_str(),
            obligations
        ),
        (
            "rf_12",
            "platform_cause",
            PRICE + VA_FEE,
            None,
            "processing",
            0
        )
    );
    assert_eq!(w.refund_created_notices(p.account_id, o.id).await, 1);
    let refund_events = w.events_of(&refund_id.hyphenated().to_string()).await;
    let created = refund_events
        .iter()
        .find(|e| e["action_name"] == "refund_created")
        .unwrap_or_else(|| panic!("E-08 refund dibuat tidak ada: {refund_events:?}"));
    audit_support::assert_event_complete(created, "e_08");
    assert!(created.to_string().contains("\"rf_12\""), "{created}");

    // Notifikasi berulang untuk dana ganda yang sama: tanpa refund kedua.
    match w.notify_and_process(&old_ref, PRICE + VA_FEE).await {
        ProcessOutcome::Delivered {
            outcome: SinkOutcome::AlreadyApplied,
            ..
        } => {}
        other => panic!("dana ganda ulang: {other:?}"),
    }
    assert_eq!(w.refunds(o.id).await.len(), 1);
    assert_eq!(w.counts(o.id).await, (2, 2, 1));
    assert_eq!(w.refund_created_notices(p.account_id, o.id).await, 1);
}

// trace: US-804 AC1 (bukti di aplikasi: nomor transaksi, tanggal, rincian harga, metode, nama rekanan), AC2 sebagian
// (baris pajak sama dengan rincian harga), KU-03 (pesanan pasien lain 404), ADR-011 (token realm lain 401)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_registration_has_a_receipt_for_its_owner_only() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;

    // Belum dibayar: 409 3214 tanpa efek.
    let r = w.receipt(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3214"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));

    let opts = w.options(&p, o.id).await;
    let reference = w
        .paid_with(&p, o.id, &method(&opts, &w.va_code).clone())
        .await;

    let r = w.receipt(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    let (order_number, partner_name): (String, String) = sqlx::query_as(
        "SELECT o.order_number, p.display_name FROM app.patient_order o JOIN app.partner p ON p.id = o.partner_id \
          WHERE o.id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    let received_at: time::OffsetDateTime = sqlx::query_scalar(
        "SELECT r.received_at FROM app.payment_capture c JOIN app.payment_receipt r ON r.id = c.payment_receipt_id \
          WHERE c.patient_order_id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(d["order_id"], o.id.hyphenated().to_string());
    assert!(order_number.starts_with("RS-"), "{order_number}");
    assert_eq!(d["transaction_number"], order_number);
    assert_eq!(d["partner_name"], partner_name);
    assert_eq!(
        (&d["method_code"], &d["method_name"]),
        (&json!(w.va_code), &json!("Virtual Account Uji"))
    );
    assert_eq!(
        (
            &d["service_price_idr"],
            &d["tax_idr"],
            &d["shipping_fee_idr"],
            &d["transaction_fee_idr"],
            &d["total_paid_idr"]
        ),
        (
            &json!(PRICE),
            &opts["tax_idr"],
            &json!(0),
            &json!(VA_FEE),
            &json!(PRICE + VA_FEE)
        )
    );
    let paid_at = time::OffsetDateTime::parse(
        d["paid_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert_eq!(paid_at, received_at);
    // Tanpa harga rekanan, margin, MDR, atau referensi penyedia (AB-13).
    let text = d.to_string();
    for banned in ["partner_price", "margin", "mdr", reference.as_str()] {
        assert!(!text.contains(banned), "{banned}: {text}");
    }
    // Dibaca ulang: isi sama.
    let again = w.receipt(&p, o.id).await;
    assert_eq!((again.status, &again.json()["data"]), (200, &d));

    // Pasien lain 404 (KU-03); ID bukan UUID 404; token realm lain 401.
    let stranger = w.patient().await;
    let r = w.receipt(&stranger, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w
        .get(&p, &format!("{BOOK}/bukan-uuid/payment-receipt"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    let path = format!("{BOOK}/{}/payment-receipt", o.id);
    let r = common::request(w.addr, "GET", &path, &[hr.as_str()]).await;
    common::assert_envelope("GET", &path, &r);
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
    common::assert_sukses(
        "GET",
        "/patient/v1/clinic-lab-registrations/{order_id}/payment-receipt",
    );
}

// trace: US-406 AC1 (riwayat dengan total pembayaran), US-403 AC1 (nama penerima layanan), US-109 AC3/AC4 (riwayat
// anggota keluarga yang dihapus tetap dapat dilihat), TD-753 butir b; KU-03 (pesanan dan penerima pasien lain)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn registration_history_shows_recipient_name_and_paid_total() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let mine = w.order(&p, Some("exempt")).await;
    let detail_path = format!("{BOOK}/{}", mine.id);

    // Belum dibayar: total `null`, nama penerima terisi.
    let r = w.get(&p, &detail_path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "awaiting_payment");
    assert_eq!(d["care_recipient_name"], "Pasien Bayar Sintetis");
    assert!(d["total_paid_idr"].is_null(), "{d}");
    assert_eq!(d["price_idr"], PRICE);

    // Sesudah dibayar dengan VA (biaya transaksi dibebankan ke pasien): total = total bukti pembayaran.
    let opts = w.options(&p, mine.id).await;
    w.paid_with(&p, mine.id, &method(&opts, &w.va_code).clone())
        .await;
    let r = w.get(&p, &detail_path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "confirmed");
    assert_eq!(d["total_paid_idr"], PRICE + VA_FEE);
    assert_eq!(d["price_idr"], PRICE);
    let receipt = w.receipt(&p, mine.id).await;
    assert_eq!(
        receipt.json()["data"]["total_paid_idr"],
        d["total_paid_idr"]
    );

    // Anggota keluarga dengan pesanan belum dibayar, lalu dihapus (boleh, KEPUTUSAN-1812): riwayatnya tetap memuat
    // namanya (US-109 AC3).
    let member = new_id();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, created_by, updated_by, patient_id, is_account_owner, relationship, \
                                         full_name, birth_date, sex) \
         VALUES ($1, $2, $2, $3, false, 'spouse', 'Anggota Keluarga Sintetis', DATE '1991-02-03', 'male')",
    )
    .bind(member)
    .bind(p.account_id)
    .bind(p.patient_id)
    .execute(&w.app)
    .await
    .unwrap();
    w.approved_identity(p.account_id, member).await;
    let theirs = w.order_for(&p, member, Some("exempt")).await;
    let r = w
        .get(&p, &format!("{BOOK}?care_recipient_id={member}"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1, "{items}");
    assert_eq!(items[0]["care_recipient_name"], "Anggota Keluarga Sintetis");
    sqlx::query(
        "UPDATE app.care_recipient \
            SET deleted_at = now(), deleted_by = $2, delete_reason = 'patient_request', updated_at = now(), \
                updated_by = $2 \
          WHERE id = $1",
    )
    .bind(member)
    .bind(p.account_id)
    .execute(&w.app)
    .await
    .unwrap();

    // ID anggota yang dihapus tidak lagi dapat dipakai sebagai filter (3001), tetapi pesanannya tetap di riwayat.
    let r = w
        .get(&p, &format!("{BOOK}?care_recipient_id={member}"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = w.get(&p, BOOK).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let find = |id: Uuid| {
        items
            .iter()
            .find(|i| i["order_id"] == id.hyphenated().to_string())
            .unwrap_or_else(|| panic!("pesanan {id} tidak ada di riwayat"))
            .clone()
    };
    let m = find(mine.id);
    assert_eq!(
        (&m["care_recipient_name"], &m["total_paid_idr"]),
        (&json!("Pasien Bayar Sintetis"), &json!(PRICE + VA_FEE))
    );
    let t = find(theirs.id);
    assert_eq!(t["status"], "awaiting_payment");
    assert_eq!(t["care_recipient_name"], "Anggota Keluarga Sintetis");
    assert!(t["total_paid_idr"].is_null(), "{t}");
    // Detail pesanan anggota yang sudah dihapus juga tetap memuat namanya.
    let r = w.get(&p, &format!("{BOOK}/{}", theirs.id)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        r.json()["data"]["care_recipient_name"],
        "Anggota Keluarga Sintetis"
    );

    // Pasien lain: detail 404 tanpa nama/total; riwayatnya tidak memuat pesanan ini; tanpa token 401.
    let stranger = w.patient().await;
    let r = w.get(&stranger, &detail_path).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert!(!r.body.contains("Pasien Bayar Sintetis"), "{}", r.body);
    let r = w.get(&stranger, BOOK).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(
        !r.body.contains(&mine.id.hyphenated().to_string()),
        "{}",
        r.body
    );
    let r = w
        .get(&stranger, &format!("{BOOK}?care_recipient_id={}", p.owner))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = common::request(w.addr, "GET", BOOK, &[]).await;
    common::assert_envelope("GET", BOOK, &r);
    assert_eq!(r.status, 401, "{}", r.body);

    // API modul: nama hanya untuk penerima milik pasien yang diminta (termasuk yang dihapus); total hanya pesanan
    // yang punya tangkapan dana.
    let names = rs_backend::modules::profile::api::care_recipient_names(
        &w.app,
        p.patient_id,
        &[p.owner, member, stranger.owner],
    )
    .await
    .unwrap();
    assert_eq!(names.len(), 2, "{names:?}");
    assert!(!names.contains_key(&stranger.owner));
    assert_eq!(
        names.get(&member).map(String::as_str),
        Some("Anggota Keluarga Sintetis")
    );
    let totals =
        rs_backend::modules::payment::api::patient_order_paid_totals(&w.app, &[mine.id, theirs.id])
            .await
            .unwrap();
    assert_eq!(totals.get(&mine.id), Some(&(PRICE + VA_FEE)));
    assert!(!totals.contains_key(&theirs.id));
    assert_eq!(w.outbox_rows(mine.partner_id).await, 0);
    assert_eq!(w.outbox_rows(theirs.partner_id).await, 0);
}

// trace: TD-750 butir a / TD-749 butir h; US-804 AC1 (bukti dikirim ke email dengan isi sama dengan bukti di aplikasi),
// matriks EP-10 "Pembayaran berhasil dan bukti bayar" (email dan di dalam aplikasi), US-1001 AC1, KEPUTUSAN-1806; KU-03
// (bukti hanya untuk pemilik pesanan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_registration_mails_the_receipt_to_its_owner() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    // Belum dibayar: belum ada pemberitahuan; sumber bukti tidak memberi bukti.
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (0, 0));
    let receipts = PatientReceiptSource::new(w.app.clone());
    assert_eq!(receipts.receipt(p.account_id, o.id).await, Ok(None));

    w.paid_with(&p, o.id, &method(&opts, &w.va_code).clone())
        .await;
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (1, 1));
    // Kotak notifikasi pasien memuat kejadian ini dengan tujuan pesanan.
    let inbox = w.get(&p, "/patient/v1/notifications").await;
    assert_eq!(
        (inbox.status, rc(&inbox).as_str()),
        (200, "0000"),
        "{}",
        inbox.body
    );
    let item = inbox.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["event_type"] == "payment_succeeded")
        .cloned()
        .unwrap_or_else(|| panic!("notifikasi pembayaran tidak ada: {}", inbox.body));
    assert_eq!(
        (&item["target_type"], &item["target_id"], &item["is_read"]),
        (
            &json!("patient_order"),
            &json!(o.id.hyphenated().to_string()),
            &json!(false)
        )
    );

    // Pasien lain tidak mendapat bukti pesanan ini (KU-03); pesanan tidak ada juga tidak.
    let stranger = w.patient().await;
    assert_eq!(receipts.receipt(stranger.account_id, o.id).await, Ok(None));
    assert_eq!(receipts.receipt(p.account_id, new_id()).await, Ok(None));

    // Pekerja email sungguhan (alamat dari `identity`, bukti dari `payment`) dengan pengirim tiruan. Job test lain di
    // antrean yang sama ikut diproses; yang diperiksa hanya email ke alamat pasien ini.
    let mail = Arc::new(FakeMail::default());
    let jobs = NotificationJobs::new(
        w.app.clone(),
        Arc::new(IdentityRecipientDirectory::new(w.app.clone())),
        Arc::new(PatientReceiptSource::new(w.app.clone())),
        mail.clone(),
        Branding {
            app_link: AppLink::new("https://app.example.test/buka").unwrap(),
            support: SupportContact::new("bantuan@example.test").unwrap(),
        },
        Arc::new(SystemClock),
        worker_config().unwrap(),
    );
    let address: String = sqlx::query_scalar("SELECT email FROM app.account WHERE id = $1")
        .bind(p.account_id)
        .fetch_one(&w.app)
        .await
        .unwrap();
    // Antrean bersama DB uji bisa memuat ratusan job dari suite lain yang berjalan sebelumnya; putaran dibatasi longgar
    // dan berhenti begitu email pasien ini terkirim.
    let mut mine = Vec::new();
    for _ in 0..1000 {
        jobs.round().await.unwrap();
        mine = mail
            .sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(to, _)| *to == address)
            .map(|(_, m)| m.clone())
            .collect();
        if !mine.is_empty() {
            break;
        }
    }
    assert_eq!(mine.len(), 1, "satu email bukti ke pemilik pesanan");
    let job_status: String = sqlx::query_scalar(
        "SELECT status FROM app.job WHERE job_type = 'notification_email' \
            AND payload ->> 'event' = 'payment_succeeded' AND payload ->> 'subject_id' = $1",
    )
    .bind(o.id.to_string())
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(job_status, "succeeded");

    // Isi email = bukti di aplikasi.
    let r = w.receipt(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    let email = &mine[0];
    assert_eq!(email.subject, "Pembayaran Anda berhasil");
    let rupiah = |n: i64| {
        let digits = n.to_string();
        let mut out = String::from("Rp");
        for (i, c) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push('.');
            }
            out.push(c);
        }
        out
    };
    let paid_at = time::OffsetDateTime::parse(
        d["paid_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
    .to_offset(time::macros::offset!(+7));
    for line in [
        format!(
            "Nomor transaksi: {}",
            d["transaction_number"].as_str().unwrap()
        ),
        format!(
            "Tanggal: {} {} {} {:02}.{:02} WIB",
            paid_at.day(),
            [
                "Januari",
                "Februari",
                "Maret",
                "April",
                "Mei",
                "Juni",
                "Juli",
                "Agustus",
                "September",
                "Oktober",
                "November",
                "Desember"
            ][usize::from(u8::from(paid_at.month())) - 1],
            paid_at.year(),
            paid_at.hour(),
            paid_at.minute()
        ),
        format!("Pemberi layanan: {}", d["partner_name"].as_str().unwrap()),
        format!("Metode: {}", d["method_name"].as_str().unwrap()),
        format!("Harga layanan: {}", rupiah(PRICE)),
        format!("Pajak: {}", rupiah(d["tax_idr"].as_i64().unwrap())),
        format!("Biaya transaksi: {}", rupiah(VA_FEE)),
        format!("Total dibayar: {}", rupiah(PRICE + VA_FEE)),
        "Ruang Sehat berperan sebagai platform".to_string(),
    ] {
        assert!(email.text.contains(&line), "{line}\n{}", email.text);
    }
    // Tanpa nama penerima layanan, harga rekanan, margin, atau referensi penyedia (AB-13, AB-73).
    let reference: String = sqlx::query_scalar(
        "SELECT gateway_order_ref FROM app.payment_attempt WHERE patient_order_id = $1",
    )
    .bind(o.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    for banned in [
        "Pasien Bayar Sintetis",
        "Ongkos kirim",
        reference.as_str(),
        &rupiah(PARTNER_PRICE),
    ] {
        assert!(
            !email.text.contains(banned) && !email.html.contains(banned),
            "{banned}"
        );
    }
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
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

/// Kunci kedua kunci advisory persetujuan per pasien (sama dengan `privacy` `patient_lock_key`: 4 byte terakhir ID).
fn consent_lock_key(patient: Uuid) -> i32 {
    let [.., b12, b13, b14, b15] = *patient.as_bytes();
    i32::from_be_bytes([b12, b13, b14, b15])
}

/// Jumlah event audit berobjek pesanan `order` (event percobaan tidak mungkin ada bila tidak ada percobaan).
async fn order_event_count(w: &World, order: Uuid) -> usize {
    w.events_of(&order.hyphenated().to_string()).await.len()
}

// trace: US-1601 AC2 ("pemesanan baru ditolak"; data tidak lagi dikirim ke rekanan), US-1603 AC6 (efek sama →
// 3222), US-104 AC4/AC5 (versi berlaku belum disetujui → 3220), TD-739 (alur pembayaran menolak pesanan
// "Menunggu pembayaran" akun ditarik/dibatasi), TD-708, KU-05 (kiriman ulang tetap instruksi yang sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_or_restricted_patient_cannot_start_a_payment_until_consent_is_restored() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let opts = w.options(&p, o.id).await;
    assert_eq!(opts["payable"], true, "{opts}");
    let qris = method(&opts, "QRIS").clone();
    let before = order_event_count(&w, o.id).await;

    for (status, code) in [("consent_withdrawn", "3221"), ("restricted", "3222")] {
        set_processing_status(&w.app, p.patient_id, status).await;
        // Ringkasan tetap terbaca, tetapi tidak menawarkan metode.
        let blocked = w.options(&p, o.id).await;
        assert_eq!(
            (&blocked["payable"], &blocked["methods"]),
            (&json!(false), &json!([])),
            "{status}: {blocked}"
        );
        assert_eq!(blocked["service_price_idr"], PRICE, "{blocked}");
        assert!(blocked["payment_due_at"].is_string(), "{blocked}");
        let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, code), "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        // Tanpa efek: tanpa percobaan, harga terkunci, event, atau pesan ke rekanan.
        assert_eq!(w.counts(o.id).await, (0, 0, 0));
        let locks: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.order_price_lock WHERE patient_order_id = $1",
        )
        .bind(o.id)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(locks, 0);
        assert_eq!(order_event_count(&w, o.id).await, before);
        assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    }
    common::assert_gagal(
        "POST",
        "/patient/v1/clinic-lab-registrations/{order_id}/payment-attempts",
    );

    // Persetujuan kembali (status normal): pembayaran dapat dibuat; kiriman ulang dengan kunci yang sama sesudah
    // penarikan berikutnya mengembalikan instruksi yang sama (KU-05), kunci baru ditolak.
    set_processing_status(&w.app, p.patient_id, "normal").await;
    let key = new_id();
    let r = w.pay(&p, o.id, key, &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["payment_attempt_id"].clone();
    set_processing_status(&w.app, p.patient_id, "consent_withdrawn").await;
    let again = w.pay(&p, o.id, key, &pay_body(&qris)).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(
        again.json()["data"]["attempt"]["payment_attempt_id"],
        attempt
    );
    let fresh = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!(
        (fresh.status, rc(&fresh).as_str()),
        (409, "3221"),
        "{}",
        fresh.body
    );
    assert_eq!(w.counts(o.id).await, (1, 0, 0));
    assert_eq!(
        w.attempt_status(attempt.as_str().unwrap()).await.0,
        "pending",
        "instruksi yang sudah dibuat tidak ditutup oleh penolakan"
    );
    set_processing_status(&w.app, p.patient_id, "normal").await;
}

// trace: US-104 AC4/AC5 (butir wajib versi teks berlaku tidak lagi disetujui → pembayaran baru ditolak 3220),
// TD-736, TD-739
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_without_current_consent_cannot_start_a_payment() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let qris = method(&w.options(&p, o.id).await, "QRIS").clone();
    // Bukti terakhir satu butir wajib versi berlaku = ditarik, status pemrosesan tetap normal (data sintetis).
    let (version, item): (Uuid, Uuid) = sqlx::query_as(
        "SELECT r.consent_text_version_id, r.consent_item_id FROM app.consent_record r \
          WHERE r.patient_id = $1 AND r.action = 'granted' ORDER BY r.created_at, r.id LIMIT 1",
    )
    .bind(p.patient_id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.consent_record \
           (id, patient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
         VALUES ($1, $2, $3, $4, 'withdrawn', 'patient_app', $5)",
    )
    .bind(new_id())
    .bind(p.patient_id)
    .bind(version)
    .bind(item)
    .bind(new_id())
    .execute(&w.app)
    .await
    .unwrap();
    let opts = w.options(&p, o.id).await;
    assert_eq!(
        (&opts["payable"], &opts["methods"]),
        (&json!(false), &json!([]))
    );
    let r = w.pay(&p, o.id, new_id(), &pay_body(&qris)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3220"), "{}", r.body);
    assert_eq!(w.counts(o.id).await, (0, 0, 0));
}

// trace: US-1601 AC2 (penarikan yang bersamaan dengan pembayaran tidak menghasilkan instruksi baru), TD-739; gerbang
// diulang di transaksi pembuatan sesudah kunci advisory persetujuan per pasien (namespace 1501, KEPUTUSAN-1779)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawal_committed_while_a_payment_waits_on_the_consent_lock_wins() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let qris = method(&w.options(&p, o.id).await, "QRIS").clone();
    let lock_key = consent_lock_key(p.patient_id);

    // Penarikan yang belum di-commit memegang kunci persetujuan pasien.
    let mut tx = w.app.begin().await.unwrap();
    sqlx::query("SELECT pg_advisory_xact_lock(1501, $1)")
        .bind(lock_key)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE app.patient SET processing_status = 'consent_withdrawn', processing_status_changed_at = now() \
          WHERE id = $1",
    )
    .bind(p.patient_id)
    .execute(&mut *tx)
    .await
    .unwrap();

    // Pemeriksaan awal (tanpa kunci) masih melihat "normal"; transaksi pembuatan menunggu kunci.
    let (addr, token, path, body) = (
        w.addr,
        p.token.clone(),
        attempts_path(o.id),
        pay_body(&qris),
    );
    let pending = tokio::spawn(async move {
        let auth = format!("Authorization: Bearer {token}");
        let idem = format!("Idempotency-Key: {}", new_id());
        common::request_json(addr, "POST", &path, &[auth.as_str(), idem.as_str()], &body).await
    });
    let mut waited = false;
    for _ in 0..200 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory' AND NOT granted \
               AND classid = 1501::oid AND objid::bigint = ($1::bigint & 4294967295) AND objsubid = 2",
        )
        .bind(i64::from(lock_key))
        .fetch_one(&w.app)
        .await
        .unwrap();
        if waiting > 0 {
            waited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(
        waited,
        "pembayaran tidak pernah menunggu kunci persetujuan pasien"
    );
    tx.commit().await.unwrap();

    let r = pending.await.unwrap();
    common::assert_envelope("POST", &attempts_path(o.id), &r);
    assert_eq!((r.status, rc(&r).as_str()), (409, "3221"), "{}", r.body);
    assert_eq!(w.counts(o.id).await, (0, 0, 0));
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    set_processing_status(&w.app, p.patient_id, "normal").await;
}

fn cancel_path(order: Uuid) -> String {
    format!("{BOOK}/{order}/cancel")
}

impl World {
    async fn cancel(&self, p: &Patient, order: Uuid) -> Resp {
        self.post(p, &cancel_path(order), None, &json!({})).await
    }

    /// Pasien yang sama untuk aplikasi `self` (kunci token berbeda per aplikasi).
    async fn same_patient(&self, p: &Patient) -> Patient {
        let sub: String = sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
            .bind(p.account_id)
            .fetch_one(&self.app)
            .await
            .unwrap();
        Patient {
            account_id: p.account_id,
            patient_id: p.patient_id,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            owner: p.owner,
        }
    }
}

// trace: PRD §3.6 transisi bersama ("Menunggu pembayaran → Dibatalkan pasien": pasien membatalkan sebelum membayar,
// tanpa refund), US-402 (penahanan slot dilepas, DD A8.9), KEPUTUSAN-2240, E-09; KU-03 (pesanan pasien lain = 404 tanpa
// efek), KU-05 (kiriman ulang tanpa efek), AB-36 (status lain = 3005 tanpa efek: sudah dibayar, kedaluwarsa); US-406
// AC2 (filter status); US-403 AC1/AC3 (kode check-in hanya saat Terkonfirmasi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_cancels_an_unpaid_registration_and_other_states_or_owners_are_refused() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let id = o.id.hyphenated().to_string();
    let before = w.events_of(&id).await.len();

    // Tanpa token 401; pasien lain dan ID bukan UUID 404 3001 tanpa efek.
    let r = common::request(w.addr, "POST", &cancel_path(o.id), &[]).await;
    common::assert_envelope("POST", &cancel_path(o.id), &r);
    assert_eq!(r.status, 401, "{}", r.body);
    let stranger = w.patient().await;
    let theirs = w.cancel(&stranger, o.id).await;
    let none = w.cancel(&stranger, new_id()).await;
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
    let r = w
        .post(&p, &format!("{BOOK}/bukan-uuid/cancel"), None, &json!({}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    assert_eq!(w.holds(o.id).await, 1);
    assert_eq!(w.events_of(&id).await.len(), before);
    // TD-1162: "Menunggu pembayaran" tanpa instruksi bayar = dapat dibatalkan (detail dan riwayat).
    let r = w.get(&p, &format!("{BOOK}/{}", o.id)).await;
    assert_eq!(r.json()["data"]["can_cancel"], true, "{}", r.body);
    let r = w.get(&p, BOOK).await;
    let listed = r.json()["data"]["items"].as_array().unwrap().clone();
    let mine = listed
        .iter()
        .find(|i| i["order_id"] == id.as_str())
        .unwrap();
    assert_eq!(mine["can_cancel"], true, "{mine}");

    // Pemilik membatalkan: Dibatalkan pasien oleh pasien, penahanan dilepas, E-09 lengkap.
    let r = w.cancel(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["order_id"], id.as_str());
    assert_eq!(d["status"], "cancelled_by_patient");
    assert!(d["check_in_code"].is_null(), "{d}");
    assert!(d["payment_due_at"].is_null(), "{d}");
    assert!(d["total_paid_idr"].is_null(), "{d}");
    assert_eq!(d["can_cancel"], false, "{d}");
    assert_eq!(
        w.order_status(o.id).await,
        ("cancelled_by_patient".to_string(), "patient".to_string())
    );
    assert_eq!(w.order_reason(o.id).await, (2, None));
    assert_eq!(w.holds(o.id).await, 0);
    let events = w.events_of(&id).await;
    let cancelled = events
        .iter()
        .find(|e| e["action_name"] == "patient_order_cancelled")
        .unwrap_or_else(|| panic!("E-09 pembatalan tidak ada: {events:?}"));
    audit_support::assert_event_complete(cancelled, "e_09");
    assert_eq!(
        cancelled["actor_account_id"],
        p.account_id.hyphenated().to_string()
    );
    assert_eq!(cancelled["actor_account_type"], "patient");
    assert_eq!(
        cancelled["tenant_id"],
        o.partner_id.hyphenated().to_string()
    );
    assert!(!cancelled.to_string().contains(&PRICE.to_string()));
    let after = events.len();

    // Kiriman ulang: pesanan yang sama tanpa efek dan tanpa event baru.
    let again = w.cancel(&p, o.id).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["status"], "cancelled_by_patient");
    assert_eq!(w.order_reason(o.id).await.0, 2);
    assert_eq!(w.events_of(&id).await.len(), after);

    // Tidak dapat dibayar lagi; riwayat dengan filter status memuatnya.
    let opts = w.options(&p, o.id).await;
    assert_eq!(
        (&opts["payable"], &opts["payment_due_at"]),
        (&json!(false), &Value::Null)
    );
    let fresh = w.order(&p, Some("exempt")).await;
    let fopts = w.options(&p, fresh.id).await;
    let r = w
        .pay(&p, o.id, new_id(), &pay_body(method(&fopts, "QRIS")))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3210"), "{}", r.body);
    let r = w
        .get(&p, &format!("{BOOK}?status=cancelled_by_patient"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert!(
        items.iter().any(|i| i["order_id"] == id.as_str()),
        "{items:?}"
    );
    assert!(items.iter().all(|i| i["status"] == "cancelled_by_patient"));

    // Sudah dibayar (Terkonfirmasi): 3005 tanpa efek (pembatalan setelah bayar = US-805, belum ada).
    let paid = w.order(&p, Some("exempt")).await;
    let popts = w.options(&p, paid.id).await;
    w.paid_with(&p, paid.id, method(&popts, "QRIS")).await;
    let paid_id = paid.id.hyphenated().to_string();
    let paid_events = w.events_of(&paid_id).await.len();
    let r = w.cancel(&p, paid.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.order_status(paid.id).await.0, "confirmed");
    assert_eq!(w.holds(paid.id).await, 1);
    assert_eq!(w.events_of(&paid_id).await.len(), paid_events);

    // Kedaluwarsa (PB-07 habis): 3005 tanpa efek.
    w.elapse_hold(fresh.id).await;
    assert!(matches!(
        expire_unpaid_registration(&w.app, &SystemClock, fresh.id)
            .await
            .unwrap(),
        UnpaidExpiry::Expired { .. }
    ));
    let r = w.cancel(&p, fresh.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.order_status(fresh.id).await.0, "expired");

    // US-403 AC1/AC3: kode check-in 8 karakter hanya untuk pendaftaran Terkonfirmasi; dibatalkan atau kedaluwarsa =
    // tanpa kode (tidak berlaku).
    let r = w.get(&p, &format!("{BOOK}/{}", paid.id)).await;
    let code = r.json()["data"]["check_in_code"]
        .as_str()
        .unwrap_or_else(|| panic!("kode check-in tidak tampil: {}", r.body))
        .to_string();
    assert_eq!(code.len(), 8, "{code}");
    // TD-1162: sudah dibayar, dibatalkan, atau kedaluwarsa = tidak dapat dibatalkan pasien.
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    for gone in [o.id, fresh.id] {
        let r = w.get(&p, &format!("{BOOK}/{gone}")).await;
        assert!(r.json()["data"]["check_in_code"].is_null(), "{}", r.body);
        assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    }

    // Pesanan anggota keluarga di akun yang sama dibatalkan pemilik akun; pasien lain tetap 404.
    let member = new_id();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, created_by, updated_by, patient_id, is_account_owner, relationship, \
                                         full_name, birth_date, sex) \
         VALUES ($1, $2, $2, $3, false, 'spouse', 'Anggota Batal Sintetis', DATE '1992-02-03', 'male')",
    )
    .bind(member)
    .bind(p.account_id)
    .bind(p.patient_id)
    .execute(&w.app)
    .await
    .unwrap();
    w.approved_identity(p.account_id, member).await;
    let mo = w.order_for(&p, member, Some("exempt")).await;
    let r = w.cancel(&stranger, mo.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(w.order_status(mo.id).await.0, "awaiting_payment");
    let r = w.cancel(&p, mo.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        r.json()["data"]["care_recipient_name"],
        "Anggota Batal Sintetis"
    );
    assert_eq!(w.holds(mo.id).await, 0);

    for partner in [
        o.partner_id,
        paid.partner_id,
        fresh.partner_id,
        mo.partner_id,
    ] {
        assert_eq!(w.outbox_rows(partner).await, 0);
    }
    common::assert_sukses(
        "POST",
        "/patient/v1/clinic-lab-registrations/{order_id}/cancel",
    );
}

// trace: KEPUTUSAN-2240 (pola US-1920 AC10): instruksi pembayaran yang masih berlaku menolak pembatalan 3227 tanpa
// efek; setelah instruksi lewat masa berlakunya pembatalan berhasil, instruksi ditutup `expired` oleh sistem (E-08), dan
// dana yang tetap masuk tidak mengonfirmasi pesanan (late_unavailable, antrean Keuangan RF-13; US-802 AC5)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_waits_for_an_active_payment_instruction_and_late_funds_stay_unconfirmed() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let id = o.id.hyphenated().to_string();
    let opts = w.options(&p, o.id).await;
    let r = w
        .pay(&p, o.id, new_id(), &pay_body(method(&opts, "QRIS")))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let attempt = r.json()["data"]["attempt"]["payment_attempt_id"]
        .as_str()
        .unwrap()
        .to_string();
    let reference = w.attempt_ref(&attempt).await;
    let before = w.events_of(&id).await.len() + w.events_of(&attempt).await.len();

    // TD-1162 (KEPUTUSAN-2030): selama instruksi masih berlaku tombol batal disembunyikan (detail dan riwayat).
    let r = w.get(&p, &format!("{BOOK}/{}", o.id)).await;
    assert_eq!(r.json()["data"]["status"], "awaiting_payment", "{}", r.body);
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    let r = w.get(&p, BOOK).await;
    let listed = r.json()["data"]["items"].as_array().unwrap().clone();
    let mine = listed
        .iter()
        .find(|i| i["order_id"] == id.as_str())
        .unwrap();
    assert_eq!(mine["can_cancel"], false, "{mine}");

    // Instruksi masih berlaku: 3227 tanpa efek.
    let r = w.cancel(&p, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3227"), "{}", r.body);
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");
    assert_eq!(w.attempt_status(&attempt).await.0, "pending");
    assert_eq!(w.holds(o.id).await, 1);
    assert_eq!(
        w.events_of(&id).await.len() + w.events_of(&attempt).await.len(),
        before
    );

    // 45 menit kemudian menurut jam aplikasi (instruksi berakhir bersama PB-07 30 menit): pembatalan berhasil dan
    // instruksi yang lewat masa berlaku ditutup oleh sistem.
    let later = world_with(
        Payments::Simulation,
        Arc::new(FixedClock::new(
            SystemClock.now() + time::Duration::minutes(45),
        )),
    )
    .await;
    let lp = later.same_patient(&p).await;
    // TD-1162: instruksi lewat masa berlakunya (belum ditutup) = dapat dibatalkan, aturan yang sama dengan pembatalan.
    let r = later.get(&lp, &format!("{BOOK}/{}", o.id)).await;
    assert_eq!(r.json()["data"]["can_cancel"], true, "{}", r.body);
    assert_eq!(w.attempt_status(&attempt).await.0, "pending");
    let r = later.cancel(&lp, o.id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "cancelled_by_patient");
    assert_eq!(
        w.order_status(o.id).await,
        ("cancelled_by_patient".to_string(), "patient".to_string())
    );
    assert_eq!(
        w.attempt_status(&attempt).await,
        (
            "expired".to_string(),
            Some("instruction_expired".to_string())
        )
    );
    assert_eq!(w.holds(o.id).await, 0);
    let attempt_events = w.events_of(&attempt).await;
    let closed = attempt_events
        .iter()
        .find(|e| e["action_name"] == "payment_attempt_expired")
        .unwrap_or_else(|| panic!("E-08 instruksi ditutup tidak ada: {attempt_events:?}"));
    audit_support::assert_event_complete(closed, "e_08");
    let order_events = w.events_of(&id).await;
    let cancelled = order_events
        .iter()
        .find(|e| e["action_name"] == "patient_order_cancelled")
        .unwrap_or_else(|| panic!("E-09 pembatalan tidak ada: {order_events:?}"));
    audit_support::assert_event_complete(cancelled, "e_09");

    // Dana yang tetap masuk untuk instruksi itu tidak mengonfirmasi pesanan.
    match w.notify_and_process(&reference, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("dana sesudah batal: {other:?}"),
    }
    let outcome: String =
        sqlx::query_scalar("SELECT outcome FROM app.payment_receipt WHERE payment_attempt_id = $1")
            .bind(attempt.parse::<Uuid>().unwrap())
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(outcome, "late_unavailable");
    assert_eq!(w.counts(o.id).await, (1, 1, 0));
    assert_eq!(w.order_status(o.id).await.0, "cancelled_by_patient");
    assert_eq!(w.payment_notices(p.account_id, o.id).await, (0, 0));
    assert_eq!(w.outbox_rows(o.partner_id).await, 0);
}

// trace: TD-1584 (US-207 AC3, jendela balapan): penonaktifan akun pasien mengunci akun `FOR UPDATE` lalu membaca
// pesanan terbayar. Konfirmasi pembayaran mengunci akun pemilik `FOR KEY SHARE` sebelum pesanan menjadi
// Terkonfirmasi, sehingga keduanya berurutan: konfirmasi menunggu selama penonaktifan memegang kunci akun dan tidak
// dapat lagi "menyelip" di antara pemeriksaan dan penonaktifan; sesudahnya pesanan tetap terkonfirmasi (dana diterima)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn payment_confirmation_waits_for_an_account_deactivation_holding_the_account_lock() {
    let w = world(Payments::Simulation).await;
    let p = w.patient().await;
    let o = w.order(&p, Some("exempt")).await;
    let r = w
        .pay(
            &p,
            o.id,
            new_id(),
            &pay_body(method(&w.options(&p, o.id).await, "QRIS")),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let reference = w
        .attempt_ref(
            r.json()["data"]["attempt"]["payment_attempt_id"]
                .as_str()
                .unwrap(),
        )
        .await;

    // Penonaktifan (belum di-commit) memegang kunci akun seperti `lock_patient`.
    let mut tx = w.app.begin().await.unwrap();
    sqlx::query("SELECT id FROM app.account WHERE id = $1 FOR UPDATE")
        .bind(p.account_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();

    let app = w.app.clone();
    let pending = tokio::spawn(async move {
        let sim = Arc::new(DokuSimulation::new(app.clone(), SIM_PAGE).unwrap());
        let ingested = sim
            .notify(
                &SystemClock,
                &GatewayOrderRef::parse(&reference).unwrap(),
                Idr::new(PRICE),
                SimulatedOutcome::Paid,
            )
            .await
            .unwrap();
        NotificationProcessor::new(app.clone(), Arc::clone(&sim) as Arc<dyn PaymentGateway>)
            .with_patient_sink(Arc::new(PatientPaymentSink::new(
                app,
                Arc::new(SystemClock),
            )))
            .process(ingested.notification_id)
            .await
    });
    let mut waited = false;
    for _ in 0..200 {
        let blocked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
        )
        .bind(holder)
        .fetch_one(&w.owner)
        .await
        .unwrap();
        if blocked > 0 {
            waited = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(waited, "konfirmasi pembayaran tidak menunggu kunci akun");
    assert_eq!(w.order_status(o.id).await.0, "awaiting_payment");

    // Penonaktifan selesai lebih dulu; konfirmasi berlanjut sesudahnya.
    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_reason = 'uji', status_changed_at = now() WHERE id = $1",
    )
    .bind(p.account_id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    match pending.await.unwrap() {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("konfirmasi sesudah penonaktifan: {other:?}"),
    }
    assert_eq!(w.order_status(o.id).await.0, "confirmed");
    assert_eq!(w.counts(o.id).await, (1, 1, 1));
}
