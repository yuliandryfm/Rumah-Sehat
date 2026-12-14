//! Penarikan persetujuan pasien `POST /patient/v1/consents/withdrawals` (US-1601 AC2, AC4 bagian backend; T1 EP-16,
//! audit E-13) lewat HTTP sungguhan: router lengkap proses `api` (`build_router`) di atas PostgreSQL efemeral
//! `scripts/db-ephemeral.sh` (role runtime `rs_api`). Tanpa variabel database, test GAGAL.
//!
//! Skenario: butir tambahan ditarik = hanya butir itu, status akun tetap `normal` (AC4); butir utama ditarik =
//! `consent_withdrawn` beserta waktu perubahan, butir versi lain dengan tujuan sama ikut ditarik, E-13 per bukti dan
//! perubahan status lengkap (AC2); ulang = tanpa bukti/event baru (idempoten); status `restricted` tidak ditimpa;
//! negatif (TC-US-1601-6): tanpa konfirmasi, butir milik pasien lain, butir tak dikenal, jenis teks lain, isian rusak,
//! tanpa token, token realm admin, akun tanpa data pasien, semuanya tanpa efek.
//!
//! Versi uji berjenis `patient_data_processing` TIDAK diterbitkan (`published_at` kosong) dan berlaku 2097, sehingga
//! tidak pernah menjadi versi berlaku yang dibaca test berkas lain. Event audit dibaca dari outbox lewat role relai
//! dan disaring per objek/subjek milik test ini (test lain menulis outbox bersamaan).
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
use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request_json};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, new_admin, new_family_member, new_patient};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;
use tokio::net::TcpListener;

const T0: OffsetDateTime = datetime!(2027-03-01 03:00:00 UTC);
const PATH: &str = "/patient/v1/consents/withdrawals";
/// Versi dan butir utama draf hasil seed migrasi (`20261126200000_privacy_consent_text_draft_seed.sql`).
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";

struct Fixture {
    pool: PgPool,
    relay: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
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
        Self {
            pool,
            relay: relay_pool().await,
            addr,
            keys,
        }
    }

    fn token(&self, subject: &str) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, subject)
    }

    async fn post(&self, token: Option<&str>, body: &Value) -> Resp {
        let headers: Vec<String> = token
            .map(|t| vec![format!("Authorization: Bearer {t}")])
            .unwrap_or_default();
        let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
        request_json(self.addr, "POST", PATH, &refs, body).await
    }

    async fn patient_id(&self, p: &Patient) -> Uuid {
        sqlx::query_scalar("SELECT id FROM app.patient WHERE account_id = $1")
            .bind(p.account_id)
            .fetch_one(&self.pool)
            .await
            .unwrap()
    }

    /// Satu bukti persetujuan di transaksi sendiri (bukti berikutnya selalu lebih baru).
    async fn record(
        &self,
        patient_id: Uuid,
        care_recipient_id: Option<Uuid>,
        version_id: Uuid,
        item_id: Uuid,
        action: &str,
    ) {
        sqlx::query(
            "INSERT INTO app.consent_record \
               (id, patient_id, care_recipient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
             VALUES ($1, $2, $3, $4, $5, $6, 'patient_app', $7)",
        )
        .bind(new_id())
        .bind(patient_id)
        .bind(care_recipient_id)
        .bind(version_id)
        .bind(item_id)
        .bind(action)
        .bind(new_id())
        .execute(&self.pool)
        .await
        .unwrap();
    }

    /// Bukti pasien (butir, aksi, kanal), urut waktu.
    async fn records(&self, patient_id: Uuid) -> Vec<(Uuid, String, String)> {
        sqlx::query_as(
            "SELECT consent_item_id, action, channel FROM app.consent_record \
             WHERE patient_id = $1 ORDER BY created_at, id",
        )
        .bind(patient_id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    async fn status(&self, patient_id: Uuid) -> (String, Option<OffsetDateTime>) {
        sqlx::query_as(
            "SELECT processing_status, processing_status_changed_at FROM app.patient WHERE id = $1",
        )
        .bind(patient_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Payload outbox E-13 dengan subjek `subject` (penerima layanan pemilik akun milik test ini; tidak direlai).
    async fn e13(&self, subject: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'event_code' = 'e_13' \
               AND payload -> 'subjects' @> jsonb_build_array(jsonb_build_object('subject_id', $1::text)) \
             ORDER BY occurred_at, id",
        )
        .bind(subject.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

/// Versi uji `consent_type` tidak terbit (berlaku 2097) dengan butir `(kode, utama)`; mengembalikan (versi, butir...).
async fn version(pool: &PgPool, consent_type: &str, items: &[(&str, bool)]) -> (Uuid, Vec<Uuid>) {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from) \
         VALUES ($1, $2, $3, 'isi sintetis', $4)",
    )
    .bind(id)
    .bind(consent_type)
    .bind(format!("uji-{}", id.simple()))
    .bind(datetime!(2097-01-01 00:00:00 UTC))
    .execute(pool)
    .await
    .unwrap();
    let mut ids = Vec::new();
    for (n, (code, primary)) in items.iter().enumerate() {
        let item = new_id();
        sqlx::query(
            "INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, sort_order) \
             VALUES ($1, $2, $3, 'Butir sintetis', $4, $4, $5)",
        )
        .bind(item)
        .bind(id)
        .bind(code)
        .bind(primary)
        .bind(i16::try_from(n).unwrap() + 1)
        .execute(pool)
        .await
        .unwrap();
        ids.push(item);
    }
    (id, ids)
}

fn seed() -> (Uuid, Uuid) {
    (
        Uuid::parse_str(SEED_VERSION).unwrap(),
        Uuid::parse_str(SEED_ITEM).unwrap(),
    )
}

fn body(items: &[Uuid], confirmed: bool) -> Value {
    json!({ "consent_item_ids": items.iter().map(Uuid::to_string).collect::<Vec<_>>(), "confirmed": confirmed })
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
        .map(|e| {
            (
                e["field"].as_str().unwrap_or_default().to_string(),
                e["code"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

fn withdrawn_ids(r: &Resp) -> Vec<String> {
    let mut v: Vec<String> = r.json()["data"]["withdrawn_consent_item_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s.as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

// trace: TC-US-1601-5, US-1601 AC4 (butir tambahan: hanya tujuan itu berhenti, layanan lain tetap), E-13
#[tokio::test]
async fn withdrawing_an_additional_item_stops_only_that_purpose() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let (seed_version, seed_item) = seed();
    let (v, ids) = version(
        &f.pool,
        "patient_data_processing",
        &[("uji_tambahan", false)],
    )
    .await;
    let extra = ids[0];
    f.record(pid, None, seed_version, seed_item, "granted")
        .await;
    f.record(pid, None, v, extra, "granted").await;

    let r = f
        .post(Some(&f.token(&p.subject)), &body(&[extra], true))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_envelope("POST", "/patient/v1/consents/withdrawals", &r);
    common::assert_sukses("POST", "/patient/v1/consents/withdrawals");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["withdrawn_consent_item_ids"], json!([extra.to_string()]));
    assert_eq!(d["newly_recorded_count"], 1);
    assert_eq!(d["processing_status"], "normal");

    // Butir utama tetap disetujui; status akun tidak berubah.
    let recs = f.records(pid).await;
    assert_eq!(recs.len(), 3);
    assert_eq!(
        recs[2],
        (extra, "withdrawn".to_string(), "patient_app".to_string())
    );
    assert_eq!(f.status(pid).await, ("normal".to_string(), None));

    let events = f.e13(p.owner_care_recipient_id).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_event_complete(&events[0], "e_13");
    assert_eq!(events[0]["action_name"], "consent_withdrawn");
    assert_eq!(events[0]["actor_account_id"], p.account_id.to_string());
}

// trace: TC-US-1601-2, US-1601 AC2 (butir utama = "Persetujuan ditarik", seketika <= 3 x 24 jam UP-54), E-13; idempoten
#[tokio::test]
async fn withdrawing_the_primary_item_marks_the_account_and_repeat_writes_nothing() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let (seed_version, seed_item) = seed();
    // Versi lain dengan tujuan yang sama (`data_processing`) juga disetujui: ikut ditarik.
    let (v, ids) = version(
        &f.pool,
        "patient_data_processing",
        &[("data_processing", true), ("uji_tambahan", false)],
    )
    .await;
    let (newer_primary, extra) = (ids[0], ids[1]);
    f.record(pid, None, seed_version, seed_item, "granted")
        .await;
    f.record(pid, None, v, newer_primary, "granted").await;
    f.record(pid, None, v, extra, "granted").await;

    let t = f.token(&p.subject);
    let r = f.post(Some(&t), &body(&[seed_item], true)).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    let mut expected = vec![seed_item.to_string(), newer_primary.to_string()];
    expected.sort();
    assert_eq!(withdrawn_ids(&r), expected);
    assert_eq!(r.json()["data"]["newly_recorded_count"], 2);
    assert_eq!(r.json()["data"]["processing_status"], "consent_withdrawn");

    let (status, changed_at) = f.status(pid).await;
    assert_eq!(status, "consent_withdrawn");
    assert_eq!(changed_at, Some(T0));
    // Butir tambahan tidak ikut ditarik.
    let recs = f.records(pid).await;
    let withdrawn: Vec<Uuid> = recs
        .iter()
        .filter(|r| r.1 == "withdrawn")
        .map(|r| r.0)
        .collect();
    assert_eq!(withdrawn.len(), 2);
    assert!(!withdrawn.contains(&extra));

    let events = f.e13(p.owner_care_recipient_id).await;
    assert_eq!(events.len(), 3, "{events:?}");
    for e in &events {
        assert_event_complete(e, "e_13");
        assert_eq!(e["outcome"], "success");
    }
    let status_events: Vec<&Value> = events
        .iter()
        .filter(|e| e["action_name"] == "processing_status_changed")
        .collect();
    assert_eq!(status_events.len(), 1, "{events:?}");
    assert_eq!(status_events[0]["object_type"], "patient");
    assert_eq!(status_events[0]["object_id"], pid.to_string());
    assert!(
        status_events[0].to_string().contains("consent_withdrawn"),
        "{}",
        status_events[0]
    );

    // Ulang: 200, tanpa bukti dan event baru.
    let r = f.post(Some(&t), &body(&[newer_primary], true)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["newly_recorded_count"], 0);
    assert_eq!(r.json()["data"]["processing_status"], "consent_withdrawn");
    assert_eq!(withdrawn_ids(&r), expected);
    assert_eq!(f.records(pid).await.len(), recs.len());
    assert_eq!(f.e13(p.owner_care_recipient_id).await.len(), 3);

    // Pasien tetap dapat melihat daftar persetujuannya (riwayat dan status).
    let r = common::request(
        f.addr,
        "GET",
        "/patient/v1/consents",
        &[&format!("Authorization: Bearer {t}")],
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let seed_row = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["consent_item_id"] == SEED_ITEM)
        .cloned()
        .unwrap();
    assert_eq!(seed_row["status"], "withdrawn");
}

// trace: US-1603 AC6 (status "Pemrosesan dibatasi" tidak ditimpa penarikan), US-1601 AC2
#[tokio::test]
async fn restricted_account_stays_restricted_when_primary_is_withdrawn() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let (seed_version, seed_item) = seed();
    f.record(pid, None, seed_version, seed_item, "granted")
        .await;
    sqlx::query(
        "UPDATE app.patient SET processing_status = 'restricted', processing_status_changed_at = $2 WHERE id = $1",
    )
    .bind(pid)
    .bind(datetime!(2027-02-01 00:00:00 UTC))
    .execute(&f.pool)
    .await
    .unwrap();

    let r = f
        .post(Some(&f.token(&p.subject)), &body(&[seed_item], true))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["processing_status"], "restricted");
    assert_eq!(r.json()["data"]["newly_recorded_count"], 1);
    assert_eq!(
        f.status(pid).await,
        (
            "restricted".to_string(),
            Some(datetime!(2027-02-01 00:00:00 UTC))
        )
    );
    let events = f.e13(p.owner_care_recipient_id).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_eq!(events[0]["action_name"], "consent_withdrawn");
}

// trace: TC-US-1601-6 (tanpa konfirmasi atau oleh pasien lain ditolak), KU-03, ADR-011 butir 8, ADR-012 butir 1
#[tokio::test]
async fn invalid_unconfirmed_foreign_and_unauthenticated_withdrawals_change_nothing() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let (a_pid, b_pid) = (f.patient_id(&a).await, f.patient_id(&b).await);
    let (seed_version, seed_item) = seed();
    let (gv, gids) = version(&f.pool, "guardian_consent", &[("uji_wali", true)]).await;
    let (bv, bids) = version(&f.pool, "patient_data_processing", &[("uji_b", false)]).await;
    let child = new_family_member(&f.pool, a.account_id).await;
    f.record(a_pid, None, seed_version, seed_item, "granted")
        .await;
    f.record(a_pid, Some(child), gv, gids[0], "granted").await;
    f.record(b_pid, None, bv, bids[0], "granted").await;
    let ta = f.token(&a.subject);

    // Tanpa konfirmasi.
    let r = f.post(Some(&ta), &body(&[seed_item], false)).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [("confirmed".to_string(), "confirmation_required".to_string())]
    );
    common::assert_gagal("POST", "/patient/v1/consents/withdrawals");
    // Butir milik pasien B, butir tak dikenal, dan persetujuan wali (jenis teks lain): jawaban sama.
    for item in [bids[0], new_id(), gids[0]] {
        let r = f.post(Some(&ta), &body(&[seed_item, item], true)).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
        assert_eq!(
            field_codes(&r),
            [(
                "consent_item_ids".to_string(),
                "not_withdrawable".to_string()
            )]
        );
    }
    // Isian rusak.
    for bad in [
        json!({ "consent_item_ids": [], "confirmed": true }),
        json!({ "consent_item_ids": ["bukan-uuid"], "confirmed": true }),
        json!({ "consent_item_ids": [SEED_ITEM] }),
        json!({ "consent_item_ids": [SEED_ITEM], "confirmed": true, "lain": 1 }),
    ] {
        let r = f.post(Some(&ta), &bad).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    }
    let too_many: Vec<Uuid> = (0..21).map(|_| new_id()).collect();
    let r = f.post(Some(&ta), &body(&too_many, true)).await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Tanpa token dan token realm admin.
    let r = f.post(None, &body(&[seed_item], true)).await;
    assert_eq!(r.status, 401);
    let (_, admin_sub) = new_admin(&f.pool, &[authz::AdminSubRole::SuperAdmin]).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let r = f.post(Some(&admin), &body(&[seed_item], true)).await;
    assert_eq!(r.status, 401, "{}", r.body);
    // Akun pasien tanpa data pasien.
    let account = files::new_account(&f.pool).await;
    let subject: String = sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
        .bind(account)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let r = f
        .post(Some(&f.token(&subject)), &body(&[seed_item], true))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);

    // Tanpa efek: tidak ada bukti penarikan, status tetap, tanpa event.
    for pid in [a_pid, b_pid] {
        assert!(
            f.records(pid).await.iter().all(|r| r.1 == "granted"),
            "{pid}"
        );
        assert_eq!(f.status(pid).await.0, "normal");
    }
    assert!(f.e13(a.owner_care_recipient_id).await.is_empty());
    assert!(f.e13(b.owner_care_recipient_id).await.is_empty());
}

// trace: US-1601 AC2 (pasien berstatus "Persetujuan ditarik" dapat memberi persetujuan kembali), US-104 AC4, E-13
#[tokio::test]
async fn regranting_the_primary_item_ends_consent_withdrawn() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let pid = f.patient_id(&p).await;
    let (seed_version, seed_item) = seed();
    f.record(pid, None, seed_version, seed_item, "granted")
        .await;
    let t = f.token(&p.subject);
    let r = f.post(Some(&t), &body(&[seed_item], true)).await;
    assert_eq!(r.json()["data"]["processing_status"], "consent_withdrawn");

    // Versi teks yang berlaku saat ini (dapat berbeda dari seed bila test lain menerbitkan versi baru).
    let text = common::request(f.addr, "GET", "/patient/v1/consent-texts/current", &[]).await;
    assert_eq!(text.status, 200, "{}", text.body);
    let version = text.json()["data"]["consent_text_version_id"].clone();
    let items: Vec<Value> = text.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["consent_item_id"].clone())
        .collect();
    let r = request_json(
        f.addr,
        "POST",
        "/patient/v1/consents",
        &[&format!("Authorization: Bearer {t}")],
        &json!({ "consent_text_version_id": version, "accepted_consent_item_ids": items }),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (status, changed_at) = f.status(pid).await;
    assert_eq!(status, "normal");
    assert_eq!(changed_at, Some(T0));
    let events = f.e13(p.owner_care_recipient_id).await;
    let status_events: Vec<&Value> = events
        .iter()
        .filter(|e| e["action_name"] == "processing_status_changed")
        .collect();
    assert_eq!(status_events.len(), 2, "{events:?}");
    assert_event_complete(status_events[1], "e_13");
    assert!(
        status_events[1]["after_values"]
            .to_string()
            .contains("normal"),
        "{}",
        status_events[1]
    );
}
