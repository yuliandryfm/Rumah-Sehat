//! US-1916 bagian K1 (TD-39; T1 otorisasi dan isolasi data): daftar perusahaan Verifikator
//! `GET /backoffice/v1/corporate-client-summaries` dan panel anggota HR yang memakai
//! `GET /backoffice/v1/corporate-clients/{corporate_client_id}/hr-members`, lewat proses `api` lengkap (router produksi,
//! resolver akun sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//! Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data sintetis saja.
//!
//! Yang diuji: saringan status, pencarian nama (wildcard dicari apa adanya) dan NIB persis, urutan terbaru dulu dan
//! paginasi kursor, perusahaan terhapus tidak tampil, jumlah keanggotaan HR tanpa keanggotaan dicabut, data minimal (tanpa
//! NIB/NPWP penuh, alamat, telepon, email HR), daftar tidak mencatat audit sedangkan daftar HR mencatat E-05; parameter
//! tidak sah `422`; tanpa token, token HR realm `korporat`, dan token pasien `401`; sub-peran lain `403`; Verifikator
//! nonaktif `401` `2004`; daftar HR perusahaan terhapus atau tidak ada `404` tanpa event.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod corporate_documents_support;
mod files;

use authz::AdminSubRole;
use common::{KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, request};
use corporate_documents_support::{
    Hr, World, code, digits, insert_hr, insert_verifier, world_with,
};
use foundation::{Uuid, new_id};
use sqlx::PgPool;
use std::sync::Arc;

const LIST: &str = "/backoffice/v1/corporate-client-summaries";
const CLIENTS: &str = "/backoffice/v1/corporate-clients";

/// Akun admin Ruang Sehat aktif dengan satu sub-peran; mengembalikan (ID akun, `idp_subject`).
async fn new_admin(pool: &PgPool, role: AdminSubRole) -> (Uuid, String) {
    let id = new_id();
    let subject = format!("uji-admin-dir-{}", files::random_hex(8));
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
    (id, subject)
}

/// Perusahaan sintetis berlabel `name`, tercatat `age_minutes` menit lalu.
struct Co {
    id: Uuid,
    nib: String,
    npwp: String,
    name: String,
}

async fn insert_company(
    pool: &PgPool,
    name: &str,
    status: &str,
    origin: &str,
    age_minutes: i32,
) -> Co {
    let id = new_id();
    let (nib, npwp) = (digits(13), digits(16));
    sqlx::query!(
        "INSERT INTO app.corporate_client \
           (id, legal_name, nib, npwp, office_address, office_phone, status, origin, created_at, submitted_at) \
         VALUES ($1, $2, $3, $4, 'Jl. Direktori Sintetis No. 9', '0215559876', $5, $6, \
                 now() - make_interval(mins => $7), now() - make_interval(mins => $7))",
        id,
        name,
        nib,
        npwp,
        status,
        origin,
        age_minutes,
    )
    .execute(pool)
    .await
    .unwrap();
    Co {
        id,
        nib,
        npwp,
        name: name.to_string(),
    }
}

async fn soft_delete_company(pool: &PgPool, id: Uuid) {
    sqlx::query!(
        "UPDATE app.corporate_client SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        id
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn revoke(pool: &PgPool, hr: &Hr) {
    sqlx::query!(
        "UPDATE app.corporate_member SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        hr.member_id
    )
    .execute(pool)
    .await
    .unwrap();
}

fn names(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["legal_name"].as_str().unwrap().to_string())
        .collect()
}

async fn get(w: &World, subject: &str, query: &str) -> Resp {
    w.verifier_get(subject, &format!("{LIST}?{query}")).await
}

/// Empat perusahaan hidup berlabel unik (Aktif terbaru, lalu Menunggu, Ditolak, Nonaktif) dan satu terhapus.
async fn seed(w: &World, tag: &str) -> (Co, Vec<Co>, Co, Vec<Hr>) {
    let active = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Aktif"),
        "active",
        "created_by_admin",
        10,
    )
    .await;
    let pending = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Menunggu"),
        "pending_verification",
        "self_registered",
        20,
    )
    .await;
    let rejected = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Ditolak"),
        "rejected",
        "self_registered",
        30,
    )
    .await;
    let inactive = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Nonaktif"),
        "inactive",
        "self_registered",
        40,
    )
    .await;
    let deleted = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Terhapus"),
        "active",
        "self_registered",
        5,
    )
    .await;
    soft_delete_company(&w.app, deleted.id).await;
    let hr1 = insert_hr(&w.app, active.id, "active").await;
    let hr2 = insert_hr(&w.app, active.id, "pending_activation").await;
    let gone = insert_hr(&w.app, active.id, "active").await;
    revoke(&w.app, &gone).await;
    (
        active,
        vec![pending, rejected, inactive],
        deleted,
        vec![hr1, hr2, gone],
    )
}

// trace: US-1916 AC1 (daftar perusahaan: status verifikasi dan anggota HR, tanpa ringkasan maupun hasil peserta),
// wireframe C13 bagian 3 (filter status dan nama)
#[tokio::test]
async fn verifier_lists_companies_with_status_filter_search_and_pages() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let tag = files::random_hex(5);
    let (active, others, deleted, hrs) = seed(&w, &tag).await;
    let ver = insert_verifier(&w.app).await;

    // Semua status, terbaru dulu; perusahaan terhapus tidak tampil.
    let r = get(&w, &ver, &format!("q={tag}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let mut expected = vec![active.name.clone()];
    expected.extend(others.iter().map(|c| c.name.clone()));
    assert_eq!(names(&r), expected);
    assert!(!r.body.contains(&deleted.name));
    assert_eq!(r.json()["data"]["has_more"], false);
    assert!(r.json()["data"]["next_cursor"].is_null());

    // Item: NIB tersamar, status, asal, jumlah keanggotaan HR (keanggotaan dicabut tidak dihitung).
    let item = &r.json()["data"]["items"][0];
    assert_eq!(item["corporate_client_id"], active.id.to_string());
    assert_eq!(
        item["nib_masked"],
        format!("************{}", &active.nib[9..])
    );
    assert_eq!(item["status"], "active");
    assert_eq!(item["origin"], "created_by_admin");
    assert_eq!(item["hr_member_count"], 2);
    assert!(item["created_at"].as_str().is_some());
    assert!(item["submitted_at"].as_str().is_some());
    let body = r.json();
    let statuses: Vec<&str> = body["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["status"].as_str().unwrap())
        .collect();
    assert_eq!(
        statuses,
        ["active", "pending_verification", "rejected", "inactive"]
    );
    // Data minimal: tanpa NIB/NPWP penuh, alamat, telepon, email HR.
    for c in std::iter::once(&active).chain(others.iter()) {
        assert!(!r.body.contains(&c.nib), "NIB penuh tidak boleh tampil");
        assert!(!r.body.contains(&c.npwp), "NPWP tidak boleh tampil");
    }
    assert!(!r.body.contains("Direktori Sintetis No. 9"));
    assert!(!r.body.contains("0215559876"));
    for h in &hrs {
        assert!(!r.body.contains(&h.email));
    }

    // Saringan status.
    for (status, name) in [
        ("active", &active.name),
        ("pending_verification", &others[0].name),
        ("rejected", &others[1].name),
        ("inactive", &others[2].name),
    ] {
        let r = get(&w, &ver, &format!("q={tag}&status={status}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(names(&r), vec![name.clone()], "{status}");
    }

    // Pencarian tanpa membedakan huruf besar/kecil; NIB persis; wildcard dicari apa adanya.
    let r = get(
        &w,
        &ver,
        &format!("q=%20direktori%20{}%20aktif%20", tag.to_uppercase()),
    )
    .await;
    assert_eq!(names(&r), vec![active.name.clone()]);
    let r = get(&w, &ver, &format!("q={}", others[1].nib)).await;
    assert_eq!(names(&r), vec![others[1].name.clone()]);
    let r = get(&w, &ver, &format!("q={}", &others[1].nib[..12])).await;
    assert!(names(&r).is_empty(), "NIB sebagian tidak dicocokkan");
    let r = get(&w, &ver, &format!("q={tag}%25")).await;
    assert!(names(&r).is_empty(), "% bukan wildcard");
    let r = get(&w, &ver, &format!("q={tag}_")).await;
    assert!(names(&r).is_empty(), "_ bukan wildcard");

    // Paginasi kursor: 2 + 2, tanpa duplikat.
    let r = get(&w, &ver, &format!("q={tag}&limit=2")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(names(&r), expected[..2].to_vec());
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = get(&w, &ver, &format!("q={tag}&limit=2&cursor={cursor}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(names(&r), expected[2..].to_vec());
    assert_eq!(r.json()["data"]["has_more"], false);

    // Daftar tidak mencatat audit (data badan usaha saja).
    for c in std::iter::once(&active).chain(others.iter()) {
        assert!(w.all_tenant_events(c.id).await.is_empty());
    }

    // Panel: anggota HR perusahaan (email tersamar) dan E-05 tercatat sebelum data dikembalikan.
    let r = w
        .verifier_get(&ver, &format!("{CLIENTS}/{}/hr-members", active.id))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["company"]["status"], "active");
    let members = d["members"].as_array().unwrap();
    assert_eq!(members.len(), 2, "keanggotaan dicabut tidak tampil");
    let active_flags: Vec<bool> = members
        .iter()
        .map(|m| m["account_active"].as_bool().unwrap())
        .collect();
    assert!(active_flags.contains(&true) && active_flags.contains(&false));
    for h in &hrs {
        assert!(!r.body.contains(&h.email), "email HR harus tersamar");
    }
    assert!(!r.body.contains("0215559876"));
    let opened = w
        .tenant_events("e_05", "corporate_hr_members_opened", active.id)
        .await;
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0]["object_type"], "corporate_client_detail");
    assert!(!opened[0].to_string().contains(&hrs[0].email));

    common::assert_sukses("GET", "/backoffice/v1/corporate-client-summaries");
}

// trace: US-1916 AC1 (parameter daftar divalidasi; galat tanpa data)
#[tokio::test]
async fn invalid_list_parameters_are_rejected_with_422() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let ver = insert_verifier(&w.app).await;
    for q in [
        "limit=0".to_string(),
        "limit=101".to_string(),
        "limit=abc".to_string(),
        "status=deleted".to_string(),
        "cursor=bukan-kursor".to_string(),
        format!("q={}", "a".repeat(101)),
        "corporate_client_id=x".to_string(),
    ] {
        let r = get(&w, &ver, &q).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(code(&r), "1001", "{q}");
        assert!(r.json()["data"]["items"].is_null(), "{q}");
    }
    common::assert_gagal("GET", "/backoffice/v1/corporate-client-summaries");
}

// trace: US-1916 AC3 (sub-peran tanpa hak → 403), coding-standards §7.3 (tanpa token, realm lain termasuk HR korporat →
// 401; akun nonaktif → 2004; objek terhapus/tidak ada → 404 tanpa event), KU-03, KU-10
#[tokio::test]
async fn directory_and_hr_members_are_denied_to_everyone_but_active_verifiers() {
    let w = world_with(Arc::new(common::unused_file_storage())).await;
    let tag = files::random_hex(5);
    let c = insert_company(
        &w.app,
        &format!("PT Direktori {tag} Akses"),
        "active",
        "self_registered",
        1,
    )
    .await;
    let hr = insert_hr(&w.app, c.id, "active").await;
    let paths = [
        format!("{LIST}?q={tag}"),
        format!("{CLIENTS}/{}/hr-members", c.id),
    ];

    let hr_token = format!(
        "Authorization: Bearer {}",
        common::token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &hr.subject)
    );
    let patient = format!(
        "Authorization: Bearer {}",
        common::token(
            &w.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &format!("uji-pasien-{}", files::random_hex(6))
        )
    );
    for p in &paths {
        for (who, headers) in [
            ("tanpa token", vec![]),
            ("HR korporat", vec![hr_token.as_str()]),
            ("pasien", vec![patient.as_str()]),
        ] {
            let r = request(w.addr, "GET", p, &headers).await;
            assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "{who} {p}");
            assert!(!r.body.contains(&c.name), "{who} {p}");
        }
    }
    for role in AdminSubRole::ALL
        .into_iter()
        .filter(|r| *r != AdminSubRole::Verifier)
    {
        let (_id, sub) = new_admin(&w.app, role).await;
        for p in &paths {
            let r = w.verifier_get(&sub, p).await;
            assert_eq!((r.status, code(&r).as_str()), (403, "2003"), "{role:?} {p}");
            assert!(!r.body.contains(&c.name), "{role:?} {p}");
        }
    }
    let (inactive, sub) = new_admin(&w.app, AdminSubRole::Verifier).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        inactive
    )
    .execute(&w.app)
    .await
    .unwrap();
    for p in &paths {
        let r = w.verifier_get(&sub, p).await;
        assert_eq!((r.status, code(&r).as_str()), (401, "2004"), "{p}");
    }
    assert!(
        w.all_tenant_events(c.id).await.is_empty(),
        "penolakan tidak membuka data HR"
    );

    // Verifikator sah: perusahaan terhapus tidak tampil di daftar; daftar HR-nya 404 tanpa E-05.
    let ver = insert_verifier(&w.app).await;
    soft_delete_company(&w.app, c.id).await;
    let r = w.verifier_get(&ver, &paths[0]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(names(&r).is_empty());
    for target in [
        c.id.hyphenated().to_string(),
        new_id().hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        let r = w
            .verifier_get(&ver, &format!("{CLIENTS}/{target}/hr-members"))
            .await;
        assert_eq!(r.status, 404, "{target}: {}", r.body);
        assert!(!r.body.contains(&c.name));
    }
    assert!(w.all_tenant_events(c.id).await.is_empty());
}
