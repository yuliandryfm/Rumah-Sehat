//! Antarmuka publik modul `integration_gateway` (coding-standards §1.3): pembaca klien integrasi untuk penegak `authz`
//! dan dependensi rute Partner Integration API untuk penyambung aplikasi.

use super::outbound_http::resolve_public;
use super::repo;
use crate::modules::catalog::api as catalog;
use crate::rate_limit::{RateBudget, RateLimiter};
use authz::{
    IntegrationClientFuture, IntegrationClientRecord, IntegrationClientResolver, ResolveError,
};
use foundation::Uuid;
use sqlx::PgPool;
use std::time::Duration;

pub use super::monitoring::{
    DISRUPTED_AFTER, DisruptedPartnerStats, HealthSweepReport, HealthSweepSettings,
    MonitoringError, run_integration_health_sweep, sweep_integration_health,
};
pub use super::outbound::{
    AvailabilityOutcome, AvailabilityRequest, CheckItem, Delivery, DeliveryReceipt, EndpointUrl,
    HEADER_CORRELATION_ID, HEADER_IDEMPOTENCY_KEY, HEADER_SIGNATURE, HEADER_TIMESTAMP, ItemQuote,
    OutboundError, OutboundFuture, OutboundMessageType, PartnerHold, PartnerOutboundPort,
    PartnerWebhookEnvelope, SIGNATURE_MAX_AGE, SYNC_CHECK_TIMEOUT, SignatureRejection,
    WEBHOOK_TIMEOUT, is_public_ip, parse_endpoint_url, signature_header, verify_signature,
};
pub use super::outbound_http::PartnerHttpClient;
pub use super::outbound_service::{
    ComposeError, ComposeFuture, ComposedDisclosure, ComposedMessage, ComposerByEntity,
    DeliveryReport, DeliverySettings, DeliveryWorker, HttpsPartnerOutbound, OutboundComposer,
    OutboundMessage, QueuedMessage, enqueue_partner_message, partners_with_outbound_config,
};

/// Pemeriksaan URL endpoint rekanan saat disimpan (ADR-014 butir 3): sintaks [`parse_endpoint_url`] lalu semua alamat
/// hasil resolve wajib publik. Pemeriksaan yang sama diulang saat dipanggil.
pub async fn validate_partner_endpoint_url(raw: &str) -> Result<EndpointUrl, OutboundError> {
    let url = parse_endpoint_url(raw)?;
    resolve_public(&url.host, url.port).await?;
    Ok(url)
}

/// Keadaan pesan keluar `event_id` (`pending`/`delivered`/`abandoned`, jumlah percobaan, kegagalan pertama) untuk
/// modul pemilik pesanan: penanda Layanan Pelanggan setelah 30 menit gagal (US-402 AC3), RF-18/RF-08 setelah
/// `abandoned` (ADR-014 butir 4).
pub async fn partner_message_state(
    pool: &PgPool,
    event_id: Uuid,
) -> Result<Option<crate::modules::platform::api::IntegrationMessageState>, OutboundError> {
    crate::modules::platform::api::integration_message_state(pool, event_id)
        .await
        .map_err(|_| OutboundError::Internal)
}

/// Lama gagal terus sebelum pesanan ditandai untuk tindak lanjut Layanan Pelanggan (ADR-014 butir 4, NFR-INT-03).
pub const DELIVERY_FOLLOW_UP_AFTER: time::Duration = time::Duration::minutes(30);

/// Masalah penerusan pesan keluar terakhir satu entitas ke rekanan (ADR-014 butir 4; US-1917 AC2, TD-740(a)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartnerDeliveryIssue {
    /// Masih dicoba ulang, tetapi sudah gagal terus sedikitnya [`DELIVERY_FOLLOW_UP_AFTER`] (termasuk rekanan menolak
    /// pesan dengan status 4xx/5xx).
    Failing,
    /// Dihentikan tanpa diterima rekanan (batas waktu terlampaui atau isi tidak dapat disusun).
    Abandoned,
}

/// Masalah pesan terakhir: `abandoned`, atau `pending` yang gagal pertama kali paling lambat `now` dikurangi
/// [`DELIVERY_FOLLOW_UP_AFTER`]. Terkirim atau baru gagal sebentar = tanpa masalah.
pub fn delivery_issue(
    status: &str,
    first_failed_at: Option<time::OffsetDateTime>,
    now: time::OffsetDateTime,
) -> Option<PartnerDeliveryIssue> {
    match status {
        "abandoned" => Some(PartnerDeliveryIssue::Abandoned),
        "pending" => first_failed_at
            .filter(|f| *f <= now - DELIVERY_FOLLOW_UP_AFTER)
            .map(|_| PartnerDeliveryIssue::Failing),
        _ => None,
    }
}

/// Masalah penerusan per entitas `entity_ids` berjenis `entity_type` menurut pesan keluar TERAKHIR entitas itu (pesan
/// yang lebih baru menggantikan yang lama, mis. perubahan jadwal yang diterima rekanan menutup penanda). Entitas tanpa
/// masalah atau tanpa pesan tidak ada di hasil.
pub async fn partner_delivery_issues(
    pool: &PgPool,
    entity_type: &str,
    entity_ids: &[Uuid],
    now: time::OffsetDateTime,
) -> Result<std::collections::HashMap<Uuid, PartnerDeliveryIssue>, OutboundError> {
    Ok(
        crate::modules::platform::api::latest_integration_messages(pool, entity_type, entity_ids)
            .await
            .map_err(|_| OutboundError::Internal)?
            .into_iter()
            .filter_map(|m| {
                delivery_issue(&m.status, m.first_failed_at, now).map(|i| (m.entity_id, i))
            })
            .collect(),
    )
}

/// Anggaran batas laju bawaan per klien rekanan (ADR-014 butir 7): 120 permintaan per klien dan 1.200 seluruh klien per
/// menit, dalam satu proses `api`. Volume rekanan `[TIDAK DIKETAHUI]`; angka teknis awal yang dapat dikonfigurasi
/// (`PARTNER_API_RATE_PER_CLIENT_PER_MINUTE`, `PARTNER_API_RATE_GLOBAL_PER_MINUTE`).
pub const DEFAULT_PARTNER_API_RATE: RateBudget = RateBudget {
    per_source: 120,
    global: 1_200,
};

/// Batas waktu baca badan pesan (pengirim lambat).
pub const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// Dependensi rute Partner Integration API. Tanpa ini (realm `integrasi` tidak dikonfigurasi) semua rute
/// `/partner/v1/` dijawab `404` `3001` seperti rute tidak dikenal.
pub struct PartnerApiServices {
    pub(super) limiter: RateLimiter<Uuid>,
    pub(super) body_read_timeout: Duration,
}

impl PartnerApiServices {
    /// Batas laju per rekanan `budget` (kunci = `partner_id` dari kredensial).
    pub fn new(budget: RateBudget) -> Self {
        Self {
            limiter: RateLimiter::new(budget),
            body_read_timeout: DEFAULT_BODY_READ_TIMEOUT,
        }
    }

    /// Batas waktu baca badan selain bawaan (test).
    #[must_use]
    pub fn with_body_read_timeout(mut self, timeout: Duration) -> Self {
        self.body_read_timeout = timeout;
        self
    }
}

/// Pembaca klien integrasi di atas PostgreSQL (DD A18.1), dipasang ke penegak `authz` (ADR-014 butir 3). Dibaca di
/// setiap permintaan tanpa cache: pencabutan klien (`status = 'revoked'`), hapus lunak, atau rekanan yang tidak lagi
/// boleh memakai API berlaku pada permintaan berikutnya.
pub struct IntegrationClientDirectory {
    pool: PgPool,
}

impl IntegrationClientDirectory {
    /// Pembaca di atas pool aplikasi.
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}

impl IntegrationClientResolver for IntegrationClientDirectory {
    fn active_client<'a>(&'a self, idp_client_id: &'a str) -> IntegrationClientFuture<'a> {
        Box::pin(async move {
            let Some((integration_client_id, partner_id)) =
                repo::active_client(&self.pool, idp_client_id)
                    .await
                    .map_err(|_| ResolveError)?
            else {
                return Ok(None);
            };
            let accepts = catalog::partner_accepts_integration(&self.pool, partner_id)
                .await
                .map_err(|_| ResolveError)?;
            Ok(accepts.then_some(IntegrationClientRecord {
                integration_client_id,
                partner_id,
            }))
        })
    }
}

/// Ringkasan rekanan berintegrasi Terganggu untuk Beranda staf (US-1405 AC2). `None` bila pemanggil bukan Super Admin
/// atau Verifikator.
pub async fn disrupted_partner_stats(
    pool: &PgPool,
    principal: &authz::Principal,
) -> Result<Option<DisruptedPartnerStats>, MonitoringError> {
    super::monitoring::disrupted_stats(pool, principal).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: ADR-014 butir 4 (gagal terus 30 menit = tindak lanjut Layanan Pelanggan), US-1917 AC2, TD-740(a)
    #[test]
    fn only_abandoned_or_long_failing_messages_need_follow_up() {
        let now = datetime!(2027-01-10 03:00 UTC);
        assert_eq!(
            delivery_issue("abandoned", None, now),
            Some(PartnerDeliveryIssue::Abandoned)
        );
        assert_eq!(
            delivery_issue("pending", Some(now - DELIVERY_FOLLOW_UP_AFTER), now),
            Some(PartnerDeliveryIssue::Failing)
        );
        assert_eq!(
            delivery_issue(
                "pending",
                Some(now - DELIVERY_FOLLOW_UP_AFTER + time::Duration::SECOND),
                now
            ),
            None
        );
        assert_eq!(delivery_issue("pending", None, now), None);
        assert_eq!(
            delivery_issue("delivered", Some(now - time::Duration::days(1)), now),
            None
        );
        assert_eq!(delivery_issue("unknown", None, now), None);
    }
}
