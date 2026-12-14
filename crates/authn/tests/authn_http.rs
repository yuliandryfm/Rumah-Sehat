//! Test lewat HTTP sungguhan di localhost (F1-T32, T1): klien JWKS [`HttpJwksSource`] terhadap server
//! JWKS uji, dan ekstraktor axum [`AuthContext`] (hanya konteks dari middleware, TD-15) dengan respons
//! envelope.

#![allow(clippy::unwrap_used, clippy::expect_used)] // berkas test

use authn::testing::{StaticJwks, TestRealmKey, jwks_document};
use authn::{
    Algorithm, AuthContext, AuthError, AuthState, Authenticator, AuthnConfig, Backend,
    ErrorRenderer, HttpJwksSource, MAX_JWKS_BYTES, Realm, RealmConfig, RequestRenderer,
};
use axum::Router;
use axum::extract::{Request, State};
use axum::http::header::CONTENT_TYPE;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use envelope::{ApiError, CommonError};
use foundation::{CorrelationId, FixedClock};
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const ISS: &str = "https://auth.ruang-sehat.invalid/realms/pasien";
const AUD: &str = "rs-api-pasien";
const NOW: OffsetDateTime = datetime!(2027-03-01 08:00:00 UTC);

/// Server JWKS uji: status, isi, dan jeda dapat diganti.
#[derive(Clone)]
struct JwksServer {
    reply: Arc<Mutex<(u16, Vec<u8>, u64)>>,
}

impl JwksServer {
    async fn spawn(status: u16, body: Vec<u8>) -> (Self, SocketAddr) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = Self {
            reply: Arc::new(Mutex::new((status, body, 0))),
        };
        let s = server.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    return;
                };
                let (status, body, delay_ms) = s.reply.lock().unwrap().clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let mut read = Vec::new();
                    while !read.windows(4).any(|w| w == b"\r\n\r\n") {
                        match sock.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => read.extend_from_slice(buf.get(..n).unwrap_or_default()),
                        }
                    }
                    tokio::time::sleep(StdDuration::from_millis(delay_ms)).await;
                    let head = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = sock.write_all(head.as_bytes()).await;
                    let _ = sock.write_all(&body).await;
                });
            }
        });
        (server, addr)
    }

    fn set(&self, status: u16, body: Vec<u8>, delay_ms: u64) {
        *self.reply.lock().unwrap() = (status, body, delay_ms);
    }
}

fn claims() -> Value {
    let now = NOW.unix_timestamp();
    json!({
        "iss": ISS, "aud": AUD, "sub": "6f1c1d1e-0000-4000-8000-000000000001",
        "typ": "Bearer", "azp": "app-pasien", "sid": "sesi-uji-1", "amr": ["pwd", "wa_otp"],
        "iat": now - 10, "exp": now + 300,
    })
}

fn authenticator(addr: SocketAddr, clock: Arc<FixedClock>) -> Authenticator {
    let jwks = HttpJwksSource::new(
        &format!("http://{addr}/realms/pasien/protocol/openid-connect/certs"),
        StdDuration::from_millis(500),
    )
    .unwrap();
    Authenticator::new(
        AuthnConfig::with_defaults(
            Backend::RuangSehat,
            vec![RealmConfig {
                realm: Realm::Pasien,
                issuer: ISS.into(),
                audiences: vec![AUD.into()],
                algorithms: vec![Algorithm::RS256],
                authorized_parties: vec![],
                jwks: Arc::new(jwks),
            }],
        ),
        clock,
    )
    .unwrap()
}

#[tokio::test]
async fn http_jwks_source_serves_keys_and_fails_closed() {
    let key = TestRealmKey::generate("k1").unwrap();
    let (server, addr) = JwksServer::spawn(200, jwks_document(&[key.jwk()])).await;
    let clock = Arc::new(FixedClock::new(NOW));
    let auth = authenticator(addr, clock.clone());
    let token = key.sign(&claims()).unwrap();
    assert_eq!(auth.verify(&token).await.unwrap().realm(), Realm::Pasien);

    let big = vec![b' '; MAX_JWKS_BYTES + 1];
    for (status, body, delay) in [
        (500, jwks_document(&[key.jwk()]), 0),
        (302, Vec::new(), 0),
        (200, b"bukan json".to_vec(), 0),
        (200, big, 0),
        (200, jwks_document(&[key.jwk()]), 2_000),
    ] {
        server.set(status, body, delay);
        // TTL 5 menit lewat: wajib ambil ulang; kegagalan = tolak (gagal-tertutup).
        clock.advance(time::Duration::minutes(6));
        let now = clock_now(&clock).unix_timestamp();
        let mut c = claims();
        c["iat"] = json!(now);
        c["exp"] = json!(now + 300);
        assert_eq!(
            auth.verify(&key.sign(&c).unwrap()).await.unwrap_err(),
            AuthError::KeysUnavailable,
            "status {status} delay {delay}"
        );
    }
}

fn clock_now(clock: &FixedClock) -> OffsetDateTime {
    foundation::Clock::now(clock)
}

#[tokio::test]
async fn unreachable_jwks_endpoint_fails_closed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let key = TestRealmKey::generate("k1").unwrap();
    let auth = authenticator(addr, Arc::new(FixedClock::new(NOW)));
    assert_eq!(
        auth.verify(&key.sign(&claims()).unwrap())
            .await
            .unwrap_err(),
        AuthError::KeysUnavailable
    );
}

// ----- ekstraktor axum -----
//
// TD-15: ekstraktor hanya menerima konteks yang dipasang middleware. Middleware uji di bawah meniru
// bagian autentikasi middleware penegak crate `authz` (validasi token lewat `AuthState`, penolakan
// envelope, pemasangan konteks dan `RequestRenderer`); test penegakan lengkap ada di crate `authz`.

struct EnvelopeRenderer;

impl ErrorRenderer for EnvelopeRenderer {
    fn render(&self, error: CommonError, correlation_id: CorrelationId) -> Response {
        let body = error.to_error_body(correlation_id, "https://d.example/problems");
        (
            error.http_status(),
            [(CONTENT_TYPE, "application/json")],
            // ID korelasi yang diterima renderer; isi respons tidak memuatnya (ADR-034 butir 4).
            [("x-uji-rendered-cid", correlation_id.to_string())],
            serde_json::to_vec(&body).unwrap(),
        )
            .into_response()
    }
}

async fn whoami(ctx: AuthContext) -> String {
    format!("{}:{}", ctx.realm(), ctx.subject())
}

async fn validate(State(auth): State<AuthState>, req: Request, next: Next) -> Response {
    let (mut parts, body) = req.into_parts();
    parts
        .extensions
        .insert(RequestRenderer::new(Arc::clone(auth.renderer())));
    match auth.authenticate_parts(&parts).await {
        Ok(ctx) => {
            parts.extensions.insert(ctx);
            next.run(Request::from_parts(parts, body)).await
        }
        Err(e) => auth.reject(&parts, e),
    }
}

/// `with_middleware = false`: ekstraktor tanpa middleware (endpoint yang lupa dipasangi penegak).
async fn spawn_app(auth: Authenticator, with_middleware: bool) -> SocketAddr {
    let state = AuthState::new(Arc::new(auth), Arc::new(EnvelopeRenderer));
    let mut app: Router = Router::new().route("/whoami", get(whoami));
    if with_middleware {
        app = app.layer(axum::middleware::from_fn_with_state(state, validate));
    }
    let app = app.layer(axum::middleware::from_fn(
        observability::correlation_middleware,
    ));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

async fn get_raw(addr: SocketAddr, headers: &[String]) -> (u16, Value, String) {
    let text = get_text(addr, headers).await;
    let status: u16 = text.get(9..12).unwrap().parse().unwrap();
    let body = text
        .split("\r\n\r\n")
        .nth(1)
        .unwrap_or_default()
        .to_string();
    let json = serde_json::from_str(&body).unwrap_or(Value::Null);
    (status, json, body)
}

/// Respons HTTP mentah (baris status, header, isi).
async fn get_text(addr: SocketAddr, headers: &[String]) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = String::from("GET /whoami HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n");
    for h in headers {
        req.push_str(h);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    String::from_utf8_lossy(&buf).into_owned()
}

#[tokio::test]
async fn extractor_uses_middleware_context_and_rejects_others_uniformly() {
    let key = TestRealmKey::generate("k1").unwrap();
    let (_server, addr) = JwksServer::spawn(200, jwks_document(&[key.jwk()])).await;
    let app = spawn_app(authenticator(addr, Arc::new(FixedClock::new(NOW))), true).await;

    let token = key.sign(&claims()).unwrap();
    let (status, _, body) = get_raw(app, &[format!("Authorization: Bearer {token}")]).await;
    assert_eq!(status, 200);
    assert_eq!(body, "pasien:6f1c1d1e-0000-4000-8000-000000000001");

    let cid = "01936f8e-9c01-7e02-8f03-1a2b3c4d5e6f";
    let other = TestRealmKey::generate("k1")
        .unwrap()
        .sign(&claims())
        .unwrap();
    let mut expired = claims();
    expired["exp"] = json!(NOW.unix_timestamp() - 3600);
    let expired = key.sign(&expired).unwrap();
    let cases: Vec<Vec<String>> = vec![
        vec![],
        vec!["Authorization: Basic dXNlcjpwYXNz".into()],
        vec![format!("Authorization: Bearer {other}")],
        vec![format!("Authorization: Bearer {expired}")],
        vec![
            format!("Authorization: Bearer {token}"),
            format!("Authorization: Bearer {token}"),
        ],
    ];
    let mut bodies = Vec::new();
    for mut h in cases {
        h.push(format!("X-Correlation-Id: {cid}"));
        let (status, json, body) = get_raw(app, &h).await;
        assert_eq!(status, 401, "{h:?}");
        assert_eq!(json["metadata"]["rc"], "2001");
        let text = get_text(app, &h).await;
        assert!(text.contains(&format!("\r\nx-uji-rendered-cid: {cid}\r\n")));
        assert!(!body.contains(&token));
        bodies.push(body);
    }
    // Isi respons identik untuk semua alasan (tanpa alasan rinci, coding-standards §3.3).
    assert!(bodies.windows(2).all(|w| w[0] == w[1]));
}

#[tokio::test]
async fn extractor_without_middleware_never_validates_token_and_returns_500() {
    // TD-15 (Medium): ekstraktor tidak lagi memvalidasi token sendiri (jalur itu melewati resolver akun
    // dan sesi yang dicabut, KU-10). Token sah pun tidak menghasilkan konteks; JWKS tidak pernah diambil.
    let key = TestRealmKey::generate("k1").unwrap();
    let jwks = Arc::new(StaticJwks::new(jwks_document(&[key.jwk()])));
    let auth = Authenticator::new(
        AuthnConfig::with_defaults(
            Backend::RuangSehat,
            vec![RealmConfig {
                realm: Realm::Pasien,
                issuer: ISS.into(),
                audiences: vec![AUD.into()],
                algorithms: vec![Algorithm::RS256],
                authorized_parties: vec![],
                jwks: jwks.clone(),
            }],
        ),
        Arc::new(FixedClock::new(NOW)),
    )
    .unwrap();
    let app = spawn_app(auth, false).await;
    let token = key.sign(&claims()).unwrap();
    for headers in [vec![format!("Authorization: Bearer {token}")], vec![]] {
        let (status, _, body) = get_raw(app, &headers).await;
        assert_eq!(status, 500, "{headers:?}");
        assert!(!body.contains("pasien:"), "{body}");
    }
    assert_eq!(jwks.fetches(), 0);
}

#[tokio::test]
async fn middleware_returns_503_when_jwks_unavailable() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = listener.local_addr().unwrap();
    drop(listener);
    let key = TestRealmKey::generate("k1").unwrap();
    let app = spawn_app(authenticator(dead, Arc::new(FixedClock::new(NOW))), true).await;
    let token = key.sign(&claims()).unwrap();
    let (status, json, _) = get_raw(app, &[format!("Authorization: Bearer {token}")]).await;
    assert_eq!(status, 503);
    assert_eq!(json["metadata"]["rc"], "9003");
}
