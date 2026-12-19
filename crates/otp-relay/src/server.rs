//! Server HTTPS satu rute `POST /otp/v1/challenges` (ADR-032 butir 3). Satu permintaan per koneksi, dengan batas
//! koneksi, waktu, header, dan badan. Galat berisi kode tetap; tidak ada nilai masukan yang dipantulkan.

use crate::challenge::{Challenge, ChallengeRequest, Outcome, Relay};
use crate::reverse::{
    CloseReason, InboundClass, InboundMode, ReverseChallenge, ReverseOutcome, ReverseRequest,
    SimulatedMessage, Status, StatusRequest,
};
use crate::sender::{OtpSender, SenderMode};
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

/// Rute tantangan mode keluar.
pub const PATH: &str = "/otp/v1/challenges";
/// Rute tantangan reverse (ADR-037).
pub const REVERSE_PATH: &str = "/otp/v1/reverse-challenges";
/// Rute status tantangan reverse.
pub const REVERSE_STATUS_PATH: &str = "/otp/v1/reverse-challenges/status";
/// Rute adaptor simulator pesan masuk (khusus `local`/`staging`, ADR-037 butir 7).
pub const SIMULATOR_PATH: &str = "/otp/v1/simulator/inbound-messages";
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

/// Batas waktu membaca header HTTP sesudah TLS. Jabat tangan tidak menuntut sertifikat klien, jadi slot koneksi
/// yang sudah lolos TLS hanya dapat ditahan selama ini sebelum token diperiksa (temuan N2 review keamanan
/// a283bd5).
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(2);

/// Batas server.
#[derive(Debug, Clone, Copy)]
pub struct ServerSettings {
    /// Koneksi bersamaan maksimum.
    pub max_connections: usize,
    /// Batas waktu satu koneksi, dari TLS sampai jawaban.
    pub connection_timeout: Duration,
    /// Selang ringkasan kejadian sebelum autentikasi: permintaan tanpa token yang sah (satu baris security log)
    /// dan koneksi yang ditutup tanpa jawaban (satu baris app log), masing-masing berisi jumlah per kelas per
    /// selang, bukan satu baris per permintaan atau koneksi (temuan S2 review d3ae443, N2 review a283bd5).
    /// Jumlah selang terakhir yang belum diringkas hilang saat relay berhenti.
    pub summary_log_interval: Duration,
}

/// Penghitung kejadian sebelum autentikasi sejak ringkasan terakhir. Tidak ada alamat, header, atau isi
/// permintaan yang disimpan; hanya jumlah.
#[derive(Default)]
struct Counters {
    /// Permintaan tanpa token yang sah (jawaban 401).
    unauthorized: AtomicU64,
    /// `accept()` gagal.
    accept_failed: AtomicU64,
    /// Koneksi ditolak karena [`ServerSettings::max_connections`] penuh.
    connection_limit: AtomicU64,
    /// Jabat tangan TLS gagal.
    tls_handshake_failed: AtomicU64,
    /// Jabat tangan TLS melewati [`TLS_HANDSHAKE_TIMEOUT`].
    tls_handshake_timeout: AtomicU64,
    /// Koneksi melewati [`ServerSettings::connection_timeout`].
    timeout: AtomicU64,
    /// Galat HTTP, termasuk header yang melewati [`HEADER_READ_TIMEOUT`].
    http_error: AtomicU64,
}

fn count(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

fn take(c: &AtomicU64) -> u64 {
    c.swap(0, Ordering::Relaxed)
}

impl Counters {
    /// Satu baris per jenis log bila ada kejadian; penghitung kembali nol.
    fn flush(&self, interval: Duration) {
        let interval_s = interval.as_secs().max(1);
        let unauthorized = take(&self.unauthorized);
        if unauthorized > 0 {
            observability::security::mfa_challenge_unauthorized(unauthorized, interval_s);
        }
        let accept_failed = take(&self.accept_failed);
        let connection_limit = take(&self.connection_limit);
        let tls_handshake_failed = take(&self.tls_handshake_failed);
        let tls_handshake_timeout = take(&self.tls_handshake_timeout);
        let timeout = take(&self.timeout);
        let http_error = take(&self.http_error);
        if accept_failed > 0 || connection_limit > 0 {
            tracing::warn!(
                accept_failed,
                connection_limit,
                tls_handshake_failed,
                tls_handshake_timeout,
                timeout,
                http_error,
                interval_s,
                "challenge_relay_connections_closed"
            );
        } else if tls_handshake_failed > 0
            || tls_handshake_timeout > 0
            || timeout > 0
            || http_error > 0
        {
            tracing::info!(
                accept_failed,
                connection_limit,
                tls_handshake_failed,
                tls_handshake_timeout,
                timeout,
                http_error,
                interval_s,
                "challenge_relay_connections_closed"
            );
        }
    }
}

struct Shared<S: OtpSender> {
    relay: Relay<S>,
    bearer: BearerKey,
    counters: Counters,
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
        counters: Counters::default(),
    });
    let connections = Arc::new(Semaphore::new(settings.max_connections));
    let mut summary = tokio::time::interval(settings.summary_log_interval);
    summary.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    summary.tick().await;
    loop {
        let accepted = tokio::select! {
            _ = summary.tick() => {
                shared.counters.flush(settings.summary_log_interval);
                continue;
            }
            accepted = listener.accept() => accepted,
        };
        let Ok((tcp, _peer)) = accepted else {
            count(&shared.counters.accept_failed);
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(permit) = Arc::clone(&connections).try_acquire_owned() else {
            count(&shared.counters.connection_limit);
            drop(tcp);
            continue;
        };
        let shared = Arc::clone(&shared);
        let tls = tls.clone();
        tokio::spawn(async move {
            let handled = connection(tcp, tls, Arc::clone(&shared));
            if tokio::time::timeout(settings.connection_timeout, handled)
                .await
                .is_err()
            {
                count(&shared.counters.timeout);
            }
            drop(permit);
        });
    }
}

async fn connection<S: OtpSender>(tcp: TcpStream, tls: TlsAcceptor, shared: Arc<Shared<S>>) {
    let stream = match tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, tls.accept(tcp)).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(_)) => {
            count(&shared.counters.tls_handshake_failed);
            return;
        }
        Err(_) => {
            count(&shared.counters.tls_handshake_timeout);
            return;
        }
    };
    let counted = Arc::clone(&shared);
    let service = service_fn(move |req| {
        let shared = Arc::clone(&shared);
        async move { Ok::<_, Infallible>(handle(&shared, req).await) }
    });
    let served = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .keep_alive(false)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(stream), service)
        .await;
    if served.is_err() {
        // Galat hyper tidak dicatat isinya: dapat memuat potongan permintaan. Hanya dihitung.
        count(&counted.counters.http_error);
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
        count(&shared.counters.unauthorized);
        return error(StatusCode::UNAUTHORIZED, "unauthorized");
    }
    if req.uri().query().is_some() || req.method() != Method::POST {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    let route = match req.uri().path() {
        PATH => Route::Challenge,
        REVERSE_PATH => Route::Reverse,
        REVERSE_STATUS_PATH => Route::ReverseStatus,
        SIMULATOR_PATH => Route::Simulator,
        _ => return error(StatusCode::NOT_FOUND, "not_found"),
    };
    let Some(reverse) = shared.relay.reverse().filter(|_| route != Route::Challenge) else {
        // Jalur kode keluar mati (`OTP_SENDER=none`, ADR-037 butir 8a): 404 sebelum badan dibaca.
        if route != Route::Challenge || shared.relay.sender_mode() == SenderMode::Disabled {
            return error(StatusCode::NOT_FOUND, "not_found");
        }
        return challenge(shared, req, started, correlation).await;
    };
    // Rute simulator hanya ada pada mode simulator (penyedia nyata: 404, KEPUTUSAN-1849).
    if route == Route::Simulator && !matches!(reverse.mode(), InboundMode::Simulator(_)) {
        return error(StatusCode::NOT_FOUND, "not_found");
    }
    let (parts, body) = req.into_parts();
    let bytes = read_json(&parts.headers, body).await;
    match route {
        Route::Reverse => {
            let parsed: Option<ReverseRequest> = bytes
                .as_deref()
                .and_then(|b| serde_json::from_slice(b).ok());
            let (purpose, outcome) = match parsed {
                Some(r) => (
                    r.purpose.as_str(),
                    shared
                        .relay
                        .reverse_challenge(&r)
                        .unwrap_or(ReverseOutcome::Unavailable),
                ),
                None => ("none", ReverseOutcome::Rejected),
            };
            observability::security::mfa_reverse_challenge(
                purpose,
                outcome.class(),
                reverse.mode().as_str(),
                correlation,
            );
            match outcome {
                ReverseOutcome::Issued(c) => reply(StatusCode::CREATED, reverse_issued(&c), None),
                ReverseOutcome::Rejected => error(StatusCode::UNPROCESSABLE_ENTITY, "rejected"),
                ReverseOutcome::Limited(s) => reply(
                    StatusCode::TOO_MANY_REQUESTS,
                    serde_json::json!({ "error": "rate_limited", "retry_after_s": s }).to_string(),
                    Some(s),
                ),
                ReverseOutcome::Unavailable => {
                    error(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
                }
            }
        }
        Route::ReverseStatus => {
            let parsed: Option<StatusRequest> = bytes
                .as_deref()
                .and_then(|b| serde_json::from_slice(b).ok());
            let Some(r) = parsed else {
                observability::security::mfa_reverse_status("rejected", correlation);
                return error(StatusCode::UNPROCESSABLE_ENTITY, "rejected");
            };
            let status = shared
                .relay
                .reverse_status(&r)
                .unwrap_or(Status::Closed(CloseReason::Unknown));
            observability::security::mfa_reverse_status(status.class(), correlation);
            reply(StatusCode::OK, status_json(&status), None)
        }
        Route::Simulator => {
            let parsed: Option<SimulatedMessage> = bytes
                .as_deref()
                .and_then(|b| serde_json::from_slice(b).ok());
            let class = match parsed {
                Some(m) => reverse.simulate(&m),
                None => InboundClass::Invalid,
            };
            observability::security::mfa_reverse_inbound(
                reverse.mode().as_str(),
                class.as_str(),
                correlation,
            );
            // Jawaban seragam seperti webhook penyedia: hasil pencocokan tidak dipantulkan.
            reply(StatusCode::ACCEPTED, "{}".to_string(), None)
        }
        Route::Challenge => error(StatusCode::NOT_FOUND, "not_found"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Route {
    Challenge,
    Reverse,
    ReverseStatus,
    Simulator,
}

/// Badan bila `Content-Type` persis `application/json` dan tidak melebihi [`MAX_BODY_BYTES`].
async fn read_json(headers: &HeaderMap, body: Incoming) -> Option<Bytes> {
    let json =
        single(headers, "content-type").is_some_and(|v| v.eq_ignore_ascii_case("application/json"));
    match Limited::new(body, MAX_BODY_BYTES).collect().await {
        Ok(b) if json => Some(b.to_bytes()),
        _ => None,
    }
}

fn reverse_issued(c: &ReverseChallenge) -> String {
    serde_json::json!({
        "challenge_id": c.challenge_id,
        "token": c.token,
        "salt": STANDARD.encode(c.salt),
        "key_id": c.key_id,
        "expires_in_s": c.expires_in_s,
        "sender_hint": c.sender_hint,
        "inbound_mode": c.inbound_mode.as_str(),
    })
    .to_string()
}

fn status_json(s: &Status) -> String {
    match s {
        Status::Pending { expires_in_s } => {
            serde_json::json!({ "state": "pending", "expires_in_s": expires_in_s })
        }
        Status::Verified { proof, key_id } => {
            serde_json::json!({ "state": "verified", "proof": STANDARD.encode(proof), "key_id": key_id })
        }
        Status::Closed(r) => serde_json::json!({ "state": "closed", "reason": r.as_str() }),
    }
    .to_string()
}

/// Rute tantangan mode keluar (ADR-032 butir 3), tidak berubah.
async fn challenge<S: OtpSender>(
    shared: &Shared<S>,
    req: Request<Incoming>,
    started: Instant,
    correlation: foundation::Uuid,
) -> Response<Full<Bytes>> {
    let (parts, body) = req.into_parts();
    let key = single(&parts.headers, "idempotency-key").map(str::to_string);
    let parsed: Option<ChallengeRequest> = read_json(&parts.headers, body)
        .await
        .and_then(|b| serde_json::from_slice(&b).ok());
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
