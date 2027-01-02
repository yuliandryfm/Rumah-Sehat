//! Pembantu test: server sungguhan di localhost, klien HTTP/1.1 mentah, dan perangkat autentikasi uji
//! (kunci realm uji + JWKS statis dari `authn::testing`, tanpa Keycloak; coding-standards §7.2).
#![allow(dead_code)] // tiap berkas test memakai sebagian
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)] // berkas pembantu test

use authn::testing::{StaticJwks, TestRealmKey, jwks_document};
use authn::{
    Algorithm, AuthContext, AuthState, Authenticator, AuthnConfig, Backend, Realm, RealmConfig,
};
use authz::{DenialSink, PrincipalResolver, ResolveFuture, RevocationFuture, SessionGuard};
use crypto::{
    Container, CryptoError, DataKey, DataKeyFuture, DataKeyRecord, DataKeyring, NewDataKey,
    NikBlindIndexKeyring, secret_bytes,
};
use foundation::{Clock, SystemClock};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::http_support::EnvelopeRenderer;
use rs_backend::modules::identity::api::{
    AccountDirectory, CorporateHrAccounts, ProvisionerNotConfigured,
};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::modules::platform::api::{FileStorage, FileStorageConfig, ReadinessCheck};
use rs_backend::modules::profile::api::IdentityServices;
use rs_backend::rate_limit::{RateBudget, RateLimiter};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use valkey::{Valkey, ValkeyConfig};

pub const TYPE_BASE: &str = "https://d.example/problems";
pub const ADMIN_ISS: &str = "https://auth.ruang-sehat.invalid/realms/admin";
pub const ADMIN_AUD: &str = "rs-backoffice-api";
pub const PASIEN_ISS: &str = "https://auth.ruang-sehat.invalid/realms/pasien";
pub const PASIEN_AUD: &str = "rs-patient-api";
pub const KORPORAT_ISS: &str = "https://auth.ruang-sehat.invalid/realms/korporat";
pub const KORPORAT_AUD: &str = "rs-corporate-api";
pub const NAKES_ISS: &str = "https://auth.ruang-sehat.invalid/realms/nakes";
pub const NAKES_AUD: &str = "rs-health-worker-api";
pub const INTEGRASI_ISS: &str = "https://auth.ruang-sehat.invalid/realms/integrasi";
pub const INTEGRASI_AUD: &str = "rs-partner-api";

pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap()
}

/// Layanan berkas dengan endpoint lokal yang tidak dipakai (cukup untuk endpoint tanpa object storage).
pub fn unused_file_storage() -> FileStorage {
    let env = EnvSource::from_pairs([
        ("DEPLOY_ENV", "local"),
        ("OBJECT_STORAGE_ENDPOINT", "http://127.0.0.1:9"),
        ("OBJECT_STORAGE_REGION", "us-east-1"),
        ("OBJECT_STORAGE_ADDRESSING", "path"),
        ("OBJECT_STORAGE_ACCESS_KEY_ID", "sintetis-uji-akses"),
        (
            "OBJECT_STORAGE_SECRET_ACCESS_KEY",
            "sintetis-uji-rahasia-0123456789abcdef",
        ),
        ("OBJECT_STORAGE_BUCKET_PREFIX", "rs-uji-"),
    ]);
    FileStorage::new(&FileStorageConfig::load(&env).unwrap()).unwrap()
}

/// Keyring DEK yang selalu gagal seperti OpenBao tidak terjangkau (endpoint yang tidak memakai DEK).
pub struct UnreachableKeyring;

impl DataKeyring for UnreachableKeyring {
    fn create_data_key(&self, _container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        Box::pin(async { Err(CryptoError::KmsUnavailable) })
    }

    fn open_data_key<'a>(
        &'a self,
        _record: &'a DataKeyRecord,
        _expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        Box::pin(async { Err(CryptoError::KmsUnavailable) })
    }
}

/// Use case identitas dengan dependensi yang tidak dipakai (test endpoint selain identitas pasien):
/// keyring gagal, kunci blind index sintetis, Valkey tidak terjangkau.
pub fn unused_identity_services(pool: PgPool, files: Arc<FileStorage>) -> Arc<IdentityServices> {
    let valkey = Valkey::connect_lazy(&ValkeyConfig {
        url: foundation::Sensitive::new("redis://127.0.0.1:9".to_string()),
        op_timeout: std::time::Duration::from_millis(50),
    })
    .unwrap();
    Arc::new(IdentityServices::new(
        pool,
        Arc::new(SystemClock),
        files,
        Arc::new(UnreachableKeyring),
        Arc::new(NikBlindIndexKeyring::new(vec![(1, secret_bytes(vec![7u8; 32]))]).unwrap()),
        valkey,
    ))
}

/// Pembatas laju longgar untuk test yang tidak menguji batas laju.
pub fn roomy_limiter() -> Arc<RateLimiter> {
    Arc::new(RateLimiter::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }))
}

/// Pool yang tidak pernah tersambung (untuk test tanpa database).
pub fn unreachable_pool() -> PgPool {
    PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(200))
        .connect_lazy("postgres://uji:uji@127.0.0.1:9/uji")
        .unwrap()
}

/// Kunci realm uji `admin`, `pasien`, `korporat`, `nakes`, dan `integrasi`.
pub struct TestKeys {
    pub admin: TestRealmKey,
    pub pasien: TestRealmKey,
    pub korporat: TestRealmKey,
    pub nakes: TestRealmKey,
    pub integrasi: TestRealmKey,
}

impl TestKeys {
    pub fn generate() -> Self {
        Self {
            admin: TestRealmKey::generate("kid-admin").unwrap(),
            pasien: TestRealmKey::generate("kid-pasien").unwrap(),
            korporat: TestRealmKey::generate("kid-korporat").unwrap(),
            nakes: TestRealmKey::generate("kid-nakes").unwrap(),
            integrasi: TestRealmKey::generate("kid-integrasi").unwrap(),
        }
    }
}

/// Validator token realm `admin`, `pasien`, `korporat`, `nakes`, dan `integrasi` (kunci uji; realm `integrasi` Keycloak
/// belum ada sebagai kode, US-1401) seperti konfigurasi proses `api` dengan Partner Integration API aktif.
pub fn auth_state(keys: &TestKeys, clock: Arc<dyn Clock>) -> AuthState {
    let admin = RealmConfig {
        realm: Realm::Admin,
        issuer: ADMIN_ISS.to_string(),
        audiences: vec![ADMIN_AUD.to_string()],
        algorithms: vec![Algorithm::RS256],
        authorized_parties: vec![],
        jwks: Arc::new(StaticJwks::new(jwks_document(&[keys.admin.jwk()]))),
    };
    let pasien = RealmConfig {
        realm: Realm::Pasien,
        issuer: PASIEN_ISS.to_string(),
        audiences: vec![PASIEN_AUD.to_string()],
        algorithms: vec![Algorithm::RS256],
        authorized_parties: vec![],
        jwks: Arc::new(StaticJwks::new(jwks_document(&[keys.pasien.jwk()]))),
    };
    let korporat = RealmConfig {
        realm: Realm::Korporat,
        issuer: KORPORAT_ISS.to_string(),
        audiences: vec![KORPORAT_AUD.to_string()],
        algorithms: vec![Algorithm::RS256],
        authorized_parties: vec![],
        jwks: Arc::new(StaticJwks::new(jwks_document(&[keys.korporat.jwk()]))),
    };
    let nakes = RealmConfig {
        realm: Realm::Nakes,
        issuer: NAKES_ISS.to_string(),
        audiences: vec![NAKES_AUD.to_string()],
        algorithms: vec![Algorithm::RS256],
        authorized_parties: vec![],
        jwks: Arc::new(StaticJwks::new(jwks_document(&[keys.nakes.jwk()]))),
    };
    let integrasi = RealmConfig {
        realm: Realm::Integrasi,
        issuer: INTEGRASI_ISS.to_string(),
        audiences: vec![INTEGRASI_AUD.to_string()],
        algorithms: vec![Algorithm::RS256],
        authorized_parties: vec![],
        jwks: Arc::new(StaticJwks::new(jwks_document(&[keys.integrasi.jwk()]))),
    };
    let authenticator = Authenticator::new(
        AuthnConfig::with_defaults(
            Backend::RuangSehat,
            vec![admin, pasien, korporat, nakes, integrasi],
        ),
        clock,
    )
    .unwrap();
    AuthState::new(
        Arc::new(authenticator),
        Arc::new(EnvelopeRenderer::new(TYPE_BASE)),
    )
}

/// Token akses bergaya Keycloak untuk `sub` (berlaku 5 menit dari jam sistem).
pub fn token(key: &TestRealmKey, iss: &str, aud: &str, sub: &str) -> String {
    token_with_auth_time(key, iss, aud, sub, None)
}

/// Seperti [`token`], dengan klaim `auth_time` (detik Unix) bila diberikan (autentikasi ulang, KEPUTUSAN-910).
pub fn token_with_auth_time(
    key: &TestRealmKey,
    iss: &str,
    aud: &str,
    sub: &str,
    auth_time: Option<i64>,
) -> String {
    let now = SystemClock.now().unix_timestamp();
    let mut claims = json!({
        "iss": iss, "aud": aud, "sub": sub, "typ": "Bearer",
        "sid": "sesi-uji", "azp": "rs-backoffice-bff", "iat": now - 5, "exp": now + 300,
    });
    if let Some(at) = auth_time {
        claims["auth_time"] = json!(at);
    }
    // Realm `pasien` dan `nakes` wajib bukti faktor kedua di `amr` (TD-454, US-202 B2), seperti token klien
    // `rs-pasien-mobile` dan `rs-nakes-mobile`.
    if iss.ends_with("/realms/pasien") || iss.ends_with("/realms/nakes") {
        claims
            .as_object_mut()
            .unwrap()
            .insert("amr".into(), json!(["pwd", "wa_otp"]));
    }
    key.sign(&claims).unwrap()
}

/// Token akses klien integrasi rekanan (realm `integrasi`, gaya Keycloak client credentials: `azp` = client ID, tanpa
/// `sid`), berlaku 5 menit dari jam sistem.
pub fn client_token(key: &TestRealmKey, client_id: &str) -> String {
    let now = SystemClock.now().unix_timestamp();
    key.sign(&json!({
        "iss": INTEGRASI_ISS, "aud": INTEGRASI_AUD, "sub": format!("service-account-{client_id}"), "typ": "Bearer",
        "azp": client_id, "iat": now - 5, "exp": now + 300,
    }))
    .unwrap()
}

/// Resolver yang tidak mengenal akun mana pun (untuk test endpoint publik).
pub struct NoAccounts;

impl PrincipalResolver for NoAccounts {
    fn resolve<'a>(&'a self, _ctx: &'a AuthContext) -> ResolveFuture<'a> {
        Box::pin(async { Ok(None) })
    }
}

impl SessionGuard for NoAccounts {
    fn is_revoked<'a>(&'a self, _ctx: &'a AuthContext) -> RevocationFuture<'a> {
        Box::pin(async { Ok(true) })
    }
}

/// Resolver akun dan penjaga sesi sungguhan (modul identity, F1-T33) di atas `pool`, dengan Valkey yang
/// tidak terjangkau sehingga jalur cadangan PostgreSQL (RT-18) yang diuji.
pub fn account_directory(pool: PgPool) -> Arc<AccountDirectory> {
    let valkey = Valkey::connect_lazy(&ValkeyConfig {
        url: foundation::Sensitive::new("redis://127.0.0.1:9".to_string()),
        op_timeout: std::time::Duration::from_millis(50),
    })
    .unwrap();
    Arc::new(AccountDirectory::new(
        pool,
        valkey,
        Arc::new(SystemClock),
        std::time::Duration::from_secs(30),
    ))
}

/// Kelola anggota HR (F1-T107) di atas `pool`, dengan resolver akun tanpa Valkey dan tanpa penyedia
/// Keycloak (sama dengan proses `api` saat ini).
pub fn corporate_hr(pool: PgPool) -> Arc<CorporateHrAccounts> {
    Arc::new(CorporateHrAccounts::new(
        pool.clone(),
        Arc::new(SystemClock),
        account_directory(pool),
        Arc::new(ProvisionerNotConfigured),
    ))
}

/// Tangkapan dana sintetis untuk pesanan pasien `order` yang masih "Menunggu pembayaran" (US-802 slice 2): sejak
/// migrasi 20261217900000 proyeksi pesanan hanya boleh menjadi "Terkonfirmasi" bila ada `payment_capture`
/// (`tg_order_state_paid_guard`). Dipakai fixture yang memaksa status Terkonfirmasi tanpa jalur pembayaran; jalur
/// pembayaran sungguhan diuji di `payment_patient_registration`. Ditulis sebagai role migrasi: tarif baru berlaku
/// tahun 2999 (tidak pernah tampil sebagai metode berlaku), margin 0% dari aturan rekanan berlaku lama, harga
/// rekanan memakai baris yang ada (atau baris lama baru), sehingga harga berlaku test lain tidak berubah.
pub async fn patient_order_capture_fixture(order: foundation::Uuid) {
    use foundation::new_id;
    let owner_url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_OWNER_URL")
        .unwrap();
    let owner = PgPoolOptions::new()
        .max_connections(1)
        .connect(owner_url.expose())
        .await
        .unwrap();
    let (account, partner): (foundation::Uuid, foundation::Uuid) = sqlx::query_as(
        "SELECT p.account_id, o.partner_id FROM app.patient_order o JOIN app.patient p ON p.id = o.patient_id \
          WHERE o.id = $1",
    )
    .bind(order)
    .fetch_one(&owner)
    .await
    .unwrap();
    let existing: Option<(foundation::Uuid, i64)> = sqlx::query_as(
        "SELECT p.id, p.price_idr FROM app.partner_service_price p \
           JOIN app.partner_service_offer f ON f.id = p.partner_service_offer_id \
          WHERE f.partner_id = $1 AND p.deleted_at IS NULL ORDER BY p.effective_from LIMIT 1",
    )
    .bind(partner)
    .fetch_optional(&owner)
    .await
    .unwrap();
    let (price_id, price) = match existing {
        Some(p) => p,
        None => {
            let id = new_id();
            sqlx::query(
                "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                        max_participants, effective_from) \
                 SELECT $1, f.id, 100000, 1, 1, TIMESTAMPTZ '2000-01-01 00:00:00+00' \
                   FROM app.partner_service_offer f WHERE f.partner_id = $2 ORDER BY f.id LIMIT 1",
            )
            .bind(id)
            .bind(partner)
            .execute(&owner)
            .await
            .unwrap();
            (id, 100_000)
        }
    };
    let (rule, fee, lock, attempt, receipt) = (new_id(), new_id(), new_id(), new_id(), new_id());
    let mut suffix = [0u8; 6];
    crypto::fill_random(&mut suffix).unwrap();
    const ALPHABET: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let suffix: String = suffix
        .iter()
        .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()]))
        .collect();
    let code = format!("VIRTUAL_ACCOUNT_FIXTURE{suffix}");
    let mut tx = owner.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
         VALUES ($1, $2, 'percent', 0, TIMESTAMPTZ '2000-01-01 00:00:00+00') \
         ON CONFLICT (partner_id, effective_from) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(rule)
    .bind(partner)
    .execute(&mut *tx)
    .await
    .unwrap();
    let rule: foundation::Uuid = sqlx::query_scalar(
        "SELECT id FROM app.margin_rule WHERE partner_id = $1 AND deleted_at IS NULL \
           AND effective_from = TIMESTAMPTZ '2000-01-01 00:00:00+00'",
    )
    .bind(partner)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
             effective_from) \
         VALUES ($1, 'patient', $2, 'Fixture', 'none', 'patient', TIMESTAMPTZ '2999-01-01 00:00:00+00')",
    )
    .bind(fee)
    .bind(&code)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, margin_rule_id, \
             margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, \
             service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, \
             transaction_fee_idr, expected_partner_share_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, 'percent', 0, $6, 0, $6, 0, $7, $8, 0, $6, $6)",
    )
    .bind(lock)
    .bind(account)
    .bind(order)
    .bind(price_id)
    .bind(rule)
    .bind(price)
    .bind(fee)
    .bind(&code)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, \
             gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 1, \
                 now() + interval '1 second')",
    )
    .bind(attempt)
    .bind(account)
    .bind(order)
    .bind(lock)
    .bind(new_id())
    .bind(&suffix)
    .bind(&code)
    .bind(price)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, received_at, \
             outcome) VALUES ($1, $2, $3, $4, now(), 'captured')",
    )
    .bind(receipt)
    .bind(attempt)
    .bind(order)
    .bind(price)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(new_id())
    .bind(order)
    .bind(receipt)
    .bind(attempt)
    .bind(price)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// Menjalankan router lengkap di localhost dengan `ConnectInfo` (alamat klien untuk audit dan batas laju).
pub async fn spawn_app(
    state: AppState,
    auth: AuthState,
    resolver: Arc<dyn PrincipalResolver>,
    sessions: Arc<dyn SessionGuard>,
) -> SocketAddr {
    spawn_app_with_denials(
        state,
        auth,
        resolver,
        sessions,
        DenialSink::start(64, 1, None).unwrap(),
    )
    .await
}

/// Seperti [`spawn_app`], dengan antrean penolakan `denials` milik test (misalnya dengan `AuditDenialRecorder`
/// supaya E-05 hasil gagal tertulis di `audit_outbox`).
pub async fn spawn_app_with_denials(
    state: AppState,
    auth: AuthState,
    resolver: Arc<dyn PrincipalResolver>,
    sessions: Arc<dyn SessionGuard>,
    denials: DenialSink,
) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = build_router(state, auth, resolver, sessions, denials).unwrap();
    tokio::spawn(async move {
        app.serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
    });
    addr
}

/// Server tanpa database dan tanpa akun (endpoint kesehatan dan penolakan).
pub async fn spawn(readiness: Vec<Arc<dyn ReadinessCheck>>) -> SocketAddr {
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let keys = TestKeys::generate();
    let files = Arc::new(unused_file_storage());
    let state = AppState::new(
        TYPE_BASE,
        readiness,
        AppServices {
            pool: unreachable_pool(),
            clock: Arc::clone(&clock),
            identity: unused_identity_services(unreachable_pool(), Arc::clone(&files)),
            files,
            public_content_limit: roomy_limiter(),
            public_image_limit: roomy_limiter(),
            corporate_hr: corporate_hr(unreachable_pool()),
            consent_text_limit: roomy_limiter(),
        },
    );
    // Partner Integration API aktif supaya endpoint `/partner/v1/` ikut sapuan 401 (tanpa database: klien tidak pernah
    // dicari karena token sudah ditolak).
    let state = state.with_partner_api(PartnerApiServices::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }));
    spawn_app(
        state,
        auth_state(&keys, clock),
        Arc::new(NoAccounts),
        Arc::new(NoAccounts),
    )
    .await
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap()
    }
}

pub async fn request(addr: SocketAddr, method: &str, path: &str, extra: &[&str]) -> Resp {
    request_with_body(addr, method, path, extra, None).await
}

/// Permintaan dengan badan JSON opsional (`Content-Type: application/json` ditambahkan bila ada badan).
pub async fn request_json(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra: &[&str],
    body: &Value,
) -> Resp {
    let text = body.to_string();
    let mut headers: Vec<&str> = extra.to_vec();
    headers.push("Content-Type: application/json");
    request_with_body(addr, method, path, &headers, Some(text.as_bytes())).await
}

pub async fn request_with_body(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra: &[&str],
    body: Option<&[u8]>,
) -> Resp {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let body = body.unwrap_or_default();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for h in extra {
        req.push_str(h);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    let mut bytes = req.into_bytes();
    bytes.extend_from_slice(body);
    s.write_all(&bytes).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let text = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").unwrap();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let r = Resp {
        status,
        headers,
        body: body.to_string(),
    };
    assert_envelope(method, path, &r);
    r
}

/// Endpoint yang suksesnya berkas, dibaca dari `openapi/*.json` (respons 2xx tanpa `application/json`), dengan
/// media type `media` yang tertulis di sana.
fn is_file_endpoint(method: &str, path: &str, media: &str) -> bool {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../openapi");
    std::fs::read_dir(dir).unwrap().any(|file| {
        let file = file.unwrap().path();
        if file.extension().is_none_or(|e| e != "json") {
            return false;
        }
        let text = std::fs::read_to_string(file).unwrap();
        let doc: Value = serde_json::from_str(&text).unwrap();
        doc["paths"].as_object().unwrap().iter().any(|(p, ops)| {
            path_matches(p, path)
                && ops[method.to_lowercase()]["responses"]
                    .as_object()
                    .is_some_and(|rs| {
                        rs.iter().any(|(s, r)| {
                            s.starts_with('2')
                                && r["content"].get("application/json").is_none()
                                && r["content"].get(media).is_some()
                        })
                    })
        })
    })
}

/// Setiap respons yang dilihat test memakai envelope ADR-034; hanya sukses endpoint berkas yang dikecualikan.
pub fn assert_envelope(method: &str, path: &str, r: &Resp) {
    let at = format!("{method} {path} {}: {}", r.status, r.body);
    let media = r.header("content-type").unwrap_or_default();
    let media = media.split(';').next().unwrap_or_default().trim();
    if media != "application/json" {
        assert!(
            r.status < 300 && is_file_endpoint(method, path, media),
            "respons tanpa envelope: {at}"
        );
        return;
    }
    if method == "HEAD" {
        return;
    }
    let v = r.json();
    let keys = |v: &Value| -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    };
    assert_eq!(keys(&v), ["data", "metadata"].map(String::from), "{at}");
    let rc = v["metadata"]["rc"].as_str().expect("rc string");
    assert!(
        rc.len() == 4 && rc.bytes().all(|b| b.is_ascii_digit()),
        "{at}"
    );
    assert_eq!(rc == "0000", r.status < 300, "{at}");
    assert!(
        v["metadata"]["message"]
            .as_str()
            .is_some_and(|m| !m.is_empty()),
        "{at}"
    );
    assert!(v["data"].is_object(), "{at}");
    for e in v["metadata"]
        .get("errors")
        .map_or(&[][..], |e| e.as_array().unwrap())
    {
        let field = keys(e);
        assert_eq!(field.len(), 3, "{at}");
        for k in ["field", "message", "code"] {
            assert!(e[k].is_string(), "{at}");
        }
    }
    if r.status >= 300 {
        assert_eq!(v["data"], json!({}), "{at}");
    }
    for k in keys(&v["metadata"]) {
        assert!(["rc", "message", "errors"].contains(&k.as_str()), "{at}");
    }
    // Isi tidak lagi memuat ID korelasi, jadi yang dijaga adalah header: ada dan berformat UUID.
    assert!(
        r.header("x-correlation-id")
            .is_some_and(|h| foundation::CorrelationId::parse(h).is_ok()),
        "{at}"
    );
    ENVELOPED.with_borrow_mut(|seen| seen.push((method.into(), path.into(), r.status)));
}

thread_local! {
    /// Respons yang lolos `assert_envelope` di thread ini: metode, jalur, status. Isolasi antartest mengandaikan satu
    /// thread per test (bawaan libtest); dengan `--test-threads=1` test berbagi thread dan catatan ini.
    static ENVELOPED: std::cell::RefCell<Vec<(String, String, u16)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Test ini sudah menerima respons sukses dari `method path` (jalur OpenAPI) yang lolos `assert_envelope`.
/// `tests/endpoint_envelope_coverage.rs` mewajibkan satu panggilan per endpoint.
pub fn assert_sukses(method: &str, path: &str) {
    assert_enveloped(method, path, |s| s < 300);
}

/// Seperti [`assert_sukses`], untuk respons galat.
pub fn assert_gagal(method: &str, path: &str) {
    assert_enveloped(method, path, |s| s >= 400);
}

/// Jalur galat endpoint `method path` yang tidak punya galat sendiri: `wrong_method` dijawab 404 (KU-03).
pub fn assert_metode_salah(method: &str, path: &str, wrong_method: &str) {
    assert_ne!(method, wrong_method);
    assert_enveloped(wrong_method, path, |s| s == 404);
}

fn assert_enveloped(method: &str, path: &str, status: fn(u16) -> bool) {
    let found = ENVELOPED.with_borrow(|seen| {
        seen.iter()
            .any(|(m, p, s)| m == method && path_matches(path, p) && status(*s))
    });
    assert!(
        found,
        "test ini tidak menerima respons itu dari {method} {path}"
    );
}

fn path_matches(template: &str, path: &str) -> bool {
    let path = path.split('?').next().unwrap_or(path);
    template.split('/').count() == path.split('/').count()
        && template
            .split('/')
            .zip(path.split('/'))
            .all(|(t, p)| t == p || (t.starts_with('{') && !p.is_empty()))
}

/// Permintaan tanpa badan; mengembalikan status, header, dan isi mentah (untuk respons biner).
pub async fn request_raw(
    addr: SocketAddr,
    method: &str,
    path: &str,
    extra: &[&str],
) -> (u16, Vec<(String, String)>, Vec<u8>) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 0\r\n"
    );
    for h in extra {
        req.push_str(h);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await.unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..split]).into_owned();
    let body = buf[split + 4..].to_vec();
    let mut lines = head.lines();
    let status = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    let r = Resp {
        status,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    };
    assert_envelope(method, path, &r);
    (status, r.headers, body)
}

/// Kunci pajak per pihak (CR-057 Paket 1B) untuk harga terkunci `order` yang disisipkan fixture lewat SQL di
/// transaksi yang sama (`tg_co_price_lock_requires_tax_lock` memeriksa saat commit). Profil pajak klinik dan Ruang
/// Sehat serta perlakuan PPN biaya platform disisipkan sudah terhapus lunak (pola tarif fixture TD-380), sehingga
/// pengaturan yang berlaku bagi test lain tidak berubah. Kedua pihak PKP sintetis (NPWP dummy nol), perlakuan klinik =
/// tanda jenis layanan (diisi dari harga terkunci bila belum ditandai), perlakuan biaya platform = perlakuan agregat
/// harga terkunci. Bukan data pajak sungguhan.
pub async fn fixture_tax_lock(conn: &mut sqlx::PgConnection, order: foundation::Uuid) {
    let (partner_profile, platform_profile, fee) = (
        foundation::new_id(),
        foundation::new_id(),
        foundation::new_id(),
    );
    sqlx::query!(
        "UPDATE app.service_type st SET tax_treatment = l.tax_treatment \
           FROM app.corporate_order_price_lock l \
           JOIN app.partner_service_offer o ON o.id = l.partner_service_offer_id \
          WHERE l.corporate_order_id = $1 AND st.id = o.service_type_id AND st.tax_treatment IS NULL",
        order,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_tax_profile (id, partner_id, is_pkp, npwp, effective_from, deleted_at, delete_reason) \
         SELECT $1, l.partner_id, true, '0000000000000000', now(), now(), 'fixture kunci pajak' \
           FROM app.corporate_order_price_lock l WHERE l.corporate_order_id = $2",
        partner_profile,
        order,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.platform_tax_profile (id, is_pkp, npwp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, true, '0000000000000000', now(), now(), 'fixture kunci pajak')",
        platform_profile,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_fee_tax_treatment (id, fee_kind, tax_treatment, effective_from, deleted_at, delete_reason) \
         SELECT $1, 'platform_fee', l.tax_treatment, now(), now(), 'fixture kunci pajak' \
           FROM app.corporate_order_price_lock l WHERE l.corporate_order_id = $2",
        fee,
        order,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_tax_lock \
             (id, created_by, corporate_order_id, partner_id, partner_tax_profile_id, platform_tax_profile_id, \
              platform_fee_tax_treatment_id, partner_is_pkp, platform_is_pkp, partner_tax_treatment, \
              platform_tax_treatment, tax_rate_id, tax_rate_bp, partner_tax_base_idr, platform_tax_base_idr, \
              partner_tax_idr, platform_tax_idr) \
         SELECT $1, l.created_by, l.corporate_order_id, l.partner_id, $2, $3, $4, true, true, st.tax_treatment, \
                l.tax_treatment, l.tax_rate_id, l.tax_rate_bp, \
                CASE WHEN st.tax_treatment = 'taxable' THEN l.partner_unit_price_idr * l.billed_participants ELSE 0 END, \
                CASE WHEN l.tax_treatment = 'taxable' THEN l.unit_margin_idr * l.billed_participants ELSE 0 END, \
                l.partner_tax_idr, l.platform_tax_idr \
           FROM app.corporate_order_price_lock l \
           JOIN app.partner_service_offer o ON o.id = l.partner_service_offer_id \
           JOIN app.service_type st ON st.id = o.service_type_id \
          WHERE l.corporate_order_id = $5",
        foundation::new_id(),
        partner_profile,
        platform_profile,
        fee,
        order,
    )
    .execute(&mut *conn)
    .await
    .unwrap();
}

// ------------------------------------------------------------------ jadwal pesanan korporat (kunci dan perubahan)

/// Perubahan jadwal berikutnya pesanan korporat `order` milik `client` (revisi terakhir + 1, KEPUTUSAN-1791) ke `days`
/// hari dari sekarang, pada koneksi atau transaksi `conn`, dengan bentuk yang sama dengan `schedule_change.rs`: zona
/// waktu = salinan `partner.time_zone` rekanan pelaksana saat perubahan (AB-40, TD-2818). Penjaga
/// `tg_co_schedule_change_guard` tetap berlaku (pesanan Terjadwal, invoice Lunas, revisi berurutan dari jadwal berlaku)
/// dan mengunci proyeksi pesanan `FOR UPDATE` sampai transaksi `conn` selesai. Jadwal berlaku dibaca langsung dari
/// tabel (bukan `app.fn_co_effective_schedule`), supaya fixture tidak bergantung pada fungsi yang diuji.
pub async fn move_corporate_schedule_on(
    conn: &mut sqlx::PgConnection,
    order: foundation::Uuid,
    client: foundation::Uuid,
    admin: foundation::Uuid,
    days: i32,
) {
    sqlx::query(
        "WITH cur AS ( \
           SELECT COALESCE((SELECT c.revision FROM app.corporate_order_schedule_change c \
                             WHERE c.corporate_order_id = $3 ORDER BY c.revision DESC LIMIT 1), 0) AS revision, \
                  COALESCE((SELECT c.starts_at FROM app.corporate_order_schedule_change c \
                             WHERE c.corporate_order_id = $3 ORDER BY c.revision DESC LIMIT 1), \
                           (SELECT s.starts_at FROM app.corporate_order_schedule s \
                             WHERE s.corporate_order_id = $3)) AS starts_at, \
                  (SELECT p.time_zone FROM app.corporate_order o JOIN app.partner p ON p.id = o.partner_id \
                    WHERE o.id = $3) AS time_zone) \
         INSERT INTO app.corporate_order_schedule_change \
             (id, created_by, corporate_order_id, corporate_client_id, revision, starts_at, previous_starts_at, \
              time_zone, reason_code) \
         SELECT $1, $2, $3, $4, cur.revision + 1, now() + make_interval(days => $5), \
                cur.starts_at, cur.time_zone, 'company_request' FROM cur",
    )
    .bind(foundation::new_id())
    .bind(admin)
    .bind(order)
    .bind(client)
    .bind(days)
    .execute(conn)
    .await
    .unwrap();
}

/// Transaksi pengubah jadwal yang belum di-commit ([`move_corporate_schedule_on`]): proyeksi pesanan terkunci oleh
/// penjaga `tg_co_schedule_change_guard`. Mengembalikan transaksi dan PID backend-nya (untuk [`wait_until_blocked`]).
pub async fn pending_corporate_reschedule(
    app: &PgPool,
    order: foundation::Uuid,
    client: foundation::Uuid,
    admin: foundation::Uuid,
    days: i32,
) -> (sqlx::Transaction<'static, sqlx::Postgres>, i32) {
    let mut tx = app.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    move_corporate_schedule_on(&mut tx, order, client, admin, days).await;
    (tx, pid)
}

/// Menunggu sampai ada backend yang menunggu kunci milik backend `holder` (`pg_blocking_pids`; `observer` = pool yang
/// dapat melihat semua sesi, mis. pemilik). Bukan jeda tetap: hasil test tidak bergantung pada lama tunggu, batas 10
/// detik hanya mencegah test menggantung.
pub async fn wait_until_blocked(observer: &PgPool, holder: i32) {
    let mut blocked = false;
    for _ in 0..1000 {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY (pg_blocking_pids(pid))",
        )
        .bind(holder)
        .fetch_one(observer)
        .await
        .unwrap();
        if n > 0 {
            blocked = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(
        blocked,
        "tidak ada pencatat yang menunggu kunci proyeksi pesanan"
    );
}

/// Gerbang pesanan dengan kunci, bentuk sama dengan `corporate/order/attendance.rs::lock_order_gate` (jadwal berlaku
/// lewat `app.fn_co_effective_schedule`, TD-2817), pada transaksi `conn`: apakah hari layanan sudah tiba menurut
/// `clock_timestamp()` (`None` = tanpa jadwal).
pub async fn locked_corporate_gate_service_day_reached(
    conn: &mut sqlx::PgConnection,
    order: foundation::Uuid,
    client: foundation::Uuid,
) -> Option<bool> {
    sqlx::query_scalar::<_, Option<bool>>(
        "SELECT (clock_timestamp() AT TIME ZONE es.time_zone)::date >= (es.starts_at AT TIME ZONE es.time_zone)::date \
           FROM app.corporate_order_state st \
           LEFT JOIN LATERAL app.fn_co_effective_schedule(st.corporate_order_id, st.corporate_client_id) es ON true \
          WHERE st.corporate_order_id = $1 AND st.corporate_client_id = $2 \
          FOR UPDATE OF st",
    )
    .bind(order)
    .bind(client)
    .fetch_one(conn)
    .await
    .unwrap()
}

/// Pengajuan identitas sintetis berstatus `status` (`pending`, `approved`, `rejected`) sebagai permintaan efektif
/// penerima layanan `recipient` milik akun `account_id` (jalur tulis yang sama dengan Verifikator; pengajuan dan
/// keputusan sungguhan diuji di `profile_identity_*`). NIK dan foto tiruan, bukan data sungguhan. Dipakai test rilis
/// hasil peserta korporat (temuan P-1: hasil hanya untuk akun yang identitas terverifikasinya cocok). Dokumen memuat
/// swafoto memegang KTP (KEPUTUSAN-4007: syarat gerbang rilis korporat); tanpa swafoto lewat
/// [`identity_request_without_selfie`].
pub async fn identity_request(
    app: &PgPool,
    account_id: foundation::Uuid,
    recipient: foundation::Uuid,
    status: &str,
) -> foundation::Uuid {
    identity_request_with(app, account_id, recipient, status, true).await
}

/// Seperti [`identity_request`], tetapi dokumen TANPA swafoto memegang KTP (pengajuan sebelum KEPUTUSAN-4007 atau
/// akun yang tidak menyertakannya): gerbang rilis hasil korporat wajib menahan hasilnya.
pub async fn identity_request_without_selfie(
    app: &PgPool,
    account_id: foundation::Uuid,
    recipient: foundation::Uuid,
    status: &str,
) -> foundation::Uuid {
    identity_request_with(app, account_id, recipient, status, false).await
}

async fn identity_request_with(
    app: &PgPool,
    account_id: foundation::Uuid,
    recipient: foundation::Uuid,
    status: &str,
    selfie: bool,
) -> foundation::Uuid {
    use foundation::new_id;
    let (key, doc, request, file) = (new_id(), new_id(), new_id(), new_id());
    let selfie_file = selfie.then(new_id);
    sqlx::query(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'identity_document', $2, '\\x01', 'uji')",
    )
    .bind(key)
    .bind(doc)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
    )
    .bind(file)
    .bind(format!("uji/{}", file.simple()))
    .execute(app)
    .await
    .unwrap();
    if let Some(selfie_file) = selfie_file {
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'identity_document', $2, 'ktp_selfie', 'image/jpeg', 1024, '\\x00', now())",
        )
        .bind(selfie_file)
        .bind(format!("uji/{}", selfie_file.simple()))
        .execute(app)
        .await
        .unwrap();
    }
    let mut bidx = [0u8; 32];
    crypto::fill_random(&mut bidx).unwrap();
    let mut nik_enc = vec![1u8];
    nik_enc.extend(std::iter::repeat_n(7u8, 40));
    sqlx::query(
        "INSERT INTO app.identity_document (id, care_recipient_id, document_type, nik_enc, nik_bidx, \
                                            nik_bidx_key_version, nik_last4, data_key_id, file_id, selfie_file_id) \
         VALUES ($1, $2, 'ktp', $3, $4, 1, '1234', $5, $6, $7)",
    )
    .bind(doc)
    .bind(recipient)
    .bind(nik_enc)
    .bind(bidx.to_vec())
    .bind(key)
    .bind(file)
    .bind(selfie_file)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request (id, care_recipient_id, identity_document_id, trigger_type) \
         VALUES ($1, $2, $3, 'document_submitted')",
    )
    .bind(request)
    .bind(recipient)
    .bind(doc)
    .execute(app)
    .await
    .unwrap();
    // Nama dan tanggal lahir yang diajukan dipaku dari profil saat ini, sama dengan jalur aplikasi
    // (`profile::repo::insert_request`, review DBA k33 BLOKIR-1).
    sqlx::query(
        "INSERT INTO app.identity_verification_request_identity \
           (id, identity_verification_request_id, care_recipient_id, full_name, birth_date) \
         SELECT $1, $2, cr.id, cr.full_name, cr.birth_date FROM app.care_recipient cr WHERE cr.id = $3",
    )
    .bind(new_id())
    .bind(request)
    .bind(recipient)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request_status_event \
           (id, identity_verification_request_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'pending', 'patient', $3, $4)",
    )
    .bind(new_id())
    .bind(request)
    .bind(account_id)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    let mut version = 1;
    if status != "pending" {
        let reason = (status == "rejected").then_some("photo_unreadable");
        sqlx::query(
            "INSERT INTO app.identity_verification_request_status_event \
               (id, identity_verification_request_id, version, from_status, to_status, reason_code, actor_type, \
                correlation_id) \
             VALUES ($1, $2, 2, 'pending', $3, $4, 'rs_admin', $5)",
        )
        .bind(new_id())
        .bind(request)
        .bind(status)
        .bind(reason)
        .bind(new_id())
        .execute(app)
        .await
        .unwrap();
        version = 2;
    }
    sqlx::query(
        "INSERT INTO app.identity_verification_request_state (identity_verification_request_id, status, version) \
         VALUES ($1, $2, $3)",
    )
    .bind(request)
    .bind(status)
    .bind(version)
    .execute(app)
    .await
    .unwrap();
    sqlx::query("UPDATE app.care_recipient SET latest_verification_request_id = $1 WHERE id = $2")
        .bind(request)
        .bind(recipient)
        .execute(app)
        .await
        .unwrap();
    request
}

/// Urutan serangan BLOKIR-1 review DBA k33 (temuan P-1) atas penerima layanan `recipient` yang identitasnya sedang
/// "Disetujui": ajukan KTP baru (Menunggu, nilai profil saat itu dipaku), ubah nama dan tanggal lahir profil menjadi
/// `name`/`birth` (`YYYY-MM-DD`; selama Menunggu tidak membuka verifikasi ulang, sama dengan `PUT /patient/v1/profile`),
/// lalu batalkan pengajuan (transisi `cancelled`, penunjuk kembali ke permintaan Disetujui sebelumnya, sama dengan
/// `profile::service::cancel`). Urutan lewat endpoint sungguhan diuji di `profile_identity_verifier.rs`.
pub async fn approved_identity_then_profile_swapped(
    app: &PgPool,
    account_id: foundation::Uuid,
    recipient: foundation::Uuid,
    name: &str,
    birth: &str,
) {
    use foundation::new_id;
    let approved: foundation::Uuid = sqlx::query_scalar(
        "SELECT cr.latest_verification_request_id FROM app.care_recipient cr \
           JOIN app.identity_verification_request_state s \
             ON s.identity_verification_request_id = cr.latest_verification_request_id \
          WHERE cr.id = $1 AND s.status = 'approved'",
    )
    .bind(recipient)
    .fetch_one(app)
    .await
    .unwrap();
    let pending = identity_request(app, account_id, recipient, "pending").await;
    sqlx::query(
        "UPDATE app.care_recipient SET full_name = $2, birth_date = $3::text::date WHERE id = $1",
    )
    .bind(recipient)
    .bind(name)
    .bind(birth)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request_status_event \
           (id, identity_verification_request_id, version, from_status, to_status, actor_type, actor_account_id, \
            correlation_id) \
         VALUES ($1, $2, 2, 'pending', 'cancelled', 'patient', $3, $4)",
    )
    .bind(new_id())
    .bind(pending)
    .bind(account_id)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.identity_verification_request_state SET status = 'cancelled', version = 2 \
          WHERE identity_verification_request_id = $1",
    )
    .bind(pending)
    .execute(app)
    .await
    .unwrap();
    sqlx::query("UPDATE app.care_recipient SET latest_verification_request_id = $1 WHERE id = $2")
        .bind(approved)
        .bind(recipient)
        .execute(app)
        .await
        .unwrap();
}
