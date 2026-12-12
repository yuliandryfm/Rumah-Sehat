//! Daftar persetujuan milik pasien `GET /patient/v1/consents` (US-1601 AC1 bagian backend, bukti US-104 AC2; T1 EP-16)
//! lewat HTTP sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan, validator token realm `admin`
//! dan `pasien` dengan kunci realm uji, resolver akun dan penjaga sesi modul identity di atas PostgreSQL efemeral
//! `scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: status terkini per butir dan per penerima layanan (disetujui lalu ditarik = ditarik), versi terbaru lebih
//! dulu, kanal, waktu, `no-store`; butir dari versi terhapus tidak tampil (ADR-003); isolasi: pasien lain tidak
//! melihat bukti pasien ini dan sebaliknya, pasien tanpa bukti mendapat daftar kosong (KU-03); negatif: tanpa token
//! dan token realm admin = 401, akun pasien tanpa data pasien = 404 `3001`.
//!
//! Versi uji berjenis `guardian_consent` dengan `effective_from` jauh di masa depan (2097) supaya tidak menjadi versi
//! berlaku jenis apa pun yang dibaca test berkas lain (teks pendaftaran memakai `patient_data_processing`).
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

use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, new_admin, new_family_member, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::Value;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use tokio::net::TcpListener;

const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const PATH: &str = "/patient/v1/consents";
/// Versi dan butir draf hasil seed migrasi (`20261126200000_privacy_consent_text_draft_seed.sql`).
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
}

impl Fixture {
    async fn new() -> Self {
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let storage = Arc::new(common::unused_file_storage());
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::new(FixedClock::new(T0)),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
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
        Self { pool, addr, keys }
    }

    fn token(&self, subject: &str) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, subject)
    }

    async fn get(&self, token: Option<&str>) -> Resp {
        match token {
            Some(t) => {
                request(
                    self.addr,
                    "GET",
                    PATH,
                    &[&format!("Authorization: Bearer {t}")],
                )
                .await
            }
            None => request(self.addr, "GET", PATH, &[]).await,
        }
    }

    async fn patient_id(&self, p: &Patient) -> Uuid {
        sqlx::query_scalar("SELECT id FROM app.patient WHERE account_id = $1")
            .bind(p.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Satu bukti persetujuan (role `rs_app`: INSERT saja; `created_at` diisi jam server oleh trigger). Setiap
    /// panggilan transaksi sendiri, sehingga bukti berikutnya selalu lebih baru.
    async fn record(
        &self,
        patient_id: Uuid,
        care_recipient_id: Option<Uuid>,
        version_id: Uuid,
        item_id: Uuid,
        action: &str,
        channel: &str,
    ) {
        sqlx::query(
            "INSERT INTO app.consent_record \
               (id, patient_id, care_recipient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(new_id())
        .bind(patient_id)
        .bind(care_recipient_id)
        .bind(version_id)
        .bind(item_id)
        .bind(action)
        .bind(channel)
        .bind(new_id())
        .execute(&self.pool)
        .await
        .unwrap();
    }
}

/// Versi uji `guardian_consent` dengan dua butir (utama wajib urutan 1, tambahan opsional urutan 2); terbit bila
/// `publish`. Mengembalikan (versi, butir utama, butir tambahan).
async fn guardian_version(pool: &PgPool, publish: bool) -> (Uuid, Uuid, Uuid) {
    let id = new_id();
    let effective = datetime!(2097-01-01 00:00:00 UTC);
    sqlx::query(
        "INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from) \
         VALUES ($1, 'guardian_consent', $2, 'isi sintetis', $3)",
    )
    .bind(id)
    .bind(format!("uji-{}", id.simple()))
    .bind(effective)
    .execute(pool)
    .await
    .unwrap();
    let (main, extra) = (new_id(), new_id());
    for (item, code, primary, order) in [
        (main, "guardian_main", true, 1_i16),
        (extra, "guardian_extra", false, 2),
    ] {
        sqlx::query(
            "INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, sort_order) \
             VALUES ($1, $2, $3, 'Butir sintetis', $4, $4, $5)",
        )
        .bind(item)
        .bind(id)
        .bind(code)
        .bind(primary)
        .bind(order)
        .execute(pool)
        .await
        .unwrap();
    }
    if publish {
        sqlx::query(
            "UPDATE app.consent_text_version SET published_at = $2, updated_at = $2 WHERE id = $1",
        )
        .bind(id)
        .bind(effective - time::Duration::days(1))
        .execute(pool)
        .await
        .unwrap();
    }
    (id, main, extra)
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn items(r: &Resp) -> Vec<Value> {
    r.json()["data"]["items"].as_array().cloned().unwrap()
}

fn seed() -> (Uuid, Uuid) {
    (
        Uuid::parse_str(SEED_VERSION).unwrap(),
        Uuid::parse_str(SEED_ITEM).unwrap(),
    )
}

// trace: TC-US-1601-1 (bagian API), US-1601 AC1 (butir, versi, tanggal), US-104 AC2 (versi teks, butir, waktu, kanal), ADR-034 butir 3
#[tokio::test]
async fn lists_latest_status_per_item_newest_version_first() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let child = new_family_member(&f.pool, p.account_id).await;
    let (seed_version, seed_item) = seed();
    let (gv, main, extra) = guardian_version(&f.pool, true).await;

    f.record(pid, None, seed_version, seed_item, "granted", "patient_app")
        .await;
    f.record(pid, Some(child), gv, main, "granted", "patient_app")
        .await;
    f.record(pid, Some(child), gv, extra, "granted", "patient_app")
        .await;
    // Bukti terbaru menentukan status: tambahan ditarik lewat backoffice sesudah disetujui.
    f.record(pid, Some(child), gv, extra, "withdrawn", "backoffice")
        .await;

    let r = f.get(Some(&f.token(&p.subject))).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("GET", "/patient/v1/consents", &r);
    common::assert_sukses("GET", "/patient/v1/consents");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let got = items(&r);
    assert_eq!(got.len(), 3, "{}", r.body);

    // Versi 2097 lebih dulu, urut tampilan butir; lalu versi seed.
    assert_eq!(got[0]["consent_item_id"], main.to_string());
    assert_eq!(got[0]["item_code"], "guardian_main");
    assert_eq!(got[0]["care_recipient_id"], child.to_string());
    assert_eq!(got[0]["consent_type"], "guardian_consent");
    assert_eq!(got[0]["consent_text_version_id"], gv.to_string());
    assert_eq!(got[0]["is_primary"], true);
    assert_eq!(got[0]["is_required"], true);
    assert_eq!(got[0]["status"], "granted");
    assert_eq!(got[0]["channel"], "patient_app");
    assert_eq!(got[0]["effective_from"], "2097-01-01T00:00:00Z");

    assert_eq!(got[1]["consent_item_id"], extra.to_string());
    assert_eq!(got[1]["status"], "withdrawn");
    assert_eq!(got[1]["channel"], "backoffice");
    assert_eq!(got[1]["is_primary"], false);

    assert_eq!(got[2]["consent_item_id"], SEED_ITEM);
    assert_eq!(got[2]["consent_text_version_id"], SEED_VERSION);
    assert_eq!(got[2]["consent_type"], "patient_data_processing");
    assert!(got[2]["care_recipient_id"].is_null());
    assert_eq!(got[2]["status"], "granted");
    assert!(!got[2]["label"].as_str().unwrap().is_empty());
    assert!(!got[2]["version_label"].as_str().unwrap().is_empty());

    // Waktu bukti = jam server database (trigger), format RFC 3339; ditarik lebih baru dari disetujui.
    let at =
        |v: &Value| OffsetDateTime::parse(v["recorded_at"].as_str().unwrap(), &Rfc3339).unwrap();
    assert!(at(&got[1]) >= at(&got[0]));
    assert!(at(&got[1]) >= at(&got[2]));
}

// trace: ADR-003 (query default memfilter data terhapus), US-1601 AC1
#[tokio::test]
async fn items_of_deleted_version_are_not_listed() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let child = new_family_member(&f.pool, p.account_id).await;
    // Versi belum terbit dan belum berlaku dapat dihapus lunak (kunci versi terbit dan berlaku tidak berlaku).
    let (gv, main, _) = guardian_version(&f.pool, false).await;
    f.record(pid, Some(child), gv, main, "granted", "patient_app")
        .await;
    let r = f.get(Some(&f.token(&p.subject))).await;
    assert_eq!(items(&r).len(), 1, "{}", r.body);

    sqlx::query(
        "UPDATE app.consent_text_version SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(gv)
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.get(Some(&f.token(&p.subject))).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"));
    assert!(items(&r).is_empty(), "{}", r.body);
}

// trace: KU-03 (isolasi data per pasien), ADR-012 butir 1, US-1601 AC1
#[tokio::test]
async fn other_patients_consents_are_never_visible() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let empty = new_patient(&f.pool).await;
    let (a_pid, b_pid) = (f.patient_id(&a).await, f.patient_id(&b).await);
    let a_child = new_family_member(&f.pool, a.account_id).await;
    let (seed_version, seed_item) = seed();
    let (gv, main, _) = guardian_version(&f.pool, true).await;

    f.record(
        a_pid,
        None,
        seed_version,
        seed_item,
        "granted",
        "patient_app",
    )
    .await;
    f.record(a_pid, Some(a_child), gv, main, "granted", "patient_app")
        .await;
    // B pernah menyetujui lalu menarik butir yang sama dengan A: status A tidak ikut berubah.
    f.record(
        b_pid,
        None,
        seed_version,
        seed_item,
        "granted",
        "patient_app",
    )
    .await;
    f.record(
        b_pid,
        None,
        seed_version,
        seed_item,
        "withdrawn",
        "patient_app",
    )
    .await;

    let ra = f.get(Some(&f.token(&a.subject))).await;
    let a_items = items(&ra);
    assert_eq!(a_items.len(), 2, "{}", ra.body);
    assert!(
        a_items.iter().all(|i| i["status"] == "granted"),
        "{}",
        ra.body
    );

    let rb = f.get(Some(&f.token(&b.subject))).await;
    let b_items = items(&rb);
    assert_eq!(b_items.len(), 1, "{}", rb.body);
    assert_eq!(b_items[0]["consent_item_id"], SEED_ITEM);
    assert_eq!(b_items[0]["status"], "withdrawn");
    assert!(!rb.body.contains(&a_child.to_string()));
    assert!(!rb.body.contains(&gv.to_string()));

    let re = f.get(Some(&f.token(&empty.subject))).await;
    assert_eq!((re.status, code(&re).as_str()), (200, "0000"));
    assert!(items(&re).is_empty(), "{}", re.body);
}

// trace: KU-03 (pertahanan berlapis: penerima layanan pasien lain), F1-T101 (bukti akun HR terpisah dari pasien)
#[tokio::test]
async fn rows_for_foreign_care_recipient_or_hr_account_are_never_listed() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let a_pid = f.patient_id(&a).await;
    let b_child = new_family_member(&f.pool, b.account_id).await;
    let (seed_version, seed_item) = seed();
    let (gv, main, _) = guardian_version(&f.pool, true).await;

    // Baris anomali: patient_id = A, tetapi penerima layanan milik B (pemilik akun dan anggota keluarga B).
    f.record(
        a_pid,
        Some(b.owner_care_recipient_id),
        seed_version,
        seed_item,
        "granted",
        "patient_app",
    )
    .await;
    f.record(a_pid, Some(b_child), gv, main, "granted", "patient_app")
        .await;
    // Bukti akun HR (subjek `account_id`, kanal corporate_portal) atas butir yang sama.
    sqlx::query(
        "INSERT INTO app.consent_record \
           (id, account_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
         VALUES ($1, $2, $3, $4, 'granted', 'corporate_portal', $5)",
    )
    .bind(new_id())
    .bind(a.account_id)
    .bind(seed_version)
    .bind(seed_item)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();

    let r = f.get(Some(&f.token(&a.subject))).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(items(&r).is_empty(), "{}", r.body);
    assert!(!r.body.contains(&b.owner_care_recipient_id.to_string()));
    assert!(!r.body.contains(&b_child.to_string()));

    // Bukti sah A sendiri tetap tampil di samping baris anomali.
    f.record(
        a_pid,
        None,
        seed_version,
        seed_item,
        "granted",
        "patient_app",
    )
    .await;
    let r = f.get(Some(&f.token(&a.subject))).await;
    let got = items(&r);
    assert_eq!(got.len(), 1, "{}", r.body);
    assert!(got[0]["care_recipient_id"].is_null());
}

// trace: ADR-011 butir 8 (realm lain 401), ADR-012 butir 1 (hanya akun pasien), KU-03
#[tokio::test]
async fn refuses_without_patient_token_or_patient_data() {
    let f = Fixture::new().await;
    let r = f.get(None).await;
    assert_eq!(r.status, 401);

    let (_, admin_sub) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let r = f.get(Some(&admin)).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // Akun pasien yang belum memiliki data pasien.
    let account = files::new_account(&f.pool).await;
    let subject: String = sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
        .bind(account)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let r = f.get(Some(&f.token(&subject))).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(r.json()["data"], serde_json::json!({}));
}
