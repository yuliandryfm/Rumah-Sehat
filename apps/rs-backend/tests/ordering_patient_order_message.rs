//! Isi pesan "pesanan terbayar" (`order_paid`) pendaftaran klinik/lab pasien ke rekanan pelaksana (US-402 AC2, TD-749
//! butir a, TD-1104; ADR-014 butir 2, 3, 9; KEPUTUSAN-2031) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Pesanan ditulis langsung lewat tabel modul (pola
//! `ordering_registration_attendance`, tangkapan dana sintetis `common::patient_order_capture_fixture`); penyusun
//! dipanggil seperti pekerja outbox memanggilnya (`OutboundComposer::compose`), lewat `ComposerByEntity` yang juga
//! memuat penyusun pesanan korporat.
//!
//! Positif: pendaftaran klinik "Terkonfirmasi" dengan penahanan → nomor pesanan, layanan, slot, ID penahanan, jadwal
//! UTC, waktu bayar; pendaftaran lab tanpa penahanan tersimpan → `hold_id` null; tanpa E-17.
//! Negatif: tidak ada data pribadi (nama, tanggal lahir, ID pasien/penerima layanan, kode check-in, harga); rekanan
//! tujuan lain, pesanan "Menunggu pembayaran", "Check-in", dibatalkan, pesanan tidak ada, jenis entitas atau jenis
//! pesan lain = `Gone` (pesan dihentikan tanpa dikirim). Tanpa variabel database, test GAGAL (tidak dilewati).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use foundation::{CorrelationId, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::modules::corporate::api::{CORPORATE_ORDER_ENTITY, CorporateOrderComposer};
use rs_backend::modules::integration_gateway::api::{
    AvailabilityOutcome, AvailabilityRequest, ComposeError, ComposedMessage, ComposerByEntity,
    Delivery, DeliveryReceipt, DeliverySettings, DeliveryWorker, OutboundComposer, OutboundError,
    OutboundFuture, OutboundMessageType, PartnerOutboundPort, QueuedMessage, partner_message_state,
};
use rs_backend::modules::ordering::api::{PATIENT_ORDER_ENTITY, PatientOrderComposer};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::sync::Arc;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Karakter alfabet nomor pesanan dan kode check-in (tanpa I, L, O, U).
fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

/// Status akhir pesanan sintetis.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    AwaitingPayment,
    Confirmed,
    CheckedIn,
    Cancelled,
}

struct Partner {
    id: Uuid,
    offer: Uuid,
}

struct Order {
    id: Uuid,
    number: String,
    patient: Uuid,
    recipient: Uuid,
    code: String,
    slot: String,
    paid_at: OffsetDateTime,
}

/// Nama dan tanggal lahir penerima layanan sintetis (tidak boleh muncul di pesan).
const NAME: &str = "Pasien Pesan Sintetis";
const BIRTH: &str = "1987-06-05";

/// Jadwal sintetis: 1 Maret 2007 pukul 09.00 WITA.
const START: OffsetDateTime = datetime!(2007-03-01 09:00 +08:00);

async fn partner(app: &PgPool) -> Partner {
    let (id, service_type, offer) = (new_id(), new_id(), new_id());
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 9', 'Bali', 'Denpasar', 'Asia/Makassar', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(id)
    .bind(format!("Klinik Pesan {}", random_hex(4)))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
    )
    .bind(service_type)
    .bind(format!("pesan_{}", random_hex(6)))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
    )
    .bind(offer)
    .bind(id)
    .bind(service_type)
    .execute(app)
    .await
    .unwrap();
    Partner { id, offer }
}

#[allow(clippy::too_many_arguments)] // satu baris riwayat status lengkap
async fn event(
    app: &PgPool,
    order: Uuid,
    kind: &str,
    version: i32,
    from: Option<&str>,
    to: &str,
    actor: &str,
    account: Option<Uuid>,
    partner: Option<Uuid>,
    at: OffsetDateTime,
) {
    if to == "confirmed" && from == Some("awaiting_payment") {
        common::patient_order_capture_fixture(order).await;
    }
    sqlx::query(
        "INSERT INTO app.order_status_event \
           (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
            actor_partner_id, correlation_id, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(new_id())
    .bind(order)
    .bind(kind)
    .bind(version)
    .bind(from)
    .bind(to)
    .bind(actor)
    .bind(account)
    .bind(partner)
    .bind(new_id())
    .bind(at)
    .execute(app)
    .await
    .unwrap();
    if version == 1 {
        sqlx::query(
            "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
        )
        .bind(order)
        .bind(to)
        .execute(app)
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
        .execute(app)
        .await
        .unwrap();
    }
}

/// Pasien baru dengan satu pendaftaran `kind` di rekanan `p` berstatus `fate`; `hold` = ID penahanan rekanan yang
/// masih tersimpan.
async fn order(app: &PgPool, p: &Partner, kind: &str, fate: Fate, hold: Option<&str>) -> Order {
    let (account, patient, recipient, id) = (new_id(), new_id(), new_id(), new_id());
    let sub = format!("pasien-pesan-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
    )
    .bind(account)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) \
         VALUES ($1, $2, 'normal', now())",
    )
    .bind(patient)
    .bind(account)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
         VALUES ($1, $2, true, $3, $4::date, 'female')",
    )
    .bind(recipient)
    .bind(patient)
    .bind(NAME)
    .bind(BIRTH)
    .execute(app)
    .await
    .unwrap();
    let number = format!("RS-070301-{}", random_code(6));
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(id)
    .bind(account)
    .bind(&number)
    .bind(kind)
    .bind(patient)
    .bind(recipient)
    .bind(p.id)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    let booked = START - Duration::days(2);
    event(
        app,
        id,
        kind,
        1,
        None,
        "awaiting_payment",
        "patient",
        Some(account),
        None,
        booked,
    )
    .await;
    let code = random_code(8);
    let slot = format!("slot-{}", random_hex(4));
    sqlx::query(
        "INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
                                      partner_service_external_id, partner_slot_external_id, service_name_snapshot, \
                                      scheduled_start_at, scheduled_end_at, time_zone, check_in_code) \
         VALUES ($1, $2, $3, $4, $5, 'svc-umum', $6, 'Pemeriksaan umum', $7, $8, 'Asia/Makassar', $9)",
    )
    .bind(new_id())
    .bind(id)
    .bind(kind)
    .bind(p.id)
    .bind(p.offer)
    .bind(&slot)
    .bind(START)
    .bind(START + Duration::minutes(30))
    .bind(&code)
    .execute(app)
    .await
    .unwrap();
    let paid_at = booked + Duration::minutes(5);
    if fate != Fate::AwaitingPayment {
        event(
            app,
            id,
            kind,
            2,
            Some("awaiting_payment"),
            "confirmed",
            "system",
            None,
            None,
            paid_at,
        )
        .await;
    }
    // Penahanan ditulis sesudah konfirmasi: tangkapan dana sintetis memakai instruksi berjam `now()` yang tidak boleh
    // melewati penahanan berjadwal 2007 (`ck_payment_attempt_within_hold`); di produksi penahanan tetap ada sesudah bayar.
    if let Some(h) = hold {
        sqlx::query(
            "INSERT INTO app.inventory_hold (id, created_at, expires_at, hold_kind, patient_order_id, partner_id, \
                                             partner_slot_external_id, quantity, partner_hold_ref) \
             VALUES ($1, $2, $3, 'partner_slot', $4, $5, $6, 1, $7)",
        )
        .bind(new_id())
        .bind(booked)
        .bind(booked + Duration::minutes(30))
        .bind(id)
        .bind(p.id)
        .bind(&slot)
        .bind(h)
        .execute(app)
        .await
        .unwrap();
    }
    match fate {
        Fate::CheckedIn => {
            event(
                app,
                id,
                kind,
                3,
                Some("confirmed"),
                "checked_in",
                "partner_system",
                None,
                Some(p.id),
                START,
            )
            .await;
        }
        Fate::Cancelled => {
            event(
                app,
                id,
                kind,
                3,
                Some("confirmed"),
                "cancelled_by_system",
                "system",
                None,
                None,
                paid_at + Duration::hours(1),
            )
            .await;
        }
        Fate::AwaitingPayment | Fate::Confirmed => {}
    }
    Order {
        id,
        number,
        patient,
        recipient,
        code,
        slot,
        paid_at,
    }
}

fn queued(
    partner: Uuid,
    entity_type: &str,
    entity_id: Uuid,
    kind: OutboundMessageType,
) -> QueuedMessage {
    QueuedMessage {
        event_id: new_id(),
        partner_id: partner,
        message_type: kind,
        entity_type: entity_type.into(),
        entity_id,
    }
}

/// Penyusun seperti yang dipasang pada pekerja outbox (TD-732): satu pekerja untuk pesanan korporat dan pasien.
fn composer() -> ComposerByEntity {
    ComposerByEntity::new()
        .for_entity(CORPORATE_ORDER_ENTITY, Arc::new(CorporateOrderComposer))
        .for_entity(PATIENT_ORDER_ENTITY, Arc::new(PatientOrderComposer))
}

async fn compose(app: &PgPool, m: &QueuedMessage) -> Result<ComposedMessage, ComposeError> {
    composer().compose(app, m).await
}

fn utc(t: OffsetDateTime) -> String {
    t.to_offset(time::UtcOffset::UTC)
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

fn keys(v: &Value) -> Vec<String> {
    let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
    k.sort_unstable();
    k
}

// trace: US-402 AC2 (pesanan terbayar ke rekanan pelaksana), TD-749 butir a, TD-1104 (nomor pesanan untuk hasil lab),
// KEPUTUSAN-2031 (tanpa data pribadi pasien; pencocokan di lokasi lewat kode check-in), ADR-014 butir 9 (tanpa data
// pribadi = tanpa E-17)
#[tokio::test]
async fn paid_registration_message_carries_order_service_and_schedule_without_personal_data() {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let p = partner(&app).await;

    let clinic = order(
        &app,
        &p,
        "clinic_registration",
        Fate::Confirmed,
        Some("H-77"),
    )
    .await;
    let m = queued(
        p.id,
        PATIENT_ORDER_ENTITY,
        clinic.id,
        OutboundMessageType::OrderPaid,
    );
    let composed = compose(&app, &m).await.ok().unwrap();
    assert!(composed.disclosure.is_none());
    let data = composed.data.expose().clone();
    assert_eq!(
        keys(&data),
        [
            "hold_id",
            "order_kind",
            "order_number",
            "paid_at",
            "payment_status",
            "schedule",
            "service_external_id",
            "service_name",
            "slot_external_id"
        ]
    );
    assert_eq!(data["order_kind"], "clinic_registration");
    assert_eq!(data["order_number"], clinic.number.as_str());
    assert_eq!(data["service_external_id"], "svc-umum");
    assert_eq!(data["service_name"], "Pemeriksaan umum");
    assert_eq!(data["slot_external_id"], clinic.slot.as_str());
    assert_eq!(data["hold_id"], "H-77");
    assert_eq!(data["schedule"]["starts_at"], "2007-03-01T01:00:00Z");
    assert_eq!(data["schedule"]["ends_at"], "2007-03-01T01:30:00Z");
    assert_eq!(data["schedule"]["time_zone"], "Asia/Makassar");
    assert_eq!(data["payment_status"], "paid");
    assert_eq!(data["paid_at"], utc(clinic.paid_at).as_str());

    // Tanpa data pribadi dan tanpa rujukan yang dapat ditautkan ke pasien (KEPUTUSAN-2031).
    let text = data.to_string();
    for forbidden in [
        NAME.to_string(),
        BIRTH.to_string(),
        clinic.code.clone(),
        clinic.patient.to_string(),
        clinic.recipient.to_string(),
        clinic.id.to_string(),
        "price".to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden} terkirim: {text}");
    }

    // Lab, penahanan tidak tersimpan lagi: `hold_id` null; nomor pesanan tetap ada (TD-1104).
    let lab = order(&app, &p, "lab_registration", Fate::Confirmed, None).await;
    let m = queued(
        p.id,
        PATIENT_ORDER_ENTITY,
        lab.id,
        OutboundMessageType::OrderPaid,
    );
    let data = compose(&app, &m).await.ok().unwrap().data.expose().clone();
    assert_eq!(data["order_kind"], "lab_registration");
    assert_eq!(data["order_number"], lab.number.as_str());
    assert!(data["hold_id"].is_null(), "{data}");
}

// trace: ADR-014 butir 3 (rekanan tujuan wajib rekanan pelaksana), US-402 AC2/AC3 (hanya pesanan yang masih akan
// dilaksanakan), KEPUTUSAN-2240 (pembatalan pasien tidak mengirim pesan): pesan dihentikan tanpa dikirim
#[tokio::test]
async fn paid_registration_message_is_dropped_for_other_partners_states_entities_and_kinds() {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let p = partner(&app).await;
    let other = partner(&app).await;
    let confirmed = order(
        &app,
        &p,
        "clinic_registration",
        Fate::Confirmed,
        Some("H-1"),
    )
    .await;

    // Rekanan tujuan lain dari rekanan pelaksana.
    let m = queued(
        other.id,
        PATIENT_ORDER_ENTITY,
        confirmed.id,
        OutboundMessageType::OrderPaid,
    );
    assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));
    // Jenis pesan selain `order_paid` tidak pernah diantrekan untuk pesanan pasien.
    for kind in [
        OutboundMessageType::OrderCancelled,
        OutboundMessageType::OrderScheduled,
        OutboundMessageType::OrderRescheduled,
    ] {
        let m = queued(p.id, PATIENT_ORDER_ENTITY, confirmed.id, kind);
        assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));
    }
    // Jenis entitas lain: penyusun pesanan pasien langsung, dan rute tanpa penyusun.
    let m = queued(
        p.id,
        "home_visit",
        confirmed.id,
        OutboundMessageType::OrderPaid,
    );
    assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));
    let m = queued(
        p.id,
        CORPORATE_ORDER_ENTITY,
        confirmed.id,
        OutboundMessageType::OrderPaid,
    );
    assert_eq!(
        PatientOrderComposer.compose(&app, &m).await.err(),
        Some(ComposeError::Gone)
    );
    assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));
    // Pesanan tidak ada.
    let m = queued(
        p.id,
        PATIENT_ORDER_ENTITY,
        new_id(),
        OutboundMessageType::OrderPaid,
    );
    assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));

    // Status selain "Terkonfirmasi".
    for fate in [Fate::AwaitingPayment, Fate::CheckedIn, Fate::Cancelled] {
        let o = order(&app, &p, "clinic_registration", fate, Some("H-2")).await;
        let m = queued(
            p.id,
            PATIENT_ORDER_ENTITY,
            o.id,
            OutboundMessageType::OrderPaid,
        );
        assert_eq!(compose(&app, &m).await.err(), Some(ComposeError::Gone));
    }
}

// ------------------------------------------------------------------- pekerja outbox proses worker (TD-1320)

/// Port keluar perekam (hanya test): menerima setiap pesan (HTTP 200) dan mencatatnya. Tanda tangan HMAC dibuat
/// adaptor produksi `HttpsPartnerOutbound`, yang diuji terhadap penerima TLS tiruan di test unit modul
/// `integration_gateway` (adaptor produksi menolak alamat loopback, jadi tidak dapat dipakai dari berkas ini).
#[derive(Default)]
struct RecordingPort {
    sent: std::sync::Mutex<Vec<(Uuid, Uuid, OutboundMessageType, Value)>>,
}

impl RecordingPort {
    fn sent_for(&self, event_id: Uuid) -> Vec<(Uuid, OutboundMessageType, Value)> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.0 == event_id)
            .map(|s| (s.1, s.2, s.3.clone()))
            .collect()
    }

    fn receive(&self, d: &Delivery) -> OutboundFuture<'static, DeliveryReceipt> {
        self.sent.lock().unwrap().push((
            d.event_id,
            d.partner_id,
            d.message_type,
            d.data.expose().clone(),
        ));
        Box::pin(async { Ok(DeliveryReceipt { http_status: 200 }) })
    }
}

impl PartnerOutboundPort for RecordingPort {
    fn check_availability<'a>(
        &'a self,
        _partner_id: Uuid,
        _request: &'a AvailabilityRequest,
        _correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome> {
        Box::pin(async { Err(OutboundError::NotConfigured) })
    }

    fn send_order<'a>(&'a self, delivery: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        self.receive(delivery)
    }

    fn send_cancellation<'a>(
        &'a self,
        delivery: &'a Delivery,
    ) -> OutboundFuture<'a, DeliveryReceipt> {
        self.receive(delivery)
    }
}

/// Baris outbox "pesanan terbayar" untuk `entity_type`/`entity_id` ke rekanan `partner_id`, jatuh tempo sekarang.
/// Ditulis langsung (penulis produksi `confirm_paid_in_tx` diuji di `payment_patient_registration`).
async fn outbox_row(app: &PgPool, partner_id: Uuid, entity_type: &str, entity_id: Uuid) -> Uuid {
    let event_id = new_id();
    sqlx::query(
        "INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, \
                                             available_at, attempt_count, status, correlation_id) \
         VALUES ($1, $2, $3, 'order_paid', $4, $5, now() - interval '1 second', 0, 'pending', $6)",
    )
    .bind(new_id())
    .bind(event_id)
    .bind(partner_id)
    .bind(entity_type)
    .bind(entity_id)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    event_id
}

async fn state(app: &PgPool, event_id: Uuid) -> (String, i16) {
    let s = partner_message_state(app, event_id).await.unwrap().unwrap();
    (s.status, s.attempt_count)
}

// trace: TD-1320 (bagian TD-732/TD-749 butir b: penyusun proses worker melayani pesanan pasien dan korporat), US-402
// AC2 (pesanan terbayar dikirim ke rekanan pelaksana lalu tercatat terkirim), ADR-014 butir 3 (rekanan tujuan selain
// rekanan pelaksana = dihentikan tanpa dikirim), KEPUTUSAN-2400
#[tokio::test]
async fn the_worker_composer_delivers_patient_paid_messages_and_drops_foreign_or_unknown_rows() {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let p = partner(&app).await;
    let other = partner(&app).await;
    let o = order(
        &app,
        &p,
        "clinic_registration",
        Fate::Confirmed,
        Some("H-88"),
    )
    .await;
    let own = outbox_row(&app, p.id, PATIENT_ORDER_ENTITY, o.id).await;
    // Rekanan tujuan baris outbox bukan rekanan pelaksana pesanan.
    let foreign = outbox_row(&app, other.id, PATIENT_ORDER_ENTITY, o.id).await;
    // Jenis entitas tanpa penyusun.
    let unknown = outbox_row(&app, p.id, "home_visit", o.id).await;

    let port = Arc::new(RecordingPort::default());
    let worker = DeliveryWorker::new(
        app.clone(),
        Arc::new(SystemClock),
        Arc::clone(&port) as Arc<dyn PartnerOutboundPort>,
        Arc::new(rs_backend::cli::partner_delivery_composer()),
        DeliverySettings::adr_014().unwrap(),
    );
    // Pekerja mengambil semua pesan jatuh tempo di database (sisa test lain ikut terproses); putar sampai ketiga
    // pesan uji selesai.
    for _ in 0..50 {
        worker.run_once().await.unwrap();
        let mut done = true;
        for e in [own, foreign, unknown] {
            done &= state(&app, e).await.0 != "pending";
        }
        if done {
            break;
        }
    }

    assert_eq!(state(&app, own).await, ("delivered".to_string(), 1));
    let sent = port.sent_for(own);
    assert_eq!(sent.len(), 1, "tepat sekali");
    let (to, kind, data) = &sent[0];
    assert_eq!((*to, *kind), (p.id, OutboundMessageType::OrderPaid));
    assert_eq!(data["order_number"], o.number.as_str());
    assert_eq!(data["hold_id"], "H-88");
    assert_eq!(data["slot_external_id"], o.slot.as_str());

    for e in [foreign, unknown] {
        assert_eq!(state(&app, e).await.0, "abandoned");
        assert!(port.sent_for(e).is_empty(), "tidak pernah dikirim");
    }
}
