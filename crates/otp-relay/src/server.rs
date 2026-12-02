//! Server HTTPS satu rute `POST /otp/v1/challenges` (ADR-032 butir 3). Satu permintaan per koneksi, dengan batas
//! koneksi, waktu, header, dan badan. Galat berisi kode tetap; tidak ada nilai masukan yang dipantulkan.

use crate::challenge::{Challenge, ChallengeRequest, Outcome, Relay};
use crate::sender::OtpSender;
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use crypto::{SHA256_LEN, constant_time_eq, sha256};
use foundation::{Sensitive, new_id};
use http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

/// Rute tunggal.
pub const PATH: &str = "/otp/v1/challenges";
/// Ukuran badan maksimum (byte).
pub const MAX_BODY_BYTES: usize = 2048;
/// Panjang minimum token pembawa.
pub const MIN_BEARER_LEN: usize = 32;
/// Batas waktu jabat tangan TLS. Koneksi yang lambat sebelum autentikasi dilepas jauh sebelum
/// [`ServerSettings::connection_timeout`], agar slot koneksi tidak dapat ditahan murah (temuan S2 review keamanan
/// d3ae443).
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

/// SHA-256 token pembawa: token mentah tidak disimpan.
pub struct BearerKey([u8; SHA256_LEN]);

impl std::fmt::Debug for BearerKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("BearerKey([REDACTED])")
    }
}

impl BearerKey {
    /// `None` bila token lebih pendek dari [`MIN_BEARER_LEN`].
    pub fn new(token: &Sensitive<String>) -> Option<Self> {
        (token.expose().len() >= MIN_BEARER_LEN).then(|| Self(sha256(token.expose().as_bytes())))
    }

    /// Tepat satu header `Authorization: Bearer <token>`; dibandingkan dalam waktu konstan.
    fn accepts(&self, headers: &HeaderMap) -> bool {
        let mut all = headers.get_all(AUTHORIZATION).iter();
        let (Some(value), None) = (all.next(), all.next()) else {
            return false;
        };
        value
            .as_bytes()
            .strip_prefix(b"Bearer ")
            .is_some_and(|t| constant_time_eq(&sha256(t), &self.0))
    }
}

/// Batas server.
#[derive(Debug, Clone, Copy)]
pub struct ServerSettings {
    /// Koneksi bersamaan maksimum.
    pub max_connections: usize,
    /// Batas waktu satu koneksi, dari TLS sampai jawaban.
    pub connection_timeout: Duration,
    /// Selang ringkasan permintaan tanpa token yang sah: satu baris security log berisi jumlahnya per selang,
    /// bukan satu baris per permintaan (temuan S2). Jumlah selang terakhir yang belum diringkas hilang saat
    /// relay berhenti.
    pub unauthorized_log_interval: Duration,
}

struct Shared<S: OtpSender> {
    relay: Relay<S>,
    bearer: BearerKey,
    /// Permintaan tanpa token yang sah sejak ringkasan terakhir.
    unauthorized: AtomicU64,
}

fn flush_unauthorized<S: OtpSender>(shared: &Shared<S>, interval: Duration) {
    let count = shared.unauthorized.swap(0, Ordering::Relaxed);
    if count > 0 {
        observability::security::mfa_challenge_unauthorized(count, interval.as_secs().max(1));
    }
}

/// Menerima koneksi sampai future ini dibatalkan.
pub async fn serve<S: OtpSender>(
    listener: TcpListener,
    tls: TlsAcceptor,
    relay: Relay<S>,
    bearer: BearerKey,
    settings: ServerSettings,
) {
    let shared = Arc::new(Shared {
        relay,
        bearer,
        unauthorized: AtomicU64::new(0),
    });
    let connections = Arc::new(Semaphore::new(settings.max_connections));
    let mut summary = tokio::time::interval(settings.unauthorized_log_interval);
    summary.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    summary.tick().await;
    loop {
        let accepted = tokio::select! {
            _ = summary.tick() => {
                flush_unauthorized(&shared, settings.unauthorized_log_interval);
                continue;
            }
            accepted = listener.accept() => accepted,
        };
        let Ok((tcp, _peer)) = accepted else {
            tracing::warn!("challenge_relay_accept_failed");
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(permit) = Arc::clone(&connections).try_acquire_owned() else {
            tracing::warn!(
                class = "connection_limit",
                "challenge_relay_connection_closed"
            );
            drop(tcp);
            continue;
        };
        let shared = Arc::clone(&shared);
        let tls = tls.clone();
        tokio::spawn(async move {
            let handled = connection(tcp, tls, shared);
            if tokio::time::timeout(settings.connection_timeout, handled)
                .await
                .is_err()
            {
                tracing::info!(class = "timeout", "challenge_relay_connection_closed");
            }
            drop(permit);
        });
    }
}

async fn connection<S: OtpSender>(tcp: TcpStream, tls: TlsAcceptor, shared: Arc<Shared<S>>) {
    let stream = match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, tls.accept(tcp)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(_)) => {
            tracing::info!(
                class = "tls_handshake_failed",
                "challenge_relay_connection_closed"
            );
            return;
        }
        Err(_) => {
            tracing::info!(
                class = "tls_handshake_timeout",
                "challenge_relay_connection_closed"
            );
            return;
        }
    };
    let service = service_fn(move |req| {
        let shared = Arc::clone(&shared);
        async move { Ok::<_, Infallible>(handle(&shared, req).await) }
    });
    let served = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(5))
        .keep_alive(false)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(stream), service)
        .await;
    if served.is_err() {
        // Galat hyper tidak dicatat isinya: dapat memuat potongan permintaan.
        tracing::info!(class = "http_error", "challenge_relay_connection_closed");
    }
}

fn reply(status: StatusCode, json: String, retry_after: Option<u64>) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(json)));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(
        CONTENT_TYPE,
        http::HeaderValue::from_static("application/json"),
    );
    h.insert(CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
    if let Some(s) = retry_after {
        h.insert(RETRY_AFTER, http::HeaderValue::from(s));
    }
    r
}

fn error(status: StatusCode, code: &'static str) -> Response<Full<Bytes>> {
    reply(
        status,
        serde_json::json!({ "error": code }).to_string(),
        None,
    )
}

fn issued(c: &Challenge) -> String {
    serde_json::json!({
        "challenge_id": c.challenge_id,
        "salt": STANDARD.encode(c.salt),
        "mac": STANDARD.encode(c.mac),
        "key_id": c.key_id,
        "expires_in_s": c.expires_in_s,
        "sender_mode": c.sender_mode.as_str(),
        "recipient_hint": c.recipient_hint,
    })
    .to_string()
}

async fn handle<S: OtpSender>(shared: &Shared<S>, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let started = Instant::now();
    let correlation = new_id();
    // Token diperiksa sebelum rute dan badan dibaca.
    // Tanpa token yang sah: hanya dihitung; satu ringkasan per selang (temuan S2), bukan satu baris per permintaan.
    if !shared.bearer.accepts(req.headers()) {
        shared.unauthorized.fetch_add(1, Ordering::Relaxed);
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if req.uri().path() != PATH || req.uri().query().is_some() || req.method() != Method::POST {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    let (parts, body) = req.into_parts();
    let key = single(&parts.headers, "idempotency-key").map(str::to_string);
    let json = single(&parts.headers, "content-type")
        .is_some_and(|v| v.eq_ignore_ascii_case("application/json"));
    let parsed: Option<ChallengeRequest> = match Limited::new(body, MAX_BODY_BYTES).collect().await
    {
        Ok(b) if json => serde_json::from_slice(&b.to_bytes()).ok(),
        _ => None,
    };
    let (purpose, outcome) = match (key, parsed) {
        (Some(k), Some(r)) => (r.purpose.as_str(), shared.relay.challenge(&k, &r).await),
        _ => ("none", Outcome::Rejected),
    };
    let latency = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    observability::security::mfa_challenge(purpose, outcome.class(), latency, correlation);
    match outcome {
        Outcome::Issued { challenge, .. } => reply(StatusCode::CREATED, issued(&challenge), None),
        Outcome::Rejected => error(StatusCode::UNPROCESSABLE_ENTITY, "rejected"),
        Outcome::Limited(s) => reply(
            StatusCode::TOO_MANY_REQUESTS,
            serde_json::json!({ "error": "rate_limited", "retry_after_s": s }).to_string(),
            Some(s),
        ),
        Outcome::Unavailable => error(StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
    }
}

/// Nilai header bila tepat satu dan berupa ASCII tampak.
fn single<'a>(headers: &'a HeaderMap, name: &'static str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    match (all.next(), all.next()) {
        (Some(v), None) => v.to_str().ok(),
        _ => None,
    }
}
