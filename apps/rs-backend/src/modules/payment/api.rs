//! Antarmuka publik modul `payment` untuk modul lain dan untuk perakitan aplikasi (US-802 slice 1).
//!
//! - Port adaptor payment gateway ([`PaymentGateway`], [`NotificationVerifier`]) dan tipe kontraknya
//!   (ADR-015 butir 2).
//! - Adaptor DOKU bagian verifikasi notifikasi ([`DokuNotificationVerifier`]).
//! - Aturan murni: status percobaan pembayaran ([`AttemptStatus`], [`AttemptRules`] untuk `status_flow`) dan
//!   penilaian dana masuk ([`assess_receipt`]).
//! - Use case penerimaan notifikasi ([`ingest_notification`]): verifikasi, lalu simpan idempoten per
//!   `gateway_event_id`.

use foundation::Clock;
use sqlx::PgPool;

pub use super::doku::{
    DokuConfigError, DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow,
    MAX_BODY_BYTES as DOKU_MAX_BODY_BYTES, PROVIDER as DOKU_PROVIDER,
};
pub use super::domain::{
    AttemptRules, AttemptStatus, Lateness, NonPositiveAmount, NotificationEffect, ReceiptFacts,
    ReceiptOutcome, assess_receipt, notification_effect,
};
pub use super::error::PaymentError;
pub use super::gateway::{
    CreatePayment, CreatedPayment, GatewayError, GatewayFuture, GatewayPaymentStatus,
    NotificationHeaders, NotificationKind, NotificationRejection, NotificationRequest,
    NotificationVerifier, PaymentGateway, PaymentInstruction, VerifiedNotification,
};
pub use super::service::Ingested;

/// Menerima satu notifikasi payment gateway: verifikasi keaslian (penolakan dicatat di security log, tidak
/// disimpan), lalu simpan idempoten per `gateway_event_id` (US-802 AC2). Kiriman ulang dengan isi sama →
/// `duplicate = true` tanpa baris kedua; isi berbeda → [`PaymentError::NotificationConflict`].
pub async fn ingest_notification(
    pool: &PgPool,
    verifier: &dyn NotificationVerifier,
    clock: &dyn Clock,
    route: &str,
    request: NotificationRequest<'_>,
) -> Result<Ingested, PaymentError> {
    super::service::ingest_notification(pool, verifier, clock, route, request).await
}
