//! Salinan data pribadi (US-1604 bagian backend; T1 EP-16) lewat HTTP sungguhan: router lengkap proses `api`
//! (`build_router`: penegak kebijakan, validator token realm `pasien` dengan kunci realm uji, resolver akun dan penjaga
//! sesi di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role runtime `rs_api`) dan object storage SeaweedFS
//! sekali pakai. Jam server tetap (`FixedClock` pada `t0` = jam sungguhan saat fixture dibuat, dibulatkan ke detik):
//! permintaan bertanda tangan SigV4 ke SeaweedFS memakai jam aplikasi dan ditolak 403 bila jauh dari jam penyedia
//! [SRC-562], jadi waktu Selesai dan umur token dihitung relatif terhadap `t0`. Status Selesai ditulis langsung lewat role runtime (alur Petugas
//! PDP US-1603 di luar berkas ini). Tanpa variabel database, test GAGAL. Data sintetis.
//!
//! Skenario: salinan pemilik akun berisi profil, identitas, dan anggota keluarga, tanpa data pasien lain
//! (TC-US-1604-1, -2); unduhan hanya setelah autentikasi ulang dan tercatat E-12, setiap unduhan URL baru dan paket
//! tetap satu (TC-US-1604-3); salinan anggota keluarga hanya data anggota itu; masa unduh 7 hari inklusif (hari ke-7
//! berlaku, sesudahnya tidak); belum Selesai dan jenis lain tidak tersedia; permintaan milik pasien lain 404 dan
//! tercatat E-05 hasil gagal; badan bukan JSON 415; pesanan pendaftaran/konsultasi beserta pembayaran dan kotak
//! notifikasi hanya milik akun pemohon (salinan anggota keluarga hanya pesanan anggota itu, tanpa notifikasi; TD-1420);
//! riwayat status pesanan beserta keterangan yang dibuka, percobaan pembayaran tak dibayar, dan jenis pesanan tujuan
//! notifikasi hanya milik pasien pemohon, keterangan tidak pernah ke log, wadah dimusnahkan = keterangan kosong,
//! amplop dipindah = galat tanpa paket (TD-2361, TD-2460); dana diterima yang tidak mengonfirmasi pesanan beserta
//! refundnya hanya milik pasien pemohon, tanpa referensi penyedia (TD-2561); isi keluhan awal konsultasi dibuka hanya
//! untuk subjek salinan, tidak pernah ke log, wadah dimusnahkan = isi kosong dengan penanda, amplop dirusak atau disegel
//! kunci wadah lain = galat tanpa paket (TD-2360); kehadiran pihak pasien di sesi konsultasi (jenis kejadian dan jam
//! server) tanpa kejadian atau ID akun tenaga kesehatan dan tanpa kehadiran pasien lain (US-305/US-306).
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
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request, request_json};
use files::SeaweedFs;
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, new_family_member, new_patient};
use object_storage::GetOutcome;
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use observability::{EnvSource, LogLevel};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::notification::api::{NotificationEvent, notify_patient};
use rs_backend::modules::platform::api::{FileStorage, LogicalBucket, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration as StdDuration;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;

const OWN: &str = "/patient/v1/data-subject-requests";

struct Fixture {
    pool: PgPool,
    relay: PgPool,
    storage: Arc<FileStorage>,
    addr: SocketAddr,
    keys: TestKeys,
    /// Jam aplikasi (tetap) = jam sungguhan saat fixture dibuat, dibulatkan ke detik (presisi `auth_time`).
    t0: OffsetDateTime,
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
        let t0 = files::now().replace_nanosecond(0).unwrap();
        let clock = Arc::new(FixedClock::new(t0));
        let s3 = SeaweedFs::start().await;
        let storage = s3
            .file_storage(UploadMethod::Put, StdDuration::from_secs(600))
            .await;
        s3.create_other_buckets(&storage).await;
        let storage = Arc::new(storage);
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: clock.clone(),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), Arc::clone(&storage)),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        )
        .with_data_subject_requests(Arc::new(
            crypto::Keyring::new(
                identity_support::TestKek,
                crypto::KeyringConfig {
                    system: crypto::System::RuangSehat,
                    cache_ttl: time::Duration::minutes(5),
                    cache_capacity: 64,
                },
                Arc::new(SystemClock) as Arc<dyn Clock>,
            )
            .unwrap(),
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
            pool,
            relay: relay_pool().await,
            storage,
            addr,
            keys,
            t0,
        }
    }

    /// Token pasien dengan `auth_time` = `t0` - `age_secs` (None = tanpa klaim `auth_time`).
    fn token_aged(&self, p: &Patient, age_secs: Option<i64>) -> String {
        common::token_with_auth_time(
            &self.keys.pasien,
            PASIEN_ISS,
            PASIEN_AUD,
            &p.subject,
            age_secs.map(|age| self.t0.unix_timestamp() - age),
        )
    }

    fn fresh(&self, p: &Patient) -> String {
        self.token_aged(p, Some(30))
    }

    async fn get(&self, path: &str, token: &str) -> Resp {
        request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {token}")],
        )
        .await
    }

    async fn post(&self, path: &str, token: &str, body: &Value) -> Resp {
        request_json(
            self.addr,
            "POST",
            path,
            &[&format!("Authorization: Bearer {token}")],
            body,
        )
        .await
    }

    /// Pengajuan lewat API (US-1602) pada `t0`; mengembalikan ID permintaan.
    async fn submit(&self, p: &Patient, request_type: &str, care_recipient_id: Uuid) -> Uuid {
        let r = self
            .post(
                OWN,
                &self.fresh(p),
                &json!({ "request_type": request_type, "care_recipient_id": care_recipient_id.to_string() }),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["request_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap()
    }

    /// Menandai permintaan Diproses lalu Selesai pada `completed_at` (alur Petugas PDP US-1603 disimulasikan lewat
    /// role runtime: riwayat versi 2 dan 3 + proyeksi).
    async fn complete(&self, request_id: Uuid, completed_at: OffsetDateTime) {
        for (version, from, to) in [
            (2, "received", "in_progress"),
            (3, "in_progress", "completed"),
        ] {
            sqlx::query(
                "INSERT INTO app.data_subject_request_status_event \
                   (id, data_subject_request_id, version, from_status, to_status, actor_type, correlation_id, created_at) \
                 VALUES ($1, $2, $3, $4, $5, 'system', $6, $7)",
            )
            .bind(new_id())
            .bind(request_id)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(new_id())
            .bind(completed_at)
            .execute(&self.pool)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE app.data_subject_request_state SET status = $2, version = $3, updated_at = $4 \
                 WHERE data_subject_request_id = $1",
            )
            .bind(request_id)
            .bind(to)
            .bind(version)
            .bind(completed_at)
            .execute(&self.pool)
            .await
            .unwrap();
        }
    }

    /// Payload outbox E-12 atas paket `package_id` (role relay punya SELECT; tidak direlai).
    async fn e12(&self, package_id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'event_code' = 'e_12' AND payload ->> 'object_id' = $1 \
             ORDER BY occurred_at, id",
        )
        .bind(package_id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Payload outbox E-05 hasil gagal atas permintaan `request_id` oleh akun `actor` (penolakan dicatat di luar jalur
    /// permintaan: ditunggu sampai `expected` baris atau batas waktu).
    async fn e05_failures(&self, request_id: Uuid, actor: Uuid, expected: usize) -> Vec<Value> {
        let mut rows = Vec::new();
        for _ in 0..100 {
            rows = sqlx::query_scalar(
                "SELECT payload FROM app.audit_outbox \
                 WHERE payload ->> 'event_code' = 'e_05' AND payload ->> 'object_id' = $1 \
                   AND payload ->> 'actor_account_id' = $2 \
                 ORDER BY occurred_at, id",
            )
            .bind(request_id.hyphenated().to_string())
            .bind(actor.hyphenated().to_string())
            .fetch_all(&self.relay)
            .await
            .unwrap();
            if rows.len() >= expected {
                break;
            }
            tokio::time::sleep(StdDuration::from_millis(50)).await;
        }
        rows
    }

    /// Paket salinan permintaan: (id, file_id, download_expires_at).
    async fn packages(&self, request_id: Uuid) -> Vec<(Uuid, Uuid, OffsetDateTime)> {
        sqlx::query_as(
            "SELECT id, file_id, download_expires_at FROM app.data_export_package \
             WHERE data_subject_request_id = $1",
        )
        .bind(request_id)
        .fetch_all(&self.pool)
        .await
        .unwrap()
    }

    /// Isi berkas salinan langsung dari object storage + (bucket, kategori, pemilik, mime) baris `stored_file`.
    async fn file(&self, file_id: Uuid) -> (Value, (String, String, Uuid, String)) {
        let (key, bucket, category, owner, mime): (String, String, String, Uuid, String) =
            sqlx::query_as(
                "SELECT object_key, bucket, category, owner_account_id, mime_type FROM app.stored_file WHERE id = $1",
            )
            .bind(file_id)
            .fetch_one(&self.pool)
            .await
            .unwrap();
        let body = match self
            .storage
            .object_store()
            .get_object(
                &self.storage.bucket_name(LogicalBucket::Export),
                &key,
                1 << 20,
                files::now(),
            )
            .await
            .unwrap()
        {
            GetOutcome::Body(b) => b,
            _ => panic!("objek salinan tidak ada"),
        };
        (
            serde_json::from_slice(&body).unwrap(),
            (bucket, category, owner, mime),
        )
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ts(v: &Value) -> OffsetDateTime {
    OffsetDateTime::parse(
        v.as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap()
}

fn export_path(id: Uuid) -> String {
    format!("{OWN}/{id}/data-export")
}

fn download_path(id: Uuid) -> String {
    format!("{OWN}/{id}/data-export/download-url")
}

// trace: US-1604 AC1, AC2; TC-US-1604-1, TC-US-1604-2, TC-US-1604-3; E-12; DD A17.5; ADR-018 butir 3; ADR-011 butir 9
#[tokio::test]
async fn owner_downloads_own_copy_after_reauthentication_and_each_download_is_recorded() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let other = new_patient(&f.pool).await;
    let id = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
    let completed = f.t0 - Duration::hours(1);
    f.complete(id, completed).await;

    // Keadaan: dapat diunduh sampai Selesai + 7 hari.
    let r = f.get(&export_path(id), &f.token_aged(&p, None)).await;
    common::assert_envelope(
        "GET",
        "/patient/v1/data-subject-requests/{request_id}/data-export",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["state"], "available");
    assert_eq!(
        ts(&r.json()["data"]["available_until"]),
        completed + Duration::days(7)
    );
    assert_eq!(r.json()["data"]["formats"], json!(["machine_readable"]));

    // Tanpa autentikasi ulang (auth_time tua atau tidak ada): 401 2008 tanpa efek.
    let body = json!({ "format": "machine_readable" });
    for token in [f.token_aged(&p, Some(301)), f.token_aged(&p, None)] {
        let r = f.post(&download_path(id), &token, &body).await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert_eq!(rc(&r), "2008");
    }
    assert!(f.packages(id).await.is_empty());

    // Pengguna lain (pasien lain) tidak dapat mengunduh atau melihat keadaan: 404 yang sama.
    let r = f.post(&download_path(id), &f.fresh(&other), &body).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(rc(&r), "3001");
    let r = f.get(&export_path(id), &f.fresh(&other)).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(f.packages(id).await.is_empty());
    // Kedua penolakan tercatat E-05 hasil gagal: pelaku pasien lain, subjek penerima layanan subjek permintaan (KU-03).
    let denied = f.e05_failures(id, other.account_id, 2).await;
    assert_eq!(denied.len(), 2, "{denied:?}");
    for e in &denied {
        assert_event_complete(e, "e_05");
        assert_eq!(e["object_type"], "data_subject_request");
        assert_eq!(e["outcome"], "failure");
        assert_eq!(
            e["subjects"][0]["subject_id"],
            p.owner_care_recipient_id.hyphenated().to_string()
        );
    }
    assert!(f.e05_failures(id, p.account_id, 0).await.is_empty());

    // Unduhan pertama setelah autentikasi ulang: berkas dibuat, URL berumur pendek, E-12 tercatat.
    let r = f.post(&download_path(id), &f.fresh(&p), &body).await;
    common::assert_envelope(
        "POST",
        "/patient/v1/data-subject-requests/{request_id}/data-export/download-url",
        &r,
    );
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert!(d["url"].as_str().unwrap().starts_with("http"), "{d}");
    assert_eq!(ts(&d["url_expires_at"]), f.t0 + Duration::minutes(5));
    assert_eq!(ts(&d["available_until"]), completed + Duration::days(7));
    assert_eq!(d["mime_type"], "application/json");
    let packages = f.packages(id).await;
    assert_eq!(packages.len(), 1);
    let (package_id, file_id, expires) = packages[0];
    assert_eq!(expires, completed + Duration::days(7));

    let (doc, meta) = f.file(file_id).await;
    assert_eq!(
        meta,
        (
            "export".to_string(),
            "data_export".to_string(),
            p.account_id,
            "application/json".to_string()
        )
    );
    assert_eq!(doc["document"], "ruang_sehat_personal_data_copy");
    assert_eq!(doc["request"]["request_type"], "access_copy");
    assert_eq!(
        doc["profile"]["care_recipient_id"],
        p.owner_care_recipient_id.to_string()
    );
    assert_eq!(doc["profile"]["is_account_owner"], true);
    assert!(doc["profile"].get("addresses").is_some());
    assert!(doc["identity"]["status"].is_string());
    let members: Vec<String> = doc["family_members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["care_recipient_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(members, vec![family.to_string()]);
    // Hanya data subjek itu: tidak ada jejak pasien lain di berkas (TC-US-1604-2).
    let text = doc.to_string();
    assert!(!text.contains(&other.owner_care_recipient_id.to_string()));
    assert!(!text.contains(&other.account_id.to_string()));
    // Kategori yang belum disusun dinyatakan terang (tidak terkesan lengkap).
    let omitted: Vec<&str> = doc["omitted_categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category"].as_str().unwrap())
        .collect();
    assert!(omitted.contains(&"complaint_tickets"), "{omitted:?}");
    assert!(omitted.contains(&"consent_records"), "{omitted:?}");
    assert!(omitted.contains(&"processing_history"), "{omitted:?}");
    // trace: US-1604 AC1 (KEPUTUSAN-1752, TD-1420): hasil lab tersimpan tetapi bentuknya di salinan menunggu keputusan
    // owner, jadi dinyatakan terang; pendaftaran, konsultasi, dan notifikasi kini disalin (bukan lagi di daftar ini).
    assert!(omitted.contains(&"lab_results"), "{omitted:?}");
    for category in [
        "clinic_lab_registrations",
        "consultation_bookings",
        "in_app_notifications",
    ] {
        assert!(!omitted.contains(&category), "{category}: {omitted:?}");
    }
    assert_eq!(doc["clinic_lab_registrations"], json!([]));
    assert_eq!(doc["consultation_bookings"], json!([]));
    assert_eq!(doc["in_app_notifications"], json!([]));

    let events = f.e12(package_id).await;
    assert_eq!(events.len(), 1);
    assert_event_complete(&events[0], "e_12");
    assert_eq!(events[0]["action_name"], "personal_data_copy_downloaded");
    assert_eq!(
        events[0]["subjects"][0]["subject_id"],
        p.owner_care_recipient_id.hyphenated().to_string()
    );
    assert!(!events[0].to_string().contains(d["url"].as_str().unwrap()));

    // Unduhan berikutnya: URL baru, paket tetap satu, E-12 kedua.
    let r = f.post(&download_path(id), &f.fresh(&p), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(f.packages(id).await.len(), 1);
    let events = f.e12(package_id).await;
    assert_eq!(events.len(), 2);
    assert_event_complete(&events[1], "e_12");

    // Format tidak dikenal (termasuk format dapat dibaca orang yang belum tersedia): 422.
    let r = f
        .post(
            &download_path(id),
            &f.fresh(&p),
            &json!({ "format": "human_readable" }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Badan bukan JSON (tanpa Content-Type JSON): 415 1004 tanpa efek.
    let r = common::request_with_body(
        f.addr,
        "POST",
        &download_path(id),
        &[
            &format!("Authorization: Bearer {}", f.fresh(&p)),
            "Content-Type: text/plain",
        ],
        Some(b"machine_readable"),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert_eq!(rc(&r), "1004");
    assert_eq!(f.e12(package_id).await.len(), 2);

    common::assert_sukses(
        "GET",
        "/patient/v1/data-subject-requests/{request_id}/data-export",
    );
    common::assert_sukses(
        "POST",
        "/patient/v1/data-subject-requests/{request_id}/data-export/download-url",
    );
}

// trace: US-1604 AC1; TC-US-1604-2 (hanya data subjek itu); US-1602 AC1 (permintaan untuk anggota keluarga)
#[tokio::test]
async fn family_member_copy_contains_only_that_member() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let id = f.submit(&p, "portability", family).await;
    f.complete(id, f.t0).await;
    let r = f
        .post(
            &download_path(id),
            &f.fresh(&p),
            &json!({ "format": "machine_readable" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, file_id, _) = f.packages(id).await[0];
    let (doc, _) = f.file(file_id).await;
    assert_eq!(doc["profile"]["care_recipient_id"], family.to_string());
    assert_eq!(doc["profile"]["is_account_owner"], false);
    assert!(doc["profile"].get("email").is_none());
    assert!(doc["profile"].get("addresses").is_none());
    assert_eq!(doc["family_members"], json!([]));
    assert!(
        !doc.to_string()
            .contains(&p.owner_care_recipient_id.to_string())
    );
}

// trace: US-1604 AC2 (tautan berlaku 7 hari; TC-US-1604-3 batas hari ke-7/ke-8); US-1604 AC1 (hanya akses/portabilitas
// yang disetujui)
#[tokio::test]
async fn copy_is_available_through_day_seven_and_only_for_completed_copy_requests() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let body = json!({ "format": "machine_readable" });

    // Tepat 7 hari sejak Selesai: masih berlaku.
    let edge = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
    f.complete(edge, f.t0 - Duration::days(7)).await;
    let r = f.get(&export_path(edge), &f.fresh(&p)).await;
    assert_eq!(r.json()["data"]["state"], "available", "{}", r.body);
    let r = f.post(&download_path(edge), &f.fresh(&p), &body).await;
    assert_eq!(r.status, 200, "{}", r.body);

    // Lewat 7 hari: kedaluwarsa, unduhan ditolak 409 3005 tanpa berkas.
    let late = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
    f.complete(late, f.t0 - Duration::days(7) - Duration::seconds(1))
        .await;
    let r = f.get(&export_path(late), &f.fresh(&p)).await;
    assert_eq!(r.json()["data"]["state"], "expired", "{}", r.body);
    assert_eq!(r.json()["data"]["formats"], json!([]));
    let r = f.post(&download_path(late), &f.fresh(&p), &body).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3005");
    common::assert_envelope(
        "POST",
        "/patient/v1/data-subject-requests/{request_id}/data-export/download-url",
        &r,
    );
    assert!(f.packages(late).await.is_empty());

    // Belum Selesai: belum siap.
    let open = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
    let r = f.get(&export_path(open), &f.fresh(&p)).await;
    assert_eq!(r.json()["data"]["state"], "not_ready", "{}", r.body);
    assert!(r.json()["data"]["available_until"].is_null());
    let r = f.post(&download_path(open), &f.fresh(&p), &body).await;
    assert_eq!(r.status, 409, "{}", r.body);

    // Jenis lain (perbaikan) walau Selesai: tidak menghasilkan salinan.
    let other_type = f
        .submit(&p, "rectification", p.owner_care_recipient_id)
        .await;
    f.complete(other_type, f.t0).await;
    let r = f.get(&export_path(other_type), &f.fresh(&p)).await;
    assert_eq!(r.json()["data"]["state"], "not_applicable", "{}", r.body);
    let r = f
        .post(&download_path(other_type), &f.fresh(&p), &body)
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert!(f.packages(other_type).await.is_empty());

    // ID bukan UUID atau tidak ada: 404.
    let r = f
        .get(&format!("{OWN}/bukan-uuid/data-export"), &f.fresh(&p))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = f.post(&download_path(new_id()), &f.fresh(&p), &body).await;
    assert_eq!(r.status, 404, "{}", r.body);
}

// ------------------------------------------------------------------ pesanan, pembayaran, notifikasi (TD-1420)

async fn owner_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_OWNER_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_OWNER_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`")
        });
    PgPoolOptions::new()
        .max_connections(2)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

/// Rekanan, paket, harga rekanan, dan aturan margin sintetis untuk pesanan uji: (partner, price, rule).
async fn order_partner(app: &PgPool, owner: &PgPool) -> (Uuid, Uuid, Uuid) {
    let (partner, service, offer, price, rule) = (new_id(), new_id(), new_id(), new_id(), new_id());
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, 'Klinik Salinan Sintetis', 'Klinik Salinan Sintetis', 'clinic', 'Jl. Contoh No. 5', \
                 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
    )
    .bind(service)
    .bind(format!("salinan_{}", random_code(8).to_lowercase()))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
    )
    .bind(offer)
    .bind(partner)
    .bind(service)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from) \
         VALUES ($1, $2, 100000, 1, 1, TIMESTAMPTZ '2000-01-01 00:00:00+00')",
    )
    .bind(price)
    .bind(offer)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
         VALUES ($1, $2, 'percent', 1000, TIMESTAMPTZ '2000-01-01 00:00:00+00')",
    )
    .bind(rule)
    .bind(partner)
    .execute(owner)
    .await
    .unwrap();
    (partner, price, rule)
}

/// Pesanan "Menunggu pembayaran" (riwayat versi 1 + proyeksi) milik akun `account_id` untuk `recipient`; mengembalikan
/// (ID, nomor pesanan).
async fn open_order(
    app: &PgPool,
    account_id: Uuid,
    recipient: Uuid,
    partner: Uuid,
    kind: &str,
) -> (Uuid, String) {
    let order = new_id();
    let number = format!("RS-270301-{}", random_code(6));
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, $4, (SELECT id FROM app.patient WHERE account_id = $2), $5, $6, $7)",
    )
    .bind(order)
    .bind(account_id)
    .bind(&number)
    .bind(kind)
    .bind(recipient)
    .bind(partner)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, \
                                             actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, $3, 1, NULL, 'awaiting_payment', 'patient', $4, $5)",
    )
    .bind(new_id())
    .bind(order)
    .bind(kind)
    .bind(account_id)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, 'awaiting_payment', 1)",
    )
    .bind(order)
    .execute(app)
    .await
    .unwrap();
    (order, number)
}

/// Nama tampilan tarif metode `code` di fixture (unik per metode, sehingga nama milik pasien lain dapat dicari).
fn method_name(code: &str) -> String {
    format!("Metode Sintetis {code}")
}

/// Pembayaran diterima `total` lewat metode baru (harga terkunci, percobaan, penerimaan, tangkapan); mengembalikan kode
/// metode (nama tampilannya [`method_name`]).
async fn capture(
    owner: &PgPool,
    account_id: Uuid,
    order: Uuid,
    (price, rule): (Uuid, Uuid),
    total: i64,
) -> String {
    let (fee, lock, attempt, receipt) = (new_id(), new_id(), new_id(), new_id());
    let code = format!("VA{}", random_code(6));
    let mut offset = [0u8; 2];
    crypto::fill_random(&mut offset).unwrap();
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
             effective_from) \
         VALUES ($1, 'patient', $2, $4, 'none', 'patient', \
                 TIMESTAMPTZ '2999-01-01 00:00:00+00' + make_interval(secs => $3))",
    )
    .bind(fee)
    .bind(&code)
    .bind(f64::from(u16::from_le_bytes(offset)))
    .bind(method_name(&code))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, \
             margin_rule_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, \
             service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, \
             transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, 'percent', 1000, $6 - 10000, 10000, $6, 0, $7, $8, 0, NULL, $6 - 10000, $6)",
    )
    .bind(lock)
    .bind(account_id)
    .bind(order)
    .bind(price)
    .bind(rule)
    .bind(total)
    .bind(fee)
    .bind(&code)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, \
             gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 60, \
                 now() + interval '1 hour')",
    )
    .bind(attempt)
    .bind(account_id)
    .bind(order)
    .bind(lock)
    .bind(new_id())
    .bind(random_code(6))
    .bind(&code)
    .bind(total)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, \
             received_at, outcome) VALUES ($1, $2, $3, $4, now(), 'captured')",
    )
    .bind(receipt)
    .bind(attempt)
    .bind(order)
    .bind(total)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, amount_idr) \
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(new_id())
    .bind(order)
    .bind(receipt)
    .bind(attempt)
    .bind(total)
    .execute(owner)
    .await
    .unwrap();
    code
}

/// Notifikasi di dalam aplikasi untuk akun `account_id` lewat jalur modul bisnis (transaksi sendiri).
async fn notify(pool: &PgPool, account_id: Uuid, subject: Uuid, at: OffsetDateTime) {
    let mut tx = pool.begin().await.unwrap();
    notify_patient(
        &mut tx,
        NotificationEvent::ComplaintReplied,
        account_id,
        subject,
        &FixedClock::new(at),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

fn order_numbers(doc: &Value, category: &str) -> Vec<String> {
    let mut v: Vec<String> = doc[category]
        .as_array()
        .unwrap_or_else(|| panic!("{category} bukan array: {doc}"))
        .iter()
        .map(|o| o["order_number"].as_str().unwrap().to_string())
        .collect();
    v.sort();
    v
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

/// Salinan permintaan `request_type` atas `subject` milik pasien `p`, Selesai pada `t0` dan diunduh sekali.
async fn copy_of(f: &Fixture, p: &Patient, request_type: &str, subject: Uuid) -> Value {
    let id = f.submit(p, request_type, subject).await;
    f.complete(id, f.t0).await;
    let r = f
        .post(
            &download_path(id),
            &f.fresh(p),
            &json!({ "format": "machine_readable" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (_, file_id, _) = f.packages(id).await[0];
    f.file(file_id).await.0
}

// trace: US-1604 AC1, TC-US-1604-2; TD-1420 (pendaftaran/pembayaran, konsultasi, notifikasi masuk salinan; hasil lab
// tetap di omitted_categories); KU-03 (pesanan dan notifikasi akun lain tidak pernah ikut)
#[tokio::test]
async fn copy_lists_own_orders_payments_and_notifications_but_never_another_accounts() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let other = new_patient(&f.pool).await;
    let (partner, price, rule) = order_partner(&f.pool, &owner).await;

    // Pasien: lab untuk dirinya (dibayar), klinik untuk anggota keluarga (belum dibayar), konsultasi untuk dirinya.
    let (lab, lab_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "lab_registration",
    )
    .await;
    let method = capture(&owner, p.account_id, lab, (price, rule), 110_000).await;
    let (_, family_no) = open_order(
        &f.pool,
        p.account_id,
        family,
        partner,
        "clinic_registration",
    )
    .await;
    let (_, consult_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "consultation",
    )
    .await;
    // Pasien lain: pesanan terbayar dan notifikasi sendiri; tidak boleh muncul di salinan mana pun milik pasien.
    let (foreign, foreign_no) = open_order(
        &f.pool,
        other.account_id,
        other.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let foreign_method = capture(&owner, other.account_id, foreign, (price, rule), 99_000).await;
    let (n1, n2, foreign_n) = (new_id(), new_id(), new_id());
    notify(&f.pool, p.account_id, n1, f.t0 - Duration::hours(2)).await;
    notify(&f.pool, p.account_id, n2, f.t0 - Duration::hours(1)).await;
    notify(
        &f.pool,
        other.account_id,
        foreign_n,
        f.t0 - Duration::hours(1),
    )
    .await;

    // Salinan pemilik akun: semua pesanan pasien (termasuk untuk anggota keluarga) dan kotak notifikasi akun.
    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    assert_eq!(
        order_numbers(&doc, "clinic_lab_registrations"),
        sorted(vec![lab_no.clone(), family_no.clone()])
    );
    assert_eq!(
        order_numbers(&doc, "consultation_bookings"),
        vec![consult_no.clone()]
    );
    let regs = doc["clinic_lab_registrations"].as_array().unwrap();
    let paid = regs.iter().find(|o| o["order_number"] == lab_no).unwrap();
    assert_eq!(paid["order_id"], lab.to_string());
    assert_eq!(paid["order_kind"], "lab_registration");
    assert_eq!(paid["status"], "awaiting_payment");
    assert_eq!(paid["partner_name"], "Klinik Salinan Sintetis");
    assert_eq!(
        paid["care_recipient_id"],
        p.owner_care_recipient_id.to_string()
    );
    assert_eq!(paid["payment"]["amount_idr"], 110_000);
    assert_eq!(paid["payment"]["method_code"], method.as_str());
    // TD-2362: nama tampilan metode dari tarif yang dikunci pada harga terkunci percobaan yang dibayar.
    assert_eq!(
        paid["payment"]["method_name"],
        method_name(&method).as_str()
    );
    assert!(paid["payment"]["paid_at"].is_string());
    assert_eq!(paid["refunds"], json!([]));
    let unpaid = regs
        .iter()
        .find(|o| o["order_number"] == family_no)
        .unwrap();
    assert_eq!(unpaid["care_recipient_id"], family.to_string());
    assert!(unpaid["payment"].is_null());
    let consult = &doc["consultation_bookings"][0];
    assert_eq!(consult["order_kind"], "consultation");
    assert!(consult.get("consultation_mode").is_some());
    let targets: Vec<String> = doc["in_app_notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["target_id"].as_str().unwrap().to_string())
        .collect();
    // Terbaru dulu.
    assert_eq!(targets, vec![n2.to_string(), n1.to_string()]);
    assert_eq!(
        doc["in_app_notifications"][0]["event_type"],
        "complaint_replied"
    );
    // Negatif: tidak ada jejak pesanan, pembayaran, atau notifikasi akun lain; tanpa referensi payment gateway.
    let text = doc.to_string();
    for forbidden in [
        foreign_no.clone(),
        foreign_method.clone(),
        method_name(&foreign_method),
        foreign.to_string(),
        foreign_n.to_string(),
        other.owner_care_recipient_id.to_string(),
        "PP-".to_string(),
        "check_in_code".to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }
    let omitted: Vec<&str> = doc["omitted_categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category"].as_str().unwrap())
        .collect();
    for gone in [
        "clinic_lab_registrations",
        "consultation_bookings",
        "in_app_notifications",
    ] {
        assert!(!omitted.contains(&gone), "{gone}: {omitted:?}");
    }
    assert!(omitted.contains(&"lab_results"), "{omitted:?}");

    // Salinan anggota keluarga: hanya pesanan anggota itu, tanpa notifikasi akun dan tanpa pesanan pemilik akun.
    let doc = copy_of(&f, &p, "portability", family).await;
    assert_eq!(
        order_numbers(&doc, "clinic_lab_registrations"),
        vec![family_no.clone()]
    );
    assert_eq!(doc["consultation_bookings"], json!([]));
    assert_eq!(doc["in_app_notifications"], json!([]));
    let text = doc.to_string();
    for forbidden in [
        lab_no.clone(),
        consult_no.clone(),
        foreign_no.clone(),
        n1.to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }

    // Pasien lain: salinannya hanya memuat pesanan dan notifikasinya sendiri.
    let doc = copy_of(&f, &other, "access_copy", other.owner_care_recipient_id).await;
    assert_eq!(
        order_numbers(&doc, "clinic_lab_registrations"),
        vec![foreign_no]
    );
    assert_eq!(doc["consultation_bookings"], json!([]));
    let targets: Vec<String> = doc["in_app_notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["target_id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(targets, vec![foreign_n.to_string()]);
    assert!(!doc.to_string().contains(&lab_no));
}

// ------------------------------------------- riwayat status, percobaan tak dibayar, jenis pesanan notifikasi (TD-2361/2460)

/// Keyring uji dengan KEK uji yang sama dengan keyring fixture (DEK terbungkus dapat dibuka keduanya).
fn test_keyring() -> crypto::Keyring<identity_support::TestKek> {
    crypto::Keyring::new(
        identity_support::TestKek,
        crypto::KeyringConfig {
            system: crypto::System::RuangSehat,
            cache_ttl: time::Duration::minutes(5),
            cache_capacity: 64,
        },
        Arc::new(SystemClock) as Arc<dyn Clock>,
    )
    .unwrap()
}

/// Cara keterangan riwayat status disegel.
#[derive(Clone, Copy)]
enum Seal {
    /// AAD = baris event sendiri (benar).
    Own,
    /// AAD = baris lain (amplop dipindah/dirusak).
    OtherRow,
    /// AAD benar, tetapi baris `data_key`-nya sudah dimusnahkan (crypto-shredding: `wrapped_dek` kosong).
    Shredded,
}

/// Riwayat status versi 2 pesanan `order` (`from` → `to`, pelaku pasien `actor` atau sistem) dengan keterangan opsional
/// yang disegel DEK baru wadah `status_note` pesanan itu; proyeksi ikut maju. Baris `data_key` yang dimusnahkan
/// disisipkan lewat role pemilik skema dalam keadaan sudah dimusnahkan (keadaan akhir pekerja privasi; trigger satu arah
/// hanya menjaga UPDATE).
async fn advance(
    app: &PgPool,
    owner: &PgPool,
    order: Uuid,
    kind: &str,
    (from, to): (&str, &str),
    actor: Option<Uuid>,
    note: Option<(&str, Seal)>,
) {
    let event = new_id();
    let mut sealed: Option<(Vec<u8>, Uuid)> = None;
    if let Some((text, seal)) = note {
        let (row, dek) = test_keyring()
            .create_data_key(crypto::Container::new(
                crypto::ContainerType::StatusNote,
                order,
            ))
            .await
            .unwrap();
        let aad_row = match seal {
            Seal::Own | Seal::Shredded => event,
            Seal::OtherRow => new_id(),
        };
        let enc = dek
            .seal(
                crypto::EncryptionContext::ORDER_STATUS_EVENT_NOTE,
                aad_row,
                text.as_bytes(),
            )
            .unwrap();
        if matches!(seal, Seal::Shredded) {
            sqlx::query(
                "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref, shredded_at, \
                                           shred_reason) \
                 VALUES ($1, 'status_note', $2, NULL, $3, now(), 'erasure_request')",
            )
            .bind(row.id)
            .bind(order)
            .bind(&row.kek_ref)
            .execute(owner)
            .await
            .unwrap();
        } else {
            let mut conn = app.acquire().await.unwrap();
            crypto::insert_data_key(&mut conn, &row).await.unwrap();
        }
        sealed = Some((enc, row.id));
    }
    sqlx::query(
        "INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, \
                                             reason_code, note_enc, note_data_key_id, actor_type, actor_account_id, \
                                             correlation_id) \
         VALUES ($1, $2, $3, 2, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(event)
    .bind(order)
    .bind(kind)
    .bind(from)
    .bind(to)
    .bind(actor.is_none().then_some("pb_07_elapsed"))
    .bind(sealed.as_ref().map(|(enc, _)| enc.clone()))
    .bind(sealed.as_ref().map(|(_, key)| *key))
    .bind(if actor.is_some() { "patient" } else { "system" })
    .bind(actor)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    sqlx::query("UPDATE app.order_state SET status = $2, version = 2 WHERE patient_order_id = $1")
        .bind(order)
        .bind(to)
        .execute(app)
        .await
        .unwrap();
}

/// Percobaan pembayaran tanpa dana masuk untuk pesanan `order` (harga terkunci dan tarif metode baru; riwayat `pending`
/// lalu `status` bila bukan `pending`); mengembalikan kode metode (nama tampilannya [`method_name`]).
async fn unpaid_attempt(
    owner: &PgPool,
    account_id: Uuid,
    order: Uuid,
    (price, rule): (Uuid, Uuid),
    total: i64,
    status: &str,
) -> String {
    let (fee, lock, attempt) = (new_id(), new_id(), new_id());
    let code = format!("VA{}", random_code(6));
    let mut offset = [0u8; 2];
    crypto::fill_random(&mut offset).unwrap();
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
             effective_from) \
         VALUES ($1, 'patient', $2, $4, 'none', 'patient', \
                 TIMESTAMPTZ '2999-01-01 00:00:00+00' + make_interval(secs => $3))",
    )
    .bind(fee)
    .bind(&code)
    .bind(f64::from(u16::from_le_bytes(offset)))
    .bind(method_name(&code))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, \
             margin_rule_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, \
             service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, \
             transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, 'percent', 1000, $6 - 10000, 10000, $6, 0, $7, $8, 0, NULL, $6 - 10000, $6)",
    )
    .bind(lock)
    .bind(account_id)
    .bind(order)
    .bind(price)
    .bind(rule)
    .bind(total)
    .bind(fee)
    .bind(&code)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, \
             gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, $8, 60, \
                 now() + interval '1 hour')",
    )
    .bind(attempt)
    .bind(account_id)
    .bind(order)
    .bind(lock)
    .bind(new_id())
    .bind(random_code(6))
    .bind(&code)
    .bind(total)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt_status_event (id, payment_attempt_id, version, from_status, to_status, \
             actor_type, actor_account_id, correlation_id) VALUES ($1, $2, 1, NULL, 'pending', 'patient', $3, $4)",
    )
    .bind(new_id())
    .bind(attempt)
    .bind(account_id)
    .bind(new_id())
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt_state (payment_attempt_id, status, version, patient_order_id) \
         VALUES ($1, 'pending', 1, $2)",
    )
    .bind(attempt)
    .bind(order)
    .execute(owner)
    .await
    .unwrap();
    if status != "pending" {
        sqlx::query(
            "INSERT INTO app.payment_attempt_status_event (id, payment_attempt_id, version, from_status, to_status, \
                 actor_type, correlation_id) VALUES ($1, $2, 2, 'pending', $3, 'system', $4)",
        )
        .bind(new_id())
        .bind(attempt)
        .bind(status)
        .bind(new_id())
        .execute(owner)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.payment_attempt_state SET status = $2, version = 2 WHERE payment_attempt_id = $1",
        )
        .bind(attempt)
        .bind(status)
        .execute(owner)
        .await
        .unwrap();
    }
    code
}

/// Notifikasi kejadian `event` bertujuan `subject` untuk akun `account_id`.
async fn notify_event(
    pool: &PgPool,
    event: NotificationEvent,
    account_id: Uuid,
    subject: Uuid,
    at: OffsetDateTime,
) {
    let mut tx = pool.begin().await.unwrap();
    notify_patient(&mut tx, event, account_id, subject, &FixedClock::new(at))
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// Penangkap application log dan security log thread ini (runtime test satu thread: server uji ikut tertangkap).
fn capture_logs() -> (MemorySink, MemorySink, tracing::subscriber::DefaultGuard) {
    let (app, sec) = (MemorySink::default(), MemorySink::default());
    let layer = JsonLogLayer::new(Component::Api, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    (app, sec, set_default_for_test(layer))
}

fn order_of<'a>(doc: &'a Value, category: &str, number: &str) -> &'a Value {
    doc[category]
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["order_number"] == number)
        .unwrap_or_else(|| panic!("{number} tidak ada di {category}: {doc}"))
}

// trace: TD-2361 (riwayat status pesanan beserta keterangannya yang dibuka hanya untuk salinan pasien pemesan, dan
// percobaan pembayaran tanpa dana masuk, masuk salinan US-1604 AC1); TD-2460 (jenis pesanan tujuan notifikasi di
// salinan); KU-03 (riwayat, keterangan, percobaan, dan jenis pesanan pasien lain tidak pernah ikut); keterangan tidak
// pernah ke log; wadah yang dimusnahkan = keterangan kosong dengan penanda `has_note`
#[tokio::test(flavor = "current_thread")]
async fn copy_carries_status_history_notes_unpaid_attempts_and_order_kinds_of_own_orders_only() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let other = new_patient(&f.pool).await;
    let (partner, price, rule) = order_partner(&f.pool, &owner).await;
    const NOTE: &str = "Keterangan sintetis pembatalan pasien";
    const SHREDDED_NOTE: &str = "Keterangan sintetis yang dimusnahkan";
    const FOREIGN_NOTE: &str = "Keterangan sintetis pasien lain";

    // Pasien: klinik dibatalkan pasien dengan keterangan, setelah dua percobaan tak dibayar (dibatalkan, lalu
    // kedaluwarsa); lab dibayar (percobaan yang dibayar bukan "tidak dibayar"); konsultasi kedaluwarsa oleh sistem
    // dengan keterangan yang wadahnya kemudian dimusnahkan.
    let (clinic, clinic_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let cancelled_method = unpaid_attempt(
        &owner,
        p.account_id,
        clinic,
        (price, rule),
        111_000,
        "cancelled",
    )
    .await;
    let expired_method = unpaid_attempt(
        &owner,
        p.account_id,
        clinic,
        (price, rule),
        112_000,
        "expired",
    )
    .await;
    advance(
        &f.pool,
        &owner,
        clinic,
        "clinic_registration",
        ("awaiting_payment", "cancelled_by_patient"),
        Some(p.account_id),
        Some((NOTE, Seal::Own)),
    )
    .await;
    let (lab, lab_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "lab_registration",
    )
    .await;
    let paid_method = capture(&owner, p.account_id, lab, (price, rule), 110_000).await;
    let (consult, consult_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "consultation",
    )
    .await;
    advance(
        &f.pool,
        &owner,
        consult,
        "consultation",
        ("awaiting_payment", "expired"),
        None,
        Some((SHREDDED_NOTE, Seal::Shredded)),
    )
    .await;

    // Pasien lain: pesanan dengan keterangan dan percobaan tak dibayar sendiri.
    let (foreign, foreign_no) = open_order(
        &f.pool,
        other.account_id,
        other.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let foreign_method = unpaid_attempt(
        &owner,
        other.account_id,
        foreign,
        (price, rule),
        99_000,
        "cancelled",
    )
    .await;
    advance(
        &f.pool,
        &owner,
        foreign,
        "clinic_registration",
        ("awaiting_payment", "cancelled_by_patient"),
        Some(other.account_id),
        Some((FOREIGN_NOTE, Seal::Own)),
    )
    .await;

    // Notifikasi pasien: pembayaran pesanan lab (jenis pesanan ikut), keluhan dibalas (bukan pesanan), dan, negatif,
    // tujuan pesanan milik pasien lain (jenisnya tidak pernah terbuka).
    notify_event(
        &f.pool,
        NotificationEvent::PaymentSucceeded,
        p.account_id,
        lab,
        f.t0 - Duration::hours(3),
    )
    .await;
    let complaint = new_id();
    notify(&f.pool, p.account_id, complaint, f.t0 - Duration::hours(2)).await;
    notify_event(
        &f.pool,
        NotificationEvent::PaymentSucceeded,
        p.account_id,
        foreign,
        f.t0 - Duration::hours(1),
    )
    .await;

    let (app_log, sec_log, guard) = capture_logs();
    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    drop(guard);

    // Riwayat status klinik: versi 1 tanpa keterangan, versi 2 dengan keterangan yang dibuka.
    let clinic_doc = order_of(&doc, "clinic_lab_registrations", &clinic_no);
    let history = clinic_doc["status_history"].as_array().unwrap();
    assert_eq!(history.len(), 2, "{clinic_doc}");
    assert_eq!(history[0]["version"], 1);
    assert!(history[0]["from_status"].is_null());
    assert_eq!(history[0]["to_status"], "awaiting_payment");
    assert_eq!(history[0]["actor_type"], "patient");
    assert_eq!(history[0]["has_note"], false);
    assert!(history[0]["note"].is_null());
    assert_eq!(history[1]["version"], 2);
    assert_eq!(history[1]["from_status"], "awaiting_payment");
    assert_eq!(history[1]["to_status"], "cancelled_by_patient");
    assert_eq!(history[1]["has_note"], true);
    assert_eq!(history[1]["note"], NOTE);
    assert!(history[1]["changed_at"].is_string());
    // Minimisasi: tanpa ID akun pelaku.
    assert!(history[1].get("actor_account_id").is_none(), "{clinic_doc}");
    assert!(!clinic_doc.to_string().contains(&p.account_id.to_string()));
    // Percobaan tak dibayar klinik: keduanya, dengan nama metode dan batas bayar.
    let attempts = clinic_doc["unpaid_payment_attempts"].as_array().unwrap();
    let got: Vec<String> = attempts
        .iter()
        .map(|a| {
            format!(
                "{}:{}:{}",
                a["method_code"].as_str().unwrap(),
                a["status"].as_str().unwrap(),
                a["amount_idr"].as_i64().unwrap()
            )
        })
        .collect();
    assert_eq!(
        sorted(got),
        sorted(vec![
            format!("{cancelled_method}:cancelled:111000"),
            format!("{expired_method}:expired:112000"),
        ])
    );
    for a in attempts {
        let code = a["method_code"].as_str().unwrap();
        assert_eq!(a["method_name"], method_name(code).as_str());
        assert!(a["expires_at"].is_string() && a["created_at"].is_string());
        assert!(a["status_updated_at"].is_string());
    }
    // Lab dibayar: percobaan yang dibayar tidak dicantumkan sebagai tak dibayar.
    let lab_doc = order_of(&doc, "clinic_lab_registrations", &lab_no);
    assert_eq!(lab_doc["payment"]["method_code"], paid_method.as_str());
    assert_eq!(lab_doc["unpaid_payment_attempts"], json!([]));
    assert_eq!(lab_doc["status_history"].as_array().unwrap().len(), 1);
    // Konsultasi: wadah keterangan dimusnahkan = penanda tetap, isi kosong; pelaku sistem dengan kode pemicu.
    let consult_doc = order_of(&doc, "consultation_bookings", &consult_no);
    let history = consult_doc["status_history"].as_array().unwrap();
    assert_eq!(history.len(), 2, "{consult_doc}");
    assert_eq!(history[1]["to_status"], "expired");
    assert_eq!(history[1]["actor_type"], "system");
    assert_eq!(history[1]["reason_code"], "pb_07_elapsed");
    assert_eq!(history[1]["has_note"], true);
    assert!(history[1]["note"].is_null(), "{consult_doc}");

    // TD-2460: jenis pesanan tujuan hanya untuk pesanan milik akun ini (terbaru dulu).
    let kinds: Vec<(String, Value)> = doc["in_app_notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| {
            (
                n["target_id"].as_str().unwrap().to_string(),
                n["order_kind"].clone(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            (foreign.to_string(), Value::Null),
            (complaint.to_string(), Value::Null),
            (lab.to_string(), json!("lab_registration")),
        ]
    );

    // Kategori yang kini disalin tidak lagi di omitted_categories.
    let omitted: Vec<&str> = doc["omitted_categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category"].as_str().unwrap())
        .collect();
    for gone in [
        "order_status_history",
        "unpaid_payment_attempts",
        "uncaptured_payment_receipts",
    ] {
        assert!(!omitted.contains(&gone), "{gone}: {omitted:?}");
    }

    // Negatif: tanpa isi keterangan yang dimusnahkan, keterangan/percobaan/pesanan pasien lain, atau referensi gateway.
    let text = doc.to_string();
    for forbidden in [
        SHREDDED_NOTE.to_string(),
        FOREIGN_NOTE.to_string(),
        foreign_no.clone(),
        foreign_method.clone(),
        method_name(&foreign_method),
        "PP-".to_string(),
        "idempotency".to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }
    // Keterangan tidak pernah ke application log atau security log.
    let logs = format!("{}\n{}", app_log.text(), sec_log.text());
    for secret in [NOTE, SHREDDED_NOTE, FOREIGN_NOTE] {
        assert!(!logs.contains(secret), "{secret}: {logs}");
    }

    // Salinan pasien lain hanya memuat riwayat dan percobaannya sendiri.
    let doc = copy_of(&f, &other, "access_copy", other.owner_care_recipient_id).await;
    let foreign_doc = order_of(&doc, "clinic_lab_registrations", &foreign_no);
    assert_eq!(foreign_doc["status_history"][1]["note"], FOREIGN_NOTE);
    assert_eq!(
        foreign_doc["unpaid_payment_attempts"][0]["method_code"],
        foreign_method.as_str()
    );
    let text = doc.to_string();
    for forbidden in [
        NOTE.to_string(),
        cancelled_method,
        expired_method,
        clinic_no,
        lab.to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }
}

// trace: TD-2361 negatif (keterangan yang amplopnya dipindah dari baris lain tidak dapat dibuka: galat internal tanpa
// salinan sebagian dan tanpa paket; isi keterangan tidak pernah ke respons atau log)
#[tokio::test(flavor = "current_thread")]
async fn tampered_status_note_fails_the_copy_without_partial_file_or_logged_note() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let owner = owner_pool().await;
    let (partner, _, _) = order_partner(&f.pool, &owner).await;
    const NOTE: &str = "Keterangan sintetis yang dipindah";
    let (order, _) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    advance(
        &f.pool,
        &owner,
        order,
        "clinic_registration",
        ("awaiting_payment", "cancelled_by_patient"),
        Some(p.account_id),
        Some((NOTE, Seal::OtherRow)),
    )
    .await;
    let id = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
    f.complete(id, f.t0).await;

    let (app_log, sec_log, guard) = capture_logs();
    let r = f
        .post(
            &download_path(id),
            &f.fresh(&p),
            &json!({ "format": "machine_readable" }),
        )
        .await;
    drop(guard);
    assert_eq!(r.status, 500, "{}", r.body);
    assert_eq!(rc(&r), "9001", "{}", r.body);
    assert!(!r.body.contains(NOTE), "{}", r.body);
    // Tidak ada paket atau berkas sebagian.
    assert!(f.packages(id).await.is_empty());
    let logs = format!("{}\n{}", app_log.text(), sec_log.text());
    assert!(
        logs.contains("patient_data_export_status_note_unreadable"),
        "{logs}"
    );
    assert!(!logs.contains(NOTE), "{logs}");
    assert!(!logs.contains(&order.to_string()), "{logs}");
}

// ------------------------------------------------ dana yang tidak mengonfirmasi pesanan (TD-2561)

/// Harga terkunci dan percobaan baru (tarif metode baru) untuk pesanan `order`, lalu penerimaan dana `received` dengan
/// hasil `outcome` (bukan `captured`) dan, bila `refund` berisi status, refund RF-12/13/14 atas dana itu (riwayat dan
/// proyeksi status). Mengembalikan kode metode (nama tampilannya [`method_name`]).
async fn unconfirmed_receipt(
    owner: &PgPool,
    account_id: Uuid,
    order: Uuid,
    (price, rule): (Uuid, Uuid),
    received: i64,
    outcome: &str,
    refund: Option<&str>,
) -> String {
    let (fee, lock, attempt, receipt) = (new_id(), new_id(), new_id(), new_id());
    let code = format!("VA{}", random_code(6));
    let mut offset = [0u8; 2];
    crypto::fill_random(&mut offset).unwrap();
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, charged_to, \
             effective_from) \
         VALUES ($1, 'patient', $2, $4, 'none', 'patient', \
                 TIMESTAMPTZ '2999-01-01 00:00:00+00' + make_interval(secs => $3))",
    )
    .bind(fee)
    .bind(&code)
    .bind(f64::from(u16::from_le_bytes(offset)))
    .bind(method_name(&code))
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_price_lock (id, created_by, patient_order_id, partner_service_price_id, \
             margin_rule_id, margin_type, margin_percent_bp, service_partner_total_idr, service_margin_total_idr, \
             service_price_total_idr, shipping_fee_idr, payment_method_fee_id, payment_method_code, \
             transaction_fee_idr, expected_mdr_idr, expected_partner_share_idr, total_idr) \
         VALUES ($1, $2, $3, $4, $5, 'percent', 1000, 90000, 10000, 100000, 0, $6, $7, 0, NULL, 90000, 100000)",
    )
    .bind(lock)
    .bind(account_id)
    .bind(order)
    .bind(price)
    .bind(rule)
    .bind(fee)
    .bind(&code)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_attempt (id, created_by, patient_order_id, order_price_lock_id, idempotency_key, \
             gateway_provider, gateway_order_ref, payment_method_code, amount_idr, due_minutes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, 'doku_simulation', \
                 'PP-' || to_char(now() AT TIME ZONE 'Asia/Jakarta', 'YYMMDD') || '-' || $6, $7, 100000, 60, \
                 now() + interval '1 hour')",
    )
    .bind(attempt)
    .bind(account_id)
    .bind(order)
    .bind(lock)
    .bind(new_id())
    .bind(random_code(6))
    .bind(&code)
    .execute(owner)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, gateway_transaction_ref, \
             amount_received_idr, received_at, outcome) VALUES ($1, $2, $3, $4, $5, now(), $6)",
    )
    .bind(receipt)
    .bind(attempt)
    .bind(order)
    .bind(format!("TRX-SINTETIS-{code}"))
    .bind(received)
    .bind(outcome)
    .execute(owner)
    .await
    .unwrap();
    if let Some(status) = refund {
        let (refund_id, case) = (
            new_id(),
            match outcome {
                "duplicate" => "rf_12",
                "late_unavailable" => "rf_13",
                _ => "rf_14",
            },
        );
        sqlx::query(
            "INSERT INTO app.refund (id, patient_order_id, payment_receipt_id, payment_attempt_id, refund_case, \
                 liability_group, amount_idr) VALUES ($1, $2, $3, $4, $5, 'platform_cause', $6)",
        )
        .bind(refund_id)
        .bind(order)
        .bind(receipt)
        .bind(attempt)
        .bind(case)
        .bind(received)
        .execute(owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, \
                 correlation_id) VALUES ($1, $2, 1, NULL, 'processing', 'system', $3)",
        )
        .bind(new_id())
        .bind(refund_id)
        .bind(new_id())
        .execute(owner)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.refund_state (refund_id, status, version) VALUES ($1, 'processing', 1)",
        )
        .bind(refund_id)
        .execute(owner)
        .await
        .unwrap();
        if status != "processing" {
            sqlx::query(
                "INSERT INTO app.refund_status_event (id, refund_id, version, from_status, to_status, actor_type, \
                     correlation_id) VALUES ($1, $2, 2, 'processing', $3, 'system', $4)",
            )
            .bind(new_id())
            .bind(refund_id)
            .bind(status)
            .bind(new_id())
            .execute(owner)
            .await
            .unwrap();
            sqlx::query(
                "UPDATE app.refund_state SET status = $2, version = 2 WHERE refund_id = $1",
            )
            .bind(refund_id)
            .bind(status)
            .execute(owner)
            .await
            .unwrap();
        }
    }
    code
}

// trace: TD-2561 (dana yang diterima tetapi tidak mengonfirmasi pesanan masuk salinan US-1604 AC1: waktu, nominal, hasil,
// metode, refund atas dana itu; KEPUTUSAN-3441 isi minimal tanpa referensi penyedia); KU-03 (dana pasien lain tidak
// pernah ikut)
#[tokio::test]
async fn copy_lists_funds_that_did_not_confirm_the_order_with_their_refund_for_own_orders_only() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let other = new_patient(&f.pool).await;
    let (partner, price, rule) = order_partner(&f.pool, &owner).await;

    // Pasien: lab dibayar lalu dibayar lagi (pembayaran ganda, refund RF-12 berhasil); klinik dibayar dengan nominal
    // berbeda (belum ada refund).
    let (lab, lab_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "lab_registration",
    )
    .await;
    let paid_method = capture(&owner, p.account_id, lab, (price, rule), 100_000).await;
    let duplicate_method = unconfirmed_receipt(
        &owner,
        p.account_id,
        lab,
        (price, rule),
        100_000,
        "duplicate",
        Some("succeeded"),
    )
    .await;
    let (clinic, clinic_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let mismatch_method = unconfirmed_receipt(
        &owner,
        p.account_id,
        clinic,
        (price, rule),
        90_000,
        "amount_mismatch",
        None,
    )
    .await;
    // Pasien lain: dana terlambat dengan refund RF-13 sendiri.
    let (foreign, foreign_no) = open_order(
        &f.pool,
        other.account_id,
        other.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let foreign_method = unconfirmed_receipt(
        &owner,
        other.account_id,
        foreign,
        (price, rule),
        87_654,
        "late_unavailable",
        Some("processing"),
    )
    .await;

    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    let lab_doc = order_of(&doc, "clinic_lab_registrations", &lab_no);
    // Pembayaran yang mengonfirmasi pesanan tetap satu; dana ganda dicantumkan terpisah beserta refundnya.
    assert_eq!(lab_doc["payment"]["method_code"], paid_method.as_str());
    let receipts = lab_doc["unconfirmed_payment_receipts"].as_array().unwrap();
    assert_eq!(receipts.len(), 1, "{lab_doc}");
    let r = &receipts[0];
    assert_eq!(r["outcome"], "duplicate");
    assert_eq!(r["amount_idr"], 100_000);
    assert_eq!(r["method_code"], duplicate_method.as_str());
    assert_eq!(r["method_name"], method_name(&duplicate_method).as_str());
    assert!(r["received_at"].is_string());
    assert_eq!(r["refund"]["status"], "succeeded");
    assert_eq!(r["refund"]["amount_idr"], 100_000);
    // Refund yang sama juga ada di daftar refund pesanan.
    assert_eq!(lab_doc["refunds"].as_array().unwrap().len(), 1);
    assert_eq!(
        lab_doc["refunds"][0]["created_at"],
        r["refund"]["created_at"]
    );
    // Dana yang diterima bukan "percobaan tak dibayar".
    assert_eq!(lab_doc["unpaid_payment_attempts"], json!([]));
    let clinic_doc = order_of(&doc, "clinic_lab_registrations", &clinic_no);
    assert!(clinic_doc["payment"].is_null());
    assert_eq!(clinic_doc["unpaid_payment_attempts"], json!([]));
    let r = &clinic_doc["unconfirmed_payment_receipts"][0];
    assert_eq!(r["outcome"], "amount_mismatch");
    assert_eq!(r["amount_idr"], 90_000);
    assert_eq!(r["method_name"], method_name(&mismatch_method).as_str());
    assert!(r["refund"].is_null());
    assert_eq!(clinic_doc["refunds"], json!([]));
    // Minimisasi: hanya isi minimal yang tercantum.
    let mut keys: Vec<&str> = r.as_object().unwrap().keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "amount_idr",
            "method_code",
            "method_name",
            "outcome",
            "received_at",
            "refund"
        ]
    );
    let omitted: Vec<&str> = doc["omitted_categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category"].as_str().unwrap())
        .collect();
    assert!(
        !omitted.contains(&"uncaptured_payment_receipts"),
        "{omitted:?}"
    );

    // Negatif: tanpa dana, metode, atau pesanan pasien lain; tanpa referensi transaksi penyedia atau kunci idempotensi.
    let text = doc.to_string();
    for forbidden in [
        foreign_no.clone(),
        foreign_method.clone(),
        method_name(&foreign_method),
        "late_unavailable".to_string(),
        "TRX-SINTETIS".to_string(),
        "PP-".to_string(),
        "idempotency".to_string(),
        "gateway".to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }

    // Salinan pasien lain hanya memuat dananya sendiri.
    let doc = copy_of(&f, &other, "access_copy", other.owner_care_recipient_id).await;
    let foreign_doc = order_of(&doc, "clinic_lab_registrations", &foreign_no);
    let r = &foreign_doc["unconfirmed_payment_receipts"][0];
    assert_eq!(r["outcome"], "late_unavailable");
    assert_eq!(r["refund"]["status"], "processing");
    let text = doc.to_string();
    for forbidden in [
        lab_no,
        clinic_no,
        duplicate_method,
        mismatch_method,
        "TRX-SINTETIS".to_string(),
    ] {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }
}

// --------------------------------------------------------------- keluhan awal konsultasi (TD-2360)

/// Cara keluhan awal disegel.
#[derive(Clone, Copy)]
enum ComplaintSeal {
    /// DEK chat sesi, AAD = sesi sendiri (benar).
    Own,
    /// DEK chat sesi, AAD = sesi lain (amplop dipindah/dirusak).
    OtherSession,
    /// DEK wadah chat sesi lain (kunci wadah lain), AAD benar.
    ForeignKey,
    /// Benar, tetapi DEK chat sudah dimusnahkan (crypto-shredding).
    Shredded,
}

/// Sesi konsultasi untuk pesanan konsultasi `order` (tenaga kesehatan dan slot baru di rekanan `partner`) dengan keluhan
/// awal opsional. Kedua DEK sesi dibuat keyring uji; DEK chat yang dimusnahkan disisipkan lewat role pemilik skema dalam
/// keadaan akhir pekerja privasi.
async fn session_with_complaint(
    app: &PgPool,
    owner: &PgPool,
    order: Uuid,
    partner: Uuid,
    complaint: Option<(&str, ComplaintSeal)>,
) {
    let (account, hw, slot, session) = (new_id(), new_id(), new_id(), new_id());
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                  full_name) \
         VALUES ($1, 'health_worker', 'nakes', $2, $3, 'active', now(), 'Nakes Salinan Sintetis')",
    )
    .bind(account)
    .bind(format!("sub-nakes-salinan-{}", account.simple()))
    .bind(format!("nakes-salinan-{}@contoh.invalid", account.simple()))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, \
                                        approved_at) \
         VALUES ($1, $2, $3, 'Nakes Salinan Sintetis', 'doctor', 'approved', now())",
    )
    .bind(hw)
    .bind(account)
    .bind(partner)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
         VALUES ($1, $2, 'chat', date_trunc('minute', now()) + interval '1 day', \
                 date_trunc('minute', now()) + interval '1 day 30 minutes')",
    )
    .bind(slot)
    .bind(hw)
    .execute(app)
    .await
    .unwrap();
    let keyring = test_keyring();
    let (chat_row, chat) = keyring
        .create_data_key(crypto::Container::new(
            crypto::ContainerType::ConsultationChat,
            session,
        ))
        .await
        .unwrap();
    let (_, foreign_chat) = keyring
        .create_data_key(crypto::Container::new(
            crypto::ContainerType::ConsultationChat,
            new_id(),
        ))
        .await
        .unwrap();
    let (clinical_row, _) = keyring
        .create_data_key(crypto::Container::new(
            crypto::ContainerType::ConsultationClinical,
            session,
        ))
        .await
        .unwrap();
    if matches!(complaint, Some((_, ComplaintSeal::Shredded))) {
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref, shredded_at, \
                                       shred_reason) \
             VALUES ($1, 'consultation_chat', $2, NULL, $3, now(), 'erasure_request')",
        )
        .bind(chat_row.id)
        .bind(session)
        .bind(&chat_row.kek_ref)
        .execute(owner)
        .await
        .unwrap();
    } else {
        let mut conn = app.acquire().await.unwrap();
        crypto::insert_data_key(&mut conn, &chat_row).await.unwrap();
    }
    {
        let mut conn = app.acquire().await.unwrap();
        crypto::insert_data_key(&mut conn, &clinical_row)
            .await
            .unwrap();
    }
    let sealed = complaint.map(|(text, seal)| {
        let (key, aad) = match seal {
            ComplaintSeal::Own | ComplaintSeal::Shredded => (&chat, session),
            ComplaintSeal::OtherSession => (&chat, new_id()),
            ComplaintSeal::ForeignKey => (&foreign_chat, session),
        };
        key.seal(
            crypto::EncryptionContext::CONSULTATION_SESSION_CHIEF_COMPLAINT,
            aad,
            text.as_bytes(),
        )
        .unwrap()
    });
    sqlx::query(
        "INSERT INTO app.consultation_session (id, created_by, patient_order_id, order_kind, health_worker_id, \
             consultation_slot_id, consultation_mode, scheduled_start_at, scheduled_end_at, duration_minutes, \
             chief_complaint_enc, chat_data_key_id, clinical_data_key_id) \
         SELECT $1, o.created_by, o.id, 'consultation', $3, s.id, 'chat', s.start_at, s.end_at, 30, $4, $5, $6 \
           FROM app.patient_order o, app.consultation_slot s WHERE o.id = $2 AND s.id = $7",
    )
    .bind(session)
    .bind(order)
    .bind(hw)
    .bind(sealed)
    .bind(chat_row.id)
    .bind(clinical_row.id)
    .bind(slot)
    .execute(app)
    .await
    .unwrap();
}

// trace: TD-2360 (isi keluhan awal konsultasi masuk salinan US-1604 AC1, dibuka dengan DEK wadah `consultation_chat`
// sesi hanya untuk subjek salinan); KU-03 / TC-US-1604-2 (keluhan pasien lain dan, di salinan anggota keluarga, keluhan
// pemilik akun tidak pernah ikut); isi keluhan tidak pernah ke log; wadah dimusnahkan = penanda tetap, isi kosong
#[tokio::test(flavor = "current_thread")]
async fn copy_carries_the_subjects_own_chief_complaints_only_and_never_logs_them() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let other = new_patient(&f.pool).await;
    let (partner, _, _) = order_partner(&f.pool, &owner).await;
    const MINE: &str = "Keluhan sintetis pusing sejak dua hari";
    const MEMBER: &str = "Keluhan sintetis anak demam ringan";
    const SHREDDED: &str = "Keluhan sintetis yang dimusnahkan";
    const FOREIGN: &str = "Keluhan sintetis pasien lain";

    let mut orders = Vec::new();
    for (recipient, complaint) in [
        (p.owner_care_recipient_id, Some((MINE, ComplaintSeal::Own))),
        (family, Some((MEMBER, ComplaintSeal::Own))),
        (
            p.owner_care_recipient_id,
            Some((SHREDDED, ComplaintSeal::Shredded)),
        ),
        (p.owner_care_recipient_id, None),
    ] {
        let (order, number) =
            open_order(&f.pool, p.account_id, recipient, partner, "consultation").await;
        session_with_complaint(&f.pool, &owner, order, partner, complaint).await;
        orders.push(number);
    }
    let (foreign, foreign_no) = open_order(
        &f.pool,
        other.account_id,
        other.owner_care_recipient_id,
        partner,
        "consultation",
    )
    .await;
    session_with_complaint(
        &f.pool,
        &owner,
        foreign,
        partner,
        Some((FOREIGN, ComplaintSeal::Own)),
    )
    .await;

    let (app_log, sec_log, guard) = capture_logs();
    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    let member_doc = copy_of(&f, &p, "portability", family).await;
    drop(guard);

    let mine = order_of(&doc, "consultation_bookings", &orders[0]);
    assert_eq!(mine["has_chief_complaint"], true);
    assert_eq!(mine["chief_complaint"], MINE);
    // Pemilik akun adalah pemesan pesanan anggota keluarga (cakupan pesanan salinan pemilik akun, KEPUTUSAN-3442).
    let member = order_of(&doc, "consultation_bookings", &orders[1]);
    assert_eq!(member["chief_complaint"], MEMBER);
    let shredded = order_of(&doc, "consultation_bookings", &orders[2]);
    assert_eq!(shredded["has_chief_complaint"], true);
    assert!(shredded["chief_complaint"].is_null(), "{shredded}");
    let none = order_of(&doc, "consultation_bookings", &orders[3]);
    assert_eq!(none["has_chief_complaint"], false);
    assert!(none["chief_complaint"].is_null());
    let omitted: Vec<&str> = doc["omitted_categories"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["category"].as_str().unwrap())
        .collect();
    assert!(
        !omitted.contains(&"consultation_chief_complaint"),
        "{omitted:?}"
    );
    let text = doc.to_string();
    for forbidden in [SHREDDED, FOREIGN, foreign_no.as_str()] {
        assert!(!text.contains(forbidden), "{forbidden}: {text}");
    }

    // Salinan anggota keluarga: hanya keluhan untuk anggota itu.
    assert_eq!(
        order_numbers(&member_doc, "consultation_bookings"),
        vec![orders[1].clone()]
    );
    assert_eq!(
        member_doc["consultation_bookings"][0]["chief_complaint"],
        MEMBER
    );
    let text = member_doc.to_string();
    for forbidden in [MINE, FOREIGN] {
        assert!(!text.contains(forbidden), "{forbidden}: {text}");
    }

    // Isi keluhan tidak pernah ke application log atau security log.
    let logs = format!("{}\n{}", app_log.text(), sec_log.text());
    for secret in [MINE, MEMBER, SHREDDED, FOREIGN] {
        assert!(!logs.contains(secret), "{secret}: {logs}");
    }

    // Salinan pasien lain hanya memuat keluhannya sendiri.
    let doc = copy_of(&f, &other, "access_copy", other.owner_care_recipient_id).await;
    assert_eq!(
        order_of(&doc, "consultation_bookings", &foreign_no)["chief_complaint"],
        FOREIGN
    );
    let text = doc.to_string();
    for forbidden in [MINE, MEMBER] {
        assert!(!text.contains(forbidden), "{forbidden}: {text}");
    }
}

/// Menulis kejadian kehadiran `role`/`event` sesi pesanan `order` pada jam `at` (lewat role runtime, hak INSERT tabel T).
/// Akun peserta: pemesan untuk `patient`, akun tenaga kesehatan sesi untuk `health_worker`.
async fn attendance_row(app: &PgPool, order: Uuid, role: &str, event: &str, at: OffsetDateTime) {
    sqlx::query(
        "INSERT INTO app.consultation_attendance_event \
             (id, created_at, created_by, consultation_session_id, participant_role, account_id, event_type) \
         SELECT $1, $2, acc, s.id, $3, acc, $4 \
           FROM app.consultation_session s \
           JOIN app.patient_order o ON o.id = s.patient_order_id \
           JOIN app.health_worker h ON h.id = s.health_worker_id \
          CROSS JOIN LATERAL (SELECT CASE WHEN $3 = 'patient' THEN o.created_by ELSE h.account_id END AS acc) a \
          WHERE s.patient_order_id = $5",
    )
    .bind(new_id())
    .bind(at)
    .bind(role)
    .bind(event)
    .bind(order)
    .execute(app)
    .await
    .unwrap();
}

// trace: US-1604 AC1 + US-305/US-306 (kehadiran pihak pasien di sesi konsultasi masuk salinan: jenis kejadian dan jam
// server, urut waktu); negatif: kejadian tenaga kesehatan, ID akun peserta, dan kehadiran pasien lain tidak pernah ikut;
// sesi tanpa kehadiran = larik kosong; salinan anggota keluarga hanya sesi anggota itu
#[tokio::test(flavor = "current_thread")]
async fn copy_carries_the_patients_own_session_attendance_but_never_the_health_workers() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let family = new_family_member(&f.pool, p.account_id).await;
    let other = new_patient(&f.pool).await;
    let (partner, _, _) = order_partner(&f.pool, &owner).await;
    let mut orders = Vec::new();
    for (account, recipient) in [
        (p.account_id, p.owner_care_recipient_id),
        (p.account_id, family),
        (p.account_id, p.owner_care_recipient_id),
        (other.account_id, other.owner_care_recipient_id),
    ] {
        let (order, number) =
            open_order(&f.pool, account, recipient, partner, "consultation").await;
        session_with_complaint(&f.pool, &owner, order, partner, None).await;
        orders.push((order, number));
    }
    let base = f.t0 - Duration::hours(2);
    let (mine, member, untouched, foreign) = (&orders[0], &orders[1], &orders[2], &orders[3]);
    // Tenaga kesehatan bergabung lebih dulu; kejadian pasien disisipkan tidak berurutan.
    attendance_row(&f.pool, mine.0, "health_worker", "joined", base).await;
    attendance_row(
        &f.pool,
        mine.0,
        "patient",
        "left",
        base + Duration::minutes(20),
    )
    .await;
    attendance_row(
        &f.pool,
        mine.0,
        "patient",
        "joined",
        base + Duration::minutes(2),
    )
    .await;
    attendance_row(
        &f.pool,
        mine.0,
        "health_worker",
        "left",
        base + Duration::minutes(25),
    )
    .await;
    attendance_row(
        &f.pool,
        member.0,
        "patient",
        "joined",
        base + Duration::minutes(3),
    )
    .await;
    attendance_row(
        &f.pool,
        foreign.0,
        "patient",
        "joined",
        base + Duration::minutes(4),
    )
    .await;
    let hw_accounts: Vec<Uuid> = sqlx::query_scalar(
        "SELECT h.account_id FROM app.consultation_session s \
           JOIN app.health_worker h ON h.id = s.health_worker_id \
          WHERE s.patient_order_id = ANY($1)",
    )
    .bind(orders.iter().map(|o| o.0).collect::<Vec<_>>())
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(hw_accounts.len(), 4);

    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    let att = |doc: &Value, number: &str| -> Vec<(String, String, OffsetDateTime)> {
        order_of(doc, "consultation_bookings", number)["attendance"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                (
                    a["participant_role"].as_str().unwrap().to_owned(),
                    a["event_type"].as_str().unwrap().to_owned(),
                    ts(&a["occurred_at"]),
                )
            })
            .collect()
    };
    let patient = |e: &str, m: i64| {
        (
            "patient".to_owned(),
            e.to_owned(),
            base + Duration::minutes(m),
        )
    };
    assert_eq!(
        att(&doc, &mine.1),
        vec![patient("joined", 2), patient("left", 20)]
    );
    assert_eq!(att(&doc, &member.1), vec![patient("joined", 3)]);
    assert_eq!(att(&doc, &untouched.1), vec![]);
    // Setiap kejadian hanya memuat peran, jenis, dan jam (tanpa ID akun atau sesi).
    for a in order_of(&doc, "consultation_bookings", &mine.1)["attendance"]
        .as_array()
        .unwrap()
    {
        let mut keys: Vec<&str> = a.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["event_type", "occurred_at", "participant_role"],
            "{a}"
        );
    }
    let text = doc.to_string();
    for forbidden in hw_accounts
        .iter()
        .map(|id| id.to_string())
        .chain([foreign.1.clone(), other.account_id.to_string()])
    {
        assert!(!text.contains(&forbidden), "{forbidden}: {text}");
    }

    // Salinan anggota keluarga: hanya sesi anggota itu.
    let member_doc = copy_of(&f, &p, "portability", family).await;
    assert_eq!(
        order_numbers(&member_doc, "consultation_bookings"),
        vec![member.1.clone()]
    );
    assert_eq!(att(&member_doc, &member.1), vec![patient("joined", 3)]);

    // Salinan pasien lain hanya memuat kehadirannya sendiri.
    let doc = copy_of(&f, &other, "access_copy", other.owner_care_recipient_id).await;
    assert_eq!(att(&doc, &foreign.1), vec![patient("joined", 4)]);
    assert_eq!(
        order_numbers(&doc, "consultation_bookings"),
        vec![foreign.1.clone()]
    );
}

// trace: TD-2360 negatif (keluhan yang amplopnya dipindah dari sesi lain atau disegel DEK wadah sesi lain tidak dapat dibuka:
// galat internal 9001 tanpa salinan sebagian dan tanpa paket; isi keluhan tidak pernah ke respons atau log)
#[tokio::test(flavor = "current_thread")]
async fn tampered_chief_complaint_fails_the_copy_without_partial_file_or_logged_text() {
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let (partner, _, _) = order_partner(&f.pool, &owner).await;
    for (seal, text) in [
        (
            ComplaintSeal::OtherSession,
            "Keluhan sintetis yang dipindah",
        ),
        (
            ComplaintSeal::ForeignKey,
            "Keluhan sintetis kunci wadah lain",
        ),
    ] {
        let p = new_patient(&f.pool).await;
        let (order, _) = open_order(
            &f.pool,
            p.account_id,
            p.owner_care_recipient_id,
            partner,
            "consultation",
        )
        .await;
        session_with_complaint(&f.pool, &owner, order, partner, Some((text, seal))).await;
        let id = f.submit(&p, "access_copy", p.owner_care_recipient_id).await;
        f.complete(id, f.t0).await;

        let (app_log, sec_log, guard) = capture_logs();
        let r = f
            .post(
                &download_path(id),
                &f.fresh(&p),
                &json!({ "format": "machine_readable" }),
            )
            .await;
        drop(guard);
        assert_eq!(r.status, 500, "{text}: {}", r.body);
        assert_eq!(rc(&r), "9001", "{}", r.body);
        assert!(!r.body.contains(text), "{}", r.body);
        // Tidak ada paket atau berkas sebagian.
        assert!(f.packages(id).await.is_empty(), "{text}");
        let logs = format!("{}\n{}", app_log.text(), sec_log.text());
        assert!(
            logs.contains("patient_data_export_chief_complaint_unreadable"),
            "{logs}"
        );
        assert!(!logs.contains(text), "{logs}");
        assert!(!logs.contains(&order.to_string()), "{logs}");
    }
}

// trace: TD-2365 (pesanan salinan dibaca per halaman EXPORT_ORDER_BATCH dengan keyset; lebih dari dua halaman, termasuk
// waktu buat kembar di batas halaman, menghasilkan semua pesanan tepat sekali dalam urutan terbaru dulu; pembayaran
// pesanan di halaman terakhir tetap tergabung)
#[tokio::test]
async fn copy_pages_through_more_orders_than_one_batch_without_losing_or_reordering_any() {
    use rs_backend::modules::ordering::api::EXPORT_ORDER_BATCH;
    let f = Fixture::new().await;
    let owner = owner_pool().await;
    let p = new_patient(&f.pool).await;
    let (partner, price, rule) = order_partner(&f.pool, &owner).await;

    // Pesanan terbayar paling lama (dibuat sekarang); 2 halaman penuh pesanan lebih baru di atasnya, berpasangan dengan
    // waktu buat yang sama sehingga urutan di dalam pasangan ditentukan `id` (pasangan terbelah di batas halaman).
    let (paid, paid_no) = open_order(
        &f.pool,
        p.account_id,
        p.owner_care_recipient_id,
        partner,
        "clinic_registration",
    )
    .await;
    let method = capture(&owner, p.account_id, paid, (price, rule), 120_000).await;
    let n = 2 * EXPORT_ORDER_BATCH + 1;
    let ids: Vec<Uuid> = (0..n).map(|_| new_id()).collect();
    let numbers: Vec<String> = (0..n)
        .map(|_| format!("RS-270302-{}", random_code(6)))
        .collect();
    let offsets: Vec<i32> = (0..n).map(|i| i32::try_from(i / 2 + 1).unwrap()).collect();
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_at, created_by, order_number, order_kind, patient_id, \
                                        care_recipient_id, partner_id, client_request_id) \
         SELECT t.id, now() + make_interval(secs => t.off), $4, t.no, 'clinic_registration', \
                (SELECT id FROM app.patient WHERE account_id = $4), $5, $6, uuidv7() \
           FROM unnest($1::uuid[], $2::text[], $3::int[]) AS t(id, no, off)",
    )
    .bind(&ids)
    .bind(&numbers)
    .bind(&offsets)
    .bind(p.account_id)
    .bind(p.owner_care_recipient_id)
    .bind(partner)
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_status_event (id, patient_order_id, order_kind, version, from_status, to_status, \
                                             actor_type, actor_account_id, correlation_id) \
         SELECT uuidv7(), t.id, 'clinic_registration', 1, NULL, 'awaiting_payment', 'patient', $2, \
                uuidv7() \
           FROM unnest($1::uuid[]) AS t(id)",
    )
    .bind(&ids)
    .bind(p.account_id)
    .execute(&f.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.order_state (patient_order_id, status, version) \
         SELECT t.id, 'awaiting_payment', 1 FROM unnest($1::uuid[]) AS t(id)",
    )
    .bind(&ids)
    .execute(&f.pool)
    .await
    .unwrap();
    let expected: Vec<String> = sqlx::query_scalar(
        "SELECT order_number FROM app.patient_order \
          WHERE patient_id = (SELECT id FROM app.patient WHERE account_id = $1) \
          ORDER BY created_at DESC, id DESC",
    )
    .bind(p.account_id)
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(expected.len(), n + 1);
    assert_eq!(expected.last(), Some(&paid_no));

    let doc = copy_of(&f, &p, "access_copy", p.owner_care_recipient_id).await;
    let regs = doc["clinic_lab_registrations"].as_array().unwrap();
    let got: Vec<String> = regs
        .iter()
        .map(|o| o["order_number"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(got, expected, "semua pesanan tepat sekali, terbaru dulu");
    for o in regs {
        assert_eq!(o["status_history"].as_array().unwrap().len(), 1);
    }
    let last = order_of(&doc, "clinic_lab_registrations", &paid_no);
    assert_eq!(last["payment"]["amount_idr"], 120_000);
    assert_eq!(last["payment"]["method_code"], method.as_str());
}
