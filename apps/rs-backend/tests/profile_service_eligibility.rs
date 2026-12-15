//! Gerbang layanan berverifikasi (US-107, AB-01) lewat HTTP sungguhan (`build_router` lengkap: penegak kebijakan,
//! validator token realm `admin` dan `pasien` dengan kunci realm uji, resolver akun dan penjaga sesi di atas
//! PostgreSQL) dan lewat `profile::api` untuk modul pemesanan (`service_eligibility_in_tx`). PostgreSQL efemeral
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`), SeaweedFS dan Valkey efemeral (pengajuan identitas sungguhan).
//!
//! Skenario: setiap status identitas pemilik akun dan anggota keluarga menghasilkan `can_book` dan `next_step`
//! (US-107 AC1, AC3; TC-US-107-1, -4), penurunan status karena ubah nama (TC-US-107-5), data diri belum
//! dikonfirmasi, penerima layanan akun lain = 404 identik dengan tidak ada (KU-03), pemeriksaan di transaksi
//! pemesanan mengunci baris penerima layanan, dan lima skenario penolakan (coding-standards §7.3). Tanpa variabel
//! database atau Docker, test GAGAL (tidak dilewati).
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

use authz::{DenialSink, Sensitivity, care_recipient_access};
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{SystemClock, Uuid};
use identity_support::{
    Env, Patient, Principals, new_family_member, new_patient, new_unconfirmed_patient,
    synthetic_nik,
};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::identity::api::{AccountDirectory, RevocationReason};
use rs_backend::modules::profile::api::{
    ServiceNextStep, care_recipient_owner, service_eligibility_in_tx,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use tokio::net::TcpListener;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    env: Env,
    addr: SocketAddr,
    keys: TestKeys,
    directory: Arc<AccountDirectory>,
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
        );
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
        let app = build_router(state, auth, directory.clone(), directory.clone(), denials).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            app.serve_with_peer_addr(listener, std::future::pending())
                .await
                .unwrap();
        });
        Self {
            env,
            addr,
            keys,
            directory,
        }
    }

    fn token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn eligibility(&self, cr: &str, token: Option<&str>) -> Resp {
        let headers: Vec<String> = token
            .map(|t| vec![format!("Authorization: Bearer {t}")])
            .unwrap_or_default();
        let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
        request(
            self.addr,
            "GET",
            &format!("/patient/v1/care-recipients/{cr}/service-eligibility"),
            &refs,
        )
        .await
    }

    /// `(identity_status, can_book, next_step)` penerima layanan `cr` menurut endpoint.
    async fn state_of(&self, cr: Uuid, token: &str) -> (String, bool, String) {
        let r = self.eligibility(&cr.to_string(), Some(token)).await;
        assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["care_recipient_id"], cr.hyphenated().to_string());
        (
            d["identity_status"].as_str().unwrap().to_string(),
            d["can_book"].as_bool().unwrap(),
            d["next_step"].as_str().unwrap().to_string(),
        )
    }

    /// Pengajuan identitas sungguhan lewat HTTP (US-106); mengembalikan ID permintaan.
    async fn submit(&self, owner: &Patient, cr: Uuid, token: &str) -> Uuid {
        let slot = self.env.uploaded_slot(owner.account_id).await;
        let r = request_json(
            self.addr,
            "POST",
            &format!("/patient/v1/care-recipients/{cr}/identity-submissions"),
            &[&format!("Authorization: Bearer {token}")],
            &json!({ "nik": synthetic_nik(), "upload_slot_id": slot.hyphenated().to_string() }),
        )
        .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["identity_verification_request_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn s(v: (&str, bool, &str)) -> (String, bool, String) {
    (v.0.to_string(), v.1, v.2.to_string())
}

/// Keputusan Verifikator tiruan langsung di database (event v2 + proyeksi, jalur tulis yang sama); keputusan
/// Verifikator sungguhan diuji di `profile_identity_verifier`.
async fn decide_in_db(pool: &PgPool, request_id: Uuid, to: &str, reason: Option<&str>) {
    let mut tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.identity_verification_request_status_event \
             (id, identity_verification_request_id, version, from_status, to_status, reason_code, actor_type, \
              correlation_id) \
         VALUES ($1, $2, 2, 'pending', $3, $4, 'rs_admin', $5)",
        foundation::new_id(),
        request_id,
        to,
        reason,
        foundation::new_id(),
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.identity_verification_request_state SET status = $2, version = 2 \
         WHERE identity_verification_request_id = $1 AND version = 1",
        request_id,
        to,
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

// trace: US-107 AC1, AC3, AB-01, AB-05 (TC-US-107-1 status Belum diunggah, Menunggu verifikasi, Ditolak →
// tidak dapat dipesan dengan langkah berikutnya; TC-US-107-4 Disetujui → pemilihan jadwal; TC-US-107-5 ubah nama
// setelah Disetujui → diblokir lagi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn account_owner_status_drives_booking_gate() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(&f.env.pool).await;
    let t = f.token(&p);
    let cr = p.owner_care_recipient_id;

    assert_eq!(
        f.state_of(cr, &t).await,
        s(("not_uploaded", false, "upload_identity"))
    );
    common::assert_sukses(
        "GET",
        "/patient/v1/care-recipients/{care_recipient_id}/service-eligibility",
    );

    let first = f.submit(&p, cr, &t).await;
    assert_eq!(
        f.state_of(cr, &t).await,
        s(("pending", false, "wait_for_review"))
    );

    decide_in_db(&f.env.pool, first, "rejected", Some("photo_unreadable")).await;
    assert_eq!(
        f.state_of(cr, &t).await,
        s(("rejected", false, "resubmit_identity"))
    );

    let second = f.submit(&p, cr, &t).await;
    assert_eq!(
        f.state_of(cr, &t).await,
        s(("pending", false, "wait_for_review"))
    );
    decide_in_db(&f.env.pool, second, "approved", None).await;
    assert_eq!(
        f.state_of(cr, &t).await,
        s(("approved", true, "choose_schedule"))
    );

    // TC-US-107-5: ubah nama pada identitas Disetujui (US-105 AC3) → Menunggu verifikasi → diblokir lagi.
    let r = request_json(
        f.addr,
        "PUT",
        "/patient/v1/profile",
        &[&format!("Authorization: Bearer {t}")],
        &json!({ "full_name": "Pasien Berganti Nama", "birth_date": "1990-01-01", "sex": "female" }),
    )
    .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        f.state_of(cr, &t).await,
        s(("pending", false, "wait_for_review"))
    );
}

// trace: US-107 AC1 (penerima layanan anggota keluarga, BR-008), AB-01: status anggota keluarga dinilai sendiri,
// lepas dari status pemilik akun
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn family_member_is_gated_on_its_own_identity() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(&f.env.pool).await;
    let t = f.token(&p);
    let family = new_family_member(&f.env.pool, p.account_id).await;

    // Pemilik akun disetujui; anggota keluarga belum diunggah tetap diblokir.
    let owner_req = f.submit(&p, p.owner_care_recipient_id, &t).await;
    decide_in_db(&f.env.pool, owner_req, "approved", None).await;
    assert_eq!(
        f.state_of(p.owner_care_recipient_id, &t).await,
        s(("approved", true, "choose_schedule"))
    );
    assert_eq!(
        f.state_of(family, &t).await,
        s(("not_uploaded", false, "upload_identity"))
    );

    let fam_req = f.submit(&p, family, &t).await;
    assert_eq!(
        f.state_of(family, &t).await,
        s(("pending", false, "wait_for_review"))
    );
    decide_in_db(&f.env.pool, fam_req, "approved", None).await;
    assert_eq!(
        f.state_of(family, &t).await,
        s(("approved", true, "choose_schedule"))
    );
}

// trace: US-107 AC1, US-101 AC1d, KEPUTUSAN-536 (data diri belum dikonfirmasi: pengajuan identitas ditolak 3206,
// jadi langkah berikutnya konfirmasi data diri lebih dulu)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unconfirmed_profile_points_to_confirmation_first() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_unconfirmed_patient(&f.env.pool).await;
    let t = f.token(&p);
    assert_eq!(
        f.state_of(p.owner_care_recipient_id, &t).await,
        s(("not_uploaded", false, "confirm_profile"))
    );
    let family = new_family_member(&f.env.pool, p.account_id).await;
    assert_eq!(
        f.state_of(family, &t).await,
        s(("not_uploaded", false, "confirm_profile"))
    );
}

// trace: KU-03, ADR-012 butir 4, coding-standards §7.3 butir 5 (penerima layanan akun lain, termasuk anggota
// keluarga dan yang terhapus, dijawab sama dengan ID yang tidak ada; path bukan UUID juga 404)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_or_unknown_recipient_is_not_found() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let a = new_patient(&f.env.pool).await;
    let b = new_patient(&f.env.pool).await;
    let b_family = new_family_member(&f.env.pool, b.account_id).await;
    let a_deleted = new_family_member(&f.env.pool, a.account_id).await;
    sqlx::query!(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        a_deleted
    )
    .execute(&f.env.pool)
    .await
    .unwrap();
    // B disetujui: jawaban tetap 404, tidak membocorkan status.
    let b_req = f.submit(&b, b.owner_care_recipient_id, &f.token(&b)).await;
    decide_in_db(&f.env.pool, b_req, "approved", None).await;

    let t = f.token(&a);
    let baseline = f
        .eligibility(&foundation::new_id().to_string(), Some(&t))
        .await;
    assert_eq!((baseline.status, code(&baseline).as_str()), (404, "3001"));
    let strip = |r: &Resp| {
        let mut v: Value = r.json();
        v["metadata"]
            .as_object_mut()
            .unwrap()
            .remove("correlation_id");
        v
    };
    for target in [
        b.owner_care_recipient_id.to_string(),
        b_family.to_string(),
        a_deleted.to_string(),
        "bukan-uuid".to_string(),
    ] {
        let r = f.eligibility(&target, Some(&t)).await;
        assert_eq!(r.status, 404, "{target}: {}", r.body);
        assert_eq!(strip(&r), strip(&baseline), "{target}");
        assert!(!r.body.contains("approved"), "{target}");
    }
    common::assert_gagal(
        "GET",
        "/patient/v1/care-recipients/{care_recipient_id}/service-eligibility",
    );
    // Pemilik B tetap melihat datanya sendiri.
    assert_eq!(
        f.state_of(b.owner_care_recipient_id, &f.token(&b)).await,
        s(("approved", true, "choose_schedule"))
    );
}

// trace: coding-standards §7.3 butir 1-4 (tanpa token; realm lain, audience salah, kedaluwarsa → 401 2001; akun
// nonaktif → 2004; sesi dicabut → 2001; token admin pada endpoint pasien → 401), ADR-011 butir 8, KU-10
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejects_missing_invalid_inactive_revoked_and_admin_tokens() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(&f.env.pool).await;
    let cr = p.owner_care_recipient_id.to_string();
    let now = foundation::Clock::now(&SystemClock).unix_timestamp();
    let claims = |aud: &str, sid: &str, iat: i64, exp: i64| {
        json!({
            "iss": PASIEN_ISS, "aud": aud, "sub": p.subject, "typ": "Bearer",
            "sid": sid, "azp": "rs-pasien-mobile", "amr": ["pwd", "wa_otp"], "iat": iat, "exp": exp,
        })
    };
    let (_admin_id, admin_sub) =
        identity_support::new_admin(&f.env.pool, &authz::AdminSubRole::ALL).await;
    let invalid = [
        (
            "admin_realm",
            common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &p.subject),
        ),
        (
            "admin_account",
            common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub),
        ),
        (
            "wrong_audience",
            f.keys
                .pasien
                .sign(&claims(ADMIN_AUD, "sesi-uji", now - 5, now + 300))
                .unwrap(),
        ),
        (
            "expired",
            f.keys
                .pasien
                .sign(&claims(PASIEN_AUD, "sesi-uji", now - 900, now - 600))
                .unwrap(),
        ),
        (
            "no_second_factor",
            f.keys
                .pasien
                .sign(&json!({
                    "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": p.subject, "typ": "Bearer",
                    "sid": "sesi-uji", "azp": "rs-pasien-mobile", "amr": ["pwd"], "iat": now - 5, "exp": now + 300,
                }))
                .unwrap(),
        ),
    ];
    let r = f.eligibility(&cr, None).await;
    assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "tanpa token");
    for (why, tok) in &invalid {
        let r = f.eligibility(&cr, Some(tok)).await;
        assert_eq!(r.status, 401, "{why}: {}", r.body);
    }

    // Sesi dicabut: token sesi itu ditolak, sesi lain akun yang sama tetap berlaku.
    let sid = format!("sesi-dicabut-{}", files::random_hex(6));
    let revoked = f
        .keys
        .pasien
        .sign(&claims(PASIEN_AUD, &sid, now - 5, now + 300))
        .unwrap();
    let mut tx = f.env.pool.begin().await.unwrap();
    f.directory
        .record_revocation(
            &mut tx,
            p.account_id,
            &sid,
            RevocationReason::Logout,
            foundation::Clock::now(&SystemClock) + time::Duration::hours(1),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let r = f.eligibility(&cr, Some(&revoked)).await;
    assert_eq!((r.status, code(&r).as_str()), (401, "2001"), "{}", r.body);
    let r = f.eligibility(&cr, Some(&f.token(&p))).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Akun nonaktif.
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        p.account_id
    )
    .execute(&f.env.pool)
    .await
    .unwrap();
    let r = f.eligibility(&cr, Some(&f.token(&p))).await;
    assert_eq!((r.status, code(&r).as_str()), (401, "2004"), "{}", r.body);
}

// trace: US-107 AC1 (TC-US-107-2, -5: pemeriksaan di transaksi pemesanan sebelum pembayaran; baris penerima
// layanan terkunci sehingga penurunan status bersamaan menunggu), KU-03 (bukti relasi wajib)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn in_tx_check_locks_recipient_until_booking_commits() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(&f.env.pool).await;
    let t = f.token(&p);
    let cr = p.owner_care_recipient_id;
    let req = f.submit(&p, cr, &t).await;
    decide_in_db(&f.env.pool, req, "approved", None).await;

    let principals = Principals::start().await;
    let principal = principals.patient(&p, false).await;
    let owner = care_recipient_owner(&f.env.pool, cr).await.unwrap();
    let owned = care_recipient_access(
        &principal,
        "/uji/booking",
        cr,
        owner,
        Sensitivity::NonSensitive,
    )
    .unwrap();

    let mut booking = f.env.pool.begin().await.unwrap();
    let e = service_eligibility_in_tx(&mut booking, &owned)
        .await
        .unwrap();
    assert!(e.can_book);
    assert_eq!(e.next_step, ServiceNextStep::ChooseSchedule);
    assert_eq!(e.identity_status, "approved");

    // Selama transaksi pemesanan terbuka, perubahan baris penerima layanan (penunjuk permintaan efektif) menunggu.
    let mut other = f.env.pool.begin().await.unwrap();
    sqlx::query("SET LOCAL lock_timeout = '300ms'")
        .execute(&mut *other)
        .await
        .unwrap();
    let blocked = sqlx::query!(
        "UPDATE app.care_recipient SET full_name = full_name WHERE id = $1",
        cr
    )
    .execute(&mut *other)
    .await;
    assert!(blocked.is_err(), "UPDATE harus menunggu kunci FOR SHARE");
    other.rollback().await.unwrap();
    booking.commit().await.unwrap();

    // Penerima layanan lain akun ini (anggota keluarga belum diunggah) di transaksi: tidak dapat dipesan.
    let family = new_family_member(&f.env.pool, p.account_id).await;
    let owner = care_recipient_owner(&f.env.pool, family).await.unwrap();
    let owned = care_recipient_access(
        &principal,
        "/uji/booking",
        family,
        owner,
        Sensitivity::NonSensitive,
    )
    .unwrap();
    let mut booking = f.env.pool.begin().await.unwrap();
    let e = service_eligibility_in_tx(&mut booking, &owned)
        .await
        .unwrap();
    assert!(!e.can_book);
    assert_eq!(e.next_step, ServiceNextStep::UploadIdentity);
    booking.rollback().await.unwrap();

    // Penerima layanan akun lain tidak menghasilkan bukti relasi (404 sebelum gerbang).
    let q = new_patient(&f.env.pool).await;
    let owner = care_recipient_owner(&f.env.pool, q.owner_care_recipient_id)
        .await
        .unwrap();
    assert!(
        care_recipient_access(
            &principal,
            "/uji/booking",
            q.owner_care_recipient_id,
            owner,
            Sensitivity::NonSensitive,
        )
        .is_err()
    );
}
