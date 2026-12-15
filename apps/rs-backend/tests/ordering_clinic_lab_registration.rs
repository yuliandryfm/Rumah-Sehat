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
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use foundation::{CorrelationId, SystemClock, Uuid, new_id};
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

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PATH: &str = "/patient/v1/clinic-lab-registrations";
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

struct FakeOutbound {
    mode: Mutex<Mode>,
    calls: Mutex<Vec<(Uuid, AvailabilityRequest)>>,
}

impl FakeOutbound {
    fn set(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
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
        Box::pin(async move {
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
    token: String,
    owner: Uuid,
}

struct Offer {
    partner_id: Uuid,
    offer_id: Uuid,
    slot: String,
}

async fn world(with_port: bool) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let fake = Arc::new(FakeOutbound {
        mode: Mutex::new(Mode::Hold(PARTNER_PRICE)),
        calls: Mutex::new(Vec::new()),
    });
    let mut state = AppState::new(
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
    /// Pasien dengan pemilik akun berstatus identitas `identity` (`None` = belum pernah mengajukan).
    async fn patient(&self, identity: Option<&str>) -> Patient {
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
        sqlx::query("INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Konsultasi dokter umum')")
            .bind(service)
            .bind(format!("pesan_{}", random_hex(6)))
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
             VALUES ($1, $2, 'svc-umum', $3, now() + interval '1 day', now() + interval '1 day 30 minutes', \
                     'Asia/Jakarta', 4, 2, now())",
        )
        .bind(new_id())
        .bind(partner_id)
        .bind(&slot)
        .execute(&self.app)
        .await
        .unwrap();
        Offer {
            partner_id,
            offer_id,
            slot,
        }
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
                if service_external_id == "svc-umum" && *slot_external_id == o.slot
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
