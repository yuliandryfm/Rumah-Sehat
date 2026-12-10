//! Rute notifikasi payment gateway tanpa token Keycloak (CR-057 Paket 2A, TD-126; ADR-033, amandemen ADR-012
//! butir 3, `PublicReason::PaymentGatewayNotification`): `POST /webhook/doku/payment-notifications`. Satu rute
//! untuk pembayaran pasien dan invoice korporat (ADR-036 butir 7); pemilahan ada di job.
//!
//! Urutan dan pengaman (nomor = butir ADR-033):
//! - tanpa Secret Key rute tidak aktif: dijawab `404` `3001` seperti rute tidak dikenal, tanpa mode lewati
//!   verifikasi (1);
//! - batas laju per sumber dan global dengan anggaran sendiri, lalu batas konkurensi; keduanya non-2xx (4);
//! - path persis dari router, query string ditolak, header tanda tangan yang ganda ditolak (2);
//! - badan dibatasi 64 KiB sebelum dibaca penuh (`Content-Length` diperiksa lebih dulu) dan berbatas waktu baca (3);
//! - verifikasi HMAC atas byte badan asli dan penyimpanan idempoten lewat [`ingest_notification`] (1, 5);
//! - jawaban seragam tanpa rincian: semua penolakan keaslian dan stempel waktu `401` `2009`, konflik isi `409`
//!   `3006`, database `503` (6); jawaban sukses tidak memuat data apa pun (7).

use super::api::{NotificationHeaders, NotificationRejection, NotificationRequest, PaymentError};
use super::doku::MAX_BODY_BYTES;
use super::gateway::NotificationVerifier;
use crate::app::AppState;
use crate::http_support::{ApiFailure, ApiSuccess, ClientAddr};
use crate::openapi::{ErrorEnvelope, envelope_schema};
use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use authz::{Policy, PolicyRouter, PublicReason};
use axum::Extension;
use axum::extract::{Request, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_LENGTH};
use axum::http::{HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use envelope::{ApiError, ResponseCode, Success, codes};
use foundation::{CorrelationId, Sensitive};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use observability::security;
use serde::Serialize;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Semaphore;
use utoipa::ToSchema;
use utoipa_axum::routes;

/// Path rute notifikasi DOKU (KEPUTUSAN-120: namespace `/webhook/<penyedia>`).
pub const DOKU_NOTIFICATION_ROUTE: &str = "/webhook/doku/payment-notifications";

/// Anggaran batas laju bawaan rute notifikasi: 120 per sumber dan 1.200 seluruh sumber per menit. Volume DOKU
/// `[TIDAK DIKETAHUI]` (ADR-033 butir 4), jadi angka awal longgar dan dapat dikonfigurasi.
pub const DEFAULT_NOTIFICATION_RATE: RateBudget = RateBudget {
    per_source: 120,
    global: 1_200,
};
/// Batas konkurensi bawaan (permintaan yang sedang diproses bersamaan).
pub const DEFAULT_NOTIFICATION_CONCURRENCY: usize = 32;
/// Batas waktu baca badan (pengirim lambat, ADR-033 butir 3). Badan maksimum 64 KiB; 5 detik membatasi lama satu
/// pengirim lambat memegang izin konkurensi (review keamanan CR-057 Paket 2, non-blokir).
pub const DEFAULT_BODY_READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Dependensi rute notifikasi. Tanpa ini rute tidak aktif.
pub struct PaymentNotificationServices {
    verifier: Arc<dyn NotificationVerifier>,
    limiter: RateLimiter,
    concurrency: Arc<Semaphore>,
    body_read_timeout: Duration,
}

impl fmt::Debug for PaymentNotificationServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaymentNotificationServices")
            .field("provider", &self.verifier.provider())
            .finish_non_exhaustive()
    }
}

impl PaymentNotificationServices {
    /// Rute dengan verifikator penyedia, anggaran batas laju, dan batas konkurensi (≥ 1).
    pub fn new(
        verifier: Arc<dyn NotificationVerifier>,
        rate: RateBudget,
        max_concurrency: usize,
    ) -> Self {
        Self {
            verifier,
            limiter: RateLimiter::new(rate),
            concurrency: Arc::new(Semaphore::new(max_concurrency.max(1))),
            body_read_timeout: DEFAULT_BODY_READ_TIMEOUT,
        }
    }

    /// Mengganti batas waktu baca badan (test).
    #[must_use]
    pub fn with_body_read_timeout(mut self, timeout: Duration) -> Self {
        self.body_read_timeout = timeout;
        self
    }
}

/// Galat rute notifikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotificationHttpError {
    NotInstalled,
    RateLimited,
    Rejected,
    Conflict,
    TooLarge,
    Unreadable,
    Unavailable,
}

impl ApiError for NotificationHttpError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::NotInstalled => codes::NOT_FOUND,
            Self::RateLimited => codes::RATE_LIMITED,
            Self::Rejected => codes::PAYMENT_NOTIFICATION_REJECTED,
            Self::Conflict => codes::IDEMPOTENCY_KEY_REUSED,
            Self::TooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Unreadable => codes::BAD_REQUEST,
            Self::Unavailable => codes::UNAVAILABLE,
        }
    }
}

/// Jawaban sukses: tanpa data apa pun selain penanda diterima (ADR-033 butir 7).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct NotificationReceivedDto {
    /// Selalu `received`, juga untuk kiriman ulang.
    #[schema(example = "received")]
    status: &'static str,
}

envelope_schema!(
    /// Bentuk dokumentasi respons notifikasi diterima.
    NotificationReceivedEnvelope {
        data: NotificationReceivedDto
    }
);

pub(super) fn router() -> PolicyRouter<AppState> {
    PolicyRouter::new().routes(
        Policy::Public(PublicReason::PaymentGatewayNotification),
        routes!(receive_doku_notification),
    )
}

fn no_store(mut r: Response) -> Response {
    r.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn fail(state: &AppState, cid: CorrelationId, e: NotificationHttpError) -> Response {
    no_store(ApiFailure::new(e, cid, state.problem_type_base()).into_response())
}

/// Nilai tunggal satu header; ganda atau bukan teks tampak = `Err` (ADR-033 butir 2).
fn single(headers: &HeaderMap, name: &str) -> Result<Option<String>, ()> {
    let mut values = headers.get_all(name).iter();
    let first = values.next();
    if values.next().is_some() {
        return Err(());
    }
    first
        .map(|v| v.to_str().map(str::to_owned).map_err(|_| ()))
        .transpose()
}

fn notification_headers(headers: &HeaderMap) -> Result<NotificationHeaders, ()> {
    Ok(NotificationHeaders {
        client_id: single(headers, "client-id")?,
        request_id: single(headers, "request-id")?,
        request_timestamp: single(headers, "request-timestamp")?,
        signature: single(headers, "signature")?.map(Sensitive::new),
    })
}

/// Penolakan sebelum verifikator (query, header ganda) dicatat sebagai kegagalan keaslian tanpa nilai.
fn reject_early(state: &AppState, cid: CorrelationId, reason: &'static str) -> Response {
    security::webhook_signature_invalid(None, DOKU_NOTIFICATION_ROUTE);
    tracing::warn!(reason, "payment_notification_rejected");
    fail(state, cid, NotificationHttpError::Rejected)
}

/// Notifikasi pembayaran dari DOKU (HTTP Notification non-SNAP). Keaslian dari tanda tangan HMAC `Signature`
/// atas `Client-Id`, `Request-Id`, `Request-Timestamp`, path rute ini, dan digest badan, bukan dari token.
/// Kiriman ulang `Request-Id` yang sama dijawab `200` tanpa efek kedua.
#[utoipa::path(
    post,
    path = "/webhook/doku/payment-notifications",
    tag = "payment-gateway-notifications",
    operation_id = "doku_payment_notification_receive",
    params(
        ("Client-Id" = String, Header, description = "Client ID merchant dari DOKU Back Office."),
        ("Request-Id" = String, Header, description = "ID kejadian unik dari DOKU (maks. 128 karakter)."),
        ("Request-Timestamp" = String, Header, description = "Waktu kirim UTC ISO 8601."),
        ("Signature" = String, Header, description = "HMACSHA256=<base64 HMAC-SHA256>.")
    ),
    request_body(content = String, content_type = "application/json", description = "Badan notifikasi DOKU apa adanya (maks. 65.536 byte); tidak diurai sebelum tanda tangan sah."),
    responses(
        (status = 200, description = "Notifikasi tersimpan (atau kiriman ulang yang sudah tersimpan).", body = NotificationReceivedEnvelope, content_type = "application/json"),
        (status = 400, description = "1003: badan tidak terbaca dalam batas waktu.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 401, description = "2009: notifikasi tidak dapat diverifikasi (sebab tidak dirinci).", body = ErrorEnvelope, content_type = "application/json"),
        (status = 404, description = "3001: rute belum dikonfigurasi.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 409, description = "3006: Request-Id yang sama sudah tersimpan dengan isi berbeda.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 413, description = "1005: badan melebihi 65.536 byte.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 429, description = "1006: batas laju atau konkurensi terlampaui.", body = ErrorEnvelope, content_type = "application/json"),
        (status = 503, description = "9003: penyimpanan tidak tersedia; penyedia mencoba lagi.", body = ErrorEnvelope, content_type = "application/json")
    )
)]
async fn receive_doku_notification(
    State(state): State<AppState>,
    Extension(cid): Extension<CorrelationId>,
    addr: ClientAddr,
    request: Request,
) -> Response {
    let Some(services) = state.payment_notifications() else {
        return fail(&state, cid, NotificationHttpError::NotInstalled);
    };
    if let Verdict::Limited { first } = services.limiter.check(addr.0) {
        if first {
            security::rate_limited(None, DOKU_NOTIFICATION_ROUTE);
        }
        return fail(&state, cid, NotificationHttpError::RateLimited);
    }
    let Ok(_permit) = Arc::clone(&services.concurrency).try_acquire_owned() else {
        return fail(&state, cid, NotificationHttpError::RateLimited);
    };
    let (parts, body) = request.into_parts();
    if parts.uri.query().is_some() {
        return reject_early(&state, cid, "query_string");
    }
    let Ok(headers) = notification_headers(&parts.headers) else {
        return reject_early(&state, cid, "duplicate_or_invalid_header");
    };
    let declared = parts
        .headers
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > MAX_BODY_BYTES as u64) {
        return fail(&state, cid, NotificationHttpError::TooLarge);
    }
    let read = tokio::time::timeout(
        services.body_read_timeout,
        Limited::new(body, MAX_BODY_BYTES).collect(),
    )
    .await;
    let bytes = match read {
        Err(_) => return fail(&state, cid, NotificationHttpError::Unreadable),
        Ok(Err(e)) if e.downcast_ref::<LengthLimitError>().is_some() => {
            return fail(&state, cid, NotificationHttpError::TooLarge);
        }
        Ok(Err(_)) => return fail(&state, cid, NotificationHttpError::Unreadable),
        Ok(Ok(collected)) => collected.to_bytes(),
    };
    let result = super::api::ingest_notification(
        state.pool(),
        services.verifier.as_ref(),
        state.clock(),
        DOKU_NOTIFICATION_ROUTE,
        NotificationRequest {
            headers: &headers,
            body: &bytes,
        },
    )
    .await;
    match result {
        Ok(_) => no_store(
            ApiSuccess(
                Success::ok(NotificationReceivedDto { status: "received" })
                    .with_correlation_id(cid),
            )
            .into_response(),
        ),
        Err(PaymentError::NotificationRejected(NotificationRejection::BodyTooLarge)) => {
            fail(&state, cid, NotificationHttpError::TooLarge)
        }
        Err(PaymentError::NotificationRejected(_)) => {
            fail(&state, cid, NotificationHttpError::Rejected)
        }
        Err(PaymentError::NotificationConflict) => {
            fail(&state, cid, NotificationHttpError::Conflict)
        }
        Err(PaymentError::Database) => {
            tracing::error!("payment_notification_store_failed");
            fail(&state, cid, NotificationHttpError::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_or_non_text_headers_are_rejected() {
        let mut h = HeaderMap::new();
        h.append("request-id", HeaderValue::from_static("a"));
        assert_eq!(single(&h, "request-id"), Ok(Some("a".to_owned())));
        h.append("request-id", HeaderValue::from_static("b"));
        assert_eq!(single(&h, "request-id"), Err(()));
        let mut h = HeaderMap::new();
        h.append(
            "signature",
            HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap_or_else(|_| unreachable!()),
        );
        assert!(notification_headers(&h).is_err());
        assert_eq!(single(&HeaderMap::new(), "client-id"), Ok(None));
    }

    #[test]
    fn error_codes_are_uniform_and_registered() {
        assert_eq!(
            NotificationHttpError::Rejected.response_code().as_str(),
            "2009"
        );
        assert_eq!(
            NotificationHttpError::Conflict.response_code().as_str(),
            "3006"
        );
        assert_eq!(
            NotificationHttpError::TooLarge.response_code().as_str(),
            "1005"
        );
        assert_eq!(
            NotificationHttpError::RateLimited.response_code().as_str(),
            "1006"
        );
        assert_eq!(
            NotificationHttpError::Unavailable.response_code().as_str(),
            "9003"
        );
        assert_eq!(
            NotificationHttpError::NotInstalled.response_code().as_str(),
            "3001"
        );
    }
}
