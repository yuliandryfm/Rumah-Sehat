//! Penangan galat global (ADR-034, CR-050): tidak ada respons galat tanpa envelope dan tidak ada teks panic yang
//! keluar dari proses.
//!
//! - [`response_guard`] dipasang di antara middleware korelasi (luar) dan IP klien (dalam), sehingga
//!   `X-Correlation-Id` dan log `request_completed` tetap ada untuk setiap respons. Panic di penegak atau handler
//!   menjadi `500` (`codes::INTERNAL`). Respons galat tanpa isi JSON (penolakan ekstraktor axum, fallback polos)
//!   diganti isi envelope dengan pasangan status dan kode yang terdaftar; header lainnya tidak berubah. Respons
//!   sukses (termasuk berkas) tidak disentuh.
//! - [`install_panic_hook`] mencatat hanya lokasi panic; pesannya dapat memuat data pribadi atau rahasia (ADR-010).
//!
//! Di luar jangkauan: permintaan yang ditolak hyper sebelum router (HTTP rusak, header terlalu besar).

use crate::http_support::EnvelopeRenderer;
use authn::ErrorRenderer;
use axum::extract::{Request, State};
use axum::http::header::{ALLOW, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use envelope::CommonError;
use foundation::CorrelationId;
use std::any::Any;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::task::{Context, Poll};

/// Isi panic. Sengaja tidak pernah dibaca atau dicetak.
type PanicPayload = Box<dyn Any + Send>;

/// Future yang mengubah panic di `poll` menjadi `Err`. Setelah `Err`, future di dalamnya tidak pernah di-poll lagi
/// (pemanggil `.await` berhenti), jadi keadaan yang rusak tidak terbaca (dasar `AssertUnwindSafe`).
struct CatchPanic<T>(Pin<Box<dyn Future<Output = T> + Send>>);

impl<T> Future for CatchPanic<T> {
    type Output = Result<T, PanicPayload>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match catch_unwind(AssertUnwindSafe(|| self.0.as_mut().poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(v)) => Poll::Ready(Ok(v)),
            Err(payload) => Poll::Ready(Err(payload)),
        }
    }
}

/// Galat envelope untuk status yang tidak dibentuk aplikasi.
fn error_for(status: StatusCode) -> CommonError {
    match status.as_u16() {
        401 => CommonError::Unauthenticated,
        403 => CommonError::Forbidden,
        404 | 405 => CommonError::NotFound,
        409 => CommonError::StatusConflict,
        413 => CommonError::PayloadTooLarge,
        415 => CommonError::UnsupportedMediaType,
        422 => CommonError::Validation(Vec::new()),
        429 => CommonError::RateLimited,
        502 => CommonError::UpstreamBadGateway,
        503 => CommonError::Unavailable,
        504 => CommonError::UpstreamTimeout,
        s if s < 500 => CommonError::BadRequest,
        _ => CommonError::Internal,
    }
}

fn has_json_body(headers: &HeaderMap) -> bool {
    headers
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(|v| v.split(';').next().unwrap_or_default().trim())
        .is_some_and(|v| v == "application/json")
}

/// Respons galat tanpa isi JSON diganti isi envelope dengan header yang sama. Status mengikuti kodenya, jadi hanya
/// pasangan yang terdaftar yang keluar: status yang punya kode tetap, 405 menjadi 404 (KU-03), status lain menjadi
/// 400 atau 500.
fn ensure_envelope(
    response: Response,
    renderer: &EnvelopeRenderer,
    cid: CorrelationId,
) -> Response {
    let status = response.status();
    if !(status.is_client_error() || status.is_server_error()) || has_json_body(response.headers())
    {
        return response;
    }
    tracing::warn!(status = status.as_u16(), "bare_error_response_replaced");
    let (original, _) = response.into_parts();
    let mut out = renderer.render(error_for(status), cid);
    for (name, value) in &original.headers {
        // `Allow` akan membocorkan bahwa jalurnya ada (405 dijawab 404).
        if ![CONTENT_TYPE, CONTENT_LENGTH, ALLOW].contains(name) {
            out.headers_mut().append(name.clone(), value.clone());
        }
    }
    out
}

/// Middleware penangkap panic dan jaring pengaman isi galat.
pub async fn response_guard(
    State(renderer): State<EnvelopeRenderer>,
    req: Request,
    next: Next,
) -> Response {
    let cid = req
        .extensions()
        .get::<CorrelationId>()
        .copied()
        .unwrap_or_default();
    match CatchPanic(Box::pin(next.run(req))).await {
        Ok(response) => ensure_envelope(response, &renderer, cid),
        Err(payload) => {
            // Destruktor isi panic dapat panic lagi: dilepas di dalam penangkap juga, hasilnya diabaikan.
            let _ = catch_unwind(AssertUnwindSafe(move || drop(payload)));
            tracing::error!("request_panicked");
            let mut out = renderer.render(CommonError::Internal, cid);
            out.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
            out
        }
    }
}

/// Mengganti hook panic bawaan (mencetak pesan ke stderr) dengan log terstruktur berisi lokasi saja.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let (file, line) = info
            .location()
            .map_or(("unknown", 0), |l| (l.file(), l.line()));
        tracing::error!(file = file, line = line, "process_panic");
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use envelope::codes;

    #[test]
    fn json_error_bodies_are_kept_as_is() {
        let renderer = EnvelopeRenderer::new("x");
        let body = Response::builder()
            .status(409)
            .header(CONTENT_TYPE, "application/json; charset=utf-8")
            .header("x-penanda", "asli")
            .body(Body::empty())
            .unwrap();
        let out = ensure_envelope(body, &renderer, CorrelationId::new());
        assert_eq!(out.headers().get("x-penanda").unwrap(), "asli");
    }

    #[tokio::test]
    async fn every_status_becomes_a_registered_code_and_status_pair() {
        let registered = |s: u16| codes::ALL.iter().any(|c| c.http_status().as_u16() == s);
        let renderer = EnvelopeRenderer::new("x");
        for s in 400u16..600 {
            let bare = Response::builder()
                .status(s)
                .header(ALLOW, "GET")
                .body(Body::from("teks polos"))
                .unwrap();
            let out = ensure_envelope(bare, &renderer, CorrelationId::new());
            let status = out.status();
            let expected = match s {
                405 => 404,
                s if registered(s) => s,
                s if s < 500 => 400,
                _ => 500,
            };
            assert_eq!(status.as_u16(), expected, "{s}");
            assert!(out.headers().get(ALLOW).is_none());
            let bytes = axum::body::to_bytes(out.into_body(), 4096).await.unwrap();
            let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            let pair = codes::ALL
                .iter()
                .any(|c| body["metadata"]["rc"] == c.as_str() && c.http_status() == status);
            assert!(pair, "{s}: {body}");
        }
    }
}
