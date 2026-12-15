//! Lampiran foto tiket keluhan (US-1103 AC1, DD A16.5; ADR-018) lewat HTTP sungguhan: router lengkap proses `api`
//! (`build_router`, validator token realm `pasien` dan `admin`) di atas PostgreSQL efemeral (`scripts/db-ephemeral.sh`,
//! role runtime `rs_api`), SeaweedFS efemeral (Docker), Valkey efemeral, dan KEK uji di memori. Jam sistem (URL
//! bertanda tangan diperiksa penyedia terhadap jamnya sendiri). Tanpa variabel database atau Docker, test GAGAL. Data
//! sintetis; setiap test memakai pasien dan tiketnya sendiri (tanpa hitungan global).
//!
//! Skenario: slot unggah foto → unggah → tiket dengan foto (berkas `claim_evidence`/`complaint_photo` berwadah tiket,
//! metadata EXIF dibuang) → foto tampil di detail pasien dan staf → URL unduh pemilik (tanpa E-05) dan Layanan
//! Pelanggan (E-05 lengkap dengan subjek pemilik) → balasan dengan dua foto.
//!
//! Negatif: slot pasien lain, slot sudah dipakai, slot tidak dikenal `404` tanpa tiket/pesan terbentuk; isi bukan
//! foto `415`; lebih dari 3, berulang, atau bukan UUID `422`; jenis slot PDF `415`, ukuran > 5 MiB `413`; foto tiket
//! pasien lain dan foto tiket lain lewat tiket sendiri `404` identik dengan tidak ada (KU-03); balasan ke tiket pasien
//! lain `404` tanpa memakai slot (slot tetap dapat dipakai sesudahnya); sub-peran selain Layanan Pelanggan `403`;
//! token realm lain `401`.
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
use authz::{AdminSubRole, DenialSink};
use common::{ADMIN_AUD, ADMIN_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request_json};
use crypto::{Keyring, KeyringConfig, System};
use files::{METADATA_MARKER, SeaweedFs, jpeg_with_exif, png};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::{Patient, TestKek, new_admin, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::content_support::api::{ComplaintLimits, ComplaintServices};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use valkey_support::ValkeyContainer;

const OWN: &str = "/patient/v1/complaints";
const STAFF: &str = "/backoffice/v1/complaints";
const SLOTS: &str = "/patient/v1/complaint-photo-upload-slots";
const NOT_FOUND: &str = "3001";
const INVALID: &str = "1001";

const ROOMY: ComplaintLimits = ComplaintLimits {
    tickets_per_day: 10_000,
    replies_per_day: 10_000,
    open_tickets: 10_000,
    messages_per_ticket: 200,
};

struct Fixture {
    _sw: SeaweedFs,
    _valkey: ValkeyContainer,
    pool: PgPool,
    relay: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
}

async fn relay_pool() -> PgPool {
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .unwrap_or_else(|_| panic!("RS_TEST_DB_RELAY_URL tidak diset"));
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(url.expose())
        .await
        .unwrap()
}

impl Fixture {
    async fn new() -> Self {
        let sw = SeaweedFs::start().await;
        let storage = sw
            .file_storage(UploadMethod::Post, Duration::from_secs(600))
            .await;
        sw.create_other_buckets(&storage).await;
        let storage = Arc::new(storage);
        let pool = files::app_pool().await;
        let relay = relay_pool().await;
        let keys = TestKeys::generate();
        let clock: Arc<dyn Clock> = Arc::new(SystemClock);
        let valkey = ValkeyContainer::start();
        let keyring = Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::clone(&clock),
        )
        .unwrap();
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: Arc::clone(&clock),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_complaints(ComplaintServices::new(
            Arc::new(keyring),
            valkey.client(Duration::from_millis(500)),
            ROOMY,
            false,
        ));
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
            _sw: sw,
            _valkey: valkey,
            pool,
            relay,
            addr,
            keys,
        }
    }

    fn patient_token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    async fn staff_token(&self, roles: &[AdminSubRole]) -> String {
        let (_, sub) = new_admin(&self.pool, roles).await;
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
    }

    async fn call(&self, method: &str, path: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            method,
            path,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    async fn post(&self, path: &str, token: &str, body: &Value) -> Resp {
        self.call("POST", path, token, body).await
    }

    async fn get(&self, path: &str, token: &str) -> Resp {
        common::request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {token}")],
        )
        .await
    }

    /// Slot foto pasien `p` untuk `bytes` yang dinyatakan `declared`, lalu berkas diunggah; mengembalikan ID slot.
    async fn upload(&self, p: &Patient, declared: &str, bytes: &[u8]) -> String {
        let r = self
            .post(
                SLOTS,
                &self.patient_token(p),
                &json!({"content_type": declared, "size_bytes": bytes.len()}),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["method"], "post");
        let instruction = UploadInstruction::Post {
            url: d["url"].as_str().unwrap().to_string(),
            fields: d["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["value"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
        };
        let provider = files::upload(&instruction, bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn create(&self, p: &Patient, slots: &[&str]) -> Resp {
        self.post(
            OWN,
            &self.patient_token(p),
            &json!({"category": "service", "body": "Foto struk dan kemasan (sintetis).", "photo_upload_slot_ids": slots}),
        )
        .await
    }

    /// Tiket pasien `p` (jumlah baris, hanya milik pasien itu).
    async fn tickets_of(&self, p: &Patient) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.complaint_ticket t JOIN app.patient pa ON pa.id = t.patient_id \
             WHERE pa.account_id = $1",
        )
        .bind(p.account_id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn messages_of(&self, ticket: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.complaint_ticket_message WHERE complaint_ticket_id = $1",
        )
        .bind(ticket)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    /// Berkas foto lampiran pasien `p`: (bucket, kategori, jenis wadah, ID wadah, mime).
    async fn photo_files_of(&self, p: &Patient) -> Vec<(String, String, String, Uuid, String)> {
        sqlx::query_as(
            "SELECT f.bucket, f.category, f.container_type, f.container_id, f.mime_type \
               FROM app.complaint_ticket_attachment a JOIN app.stored_file f ON f.id = a.file_id \
              WHERE f.owner_account_id = $1 ORDER BY a.created_at, a.id",
        )
        .bind(p.account_id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// Event E-05 berkas `file` di outbox audit.
    async fn file_events(&self, file: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(file.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn file_of_photo(&self, photo: &str) -> Uuid {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT file_id FROM app.complaint_ticket_attachment WHERE id = $1",
        )
        .bind(photo.parse::<Uuid>().unwrap())
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().to_string())
        .collect()
}

/// Unduhan lewat URL bertanda tangan (klien tanpa kredensial): (kode HTTP, isi).
fn download(url: &str) -> (u16, Vec<u8>) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("complaint-photo-unduh");
    std::fs::create_dir_all(&dir).unwrap();
    let body = dir.join(files::random_hex(8));
    let out = Command::new("curl")
        .args(["-s", "-w", "%{http_code}", "-o"])
        .arg(&body)
        .arg(url)
        .output()
        .unwrap();
    let code: u16 = String::from_utf8(out.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let b = std::fs::read(&body).unwrap_or_default();
    let _ = std::fs::remove_file(body);
    (code, b)
}

fn photo_path(side: &str, ticket: &str, photo: &str) -> String {
    format!("{side}/{ticket}/photos/{photo}/download-url")
}

// trace: US-1103 AC1 (lampiran foto opsional), US-1103 AC2 (balasan di tiket yang sama), ADR-018 butir 2-4
// (slot, validasi isi, metadata dibuang, wadah retensi), US-1104 + PRD §7.1 (staf membuka foto = E-05)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_attaches_photos_to_ticket_and_reply_and_both_sides_open_them() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let token = f.patient_token(&p);

    let slot = f.upload(&p, "image/jpeg", &jpeg_with_exif(64, 48)).await;
    common::assert_sukses("POST", "/patient/v1/complaint-photo-upload-slots");
    let r = f.create(&p, &[&slot]).await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/complaints");
    let ticket = r.json()["data"]["ticket_id"].as_str().unwrap().to_string();
    let first = strs(&r.json()["data"]["photo_ids"]);
    assert_eq!(first.len(), 1);

    // Berkas: bucket bukti klaim, kategori sendiri, wadah retensi = tiket, pemilik = akun pasien.
    let rows = f.photo_files_of(&p).await;
    assert_eq!(rows.len(), 1);
    let (bucket, category, ctype, cid, mime) = &rows[0];
    assert_eq!(
        (
            bucket.as_str(),
            category.as_str(),
            ctype.as_str(),
            mime.as_str()
        ),
        (
            "claim_evidence",
            "complaint_photo",
            "complaint_ticket",
            "image/jpeg"
        )
    );
    assert_eq!(cid.hyphenated().to_string(), ticket);

    // Detail pasien: foto di pesan pertama.
    let d = f.get(&format!("{OWN}/{ticket}"), &token).await;
    assert_eq!(d.status, 200, "{}", d.body);
    assert_eq!(strs(&d.json()["data"]["messages"][0]["photo_ids"]), first);

    // URL unduh pemilik: berkas hasil kode ulang tanpa metadata; tanpa event akses (subjek data sendiri).
    let path = photo_path(OWN, &ticket, &first[0]);
    let u = f.post(&path, &token, &json!({})).await;
    assert_eq!(u.status, 200, "{}", u.body);
    common::assert_sukses(
        "POST",
        "/patient/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    );
    assert_eq!(u.header("cache-control"), Some("no-store"));
    let ud = &u.json()["data"];
    assert_eq!(ud["mime_type"], "image/jpeg");
    let (code, bytes) = download(ud["url"].as_str().unwrap());
    assert_eq!(code, 200);
    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
    assert!(
        !files::contains(&bytes, METADATA_MARKER),
        "metadata tersisa"
    );
    let file = f.file_of_photo(&first[0]).await;
    assert!(f.file_events(file).await.is_empty(), "pemilik tanpa E-05");

    // Balasan dengan dua foto PNG di tiket yang sama.
    let s1 = f.upload(&p, "image/png", &png(20, 20)).await;
    let s2 = f.upload(&p, "image/png", &png(30, 10)).await;
    let r = f
        .post(
            &format!("{OWN}/{ticket}/replies"),
            &token,
            &json!({"body": "Tambahan foto (sintetis).", "photo_upload_slot_ids": [s1, s2]}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/complaints/{ticket_id}/replies");
    let second = strs(&r.json()["data"]["photo_ids"]);
    assert_eq!(second.len(), 2);
    let d = f.get(&format!("{OWN}/{ticket}"), &token).await;
    assert_eq!(strs(&d.json()["data"]["messages"][1]["photo_ids"]), second);
    assert_eq!(f.photo_files_of(&p).await.len(), 3);

    // Layanan Pelanggan: foto tampil di detail staf; membuka foto = E-05 lengkap atas berkas, subjek pemilik tiket.
    let cs = f.staff_token(&[AdminSubRole::CustomerService]).await;
    let sd = f.get(&format!("{STAFF}/{ticket}"), &cs).await;
    assert_eq!(sd.status, 200, "{}", sd.body);
    assert_eq!(strs(&sd.json()["data"]["messages"][0]["photo_ids"]), first);
    assert_eq!(strs(&sd.json()["data"]["messages"][1]["photo_ids"]), second);
    let su = f
        .post(&photo_path(STAFF, &ticket, &second[1]), &cs, &json!({}))
        .await;
    assert_eq!(su.status, 200, "{}", su.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    );
    let (code, bytes) = download(su.json()["data"]["url"].as_str().unwrap());
    assert_eq!(code, 200);
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
    let staff_file = f.file_of_photo(&second[1]).await;
    let events = f.file_events(staff_file).await;
    assert_eq!(events.len(), 1, "{events:?}");
    assert_event_complete(&events[0], "e_05");
    assert_eq!(events[0]["action_name"], "stored_file_opened");
    assert_eq!(
        events[0]["subjects"][0]["subject_id"].as_str(),
        Some(p.owner_care_recipient_id.hyphenated().to_string().as_str())
    );
}

// trace: ADR-012 butir 1 + KU-03 (foto pasien lain = 404 identik), US-1104 (hanya Layanan Pelanggan), ADR-011
// butir 8 (realm lain 401)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn photos_of_other_patients_and_other_roles_are_refused() {
    let f = Fixture::new().await;
    let owner = new_patient(&f.pool).await;
    let other = new_patient(&f.pool).await;
    let slot = f.upload(&owner, "image/png", &png(16, 16)).await;
    let r = f.create(&owner, &[&slot]).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let ticket = r.json()["data"]["ticket_id"].as_str().unwrap().to_string();
    let photo = r.json()["data"]["photo_ids"][0]
        .as_str()
        .unwrap()
        .to_string();
    // Tiket pasien lain (tanpa foto) untuk percobaan lewat tiket sendiri.
    let r = f.create(&other, &[]).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let own_ticket = r.json()["data"]["ticket_id"].as_str().unwrap().to_string();
    let other_token = f.patient_token(&other);

    let foreign = f
        .post(&photo_path(OWN, &ticket, &photo), &other_token, &json!({}))
        .await;
    let unknown = f
        .post(
            &photo_path(OWN, &new_id().to_string(), &new_id().to_string()),
            &other_token,
            &json!({}),
        )
        .await;
    let via_own = f
        .post(
            &photo_path(OWN, &own_ticket, &photo),
            &other_token,
            &json!({}),
        )
        .await;
    let unknown_photo = f
        .post(
            &photo_path(OWN, &ticket, &new_id().to_string()),
            &f.patient_token(&owner),
            &json!({}),
        )
        .await;
    for r in [&foreign, &unknown, &via_own, &unknown_photo] {
        assert_eq!(
            (r.status, rc(r)),
            (404, NOT_FOUND.to_string()),
            "{}",
            r.body
        );
    }
    // Tidak dapat dibedakan: badan respons sama selain ID korelasi.
    let strip = |r: &Resp| {
        let mut j = r.json();
        j["metadata"]["correlation_id"] = Value::Null;
        j
    };
    assert_eq!(strip(&foreign), strip(&unknown));
    common::assert_gagal(
        "POST",
        "/patient/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    );
    // Percobaan atas tiket pasien lain tercatat E-05 gagal atas tiketnya (jalur tiket).
    let denied: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 \
           AND payload ->> 'action_name' = 'complaint_ticket_open_denied'",
    )
    .bind(&ticket)
    .fetch_all(&f.relay)
    .await
    .unwrap();
    assert_eq!(denied.len(), 1);
    assert_event_complete(&denied[0], "e_05");

    // Staf: foto yang bukan milik tiket itu = 404; sub-peran lain (termasuk Super Admin) 403; token pasien 401.
    let cs = f.staff_token(&[AdminSubRole::CustomerService]).await;
    let r = f
        .post(&photo_path(STAFF, &own_ticket, &photo), &cs, &json!({}))
        .await;
    assert_eq!(
        (r.status, rc(&r)),
        (404, NOT_FOUND.to_string()),
        "{}",
        r.body
    );
    common::assert_gagal(
        "POST",
        "/backoffice/v1/complaints/{ticket_id}/photos/{photo_id}/download-url",
    );
    for roles in [
        &[AdminSubRole::SuperAdmin][..],
        &[AdminSubRole::Verifier][..],
    ] {
        let t = f.staff_token(roles).await;
        let r = f
            .post(&photo_path(STAFF, &ticket, &photo), &t, &json!({}))
            .await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
    }
    let r = f
        .post(
            &photo_path(STAFF, &ticket, &photo),
            &f.patient_token(&owner),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 401);
    let r = f
        .post(
            SLOTS,
            &cs,
            &json!({"content_type": "image/png", "size_bytes": 10}),
        )
        .await;
    assert_eq!(r.status, 401);
    // Semua percobaan di atas ditolak sebelum berkas disentuh: tidak ada event akses atas berkas foto sama sekali
    // (penolakan pasien lain tercatat di tiket, di atas).
    let file = f.file_of_photo(&photo).await;
    assert!(
        f.file_events(file).await.is_empty(),
        "event akses berkas tercatat padahal ditolak"
    );
}

// trace: ADR-018 butir 2 (slot milik pemanggil, sekali pakai; isi diperiksa), KU-03, US-1103 AC1 (batas teknis 3
// foto per pesan, TIDAK DIKETAHUI nilai bisnis), coding-standards (galat bergantung data 404, bukan 422)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_photo_slots_change_nothing() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let q = new_patient(&f.pool).await;
    let token = f.patient_token(&p);

    // Slot milik pasien lain dan slot tidak dikenal: 404, tanpa tiket.
    let foreign = f.upload(&q, "image/png", &png(8, 8)).await;
    for slot in [foreign.clone(), new_id().to_string()] {
        let r = f.create(&p, &[&slot]).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, NOT_FOUND.to_string()),
            "{}",
            r.body
        );
    }
    common::assert_gagal("POST", "/patient/v1/complaints");
    assert_eq!(f.tickets_of(&p).await, 0);
    // Slot pasien lain tetap dapat dipakai pemiliknya.
    let r = f.create(&q, &[&foreign]).await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Isi bukan foto meskipun dinyatakan JPEG: 415, tanpa tiket.
    let fake = f
        .upload(&p, "image/jpeg", b"bukan gambar sama sekali, teks sintetis")
        .await;
    let r = f.create(&p, &[&fake]).await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(f.tickets_of(&p).await, 0);

    // Masukan tidak sah: lebih dari 3, berulang, bukan UUID = 422 per field, tanpa tiket.
    let ok = f.upload(&p, "image/png", &png(8, 8)).await;
    let four: Vec<String> = (0..4).map(|_| new_id().to_string()).collect();
    let cases = [
        (json!(four), "too_many"),
        (json!([ok.clone(), ok.clone()]), "duplicate"),
        (json!(["bukan-uuid"]), "invalid_format"),
    ];
    for (ids, expected) in cases {
        let r = f
            .post(
                OWN,
                &token,
                &json!({"category": "other", "body": "x", "photo_upload_slot_ids": ids}),
            )
            .await;
        assert_eq!((r.status, rc(&r)), (422, INVALID.to_string()), "{}", r.body);
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            "photo_upload_slot_ids"
        );
        assert_eq!(r.json()["metadata"]["errors"][0]["code"], expected);
    }
    assert_eq!(f.tickets_of(&p).await, 0);

    // Slot sah dipakai sekali; dipakai ulang = 404 tanpa pesan baru.
    let r = f.create(&p, &[&ok]).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let ticket: Uuid = r.json()["data"]["ticket_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let r = f
        .post(
            &format!("{OWN}/{ticket}/replies"),
            &token,
            &json!({"body": "ulang", "photo_upload_slot_ids": [ok]}),
        )
        .await;
    assert_eq!(
        (r.status, rc(&r)),
        (404, NOT_FOUND.to_string()),
        "{}",
        r.body
    );
    common::assert_gagal("POST", "/patient/v1/complaints/{ticket_id}/replies");
    assert_eq!(f.messages_of(ticket).await, 1);

    // Balasan ke tiket pasien lain dengan slot sendiri: 404 sebelum foto divalidasi; slot tetap dapat dipakai.
    let r = f.create(&q, &[]).await;
    let q_ticket = r.json()["data"]["ticket_id"].as_str().unwrap().to_string();
    let mine = f.upload(&p, "image/png", &png(9, 9)).await;
    let r = f
        .post(
            &format!("{OWN}/{q_ticket}/replies"),
            &token,
            &json!({"body": "salah tiket", "photo_upload_slot_ids": [mine]}),
        )
        .await;
    assert_eq!(
        (r.status, rc(&r)),
        (404, NOT_FOUND.to_string()),
        "{}",
        r.body
    );
    let r = f
        .post(
            &format!("{OWN}/{ticket}/replies"),
            &token,
            &json!({"body": "tiket benar", "photo_upload_slot_ids": [mine]}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(f.messages_of(ticket).await, 2);

    // Slot unggah: PDF 415, ukuran > 5 MiB 413.
    let r = f
        .post(
            SLOTS,
            &token,
            &json!({"content_type": "application/pdf", "size_bytes": 1000}),
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);
    let r = f
        .post(
            SLOTS,
            &token,
            &json!({"content_type": "image/jpeg", "size_bytes": 5_242_881}),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
    common::assert_gagal("POST", "/patient/v1/complaint-photo-upload-slots");
}
