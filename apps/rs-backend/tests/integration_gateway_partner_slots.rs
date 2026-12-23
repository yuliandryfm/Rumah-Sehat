//! Partner Integration API v1 `/partner/v1` (US-1401 AC1-AC3, US-1402 AC1-AC3; modul kritis T1, ADR-014) lewat HTTP
//! sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan klien integrasi realm `integrasi`, pembaca
//! klien `integration_client` di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa
//! variabel database, test GAGAL.
//!
//! Skenario: perubahan slot diterapkan sekali (zona rekanan dari server, pelaku integrasi), kiriman ulang dengan kunci
//! dan isi sama = jawaban sama tanpa efek kedua, kunci sama isi beda `409` `3006`; satu isian salah menolak seluruh
//! pesan dan tercatat di log galat tanpa nilai pesan; `partner_id` di badan ditolak tanpa efek; JSON rusak, kunci
//! idempotensi tidak ada, jenis media salah, badan terlalu besar; kredensial: tanpa token, tanda tangan salah, realm
//! pasien, klien tidak dikenal, klien dicabut, rekanan nonaktif (semua `401` `2001` seragam tanpa tulisan database);
//! data rekanan lain `404` identik dengan tidak ada dan tidak dapat dihapus; snapshot per layanan menghapus slot yang
//! tidak dikirim; batas laju per rekanan `429`. Data sintetis; kunci uji dibuat saat runtime.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;

use authn::testing::TestRealmKey;
use authz::DenialSink;
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_with_body};
use foundation::{SystemClock, Uuid, new_id};
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

const CHANGES: &str = "/partner/v1/slot-changes";

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
}

impl Fixture {
    async fn new() -> Self {
        Self::with_budget(RateBudget {
            per_source: 10_000,
            global: 10_000,
        })
        .await
    }

    async fn with_budget(budget: RateBudget) -> Self {
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let storage = Arc::new(common::unused_file_storage());
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::new(SystemClock),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_partner_api(PartnerApiServices::new(budget));
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(pool.clone());
        let denials = DenialSink::start(64, 1, None).unwrap();
        let app = build_router(state, auth, directory.clone(), directory, denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        Self { pool, addr, keys }
    }

    fn token(&self, client: &Client) -> String {
        common::client_token(&self.keys.integrasi, &client.idp_client_id)
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        token: &str,
        key: Option<&str>,
        body: &Value,
    ) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem {
            headers.push(h);
        }
        let text = body.to_string();
        request_with_body(self.addr, method, path, &headers, Some(text.as_bytes())).await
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
}

/// Rekanan sintetis dengan klien integrasi.
struct Client {
    partner_id: Uuid,
    client_id: Uuid,
    idp_client_id: String,
}

async fn partner(pool: &PgPool, time_zone: &str, lifecycle: &str) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, 'PT Klinik Sintetis Integrasi', 'Klinik Sintetis Integrasi', 'clinic', 'Jl. Contoh No. 1', \
                 'Sulawesi Selatan', 'Makassar', $2, 'own_system', $3, 'testing', now())",
    )
    .bind(id)
    .bind(time_zone)
    .bind(lifecycle)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn client(pool: &PgPool, partner_id: Uuid, status: &str) -> Client {
    let client_id = new_id();
    let key_id = new_id();
    let idp_client_id = format!("uji-rekanan-{}", new_id().simple());
    sqlx::query(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
    )
    .bind(key_id)
    .bind(client_id)
    .execute(pool)
    .await
    .unwrap();
    // Amplop v1 sintetis (bukan rahasia sungguhan): versi 1 lalu 40 byte nol.
    let mut envelope = vec![1u8];
    envelope.extend_from_slice(&[0u8; 40]);
    sqlx::query(
        "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                             secret_rotated_at, status) \
         VALUES ($1, $2, $3, $4, $5, now(), $6)",
    )
    .bind(client_id)
    .bind(partner_id)
    .bind(&idp_client_id)
    .bind(envelope)
    .bind(key_id)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    Client {
        partner_id,
        client_id,
        idp_client_id,
    }
}

async fn new_client(pool: &PgPool, time_zone: &str) -> Client {
    let p = partner(pool, time_zone, "active").await;
    client(pool, p, "active").await
}

fn key() -> String {
    format!("kunci-{}", new_id().simple())
}

fn slot(id: &str, service: &str) -> Value {
    json!({
        "external_id": id, "service_external_id": service,
        "start_at": "2027-03-01T09:00:00+08:00", "end_at": "2027-03-01T09:30:00+08:00",
        "capacity": 10, "available_count": 3
    })
}

/// Slot aktif rekanan: (external_id, service_external_id, time_zone, capacity, available_count).
async fn active_slots(
    pool: &PgPool,
    partner_id: Uuid,
) -> Vec<(String, String, String, Option<i32>, Option<i32>)> {
    sqlx::query_as(
        "SELECT external_id, service_external_id, time_zone, capacity, available_count FROM app.partner_slot \
          WHERE partner_id = $1 AND deleted_at IS NULL ORDER BY external_id",
    )
    .bind(partner_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn error_logs(pool: &PgPool, partner_id: Uuid) -> Vec<(String, String, i16, Option<Value>)> {
    sqlx::query_as(
        "SELECT message_type, error_code, http_status, detail FROM app.integration_error_log \
          WHERE partner_id = $1 ORDER BY created_at, id",
    )
    .bind(partner_id)
    .fetch_all(pool)
    .await
    .unwrap()
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

// trace: US-1402 AC1 (perubahan slot tersinkron), US-1401 AC2 (idempotensi ADR-014 butir 4, KEPUTUSAN-126)
#[tokio::test(flavor = "multi_thread")]
async fn slot_changes_are_applied_once_and_replays_return_the_same_answer() {
    let f = Fixture::new().await;
    let c = new_client(&f.pool, "Asia/Makassar").await;
    let token = f.token(&c);
    let k = key();
    let body = json!({"upserts": [slot("s-1", "svc-umum"), slot("s-2", "svc-umum")]});

    let r = f.send("POST", CHANGES, &token, Some(&k), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("POST", "/partner/v1/slot-changes");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let data = r.json()["data"].clone();
    assert_eq!(data["upserted_count"], 2);
    assert_eq!(data["removed_count"], 0);
    // Zona waktu dari data rekanan di server (AB-40), pelaku integrasi (aktor NULL, DD §0.3).
    assert_eq!(
        active_slots(&f.pool, c.partner_id).await,
        vec![
            (
                "s-1".into(),
                "svc-umum".into(),
                "Asia/Makassar".into(),
                Some(10),
                Some(3)
            ),
            (
                "s-2".into(),
                "svc-umum".into(),
                "Asia/Makassar".into(),
                Some(10),
                Some(3)
            ),
        ]
    );
    let actors: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.partner_slot WHERE partner_id = $1 AND (created_by IS NOT NULL OR updated_by IS NOT NULL)",
    )
    .bind(c.partner_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(actors, 0);
    let stamp: (time::OffsetDateTime,) =
        sqlx::query_as("SELECT max(updated_at) FROM app.partner_slot WHERE partner_id = $1")
            .bind(c.partner_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();

    // Kiriman ulang: jawaban sama persis, tanpa efek kedua.
    let again = f.send("POST", CHANGES, &token, Some(&k), &body).await;
    assert_eq!(again.status, 200);
    assert_eq!(again.json()["data"], data);
    let stamp_after: (time::OffsetDateTime,) =
        sqlx::query_as("SELECT max(updated_at) FROM app.partner_slot WHERE partner_id = $1")
            .bind(c.partner_id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(stamp, stamp_after);

    // Kunci sama, isi berbeda: 409 3006 tanpa efek, tercatat di log galat.
    let other = json!({"removals": [{"external_id": "s-1"}]});
    let conflict = f.send("POST", CHANGES, &token, Some(&k), &other).await;
    assert_eq!(conflict.status, 409, "{}", conflict.body);
    common::assert_gagal("POST", "/partner/v1/slot-changes");
    assert_eq!(rc(&conflict), "3006");
    assert_eq!(active_slots(&f.pool, c.partner_id).await.len(), 2);

    // Kunci baru: perubahan dan penghapusan (ID tidak dikenal dilewati).
    let mut changed = slot("s-2", "svc-gigi");
    changed["available_count"] = json!(0);
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some(&key()),
            &json!({"upserts": [changed], "removals": [{"external_id": "s-1"}, {"external_id": "tidak-ada"}]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["upserted_count"], 1);
    assert_eq!(r.json()["data"]["removed_count"], 1);
    assert_eq!(
        active_slots(&f.pool, c.partner_id).await,
        vec![(
            "s-2".into(),
            "svc-gigi".into(),
            "Asia/Makassar".into(),
            Some(10),
            Some(0)
        )]
    );
    let reason: String = sqlx::query_scalar(
        "SELECT delete_reason FROM app.partner_slot WHERE partner_id = $1 AND external_id = 's-1'",
    )
    .bind(c.partner_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(reason, "removed_by_partner");

    // Baca slot sendiri.
    let r = f.get("/partner/v1/slots/s-2", &token).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/partner/v1/slots/{external_id}");
    assert_eq!(r.json()["data"]["service_external_id"], "svc-gigi");
    assert_eq!(r.json()["data"]["time_zone"], "Asia/Makassar");
    assert_eq!(r.json()["data"]["start_at"], "2027-03-01T01:00:00Z");

    let logs = error_logs(&f.pool, c.partner_id).await;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].0, "slot_changes");
    assert_eq!((logs[0].1.as_str(), logs[0].2), ("3006", 409));
}

// trace: US-1402 AC2 (pesan tidak valid ditolak seluruhnya dan galat dicatat), ADR-014 butir 3 dan 4, coding-standards §5.4
#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_message_is_rejected_whole_and_logged_without_its_values() {
    let f = Fixture::new().await;
    let c = new_client(&f.pool, "Asia/Jakarta").await;
    let token = f.token(&c);
    let mut bad = slot("s-2", "svc-umum");
    bad["end_at"] = json!("2027-03-01T08:00:00+08:00");
    bad["available_count"] = json!(11);
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some(&key()),
            &json!({"upserts": [slot("s-1", "svc-umum"), bad]}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(rc(&r), "1001");
    let fields: Vec<(String, String)> = r.json()["metadata"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["field"].as_str().unwrap().to_owned(),
                e["code"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        fields,
        vec![
            ("upserts[1].end_at".to_owned(), "invalid_range".to_owned()),
            (
                "upserts[1].available_count".to_owned(),
                "exceeds_capacity".to_owned()
            ),
        ]
    );
    // Butir yang sah pun tidak diterapkan.
    assert!(active_slots(&f.pool, c.partner_id).await.is_empty());

    // `partner_id` di badan tidak pernah dipakai: isian tidak dikenal ditolak tanpa efek (ADR-014 butir 3).
    let other = new_client(&f.pool, "Asia/Jakarta").await;
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some(&key()),
            &json!({"partner_id": other.partner_id.to_string(), "upserts": [slot("s-1", "svc-umum")]}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(active_slots(&f.pool, c.partner_id).await.is_empty());
    assert!(active_slots(&f.pool, other.partner_id).await.is_empty());

    // JSON rusak, kunci idempotensi tidak ada atau tidak sah, jenis media salah.
    let auth = format!("Authorization: Bearer {token}");
    let idem = format!("Idempotency-Key: {}", key());
    let r = request_with_body(
        f.addr,
        "POST",
        CHANGES,
        &[&auth, &idem, "Content-Type: application/json"],
        Some(b"{\"upserts\": ["),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"));
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            None,
            &json!({"upserts": [slot("s-1", "svc-umum")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"));
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some("ada spasi"),
            &json!({"upserts": [slot("s-1", "svc-umum")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"));
    let r = request_with_body(
        f.addr,
        "POST",
        CHANGES,
        &[&auth, &idem, "Content-Type: text/plain"],
        Some(b"{}"),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (415, "1004"));

    // Badan melebihi 512 KiB: 413 sebelum dibaca penuh.
    let big = format!("{{\"upserts\": [], \"x\": \"{}\"}}", "a".repeat(600 * 1024));
    let r = request_with_body(
        f.addr,
        "POST",
        CHANGES,
        &[&auth, &idem, "Content-Type: application/json"],
        Some(big.as_bytes()),
    )
    .await;
    assert_eq!((r.status, rc(&r).as_str()), (413, "1005"));
    assert!(active_slots(&f.pool, c.partner_id).await.is_empty());

    // Log galat: kode dan nama isian saja, tanpa nilai dari pesan rekanan.
    let logs = error_logs(&f.pool, c.partner_id).await;
    let codes: Vec<(&str, i16)> = logs.iter().map(|l| (l.1.as_str(), l.2)).collect();
    assert_eq!(
        codes,
        vec![
            ("1001", 422),
            ("1001", 422),
            ("1003", 400),
            ("1003", 400),
            ("1003", 400),
            ("1004", 415),
            ("1005", 413)
        ]
    );
    assert_eq!(
        logs[0].3,
        Some(json!({"fields": [
            {"field": "upserts[1].end_at", "code": "invalid_range"},
            {"field": "upserts[1].available_count", "code": "exceeds_capacity"}
        ], "truncated": false}))
    );
    let text =
        serde_json::to_string(&logs.iter().map(|l| l.3.clone()).collect::<Vec<_>>()).unwrap();
    assert!(!text.contains("2027-03-01"), "{text}");
    assert!(!text.contains(&other.partner_id.to_string()), "{text}");
    assert!(error_logs(&f.pool, other.partner_id).await.is_empty());
}

// trace: US-1402 AC3 (kredensial salah ditolak dan dicatat sebagai kejadian keamanan), ADR-014 butir 3
#[tokio::test(flavor = "multi_thread")]
async fn wrong_or_inactive_credentials_are_uniform_401_without_database_writes() {
    let f = Fixture::new().await;
    let c = new_client(&f.pool, "Asia/Jakarta").await;
    let revoked = client(
        &f.pool,
        partner(&f.pool, "Asia/Jakarta", "active").await,
        "revoked",
    )
    .await;
    let inactive_partner = client(
        &f.pool,
        partner(&f.pool, "Asia/Jakarta", "inactive").await,
        "active",
    )
    .await;
    let forged_key = TestRealmKey::generate("kid-integrasi").unwrap();
    let forged = common::client_token(&forged_key, &c.idp_client_id);
    let unknown = common::client_token(&f.keys.integrasi, "uji-rekanan-tidak-terdaftar");
    let patient = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, &c.idp_client_id);
    let tokens = [
        ("tanda tangan salah", forged),
        ("klien tidak dikenal", unknown),
        ("token realm pasien", patient),
        ("klien dicabut", f.token(&revoked)),
        ("rekanan nonaktif", f.token(&inactive_partner)),
    ];
    let body = json!({"upserts": [slot("s-1", "svc-umum")]});
    let mut first: Option<String> = None;
    for (name, token) in &tokens {
        for (method, path) in [("POST", CHANGES), ("GET", "/partner/v1/slots/s-1")] {
            let r = if method == "POST" {
                f.send(method, path, token, Some(&key()), &body).await
            } else {
                f.get(path, token).await
            };
            assert_eq!(r.status, 401, "{name} {method}: {}", r.body);
            assert_eq!(rc(&r), "2001", "{name}");
            let seen = r.body.clone();
            assert_eq!(first.get_or_insert_with(|| seen.clone()), &seen, "{name}");
        }
    }
    let r = request(f.addr, "POST", CHANGES, &[]).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"));
    for p in [
        c.partner_id,
        revoked.partner_id,
        inactive_partner.partner_id,
    ] {
        assert!(active_slots(&f.pool, p).await.is_empty());
        assert!(
            error_logs(&f.pool, p).await.is_empty(),
            "kredensial salah hanya ke security log"
        );
    }
    let keys: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.inbound_idempotency_key WHERE integration_client_id = ANY($1)",
    )
    .bind(vec![
        c.client_id,
        revoked.client_id,
        inactive_partner.client_id,
    ])
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(keys, 0);

    // Klien yang dicabut setelah dipakai: ditolak pada permintaan berikutnya (tanpa cache).
    let token = f.token(&c);
    assert_eq!(
        f.send("POST", CHANGES, &token, Some(&key()), &body)
            .await
            .status,
        200
    );
    sqlx::query(
        "UPDATE app.integration_client SET status = 'revoked', updated_at = now() WHERE id = $1",
    )
    .bind(c.client_id)
    .execute(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        f.send("POST", CHANGES, &token, Some(&key()), &body)
            .await
            .status,
        401
    );
}

// trace: ADR-014 butir 3, ADR-012 butir 4, KU-03 (data rekanan lain tidak terlihat dan tidak dapat diubah)
#[tokio::test(flavor = "multi_thread")]
async fn another_partners_slots_are_indistinguishable_from_missing_and_untouchable() {
    let f = Fixture::new().await;
    let a = new_client(&f.pool, "Asia/Jakarta").await;
    let b = new_client(&f.pool, "Asia/Jayapura").await;
    let (ta, tb) = (f.token(&a), f.token(&b));
    let r = f
        .send(
            "POST",
            CHANGES,
            &ta,
            Some(&key()),
            &json!({"upserts": [slot("bersama-1", "svc-umum")]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let foreign = f.get("/partner/v1/slots/bersama-1", &tb).await;
    let missing = f.get("/partner/v1/slots/tidak-ada-sama-sekali", &tb).await;
    let malformed = f.get("/partner/v1/slots/bukan%2Fsah", &tb).await;
    assert_eq!(foreign.status, 404);
    common::assert_gagal("GET", "/partner/v1/slots/{external_id}");
    assert_eq!(rc(&foreign), "3001");
    assert_eq!(foreign.body, missing.body);
    assert_eq!(foreign.body, malformed.body);

    // B menghapus ID yang sama: hanya miliknya (tidak ada), slot A tetap.
    let r = f
        .send(
            "POST",
            CHANGES,
            &tb,
            Some(&key()),
            &json!({"removals": [{"external_id": "bersama-1"}]}),
        )
        .await;
    assert_eq!(r.json()["data"]["removed_count"], 0);
    // B memakai ID yang sama untuk slotnya sendiri: baris terpisah dengan zona B.
    let r = f
        .send(
            "POST",
            CHANGES,
            &tb,
            Some(&key()),
            &json!({"upserts": [slot("bersama-1", "svc-lain")]}),
        )
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(
        active_slots(&f.pool, a.partner_id).await,
        vec![(
            "bersama-1".into(),
            "svc-umum".into(),
            "Asia/Jakarta".into(),
            Some(10),
            Some(3)
        )]
    );
    assert_eq!(
        active_slots(&f.pool, b.partner_id).await,
        vec![(
            "bersama-1".into(),
            "svc-lain".into(),
            "Asia/Jayapura".into(),
            Some(10),
            Some(3)
        )]
    );
    // Snapshot kosong B atas layanan A tidak menyentuh slot A.
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-umum/slots",
            &tb,
            Some(&key()),
            &json!({"slots": []}),
        )
        .await;
    assert_eq!(r.json()["data"]["removed_count"], 0);
    assert_eq!(active_slots(&f.pool, a.partner_id).await.len(), 1);
    // Kunci idempotensi per klien: kunci yang sama dipakai dua rekanan tidak saling bertabrakan.
    let shared = key();
    let r1 = f
        .send(
            "POST",
            CHANGES,
            &ta,
            Some(&shared),
            &json!({"upserts": [slot("x-1", "s")]}),
        )
        .await;
    let r2 = f
        .send(
            "POST",
            CHANGES,
            &tb,
            Some(&shared),
            &json!({"upserts": [slot("x-2", "s")]}),
        )
        .await;
    assert_eq!((r1.status, r2.status), (200, 200));
}

// trace: ADR-014 butir 6 (snapshot penuh untuk rekonsiliasi), US-1402 AC1
#[tokio::test(flavor = "multi_thread")]
async fn a_service_snapshot_replaces_that_services_slots_only() {
    let f = Fixture::new().await;
    let c = new_client(&f.pool, "Asia/Jakarta").await;
    let token = f.token(&c);
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some(&key()),
            &json!({"upserts": [slot("a-1", "svc-a"), slot("a-2", "svc-a"), slot("b-1", "svc-b")]}),
        )
        .await;
    assert_eq!(r.status, 200);
    let snap = |slots: Value| json!({"slots": slots});
    let one = json!([{"external_id": "a-2", "start_at": "2027-03-02T10:00:00+07:00", "end_at": "2027-03-02T10:15:00+07:00"},
                     {"external_id": "a-3", "start_at": "2027-03-02T11:00:00+07:00", "end_at": "2027-03-02T11:15:00+07:00", "capacity": 1}]);
    let k = key();
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-a/slots",
            &token,
            Some(&k),
            &snap(one.clone()),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("PUT", "/partner/v1/services/{service_external_id}/slots");
    assert_eq!(r.json()["data"]["upserted_count"], 2);
    assert_eq!(r.json()["data"]["removed_count"], 1);
    assert_eq!(
        active_slots(&f.pool, c.partner_id).await,
        vec![
            (
                "a-2".into(),
                "svc-a".into(),
                "Asia/Jakarta".into(),
                None,
                None
            ),
            (
                "a-3".into(),
                "svc-a".into(),
                "Asia/Jakarta".into(),
                Some(1),
                None
            ),
            (
                "b-1".into(),
                "svc-b".into(),
                "Asia/Jakarta".into(),
                Some(10),
                Some(3)
            ),
        ]
    );
    // Kunci sama untuk path lain = isi berbeda (hash mengikat path).
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-b/slots",
            &token,
            Some(&k),
            &snap(one),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3006"));
    // ID layanan di path tidak sah dan slot ganda: 422 seluruh pesan.
    let dup = json!([{"external_id": "z", "start_at": "2027-03-02T10:00:00+07:00", "end_at": "2027-03-02T10:15:00+07:00"},
                     {"external_id": "z", "start_at": "2027-03-02T10:00:00+07:00", "end_at": "2027-03-02T10:15:00+07:00"}]);
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/-salah/slots",
            &token,
            Some(&key()),
            &snap(dup),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_gagal("PUT", "/partner/v1/services/{service_external_id}/slots");
    let fields: Vec<String> = r.json()["metadata"]["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["field"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(fields, vec!["service_external_id", "slots[1].external_id"]);
    // Snapshot kosong menghapus semua slot layanan itu saja.
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-a/slots",
            &token,
            Some(&key()),
            &snap(json!([])),
        )
        .await;
    assert_eq!(r.json()["data"]["removed_count"], 2);
    assert_eq!(active_slots(&f.pool, c.partner_id).await.len(), 1);
}

// trace: ADR-014 butir 7 (batas laju per rekanan), docs/05-response-codes.md `1006`
#[tokio::test(flavor = "multi_thread")]
async fn the_rate_limit_is_per_partner() {
    let f = Fixture::with_budget(RateBudget {
        per_source: 2,
        global: 100,
    })
    .await;
    let a = new_client(&f.pool, "Asia/Jakarta").await;
    let b = new_client(&f.pool, "Asia/Jakarta").await;
    let (ta, tb) = (f.token(&a), f.token(&b));
    for _ in 0..2 {
        assert_eq!(f.get("/partner/v1/slots/s-1", &ta).await.status, 404);
    }
    let r = f.get("/partner/v1/slots/s-1", &ta).await;
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"));
    let r = f
        .send(
            "POST",
            CHANGES,
            &ta,
            Some(&key()),
            &json!({"upserts": [slot("s-1", "x")]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"));
    assert!(active_slots(&f.pool, a.partner_id).await.is_empty());
    // Rekanan lain tidak terkena.
    assert_eq!(f.get("/partner/v1/slots/s-1", &tb).await.status, 404);
}

/// Pilihan layanan klinik/lab sintetis milik `partner_id`; `package_kind` = jenis paket korporat (bukan untuk jadwal
/// pasien).
async fn offer(pool: &PgPool, partner_id: Uuid, package_kind: Option<&str>) -> Uuid {
    let type_id = new_id();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, $4)",
    )
    .bind(type_id)
    .bind(format!("petakan_{}", &new_id().simple().to_string()[20..]))
    .bind(format!("Layanan pemetaan {}", new_id().simple()))
    .bind(package_kind)
    .execute(pool)
    .await
    .unwrap();
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
    )
    .bind(id)
    .bind(partner_id)
    .bind(type_id)
    .execute(pool)
    .await
    .unwrap();
    id
}

fn unmapped(r: &Resp) -> Vec<String> {
    r.json()["data"]["unmapped_service_external_ids"]
        .as_array()
        .unwrap_or_else(|| panic!("tanpa unmapped_service_external_ids: {}", r.body))
        .iter()
        .map(|v| v.as_str().unwrap().to_owned())
        .collect()
}

// trace: TD-1080 butir 2, KEPUTUSAN-2061 (slot dipetakan ke ID pilihan layanan; UUID huruf besar dinormalkan; ID
// yang tidak terpetakan dikembalikan ke rekanan, tidak lagi tersembunyi diam-diam)
#[tokio::test(flavor = "multi_thread")]
async fn uppercase_offer_ids_are_mapped_and_unmapped_services_are_reported() {
    let f = Fixture::new().await;
    let c = new_client(&f.pool, "Asia/Jakarta").await;
    let token = f.token(&c);
    let mine = offer(&f.pool, c.partner_id, None).await;
    let package = offer(&f.pool, c.partner_id, Some("mass_mcu")).await;
    let deleted = offer(&f.pool, c.partner_id, None).await;
    sqlx::query(
        "UPDATE app.partner_service_offer SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(deleted)
    .execute(&f.pool)
    .await
    .unwrap();
    // Pilihan layanan rekanan lain: bukan milik pemanggil, jadi tidak terpetakan.
    let other_partner = partner(&f.pool, "Asia/Jakarta", "active").await;
    let foreign = offer(&f.pool, other_partner, None).await;

    let lower = mine.hyphenated().to_string();
    let upper = lower.to_ascii_uppercase();
    let k = key();
    let body = json!({"upserts": [
        slot("m-1", &upper),
        slot("m-2", &lower),
        slot("p-1", &package.hyphenated().to_string()),
        slot("d-1", &deleted.hyphenated().to_string()),
        slot("f-1", &foreign.hyphenated().to_string()),
        slot("x-1", "svc-umum"),
        slot("x-2", "svc-umum"),
    ]});
    let r = f.send("POST", CHANGES, &token, Some(&k), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["upserted_count"], 7);
    let mut expected = vec![
        package.hyphenated().to_string(),
        deleted.hyphenated().to_string(),
        foreign.hyphenated().to_string(),
        "svc-umum".to_owned(),
    ];
    expected.sort();
    assert_eq!(unmapped(&r), expected);
    // UUID huruf besar disimpan dalam bentuk yang sama dengan ID pilihan layanan.
    let stored: Vec<String> = active_slots(&f.pool, c.partner_id)
        .await
        .into_iter()
        .filter(|s| s.0.starts_with("m-"))
        .map(|s| s.1)
        .collect();
    assert_eq!(stored, vec![lower.clone(), lower.clone()]);
    // Kiriman ulang: jawaban sama, termasuk daftar layanan tak terpetakan.
    let again = f.send("POST", CHANGES, &token, Some(&k), &body).await;
    assert_eq!(again.json()["data"], r.json()["data"]);

    // Snapshot lewat path huruf besar menggantikan slot layanan yang sama (cakupan hapus memakai bentuk baku).
    let snap = json!({"slots": [
        {"external_id": "m-3", "start_at": "2027-03-02T10:00:00+07:00", "end_at": "2027-03-02T10:15:00+07:00"}
    ]});
    let r = f
        .send(
            "PUT",
            &format!("/partner/v1/services/{upper}/slots"),
            &token,
            Some(&key()),
            &snap,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["removed_count"], 2);
    assert_eq!(unmapped(&r), Vec::<String>::new());
    let mine_slots: Vec<(String, String)> = active_slots(&f.pool, c.partner_id)
        .await
        .into_iter()
        .filter(|s| s.1 == lower)
        .map(|s| (s.0, s.1))
        .collect();
    assert_eq!(mine_slots, vec![("m-3".to_owned(), lower.clone())]);

    // Snapshot layanan tak terpetakan dilaporkan; snapshot kosong tidak menyimpan slot sehingga tidak dilaporkan.
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-umum/slots",
            &token,
            Some(&key()),
            &json!({"slots": [
                {"external_id": "u-1", "start_at": "2027-03-02T10:00:00+07:00", "end_at": "2027-03-02T10:15:00+07:00"}
            ]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(unmapped(&r), vec!["svc-umum".to_owned()]);
    let r = f
        .send(
            "PUT",
            "/partner/v1/services/svc-umum/slots",
            &token,
            Some(&key()),
            &json!({"slots": []}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(unmapped(&r), Vec::<String>::new());
    // Pesan yang hanya menghapus slot tidak menyimpan layanan apa pun.
    let r = f
        .send(
            "POST",
            CHANGES,
            &token,
            Some(&key()),
            &json!({"removals": [{"external_id": "x-1"}]}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(unmapped(&r), Vec::<String>::new());
}
