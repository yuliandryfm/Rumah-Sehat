//! Integrasi keluar ke rekanan (US-1403 AC1-AC3, ADR-014 butir 2-5; modul kritis T1) di atas PostgreSQL efemeral
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: pesan hanya masuk outbox bila rekanan punya URL webhook aktif dan klien integrasi aktif (selain itu
//! `NotConfigured` tanpa tulisan); penahanan rekanan lain ditolak tanpa tulisan; `event_id` yang sama tidak
//! menggandakan pesan; pekerja outbox mengirim ulang dengan `event_id` yang sama, jeda 1 lalu 2 menit, mencatat setiap
//! percobaan (A18.5) dan galat (A18.4) tanpa isi pesan, berhenti setelah diterima, mencatat E-17 tanpa isi untuk setiap
//! percobaan yang terkirim; pesan lewat batas (percobaan habis) atau entitas hilang dihentikan tanpa dikirim; adaptor
//! produksi membaca URL dan membuka rahasia terenkripsi dari database lalu menolak alamat privat (SSRF) dengan log
//! galat sinkron, dan menjawab `NotConfigured` untuk rekanan tanpa konfigurasi/klien dicabut/proses tanpa keyring.
//! Port keluar palsu di berkas ini hanya ada di build test. Data sintetis; rahasia uji dibangkitkan saat runtime.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod files;
#[path = "../../../crates/smtp-submit/tests/common/mod.rs"]
mod smtp_fake;

use audit::{Code, ObjectPolicy, Subject};
use crypto::{
    Container, ContainerType, CryptoError, DataKeyring, EncryptionContext, GeneratedDek,
    KeyEncryptionKey, Keyring, KeyringConfig, SecretBytes, System, secret_bytes,
};
use foundation::{Clock, CorrelationId, FixedClock, Sensitive, SystemClock, Uuid, new_id};
use rs_backend::modules::integration_gateway::api::{
    AvailabilityRequest, CheckItem, ComposeError, ComposeFuture, ComposedDisclosure,
    ComposedMessage, Delivery, DeliveryReceipt, DeliverySettings, DeliveryWorker,
    HttpsPartnerOutbound, OutboundComposer, OutboundError, OutboundFuture, OutboundMessage,
    OutboundMessageType, PartnerHold, PartnerHttpClient, PartnerOutboundPort, QueuedMessage,
    enqueue_partner_message, partner_message_state,
};
use serde_json::{Value, json};
use sqlx::{Connection, PgConnection, PgPool};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;

/// Pekerja mengambil semua pesan jatuh tempo di database: test yang menjalankan pekerja dijalankan bergantian.
static WORKER_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

// ----------------------------------------------------------------------------------------------- KEK uji

/// KEK uji: DEK acak, "terbungkus" heksadesimal berawalan. Hanya untuk test (produksi: OpenBao Transit).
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

    async fn unwrap_dek(&self, wrapped: &str, _kek_ref: &str) -> Result<SecretBytes, CryptoError> {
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

fn keyring() -> Arc<dyn DataKeyring> {
    Arc::new(
        Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 16,
            },
            Arc::new(SystemClock),
        )
        .unwrap(),
    )
}

// ----------------------------------------------------------------------------------------------- data uji

async fn partner(pool: &PgPool) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, 'PT Klinik Sintetis Keluar', 'Klinik Sintetis Keluar', 'clinic', 'Jl. Contoh No. 2', \
                 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'testing', now())",
    )
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Klien integrasi dengan rahasia penandatangan acak terenkripsi di wadah klien. `seal_for` = ID baris yang dipakai
/// AAD (selain ID klien = rahasia rusak).
async fn client(
    pool: &PgPool,
    keys: &dyn DataKeyring,
    partner_id: Uuid,
    status: &str,
    corrupt: bool,
) {
    let client_id = new_id();
    let (row, dek) = keys
        .create_data_key(Container::new(ContainerType::IntegrationClient, client_id))
        .await
        .unwrap();
    let mut secret = [0u8; 32];
    crypto::fill_random(&mut secret).unwrap();
    let aad_row = if corrupt { new_id() } else { client_id };
    let sealed = dek
        .seal(
            EncryptionContext::INTEGRATION_CLIENT_WEBHOOK_SIGNING_SECRET,
            aad_row,
            &secret,
        )
        .unwrap();
    let mut conn = pool.acquire().await.unwrap();
    crypto::insert_data_key(&mut conn, &row).await.unwrap();
    sqlx::query(
        "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                             secret_rotated_at, status) \
         VALUES ($1, $2, $3, $4, $5, now(), $6)",
    )
    .bind(client_id)
    .bind(partner_id)
    .bind(format!("uji-keluar-{}", new_id().simple()))
    .bind(sealed)
    .bind(row.id)
    .bind(status)
    .execute(&mut *conn)
    .await
    .unwrap();
}

async fn endpoint(pool: &PgPool, partner_id: Uuid, kind: &str, url: &str) {
    sqlx::query(
        "INSERT INTO app.partner_endpoint (id, partner_id, endpoint_kind, url, is_active) VALUES ($1, $2, $3, $4, true)",
    )
    .bind(new_id())
    .bind(partner_id)
    .bind(kind)
    .bind(url)
    .execute(pool)
    .await
    .unwrap();
}

/// Rekanan lengkap: klien aktif + URL webhook dan URL pemeriksaan.
async fn configured_partner(pool: &PgPool, keys: &dyn DataKeyring, url: &str) -> Uuid {
    let p = partner(pool).await;
    client(pool, keys, p, "active", false).await;
    endpoint(pool, p, "webhook", url).await;
    endpoint(pool, p, "availability_check", url).await;
    p
}

async fn outbox_count(pool: &PgPool, partner_id: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM app.integration_outbox WHERE partner_id = $1")
        .bind(partner_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn message(partner_id: Uuid, event_id: Uuid, entity_id: Uuid) -> OutboundMessage<'static> {
    OutboundMessage {
        event_id,
        partner_id,
        message_type: OutboundMessageType::OrderPaid,
        entity_type: "patient_order",
        entity_id,
        hold: None,
        deadline_at: None,
        correlation_id: CorrelationId::new(),
    }
}

async fn enqueue(
    pool: &PgPool,
    msg: &OutboundMessage<'_>,
    now: OffsetDateTime,
) -> Result<(), OutboundError> {
    let mut tx = pool.begin().await.unwrap();
    let r = enqueue_partner_message(&mut tx, msg, now).await;
    if r.is_ok() {
        tx.commit().await.unwrap();
    } else {
        tx.rollback().await.unwrap();
    }
    r
}

// ----------------------------------------------------------------------------------------------- port palsu

/// Port keluar palsu (hanya test): menjawab dari antrean hasil, mencatat setiap pengiriman.
#[derive(Default)]
struct FakePort {
    results: Mutex<VecDeque<Result<DeliveryReceipt, OutboundError>>>,
    sent: Mutex<Vec<(Uuid, OutboundMessageType, i16, Value)>>,
}

impl FakePort {
    fn script(results: Vec<Result<DeliveryReceipt, OutboundError>>) -> Arc<Self> {
        Arc::new(Self {
            results: Mutex::new(results.into()),
            sent: Mutex::default(),
        })
    }

    fn reply(&self, d: &Delivery) -> Result<DeliveryReceipt, OutboundError> {
        self.sent.lock().unwrap().push((
            d.event_id,
            d.message_type,
            d.attempt_no,
            d.data.expose().clone(),
        ));
        self.results
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(DeliveryReceipt { http_status: 200 }))
    }

    fn sent_for(&self, event_id: Uuid) -> Vec<(OutboundMessageType, i16, Value)> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.0 == event_id)
            .map(|s| (s.1, s.2, s.3.clone()))
            .collect()
    }
}

impl PartnerOutboundPort for FakePort {
    fn check_availability<'a>(
        &'a self,
        _partner_id: Uuid,
        _request: &'a AvailabilityRequest,
        _correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, rs_backend::modules::integration_gateway::api::AvailabilityOutcome>
    {
        Box::pin(async { Err(OutboundError::NotConfigured) })
    }

    fn send_order<'a>(&'a self, delivery: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        let r = self.reply(delivery);
        Box::pin(async move { r })
    }

    fn send_cancellation<'a>(
        &'a self,
        delivery: &'a Delivery,
    ) -> OutboundFuture<'a, DeliveryReceipt> {
        let r = self.reply(delivery);
        Box::pin(async move { r })
    }
}

static ORDER_POLICY: ObjectPolicy = ObjectPolicy::non_clinical("patient_order", &[]);

/// Nilai penanda isi pesan: tidak boleh muncul di log percobaan, log galat, atau audit.
const PAYLOAD_MARKER: &str = "Penerima Sintetis Penanda";

/// Penyusun palsu: entitas di `gone` = hilang; lainnya data penerima sintetis dengan pengungkapan E-17.
#[derive(Default)]
struct FakeComposer {
    gone: Mutex<Vec<Uuid>>,
}

impl OutboundComposer for FakeComposer {
    fn compose<'a>(&'a self, _pool: &'a PgPool, m: &'a QueuedMessage) -> ComposeFuture<'a> {
        let gone = self.gone.lock().unwrap().contains(&m.entity_id);
        let entity = m.entity_id;
        Box::pin(async move {
            if gone {
                return Err(ComposeError::Gone);
            }
            Ok(ComposedMessage {
                data: Sensitive::new(
                    json!({"order_ref": entity.to_string(), "recipient_name": PAYLOAD_MARKER}),
                ),
                disclosure: Some(ComposedDisclosure {
                    object: &ORDER_POLICY,
                    data_categories: vec![Code::new("recipient_name").unwrap()],
                    subjects: vec![Subject::care_recipient(entity)],
                }),
            })
        })
    }
}

fn worker(
    pool: &PgPool,
    clock: &Arc<FixedClock>,
    port: Arc<FakePort>,
    composer: Arc<FakeComposer>,
) -> DeliveryWorker {
    DeliveryWorker::new(
        pool.clone(),
        Arc::clone(clock) as Arc<dyn Clock>,
        port,
        composer,
        DeliverySettings::adr_014().unwrap(),
    )
}

async fn relay_conn() -> PgConnection {
    let env = observability::EnvSource::from_process();
    let url = env.required_secret("RS_TEST_DB_RELAY_URL").unwrap();
    PgConnection::connect(url.expose()).await.unwrap()
}

/// Payload E-17 di `audit_outbox` atas objek `entity_id`.
async fn e17_payloads(entity_id: Uuid) -> Vec<Value> {
    let mut conn = relay_conn().await;
    sqlx::query_scalar(
        "SELECT payload FROM app.audit_outbox WHERE payload->>'event_code' = 'e_17' AND payload->>'object_id' = $1 \
         ORDER BY occurred_at, id",
    )
    .bind(entity_id.hyphenated().to_string())
    .fetch_all(&mut conn)
    .await
    .unwrap()
}

// ----------------------------------------------------------------------------------------------- test

#[tokio::test]
async fn messages_enter_the_outbox_only_for_configured_partners_and_never_twice() {
    let _lock = WORKER_LOCK.lock().await;
    let pool = files::app_pool().await;
    let keys = keyring();
    let now = SystemClock.now();

    // Tanpa URL dan klien: NotConfigured tanpa tulisan.
    let bare = partner(&pool).await;
    assert_eq!(
        enqueue(&pool, &message(bare, new_id(), new_id()), now).await,
        Err(OutboundError::NotConfigured)
    );
    // URL webhook ada tetapi klien dicabut: NotConfigured.
    let revoked = partner(&pool).await;
    client(&pool, keys.as_ref(), revoked, "revoked", false).await;
    endpoint(&pool, revoked, "webhook", "https://rekanan.example/webhook").await;
    assert_eq!(
        enqueue(&pool, &message(revoked, new_id(), new_id()), now).await,
        Err(OutboundError::NotConfigured)
    );
    // Klien aktif tetapi hanya URL pemeriksaan (tanpa URL webhook): NotConfigured.
    let no_webhook = partner(&pool).await;
    client(&pool, keys.as_ref(), no_webhook, "active", false).await;
    endpoint(
        &pool,
        no_webhook,
        "availability_check",
        "https://rekanan.example/cek",
    )
    .await;
    assert_eq!(
        enqueue(&pool, &message(no_webhook, new_id(), new_id()), now).await,
        Err(OutboundError::NotConfigured)
    );
    for p in [bare, revoked, no_webhook] {
        assert_eq!(outbox_count(&pool, p).await, 0);
    }

    // Rekanan lengkap: masuk sekali; event_id yang sama tidak menggandakan.
    let a = configured_partner(&pool, keys.as_ref(), "https://rekanan-a.example/webhook").await;
    let b = configured_partner(&pool, keys.as_ref(), "https://rekanan-b.example/webhook").await;
    let event = new_id();
    let entity = new_id();
    enqueue(&pool, &message(a, event, entity), now)
        .await
        .unwrap();
    enqueue(&pool, &message(a, event, entity), now)
        .await
        .unwrap();
    assert_eq!(outbox_count(&pool, a).await, 1);
    let state = partner_message_state(&pool, event).await.unwrap().unwrap();
    assert_eq!((state.status.as_str(), state.attempt_count), ("pending", 0));

    // Penahanan milik rekanan B tidak dapat dipakai untuk pesan rekanan A: ditolak tanpa tulisan.
    let hold_b = PartnerHold::restore(b, "HOLD-B-1", now + time::Duration::minutes(30)).unwrap();
    let mut foreign = message(a, new_id(), new_id());
    foreign.hold = Some(&hold_b);
    assert_eq!(
        enqueue(&pool, &foreign, now).await,
        Err(OutboundError::HoldPartnerMismatch)
    );
    let hold_a = PartnerHold::restore(a, "HOLD-A-1", now + time::Duration::minutes(30)).unwrap();
    let mut own = message(a, new_id(), new_id());
    own.hold = Some(&hold_a);
    enqueue(&pool, &own, now).await.unwrap();
    assert_eq!(outbox_count(&pool, a).await, 2);
    assert_eq!(outbox_count(&pool, b).await, 0);
    assert!(PartnerHold::restore(a, "HOLD/../x", now).is_none());

    // Jenis entitas bukan kode: ditolak tanpa tulisan.
    let mut bad = message(b, new_id(), new_id());
    bad.entity_type = "Patient Order";
    assert_eq!(
        enqueue(&pool, &bad, now).await,
        Err(OutboundError::InvalidRequest)
    );
    assert_eq!(outbox_count(&pool, b).await, 0);

    // Selesaikan pesan rekanan A supaya tidak tertinggal untuk test pekerja.
    sqlx::query("UPDATE app.integration_outbox SET status = 'abandoned' WHERE partner_id = $1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_worker_retries_with_backoff_and_the_partner_never_receives_a_new_event_id() {
    let _lock = WORKER_LOCK.lock().await;
    let pool = files::app_pool().await;
    let keys = keyring();
    let clock = Arc::new(FixedClock::new(whole_seconds_now()));
    let p = configured_partner(&pool, keys.as_ref(), "https://rekanan.example/webhook").await;
    let event = new_id();
    let entity = new_id();
    let t0 = clock.now();
    let msg = message(p, event, entity);
    enqueue(&pool, &msg, t0).await.unwrap();

    let port = FakePort::script(vec![
        Err(OutboundError::Timeout { transmitted: true }),
        Err(OutboundError::Rejected { status: 503 }),
        Ok(DeliveryReceipt { http_status: 202 }),
    ]);
    let composer = Arc::new(FakeComposer::default());
    let w = worker(&pool, &clock, Arc::clone(&port), Arc::clone(&composer));

    // Percobaan 1: habis waktu → jeda 1 menit.
    let r = w.run_once().await.unwrap();
    assert_eq!((r.delivered, r.retried), (0, 1));
    let available: OffsetDateTime =
        sqlx::query_scalar("SELECT available_at FROM app.integration_outbox WHERE event_id = $1")
            .bind(event)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(available, t0 + time::Duration::minutes(1));
    // Belum jatuh tempo: tidak dikirim.
    clock.advance(time::Duration::seconds(59));
    assert_eq!(w.run_once().await.unwrap().retried, 0);
    // Percobaan 2: 503 → jeda 2 menit.
    clock.advance(time::Duration::seconds(1));
    assert_eq!(w.run_once().await.unwrap().retried, 1);
    let t2 = clock.now();
    let available: OffsetDateTime =
        sqlx::query_scalar("SELECT available_at FROM app.integration_outbox WHERE event_id = $1")
            .bind(event)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(available, t2 + time::Duration::minutes(2));
    // Percobaan 3: diterima.
    clock.advance(time::Duration::minutes(2));
    assert_eq!(w.run_once().await.unwrap().delivered, 1);
    // Setelah diterima tidak dikirim lagi.
    clock.advance(time::Duration::minutes(60));
    w.run_once().await.unwrap();

    let sent = port.sent_for(event);
    assert_eq!(sent.len(), 3, "tiga percobaan, satu event_id");
    for (i, (kind, attempt, data)) in sent.iter().enumerate() {
        assert_eq!(*kind, OutboundMessageType::OrderPaid);
        assert_eq!(usize::try_from(*attempt).unwrap(), i + 1);
        assert_eq!(data["order_ref"], entity.to_string());
    }
    let state = partner_message_state(&pool, event).await.unwrap().unwrap();
    assert_eq!(
        (state.status.as_str(), state.attempt_count),
        ("delivered", 3)
    );
    assert_eq!(state.first_failed_at, Some(t0));

    let attempts: Vec<(i16, String, Option<i16>)> = sqlx::query_as(
        "SELECT attempt_no, outcome, http_status FROM app.outbound_delivery_attempt WHERE event_id = $1 ORDER BY attempt_no",
    )
    .bind(event)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        attempts,
        vec![
            (1, "timeout".to_string(), None),
            (2, "rejected".to_string(), Some(503)),
            (3, "delivered".to_string(), Some(202)),
        ]
    );
    let errors: Vec<(String, String, Option<i16>, Option<Value>)> = sqlx::query_as(
        "SELECT direction, error_code, http_status, detail FROM app.integration_error_log WHERE partner_id = $1 \
         ORDER BY created_at",
    )
    .bind(p)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        errors,
        vec![
            (
                "outbound_webhook".to_string(),
                "4001".to_string(),
                None,
                None
            ),
            (
                "outbound_webhook".to_string(),
                "4002".to_string(),
                Some(503),
                None
            ),
        ]
    );

    // E-17 untuk setiap percobaan yang terkirim (3), lengkap dan tanpa isi pesan.
    let events = e17_payloads(entity).await;
    assert_eq!(events.len(), 3);
    for e in &events {
        audit_support::assert_event_complete(e, "e_17");
        assert_eq!(e["disclosure_recipient"], "partner_system");
        assert_eq!(e["disclosure_data_categories"], json!(["recipient_name"]));
        assert_eq!(e["tenant_id"], p.to_string());
        assert_eq!(e["actor_type"], "system");
        assert!(
            !e.to_string().contains(PAYLOAD_MARKER),
            "isi pesan bocor ke audit"
        );
    }
    let outcomes: Vec<&str> = events
        .iter()
        .map(|e| e["outcome"].as_str().unwrap())
        .collect();
    assert_eq!(outcomes.iter().filter(|o| **o == "success").count(), 1);
}

#[tokio::test]
async fn exhausted_or_unsendable_messages_are_abandoned_without_being_sent() {
    let _lock = WORKER_LOCK.lock().await;
    let pool = files::app_pool().await;
    let keys = keyring();
    let clock = Arc::new(FixedClock::new(whole_seconds_now()));
    let p = configured_partner(&pool, keys.as_ref(), "https://rekanan.example/webhook").await;
    let port = FakePort::script(vec![
        Err(OutboundError::Unreachable),
        Err(OutboundError::Rejected { status: 500 }),
    ]);
    let composer = Arc::new(FakeComposer::default());
    let w = worker(&pool, &clock, Arc::clone(&port), Arc::clone(&composer));
    let t0 = clock.now();

    // Batas 90 detik: gagal (jeda 1 menit), gagal lagi (jeda 2 menit, melewati batas), lalu dihentikan tanpa dikirim.
    let exhausted = new_id();
    let mut m = message(p, exhausted, new_id());
    m.deadline_at = Some(t0 + time::Duration::seconds(90));
    enqueue(&pool, &m, t0).await.unwrap();
    // Entitas yang hilang sebelum dikirim.
    let gone_entity = new_id();
    composer.gone.lock().unwrap().push(gone_entity);
    let gone = new_id();
    enqueue(&pool, &message(p, gone, gone_entity), t0)
        .await
        .unwrap();
    // Batas sudah lewat saat pertama diambil.
    let late = new_id();
    let mut lm = message(p, late, new_id());
    lm.message_type = OutboundMessageType::OrderCancelled;
    lm.deadline_at = Some(t0);
    enqueue(&pool, &lm, t0).await.unwrap();

    let r = w.run_once().await.unwrap();
    assert_eq!((r.retried, r.abandoned), (1, 2));
    clock.advance(time::Duration::minutes(1));
    assert_eq!(w.run_once().await.unwrap().retried, 1);
    clock.advance(time::Duration::minutes(2));
    assert_eq!(w.run_once().await.unwrap().abandoned, 1);
    clock.advance(time::Duration::minutes(60));
    w.run_once().await.unwrap();

    assert_eq!(
        port.sent_for(exhausted).len(),
        2,
        "percobaan berhenti di batas"
    );
    assert!(port.sent_for(gone).is_empty());
    assert!(port.sent_for(late).is_empty());
    for e in [exhausted, gone, late] {
        let s = partner_message_state(&pool, e).await.unwrap().unwrap();
        assert_eq!(s.status, "abandoned");
    }
    // Unreachable tidak membawa data ke rekanan → tanpa E-17; 500 terkirim → satu E-17 hasil gagal.
    let entity: Uuid =
        sqlx::query_scalar("SELECT entity_id FROM app.integration_outbox WHERE event_id = $1")
            .bind(exhausted)
            .fetch_one(&pool)
            .await
            .unwrap();
    let events = e17_payloads(entity).await;
    assert_eq!(events.len(), 1);
    audit_support::assert_event_complete(&events[0], "e_17");
    assert_eq!(events[0]["outcome"], "failure");
}

#[tokio::test]
async fn the_production_adapter_reads_encrypted_configuration_and_refuses_private_addresses() {
    let pool = files::app_pool().await;
    let keys = keyring();
    let pki = smtp_fake::TestPki::generate("DNS:rekanan.uji.invalid");
    let http = Arc::new(PartnerHttpClient::new(&pki.ca).unwrap());
    assert_eq!(
        PartnerHttpClient::new(&pki.dir.join("tidak-ada.pem")).err(),
        Some(OutboundError::NotConfigured)
    );
    let adapter = HttpsPartnerOutbound::new(
        pool.clone(),
        Some(Arc::clone(&keys)),
        Some(Arc::clone(&http)),
        Arc::new(SystemClock),
    );
    let request = AvailabilityRequest {
        request_id: new_id(),
        hold_until: SystemClock.now() + time::Duration::minutes(30),
        items: vec![CheckItem::Product {
            product_external_id: "obat-bebas-1".into(),
            quantity: 2,
        }],
    };

    // URL ke loopback, metadata cloud, dan rentang privat: konfigurasi terbaca dan rahasia terbuka, lalu ditolak
    // sebelum koneksi (SSRF) dan dicatat di log galat sinkron tanpa URL.
    for url in [
        "https://127.0.0.1:9/cek",
        "https://169.254.169.254/latest/meta-data/",
        "https://10.20.30.40/cek",
        "https://[::1]/cek",
    ] {
        let p = configured_partner(&pool, keys.as_ref(), url).await;
        assert_eq!(
            adapter
                .check_availability(p, &request, CorrelationId::new())
                .await,
            Err(OutboundError::EgressRefused),
            "{url}"
        );
        let logged: Vec<(String, String, String)> = sqlx::query_as(
            "SELECT direction, message_type, error_code FROM app.integration_error_log WHERE partner_id = $1",
        )
        .bind(p)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            logged,
            vec![(
                "outbound_sync_check".to_string(),
                "availability_check".to_string(),
                "4002".to_string()
            )]
        );
    }

    // Tanpa konfigurasi, klien dicabut, atau proses tanpa keyring: NotConfigured tanpa log galat.
    let bare = partner(&pool).await;
    let revoked = partner(&pool).await;
    client(&pool, keys.as_ref(), revoked, "revoked", false).await;
    endpoint(
        &pool,
        revoked,
        "availability_check",
        "https://rekanan.example/cek",
    )
    .await;
    for p in [bare, revoked] {
        assert_eq!(
            adapter
                .check_availability(p, &request, CorrelationId::new())
                .await,
            Err(OutboundError::NotConfigured)
        );
    }
    let configured = configured_partner(&pool, keys.as_ref(), "https://127.0.0.1/cek").await;
    let no_keys = HttpsPartnerOutbound::new(pool.clone(), None, Some(http), Arc::new(SystemClock));
    assert_eq!(
        no_keys
            .check_availability(configured, &request, CorrelationId::new())
            .await,
        Err(OutboundError::NotConfigured)
    );
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.integration_error_log WHERE partner_id = ANY($1)",
    )
    .bind(vec![bare, revoked])
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(n, 0);

    // Rahasia yang tidak dapat dibuka (AAD baris lain): galat internal, tidak ada pengiriman.
    let broken = partner(&pool).await;
    client(&pool, keys.as_ref(), broken, "active", true).await;
    endpoint(&pool, broken, "webhook", "https://rekanan.example/webhook").await;
    let d = Delivery {
        event_id: new_id(),
        partner_id: broken,
        message_type: OutboundMessageType::OrderPaid,
        occurred_at: SystemClock.now(),
        attempt_no: 1,
        correlation_id: CorrelationId::new(),
        data: Sensitive::new(json!({})),
    };
    assert_eq!(adapter.send_order(&d).await, Err(OutboundError::Internal));
}

/// Jam uji pada detik bulat: PostgreSQL menyimpan `timestamptz` dalam mikrodetik, sehingga nanodetik dari jam
/// sistem membuat perbandingan waktu jatuh tempo bergeser.
fn whole_seconds_now() -> OffsetDateTime {
    SystemClock.now().replace_nanosecond(0).unwrap()
}
