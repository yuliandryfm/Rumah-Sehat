//! Pemrosesan permintaan hak subjek data oleh Petugas PDP (US-1603 bagian backend; T1 EP-16) lewat HTTP sungguhan:
//! router lengkap proses `api` (`build_router`: penegak kebijakan, validator token realm `admin` dan `pasien` dengan
//! kunci realm uji, resolver akun dan penjaga sesi modul identity di atas PostgreSQL efemeral
//! `scripts/db-ephemeral.sh`, role runtime `rs_api`). KEK uji di memori, jam server tetap (`FixedClock`). Beberapa
//! server berbagi database dengan jam berbeda supaya permintaan dapat diajukan "di masa lalu" (mendesak, lewat batas).
//! Tanpa variabel database, test GAGAL. Data sintetis.
//!
//! Skenario: antrean dengan sisa waktu, tanda mendesak 12 jam, dan lewat batas, urut batas waktu terdekat (US-1603
//! AC1, AC2); detail dengan keterangan pemohon dan E-05 pembukaan; mulai proses, selesai dengan tanggapan, dan tolak
//! dengan kode alasan (E-13 lengkap, tanggapan terenkripsi, pasien melihat tanggapan, US-1603 AC3, AC7); transisi tidak
//! sah 409; pemberitahuan tanggapan ke akun pemohon lewat email dan di dalam aplikasi, tidak ke pasien lain dan tanpa isi
//! tanggapan (US-1603 AC3 lewat US-1001); penghapusan belum dapat diselesaikan (US-1605 AC3); hanya sub-peran Petugas PDP (403 untuk Super Admin dan
//! Layanan Pelanggan, 401 untuk realm pasien); validasi masukan. US-1603 AC6: Selesai atas pembatasan/keberatan
//! membatasi akun (gerbang pemesanan menolak, pasien melihat statusnya), pencabutan atas permintaan pasien atau setelah
//! keberatan diputuskan kembali ke status menurut bukti persetujuan, E-13 keduanya, dan penolakan tanpa efek (jenis lain,
//! belum Selesai, sudah dicabut, alasan tidak sesuai, subjek anggota keluarga, bukan Petugas PDP).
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
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use crypto::{Keyring, KeyringConfig, System};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, TestKek, new_admin, new_family_member, new_patient};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::privacy::api as privacy;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;

const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const OWN: &str = "/patient/v1/data-subject-requests";
const QUEUE: &str = "/backoffice/v1/data-subject-requests";
const SUMMARY: &str = "/backoffice/v1/data-subject-request-summary";
const NOTIFICATIONS: &str = "/patient/v1/notifications";

/// Baris riwayat status: versi, status tujuan, jenis pelaku, akun pelaku, kode alasan.
type EventRow = (i32, String, String, Option<Uuid>, Option<String>);

struct Fixture {
    pool: PgPool,
    relay: PgPool,
    keys: Arc<TestKeys>,
    /// Server dengan jam T0 (Petugas PDP dan pasien).
    addr: SocketAddr,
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

async fn serve(pool: &PgPool, keys: &TestKeys, at: OffsetDateTime) -> SocketAddr {
    let clock = Arc::new(FixedClock::new(at));
    let storage = Arc::new(common::unused_file_storage());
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
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: pool.clone(),
            clock,
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(pool.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_data_subject_requests(Arc::new(keyring));
    let auth = common::auth_state(keys, Arc::new(SystemClock));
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
    addr
}

impl Fixture {
    async fn new() -> Self {
        let pool = files::app_pool().await;
        let keys = Arc::new(TestKeys::generate());
        let addr = serve(&pool, &keys, T0).await;
        Self {
            relay: relay_pool().await,
            pool,
            keys,
            addr,
        }
    }

    async fn officer(&self) -> (Uuid, String) {
        self.admin(&[AdminSubRole::PrivacyOfficer]).await
    }

    async fn admin(&self, roles: &[AdminSubRole]) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, roles).await;
        (
            id,
            common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        )
    }

    /// Pasien mengajukan permintaan di server berjam `at` (token baru saja masuk ulang menurut jam itu).
    async fn submit_at(
        &self,
        at: OffsetDateTime,
        p: &Patient,
        recipient: Uuid,
        kind: &str,
        detail: Option<&str>,
    ) -> (Uuid, String) {
        let addr = if at == T0 {
            self.addr
        } else {
            serve(&self.pool, &self.keys, at).await
        };
        let token = common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            Some(at.unix_timestamp() - 30),
        );
        let mut body = json!({ "request_type": kind, "care_recipient_id": recipient.to_string() });
        if let Some(d) = detail {
            body["detail"] = json!(d);
        }
        let r = request_json(
            addr,
            "POST",
            OWN,
            &[&format!("Authorization: Bearer {token}")],
            &body,
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = r.json()["data"].clone();
        (
            d["request_id"].as_str().unwrap().parse().unwrap(),
            d["request_number"].as_str().unwrap().to_string(),
        )
    }

    async fn submit(&self, p: &Patient, kind: &str, detail: Option<&str>) -> (Uuid, String) {
        self.submit_at(T0, p, p.owner_care_recipient_id, kind, detail)
            .await
    }

    fn patient_token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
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

    async fn post(&self, path: &str, token: &str, body: Option<&Value>) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        match body {
            Some(b) => request_json(self.addr, "POST", path, &[&auth], b).await,
            None => request(self.addr, "POST", path, &[&auth]).await,
        }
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

    /// Kotak notifikasi pasien `p` lewat API pasien (US-1001 AC4), terbaru dulu.
    async fn notifications(&self, p: &Patient) -> Vec<Value> {
        let r = self.get(NOTIFICATIONS, &self.patient_token(p)).await;
        common::assert_envelope("GET", "/patient/v1/notifications", &r);
        assert_eq!(r.status, 200, "{}", r.body);
        items(&r)
    }

    /// Job email notifikasi pasien atas permintaan `request_id`: (kunci deduplikasi, payload).
    async fn email_jobs(&self, request_id: Uuid) -> Vec<(String, Value)> {
        sqlx::query_as(
            "SELECT dedupe_key, payload FROM app.job \
             WHERE job_type = 'notification_email' AND dedupe_key LIKE $1 ORDER BY created_at, id",
        )
        .bind(format!("%:{}:%", request_id.hyphenated()))
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }
}

/// US-1603 AC3 lewat US-1001: tepat satu email (payload hanya kode kejadian dan akun pemohon) dan tepat satu
/// notifikasi di dalam aplikasi pemohon atas permintaan `id`, tanpa teks tanggapan, nomor permintaan, atau data
/// pemohon (AB-73); pasien lain tidak menerima apa pun.
async fn assert_requester_notified(
    f: &Fixture,
    p: &Patient,
    other: &Patient,
    id: Uuid,
    event: &str,
    secrets: &[&str],
) {
    let jobs = f.email_jobs(id).await;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let (key, payload) = &jobs[0];
    assert_eq!(
        key,
        &format!(
            "notification_email:{event}:{}:{}",
            id.hyphenated(),
            p.account_id.hyphenated()
        )
    );
    assert_eq!(
        payload,
        &json!({ "event": event, "account_id": p.account_id.hyphenated().to_string() })
    );
    let mine: Vec<Value> = f
        .notifications(p)
        .await
        .into_iter()
        .filter(|n| n["target_id"] == id.hyphenated().to_string())
        .collect();
    assert_eq!(mine.len(), 1, "{mine:?}");
    let n = &mine[0];
    assert_eq!(n["event_type"], event);
    assert_eq!(n["template_code"], event);
    assert_eq!(n["target_type"], "data_subject_request");
    assert_eq!(n["is_read"], false);
    assert_eq!(ts(&n["created_at"]), T0);
    let raw = format!("{n} {payload}");
    for s in secrets {
        assert!(!raw.contains(s), "{raw}");
    }
    let stored: Value = sqlx::query_scalar(
        "SELECT params FROM app.in_app_notification WHERE target_id = $1 AND recipient_account_id = $2",
    )
    .bind(id)
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(stored, json!({}));
    // KU-03: notifikasi milik akun pemohon saja.
    assert!(
        f.notifications(other)
            .await
            .iter()
            .all(|n| n["target_id"] != id.hyphenated().to_string())
    );
    let others: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.in_app_notification WHERE target_id = $1 AND recipient_account_id <> $2",
    )
    .bind(id)
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(others, 0);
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

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().cloned().unwrap()
}

// trace: US-1603 AC1 (sisa waktu), AC3 (tanggapan ke pasien di aplikasi), AC7 (tanggapan dan waktunya tersimpan); E-05,
// E-13; DD A17.2, A17.4; ADR-004 (tanggapan hanya INSERT); ADR-005 (tanpa isi tanggapan di audit)
#[tokio::test]
async fn privacy_officer_opens_starts_and_completes_a_request_and_the_patient_sees_the_response() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let secret = "Mohon perbaiki alamat domisili saya ke Jalan Sintetis 7";
    let (id, number) = f.submit(&p, "rectification", Some(secret)).await;
    let (officer_id, officer) = f.officer().await;

    // Antrean: dicari per nomor (huruf kecil dinormalkan), sisa waktu penuh 72 jam, tanpa keterangan.
    let path = format!("{QUEUE}?request_number={}", number.to_lowercase());
    let r = f.get(&path, &officer).await;
    common::assert_envelope("GET", QUEUE, &r);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let list = items(&r);
    assert_eq!(list.len(), 1);
    let item = &list[0];
    assert_eq!(item["request_id"], id.hyphenated().to_string());
    assert_eq!(item["status"], "received");
    assert_eq!(item["request_type"], "rectification");
    assert_eq!(item["urgency"], "on_track");
    assert_eq!(item["seconds_remaining"], 72 * 3600);
    assert_eq!(ts(&item["due_at"]), T0 + Duration::hours(72));
    assert_eq!(item["patient_id"].as_str().map(str::len), Some(36));
    assert!(!r.body.contains("Sintetis 7"));
    common::assert_sukses("GET", "/backoffice/v1/data-subject-requests");

    let r = f.get(SUMMARY, &officer).await;
    common::assert_envelope("GET", SUMMARY, &r);
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["received"].as_i64().unwrap() >= 1);
    assert_eq!(ts(&r.json()["data"]["as_of"]), T0);
    common::assert_sukses("GET", "/backoffice/v1/data-subject-request-summary");

    // Detail: keterangan terbuka, bukti autentikasi ulang, subjek = pemilik akun; E-05 pembukaan tercatat.
    let detail_path = format!("{QUEUE}/{id}");
    let r = f.get(&detail_path, &officer).await;
    common::assert_envelope(
        "GET",
        "/backoffice/v1/data-subject-requests/{request_id}",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["detail"], secret);
    assert_eq!(ts(&d["reauthenticated_at"]), T0 - Duration::seconds(30));
    assert_eq!(d["subject_is_account_owner"], true);
    assert_eq!(d["response"], Value::Null);
    assert_eq!(d["stages"].as_array().unwrap().len(), 1);
    assert_eq!(d["stages"][0]["actor_type"], "patient");
    common::assert_sukses("GET", "/backoffice/v1/data-subject-requests/{request_id}");
    let opened = f.outbox("e_05", id).await;
    assert_eq!(opened.len(), 1);
    assert_event_complete(&opened[0], "e_05");
    assert_eq!(opened[0]["action_name"], "data_subject_request_opened");
    assert_eq!(opened[0]["outcome"], "success");
    assert_eq!(
        opened[0]["actor_account_id"],
        officer_id.hyphenated().to_string()
    );
    assert_eq!(
        opened[0]["subjects"][0]["subject_id"],
        p.owner_care_recipient_id.hyphenated().to_string()
    );
    assert!(!opened[0].to_string().contains("Sintetis 7"));

    // Memutuskan sebelum mulai memproses: 409 tanpa efek.
    let response_text = "Alamat domisili Anda sudah kami perbaiki sesuai permintaan.";
    let decide = format!("{QUEUE}/{id}/decision");
    let complete = json!({ "outcome": "completed", "response": response_text });
    let r = f.post(&decide, &officer, Some(&complete)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);

    // Mulai proses: Diterima -> Diproses, E-13; mulai lagi = 409.
    let start = format!("{QUEUE}/{id}/start");
    let r = f.post(&start, &officer, None).await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/start",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "in_progress");
    assert_eq!(ts(&r.json()["data"]["changed_at"]), T0);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/start",
    );
    let r = f.post(&start, &officer, None).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"));

    // Validasi keputusan: kode alasan untuk Selesai, tanggapan kosong, field tak dikenal.
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "completed", "reason_code": "other", "response": "x" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        vec![("reason_code".into(), "not_applicable".into())]
    );
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "completed", "response": "   " })),
        )
        .await;
    assert_eq!(
        field_codes(&r),
        vec![("response".into(), "required".into())]
    );
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "completed", "response": "x".repeat(4001) })),
        )
        .await;
    assert_eq!(
        field_codes(&r),
        vec![("response".into(), "too_long".into())]
    );
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "completed", "response": "x", "extra": 1 })),
        )
        .await;
    assert_eq!(r.status, 422);
    // Belum diputuskan (409 dan 422 di atas): belum ada pemberitahuan.
    assert!(f.email_jobs(id).await.is_empty());
    assert!(f.notifications(&p).await.is_empty());

    // Selesai dengan tanggapan: tersimpan terenkripsi, E-13 tanpa isi tanggapan.
    let r = f.post(&decide, &officer, Some(&complete)).await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/decision",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "completed");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/decision",
    );
    let stored: (Vec<u8>, Uuid, OffsetDateTime) = sqlx::query_as(
        "SELECT response_enc, created_by, created_at FROM app.data_subject_request_response \
         WHERE data_subject_request_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert!(
        !stored
            .0
            .windows(response_text.len())
            .any(|w| w == response_text.as_bytes())
    );
    assert_eq!((stored.1, stored.2), (officer_id, T0));
    let events: Vec<EventRow> = sqlx::query_as(
        "SELECT version, to_status, actor_type, actor_account_id, reason_code \
         FROM app.data_subject_request_status_event WHERE data_subject_request_id = $1 ORDER BY version",
    )
    .bind(id)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        events,
        vec![
            (
                1,
                "received".into(),
                "patient".into(),
                Some(p.account_id),
                None
            ),
            (
                2,
                "in_progress".into(),
                "rs_admin".into(),
                Some(officer_id),
                None
            ),
            (
                3,
                "completed".into(),
                "rs_admin".into(),
                Some(officer_id),
                None
            ),
        ]
    );
    let e13: Vec<Value> = f.outbox("e_13", id).await;
    let actions: Vec<&str> = e13
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        vec![
            "data_subject_request_submitted",
            "data_subject_request_processing_started",
            "data_subject_request_completed",
        ]
    );
    for e in &e13[1..] {
        assert_event_complete(e, "e_13");
        assert_eq!(e["actor_account_id"], officer_id.hyphenated().to_string());
        assert_eq!(
            e["subjects"][0]["subject_id"],
            p.owner_care_recipient_id.hyphenated().to_string()
        );
        let raw = e.to_string();
        assert!(raw.contains("privacy_officer"), "{raw}");
        assert!(!raw.contains("sudah kami perbaiki"), "{raw}");
        assert!(!raw.contains(&number), "{raw}");
    }
    assert!(e13[2].to_string().contains("completed"));

    // Pemohon diberi tahu lewat email dan di dalam aplikasi (US-1603 AC3, matriks EP-10), pasien lain tidak.
    let other = new_patient(&f.pool).await;
    assert_requester_notified(
        &f,
        &p,
        &other,
        id,
        "data_subject_request_completed",
        &[response_text, &number, "Sintetis 7", "rectification"],
    )
    .await;

    // Status akhir tidak dapat diputuskan ulang.
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "rejected", "reason_code": "other", "response": "ulang" })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"));
    // Keputusan ulang yang ditolak tidak memberi tahu lagi.
    assert_eq!(f.email_jobs(id).await.len(), 1);
    assert_eq!(f.notifications(&p).await.len(), 1);

    // Pasien melihat tanggapan dan tahap penanganan di aplikasi (US-1603 AC3).
    let r = f.get(&format!("{OWN}/{id}"), &f.patient_token(&p)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "completed");
    assert_eq!(d["response"]["text"], response_text);
    assert_eq!(ts(&d["response"]["responded_at"]), T0);
    let stages: Vec<&str> = d["stages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["status"].as_str().unwrap())
        .collect();
    assert_eq!(stages, vec!["received", "in_progress", "completed"]);

    // Petugas PDP melihat tanggapan di detail, dan permintaan muncul di daftar Selesai (tanpa sisa waktu).
    let r = f.get(&detail_path, &officer).await;
    assert_eq!(r.json()["data"]["response"]["text"], response_text);
    assert_eq!(r.json()["data"]["urgency"], "closed");
    let r = f
        .get(
            &format!("{QUEUE}?status=completed&request_number={number}"),
            &officer,
        )
        .await;
    let list = items(&r);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["seconds_remaining"], Value::Null);
    let r = f
        .get(&format!("{QUEUE}?request_number={number}"), &officer)
        .await;
    assert!(items(&r).is_empty());
}

// trace: US-1603 AC3 (alasan penolakan sampai ke pasien), DD A17.2 (kode alasan wajib untuk Ditolak), US-1605 AC3
// (penghapusan terblokir L-06/PT-24, KEPUTUSAN-1703); E-13
#[tokio::test]
async fn rejection_requires_a_reason_and_is_recorded_with_its_code() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let (id, _) = f
        .submit_at(T0, &p, family, "erasure", Some("Hapus data anak saya"))
        .await;
    let (_, officer) = f.officer().await;
    let r = f.post(&format!("{QUEUE}/{id}/start"), &officer, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = f.get(&format!("{QUEUE}/{id}"), &officer).await;
    assert_eq!(r.json()["data"]["subject_is_account_owner"], false);

    let decide = format!("{QUEUE}/{id}/decision");
    // Penghapusan belum dapat dinyatakan Selesai.
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "completed", "response": "Data sudah dihapus." })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        vec![("outcome".into(), "erasure_blocked".into())]
    );
    // Penolakan tanpa kode alasan, atau kode di luar daftar.
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "rejected", "response": "Ditolak." })),
        )
        .await;
    assert_eq!(
        field_codes(&r),
        vec![("reason_code".into(), "required".into())]
    );
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "rejected", "reason_code": "karena_saja", "response": "Ditolak." })),
        )
        .await;
    assert_eq!(r.status, 422);
    let count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.data_subject_request_response WHERE data_subject_request_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
    // Keputusan yang ditolak validasi tidak memberi tahu.
    assert!(f.email_jobs(id).await.is_empty());

    let reason = "Data rekam medis wajib disimpan sesuai ketentuan retensi.";
    let r = f
        .post(
            &decide,
            &officer,
            Some(&json!({ "outcome": "rejected", "reason_code": "legal_retention_obligation", "response": reason })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "rejected");
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT reason_code FROM app.data_subject_request_status_event \
         WHERE data_subject_request_id = $1 AND to_status = 'rejected'",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(stored.as_deref(), Some("legal_retention_obligation"));
    let e = f
        .outbox("e_13", id)
        .await
        .into_iter()
        .find(|e| e["action_name"] == "data_subject_request_rejected")
        .unwrap();
    assert_event_complete(&e, "e_13");
    assert_eq!(
        e["subjects"][0]["subject_id"],
        family.hyphenated().to_string()
    );
    let raw = e.to_string();
    assert!(raw.contains("legal_retention_obligation"), "{raw}");
    assert!(!raw.contains("rekam medis wajib"), "{raw}");

    // Penolakan juga diberitahukan ke akun pemohon (pemilik akun), bukan ke subjek anggota keluarga; tanpa alasan.
    let other = new_patient(&f.pool).await;
    assert_requester_notified(
        &f,
        &p,
        &other,
        id,
        "data_subject_request_rejected",
        &[reason, "legal_retention_obligation", "erasure", "anak saya"],
    )
    .await;

    // Pasien melihat penolakan, kodenya, dan alasannya.
    let r = f.get(&format!("{OWN}/{id}"), &f.patient_token(&p)).await;
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "rejected");
    assert_eq!(d["response"]["text"], reason);
    assert_eq!(d["stages"][2]["reason_code"], "legal_retention_obligation");
}

// trace: US-1603 AC1 (batas waktu terdekat dulu, sisa waktu), AC2 (mendesak 12 jam, lewat batas), AC4 (3 x 24 jam)
#[tokio::test]
async fn queue_orders_by_deadline_and_flags_urgent_and_overdue_requests() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let me = p.owner_care_recipient_id;
    // Jenis portabilitas hanya dipakai test ini, jadi saringan jenis memisahkan data test lain di database bersama.
    let (overdue, _) = f
        .submit_at(T0 - Duration::hours(73), &p, me, "portability", None)
        .await;
    let (urgent, _) = f
        .submit_at(T0 - Duration::hours(60), &p, me, "portability", None)
        .await;
    let (on_track, _) = f.submit_at(T0, &p, me, "portability", None).await;
    let (_, officer) = f.officer().await;

    let r = f
        .get(&format!("{QUEUE}?request_type=portability"), &officer)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let list = items(&r);
    let ids: Vec<String> = list
        .iter()
        .map(|i| i["request_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        vec![
            overdue.hyphenated().to_string(),
            urgent.hyphenated().to_string(),
            on_track.hyphenated().to_string()
        ]
    );
    assert_eq!(list[0]["urgency"], "overdue");
    assert_eq!(list[0]["seconds_remaining"], -3600);
    assert_eq!(list[1]["urgency"], "urgent");
    assert_eq!(list[1]["seconds_remaining"], 12 * 3600);
    assert_eq!(list[2]["urgency"], "on_track");

    for (flag, expected) in [
        ("overdue", overdue),
        ("urgent", urgent),
        ("on_track", on_track),
    ] {
        let r = f
            .get(
                &format!("{QUEUE}?request_type=portability&urgency={flag}"),
                &officer,
            )
            .await;
        let list = items(&r);
        assert_eq!(list.len(), 1, "{flag}: {}", r.body);
        assert_eq!(list[0]["request_id"], expected.hyphenated().to_string());
    }

    // Halaman 1 + cursor mengikuti urutan batas waktu.
    let r = f
        .get(
            &format!("{QUEUE}?request_type=portability&limit=2"),
            &officer,
        )
        .await;
    let page = r.json()["data"].clone();
    assert_eq!(page["has_more"], true);
    let next = page["next_cursor"].as_str().unwrap().to_string();
    assert_eq!(next, urgent.hyphenated().to_string());
    let r = f
        .get(
            &format!("{QUEUE}?request_type=portability&limit=2&cursor={next}"),
            &officer,
        )
        .await;
    let page = r.json()["data"].clone();
    assert_eq!(page["items"].as_array().unwrap().len(), 1);
    assert_eq!(
        page["items"][0]["request_id"],
        on_track.hyphenated().to_string()
    );
    assert_eq!(page["has_more"], false);

    // Status Diterima saja dan angka antrean.
    let r = f
        .get(
            &format!("{QUEUE}?request_type=portability&status=received"),
            &officer,
        )
        .await;
    assert_eq!(items(&r).len(), 3);
    let r = f.get(SUMMARY, &officer).await;
    let c = r.json()["data"].clone();
    assert!(c["urgent"].as_i64().unwrap() >= 1);
    assert!(c["overdue"].as_i64().unwrap() >= 1);

    // Saringan tidak sah.
    let r = f
        .get(
            &format!("{QUEUE}?status=completed&urgency=urgent"),
            &officer,
        )
        .await;
    assert_eq!(r.status, 422);
    assert_eq!(
        field_codes(&r),
        vec![("urgency".into(), "not_applicable".into())]
    );
    for bad in [
        "?urgency=closed",
        "?status=draft",
        "?request_number=DS-1",
        "?cursor=bukan-uuid",
        "?limit=0",
        "?unknown=1",
    ] {
        let r = f.get(&format!("{QUEUE}{bad}"), &officer).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        common::assert_envelope("GET", QUEUE, &r);
    }
}

// trace: US-1603 (hanya Petugas PDP; Super Admin tidak otomatis), ADR-012 butir 1 (default deny), ADR-011 butir 8
// (realm lain 401); KU-03 (ID tidak ada = 404)
#[tokio::test]
async fn only_privacy_officers_reach_the_requests_and_unknown_requests_are_not_found() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.submit(&p, "information", None).await;
    let (_, super_admin) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (_, cs) = f.admin(&[AdminSubRole::CustomerService]).await;
    let patient = f.patient_token(&p);
    let detail = format!("{QUEUE}/{id}");
    let start = format!("{QUEUE}/{id}/start");
    let decide = format!("{QUEUE}/{id}/decision");
    let body = json!({ "outcome": "completed", "response": "Informasi sudah kami kirim." });
    for token in [&super_admin, &cs] {
        assert_eq!(f.get(QUEUE, token).await.status, 403);
        assert_eq!(f.get(SUMMARY, token).await.status, 403);
        assert_eq!(f.get(&detail, token).await.status, 403);
        assert_eq!(f.post(&start, token, None).await.status, 403);
        assert_eq!(f.post(&decide, token, Some(&body)).await.status, 403);
    }
    assert_eq!(f.get(QUEUE, &patient).await.status, 401);
    assert_eq!(f.post(&start, &patient, None).await.status, 401);
    // Tanpa efek: tetap Diterima, tanpa E-05 pembukaan.
    let status: String = sqlx::query_scalar(
        "SELECT status FROM app.data_subject_request_state WHERE data_subject_request_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(status, "received");
    assert!(f.outbox("e_05", id).await.is_empty());

    let (_, officer) = f.officer().await;
    let ghost = new_id();
    for path in [format!("{QUEUE}/{ghost}"), format!("{QUEUE}/bukan-uuid")] {
        let r = f.get(&path, &officer).await;
        common::assert_envelope("GET", &path, &r);
        assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{path}");
    }
    let r = f
        .post(&format!("{QUEUE}/{ghost}/start"), &officer, None)
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"));
    let r = f
        .post(&format!("{QUEUE}/{ghost}/decision"), &officer, Some(&body))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"));
    common::assert_gagal("GET", "/backoffice/v1/data-subject-requests/{request_id}");
}

/// Versi dan butir utama draf hasil seed migrasi (`20261126200000_privacy_consent_text_draft_seed.sql`).
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";
const LIFT: &str = "/backoffice/v1/data-subject-requests/{request_id}/restriction-lift";

async fn patient_id(f: &Fixture, p: &Patient) -> Uuid {
    sqlx::query_scalar("SELECT id FROM app.patient WHERE account_id = $1")
        .bind(p.account_id)
        .fetch_one(&f.pool)
        .await
        .unwrap()
}

/// Satu bukti butir persetujuan utama seed (`granted`/`withdrawn`) di transaksi sendiri, seperti yang ditulis
/// pendaftaran dan penarikan pasien.
async fn primary_consent(f: &Fixture, pid: Uuid, action: &str) {
    sqlx::query(
        "INSERT INTO app.consent_record \
           (id, patient_id, care_recipient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
         VALUES ($1, $2, NULL, $3, $4, $5, 'patient_app', $6)",
    )
    .bind(new_id())
    .bind(pid)
    .bind(Uuid::parse_str(SEED_VERSION).unwrap())
    .bind(Uuid::parse_str(SEED_ITEM).unwrap())
    .bind(action)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();
}

/// Status pemrosesan, waktu, dan pelaku perubahan terakhir pasien.
async fn processing(f: &Fixture, pid: Uuid) -> (String, Option<OffsetDateTime>, Option<Uuid>) {
    sqlx::query_as(
        "SELECT processing_status, processing_status_changed_at, updated_by FROM app.patient WHERE id = $1",
    )
    .bind(pid)
    .fetch_one(&f.pool)
    .await
    .unwrap()
}

/// Mulai lalu selesaikan permintaan `id` dengan tanggapan; mengembalikan respons keputusan.
async fn start_and_complete(f: &Fixture, officer: &str, id: Uuid) -> Resp {
    let r = f.post(&format!("{QUEUE}/{id}/start"), officer, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    f.post(
        &format!("{QUEUE}/{id}/decision"),
        officer,
        Some(&json!({ "outcome": "completed", "response": "Pemrosesan data Anda kami batasi." })),
    )
    .await
}

/// Event E-13 atas objek pasien `pid` dengan aksi `action` (outbox, belum direlai).
async fn restriction_events(f: &Fixture, pid: Uuid, action: &str) -> Vec<Value> {
    f.outbox("e_13", pid)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == action)
        .collect()
}

/// Perubahan field `field` di payload event: `"<sebelum> -> <sesudah>"` (JSON; `null` bila tidak ada). Field wajib
/// tercatat di `changed_fields`.
fn change(e: &Value, field: &str) -> String {
    assert!(
        e["changed_fields"]
            .as_array()
            .unwrap()
            .iter()
            .any(|f| f == field),
        "{field} tidak ada di {e}"
    );
    format!(
        "{} -> {}",
        e["before_values"][field], e["after_values"][field]
    )
}

// trace: US-1603 AC6 (pembatasan disetujui = "Pemrosesan dibatasi" dengan efek US-1601 AC2 sampai Petugas PDP
// mencabutnya atas permintaan pasien; pencabutan tercatat E-13), UP-54; ADR-009 butir 2 (E-13 satu transaksi)
#[tokio::test]
async fn completing_a_restriction_request_restricts_the_account_until_the_officer_lifts_it() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = patient_id(&f, &p).await;
    primary_consent(&f, pid, "granted").await;
    let (id, _) = f
        .submit(&p, "restriction", Some("Batasi pemrosesan data saya"))
        .await;
    let (officer_id, officer) = f.officer().await;

    let r = f.get(&format!("{QUEUE}/{id}"), &officer).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["processing_status"], "normal");

    // Selesai = akun dibatasi di transaksi keputusan, E-13 dengan permintaan dasarnya.
    let r = start_and_complete(&f, &officer, id).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (status, at, by) = processing(&f, pid).await;
    assert_eq!(
        (status.as_str(), at, by),
        ("restricted", Some(T0), Some(officer_id))
    );
    let applied = restriction_events(&f, pid, "processing_restricted").await;
    assert_eq!(applied.len(), 1, "{applied:?}");
    assert_event_complete(&applied[0], "e_13");
    assert_eq!(applied[0]["object_type"], "patient");
    assert_eq!(applied[0]["actor_account_id"], officer_id.to_string());
    assert_eq!(
        applied[0]["subjects"][0]["subject_id"],
        p.owner_care_recipient_id.to_string()
    );
    assert!(change(&applied[0], "data_subject_request_id").contains(&id.to_string()));
    assert!(change(&applied[0], "processing_status").contains("restricted"));
    assert!(!applied[0].to_string().contains("Pemrosesan data Anda"));

    // Efek US-1601 AC2: pasien melihat status dan pemesanan baru ditolak gerbang persetujuan.
    let r = f
        .get("/patient/v1/consent-status", &f.patient_token(&p))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["processing_status"], "restricted");
    let gate = privacy::booking_consent_gate(
        &f.pool,
        &FixedClock::new(T0),
        privacy::DraftPolicy::Allow,
        pid,
    )
    .await
    .unwrap();
    assert_eq!(gate, privacy::BookingConsent::ProcessingRestricted);
    let r = f.get(&format!("{QUEUE}/{id}"), &officer).await;
    assert_eq!(r.json()["data"]["processing_status"], "restricted");

    // Penarikan butir utama selama dibatasi tidak menimpa pembatasan (bukti tetap tercatat).
    primary_consent(&f, pid, "withdrawn").await;
    assert_eq!(processing(&f, pid).await.0, "restricted");

    // NEGATIF: alasan keberatan untuk permintaan pembatasan, alasan tak dikenal, tanpa alasan, field tak dikenal = 422
    // tanpa efek.
    let lift = format!("{QUEUE}/{id}/restriction-lift");
    let r = f
        .post(
            &lift,
            &officer,
            Some(&json!({ "reason": "objection_decided" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        vec![("reason".into(), "not_applicable".into())]
    );
    for body in [
        json!({ "reason": "karena_saja" }),
        json!({}),
        json!({ "reason": "patient_request", "lain": 1 }),
    ] {
        let r = f.post(&lift, &officer, Some(&body)).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
    }
    assert_eq!(processing(&f, pid).await.0, "restricted");
    assert!(
        restriction_events(&f, pid, "processing_restriction_lifted")
            .await
            .is_empty()
    );

    // Dicabut atas permintaan pasien: kembali "Persetujuan ditarik" karena bukti utama terakhir penarikan.
    let r = f
        .post(
            &lift,
            &officer,
            Some(&json!({ "reason": "patient_request" })),
        )
        .await;
    common::assert_envelope("POST", LIFT, &r);
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["request_id"], id.to_string());
    assert_eq!(d["processing_status"], "consent_withdrawn");
    assert_eq!(ts(&d["changed_at"]), T0);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/restriction-lift",
    );
    assert_eq!(processing(&f, pid).await.0, "consent_withdrawn");
    let lifted = restriction_events(&f, pid, "processing_restriction_lifted").await;
    assert_eq!(lifted.len(), 1, "{lifted:?}");
    assert_event_complete(&lifted[0], "e_13");
    assert_eq!(lifted[0]["actor_account_id"], officer_id.to_string());
    assert!(change(&lifted[0], "lift_reason").contains("patient_request"));
    let s = change(&lifted[0], "processing_status");
    assert!(
        s.contains("restricted") && s.contains("consent_withdrawn"),
        "{s}"
    );

    // NEGATIF: mencabut lagi = 409 3005 tanpa tulisan dan event baru.
    let r = f
        .post(
            &lift,
            &officer,
            Some(&json!({ "reason": "patient_request" })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(
        restriction_events(&f, pid, "processing_restriction_lifted")
            .await
            .len(),
        1
    );
    assert_eq!(processing(&f, pid).await.0, "consent_withdrawn");
    common::assert_gagal(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/restriction-lift",
    );
}

// trace: US-1603 AC6 (keberatan disetujui membatasi akun; dicabut setelah keberatan diputuskan kembali Normal;
// permintaan lain, belum Selesai, subjek anggota keluarga, dan pelaku selain Petugas PDP ditolak tanpa efek), KU-03
#[tokio::test]
async fn objection_restriction_lifts_after_decision_and_invalid_lifts_change_nothing() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = patient_id(&f, &p).await;
    primary_consent(&f, pid, "granted").await;
    let (officer_id, officer) = f.officer().await;
    let (objection, _) = f.submit(&p, "objection", None).await;
    let lift = format!("{QUEUE}/{objection}/restriction-lift");
    let reason = json!({ "reason": "objection_decided" });

    // Belum Selesai: 409 tanpa efek.
    let r = f.post(&lift, &officer, Some(&reason)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);

    let r = start_and_complete(&f, &officer, objection).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(processing(&f, pid).await.0, "restricted");

    // Permintaan pembatasan kedua diselesaikan saat akun sudah dibatasi: status tetap, tanpa event status baru.
    let (second, _) = f.submit(&p, "restriction", None).await;
    let r = start_and_complete(&f, &officer, second).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        restriction_events(&f, pid, "processing_restricted")
            .await
            .len(),
        1
    );

    // Bukan Petugas PDP: 403 (realm pasien 401) tanpa efek.
    let (_, super_admin) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (_, cs) = f.admin(&[AdminSubRole::CustomerService]).await;
    for token in [&super_admin, &cs] {
        assert_eq!(f.post(&lift, token, Some(&reason)).await.status, 403);
    }
    assert_eq!(
        f.post(&lift, &f.patient_token(&p), Some(&reason))
            .await
            .status,
        401
    );
    assert_eq!(processing(&f, pid).await.0, "restricted");

    // Jenis lain yang Selesai: 409. Permintaan tidak ada: 404.
    let (info, _) = f.submit(&p, "information", None).await;
    let r = start_and_complete(&f, &officer, info).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = f
        .post(
            &format!("{QUEUE}/{info}/restriction-lift"),
            &officer,
            Some(&json!({ "reason": "patient_request" })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    let ghost = format!("{QUEUE}/{}/restriction-lift", new_id());
    let r = f.post(&ghost, &officer, Some(&reason)).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(processing(&f, pid).await.0, "restricted");

    // Keberatan diputuskan: kembali Normal (bukti utama terakhir = disetujui).
    let r = f.post(&lift, &officer, Some(&reason)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["processing_status"], "normal");
    let (status, at, by) = processing(&f, pid).await;
    assert_eq!(
        (status.as_str(), at, by),
        ("normal", Some(T0), Some(officer_id))
    );
    let lifted = restriction_events(&f, pid, "processing_restriction_lifted").await;
    assert_eq!(lifted.len(), 1, "{lifted:?}");
    assert!(change(&lifted[0], "lift_reason").contains("objection_decided"));
    assert!(change(&lifted[0], "data_subject_request_id").contains(&objection.to_string()));

    // Subjek anggota keluarga: pembatasan belum tersedia, Selesai 422 tanpa efek; penolakan tetap boleh.
    let family = new_family_member(&f.pool, p.account_id).await;
    let (fam, _) = f
        .submit_at(T0, &p, family, "restriction", Some("Batasi data anak saya"))
        .await;
    let r = start_and_complete(&f, &officer, fam).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        vec![(
            "outcome".into(),
            "restriction_subject_not_account_owner".into()
        )]
    );
    let state: String = sqlx::query_scalar(
        "SELECT status FROM app.data_subject_request_state WHERE data_subject_request_id = $1",
    )
    .bind(fam)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(state, "in_progress");
    let responses: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.data_subject_request_response WHERE data_subject_request_id = $1",
    )
    .bind(fam)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(responses, 0);
    assert_eq!(processing(&f, pid).await.0, "normal");
    let r = f
        .post(
            &format!("{QUEUE}/{fam}/decision"),
            &officer,
            Some(&json!({ "outcome": "rejected", "reason_code": "other", "response": "Belum dapat dibatasi." })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(processing(&f, pid).await.0, "normal");
}
