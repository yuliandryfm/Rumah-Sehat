//! US-202 bagian B2 (T1: autentikasi realm `nakes` ADR-011, otorisasi ADR-012, berkas dokumen ADR-018): status
//! verifikasi `GET /practitioner/v1/me/verification` dan unggah berkas STR/SIP
//! (`POST /practitioner/v1/license-document-upload-slots` → object storage → `POST /practitioner/v1/license-documents`)
//! lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan
//! SeaweedFS efemeral (Docker). Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data sintetis; nomor STR/SIP
//! dummy.
//!
//! Pemeriksa PDF di sini pengganti ber-penanda (pola `catalog_partner_onboarding.rs`): `/JavaScript` = konten aktif.
//!
//! Negatif yang dicakup: token realm lain (`pasien`, `korporat`), token `nakes` tanpa bukti faktor kedua di `amr`, akun
//! yang belum aktivasi, akun tanpa profil; slot milik tenaga kesehatan lain, slot kedaluwarsa, slot yang sudah dipakai
//! `404`; jenis yang dinyatakan bukan JPG/PNG/PDF dan berkas berjenis palsu/PDF berkonten aktif `415`; ukuran berlebih
//! `413`; jenis dokumen di luar daftar `422`; dokumen yang sudah disetujui dan tenaga kesehatan terverifikasi `3161`.
//! Semua penolakan tanpa perubahan baris izin.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;

use audit_support::assert_events_complete;
use common::{
    KORPORAT_AUD, KORPORAT_ISS, NAKES_AUD, NAKES_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use files::{SeaweedFs, png, random_hex};
use foundation::{Clock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::platform::api::{
    PdfInspectFuture, PdfInspector, PdfVerdict, UploadInstruction, UploadMethod,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

const STATUS: &str = "/practitioner/v1/me/verification";
const SLOTS: &str = "/practitioner/v1/license-document-upload-slots";
const DOCS: &str = "/practitioner/v1/license-documents";
const STR_NUMBER: &str = "STR-SINTETIS-00001234";
const SIP_NUMBER: &str = "SIP-SINTETIS-00005678";

/// Pemeriksa PDF pengganti: penanda `/JavaScript` = konten aktif, selain itu aman.
struct StubInspector;

impl PdfInspector for StubInspector {
    fn inspect<'a>(&'a self, bytes: &'a [u8]) -> PdfInspectFuture<'a> {
        Box::pin(async move {
            if bytes.windows(11).any(|w| w == b"/JavaScript") {
                PdfVerdict::ActiveContent
            } else {
                PdfVerdict::Safe
            }
        })
    }
}

fn pdf(marker: &str) -> Vec<u8> {
    format!("%PDF-1.7\n% {marker}\n1 0 obj\n<< /Type /Catalog >>\nendobj\ntrailer\n<< /Root 1 0 R >>\n%%EOF\n")
        .into_bytes()
}

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(6)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    _sw: SeaweedFs,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

/// Tenaga kesehatan sintetis: akun realm `nakes`, profil, dan baris izin STR/SIP tanpa berkas (bentuk hasil B1).
struct Worker {
    account: Uuid,
    subject: String,
    profile: Uuid,
    clinic: Uuid,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await
        .with_pdf_inspector(Arc::new(StubInspector));
    sw.create_other_buckets(&storage).await;
    let files = Arc::new(storage);
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        _sw: sw,
        addr,
        keys,
        app,
        relay,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.nakes, NAKES_ISS, NAKES_AUD, sub)
        )
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(sub)]).await
    }

    async fn post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(sub)], body).await
    }

    /// Klinik Aktif sintetis.
    async fn clinic(&self) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji Nakes', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'rme_minimal', 'active', 'not_started', now())",
        )
        .bind(id)
        .bind(format!("Klinik Sintetis {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    /// Tenaga kesehatan berstatus akun `status`, profil `pending`, izin STR dan SIP tanpa berkas.
    async fn worker(&self, status: &str) -> Worker {
        let account = new_id();
        let subject = format!("uji-nakes-{}", account.simple());
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'health_worker', 'nakes', $2, $3, $4, now())",
        )
        .bind(account)
        .bind(&subject)
        .bind(format!("{subject}@example.com"))
        .bind(status)
        .execute(&self.app)
        .await
        .unwrap();
        let clinic = self.clinic().await;
        let profile = new_id();
        sqlx::query(
            "INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status) \
             VALUES ($1, $2, $3, 'dr. Nakes Sintetis', 'doctor', 'pending')",
        )
        .bind(profile)
        .bind(account)
        .bind(clinic)
        .execute(&self.app)
        .await
        .unwrap();
        for (kind, number, expires) in [
            ("str", STR_NUMBER, None),
            ("sip", SIP_NUMBER, Some(time::macros::date!(2030 - 12 - 31))),
        ] {
            sqlx::query(
                "INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, \
                                                        expires_on, review_status) \
                 VALUES ($1, $2, $3, $4, $5, 'pending')",
            )
            .bind(new_id())
            .bind(profile)
            .bind(kind)
            .bind(number)
            .bind(expires)
            .execute(&self.app)
            .await
            .unwrap();
        }
        Worker {
            account,
            subject,
            profile,
            clinic,
        }
    }

    /// Slot unggah untuk `bytes` yang dinyatakan `declared`, lalu berkas diunggah; mengembalikan ID slot.
    async fn upload(&self, sub: &str, declared: &str, bytes: &[u8]) -> String {
        let r = self
            .post(
                sub,
                SLOTS,
                &json!({"content_type": declared, "size_bytes": bytes.len()}),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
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
        let provider = files::upload(&instruction, bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    /// Baris izin (semua, termasuk yang digantikan): (jenis, status, ada berkas, nomor).
    async fn licenses(&self, profile: Uuid) -> Vec<(String, String, bool, Option<String>)> {
        sqlx::query_as::<_, (String, String, bool, Option<String>)>(
            "SELECT document_type_code, review_status, file_id IS NOT NULL, document_number \
               FROM app.health_worker_license WHERE health_worker_id = $1 ORDER BY created_at, id",
        )
        .bind(profile)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Event audit outbox bertenant `tenant` (urut waktu).
    async fn events_of_tenant(&self, tenant: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(tenant.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn approve_license(&self, profile: Uuid, kind: &str) {
        let reviewer = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                      full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Verifikator Sintetis')",
        )
        .bind(reviewer)
        .bind(format!("uji-ver-{}", reviewer.simple()))
        .bind(format!("ver-{}@example.com", reviewer.simple()))
        .execute(&self.app)
        .await
        .unwrap();
        let n = sqlx::query(
            "UPDATE app.health_worker_license SET review_status = 'approved', reviewed_at = now(), reviewed_by = $3 \
              WHERE health_worker_id = $1 AND document_type_code = $2 AND review_status = 'pending' \
                AND file_id IS NOT NULL AND deleted_at IS NULL",
        )
        .bind(profile)
        .bind(kind)
        .bind(reviewer)
        .execute(&self.app)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(n, 1);
    }
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-202 AC2 (status dan melengkapi dokumen), ADR-011 butir 3/8 (realm `nakes`, `amr`), ADR-012 butir 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_worker_sees_own_status_with_masked_numbers_and_other_realms_are_refused() {
    let w = world().await;
    let hw = w.worker("active").await;

    let r = w.get(&hw.subject, STATUS).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("GET", "/practitioner/v1/me/verification");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["verification_status"], "pending");
    assert_eq!(d["profession"], "doctor");
    assert_eq!(d["clinic_id"], hw.clinic.to_string());
    assert_eq!(d["documents_complete"], false);
    let docs = d["documents"].as_array().unwrap();
    assert_eq!(docs.len(), 2);
    assert_eq!(docs[0]["document_type"], "str");
    assert_eq!(docs[0]["number_last4"], "1234");
    assert_eq!(docs[0]["expires_on"], Value::Null);
    assert_eq!(docs[0]["file_uploaded"], false);
    assert_eq!(docs[0]["review_status"], "pending");
    assert_eq!(docs[1]["document_type"], "sip");
    assert_eq!(docs[1]["number_last4"], "5678");
    assert_eq!(docs[1]["expires_on"], "2030-12-31");
    // Nomor lengkap tidak pernah dikirim ulang.
    assert!(!r.body.contains(STR_NUMBER) && !r.body.contains(SIP_NUMBER));

    // NEGATIF: token realm `pasien` dan `korporat` dengan subjek yang sama ditolak 401 (realm lain).
    for (key, iss, aud) in [
        (&w.keys.pasien, PASIEN_ISS, PASIEN_AUD),
        (&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD),
    ] {
        let t = token(key, iss, aud, &hw.subject);
        let r = common::request(
            w.addr,
            "GET",
            STATUS,
            &[&format!("Authorization: Bearer {t}")],
        )
        .await;
        assert_eq!(r.status, 401, "{iss}: {}", r.body);
        common::assert_gagal("GET", "/practitioner/v1/me/verification");
    }

    // NEGATIF: token `nakes` tanpa bukti faktor kedua (`amr` hanya password) ditolak 401 2001.
    let now = SystemClock.now().unix_timestamp();
    let no_mfa = w
        .keys
        .nakes
        .sign(&json!({
            "iss": NAKES_ISS, "aud": NAKES_AUD, "sub": hw.subject, "typ": "Bearer", "sid": "sesi-uji",
            "azp": "rs-nakes-mobile", "iat": now - 5, "exp": now + 300, "amr": ["pwd"],
        }))
        .unwrap();
    let r = common::request(
        w.addr,
        "GET",
        STATUS,
        &[&format!("Authorization: Bearer {no_mfa}")],
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(rc(&r), "2001");

    // NEGATIF: akun yang belum aktivasi 401 2001 (hanya realm `korporat` yang dijawab 2007, KEPUTUSAN-855); akun
    // nakes tanpa profil 404.
    let pending = w.worker("pending_activation").await;
    let r = w.get(&pending.subject, STATUS).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(rc(&r), "2001");
    let orphan = w.worker("active").await;
    sqlx::query(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(orphan.profile)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.get(&orphan.subject, STATUS).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(rc(&r), "3001");
}

// trace: US-202 AC1/AC2 (foto STR dan SIP setelah login pertama, KEPUTUSAN-1742), DD A4.2 (unggahan baru = baris
// baru), ADR-018 butir 2, ADR-009 (E-10 tanpa nomor/berkas)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn health_worker_uploads_str_and_sip_files_replaces_a_rejected_one_with_complete_audit() {
    let w = world().await;
    let hw = w.worker("active").await;

    let slot = w.upload(&hw.subject, "image/png", &png(16, 16)).await;
    common::assert_sukses("POST", "/practitioner/v1/license-document-upload-slots");
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/practitioner/v1/license-documents");
    let d = &r.json()["data"];
    assert_eq!(d["documents"][0]["file_uploaded"], true);
    assert_eq!(d["documents"][1]["file_uploaded"], false);
    assert_eq!(d["documents_complete"], false);
    // Berkas pertama dipasang pada baris pendaftaran (tanpa baris baru).
    let rows = w.licenses(hw.profile).await;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().any(|r| r.0 == "str" && r.2 && r.1 == "pending"));

    let slot = w
        .upload(&hw.subject, "application/pdf", &pdf("sip-sintetis"))
        .await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "sip", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["documents_complete"], true);

    // Verifikator menolak SIP (disimulasikan langsung di database; jalur keputusan milik US-203).
    sqlx::query(
        "UPDATE app.health_worker_license SET review_status = 'rejected', reviewed_at = now(), \
                reviewed_by = (SELECT id FROM app.account WHERE id = $2), rejection_reason = 'Foto SIP buram' \
          WHERE health_worker_id = $1 AND document_type_code = 'sip' AND deleted_at IS NULL",
    )
    .bind(hw.profile)
    .bind(hw.account)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.get(&hw.subject, STATUS).await;
    assert_eq!(
        r.json()["data"]["documents"][1]["review_status"],
        "rejected"
    );
    assert_eq!(
        r.json()["data"]["documents"][1]["rejection_reason"],
        "Foto SIP buram"
    );

    // Perbaikan: unggahan baru menjadi baris baru (nomor dan tanggal disalin), baris lama `superseded`.
    let slot = w.upload(&hw.subject, "image/png", &png(20, 20)).await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "sip", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let sip = &r.json()["data"]["documents"][1];
    assert_eq!(sip["review_status"], "pending");
    assert_eq!(sip["rejection_reason"], Value::Null);
    assert_eq!(sip["expires_on"], "2030-12-31");
    let rows = w.licenses(hw.profile).await;
    assert_eq!(rows.len(), 3);
    let sips: Vec<_> = rows.iter().filter(|r| r.0 == "sip").collect();
    assert_eq!(sips[0].1, "superseded");
    assert_eq!(sips[1].1, "pending");
    assert!(sips[1].2);
    assert_eq!(sips[1].3.as_deref(), Some(SIP_NUMBER));

    // Audit: E-10 per unggahan (bertenant klinik) dan penggantian; tanpa nomor STR/SIP, kunci objek, atau URL.
    let events = w.events_of_tenant(hw.clinic).await;
    assert_events_complete(&events, &["e_10"]);
    let acts = actions(&events);
    assert_eq!(
        acts.iter()
            .filter(|a| *a == "health_worker_license_document_uploaded")
            .count(),
        3
    );
    assert_eq!(
        acts.iter()
            .filter(|a| *a == "health_worker_license_superseded")
            .count(),
        1
    );
    for e in &events {
        assert_eq!(e["actor_account_id"], hw.account.to_string());
        assert_eq!(e["tenant_id"], hw.clinic.to_string());
    }
    let text = serde_json::to_string(&events).unwrap();
    for leak in [STR_NUMBER, SIP_NUMBER, "://", "Foto SIP buram"] {
        assert!(!text.contains(leak), "{leak}");
    }
}

// trace: TC-US-202-3 (berkas palsu, PDF berkonten aktif, melebihi batas), ADR-018 butir 2, KU-03 (slot akun lain),
// US-202 AC2 (dokumen disetujui / tenaga kesehatan terverifikasi tidak dapat diganti)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_uploads_foreign_or_expired_slots_and_locked_documents_change_nothing() {
    let w = world().await;
    let hw = w.worker("active").await;
    let other = w.worker("active").await;
    let before = w.licenses(hw.profile).await;

    // Jenis yang dinyatakan di luar daftar 415; ukuran berlebih 413; jenis dokumen di luar daftar 422.
    let r = w
        .post(
            &hw.subject,
            SLOTS,
            &json!({"content_type": "image/gif", "size_bytes": 100}),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    common::assert_gagal("POST", "/practitioner/v1/license-document-upload-slots");
    let r = w
        .post(
            &hw.subject,
            SLOTS,
            &json!({"content_type": "image/png", "size_bytes": 5_242_881}),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
    let slot = w.upload(&hw.subject, "image/png", &png(8, 8)).await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "assignment_letter", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_gagal("POST", "/practitioner/v1/license-documents");

    // Slot milik tenaga kesehatan lain 404 (KU-03), tanpa efek pada keduanya.
    let foreign = w.upload(&other.subject, "image/png", &png(8, 8)).await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": foreign}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(rc(&r), "3001");

    // Slot kedaluwarsa 404.
    let expired = w.upload(&hw.subject, "image/png", &png(8, 8)).await;
    files::expire_slot_past_grace(&w.app, expired.parse().unwrap()).await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": expired}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Berkas berjenis palsu (dinyatakan PNG, isinya teks) dan PDF berkonten aktif 415, tercatat E-10 gagal.
    let fake = w
        .upload(&hw.subject, "image/png", b"bukan gambar sama sekali")
        .await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": fake}),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let active = w
        .upload(
            &hw.subject,
            "application/pdf",
            &pdf("/JavaScript (app.alert)"),
        )
        .await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "sip", "upload_slot_id": active}),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(w.licenses(hw.profile).await, before);
    assert_eq!(w.licenses(other.profile).await.len(), 2);
    let failed = w.events_of_tenant(hw.clinic).await;
    assert_events_complete(&failed, &["e_10"]);
    assert_eq!(failed.len(), 2, "{failed:?}");
    assert!(failed.iter().all(|e| e["outcome"] == "failure"));
    let reasons: Vec<_> = failed
        .iter()
        .map(|e| e["outcome_reason_code"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(reasons, ["file_type_rejected", "file_type_rejected"]);

    // Slot yang sudah dipakai tidak dapat dipakai ulang (404).
    let slot = w.upload(&hw.subject, "image/png", &png(8, 8)).await;
    let ok = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(ok.status, 201, "{}", ok.body);
    let again = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "sip", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(again.status, 404, "{}", again.body);

    // Dokumen STR yang sudah disetujui tidak dapat diganti: 3161 tanpa efek.
    w.approve_license(hw.profile, "str").await;
    let rows = w.licenses(hw.profile).await;
    let slot = w.upload(&hw.subject, "image/png", &png(9, 9)).await;
    let r = w
        .post(
            &hw.subject,
            DOCS,
            &json!({"document_type": "str", "upload_slot_id": slot}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3161");
    assert_eq!(w.licenses(hw.profile).await, rows);

    // Tenaga kesehatan yang sudah terverifikasi: slot pun ditolak 3161.
    sqlx::query(
        "UPDATE app.health_worker SET verification_status = 'approved', approved_at = now() WHERE id = $1",
    )
    .bind(hw.profile)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .post(
            &hw.subject,
            SLOTS,
            &json!({"content_type": "image/png", "size_bytes": 100}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3161");
}
