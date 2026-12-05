//! A32-T14 B4 (T1; rancangan A32-T14 Revisi 1 §2.5, §9 B4; review keamanan S-2; KEPUTUSAN-987, KEPUTUSAN-992): klien
//! Admin REST reset faktor WhatsApp [`IdpUserAdmin`] terhadap tiruan Keycloak realm `korporat` di 127.0.0.1 yang
//! mencatat setiap panggilan. Urutan dan bentuk panggilan dicocokkan dengan berkas kontrak bersama
//! `infra/keycloak/test/kontrak-reset-wa.json` (kelak diputar ulang `keycloak-check` dengan token worker, B7a).
//! Perilaku Keycloak sungguhan untuk endpoint yang sama: SRC-1721 (`UserResource`), SRC-1724
//! (`AttackDetectionResource`). Tanpa basis data.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use foundation::{Sensitive, SystemClock, Uuid, new_id};
use rs_backend::modules::identity::api::{
    IdpRealm, IdpUserAdmin, KeycloakAddress, KeycloakError, MAX_ADMIN_CALLS_PER_JOB,
    RealmCredential, ResetPending,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SECRET: &str = "rahasia-uji-reset-wa-korporat-0123456789";
const CLIENT: &str = "rs-backend-idp-worker";
const CONTRACT: &str = include_str!("../../../infra/keycloak/test/kontrak-reset-wa.json");
/// Nilai pribadi sintetis yang tidak boleh muncul di `Debug`, galat, atau badan PUT.
const PHONE: &str = "6281299990001";
const PHONE_PENDING: &str = "6281299990002";
const EMAIL: &str = "hr-reset-kontrak@contoh.invalid";

/// Mode jawaban tiruan untuk panggilan Admin REST (bukan token).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Normal,
    /// 500 dengan badan berisi data pribadi.
    ServerError,
    /// 403 dengan badan berisi data pribadi.
    Forbidden,
    /// 200 dengan JSON rusak.
    BrokenJson,
}

struct Kc {
    user_id: String,
    intent: String,
    calls: Mutex<Vec<(String, String, Value)>>,
    mode: Mutex<Mode>,
}

type S = Arc<Kc>;

impl Kc {
    fn calls(&self) -> Vec<(String, String, Value)> {
        self.calls.lock().unwrap().clone()
    }
    fn set(&self, m: Mode) {
        *self.mode.lock().unwrap() = m;
    }
    fn user_rep(&self) -> Value {
        json!({
            "id": self.user_id, "username": EMAIL, "email": EMAIL, "emailVerified": true,
            "firstName": "Nama", "lastName": "Sintetis", "enabled": true, "createdTimestamp": 1,
            "totp": false, "requiredActions": ["UPDATE_PASSWORD"],
            "attributes": {
                "rs_intent_id": [self.intent],
                "rs_wa_phone": [PHONE],
                "rs_wa_phone_pending": [PHONE_PENDING],
                "rs_wa_recovery_bound_at": ["2026-01-01T00:00:00Z"],
                "rs_lain": ["tetap"]
            },
            "access": {"manage": true}
        })
    }
}

async fn any(
    State(f): State<S>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    if path == "/realms/korporat/protocol/openid-connect/token" {
        let form = String::from_utf8(body.to_vec()).unwrap();
        if form.contains(&format!("client_id={CLIENT}"))
            && form.contains(&format!("client_secret={SECRET}"))
        {
            return (
                StatusCode::OK,
                axum::Json(json!({"access_token": "token-akses-uji-reset", "expires_in": 300})),
            )
                .into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if headers.get("authorization").and_then(|v| v.to_str().ok())
        != Some("Bearer token-akses-uji-reset")
    {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let json_body: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap()
    };
    f.calls
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string(), json_body));
    let leak = format!("{{\"error\":\"{EMAIL} {PHONE}\"}}");
    match *f.mode.lock().unwrap() {
        Mode::ServerError => return (StatusCode::INTERNAL_SERVER_ERROR, leak).into_response(),
        Mode::Forbidden => return (StatusCode::FORBIDDEN, leak).into_response(),
        Mode::BrokenJson => {
            return (StatusCode::OK, format!("{{\"id\": \"{EMAIL}\", ")).into_response();
        }
        Mode::Normal => {}
    }
    let user = format!("/admin/realms/korporat/users/{}", f.user_id);
    let brute = format!(
        "/admin/realms/korporat/attack-detection/brute-force/users/{}",
        f.user_id
    );
    let m = method.as_str();
    if path == user && m == "GET" {
        return axum::Json(f.user_rep()).into_response();
    }
    if path == user && m == "PUT" {
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == format!("{user}/credentials") && m == "GET" {
        return axum::Json(json!([
            {"id": "c0a8f5d2-0000-4000-8000-000000000001", "type": "password", "userLabel": "x", "createdDate": 1},
            {"id": "c0a8f5d2-0000-4000-8000-000000000002", "type": "recovery-authn-codes", "createdDate": 2}
        ]))
        .into_response();
    }
    if path.starts_with(&format!("{user}/credentials/")) && m == "DELETE" {
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == format!("{user}/sessions") && m == "GET" {
        return axum::Json(json!([
            {"id": "sesi-a_1", "username": EMAIL, "userId": f.user_id, "ipAddress": "10.0.0.9",
             "start": 1, "lastAccess": 2, "rememberMe": false, "clients": {"x": "rs-korporat-bff"}},
            {"id": "sesi-b_2", "username": EMAIL, "userId": f.user_id, "ipAddress": "10.0.0.8",
             "start": 1, "lastAccess": 2, "rememberMe": false, "clients": {}}
        ]))
        .into_response();
    }
    if path == format!("{user}/logout") && m == "POST" {
        return StatusCode::NO_CONTENT.into_response();
    }
    if path == brute && m == "GET" {
        return axum::Json(json!({
            "disabled": true, "numFailures": 3, "numSecondaryAuthFailures": 0,
            "numTemporaryLockouts": 2, "lastFailure": 1_700_000_000_000_i64,
            "lastIPFailure": "10.0.0.9", "failedLoginNotBefore": i64::MAX
        }))
        .into_response();
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn start() -> (S, IdpUserAdmin) {
    let kc: S = Arc::new(Kc {
        user_id: new_id().hyphenated().to_string(),
        intent: new_id().hyphenated().to_string(),
        calls: Mutex::new(Vec::new()),
        mode: Mutex::new(Mode::Normal),
    });
    let app = Router::new().fallback(any).with_state(kc.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let admin = IdpUserAdmin::new(
        format!("http://{addr}").parse::<KeycloakAddress>().unwrap(),
        Duration::from_secs(5),
        HashMap::from([(
            IdpRealm::Korporat,
            RealmCredential {
                client_id: CLIENT.into(),
                secret: Sensitive::new(SECRET.into()),
            },
        )]),
    )
    .unwrap();
    (kc, admin)
}

fn contract() -> Value {
    serde_json::from_str(CONTRACT).unwrap()
}

fn strings(v: &Value) -> BTreeSet<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect()
}

/// Panggilan terakhir yang tercatat tiruan, dicocokkan dengan entri kontrak `name`.
fn assert_call(kc: &Kc, c: &Value, name: &str, credential: &str) -> Value {
    let entry = c["panggilan"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["nama"] == name)
        .unwrap_or_else(|| panic!("{name} tidak ada di kontrak"));
    let want_path = entry["path"]
        .as_str()
        .unwrap()
        .replace("{realm}", c["realm"].as_str().unwrap())
        .replace("{id}", &kc.user_id)
        .replace("{credentialId}", credential);
    let (method, path, body) = kc.calls().pop().unwrap();
    assert_eq!(
        (method.as_str(), path.as_str()),
        (entry["metode"].as_str().unwrap(), want_path.as_str()),
        "{name}"
    );
    body
}

// trace: rancangan A32-T14 §2.5, §9 B4, KEPUTUSAN-987, KEPUTUSAN-992, review keamanan S-2: setiap metode klien reset
// memanggil endpoint, metode, dan path persis seperti kontrak; badan PUT hanya `attributes` + `requiredActions: []`
// (tanpa `enabled`, `email`, `username`, nama, `emailVerified`), atribut nomor dihapus, `rs_wa_reset_pending` = ID niat,
// atribut lain (termasuk `rs_intent_id` dan read-only) dikirim apa adanya; jumlah panggilan maksimum per job di kontrak =
// `MAX_ADMIN_CALLS_PER_JOB`. Merah dulu: cadangan/review/a32t14-2-b4-kontrak-merah.log
#[tokio::test]
async fn reset_client_calls_match_the_shared_contract() {
    let c = contract();
    let (kc, admin) = start().await;
    let realm = IdpRealm::Korporat;
    let clock = SystemClock;
    let intent = new_id();

    // Daftar panggilan kontrak = metode klien yang diuji di bawah, tanpa tambahan.
    let names: BTreeSet<String> = c["panggilan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["nama"].as_str().unwrap().to_string())
        .collect();
    let expected: BTreeSet<String> = [
        "user_full",
        "credentials",
        "put_reset_attributes",
        "sessions",
        "delete_credential",
        "logout",
        "brute_force_status",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect();
    assert_eq!(names, expected);
    let total: u64 = c["panggilan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["maks_per_job"].as_u64().unwrap())
        .sum();
    assert_eq!(total, MAX_ADMIN_CALLS_PER_JOB, "batas panggilan per job");

    let snap = admin
        .user_full(realm, &kc.user_id, &clock)
        .await
        .unwrap()
        .expect("pengguna ada");
    assert_call(&kc, &c, "user_full", "");
    assert!(snap.enabled());
    let dbg = format!("{snap:?}");
    for secret in [PHONE, PHONE_PENDING, EMAIL, "Sintetis"] {
        assert!(!dbg.contains(secret), "Debug snapshot: {dbg}");
    }

    let creds = admin
        .credentials(realm, &kc.user_id, &clock)
        .await
        .unwrap()
        .expect("pengguna ada");
    assert_call(&kc, &c, "credentials", "");
    let kinds: Vec<&str> = creds.iter().map(|k| k.kind.as_str()).collect();
    assert_eq!(kinds, vec!["password", "recovery-authn-codes"]);

    let facts = snap.facts(&creds);
    assert!(facts.wa_verified && facts.has_password() && facts.enabled);
    assert_eq!(facts.reset_pending, ResetPending::Absent);
    assert!(facts.created_by(Uuid::parse_str(&kc.intent).unwrap()));
    let dbg = format!("{facts:?}");
    assert!(!dbg.contains(PHONE) && !dbg.contains(PHONE_PENDING) && !dbg.contains(EMAIL));

    admin
        .put_reset_attributes(realm, &kc.user_id, &snap, intent, &clock)
        .await
        .unwrap();
    let body = assert_call(&kc, &c, "put_reset_attributes", "");
    let rule = &c["badan_put_reset"];
    let keys: BTreeSet<String> = body.as_object().unwrap().keys().cloned().collect();
    assert_eq!(keys, strings(&rule["kunci_puncak"]), "{body}");
    for k in strings(&rule["kunci_puncak_terlarang"]) {
        assert!(body.get(&k).is_none(), "kunci terlarang {k}");
    }
    assert_eq!(body["requiredActions"], rule["requiredActions"]);
    let attrs = body["attributes"].as_object().unwrap();
    for gone in strings(&c["atribut"]["dihapus_saat_reset"]) {
        assert!(attrs.get(&gone).is_none(), "{gone} tidak dihapus");
    }
    assert_eq!(
        attrs[c["atribut"]["niat_reset"].as_str().unwrap()],
        json!([intent.hyphenated().to_string()])
    );
    assert_eq!(
        attrs[c["atribut"]["niat_pembuat"].as_str().unwrap()],
        json!([kc.intent])
    );
    assert_eq!(
        attrs["rs_wa_recovery_bound_at"],
        json!(["2026-01-01T00:00:00Z"])
    );
    assert_eq!(attrs["rs_lain"], json!(["tetap"]));
    let text = body.to_string();
    assert!(!text.contains(PHONE) && !text.contains(PHONE_PENDING) && !text.contains(EMAIL));

    let sessions = admin
        .sessions(realm, &kc.user_id, &clock)
        .await
        .unwrap()
        .expect("pengguna ada");
    assert_call(&kc, &c, "sessions", "");
    assert_eq!(
        sessions,
        vec!["sesi-a_1".to_string(), "sesi-b_2".to_string()]
    );

    let recovery = creds
        .iter()
        .find(|k| k.kind == "recovery-authn-codes")
        .unwrap();
    admin
        .delete_credential(realm, &kc.user_id, &recovery.id, &clock)
        .await
        .unwrap();
    assert_call(&kc, &c, "delete_credential", &recovery.id);

    admin.logout(realm, &kc.user_id, &clock).await.unwrap();
    assert_call(&kc, &c, "logout", "");

    let brute = admin
        .brute_force_status(realm, &kc.user_id, &clock)
        .await
        .unwrap();
    assert_call(&kc, &c, "brute_force_status", "");
    assert!(brute.disabled && brute.permanently_locked());
    assert_eq!((brute.num_failures, brute.num_temporary_lockouts), (3, 2));
    assert!(!format!("{brute:?}").contains("10.0.0.9"));
}

// trace: rancangan A32-T14 §9 B4 (NEGATIF): 4xx/5xx dan JSON rusak = galat tanpa isi jawaban (tanpa email/nomor dari
// badan Keycloak); ID kredensial atau pengguna yang tidak aman untuk path ditolak tanpa panggilan.
// Merah dulu: cadangan/review/a32t14-2-b4-kontrak-merah.log
#[tokio::test]
async fn reset_client_errors_carry_no_reply_content() {
    let (kc, admin) = start().await;
    let realm = IdpRealm::Korporat;
    let clock = SystemClock;
    for (mode, want) in [
        (Mode::ServerError, KeycloakError::Status(500)),
        (Mode::Forbidden, KeycloakError::Status(403)),
        (Mode::BrokenJson, KeycloakError::Json),
    ] {
        kc.set(mode);
        let mut errs = Vec::new();
        errs.push(
            admin
                .user_full(realm, &kc.user_id, &clock)
                .await
                .unwrap_err(),
        );
        errs.push(
            admin
                .credentials(realm, &kc.user_id, &clock)
                .await
                .unwrap_err(),
        );
        errs.push(
            admin
                .sessions(realm, &kc.user_id, &clock)
                .await
                .unwrap_err(),
        );
        errs.push(
            admin
                .brute_force_status(realm, &kc.user_id, &clock)
                .await
                .unwrap_err(),
        );
        if mode != Mode::BrokenJson {
            errs.push(
                admin
                    .delete_credential(
                        realm,
                        &kc.user_id,
                        "c0a8f5d2-0000-4000-8000-000000000002",
                        &clock,
                    )
                    .await
                    .unwrap_err(),
            );
        }
        for e in errs {
            assert_eq!(e, want);
            let shown = format!("{e} {e:?}");
            assert!(!shown.contains(EMAIL) && !shown.contains(PHONE), "{shown}");
        }
    }
    kc.set(Mode::Normal);
    let before = kc.calls().len();
    for bad in ["../logout", "a/b", "", "x y"] {
        assert_eq!(
            admin
                .delete_credential(realm, &kc.user_id, bad, &clock)
                .await
                .unwrap_err(),
            KeycloakError::NotFound
        );
        assert_eq!(
            admin.sessions(realm, bad, &clock).await.unwrap_err(),
            KeycloakError::NotFound
        );
    }
    assert_eq!(
        kc.calls().len(),
        before,
        "tanpa panggilan untuk ID tidak aman"
    );
}

fn rust_files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

// trace: rancangan A32-T14 §2.5, KEPUTUSAN-992 (test statis): penanda `rs_wa_reset_pending` hanya disebut di
// konstanta domain dan klien Admin REST worker (badan PUT reset daftar izin); kode aplikasi lain tidak dapat
// menulisnya. Nama atribut nomor juga hanya di domain dan klien.
#[test]
fn only_the_reset_client_names_the_reset_pending_attribute() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    assert!(files.len() > 50, "pemindaian src kosong");
    // api.rs hanya mengekspor ulang konstanta.
    let allowed = [
        "modules/identity/idp_domain.rs",
        "modules/identity/idp_worker_client.rs",
        "modules/identity/api.rs",
    ];
    for file in files {
        let rel = file
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        // Komentar (termasuk dok) tidak dihitung.
        let code: String = std::fs::read_to_string(&file)
            .unwrap()
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for token in [
            "rs_wa_reset_pending",
            "WA_RESET_PENDING_ATTRIBUTE",
            "\"rs_wa_phone\"",
            "\"rs_wa_phone_pending\"",
        ] {
            if code.contains(token) {
                assert!(allowed.contains(&rel.as_str()), "{token} disebut di {rel}");
            }
        }
    }
}
