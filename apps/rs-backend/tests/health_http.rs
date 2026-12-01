//! Endpoint kesehatan lewat HTTP sungguhan: envelope ADR-034, korelasi, galat tanpa kebocoran.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{request, spawn};
use rs_backend::modules::platform::api::{ReadinessCheck, ReadinessFuture};
use serde_json::json;
use std::sync::Arc;

struct Check {
    name: &'static str,
    ok: bool,
}

impl ReadinessCheck for Check {
    fn name(&self) -> &'static str {
        self.name
    }
    fn check(&self) -> ReadinessFuture<'_> {
        Box::pin(async move { self.ok })
    }
}

#[tokio::test(flavor = "current_thread")]
async fn live_returns_success_envelope_with_correlation() {
    let addr = spawn(vec![]).await;
    let id = "01936f8e-9c01-7e02-8f03-1a2b3c4d5e6f";
    let r = request(
        addr,
        "GET",
        "/health/live",
        &[&format!("X-Correlation-Id: {id}")],
    )
    .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.header("content-type"), Some("application/json"));
    assert_eq!(r.header("x-correlation-id"), Some(id));
    assert_eq!(
        r.json(),
        json!({
            "metadata": {"rc": "0000", "message": "Berhasil"},
            "data": {"status": "ok"}
        })
    );
    common::assert_sukses("GET", "/health/live");
}

#[tokio::test(flavor = "current_thread")]
async fn ready_without_checks_and_with_passing_checks_is_ok() {
    let addr = spawn(vec![]).await;
    assert_eq!(request(addr, "GET", "/health/ready", &[]).await.status, 200);
    let addr = spawn(vec![Arc::new(Check {
        name: "db",
        ok: true,
    })])
    .await;
    assert_eq!(request(addr, "GET", "/health/ready", &[]).await.status, 200);
    common::assert_sukses("GET", "/health/ready");
}

#[tokio::test(flavor = "current_thread")]
async fn ready_fails_with_503_problem_and_does_not_leak_check_name() {
    let addr = spawn(vec![
        Arc::new(Check {
            name: "db-rahasia-internal",
            ok: true,
        }),
        Arc::new(Check {
            name: "valkey-rahasia-internal",
            ok: false,
        }),
    ])
    .await;
    let r = request(addr, "GET", "/health/ready", &[]).await;
    assert_eq!(r.status, 503);
    assert_eq!(r.header("content-type"), Some("application/json"));
    // Isi tepat: tanpa field lain apa pun (tanpa type, status, detail, atau ID korelasi; ADR-034 butir 4).
    assert_eq!(
        r.json(),
        json!({
            "metadata": {"rc": "9003", "message": "Layanan sedang tidak tersedia"},
            "data": {}
        })
    );
    assert!(foundation::CorrelationId::parse(r.header("x-correlation-id").unwrap()).is_ok());
    assert!(!r.body.contains("rahasia-internal"), "{}", r.body);
    common::assert_gagal("GET", "/health/ready");
}

#[tokio::test(flavor = "current_thread")]
async fn unknown_route_and_wrong_method_return_404_envelope() {
    let addr = spawn(vec![]).await;
    for (method, path) in [
        ("GET", "/tidak-ada"),
        ("POST", "/health/live"),
        ("DELETE", "/health/ready"),
    ] {
        let r = request(addr, method, path, &[]).await;
        assert_eq!(r.status, 404, "{method} {path}");
        assert_eq!(r.header("content-type"), Some("application/json"));
        let v = r.json();
        assert_eq!(v["metadata"]["rc"], "3001");
        assert!(foundation::CorrelationId::parse(r.header("x-correlation-id").unwrap()).is_ok());
    }
    common::assert_metode_salah("GET", "/health/live", "POST");
}

#[tokio::test(flavor = "current_thread")]
async fn invalid_correlation_header_is_replaced_not_echoed() {
    let addr = spawn(vec![]).await;
    let r = request(
        addr,
        "GET",
        "/health/live",
        &["X-Correlation-Id: bukan-uuid\"; injeksi"],
    )
    .await;
    assert_eq!(r.status, 200);
    assert!(!r.body.contains("injeksi"));
    assert_ne!(r.header("x-correlation-id"), Some("bukan-uuid\"; injeksi"));
}
