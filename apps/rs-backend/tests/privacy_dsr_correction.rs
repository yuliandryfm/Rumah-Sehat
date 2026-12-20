//! Perbaikan data subjek oleh Petugas PDP atas permintaan perbaikan (US-1603 AC5; T1 EP-16) lewat HTTP sungguhan: router
//! lengkap proses `api` (penegak kebijakan dengan aplikasi Back Office CR-063, validator token realm `admin` dan
//! `pasien` dengan kunci realm uji, resolver akun dan penjaga sesi di atas PostgreSQL efemeral, role runtime `rs_api`),
//! SeaweedFS dan Valkey efemeral untuk pengajuan identitas yang menjadi prasyarat "Disetujui". Tanpa variabel database
//! atau Docker, test GAGAL. Data sintetis.
//!
//! Skenario: Petugas PDP membuka data diri subjek (E-05 sebelum data dibaca), memperbaiki nama pemilik akun yang
//! identitasnya Disetujui sehingga status kembali "Menunggu verifikasi" dengan permintaan `profile_changed` oleh
//! `rs_admin` (US-105 AC3) yang tidak dapat diputuskan oleh admin pembuatnya (pemisahan tugas bila ia juga
//! Verifikator), E-10 dan E-13 tanpa nilai data pribadi, simpan ulang tanpa perubahan tanpa event, dan
//! perbaikan ditolak setelah permintaan Selesai. Anggota keluarga: jenis kelamin dan tanggal lahir tanpa verifikasi
//! ulang; perpindahan kelompok usia ditolak tanpa efek. Negatif: jenis permintaan lain, belum Diproses, permintaan tidak
//! ada, isian tidak sah, field tak dikenal, sub-peran lain, admin tanpa aplikasi "Aplikasi Pasien", token pasien, tanpa
//! token.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;
mod identity_support;
mod valkey_support;

use authz::{AdminSubRole, DenialSink};
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{SystemClock, Uuid, new_id};
use identity_support::{
    Env, Patient, approve_in_db, audit_events, new_admin, new_family_member, new_patient,
    synthetic_nik,
};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

const OWN: &str = "/patient/v1/data-subject-requests";
const QUEUE: &str = "/backoffice/v1/data-subject-requests";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    env: Env,
    addr: SocketAddr,
    keys: TestKeys,
}

impl Fixture {
    async fn new() -> Self {
        let env = Env::start().await;
        let keys = TestKeys::generate();
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: env.pool.clone(),
                clock: Arc::clone(&env.clock),
                files: Arc::clone(&env.storage),
                identity: Arc::new(env.services()),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_data_subject_requests(env.keyring.clone());
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let directory = common::account_directory(env.pool.clone());
        let denials = DenialSink::start(
            64,
            2,
            Some(Arc::new(AuditDenialRecorder::new(
                env.pool.clone(),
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
        Self { env, addr, keys }
    }

    fn pool(&self) -> &PgPool {
        &self.env.pool
    }

    fn patient_token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn admin(&self, roles: &[AdminSubRole]) -> (Uuid, String) {
        let (id, sub) = new_admin(self.pool(), roles).await;
        (
            id,
            common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        )
    }

    async fn send(&self, method: &str, path: &str, token: &str, body: Option<&Value>) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        let r = match body {
            None => request(self.addr, method, path, &[&auth]).await,
            Some(b) => request_json(self.addr, method, path, &[&auth], b).await,
        };
        common::assert_envelope(method, path, &r);
        r
    }

    /// Pasien mengajukan permintaan `kind` atas penerima layanan `recipient` (baru saja masuk ulang).
    async fn submit(&self, p: &Patient, recipient: Uuid, kind: &str) -> Uuid {
        let token = common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            Some(self.env.clock.now().unix_timestamp() - 30),
        );
        let r = self
            .send(
                "POST",
                OWN,
                &token,
                Some(&json!({
                    "request_type": kind,
                    "care_recipient_id": recipient.to_string(),
                    "detail": "Nama saya salah eja, mohon diperbaiki",
                })),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["request_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }

    async fn start(&self, officer: &str, id: Uuid) {
        let r = self
            .send("POST", &format!("{QUEUE}/{id}/start"), officer, None)
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }

    /// Pasien dengan identitas pemilik akun "Disetujui" (pengajuan lewat HTTP, persetujuan lewat jalur tulis di DB).
    async fn approved_patient(&self) -> Patient {
        let p = new_patient(self.pool()).await;
        let nik = synthetic_nik();
        let slot = self.env.uploaded_slot(p.account_id).await;
        let r = self
            .send(
                "POST",
                &format!(
                    "/patient/v1/care-recipients/{}/identity-submissions",
                    p.owner_care_recipient_id
                ),
                &self.patient_token(&p),
                Some(&json!({ "nik": nik, "upload_slot_id": slot.hyphenated().to_string() })),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let request_id: Uuid = r.json()["data"]["identity_verification_request_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        approve_in_db(
            &self.env,
            p.owner_care_recipient_id,
            request_id,
            &nik,
            false,
        )
        .await;
        p
    }
}

fn path(id: Uuid) -> String {
    format!("{QUEUE}/{id}/subject-profile")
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
        .map(|d| {
            (
                d["field"].as_str().unwrap_or("").to_string(),
                d["code"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect()
}

/// Nama, tanggal lahir, jenis kelamin, dan pengubah terakhir penerima layanan.
async fn recipient(pool: &PgPool, id: Uuid) -> (String, String, String, Option<Uuid>) {
    sqlx::query_as(
        "SELECT full_name, birth_date::text, sex, updated_by FROM app.care_recipient WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Permintaan verifikasi terbaru penerima layanan: pemicu, pembuat, status, jenis pelaku event pertama.
async fn latest_verification(pool: &PgPool, cr: Uuid) -> (String, Option<Uuid>, String, String) {
    sqlx::query_as(
        "SELECT r.trigger_type, r.created_by, s.status, e.actor_type \
         FROM app.identity_verification_request r \
         JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id \
         JOIN app.identity_verification_request_status_event e \
              ON e.identity_verification_request_id = r.id AND e.version = 1 \
         WHERE r.care_recipient_id = $1 ORDER BY r.created_at DESC, r.id DESC LIMIT 1",
    )
    .bind(cr)
    .fetch_one(pool)
    .await
    .unwrap()
}

fn actions(events: &[audit_store::reader::StoredEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.event.body.action_name.clone())
        .collect()
}

// trace: US-1603 AC5 (perbaikan dari Back Office; nama pada identitas Disetujui kembali "Menunggu verifikasi" seperti
// US-105 AC3; E-10, E-13), E-05 pembukaan data diri; ADR-005 (tanpa nilai data pribadi di audit)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn officer_corrects_the_approved_owner_name_and_identity_returns_to_pending() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = f.approved_patient().await;
    let cr = p.owner_care_recipient_id;
    let id = f.submit(&p, cr, "rectification").await;
    // Admin yang juga Verifikator (ber-NIK staf lain): perbaikannya tidak boleh ia setujui sendiri.
    let (officer_id, officer) = f
        .admin(&[AdminSubRole::PrivacyOfficer, AdminSubRole::Verifier])
        .await;
    identity_support::set_staff_nik(&f.env, officer_id, &synthetic_nik(), 2).await;
    f.start(&officer, id).await;

    // Membuka data diri subjek: data tersimpan, E-05 tercatat.
    let r = f.send("GET", &path(id), &officer, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["request_id"], id.hyphenated().to_string());
    assert_eq!(d["care_recipient_id"], cr.hyphenated().to_string());
    assert_eq!(d["is_account_owner"], true);
    assert_eq!(d["full_name"], "Pasien Sintetis");
    assert_eq!(d["birth_date"], "1990-01-01");
    assert_eq!(d["sex"], "female");
    assert_eq!(d["identity_status"], "approved");
    common::assert_sukses(
        "GET",
        "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    );
    let opened = audit_events("e_05", cr).await;
    let opened: Vec<_> = opened
        .iter()
        .filter(|e| e.event.body.action_name == "data_subject_profile_opened")
        .collect();
    assert_eq!(opened.len(), 1);
    assert_eq!(
        opened[0].event.body.object_id.as_deref(),
        Some(id.hyphenated().to_string().as_str())
    );
    assert_eq!(opened[0].event.body.actor_account_id, Some(officer_id));
    assert_eq!(opened[0].event.body.source_component, "backoffice");

    // Perbaikan nama: tersimpan, identitas kembali Menunggu verifikasi oleh rs_admin.
    let body = json!({ "full_name": "  Pasien Sintetis Benar ", "birth_date": "1990-01-01", "sex": "female" });
    let r = f.send("PUT", &path(id), &officer, Some(&body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["changed_fields"], json!(["full_name"]));
    assert_eq!(d["reverification_requested"], true);
    assert_eq!(d["subject"]["full_name"], "Pasien Sintetis Benar");
    assert_eq!(d["subject"]["identity_status"], "pending");
    assert!(d["corrected_at"].is_string());
    common::assert_sukses(
        "PUT",
        "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    );
    let (name, birth, sex, by) = recipient(f.pool(), cr).await;
    assert_eq!(
        (name.as_str(), birth.as_str(), sex.as_str(), by),
        (
            "Pasien Sintetis Benar",
            "1990-01-01",
            "female",
            Some(officer_id)
        )
    );
    let (trigger, created_by, status, actor_type) = latest_verification(f.pool(), cr).await;
    assert_eq!(
        (
            trigger.as_str(),
            created_by,
            status.as_str(),
            actor_type.as_str()
        ),
        ("profile_changed", Some(officer_id), "pending", "rs_admin")
    );
    assert_eq!(identity_support::request_count(f.pool(), cr).await, 2);
    // Pasien melihat nama baru dan status Menunggu verifikasi di aplikasi.
    let r = f
        .send("GET", "/patient/v1/profile", &f.patient_token(&p), None)
        .await;
    assert_eq!(r.json()["data"]["full_name"], "Pasien Sintetis Benar");
    assert_eq!(r.json()["data"]["identity_status"], "pending");

    // Pemisahan tugas: pembuat verifikasi ulang tidak dapat memutuskannya; Verifikator lain dapat.
    let ivr: Uuid = sqlx::query_scalar(
        "SELECT latest_verification_request_id FROM app.care_recipient WHERE id = $1",
    )
    .bind(cr)
    .fetch_one(f.pool())
    .await
    .unwrap();
    let ivr_path = format!("/backoffice/v1/identity-verifications/{ivr}");
    let r = f.send("GET", &ivr_path, &officer, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["can_decide"], false);
    // TD-831: layar Verifikator dapat menjelaskan alasannya (dibuat oleh akun ini sendiri).
    assert_eq!(r.json()["data"]["requested_by_you"], true, "{}", r.body);
    let r = f
        .send("POST", &format!("{ivr_path}/approve"), &officer, None)
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3205"), "{}", r.body);
    let (other_id, other) = f.admin(&[AdminSubRole::Verifier]).await;
    identity_support::set_staff_nik(&f.env, other_id, &synthetic_nik(), 2).await;
    let r = f.send("GET", &ivr_path, &other, None).await;
    assert_eq!(r.json()["data"]["can_decide"], true, "{}", r.body);
    // NEGATIF: Verifikator lain tidak melihat pengajuan itu sebagai buatannya.
    assert_eq!(r.json()["data"]["requested_by_you"], false, "{}", r.body);
    assert_eq!(latest_verification(f.pool(), cr).await.2, "pending");

    // E-10 (profil dan verifikasi ulang) dan E-13 (permintaan), tanpa nilai nama.
    let e10 = audit_events("e_10", cr).await;
    let corrected: Vec<_> = e10
        .iter()
        .filter(|e| e.event.body.action_name == "profile_corrected")
        .collect();
    assert_eq!(corrected.len(), 1, "{:?}", actions(&e10));
    let c = &corrected[0].event.body;
    assert_eq!(c.object_type, "care_recipient_profile");
    assert_eq!(c.actor_account_id, Some(officer_id));
    assert_eq!(c.actor_account_type.as_deref(), Some("rs_admin"));
    assert!(
        c.actor_roles
            .as_ref()
            .is_some_and(|r| r.contains(&"privacy_officer".to_string()))
    );
    assert_eq!(
        c.changed_fields.as_deref(),
        Some(&["full_name".to_string()][..])
    );
    let rr: Vec<_> = e10
        .iter()
        .filter(|e| {
            e.event.body.action_name == "identity_reverification_requested"
                && e.event.body.actor_account_id == Some(officer_id)
        })
        .collect();
    assert_eq!(rr.len(), 1, "{:?}", actions(&e10));
    let e13 = audit_events("e_13", cr).await;
    let applied: Vec<_> = e13
        .iter()
        .filter(|e| e.event.body.action_name == "data_subject_request_correction_applied")
        .collect();
    assert_eq!(applied.len(), 1, "{:?}", actions(&e13));
    let a = &applied[0].event.body;
    assert_eq!(a.object_type, "data_subject_request");
    assert_eq!(
        a.object_id.as_deref(),
        Some(id.hyphenated().to_string().as_str())
    );
    assert_eq!(
        a.after_values.as_ref().unwrap()["identity_reverification_requested"],
        true
    );
    for e in e10.iter().chain(e13.iter()) {
        let raw = format!(
            "{:?} {:?}",
            e.event.body.before_values, e.event.body.after_values
        );
        assert!(!raw.contains("Benar"), "nama tidak boleh di audit: {raw}");
    }

    // Simpan ulang dengan isian yang sama: tanpa perubahan dan tanpa event.
    let r = f.send("PUT", &path(id), &officer, Some(&body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["changed_fields"], json!([]));
    assert_eq!(r.json()["data"]["reverification_requested"], false);
    assert_eq!(identity_support::request_count(f.pool(), cr).await, 2);
    let again = audit_events("e_13", cr).await;
    assert_eq!(
        again
            .iter()
            .filter(|e| e.event.body.action_name == "data_subject_request_correction_applied")
            .count(),
        1
    );

    // Setelah permintaan Selesai, data diri tidak dapat dibuka atau diperbaiki lagi.
    let r = f
        .send(
            "POST",
            &format!("{QUEUE}/{id}/decision"),
            &officer,
            Some(&json!({ "outcome": "completed", "response": "Nama lengkap Anda sudah kami perbaiki." })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    for (method, b) in [("GET", None), ("PUT", Some(&body))] {
        let r = f.send(method, &path(id), &officer, b).await;
        assert_eq!((r.status, code(&r).as_str()), (409, "3005"), "{method}");
    }
    common::assert_gagal(
        "PUT",
        "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    );
}

// trace: US-1603 AC5 (anggota keluarga: jenis kelamin dan tanggal lahir tanpa verifikasi ulang; aturan kelompok usia
// US-109 AC1 ditegakkan; isian tidak sah ditolak tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn family_member_correction_keeps_age_group_rules_and_invalid_input_changes_nothing() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let member = new_family_member(f.pool(), p.account_id).await;
    let id = f.submit(&p, member, "rectification").await;
    let (officer_id, officer) = f.admin(&[AdminSubRole::PrivacyOfficer]).await;
    f.start(&officer, id).await;

    let r = f.send("GET", &path(id), &officer, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["is_account_owner"], false);
    assert_eq!(r.json()["data"]["identity_status"], "not_uploaded");

    // Tanggal lahir yang menjadikan anggota keluarga dewasa seorang anak: ditolak, tanpa efek.
    let r = f
        .send(
            "PUT",
            &path(id),
            &officer,
            Some(&json!({ "full_name": "Keluarga Sintetis", "birth_date": "2020-02-02", "sex": "male" })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [("birth_date".to_string(), "age_group_changed".to_string())]
    );
    // Isian tidak sah per field dilaporkan sekaligus.
    let r = f
        .send(
            "PUT",
            &path(id),
            &officer,
            Some(&json!({ "full_name": "Nama 123", "birth_date": "1991-02-30", "sex": "male" })),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let fc = field_codes(&r);
    assert!(
        fc.contains(&("full_name".to_string(), "invalid_format".to_string())),
        "{fc:?}"
    );
    assert!(
        fc.contains(&("birth_date".to_string(), "invalid_format".to_string())),
        "{fc:?}"
    );
    // Jenis kelamin di luar daftar dan field tak dikenal (mis. NIK): ditolak sebelum use case.
    for b in [
        json!({ "full_name": "Keluarga Sintetis", "birth_date": "1991-02-02", "sex": "x" }),
        json!({ "full_name": "Keluarga Sintetis", "birth_date": "1991-02-02", "sex": "male", "nik": "9900000000000001" }),
    ] {
        let r = f.send("PUT", &path(id), &officer, Some(&b)).await;
        assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
        assert_eq!(
            field_codes(&r),
            [("$".to_string(), "invalid_format".to_string())]
        );
    }
    let (name, birth, sex, by) = recipient(f.pool(), member).await;
    assert_eq!(
        (name.as_str(), birth.as_str(), sex.as_str()),
        ("Keluarga Sintetis", "1991-02-02", "male")
    );
    assert_ne!(by, Some(officer_id));

    // Jenis kelamin dan tanggal lahir (tetap dewasa): tersimpan, tanpa verifikasi ulang (belum pernah diunggah).
    let r = f
        .send(
            "PUT",
            &path(id),
            &officer,
            Some(&json!({ "full_name": "Keluarga Sintetis", "birth_date": "1991-03-02", "sex": "female" })),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["changed_fields"],
        json!(["birth_date", "sex"])
    );
    assert_eq!(r.json()["data"]["reverification_requested"], false);
    assert_eq!(
        r.json()["data"]["subject"]["identity_status"],
        "not_uploaded"
    );
    let (_, birth, sex, by) = recipient(f.pool(), member).await;
    assert_eq!(
        (birth.as_str(), sex.as_str(), by),
        ("1991-03-02", "female", Some(officer_id))
    );
    // Relasi anggota keluarga tidak tersentuh.
    let relationship: Option<String> =
        sqlx::query_scalar("SELECT relationship FROM app.care_recipient WHERE id = $1")
            .bind(member)
            .fetch_one(f.pool())
            .await
            .unwrap();
    assert_eq!(relationship.as_deref(), Some("spouse"));
    assert_eq!(identity_support::request_count(f.pool(), member).await, 0);
    let e10 = audit_events("e_10", member).await;
    let corrected: Vec<_> = e10
        .iter()
        .filter(|e| e.event.body.action_name == "profile_corrected")
        .collect();
    assert_eq!(corrected.len(), 1);
    assert_eq!(
        corrected[0].event.body.changed_fields.as_deref(),
        Some(&["birth_date".to_string(), "sex".to_string()][..])
    );
    let e13 = audit_events("e_13", member).await;
    let applied: Vec<_> = e13
        .iter()
        .filter(|e| e.event.body.action_name == "data_subject_request_correction_applied")
        .collect();
    assert_eq!(applied.len(), 1);
    assert_eq!(
        applied[0].event.body.after_values.as_ref().unwrap()["identity_reverification_requested"],
        false
    );
}

// trace: US-1603 AC5 (negatif: hanya Petugas PDP beraplikasi "Aplikasi Pasien", hanya permintaan perbaikan yang
// sedang Diproses); coding-standards §7.3 (401, 403, 404)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_privacy_officers_reach_in_progress_rectifications_and_nothing_else() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let cr = p.owner_care_recipient_id;
    let received = f.submit(&p, cr, "rectification").await;
    let information = f.submit(&p, cr, "information").await;
    let open = f.submit(&p, cr, "rectification").await;
    let (_, officer) = f.admin(&[AdminSubRole::PrivacyOfficer]).await;
    f.start(&officer, information).await;
    f.start(&officer, open).await;
    let body =
        json!({ "full_name": "Nama Lain Sintetis", "birth_date": "1990-01-01", "sex": "female" });

    // Bukan permintaan perbaikan, atau belum Diproses: 409 tanpa efek dan tanpa E-05.
    for id in [received, information] {
        for (method, b) in [("GET", None), ("PUT", Some(&body))] {
            let r = f.send(method, &path(id), &officer, b).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (409, "3005"),
                "{method} {id}"
            );
        }
    }
    common::assert_gagal(
        "GET",
        "/backoffice/v1/data-subject-requests/{request_id}/subject-profile",
    );
    // Permintaan tidak ada atau ID bukan UUID: 404.
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let p2 = format!("{QUEUE}/{id}/subject-profile");
        for (method, b) in [("GET", None), ("PUT", Some(&body))] {
            let r = f.send(method, &p2, &officer, b).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (404, "3001"),
                "{method} {p2}"
            );
        }
    }

    // Sub-peran lain (termasuk Super Admin dan Verifikator) 403; token pasien dan tanpa token 401.
    let (_, super_admin) = f.admin(&[AdminSubRole::SuperAdmin]).await;
    let (_, verifier) = f.admin(&[AdminSubRole::Verifier]).await;
    for token in [&super_admin, &verifier] {
        for (method, b) in [("GET", None), ("PUT", Some(&body))] {
            let r = f.send(method, &path(open), token, b).await;
            assert_eq!(r.status, 403, "{method}");
        }
    }
    let patient = f.patient_token(&p);
    for (method, b) in [("GET", None), ("PUT", Some(&body))] {
        let r = f.send(method, &path(open), &patient, b).await;
        assert_eq!(r.status, 401, "{method}");
    }
    let r = request(f.addr, "GET", &path(open), &[]).await;
    assert_eq!(r.status, 401);
    let r = request_json(f.addr, "PUT", &path(open), &[], &body).await;
    assert_eq!(r.status, 401);

    // CR-063: Petugas PDP tanpa aplikasi "Aplikasi Pasien" ditolak 403.
    let (no_app_id, no_app) = f.admin(&[AdminSubRole::PrivacyOfficer]).await;
    sqlx::query(
        "UPDATE app.rs_admin_app_access SET deleted_at = now(), deleted_by = $1, delete_reason = 'uji' \
         WHERE account_id = $1 AND app = 'patient_app' AND deleted_at IS NULL",
    )
    .bind(no_app_id)
    .execute(f.pool())
    .await
    .unwrap();
    for (method, b) in [("GET", None), ("PUT", Some(&body))] {
        let r = f.send(method, &path(open), &no_app, b).await;
        assert_eq!(r.status, 403, "{method}");
    }

    // Tanpa efek: data diri tetap, tanpa E-05 pembukaan dan tanpa E-13 perbaikan atas subjek ini.
    let (name, ..) = recipient(f.pool(), cr).await;
    assert_eq!(name, "Pasien Sintetis");
    let e05 = audit_events("e_05", cr).await;
    assert!(
        e05.iter()
            .all(|e| e.event.body.action_name != "data_subject_profile_opened"),
        "{:?}",
        actions(&e05)
    );
    let e13 = audit_events("e_13", cr).await;
    assert!(
        e13.iter()
            .all(|e| e.event.body.action_name != "data_subject_request_correction_applied")
    );
}
