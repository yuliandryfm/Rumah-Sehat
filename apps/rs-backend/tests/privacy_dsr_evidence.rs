//! Berkas bukti pengerjaan permintaan hak subjek data (US-1603 AC7; DD A17.4 `evidence_file_id`; ADR-018; T1 EP-16)
//! lewat HTTP sungguhan: router lengkap proses `api` (penegak kebijakan, validator token realm `admin` dan `pasien`
//! dengan kunci uji, resolver akun modul identity) di atas PostgreSQL efemeral `scripts/db-ephemeral.sh` (role runtime
//! `rs_api`) dan SeaweedFS efemeral (modul `files`). Jam sistem, karena URL bertanda tangan diperiksa SeaweedFS. Tanpa
//! variabel database atau Docker, test GAGAL. Data dan berkas sintetis.
//!
//! Skenario: Petugas PDP meminta slot, mengunggah PNG, lalu menyelesaikan permintaan dengan bukti: `stored_file` berwadah
//! permintaan (bucket `export`, kategori sendiri), `evidence_file_id` tanggapan, E-13 memuat ID berkas, detail staf
//! `evidence_attached`, URL unduh dengan E-05 bersubjek, dan pasien tidak melihat bukti. Negatif: slot milik Petugas PDP
//! lain, belum diunggah, sudah dipakai, atau bukan UUID ditolak 422 tanpa efek; jenis dan ukuran yang dinyatakan
//! ditolak 415/413; sub-peran lain 403; unduh tanpa bukti 404; kuota slot per jam 429.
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
use files::{SeaweedFs, png};
use foundation::{Clock, SystemClock, Uuid};
use identity_support::{Patient, TestKek, new_admin, new_patient};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

const OWN: &str = "/patient/v1/data-subject-requests";
const QUEUE: &str = "/backoffice/v1/data-subject-requests";
const SLOTS: &str = "/backoffice/v1/data-subject-request-evidence-upload-slots";

struct Fixture {
    _sw: SeaweedFs,
    pool: PgPool,
    relay: PgPool,
    keys: Arc<TestKeys>,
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

impl Fixture {
    async fn new() -> Self {
        let sw = SeaweedFs::start().await;
        let storage = sw
            .file_storage(UploadMethod::Post, Duration::from_secs(600))
            .await;
        sw.create_other_buckets(&storage).await;
        let storage = Arc::new(storage);
        let pool = files::app_pool().await;
        let keys = Arc::new(TestKeys::generate());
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
                clock: Arc::new(SystemClock),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_data_subject_requests(Arc::new(keyring));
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
            _sw: sw,
            relay: relay_pool().await,
            pool,
            keys,
            addr,
        }
    }

    async fn admin(&self, roles: &[AdminSubRole]) -> String {
        let (_, sub) = new_admin(&self.pool, roles).await;
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
    }

    async fn officer(&self) -> String {
        self.admin(&[AdminSubRole::PrivacyOfficer]).await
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

    /// Permintaan `kind` pasien `p` yang sudah Diproses oleh `officer`.
    async fn in_progress(&self, p: &Patient, kind: &str, officer: &str) -> Uuid {
        let token = common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            Some(files::now().unix_timestamp() - 30),
        );
        let r = request_json(
            self.addr,
            "POST",
            OWN,
            &[&format!("Authorization: Bearer {token}")],
            &json!({ "request_type": kind, "care_recipient_id": p.owner_care_recipient_id.to_string() }),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let id: Uuid = r.json()["data"]["request_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        let r = self
            .post(&format!("{QUEUE}/{id}/start"), officer, None)
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        id
    }

    /// Slot bukti untuk `bytes` PNG; mengembalikan respons slot.
    async fn slot(&self, officer: &str, size: usize) -> Resp {
        self.post(
            SLOTS,
            officer,
            Some(&json!({ "content_type": "image/png", "size_bytes": size })),
        )
        .await
    }

    /// Slot + unggah PNG sintetis seperti browser; mengembalikan ID slot.
    async fn uploaded(&self, officer: &str) -> String {
        let bytes = png(16, 16);
        let r = self.slot(officer, bytes.len()).await;
        common::assert_envelope("POST", SLOTS, &r);
        assert_eq!(r.status, 201, "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        let d = &r.json()["data"];
        assert_eq!(d["method"], "post");
        let instruction = UploadInstruction::Post {
            url: d["url"].as_str().unwrap().to_string(),
            fields: d["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["value"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
        };
        let provider = files::upload(&instruction, &bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn decide(&self, officer: &str, id: Uuid, slot: Option<&str>) -> Resp {
        let mut body = json!({
            "outcome": "completed",
            "response": "Data Anda sudah kami perbaiki sesuai permintaan.",
        });
        if let Some(s) = slot {
            body["evidence_upload_slot_id"] = json!(s);
        }
        self.post(&format!("{QUEUE}/{id}/decision"), officer, Some(&body))
            .await
    }

    async fn status_of(&self, id: Uuid) -> String {
        sqlx::query_scalar(
            "SELECT status FROM app.data_subject_request_state WHERE data_subject_request_id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn responses_of(&self, id: Uuid) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.data_subject_request_response WHERE data_subject_request_id = $1",
        )
        .bind(id)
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

fn slot_not_found() -> Vec<(String, String)> {
    vec![(
        "evidence_upload_slot_id".to_string(),
        "not_found".to_string(),
    )]
}

// trace: US-1603 AC7 (bukti tersimpan bersama tanggapan dan waktunya; DD A17.4), ADR-018 (slot, validasi isi, wadah
// retensi), E-13 (ID berkas di keputusan), E-05 (pembukaan bukti oleh Petugas PDP), KU-03 (pasien tidak melihat bukti)
#[tokio::test]
async fn privacy_officer_completes_a_request_with_evidence_and_opens_it_later() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let officer = f.officer().await;
    let id = f.in_progress(&p, "information", &officer).await;

    let slot = f.uploaded(&officer).await;
    common::assert_sukses(
        "POST",
        "/backoffice/v1/data-subject-request-evidence-upload-slots",
    );
    let r = f.decide(&officer, id, Some(&slot)).await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/decision",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "completed");

    // Berkas tercatat berwadah permintaan (bucket export, kategori sendiri) dan dirujuk tanggapan.
    let (file_id, created_by): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT evidence_file_id, created_by FROM app.data_subject_request_response \
         WHERE data_subject_request_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let file_id = file_id.expect("evidence_file_id terisi");
    assert!(created_by.is_some());
    let stored = files::stored_file(&f.pool, file_id).await;
    assert_eq!(stored.bucket, "export");
    assert_eq!(stored.category, "data_subject_request_evidence");
    assert_eq!(
        stored.container_type.as_deref(),
        Some("data_subject_request")
    );
    assert_eq!(stored.container_id, Some(id));
    assert_eq!(stored.mime_type, "image/png");
    let slot_id: Uuid = slot.parse().unwrap();
    assert!(files::slot_consumed(&f.pool, slot_id).await);

    // E-13 keputusan memuat ID berkas bukti.
    let decided = f.outbox("e_13", id).await;
    let completed: Vec<&Value> = decided
        .iter()
        .filter(|e| e["action_name"] == "data_subject_request_completed")
        .collect();
    assert_eq!(completed.len(), 1);
    assert_event_complete(completed[0], "e_13");
    let raw = completed[0].to_string();
    assert!(raw.contains("evidence_file_id"), "{raw}");
    assert!(raw.contains(&file_id.hyphenated().to_string()), "{raw}");

    // Detail staf: tanda bukti terlampir.
    let r = f.get(&format!("{QUEUE}/{id}"), &officer).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["evidence_attached"], true);

    // URL unduh berumur pendek; E-05 atas berkas bersubjek penerima layanan, di-commit sebelum URL.
    let download = format!("{QUEUE}/{id}/evidence-download-url");
    let r = f.post(&download, &officer, None).await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["mime_type"], "image/png");
    assert!(d["url"].as_str().unwrap().starts_with("http"));
    common::assert_sukses(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url",
    );
    let opened = f.outbox("e_05", file_id).await;
    assert_eq!(opened.len(), 1, "{opened:?}");
    assert_event_complete(&opened[0], "e_05");
    assert_eq!(opened[0]["outcome"], "success");
    assert!(
        opened[0]
            .to_string()
            .contains(&p.owner_care_recipient_id.hyphenated().to_string()),
        "{}",
        opened[0]
    );

    // Pasien melihat tanggapan, tetapi tidak ada apa pun tentang bukti.
    let r = f.get(&format!("{OWN}/{id}"), &f.patient_token(&p)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["response"]["text"].is_string());
    assert!(!r.body.contains("evidence"), "{}", r.body);
    assert!(!r.body.contains(&file_id.hyphenated().to_string()));
}

// trace: US-1603 AC7, ADR-018 butir 2, KU-03 (slot yang tidak dapat dipakai ditolak seragam tanpa efek)
#[tokio::test]
async fn unusable_evidence_slots_are_refused_without_deciding_the_request() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let officer = f.officer().await;
    let other_officer = f.officer().await;
    let id = f.in_progress(&p, "access_copy", &officer).await;

    // Slot milik Petugas PDP lain (sudah diunggah).
    let foreign = f.uploaded(&other_officer).await;
    let r = f.decide(&officer, id, Some(&foreign)).await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/decision",
        &r,
    );
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(code(&r), "1001");
    assert_eq!(field_codes(&r), slot_not_found());
    common::assert_gagal(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/decision",
    );
    assert!(!files::slot_consumed(&f.pool, foreign.parse().unwrap()).await);

    // Slot sendiri yang belum diunggah.
    let r = f.slot(&officer, 2048).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let empty = r.json()["data"]["upload_slot_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = f.decide(&officer, id, Some(&empty)).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), slot_not_found());

    // Slot tidak dikenal dan bukan UUID.
    let r = f.decide(&officer, id, Some(&Uuid::nil().to_string())).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), slot_not_found());
    let r = f.decide(&officer, id, Some("bukan-uuid")).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        vec![(
            "evidence_upload_slot_id".to_string(),
            "invalid_format".to_string()
        )]
    );

    // Tanpa efek: masih Diproses, tanpa tanggapan, tanpa E-13 keputusan.
    assert_eq!(f.status_of(id).await, "in_progress");
    assert_eq!(f.responses_of(id).await, 0);
    assert!(
        f.outbox("e_13", id)
            .await
            .iter()
            .all(|e| e["action_name"] != "data_subject_request_completed")
    );

    // Slot yang sudah dipakai keputusan lain tidak dapat dipakai ulang.
    let own = f.uploaded(&officer).await;
    let r = f.decide(&officer, id, Some(&own)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let second = f.in_progress(&p, "information", &officer).await;
    let r = f.decide(&officer, second, Some(&own)).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), slot_not_found());
    assert_eq!(f.status_of(second).await, "in_progress");
    assert_eq!(f.responses_of(second).await, 0);

    // Keputusan tanpa bukti tetap sah; unduh bukti atas permintaan tanpa bukti = 404.
    let r = f.decide(&officer, second, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = f.get(&format!("{QUEUE}/{second}"), &officer).await;
    assert_eq!(r.json()["data"]["evidence_attached"], false);
    let r = f
        .post(
            &format!("{QUEUE}/{second}/evidence-download-url"),
            &officer,
            None,
        )
        .await;
    common::assert_envelope(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url",
        &r,
    );
    assert_eq!(r.status, 404, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/data-subject-requests/{request_id}/evidence-download-url",
    );
    let r = f
        .post(
            &format!("{QUEUE}/{}/evidence-download-url", Uuid::nil()),
            &officer,
            None,
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
}

// trace: US-1603 AC7, NFR-SEC-08 (jenis dan ukuran yang dinyatakan), ADR-012 (hanya Petugas PDP), kuota slot per jam
#[tokio::test]
async fn evidence_slots_are_limited_to_privacy_officers_safe_types_sizes_and_an_hourly_quota() {
    let f = Fixture::new().await;
    let officer = f.officer().await;

    let r = f
        .post(
            SLOTS,
            &officer,
            Some(&json!({ "content_type": "text/plain", "size_bytes": 10 })),
        )
        .await;
    common::assert_envelope("POST", SLOTS, &r);
    assert_eq!(r.status, 415, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/data-subject-request-evidence-upload-slots",
    );
    let r = f
        .post(
            SLOTS,
            &officer,
            Some(&json!({ "content_type": "image/png", "size_bytes": 5_242_881 })),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
    let r = f
        .post(
            SLOTS,
            &officer,
            Some(&json!({ "content_type": "image/png", "size_bytes": 10, "file_name": "x.png" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Sub-peran lain, termasuk Super Admin, ditolak 403 untuk slot dan unduh.
    let p = new_patient(&f.pool).await;
    let id = f.in_progress(&p, "information", &officer).await;
    for roles in [
        &[AdminSubRole::SuperAdmin][..],
        &[AdminSubRole::CustomerService][..],
    ] {
        let other = f.admin(roles).await;
        let r = f.slot(&other, 100).await;
        assert_eq!(r.status, 403, "{roles:?} {}", r.body);
        let r = f
            .post(&format!("{QUEUE}/{id}/evidence-download-url"), &other, None)
            .await;
        assert_eq!(r.status, 403, "{roles:?} {}", r.body);
    }
    // Token pasien bukan token admin.
    let r = f.slot(&f.patient_token(&p), 100).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // Kuota: 30 slot per akun per jam, slot ke-31 = 429 (akun lain tidak terpengaruh).
    let busy = f.officer().await;
    for i in 0..30 {
        let r = f.slot(&busy, 100).await;
        assert_eq!(r.status, 201, "slot ke-{i}: {}", r.body);
    }
    let r = f.slot(&busy, 100).await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(code(&r), "1006");
    let r = f.slot(&officer, 100).await;
    assert_eq!(r.status, 201, "{}", r.body);
}
