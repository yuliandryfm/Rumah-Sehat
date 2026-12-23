//! Verifikasi tenaga kesehatan oleh Verifikator `/backoffice/v1/health-worker-*` (US-203, T1: otorisasi ADR-012,
//! berkas ADR-018, audit ADR-009) lewat HTTP sungguhan: router lengkap proses `api` (`build_router`) dan PostgreSQL
//! efemeral (`scripts/db-ephemeral.sh`, role runtime `rs_api`). URL unduh ditandatangani lokal (tanpa object storage).
//!
//! Pengajuan tenaga kesehatan dibuat helper test langsung di database seperti hasil pendaftaran US-202 B1 (akun realm
//! `nakes`, klinik penaung, STR dan SIP; berkas menyusul di B2 sehingga `file_id` dapat NULL). Data sintetis.
//!
//! Skenario: antrean terlama dulu dengan filter dan cursor; detail tercatat E-05 (subjek tenaga kesehatan, tenant
//! klinik); URL berkas hanya untuk dokumen berberkas dan E-05 lebih dulu; konfirmasi afiliasi (AC1) dan validasinya;
//! persetujuan ditolak tanpa afiliasi (`3170`, AC2), berkas belum lengkap (`3172`), SIP berakhir (`3171`), dokumen
//! berubah sejak dibuka (`3174`), masing-masing E-10 hasil gagal tanpa efek; persetujuan sukses (status, dokumen,
//! E-10); penolakan dengan alasan dari daftar (AC3, `422` bila kosong atau di luar daftar); konfirmasi dari putaran
//! yang ditolak tidak berlaku lagi; keputusan pertama menang (`3173`). Akses: tanpa token / realm lain `401`, sub-peran
//! lain termasuk Super Admin `403`, ID tidak ada / bukan UUID `404` yang sama. Tanpa variabel database, test GAGAL.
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
use authz::{AdminSubRole, DenialSink};
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request, request_json,
};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::new_admin;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const BASE: &str = "/backoffice/v1/health-worker-verifications";
const LICENSES: &str = "/backoffice/v1/health-worker-licenses";
const REASONS: &str = "/backoffice/v1/health-worker-verification-reasons";
const FIVE: [&str; 5] = [
    "str_document_invalid",
    "sip_document_invalid",
    "assignment_letter_invalid",
    "affiliation_not_confirmed",
    "personal_data_mismatch",
];

struct Fixture {
    addr: SocketAddr,
    keys: TestKeys,
    pool: PgPool,
    /// Pembaca `audit_outbox` (role relay; role aplikasi hanya INSERT).
    relay: PgPool,
}

async fn pool_from(var: &str, max: u32) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
    PgPoolOptions::new()
        .max_connections(max)
        .connect(url.expose())
        .await
        .unwrap()
}

impl Fixture {
    async fn new() -> Self {
        let pool = pool_from("RS_TEST_DB_APP_URL", 10).await;
        let keys = TestKeys::generate();
        let files = Arc::new(common::unused_file_storage());
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::new(SystemClock),
                identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
                files,
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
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
            addr,
            keys,
            pool,
            relay: pool_from("RS_TEST_DB_RELAY_URL", 2).await,
        }
    }

    fn admin_token(&self, subject: &str) -> String {
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, subject)
    }

    /// Akun Verifikator baru dan tokennya.
    async fn verifier(&self) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, &[AdminSubRole::Verifier]).await;
        (id, self.admin_token(&sub))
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

    async fn post(&self, path: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            path,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    /// Token versi dari detail; tenaga kesehatan yang tidak ada mendapat token nol.
    async fn version(&self, token: &str, id: Uuid) -> String {
        let r = self.get(&format!("{BASE}/{id}"), token).await;
        if r.status == 200 {
            r.json()["data"]["documents_version"]
                .as_str()
                .unwrap()
                .to_string()
        } else {
            "0".repeat(64)
        }
    }

    async fn approve(&self, token: &str, id: Uuid) -> Resp {
        let v = self.version(token, id).await;
        self.post(
            &format!("{BASE}/{id}/approve"),
            token,
            &json!({ "documents_version": v }),
        )
        .await
    }

    async fn reject(&self, token: &str, id: Uuid, reason: &str) -> Resp {
        let v = self.version(token, id).await;
        self.post(
            &format!("{BASE}/{id}/reject"),
            token,
            &json!({ "reason_code": reason, "documents_version": v }),
        )
        .await
    }

    async fn affiliation(&self, token: &str, id: Uuid) -> Resp {
        let today = today_wib(&self.pool).await;
        self.post(
            &format!("{BASE}/{id}/affiliation-confirmation"),
            token,
            &json!({
                "confirmed_on": today,
                "confirmation_method": "Telepon ke nomor resmi klinik",
                "clinic_officer_name": "Petugas Sintetis"
            }),
        )
        .await
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn today_wib(pool: &PgPool) -> String {
    sqlx::query_scalar!(
        r#"SELECT to_char((now() AT TIME ZONE 'Asia/Jakarta')::date, 'YYYY-MM-DD') AS "d!""#
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Klinik Aktif sintetis.
async fn clinic(pool: &PgPool) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji Nakes No. 1', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'rme_minimal', 'active', 'not_started', now())",
        id,
        format!("Klinik Sintetis {}", files::random_hex(4).to_uppercase()),
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn stored_file(pool: &PgPool) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.stored_file \
           (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'health_worker_license_document', 'image/jpeg', 1024, '\\x00', now())",
        id,
        format!("uji/{}", files::random_hex(12)),
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Pengajuan sintetis.
struct Hw {
    id: Uuid,
    partner: Uuid,
    str_id: Uuid,
    sip_id: Uuid,
}

/// Bentuk pengajuan: berkas STR/SIP ada atau belum, umur SIP (hari dari hari ini WIB; negatif = sudah berakhir),
/// dan umur pendaftaran (menit) untuk urutan antrean.
#[derive(Clone, Copy)]
struct Shape {
    files: bool,
    sip_days: i32,
    age_minutes: i32,
    profession: &'static str,
}

const READY: Shape = Shape {
    files: true,
    sip_days: 365,
    age_minutes: 5,
    profession: "doctor",
};

async fn health_worker(pool: &PgPool, s: Shape) -> Hw {
    let partner = clinic(pool).await;
    let account = new_id();
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'health_worker', 'nakes', NULL, $2, 'pending_provisioning', now(), 'Nakes Sintetis')",
        account,
        format!("nakes-{}@contoh.invalid", account.simple()),
    )
    .execute(pool)
    .await
    .unwrap();
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.health_worker (id, created_at, account_id, partner_id, full_name, profession, verification_status) \
         VALUES ($1, now() - make_interval(mins => $2), $3, $4, 'dr. Nakes Sintetis', $5, 'pending')",
        id,
        s.age_minutes,
        account,
        partner,
        s.profession,
    )
    .execute(pool)
    .await
    .unwrap();
    let (str_file, sip_file) = if s.files {
        (Some(stored_file(pool).await), Some(stored_file(pool).await))
    } else {
        (None, None)
    };
    let str_id = new_id();
    let sip_id = new_id();
    sqlx::query!(
        "INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, \
                                                expires_on, file_id, review_status) \
         VALUES ($1, $3, 'str', 'STR-SINTETIS-1', NULL, $4, 'pending'), \
                ($2, $3, 'sip', 'SIP-SINTETIS-1', (now() AT TIME ZONE 'Asia/Jakarta')::date + $6::int, $5, 'pending')",
        str_id,
        sip_id,
        id,
        str_file,
        sip_file,
        s.sip_days,
    )
    .execute(pool)
    .await
    .unwrap();
    Hw {
        id,
        partner,
        str_id,
        sip_id,
    }
}

async fn status_of(f: &Fixture, id: Uuid) -> (String, bool) {
    let r = sqlx::query!(
        "SELECT verification_status, approved_at IS NOT NULL AS \"approved!\" FROM app.health_worker WHERE id = $1",
        id
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    (r.verification_status, r.approved)
}

/// Keputusan tersimpan `(keputusan, kode alasan, pemutus)` urut waktu.
async fn decisions(f: &Fixture, id: Uuid) -> Vec<(String, Option<String>, Uuid)> {
    sqlx::query!(
        r#"SELECT decision, reason_code, created_by AS "created_by!" FROM app.health_worker_verification_decision
           WHERE health_worker_id = $1 ORDER BY created_at, id"#,
        id
    )
    .fetch_all(&f.pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.decision, r.reason_code, r.created_by))
    .collect()
}

async fn license_statuses(f: &Fixture, id: Uuid) -> Vec<String> {
    sqlx::query_scalar!(
        "SELECT review_status FROM app.health_worker_license WHERE health_worker_id = $1 ORDER BY document_type_code",
        id
    )
    .fetch_all(&f.pool)
    .await
    .unwrap()
}

/// Payload outbox berkode `event_code` dan aksi `action` dengan subjek = tenaga kesehatan `hw`.
async fn subject_events(f: &Fixture, event_code: &str, action: &str, hw: Uuid) -> Vec<Value> {
    sqlx::query_scalar!(
        r#"SELECT payload AS "payload!" FROM app.audit_outbox
           WHERE payload ->> 'event_code' = $1 AND payload ->> 'action_name' = $2
             AND payload -> 'subjects' @> jsonb_build_array(jsonb_build_object('subject_id', $3::text))
           ORDER BY payload ->> 'occurred_at'"#,
        event_code,
        action,
        hw.hyphenated().to_string(),
    )
    .fetch_all(&f.relay)
    .await
    .unwrap()
}

/// Pemberitahuan tenaga kesehatan `hw` (TD-1003): `(event_type, target_id)` kotak notifikasi akunnya, urut waktu, dan
/// jumlah job email tenaga kesehatan untuk akun itu.
async fn practitioner_notices(f: &Fixture, hw: Uuid) -> (Vec<(String, Uuid)>, i64) {
    let rows: Vec<(String, Uuid)> = sqlx::query_as(
        "SELECT n.event_type, n.target_id FROM app.in_app_notification n \
           JOIN app.health_worker h ON h.account_id = n.recipient_account_id \
          WHERE h.id = $1 ORDER BY n.created_at, n.id",
    )
    .bind(hw)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.job j JOIN app.health_worker h \
             ON j.payload ->> 'account_id' = h.account_id::text \
          WHERE h.id = $1 AND j.job_type = 'notification_practitioner_email'",
    )
    .bind(hw)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    (rows, jobs)
}

/// ID keputusan terakhir tenaga kesehatan `hw`.
async fn last_decision_id(f: &Fixture, hw: Uuid) -> Uuid {
    sqlx::query_scalar(
        "SELECT id FROM app.health_worker_verification_decision WHERE health_worker_id = $1 \
          ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(hw)
    .fetch_one(&f.pool)
    .await
    .unwrap()
}

/// Jumlah baris outbox yang teks payload-nya memuat `needle`.
async fn outbox_containing(f: &Fixture, needle: &str) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.audit_outbox WHERE payload::text LIKE '%' || $1 || '%'"#,
        needle,
    )
    .fetch_one(&f.relay)
    .await
    .unwrap()
}

/// Seluruh antrean `status` (semua halaman, `limit=2`) sebagai daftar ID berurutan.
async fn whole_queue(f: &Fixture, token: &str, query: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..500 {
        let path = match &cursor {
            None => format!("{BASE}?limit=2{query}"),
            Some(c) => format!("{BASE}?limit=2{query}&cursor={c}"),
        };
        let r = f.get(&path, token).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let j = r.json();
        for i in j["data"]["items"].as_array().unwrap() {
            assert!(
                i.get("document_number").is_none(),
                "antrean tanpa nomor STR/SIP"
            );
            out.push(i["health_worker_id"].as_str().unwrap().to_string());
        }
        if j["data"]["has_more"] != true {
            return out;
        }
        cursor = Some(j["data"]["next_cursor"].as_str().unwrap().to_string());
    }
    panic!("antrean tidak berakhir");
}

// trace: US-203 AC1 (antrean pengajuan; filter status/profesi; cursor), coding-standards §4.6
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn queue_lists_pending_applications_oldest_first_with_filters_and_cursor() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (_v, tok) = f.verifier().await;
    let old = health_worker(
        &f.pool,
        Shape {
            age_minutes: 500_000,
            ..READY
        },
    )
    .await;
    let mid = health_worker(
        &f.pool,
        Shape {
            age_minutes: 400_000,
            files: false,
            ..READY
        },
    )
    .await;
    let psy = health_worker(
        &f.pool,
        Shape {
            age_minutes: 300_000,
            profession: "psychologist",
            ..READY
        },
    )
    .await;
    let r = f.get(BASE, &tok).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/health-worker-verifications");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let all = whole_queue(&f, &tok, "").await;
    let pos = |id: Uuid| {
        all.iter()
            .position(|x| *x == id.hyphenated().to_string())
            .unwrap()
    };
    assert!(
        pos(old.id) < pos(mid.id) && pos(mid.id) < pos(psy.id),
        "terlama dulu"
    );
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let first = items
        .iter()
        .find(|i| i["health_worker_id"] == old.id.hyphenated().to_string())
        .unwrap();
    assert_eq!(first["documents_complete"], true);
    assert_eq!(first["affiliation_recorded"], false);
    assert_eq!(first["clinic"]["active"], true);
    assert!(first["sip_expires_on"].is_string());
    let incomplete = items
        .iter()
        .find(|i| i["health_worker_id"] == mid.id.hyphenated().to_string())
        .unwrap();
    assert_eq!(incomplete["documents_complete"], false);

    let only_psy = whole_queue(&f, &tok, "&profession=psychologist").await;
    assert!(only_psy.contains(&psy.id.hyphenated().to_string()));
    assert!(!only_psy.contains(&old.id.hyphenated().to_string()));

    // Disetujui tidak tampil di antrean bawaan, tampil di filter Disetujui.
    assert_eq!(f.affiliation(&tok, old.id).await.status, 200);
    assert_eq!(f.approve(&tok, old.id).await.status, 200);
    assert!(
        !whole_queue(&f, &tok, "")
            .await
            .contains(&old.id.hyphenated().to_string())
    );
    assert!(
        whole_queue(&f, &tok, "&status=approved")
            .await
            .contains(&old.id.hyphenated().to_string())
    );

    for bad in [
        "?cursor=bukan-cursor",
        "?limit=0",
        "?limit=101",
        "?status=unknown",
        "?profession=nurse",
        "?tidak_dikenal=1",
    ] {
        let r = f.get(&format!("{BASE}{bad}"), &tok).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{bad}");
    }
}

// trace: US-203 AC1 (detail: profil, klinik, STR/SIP, masa berlaku SIP), ADR-009 (E-05 membuka data pribadi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detail_shows_profile_clinic_and_licenses_and_records_e05() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (_v, tok) = f.verifier().await;
    let hw = health_worker(
        &f.pool,
        Shape {
            files: false,
            ..READY
        },
    )
    .await;
    let r = f.get(&format!("{BASE}/{}", hw.id), &tok).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/backoffice/v1/health-worker-verifications/{health_worker_id}",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["full_name"], "dr. Nakes Sintetis");
    assert_eq!(d["profession"], "doctor");
    assert_eq!(d["verification_status"], "pending");
    assert_eq!(
        d["clinic"]["partner_id"],
        hw.partner.hyphenated().to_string()
    );
    assert_eq!(d["can_decide"], true);
    assert_eq!(d["checks"]["documents_complete"], false);
    assert_eq!(d["checks"]["affiliation_recorded"], false);
    assert_eq!(d["checks"]["licenses_valid"], true);
    assert!(d["affiliation"].is_null());
    let licenses = d["licenses"].as_array().unwrap();
    assert_eq!(licenses.len(), 2);
    for l in licenses {
        assert_eq!(l["has_file"], false, "berkas menyusul: tanpa tautan");
        assert_eq!(l["review_status"], "pending");
    }
    assert_eq!(d["documents_version"].as_str().unwrap().len(), 64);

    let events = subject_events(&f, "e_05", "health_worker_application_opened", hw.id).await;
    assert_eq!(events.len(), 1);
    let e = &events[0];
    assert_event_complete(e, "e_05");
    assert_eq!(e["subjects"][0]["subject_kind"], "health_worker");
    assert_eq!(e["tenant_id"], hw.partner.hyphenated().to_string());
    assert_eq!(
        outbox_containing(&f, "STR-SINTETIS-1").await,
        0,
        "nomor STR tidak masuk audit"
    );

    let r = f.get(REASONS, &tok).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/backoffice/v1/health-worker-verification-reasons");
    let body = r.json();
    let mut sorted: Vec<&str> = body["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["code"].as_str().unwrap())
        .collect();
    sorted.sort_unstable();
    let mut expected = FIVE.to_vec();
    expected.sort_unstable();
    assert_eq!(sorted, expected);
}

// trace: US-203 AC1 (berkas STR/SIP dibuka Verifikator), ADR-018 butir 3 (URL berumur pendek, E-05 lebih dulu)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn document_url_is_issued_only_for_uploaded_files_after_e05() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (_v, tok) = f.verifier().await;
    let with = health_worker(&f.pool, READY).await;
    let r = f
        .post(
            &format!("{LICENSES}/{}/document-download-url", with.str_id),
            &tok,
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/health-worker-licenses/{license_id}/document-download-url",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert!(
        r.json()["data"]["url"]
            .as_str()
            .unwrap()
            .starts_with("http")
    );
    let opened: Vec<Value> = sqlx::query_scalar!(
        r#"SELECT payload AS "payload!" FROM app.audit_outbox
           WHERE payload ->> 'event_code' = 'e_05' AND payload -> 'subjects' @> jsonb_build_array(jsonb_build_object('subject_id', $1::text))
             AND payload ->> 'action_name' <> 'health_worker_application_opened'"#,
        with.id.hyphenated().to_string(),
    )
    .fetch_all(&f.relay)
    .await
    .unwrap();
    assert_eq!(opened.len(), 1, "satu E-05 per URL");
    assert_event_complete(&opened[0], "e_05");
    assert_eq!(opened[0]["subjects"][0]["subject_kind"], "health_worker");

    // Dokumen tanpa berkas (berkas menyusul), dokumen tidak ada, bukan UUID: 404 yang sama, tanpa E-05.
    let without = health_worker(
        &f.pool,
        Shape {
            files: false,
            ..READY
        },
    )
    .await;
    let before = outbox_containing(&f, &without.id.hyphenated().to_string()).await;
    for target in [
        without.sip_id.hyphenated().to_string(),
        new_id().hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        let r = f
            .post(
                &format!("{LICENSES}/{target}/document-download-url"),
                &tok,
                &json!({}),
            )
            .await;
        assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{target}");
    }
    assert_eq!(
        outbox_containing(&f, &without.id.hyphenated().to_string()).await,
        before
    );
}

// trace: US-203 AC1 (catat tanggal, cara konfirmasi, nama petugas klinik), US-203 AC2, ADR-009 (E-10 tanpa nama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn affiliation_confirmation_is_validated_recorded_and_updated() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (_v, tok) = f.verifier().await;
    let hw = health_worker(&f.pool, READY).await;
    let path = format!("{BASE}/{}/affiliation-confirmation", hw.id);
    for (body, field) in [
        (
            json!({ "confirmed_on": "2999-01-01", "confirmation_method": "Telepon", "clinic_officer_name": "Petugas" }),
            "confirmed_on",
        ),
        (
            json!({ "confirmed_on": "14-12-2026", "confirmation_method": "Telepon", "clinic_officer_name": "Petugas" }),
            "confirmed_on",
        ),
        (
            json!({ "confirmed_on": "2026-12-01", "confirmation_method": "  ", "clinic_officer_name": "Petugas" }),
            "confirmation_method",
        ),
        (
            json!({ "confirmed_on": "2026-12-01", "confirmation_method": "Telepon", "clinic_officer_name": "x".repeat(101) }),
            "clinic_officer_name",
        ),
    ] {
        let r = f.post(&path, &tok, &body).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{body}");
        assert!(
            r.json()["metadata"]["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == field),
            "{}",
            r.body
        );
    }
    let r = f
        .post(
            &path,
            &tok,
            &json!({ "confirmed_on": "2026-12-01", "tambahan": 1 }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let r = f.affiliation(&tok, hw.id).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/health-worker-verifications/{health_worker_id}/affiliation-confirmation",
    );
    let r = f
        .post(
            &path,
            &tok,
            &json!({ "confirmed_on": today_wib(&f.pool).await, "confirmation_method": "Email dari alamat resmi klinik", "clinic_officer_name": "Petugas Kedua" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = f.get(&format!("{BASE}/{}", hw.id), &tok).await.json();
    assert_eq!(
        d["data"]["affiliation"]["confirmation_method"],
        "Email dari alamat resmi klinik"
    );
    assert_eq!(
        d["data"]["affiliation"]["clinic_officer_name"],
        "Petugas Kedua"
    );
    assert_eq!(d["data"]["affiliation"]["current"], true);
    assert_eq!(d["data"]["checks"]["affiliation_recorded"], true);
    let live: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.health_worker_affiliation_confirmation WHERE health_worker_id = $1 AND deleted_at IS NULL"#,
        hw.id
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(live, 1, "pencatatan ulang memperbarui baris yang sama");

    let events = subject_events(&f, "e_10", "health_worker_affiliation_recorded", hw.id).await;
    assert_eq!(events.len(), 2);
    for e in &events {
        assert_event_complete(e, "e_10");
    }
    assert_eq!(
        outbox_containing(&f, "Petugas Kedua").await,
        0,
        "nama petugas tidak masuk audit"
    );
}

// trace: US-203 AC1 (setujui pengajuan lengkap → aktif), US-203 AC2 (tanpa afiliasi ditolak), BR-102 (izin berakhir)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_requires_affiliation_complete_files_and_valid_licenses() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (verifier, tok) = f.verifier().await;

    // AC2: tanpa konfirmasi afiliasi → 3170, tanpa efek, E-10 gagal.
    let hw = health_worker(&f.pool, READY).await;
    let r = f.approve(&tok, hw.id).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3170"), "{}", r.body);
    assert_eq!(status_of(&f, hw.id).await.0, "pending");
    assert!(decisions(&f, hw.id).await.is_empty());
    let failed = subject_events(&f, "e_10", "health_worker_verification_approved", hw.id).await;
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["outcome"], "failure");
    assert_eq!(failed[0]["outcome_reason_code"], "affiliation_not_recorded");
    assert_event_complete(&failed[0], "e_10");
    // TD-1003 negatif: keputusan yang ditolak aturan tidak memberi tahu tenaga kesehatan.
    assert_eq!(practitioner_notices(&f, hw.id).await, (vec![], 0));

    // Berkas belum lengkap → 3172.
    let no_files = health_worker(
        &f.pool,
        Shape {
            files: false,
            ..READY
        },
    )
    .await;
    assert_eq!(f.affiliation(&tok, no_files.id).await.status, 200);
    let r = f.approve(&tok, no_files.id).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3172"), "{}", r.body);
    assert_eq!(status_of(&f, no_files.id).await.0, "pending");

    // SIP berakhir kemarin → 3171; berakhir hari ini masih berlaku.
    let expired = health_worker(
        &f.pool,
        Shape {
            sip_days: -1,
            ..READY
        },
    )
    .await;
    assert_eq!(f.affiliation(&tok, expired.id).await.status, 200);
    let d = f.get(&format!("{BASE}/{}", expired.id), &tok).await.json();
    assert_eq!(d["data"]["checks"]["licenses_valid"], false);
    let r = f.approve(&tok, expired.id).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3171"), "{}", r.body);
    assert_eq!(status_of(&f, expired.id).await.0, "pending");
    let today = health_worker(
        &f.pool,
        Shape {
            sip_days: 0,
            ..READY
        },
    )
    .await;
    assert_eq!(f.affiliation(&tok, today.id).await.status, 200);
    assert_eq!(f.approve(&tok, today.id).await.status, 200);

    // Dokumen berubah sejak dibuka → 3174.
    assert_eq!(f.affiliation(&tok, hw.id).await.status, 200);
    let stale = f.version(&tok, hw.id).await;
    let replaced = stored_file(&f.pool).await;
    sqlx::query!(
        "UPDATE app.health_worker_license SET file_id = $1, updated_at = now() WHERE id = $2",
        replaced,
        hw.str_id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f
        .post(
            &format!("{BASE}/{}/approve", hw.id),
            &tok,
            &json!({ "documents_version": stale }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3174"), "{}", r.body);
    assert_eq!(status_of(&f, hw.id).await.0, "pending");

    // Sukses: status Disetujui, approved_at, dokumen Disetujui, E-10.
    let r = f.approve(&tok, hw.id).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/health-worker-verifications/{health_worker_id}/approve",
    );
    assert_eq!(r.json()["data"]["verification_status"], "approved");
    assert_eq!(status_of(&f, hw.id).await, ("approved".to_string(), true));
    assert_eq!(
        license_statuses(&f, hw.id).await,
        vec!["approved", "approved"]
    );
    let stored = decisions(&f, hw.id).await;
    assert_eq!(stored, vec![("approved".to_string(), None, verifier)]);
    let ok: Vec<Value> = subject_events(&f, "e_10", "health_worker_verification_approved", hw.id)
        .await
        .into_iter()
        .filter(|e| e["outcome"] == "success")
        .collect();
    assert_eq!(ok.len(), 1);
    assert_event_complete(&ok[0], "e_10");
    assert_eq!(ok[0]["tenant_id"], hw.partner.hyphenated().to_string());
    // AC1 + TD-1003: tenaga kesehatan diberi tahu (di dalam aplikasi + email) di transaksi keputusan; tujuan = keputusan.
    assert_eq!(
        practitioner_notices(&f, hw.id).await,
        (
            vec![(
                "practitioner_verification_approved".to_string(),
                last_decision_id(&f, hw.id).await
            )],
            1
        )
    );

    // Setelah diputuskan, konfirmasi afiliasi tidak dapat dicatat lagi.
    let r = f.affiliation(&tok, hw.id).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3173"));
    let d = f.get(&format!("{BASE}/{}", hw.id), &tok).await.json();
    assert_eq!(d["data"]["can_decide"], false);
}

// trace: US-203 AC3 (tolak dengan alasan wajib; nakes dapat memperbaiki), US-203 AC2 (afiliasi per pengajuan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejection_requires_a_listed_reason_and_old_affiliation_does_not_carry_over() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let (verifier, tok) = f.verifier().await;
    let hw = health_worker(&f.pool, READY).await;
    assert_eq!(f.affiliation(&tok, hw.id).await.status, 200);
    for bad in ["", "bukan_kode_daftar", "Dokumen Buram"] {
        let r = f.reject(&tok, hw.id, bad).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{bad}");
        assert!(
            r.json()["metadata"]["errors"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == "reason_code")
        );
    }
    let r = f
        .post(
            &format!("{BASE}/{}/reject", hw.id),
            &tok,
            &json!({ "documents_version": f.version(&tok, hw.id).await }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(decisions(&f, hw.id).await.is_empty());
    assert_eq!(practitioner_notices(&f, hw.id).await, (vec![], 0));

    let r = f.reject(&tok, hw.id, "sip_document_invalid").await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/health-worker-verifications/{health_worker_id}/reject",
    );
    assert_eq!(r.json()["data"]["reason_code"], "sip_document_invalid");
    assert_eq!(status_of(&f, hw.id).await, ("rejected".to_string(), false));
    assert_eq!(
        decisions(&f, hw.id).await,
        vec![(
            "rejected".to_string(),
            Some("sip_document_invalid".to_string()),
            verifier
        )]
    );
    let events = subject_events(&f, "e_10", "health_worker_verification_rejected", hw.id).await;
    assert_eq!(events.len(), 1);
    assert_event_complete(&events[0], "e_10");
    // AC3 + TD-1003: tenaga kesehatan diberi tahu (di dalam aplikasi + email) tanpa kode alasan di pemberitahuan.
    let rejected_decision = last_decision_id(&f, hw.id).await;
    assert_eq!(
        practitioner_notices(&f, hw.id).await,
        (
            vec![(
                "practitioner_verification_rejected".to_string(),
                rejected_decision
            )],
            1
        )
    );
    let params: Value =
        sqlx::query_scalar("SELECT params FROM app.in_app_notification WHERE target_id = $1")
            .bind(rejected_decision)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(params, json!({}));
    let d = f.get(&format!("{BASE}/{}", hw.id), &tok).await.json();
    assert_eq!(
        d["data"]["last_decision"]["reason_code"],
        "sip_document_invalid"
    );

    // Perbaikan tiruan oleh tenaga kesehatan (jalur B2 belum ada): kembali Menunggu verifikasi. Konfirmasi lama
    // tidak berlaku untuk pengajuan baru.
    sqlx::query!(
        "UPDATE app.health_worker SET verification_status = 'pending', updated_at = now() WHERE id = $1",
        hw.id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let d = f.get(&format!("{BASE}/{}", hw.id), &tok).await.json();
    assert_eq!(d["data"]["affiliation"]["current"], false);
    assert_eq!(d["data"]["checks"]["affiliation_recorded"], false);
    let r = f.approve(&tok, hw.id).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3170"), "{}", r.body);
    assert_eq!(f.affiliation(&tok, hw.id).await.status, 200);
    assert_eq!(f.approve(&tok, hw.id).await.status, 200);
    assert_eq!(decisions(&f, hw.id).await.len(), 2);
    let (notices, jobs) = practitioner_notices(&f, hw.id).await;
    assert_eq!(
        notices.iter().map(|n| n.0.as_str()).collect::<Vec<_>>(),
        [
            "practitioner_verification_rejected",
            "practitioner_verification_approved"
        ]
    );
    assert_eq!(jobs, 2);
}

// trace: TC-US-203-5 (dua Verifikator bersamaan: keputusan pertama menang, yang kedua ditolak dan tercatat)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn first_decision_wins_when_two_verifiers_decide_concurrently() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    for round in 0..3 {
        let (_a, ta) = f.verifier().await;
        let (_b, tb) = f.verifier().await;
        let hw = health_worker(&f.pool, READY).await;
        assert_eq!(f.affiliation(&ta, hw.id).await.status, 200);
        let (ra, rb) = tokio::join!(
            f.approve(&ta, hw.id),
            f.reject(&tb, hw.id, "str_document_invalid")
        );
        let mut statuses = [ra.status, rb.status];
        statuses.sort_unstable();
        assert_eq!(
            statuses,
            [200, 409],
            "putaran {round}: {} | {}",
            ra.body,
            rb.body
        );
        let loser = if ra.status == 409 { &ra } else { &rb };
        assert_eq!(code(loser), "3173");
        assert_eq!(decisions(&f, hw.id).await.len(), 1);
        // Pihak kalah tidak memberi tahu: tepat satu pemberitahuan per keputusan (TD-1003).
        let (notices, jobs) = practitioner_notices(&f, hw.id).await;
        assert_eq!((notices.len(), jobs), (1, 1), "putaran {round}");
        let expected = if ra.status == 200 {
            "approved"
        } else {
            "rejected"
        };
        assert_eq!(status_of(&f, hw.id).await.0, expected);
        let lost_action = if ra.status == 409 {
            "health_worker_verification_approved"
        } else {
            "health_worker_verification_rejected"
        };
        let failed: Vec<Value> = subject_events(&f, "e_10", lost_action, hw.id)
            .await
            .into_iter()
            .filter(|e| e["outcome"] == "failure")
            .collect();
        assert_eq!(failed.len(), 1, "pihak kalah tercatat E-10 hasil gagal");
        assert_eq!(failed[0]["outcome_reason_code"], "already_decided");
        assert_event_complete(&failed[0], "e_10");
    }
    // Berurutan: keputusan kedua → 3173 tanpa perubahan.
    let (_v, tok) = f.verifier().await;
    let hw = health_worker(&f.pool, READY).await;
    assert_eq!(f.affiliation(&tok, hw.id).await.status, 200);
    assert_eq!(f.approve(&tok, hw.id).await.status, 200);
    for r in [
        f.approve(&tok, hw.id).await,
        f.reject(&tok, hw.id, "str_document_invalid").await,
    ] {
        assert_eq!((r.status, code(&r).as_str()), (409, "3173"), "{}", r.body);
    }
    assert_eq!(status_of(&f, hw.id).await.0, "approved");
    assert_eq!(decisions(&f, hw.id).await.len(), 1);
}

fn endpoints(hw: &Hw) -> Vec<(&'static str, String, Option<Value>)> {
    let v = json!({ "documents_version": "0".repeat(64) });
    vec![
        ("GET", BASE.to_string(), None),
        ("GET", format!("{BASE}/{}", hw.id), None),
        (
            "POST",
            format!("{BASE}/{}/affiliation-confirmation", hw.id),
            Some(
                json!({ "confirmed_on": "2026-12-01", "confirmation_method": "Telepon", "clinic_officer_name": "Petugas" }),
            ),
        ),
        ("POST", format!("{BASE}/{}/approve", hw.id), Some(v.clone())),
        (
            "POST",
            format!("{BASE}/{}/reject", hw.id),
            Some(
                json!({ "reason_code": "str_document_invalid", "documents_version": "0".repeat(64) }),
            ),
        ),
        (
            "POST",
            format!("{LICENSES}/{}/document-download-url", hw.str_id),
            Some(json!({})),
        ),
        ("GET", REASONS.to_string(), None),
    ]
}

async fn call(f: &Fixture, e: &(&str, String, Option<Value>), token: Option<&str>) -> Resp {
    let headers: Vec<String> = token
        .map(|t| vec![format!("Authorization: Bearer {t}")])
        .unwrap_or_default();
    let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
    match &e.2 {
        None => request(f.addr, e.0, &e.1, &refs).await,
        Some(b) => request_json(f.addr, e.0, &e.1, &refs, b).await,
    }
}

// trace: US-203 (hanya Verifikator, BR-005), KU-03, coding-standards §7.3 (tanpa token / realm lain → 401; sub-peran
// lain termasuk Super Admin → 403; ID asing → 404 identik; tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn access_is_denied_to_everyone_but_active_verifiers() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let hw = health_worker(&f.pool, READY).await;
    let before = outbox_containing(&f, &hw.id.hyphenated().to_string()).await;
    let hr = common::token(
        &f.keys.korporat,
        KORPORAT_ISS,
        KORPORAT_AUD,
        &format!("uji-hr-{}", files::random_hex(6)),
    );
    let patient = common::token(
        &f.keys.pasien,
        PASIEN_ISS,
        PASIEN_AUD,
        &format!("uji-pasien-{}", files::random_hex(6)),
    );
    for e in endpoints(&hw) {
        for (who, tok) in [
            ("tanpa token", None),
            ("HR", Some(hr.as_str())),
            ("pasien", Some(patient.as_str())),
        ] {
            let r = call(&f, &e, tok).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (401, "2001"),
                "{who} {} {}",
                e.0,
                e.1
            );
        }
    }
    for role in AdminSubRole::ALL
        .into_iter()
        .filter(|r| *r != AdminSubRole::Verifier)
    {
        let (_id, sub) = new_admin(&f.pool, &[role]).await;
        let tok = f.admin_token(&sub);
        for e in endpoints(&hw) {
            let r = call(&f, &e, Some(&tok)).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (403, "2003"),
                "{role:?} {} {}",
                e.0,
                e.1
            );
        }
    }
    assert_eq!(status_of(&f, hw.id).await.0, "pending", "tidak ada efek");
    assert!(decisions(&f, hw.id).await.is_empty());
    let confirmations: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.health_worker_affiliation_confirmation WHERE health_worker_id = $1"#,
        hw.id
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(confirmations, 0);
    assert_eq!(
        outbox_containing(&f, &hw.id.hyphenated().to_string()).await,
        before
    );

    // ID tidak ada, terhapus lunak, atau bukan UUID → 404 identik untuk Verifikator sah.
    let (_v, tok) = f.verifier().await;
    let deleted = health_worker(&f.pool, READY).await;
    sqlx::query!(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        deleted.id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let mut bodies = Vec::new();
    for target in [
        new_id().hyphenated().to_string(),
        deleted.id.hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        for (m, path, body) in [
            ("GET", format!("{BASE}/{target}"), None),
            (
                "POST",
                format!("{BASE}/{target}/affiliation-confirmation"),
                Some(
                    json!({ "confirmed_on": "2026-12-01", "confirmation_method": "Telepon", "clinic_officer_name": "Petugas" }),
                ),
            ),
            (
                "POST",
                format!("{BASE}/{target}/approve"),
                Some(json!({ "documents_version": "0".repeat(64) })),
            ),
            (
                "POST",
                format!("{BASE}/{target}/reject"),
                Some(
                    json!({ "reason_code": "str_document_invalid", "documents_version": "0".repeat(64) }),
                ),
            ),
        ] {
            let r = call(&f, &(m, path.clone(), body), Some(&tok)).await;
            assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{m} {path}");
            let mut j = r.json();
            j["metadata"]["correlation_id"] = Value::Null;
            bodies.push(j);
        }
    }
    assert!(
        bodies.windows(2).all(|w| w[0] == w[1]),
        "404 identik: {bodies:?}"
    );
    assert!(decisions(&f, deleted.id).await.is_empty());
    // Dokumen milik tenaga kesehatan terhapus juga tidak dapat diunduh.
    let r = f
        .post(
            &format!("{LICENSES}/{}/document-download-url", deleted.str_id),
            &tok,
            &json!({}),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"));
}
