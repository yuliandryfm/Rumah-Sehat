//! US-205 AC1 (T1: berkas dokumen ADR-018, otorisasi ADR-012, hapus lunak ADR-003 dan kontrak TD-92): pendaftaran
//! rekanan oleh Verifikator lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role
//! runtime `rs_api`) dan SeaweedFS efemeral (Docker). Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data
//! sintetis; nama rekanan dan nomor dokumen dummy.
//!
//! Pemeriksa PDF di sini pengganti ber-penanda (pola `corporate_documents_http.rs`): `/JavaScript` = konten aktif.
//!
//! Negatif yang dicakup: field wajib kosong, zona waktu di luar WIB/WITA/WIT, outlet bukan klinik, tanpa dokumen, field
//! tidak dikenal `422`; berkas berjenis palsu dan PDF berkonten aktif `415`; ukuran slot berlebih `413`; slot milik akun
//! lain dan slot yang sudah dipakai `404`; semuanya tanpa rekanan, dokumen, atau event tersimpan. Sub-peran selain
//! Verifikator (termasuk Super Admin) `403`, realm korporat `401`; hapus rekanan yang tidak lagi Menunggu verifikasi
//! `3005`; rekanan terhapus tidak tampil dan dokumennya tidak dapat diunduh; hapus lunak menunggu kunci baris `FOR SHARE`
//! pengisian layanan (TD-92).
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

use audit_support::assert_events_complete;
use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use files::{SeaweedFs, png, random_hex};
use foundation::{SystemClock, Uuid, new_id};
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

const LIST: &str = "/backoffice/v1/partner-onboarding";
const SLOTS: &str = "/backoffice/v1/partner-license-document-upload-slots";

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

fn uuid(v: &Value) -> Uuid {
    v.as_str().unwrap().parse().unwrap()
}

fn legal() -> String {
    format!("PT Rekanan Sintetis {}", random_hex(4).to_uppercase())
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(sub)], body).await
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(sub)]).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan (ID akun, subjek token).
    async fn admin(&self, roles: &[&str]) -> (Uuid, String) {
        let id = new_id();
        let sub = format!("uji-onb-{}", id.simple());
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
            id,
            sub,
            format!("{sub}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query!(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
                new_id(),
                id,
                *r,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        (id, sub)
    }

    /// Rekanan Aktif sintetis (dibuat langsung di database tanpa baris kemampuan, seperti data sebelum US-205).
    async fn active_partner(&self) -> Uuid {
        self.partner_in("active").await
    }

    /// Rekanan lab sintetis berstatus `status` (dibuat langsung di database, tanpa baris kemampuan).
    async fn partner_in(&self, status: &str) -> Uuid {
        let id = new_id();
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'lab', 'Jl. Uji Aktif No. 1', 'Jawa Barat', 'Bandung', 'Asia/Jakarta', 'own_system', \
                     $3, 'active', now())",
            id,
            legal(),
            status,
        )
        .execute(&self.app)
        .await
        .unwrap();
        id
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

    async fn partners_named(&self, legal: &str) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.partner WHERE legal_name = $1"#,
            legal
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Event audit outbox untuk objek `id` (urut waktu).
    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Jumlah event audit yang menyebut rekanan `legal` sebagai teks (harus selalu nol).
    async fn events_mentioning(&self, text: &str) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.audit_outbox WHERE payload::text LIKE '%' || $1 || '%'"#,
            text,
        )
        .fetch_one(&self.relay)
        .await
        .unwrap()
    }
}

fn registration(legal: &str, slots: &[&str]) -> Value {
    json!({
        "legal_name": legal,
        "display_name": format!("{legal} Cabang Uji"),
        "partner_type": "clinic",
        "also_outlet": true,
        "address_line": "Jl. Contoh Sehat No. 7",
        "province_name": "Sulawesi Selatan",
        "city_name": "Makassar",
        "postal_code": "90111",
        "time_zone": "Asia/Makassar",
        "system_source": "rme_minimal",
        "license_documents": slots.iter().map(|s| json!({
            "document_type_code": "business_license",
            "document_number": "IZIN-SINTETIS-0001",
            "issued_on": "2026-01-02",
            "expires_on": "2031-01-02",
            "upload_slot_id": s,
        })).collect::<Vec<_>>(),
    })
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-205 AC1 (data rekanan, klinik sekaligus outlet, zona waktu, dokumen izin, sumber sistem, Menunggu
// verifikasi), DD A5.1-A5.3, ADR-018 butir 3 (URL unduh setelah E-05)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verifier_registers_clinic_outlet_with_license_documents_and_audit() {
    let w = world().await;
    let (verifier_id, verifier) = w.admin(&["verifier"]).await;
    let name = legal();
    let a = w.upload(&verifier, "image/png", &png(16, 16)).await;
    let b = w
        .upload(&verifier, "application/pdf", &pdf("izin-usaha-sintetis"))
        .await;

    let r = w
        .post(&verifier, LIST, &registration(&name, &[&a, &b]))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["lifecycle_status"], "pending_verification");
    let partner = uuid(&r.json()["data"]["partner_id"]);

    let row = sqlx::query!(
        "SELECT lifecycle_status, integration_status, system_source, time_zone, created_by, deleted_at \
           FROM app.partner WHERE id = $1",
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.lifecycle_status, "pending_verification");
    assert_eq!(row.integration_status, "not_started");
    assert_eq!(row.system_source, "rme_minimal");
    assert_eq!(row.time_zone, "Asia/Makassar");
    assert_eq!(row.created_by, Some(verifier_id));
    assert!(row.deleted_at.is_none());

    // Detail: dua kemampuan, dua dokumen Menunggu, rekening belum ada, syarat tampil belum terpenuhi.
    let r = w.get(&verifier, &format!("{LIST}/{partner}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["capabilities"], json!(["clinic", "outlet"]));
    assert_eq!(d["display_name"], format!("{name} Cabang Uji"));
    assert_eq!(d["postal_code"], "90111");
    assert_eq!(d["license_documents"].as_array().unwrap().len(), 2);
    for doc in d["license_documents"].as_array().unwrap() {
        assert_eq!(doc["review_status"], "pending");
        assert_eq!(doc["document_type_code"], "business_license");
        assert_eq!(doc["issued_on"], "2026-01-02");
        assert_eq!(doc["expires_on"], "2031-01-02");
    }
    assert_eq!(d["settlement"]["active_account_last4"], Value::Null);
    assert_eq!(d["settlement"]["has_pending_account"], false);
    assert_eq!(d["conditions"]["documents_approved"], false);
    assert_eq!(d["conditions"]["integration_active"], false);
    assert_eq!(
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
            .map(|(_, v)| v.as_str()),
        Some("no-store")
    );

    // Daftar: rekanan baru ada, dengan status dan jumlah dokumen.
    let r = w.get(&verifier, LIST).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mine = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["partner_id"] == partner.to_string())
        .cloned()
        .unwrap();
    assert_eq!(mine["lifecycle_status"], "pending_verification");
    assert_eq!(mine["integration_status"], "not_started");
    assert_eq!(mine["also_outlet"], true);
    assert_eq!(mine["license_document_count"], 2);
    assert_eq!(mine["conditions"]["documents_approved"], false);

    // URL unduh dokumen PDF: E-05 tanpa subjek, tenant = rekanan, sebelum URL terbit.
    let doc_id = d["license_documents"][1]["license_document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .post(
            &verifier,
            &format!("/backoffice/v1/partner-license-documents/{doc_id}/document-download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["mime_type"], "application/pdf");
    let file_id: Uuid = sqlx::query_scalar!(
        "SELECT file_id FROM app.partner_license_document WHERE id = $1",
        doc_id.parse::<Uuid>().unwrap()
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let opened = w.events_of(file_id).await;
    assert_eq!(actions(&opened), ["stored_file_opened"]);
    assert_eq!(opened[0]["event_code"], "e_05");
    assert_eq!(opened[0]["object_type"], "partner_license_document_file");
    assert_eq!(opened[0]["tenant_id"], partner.to_string());
    assert_events_complete(&opened, &["e_05"]);

    // Audit E-10: rekanan dan dua dokumen; nama, alamat, dan nomor dokumen tidak masuk sebagai teks.
    let ev = w.events_of(partner).await;
    assert_eq!(actions(&ev), ["partner_registered"]);
    assert_eq!(ev[0]["tenant_id"], partner.to_string());
    assert_eq!(
        ev[0]["after_values"]["lifecycle_status"],
        "pending_verification"
    );
    assert_eq!(ev[0]["after_values"]["serves_outlet"], true);
    assert_eq!(ev[0]["after_values"]["serves_lab"], false);
    assert_events_complete(&ev, &["e_10"]);
    let docs: Vec<Uuid> = sqlx::query_scalar!(
        "SELECT id FROM app.partner_license_document WHERE partner_id = $1 ORDER BY created_at, id",
        partner
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(docs.len(), 2);
    for doc in docs {
        let e = w.events_of(doc).await;
        assert_eq!(actions(&e), ["partner_license_document_added"]);
        assert_events_complete(&e, &["e_10"]);
    }
    assert_eq!(w.events_mentioning(&name).await, 0);
    assert_eq!(w.events_mentioning("IZIN-SINTETIS-0001").await, 0);
    assert_eq!(w.events_mentioning("Jl. Contoh Sehat").await, 0);

    // Slot yang sudah dipakai tidak dapat dipakai lagi (404), tanpa rekanan baru.
    let again = legal();
    let r = w.post(&verifier, LIST, &registration(&again, &[&a])).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.partners_named(&again).await, 0);

    common::assert_sukses("GET", "/backoffice/v1/partner-onboarding");
    common::assert_sukses("POST", "/backoffice/v1/partner-onboarding");
    common::assert_sukses("GET", "/backoffice/v1/partner-onboarding/{partner_id}");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-license-document-upload-slots",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-license-documents/{license_document_id}/document-download-url",
    );
}

// trace: US-205 AC1 negatif (TC-US-205-2), ADR-018 butir 2 dan 6 (jenis dari isi, PDF berkonten aktif), NFR-SEC-08
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_input_and_unsafe_files_are_rejected_without_effect() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (_, other) = w.admin(&["verifier"]).await;
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;

    // Isian tidak valid per field.
    let mut body = registration(&name, &[&slot]);
    body["legal_name"] = json!("  ");
    body["time_zone"] = json!("Asia/Singapore");
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert!(
        r.body.contains("legal_name") && r.body.contains("time_zone"),
        "{}",
        r.body
    );
    let mut body = registration(&name, &[&slot]);
    body["partner_type"] = json!("lab");
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("also_outlet"), "{}", r.body);
    let r = w.post(&verifier, LIST, &registration(&name, &[])).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("license_documents"), "{}", r.body);
    let mut body = registration(&name, &[&slot]);
    body["integration_status"] = json!("active");
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let mut body = registration(&name, &[&slot]);
    body["license_documents"][0]["document_type_code"] = json!("nib");
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.partners_named(&name).await, 0);

    // Slot milik Verifikator lain: sama dengan tidak ada (404).
    let r = w.post(&other, LIST, &registration(&name, &[&slot])).await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Berkas berjenis palsu dan PDF berkonten aktif: 415; dokumen baik di permintaan yang sama ikut dibuang.
    let html = b"<html><script>alert(1)</script></html>".to_vec();
    let fake = w.upload(&verifier, "image/png", &html).await;
    let r = w
        .post(&verifier, LIST, &registration(&name, &[&slot, &fake]))
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let mut js = pdf("berbahaya");
    js.extend_from_slice(b"\n2 0 obj << /S /JavaScript /JS (app.alert(1)) >> endobj\n");
    let active = w.upload(&verifier, "application/pdf", &js).await;
    let r = w
        .post(&verifier, LIST, &registration(&name, &[&active]))
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(w.partners_named(&name).await, 0);
    assert_eq!(w.events_mentioning(&name).await, 0);

    // Ukuran yang dinyatakan melebihi batas PDF 10 MiB: 413 saat meminta slot.
    let r = w
        .post(
            &verifier,
            SLOTS,
            &json!({"content_type": "application/pdf", "size_bytes": 10_485_761}),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
}

// trace: US-205 AC1 (TC-US-205-6: peran selain Verifikator 403), ADR-012 butir 1 (default deny, realm lain 401)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_roles_and_realms_are_refused() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let partner = w.active_partner().await;
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;
    let detail = format!("{LIST}/{partner}");
    let delete = format!("{LIST}/{partner}/delete");
    let download = format!(
        "/backoffice/v1/partner-license-documents/{}/document-download-url",
        new_id()
    );
    for roles in [
        &["super_admin"][..],
        &["finance"][..],
        &["customer_service"][..],
        &["content"][..],
    ] {
        let (_, sub) = w.admin(roles).await;
        assert_eq!(w.get(&sub, LIST).await.status, 403, "{roles:?}");
        assert_eq!(w.get(&sub, &detail).await.status, 403, "{roles:?}");
        let r = w.post(&sub, LIST, &registration(&name, &[&slot])).await;
        assert_eq!(r.status, 403, "{roles:?}");
        let r = w
            .post(&sub, &delete, &json!({"delete_reason": "uji peran"}))
            .await;
        assert_eq!(r.status, 403, "{roles:?}");
        let r = w
            .post(
                &sub,
                SLOTS,
                &json!({"content_type": "image/png", "size_bytes": 100}),
            )
            .await;
        assert_eq!(r.status, 403, "{roles:?}");
        assert_eq!(w.post(&sub, &download, &json!({})).await.status, 403);
    }
    assert_eq!(w.partners_named(&name).await, 0);

    // Realm korporat (HR) tidak mencapai pendaftaran rekanan.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    for path in [LIST, detail.as_str()] {
        let r = common::request(w.addr, "GET", path, &[&hr]).await;
        assert_eq!(r.status, 401, "{path}");
    }

    // ID tidak dikenal atau bukan UUID: 404.
    assert_eq!(
        w.get(&verifier, &format!("{LIST}/{}", new_id()))
            .await
            .status,
        404
    );
    assert_eq!(
        w.get(&verifier, &format!("{LIST}/bukan-uuid")).await.status,
        404
    );
    assert_eq!(w.post(&verifier, &download, &json!({})).await.status, 404);
}

// trace: US-205 AC1 (hapus lunak pendaftaran, ADR-003), TC-US-205-7 (rekanan terhapus tidak tampil), TD-92 (kunci baris)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pending_registration_is_soft_deleted_and_hidden_with_audit() {
    let w = world().await;
    let (verifier_id, verifier) = w.admin(&["verifier"]).await;
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;
    let mut body = registration(&name, &[&slot]);
    body["partner_type"] = json!("pharmacy");
    body["also_outlet"] = json!(false);
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let partner = uuid(&r.json()["data"]["partner_id"]);
    let r = w.get(&verifier, &format!("{LIST}/{partner}")).await;
    assert_eq!(r.json()["data"]["capabilities"], json!(["outlet"]));
    let doc = r.json()["data"]["license_documents"][0]["license_document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let delete = format!("{LIST}/{partner}/delete");

    // Alasan wajib.
    let r = w
        .post(&verifier, &delete, &json!({"delete_reason": "  "}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // TD-92: transaksi lain memegang FOR SHARE (pola pengisian layanan); hapus lunak menunggu sampai dilepas.
    let mut tx = w.app.begin().await.unwrap();
    sqlx::query!(
        "SELECT id FROM app.partner WHERE id = $1 AND deleted_at IS NULL FOR SHARE",
        partner
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    // Future dipoll di task test sendiri (bukan tokio::spawn): catatan amplop common bersifat thread-local.
    let reason = json!({"delete_reason": "Salah daftar, data rangkap"});
    let pending = w.post(&verifier, &delete, &reason);
    tokio::pin!(pending);
    assert!(
        tokio::time::timeout(Duration::from_millis(700), &mut pending)
            .await
            .is_err(),
        "hapus lunak tidak menunggu kunci baris"
    );
    tx.commit().await.unwrap();
    let r = pending.await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["removed"], true);

    let row = sqlx::query!(
        "SELECT deleted_at, deleted_by, delete_reason FROM app.partner WHERE id = $1",
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(row.deleted_at.is_some());
    assert_eq!(row.deleted_by, Some(verifier_id));
    assert_eq!(
        row.delete_reason.as_deref(),
        Some("Salah daftar, data rangkap")
    );

    // Tidak tampil, detail dan dokumen 404, hapus kedua 404.
    assert_eq!(
        w.get(&verifier, &format!("{LIST}/{partner}")).await.status,
        404
    );
    let r = w.get(&verifier, LIST).await;
    assert!(!r.body.contains(&partner.to_string()));
    let r = w
        .post(
            &verifier,
            &format!("/backoffice/v1/partner-license-documents/{doc}/document-download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .post(&verifier, &delete, &json!({"delete_reason": "lagi"}))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // E-16 tanpa teks alasan.
    let ev = w.events_of(partner).await;
    assert_eq!(actions(&ev), ["partner_registered", "partner_deleted"]);
    assert_eq!(ev[1]["event_code"], "e_16");
    assert_events_complete(&ev[1..], &["e_16"]);
    assert_eq!(w.events_mentioning("Salah daftar").await, 0);

    // Rekanan yang sudah Aktif tidak dihapus lewat jalur ini (3005, nonaktifkan lewat US-207), tanpa efek.
    let active = w.active_partner().await;
    let r = w
        .post(
            &verifier,
            &format!("{LIST}/{active}/delete"),
            &json!({"delete_reason": "uji status"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    let deleted: Option<time::OffsetDateTime> =
        sqlx::query_scalar!("SELECT deleted_at FROM app.partner WHERE id = $1", active)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert!(deleted.is_none());
    assert!(w.events_of(active).await.is_empty());

    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-onboarding/{partner_id}/delete",
    );
}

impl World {
    async fn detail(&self, sub: &str, partner: Uuid) -> Value {
        let r = self.get(sub, &format!("{LIST}/{partner}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"].clone()
    }
}

fn review_path(doc: &str) -> String {
    format!("/backoffice/v1/partner-license-documents/{doc}/review")
}

fn field_codes(r: &Resp) -> Vec<(String, String)> {
    r.json()["metadata"]["errors"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    (
                        e["field"].as_str().unwrap_or_default().to_string(),
                        e["code"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pair(f: &str, c: &str) -> (String, String) {
    (f.to_string(), c.to_string())
}

// trace: US-205 AC2 (dokumen izin diperiksa dan disetujui, rekanan Aktif), TC-US-205-6 (peran lain 403), E-10
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verifier_reviews_documents_then_verifies_partner_with_audit() {
    let w = world().await;
    let (verifier_id, verifier) = w.admin(&["verifier"]).await;
    let a = w.upload(&verifier, "image/png", &png(12, 12)).await;
    let b = w
        .upload(&verifier, "application/pdf", &pdf("izin-tinjau"))
        .await;
    let r = w
        .post(&verifier, LIST, &registration(&legal(), &[&a, &b]))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let partner = uuid(&r.json()["data"]["partner_id"]);
    let verification = format!("{LIST}/{partner}/verification");
    let d = w.detail(&verifier, partner).await;
    let v = d["data_version"].clone();
    let docs: Vec<String> = d["license_documents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["license_document_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(d["license_documents"][0]["reviewed_at"], Value::Null);
    assert_eq!(d["status_reason"], Value::Null);

    // Dokumen masih Menunggu: verifikasi ditolak 422 tanpa perubahan.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [pair("license_documents", "not_all_approved")]
    );

    // Penolakan tanpa alasan, persetujuan beralasan, dan field tidak dikenal: 422.
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"data_version": v, "decision": "reject"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("rejection_reason", "required")]);
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"data_version": v, "decision": "approve", "rejection_reason": "tidak perlu"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"data_version": v, "decision": "approve", "lain": 1}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Setujui kedua dokumen; dokumen yang sudah diperiksa tidak dapat diperiksa ulang (3005).
    for doc in &docs {
        let r = w
            .post(
                &verifier,
                &review_path(doc),
                &json!({"data_version": v, "decision": "approve"}),
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.json()["data"]["review_status"], "approved");
        assert_eq!(r.json()["data"]["license_document_id"], doc.as_str());
    }
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    let row = sqlx::query!(
        "SELECT review_status, reviewed_by, reviewed_at, rejection_reason \
           FROM app.partner_license_document WHERE id = $1",
        docs[0].parse::<Uuid>().unwrap()
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.review_status, "approved");
    assert_eq!(row.reviewed_by, Some(verifier_id));
    assert!(row.reviewed_at.is_some());
    assert!(row.rejection_reason.is_none());
    let d = w.detail(&verifier, partner).await;
    assert_eq!(d["conditions"]["documents_approved"], true);
    assert!(d["license_documents"][0]["reviewed_at"].is_string());

    // Verifikasi: alasan hanya untuk penolakan; persetujuan menjadikan Aktif, kedua kali 3005.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve", "reason": "x"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["lifecycle_status"], "active");
    assert_eq!(r.json()["data"]["partner_id"], partner.to_string());
    let row = sqlx::query!(
        "SELECT lifecycle_status, status_reason, updated_by, integration_status \
           FROM app.partner WHERE id = $1",
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.lifecycle_status, "active");
    assert!(row.status_reason.is_none());
    assert_eq!(row.updated_by, Some(verifier_id));
    // Integrasi tidak ikut berubah (US-1405); syarat tampil integrasi tetap belum terpenuhi.
    assert_eq!(row.integration_status, "not_started");
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    let d = w.detail(&verifier, partner).await;
    assert_eq!(d["lifecycle_status"], "active");
    assert_eq!(d["conditions"]["integration_active"], false);

    // Rekanan Aktif tidak dihapus lewat pendaftaran (3005).
    let r = w
        .post(
            &verifier,
            &format!("{LIST}/{partner}/delete"),
            &json!({"delete_reason": "uji"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // Audit E-10: status sebelum dan sesudah untuk rekanan dan setiap dokumen.
    let ev = w.events_of(partner).await;
    assert_eq!(actions(&ev), ["partner_registered", "partner_verified"]);
    assert_eq!(ev[1]["event_code"], "e_10");
    assert_eq!(
        ev[1]["before_values"]["lifecycle_status"],
        "pending_verification"
    );
    assert_eq!(ev[1]["after_values"]["lifecycle_status"], "active");
    assert_events_complete(&ev[1..], &["e_10"]);
    for doc in &docs {
        let e = w.events_of(doc.parse().unwrap()).await;
        assert_eq!(
            actions(&e),
            [
                "partner_license_document_added",
                "partner_license_document_reviewed"
            ]
        );
        assert_eq!(e[1]["before_values"]["review_status"], "pending");
        assert_eq!(e[1]["after_values"]["review_status"], "approved");
        assert_eq!(e[1]["tenant_id"], partner.to_string());
        assert_events_complete(&e[1..], &["e_10"]);
    }

    // Sub-peran selain Verifikator 403 tanpa efek; dokumen atau rekanan tidak dikenal 404.
    for roles in [&["super_admin"][..], &["finance"][..]] {
        let (_, sub) = w.admin(roles).await;
        let r = w
            .post(
                &sub,
                &review_path(&docs[1]),
                &json!({"data_version": v, "decision": "approve"}),
            )
            .await;
        assert_eq!(r.status, 403, "{roles:?}");
        let r = w
            .post(
                &sub,
                &verification,
                &json!({"data_version": v, "decision": "reject", "reason": "uji"}),
            )
            .await;
        assert_eq!(r.status, 403, "{roles:?}");
    }
    let r = w
        .post(
            &verifier,
            &review_path(&new_id().to_string()),
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &format!("{LIST}/{}/verification", new_id()),
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.events_of(partner).await.len(), 2);

    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-license-documents/{license_document_id}/review",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partner-onboarding/{partner_id}/verification",
    );
}

// trace: US-205 AC2 negatif (dokumen kedaluwarsa tidak disetujui, penolakan dokumen dan pendaftaran beralasan, rekanan
// Ditolak tidak dapat diputuskan ulang), TD-656 (pendaftaran Ditolak dapat dihapus lunak)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_or_rejected_documents_block_verification_and_partner_is_rejected() {
    let w = world().await;
    let (verifier_id, verifier) = w.admin(&["verifier"]).await;
    let slot = w.upload(&verifier, "image/png", &png(10, 10)).await;
    let mut body = registration(&legal(), &[&slot]);
    body["license_documents"][0]["issued_on"] = json!("2019-01-02");
    body["license_documents"][0]["expires_on"] = json!("2020-01-02");
    let r = w.post(&verifier, LIST, &body).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let partner = uuid(&r.json()["data"]["partner_id"]);
    let verification = format!("{LIST}/{partner}/verification");
    let d = w.detail(&verifier, partner).await;
    let v = d["data_version"].clone();
    let doc = d["license_documents"][0]["license_document_id"]
        .as_str()
        .unwrap()
        .to_string();

    // Kedaluwarsa: tidak dapat disetujui, tanpa perubahan dan tanpa event.
    let r = w
        .post(
            &verifier,
            &review_path(&doc),
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("expires_on", "expired")]);
    assert_eq!(w.events_of(doc.parse().unwrap()).await.len(), 1);

    // Tolak dokumen dengan alasan; alasan tampil di detail, tidak masuk audit.
    let r = w
        .post(
            &verifier,
            &review_path(&doc),
            &json!({"data_version": v, "decision": "reject", "rejection_reason": " Izin sintetis kedaluwarsa "}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["review_status"], "rejected");
    let d = w.detail(&verifier, partner).await;
    assert_eq!(
        d["license_documents"][0]["rejection_reason"],
        "Izin sintetis kedaluwarsa"
    );
    assert_eq!(d["conditions"]["documents_approved"], false);

    // Ada dokumen ditolak: verifikasi tidak dapat disetujui.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Tolak pendaftaran: alasan wajib, status Ditolak dengan alasan.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "reject"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("reason", "required")]);
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "reject", "reason": "Izin usaha sintetis tidak berlaku"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["lifecycle_status"], "rejected");
    let d = w.detail(&verifier, partner).await;
    assert_eq!(d["lifecycle_status"], "rejected");
    assert_eq!(d["status_reason"], "Izin usaha sintetis tidak berlaku");

    // Rekanan Ditolak: keputusan ulang 3005.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    let ev = w.events_of(partner).await;
    assert_eq!(
        actions(&ev),
        ["partner_registered", "partner_verification_rejected"]
    );
    assert_eq!(ev[1]["after_values"]["lifecycle_status"], "rejected");
    assert_events_complete(&ev[1..], &["e_10"]);
    assert_eq!(w.events_mentioning("Izin sintetis kedaluwarsa").await, 0);
    assert_eq!(w.events_mentioning("tidak berlaku").await, 0);

    // TD-656: pendaftaran Ditolak dapat dihapus lunak dengan alasan; dokumennya lalu 404.
    let r = w
        .post(
            &verifier,
            &format!("{LIST}/{partner}/delete"),
            &json!({"delete_reason": "Pendaftaran ditolak, dibersihkan"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let deleted_by: Option<Uuid> =
        sqlx::query_scalar!("SELECT deleted_by FROM app.partner WHERE id = $1", partner)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(deleted_by, Some(verifier_id));
    let r = w
        .post(
            &verifier,
            &review_path(&doc),
            &json!({"data_version": v, "decision": "reject", "rejection_reason": "x"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
}

// trace: US-205 AC2 negatif: dokumen milik rekanan yang sudah Ditolak tidak dapat diperiksa (3005), tanpa perubahan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn documents_of_decided_partner_cannot_be_reviewed() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let slot = w.upload(&verifier, "image/png", &png(9, 9)).await;
    let r = w
        .post(&verifier, LIST, &registration(&legal(), &[&slot]))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let partner = uuid(&r.json()["data"]["partner_id"]);
    let d = w.detail(&verifier, partner).await;
    let v = d["data_version"].clone();
    let doc = d["license_documents"][0]["license_document_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .post(
            &verifier,
            &format!("{LIST}/{partner}/verification"),
            &json!({"data_version": v, "decision": "reject", "reason": "Data rangkap sintetis"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &review_path(&doc),
            &json!({"data_version": v, "decision": "approve"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    let status: String = sqlx::query_scalar!(
        "SELECT review_status FROM app.partner_license_document WHERE id = $1",
        doc.parse::<Uuid>().unwrap()
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(status, "pending");
}

// ---------------------------------------------------------------- ubah data pendaftaran (TD-656)

impl World {
    async fn put(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "PUT", path, &[&self.bearer(sub)], body).await
    }

    /// Kemampuan aktif dan yang terhapus lunak (beserta penghapus dan alasan) satu rekanan.
    async fn capability_rows(
        &self,
        partner: Uuid,
    ) -> Vec<(String, bool, Option<Uuid>, Option<String>)> {
        sqlx::query!(
            "SELECT capability, deleted_at IS NOT NULL AS \"deleted!\", deleted_by, delete_reason \
               FROM app.partner_capability WHERE partner_id = $1 ORDER BY capability, created_at",
            partner
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.capability, r.deleted, r.deleted_by, r.delete_reason))
        .collect()
    }
}

/// Isian ubah data dari detail rekanan (`data`) dengan versi yang dikirim balik.
fn edit_body(d: &Value) -> Value {
    json!({
        "legal_name": d["legal_name"],
        "display_name": d["display_name"],
        "partner_type": d["partner_type"],
        "also_outlet": d["capabilities"].as_array().unwrap().iter().any(|c| c == "outlet"),
        "address_line": d["address_line"],
        "province_name": d["province_name"],
        "city_name": d["city_name"],
        "postal_code": d["postal_code"],
        "time_zone": d["time_zone"],
        "system_source": d["system_source"],
        "data_version": d["data_version"],
    })
}

// trace: TD-656 (US-205 AC1): Verifikator mengubah data pendaftaran Menunggu verifikasi; jenis berubah mengganti
// kemampuan (hapus lunak, ADR-003); E-10 `partner_updated` hanya field yang berubah tanpa teks bebas; versi basi `3504`
// tanpa efek; isian yang sama tanpa event; validasi sama dengan pendaftaran
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verifier_edits_pending_registration_with_version_check_and_audit() {
    let w = world().await;
    let (verifier_id, verifier) = w.admin(&["verifier"]).await;
    let (_, other_verifier) = w.admin(&["verifier"]).await;
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;
    let r = w
        .post(&verifier, LIST, &registration(&name, &[&slot]))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let partner = uuid(&r.json()["data"]["partner_id"]);
    let path = format!("{LIST}/{partner}");
    let d1 = w.get(&verifier, &path).await.json()["data"].clone();
    let v1 = d1["data_version"].as_str().unwrap().to_string();
    assert_eq!(v1.len(), 64);
    assert_eq!(
        d1["editable_fields"],
        json!([
            "legal_name",
            "display_name",
            "partner_type",
            "address_line",
            "province_name",
            "city_name",
            "postal_code",
            "time_zone",
            "system_source"
        ])
    );

    // Klinik + outlet di Makassar menjadi lab di Jakarta, nama tampil baru, tanpa kode pos.
    let new_display = format!("{name} Laboratorium Baru");
    let mut body = edit_body(&d1);
    body["display_name"] = json!(format!("  {new_display} "));
    body["partner_type"] = json!("lab");
    body["also_outlet"] = json!(false);
    body["postal_code"] = Value::Null;
    body["time_zone"] = json!("Asia/Jakarta");
    let r = w.put(&other_verifier, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d2 = r.json()["data"].clone();
    assert_eq!(d2["display_name"], new_display);
    assert_eq!(d2["partner_type"], "lab");
    assert_eq!(d2["capabilities"], json!(["lab"]));
    assert_eq!(d2["postal_code"], Value::Null);
    assert_eq!(d2["time_zone"], "Asia/Jakarta");
    assert_eq!(d2["legal_name"], name);
    assert_eq!(d2["lifecycle_status"], "pending_verification");
    assert_eq!(d2["license_documents"].as_array().unwrap().len(), 1);
    let v2 = d2["data_version"].as_str().unwrap().to_string();
    assert_ne!(v1, v2);
    let row = sqlx::query!(
        "SELECT updated_by, created_by FROM app.partner WHERE id = $1",
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.created_by, Some(verifier_id));
    assert_ne!(
        row.updated_by,
        Some(verifier_id),
        "pengubah = Verifikator kedua"
    );
    let caps = w.capability_rows(partner).await;
    assert_eq!(caps.len(), 3, "{caps:?}");
    for (cap, deleted, by, reason) in &caps {
        match cap.as_str() {
            "lab" => assert!(!deleted && by.is_none()),
            _ => {
                assert!(*deleted, "{cap} harus terhapus lunak");
                assert_eq!(row.updated_by, *by);
                assert_eq!(reason.as_deref(), Some("Jenis rekanan diubah"));
            }
        }
    }

    // E-10: hanya field yang berubah; teks bebas hanya nama field; kode dan kemampuan dengan nilai lama dan baru.
    let ev = w.events_of(partner).await;
    assert_eq!(actions(&ev), ["partner_registered", "partner_updated"]);
    let up = &ev[1];
    assert_eq!(up["event_code"], "e_10");
    assert_eq!(up["tenant_id"], partner.to_string());
    let mut changed: Vec<String> = up["changed_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap().to_string())
        .collect();
    changed.sort();
    assert_eq!(
        changed,
        [
            "display_name",
            "partner_type",
            "postal_code",
            "serves_clinic",
            "serves_lab",
            "serves_outlet",
            "time_zone"
        ]
    );
    assert_eq!(up["before_values"]["partner_type"], "clinic");
    assert_eq!(up["after_values"]["partner_type"], "lab");
    assert_eq!(up["before_values"]["serves_clinic"], true);
    assert_eq!(up["after_values"]["serves_lab"], true);
    assert_events_complete(&ev, &["e_10"]);
    assert_eq!(w.events_mentioning(&new_display).await, 0);
    assert_eq!(w.events_mentioning("90111").await, 0);

    // Versi basi (detail sebelum perubahan): 409 3504 tanpa efek dan tanpa event.
    let mut stale = edit_body(&d1);
    stale["city_name"] = json!("Kota Basi");
    let r = w.put(&verifier, &path, &stale).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3504");
    let now = w.get(&verifier, &path).await.json()["data"].clone();
    assert_eq!(now["city_name"], d1["city_name"]);
    assert_eq!(now["data_version"], v2);
    assert_eq!(w.events_of(partner).await.len(), 2);

    // Isian sama dengan data tersimpan: 200, tanpa tulis dan tanpa event; versi tetap.
    let r = w.put(&verifier, &path, &edit_body(&now)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["data_version"], v2);
    assert_eq!(w.events_of(partner).await.len(), 2);

    // Kembali menjadi klinik + outlet: kemampuan dibuat ulang (indeks unik parsial hanya baris hidup).
    let mut back = edit_body(&now);
    back["partner_type"] = json!("clinic");
    back["also_outlet"] = json!(true);
    let r = w.put(&verifier, &path, &back).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["capabilities"],
        json!(["clinic", "outlet"])
    );
    let live: Vec<String> = w
        .capability_rows(partner)
        .await
        .into_iter()
        .filter(|c| !c.1)
        .map(|c| c.0)
        .collect();
    assert_eq!(live, ["clinic", "outlet"]);
    let ev = w.events_of(partner).await;
    assert_eq!(
        actions(&ev),
        ["partner_registered", "partner_updated", "partner_updated"]
    );
    let v3 = r.json()["data"]["data_version"]
        .as_str()
        .unwrap()
        .to_string();

    // Validasi sama dengan pendaftaran, ditambah token versi; field tidak dikenal 422; semuanya tanpa efek.
    let mut bad = back.clone();
    bad["data_version"] = json!(v3);
    bad["legal_name"] = json!("  ");
    bad["time_zone"] = json!("Asia/Singapore");
    bad["partner_type"] = json!("lab");
    let r = w.put(&verifier, &path, &bad).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let codes = field_codes(&r);
    for p in [
        pair("legal_name", "required"),
        pair("time_zone", "invalid_value"),
        pair("also_outlet", "invalid_value"),
    ] {
        assert!(codes.contains(&p), "{p:?}: {codes:?}");
    }
    let mut bad = back.clone();
    bad["data_version"] = json!("bukan-token");
    let r = w.put(&verifier, &path, &bad).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("data_version", "invalid_format")]);
    let mut bad = back.clone();
    bad["data_version"] = json!(v3);
    bad["license_documents"] = json!([]);
    let r = w.put(&verifier, &path, &bad).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let mut no_version = back.clone();
    no_version.as_object_mut().unwrap().remove("data_version");
    assert_eq!(w.put(&verifier, &path, &no_version).await.status, 422);
    assert_eq!(w.events_of(partner).await.len(), 3);

    common::assert_sukses("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
    common::assert_gagal("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
}

// trace: TD-656 / KEPUTUSAN-1823 negatif: rekanan Nonaktif dan Ditolak `3005` (tanpa field yang dapat diubah);
// sub-peran selain Verifikator (termasuk Super Admin) `403`; realm korporat `401`; rekanan tidak ada, bukan UUID, atau
// terhapus `404`; semuanya tanpa perubahan dan tanpa event
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn editing_decided_deleted_or_foreign_role_partners_is_refused() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;

    // Nonaktif (US-207).
    let inactive = w.partner_in("inactive").await;
    let inactive_path = format!("{LIST}/{inactive}");
    let d = w.get(&verifier, &inactive_path).await.json()["data"].clone();
    assert_eq!(d["editable_fields"], json!([]));
    let mut body = edit_body(&d);
    body["display_name"] = json!("Nama Baru Nonaktif");
    let r = w.put(&verifier, &inactive_path, &body).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");
    assert!(w.events_of(inactive).await.is_empty());

    // Ditolak lewat keputusan verifikasi.
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;
    let r = w
        .post(&verifier, LIST, &registration(&name, &[&slot]))
        .await;
    let rejected = uuid(&r.json()["data"]["partner_id"]);
    let rejected_path = format!("{LIST}/{rejected}");
    let v = w.detail(&verifier, rejected).await["data_version"].clone();
    let r = w
        .post(
            &verifier,
            &format!("{rejected_path}/verification"),
            &json!({"decision": "reject", "reason": "Izin tidak sesuai", "data_version": v}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = w.get(&verifier, &rejected_path).await.json()["data"].clone();
    assert_eq!(d["lifecycle_status"], "rejected");
    assert_eq!(d["editable_fields"], json!([]));
    let mut body = edit_body(&d);
    body["city_name"] = json!("Kota Lain");
    let r = w.put(&verifier, &rejected_path, &body).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");
    assert!(!actions(&w.events_of(rejected).await).contains(&"partner_updated".to_string()));

    // Menunggu verifikasi, tetapi pemanggil bukan Verifikator atau dari realm lain.
    let name = legal();
    let slot = w.upload(&verifier, "image/png", &png(8, 8)).await;
    let r = w
        .post(&verifier, LIST, &registration(&name, &[&slot]))
        .await;
    let pending = uuid(&r.json()["data"]["partner_id"]);
    let pending_path = format!("{LIST}/{pending}");
    let d = w.get(&verifier, &pending_path).await.json()["data"].clone();
    let mut body = edit_body(&d);
    body["display_name"] = json!("Nama Diubah Peran Lain");
    for roles in [
        &["super_admin"][..],
        &["finance"][..],
        &["customer_service"][..],
        &["content"][..],
        &["auditor"][..],
    ] {
        let (_, sub) = w.admin(roles).await;
        assert_eq!(
            w.put(&sub, &pending_path, &body).await.status,
            403,
            "{roles:?}"
        );
    }
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    let r = common::request_json(w.addr, "PUT", &pending_path, &[&hr], &body).await;
    assert_eq!(r.status, 401);
    let r = common::request_json(w.addr, "PUT", &pending_path, &[], &body).await;
    assert_eq!(r.status, 401);
    assert_eq!(
        w.get(&verifier, &pending_path).await.json()["data"]["display_name"],
        d["display_name"]
    );
    assert_eq!(actions(&w.events_of(pending).await), ["partner_registered"]);

    // Tidak ada, bukan UUID, atau sudah dihapus lunak: 404.
    let r = w
        .put(&verifier, &format!("{LIST}/{}", new_id()), &body)
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(
        w.put(&verifier, &format!("{LIST}/bukan-uuid"), &body)
            .await
            .status,
        404
    );
    let r = w
        .post(
            &verifier,
            &format!("{pending_path}/delete"),
            &json!({"delete_reason": "Terdaftar ganda"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.put(&verifier, &pending_path, &body).await.status, 404);
}

// ---------------------------------------------------------------- data rekanan Aktif dan dokumen izin (TD-761)

impl World {
    /// Status pemeriksaan, pemeriksa, ada-tidaknya waktu pemeriksaan, alasan, dan pengubah terakhir satu dokumen izin.
    async fn document_review(
        &self,
        doc: &str,
    ) -> (String, Option<Uuid>, bool, Option<String>, Option<Uuid>) {
        let r = sqlx::query!(
            "SELECT review_status, reviewed_by, reviewed_at IS NOT NULL AS \"reviewed!\", rejection_reason, updated_by \
               FROM app.partner_license_document WHERE id = $1",
            doc.parse::<Uuid>().unwrap()
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (
            r.review_status,
            r.reviewed_by,
            r.reviewed,
            r.rejection_reason,
            r.updated_by,
        )
    }

    /// Mendaftarkan rekanan dengan `n` dokumen izin lewat API; mengembalikan (ID rekanan, ID dokumen urut tambah).
    async fn registered(&self, sub: &str, legal: &str, n: u32) -> (Uuid, Vec<String>) {
        let mut slots = Vec::new();
        for i in 0..n {
            slots.push(self.upload(sub, "image/png", &png(6 + i, 6 + i)).await);
        }
        let refs: Vec<&str> = slots.iter().map(String::as_str).collect();
        let r = self.post(sub, LIST, &registration(legal, &refs)).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let partner = uuid(&r.json()["data"]["partner_id"]);
        let docs = self.detail(sub, partner).await["license_documents"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["license_document_id"].as_str().unwrap().to_string())
            .collect();
        (partner, docs)
    }

    /// Keputusan pemeriksaan dokumen dengan versi data rekanan terbaru dari detail.
    async fn review(&self, sub: &str, partner: Uuid, doc: &str, mut body: Value) -> Resp {
        body["data_version"] = self.detail(sub, partner).await["data_version"].clone();
        self.post(sub, &review_path(doc), &body).await
    }

    /// Zona, mulai, selesai, dan waktu ubah satu slot rekanan.
    async fn slot_row(
        &self,
        id: Uuid,
    ) -> (
        String,
        time::OffsetDateTime,
        time::OffsetDateTime,
        time::OffsetDateTime,
    ) {
        let s = sqlx::query!(
            "SELECT time_zone, start_at, end_at, updated_at FROM app.partner_slot WHERE id = $1",
            id
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (s.time_zone, s.start_at, s.end_at, s.updated_at)
    }

    async fn display_name(&self, partner: Uuid) -> String {
        sqlx::query_scalar!(
            "SELECT display_name FROM app.partner WHERE id = $1",
            partner
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

fn changed_fields(event: &Value) -> Vec<String> {
    let mut changed: Vec<String> = event["changed_fields"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap().to_string())
        .collect();
    changed.sort();
    changed
}

// trace: TD-761 / KEPUTUSAN-1823: Verifikator mengubah nama tampil, alamat, dan zona waktu rekanan Aktif; sumber sistem
// terkunci (`422` `not_allowed`), nama badan, jenis, dan sekaligus outlet tanpa konfirmasi kembali ke verifikasi
// (KEPUTUSAN-1832) `422` `confirm_reverification` `required`, keduanya tanpa efek; E-10
// `partner_updated` hanya field yang berubah tanpa teks bebas; kemampuan dan dokumen tidak berubah; slot rekanan yang
// sudah tersimpan tidak ditulis ulang saat zona waktu berubah; versi basi `3504`; Super Admin `403`; rekanan lama
// tanpa baris kemampuan tetap dapat diubah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn verifier_edits_active_partner_display_address_and_time_zone_only() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (editor_id, editor) = w.admin(&["verifier"]).await;
    let name = legal();
    let (partner, docs) = w.registered(&verifier, &name, 1).await;
    let path = format!("{LIST}/{partner}");
    let r = w
        .review(&verifier, partner, &docs[0], json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let v = w.detail(&verifier, partner).await["data_version"].clone();
    let r = w
        .post(
            &verifier,
            &format!("{path}/verification"),
            &json!({"decision": "approve", "data_version": v}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Slot dari sistem rekanan yang sudah tersimpan dengan zona WITA (instan + salinan zona, AB-40).
    let slot_id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, \
                                       synced_at) \
         VALUES ($1, $2, 'LAYANAN-UJI', 'SLOT-UJI-1', '2027-01-11 01:00:00+00', '2027-01-11 02:00:00+00', \
                 'Asia/Makassar', now())",
        slot_id,
        partner,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let slot_before = w.slot_row(slot_id).await;

    let d = w.detail(&editor, partner).await;
    assert_eq!(d["lifecycle_status"], "active");
    assert_eq!(
        d["editable_fields"],
        json!([
            "legal_name",
            "display_name",
            "partner_type",
            "address_line",
            "province_name",
            "city_name",
            "postal_code",
            "time_zone"
        ])
    );
    assert_eq!(
        d["reverification_fields"],
        json!(["legal_name", "partner_type"])
    );
    assert_eq!(d["reverification_requested_at"], Value::Null);
    let caps_before = w.capability_rows(partner).await;
    let events_before = w.events_of(partner).await.len();
    let display_before = w.display_name(partner).await;

    // Nama badan, jenis, atau sekaligus outlet berubah tanpa konfirmasi kembali ke verifikasi: 422, tanpa efek (nama
    // tampil yang ikut diubah pun tidak tersimpan).
    let mut unconfirmed = edit_body(&d);
    unconfirmed["legal_name"] = json!("PT Nama Badan Lain Sintetis");
    unconfirmed["display_name"] = json!("Nama Tampil Ikut Berubah");
    let r = w.put(&editor, &path, &unconfirmed).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [pair("confirm_reverification", "required")]
    );
    unconfirmed["confirm_reverification"] = json!(false);
    let r = w.put(&editor, &path, &unconfirmed).await;
    assert_eq!(
        field_codes(&r),
        [pair("confirm_reverification", "required")]
    );
    let mut unconfirmed = edit_body(&d);
    unconfirmed["partner_type"] = json!("lab");
    unconfirmed["also_outlet"] = json!(false);
    let r = w.put(&editor, &path, &unconfirmed).await;
    assert_eq!(
        field_codes(&r),
        [pair("confirm_reverification", "required")]
    );
    let mut unconfirmed = edit_body(&d);
    unconfirmed["also_outlet"] = json!(false);
    let r = w.put(&editor, &path, &unconfirmed).await;
    assert_eq!(
        field_codes(&r),
        [pair("confirm_reverification", "required")]
    );
    // Sumber sistem tetap terkunci, juga dengan konfirmasi.
    let mut locked = edit_body(&d);
    locked["system_source"] = json!("own_system");
    locked["legal_name"] = json!("PT Nama Badan Lain Sintetis");
    locked["confirm_reverification"] = json!(true);
    let r = w.put(&editor, &path, &locked).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("system_source", "not_allowed")]);
    assert_eq!(
        w.detail(&editor, partner).await["lifecycle_status"],
        "active"
    );
    assert_eq!(w.display_name(partner).await, display_before);
    assert_eq!(w.events_of(partner).await.len(), events_before);

    // Validasi tetap sama dengan pendaftaran.
    let mut blank = edit_body(&d);
    blank["display_name"] = json!(" ");
    let r = w.put(&editor, &path, &blank).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("display_name", "required")]);

    // Super Admin bukan Verifikator: 403 tanpa efek.
    let (_, admin) = w.admin(&["super_admin"]).await;
    let mut body = edit_body(&d);
    body["display_name"] = json!("Nama Oleh Super Admin");
    assert_eq!(w.put(&admin, &path, &body).await.status, 403);

    // Nama tampil, alamat, dan zona waktu berubah.
    let new_display = format!("{name} Cabang Pindahan");
    let new_address = "Jl. Pindahan Sintetis No. 9";
    let mut body = edit_body(&d);
    body["display_name"] = json!(new_display);
    body["address_line"] = json!(new_address);
    body["province_name"] = json!("DKI Jakarta");
    body["city_name"] = json!("Jakarta Pusat");
    body["postal_code"] = Value::Null;
    body["time_zone"] = json!("Asia/Jakarta");
    let r = w.put(&editor, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d2 = r.json()["data"].clone();
    assert_eq!(d2["display_name"], new_display.as_str());
    assert_eq!(d2["address_line"], new_address);
    assert_eq!(d2["city_name"], "Jakarta Pusat");
    assert_eq!(d2["postal_code"], Value::Null);
    assert_eq!(d2["time_zone"], "Asia/Jakarta");
    assert_eq!(d2["legal_name"], name.as_str());
    assert_eq!(d2["partner_type"], "clinic");
    assert_eq!(d2["system_source"], "rme_minimal");
    assert_eq!(d2["lifecycle_status"], "active");
    assert_eq!(d2["capabilities"], json!(["clinic", "outlet"]));
    assert_eq!(d2["license_documents"][0]["review_status"], "approved");
    assert_ne!(d2["data_version"], d["data_version"]);
    let updated_by: Option<Uuid> =
        sqlx::query_scalar!("SELECT updated_by FROM app.partner WHERE id = $1", partner)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(updated_by, Some(editor_id));
    assert_eq!(w.capability_rows(partner).await, caps_before);
    assert_eq!(
        w.slot_row(slot_id).await,
        slot_before,
        "slot tersimpan tidak ditulis ulang"
    );

    // E-10: hanya field yang berubah, teks bebas hanya nama field; dokumen tidak tersentuh.
    let ev = w.events_of(partner).await;
    assert_eq!(
        actions(&ev),
        ["partner_registered", "partner_verified", "partner_updated"]
    );
    assert_eq!(
        changed_fields(&ev[2]),
        [
            "address_line",
            "city_name",
            "display_name",
            "postal_code",
            "province_name",
            "time_zone"
        ]
    );
    assert_eq!(ev[2]["tenant_id"], partner.to_string());
    assert_events_complete(&ev[2..], &["e_10"]);
    assert_eq!(w.events_mentioning(&new_display).await, 0);
    assert_eq!(w.events_mentioning(new_address).await, 0);
    assert_eq!(
        actions(&w.events_of(docs[0].parse().unwrap()).await),
        [
            "partner_license_document_added",
            "partner_license_document_reviewed"
        ]
    );

    // Versi basi (detail sebelum perubahan): 3504 tanpa efek; isian sama: 200 tanpa event.
    let mut stale = edit_body(&d);
    stale["city_name"] = json!("Kota Basi");
    let r = w.put(&verifier, &path, &stale).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3504"), "{}", r.body);
    let r = w.put(&verifier, &path, &edit_body(&d2)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["data_version"], d2["data_version"]);
    assert_eq!(w.events_of(partner).await.len(), 3);

    // Rekanan Aktif lama tanpa baris kemampuan: isian yang sama untuk field terkunci tidak tertolak.
    let legacy = w.active_partner().await;
    let legacy_path = format!("{LIST}/{legacy}");
    let d = w.detail(&verifier, legacy).await;
    assert_eq!(d["capabilities"], json!([]));
    let mut body = edit_body(&d);
    body["display_name"] = json!("Lab Lama Sintetis Nama Baru");
    let r = w.put(&verifier, &legacy_path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let ev = w.events_of(legacy).await;
    assert_eq!(actions(&ev), ["partner_updated"]);
    assert_eq!(changed_fields(&ev[0]), ["display_name"]);
    assert!(w.capability_rows(legacy).await.is_empty());

    common::assert_sukses("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
    common::assert_gagal("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
}

// trace: TD-761 / KEPUTUSAN-1824: selama Menunggu verifikasi, nama badan usaha atau jenis rekanan berubah = dokumen
// izin Disetujui kembali ke Menunggu pemeriksaan (pemeriksa dan waktu dikosongkan) dengan E-10
// `partner_license_document_review_revoked`; dokumen Ditolak tetap; nama tampil dan sekaligus outlet tidak membatalkan
// persetujuan; ubah data yang gagal tidak membatalkan apa pun. TD-760: pemeriksaan dokumen dan keputusan verifikasi
// dengan versi basi `3504` tanpa efek; versi tidak sah atau tidak ada `422`
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn identity_change_returns_approved_documents_to_review_and_stale_decisions_are_refused() {
    let w = world().await;
    let (reviewer_id, verifier) = w.admin(&["verifier"]).await;
    let (editor_id, editor) = w.admin(&["verifier"]).await;
    let name = legal();
    let (partner, docs) = w.registered(&verifier, &name, 2).await;
    let path = format!("{LIST}/{partner}");
    let verification = format!("{path}/verification");
    let r = w
        .review(&verifier, partner, &docs[0], json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .review(
            &verifier,
            partner,
            &docs[1],
            json!({"decision": "reject", "rejection_reason": "Berkas buram sintetis"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Nama tampil dan sekaligus outlet berubah: persetujuan tetap.
    let d = w.detail(&editor, partner).await;
    let mut body = edit_body(&d);
    body["display_name"] = json!(format!("{name} Tampil Baru"));
    body["also_outlet"] = json!(false);
    let r = w.put(&editor, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.document_review(&docs[0]).await.0, "approved");

    // TD-760: keputusan dengan versi detail sebelum perubahan: 3504 tanpa efek.
    let r = w
        .post(
            &verifier,
            &verification,
            &json!({"decision": "reject", "reason": "Uji versi basi", "data_version": d["data_version"]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3504"), "{}", r.body);
    assert_eq!(
        w.detail(&verifier, partner).await["lifecycle_status"],
        "pending_verification"
    );

    // Nama badan usaha berubah: dokumen Disetujui kembali Menunggu pemeriksaan, dokumen Ditolak tetap.
    let d = w.detail(&editor, partner).await;
    let new_legal = format!("{name} Perubahan");
    let mut body = edit_body(&d);
    body["legal_name"] = json!(new_legal);
    let r = w.put(&editor, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d2 = r.json()["data"].clone();
    assert_eq!(d2["license_documents"][0]["review_status"], "pending");
    assert_eq!(d2["license_documents"][0]["reviewed_at"], Value::Null);
    assert_eq!(d2["license_documents"][1]["review_status"], "rejected");
    assert_eq!(d2["conditions"]["documents_approved"], false);
    assert_eq!(
        w.document_review(&docs[0]).await,
        ("pending".to_string(), None, false, None, Some(editor_id))
    );
    assert_eq!(
        w.document_review(&docs[1]).await,
        (
            "rejected".to_string(),
            Some(reviewer_id),
            true,
            Some("Berkas buram sintetis".to_string()),
            Some(reviewer_id)
        )
    );
    let ev = w.events_of(partner).await;
    assert_eq!(
        actions(&ev),
        ["partner_registered", "partner_updated", "partner_updated"]
    );
    assert_eq!(changed_fields(&ev[2]), ["legal_name"]);
    let doc_ev = w.events_of(docs[0].parse().unwrap()).await;
    assert_eq!(
        actions(&doc_ev),
        [
            "partner_license_document_added",
            "partner_license_document_reviewed",
            "partner_license_document_review_revoked"
        ]
    );
    assert_eq!(doc_ev[2]["event_code"], "e_10");
    assert_eq!(doc_ev[2]["before_values"]["review_status"], "approved");
    assert_eq!(doc_ev[2]["after_values"]["review_status"], "pending");
    assert_eq!(doc_ev[2]["tenant_id"], partner.to_string());
    assert_events_complete(&doc_ev[2..], &["e_10"]);
    assert_eq!(w.events_of(docs[1].parse().unwrap()).await.len(), 2);
    assert_eq!(w.events_mentioning(&new_legal).await, 0);

    // TD-760: dokumen yang kembali Menunggu tidak dapat disetujui dengan versi sebelum nama berubah (3504, tetap
    // Menunggu); versi tidak sah atau tidak ada 422.
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"decision": "approve", "data_version": d["data_version"]}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3504"), "{}", r.body);
    assert_eq!(w.document_review(&docs[0]).await.0, "pending");
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"decision": "approve", "data_version": "basi"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("data_version", "invalid_format")]);
    let r = w
        .post(
            &verifier,
            &review_path(&docs[0]),
            &json!({"decision": "approve"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .post(&verifier, &verification, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(w.document_review(&docs[0]).await.0, "pending");

    // Disetujui ulang dengan data terbaru, lalu jenis rekanan berubah: kembali Menunggu lagi.
    let r = w
        .review(&verifier, partner, &docs[0], json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = w.detail(&editor, partner).await;
    let mut body = edit_body(&d);
    body["partner_type"] = json!("lab");
    body["also_outlet"] = json!(false);
    let r = w.put(&editor, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.document_review(&docs[0]).await.0, "pending");
    assert_eq!(
        actions(&w.events_of(docs[0].parse().unwrap()).await)[3..],
        [
            "partner_license_document_reviewed",
            "partner_license_document_review_revoked"
        ]
    );

    // Ubah nama badan dengan versi basi: 3504, persetujuan tidak dibatalkan.
    let r = w
        .review(&verifier, partner, &docs[0], json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mut stale = edit_body(&d);
    stale["legal_name"] = json!(format!("{name} Basi"));
    let r = w.put(&editor, &path, &stale).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3504"), "{}", r.body);
    assert_eq!(w.document_review(&docs[0]).await.0, "approved");
    assert_eq!(w.events_of(docs[0].parse().unwrap()).await.len(), 6);

    common::assert_gagal(
        "POST",
        "/backoffice/v1/partner-license-documents/{license_document_id}/review",
    );
    common::assert_gagal(
        "POST",
        "/backoffice/v1/partner-onboarding/{partner_id}/verification",
    );
}

// ---------------------------------------------------------------- kembali ke verifikasi (TD-764, KEPUTUSAN-1832)

impl World {
    /// Rekanan klinik + outlet Aktif dengan `n` dokumen izin Disetujui lewat API; mengembalikan (ID, dokumen).
    async fn active_registered(&self, sub: &str, legal: &str, n: u32) -> (Uuid, Vec<String>) {
        let (partner, docs) = self.registered(sub, legal, n).await;
        for doc in &docs {
            let r = self
                .review(sub, partner, doc, json!({"decision": "approve"}))
                .await;
            assert_eq!(r.status, 200, "{}", r.body);
        }
        let r = self
            .verify(sub, partner, json!({"decision": "approve"}))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        (partner, docs)
    }

    /// Keputusan verifikasi dengan versi data rekanan terbaru dari detail.
    async fn verify(&self, sub: &str, partner: Uuid, mut body: Value) -> Resp {
        body["data_version"] = self.detail(sub, partner).await["data_version"].clone();
        self.post(sub, &format!("{LIST}/{partner}/verification"), &body)
            .await
    }

    /// Status siklus hidup, status integrasi, ada-tidaknya penanda kembali ke verifikasi, dan terhapus-tidaknya rekanan.
    async fn partner_state(&self, partner: Uuid) -> (String, String, bool, bool) {
        let r = sqlx::query!(
            r#"SELECT lifecycle_status, integration_status,
                      reverification_requested_at IS NOT NULL AS "reverified!",
                      deleted_at IS NOT NULL AS "deleted!"
                 FROM app.partner WHERE id = $1"#,
            partner
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (
            r.lifecycle_status,
            r.integration_status,
            r.reverified,
            r.deleted,
        )
    }
}

// trace: TD-764 / KEPUTUSAN-1832: nama badan usaha rekanan Aktif diubah dengan konfirmasi = rekanan kembali ke
// Menunggu verifikasi dan setiap dokumen Disetujui kembali Menunggu pemeriksaan dalam satu transaksi; E-10
// `partner_updated`, `partner_returned_to_verification` (status lama-baru), `partner_license_document_review_revoked`
// per dokumen, tanpa teks bebas; status integrasi dan slot tersimpan tidak berubah; rekanan lalu aktif lagi lewat alur
// verifikasi biasa. Negatif: tanpa konfirmasi `422` tanpa efek; Super Admin `403`; versi basi `3504`; sumber sistem
// tetap terkunci selama verifikasi ulang; rekanan yang pernah Aktif tidak dapat dihapus (`3005`), juga setelah Ditolak
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_partner_identity_change_returns_partner_to_verification() {
    let w = world().await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (editor_id, editor) = w.admin(&["verifier"]).await;
    let name = legal();
    let (partner, docs) = w.active_registered(&verifier, &name, 2).await;
    let path = format!("{LIST}/{partner}");
    let slot_id = new_id();
    sqlx::query!(
        "INSERT INTO app.partner_slot (id, partner_id, service_external_id, external_id, start_at, end_at, time_zone, \
                                       synced_at) \
         VALUES ($1, $2, 'LAYANAN-UJI', 'SLOT-UJI-RV', '2027-01-12 01:00:00+00', '2027-01-12 02:00:00+00', \
                 'Asia/Makassar', now())",
        slot_id,
        partner,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let slot_before = w.slot_row(slot_id).await;
    let (_, integration_before, _, _) = w.partner_state(partner).await;
    let d = w.detail(&editor, partner).await;
    let events_before = w.events_of(partner).await.len();

    // Super Admin bukan Verifikator: 403 tanpa efek.
    let new_legal = format!("{name} Berganti Nama");
    let mut body = edit_body(&d);
    body["legal_name"] = json!(new_legal);
    body["confirm_reverification"] = json!(true);
    let (_, admin) = w.admin(&["super_admin"]).await;
    assert_eq!(w.put(&admin, &path, &body).await.status, 403);
    assert_eq!(w.partner_state(partner).await.0, "active");

    // Dengan konfirmasi: kembali ke Menunggu verifikasi, dokumen Disetujui kembali Menunggu pemeriksaan.
    body["display_name"] = json!(format!("{name} Tampil Baru"));
    let r = w.put(&editor, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d2 = r.json()["data"].clone();
    assert_eq!(d2["lifecycle_status"], "pending_verification");
    assert_eq!(d2["legal_name"], new_legal.as_str());
    assert_ne!(d2["reverification_requested_at"], Value::Null);
    assert_eq!(d2["reverification_fields"], json!([]));
    assert_eq!(
        d2["editable_fields"],
        json!([
            "legal_name",
            "display_name",
            "partner_type",
            "address_line",
            "province_name",
            "city_name",
            "postal_code",
            "time_zone"
        ]),
        "sumber sistem tetap terkunci selama verifikasi ulang"
    );
    assert_eq!(d2["capabilities"], json!(["clinic", "outlet"]));
    for (i, doc) in docs.iter().enumerate() {
        assert_eq!(d2["license_documents"][i]["review_status"], "pending");
        assert_eq!(
            w.document_review(doc).await,
            ("pending".to_string(), None, false, None, Some(editor_id))
        );
    }
    assert_eq!(d2["conditions"]["documents_approved"], false);
    assert_eq!(
        w.partner_state(partner).await,
        (
            "pending_verification".to_string(),
            integration_before.clone(),
            true,
            false
        ),
        "status integrasi tidak berubah"
    );
    assert_eq!(
        w.slot_row(slot_id).await,
        slot_before,
        "slot tersimpan tidak ditulis ulang"
    );

    // Audit E-10: data, status siklus hidup, dan setiap dokumen.
    let ev = w.events_of(partner).await;
    assert_eq!(ev.len(), events_before + 2);
    assert_eq!(
        actions(&ev[events_before..]),
        ["partner_updated", "partner_returned_to_verification"]
    );
    let updated = &ev[events_before];
    assert_eq!(changed_fields(updated), ["display_name", "legal_name"]);
    let returned = &ev[events_before + 1];
    assert_eq!(returned["event_code"], "e_10");
    assert_eq!(returned["before_values"]["lifecycle_status"], "active");
    assert_eq!(
        returned["after_values"]["lifecycle_status"],
        "pending_verification"
    );
    assert_eq!(returned["tenant_id"], partner.to_string());
    assert_events_complete(&ev[events_before..], &["e_10"]);
    for doc in &docs {
        let e = w.events_of(doc.parse().unwrap()).await;
        assert_eq!(
            actions(&e)[2..],
            ["partner_license_document_review_revoked"]
        );
        assert_eq!(e[2]["before_values"]["review_status"], "approved");
        assert_eq!(e[2]["after_values"]["review_status"], "pending");
        assert_events_complete(&e[2..], &["e_10"]);
    }
    assert_eq!(w.events_mentioning(&new_legal).await, 0);

    // Versi basi (sebelum perubahan): 3504 tanpa efek.
    let mut stale = edit_body(&d);
    stale["city_name"] = json!("Kota Basi");
    let r = w.put(&editor, &path, &stale).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3504"), "{}", r.body);

    // Selama verifikasi ulang: sumber sistem terkunci, data lain (termasuk jenis) tetap dapat diperbaiki tanpa
    // konfirmasi; hapus pendaftaran ditolak.
    let mut source = edit_body(&d2);
    source["system_source"] = json!("own_system");
    let r = w.put(&editor, &path, &source).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [pair("system_source", "not_allowed")]);
    let mut lab = edit_body(&d2);
    lab["partner_type"] = json!("lab");
    lab["also_outlet"] = json!(false);
    let r = w.put(&editor, &path, &lab).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d3 = r.json()["data"].clone();
    assert_eq!(d3["capabilities"], json!(["lab"]));
    assert_eq!(d3["lifecycle_status"], "pending_verification");
    let r = w
        .post(
            &verifier,
            &format!("{path}/delete"),
            &json!({"delete_reason": "Uji hapus rekanan lama"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert!(!w.partner_state(partner).await.3);

    // Aktif lagi lewat alur verifikasi biasa: keputusan ditolak sebelum dokumen diperiksa ulang, lalu disetujui.
    let r = w
        .verify(&verifier, partner, json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [pair("license_documents", "not_all_approved")]
    );
    for doc in &docs {
        let r = w
            .review(&verifier, partner, doc, json!({"decision": "approve"}))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    let r = w
        .verify(&verifier, partner, json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d4 = w.detail(&editor, partner).await;
    assert_eq!(d4["lifecycle_status"], "active");
    assert_eq!(
        d4["reverification_fields"],
        json!(["legal_name", "partner_type"])
    );
    assert_ne!(d4["reverification_requested_at"], Value::Null);

    // Dikembalikan lagi lalu Ditolak: tetap tidak dapat dihapus lewat hapus pendaftaran.
    let mut back = edit_body(&d4);
    back["legal_name"] = json!(format!("{name} Ketiga"));
    back["confirm_reverification"] = json!(true);
    let r = w.put(&editor, &path, &back).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .verify(
            &verifier,
            partner,
            json!({"decision": "reject", "reason": "Izin tidak cocok sintetis"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &format!("{path}/delete"),
            &json!({"delete_reason": "Uji hapus rekanan ditolak"}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(
        w.partner_state(partner).await,
        ("rejected".to_string(), integration_before, true, false)
    );
    // KEPUTUSAN-1838 (owner C): Ditolak saat verifikasi ulang tetap diterima Partner Integration API untuk pesanan
    // yang sudah ada; rekanan yang Ditolak tanpa pernah Aktif tetap tertutup.
    assert!(
        rs_backend::modules::catalog::api::partner_accepts_integration(&w.app, partner)
            .await
            .unwrap()
    );
    sqlx::query("UPDATE app.partner SET reverification_requested_at = NULL WHERE id = $1")
        .bind(partner)
        .execute(&w.app)
        .await
        .unwrap();
    assert!(
        !rs_backend::modules::catalog::api::partner_accepts_integration(&w.app, partner)
            .await
            .unwrap()
    );

    common::assert_sukses("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
    common::assert_gagal("PUT", "/backoffice/v1/partner-onboarding/{partner_id}");
    common::assert_gagal(
        "POST",
        "/backoffice/v1/partner-onboarding/{partner_id}/delete",
    );
}

// trace: TD-764 / KEPUTUSAN-1832, KEPUTUSAN-1824: pilihan "sekaligus outlet" rekanan Aktif dilepas dengan konfirmasi =
// kembali ke Menunggu verifikasi (jenis rekanan) dengan kemampuan outlet dihapus lunak, tetapi persetujuan dokumen
// tetap (hanya nama badan atau kode jenis yang membatalkannya), sehingga Verifikator dapat langsung memverifikasi ulang;
// konfirmasi tanpa perubahan nama/jenis diabaikan (rekanan tetap Aktif)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn active_partner_outlet_change_returns_to_verification_without_revoking_documents() {
    let w = world().await;
    let (editor_id, verifier) = w.admin(&["verifier"]).await;
    let name = legal();
    let (partner, docs) = w.active_registered(&verifier, &name, 1).await;
    let path = format!("{LIST}/{partner}");

    // Konfirmasi tanpa perubahan nama badan atau jenis: rekanan tetap Aktif, tanpa event status.
    let d = w.detail(&verifier, partner).await;
    let mut body = edit_body(&d);
    body["city_name"] = json!("Gowa");
    body["confirm_reverification"] = json!(true);
    let r = w.put(&verifier, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["lifecycle_status"], "active");
    assert_eq!(
        actions(&w.events_of(partner).await),
        ["partner_registered", "partner_verified", "partner_updated"]
    );

    let d = w.detail(&verifier, partner).await;
    let mut body = edit_body(&d);
    body["also_outlet"] = json!(false);
    body["confirm_reverification"] = json!(true);
    let r = w.put(&verifier, &path, &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d2 = r.json()["data"].clone();
    assert_eq!(d2["lifecycle_status"], "pending_verification");
    assert_eq!(d2["capabilities"], json!(["clinic"]));
    assert_eq!(d2["license_documents"][0]["review_status"], "approved");
    let caps = w.capability_rows(partner).await;
    assert!(
        caps.contains(&(
            "outlet".to_string(),
            true,
            Some(editor_id),
            Some("Jenis rekanan diubah".to_string())
        )),
        "{caps:?}"
    );
    let ev = w.events_of(partner).await;
    assert_eq!(
        actions(&ev)[3..],
        ["partner_updated", "partner_returned_to_verification"]
    );
    assert_eq!(changed_fields(&ev[3]), ["serves_outlet"]);
    assert_eq!(ev[3]["before_values"]["serves_outlet"], true);
    assert_eq!(ev[3]["after_values"]["serves_outlet"], false);
    assert_events_complete(&ev[3..], &["e_10"]);
    assert_eq!(
        actions(&w.events_of(docs[0].parse().unwrap()).await),
        [
            "partner_license_document_added",
            "partner_license_document_reviewed"
        ]
    );

    let r = w
        .verify(&verifier, partner, json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.partner_state(partner).await.0, "active");
}
