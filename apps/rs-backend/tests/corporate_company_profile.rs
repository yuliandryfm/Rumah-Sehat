//! CR-054 paket 1 (T1: isolasi tenant ADR-027/ADR-028): Profil perusahaan HR `GET /v1/corporate/company-profile` lewat
//! proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali
//! pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: data perusahaan lain tidak pernah tampil (KU-03, ADR-028 butir 1); ID perusahaan lain di query
//! diabaikan; NPWP penuh tidak pernah dikirim (Terbatas, DD A20); tanpa token, token realm lain, akun HR nonaktif,
//! keanggotaan dicabut, perusahaan Nonaktif (`401` `2004`); dokumen terhapus lunak tidak dihitung; perusahaan Aktif
//! tanpa keputusan tersimpan tidak diberi tanggal aktif tebakan.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

const PROFILE: &str = "/v1/corporate/company-profile";
const APPROVED_AT: OffsetDateTime = datetime!(2026-11-20 03:00 UTC);
const NIB_UPLOADED: OffsetDateTime = datetime!(2026-11-18 02:10 UTC);
const PROOF_UPLOADED: OffsetDateTime = datetime!(2026-11-18 02:30 UTC);
const REPLACED_UPLOADED: OffsetDateTime = datetime!(2026-11-17 01:00 UTC);

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

/// Perusahaan sintetis (nama, NIB, NPWP unik per test).
struct Company {
    id: Uuid,
    legal_name: String,
    nib: String,
    npwp: String,
}

async fn insert_company(pool: &PgPool, status: &str, origin: &str, tag: &str) -> Company {
    let id = new_id();
    let legal_name = format!("PT Profil {tag} {}", random_hex(4));
    let nib = format!("NIB{}", random_hex(8));
    let npwp = format!("NPWP{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, created_at, legal_name, nib, npwp, office_address, office_phone, status, \
                                           origin) \
         VALUES ($1, $2, $3, $4, $5, 'Jl. Contoh Profil No. 7, Jakarta Selatan', '0215550100', $6, $7)",
        id,
        datetime!(2026-11-01 02:00 UTC),
        legal_name,
        nib,
        npwp,
        status,
        origin,
    )
    .execute(pool)
    .await
    .unwrap();
    Company {
        id,
        legal_name,
        nib,
        npwp,
    }
}

/// (akun, subjek Keycloak, keanggotaan) HR realm `korporat` dengan keanggotaan di `client_id`.
async fn insert_hr(pool: &PgPool, client_id: Uuid, status: &str) -> (Uuid, String, Uuid) {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now(), $5)",
        account_id,
        subject,
        format!("{subject}@example.com"),
        status,
        Some("HR Profil"),
    )
    .execute(pool)
    .await
    .unwrap();
    let member = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        member,
        account_id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    (account_id, subject, member)
}

async fn insert_approval(pool: &PgPool, client_id: Uuid, decided_by: Uuid) {
    sqlx::query!(
        "INSERT INTO app.corporate_verification_decision \
           (id, created_at, created_by, corporate_client_id, submission_round, decision, decided_by) \
         VALUES ($1, $2, $3, $4, 1, 'approved', $3)",
        new_id(),
        APPROVED_AT,
        decided_by,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Dokumen `kind` perusahaan `client_id` dicatat pada `at`; `deleted` = sudah digantikan (hapus lunak).
async fn insert_document(
    pool: &PgPool,
    client_id: Uuid,
    kind: &str,
    at: OffsetDateTime,
    deleted: bool,
) {
    let file = new_id();
    sqlx::query!(
        "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
        file,
        format!("uji-profil/{}", random_hex(12)),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_client_document (id, created_at, corporate_client_id, document_kind, stored_file_id, \
                                                    deleted_at, delete_reason) \
         VALUES ($1, $2, $3, $4, $5, CASE WHEN $6 THEN now() END, CASE WHEN $6 THEN 'replaced' END)",
        new_id(),
        at,
        client_id,
        kind,
        file,
        deleted,
    )
    .execute(pool)
    .await
    .unwrap();
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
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
    World { addr, keys, app }
}

impl World {
    async fn get(&self, sub: &str, path: &str) -> Resp {
        let bearer = format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        );
        common::request(self.addr, "GET", path, &[&bearer]).await
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn data(r: &Resp) -> Value {
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    r.json()["data"].clone()
}

/// Perusahaan Aktif mandiri yang sudah disetujui: dua HR aktif + satu undangan + satu nonaktif; dokumen NIB dan bukti
/// kewenangan aktif, NPWP hanya versi lama yang sudah digantikan (tidak dihitung).
async fn seed_active(w: &World, tag: &str) -> (Company, String) {
    let c = insert_company(&w.app, "active", "self_registered", tag).await;
    let (hr, sub, _) = insert_hr(&w.app, c.id, "active").await;
    insert_hr(&w.app, c.id, "active").await;
    insert_hr(&w.app, c.id, "pending_activation").await;
    insert_hr(&w.app, c.id, "inactive").await;
    insert_approval(&w.app, c.id, hr).await;
    insert_document(&w.app, c.id, "nib", NIB_UPLOADED, false).await;
    insert_document(&w.app, c.id, "authority_proof", PROOF_UPLOADED, false).await;
    insert_document(&w.app, c.id, "npwp", REPLACED_UPLOADED, true).await;
    (c, sub)
}

fn masked(npwp: &str) -> String {
    let tail: String = npwp.chars().skip(npwp.chars().count() - 4).collect();
    format!("************{tail}")
}

// trace: CR-054 paket 1 (menu Profil perusahaan), KEPUTUSAN-1473, DD A20 (NPWP Terbatas), ADR-028 butir 1
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_shows_only_the_callers_company_with_masked_npwp() {
    let w = world().await;
    let (a, a_sub) = seed_active(&w, "A").await;
    let (b, b_sub) = seed_active(&w, "B").await;

    let r = w.get(&a_sub, PROFILE).await;
    let d = data(&r);
    common::assert_sukses("GET", "/v1/corporate/company-profile");
    assert_eq!(d["legal_name"], a.legal_name.as_str());
    assert_eq!(d["nib"], a.nib.as_str());
    assert_eq!(d["npwp_masked"], masked(&a.npwp).as_str());
    assert_eq!(
        d["office_address"],
        "Jl. Contoh Profil No. 7, Jakarta Selatan"
    );
    assert_eq!(d["office_phone"], "0215550100");
    assert_eq!(d["status"], "active");
    assert_eq!(d["registration_origin"], "self_registered");
    assert_eq!(d["active_since"], rfc3339(APPROVED_AT).as_str());
    assert!(d["submitted_at"].is_string());
    // HR aktif: dua akun aktif; undangan dan akun nonaktif tidak dihitung.
    assert_eq!(d["hr_active_count"], 2);
    let docs = d["documents"].as_array().unwrap();
    let kinds: Vec<_> = docs.iter().map(|x| x["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["nib", "npwp", "authority_proof"]);
    assert_eq!(docs[0]["uploaded_at"], rfc3339(NIB_UPLOADED).as_str());
    // NPWP lama sudah digantikan (hapus lunak): tidak tampil sebagai dokumen aktif.
    assert!(docs[1]["uploaded_at"].is_null(), "{}", r.body);
    assert_eq!(docs[2]["uploaded_at"], rfc3339(PROOF_UPLOADED).as_str());

    // NPWP penuh tidak pernah dikirim; tanpa ID, email, berkas, atau URL.
    assert!(!r.body.contains(&a.npwp), "NPWP penuh bocor");
    for forbidden in [
        "@example.com",
        "corporate_client_id",
        &a.id.to_string(),
        "stored_file",
        "object_key",
        "url",
    ] {
        assert!(!r.body.contains(forbidden), "{forbidden}");
    }
    // Tidak ada data perusahaan B.
    for leak in [&b.legal_name, &b.nib, &b.npwp, &masked(&b.npwp)] {
        assert!(!r.body.contains(leak.as_str()), "{leak}");
    }

    // Pembanding: B melihat datanya sendiri saja.
    let rb = w.get(&b_sub, PROFILE).await;
    let db = data(&rb);
    assert_eq!(db["legal_name"], b.legal_name.as_str());
    for leak in [&a.legal_name, &a.nib, &a.npwp] {
        assert!(!rb.body.contains(leak.as_str()), "{leak}");
    }
}

// trace: ADR-028 butir 1 (perusahaan dari sesi, bukan permintaan), KU-03
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn company_id_in_query_is_ignored() {
    let w = world().await;
    let (_, a_sub) = seed_active(&w, "Q-A").await;
    let (victim, _) = seed_active(&w, "Q-Korban").await;
    let (_, _, victim_member) = insert_hr(&w.app, victim.id, "active").await;
    let plain = w.get(&a_sub, PROFILE).await;
    let injected = w
        .get(
            &a_sub,
            &format!(
                "{PROFILE}?corporate_client_id={}&corporate_member_id={victim_member}",
                victim.id
            ),
        )
        .await;
    assert_eq!(data(&plain), data(&injected));
    for leak in [&victim.legal_name, &victim.nib, &victim.id.to_string()] {
        assert!(!injected.body.contains(leak.as_str()), "{leak}");
    }
}

// trace: US-1901 AC6 (perusahaan belum Aktif melihat profilnya sendiri), US-1903 (dibuatkan Verifikator)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_reachable_status_gets_its_profile_without_guessed_dates() {
    let w = world().await;
    for status in ["pending_verification", "rejected"] {
        let c = insert_company(&w.app, status, "self_registered", status).await;
        let (_, sub, _) = insert_hr(&w.app, c.id, "active").await;
        insert_document(&w.app, c.id, "nib", NIB_UPLOADED, false).await;
        let d = data(&w.get(&sub, PROFILE).await);
        assert_eq!(d["legal_name"], c.legal_name.as_str(), "{status}");
        assert_eq!(d["status"], status);
        assert!(d["active_since"].is_null(), "{status}");
        assert_eq!(
            d["documents"][0]["uploaded_at"],
            rfc3339(NIB_UPLOADED).as_str()
        );
        assert!(d["documents"][1]["uploaded_at"].is_null());
        assert_eq!(d["hr_active_count"], 1);
    }

    // Dibuatkan Verifikator: langsung Aktif tanpa baris keputusan, tanpa dokumen; aktif sejak dibuat.
    let admin = insert_company(&w.app, "active", "created_by_admin", "admin").await;
    let (_, sub, _) = insert_hr(&w.app, admin.id, "active").await;
    let d = data(&w.get(&sub, PROFILE).await);
    assert_eq!(d["registration_origin"], "created_by_admin");
    assert_eq!(
        d["active_since"],
        rfc3339(datetime!(2026-11-01 02:00 UTC)).as_str()
    );
    for doc in d["documents"].as_array().unwrap() {
        assert!(doc["uploaded_at"].is_null(), "{doc}");
    }

    // Mandiri Aktif tanpa keputusan tersimpan (data lama): kosong, bukan waktu pendaftaran.
    let legacy = insert_company(&w.app, "active", "self_registered", "lama").await;
    let (_, sub, _) = insert_hr(&w.app, legacy.id, "active").await;
    let d = data(&w.get(&sub, PROFILE).await);
    assert!(d["active_since"].is_null());
}

// trace: KU-10, ADR-027 butir 2, US-1916 AC2 (perusahaan Nonaktif), US-1904 AC3 (keanggotaan dicabut)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_other_realm_inactive_and_revoked_callers_are_refused() {
    let w = world().await;
    let (a, _) = seed_active(&w, "NEG").await;
    assert_eq!(
        common::request(w.addr, "GET", PROFILE, &[]).await.status,
        401
    );
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, "uji-admin-profil")
    );
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien-profil")
    );
    for h in [&admin, &pasien] {
        let r = common::request(w.addr, "GET", PROFILE, &[h]).await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert!(!r.body.contains(&a.legal_name));
    }

    let inactive = insert_company(&w.app, "inactive", "self_registered", "nonaktif").await;
    let (_, sub, _) = insert_hr(&w.app, inactive.id, "active").await;
    let r = w.get(&sub, PROFILE).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(rc(&r), "2004");
    assert!(!r.body.contains(&inactive.legal_name));

    // Akun HR nonaktif dan keanggotaan dicabut di perusahaan Aktif.
    let (_, inactive_hr, _) = insert_hr(&w.app, a.id, "inactive").await;
    let (revoked_account, revoked_hr, member) = insert_hr(&w.app, a.id, "active").await;
    sqlx::query!(
        "UPDATE app.corporate_member SET deleted_at = now(), deleted_by = $2, delete_reason = 'uji_cabut' \
         WHERE id = $1",
        member,
        revoked_account,
    )
    .execute(&w.app)
    .await
    .unwrap();
    for sub in [&inactive_hr, &revoked_hr] {
        let r = w.get(sub, PROFILE).await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert!(!r.body.contains(&a.legal_name));
    }
}
