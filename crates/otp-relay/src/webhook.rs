//! Listener publik webhook WhatsApp Cloud API (TD-785; ADR-037 butir 8a; KEPUTUSAN-1849, KEPUTUSAN-1864; modul kritis
//! T1). Listener kedua di proses `otp-relay`, HTTP biasa di jaringan Docker yang hanya dibagi dengan Caddy (TLS
//! diterminasi Caddy). Hanya dua rute: `GET` dan `POST` [`WEBHOOK_PATH`]. Tidak ada jalur kode ke rute bertoken
//! pembawa milik listener HTTPS Keycloak ([`crate::serve`]): tipe dan fungsi penanganannya terpisah.
//!
//! Urutan `POST`: path, metode, dan tanpa query (lainnya 404); `Content-Length` > [`MAX_WEBHOOK_BODY`] = 413 dan header
//! `X-Hub-Signature-256` tidak tepat satu atau salah bentuk = 401 (keduanya sebelum badan dibaca); badan dibaca dengan
//! tenggat [`WebhookSettings::body_read_timeout`] (lewat = 408); tanda tangan HMAC salah = 401 tanpa memakai anggaran;
//! anggaran `POST` bertanda tangan sah lewat = 429; baru diurai ([`MetaWebhook::handle`]). Badan dibatasi
//! [`MAX_WEBHOOK_BODY`] saat dibaca (lebih = 413); HMAC dibanding waktu konstan. Jawaban tidak pernah memantulkan isi.
//! Kejadian sebelum tanda tangan sah hanya dihitung dan diringkas per selang (satu baris security log per kelas).

use crate::meta::{MAX_WEBHOOK_BODY, MetaWebhook, SIGNATURE_HEADER, WebhookOutcome};
use crate::reverse::ReverseVerifier;
use bytes::Bytes;
use foundation::{Clock, new_id};
use http::header::{CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE, RETRY_AFTER};
use http::{HeaderMap, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::collections::VecDeque;
use std::convert::Infallible;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Semaphore;
use tokio::time::Instant;

/// Path publik webhook (ADR-037 butir 8). Caddy meneruskan hanya path persis ini.
pub const WEBHOOK_PATH: &str = "/v1/webhooks/whatsapp/inbound";
/// Batas waktu membaca header HTTP.
pub const WEBHOOK_HEADER_READ_TIMEOUT: Duration = Duration::from_secs(5);
/// Koneksi bersamaan bawaan production (memori badan terburuk = ini x [`MAX_WEBHOOK_BODY`]).
pub const WEBHOOK_MAX_CONNECTIONS: usize = 16;
/// `POST` per menit bawaan (sama dengan [`crate::reverse::GLOBAL_INBOUND_PER_MINUTE`]).
pub const WEBHOOK_POSTS_PER_MINUTE: usize = crate::reverse::GLOBAL_INBOUND_PER_MINUTE;
/// Tenggat membaca badan `POST` bawaan. Caddy menyangga badan penuh sebelum meneruskan (`request_buffers`), jadi
/// badan dari Caddy tiba sekaligus; tenggat ini lapis kedua bila listener dijangkau tanpa penyangga.
pub const WEBHOOK_BODY_READ_TIMEOUT: Duration = Duration::from_secs(3);
/// `GET` verifikasi langganan per menit bawaan.
pub const WEBHOOK_GETS_PER_MINUTE: usize = 30;

/// Batas listener publik.
#[derive(Debug, Clone, Copy)]
pub struct WebhookSettings {
    /// Koneksi bersamaan maksimum.
    pub max_connections: usize,
    /// Batas waktu satu koneksi, dari diterima sampai jawaban (termasuk membaca badan).
    pub connection_timeout: Duration,
    /// Selang ringkasan kejadian sebelum tanda tangan terbukti (satu baris per kelas per selang).
    pub summary_log_interval: Duration,
    /// `POST` bertanda tangan sah per menit (global listener), diperiksa sesudah HMAC; lebih = 429.
    pub posts_per_minute: usize,
    /// `GET` per menit (global listener); lebih = 429.
    pub gets_per_minute: usize,
    /// Tenggat membaca badan `POST` (lebih pendek dari `connection_timeout`); lewat = 408.
    pub body_read_timeout: Duration,
}

impl WebhookSettings {
    /// Angka ADR-037 butir 8a.
    pub fn standard() -> Self {
        Self {
            max_connections: WEBHOOK_MAX_CONNECTIONS,
            connection_timeout: Duration::from_secs(10),
            summary_log_interval: Duration::from_secs(60),
            posts_per_minute: WEBHOOK_POSTS_PER_MINUTE,
            gets_per_minute: WEBHOOK_GETS_PER_MINUTE,
            body_read_timeout: WEBHOOK_BODY_READ_TIMEOUT,
        }
    }
}

/// Jendela geser satu menit, global listener (tanpa alamat klien: semua lalu lintas datang dari Caddy).
struct Window {
    cap: usize,
    log: Mutex<VecDeque<Instant>>,
}

impl Window {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            log: Mutex::new(VecDeque::new()),
        }
    }

    /// `true` bila masih dalam batas (dan dicatat); kunci rusak = tolak (gagal-tertutup).
    fn allow(&self) -> bool {
        let now = Instant::now();
        let Ok(mut log) = self.log.lock() else {
            return false;
        };
        while log
            .front()
            .is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(60))
        {
            log.pop_front();
        }
        if log.len() >= self.cap {
            return false;
        }
        log.push_back(now);
        true
    }
}

/// Penghitung kejadian sejak ringkasan terakhir; hanya jumlah.
#[derive(Default)]
struct Counters {
    unauthorized: AtomicU64,
    too_large: AtomicU64,
    rate_limited: AtomicU64,
    not_found: AtomicU64,
    subscribe_failed: AtomicU64,
    subscribe_ok: AtomicU64,
    body_timeout: AtomicU64,
    accept_failed: AtomicU64,
    connection_limit: AtomicU64,
    timeout: AtomicU64,
    http_error: AtomicU64,
}

fn count(c: &AtomicU64) {
    c.fetch_add(1, Ordering::Relaxed);
}

fn take(c: &AtomicU64) -> u64 {
    c.swap(0, Ordering::Relaxed)
}

impl Counters {
    fn flush(&self, interval: Duration) {
        let interval_s = interval.as_secs().max(1);
        for (outcome, c) in [
            ("unauthorized", &self.unauthorized),
            ("too_large", &self.too_large),
            ("rate_limited", &self.rate_limited),
            ("not_found", &self.not_found),
            ("subscribe_failed", &self.subscribe_failed),
            ("subscribe_ok", &self.subscribe_ok),
            ("body_timeout", &self.body_timeout),
        ] {
            let n = take(c);
            if n > 0 {
                observability::security::mfa_reverse_webhook(outcome, n, interval_s);
            }
        }
        let accept_failed = take(&self.accept_failed);
        let connection_limit = take(&self.connection_limit);
        let timeout = take(&self.timeout);
        let http_error = take(&self.http_error);
        if accept_failed > 0 || connection_limit > 0 || timeout > 0 || http_error > 0 {
            tracing::warn!(
                accept_failed,
                connection_limit,
                timeout,
                http_error,
                interval_s,
                "webhook_connections_closed"
            );
        }
    }
}

struct Shared {
    hook: MetaWebhook,
    verifier: Arc<ReverseVerifier>,
    clock: Arc<dyn Clock>,
    posts: Window,
    gets: Window,
    body_read_timeout: Duration,
    counters: Counters,
}

/// Melayani listener publik sampai future ini dibatalkan. `verifier` = penyimpanan tantangan yang sama dengan
/// listener Keycloak ([`crate::Relay::reverse_shared`]).
pub async fn serve_webhook(
    listener: TcpListener,
    hook: MetaWebhook,
    verifier: Arc<ReverseVerifier>,
    clock: Arc<dyn Clock>,
    settings: WebhookSettings,
) {
    let shared = Arc::new(Shared {
        hook,
        verifier,
        clock,
        posts: Window::new(settings.posts_per_minute),
        gets: Window::new(settings.gets_per_minute),
        body_read_timeout: settings.body_read_timeout,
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
        tokio::spawn(async move {
            let handled = connection(tcp, Arc::clone(&shared));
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

async fn connection(tcp: TcpStream, shared: Arc<Shared>) {
    let counted = Arc::clone(&shared);
    let service = service_fn(move |req| {
        let shared = Arc::clone(&shared);
        async move { Ok::<_, Infallible>(handle(&shared, req).await) }
    });
    let served = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(WEBHOOK_HEADER_READ_TIMEOUT)
        .keep_alive(false)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(tcp), service)
        .await;
    if served.is_err() {
        // Isi galat hyper tidak dicatat: dapat memuat potongan permintaan.
        count(&counted.counters.http_error);
    }
}

fn reply(status: StatusCode, content_type: &'static str, body: String) -> Response<Full<Bytes>> {
    let mut r = Response::new(Full::new(Bytes::from(body)));
    *r.status_mut() = status;
    let h = r.headers_mut();
    h.insert(CONTENT_TYPE, http::HeaderValue::from_static(content_type));
    h.insert(CACHE_CONTROL, http::HeaderValue::from_static("no-store"));
    r
}

fn status_only(status: StatusCode) -> Response<Full<Bytes>> {
    reply(status, "application/json", "{}".to_string())
}

fn limited() -> Response<Full<Bytes>> {
    let mut r = status_only(StatusCode::TOO_MANY_REQUESTS);
    r.headers_mut()
        .insert(RETRY_AFTER, http::HeaderValue::from_static("60"));
    r
}

async fn handle(shared: &Shared, req: Request<Incoming>) -> Response<Full<Bytes>> {
    if req.uri().path() != WEBHOOK_PATH {
        count(&shared.counters.not_found);
        return status_only(StatusCode::NOT_FOUND);
    }
    match *req.method() {
        Method::GET => subscribe(shared, req.uri().query()),
        // Caddy membuang query POST; query yang tetap sampai = bukan jalur Caddy (ADR-037 butir 8a).
        Method::POST if req.uri().query().is_none() => inbound(shared, req).await,
        _ => {
            count(&shared.counters.not_found);
            status_only(StatusCode::NOT_FOUND)
        }
    }
}

/// `GET` verifikasi langganan `[SRC-1983, usulan]`: 200 `text/plain` berisi `hub.challenge`, selain itu 403.
fn subscribe(shared: &Shared, query: Option<&str>) -> Response<Full<Bytes>> {
    if !shared.gets.allow() {
        count(&shared.counters.rate_limited);
        return limited();
    }
    let answer = query.and_then(hub_params).and_then(|p| {
        shared.hook.subscribe(
            p.mode.as_deref(),
            p.token.as_deref(),
            p.challenge.as_deref(),
        )
    });
    match answer {
        Some(challenge) => {
            count(&shared.counters.subscribe_ok);
            reply(StatusCode::OK, "text/plain; charset=utf-8", challenge)
        }
        None => {
            count(&shared.counters.subscribe_failed);
            status_only(StatusCode::FORBIDDEN)
        }
    }
}

/// `POST` pesan masuk; urutan pemeriksaan di kepala modul.
async fn inbound(shared: &Shared, req: Request<Incoming>) -> Response<Full<Bytes>> {
    let (parts, body) = req.into_parts();
    if declared_length(&parts.headers)
        .is_some_and(|n| usize::try_from(n).map_or(true, |n| n > MAX_WEBHOOK_BODY))
    {
        count(&shared.counters.too_large);
        return status_only(StatusCode::PAYLOAD_TOO_LARGE);
    }
    let Some(signature) = single(&parts.headers, SIGNATURE_HEADER)
        .filter(|h| crate::meta::signature_header_well_formed(h))
        .map(str::to_string)
    else {
        count(&shared.counters.unauthorized);
        return status_only(StatusCode::UNAUTHORIZED);
    };
    // Badan dibaca dengan batas ukuran dan tenggat sendiri (lebih pendek dari batas koneksi), supaya badan yang
    // dikirim pelan tidak menahan slot koneksi (review T1 TD-785 BLOKIR-1b).
    let read = Limited::new(body, MAX_WEBHOOK_BODY).collect();
    let raw = match tokio::time::timeout(shared.body_read_timeout, read).await {
        Err(_) => {
            count(&shared.counters.body_timeout);
            return status_only(StatusCode::REQUEST_TIMEOUT);
        }
        Ok(Ok(b)) => b.to_bytes(),
        Ok(Err(e))
            if e.downcast_ref::<http_body_util::LengthLimitError>()
                .is_some() =>
        {
            count(&shared.counters.too_large);
            return status_only(StatusCode::PAYLOAD_TOO_LARGE);
        }
        Ok(Err(_)) => {
            count(&shared.counters.http_error);
            return status_only(StatusCode::BAD_REQUEST);
        }
    };
    // Tanda tangan diperiksa SEBELUM anggaran POST dipakai: kiriman tanpa tanda tangan sah hanya dihitung
    // `unauthorized` dan tidak pernah menghabiskan anggaran kiriman Meta (review T1 TD-785 BLOKIR-1a). HMAC dihitung
    // lagi di `handle` (biaya kecil) supaya tidak ada jalur publik yang memproses payload tanpa tanda tangan.
    if !shared.hook.signature_valid(Some(&signature), &raw) {
        count(&shared.counters.unauthorized);
        return status_only(StatusCode::UNAUTHORIZED);
    }
    if !shared.posts.allow() {
        count(&shared.counters.rate_limited);
        return limited();
    }
    let now_unix = u64::try_from(shared.clock.now().unix_timestamp()).unwrap_or(0);
    match shared
        .hook
        .handle(&shared.verifier, Some(&signature), &raw, now_unix)
    {
        WebhookOutcome::Unauthorized => {
            count(&shared.counters.unauthorized);
            status_only(StatusCode::UNAUTHORIZED)
        }
        WebhookOutcome::Accepted(classes) => {
            let source = shared.verifier.mode().as_str();
            for class in classes {
                observability::security::mfa_reverse_inbound(source, class.as_str(), new_id());
            }
            status_only(StatusCode::OK)
        }
    }
}

/// `Content-Length` bila tepat satu dan berupa angka.
fn declared_length(headers: &HeaderMap) -> Option<u64> {
    single(headers, CONTENT_LENGTH.as_str()).and_then(|v| v.parse().ok())
}

/// Nilai header bila tepat satu dan berupa ASCII tampak.
fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut all = headers.get_all(name).iter();
    match (all.next(), all.next()) {
        (Some(v), None) => v.to_str().ok(),
        _ => None,
    }
}

/// Parameter `hub.*` dari query.
#[derive(Default)]
struct HubParams {
    mode: Option<String>,
    token: Option<String>,
    challenge: Option<String>,
}

/// Mengurai `hub.mode`, `hub.verify_token`, `hub.challenge` (percent-decoding, `+` = spasi). Parameter yang sama
/// muncul dua kali atau pengkodean rusak = `None` (gagal). Parameter lain diabaikan.
fn hub_params(query: &str) -> Option<HubParams> {
    let mut p = HubParams::default();
    for pair in query.split('&').filter(|s| !s.is_empty()) {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        let slot = match decode(k)?.as_str() {
            "hub.mode" => &mut p.mode,
            "hub.verify_token" => &mut p.token,
            "hub.challenge" => &mut p.challenge,
            _ => continue,
        };
        if slot.is_some() {
            return None;
        }
        *slot = Some(decode(v)?);
    }
    Some(p)
}

/// Percent-decoding komponen query (`+` = spasi); hasil wajib UTF-8.
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        match c {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' => {
                let hex = s.get(i + 1..i + 3)?;
                out.push(u8::from_str_radix(hex, 16).ok()?);
                i += 3;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: SRC-1983 (parameter verifikasi), parameter ganda dan pengkodean rusak gagal
    #[test]
    fn hub_params_decode_and_refuse_duplicates() {
        let p = hub_params("hub.mode=subscribe&hub.challenge=1158201444&hub.verify_token=a%2Bb+c");
        let p = p.unwrap_or_default();
        assert_eq!(p.mode.as_deref(), Some("subscribe"));
        assert_eq!(p.challenge.as_deref(), Some("1158201444"));
        assert_eq!(p.token.as_deref(), Some("a+b c"));
        assert!(hub_params("hub.mode=subscribe&hub.mode=subscribe").is_none());
        assert!(hub_params("hub.verify_token=%zz").is_none());
        assert!(hub_params("hub.verify_token=%4").is_none());
        assert!(hub_params("hub.verify_token=%ff").is_none());
        assert!(hub_params("hub.verify_token=%2B%").is_none());
        let other = hub_params("x=1&&hub.mode").unwrap_or_default();
        assert_eq!(other.mode.as_deref(), Some(""));
        assert!(other.token.is_none());
    }
}
