//! US-1916 AC2 (TD-642; T1 otorisasi dan isolasi tenant) dan reaktivasi TD-51: Verifikator menonaktifkan dan
//! mengaktifkan kembali perusahaan lewat `POST /backoffice/v1/corporate-clients/{corporate_client_id}/deactivate`,
//! `.../reactivate`, dan melihat riwayatnya di `GET .../status-changes`, lewat proses `api` lengkap (router produksi,
//! resolver akun sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//! Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data sintetis saja.
//!
//! Yang diuji: penonaktifan membuat permintaan HR berikutnya (aktif maupun belum aktivasi) ditolak `401` `2004`
//! seketika (KU-10) dan pengaktifan kembali memulihkannya; riwayat dan E-10 tanpa isi alasan, NIB, atau NPWP; status asal
//! salah `409` `3005` dengan E-10 hasil gagal dan tanpa efek; reaktivasi ditolak `3116` bila NIB dipakai perusahaan
//! Aktif lain, termasuk balapan dua reaktivasi ber-NIB sama (satu menang, yang lain `3116`, bukan 500; TD-51 butir c/d);
//! alasan tidak sah `422`; badan bukan JSON `415`; perusahaan tidak ada/terhapus `404`; tanpa token, token HR
//! `korporat`, dan token pasien `401`; sub-peran selain Verifikator `403`.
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

use audit_support::assert_corporate_events_clean;
use authz::AdminSubRole;
use common::{PASIEN_AUD, PASIEN_ISS, Resp, request, request_with_body};
use corporate_documents_support::{
    Company, World, code, insert_client, insert_hr, insert_verifier, world_with,
};
use foundation::{Uuid, new_id};
use serde_json::json;
use sqlx::PgPool;
use std::sync::Arc;

const CLIENTS: &str = "/backoffice/v1/corporate-clients";
const ME: &str = "/v1/corporate/me";
const REASON: &str = "Permintaan tertulis direksi perusahaan sintetis";

fn deactivate_path(id: Uuid) -> String {
    format!("{CLIENTS}/{id}/deactivate")
}

fn reactivate_path(id: Uuid) -> String {
    format!("{CLIENTS}/{id}/reactivate")
}

fn history_path(id: Uuid) -> String {
    format!("{CLIENTS}/{id}/status-changes")
}

/// Akun admin Ruang Sehat aktif dengan satu sub-peran; mengembalikan `idp_subject`.
async fn new_admin(pool: &PgPool, role: AdminSubRole) -> String {
    let id = new_id();
    let subject = format!("uji-admin-status-{}", files::random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
        id,
        subject,
        format!("{subject}@example.com"),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        id,
        role.as_str(),
    )
    .execute(pool)
    .await
    .unwrap();
    subject
}

async fn status_of(pool: &PgPool, id: Uuid) -> String {
    sqlx::query_scalar!("SELECT status FROM app.corporate_client WHERE id = $1", id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn change_rows(pool: &PgPool, id: Uuid) -> Vec<(String, String, String)> {
    sqlx::query!(
        "SELECT from_status, to_status, reason FROM app.corporate_client_status_change \
         WHERE corporate_client_id = $1 ORDER BY created_at, id",
        id
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.from_status, r.to_status, r.reason))
    .collect()
}

/// Perusahaan berstatus `status` dengan NIB `nib` (bukan acak), supaya dua perusahaan dapat ber-NIB sama.
async fn insert_client_with_nib(pool: &PgPool, status: &str, nib: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_client \
           (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Status Sintetis No. 2', '0210000002', $5, 'self_registered')",
        id,
        format!("PT Status Uji {}", files::random_hex(4)),
        nib,
        corporate_documents_support::digits(16),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn post(w: &World, subject: &str, path: &str, reason: &str) -> Resp {
    w.verifier_post(subject, path, &json!({ "reason": reason }))
        .await
}

// trace: US-1916 AC2 (perusahaan dinonaktifkan → semua akun HR ditolak seketika, KU-10), TD-51 (pengaktifan kembali),
// ADR-005 (audit tanpa isi alasan, NIB, NPWP), ADR-004 (riwayat Transaksi)
#[tokio::test]
async fn deactivation_rejects_every_hr_at_once_and_reactivation_restores_access() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let c: Company = insert_client(&w.app, "active", 1).await;
    let hr = insert_hr(&w.app, c.id, "active").await;
    let pending = insert_hr(&w.app, c.id, "pending_activation").await;
    let other = insert_client(&w.app, "active", 1).await;
    let other_hr = insert_hr(&w.app, other.id, "active").await;
    let ver = insert_verifier(&w.app).await;

    let r = w.hr_get(&hr, ME).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.hr_get(&pending, ME).await;
    assert_eq!((r.status, code(&r).as_str()), (401, "2007"));

    // Penonaktifan: 200, status Nonaktif, satu baris riwayat beralasan.
    let r = post(&w, &ver, &deactivate_path(c.id), &format!("  {REASON}\n")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["corporate_client_id"], c.id.to_string());
    assert_eq!(d["status"], "inactive");
    assert!(d["changed_at"].as_str().is_some());
    assert!(d["status_change_id"].as_str().is_some());
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/deactivate",
    );
    assert_eq!(status_of(&w.app, c.id).await, "inactive");
    assert_eq!(
        change_rows(&w.app, c.id).await,
        vec![("active".into(), "inactive".into(), REASON.into())]
    );

    // KU-10: permintaan berikutnya HR perusahaan itu ditolak 2004 (termasuk yang belum aktivasi); perusahaan lain tidak
    // terpengaruh.
    for h in [&hr, &pending] {
        let r = w.hr_get(h, ME).await;
        assert_eq!((r.status, code(&r).as_str()), (401, "2004"), "{}", r.body);
    }
    let r = w.hr_get(&other_hr, ME).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(status_of(&w.app, other.id).await, "active");

    // E-10 sukses: status sebelum/sesudah, alasan hanya nama field; tanpa isi alasan, NIB, NPWP.
    let ev = w
        .tenant_events("e_10", "corporate_client_deactivated", c.id)
        .await;
    assert_eq!(ev.len(), 1);
    let text = ev[0].to_string();
    assert_eq!(ev[0]["object_type"], "corporate_client");
    assert!(text.contains("inactive"), "{text}");
    assert!(text.contains("\"reason\""), "{text}");
    for secret in [REASON, c.nib.as_str(), c.npwp.as_str()] {
        assert!(!text.contains(secret), "payload audit memuat {secret}");
    }
    assert_eq!(w.outbox_containing(REASON).await, 0);

    // Riwayat untuk panel Back Office.
    let r = w.verifier_get(&ver, &history_path(c.id)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let h = r.json()["data"].clone();
    assert_eq!(h["status"], "inactive");
    assert_eq!(h["items"].as_array().unwrap().len(), 1);
    assert_eq!(h["items"][0]["from_status"], "active");
    assert_eq!(h["items"][0]["to_status"], "inactive");
    assert_eq!(h["items"][0]["reason"], REASON);
    assert!(!r.body.contains(&c.npwp));
    common::assert_sukses(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/status-changes",
    );

    // Menonaktifkan lagi: 409 3005 tanpa efek, E-10 hasil gagal.
    let r = post(&w, &ver, &deactivate_path(c.id), REASON).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(change_rows(&w.app, c.id).await.len(), 1);
    let ev = w
        .tenant_events("e_10", "corporate_client_deactivated", c.id)
        .await;
    assert_eq!(ev.len(), 2);
    assert!(
        ev[1].to_string().contains("status_not_allowed"),
        "{}",
        ev[1]
    );

    // Pengaktifan kembali: HR kembali dilayani; riwayat dua baris.
    let r = post(&w, &ver, &reactivate_path(c.id), "Salah pilih perusahaan").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "active");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/reactivate",
    );
    let r = w.hr_get(&hr, ME).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(change_rows(&w.app, c.id).await.len(), 2);
    assert_eq!(
        w.tenant_events("e_10", "corporate_client_reactivated", c.id)
            .await
            .len(),
        1
    );
    // Kelengkapan field PRD §7.2 untuk seluruh E-10 perubahan status (sukses dan gagal).
    let mut all = w
        .tenant_events("e_10", "corporate_client_deactivated", c.id)
        .await;
    all.extend(
        w.tenant_events("e_10", "corporate_client_reactivated", c.id)
            .await,
    );
    assert_corporate_events_clean(
        &all,
        &["e_10"],
        Some(&c.id.hyphenated().to_string()),
        &[REASON, "Salah pilih perusahaan", &c.nib, &c.npwp],
    );
    let r = w.verifier_get(&ver, &history_path(c.id)).await;
    assert_eq!(r.json()["data"]["items"][0]["to_status"], "active");
    assert_eq!(r.json()["data"]["items"][1]["to_status"], "inactive");

    // Mengaktifkan perusahaan yang sudah Aktif: 409 3005.
    let r = post(&w, &ver, &reactivate_path(c.id), REASON).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{}", r.body);
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/reactivate",
    );
}

// trace: US-1916 AC2 (hanya perusahaan Aktif yang dinonaktifkan; menunggu verifikasi dan ditolak memakai alur verifikasi)
#[tokio::test]
async fn only_active_companies_can_be_deactivated_and_only_inactive_reactivated() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let ver = insert_verifier(&w.app).await;
    for status in ["pending_verification", "rejected"] {
        let c = insert_client(&w.app, status, 1).await;
        for path in [deactivate_path(c.id), reactivate_path(c.id)] {
            let r = post(&w, &ver, &path, REASON).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (409, "3005"),
                "{status} {path}"
            );
        }
        assert_eq!(status_of(&w.app, c.id).await, status);
        assert!(change_rows(&w.app, c.id).await.is_empty());
    }
}

// trace: TD-51 (a)-(c), [USER] Q22 = A (reaktivasi ditolak bila NIB dipakai perusahaan Aktif lain)
#[tokio::test]
async fn reactivation_is_refused_when_the_nib_belongs_to_another_active_company() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let ver = insert_verifier(&w.app).await;
    let nib = corporate_documents_support::digits(13);
    let old = insert_client_with_nib(&w.app, "inactive", &nib).await;
    let _new = insert_client_with_nib(&w.app, "active", &nib).await;

    let r = post(&w, &ver, &reactivate_path(old), REASON).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3116"), "{}", r.body);
    assert!(!r.body.contains(&nib));
    assert_eq!(status_of(&w.app, old).await, "inactive");
    assert!(change_rows(&w.app, old).await.is_empty());
    let ev = w
        .tenant_events("e_10", "corporate_client_reactivated", old)
        .await;
    assert_eq!(ev.len(), 1);
    let text = ev[0].to_string();
    assert!(text.contains("nib_in_use_by_active_company"), "{text}");
    assert!(!text.contains(&nib));
}

// trace: TD-51 (c)-(d): dua reaktivasi bersamaan ber-NIB sama, satu menang dan yang lain 3116 (23505 dipetakan, bukan 500)
#[tokio::test]
async fn concurrent_reactivations_with_the_same_nib_leave_one_active_company() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let ver = insert_verifier(&w.app).await;
    for _ in 0..5 {
        let nib = corporate_documents_support::digits(13);
        let a = insert_client_with_nib(&w.app, "inactive", &nib).await;
        let b = insert_client_with_nib(&w.app, "inactive", &nib).await;
        let (pa, pb) = (reactivate_path(a), reactivate_path(b));
        let (ra, rb) = tokio::join!(post(&w, &ver, &pa, REASON), post(&w, &ver, &pb, REASON));
        let (won, lost) = if ra.status == 200 {
            (&ra, &rb)
        } else {
            (&rb, &ra)
        };
        assert_eq!(won.status, 200, "{} / {}", ra.body, rb.body);
        assert_eq!(
            (lost.status, code(lost).as_str()),
            (409, "3116"),
            "{}",
            lost.body
        );
        let active: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_client WHERE nib = $1 AND status = 'active'"#,
            nib
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(active, 1);
    }
}

// trace: US-1916 AC3 (sub-peran tanpa hak → 403), coding-standards §7.3 (tanpa token, realm lain → 401; objek tidak ada atau
// terhapus → 404; isian tidak sah → 422; bukan JSON → 415), ADR-003 (perusahaan terhapus tidak dapat diubah)
#[tokio::test]
async fn status_changes_are_denied_to_everyone_but_verifiers_and_validate_input() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let c = insert_client(&w.app, "active", 1).await;
    let hr = insert_hr(&w.app, c.id, "active").await;
    let ver = insert_verifier(&w.app).await;
    let posts = [deactivate_path(c.id), reactivate_path(c.id)];
    let body = json!({ "reason": REASON });

    let patient = format!(
        "Authorization: Bearer {}",
        common::token(
            &w.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &format!("uji-pasien-{}", files::random_hex(6))
        )
    );
    let hr_header = w.hr_header(&hr);
    for (who, headers) in [
        ("tanpa token", vec![]),
        ("HR korporat", vec![hr_header.as_str()]),
        ("pasien", vec![patient.as_str()]),
    ] {
        for p in &posts {
            let r = common::request_json(w.addr, "POST", p, &headers, &body).await;
            assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "{who} {p}");
        }
        let r = request(w.addr, "GET", &history_path(c.id), &headers).await;
        assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "{who}");
    }
    for role in AdminSubRole::ALL
        .into_iter()
        .filter(|r| *r != AdminSubRole::Verifier)
    {
        let sub = new_admin(&w.app, role).await;
        for p in &posts {
            let r = post(&w, &sub, p, REASON).await;
            assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{role:?} {p}");
        }
        let r = w.verifier_get(&sub, &history_path(c.id)).await;
        assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{role:?}");
    }
    assert_eq!(status_of(&w.app, c.id).await, "active");

    // Isian tidak sah: 422 tanpa efek.
    for bad in [
        json!({ "reason": "" }),
        json!({ "reason": "   " }),
        json!({ "reason": "a".repeat(501) }),
        json!({ "reason": "bel\u{0007}" }),
        json!({}),
        json!({ "reason": REASON, "status": "inactive" }),
        json!({ "reason": 5 }),
    ] {
        let r = w.verifier_post(&ver, &posts[0], &bad).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }
    common::assert_gagal(
        "POST",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/deactivate",
    );
    let r = request_with_body(
        w.addr,
        "POST",
        &posts[0],
        &[&w.verifier_header(&ver), "Content-Type: text/plain"],
        Some(REASON.as_bytes()),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(status_of(&w.app, c.id).await, "active");
    assert!(change_rows(&w.app, c.id).await.is_empty());
    assert!(
        w.tenant_events("e_10", "corporate_client_deactivated", c.id)
            .await
            .is_empty(),
        "penolakan sebelum use case tidak mencatat E-10"
    );

    // Perusahaan tidak ada, bukan UUID, atau terhapus: 404.
    let gone = insert_client(&w.app, "active", 1).await;
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        gone.id
    )
    .execute(&w.app)
    .await
    .unwrap();
    for target in [
        gone.id.hyphenated().to_string(),
        new_id().hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        for p in [
            format!("{CLIENTS}/{target}/deactivate"),
            format!("{CLIENTS}/{target}/reactivate"),
        ] {
            let r = post(&w, &ver, &p, REASON).await;
            assert_eq!(r.status, 404, "{p}: {}", r.body);
        }
        let r = w
            .verifier_get(&ver, &format!("{CLIENTS}/{target}/status-changes"))
            .await;
        assert_eq!(r.status, 404, "{target}: {}", r.body);
    }
    common::assert_gagal(
        "GET",
        "/backoffice/v1/corporate-clients/{corporate_client_id}/status-changes",
    );
    assert_eq!(status_of(&w.app, gone.id).await, "active");
}
