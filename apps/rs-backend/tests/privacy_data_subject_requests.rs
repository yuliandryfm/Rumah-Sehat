//! Permintaan hak subjek data (US-1602 bagian backend; T1 EP-16) lewat HTTP sungguhan: router lengkap proses `api`
//! (`build_router`: penegak kebijakan, validator token realm `admin` dan `pasien` dengan kunci realm uji, resolver
//! akun dan penjaga sesi modul identity di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime
//! `rs_api`). KEK uji di memori (bukan OpenBao), jam server tetap (`FixedClock`, jauh di depan jam database supaya
//! pemakaian `now()` database ketahuan). Tanpa variabel database, test GAGAL.
//!
//! Skenario: pengajuan untuk diri sendiri dan anggota keluarga sesudah autentikasi ulang (status Diterima, batas
//! 3 x 24 jam, nomor `DS-YYMMDD-XXXXXX`, keterangan terenkripsi, E-13 lengkap di transaksi yang sama); daftar dan
//! detail dengan tahap penanganan (TC-US-1602-1, -4); tanpa autentikasi ulang, autentikasi lama, atau `auth_time`
//! masa depan = 401 2008 tanpa efek (TC-US-1602-2); penerima layanan dan permintaan milik akun lain = 404 identik
//! dengan tidak ada, penolakan atas permintaan yang ada dicatat E-05 hasil gagal (TC-US-1602-3); validasi masukan;
//! tanpa token dan realm lain = 401; keyring tidak terpasang = 503 tanpa efek.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;
mod identity_support;
mod valkey_support;

use audit_support::assert_event_complete;
use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use crypto::{Keyring, KeyringConfig, System};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, TestKek, new_admin, new_family_member, new_patient};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::net::TcpListener;

const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const OWN: &str = "/patient/v1/data-subject-requests";

struct Fixture {
    pool: PgPool,
    relay: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
}

async fn relay_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_RELAY_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`")
        });
    PgPoolOptions::new()
        .max_connections(2)
        .connect(url.expose())
        .await
        .unwrap()
}

impl Fixture {
    async fn new() -> Self {
        Self::with_keyring(true).await
    }

    async fn with_keyring(installed: bool) -> Self {
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let clock = Arc::new(FixedClock::new(T0));
        let storage = Arc::new(common::unused_file_storage());
        let mut state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: clock.clone(),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        if installed {
            let keyring = Keyring::new(
                TestKek,
                KeyringConfig {
                    system: System::RuangSehat,
                    cache_ttl: time::Duration::minutes(5),
                    cache_capacity: 64,
                },
                Arc::new(SystemClock) as Arc<dyn Clock>,
            )
            .unwrap();
            state = state.with_data_subject_requests(Arc::new(keyring));
        }
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(pool.clone());
        let denials = DenialSink::start(
            64,
            2,
            Some(Arc::new(AuditDenialRecorder::new(
                pool.clone(),
                Arc::new(SystemClock),
            ))),
        )
        .unwrap();
        let app = build_router(state, auth, directory.clone(), directory, denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        Self {
            pool,
            relay: relay_pool().await,
            addr,
            keys,
        }
    }

    /// Token pasien dengan `auth_time` = T0 - `age_secs` (None = tanpa klaim `auth_time`).
    fn token_aged(&self, p: &Patient, age_secs: Option<i64>) -> String {
        common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            age_secs.map(|age| T0.unix_timestamp() - age),
        )
    }

    /// Token pasien yang baru saja masuk ulang (30 detik sebelum T0).
    fn fresh(&self, p: &Patient) -> String {
        self.token_aged(p, Some(30))
    }

    async fn get(&self, path: &str, token: &str) -> Resp {
        request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {token}")],
        )
        .await
    }

    async fn post(&self, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            OWN,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn count_for(&self, p: &Patient) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.data_subject_request r JOIN app.patient p ON p.id = r.patient_id \
             WHERE p.account_id = $1",
        )
        .bind(p.account_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Payload outbox berkode `code` atas objek `object_id` (role relay punya SELECT; tidak direlai).
    async fn outbox(&self, code: &str, object_id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'event_code' = $1 AND payload ->> 'object_id' = $2 \
             ORDER BY occurred_at, id",
        )
        .bind(code)
        .bind(object_id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn field_codes(r: &Resp) -> Vec<(String, String)> {
    r.json()["metadata"]["errors"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|d| {
            (
                d["field"].as_str().unwrap_or("").to_string(),
                d["code"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

fn ts(v: &Value) -> OffsetDateTime {
    OffsetDateTime::parse(
        v.as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
}

// trace: US-1602 AC1, AC2; TC-US-1602-1, TC-US-1602-4; US-1603 AC1/AC4 (3 x 24 jam); E-13; DD A17.1-A17.3
#[tokio::test]
async fn patient_submits_for_self_and_family_after_reauthentication_and_sees_the_stages() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let token = f.fresh(&p);

    // Untuk diri sendiri, tanpa keterangan.
    let r = f
        .post(
            &token,
            &json!({ "request_type": "access_copy", "care_recipient_id": p.owner_care_recipient_id.to_string() }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let own = r.json()["data"].clone();
    assert_eq!(own["status"], "received");
    assert_eq!(own["request_type"], "access_copy");
    assert_eq!(ts(&own["created_at"]), T0);
    assert_eq!(ts(&own["due_at"]), T0 + time::Duration::hours(72));
    let number = own["request_number"].as_str().unwrap();
    // T0 03:00 UTC = 10:00 WIB tanggal 1 Maret 2027.
    assert!(number.starts_with("DS-270301-"), "{number}");
    assert_eq!(number.len(), 16);
    let own_id: Uuid = own["request_id"].as_str().unwrap().parse().unwrap();

    // Untuk anggota keluarga, dengan keterangan (terenkripsi di database).
    let secret = "Mohon perbaiki tanggal lahir anak saya";
    let r = f
        .post(
            &token,
            &json!({
                "request_type": "rectification",
                "care_recipient_id": family.to_string(),
                "detail": format!("  {secret}  "),
            }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let fam = r.json()["data"].clone();
    let fam_id: Uuid = fam["request_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(fam["care_recipient_id"], family.hyphenated().to_string());

    let stored: (Option<Vec<u8>>, OffsetDateTime, OffsetDateTime, Uuid) = sqlx::query_as(
        "SELECT detail_enc, reauthenticated_at, due_at, care_recipient_id FROM app.data_subject_request WHERE id = $1",
    )
    .bind(fam_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let enc = stored.0.unwrap();
    assert!(!enc.windows(secret.len()).any(|w| w == secret.as_bytes()));
    assert_eq!(stored.1, T0 - time::Duration::seconds(30));
    assert_eq!(stored.2, T0 + time::Duration::hours(72));
    assert_eq!(stored.3, family);
    let own_detail: Option<Vec<u8>> =
        sqlx::query_scalar("SELECT detail_enc FROM app.data_subject_request WHERE id = $1")
            .bind(own_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert!(own_detail.is_none());

    // Riwayat versi 1 "Diterima" oleh pasien, proyeksi selaras.
    let ev: (i32, Option<String>, String, String, Uuid, OffsetDateTime) = sqlx::query_as(
        "SELECT version, from_status, to_status, actor_type, actor_account_id, created_at \
         FROM app.data_subject_request_status_event WHERE data_subject_request_id = $1",
    )
    .bind(fam_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        ev,
        (
            1,
            None,
            "received".into(),
            "patient".into(),
            p.account_id,
            T0
        )
    );
    let state: (String, i32) = sqlx::query_as(
        "SELECT status, version FROM app.data_subject_request_state WHERE data_subject_request_id = $1",
    )
    .bind(fam_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(state, ("received".into(), 1));

    // E-13 di transaksi yang sama: subjek = penerima layanan, hanya kode jenis dan status, tanpa keterangan.
    for (id, subject, kind) in [
        (own_id, p.owner_care_recipient_id, "access_copy"),
        (fam_id, family, "rectification"),
    ] {
        let events = f.outbox("e_13", id).await;
        assert_eq!(events.len(), 1, "{id}");
        let e = &events[0];
        assert_event_complete(e, "e_13");
        assert_eq!(e["action_name"], "data_subject_request_submitted");
        assert_eq!(e["object_type"], "data_subject_request");
        assert_eq!(e["outcome"], "success");
        assert_eq!(e["actor_account_id"], p.account_id.hyphenated().to_string());
        assert_eq!(
            e["subjects"][0]["subject_id"],
            subject.hyphenated().to_string()
        );
        let raw = e.to_string();
        assert!(raw.contains(kind), "{raw}");
        assert!(!raw.contains("tanggal lahir"), "{raw}");
        assert!(!raw.contains(number), "{raw}");
    }

    // Daftar: terbaru lebih dulu (keduanya T0: urutan ID UUIDv7), halaman 1 + cursor.
    let r = f.get(OWN, &token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].as_array().cloned().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["request_id"], fam_id.hyphenated().to_string());
    assert!(items.iter().all(|i| i.get("detail").is_none()));
    let r = f.get(&format!("{OWN}?limit=1"), &token).await;
    let page = r.json()["data"].clone();
    assert_eq!(page["has_more"], true);
    let next = page["next_cursor"].as_str().unwrap().to_string();
    let r = f.get(&format!("{OWN}?limit=1&cursor={next}"), &token).await;
    let page = r.json()["data"].clone();
    assert_eq!(
        page["items"][0]["request_id"],
        own_id.hyphenated().to_string()
    );
    assert_eq!(page["has_more"], false);

    // Detail: keterangan terbuka untuk pemiliknya dan tahap penanganan (US-1602 AC2). Token tanpa autentikasi
    // ulang cukup untuk membaca.
    let plain = f.token_aged(&p, None);
    let r = f.get(&format!("{OWN}/{fam_id}"), &plain).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["detail"], secret);
    assert_eq!(d["status"], "received");
    assert_eq!(d["stages"].as_array().unwrap().len(), 1);
    assert_eq!(d["stages"][0]["status"], "received");
    assert_eq!(d["stages"][0]["reason_code"], Value::Null);
    assert_eq!(ts(&d["stages"][0]["changed_at"]), T0);
    let r = f.get(&format!("{OWN}/{own_id}"), &plain).await;
    assert_eq!(r.json()["data"]["detail"], Value::Null);
    common::assert_sukses("POST", "/patient/v1/data-subject-requests");
    common::assert_sukses("GET", "/patient/v1/data-subject-requests");
    common::assert_sukses("GET", "/patient/v1/data-subject-requests/{request_id}");

    // Penghapusan diterima sebagai permintaan (pemrosesannya terblokir L-06/PT-24, US-1605 AC3).
    let r = f
        .post(
            &token,
            &json!({ "request_type": "erasure", "care_recipient_id": p.owner_care_recipient_id.to_string() }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

// trace: US-1602 AC1 (autentikasi ulang dengan password); TC-US-1602-2; ADR-011 butir 9; KEPUTUSAN-910
#[tokio::test]
async fn submission_without_recent_reauthentication_is_refused_without_effect() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let body = json!({ "request_type": "information", "care_recipient_id": p.owner_care_recipient_id.to_string() });
    // Tanpa auth_time, lebih tua dari 5 menit, dan lebih dari 60 detik di masa depan.
    for age in [None, Some(5 * 60 + 1), Some(-61)] {
        let r = f.post(&f.token_aged(&p, age), &body).await;
        assert_eq!((r.status, code(&r).as_str()), (401, "2008"), "{age:?}");
    }
    // Batas tepat 5 menit masih diterima.
    let r = f.post(&f.token_aged(&p, Some(5 * 60)), &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(f.count_for(&p).await, 1);
}

// trace: US-1602 AC1 (hanya diri sendiri atau anggota keluarganya); TC-US-1602-3; KU-03; ADR-012 butir 1
#[tokio::test]
async fn foreign_care_recipients_and_requests_are_not_found_and_denials_are_recorded() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let a_family = new_family_member(&f.pool, a.account_id).await;
    let b = new_patient(&f.pool).await;
    let b_token = f.fresh(&b);

    // B mengajukan atas penerima layanan milik A (pemilik dan anggota keluarga) atau yang tidak ada: 404 yang sama.
    let mut bodies = Vec::new();
    for target in [a.owner_care_recipient_id, a_family, new_id()] {
        let r = f
            .post(
                &b_token,
                &json!({ "request_type": "objection", "care_recipient_id": target.to_string() }),
            )
            .await;
        assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{target}");
        bodies.push(r.json()["metadata"]["message"].clone());
    }
    assert!(bodies.windows(2).all(|w| w[0] == w[1]));
    assert_eq!(f.count_for(&b).await, 0);
    assert_eq!(f.count_for(&a).await, 0);

    // A punya permintaan; B membukanya = 404 yang sama dengan ID yang tidak ada, dan tercatat E-05 hasil gagal.
    let r = f
        .post(
            &f.fresh(&a),
            &json!({ "request_type": "restriction", "care_recipient_id": a_family.to_string(), "detail": "rahasia A" }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let a_req: Uuid = r.json()["data"]["request_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let foreign = f.get(&format!("{OWN}/{a_req}"), &b_token).await;
    let ghost = new_id();
    let missing = f.get(&format!("{OWN}/{ghost}"), &b_token).await;
    assert_eq!((foreign.status, code(&foreign).as_str()), (404, "3001"));
    assert_eq!((missing.status, code(&missing).as_str()), (404, "3001"));
    assert!(!foreign.body.contains("rahasia"));
    assert_eq!(
        f.get(&format!("{OWN}/bukan-uuid"), &b_token).await.status,
        404
    );
    // Daftar B tidak memuat milik A, termasuk lewat cursor milik A.
    let r = f.get(OWN, &b_token).await;
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 0);
    let r = f.get(&format!("{OWN}?cursor={a_req}"), &b_token).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 0);

    // Antrean penolakan berjalan di luar jalur permintaan: tunggu E-05.
    let mut denied = Vec::new();
    for _ in 0..100 {
        denied = f.outbox("e_05", a_req).await;
        if !denied.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(denied.len(), 1);
    let e = &denied[0];
    assert_event_complete(e, "e_05");
    assert_eq!(e["object_type"], "data_subject_request");
    assert_eq!(e["outcome"], "failure");
    assert_eq!(e["actor_account_id"], b.account_id.hyphenated().to_string());
    assert_eq!(
        e["subjects"][0]["subject_id"],
        a_family.hyphenated().to_string()
    );
    assert!(f.outbox("e_05", ghost).await.is_empty());
}

// trace: US-1602 AC1 (tujuh jenis), coding-standards §5.1, KU-01 (galat per isian)
#[tokio::test]
async fn invalid_input_is_rejected_with_field_errors_and_without_effect() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let token = f.fresh(&p);
    let me = p.owner_care_recipient_id;
    let cases = [
        (
            json!({ "request_type": "deletion", "care_recipient_id": me.to_string() }),
            ("$", "invalid_format"),
        ),
        (
            json!({ "care_recipient_id": me.to_string() }),
            ("$", "invalid_format"),
        ),
        (
            json!({ "request_type": "erasure", "care_recipient_id": me.to_string(), "nik": "3171" }),
            ("$", "invalid_format"),
        ),
        (
            json!({ "request_type": "erasure", "care_recipient_id": "bukan-uuid" }),
            ("care_recipient_id", "invalid_format"),
        ),
        (
            json!({ "request_type": "erasure", "care_recipient_id": me.to_string(), "detail": "a".repeat(2001) }),
            ("detail", "too_long"),
        ),
        (
            json!({ "request_type": "erasure", "care_recipient_id": me.to_string(), "detail": "a\u{0}b" }),
            ("detail", "invalid_format"),
        ),
    ];
    for (body, (field, fcode)) in cases {
        let r = f.post(&token, &body).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{body}");
        assert_eq!(
            field_codes(&r),
            vec![(field.to_string(), fcode.to_string())],
            "{body}"
        );
    }
    let r = request(
        f.addr,
        "POST",
        OWN,
        &[&format!("Authorization: Bearer {token}")],
    )
    .await;
    assert_eq!(r.status, 415);
    for q in ["limit=0", "limit=101", "cursor=x", "urut=baru"] {
        let r = f.get(&format!("{OWN}?{q}"), &token).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{q}");
    }
    assert_eq!(f.count_for(&p).await, 0);
}

// trace: ADR-012 butir 1 (hanya akun pasien), ADR-011 butir 8 (realm lain 401), ADR-005 (tanpa enkripsi = 503)
#[tokio::test]
async fn other_realms_and_missing_keyring_are_refused() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let (_, admin_sub) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token_with_auth_time(
        &f.keys.admin,
        ADMIN_ISS,
        ADMIN_AUD,
        &admin_sub,
        Some(T0.unix_timestamp()),
    );
    let body = json!({ "request_type": "information", "care_recipient_id": p.owner_care_recipient_id.to_string() });
    for (method, path) in [
        ("POST", OWN.to_string()),
        ("GET", OWN.to_string()),
        ("GET", format!("{OWN}/{}", new_id())),
    ] {
        let r = request_json(f.addr, method, &path, &[], &body).await;
        assert_eq!(r.status, 401, "{method} {path} tanpa token");
        let r = request_json(
            f.addr,
            method,
            &path,
            &[&format!("Authorization: Bearer {admin}")],
            &body,
        )
        .await;
        assert_eq!(r.status, 401, "{method} {path} token admin");
    }
    assert_eq!(f.count_for(&p).await, 0);

    let off = Fixture::with_keyring(false).await;
    let r = off.post(&off.fresh(&p), &body).await;
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
    let r = off.get(OWN, &off.fresh(&p)).await;
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
    assert_eq!(off.count_for(&p).await, 0);
}
