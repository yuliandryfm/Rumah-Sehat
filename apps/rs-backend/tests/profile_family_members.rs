//! Anggota keluarga `/patient/v1` (US-108 tambah, US-109 ubah dan hapus) lewat HTTP sungguhan: router lengkap
//! proses `api` (penegak kebijakan, validator token realm `pasien` dengan kunci realm uji, resolver akun dan penjaga
//! sesi di atas PostgreSQL, E-05 hasil gagal lewat `AuditDenialRecorder`), PostgreSQL efemeral (role runtime
//! `rs_api`), SeaweedFS dan Valkey efemeral. Teks persetujuan anggota keluarga = seed draf migrasi 20261216410000.
//!
//! Skenario: alur dewasa (KTP + pernyataan) dan anak (Kartu Keluarga + persetujuan orang tua/wali) ditentukan dari
//! tanggal lahir (AC1, AC2, AC6); persetujuan tidak dipilih atau versi basi ditolak tanpa efek (AC3); NIK pemilik
//! akun atau NIK ganda di akun yang sama ditolak `3216`, NIK yang sama di akun lain diterima (AC4, AC5,
//! TC-US-108-7); ubah nama saat Disetujui kembali Menunggu verifikasi (US-109 AC1); perpindahan kelompok usia
//! ditolak `3217`; hapus = soft delete dan tambah ulang NIK yang sama = entri baru (US-109 AC3, AC4); batas jumlah
//! `3218`; ID milik akun lain, ID pemilik akun, dan ID tak dikenal = `404` identik (KU-03) dengan E-05 hasil gagal;
//! audit E-15, E-13, E-10, E-16 tanpa data pribadi. Tanpa variabel database atau Docker, test GAGAL.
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

use authz::DenialSink;
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{
    Env, Patient, audit_events, new_family_member, new_patient, new_unconfirmed_patient,
    synthetic_nik,
};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::identity::api::{AccountDirectory, RevocationReason};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;

const MEMBERS: &str = "/patient/v1/family-members";
const REQUIREMENTS: &str = "/patient/v1/family-member-requirements";
const HISTORY_RECIPIENTS: &str = "/patient/v1/history-recipients";
/// Tanggal lahir dewasa dan anak (batas usia dewasa 17 tahun, `[USER]` KEPUTUSAN-2804).
const ADULT_BIRTH: &str = "1991-02-02";
const CHILD_BIRTH: &str = "2018-05-20";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    env: Env,
    addr: SocketAddr,
    keys: TestKeys,
    relay: PgPool,
    directory: Arc<AccountDirectory>,
}

async fn relay_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_RELAY_URL tidak diset: jalankan lewat scripts/db-ephemeral.sh")
        });
    PgPoolOptions::new()
        .max_connections(2)
        .connect(url.expose())
        .await
        .unwrap()
}

impl Fixture {
    async fn new() -> Self {
        Self::with_drafts(false).await
    }

    async fn with_drafts(reject: bool) -> Self {
        Self::build(reject, false).await
    }

    /// Jam server dibekukan di saat ini: tanggal WIB "hari ini" server dan test pasti sama (tanpa balapan tengah
    /// malam) untuk test batas ulang tahun (KEPUTUSAN-2808).
    async fn frozen() -> Self {
        Self::build(false, true).await
    }

    async fn build(reject: bool, frozen: bool) -> Self {
        let mut env = Env::start().await;
        if frozen {
            env.clock = Arc::new(FixedClock::new(SystemClock.now()));
        }
        let keys = TestKeys::generate();
        let mut state = AppState::new(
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
        if reject {
            state = state.reject_consent_drafts();
        }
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
            relay: relay_pool().await,
            directory,
        }
    }

    fn token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    fn pool(&self) -> &PgPool {
        &self.env.pool
    }

    async fn send(&self, method: &str, path: &str, token: &str, body: Option<&Value>) -> Resp {
        let auth = format!("Authorization: Bearer {token}");
        match body {
            None => request(self.addr, method, path, &[&auth]).await,
            Some(b) => request_json(self.addr, method, path, &[&auth], b).await,
        }
    }

    /// Persyaratan untuk tanggal lahir `birth`: (versi teks, butir wajib).
    async fn consent(&self, t: &str, birth: &str) -> (String, String) {
        let r = self
            .send(
                "GET",
                &format!("{REQUIREMENTS}?birth_date={birth}"),
                t,
                None,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let c = &r.json()["data"]["consent"];
        (
            c["consent_text_version_id"].as_str().unwrap().to_string(),
            c["items"][0]["consent_item_id"]
                .as_str()
                .unwrap()
                .to_string(),
        )
    }

    /// Badan tambah anggota keluarga lengkap (persetujuan dipilih) dengan slot unggah baru milik `p`.
    async fn add_body(&self, p: &Patient, birth: &str, nik: &str) -> Value {
        let (version, item) = self.consent(&self.token(p), birth).await;
        let slot = self.env.uploaded_slot(p.account_id).await;
        json!({
            "full_name": "Anggota Sintetis",
            "relationship": if birth == CHILD_BIRTH { "child" } else { "spouse" },
            "birth_date": birth,
            "sex": "female",
            "nik": nik,
            "upload_slot_id": slot.hyphenated().to_string(),
            "consent_text_version_id": version,
            "accepted_consent_item_ids": [item],
        })
    }

    async fn add(&self, p: &Patient, birth: &str, nik: &str) -> Resp {
        let body = self.add_body(p, birth, nik).await;
        self.send("POST", MEMBERS, &self.token(p), Some(&body))
            .await
    }

    async fn add_ok(&self, p: &Patient, birth: &str, nik: &str) -> Uuid {
        let r = self.add(p, birth, nik).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["care_recipient_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }

    async fn member_count(&self, p: &Patient) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.care_recipient cr JOIN app.patient pt ON pt.id = cr.patient_id
               WHERE pt.account_id = $1 AND NOT cr.is_account_owner"#,
            p.account_id
        )
        .fetch_one(self.pool())
        .await
        .unwrap()
    }
}

fn member_path(id: Uuid) -> String {
    format!("{MEMBERS}/{id}")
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
        .map(|a| {
            a.iter()
                .map(|e| {
                    (
                        e["field"].as_str().unwrap_or_default().to_string(),
                        e["code"].as_str().unwrap_or_default().to_string(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Dokumen permintaan efektif anggota keluarga: (jenis dokumen, kategori berkas, status).
async fn effective_document(pool: &PgPool, member: Uuid) -> (String, String, String) {
    let row = sqlx::query!(
        r#"SELECT d.document_type, f.category, s.status
           FROM app.care_recipient cr
           JOIN app.identity_verification_request r ON r.id = cr.latest_verification_request_id
           JOIN app.identity_document d ON d.id = r.identity_document_id
           JOIN app.stored_file f ON f.id = d.file_id
           JOIN app.identity_verification_request_state s ON s.identity_verification_request_id = r.id
           WHERE cr.id = $1"#,
        member
    )
    .fetch_one(pool)
    .await
    .unwrap();
    (row.document_type, row.category, row.status)
}

/// Bukti persetujuan anggota keluarga: (pasien, kode butir, kanal).
async fn consent_records(pool: &PgPool, member: Uuid) -> Vec<(Option<Uuid>, String, String)> {
    sqlx::query!(
        r#"SELECT r.patient_id, i.item_code, r.channel
           FROM app.consent_record r JOIN app.consent_item i ON i.id = r.consent_item_id
           WHERE r.care_recipient_id = $1 AND r.action = 'granted'"#,
        member
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| (r.patient_id, r.item_code, r.channel))
    .collect()
}

/// Persetujuan tiruan langsung di database (event v2 + proyeksi), tanpa registri NIK pemilik akun karena anggota
/// keluarga tidak masuk registri (UP-40). Keputusan Verifikator sungguhan diuji di F1-T62.
async fn approve_member(pool: &PgPool, member: Uuid) {
    let request_id: Uuid = sqlx::query_scalar!(
        r#"SELECT latest_verification_request_id AS "id!" FROM app.care_recipient WHERE id = $1"#,
        member
    )
    .fetch_one(pool)
    .await
    .unwrap();
    let mut tx = pool.begin().await.unwrap();
    sqlx::query!(
        "INSERT INTO app.identity_verification_request_status_event \
             (id, identity_verification_request_id, version, from_status, to_status, actor_type, correlation_id) \
         VALUES ($1, $2, 2, 'pending', 'approved', 'rs_admin', $3)",
        new_id(),
        request_id,
        new_id(),
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query!(
        "UPDATE app.identity_verification_request_state SET status = 'approved', version = 2 \
         WHERE identity_verification_request_id = $1 AND version = 1",
        request_id
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// E-05 hasil gagal di `audit_outbox` untuk subjek `subject` (dicatat asinkron oleh `DenialSink`).
async fn e05_failures(relay: &PgPool, subject: Uuid) -> i64 {
    for _ in 0..50 {
        let n = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.audit_outbox
               WHERE payload ->> 'event_code' = 'e_05'
                 AND payload -> 'subjects' -> 0 ->> 'subject_id' = $1"#,
            subject.hyphenated().to_string(),
        )
        .fetch_one(relay)
        .await
        .unwrap();
        if n > 0 {
            return n;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    0
}

fn names(events: &[audit_store::StoredEvent]) -> Vec<String> {
    events
        .iter()
        .map(|e| e.event.body.action_name.clone())
        .collect()
}

// trace: TC-US-108-1, TC-US-108-6 (US-108 AC1, AC6: dewasa ditentukan dari tanggal lahir; KTP + pernyataan →
// Menunggu verifikasi), PRD §7 E-15/E-13/E-10
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adult_member_is_added_pending_with_statement_and_audit() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);

    let r = f
        .send(
            "GET",
            &format!("{REQUIREMENTS}?birth_date={ADULT_BIRTH}"),
            &t,
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(d["age_group"], "adult");
    assert_eq!(d["document_type"], "ktp");
    assert_eq!(d["consent"]["consent_type"], "family_adult_statement");
    assert_eq!(d["consent"]["items"][0]["is_required"], true);
    assert!(d["consent"]["draft_notice"].is_string());
    // KEPUTUSAN-2805 (TD-1903): teks berlaku = DRAF 0.2 (migrasi 20261225610000), tetap bertanda draf.
    assert_eq!(d["consent"]["version_label"], "0.2-draf");
    assert!(
        d["consent"]["items"][0]["label"]
            .as_str()
            .unwrap()
            .starts_with("[DRAF]")
    );
    common::assert_sukses("GET", "/patient/v1/family-member-requirements");

    let nik = synthetic_nik();
    let r = f.add(&p, ADULT_BIRTH, &nik).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(code(&r), "0000");
    assert!(!r.body.contains(&nik), "NIK tidak pernah ada di respons");
    let d = r.json()["data"].clone();
    assert_eq!(d["identity_status"], "pending");
    assert_eq!(d["age_group"], "adult");
    assert_eq!(d["document_type"], "ktp");
    assert_eq!(d["relationship"], "spouse");
    assert_eq!(d["nik_last4"], nik[12..]);
    common::assert_sukses("POST", "/patient/v1/family-members");
    let member: Uuid = d["care_recipient_id"].as_str().unwrap().parse().unwrap();

    let r = f.send("GET", MEMBERS, &t, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0]["care_recipient_id"],
        member.hyphenated().to_string()
    );
    common::assert_sukses("GET", "/patient/v1/family-members");
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["full_name"], "Anggota Sintetis");
    common::assert_sukses("GET", "/patient/v1/family-members/{care_recipient_id}");
    // Status identitas anggota keluarga juga terbaca lewat endpoint identitas yang ada (AB-05).
    let r = f
        .send(
            "GET",
            &format!("/patient/v1/care-recipients/{member}/identity"),
            &t,
            None,
        )
        .await;
    assert_eq!(r.json()["data"]["status"], "pending", "{}", r.body);

    assert_eq!(
        effective_document(f.pool(), member).await,
        ("ktp".into(), "ktp_photo".into(), "pending".into())
    );
    let patient_id: Uuid = sqlx::query_scalar!(
        "SELECT id FROM app.patient WHERE account_id = $1",
        p.account_id
    )
    .fetch_one(f.pool())
    .await
    .unwrap();
    assert_eq!(
        consent_records(f.pool(), member).await,
        [(
            Some(patient_id),
            "family_adult_statement".to_string(),
            "patient_app".to_string()
        )]
    );

    assert_eq!(
        names(&audit_events("e_15", member).await),
        ["family_member_added"]
    );
    assert_eq!(
        names(&audit_events("e_13", member).await),
        ["consent_granted"]
    );
    assert_eq!(
        names(&audit_events("e_10", member).await),
        ["identity_document_submitted"]
    );
    let added = audit_events("e_15", member).await;
    let body = &added[0].event.body;
    assert_eq!(body.object_type, "family_member");
    let json = serde_json::to_string(&body.after_values).unwrap();
    assert!(!json.contains("Anggota"), "nama tidak disalin ke audit");
}

// trace: TC-US-108-2, TC-US-108-6 (US-108 AC2, AC6: anak → foto Kartu Keluarga + persetujuan orang tua/wali
// tersimpan sebagai bukti, BR-104)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_member_uses_family_card_and_guardian_consent() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);
    let r = f
        .send(
            "GET",
            &format!("{REQUIREMENTS}?birth_date={CHILD_BIRTH}"),
            &t,
            None,
        )
        .await;
    let d = &r.json()["data"];
    assert_eq!(d["age_group"], "child", "{}", r.body);
    assert_eq!(d["document_type"], "kk");
    assert_eq!(d["consent"]["consent_type"], "guardian_consent");
    assert_eq!(d["consent"]["version_label"], "0.2-draf");
    assert!(d["consent"]["draft_notice"].is_string());

    let member = f.add_ok(&p, CHILD_BIRTH, &synthetic_nik()).await;
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["age_group"], "child");
    assert_eq!(r.json()["data"]["document_type"], "kk");
    assert_eq!(
        effective_document(f.pool(), member).await,
        ("kk".into(), "kk_photo".into(), "pending".into())
    );
    let records = consent_records(f.pool(), member).await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].1, "guardian_consent");
}

/// Tanggal WIB jam server fixture (beku pada `Fixture::frozen`).
fn today_wib(f: &Fixture) -> time::Date {
    f.env
        .clock
        .now()
        .to_offset(time::UtcOffset::from_hms(7, 0, 0).unwrap())
        .date()
}

/// Tanggal `years` tahun sebelum `d`; 29 Februari di tahun bukan kabisat mundur ke 28 Februari (aturan usia
/// `profile_rules::years_before`).
fn years_before(d: time::Date, years: i32) -> time::Date {
    time::Date::from_calendar_date(d.year() - years, d.month(), d.day()).unwrap_or_else(|_| {
        time::Date::from_calendar_date(d.year() - years, time::Month::February, 28).unwrap()
    })
}

/// Mengganti tanggal lahir langsung di database: mensimulasikan anak yang didaftarkan dengan Kartu Keluarga lalu
/// bertambah umur (tanpa lewat API ubah yang menolak perpindahan kelompok usia `3217`).
async fn set_birth_date(pool: &PgPool, member: Uuid, birth: time::Date) {
    let n = sqlx::query!(
        "UPDATE app.care_recipient SET birth_date = $2, updated_at = now() WHERE id = $1",
        member,
        birth
    )
    .execute(pool)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(n, 1);
}

// trace: KEPUTUSAN-2808, TD-1906 (anak terdaftar dengan Kartu Keluarga yang genap 17 tahun tetap berfungsi: penanda
// `ktp_required` tepat di hari ulang tahun ke-17 menurut tanggal WIB jam `Clock`, belum sehari sebelumnya; dewasa
// yang sudah KTP tidak ditandai; pemesanan tidak diblokir; anak terhapus tidak tampil; akun lain tidak dapat
// membaca penanda anggota orang lain, KU-03 + E-05), KEPUTUSAN-2804 (batas 17 tahun)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_turning_seventeen_keeps_booking_and_is_flagged_ktp_required() {
    let _g = SERIAL.lock().await;
    let f = Fixture::frozen().await;
    let p = new_patient(f.pool()).await;
    let other = new_patient(f.pool()).await;
    let t = f.token(&p);
    let today = today_wib(&f);
    let seventeenth = years_before(today, 17);

    // Dua anak didaftarkan dengan Kartu Keluarga dan disetujui, lalu bertambah umur: satu berulang tahun ke-17 hari
    // ini, satu besok (hari ini = sehari sebelum ulang tahun ke-17).
    let turning = f.add_ok(&p, CHILD_BIRTH, &synthetic_nik()).await;
    let almost = f.add_ok(&p, CHILD_BIRTH, &synthetic_nik()).await;
    let adult = f.add_ok(&p, ADULT_BIRTH, &synthetic_nik()).await;
    for m in [turning, almost, adult] {
        approve_member(f.pool(), m).await;
    }
    set_birth_date(f.pool(), turning, seventeenth).await;
    set_birth_date(f.pool(), almost, seventeenth.next_day().unwrap()).await;

    let r = f.send("GET", &member_path(turning), &t, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(
        (
            d["age_group"].as_str(),
            d["document_type"].as_str(),
            d["ktp_required"].as_bool(),
            d["identity_status"].as_str()
        ),
        (Some("adult"), Some("ktp"), Some(true), Some("approved")),
        "tepat ulang tahun ke-17: perlu KTP, status tetap Disetujui"
    );
    let r = f.send("GET", &member_path(almost), &t, None).await;
    let d = &r.json()["data"];
    assert_eq!(
        (
            d["age_group"].as_str(),
            d["document_type"].as_str(),
            d["ktp_required"].as_bool()
        ),
        (Some("child"), Some("kk"), Some(false)),
        "sehari sebelum ulang tahun ke-17: masih anak"
    );
    let r = f.send("GET", &member_path(adult), &t, None).await;
    assert_eq!(
        r.json()["data"]["ktp_required"],
        json!(false),
        "dewasa yang sudah KTP"
    );
    let r = f.send("GET", MEMBERS, &t, None).await;
    let flags: Vec<(String, bool)> = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            (
                i["care_recipient_id"].as_str().unwrap().to_string(),
                i["ktp_required"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        flags,
        vec![
            (turning.hyphenated().to_string(), true),
            (almost.hyphenated().to_string(), false),
            (adult.hyphenated().to_string(), false),
        ]
    );

    // Pemesanan tidak diblokir: gerbang layanan berverifikasi tetap mengizinkan (AB-01).
    let r = f
        .send(
            "GET",
            &format!("/patient/v1/care-recipients/{turning}/service-eligibility"),
            &t,
            None,
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["can_book"], json!(true));
    assert_eq!(r.json()["data"]["next_step"], "choose_schedule");

    // Negatif (KU-03): akun lain tidak dapat membaca penanda anggota keluarga ini; 404 identik dengan ID tak dikenal,
    // tanpa data, dan tercatat E-05 hasil gagal.
    let to = f.token(&other);
    let reference = f.send("GET", &member_path(new_id()), &to, None).await;
    let r = f.send("GET", &member_path(turning), &to, None).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["message"],
        reference.json()["metadata"]["message"]
    );
    assert_eq!(r.json()["data"], json!({}), "{}", r.body);
    assert_eq!(r.json()["data"], reference.json()["data"]);
    assert!(!r.body.contains("ktp_required"));
    let r = f.send("GET", MEMBERS, &to, None).await;
    assert_eq!(r.json()["data"]["items"], json!([]));
    assert!(e05_failures(&f.relay, turning).await >= 1);

    // KTP diajukan: penanda hilang (dokumen terakhir KTP), status kembali Menunggu verifikasi seperti pengajuan biasa.
    let slot = f.env.uploaded_slot(p.account_id).await;
    let r = f
        .send(
            "POST",
            &format!("/patient/v1/care-recipients/{almost}/identity-submissions"),
            &t,
            Some(
                &json!({ "nik": synthetic_nik(), "upload_slot_id": slot.hyphenated().to_string() }),
            ),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(
        effective_document(f.pool(), almost).await.0,
        "kk",
        "anak masih mengajukan Kartu Keluarga"
    );
    let slot = f.env.uploaded_slot(p.account_id).await;
    let r = f
        .send(
            "POST",
            &format!("/patient/v1/care-recipients/{turning}/identity-submissions"),
            &t,
            Some(
                &json!({ "nik": synthetic_nik(), "upload_slot_id": slot.hyphenated().to_string() }),
            ),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(effective_document(f.pool(), turning).await.0, "ktp");
    let r = f.send("GET", &member_path(turning), &t, None).await;
    assert_eq!(r.json()["data"]["ktp_required"], json!(false));
    assert_eq!(r.json()["data"]["identity_status"], "pending");

    // Anak terhapus: tidak tampil di daftar dan detailnya 404 (penanda tidak lagi disajikan).
    let r = f.send("DELETE", &member_path(almost), &t, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = f.send("GET", &member_path(almost), &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = f.send("GET", MEMBERS, &t, None).await;
    let ids: Vec<String> = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["care_recipient_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        ids,
        vec![
            turning.hyphenated().to_string(),
            adult.hyphenated().to_string()
        ]
    );
}

// trace: TC-US-108-3 (US-108 AC3: tanpa pernyataan/persetujuan ditolak tanpa efek), US-104 AC3 pola versi basi
// (3104), ST202 (penolakan bergantung data = 409, bukan 422)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_or_outdated_consent_is_rejected_without_effect() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);

    let mut body = f.add_body(&p, CHILD_BIRTH, &synthetic_nik()).await;
    body["accepted_consent_item_ids"] = json!([]);
    let r = f.send("POST", MEMBERS, &t, Some(&body)).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [(
            "accepted_consent_item_ids".to_string(),
            "consent_required".to_string()
        )]
    );
    common::assert_gagal("POST", "/patient/v1/family-members");

    // Teks pernyataan dewasa untuk anak (jenis teks lain) dan versi tak dikenal: versi bukan yang berlaku.
    let (adult_version, adult_item) = f.consent(&t, ADULT_BIRTH).await;
    body["consent_text_version_id"] = json!(adult_version);
    body["accepted_consent_item_ids"] = json!([adult_item]);
    let r = f.send("POST", MEMBERS, &t, Some(&body)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3104"), "{}", r.body);
    body["consent_text_version_id"] = json!(new_id().hyphenated().to_string());
    let r = f.send("POST", MEMBERS, &t, Some(&body)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3104"), "{}", r.body);

    // Isian tidak sah per field.
    let mut bad = f.add_body(&p, ADULT_BIRTH, "12345").await;
    bad["relationship"] = json!("tetangga");
    let r = f.send("POST", MEMBERS, &t, Some(&bad)).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    bad["relationship"] = json!("spouse");
    bad["birth_date"] = json!("2999-01-01");
    let r = f.send("POST", MEMBERS, &t, Some(&bad)).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    let fields: Vec<String> = field_codes(&r).into_iter().map(|(f, _)| f).collect();
    assert!(fields.contains(&"nik".to_string()), "{fields:?}");
    assert!(fields.contains(&"birth_date".to_string()), "{fields:?}");
    assert!(!r.body.contains("12345"), "nilai NIK tidak dipantulkan");

    assert_eq!(f.member_count(&p).await, 0, "tidak ada anggota tersimpan");
}

// trace: TC-US-108-4, TC-US-108-5, TC-US-108-7 (US-108 AC4, AC5: NIK pemilik akun atau NIK ganda di akun yang
// sama ditolak; NIK sama di akun lain diterima, UP-40)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nik_already_in_account_is_rejected_but_other_accounts_are_allowed() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let a = new_patient(f.pool()).await;
    let b = new_patient(f.pool()).await;
    let ta = f.token(&a);

    // NIK pemilik akun (sudah diajukan) dipakai untuk anggota keluarga.
    let owner_nik = synthetic_nik();
    let slot = f.env.uploaded_slot(a.account_id).await;
    let r = f
        .send(
            "POST",
            &format!(
                "/patient/v1/care-recipients/{}/identity-submissions",
                a.owner_care_recipient_id
            ),
            &ta,
            Some(&json!({ "nik": owner_nik, "upload_slot_id": slot.hyphenated().to_string() })),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = f.add(&a, ADULT_BIRTH, &owner_nik).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3216"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["message"],
        "NIK ini sudah tercatat untuk Anda atau anggota keluarga lain di akun ini"
    );

    // NIK ganda antar-anggota keluarga, juga dewasa vs anak.
    let nik = synthetic_nik();
    f.add_ok(&a, ADULT_BIRTH, &nik).await;
    let r = f.add(&a, CHILD_BIRTH, &nik).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3216"), "{}", r.body);
    assert_eq!(f.member_count(&a).await, 1);

    // Akun lain: NIK yang sama (anggota keluarga maupun NIK pemilik akun A) diterima.
    f.add_ok(&b, ADULT_BIRTH, &nik).await;
    f.add_ok(&b, CHILD_BIRTH, &owner_nik).await;

    // Pengajuan ulang identitas anggota keluarga dengan NIK pemilik akun juga ditolak 3216 (jalur identitas).
    let family = new_family_member(f.pool(), a.account_id).await;
    let slot = f.env.uploaded_slot(a.account_id).await;
    let r = f
        .send(
            "POST",
            &format!("/patient/v1/care-recipients/{family}/identity-submissions"),
            &ta,
            Some(&json!({ "nik": owner_nik, "upload_slot_id": slot.hyphenated().to_string() })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3216"), "{}", r.body);
}

// trace: TC-US-109-1 (US-109 AC1: ubah nama anggota keluarga Disetujui → Menunggu verifikasi), US-108 AC6
// (perpindahan kelompok usia ditolak 3217), PRD §7 E-15/E-10
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn updating_approved_member_returns_to_pending() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);
    let member = f.add_ok(&p, ADULT_BIRTH, &synthetic_nik()).await;
    approve_member(f.pool(), member).await;
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["identity_status"], "approved");

    let unchanged = json!({
        "full_name": "Anggota Sintetis",
        "relationship": "spouse",
        "birth_date": ADULT_BIRTH,
        "sex": "female",
    });
    let r = f
        .send("PUT", &member_path(member), &t, Some(&unchanged))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["identity_status"], "approved");
    common::assert_sukses("PUT", "/patient/v1/family-members/{care_recipient_id}");

    // Hubungan dan jenis kelamin saja: status tetap Disetujui.
    let mut other = unchanged.clone();
    other["relationship"] = json!("other");
    other["sex"] = json!("male");
    let r = f.send("PUT", &member_path(member), &t, Some(&other)).await;
    assert_eq!(
        r.json()["data"]["identity_status"],
        "approved",
        "{}",
        r.body
    );
    assert_eq!(r.json()["data"]["relationship"], "other");

    // Nama berubah: kembali Menunggu verifikasi dengan permintaan baru.
    let mut renamed = other.clone();
    renamed["full_name"] = json!("Anggota Sintetis Baru");
    let r = f
        .send("PUT", &member_path(member), &t, Some(&renamed))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["identity_status"], "pending");
    assert_eq!(
        identity_support::request_count(f.pool(), member).await,
        2,
        "permintaan profile_changed baru"
    );

    // Tanggal lahir yang memindahkan ke kelompok anak ditolak tanpa efek.
    let mut younger = renamed.clone();
    younger["birth_date"] = json!(CHILD_BIRTH);
    let r = f
        .send("PUT", &member_path(member), &t, Some(&younger))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3217"), "{}", r.body);
    common::assert_gagal("PUT", "/patient/v1/family-members/{care_recipient_id}");
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["birth_date"], ADULT_BIRTH);

    assert_eq!(
        names(&audit_events("e_15", member).await),
        [
            "family_member_added",
            "family_member_updated",
            "family_member_updated"
        ],
        "simpan tanpa perubahan dan penolakan tidak mencatat event"
    );
    assert!(
        names(&audit_events("e_10", member).await)
            .contains(&"identity_reverification_requested".to_string())
    );
}

// trace: TC-US-109-1 (US-109 AC1, satu skenario per field: tanggal lahir, NIK, dokumen; nama di test sebelumnya):
// anggota Disetujui kembali Menunggu verifikasi dengan permintaan baru; negatif: pengajuan saat menunggu 3201,
// NIK anggota lain di akun yang sama 3216, NIK 15 digit 422 tanpa efek, anggota akun lain 404
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approved_member_changing_birth_date_nik_or_document_returns_to_pending() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let other = new_patient(f.pool()).await;
    let t = f.token(&p);
    let nik = synthetic_nik();
    let member = f.add_ok(&p, ADULT_BIRTH, &nik).await;
    approve_member(f.pool(), member).await;
    let submit = format!("/patient/v1/care-recipients/{member}/identity-submissions");
    let status_of = |r: Resp| {
        r.json()["data"]["identity_status"]
            .as_str()
            .unwrap()
            .to_string()
    };

    // Tanggal lahir (kelompok umur sama): Menunggu verifikasi, permintaan baru.
    let body = json!({
        "full_name": "Anggota Sintetis",
        "relationship": "spouse",
        "birth_date": "1992-03-04",
        "sex": "female",
    });
    let r = f.send("PUT", &member_path(member), &t, Some(&body)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(status_of(r), "pending");
    assert_eq!(identity_support::request_count(f.pool(), member).await, 2);

    // Pengajuan dokumen saat menunggu ditolak (foto terkunci), tanpa efek.
    let slot = f.env.uploaded_slot(p.account_id).await;
    let locked = json!({ "nik": nik, "upload_slot_id": slot.hyphenated().to_string() });
    let r = f.send("POST", &submit, &t, Some(&locked)).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3201"), "{}", r.body);
    assert_eq!(identity_support::request_count(f.pool(), member).await, 2);
    approve_member(f.pool(), member).await;

    // Dokumen saja (NIK sama, foto baru): kembali Menunggu verifikasi.
    let slot = f.env.uploaded_slot(p.account_id).await;
    let renewed = json!({ "nik": nik, "upload_slot_id": slot.hyphenated().to_string() });
    let r = f.send("POST", &submit, &t, Some(&renewed)).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "pending");
    assert_eq!(identity_support::request_count(f.pool(), member).await, 3);
    let doc = effective_document(f.pool(), member).await;
    assert_eq!(
        (doc.0.as_str(), doc.2.as_str()),
        ("ktp", "pending"),
        "{doc:?}"
    );
    approve_member(f.pool(), member).await;

    // NIK baru: Menunggu verifikasi dan empat digit terakhir mengikuti NIK baru.
    let new_nik = synthetic_nik();
    let slot = f.env.uploaded_slot(p.account_id).await;
    let r = f
        .send(
            "POST",
            &submit,
            &t,
            Some(&json!({ "nik": new_nik, "upload_slot_id": slot.hyphenated().to_string() })),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["identity_status"], "pending");
    assert_eq!(r.json()["data"]["nik_last4"], new_nik[12..]);
    approve_member(f.pool(), member).await;

    // Negatif: NIK anggota lain di akun yang sama = 3216; NIK 15 digit = 422; keduanya tanpa permintaan baru.
    let sibling_nik = synthetic_nik();
    f.add_ok(&p, ADULT_BIRTH, &sibling_nik).await;
    let before = identity_support::request_count(f.pool(), member).await;
    let slot = f.env.uploaded_slot(p.account_id).await;
    let r = f
        .send(
            "POST",
            &submit,
            &t,
            Some(&json!({ "nik": sibling_nik, "upload_slot_id": slot.hyphenated().to_string() })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3216"), "{}", r.body);
    let slot = f.env.uploaded_slot(p.account_id).await;
    let r = f
        .send(
            "POST",
            &submit,
            &t,
            Some(&json!({ "nik": &new_nik[1..], "upload_slot_id": slot.hyphenated().to_string() })),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        identity_support::request_count(f.pool(), member).await,
        before
    );
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["identity_status"], "approved");

    // Akun lain tidak dapat mengubah dokumen anggota ini: 404 identik.
    let slot = f.env.uploaded_slot(other.account_id).await;
    let r = f
        .send(
            "POST",
            &submit,
            &f.token(&other),
            Some(
                &json!({ "nik": synthetic_nik(), "upload_slot_id": slot.hyphenated().to_string() }),
            ),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(
        identity_support::request_count(f.pool(), member).await,
        before
    );
}

// trace: TC-US-109-3, TC-US-109-4 (US-109 AC3: hapus = soft delete, E-16; AC4: tambah ulang NIK yang sama =
// entri baru)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_is_soft_and_readding_same_nik_creates_new_entry() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);
    let nik = synthetic_nik();
    let member = f.add_ok(&p, CHILD_BIRTH, &nik).await;

    let r = f.send("DELETE", &member_path(member), &t, None).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"], json!([]));
    common::assert_sukses("DELETE", "/patient/v1/family-members/{care_recipient_id}");
    let row = sqlx::query!(
        "SELECT deleted_at IS NOT NULL AS \"deleted!\", delete_reason, deleted_by FROM app.care_recipient WHERE id = $1",
        member
    )
    .fetch_one(f.pool())
    .await
    .unwrap();
    assert!(row.deleted);
    assert_eq!(row.delete_reason.as_deref(), Some("patient_request"));
    assert_eq!(row.deleted_by, Some(p.account_id));
    // Bukti persetujuan tetap ada.
    assert_eq!(consent_records(f.pool(), member).await.len(), 1);

    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    let r = f.send("DELETE", &member_path(member), &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);
    common::assert_gagal("DELETE", "/patient/v1/family-members/{care_recipient_id}");

    let again = f.add_ok(&p, CHILD_BIRTH, &nik).await;
    assert_ne!(again, member, "entri baru");
    let r = f.send("GET", MEMBERS, &t, None).await;
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 1);

    assert_eq!(
        names(&audit_events("e_16", member).await),
        ["family_member_soft_deleted"]
    );
    assert!(
        names(&audit_events("e_15", member).await).contains(&"family_member_deleted".to_string())
    );
}

// trace: KU-03 (ID anggota keluarga akun lain, ID pemilik akun sendiri, ID tak dikenal = 404 identik), ADR-012
// butir 1, KEPUTUSAN-07 (percobaan atas data sensitif akun lain tercatat E-05 hasil gagal)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_owner_and_unknown_ids_get_identical_not_found() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let a = new_patient(f.pool()).await;
    let b = new_patient(f.pool()).await;
    let ta = f.token(&a);
    let theirs = f.add_ok(&b, CHILD_BIRTH, &synthetic_nik()).await;
    let update = json!({
        "full_name": "Penyusup",
        "relationship": "child",
        "birth_date": CHILD_BIRTH,
        "sex": "male",
    });

    let reference = f.send("GET", &member_path(new_id()), &ta, None).await;
    assert_eq!((reference.status, code(&reference).as_str()), (404, "3001"));
    let message = reference.json()["metadata"]["message"].clone();
    for id in [
        theirs.hyphenated().to_string(),
        a.owner_care_recipient_id.hyphenated().to_string(),
        "bukan-uuid".to_string(),
    ] {
        let path = format!("{MEMBERS}/{id}");
        for (method, body) in [("GET", None), ("PUT", Some(&update)), ("DELETE", None)] {
            let r = f.send(method, &path, &ta, body).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (404, "3001"),
                "{method} {id}: {}",
                r.body
            );
            assert_eq!(r.json()["metadata"]["message"], message);
        }
    }
    common::assert_gagal("GET", "/patient/v1/family-members/{care_recipient_id}");
    assert!(
        e05_failures(&f.relay, theirs).await >= 1,
        "percobaan atas anggota keluarga akun lain tercatat E-05 hasil gagal"
    );
    let r = f
        .send("GET", &member_path(theirs), &f.token(&b), None)
        .await;
    assert_eq!(
        r.json()["data"]["full_name"],
        "Anggota Sintetis",
        "tidak berubah"
    );
    let r = f.send("GET", MEMBERS, &ta, None).await;
    assert_eq!(
        r.json()["data"]["items"],
        json!([]),
        "daftar hanya milik sendiri"
    );

    // Tanpa token.
    let r = request(f.addr, "GET", MEMBERS, &[]).await;
    assert_eq!(r.status, 401, "{}", r.body);
}

// trace: US-108 AC6 (tanggal lahir tidak sah ditolak), US-101 AC1d (3206), batas jumlah (3218), KEPUTUSAN-289
// (teks draf tidak disajikan saat draf ditolak = 503)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requirements_validation_unconfirmed_profile_limit_and_draft_rejection() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);
    for bad in ["2999-01-01", "20-01-2000", "1800-01-01"] {
        let r = f
            .send("GET", &format!("{REQUIREMENTS}?birth_date={bad}"), &t, None)
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }
    let r = f.send("GET", REQUIREMENTS, &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (422, "1001"), "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/family-member-requirements");

    let u = new_unconfirmed_patient(f.pool()).await;
    let r = f.add(&u, ADULT_BIRTH, &synthetic_nik()).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3206"), "{}", r.body);

    for _ in 0..20 {
        new_family_member(f.pool(), p.account_id).await;
    }
    let r = f.add(&p, ADULT_BIRTH, &synthetic_nik()).await;
    assert_eq!((r.status, code(&r).as_str()), (409, "3218"), "{}", r.body);
    assert_eq!(f.member_count(&p).await, 20);
    drop(f);

    let strict = Fixture::with_drafts(true).await;
    let s = new_patient(strict.pool()).await;
    let r = strict
        .send(
            "GET",
            &format!("{REQUIREMENTS}?birth_date={ADULT_BIRTH}"),
            &strict.token(&s),
            None,
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"), "{}", r.body);
}

// trace: coding-standards §7.3 butir 1-4 dan reference implementation §10 (tanpa token; kedaluwarsa, issuer/audience
// salah, algoritma tidak diizinkan, tanpa faktor kedua di `amr`, token realm admin → 401 `2001`; akun nonaktif → 401
// `2004`; sesi dicabut → 401 `2001`; admin aktif dengan semua sub-peran → 401), US-108, US-109, ADR-011 butir 8,
// ADR-012 butir 1, KU-10: semua endpoint anggota keluarga, tanpa efek
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_family_endpoint_rejects_missing_invalid_inactive_revoked_and_admin_callers() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let member = f.add_ok(&p, ADULT_BIRTH, &synthetic_nik()).await;
    let add_body = f.add_body(&p, ADULT_BIRTH, &synthetic_nik()).await;
    let update = json!({
        "full_name": "Pengubah Tanpa Hak",
        "relationship": "spouse",
        "birth_date": ADULT_BIRTH,
        "sex": "female",
    });
    let endpoints: Vec<(&'static str, String, Option<&Value>)> = vec![
        ("GET", MEMBERS.to_string(), None),
        ("GET", HISTORY_RECIPIENTS.to_string(), None),
        ("POST", MEMBERS.to_string(), Some(&add_body)),
        (
            "GET",
            format!("{REQUIREMENTS}?birth_date={ADULT_BIRTH}"),
            None,
        ),
        ("GET", member_path(member), None),
        ("PUT", member_path(member), Some(&update)),
        ("DELETE", member_path(member), None),
    ];
    let call = |m: &'static str, path: String, body: Option<&Value>, token: Option<String>| {
        let headers: Vec<String> = token
            .map(|t| vec![format!("Authorization: Bearer {t}")])
            .unwrap_or_default();
        let addr = f.addr;
        let body = body.cloned();
        async move {
            let refs: Vec<&str> = headers.iter().map(String::as_str).collect();
            match body {
                None => request(addr, m, &path, &refs).await,
                Some(b) => request_json(addr, m, &path, &refs, &b).await,
            }
        }
    };

    let now = foundation::Clock::now(&SystemClock).unix_timestamp();
    let sign = |iss: &str, aud: &str, iat: i64, exp: i64, amr: Option<Value>| {
        let mut c = json!({
            "iss": iss, "aud": aud, "sub": p.subject, "typ": "Bearer",
            "sid": "sesi-uji", "azp": "rs-pasien-mobile", "iat": iat, "exp": exp,
        });
        if let Some(a) = amr {
            c["amr"] = a;
        }
        f.keys.pasien.sign(&c).unwrap()
    };
    let ok_amr = || Some(json!(["pwd", "wa_otp"]));
    let payload = f.token(&p).split('.').nth(1).unwrap().to_string();
    let invalid = [
        (
            "expired",
            sign(PASIEN_ISS, PASIEN_AUD, now - 900, now - 600, ok_amr()),
        ),
        (
            "wrong_issuer",
            sign(
                "https://auth.ruang-sehat.invalid/realms/lain",
                PASIEN_AUD,
                now - 5,
                now + 300,
                ok_amr(),
            ),
        ),
        (
            "wrong_audience",
            sign(PASIEN_ISS, ADMIN_AUD, now - 5, now + 300, ok_amr()),
        ),
        (
            "amr_absent",
            sign(PASIEN_ISS, PASIEN_AUD, now - 5, now + 300, None),
        ),
        (
            "amr_password_only",
            sign(
                PASIEN_ISS,
                PASIEN_AUD,
                now - 5,
                now + 300,
                Some(json!(["pwd"])),
            ),
        ),
        (
            "admin_realm",
            common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &p.subject),
        ),
        (
            "alg_none",
            format!("eyJhbGciOiJub25lIiwia2lkIjoia2lkLXBhc2llbiIsInR5cCI6IkpXVCJ9.{payload}."),
        ),
    ];

    // Akun nonaktif (dinonaktifkan sebelum permintaan pertamanya) dan sesi yang dicabut dengan token masih berlaku.
    let inactive = new_patient(f.pool()).await;
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        inactive.account_id
    )
    .execute(f.pool())
    .await
    .unwrap();
    let revoked_sid = format!("sesi-dicabut-{}", files::random_hex(6));
    let revoked_token = f
        .keys
        .pasien
        .sign(&json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": p.subject, "typ": "Bearer",
            "sid": revoked_sid, "azp": "rs-pasien-mobile", "amr": ["pwd", "wa_otp"],
            "iat": now - 5, "exp": now + 300,
        }))
        .unwrap();
    let mut tx = f.pool().begin().await.unwrap();
    f.directory
        .record_revocation(
            &mut tx,
            p.account_id,
            &revoked_sid,
            RevocationReason::Logout,
            foundation::Clock::now(&SystemClock) + time::Duration::hours(1),
        )
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (_admin_id, admin_sub) =
        identity_support::new_admin(f.pool(), &authz::AdminSubRole::ALL).await;
    let admin_token = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &admin_sub);

    for &(m, ref path, body) in &endpoints {
        let r = call(m, path.clone(), body, None).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2001"),
            "tanpa token {m} {path}"
        );
        for (why, tok) in &invalid {
            let r = call(m, path.clone(), body, Some(tok.clone())).await;
            assert_eq!(
                (r.status, code(&r).as_str()),
                (401, "2001"),
                "{why} {m} {path}: {}",
                r.body
            );
        }
        let r = call(m, path.clone(), body, Some(f.token(&inactive))).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2004"),
            "nonaktif {m} {path}: {}",
            r.body
        );
        let r = call(m, path.clone(), body, Some(revoked_token.clone())).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2001"),
            "sesi dicabut {m} {path}: {}",
            r.body
        );
        let r = call(m, path.clone(), body, Some(admin_token.clone())).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (401, "2001"),
            "admin {m} {path}: {}",
            r.body
        );
    }

    // Tanpa efek: anggota tetap satu dengan data semula; sesi lain akun yang sama tetap berlaku.
    assert_eq!(f.member_count(&p).await, 1);
    let r = f
        .send("GET", &member_path(member), &f.token(&p), None)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["full_name"], "Anggota Sintetis");
    assert_eq!(f.member_count(&inactive).await, 0);
}

/// Status pemrosesan akun langsung di database (penarikan dan pembatasan sungguhan diuji di modul `privacy`).
async fn set_processing_status(pool: &PgPool, account_id: Uuid, status: &str) {
    sqlx::query(
        "UPDATE app.patient SET processing_status = $2, processing_status_changed_at = now() \
         WHERE account_id = $1",
    )
    .bind(account_id)
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
}

// trace: US-1601 AC2 (akun "Persetujuan ditarik" → 3228), US-1603 AC6 ("Pemrosesan dibatasi" → 3229), TD-708:
// tambah dan ubah anggota keluarga ditolak tanpa efek (tanpa anggota, dokumen, bukti persetujuan, atau event baru);
// anggota keluarga akun lain tetap 404; hapus tetap boleh; status normal memulihkan.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawn_or_restricted_account_cannot_add_or_change_family_members() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let other = new_patient(f.pool()).await;
    let foreign = new_family_member(f.pool(), other.account_id).await;

    for (status, rc) in [("consent_withdrawn", "3228"), ("restricted", "3229")] {
        let p = new_patient(f.pool()).await;
        let t = f.token(&p);
        let member = f.add_ok(&p, ADULT_BIRTH, &synthetic_nik()).await;
        let add = f.add_body(&p, CHILD_BIRTH, &synthetic_nik()).await;
        let events_before = audit_events("e_15", member).await.len();
        set_processing_status(f.pool(), p.account_id, status).await;

        let r = f.send("POST", MEMBERS, &t, Some(&add)).await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (409, rc),
            "{status}: {}",
            r.body
        );
        let renamed = json!({
            "full_name": "Anggota Sintetis Baru",
            "relationship": "spouse",
            "birth_date": ADULT_BIRTH,
            "sex": "female",
        });
        let r = f
            .send("PUT", &member_path(member), &t, Some(&renamed))
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (409, rc),
            "{status}: {}",
            r.body
        );
        // Tanpa efek.
        assert_eq!(f.member_count(&p).await, 1);
        let r = f.send("GET", &member_path(member), &t, None).await;
        assert_eq!(r.json()["data"]["full_name"], "Anggota Sintetis");
        assert_eq!(audit_events("e_15", member).await.len(), events_before);
        // Anggota keluarga akun lain: 404 seperti semula, tidak 409.
        let r = f
            .send("PUT", &member_path(foreign), &t, Some(&renamed))
            .await;
        assert_eq!((r.status, code(&r).as_str()), (404, "3001"), "{}", r.body);

        // Hapus tetap boleh (mengurangi data yang diproses).
        let r = f.send("DELETE", &member_path(member), &t, None).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(f.member_count(&p).await, 1, "soft delete tetap tercatat");
        let r = f.send("GET", MEMBERS, &t, None).await;
        assert_eq!(r.status, 200, "{}", r.body);

        // Status normal: tambah diterima lagi.
        set_processing_status(f.pool(), p.account_id, "normal").await;
        let r = f.add(&p, ADULT_BIRTH, &synthetic_nik()).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
}

// trace: TD-1160, US-1601 AC2, KEPUTUSAN-2260: tarik persetujuan yang sedang berjalan (baris patient terkunci, belum
// commit) saat anggota keluarga diubah: ubah menunggu kunci di transaksinya, melihat status sesudah commit, dan ditolak
// 3228 tanpa efek (tanpa perubahan data atau event E-15). Pemeriksaan awal tanpa kunci saja akan meloloskannya.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn withdrawal_in_progress_wins_over_a_concurrent_family_member_change() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let t = f.token(&p);
    let member = f.add_ok(&p, ADULT_BIRTH, &synthetic_nik()).await;
    let events_before = audit_events("e_15", member).await.len();
    let renamed = json!({
        "full_name": "Anggota Sintetis Bersamaan",
        "relationship": "spouse",
        "birth_date": ADULT_BIRTH,
        "sex": "female",
    });
    let (tx, xid) =
        identity_support::pending_processing_change(f.pool(), p.account_id, "consent_withdrawn")
            .await;
    let path = member_path(member);
    let (r, ()) = tokio::join!(f.send("PUT", &path, &t, Some(&renamed)), async {
        identity_support::wait_for_row_lock_waiter(f.pool(), &xid).await;
        tx.commit().await.unwrap();
    });
    assert_eq!((r.status, code(&r).as_str()), (409, "3228"), "{}", r.body);
    let r = f.send("GET", &member_path(member), &t, None).await;
    assert_eq!(r.json()["data"]["full_name"], "Anggota Sintetis");
    assert_eq!(audit_events("e_15", member).await.len(), events_before);
}

fn recipient_ids(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("bukan daftar: {}", r.body))
        .iter()
        .map(|i| i["care_recipient_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: TD-1641 (US-310 AC3, US-109 AC3, wireframe A06 layar 5 "Tampilkan untuk"; KEPUTUSAN-2722, KEPUTUSAN-2801):
// sumber pilihan penerima layanan riwayat = pemilik akun dan anggota keluarga aktif; anggota keluarga yang sudah
// dihapus TANPA riwayat layanan tidak ikut (opsi B; yang punya riwayat diuji di ordering_consultation_booking.rs);
// baris yang sudah dianonimkan tidak ikut; penerima layanan akun lain tidak pernah tampil (KU-03, ADR-012); tanpa NIK;
// daftar anggota keluarga biasa tetap hanya yang aktif
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_recipients_hide_deleted_members_without_history_and_other_accounts() {
    let _g = SERIAL.lock().await;
    let f = Fixture::new().await;
    let p = new_patient(f.pool()).await;
    let q = new_patient(f.pool()).await;
    let t = f.token(&p);

    // Belum ada anggota keluarga: hanya pemilik akun.
    let r = f.send("GET", HISTORY_RECIPIENTS, &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/history-recipients");
    assert_eq!(
        recipient_ids(&r),
        [p.owner_care_recipient_id.hyphenated().to_string()]
    );

    let removed = new_family_member(f.pool(), p.account_id).await;
    let kept = f.add_ok(&p, CHILD_BIRTH, &synthetic_nik()).await;
    let anonymized = new_family_member(f.pool(), p.account_id).await;
    let foreign = new_family_member(f.pool(), q.account_id).await;
    for id in [removed, anonymized] {
        let r = f.send("DELETE", &member_path(id), &t, None).await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
    sqlx::query!(
        "UPDATE app.care_recipient SET anonymized_at = now() WHERE id = $1",
        anonymized
    )
    .execute(f.pool())
    .await
    .unwrap();

    let r = f.send("GET", HISTORY_RECIPIENTS, &t, None).await;
    assert_eq!((r.status, code(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        recipient_ids(&r),
        [
            p.owner_care_recipient_id.hyphenated().to_string(),
            kept.hyphenated().to_string(),
        ]
    );
    assert!(
        !r.body.contains(&removed.to_string()),
        "anggota terhapus tanpa riwayat tidak ikut"
    );
    let items = r.json()["data"]["items"].clone();
    assert_eq!(items[0]["is_account_owner"], true);
    assert_eq!(items[0]["relationship"], Value::Null);
    assert_eq!(items[0]["is_deleted"], false);
    assert_eq!(items[1]["is_account_owner"], false);
    assert_eq!(items[1]["relationship"], "child");
    assert_eq!(items[1]["full_name"], "Anggota Sintetis");
    assert_eq!(items[1]["is_deleted"], false);
    assert!(!r.body.contains(&foreign.to_string()));
    assert!(!r.body.contains(&anonymized.to_string()));
    assert!(!r.body.contains(&q.owner_care_recipient_id.to_string()));
    for item in items.as_array().unwrap() {
        assert!(item.get("nik_last4").is_none(), "tanpa NIK: {item}");
    }

    // Daftar anggota keluarga biasa (pemesanan, pengelolaan) tetap tanpa yang dihapus.
    let r = f.send("GET", MEMBERS, &t, None).await;
    assert_eq!(recipient_ids(&r), [kept.hyphenated().to_string()]);

    // Akun lain hanya melihat penerima layanannya sendiri.
    let r = f.send("GET", HISTORY_RECIPIENTS, &f.token(&q), None).await;
    assert_eq!(
        recipient_ids(&r),
        [
            q.owner_care_recipient_id.hyphenated().to_string(),
            foreign.hyphenated().to_string(),
        ]
    );
    assert!(!r.body.contains(&removed.to_string()));
}
