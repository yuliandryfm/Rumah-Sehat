//! Test kebijakan klien integrasi rekanan lewat HTTP sungguhan di localhost (US-1401, US-1402 AC3; T1, ADR-014
//! butir 3, KEPUTUSAN-120, KEPUTUSAN-128): namespace `/partner/v1/` saat start, realm `integrasi` wajib, pemetaan
//! klien (`azp`) ke rekanan di setiap permintaan, penolakan kredensial `401` seragam + security log
//! `partner_credential_invalid`, pembaca gagal `503`, dan API tidak diaktifkan `404`. Token dari kunci uji.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)] // berkas test

use authn::testing::{StaticJwks, TestRealmKey, jwks_document};
use authn::{
    Algorithm, AuthContext, AuthState, Authenticator, AuthnConfig, Backend, ErrorRenderer, Realm,
    RealmConfig,
};
use authz::{
    AccountRecord, DenialSink, Enforcement, IntegrationClientFuture, IntegrationClientRecord,
    IntegrationClientResolver, PartnerClient, Policy, PolicyRouter, PolicySetupError,
    PrincipalResolver, PublicReason, ResolveError, ResolveFuture, RevocationFuture, SessionGuard,
};
use axum::http::header::CONTENT_TYPE;
use axum::response::{IntoResponse, Response};
use envelope::{ApiError, CommonError};
use foundation::{CorrelationId, FixedClock, Uuid};
use observability::LogLevel;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use utoipa_axum::routes;

const NOW: OffsetDateTime = datetime!(2027-03-01 08:00:00 UTC);

fn iss(realm: &str) -> String {
    format!("https://auth.ruang-sehat.invalid/realms/{realm}")
}

fn aud(realm: &str) -> String {
    format!("rs-api-{realm}")
}

#[utoipa::path(get, path = "/partner/v1/whoami", responses((status = 200)))]
async fn whoami(c: PartnerClient) -> String {
    format!("{} {}", c.partner_id(), c.integration_client_id())
}

#[utoipa::path(get, path = "/health", responses((status = 200)))]
async fn health() -> &'static str {
    "ok"
}

#[utoipa::path(get, path = "/patient/v1/me", responses((status = 200)))]
async fn me() -> &'static str {
    "me"
}

#[utoipa::path(get, path = "/partner/v1/public", responses((status = 200)))]
async fn partner_public() -> &'static str {
    "x"
}

struct Renderer;

impl ErrorRenderer for Renderer {
    fn render(&self, error: CommonError, correlation_id: CorrelationId) -> Response {
        let body = error.to_error_body(correlation_id, "https://d.example/problems");
        (
            error.http_status(),
            [(CONTENT_TYPE, "application/json")],
            serde_json::to_vec(&body).unwrap(),
        )
            .into_response()
    }
}

/// Resolver akun yang tidak pernah boleh dipanggil untuk klien integrasi (bukan akun manusia).
#[derive(Default)]
struct NoAccounts {
    calls: Mutex<usize>,
}

impl PrincipalResolver for NoAccounts {
    fn resolve<'a>(&'a self, _ctx: &'a AuthContext) -> ResolveFuture<'a> {
        *self.calls.lock().unwrap() += 1;
        Box::pin(async { Ok(None::<AccountRecord>) })
    }
}

impl SessionGuard for NoAccounts {
    fn is_revoked<'a>(&'a self, _ctx: &'a AuthContext) -> RevocationFuture<'a> {
        *self.calls.lock().unwrap() += 1;
        Box::pin(async { Ok(true) })
    }
}

#[derive(Default)]
struct MemClients {
    clients: Mutex<HashMap<String, IntegrationClientRecord>>,
    failing: Mutex<bool>,
}

impl IntegrationClientResolver for MemClients {
    fn active_client<'a>(&'a self, idp_client_id: &'a str) -> IntegrationClientFuture<'a> {
        let failing = *self.failing.lock().unwrap();
        let rec = self.clients.lock().unwrap().get(idp_client_id).copied();
        Box::pin(async move { if failing { Err(ResolveError) } else { Ok(rec) } })
    }
}

struct Keys {
    integrasi: TestRealmKey,
    pasien: TestRealmKey,
    lain: TestRealmKey,
}

fn keys() -> Keys {
    Keys {
        integrasi: TestRealmKey::generate("integrasi-k").unwrap(),
        pasien: TestRealmKey::generate("pasien-k").unwrap(),
        lain: TestRealmKey::generate("integrasi-k").unwrap(),
    }
}

fn auth_state(keys: &Keys, realms: &[Realm]) -> AuthState {
    let cfgs = realms
        .iter()
        .map(|r| {
            let key = if *r == Realm::Integrasi {
                &keys.integrasi
            } else {
                &keys.pasien
            };
            RealmConfig {
                realm: *r,
                issuer: iss(r.as_str()),
                audiences: vec![aud(r.as_str())],
                algorithms: vec![Algorithm::RS256],
                authorized_parties: vec![],
                jwks: Arc::new(StaticJwks::new(jwks_document(&[key.jwk()]))),
            }
        })
        .collect();
    let a = Authenticator::new(
        AuthnConfig::with_defaults(Backend::RuangSehat, cfgs),
        Arc::new(FixedClock::new(NOW)),
    )
    .unwrap();
    AuthState::new(Arc::new(a), Arc::new(Renderer))
}

fn enforcement(auth: AuthState, accounts: Arc<NoAccounts>) -> Enforcement {
    Enforcement::new(
        auth,
        accounts.clone(),
        accounts,
        DenialSink::start(8, 1, None).unwrap(),
    )
}

fn client_token(key: &TestRealmKey, azp: Option<&str>) -> String {
    let now = NOW.unix_timestamp();
    let mut claims = json!({
        "iss": iss("integrasi"), "aud": aud("integrasi"), "sub": "service-account-uji", "typ": "Bearer",
        "iat": now - 5, "exp": now + 300,
    });
    if let Some(a) = azp {
        claims
            .as_object_mut()
            .unwrap()
            .insert("azp".into(), json!(a));
    }
    key.sign(&claims).unwrap()
}

fn patient_token(key: &TestRealmKey) -> String {
    let now = NOW.unix_timestamp();
    key.sign(&json!({
        "iss": iss("pasien"), "aud": aud("pasien"), "sub": "pasien-uji", "typ": "Bearer",
        "sid": "sesi-uji", "azp": "klinik-a", "amr": ["pwd", "wa_otp"], "iat": now - 5, "exp": now + 300,
    }))
    .unwrap()
}

async fn spawn(enforcement: Enforcement) -> SocketAddr {
    let (router, _spec) = PolicyRouter::<()>::new()
        .routes(Policy::partner_client(), routes!(whoami))
        .routes(Policy::Public(PublicReason::Operational), routes!(health))
        .finish(enforcement)
        .unwrap();
    let app = router.layer(axum::middleware::from_fn(
        observability::correlation_middleware,
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { app.serve(listener, std::future::pending()).await.unwrap() });
    addr
}

async fn call(addr: SocketAddr, path: &str, bearer: Option<&str>) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    if let Some(t) = bearer {
        req.push_str(&format!("Authorization: Bearer {t}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    (
        text.get(9..12).unwrap().parse().unwrap(),
        text.split("\r\n\r\n")
            .nth(1)
            .unwrap_or_default()
            .to_string(),
    )
}

fn code(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v["metadata"]["rc"].as_str().map(str::to_string)
}

fn capture() -> (MemorySink, tracing::subscriber::DefaultGuard) {
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(
        Component::Api,
        LogLevel::Info,
        Arc::new(FixedClock::new(NOW)),
    )
    .with_sinks(
        Arc::new(app) as Arc<dyn LogSink>,
        Arc::new(sec.clone()) as Arc<dyn LogSink>,
    );
    (sec, set_default_for_test(layer))
}

fn events(sec: &MemorySink, event_type: &str) -> usize {
    sec.lines()
        .iter()
        .filter(|l| {
            serde_json::from_str::<Value>(l)
                .is_ok_and(|v| v["event_type"].as_str() == Some(event_type))
        })
        .count()
}

// ----- pemeriksaan saat start -----

#[test]
fn partner_namespace_is_exclusive_and_integrasi_realm_is_required() {
    let keys = keys();
    // Klien integrasi di luar /partner/v1/.
    let err = PolicyRouter::<()>::new()
        .routes(Policy::partner_client(), routes!(me))
        .finish(Enforcement::public_only(Arc::new(Renderer)))
        .err()
        .unwrap();
    assert!(
        matches!(err, PolicySetupError::PartnerNamespace { .. }),
        "{err:?}"
    );
    // Endpoint publik atau akun manusia di /partner/v1/.
    let err = PolicyRouter::<()>::new()
        .routes(
            Policy::Public(PublicReason::Operational),
            routes!(partner_public),
        )
        .finish(Enforcement::public_only(Arc::new(Renderer)))
        .err()
        .unwrap();
    assert!(
        matches!(err, PolicySetupError::PartnerNamespace { .. }),
        "{err:?}"
    );
    let err = PolicyRouter::<()>::new()
        .routes(Policy::patient(), routes!(partner_public))
        .finish(enforcement(
            auth_state(&keys, &[Realm::Pasien]),
            Arc::default(),
        ))
        .err()
        .unwrap();
    assert!(
        matches!(err, PolicySetupError::PartnerNamespace { .. }),
        "{err:?}"
    );
    // Pembaca klien dipasang tetapi validator tidak menerima realm `integrasi`.
    let err = PolicyRouter::<()>::new()
        .routes(Policy::partner_client(), routes!(whoami))
        .finish(
            enforcement(auth_state(&keys, &[Realm::Pasien]), Arc::default())
                .with_partner_clients(Arc::new(MemClients::default())),
        )
        .err()
        .unwrap();
    assert_eq!(
        err,
        PolicySetupError::RealmNotConfigured { realm: "integrasi" }
    );
    // Pembaca klien dipasang tanpa autentikasi sama sekali.
    let err = PolicyRouter::<()>::new()
        .routes(Policy::partner_client(), routes!(whoami))
        .finish(
            Enforcement::public_only(Arc::new(Renderer))
                .with_partner_clients(Arc::new(MemClients::default())),
        )
        .err()
        .unwrap();
    assert_eq!(err, PolicySetupError::MissingAuthentication);
}

// ----- penegakan saat runtime -----

#[tokio::test(flavor = "current_thread")]
async fn partner_api_not_enabled_is_uniform_404_even_with_valid_token() {
    let keys = keys();
    let addr = spawn(enforcement(
        auth_state(&keys, &[Realm::Integrasi]),
        Arc::default(),
    ))
    .await;
    let tok = client_token(&keys.integrasi, Some("klinik-a"));
    for bearer in [None, Some(tok.as_str())] {
        let (status, body) = call(addr, "/partner/v1/whoami", bearer).await;
        assert_eq!(status, 404);
        assert_eq!(code(&body).as_deref(), Some("3001"));
    }
}

#[tokio::test(flavor = "current_thread")]
async fn only_active_integrasi_clients_pass_and_partner_comes_from_the_credential() {
    let (sec, _g) = capture();
    let keys = keys();
    let accounts = Arc::new(NoAccounts::default());
    let clients = Arc::new(MemClients::default());
    let partner = Uuid::from_u128(0xa1);
    let client = Uuid::from_u128(0xc1);
    clients.clients.lock().unwrap().insert(
        "klinik-a".into(),
        IntegrationClientRecord {
            integration_client_id: client,
            partner_id: partner,
        },
    );
    let addr = spawn(
        enforcement(
            auth_state(&keys, &[Realm::Integrasi, Realm::Pasien]),
            accounts.clone(),
        )
        .with_partner_clients(clients.clone()),
    )
    .await;

    // Positif: klien aktif → rekanan dari pemetaan klien.
    let ok = client_token(&keys.integrasi, Some("klinik-a"));
    let (status, body) = call(addr, "/partner/v1/whoami", Some(&ok)).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body, format!("{partner} {client}"));
    assert_eq!(events(&sec, "partner_credential_invalid"), 0);

    // Negatif, semuanya 401 2001 seragam + security log.
    let forged = client_token(&keys.lain, Some("klinik-a")); // kid sama, kunci lain = tanda tangan salah
    let unknown = client_token(&keys.integrasi, Some("klinik-z"));
    let no_azp = client_token(&keys.integrasi, None);
    let patient = patient_token(&keys.pasien);
    let cases: [(&str, Option<&str>); 6] = [
        ("tanpa token", None),
        ("token rusak", Some("bukan.token.sah")),
        ("tanda tangan salah", Some(&forged)),
        ("klien tidak dikenal", Some(&unknown)),
        ("tanpa azp", Some(&no_azp)),
        ("realm pasien", Some(&patient)),
    ];
    for (i, (name, bearer)) in cases.iter().enumerate() {
        let (status, body) = call(addr, "/partner/v1/whoami", *bearer).await;
        assert_eq!(status, 401, "{name}: {body}");
        assert_eq!(code(&body).as_deref(), Some("2001"), "{name}");
        assert_eq!(events(&sec, "partner_credential_invalid"), i + 1, "{name}");
    }
    assert_eq!(
        events(&sec, "access_denied"),
        1,
        "realm lain = access_denied"
    );

    // Klien dicabut: pemetaan dibaca ulang di setiap permintaan (tanpa cache).
    clients.clients.lock().unwrap().clear();
    let (status, _) = call(addr, "/partner/v1/whoami", Some(&ok)).await;
    assert_eq!(status, 401);

    // Pembaca gagal → 503, tidak pernah dilewatkan; bukan kejadian kredensial.
    *clients.failing.lock().unwrap() = true;
    let before = events(&sec, "partner_credential_invalid");
    let (status, body) = call(addr, "/partner/v1/whoami", Some(&ok)).await;
    assert_eq!(status, 503);
    assert_eq!(code(&body).as_deref(), Some("9003"));
    assert_eq!(events(&sec, "partner_credential_invalid"), before);

    // Klien integrasi bukan akun manusia: resolver akun dan penjaga sesi tidak pernah dipanggil.
    assert_eq!(*accounts.calls.lock().unwrap(), 0);
    // Endpoint publik tetap publik.
    assert_eq!(call(addr, "/health", None).await.0, 200);
}
