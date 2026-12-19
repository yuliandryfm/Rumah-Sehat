//! CR-054 paket 2 Bagian B (T1; adendum ADR-028 2026-12-09; jawaban pemilik Q3 KEPUTUSAN-1599, Q4 KEPUTUSAN-1600,
//! Q5 KEPUTUSAN-1601): pengajuan perubahan nama badan usaha, NIB, dan NPWP oleh Super Admin HR, keputusan Verifikator,
//! dan penetapan Super Admin HR oleh Verifikator, lewat proses `api` lengkap (router produksi, resolver akun dan pembaca
//! keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan,
//! untuk test berkas, SeaweedFS efemeral. Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data sintetis saja.
//!
//! Yang diuji: HR biasa `403` `2003`; pengajuan kedua selama menunggu `409` `3135`; isian sama dengan data tersimpan
//! `422` `no_change`; data lama tetap berlaku sampai disetujui; invoice yang sudah terbit tidak berubah; keputusan kedua
//! `409` `3005`; pemisahan tugas `409` `3117` (email Verifikator = email HR pengaju/yang ditetapkan); NIB baru milik
//! perusahaan Aktif lain `409` `3116`; penolakan tidak mengubah data; email ke semua HR aktif; penetapan Super Admin
//! (riwayat peran `verifier_assigned`, baris penetapan, HR sudah Super Admin/akun nonaktif `422`, anggota perusahaan
//! lain `404`); payload audit bersih (tanpa NIB/NPWP penuh, email, nama berkas).
//!
//! Isolasi lintas perusahaan untuk kedua endpoint HR juga dijalankan harness `corporate_isolation.rs`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod corporate_documents_support;
mod files;

use audit_support::{assert_corporate_events_clean, assert_corporate_legal_change_events_clean};
use common::Resp;
use corporate_documents_support::{
    Company, Hr, StubInspector, World, code, digits, insert_client, insert_hr, world, world_with,
};
use files::{SeaweedFs, jpeg};
use foundation::{SystemClock, Uuid, new_id};
use rs_backend::modules::platform::api::{FileStorage, UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

const SLOTS: &str = "/v1/corporate/company-profile/legal-change-upload-slots";
const SUBMIT: &str = "/v1/corporate/company-profile/legal-change-requests";
const PROFILE: &str = "/v1/corporate/company-profile";
const QUEUE: &str = "/backoffice/v1/corporate-legal-change-requests";
const CLIENTS: &str = "/backoffice/v1/corporate-clients";
const EVIDENCE_SLOTS: &str = "/backoffice/v1/corporate-super-admin-evidence-upload-slots";

struct Fixture {
    _sw: SeaweedFs,
    _storage: Arc<FileStorage>,
    w: World,
}

async fn fixture() -> Fixture {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await
        .with_pdf_inspector(Arc::new(StubInspector));
    sw.create_other_buckets(&storage).await;
    let storage = Arc::new(storage);
    let w = world(Arc::clone(&storage), Arc::new(SystemClock)).await;
    Fixture {
        _sw: sw,
        _storage: storage,
        w,
    }
}

async fn plain_world() -> World {
    world_with(Arc::new(common::unused_file_storage())).await
}

async fn set_role(pool: &PgPool, hr: &Hr, role: &str) {
    sqlx::query!(
        "UPDATE app.corporate_member SET member_role = $2 WHERE id = $1",
        hr.member_id,
        role,
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Perusahaan Aktif dengan satu Super Admin HR dan satu HR biasa (keduanya aktif).
async fn active_company(pool: &PgPool) -> (Company, Hr, Hr) {
    let c = insert_client(pool, "active", 30).await;
    let admin = insert_hr(pool, c.id, "active").await;
    set_role(pool, &admin, "super_admin").await;
    let regular = insert_hr(pool, c.id, "active").await;
    (c, admin, regular)
}

/// Akun Verifikator dengan email tertentu; mengembalikan `idp_subject`.
async fn insert_verifier_with_email(pool: &PgPool, email: &str) -> String {
    let id = new_id();
    let subject = format!("verifikator-legal-{}", files::random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Verifikator Sintetis')",
        id,
        subject,
        email,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'verifier') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        id,
    )
    .execute(pool)
    .await
    .unwrap();
    subject
}

async fn verifier(pool: &PgPool) -> String {
    insert_verifier_with_email(pool, &format!("ver-{}@example.com", files::random_hex(6))).await
}

/// Data perusahaan tersimpan: (nama, NIB, NPWP).
async fn stored(pool: &PgPool, id: Uuid) -> (String, String, String) {
    let r = sqlx::query!(
        "SELECT legal_name, nib, npwp FROM app.corporate_client WHERE id = $1",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (r.legal_name, r.nib, r.npwp)
}

/// Pengajuan langsung di database (untuk test keputusan tanpa object storage); satu dokumen NIB.
async fn seed_request(
    pool: &PgPool,
    c: &Company,
    hr: &Hr,
    name: Option<&str>,
    nib: Option<&str>,
    npwp: Option<&str>,
) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_legal_change_request \
           (id, created_by, corporate_member_id, corporate_client_id, new_legal_name, new_nib, new_npwp) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        id,
        hr.account_id,
        hr.member_id,
        c.id,
        name,
        nib,
        npwp,
    )
    .execute(pool)
    .await
    .unwrap();
    let file = new_id();
    sqlx::query!(
        "INSERT INTO app.stored_file \
           (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
        file,
        format!("uji/{}", files::random_hex(12)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_legal_change_document \
           (id, created_by, request_id, corporate_client_id, document_kind, stored_file_id) \
         VALUES ($1, $2, $3, $4, 'nib', $5)",
        new_id(),
        hr.account_id,
        id,
        c.id,
        file,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Jumlah job email korporat untuk peristiwa `event` atas subjek `subject` (satu per HR aktif).
async fn email_jobs(pool: &PgPool, event: &str, subject: Uuid) -> i64 {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.job
           WHERE job_type = 'notification_corporate_email' AND dedupe_key LIKE $1"#,
        format!("notification_corporate_email:{event}:{subject}:%"),
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Slot dan unggah ke object storage seperti klien; `path` = rute slot, `header` = kredensial pemanggil.
async fn upload(w: &World, header: &str, path: &str) -> String {
    let bytes = jpeg(64, 64);
    let r = common::request_json(
        w.addr,
        "POST",
        path,
        &[header],
        &json!({ "content_type": "image/jpeg", "size_bytes": bytes.len() }),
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
    let provider = files::upload(&instruction, &bytes);
    assert!(
        (200..300).contains(&provider),
        "unggah ke penyedia {provider}"
    );
    d["upload_slot_id"].as_str().unwrap().to_string()
}

async fn hr_upload(w: &World, hr: &Hr) -> String {
    upload(w, &w.hr_header(hr), SLOTS).await
}

async fn submit(w: &World, hr: &Hr, body: &Value) -> Resp {
    w.hr_post(hr, SUBMIT, body).await
}

fn ok_reason(e: &Value) -> bool {
    e["outcome"] == "success"
}

// trace: CR-054 P2 Bagian B (Q4 KEPUTUSAN-1600: pengajuan, data lama berlaku, keputusan, invoice lama tetap)
#[tokio::test]
async fn super_admin_request_keeps_old_data_until_verifier_approves() {
    let f = fixture().await;
    let w = &f.w;
    let (c, admin, regular) = active_company(&w.app).await;
    let invoice = invoice_with_snapshot(&w.app, c.id, admin.account_id).await;
    let ver = verifier(&w.app).await;
    let before = stored(&w.app, c.id).await;

    // HR biasa tidak dapat mengajukan maupun meminta slot.
    let r = w
        .hr_post(
            &regular,
            SLOTS,
            &json!({ "content_type": "image/jpeg", "size_bytes": 1000 }),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(code(&r), "2003");
    let r = submit(
        w,
        &regular,
        &json!({ "legal_name": "PT Biasa", "documents": [{ "document_kind": "nib", "upload_slot_id": new_id().to_string() }] }),
    )
    .await;
    assert_eq!(r.status, 403, "{}", r.body);

    // Isian sama dengan data tersimpan: 422 no_change, tanpa baris pengajuan.
    let slot = hr_upload(w, &admin).await;
    let r = submit(
        w,
        &admin,
        &json!({ "legal_name": before.0, "documents": [{ "document_kind": "nib", "upload_slot_id": slot }] }),
    )
    .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(r.json()["metadata"]["errors"][0]["code"], "no_change");

    // Pengajuan sah: nama, NIB, dan NPWP baru dengan dua dokumen.
    let (new_nib, new_npwp) = (digits(13), digits(16));
    let new_name = "PT Nama Baru Sejahtera";
    let (s1, s2) = (hr_upload(w, &admin).await, hr_upload(w, &admin).await);
    let r = submit(
        w,
        &admin,
        &json!({
            "legal_name": new_name,
            "nib": new_nib,
            "npwp": new_npwp,
            "documents": [
                { "document_kind": "nib", "upload_slot_id": s1 },
                { "document_kind": "npwp", "upload_slot_id": s2 }
            ]
        }),
    )
    .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["status"], "pending");
    assert_eq!(d["new_nib"], new_nib.as_str());
    assert_eq!(
        d["new_npwp_masked"],
        format!("************{}", &new_npwp[12..])
    );
    assert!(
        !r.body.contains(&new_npwp),
        "NPWP baru tidak boleh kembali utuh"
    );
    let request_id: Uuid = d["legal_change_request_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();

    // Pengajuan kedua selama menunggu: 409 3135.
    let s3 = hr_upload(w, &admin).await;
    let r = submit(
        w,
        &admin,
        &json!({ "legal_name": "PT Lain Lagi", "documents": [{ "document_kind": "authority_proof", "upload_slot_id": s3 }] }),
    )
    .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3135");

    // Selama menunggu: data lama tetap berlaku dan HR biasa melihat status pengajuan.
    assert_eq!(stored(&w.app, c.id).await, before);
    let r = w.hr_get(&regular, PROFILE).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let p = &r.json()["data"];
    assert_eq!(p["legal_name"], before.0.as_str());
    assert_eq!(p["nib"], before.1.as_str());
    assert_eq!(p["legal_change_request"]["status"], "pending");
    assert_eq!(
        p["legal_change_request"]["documents"],
        json!(["nib", "npwp"])
    );

    // Verifikator: antrean, detail (data lama dan baru), URL dokumen.
    let r = w.verifier_get(&ver, &format!("{QUEUE}?limit=100")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let item = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["legal_change_request_id"] == request_id.to_string())
        .cloned()
        .expect("pengajuan ada di antrean");
    assert_eq!(item["changed_fields"], json!(["legal_name", "nib", "npwp"]));
    assert!(!r.body.contains(&new_npwp) && !r.body.contains(&before.2));
    let r = w.verifier_get(&ver, &format!("{QUEUE}/{request_id}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let dd = &r.json()["data"];
    assert_eq!(dd["current_npwp"], before.2.as_str());
    assert_eq!(dd["new_npwp"], new_npwp.as_str());
    assert_eq!(dd["can_decide"], true);
    assert_eq!(dd["nib_in_use_by_active_company"], false);
    let r = w
        .verifier_post(
            &ver,
            &format!("{QUEUE}/{request_id}/documents/npwp/download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .verifier_post(
            &ver,
            &format!("{QUEUE}/{request_id}/documents/authority_proof/download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Setuju: data berganti, invoice lama tetap memakai data lama, email ke kedua HR aktif.
    let r = w
        .verifier_post(&ver, &format!("{QUEUE}/{request_id}/approve"), &json!({}))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "approved");
    assert_eq!(
        stored(&w.app, c.id).await,
        (new_name.to_string(), new_nib.clone(), new_npwp.clone())
    );
    assert_eq!(
        invoice_snapshot(&w.app, invoice).await,
        (before.0.clone(), before.2.clone())
    );
    assert_eq!(
        email_jobs(&w.app, "corporate_legal_change_approved", request_id).await,
        2
    );

    // Keputusan kedua: 409 3005, data tidak berubah lagi.
    let r = w
        .verifier_post(
            &ver,
            &format!("{QUEUE}/{request_id}/reject"),
            &json!({ "reason_code": "company_data_mismatch" }),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3005");

    let r = w.hr_get(&regular, PROFILE).await;
    let p = &r.json()["data"];
    assert_eq!(p["legal_name"], new_name);
    assert_eq!(p["legal_change_request"]["status"], "approved");

    // Audit: E-10 pengajuan, E-05 detail/dokumen, E-10 keputusan dan perubahan data; tanpa NIB/NPWP penuh dan email.
    let events = w.all_tenant_events(c.id).await;
    let tenant = c.id.hyphenated().to_string();
    audit_support::assert_events_complete(&events, &["e_05", "e_10"]);
    assert_corporate_legal_change_events_clean(
        &events,
        &["e_05", "e_10"],
        &tenant,
        &[
            &before.1,
            &before.2,
            &new_nib,
            &new_npwp,
            &admin.email,
            &regular.email,
        ],
    );
    let actions: Vec<&str> = events
        .iter()
        .filter(|e| ok_reason(e))
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    for a in [
        "corporate_legal_change_requested",
        "corporate_legal_change_detail_opened",
        "corporate_legal_change_approved",
        "corporate_client_legal_data_changed",
    ] {
        assert!(actions.contains(&a), "{a} tidak tercatat: {actions:?}");
    }
    let failed: Vec<&str> = events
        .iter()
        .filter(|e| e["outcome"] == "failure")
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert!(
        failed.contains(&"corporate_legal_change_requested"),
        "{failed:?}"
    );
    assert!(
        failed.contains(&"corporate_legal_change_rejected"),
        "{failed:?}"
    );
    common::assert_sukses(
        "POST",
        "/v1/corporate/company-profile/legal-change-upload-slots",
    );
    common::assert_sukses(
        "POST",
        "/v1/corporate/company-profile/legal-change-requests",
    );
    common::assert_sukses("GET", "/backoffice/v1/corporate-legal-change-requests");
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/documents/{document_kind}/download-url",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/approve",
    );
}

// trace: CR-054 P2 Bagian B (penolakan, pemisahan tugas, NIB dipakai, perusahaan tidak Aktif)
#[tokio::test]
async fn verifier_rules_reject_without_changing_company_data() {
    let w = plain_world().await;
    let (c, admin, regular) = active_company(&w.app).await;
    let before = stored(&w.app, c.id).await;
    let ver = verifier(&w.app).await;

    // Pemisahan tugas: email Verifikator sama dengan email HR pengaju (beda huruf besar) = 3117, detail tak bisa putus.
    let related = insert_verifier_with_email(&w.app, &admin.email.to_uppercase()).await;
    let req = seed_request(&w.app, &c, &admin, Some("PT Tolak Saja"), None, None).await;
    let r = w.verifier_get(&related, &format!("{QUEUE}/{req}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["submitted_by_related_staff"], true);
    assert_eq!(r.json()["data"]["can_decide"], false);
    let r = w
        .verifier_post(&related, &format!("{QUEUE}/{req}/approve"), &json!({}))
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3117");
    assert_eq!(stored(&w.app, c.id).await, before);

    // Alasan di luar daftar 422; ID bukan UUID 404.
    let r = w
        .verifier_post(
            &ver,
            &format!("{QUEUE}/{req}/reject"),
            &json!({ "reason_code": "bukan_alasan" }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .verifier_post(&ver, &format!("{QUEUE}/bukan-uuid/approve"), &json!({}))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Penolakan: data tetap, email ke semua HR aktif, status ditolak di Profil.
    let r = w
        .verifier_post(
            &ver,
            &format!("{QUEUE}/{req}/reject"),
            &json!({ "reason_code": "company_data_mismatch" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "rejected");
    assert_eq!(stored(&w.app, c.id).await, before);
    assert_eq!(
        email_jobs(&w.app, "corporate_legal_change_rejected", req).await,
        2
    );
    let r = w.hr_get(&regular, PROFILE).await;
    let p = &r.json()["data"]["legal_change_request"];
    assert_eq!(p["status"], "rejected");
    assert_eq!(p["rejection_reason"], "company_data_mismatch");

    // NIB baru sudah dipakai perusahaan Aktif lain: 409 3116.
    let other = insert_client(&w.app, "active", 10).await;
    let req2 = seed_request(&w.app, &c, &admin, None, Some(&other.nib), None).await;
    let r = w.verifier_get(&ver, &format!("{QUEUE}/{req2}")).await;
    assert_eq!(r.json()["data"]["nib_in_use_by_active_company"], true);
    let r = w
        .verifier_post(&ver, &format!("{QUEUE}/{req2}/approve"), &json!({}))
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3116");
    assert_eq!(stored(&w.app, c.id).await, before);

    // Perusahaan tidak lagi Aktif: setuju 3005 (data tidak diubah).
    sqlx::query!(
        "UPDATE app.corporate_client SET status = 'inactive' WHERE id = $1",
        c.id
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w
        .verifier_post(&ver, &format!("{QUEUE}/{req2}/approve"), &json!({}))
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3005");
    assert_eq!(stored(&w.app, c.id).await, before);

    let events = w.all_tenant_events(c.id).await;
    audit_support::assert_events_complete(&events, &["e_05", "e_10"]);
    assert_corporate_legal_change_events_clean(
        &events,
        &["e_05", "e_10"],
        &c.id.hyphenated().to_string(),
        &[&before.1, &before.2, &other.nib, &admin.email],
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-legal-change-requests/{legal_change_request_id}/reject",
    );
}

// trace: CR-054 P2 Bagian B (Q3 KEPUTUSAN-1599, Q5 KEPUTUSAN-1601: Verifikator menetapkan Super Admin HR)
#[tokio::test]
async fn verifier_assigns_super_admin_with_evidence_and_history() {
    let f = fixture().await;
    let w = &f.w;
    let (c, admin, regular) = active_company(&w.app).await;
    let inactive = insert_hr(&w.app, c.id, "inactive").await;
    let (other, other_admin, _) = active_company(&w.app).await;
    let ver = verifier(&w.app).await;
    let vh = w.verifier_header(&ver);

    // Cari perusahaan berdasarkan NIB; NIB tidak sah 422.
    let r = w
        .verifier_get(&ver, &format!("{CLIENTS}?nib={}", c.nib))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["items"][0]["corporate_client_id"],
        c.id.to_string()
    );
    let r = w.verifier_get(&ver, &format!("{CLIENTS}?nib=123")).await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Daftar HR: email tersamar, peran, status akun.
    let r = w
        .verifier_get(&ver, &format!("{CLIENTS}/{}/hr-members", c.id))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(d["active_super_admins"], 1);
    assert_eq!(d["members"].as_array().unwrap().len(), 3);
    assert!(!r.body.contains(&regular.email), "email harus tersamar");

    let assign_path = format!("{CLIENTS}/{}/super-admin-assignments", c.id);
    let assign = |member: Uuid, slot: String| {
        json!({
            "corporate_member_id": member.to_string(),
            "reason_code": "super_admin_unreachable",
            "upload_slot_id": slot,
        })
    };

    // Anggota perusahaan lain: 404.
    let slot = upload(w, &vh, EVIDENCE_SLOTS).await;
    let r = w
        .verifier_post(&ver, &assign_path, &assign(other_admin.member_id, slot))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    // Sudah Super Admin: 422.
    let slot = upload(w, &vh, EVIDENCE_SLOTS).await;
    let r = w
        .verifier_post(&ver, &assign_path, &assign(admin.member_id, slot))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    // Akun HR nonaktif: 422.
    let slot = upload(w, &vh, EVIDENCE_SLOTS).await;
    let r = w
        .verifier_post(&ver, &assign_path, &assign(inactive.member_id, slot))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    // Verifikator dengan email sama dengan HR yang ditetapkan: 3117.
    let related = insert_verifier_with_email(&w.app, &regular.email).await;
    let slot = upload(w, &w.verifier_header(&related), EVIDENCE_SLOTS).await;
    let r = w
        .verifier_post(&related, &assign_path, &assign(regular.member_id, slot))
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(code(&r), "3117");

    // Penetapan sah.
    let slot = upload(w, &vh, EVIDENCE_SLOTS).await;
    let r = w
        .verifier_post(&ver, &assign_path, &assign(regular.member_id, slot))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let assignment: Uuid = r.json()["data"]["assignment_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let role: String = sqlx::query_scalar!(
        "SELECT member_role FROM app.corporate_member WHERE id = $1",
        regular.member_id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(role, "super_admin");
    let events: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_member_role_event
           WHERE corporate_member_id = $1 AND reason = 'verifier_assigned' AND previous_role = 'hr'
             AND new_role = 'super_admin' AND created_by IS NOT NULL"#,
        regular.member_id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(events, 1);
    let rows: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_super_admin_assignment
           WHERE id = $1 AND corporate_member_id = $2 AND reason_code = 'super_admin_unreachable'"#,
        assignment,
        regular.member_id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(rows, 1);
    // Super Admin lama tidak diturunkan; email ke semua HR aktif (dua akun aktif, akun nonaktif tidak).
    let old: String = sqlx::query_scalar!(
        "SELECT member_role FROM app.corporate_member WHERE id = $1",
        admin.member_id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(old, "super_admin");
    assert_eq!(
        email_jobs(&w.app, "corporate_super_admin_assigned", assignment).await,
        2
    );

    let events = w.all_tenant_events(c.id).await;
    assert_corporate_events_clean(
        &events,
        &["e_05", "e_11"],
        Some(&c.id.hyphenated().to_string()),
        &[&c.nib, &c.npwp, &regular.email, &admin.email],
    );
    let actions: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert!(actions.contains(&"corporate_hr_members_opened"));
    assert!(actions.contains(&"corporate_member_role_changed"));
    // Perusahaan lain tidak tersentuh.
    assert!(w.all_tenant_events(other.id).await.is_empty());
    common::assert_sukses("GET", "/backoffice/v1/corporate-clients");
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-super-admin-evidence-upload-slots",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/super-admin-assignments",
    );
}

// ===== Fixture invoice (pola corporate_home.rs) =====

/// Invoice Terbit perusahaan `client` yang menyalin nama dan NPWP perusahaan saat ini; mengembalikan ID invoice.
async fn invoice_with_snapshot(pool: &PgPool, client: Uuid, hr: Uuid) -> Uuid {
    let (partner, st, offer, price, margin, rate, order) = (
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
    );
    sqlx::query!(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
        partner,
        format!("Klinik Legal {}", files::random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
        st,
        format!("mcu_{}", files::random_hex(4)),
        format!("Paket MCU Legal {}", files::random_hex(4)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
        offer,
        partner,
        st,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture legal')",
        price,
        offer,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture legal')",
        margin,
        partner,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, 'ppn', 1100, now(), now(), 'fixture legal')",
        rate,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, \
                                          partner_id, location_kind, participant_count) \
         VALUES ($1, $2, $3, $4, $5, 'partner_site', 10)",
        order,
        hr,
        client,
        offer,
        partner,
    )
    .execute(pool)
    .await
    .unwrap();
    let mut tax_tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_order_price_lock \
             (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, service_name, \
              partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, margin_type, \
              margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
              billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
              partner_tax_idr, platform_tax_idr, total_idr) \
         VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Legal', 'Klinik Legal', $7, 100000, $8, 'percent', \
                 1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, 11000, \
                 1221000)",
        new_id(),
        hr,
        order,
        new_id(),
        offer,
        partner,
        price,
        margin,
        rate,
    )
    .execute(&mut *tax_tx)
    .await
    .unwrap();
    common::fixture_tax_lock(&mut tax_tx, order).await;
    tax_tx.commit().await.unwrap();
    let id = new_id();
    sqlx::query!(
        r#"INSERT INTO app.b2b_invoice
             (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date,
              payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name,
              bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr)
           SELECT $1, $2, 'IV-' || to_char(d.day, 'YYMMDD') || '-' || $3, c.id, $4, now(), d.day, 14, d.day + 14,
                  c.legal_name, c.npwp, c.office_address, 'Bank Contoh Legal', 'PT Ruang Sehat Legal',
                  '0000054321', 1100000, 'taxable', 1100, 121000, 1221000
           FROM app.corporate_client c, (SELECT (now() AT TIME ZONE 'Asia/Jakarta')::date AS day) d
           WHERE c.id = $5"#,
        id,
        hr,
        files::random_hex(3).to_uppercase(),
        order,
        client,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Salinan data perusahaan di invoice: (nama, NPWP).
async fn invoice_snapshot(pool: &PgPool, invoice: Uuid) -> (String, String) {
    let r = sqlx::query!(
        "SELECT company_legal_name, company_npwp FROM app.b2b_invoice WHERE id = $1",
        invoice
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (r.company_legal_name, r.company_npwp)
}
