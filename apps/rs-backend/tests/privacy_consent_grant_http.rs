//! Persetujuan ulang pasien atas versi teks yang berlaku `POST /patient/v1/consents` (US-104 AC4, TD-689; T1
//! persetujuan EP-16) lewat HTTP sungguhan: router lengkap proses `api` (validator token realm uji, resolver akun
//! dan penjaga sesi di atas PostgreSQL), PostgreSQL efemeral (role runtime `rs_app`).
//!
//! Skenario: bukti per butir + E-13 lengkap; idempoten per butir/versi (ulang = tanpa tulisan dan tanpa event);
//! versi baru wajib disetujui lagi dan versi lama/butir asing ditolak `3104` tanpa efek; butir wajib tidak dipilih
//! `422`; isian tidak sah `422`; dua permintaan paralel menulis satu bukti per butir; bukti hanya milik pasien
//! pemanggil; akun tanpa data pasien `404`; tanpa token, token realm lain, akun nonaktif, sesi dicabut `401`; teks
//! draf di production `503`.
//!
//! Versi uji memakai `effective_from` 2097-2099 (jam aplikasi tetap) supaya tidak berlaku bagi test berkas lain
//! yang memakai jam sistem atau tahun 2090-2096 (`privacy_consent_text.rs`). Tanpa `RS_TEST_DB_*` test GAGAL.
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
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, audit_events, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::identity::api::{AccountDirectory, RevocationReason};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;

const PATH: &str = "/patient/v1/consents";
const SEED_VERSION: &str = "01a2008d-7400-7000-8000-000000000a49";
const SEED_ITEM: &str = "01a2008d-7400-7000-8000-000000000a4a";

/// Versi uji per test berbeda tahun; dijalankan berurutan supaya jam tetap satu test tidak bertabrakan.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
    clock: Arc<FixedClock>,
    directory: Arc<AccountDirectory>,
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
        let app = build_router(state, auth, directory.clone(), directory.clone(), denials).unwrap();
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
            directory,
        }
    }

    fn token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn post(&self, token: Option<&str>, body: &Value) -> Resp {
        let headers: Vec<String> = token
            .map(|t| vec![format!("Authorization: Bearer {t}")])
            .unwrap_or_default();
        let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
        request_json(self.addr, "POST", PATH, &refs, body).await
    }
}

fn body(version: &str, items: &[&str]) -> Value {
    json!({ "consent_text_version_id": version, "accepted_consent_item_ids": items })
}

fn rc(r: &Resp) -> String {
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

async fn patient_id(pool: &PgPool, account_id: Uuid) -> Uuid {
    sqlx::query_scalar!(
        "SELECT id FROM app.patient WHERE account_id = $1",
        account_id
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Bukti `granted` pasien akun `account_id`: (versi, butir), urut waktu.
async fn records(pool: &PgPool, account_id: Uuid) -> Vec<(Uuid, Uuid, String)> {
    sqlx::query!(
        "SELECT r.consent_text_version_id, r.consent_item_id, r.channel FROM app.consent_record r \
           JOIN app.patient p ON p.id = r.patient_id \
          WHERE p.account_id = $1 AND r.action = 'granted' ORDER BY r.created_at, r.id",
        account_id
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.consent_text_version_id, r.consent_item_id, r.channel))
    .collect()
}

/// Jumlah event E-13 yang belum direlai (pembanding sebelum/sesudah; event lain, mis. E-05 penolakan, diabaikan).
/// Dibaca lewat role relai (`rs_app` tidak boleh membaca outbox).
async fn outbox_count(_app: &PgPool) -> i64 {
    use sqlx::Connection;
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .expect("RS_TEST_DB_RELAY_URL: jalankan lewat scripts/db-ephemeral.sh");
    let mut conn = sqlx::PgConnection::connect(url.expose()).await.unwrap();
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.audit_outbox WHERE payload->>'event_code' = 'e_13'"#
    )
    .fetch_one(&mut conn)
    .await
    .unwrap()
}

/// Versi uji terbit dengan butir wajib `data_processing` dan butir opsional `marketing` (role `rs_app`: INSERT
/// versi belum terbit dan butir, lalu UPDATE `published_at`). Mengembalikan (versi, butir wajib, butir opsional).
async fn publish_version(pool: &PgPool, effective_from: OffsetDateTime) -> (Uuid, Uuid, Uuid) {
    let id = new_id();
    let sections: Vec<_> = rs_backend::modules::privacy::api::REQUIRED_SECTIONS
        .iter()
        .map(|c| json!({"code": c, "title": format!("Judul {c}"), "body": "Isi sintetis"}))
        .collect();
    let content = json!({
        "format": "rs-consent-text/1",
        "sections": sections,
        "contact": {"title": "Kontak", "body": "Kontak sintetis"},
    })
    .to_string();
    sqlx::query!(
        "INSERT INTO app.consent_text_version (id, consent_type, version_label, content, effective_from) \
         VALUES ($1, 'patient_data_processing', $2, $3, $4)",
        id,
        format!("uji-{}", id.simple()),
        content,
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
    sqlx::query!(
        "UPDATE app.consent_text_version SET published_at = $2, updated_at = $2 WHERE id = $1",
        id,
        effective_from - time::Duration::days(1),
    )
    .execute(pool)
    .await
    .unwrap();
    (id, required, optional)
}

// trace: US-104 AC4, AC2 (bukti versi, butir, waktu, kanal; E-13), TD-689 (idempoten per butir/versi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_consents_to_current_version_once_with_e13_and_repeat_writes_nothing() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p);

    let r = f.post(Some(&t), &body(SEED_VERSION, &[SEED_ITEM])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(d["consent_text_version_id"], SEED_VERSION);
    assert_eq!(d["granted_consent_item_ids"], json!([SEED_ITEM]));
    assert_eq!(d["newly_recorded_count"], 1);
    let seed_version: Uuid = SEED_VERSION.parse().unwrap();
    let seed_item: Uuid = SEED_ITEM.parse().unwrap();
    assert_eq!(
        records(&f.pool, p.account_id).await,
        [(seed_version, seed_item, "patient_app".to_string())]
    );
    // E-13 lengkap (PRD §7.2) dan tanpa data terlarang, subjek = penerima layanan pemilik akun.
    let events = audit_events("e_13", p.owner_care_recipient_id).await;
    let granted: Vec<_> = events
        .iter()
        .filter(|e| e.event.body.action_name == "consent_granted")
        .collect();
    assert_eq!(granted.len(), 1, "{events:?}");
    assert_eq!(granted[0].event.body.actor_account_id, Some(p.account_id));
    assert_eq!(granted[0].event.body.outcome, "success");
    assert!(granted[0].event.body.source_ip.is_some());

    // Ulang (termasuk butir ganda di isian): 200, tanpa bukti dan event baru.
    let before = outbox_count(&f.pool).await;
    let r = f
        .post(Some(&t), &body(SEED_VERSION, &[SEED_ITEM, SEED_ITEM]))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["newly_recorded_count"], 0);
    assert_eq!(
        r.json()["data"]["granted_consent_item_ids"],
        json!([SEED_ITEM])
    );
    assert_eq!(records(&f.pool, p.account_id).await.len(), 1);
    assert_eq!(outbox_count(&f.pool).await, before);
    common::assert_sukses("POST", "/patient/v1/consents");
}

// trace: US-104 AC4 (versi baru wajib disetujui lagi), AC3 (versi lama/butir asing = muat ulang, 3104), AC5
// (butir wajib tidak dipilih ditolak)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_version_needs_fresh_consent_and_stale_or_incomplete_selection_changes_nothing() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p);
    // Persetujuan versi seed saat ini.
    let r = f.post(Some(&t), &body(SEED_VERSION, &[SEED_ITEM])).await;
    assert_eq!(r.status, 200, "{}", r.body);

    let effective = datetime!(2097-01-01 00:00:00 UTC);
    let (v, required, optional) = publish_version(&f.pool, effective).await;
    let (v_s, req_s, opt_s) = (v.to_string(), required.to_string(), optional.to_string());

    // Sebelum tanggal berlaku: versi baru belum berlaku = basi.
    f.clock.set(effective - time::Duration::seconds(1));
    let r = f.post(Some(&t), &body(&v_s, &[&req_s])).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3104"), "{}", r.body);

    f.clock.set(effective + time::Duration::days(1));
    let before = outbox_count(&f.pool).await;
    // Versi lama sesudah tanggal berlaku: 409 3104.
    let r = f.post(Some(&t), &body(SEED_VERSION, &[SEED_ITEM])).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3104"), "{}", r.body);
    // Butir versi lain di versi baru: 409 3104.
    let r = f.post(Some(&t), &body(&v_s, &[&req_s, SEED_ITEM])).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3104"), "{}", r.body);
    // Versi tak dikenal: 409 3104.
    let r = f
        .post(Some(&t), &body(&new_id().to_string(), &[&req_s]))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3104"), "{}", r.body);
    // Hanya butir opsional, atau kosong: 422 consent_required.
    for items in [vec![opt_s.as_str()], vec![]] {
        let r = f.post(Some(&t), &body(&v_s, &items)).await;
        assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
        assert_eq!(
            field_codes(&r),
            [(
                "accepted_consent_item_ids".to_string(),
                "consent_required".to_string()
            )]
        );
    }
    assert_eq!(records(&f.pool, p.account_id).await.len(), 1);
    assert_eq!(outbox_count(&f.pool).await, before);

    // Butir wajib saja, lalu tambah opsional: hanya butir baru yang dicatat, urut tampilan.
    let r = f.post(Some(&t), &body(&v_s, &[&req_s])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["consent_text_version_id"], v_s.as_str());
    assert_eq!(r.json()["data"]["newly_recorded_count"], 1);
    let r = f.post(Some(&t), &body(&v_s, &[&opt_s, &req_s])).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["newly_recorded_count"], 1);
    assert_eq!(
        r.json()["data"]["granted_consent_item_ids"],
        json!([req_s, opt_s])
    );
    let recs = records(&f.pool, p.account_id).await;
    assert_eq!(recs.len(), 3);
    assert_eq!(
        recs[1..]
            .iter()
            .map(|(ver, item, _)| (*ver, *item))
            .collect::<Vec<_>>(),
        [(v, required), (v, optional)]
    );
    let n = audit_events("e_13", p.owner_care_recipient_id)
        .await
        .iter()
        .filter(|e| e.event.body.action_name == "consent_granted")
        .count();
    assert_eq!(n, 3);
}

// trace: US-104 AC4, TD-689 (dua permintaan paralel pasien yang sama: satu bukti per butir); KU-03 (bukti hanya
// milik pasien pemanggil)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_requests_write_one_record_per_item_and_only_for_the_caller() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let (v, required, optional) =
        publish_version(&f.pool, datetime!(2098-01-01 00:00:00 UTC)).await;
    f.clock.set(datetime!(2098-01-02 00:00:00 UTC));
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let ta = f.token(&a);
    let req = body(
        &v.to_string(),
        &[&required.to_string(), &optional.to_string()],
    );
    let (r1, r2, r3) = tokio::join!(
        f.post(Some(&ta), &req),
        f.post(Some(&ta), &req),
        f.post(Some(&ta), &req)
    );
    let mut counts: Vec<i64> = [r1, r2, r3]
        .iter()
        .map(|r| {
            assert_eq!(r.status, 200, "{}", r.body);
            r.json()["data"]["newly_recorded_count"].as_i64().unwrap()
        })
        .collect();
    counts.sort_unstable();
    assert_eq!(counts, [0, 0, 2]);
    assert_eq!(records(&f.pool, a.account_id).await.len(), 2);
    // Pasien lain tidak tersentuh, dan persetujuannya sendiri tetap perlu diberikan.
    assert!(records(&f.pool, b.account_id).await.is_empty());
    let r = f.post(Some(&f.token(&b)), &req).await;
    assert_eq!(r.json()["data"]["newly_recorded_count"], 2, "{}", r.body);
    let pa = patient_id(&f.pool, a.account_id).await;
    let pb = patient_id(&f.pool, b.account_id).await;
    let owners: Vec<Uuid> = sqlx::query_scalar!(
        "SELECT DISTINCT patient_id AS \"patient_id!\" FROM app.consent_record WHERE consent_text_version_id = $1",
        v
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(owners.len(), 2);
    assert!(owners.contains(&pa) && owners.contains(&pb));
}

// trace: KU-01 (isian tidak sah 422 tanpa efek, nilai tidak dipantulkan), coding-standards §7.3 (lima skenario
// penolakan: tanpa token, realm lain, akun nonaktif, sesi dicabut; akun tanpa data pasien 404)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_input_foreign_realm_inactive_revoked_and_non_patient_are_rejected_without_effect()
{
    let _g = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let p = new_patient(&f.pool).await;
    let t = f.token(&p);
    let before = outbox_count(&f.pool).await;

    let too_many: Vec<String> = (0..21).map(|_| new_id().to_string()).collect();
    let too_many: Vec<&str> = too_many.iter().map(String::as_str).collect();
    let cases = [
        (
            body("bukan-uuid", &[SEED_ITEM]),
            "consent_text_version_id",
            "invalid_format",
        ),
        (
            body(SEED_VERSION, &["butir-x"]),
            "accepted_consent_item_ids",
            "invalid_format",
        ),
        (
            body(SEED_VERSION, &too_many),
            "accepted_consent_item_ids",
            "invalid",
        ),
        (
            json!({ "consent_text_version_id": SEED_VERSION, "accepted_consent_item_ids": [SEED_ITEM], "patient_id": "x" }),
            "$",
            "invalid_format",
        ),
        (
            json!({ "consent_text_version_id": SEED_VERSION }),
            "$",
            "invalid_format",
        ),
    ];
    for (b, field, code) in cases {
        let r = f.post(Some(&t), &b).await;
        assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
        assert_eq!(field_codes(&r), [(field.to_string(), code.to_string())]);
        assert!(!r.body.contains("butir-x") && !r.body.contains("bukan-uuid"));
    }
    let auth = format!("Authorization: Bearer {t}");
    let r = request(f.addr, "POST", PATH, &[&auth]).await;
    assert!(
        matches!(r.status, 400 | 415),
        "badan kosong: {} {}",
        r.status,
        r.body
    );

    let ok = body(SEED_VERSION, &[SEED_ITEM]);
    // Tanpa token dan token realm admin: 401.
    let r = f.post(None, &ok).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let (_admin, admin_sub) = identity_support::new_admin(&f.pool, &authz::AdminSubRole::ALL).await;
    let admin = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);
    let r = f.post(Some(&admin), &ok).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);
    // Token realm pasien dengan audiens realm admin: 401.
    let wrong_aud = common::token(&f.keys.pasien, PASIEN_ISS, ADMIN_AUD, &p.subject);
    let r = f.post(Some(&wrong_aud), &ok).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // Akun nonaktif: 401 2004.
    let inactive = new_patient(&f.pool).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        inactive.account_id
    )
    .execute(&f.pool)
    .await
    .unwrap();
    let r = f.post(Some(&f.token(&inactive)), &ok).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2004"), "{}", r.body);

    // Sesi dicabut dengan token masih berlaku: 401 2001.
    let revoked = new_patient(&f.pool).await;
    let sid = format!("sesi-dicabut-{}", files::random_hex(6));
    let now = SystemClock.now().unix_timestamp();
    let revoked_token = f
        .keys
        .pasien
        .sign(&json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": revoked.subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-pasien-mobile", "iat": now - 5, "exp": now + 300,
        }))
        .unwrap();
    let mut tx = f.pool.begin().await.unwrap();
    f.directory
        .record_revocation(
            &mut tx,
            revoked.account_id,
            &sid,
            RevocationReason::Logout,
            SystemClock.now() + time::Duration::hours(1),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let r = f.post(Some(&revoked_token), &ok).await;
    assert_eq!((r.status, rc(&r).as_str()), (401, "2001"), "{}", r.body);

    // Akun pasien tanpa data pasien: 404.
    let bare = files::new_account(&f.pool).await;
    let bare_sub: String = sqlx::query_scalar!(
        r#"SELECT idp_subject AS "s!" FROM app.account WHERE id = $1"#,
        bare
    )
    .fetch_one(&f.pool)
    .await
    .unwrap();
    let bare_token = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, &bare_sub);
    let r = f.post(Some(&bare_token), &ok).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    for acc in [p.account_id, inactive.account_id, revoked.account_id] {
        assert!(records(&f.pool, acc).await.is_empty());
    }
    // Tidak ada event E-13 baru (penolakan token dicatat sebagai E-05 terpisah, bukan persetujuan).
    assert_eq!(outbox_count(&f.pool).await, before);
}

// trace: KEPUTUSAN-289 (production tidak menerima persetujuan atas teks draf: 503 tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn production_refuses_consent_on_draft_text() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let p = new_patient(&f.pool).await;
    let r = f
        .post(Some(&f.token(&p)), &body(SEED_VERSION, &[SEED_ITEM]))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert!(records(&f.pool, p.account_id).await.is_empty());
    // Versi final berlaku: diterima.
    let (v, required, _) = publish_version(&f.pool, datetime!(2099-01-01 00:00:00 UTC)).await;
    f.clock.set(datetime!(2099-01-02 00:00:00 UTC));
    let r = f
        .post(
            Some(&f.token(&p)),
            &body(&v.to_string(), &[&required.to_string()]),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(records(&f.pool, p.account_id).await.len(), 1);
}
