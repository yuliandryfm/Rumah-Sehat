//! Keadaan persetujuan pasien `GET /patient/v1/consent-status` dan teks versi terjadwal berikutnya
//! `GET /patient/v1/consent-texts/upcoming` (US-104 AC4 bagian pemberitahuan versi baru, TD-709; T1 persetujuan
//! EP-16) lewat HTTP sungguhan: router lengkap proses `api` (validator token realm uji, resolver akun dan penjaga
//! sesi di atas PostgreSQL), PostgreSQL efemeral (role runtime `rs_app`).
//!
//! Skenario: versi berlaku + versi terjadwal berikutnya beserta tanggal berlakunya; "sudah disetujui" hanya bila
//! bukti terakhir setiap butir wajib di tingkat pasien `granted` (butir opsional, bukti untuk penerima layanan lain,
//! bukti pasien lain, dan bukti yang ditarik tidak dihitung); versi terjadwal menjadi berlaku tepat pada
//! `effective_from` (jam aplikasi); status pemrosesan "Persetujuan ditarik"/"Pemrosesan dibatasi"; tanpa versi
//! terjadwal = `upcoming_version` null dan teks `404 3001`; versi belum terbit dan terhapus tidak diumumkan; versi
//! terjadwal draf disembunyikan di production; akun tanpa data pasien `404 3001`; tanpa token, realm lain, akun
//! nonaktif `401`. Endpoint hanya baca: tanpa tulisan dan tanpa event audit.
//!
//! Versi uji memakai `effective_from` tahun 2301-2999 (jam aplikasi tetap) supaya tidak berlaku bagi test berkas
//! lain (jam sistem atau tahun 2090-2099). Tanpa `RS_TEST_DB_*` test GAGAL.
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
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;

const STATUS: &str = "/patient/v1/consent-status";
const UPCOMING: &str = "/patient/v1/consent-texts/upcoming";

/// Versi uji per test berbeda tahun; dijalankan berurutan supaya jam tetap satu test tidak bertabrakan.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
    clock: Arc<FixedClock>,
}

impl Fixture {
    async fn new(production: bool) -> Self {
        let pool = files::app_pool().await;
        let clock = Arc::new(FixedClock::new(SystemClock.now()));
        let keys = TestKeys::generate();
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: clock.clone(),
                identity: common::unused_identity_services(
                    pool.clone(),
                    Arc::new(common::unused_file_storage()),
                ),
                files: Arc::new(common::unused_file_storage()),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        let state = if production {
            state.reject_consent_drafts()
        } else {
            state
        };
        // Token ditandatangani dan diperiksa dengan jam sistem; jam aplikasi (pemilihan versi) diatur test.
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
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        Self {
            pool,
            addr,
            keys,
            clock,
        }
    }

    fn token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn get(&self, path: &str, token: Option<&str>) -> Resp {
        let headers: Vec<String> = token
            .map(|t| vec![format!("Authorization: Bearer {t}")])
            .unwrap_or_default();
        let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
        request(self.addr, "GET", path, &refs).await
    }

    async fn status(&self, p: &Patient) -> Value {
        let r = self.get(STATUS, Some(&self.token(p))).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r.json()["data"].clone()
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

async fn patient_id(pool: &PgPool, account_id: Uuid) -> Uuid {
    sqlx::query_scalar!(
        "SELECT id FROM app.patient WHERE account_id = $1",
        account_id
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

struct Version {
    id: Uuid,
    label: String,
    required: Uuid,
    optional: Uuid,
}

/// Versi uji dengan butir wajib `data_processing` dan butir opsional `marketing`; `publish` mengisi `published_at`
/// (role `rs_app`: INSERT versi belum terbit dan butir, lalu UPDATE `published_at`). `draft` memberi penanda draf.
async fn insert_version(
    pool: &PgPool,
    effective_from: OffsetDateTime,
    publish: bool,
    draft: bool,
) -> Version {
    let id = new_id();
    let sections: Vec<_> = rs_backend::modules::privacy::api::REQUIRED_SECTIONS
        .iter()
        .map(|c| json!({"code": c, "title": format!("Judul {c}"), "body": "Isi sintetis"}))
        .collect();
    let mut content = json!({
        "format": "rs-consent-text/1",
        "sections": sections,
        "contact": {"title": "Kontak", "body": "Kontak sintetis"},
    });
    if draft {
        content["draft_notice"] = json!("Draf sintetis");
    }
    let label = format!("uji-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from) \
         VALUES ($1, 'patient_data_processing', $2, $3, $4)",
        id,
        label,
        content.to_string(),
        effective_from,
    )
    .execute(pool)
    .await
    .unwrap();
    let (required, optional) = (new_id(), new_id());
    for (item, code, req, order) in [
        (required, "data_processing", true, 1_i16),
        (optional, "marketing", false, 2_i16),
    ] {
        sqlx::query!(
            "INSERT INTO app.consent_item (id, consent_text_version_id, item_code, label, is_primary, is_required, sort_order) \
             VALUES ($1, $2, $3, 'Butir sintetis', $4, $4, $5)",
            item,
            id,
            code,
            req,
            order,
        )
        .execute(pool)
        .await
        .unwrap();
    }
    if publish {
        sqlx::query!(
            "UPDATE app.consent_text_version SET published_at = $2, updated_at = $2 WHERE id = $1",
            id,
            effective_from - time::Duration::days(30),
        )
        .execute(pool)
        .await
        .unwrap();
    }
    Version {
        id,
        label,
        required,
        optional,
    }
}

/// Bukti persetujuan langsung (role `rs_app`: INSERT saja, ADR-004); `care_recipient_id` terisi = bukti untuk
/// penerima layanan, bukan tingkat pasien.
async fn record(
    pool: &PgPool,
    patient_id: Uuid,
    care_recipient_id: Option<Uuid>,
    version: Uuid,
    item: Uuid,
    action: &str,
) {
    sqlx::query!(
        "INSERT INTO app.consent_record \
           (id, patient_id, care_recipient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6, 'patient_app', $7)",
        new_id(),
        patient_id,
        care_recipient_id,
        version,
        item,
        action,
        new_id(),
    )
    .execute(pool)
    .await
    .unwrap();
}

/// Jumlah bukti persetujuan dan baris outbox audit: endpoint hanya baca tidak boleh menambahnya.
async fn writes(pool: &PgPool) -> (i64, i64) {
    use sqlx::Connection;
    let consent = sqlx::query_scalar!(r#"SELECT count(*) AS "n!" FROM app.consent_record"#)
        .fetch_one(pool)
        .await
        .unwrap();
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .expect("RS_TEST_DB_RELAY_URL: jalankan lewat scripts/db-ephemeral.sh");
    let mut conn = sqlx::PgConnection::connect(url.expose()).await.unwrap();
    let outbox = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.audit_outbox WHERE payload->>'event_code' = 'e_13'"#
    )
    .fetch_one(&mut conn)
    .await
    .unwrap();
    (consent, outbox)
}

fn summary(v: &Version, effective: &str) -> Value {
    json!({
        "consent_text_version_id": v.id.to_string(),
        "version_label": v.label,
        "effective_from": effective,
    })
}

// trace: US-104 AC4 (pemberitahuan versi baru beserta tanggal berlakunya sebelum tanggal itu; setelah berlaku,
// setujui versi baru), US-104 AC5 (butir wajib), KU-03 (bukti pasien lain tidak dihitung)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_reports_current_acceptance_and_upcoming_version_for_the_caller_only() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let v1 = insert_version(&f.pool, datetime!(2301-01-01 00:00:00 UTC), true, false).await;
    let v2 = insert_version(&f.pool, datetime!(2302-01-01 00:00:00 UTC), true, false).await;
    f.clock.set(datetime!(2301-06-01 00:00:00 UTC));
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let (pa, pb) = (
        patient_id(&f.pool, a.account_id).await,
        patient_id(&f.pool, b.account_id).await,
    );

    let before = writes(&f.pool).await;
    let d = f.status(&a).await;
    assert_eq!(
        d,
        json!({
            "processing_status": "normal",
            "current_version": summary(&v1, "2301-01-01T00:00:00Z"),
            "current_version_accepted": false,
            "upcoming_version": summary(&v2, "2302-01-01T00:00:00Z"),
        })
    );
    assert_eq!(writes(&f.pool).await, before, "hanya baca");
    common::assert_sukses("GET", "/patient/v1/consent-status");

    // Persetujuan pasien lain, butir opsional saja, dan bukti untuk penerima layanan (bukan tingkat pasien) tidak
    // membuat versi berlaku "sudah disetujui".
    record(&f.pool, pb, None, v1.id, v1.required, "granted").await;
    record(&f.pool, pa, None, v1.id, v1.optional, "granted").await;
    record(
        &f.pool,
        pa,
        Some(a.owner_care_recipient_id),
        v1.id,
        v1.required,
        "granted",
    )
    .await;
    assert_eq!(f.status(&a).await["current_version_accepted"], false);
    assert_eq!(f.status(&b).await["current_version_accepted"], true);
    // Butir wajib di tingkat pasien: disetujui; ditarik: tidak lagi; disetujui kembali: ya.
    record(&f.pool, pa, None, v1.id, v1.required, "granted").await;
    assert_eq!(f.status(&a).await["current_version_accepted"], true);
    record(&f.pool, pa, None, v1.id, v1.required, "withdrawn").await;
    assert_eq!(f.status(&a).await["current_version_accepted"], false);
    record(&f.pool, pa, None, v1.id, v1.required, "granted").await;
    assert_eq!(f.status(&a).await["current_version_accepted"], true);

    // Teks lengkap versi terjadwal untuk "Baca perubahan".
    let r = f.get(UPCOMING, Some(&f.token(&a))).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let t = &r.json()["data"];
    assert_eq!(t["consent_text_version_id"], v2.id.to_string());
    assert_eq!(t["effective_from"], "2302-01-01T00:00:00Z");
    assert_eq!(t["sections"].as_array().unwrap().len(), 7);
    let items: Vec<&str> = t["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["consent_item_id"].as_str().unwrap())
        .collect();
    assert_eq!(items, [v2.required.to_string(), v2.optional.to_string()]);
    common::assert_sukses("GET", "/patient/v1/consent-texts/upcoming");

    // Sedetik sebelum tanggal berlaku: masih terjadwal. Tepat pada tanggal berlaku: versi baru berlaku dan belum
    // disetujui (persetujuan versi lama tidak terbawa).
    f.clock.set(datetime!(2301-12-31 23:59:59 UTC));
    let d = f.status(&a).await;
    assert_eq!(
        d["current_version"]["consent_text_version_id"],
        v1.id.to_string()
    );
    assert_eq!(
        d["upcoming_version"]["consent_text_version_id"],
        v2.id.to_string()
    );
    f.clock.set(datetime!(2302-01-01 00:00:00 UTC));
    let d = f.status(&a).await;
    assert_eq!(d["current_version"], summary(&v2, "2302-01-01T00:00:00Z"));
    assert_eq!(d["current_version_accepted"], false);
    assert_ne!(
        d["upcoming_version"]["consent_text_version_id"],
        v2.id.to_string()
    );
}

// trace: US-1601 AC2 ("Persetujuan ditarik"), US-1603 AC6 ("Pemrosesan dibatasi"), TD-709 (status pemrosesan untuk
// aplikasi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_reports_processing_status() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let _v = insert_version(&f.pool, datetime!(2311-01-01 00:00:00 UTC), true, false).await;
    f.clock.set(datetime!(2311-01-02 00:00:00 UTC));
    let p = new_patient(&f.pool).await;
    for s in ["consent_withdrawn", "restricted", "normal"] {
        sqlx::query!(
            "UPDATE app.patient SET processing_status = $2, processing_status_changed_at = now(), updated_at = now() \
             WHERE account_id = $1",
            p.account_id,
            s,
        )
        .execute(&f.pool)
        .await
        .unwrap();
        assert_eq!(f.status(&p).await["processing_status"], s);
    }
}

// trace: US-104 AC4, AC3 (hanya versi terbit dan belum terhapus yang diumumkan; tanpa versi terjadwal = null dan
// 404 3001), KEPUTUSAN-289 (teks draf tidak disajikan di production)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpublished_deleted_and_production_draft_versions_are_not_announced() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let current = insert_version(&f.pool, datetime!(2990-01-01 00:00:00 UTC), true, false).await;
    // Belum terbit dan terhapus: tidak pernah diumumkan.
    let _unpublished =
        insert_version(&f.pool, datetime!(2995-01-01 00:00:00 UTC), false, false).await;
    let deleted = insert_version(&f.pool, datetime!(2996-01-01 00:00:00 UTC), false, false).await;
    sqlx::query!(
        "UPDATE app.consent_text_version SET deleted_at = now(), deleted_by = NULL, delete_reason = 'uji', \
           published_at = now(), updated_at = now() WHERE id = $1",
        deleted.id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    f.clock.set(datetime!(2990-06-01 00:00:00 UTC));
    let p = new_patient(&f.pool).await;
    let d = f.status(&p).await;
    assert_eq!(
        d["current_version"]["consent_text_version_id"],
        current.id.to_string()
    );
    assert_eq!(d["upcoming_version"], Value::Null);
    let r = f.get(UPCOMING, Some(&f.token(&p))).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/consent-texts/upcoming");

    // Versi terjadwal draf: diumumkan di non-production, disembunyikan di production.
    let draft = insert_version(&f.pool, datetime!(2998-01-01 00:00:00 UTC), true, true).await;
    let d = f.status(&p).await;
    assert_eq!(
        d["upcoming_version"]["consent_text_version_id"],
        draft.id.to_string()
    );
    let prod = Fixture::new(true).await;
    prod.clock.set(datetime!(2990-06-01 00:00:00 UTC));
    let d = prod.status(&p).await;
    assert_eq!(
        d["current_version"]["consent_text_version_id"],
        current.id.to_string()
    );
    assert_eq!(d["upcoming_version"], Value::Null);
    let r = prod.get(UPCOMING, Some(&prod.token(&p))).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
}

// trace: coding-standards §7.3 (penolakan: tanpa token, realm lain, akun nonaktif; akun tanpa data pasien 404
// 3001 identik), US-104 AC1 (tanpa versi berlaku = 503)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_realm_inactive_and_non_patient_are_rejected() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let p = new_patient(&f.pool).await;
    for path in [STATUS, UPCOMING] {
        let r = f.get(path, None).await;
        assert_eq!(r.status, 401, "{path} {}", r.body);
    }
    let (_admin, admin_sub) = identity_support::new_admin(&f.pool, &authz::AdminSubRole::ALL).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let wrong_aud = common::token(&f.keys.pasien, PASIEN_ISS, ADMIN_AUD, &p.subject);
    for path in [STATUS, UPCOMING] {
        let r = f.get(path, Some(&admin)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (401, "2001"),
            "{path} {}",
            r.body
        );
        let r = f.get(path, Some(&wrong_aud)).await;
        assert_eq!(r.status, 401, "{path} {}", r.body);
    }

    let inactive = new_patient(&f.pool).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        inactive.account_id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.get(STATUS, Some(&f.token(&inactive))).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2004"), "{}", r.body);

    // Akun pasien tanpa data pasien: 404 3001.
    let bare = files::new_account(&f.pool).await;
    let bare_sub: String = sqlx::query_scalar!(
        r#"SELECT idp_subject AS "s!" FROM app.account WHERE id = $1"#,
        bare
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let bare_token = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, &bare_sub);
    let r = f.get(STATUS, Some(&bare_token)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/consent-status");

    // Jam aplikasi sebelum versi seed mana pun berlaku: tidak ada versi berlaku = 503.
    f.clock.set(datetime!(2000-01-01 00:00:00 UTC));
    let r = f.get(STATUS, Some(&f.token(&p))).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
}
