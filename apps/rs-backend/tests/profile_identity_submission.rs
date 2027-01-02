//! F1-T60 (reference implementation US-106): service + repository pengajuan identitas terhadap PostgreSQL
//! 18 (role runtime `rs_app`), SeaweedFS, Valkey, dan database audit (relay + verifier).
//!
//! Skenario positif dan negatif modul T1 (coding-standards §7.3): NIK terenkripsi dengan AAD dan blind
//! index semua versi kunci, foto lewat slot unggah, UP-40 lintas akun (termasuk registri versi kunci lama),
//! foto terkunci saat menunggu, pembatalan mengembalikan status sebelumnya, batas NIK berlapis (akun, NIK
//! lintas akun, IP) dengan pesan umum, objek milik orang lain 404, gagal-tertutup tanpa IP klien dan saat
//! Valkey mati, serta event E-10 tanpa NIK lengkap.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod files;
mod identity_support;
mod valkey_support;

use crypto::{Container, ContainerType, EncryptionContext, Nik, load_data_key};
use foundation::Uuid;
use identity_support::{
    CLIENT_IP, Env, PATIENT_ROUTE, Principals, approve_in_db, audit_events, new_family_member,
    new_patient, request_count, slot_consumed_or_gone, synthetic_nik,
};
use rs_backend::modules::platform::api::{FileError, UploadPurpose, validate_upload};
use rs_backend::modules::profile::api::{
    IdentityServices, ProfileError, cancel_identity_submission, identity_status,
    submit_identity_document,
};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Ctx {
    env: Env,
    principals: Principals,
    services: IdentityServices,
}

async fn ctx() -> Ctx {
    let env = Env::start().await;
    let principals = Principals::start().await;
    let services = env.services();
    Ctx {
        env,
        principals,
        services,
    }
}

struct DocRow {
    nik_enc: Vec<u8>,
    nik_bidx: Vec<u8>,
    nik_bidx_key_version: i16,
    nik_last4: String,
    data_key_id: Uuid,
}

async fn document(pool: &PgPool, id: Uuid) -> DocRow {
    sqlx::query_as!(
        DocRow,
        "SELECT nik_enc, nik_bidx, nik_bidx_key_version, nik_last4, data_key_id \
         FROM app.identity_document WHERE id = $1",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

// trace: US-106 AC1, AC2 (NIK terenkripsi + blind index, status Menunggu verifikasi, E-10)
#[tokio::test]
async fn submission_encrypts_nik_and_moves_status_to_pending() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let before = identity_status(&c.services, &who, PATIENT_ROUTE, p.owner_care_recipient_id)
        .await
        .unwrap();
    assert_eq!(before.status, "not_uploaded");
    assert!(before.can_submit && !before.can_cancel);

    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(p.account_id).await;
    let accepted = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        p.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap();
    assert_eq!(accepted.status, "pending");

    // NIK tidak tersimpan teks terbuka; terbuka kembali hanya dengan AAD baris dan wadah dokumen ini.
    let doc = document(&c.env.pool, accepted.identity_document_id).await;
    assert!(!files::contains(&doc.nik_enc, nik.as_bytes()));
    assert_eq!(doc.nik_last4, &nik[12..]);
    assert_eq!(
        doc.nik_bidx_key_version, 2,
        "blind index memakai versi kunci terbaru"
    );
    let parsed = Nik::parse(&nik).unwrap();
    assert_eq!(
        doc.nik_bidx,
        c.env.blind_index.compute(&parsed).unwrap().value.to_vec()
    );
    let mut conn = c.env.pool.acquire().await.unwrap();
    let record = load_data_key(&mut conn, doc.data_key_id)
        .await
        .unwrap()
        .unwrap();
    let container = Container::new(
        ContainerType::IdentityDocument,
        accepted.identity_document_id,
    );
    let dk = c
        .env
        .keyring
        .open_data_key(&record, container)
        .await
        .unwrap();
    let plain = dk
        .open(
            EncryptionContext::IDENTITY_DOCUMENT_NIK,
            accepted.identity_document_id,
            &doc.nik_enc,
        )
        .unwrap();
    assert_eq!(plain.expose().as_slice(), nik.as_bytes());
    // Ciphertext yang dipindah ke baris lain tidak dapat dibuka (AAD, KEPUTUSAN-130).
    assert!(
        dk.open(
            EncryptionContext::IDENTITY_DOCUMENT_NIK,
            foundation::new_id(),
            &doc.nik_enc
        )
        .is_err()
    );
    assert!(slot_consumed_or_gone(&c.env.pool, slot).await);

    let after = identity_status(&c.services, &who, PATIENT_ROUTE, p.owner_care_recipient_id)
        .await
        .unwrap();
    assert_eq!(after.status, "pending");
    assert_eq!(after.nik_last4.as_deref(), Some(&nik[12..]));
    assert!(after.can_cancel && !after.can_submit);

    let events = audit_events("e_10", p.owner_care_recipient_id).await;
    let submitted: Vec<_> = events
        .iter()
        .filter(|e| e.event.body.action_name == "identity_document_submitted")
        .collect();
    assert_eq!(submitted.len(), 1);
    let body = &submitted[0].event.body;
    assert_eq!(body.outcome, "success");
    assert_eq!(body.source_ip, Some(CLIENT_IP));
    let raw = serde_json::to_string(&body.after_values).unwrap();
    assert!(raw.contains(&nik[12..]), "4 digit terakhir NIK tercatat");
    assert!(
        !raw.contains(&nik),
        "NIK lengkap tidak pernah masuk audit (PRD §7.3)"
    );
}

// trace: US-106 AC2
#[tokio::test]
async fn nik_not_sixteen_digits_is_rejected_before_anything_is_stored() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let slot = c.env.uploaded_slot(p.account_id).await;
    for bad in [
        "123456789012345",
        "12345678901234567",
        "99ab567890123456",
        "",
    ] {
        let err = submit_identity_document(
            &c.services,
            &who,
            PATIENT_ROUTE,
            p.owner_care_recipient_id,
            bad,
            slot,
            None,
        )
        .await
        .unwrap_err();
        let ProfileError::Validation(fields) = &err else {
            panic!("bukan galat validasi: {err:?}");
        };
        assert_eq!(fields[0].field, "nik");
        assert_eq!(fields[0].message, "NIK harus 16 digit angka");
    }
    assert_eq!(
        request_count(&c.env.pool, p.owner_care_recipient_id).await,
        0
    );
    assert!(
        !files::slot_consumed(&c.env.pool, slot).await,
        "slot tidak tersentuh"
    );
}

// trace: US-106 AC5 (foto terkunci saat menunggu; batal mengembalikan status), AB-05a b
#[tokio::test]
async fn pending_submission_locks_photo_until_cancelled_and_cancel_restores_previous_status() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let cr = p.owner_care_recipient_id;
    let first_nik = synthetic_nik();
    let s1 = c.env.uploaded_slot(p.account_id).await;
    let first =
        submit_identity_document(&c.services, &who, PATIENT_ROUTE, cr, &first_nik, s1, None)
            .await
            .unwrap();

    // Menunggu: pengajuan kedua ditolak, berkasnya dibuang, status tidak berubah.
    let s2 = c.env.uploaded_slot(p.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        cr,
        &synthetic_nik(),
        s2,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::SubmissionLocked), "{err:?}");
    assert_eq!(request_count(&c.env.pool, cr).await, 1);

    // Batal dari "Belum diunggah" → kembali "Belum diunggah".
    let v = cancel_identity_submission(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert_eq!(v.status, "not_uploaded");
    assert_eq!(v.nik_last4, None);
    // Membatalkan lagi tanpa pengajuan menunggu: konflik.
    let err = cancel_identity_submission(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap_err();
    assert!(matches!(err, ProfileError::TransitionConflict), "{err:?}");

    // Disetujui, lalu pengajuan NIK baru dari "Disetujui" (AB-05a a), lalu batal → "Disetujui" NIK lama.
    let s3 = c.env.uploaded_slot(p.account_id).await;
    let second =
        submit_identity_document(&c.services, &who, PATIENT_ROUTE, cr, &first_nik, s3, None)
            .await
            .unwrap();
    assert_ne!(
        second.identity_verification_request_id,
        first.identity_verification_request_id
    );
    approve_in_db(
        &c.env,
        cr,
        second.identity_verification_request_id,
        &first_nik,
        false,
    )
    .await;
    let approved = identity_status(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert_eq!(approved.status, "approved");
    assert!(approved.can_submit);

    let new_nik = synthetic_nik();
    let s4 = c.env.uploaded_slot(p.account_id).await;
    submit_identity_document(&c.services, &who, PATIENT_ROUTE, cr, &new_nik, s4, None)
        .await
        .unwrap();
    let pending = identity_status(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert_eq!(pending.status, "pending");
    assert_eq!(pending.nik_last4.as_deref(), Some(&new_nik[12..]));
    let restored = cancel_identity_submission(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert_eq!(restored.status, "approved");
    assert_eq!(
        restored.identity_verification_request_id,
        Some(second.identity_verification_request_id)
    );
    assert_eq!(restored.nik_last4.as_deref(), Some(&first_nik[12..]));

    let cancelled: Vec<_> = audit_events("e_10", cr)
        .await
        .into_iter()
        .filter(|e| e.event.body.action_name == "identity_submission_cancelled")
        .collect();
    assert_eq!(
        cancelled
            .iter()
            .filter(|e| e.event.body.outcome == "success")
            .count(),
        2
    );
    assert_eq!(
        cancelled
            .iter()
            .filter(|e| e.event.body.outcome == "failure")
            .count(),
        1,
        "batal tanpa pengajuan menunggu dicatat hasil gagal"
    );
}

// trace: US-106 AC5, US-201 AC5 (keputusan yang tersimpan lebih dulu menang atas pembatalan)
#[tokio::test]
async fn cancel_after_decision_is_rejected_and_status_kept() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let cr = p.owner_care_recipient_id;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(p.account_id).await;
    let s = submit_identity_document(&c.services, &who, PATIENT_ROUTE, cr, &nik, slot, None)
        .await
        .unwrap();
    approve_in_db(&c.env, cr, s.identity_verification_request_id, &nik, false).await;
    let err = cancel_identity_submission(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap_err();
    assert!(matches!(err, ProfileError::TransitionConflict), "{err:?}");
    let v = identity_status(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert_eq!(v.status, "approved");
    // F1-T69 (US-1501 AC1): pembatalan yang kalah tetap tercatat dengan hasil gagal dan field lengkap
    // (`audit_events` memeriksa kelengkapan semua event outbox).
    let failed: Vec<_> = audit_events("e_10", cr)
        .await
        .into_iter()
        .filter(|e| e.event.body.action_name == "identity_submission_cancelled")
        .collect();
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0].event.body.outcome, "failure");
}

// trace: US-106 AC4, UP-40, TD-10 (registri versi kunci lama tetap terdeteksi)
#[tokio::test]
async fn owner_nik_already_approved_elsewhere_is_rejected_with_general_message() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let a = new_patient(&c.env.pool).await;
    let b = new_patient(&c.env.pool).await;
    let who_a = c.principals.patient(&a, true).await;
    let who_b = c.principals.patient(&b, true).await;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(a.account_id).await;
    let s = submit_identity_document(
        &c.services,
        &who_a,
        PATIENT_ROUTE,
        a.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap();
    // Registri ditulis dengan kunci versi 1 (sebelum rotasi); keyring kini versi 1 dan 2.
    approve_in_db(
        &c.env,
        a.owner_care_recipient_id,
        s.identity_verification_request_id,
        &nik,
        true,
    )
    .await;

    let slot_b = c.env.uploaded_slot(b.account_id).await;
    let files_before = files::keys_under(&c.env.storage, "files/").await;
    let err = submit_identity_document(
        &c.services,
        &who_b,
        PATIENT_ROUTE,
        b.owner_care_recipient_id,
        &nik,
        slot_b,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
    assert_eq!(
        request_count(&c.env.pool, b.owner_care_recipient_id).await,
        0,
        "pengajuan tidak disimpan"
    );
    let v = identity_status(
        &c.services,
        &who_b,
        PATIENT_ROUTE,
        b.owner_care_recipient_id,
    )
    .await
    .unwrap();
    assert_eq!(v.status, "not_uploaded", "status identitas tidak berubah");
    // Berkas tervalidasi dibuang (discard_validated): hasil kode ulang tidak tersisa di bucket; slot
    // tetap ada tanpa `consumed_at` dan tidak dapat divalidasi ulang, lalu dibersihkan job pembersih
    // setelah kedaluwarsa (kontrak modul platform, TD-17).
    assert_eq!(
        files::keys_under(&c.env.storage, "files/").await,
        files_before,
        "hasil kode ulang foto pengajuan yang ditolak dibuang"
    );
    assert!(
        matches!(
            validate_upload(
                &c.env.pool,
                c.env.clock.as_ref(),
                &c.env.storage,
                b.account_id,
                slot_b,
                UploadPurpose::KtpPhoto,
            )
            .await,
            Err(FileError::NotFound)
        ),
        "slot pengajuan yang ditolak tidak dapat dipakai ulang"
    );

    // NIK yang sama sebagai anggota keluarga di akun lain tetap boleh (UP-40).
    let family = new_family_member(&c.env.pool, b.account_id).await;
    let slot_f = c.env.uploaded_slot(b.account_id).await;
    let f = submit_identity_document(
        &c.services,
        &who_b,
        PATIENT_ROUTE,
        family,
        &nik,
        slot_f,
        None,
    )
    .await
    .unwrap();
    assert_eq!(f.status, "pending");
}

// trace: US-106 AC4 (batas berlapis: per akun 3/24 jam lalu ditahan, pesan umum sama, penahanan tanpa
// menyentuh berkas maupun registri)
#[tokio::test]
async fn three_rejections_hold_the_account_and_hold_skips_validation() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let attacker = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&attacker, true).await;
    // Tiga NIK berbeda yang sudah disetujui sebagai pemilik akun lain.
    let mut niks = Vec::new();
    for _ in 0..3 {
        let o = new_patient(&c.env.pool).await;
        let who_o = c.principals.patient(&o, true).await;
        let n = synthetic_nik();
        let slot = c.env.uploaded_slot(o.account_id).await;
        let s = submit_identity_document(
            &c.services,
            &who_o,
            PATIENT_ROUTE,
            o.owner_care_recipient_id,
            &n,
            slot,
            None,
        )
        .await
        .unwrap();
        approve_in_db(
            &c.env,
            o.owner_care_recipient_id,
            s.identity_verification_request_id,
            &n,
            false,
        )
        .await;
        niks.push(n);
    }
    for n in &niks {
        let slot = c.env.uploaded_slot(attacker.account_id).await;
        let err = submit_identity_document(
            &c.services,
            &who,
            PATIENT_ROUTE,
            attacker.owner_care_recipient_id,
            n,
            slot,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProfileError::NikUnavailable));
    }
    // Ditahan 24 jam: NIK baru yang sah pun dijawab pesan umum yang sama, tanpa validasi foto.
    let slot = c.env.uploaded_slot(attacker.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        attacker.owner_care_recipient_id,
        &synthetic_nik(),
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
    assert!(
        !files::slot_consumed(&c.env.pool, slot).await,
        "penahanan sebelum validasi berkas"
    );
    assert_eq!(
        request_count(&c.env.pool, attacker.owner_care_recipient_id).await,
        0
    );
}

// trace: US-106 AC4 (per NIK lintas akun: 3 penolakan NIK yang sama dari akun mana pun → NIK ditahan)
#[tokio::test]
async fn same_nik_rejected_three_times_across_accounts_is_held_for_everyone() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let holder = new_patient(&c.env.pool).await;
    let who_h = c.principals.patient(&holder, true).await;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(holder.account_id).await;
    let s = submit_identity_document(
        &c.services,
        &who_h,
        PATIENT_ROUTE,
        holder.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap();
    approve_in_db(
        &c.env,
        holder.owner_care_recipient_id,
        s.identity_verification_request_id,
        &nik,
        false,
    )
    .await;
    for _ in 0..3 {
        let x = new_patient(&c.env.pool).await;
        let who_x = c.principals.patient(&x, true).await;
        let slot = c.env.uploaded_slot(x.account_id).await;
        let err = submit_identity_document(
            &c.services,
            &who_x,
            PATIENT_ROUTE,
            x.owner_care_recipient_id,
            &nik,
            slot,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProfileError::NikUnavailable));
    }
    // Akun keempat (belum pernah ditolak) ditolak lewat penahanan NIK, sebelum validasi berkas.
    let y = new_patient(&c.env.pool).await;
    let who_y = c.principals.patient(&y, true).await;
    let slot = c.env.uploaded_slot(y.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who_y,
        PATIENT_ROUTE,
        y.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable));
    assert!(!files::slot_consumed(&c.env.pool, slot).await);
}

// trace: US-106 AC4 (per alamat IP 10 penolakan per 24 jam)
#[tokio::test]
async fn ten_rejections_from_one_ip_hold_that_ip() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let holder = new_patient(&c.env.pool).await;
    let who_h = c.principals.patient(&holder, true).await;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(holder.account_id).await;
    let s = submit_identity_document(
        &c.services,
        &who_h,
        PATIENT_ROUTE,
        holder.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap();
    approve_in_db(
        &c.env,
        holder.owner_care_recipient_id,
        s.identity_verification_request_id,
        &nik,
        false,
    )
    .await;
    // Penahanan per NIK (3) akan lebih dulu berlaku untuk NIK yang sama, jadi penghitung IP dinaikkan
    // langsung untuk menguji ambang IP secara terpisah.
    let client = c.env.valkey.client(Duration::from_millis(500));
    for _ in 0..10 {
        client
            .incr(&format!("rs:profile:nik-limit:ip:{CLIENT_IP}:count"))
            .await
            .unwrap();
    }
    let fresh = new_patient(&c.env.pool).await;
    let who_f = c.principals.patient(&fresh, true).await;
    let slot = c.env.uploaded_slot(fresh.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who_f,
        PATIENT_ROUTE,
        fresh.owner_care_recipient_id,
        &synthetic_nik(),
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
    assert!(!files::slot_consumed(&c.env.pool, slot).await);
}

// trace: KU-03 (ganti ID: milik orang lain dan tidak ada dijawab sama), US-201 AC6
#[tokio::test]
async fn foreign_or_unknown_care_recipient_is_not_found() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let a = new_patient(&c.env.pool).await;
    let b = new_patient(&c.env.pool).await;
    let who_a = c.principals.patient(&a, true).await;
    for target in [b.owner_care_recipient_id, foundation::new_id()] {
        let slot = c.env.uploaded_slot(a.account_id).await;
        let err = submit_identity_document(
            &c.services,
            &who_a,
            PATIENT_ROUTE,
            target,
            &synthetic_nik(),
            slot,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProfileError::NotFound), "{err:?}");
        assert!(!files::slot_consumed(&c.env.pool, slot).await);
        assert!(matches!(
            identity_status(&c.services, &who_a, PATIENT_ROUTE, target)
                .await
                .unwrap_err(),
            ProfileError::NotFound
        ));
        assert!(matches!(
            cancel_identity_submission(&c.services, &who_a, PATIENT_ROUTE, target)
                .await
                .unwrap_err(),
            ProfileError::NotFound
        ));
    }
    assert_eq!(
        request_count(&c.env.pool, b.owner_care_recipient_id).await,
        0
    );
}

// trace: TD-22 (tanpa IP klien: gagal-tertutup sebelum ada efek), coding-standards §4.4 butir 1
#[tokio::test]
async fn missing_client_ip_fails_closed_without_side_effects() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, false).await;
    let slot = c.env.uploaded_slot(p.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        p.owner_care_recipient_id,
        &synthetic_nik(),
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::Internal(_)), "{err:?}");
    assert_eq!(
        request_count(&c.env.pool, p.owner_care_recipient_id).await,
        0
    );
    assert!(!files::slot_consumed(&c.env.pool, slot).await);
}

// trace: US-106 AC4 (kontrol batas tidak dilewati diam-diam: Valkey mati = 503)
#[tokio::test]
async fn valkey_unavailable_fails_closed() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let services = IdentityServices::new(
        c.env.pool.clone(),
        Arc::clone(&c.env.clock),
        Arc::clone(&c.env.storage),
        c.env.keyring.clone(),
        Arc::clone(&c.env.blind_index),
        valkey::Valkey::connect_lazy(&valkey::ValkeyConfig {
            url: valkey_support::dead_url(),
            op_timeout: Duration::from_millis(200),
        })
        .unwrap(),
    );
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let slot = c.env.uploaded_slot(p.account_id).await;
    let err = submit_identity_document(
        &services,
        &who,
        PATIENT_ROUTE,
        p.owner_care_recipient_id,
        &synthetic_nik(),
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::Database), "{err:?}");
    assert_eq!(
        request_count(&c.env.pool, p.owner_care_recipient_id).await,
        0
    );
}

/// Penghitung penolakan di Valkey diisi langsung tanpa kunci penahanan: meniru kegagalan `SET` kunci
/// penahanan tepat saat ambang tercapai (review N1 F1-T60).
async fn set_counter(c: &Ctx, key: &str, value: &[u8]) {
    c.env
        .valkey
        .client(Duration::from_millis(500))
        .set(key, value, Duration::from_secs(600))
        .await
        .unwrap();
}

// trace: US-106 AC4 (penahanan tetap berlaku bila kunci penahanan gagal ditulis saat ambang tercapai:
// penghitung >= ambang sudah menahan, per akun dan per NIK lintas akun)
#[tokio::test]
async fn counter_at_threshold_holds_even_without_hold_key() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;

    // Per akun: 3 penolakan tercatat, kunci penahanan tidak ada.
    let a = new_patient(&c.env.pool).await;
    let who_a = c.principals.patient(&a, true).await;
    let account_key = format!(
        "rs:profile:nik-limit:account:{}:count",
        a.account_id.hyphenated()
    );
    set_counter(&c, &account_key, b"3").await;
    let slot = c.env.uploaded_slot(a.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who_a,
        PATIENT_ROUTE,
        a.owner_care_recipient_id,
        &synthetic_nik(),
        slot,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
    assert_eq!(
        request_count(&c.env.pool, a.owner_care_recipient_id).await,
        0
    );
    assert!(
        !files::slot_consumed(&c.env.pool, slot).await,
        "penahanan diputuskan sebelum foto divalidasi"
    );

    // Per NIK lintas akun: 3 penolakan untuk NIK ini (kunci = SHA-256 blind index versi terbaru).
    let b = new_patient(&c.env.pool).await;
    let who_b = c.principals.patient(&b, true).await;
    let nik = synthetic_nik();
    let bidx = c
        .env
        .blind_index
        .compute(&Nik::parse(&nik).unwrap())
        .unwrap();
    let digest: String = crypto::sha256(&bidx.value)
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect();
    set_counter(
        &c,
        &format!("rs:profile:nik-limit:nik:{digest}:count"),
        b"3",
    )
    .await;
    let slot_b = c.env.uploaded_slot(b.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who_b,
        PATIENT_ROUTE,
        b.owner_care_recipient_id,
        &nik,
        slot_b,
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
    assert_eq!(
        request_count(&c.env.pool, b.owner_care_recipient_id).await,
        0
    );

    // Di bawah ambang (2) tidak menahan.
    let d = new_patient(&c.env.pool).await;
    let who_d = c.principals.patient(&d, true).await;
    let d_key = format!(
        "rs:profile:nik-limit:account:{}:count",
        d.account_id.hyphenated()
    );
    set_counter(&c, &d_key, b"2").await;
    let slot_d = c.env.uploaded_slot(d.account_id).await;
    let ok = submit_identity_document(
        &c.services,
        &who_d,
        PATIENT_ROUTE,
        d.owner_care_recipient_id,
        &synthetic_nik(),
        slot_d,
        None,
    )
    .await
    .unwrap();
    assert_eq!(ok.status, "pending");
}

// trace: US-106 AC4 ("lebih dari 20 penolakan per jam di seluruh sistem memicu peringatan di security log";
// TD-696; "setiap penahanan tercatat sebagai kejadian keamanan"). Penolakan ke-20 dalam satu jam belum memicu;
// ke-21 memicu tepat satu peringatan; ke-22 tidak
// mengulanginya. Jam tetap agar kunci jam penghitung global tidak berganti di tengah test. Runtime satu
// thread: subscriber penangkap log berlaku di thread yang sama dengan pemanggilan service.
#[tokio::test(flavor = "current_thread")]
async fn more_than_twenty_rejections_an_hour_raise_one_security_alert() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};

    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let now = c.env.clock.now();
    let fixed: Arc<dyn foundation::Clock> = Arc::new(foundation::FixedClock::new(now));
    let services = IdentityServices::new(
        c.env.pool.clone(),
        Arc::clone(&fixed),
        Arc::clone(&c.env.storage),
        c.env.keyring.clone(),
        Arc::clone(&c.env.blind_index),
        c.env.valkey.client(Duration::from_millis(500)),
    );

    // NIK pemilik akun yang sudah disetujui di akun lain: setiap pengajuan berikutnya ditolak.
    let holder = new_patient(&c.env.pool).await;
    let who_h = c.principals.patient(&holder, true).await;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(holder.account_id).await;
    let s = submit_identity_document(
        &services,
        &who_h,
        PATIENT_ROUTE,
        holder.owner_care_recipient_id,
        &nik,
        slot,
        None,
    )
    .await
    .unwrap();
    approve_in_db(
        &c.env,
        holder.owner_care_recipient_id,
        s.identity_verification_request_id,
        &nik,
        false,
    )
    .await;

    // 19 penolakan sistem sudah tercatat pada jam berjalan (kunci = jam Unix dari jam service).
    let hour = now.unix_timestamp().div_euclid(3600);
    set_counter(&c, &format!("rs:profile:nik-limit:global:{hour}"), b"19").await;

    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Api, LogLevel::Info, Arc::clone(&fixed)).with_sinks(
        Arc::new(MemorySink::default()) as Arc<dyn LogSink>,
        Arc::new(sec.clone()) as Arc<dyn LogSink>,
    );
    let guard = set_default_for_test(layer);
    let is_surge = |l: &String| l.contains("\"event_type\":\"identity_rejection_surge\"");
    let mut surges_after = Vec::new();
    // Tiga akun berbeda, NIK sama: penolakan ke-20, ke-21, ke-22 (penahanan per NIK baru berlaku
    // setelah penolakan ketiga, jadi ketiganya masih diperiksa ke registri).
    for _ in 0..3 {
        let p = new_patient(&c.env.pool).await;
        let who = c.principals.patient(&p, true).await;
        let slot = c.env.uploaded_slot(p.account_id).await;
        let err = submit_identity_document(
            &services,
            &who,
            PATIENT_ROUTE,
            p.owner_care_recipient_id,
            &nik,
            slot,
            None,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, ProfileError::NikUnavailable), "{err:?}");
        surges_after.push(sec.lines().iter().filter(|l| is_surge(l)).count());
    }
    drop(guard);
    let log = sec.text();
    assert_eq!(
        surges_after,
        vec![0, 1, 1],
        "peringatan sekali, tepat saat melewati 20: {log}"
    );
    let surge = sec.lines().into_iter().find(is_surge).unwrap();
    assert!(surge.contains("\"rejections_this_hour\":21"), "{surge}");
    // "Setiap penahanan tercatat sebagai kejadian keamanan": penolakan ketiga NIK yang sama menahan NIK itu (sekali).
    let holds: Vec<String> = sec
        .lines()
        .into_iter()
        .filter(|l| l.contains("\"event_type\":\"identity_submission_held\""))
        .collect();
    assert_eq!(holds.len(), 1, "{log}");
    assert!(holds[0].contains("\"scope\":\"identity_number\""), "{log}");
    assert!(
        !log.contains(&nik),
        "NIK lengkap tidak boleh masuk security log"
    );
}

struct SelfieDocRow {
    file_id: Uuid,
    selfie_file_id: Option<Uuid>,
}

struct StoredFileRow {
    category: String,
    bucket: String,
    container_type: Option<String>,
    container_id: Option<Uuid>,
}

async fn stored_file(pool: &PgPool, id: Uuid) -> StoredFileRow {
    sqlx::query_as!(
        StoredFileRow,
        "SELECT category, bucket, container_type, container_id FROM app.stored_file WHERE id = $1",
        id
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

// trace: KEPUTUSAN-4007 (swafoto memegang KTP untuk akun yang terhubung ke perusahaan), US-106 AC1, ADR-018
#[tokio::test]
async fn owner_submission_with_selfie_stores_it_in_the_document_container() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let cr = p.owner_care_recipient_id;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(p.account_id).await;
    let selfie_slot = c.env.uploaded_slot(p.account_id).await;
    let accepted = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        cr,
        &nik,
        slot,
        Some(selfie_slot),
    )
    .await
    .unwrap();
    let doc = sqlx::query_as!(
        SelfieDocRow,
        "SELECT file_id, selfie_file_id FROM app.identity_document WHERE id = $1",
        accepted.identity_document_id
    )
    .fetch_one(&c.env.pool)
    .await
    .unwrap();
    let selfie_id = doc.selfie_file_id.expect("swafoto tercatat");
    assert_ne!(selfie_id, doc.file_id);
    let selfie = stored_file(&c.env.pool, selfie_id).await;
    assert_eq!(selfie.category, "ktp_selfie");
    assert_eq!(selfie.bucket, "identity_document");
    assert_eq!(selfie.container_type.as_deref(), Some("identity_document"));
    assert_eq!(selfie.container_id, Some(accepted.identity_document_id));
    assert!(slot_consumed_or_gone(&c.env.pool, selfie_slot).await);

    let status = identity_status(&c.services, &who, PATIENT_ROUTE, cr)
        .await
        .unwrap();
    assert!(status.selfie_included);

    let events = audit_events("e_10", cr).await;
    let body = &events
        .iter()
        .find(|e| e.event.body.action_name == "identity_document_submitted")
        .unwrap()
        .event
        .body;
    let raw = serde_json::to_string(&body.after_values).unwrap();
    assert!(raw.contains("selfie") && raw.contains("included"), "{raw}");
    assert!(!raw.contains(&nik));

    // Gerbang lintas modul: yang disetujui dengan swafoto terbaca `selfie_verified`.
    approve_in_db(
        &c.env,
        cr,
        accepted.identity_verification_request_id,
        &nik,
        false,
    )
    .await;
    let mut conn = c.env.pool.acquire().await.unwrap();
    let verified = rs_backend::modules::profile::api::verified_identities(&mut conn, &[cr])
        .await
        .unwrap();
    assert!(verified.get(&cr).unwrap().selfie_verified);
}

// trace: KEPUTUSAN-4007 (akun yang tidak tertaut perusahaan tidak terdampak: swafoto opsional), US-106 AC1
#[tokio::test]
async fn submission_without_selfie_is_still_accepted_but_not_selfie_verified() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let cr = p.owner_care_recipient_id;
    let nik = synthetic_nik();
    let slot = c.env.uploaded_slot(p.account_id).await;
    let accepted = submit_identity_document(&c.services, &who, PATIENT_ROUTE, cr, &nik, slot, None)
        .await
        .unwrap();
    assert_eq!(accepted.status, "pending");
    assert!(
        !identity_status(&c.services, &who, PATIENT_ROUTE, cr)
            .await
            .unwrap()
            .selfie_included
    );
    approve_in_db(
        &c.env,
        cr,
        accepted.identity_verification_request_id,
        &nik,
        false,
    )
    .await;
    let mut conn = c.env.pool.acquire().await.unwrap();
    let verified = rs_backend::modules::profile::api::verified_identities(&mut conn, &[cr])
        .await
        .unwrap();
    let v = verified
        .get(&cr)
        .expect("tetap Disetujui untuk layanan lain");
    assert!(
        !v.selfie_verified,
        "tanpa swafoto: gagal-tertutup di gerbang korporat"
    );
}

// trace: KEPUTUSAN-4007 (NEG: swafoto hanya pemilik akun, berkas berbeda, berkas sah), gagal tanpa efek
#[tokio::test]
async fn invalid_selfie_is_rejected_without_side_effects() {
    let _g = SERIAL.lock().await;
    let c = ctx().await;
    let p = new_patient(&c.env.pool).await;
    let who = c.principals.patient(&p, true).await;
    let cr = p.owner_care_recipient_id;

    // Anggota keluarga: ditolak sebelum berkas apa pun disentuh.
    let member = new_family_member(&c.env.pool, p.account_id).await;
    let slot = c.env.uploaded_slot(p.account_id).await;
    let selfie = c.env.uploaded_slot(p.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        member,
        &synthetic_nik(),
        slot,
        Some(selfie),
    )
    .await
    .unwrap_err();
    match &err {
        ProfileError::Validation(fields) => {
            assert_eq!(fields.len(), 1);
            assert_eq!(fields[0].field, "selfie_upload_slot_id");
            assert_eq!(fields[0].code, "not_allowed");
        }
        other => panic!("{other:?}"),
    }
    assert!(!files::slot_consumed(&c.env.pool, slot).await);
    assert!(!files::slot_consumed(&c.env.pool, selfie).await);
    assert_eq!(request_count(&c.env.pool, member).await, 0);

    // Slot yang sama untuk foto KTP dan swafoto.
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        cr,
        &synthetic_nik(),
        slot,
        Some(slot),
    )
    .await
    .unwrap_err();
    match &err {
        ProfileError::Validation(fields) => assert_eq!(fields[0].code, "same_as_document"),
        other => panic!("{other:?}"),
    }
    assert!(!files::slot_consumed(&c.env.pool, slot).await);

    // Swafoto belum diunggah: pengajuan gagal, foto KTP yang sudah tervalidasi ikut dibuang, status tidak berubah.
    let empty = c.env.empty_slot(p.account_id).await;
    let err = submit_identity_document(
        &c.services,
        &who,
        PATIENT_ROUTE,
        cr,
        &synthetic_nik(),
        slot,
        Some(empty),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, ProfileError::File(_)), "{err:?}");
    assert_eq!(request_count(&c.env.pool, cr).await, 0);
    assert_eq!(
        identity_status(&c.services, &who, PATIENT_ROUTE, cr)
            .await
            .unwrap()
            .status,
        "not_uploaded"
    );
    assert!(audit_events("e_10", cr).await.is_empty());
}
