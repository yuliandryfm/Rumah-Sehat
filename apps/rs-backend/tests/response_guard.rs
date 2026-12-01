//! Penangan galat global (ADR-034, CR-050): panic, isi galat polos, dan penolakan ekstraktor lewat HTTP sungguhan;
//! hook panic hanya mencatat lokasi.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

use axum::extract::Path;
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Router, middleware};
use envelope::{ApiError, CommonError};
use foundation::CorrelationId;
use observability::correlation_middleware;
use rs_backend::http_support::EnvelopeRenderer;
use rs_backend::response_guard::{install_panic_hook, response_guard};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CID: &str = "01936f8e-9c01-7e02-8f03-1a2b3c4d5e6f";
const SECRET: &str = "rahasia-panic-nik-3171";

async fn call(path: &str) -> (u16, String, Value) {
    let renderer = EnvelopeRenderer::new("https://d.example/problems");
    let app = Router::new()
        .route(
            "/panic",
            get(|| async {
                let empty: Vec<u8> = Vec::new();
                assert!(!empty.is_empty(), "{SECRET}");
                "tidak sampai"
            }),
        )
        .route(
            "/bare",
            get(|| async {
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    [("retry-after", "7"), ("cache-control", "no-store")],
                    "teks bawaan",
                )
            }),
        )
        .route("/text", get(|| async { "bukan json" }))
        .route("/path/{id}", get(|Path(p): Path<String>| async move { p }))
        .layer(middleware::from_fn_with_state(renderer, response_guard))
        .layer(middleware::from_fn(correlation_middleware));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut s = tokio::net::TcpStream::connect(addr).await.unwrap();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\nX-Correlation-Id: {CID}\r\n\r\n"
    );
    s.write_all(req.as_bytes()).await.unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).await.unwrap();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let json = serde_json::from_str(body).unwrap_or(Value::Null);
    (status, head.to_lowercase(), json)
}

fn code(e: CommonError) -> String {
    let v = serde_json::to_value(e.to_error_body(CorrelationId::new(), "x")).unwrap();
    v["metadata"]["rc"].as_str().unwrap().to_string()
}

// trace: ADR-034, CR-050 (panic menjadi 500 envelope, korelasi utuh, teks panic tidak keluar)
#[tokio::test(flavor = "current_thread")]
async fn panic_becomes_500_envelope_with_correlation_and_no_text() {
    let (status, head, json) = call("/panic").await;
    assert_eq!(status, 500);
    assert_eq!(json["metadata"]["rc"], code(CommonError::Internal).as_str());
    assert!(head.contains(&format!("x-correlation-id: {CID}")));
    assert!(head.contains("cache-control: no-store"));
    assert!(!json.to_string().contains("rahasia"));
}

#[tokio::test(flavor = "current_thread")]
async fn bare_error_keeps_status_and_headers_and_gets_envelope() {
    let (status, head, json) = call("/bare").await;
    assert_eq!(status, 503);
    assert_eq!(
        json["metadata"]["rc"],
        code(CommonError::Unavailable).as_str()
    );
    assert!(head.contains("retry-after: 7"));
    assert!(head.contains("cache-control: no-store"));
    assert!(!head.contains("text/plain"));
}

#[tokio::test(flavor = "current_thread")]
async fn extractor_path_rejection_gets_envelope_with_axum_status() {
    let (status, _, json) = call("/path/%FF").await;
    assert_eq!(status, 400);
    assert_eq!(
        json["metadata"]["rc"],
        code(CommonError::BadRequest).as_str()
    );
}

#[tokio::test(flavor = "current_thread")]
async fn success_is_untouched() {
    let (status, head, json) = call("/text").await;
    assert_eq!(status, 200);
    assert!(head.contains("text/plain"));
    assert_eq!(json, Value::Null);
}

/// Menjalankan test `child_panic` sebagai proses anak supaya stderr dan stdout proses dapat diperiksa utuh.
#[test]
fn panic_hook_prints_location_only() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "child_panic", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(text.contains("process_panic"), "{text}");
    assert!(text.contains("response_guard.rs"), "{text}");
    assert!(!text.contains(SECRET), "{text}");
}

/// Dipanggil hanya oleh `panic_hook_prints_location_only` (proses anak).
#[test]
#[ignore = "proses anak panic_hook_prints_location_only"]
fn child_panic() {
    observability::install(observability::JsonLogLayer::new(
        observability::Component::Api,
        observability::LogLevel::Info,
        std::sync::Arc::new(foundation::SystemClock),
    ))
    .unwrap();
    install_panic_hook();
    let caught = std::panic::catch_unwind(|| panic!("{SECRET}"));
    assert!(caught.is_err());
}
