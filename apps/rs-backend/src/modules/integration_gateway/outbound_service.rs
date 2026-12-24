//! Use case integrasi keluar (US-1403; ADR-014 butir 2-5, 9; KEPUTUSAN-62, KEPUTUSAN-125):
//! - [`HttpsPartnerOutbound`]: adaptor produksi port keluar (konfigurasi rekanan dari database, rahasia dibuka lewat
//!   keyring DEK, tanda tangan HMAC, HTTPS lewat [`PartnerHttpClient`]).
//! - [`enqueue_partner_message`]: menulis pesan ke outbox di transaksi pemanggil (US-402 dkk.).
//! - [`DeliveryWorker`]: pekerja outbox: susun isi saat kirim, kirim lewat port, catat percobaan, jeda membesar 1, 2,
//!   4, ... menit maksimal 30 menit sampai diterima atau batas (`deadline_at`), E-17 untuk setiap percobaan yang
//!   mungkin sudah membawa data pribadi ke rekanan.

use super::outbound::{
    AvailabilityOutcome, AvailabilityRequest, CheckBody, CheckData, CheckItemBody, Delivery,
    DeliveryReceipt, EndpointUrl, OutboundError, OutboundFuture, OutboundMessageType, PartnerHold,
    PartnerOutboundPort, SYNC_CHECK_TIMEOUT, WEBHOOK_TIMEOUT, WebhookBody, parse_check_reply,
    parse_endpoint_url, rfc3339, signature_header,
};
use super::outbound_http::{OutboundHeaders, PartnerHttpClient};
use super::outbound_repo::{
    self as repo, EndpointKind, NewAttempt, NewOutboundError, OutboundConfigRow,
};
use super::{health_repo, monitoring};
use crate::modules::platform::api as platform;
use audit::{
    Actor, AuditContext, AuditEvent, Code, Disclosure, EventCode, ObjectPolicy, ObjectRef, Outcome,
    Source, SourceComponent, Subject,
};
use crypto::{Container, ContainerType, DataKeyring, EncryptionContext, HmacSha256Key};
use foundation::{Clock, CorrelationId, Sensitive, Uuid};
use serde_json::Value;
use sqlx::{PgConnection, PgPool};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use time::OffsetDateTime;

/// Kode respons ADR-034 untuk log galat keluar (DD A18.4 `error_code`).
fn error_code(e: &OutboundError) -> &'static str {
    use envelope::ApiError as _;
    e.response_code().as_str()
}

/// URL tervalidasi dan kunci HMAC satu rekanan.
pub(super) struct ResolvedEndpoint {
    pub(super) url: EndpointUrl,
    pub(super) key: HmacSha256Key,
}

/// Future sumber endpoint.
pub(super) type ResolveFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ResolvedEndpoint, OutboundError>> + Send + 'a>>;

/// Sumber konfigurasi keluar rekanan. Produksi: database + keyring (`DbEndpointSource`); test unit memakai sumber tetap.
pub(super) trait EndpointSource: Send + Sync {
    fn resolve(&self, partner_id: Uuid, kind: EndpointKind) -> ResolveFuture<'_>;
}

/// URL aktif (`partner_endpoint`) dan rahasia klien aktif (`integration_client`) dari database.
struct DbEndpointSource {
    pool: PgPool,
    keyring: Option<Arc<dyn DataKeyring>>,
}

impl EndpointSource for DbEndpointSource {
    fn resolve(&self, partner_id: Uuid, kind: EndpointKind) -> ResolveFuture<'_> {
        Box::pin(async move {
            let Some(keyring) = self.keyring.as_deref() else {
                return Err(OutboundError::NotConfigured);
            };
            let mut conn = self
                .pool
                .acquire()
                .await
                .map_err(|_| OutboundError::Internal)?;
            let row = repo::outbound_config(&mut conn, partner_id, kind)
                .await
                .map_err(|_| OutboundError::Internal)?
                .ok_or(OutboundError::NotConfigured)?;
            // URL diperiksa lagi sebelum setiap panggilan (ADR-014 butir 3: saat disimpan dan saat dipanggil).
            let url = parse_endpoint_url(&row.url)?;
            let key = open_secret(&mut conn, keyring, &row).await?;
            Ok(ResolvedEndpoint { url, key })
        })
    }
}

/// Adaptor produksi port keluar. Tanpa klien HTTPS atau keyring (proses tidak dikonfigurasi) setiap operasi menjawab
/// [`OutboundError::NotConfigured`].
pub struct HttpsPartnerOutbound {
    pool: PgPool,
    source: Arc<dyn EndpointSource>,
    http: Option<Arc<PartnerHttpClient>>,
    clock: Arc<dyn Clock>,
    sync_timeout: std::time::Duration,
    webhook_timeout: std::time::Duration,
}

impl HttpsPartnerOutbound {
    /// Adaptor di atas pool aplikasi (konfigurasi rekanan, log galat) dengan keyring DEK untuk membuka rahasia
    /// penandatangan dan klien HTTPS keluar. Batas waktu: [`SYNC_CHECK_TIMEOUT`] dan [`WEBHOOK_TIMEOUT`].
    pub fn new(
        pool: PgPool,
        keyring: Option<Arc<dyn DataKeyring>>,
        http: Option<Arc<PartnerHttpClient>>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let source = Arc::new(DbEndpointSource {
            pool: pool.clone(),
            keyring,
        });
        Self {
            pool,
            source,
            http,
            clock,
            sync_timeout: SYNC_CHECK_TIMEOUT,
            webhook_timeout: WEBHOOK_TIMEOUT,
        }
    }

    #[cfg(test)]
    pub(super) fn with_source(
        pool: PgPool,
        source: Arc<dyn EndpointSource>,
        http: Arc<PartnerHttpClient>,
        clock: Arc<dyn Clock>,
        timeout: std::time::Duration,
    ) -> Self {
        Self {
            pool,
            source,
            http: Some(http),
            clock,
            sync_timeout: timeout,
            webhook_timeout: timeout,
        }
    }

    async fn post_signed(
        &self,
        partner_id: Uuid,
        kind: EndpointKind,
        idempotency_key: Uuid,
        correlation_id: CorrelationId,
        body: Vec<u8>,
        timeout: std::time::Duration,
    ) -> Result<super::outbound_http::HttpReply, OutboundError> {
        let Some(http) = self.http.as_ref() else {
            return Err(OutboundError::NotConfigured);
        };
        let ResolvedEndpoint { url, key } = self.source.resolve(partner_id, kind).await?;
        let timestamp = self.clock.now().unix_timestamp();
        let signature = signature_header(&key, timestamp, &body);
        let idem = idempotency_key.to_string();
        let corr = correlation_id.as_uuid().to_string();
        http.post(
            &url,
            &OutboundHeaders {
                idempotency_key: &idem,
                timestamp,
                signature: &signature,
                correlation_id: &corr,
            },
            body,
            timeout,
        )
        .await
    }

    async fn check(
        &self,
        partner_id: Uuid,
        request: &AvailabilityRequest,
        correlation_id: CorrelationId,
    ) -> Result<AvailabilityOutcome, OutboundError> {
        request.validate()?;
        let now = self.clock.now();
        let body = serde_json::to_vec(&CheckBody {
            event_id: request.request_id.to_string(),
            message_type: "availability_check",
            sent_at: rfc3339(now)?,
            data: CheckData {
                hold_until: rfc3339(request.hold_until)?,
                items: request.items.iter().map(CheckItemBody::from).collect(),
            },
        })
        .map_err(|_| OutboundError::Internal)?;
        let result = match self
            .post_signed(
                partner_id,
                EndpointKind::AvailabilityCheck,
                request.request_id,
                correlation_id,
                body,
                self.sync_timeout,
            )
            .await
        {
            Ok(reply) if reply.status == 200 => {
                parse_check_reply(partner_id, request, &reply.body, self.clock.now())
            }
            Ok(reply) => Err(OutboundError::InvalidResponse {
                status: Some(reply.status),
            }),
            Err(e) => Err(e),
        };
        if result.is_ok() {
            // US-1405 (A18.6): jawaban pemeriksaan sinkron yang sah = sinkron berhasil.
            monitoring::note_success(&self.pool, partner_id, self.clock.now()).await;
        }
        if let Err(e) = &result
            && !matches!(
                e,
                OutboundError::NotConfigured | OutboundError::InvalidRequest
            )
        {
            // Galat dicatat di luar jalur bisnis (tanpa isi pesan); gagal mencatat tidak mengubah jawaban KU-08.
            let logged = repo::log_outbound_error(
                &self.pool,
                &NewOutboundError {
                    created_at: self.clock.now(),
                    partner_id,
                    direction: "outbound_sync_check",
                    message_type: "availability_check",
                    error_code: error_code(e),
                    http_status: e.http_status().and_then(|s| i16::try_from(s).ok()),
                    detail: None,
                    correlation_id: correlation_id.as_uuid(),
                },
            )
            .await;
            if logged.is_err() {
                tracing::warn!("partner_sync_check_error_log_failed");
            }
            monitoring::note_failure(&self.pool, partner_id, self.clock.now()).await;
            tracing::warn!(%partner_id, outcome = e.attempt_outcome(), "partner_sync_check_failed");
        }
        result
    }

    async fn deliver(&self, d: &Delivery) -> Result<DeliveryReceipt, OutboundError> {
        let body = serde_json::to_vec(&WebhookBody {
            event_id: d.event_id.to_string(),
            message_type: d.message_type.as_str(),
            occurred_at: rfc3339(d.occurred_at)?,
            data: d.data.expose(),
        })
        .map_err(|_| OutboundError::Internal)?;
        let reply = self
            .post_signed(
                d.partner_id,
                EndpointKind::Webhook,
                d.event_id,
                d.correlation_id,
                body,
                self.webhook_timeout,
            )
            .await?;
        Ok(DeliveryReceipt {
            http_status: reply.status,
        })
    }
}

/// Membuka rahasia penandatangan klien (wadah `integration_client`, ADR-013).
async fn open_secret(
    conn: &mut PgConnection,
    keyring: &dyn DataKeyring,
    row: &OutboundConfigRow,
) -> Result<HmacSha256Key, OutboundError> {
    let record = crypto::load_data_key(conn, row.data_key_id)
        .await
        .map_err(|_| OutboundError::Internal)?
        .ok_or(OutboundError::Internal)?;
    let container = Container::new(ContainerType::IntegrationClient, row.integration_client_id);
    let dek = keyring
        .open_data_key(&record, container)
        .await
        .map_err(|_| OutboundError::Internal)?;
    let secret = dek
        .open(
            EncryptionContext::INTEGRATION_CLIENT_WEBHOOK_SIGNING_SECRET,
            row.integration_client_id,
            &row.secret_enc,
        )
        .map_err(|_| OutboundError::Internal)?;
    HmacSha256Key::new(secret.expose()).map_err(|_| OutboundError::Internal)
}

impl PartnerOutboundPort for HttpsPartnerOutbound {
    fn check_availability<'a>(
        &'a self,
        partner_id: Uuid,
        request: &'a AvailabilityRequest,
        correlation_id: CorrelationId,
    ) -> OutboundFuture<'a, AvailabilityOutcome> {
        Box::pin(self.check(partner_id, request, correlation_id))
    }

    fn send_order<'a>(&'a self, delivery: &'a Delivery) -> OutboundFuture<'a, DeliveryReceipt> {
        Box::pin(self.deliver(delivery))
    }

    fn send_cancellation<'a>(
        &'a self,
        delivery: &'a Delivery,
    ) -> OutboundFuture<'a, DeliveryReceipt> {
        Box::pin(self.deliver(delivery))
    }
}

// ------------------------------------------------------------------------------------------------ outbox

/// Pesan keluar baru dari modul pemilik pesanan.
#[derive(Debug, Clone)]
pub struct OutboundMessage<'a> {
    /// ID pesan unik (penolak duplikat di rekanan, US-1403 AC2). Pemanggil memakai ID yang stabil untuk kejadian yang
    /// sama, sehingga penulisan ulang tidak menggandakan pesan.
    pub event_id: Uuid,
    /// Rekanan tujuan (dari baris pesanan, bukan dari input pengguna).
    pub partner_id: Uuid,
    /// Jenis pesan.
    pub message_type: OutboundMessageType,
    /// Jenis entitas rujukan (`^[a-z][a-z0-9_]{0,63}$`, mis. `patient_order`).
    pub entity_type: &'a str,
    /// ID entitas rujukan; isi pesan disusun dari entitas ini saat pengiriman.
    pub entity_id: Uuid,
    /// Penahanan yang dirujuk pesan (bila ada); wajib milik `partner_id`.
    pub hold: Option<&'a PartnerHold>,
    /// Batas percobaan: jadwal mulai (RF-18) atau PB-06 (RF-08), ADR-014 butir 4.
    pub deadline_at: Option<OffsetDateTime>,
    /// ID korelasi permintaan asal.
    pub correlation_id: CorrelationId,
}

fn valid_code(raw: &str) -> bool {
    let mut b = raw.bytes();
    matches!(b.next(), Some(c) if c.is_ascii_lowercase())
        && raw.len() <= 64
        && b.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// Menulis pesan ke outbox di transaksi pemanggil. Rekanan tanpa URL webhook aktif atau klien integrasi aktif →
/// [`OutboundError::NotConfigured`] tanpa menulis apa pun (KU-08 di pemanggil). Penahanan rekanan lain →
/// [`OutboundError::HoldPartnerMismatch`].
pub async fn enqueue_partner_message(
    conn: &mut PgConnection,
    msg: &OutboundMessage<'_>,
    now: OffsetDateTime,
) -> Result<(), OutboundError> {
    if msg.hold.is_some_and(|h| h.partner_id() != msg.partner_id) {
        return Err(OutboundError::HoldPartnerMismatch);
    }
    if !valid_code(msg.entity_type) {
        return Err(OutboundError::InvalidRequest);
    }
    let configured = repo::configured_partners(
        conn,
        std::slice::from_ref(&msg.partner_id),
        EndpointKind::Webhook,
    )
    .await
    .map_err(|_| OutboundError::Internal)?;
    if !configured.contains(&msg.partner_id) {
        return Err(OutboundError::NotConfigured);
    }
    platform::enqueue_integration_message(
        conn,
        &platform::NewIntegrationMessage {
            event_id: msg.event_id,
            partner_id: msg.partner_id,
            message_type: msg.message_type.as_str(),
            entity_type: msg.entity_type,
            entity_id: msg.entity_id,
            deadline_at: msg.deadline_at,
            correlation_id: msg.correlation_id,
            now,
        },
    )
    .await
    .map(|_| ())
    .map_err(|_| OutboundError::Internal)
}

/// Rekanan di antara `partner_ids` yang pesannya ditulis ke outbox oleh [`enqueue_partner_message`] (URL webhook aktif
/// dan klien integrasi aktif; predikat yang sama, jadi tidak pernah menyimpang). Rekanan lain dijawab
/// [`OutboundError::NotConfigured`] oleh `enqueue_partner_message`. Hanya baca, satu query.
pub async fn partners_with_outbound_config(
    pool: &PgPool,
    partner_ids: &[Uuid],
) -> Result<std::collections::HashSet<Uuid>, OutboundError> {
    if partner_ids.is_empty() {
        return Ok(std::collections::HashSet::new());
    }
    let mut conn = pool.acquire().await.map_err(|_| OutboundError::Internal)?;
    repo::configured_partners(&mut conn, partner_ids, EndpointKind::Webhook)
        .await
        .map(|ids| ids.into_iter().collect())
        .map_err(|_| OutboundError::Internal)
}

/// Pesan antre yang isinya perlu disusun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessage {
    /// ID pesan.
    pub event_id: Uuid,
    /// Rekanan tujuan.
    pub partner_id: Uuid,
    /// Jenis pesan.
    pub message_type: OutboundMessageType,
    /// Jenis entitas rujukan.
    pub entity_type: String,
    /// ID entitas rujukan.
    pub entity_id: Uuid,
}

/// Pengungkapan data pribadi oleh satu pesan (E-17: jenis data dan tujuan, tanpa isi; ADR-014 butir 9).
#[derive(Debug, Clone)]
pub struct ComposedDisclosure {
    /// Kebijakan objek audit entitas rujukan.
    pub object: &'static ObjectPolicy,
    /// Jenis data pribadi yang dimuat (kode).
    pub data_categories: Vec<Code>,
    /// Subjek data.
    pub subjects: Vec<Subject>,
}

/// Isi pesan yang disusun saat pengiriman.
pub struct ComposedMessage {
    /// Objek `data` pesan.
    pub data: Sensitive<Value>,
    /// `None` bila pesan tanpa data pribadi.
    pub disclosure: Option<ComposedDisclosure>,
}

/// Galat penyusun isi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeError {
    /// Sementara (database); dicoba lagi.
    Unavailable,
    /// Entitas tidak lagi boleh dikirim (mis. dihapus); pesan dihentikan (`abandoned`).
    Gone,
}

/// Future penyusun isi.
pub type ComposeFuture<'a> =
    Pin<Box<dyn Future<Output = Result<ComposedMessage, ComposeError>> + Send + 'a>>;

/// Penyusun isi pesan per jenis pesan, disediakan modul pemilik entitas (US-402: data penerima minimal L-08).
pub trait OutboundComposer: Send + Sync {
    /// Menyusun `data` untuk `message` dari entitas rujukannya.
    fn compose<'a>(&'a self, pool: &'a PgPool, message: &'a QueuedMessage) -> ComposeFuture<'a>;
}

/// Pengaturan pekerja outbox.
#[derive(Debug, Clone, Copy)]
pub struct DeliverySettings {
    /// Jumlah pesan per putaran.
    pub batch: i64,
    /// Masa sewa satu pesan (lebih panjang dari batas waktu webhook).
    pub lease: time::Duration,
    /// Jeda percobaan ulang (ADR-014 butir 4: 1, 2, 4, ... menit, maksimal 30 menit).
    pub backoff: platform_jobs::Backoff,
}

impl DeliverySettings {
    /// Pengaturan ADR-014 butir 4: jeda 1 menit berlipat sampai 30 menit; sewa 2 menit; 20 pesan per putaran (angka
    /// teknis).
    pub fn adr_014() -> Result<Self, OutboundError> {
        Ok(Self {
            batch: 20,
            lease: time::Duration::minutes(2),
            backoff: platform_jobs::Backoff::new(
                time::Duration::minutes(1),
                time::Duration::minutes(30),
            )
            .map_err(|_| OutboundError::Internal)?,
        })
    }
}

/// Ringkasan satu putaran.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeliveryReport {
    /// Diterima rekanan.
    pub delivered: usize,
    /// Gagal, dijadwalkan ulang.
    pub retried: usize,
    /// Dihentikan (batas lewat, jenis tidak dikenal, entitas hilang).
    pub abandoned: usize,
}

/// Pekerja outbox integrasi keluar.
pub struct DeliveryWorker {
    pool: PgPool,
    clock: Arc<dyn Clock>,
    port: Arc<dyn PartnerOutboundPort>,
    composer: Arc<dyn OutboundComposer>,
    settings: DeliverySettings,
}

enum Step {
    Delivered,
    Retried,
    Abandoned,
}

impl DeliveryWorker {
    /// Pekerja dengan port keluar dan penyusun isi.
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        port: Arc<dyn PartnerOutboundPort>,
        composer: Arc<dyn OutboundComposer>,
        settings: DeliverySettings,
    ) -> Self {
        Self {
            pool,
            clock,
            port,
            composer,
            settings,
        }
    }

    /// Satu putaran: ambil pesan jatuh tempo, proses satu per satu.
    pub async fn run_once(&self) -> Result<DeliveryReport, OutboundError> {
        let claimed = platform::claim_integration_messages(
            &self.pool,
            self.clock.now(),
            self.settings.lease,
            self.settings.batch,
        )
        .await
        .map_err(|_| OutboundError::Internal)?;
        let mut report = DeliveryReport::default();
        for m in claimed {
            match self.process(&m).await {
                Ok(Step::Delivered) => report.delivered += 1,
                Ok(Step::Retried) => report.retried += 1,
                Ok(Step::Abandoned) => report.abandoned += 1,
                // Sewa habis sendiri; pesan diambil lagi pada putaran berikutnya.
                Err(_) => tracing::error!(event_id = %m.event_id, "partner_delivery_record_failed"),
            }
        }
        Ok(report)
    }

    /// Putaran terus-menerus dengan jeda `poll` saat antrean kosong atau galat.
    pub async fn run(self, poll: std::time::Duration) {
        loop {
            match self.run_once().await {
                Ok(r) if r.delivered + r.retried + r.abandoned > 0 => continue,
                Ok(_) => {}
                Err(_) => tracing::error!("partner_delivery_claim_failed"),
            }
            tokio::time::sleep(poll).await;
        }
    }

    async fn abandon(
        &self,
        m: &platform::ClaimedIntegrationMessage,
    ) -> Result<Step, OutboundError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| OutboundError::Internal)?;
        platform::finish_integration_message(
            &mut conn,
            m.id,
            m.attempt_count,
            platform::IntegrationMessageFinal::Abandoned,
            self.clock.now(),
        )
        .await
        .map_err(|_| OutboundError::Internal)?;
        tracing::warn!(event_id = %m.event_id, partner_id = %m.partner_id, "partner_delivery_abandoned");
        Ok(Step::Abandoned)
    }

    async fn process(
        &self,
        m: &platform::ClaimedIntegrationMessage,
    ) -> Result<Step, OutboundError> {
        let now = self.clock.now();
        let Some(kind) = OutboundMessageType::parse(&m.message_type) else {
            return self.abandon(m).await;
        };
        if m.deadline_at.is_some_and(|d| d <= now) {
            return self.abandon(m).await;
        }
        let queued = QueuedMessage {
            event_id: m.event_id,
            partner_id: m.partner_id,
            message_type: kind,
            entity_type: m.entity_type.clone(),
            entity_id: m.entity_id,
        };
        let composed = match self.composer.compose(&self.pool, &queued).await {
            Ok(c) => c,
            Err(ComposeError::Gone) => return self.abandon(m).await,
            Err(ComposeError::Unavailable) => {
                return self
                    .record(m, kind, None, Err(OutboundError::Internal))
                    .await;
            }
        };
        let correlation_id = CorrelationId::parse(&m.correlation_id.to_string())
            .unwrap_or_else(|_| CorrelationId::new());
        let delivery = Delivery {
            event_id: m.event_id,
            partner_id: m.partner_id,
            message_type: kind,
            occurred_at: m.created_at,
            attempt_no: m.attempt_count,
            correlation_id,
            data: composed.data,
        };
        let result = match kind {
            OutboundMessageType::OrderPaid
            | OutboundMessageType::OrderScheduled
            | OutboundMessageType::OrderRescheduled => self.port.send_order(&delivery).await,
            OutboundMessageType::OrderCancelled => self.port.send_cancellation(&delivery).await,
        };
        self.record(m, kind, composed.disclosure, result).await
    }

    /// Mencatat hasil satu percobaan dalam satu transaksi: baris percobaan, status/jadwal outbox, log galat, dan E-17
    /// bila permintaan mungkin sudah membawa data pribadi ke rekanan.
    async fn record(
        &self,
        m: &platform::ClaimedIntegrationMessage,
        kind: OutboundMessageType,
        disclosure: Option<ComposedDisclosure>,
        result: Result<DeliveryReceipt, OutboundError>,
    ) -> Result<Step, OutboundError> {
        let now = self.clock.now();
        let (outcome, http_status, transmitted) = match &result {
            Ok(r) => ("delivered", Some(r.http_status), true),
            Err(e) => (e.attempt_outcome(), e.http_status(), e.transmitted()),
        };
        let next_at = now + self.settings.backoff.delay_after(m.attempt_count);
        let input = AttemptRecord {
            now,
            m: m.clone(),
            kind,
            outcome,
            http_status: http_status.and_then(|s| i16::try_from(s).ok()),
            error: result.err(),
            next_at,
        };
        match disclosure.filter(|d| transmitted && !d.data_categories.is_empty()) {
            None => {
                let mut tx = self
                    .pool
                    .begin()
                    .await
                    .map_err(|_| OutboundError::Internal)?;
                let step = apply_attempt(&mut tx, &input).await?;
                tx.commit().await.map_err(|_| OutboundError::Internal)?;
                Ok(step)
            }
            Some(d) => {
                let ctx = AuditContext::new(
                    CorrelationId::parse(&m.correlation_id.to_string())
                        .unwrap_or_else(|_| CorrelationId::new()),
                    Source::component(SourceComponent::Worker),
                );
                let action =
                    Code::new("partner_message_sent").map_err(|_| OutboundError::Internal)?;
                let recipient = Code::new("partner_system").map_err(|_| OutboundError::Internal)?;
                let audit_outcome = match outcome {
                    "delivered" => Outcome::success(),
                    other => {
                        Outcome::failure(Code::new(other).map_err(|_| OutboundError::Internal)?)
                    }
                };
                let mut event = AuditEvent::new(
                    EventCode::E17,
                    action,
                    Actor::system(),
                    ObjectRef::with_uuid(d.object, m.entity_id),
                )
                .tenant(m.partner_id)
                .outcome(audit_outcome)
                .context(&ctx)
                .disclosure(Disclosure::new(recipient, d.data_categories));
                for s in d.subjects {
                    event = event.subject(s);
                }
                audit::in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
                    Box::pin(async move {
                        let step = apply_attempt(conn, &input).await?;
                        Ok::<_, OutboundError>((step, vec![event]))
                    })
                })
                .await
                .map_err(|_| OutboundError::Internal)
            }
        }
    }
}

/// Hasil satu percobaan yang dicatat [`apply_attempt`].
struct AttemptRecord {
    now: OffsetDateTime,
    m: platform::ClaimedIntegrationMessage,
    kind: OutboundMessageType,
    outcome: &'static str,
    http_status: Option<i16>,
    error: Option<OutboundError>,
    next_at: OffsetDateTime,
}

/// Baris percobaan (A18.5), lalu: gagal = log galat (A18.4) + jadwal ulang; diterima = `delivered`. Semua di
/// transaksi pemanggil, dipagari sewa (`attempt_count`).
async fn apply_attempt(conn: &mut PgConnection, r: &AttemptRecord) -> Result<Step, OutboundError> {
    let internal = |_| OutboundError::Internal;
    repo::insert_attempt(
        conn,
        &NewAttempt {
            created_at: r.now,
            event_id: r.m.event_id,
            partner_id: r.m.partner_id,
            message_type: r.kind.as_str(),
            attempt_no: r.m.attempt_count.max(1),
            outcome: r.outcome,
            http_status: r.http_status,
        },
    )
    .await
    .map_err(internal)?;
    if let Some(e) = &r.error {
        repo::insert_outbound_error(
            conn,
            &NewOutboundError {
                created_at: r.now,
                partner_id: r.m.partner_id,
                direction: "outbound_webhook",
                message_type: r.kind.as_str(),
                error_code: error_code(e),
                http_status: r.http_status,
                detail: None,
                correlation_id: r.m.correlation_id,
            },
        )
        .await
        .map_err(internal)?;
        // US-1405 (A18.6): webhook gagal = pesan gagal untuk kesehatan integrasi, satu transaksi dengan log galatnya.
        health_repo::record_failure(conn, r.m.partner_id, r.now)
            .await
            .map_err(|_| OutboundError::Internal)?;
        platform::reschedule_integration_message(conn, r.m.id, r.m.attempt_count, r.next_at, r.now)
            .await
            .map_err(|_| OutboundError::Internal)?;
        Ok(Step::Retried)
    } else {
        health_repo::record_success(conn, r.m.partner_id, r.now)
            .await
            .map_err(|_| OutboundError::Internal)?;
        platform::finish_integration_message(
            conn,
            r.m.id,
            r.m.attempt_count,
            platform::IntegrationMessageFinal::Delivered,
            r.now,
        )
        .await
        .map_err(|_| OutboundError::Internal)?;
        Ok(Step::Delivered)
    }
}

/// Penyusun isi yang meneruskan setiap pesan ke penyusun modul pemilik entitasnya menurut `entity_type`, sehingga satu
/// [`DeliveryWorker`] melayani pesan semua modul (mis. `corporate_order` dan `patient_order`; pemasangan di proses
/// worker TD-732). Jenis entitas tanpa penyusun = [`ComposeError::Gone`] (pesan dihentikan, tidak pernah dikirim).
#[derive(Default)]
pub struct ComposerByEntity {
    routes: Vec<(&'static str, Arc<dyn OutboundComposer>)>,
}

impl ComposerByEntity {
    /// Penyusun tanpa rute.
    pub fn new() -> Self {
        Self::default()
    }

    /// Menambah penyusun untuk `entity_type`. Rute pertama untuk jenis yang sama yang dipakai.
    #[must_use]
    pub fn for_entity(
        mut self,
        entity_type: &'static str,
        composer: Arc<dyn OutboundComposer>,
    ) -> Self {
        self.routes.push((entity_type, composer));
        self
    }
}

impl OutboundComposer for ComposerByEntity {
    fn compose<'a>(&'a self, pool: &'a PgPool, message: &'a QueuedMessage) -> ComposeFuture<'a> {
        match self
            .routes
            .iter()
            .find(|(entity, _)| *entity == message.entity_type)
        {
            Some((_, composer)) => composer.compose(pool, message),
            None => Box::pin(async { Err(ComposeError::Gone) }),
        }
    }
}

#[cfg(test)]
mod composer_by_entity_tests {
    use super::*;

    /// Penyusun uji yang menandai dirinya di `data`.
    struct Marker(&'static str);

    impl OutboundComposer for Marker {
        fn compose<'a>(&'a self, _pool: &'a PgPool, _m: &'a QueuedMessage) -> ComposeFuture<'a> {
            let tag = self.0;
            Box::pin(async move {
                Ok(ComposedMessage {
                    data: Sensitive::new(serde_json::json!({ "by": tag })),
                    disclosure: None,
                })
            })
        }
    }

    fn message(entity_type: &str) -> QueuedMessage {
        QueuedMessage {
            event_id: foundation::new_id(),
            partner_id: foundation::new_id(),
            message_type: OutboundMessageType::OrderPaid,
            entity_type: entity_type.into(),
            entity_id: foundation::new_id(),
        }
    }

    // trace: TD-749 butir a / TD-732 (satu pekerja outbox untuk pesan korporat dan pasien; entitas tak dikenal tidak
    // pernah dikirim)
    #[tokio::test]
    async fn messages_go_to_the_composer_of_their_entity_and_unknown_entities_are_dropped() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(std::time::Duration::from_millis(50))
            .connect_lazy("postgres://uji@127.0.0.1:1/uji")
            .unwrap();
        let composer = ComposerByEntity::new()
            .for_entity("corporate_order", Arc::new(Marker("corporate")))
            .for_entity("patient_order", Arc::new(Marker("patient")))
            .for_entity("patient_order", Arc::new(Marker("shadowed")));
        for (entity, tag) in [
            ("corporate_order", "corporate"),
            ("patient_order", "patient"),
        ] {
            let got = composer
                .compose(&pool, &message(entity))
                .await
                .ok()
                .unwrap();
            assert_eq!(got.data.expose()["by"], tag);
        }
        for entity in ["home_visit", "", "PATIENT_ORDER"] {
            assert_eq!(
                composer.compose(&pool, &message(entity)).await.err(),
                Some(ComposeError::Gone)
            );
        }
        assert_eq!(
            ComposerByEntity::new()
                .compose(&pool, &message("patient_order"))
                .await
                .err(),
            Some(ComposeError::Gone)
        );
    }
}

#[cfg(test)]
#[path = "../../../../../crates/smtp-submit/tests/common/mod.rs"]
mod smtp_pki;

#[cfg(test)]
mod tests {
    //! Adaptor HTTPS produksi ([`HttpsPartnerOutbound`] + [`PartnerHttpClient`]) melawan server rekanan tiruan ber-TLS
    //! di 127.0.0.1 (CA uji dibangkitkan openssl saat test, `smtp_pki::TestPki`). Pembuka koneksi uji mengarahkan nama
    //! host ke server tiruan; hanya ada di build test. Pencegahan SSRF diuji dengan pembuka koneksi produksi.
    use super::smtp_pki::TestPki;
    use super::*;
    use crate::modules::integration_gateway::outbound::{
        CheckItem, HEADER_IDEMPOTENCY_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP, verify_signature,
    };
    use crate::modules::integration_gateway::outbound_http::{DialFuture, Dialer, PublicDialer};
    use envelope::ApiError as _;
    use foundation::SystemClock;
    use std::collections::HashMap;
    use std::net::SocketAddr;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    const HOST: &str = "rekanan.uji.invalid";

    /// Pembuka koneksi uji: semua nama host ke satu alamat lokal (tanpa pemeriksaan SSRF; hanya build test).
    struct FixedDialer(SocketAddr);

    impl Dialer for FixedDialer {
        fn dial<'a>(&'a self, _host: &'a str, _port: u16) -> DialFuture<'a> {
            Box::pin(async move {
                TcpStream::connect(self.0)
                    .await
                    .map_err(|_| OutboundError::Unreachable)
            })
        }
    }

    struct FixedSource {
        url: String,
        secret: [u8; 32],
    }

    impl EndpointSource for FixedSource {
        fn resolve(&self, _partner_id: Uuid, _kind: EndpointKind) -> ResolveFuture<'_> {
            Box::pin(async move {
                Ok(ResolvedEndpoint {
                    url: parse_endpoint_url(&self.url)?,
                    key: HmacSha256Key::new(&self.secret).map_err(|_| OutboundError::Internal)?,
                })
            })
        }
    }

    /// Permintaan yang diterima server tiruan.
    #[derive(Debug, Clone)]
    struct Seen {
        head: HashMap<String, String>,
        body: Vec<u8>,
    }

    #[derive(Clone)]
    struct Reply {
        status: &'static str,
        extra: &'static str,
        body: Vec<u8>,
        delay: Duration,
    }

    fn ok(body: &str) -> Reply {
        Reply {
            status: "200 OK",
            extra: "",
            body: body.as_bytes().to_vec(),
            delay: Duration::ZERO,
        }
    }

    struct Server {
        addr: SocketAddr,
        seen: Arc<Mutex<Vec<Seen>>>,
    }

    async fn read_request<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> Option<Seen> {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            let n = s.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i + 4;
            }
        };
        let head_text = String::from_utf8_lossy(&buf[..head_end]).to_string();
        let mut head = HashMap::new();
        for line in head_text.lines().skip(1) {
            if let Some((k, v)) = line.split_once(':') {
                head.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
            }
        }
        let len: usize = head
            .get("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        while buf.len() < head_end + len {
            let n = s.read(&mut chunk).await.ok()?;
            if n == 0 {
                return None;
            }
            buf.extend_from_slice(&chunk[..n]);
        }
        Some(Seen {
            head,
            body: buf[head_end..head_end + len].to_vec(),
        })
    }

    async fn server(pki: &TestPki, reply: Reply) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = pki.acceptor();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                let log = Arc::clone(&log);
                let reply = reply.clone();
                tokio::spawn(async move {
                    let Ok(mut tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let Some(req) = read_request(&mut tls).await else {
                        return;
                    };
                    log.lock().unwrap().push(req);
                    tokio::time::sleep(reply.delay).await;
                    let resp = format!(
                        "HTTP/1.1 {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n{}connection: close\r\n\r\n",
                        reply.status,
                        reply.body.len(),
                        reply.extra
                    );
                    let _ = tls.write_all(resp.as_bytes()).await;
                    let _ = tls.write_all(&reply.body).await;
                    let _ = tls.shutdown().await;
                });
            }
        });
        Server { addr, seen }
    }

    fn unused_pool() -> PgPool {
        sqlx::postgres::PgPoolOptions::new()
            .acquire_timeout(Duration::from_millis(50))
            .connect_lazy("postgres://uji@127.0.0.1:1/uji")
            .unwrap()
    }

    fn secret() -> [u8; 32] {
        let mut k = [0u8; 32];
        crypto::fill_random(&mut k).unwrap();
        k
    }

    fn adapter(
        pki: &TestPki,
        dialer: Arc<dyn Dialer>,
        url: &str,
        secret: [u8; 32],
        timeout: Duration,
    ) -> HttpsPartnerOutbound {
        let http = PartnerHttpClient::with_roots_file(&pki.ca, dialer).unwrap();
        HttpsPartnerOutbound::with_source(
            unused_pool(),
            Arc::new(FixedSource {
                url: url.to_string(),
                secret,
            }),
            Arc::new(http),
            Arc::new(SystemClock),
            timeout,
        )
    }

    fn request() -> AvailabilityRequest {
        AvailabilityRequest {
            request_id: foundation::new_id(),
            hold_until: SystemClock.now() + time::Duration::minutes(30),
            items: vec![CheckItem::Slot {
                service_external_id: "svc-umum".into(),
                slot_external_id: "slot-0900".into(),
            }],
        }
    }

    fn held_reply() -> String {
        let until = (SystemClock.now() + time::Duration::minutes(31))
            .format(&time::format_description::well_known::Rfc3339)
            .unwrap();
        format!(
            r#"{{"available":true,"hold_id":"HOLD-77","hold_expires_at":"{until}","items":[{{"available":true,"unit_price_idr":175000}}]}}"#
        )
    }

    fn pki() -> TestPki {
        TestPki::generate(&format!("DNS:{HOST}"))
    }

    #[tokio::test]
    async fn availability_check_is_signed_and_the_hold_is_bound_to_the_partner() {
        let pki = pki();
        let srv = server(&pki, ok(&held_reply())).await;
        let key = secret();
        let a = adapter(
            &pki,
            Arc::new(FixedDialer(srv.addr)),
            &format!("https://{HOST}/rs/cek?v=1"),
            key,
            Duration::from_secs(5),
        );
        let partner = foundation::new_id();
        let req = request();
        let corr = CorrelationId::new();
        let out = a.check_availability(partner, &req, corr).await.unwrap();
        let AvailabilityOutcome::Held { hold, quotes } = out else {
            panic!("harus ditahan");
        };
        assert_eq!((hold.partner_id(), hold.hold_id()), (partner, "HOLD-77"));
        assert_eq!(quotes[0].unit_price_idr, Some(175_000));

        let seen = srv.seen.lock().unwrap().clone();
        assert_eq!(
            seen.len(),
            1,
            "tanpa percobaan ulang di dalam permintaan pasien"
        );
        let s = &seen[0];
        assert_eq!(s.head["host"], HOST);
        assert_eq!(s.head["content-type"], "application/json");
        assert_eq!(s.head[HEADER_IDEMPOTENCY_KEY], req.request_id.to_string());
        assert_eq!(s.head["x-correlation-id"], corr.as_uuid().to_string());
        // Tanda tangan sah dengan rahasia rekanan, dan tidak sah dengan rahasia lain.
        let k = HmacSha256Key::new(&key).unwrap();
        let ts = &s.head[HEADER_TIMESTAMP];
        let sig = &s.head[HEADER_SIGNATURE];
        assert_eq!(
            verify_signature(&k, ts, sig, &s.body, SystemClock.now()),
            Ok(())
        );
        let other = HmacSha256Key::new(&secret()).unwrap();
        assert!(verify_signature(&other, ts, sig, &s.body, SystemClock.now()).is_err());
        let mut tampered = s.body.clone();
        tampered.push(b' ');
        assert!(verify_signature(&k, ts, sig, &tampered, SystemClock.now()).is_err());
        let body: Value = serde_json::from_slice(&s.body).unwrap();
        assert_eq!(body["event_id"], req.request_id.to_string());
        assert_eq!(body["message_type"], "availability_check");
        assert_eq!(body["data"]["items"][0]["item_type"], "slot");
        assert_eq!(body["data"]["items"][0]["slot_external_id"], "slot-0900");
        assert!(body["data"].get("partner_id").is_none());
    }

    #[tokio::test]
    async fn timeout_partner_errors_redirects_and_bad_bodies_are_ku08() {
        let pki = pki();
        let partner = foundation::new_id();
        let cases: Vec<(Reply, OutboundError)> = vec![
            (
                Reply {
                    delay: Duration::from_secs(3),
                    ..ok(&held_reply())
                },
                OutboundError::Timeout { transmitted: true },
            ),
            (
                Reply {
                    status: "500 Internal Server Error",
                    ..ok("{}")
                },
                OutboundError::Rejected { status: 500 },
            ),
            (
                Reply {
                    status: "302 Found",
                    extra: "location: https://169.254.169.254/latest/meta-data/\r\n",
                    ..ok("")
                },
                OutboundError::Rejected { status: 302 },
            ),
            (
                ok("bukan json"),
                OutboundError::InvalidResponse { status: Some(200) },
            ),
            (
                Reply {
                    status: "202 Accepted",
                    ..ok(&held_reply())
                },
                OutboundError::InvalidResponse { status: Some(202) },
            ),
            (
                ok(&" ".repeat(MAX_RESPONSE_PROBE)),
                OutboundError::InvalidResponse { status: Some(200) },
            ),
        ];
        for (reply, expected) in cases {
            let srv = server(&pki, reply).await;
            let a = adapter(
                &pki,
                Arc::new(FixedDialer(srv.addr)),
                &format!("https://{HOST}/cek"),
                secret(),
                Duration::from_millis(800),
            );
            let got = a
                .check_availability(partner, &request(), CorrelationId::new())
                .await;
            assert_eq!(got, Err(expected));
            assert_eq!(srv.seen.lock().unwrap().len(), 1, "redirect tidak diikuti");
        }
        assert_eq!(
            OutboundError::Timeout { transmitted: true }
                .response_code()
                .as_str(),
            "4001"
        );
    }

    const MAX_RESPONSE_PROBE: usize =
        crate::modules::integration_gateway::outbound::MAX_PARTNER_RESPONSE_BYTES + 1;

    #[tokio::test]
    async fn a_certificate_from_an_untrusted_ca_is_refused() {
        let pki = pki();
        let other = pki_other();
        let srv = server(&other, ok(&held_reply())).await;
        let a = adapter(
            &pki,
            Arc::new(FixedDialer(srv.addr)),
            &format!("https://{HOST}/cek"),
            secret(),
            Duration::from_secs(2),
        );
        assert_eq!(
            a.check_availability(foundation::new_id(), &request(), CorrelationId::new())
                .await,
            Err(OutboundError::Unreachable)
        );
        assert!(srv.seen.lock().unwrap().is_empty());
    }

    fn pki_other() -> TestPki {
        TestPki::generate(&format!("DNS:{HOST}"))
    }

    fn delivery(event_id: Uuid) -> Delivery {
        Delivery {
            event_id,
            partner_id: foundation::new_id(),
            message_type: OutboundMessageType::OrderCancelled,
            occurred_at: SystemClock.now(),
            attempt_no: 1,
            correlation_id: CorrelationId::new(),
            data: Sensitive::new(
                serde_json::json!({"order_ref": "uji-1", "reason_code": "patient_cancelled"}),
            ),
        }
    }

    // trace: TD-1320 (pesan "pesanan terbayar" pasien dari pekerja outbox ke webhook rekanan bertanda tangan HMAC
    // rahasia rekanan itu), US-402 AC2, ADR-014 butir 3, KEPUTUSAN-2400 (bentuk `data` pendaftaran klinik/lab)
    #[tokio::test]
    async fn patient_paid_order_webhook_is_signed_with_the_partner_secret() {
        let pki = pki();
        let srv = server(&pki, ok("")).await;
        let key = secret();
        let a = adapter(
            &pki,
            Arc::new(FixedDialer(srv.addr)),
            &format!("https://{HOST}/rs/webhook"),
            key,
            Duration::from_secs(5),
        );
        let data = serde_json::json!({
            "order_kind": "clinic_registration",
            "order_number": "RS-261223-UJI001",
            "service_external_id": "svc-uji",
            "service_name": "Pemeriksaan umum",
            "slot_external_id": "slot-uji",
            "hold_id": "H-1",
            "schedule": {
                "starts_at": "2027-03-01T01:00:00Z",
                "ends_at": "2027-03-01T01:30:00Z",
                "time_zone": "Asia/Makassar"
            },
            "payment_status": "paid",
            "paid_at": "2027-02-27T03:00:00Z"
        });
        let d = Delivery {
            message_type: OutboundMessageType::OrderPaid,
            data: Sensitive::new(data.clone()),
            ..delivery(foundation::new_id())
        };
        assert_eq!(
            a.send_order(&d).await,
            Ok(DeliveryReceipt { http_status: 200 })
        );
        let seen = srv.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 1);
        let s = &seen[0];
        assert_eq!(s.head[HEADER_IDEMPOTENCY_KEY], d.event_id.to_string());
        let body: Value = serde_json::from_slice(&s.body).unwrap();
        assert_eq!(body["event_id"], d.event_id.to_string());
        assert_eq!(body["message_type"], "order_paid");
        assert_eq!(body["data"], data);
        let k = HmacSha256Key::new(&key).unwrap();
        let (ts, sig) = (&s.head[HEADER_TIMESTAMP], &s.head[HEADER_SIGNATURE]);
        assert_eq!(
            verify_signature(&k, ts, sig, &s.body, SystemClock.now()),
            Ok(())
        );
        // Rahasia rekanan lain tidak memverifikasi tanda tangan ini.
        let other = HmacSha256Key::new(&secret()).unwrap();
        assert!(verify_signature(&other, ts, sig, &s.body, SystemClock.now()).is_err());
    }

    #[tokio::test]
    async fn webhook_resends_carry_the_same_event_id_with_a_fresh_signature() {
        let pki = pki();
        let srv = server(&pki, ok("")).await;
        let key = secret();
        let a = adapter(
            &pki,
            Arc::new(FixedDialer(srv.addr)),
            &format!("https://{HOST}/webhook"),
            key,
            Duration::from_secs(5),
        );
        let d = delivery(foundation::new_id());
        assert_eq!(
            a.send_cancellation(&d).await,
            Ok(DeliveryReceipt { http_status: 200 })
        );
        assert_eq!(
            a.send_cancellation(&d).await,
            Ok(DeliveryReceipt { http_status: 200 })
        );
        let seen = srv.seen.lock().unwrap().clone();
        assert_eq!(seen.len(), 2);
        let k = HmacSha256Key::new(&key).unwrap();
        for s in &seen {
            assert_eq!(s.head[HEADER_IDEMPOTENCY_KEY], d.event_id.to_string());
            let body: Value = serde_json::from_slice(&s.body).unwrap();
            assert_eq!(body["event_id"], d.event_id.to_string());
            assert_eq!(body["message_type"], "order_cancelled");
            assert_eq!(body["data"]["reason_code"], "patient_cancelled");
            assert_eq!(
                verify_signature(
                    &k,
                    &s.head[HEADER_TIMESTAMP],
                    &s.head[HEADER_SIGNATURE],
                    &s.body,
                    SystemClock.now()
                ),
                Ok(())
            );
        }
    }

    /// Pendengar lokal yang menghitung koneksi masuk (pembuktian bahwa tidak ada koneksi dibuka).
    async fn counting_listener() -> (u16, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let count = Arc::new(AtomicUsize::new(0));
        let c = Arc::clone(&count);
        tokio::spawn(async move {
            while listener.accept().await.is_ok() {
                c.fetch_add(1, Ordering::SeqCst);
            }
        });
        (port, count)
    }

    #[tokio::test]
    async fn the_production_dialer_refuses_loopback_private_link_local_and_metadata_addresses() {
        let (port, count) = counting_listener().await;
        for host in [
            "127.0.0.1",
            "localhost",
            "::1",
            "0.0.0.0",
            "169.254.169.254",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "100.100.100.200",
            "fd00:ec2::254",
        ] {
            assert_eq!(
                PublicDialer.dial(host, port).await.err(),
                Some(OutboundError::EgressRefused),
                "{host}"
            );
        }
        // Lewat adaptor lengkap: URL ke 127.0.0.1 ditolak sebelum koneksi.
        let pki = pki();
        let a = adapter(
            &pki,
            Arc::new(PublicDialer),
            &format!("https://127.0.0.1:{port}/cek"),
            secret(),
            Duration::from_secs(2),
        );
        assert_eq!(
            a.check_availability(foundation::new_id(), &request(), CorrelationId::new())
                .await,
            Err(OutboundError::EgressRefused)
        );
        let w = adapter(
            &pki,
            Arc::new(PublicDialer),
            "https://169.254.169.254/latest/meta-data/",
            secret(),
            Duration::from_secs(2),
        );
        assert_eq!(
            w.send_order(&delivery(foundation::new_id())).await,
            Err(OutboundError::EgressRefused)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(
            count.load(Ordering::SeqCst),
            0,
            "tidak ada koneksi ke alamat lokal"
        );
    }

    #[tokio::test]
    async fn invalid_requests_are_refused_before_any_connection() {
        let (port, count) = counting_listener().await;
        let pki = pki();
        let a = adapter(
            &pki,
            Arc::new(FixedDialer(SocketAddr::from(([127, 0, 0, 1], port)))),
            &format!("https://{HOST}/cek"),
            secret(),
            Duration::from_secs(2),
        );
        let mut req = request();
        req.items.clear();
        assert_eq!(
            a.check_availability(foundation::new_id(), &req, CorrelationId::new())
                .await,
            Err(OutboundError::InvalidRequest)
        );
        assert_eq!(count.load(Ordering::SeqCst), 0);
    }
}
