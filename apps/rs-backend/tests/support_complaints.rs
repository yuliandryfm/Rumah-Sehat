//! Tiket keluhan (US-1103 backend, US-1104; CR-047) lewat HTTP sungguhan: router lengkap proses `api`
//! (`build_router`: penegak kebijakan, validator token realm `admin` dan `pasien` dengan kunci realm uji,
//! resolver akun dan penjaga sesi modul identity di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role
//! runtime `rs_api`). KEK uji di memori (bukan OpenBao), jam server tetap yang dapat digeser (`FixedClock`, jauh
//! di depan jam database supaya pemakaian `now()` database ketahuan). Tanpa variabel database, test GAGAL.
//!
//! Skenario: pasien membuat tiket (status Baru, nomor `TK-YYMMDD-XXXXXX`, teks terenkripsi di database) dan
//! hanya melihat tiketnya sendiri (tiket pasien lain = 404 identik dengan tiket tidak ada, juga untuk balasan
//! dan cursor); antrean terlama lebih dulu dengan filter dan halaman; tabel transisi status (tidak sah = 409);
//! pembukaan kembali tepat dalam 7 hari menurut Clock (lewat 1 detik = 4091101, tanpa efek); balasan pasien saat
//! "Menunggu pasien"; balasan staf, penerusan ke rekanan, dan catatan tanggapan rekanan; pesan pasien tidak
//! pernah terlihat rekanan (DB menolak, tampilan staf, pasien tidak melihat catatan rekanan); penolakan akses
//! (tanpa token, realm lain, sub-peran selain Layanan Pelanggan termasuk Super Admin, semua endpoint); validasi
//! masukan; endpoint 503 tanpa keyring terpasang.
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
use crypto::{Keyring, KeyringConfig, System};
use foundation::{Clock, FixedClock, SystemClock, Uuid, new_id};
use identity_support::{Patient, TestKek, new_admin, new_patient};
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::content_support::api::{ComplaintLimits, ComplaintServices};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;
use valkey::{Valkey, ValkeyConfig};
use valkey_support::ValkeyContainer;

const T0: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);
const STAFF: &str = "/backoffice/v1/complaints";
const OWN: &str = "/patient/v1/complaints";
const NOT_FOUND: &str = "4040001";
const CONFLICT: &str = "4090001";
const WINDOW_ELAPSED: &str = "4091101";
const INVALID: &str = "4220001";

struct Fixture {
    pool: PgPool,
    addr: SocketAddr,
    keys: TestKeys,
    clock: Arc<FixedClock>,
    /// Valkey efemeral penghitung batas (dibuang saat Fixture dibuang).
    _valkey: Option<ValkeyContainer>,
}

/// Batas longgar untuk test yang bukan tentang batas.
const ROOMY: ComplaintLimits = ComplaintLimits {
    tickets_per_day: 10_000,
    replies_per_day: 10_000,
    open_tickets: 10_000,
    messages_per_ticket: 200,
};

/// Pilihan perakitan Fixture.
struct Options {
    keyring: bool,
    limits: ComplaintLimits,
    forwarding: bool,
    /// `false` = Valkey tidak terjangkau (uji gagal-tertutup).
    valkey: bool,
}

impl Options {
    fn standard() -> Self {
        Self {
            keyring: true,
            limits: ROOMY,
            forwarding: true,
            valkey: true,
        }
    }
}

impl Fixture {
    async fn new() -> Self {
        Self::with(Options::standard()).await
    }

    async fn with_keyring(with_complaints: bool) -> Self {
        Self::with(Options {
            keyring: with_complaints,
            ..Options::standard()
        })
        .await
    }

    async fn with(o: Options) -> Self {
        let with_complaints = o.keyring;
        let pool = files::app_pool().await;
        let keys = TestKeys::generate();
        let clock = Arc::new(FixedClock::new(T0));
        let storage = Arc::new(common::unused_file_storage());
        let container = o.valkey.then(ValkeyContainer::start);
        let valkey_client = match &container {
            Some(c) => c.client(std::time::Duration::from_millis(500)),
            None => Valkey::connect_lazy(&ValkeyConfig {
                url: foundation::Sensitive::new("redis://127.0.0.1:9".to_string()),
                op_timeout: std::time::Duration::from_millis(50),
            })
            .unwrap(),
        };
        let mut state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: clock.clone(),
                files: Arc::clone(&storage),
                identity: common::unused_identity_services(pool.clone(), storage),
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        if with_complaints {
            let keyring = Keyring::new(
                TestKek,
                KeyringConfig {
                    system: System::RuangSehat,
                    cache_ttl: time::Duration::minutes(5),
                    cache_capacity: 64,
                },
                Arc::new(SystemClock) as Arc<dyn Clock>,
            )
            .unwrap();
            state = state.with_complaints(ComplaintServices::new(
                Arc::new(keyring),
                valkey_client.clone(),
                o.limits,
                o.forwarding,
            ));
        }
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
            addr,
            keys,
            clock,
            _valkey: container,
        }
    }

    fn patient_token(&self, p: &Patient) -> String {
        common::token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.subject)
    }

    fn admin_token(&self, subject: &str) -> String {
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, subject)
    }

    /// Akun staf dengan sub-peran `roles` dan tokennya.
    async fn staff_with(&self, roles: &[AdminSubRole]) -> String {
        let (_, sub) = new_admin(&self.pool, roles).await;
        self.admin_token(&sub)
    }

    async fn staff(&self) -> String {
        self.staff_with(&[AdminSubRole::CustomerService]).await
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

    /// Pasien membuat tiket; mengembalikan (ID, nomor).
    async fn create(&self, p: &Patient, body: &str) -> (Uuid, String) {
        let r = self
            .post(
                OWN,
                &self.patient_token(p),
                &json!({ "category": "service", "body": body }),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = r.json()["data"].clone();
        (
            d["ticket_id"].as_str().unwrap().parse().unwrap(),
            d["ticket_number"].as_str().unwrap().to_string(),
        )
    }

    async fn set_status(&self, staff: &str, id: Uuid, to: &str) -> Resp {
        self.post(
            &format!("{STAFF}/{id}/status"),
            staff,
            &json!({ "to_status": to }),
        )
        .await
    }

    async fn patient_reply(&self, p: &Patient, id: Uuid, body: &str) -> Resp {
        self.post(
            &format!("{OWN}/{id}/replies"),
            &self.patient_token(p),
            &json!({ "body": body }),
        )
        .await
    }

    async fn db_status(&self, id: Uuid) -> String {
        sqlx::query_scalar::<_, String>(
            "SELECT status FROM app.complaint_ticket_state WHERE complaint_ticket_id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }

    async fn message_count(&self, id: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.complaint_ticket_message WHERE complaint_ticket_id = $1",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await
        .unwrap()
    }
}

fn code(r: &Resp) -> String {
    r.json()["response_code"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids(r: &Resp) -> Vec<String> {
    r.json()["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["ticket_id"].as_str().unwrap().to_string())
        .collect()
}

/// Seluruh antrean (semua halaman) sebagai daftar ID berurutan dan waktu masuk status.
async fn whole_queue(f: &Fixture, token: &str, query: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            Some(c) => format!("{STAFF}?limit=100&cursor={c}{query}"),
            None => format!("{STAFF}?limit=100{query}"),
        };
        let r = f.get(&path, token).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let j = r.json();
        for t in j["data"].as_array().unwrap() {
            out.push((
                t["ticket_id"].as_str().unwrap().to_string(),
                t["status_changed_at"].as_str().unwrap().to_string(),
            ));
        }
        if !j["meta"]["has_more"].as_bool().unwrap() {
            return out;
        }
        cursor = Some(j["meta"]["next_cursor"].as_str().unwrap().to_string());
    }
}

// trace: US-1103 AC1 (kategori, deskripsi, tiket "Baru", nomor tiket), KEPUTUSAN-107 (format nomor), ADR-013
// (teks terenkripsi), KEPUTUSAN-562 (waktu dari Clock)
#[tokio::test]
async fn patient_creates_ticket_with_number_status_new_and_encrypted_text() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let text = "Pembayaran terpotong dua kali, mohon dicek (data sintetis).";
    let r = f
        .post(
            OWN,
            &f.patient_token(&p),
            &json!({ "category": "payment", "body": text }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("Cache-Control"), Some("no-store"));
    let d = r.json()["data"].clone();
    let number = d["ticket_number"].as_str().unwrap();
    assert!(
        number.len() == 16
            && number.starts_with("TK-270110-")
            && number[10..]
                .bytes()
                .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ".contains(&b)),
        "{number}"
    );
    assert_eq!(d["status"], "new");
    assert_eq!(d["created_at"], "2027-01-10T03:00:00Z");
    let id: Uuid = d["ticket_id"].as_str().unwrap().parse().unwrap();

    // Teks hanya terenkripsi di database; tidak ada kolom teks polos.
    let enc: Vec<u8> = sqlx::query_scalar(
        "SELECT body_enc FROM app.complaint_ticket_message WHERE complaint_ticket_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(enc[0], 1);
    assert!(
        !enc.windows(text.len()).any(|w| w == text.as_bytes()),
        "teks tersimpan sebagai plaintext"
    );
    // DEK satu per tiket di wadah complaint_ticket dengan container_id = ID tiket.
    let (ctype, cid): (String, Uuid) = sqlx::query_as(
        "SELECT k.container_type, k.container_id FROM app.complaint_ticket t \
         JOIN app.data_key k ON k.id = t.data_key_id WHERE t.id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!((ctype.as_str(), cid), ("complaint_ticket", id));
    // Tabel tiket tidak memuat data pribadi selain FK pasien.
    let cols: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = 'app' AND table_name = 'complaint_ticket' ORDER BY ordinal_position",
    )
    .fetch_all(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        cols,
        [
            "id",
            "created_at",
            "created_by",
            "ticket_number",
            "patient_id",
            "category",
            "data_key_id"
        ]
    );

    // Detail pasien: teks kembali utuh, bisa membalas.
    let r = f.get(&format!("{OWN}/{id}"), &f.patient_token(&p)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("Cache-Control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "new");
    assert_eq!(d["category"], "payment");
    assert_eq!(d["can_reply"], true);
    assert_eq!(d["messages"][0]["author"], "patient");
    assert_eq!(d["messages"][0]["body"], text);
    // Daftar milik pasien memuat tiket tanpa teks.
    let r = f.get(OWN, &f.patient_token(&p)).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(ids(&r), [id.hyphenated().to_string()]);
    assert!(!r.body.contains("terpotong"));
}

// trace: US-1103 AC1 (validasi), coding-standards §5.1
#[tokio::test]
async fn create_validates_input_and_rejects_unknown_fields() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let tok = f.patient_token(&p);
    let cases = [
        json!({ "category": "service", "body": "" }),
        json!({ "category": "service", "body": "   " }),
        json!({ "category": "service", "body": "a".repeat(2001) }),
        json!({ "category": "refund", "body": "x" }),
        json!({ "category": "service" }),
        json!({ "category": "service", "body": "x", "patient_id": Uuid::nil().to_string() }),
        json!({ "category": "service", "body": "x", "patient_order_id": Uuid::nil().to_string() }),
        json!({ "category": "service", "body": "a\u{0}b" }),
    ];
    for body in cases {
        let r = f.post(OWN, &tok, &body).await;
        assert_eq!(r.status, 422, "{body}: {}", r.body);
        assert_eq!(code(&r), INVALID);
        assert!(!r.body.contains("aaaa"), "galat tidak menyalin isi teks");
    }
    let r = f
        .post(OWN, &tok, &json!({ "category": "other", "body": "x" }))
        .await;
    assert_eq!(r.status, 201);
    let r = request(
        f.addr,
        "POST",
        OWN,
        &[
            &format!("Authorization: Bearer {tok}"),
            "Content-Type: text/plain",
        ],
    )
    .await;
    assert_eq!(r.status, 415);
    let r = request_json(
        f.addr,
        "POST",
        OWN,
        &[&format!("Authorization: Bearer {tok}")],
        &json!("bukan objek"),
    )
    .await;
    assert!(r.status == 400 || r.status == 422, "{}", r.status);
    // Hanya satu tiket tersimpan (kasus lain tanpa efek).
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket t JOIN app.patient p ON p.id = t.patient_id \
         WHERE p.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
}

// trace: ADR-012 butir 1, KU-03 (milik pasien lain = 404 identik dengan tidak ada), US-1103
#[tokio::test]
async fn patient_cannot_see_or_reply_to_another_patients_ticket() {
    let f = Fixture::new().await;
    let a = new_patient(&f.pool).await;
    let b = new_patient(&f.pool).await;
    let (ticket, _) = f.create(&a, "Keluhan pasien A (sintetis)").await;
    let missing = new_id();

    let foreign = f
        .get(&format!("{OWN}/{ticket}"), &f.patient_token(&b))
        .await;
    let unknown = f
        .get(&format!("{OWN}/{missing}"), &f.patient_token(&b))
        .await;
    assert_eq!(foreign.status, 404);
    assert_eq!(code(&foreign), NOT_FOUND);
    let strip = |r: &Resp| {
        let mut j = r.json();
        for k in ["correlation_id", "instance"] {
            j.as_object_mut().unwrap().remove(k);
        }
        j
    };
    assert_eq!(strip(&foreign), strip(&unknown), "tidak dapat dibedakan");
    assert!(!foreign.body.contains("pasien A"));

    // Balasan ke tiket orang lain: 404 dan tanpa efek.
    let before = f.message_count(ticket).await;
    let r = f.patient_reply(&b, ticket, "Saya bukan pemilik").await;
    assert_eq!(r.status, 404);
    assert_eq!(code(&r), NOT_FOUND);
    assert_eq!(f.message_count(ticket).await, before);
    assert_eq!(f.db_status(ticket).await, "new");

    // Daftar B kosong. Setelah B punya tiket sendiri, cursor berisi ID tiket A tetap menghasilkan halaman kosong
    // (tidak membocorkan urutan tiket A), sedangkan tanpa cursor tiket B tampil.
    let r = f.get(OWN, &f.patient_token(&b)).await;
    assert_eq!(r.json()["data"].as_array().unwrap().len(), 0);
    let (own_b, _) = f.create(&b, "Keluhan pasien B (sintetis)").await;
    f.clock.advance(Duration::minutes(1));
    let (own_b2, _) = f.create(&b, "Keluhan kedua pasien B (sintetis)").await;
    let r = f.get(OWN, &f.patient_token(&b)).await;
    assert_eq!(
        ids(&r),
        [
            own_b2.hyphenated().to_string(),
            own_b.hyphenated().to_string()
        ]
    );
    let r = f
        .get(&format!("{OWN}?cursor={ticket}"), &f.patient_token(&b))
        .await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"].as_array().unwrap().len(), 0);
    assert_eq!(r.json()["meta"]["has_more"], false);
    // Cursor milik B sendiri bekerja (kontrol positif).
    let r = f
        .get(&format!("{OWN}?cursor={own_b2}"), &f.patient_token(&b))
        .await;
    assert_eq!(ids(&r), [own_b.hyphenated().to_string()]);
    // ID bukan UUID = 404 yang sama.
    let r = f
        .get(&format!("{OWN}/bukan-uuid"), &f.patient_token(&a))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (404, NOT_FOUND));
    // Pemilik tetap bisa.
    let r = f
        .get(&format!("{OWN}/{ticket}"), &f.patient_token(&a))
        .await;
    assert_eq!(r.status, 200);
}

// trace: US-1104 AC1 (antrean urut terlama, status Baru/Diproses/Menunggu pasien/Selesai), KEPUTUSAN-562
#[tokio::test]
async fn queue_lists_oldest_first_with_status_filter_and_pages() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let mut mine = Vec::new();
    for i in 0..3 {
        f.clock.set(T0 + Duration::minutes(i));
        mine.push(
            f.create(&p, &format!("keluhan {i}"))
                .await
                .0
                .hyphenated()
                .to_string(),
        );
    }
    // Tiket kedua diproses pada menit ke-10: pindah ke belakang dalam urutan "waktu masuk status".
    f.clock.set(T0 + Duration::minutes(10));
    let r = f
        .set_status(&staff, mine[1].parse().unwrap(), "in_progress")
        .await;
    assert_eq!(r.status, 200, "{}", r.body);

    let queue = whole_queue(&f, &staff, "").await;
    let order: Vec<&String> = queue
        .iter()
        .map(|(id, _)| id)
        .filter(|id| mine.contains(id))
        .collect();
    assert_eq!(order, [&mine[0], &mine[2], &mine[1]]);
    let times: Vec<&String> = queue.iter().map(|(_, t)| t).collect();
    assert!(times.windows(2).all(|w| w[0] <= w[1]), "terlama lebih dulu");

    let only_new = whole_queue(&f, &staff, "&status=new").await;
    assert!(only_new.iter().any(|(id, _)| id == &mine[0]));
    assert!(!only_new.iter().any(|(id, _)| id == &mine[1]));
    let in_progress = whole_queue(&f, &staff, "&status=in_progress").await;
    assert!(in_progress.iter().any(|(id, _)| id == &mine[1]));

    // Selesai keluar dari antrean bawaan tetapi dapat difilter.
    f.set_status(&staff, mine[0].parse().unwrap(), "closed")
        .await;
    assert!(
        !whole_queue(&f, &staff, "")
            .await
            .iter()
            .any(|(id, _)| id == &mine[0])
    );
    assert!(
        whole_queue(&f, &staff, "&status=closed")
            .await
            .iter()
            .any(|(id, _)| id == &mine[0])
    );

    // Halaman: limit=1 menghasilkan cursor yang bekerja.
    let r = f.get(&format!("{STAFF}?limit=1"), &staff).await;
    assert_eq!(r.status, 200);
    assert_eq!(r.json()["data"].as_array().unwrap().len(), 1);
    assert_eq!(r.json()["meta"]["has_more"], true);
    // Antrean tanpa nama atau kontak pasien.
    for t in r.json()["data"].as_array().unwrap() {
        let keys: Vec<&str> = t.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "category",
                "created_at",
                "status",
                "status_changed_at",
                "ticket_id",
                "ticket_number"
            ]
        );
    }
    // Parameter tidak valid.
    for q in [
        "limit=0",
        "limit=101",
        "cursor=bukan-uuid",
        "status=reopened",
        "x=1",
    ] {
        let r = f.get(&format!("{STAFF}?{q}"), &staff).await;
        assert_eq!((r.status, code(&r).as_str()), (422, INVALID), "{q}");
    }
}

// trace: US-1104 AC1 (ubah status), KEPUTUSAN-54, KEPUTUSAN-561 (tabel transisi)
#[tokio::test]
async fn staff_status_transitions_follow_the_table_and_record_history() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    let path = |id: Uuid| format!("{STAFF}/{id}/status");

    // Tidak sah dari Baru: ke Baru atau status yang tidak dikenal.
    let r = f.set_status(&staff, id, "new").await;
    assert_eq!((r.status, code(&r).as_str()), (409, CONFLICT));
    let r = f
        .post(&path(id), &staff, &json!({ "to_status": "reopened" }))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID));
    let r = f.post(&path(id), &staff, &json!({})).await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID));
    assert_eq!(f.db_status(id).await, "new");

    for (to, expected) in [
        ("in_progress", 200),
        ("in_progress", 409),
        ("awaiting_patient", 200),
        ("awaiting_patient", 409),
        ("in_progress", 200),
        ("closed", 200),
        // Tiket Selesai tidak dibuka staf, dan tidak ada transisi lain.
        ("in_progress", 409),
        ("awaiting_patient", 409),
        ("closed", 409),
        ("new", 409),
    ] {
        f.clock.advance(Duration::minutes(1));
        let r = f.set_status(&staff, id, to).await;
        assert_eq!(r.status, expected, "-> {to}: {}", r.body);
        if expected == 409 {
            assert_eq!(code(&r), CONFLICT);
        } else {
            assert_eq!(r.json()["data"]["status"], to);
            assert_eq!(f.db_status(id).await, to);
        }
    }

    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let hist = r.json()["data"]["status_history"].clone();
    let steps: Vec<(i64, Option<&str>, &str, &str)> = hist
        .as_array()
        .unwrap()
        .iter()
        .map(|h| {
            (
                h["version"].as_i64().unwrap(),
                h["from_status"].as_str(),
                h["to_status"].as_str().unwrap(),
                h["actor_type"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            (1, None, "new", "patient"),
            (2, Some("new"), "in_progress", "rs_admin"),
            (3, Some("in_progress"), "awaiting_patient", "rs_admin"),
            (4, Some("awaiting_patient"), "in_progress", "rs_admin"),
            (5, Some("in_progress"), "closed", "rs_admin"),
        ]
    );
    // Tiket yang tidak ada.
    let r = f.set_status(&staff, new_id(), "closed").await;
    assert_eq!((r.status, code(&r).as_str()), (404, NOT_FOUND));
}

// trace: US-1104 AC3 (balasan dalam 7 hari membuka kembali), KEPUTUSAN-54, KEPUTUSAN-562 (Clock, bukan now_utc)
#[tokio::test]
async fn reply_reopens_a_closed_ticket_only_within_seven_days_by_the_clock() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;

    // Hari ke-7 kurang 1 detik: dibuka kembali.
    let (a, _) = f.create(&p, "keluhan a").await;
    f.clock.set(T0 + Duration::hours(1));
    assert_eq!(f.set_status(&staff, a, "closed").await.status, 200);
    f.clock
        .set(T0 + Duration::hours(1) + Duration::days(7) - Duration::seconds(1));
    let r = f.patient_reply(&p, a, "masih bermasalah").await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["reopened"], true);
    assert_eq!(r.json()["data"]["ticket_status"], "in_progress");
    assert_eq!(f.db_status(a).await, "in_progress");
    assert_eq!(f.message_count(a).await, 2);
    let hist =
        f.get(&format!("{STAFF}/{a}"), &staff).await.json()["data"]["status_history"].clone();
    assert_eq!(hist[2]["from_status"], "closed");
    assert_eq!(hist[2]["to_status"], "in_progress");
    assert_eq!(hist[2]["actor_type"], "patient");

    // Tepat 7 hari: masih dalam batas.
    f.clock.set(T0 + Duration::days(1));
    let (b, _) = f.create(&p, "keluhan b").await;
    assert_eq!(f.set_status(&staff, b, "closed").await.status, 200);
    f.clock.set(T0 + Duration::days(8));
    let r = f.patient_reply(&p, b, "tepat tujuh hari").await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(f.db_status(b).await, "in_progress");

    // 7 hari lewat 1 detik: ditolak, tanpa efek, dan tampilan pasien menandai tidak bisa membalas.
    f.clock.set(T0 + Duration::days(2));
    let (c, _) = f.create(&p, "keluhan c").await;
    assert_eq!(f.set_status(&staff, c, "closed").await.status, 200);
    f.clock.set(T0 + Duration::days(9) + Duration::seconds(1));
    let detail = f.get(&format!("{OWN}/{c}"), &f.patient_token(&p)).await;
    assert_eq!(detail.json()["data"]["can_reply"], false);
    let before = f.message_count(c).await;
    let r = f.patient_reply(&p, c, "terlambat").await;
    assert_eq!((r.status, code(&r).as_str()), (409, WINDOW_ELAPSED));
    assert_eq!(f.message_count(c).await, before);
    assert_eq!(f.db_status(c).await, "closed");
    // Dalam jendela can_reply benar.
    f.clock.set(T0 + Duration::days(3));
    let (d, _) = f.create(&p, "keluhan d").await;
    assert_eq!(f.set_status(&staff, d, "closed").await.status, 200);
    let detail = f.get(&format!("{OWN}/{d}"), &f.patient_token(&p)).await;
    assert_eq!(detail.json()["data"]["can_reply"], true);
}

// trace: US-1103 AC2 (pasien dapat membalas di tiket yang sama), KEPUTUSAN-561
#[tokio::test]
async fn patient_reply_while_awaiting_patient_returns_the_ticket_to_the_queue() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    // Balasan pada tiket Baru tidak mengubah status.
    let r = f.patient_reply(&p, id, "tambahan").await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["reopened"], false);
    assert_eq!(r.json()["data"]["ticket_status"], "new");
    assert_eq!(
        f.set_status(&staff, id, "awaiting_patient").await.status,
        200
    );
    let r = f.patient_reply(&p, id, "jawaban saya").await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["ticket_status"], "in_progress");
    assert_eq!(r.json()["data"]["reopened"], false);
    assert_eq!(f.db_status(id).await, "in_progress");
    // Teks kosong, terlalu panjang, dan kolom asing ditolak tanpa efek.
    let before = f.message_count(id).await;
    for body in [
        json!({ "body": "" }),
        json!({ "body": "x".repeat(2001) }),
        json!({ "body": "x", "extra": 1 }),
    ] {
        let r = f
            .post(&format!("{OWN}/{id}/replies"), &f.patient_token(&p), &body)
            .await;
        assert_eq!((r.status, code(&r).as_str()), (422, INVALID));
    }
    assert_eq!(f.message_count(id).await, before);
}

// trace: US-1104 AC2 (teruskan ke rekanan tanpa data klinis; tanggapan rekanan dicatat Layanan Pelanggan),
// KEPUTUSAN-53, US-1103 AC2 (balasan admin terlihat pasien)
#[tokio::test]
async fn forwarding_carries_only_staff_written_notes_and_never_patient_text() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let clinical = "Saya diabetes dan alergi penisilin (data sintetis)";
    let (id, _) = f.create(&p, clinical).await;
    let partner = new_id().to_string();
    let forward = |note: &str| json!({ "partner_id": partner, "partner_note": note });

    // Catatan tanggapan sebelum penerusan ditolak.
    let r = f
        .post(
            &format!("{STAFF}/{id}/partner-responses"),
            &staff,
            &json!({ "body": "x" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID));
    assert_eq!(r.json()["errors"][0]["field"], "ticket");

    // Balasan staf biasa: terlihat pasien, tidak terlihat rekanan.
    let r = f
        .post(
            &format!("{STAFF}/{id}/replies"),
            &staff,
            &json!({ "body": "Kami cek dulu ya." }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Penerusan: catatan staf saja.
    let r = f
        .post(
            &format!("{STAFF}/{id}/forwards"),
            &staff,
            &forward("Mohon konfirmasi transaksi pasien pada outlet Anda."),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // Dua kali ke rekanan yang sama = 409; ID rekanan bukan UUID = 422; catatan kosong = 422.
    let r = f
        .post(&format!("{STAFF}/{id}/forwards"), &staff, &forward("lagi"))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (409, CONFLICT));
    let r = f
        .post(
            &format!("{STAFF}/{id}/forwards"),
            &staff,
            &json!({ "partner_id": "x", "partner_note": "y" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID));
    let r = f
        .post(
            &format!("{STAFF}/{id}/forwards"),
            &staff,
            &json!({ "partner_id": new_id().to_string(), "partner_note": " " }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID));

    // Tanggapan rekanan diterima di luar portal dan dicatat.
    let r = f
        .post(
            &format!("{STAFF}/{id}/partner-responses"),
            &staff,
            &json!({ "body": "Rekanan: transaksi sudah dikoreksi." }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Tampilan staf: bendera visible_to_partner per pesan; pesan pasien tidak pernah true.
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["forwards"].as_array().unwrap().len(), 1);
    assert_eq!(d["forwards"][0]["partner_id"], partner);
    let visible: Vec<&Value> = d["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["visible_to_partner"] == true)
        .collect();
    assert_eq!(visible.len(), 2, "catatan penerusan dan tanggapan rekanan");
    for m in &visible {
        assert_ne!(m["author_type"], "patient");
        assert!(!m["body"].as_str().unwrap().contains("diabetes"));
    }
    let patient_msg = d["messages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["author_type"] == "patient")
        .unwrap();
    assert_eq!(patient_msg["visible_to_partner"], false);
    assert_eq!(patient_msg["body"], clinical);

    // Pasien hanya melihat pesannya dan balasan staf, bukan catatan rekanan.
    let r = f.get(&format!("{OWN}/{id}"), &f.patient_token(&p)).await;
    let msgs = r.json()["data"]["messages"].clone();
    let shown: Vec<(&str, &str)> = msgs
        .as_array()
        .unwrap()
        .iter()
        .map(|m| (m["author"].as_str().unwrap(), m["body"].as_str().unwrap()))
        .collect();
    assert_eq!(
        shown,
        [("patient", clinical), ("support", "Kami cek dulu ya.")]
    );
    assert!(!r.body.contains("outlet Anda") && !r.body.contains("dikoreksi"));

    // Tiket Selesai tidak menerima balasan staf, penerusan, atau catatan tanggapan.
    assert_eq!(f.set_status(&staff, id, "closed").await.status, 200);
    for (suffix, body) in [
        ("replies", json!({ "body": "x" })),
        ("partner-responses", json!({ "body": "x" })),
        (
            "forwards",
            json!({ "partner_id": new_id().to_string(), "partner_note": "x" }),
        ),
    ] {
        let r = f
            .post(&format!("{STAFF}/{id}/{suffix}"), &staff, &body)
            .await;
        assert_eq!((r.status, code(&r).as_str()), (409, CONFLICT), "{suffix}");
    }
}

// trace: KEPUTUSAN-53, ADR-008 (pertahanan di database): pesan pasien tidak dapat ditandai untuk rekanan
#[tokio::test]
async fn database_refuses_partner_visible_patient_messages() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    let key: Uuid =
        sqlx::query_scalar("SELECT data_key_id FROM app.complaint_ticket WHERE id = $1")
            .bind(id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let account = p.account_id;
    let insert = |author: &str, visible: bool| {
        let pool = f.pool.clone();
        let author = author.to_string();
        async move {
            sqlx::query(
                "INSERT INTO app.complaint_ticket_message \
                 (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id) \
                 VALUES ($1, $2, $3, $4, decode(repeat('01', 30), 'hex'), $5, $6)",
            )
            .bind(new_id())
            .bind(id)
            .bind(author)
            .bind(account)
            .bind(visible)
            .bind(key)
            .execute(&pool)
            .await
        }
    };
    let err = insert("patient", true).await.unwrap_err();
    let db = err.as_database_error().unwrap();
    assert_eq!(db.code().as_deref(), Some("23514"));
    assert_eq!(
        db.constraint(),
        Some("ck_ct_message_patient_not_partner_visible")
    );
    assert!(insert("rs_admin", true).await.is_ok());
    // Pesan teks polos (bukan amplop) dan pesan dengan DEK tiket lain ditolak.
    let err = sqlx::query(
        "INSERT INTO app.complaint_ticket_message \
         (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id) \
         VALUES ($1, $2, 'patient', $3, 'teks polos tanpa amplop sama sekali'::bytea, false, $4)",
    )
    .bind(new_id())
    .bind(id)
    .bind(p.account_id)
    .bind(key)
    .execute(&f.pool)
    .await
    .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("23514")
    );
    let (other, _) = f.create(&p, "tiket lain").await;
    let other_key: Uuid =
        sqlx::query_scalar("SELECT data_key_id FROM app.complaint_ticket WHERE id = $1")
            .bind(other)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    let err = sqlx::query(
        "INSERT INTO app.complaint_ticket_message \
         (id, complaint_ticket_id, author_type, author_account_id, body_enc, visible_to_partner, data_key_id) \
         VALUES ($1, $2, 'patient', $3, decode(repeat('01', 30), 'hex'), false, $4)",
    )
    .bind(new_id())
    .bind(id)
    .bind(p.account_id)
    .bind(other_key)
    .execute(&f.pool)
    .await
    .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("23503")
    );
    // Tabel transaksi tidak dapat diubah (ADR-004).
    let err = sqlx::query("UPDATE app.complaint_ticket_message SET visible_to_partner = false")
        .execute(&f.pool)
        .await
        .unwrap_err();
    assert_eq!(
        err.as_database_error().unwrap().code().as_deref(),
        Some("42501")
    );
}

// trace: ADR-012 butir 1 (default deny), UP-18 (sub-peran Layanan Pelanggan), ADR-011 butir 8 (realm lain 401)
#[tokio::test]
async fn staff_endpoints_reject_everyone_but_customer_service_and_realms_are_separate() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    let partner = new_id().to_string();
    let endpoints: Vec<(&str, String, Value)> = vec![
        ("GET", STAFF.to_string(), Value::Null),
        ("GET", format!("{STAFF}/{id}"), Value::Null),
        (
            "POST",
            format!("{STAFF}/{id}/status"),
            json!({ "to_status": "in_progress" }),
        ),
        (
            "POST",
            format!("{STAFF}/{id}/replies"),
            json!({ "body": "x" }),
        ),
        (
            "POST",
            format!("{STAFF}/{id}/forwards"),
            json!({ "partner_id": partner, "partner_note": "x" }),
        ),
        (
            "POST",
            format!("{STAFF}/{id}/partner-responses"),
            json!({ "body": "x" }),
        ),
    ];
    let call = |method: &'static str, path: String, body: Value, token: Option<String>| {
        let addr = f.addr;
        async move {
            let auth = token.map(|t| format!("Authorization: Bearer {t}"));
            let extra: Vec<&str> = auth.iter().map(String::as_str).collect();
            if body.is_null() {
                request(addr, method, &path, &extra).await
            } else {
                request_json(addr, method, &path, &extra, &body).await
            }
        }
    };

    for (method, path, body) in &endpoints {
        // Tanpa token dan token realm pasien: 401.
        let r = call(method, path.clone(), body.clone(), None).await;
        assert_eq!(r.status, 401, "{method} {path} tanpa token");
        let r = call(
            method,
            path.clone(),
            body.clone(),
            Some(f.patient_token(&p)),
        )
        .await;
        assert_eq!(r.status, 401, "{method} {path} token pasien");
        // Sub-peran lain termasuk Super Admin, dan admin tanpa sub-peran: 403.
        for roles in [
            &[AdminSubRole::SuperAdmin][..],
            &[AdminSubRole::Verifier],
            &[AdminSubRole::Content],
            &[AdminSubRole::Finance],
            &[AdminSubRole::Auditor],
            &[AdminSubRole::PrivacyOfficer],
            &[],
        ] {
            let token = f.staff_with(roles).await;
            let r = call(method, path.clone(), body.clone(), Some(token)).await;
            assert_eq!(r.status, 403, "{method} {path} {roles:?}: {}", r.body);
        }
    }
    // Tidak satu pun efek dari penolakan.
    assert_eq!(f.db_status(id).await, "new");
    assert_eq!(f.message_count(id).await, 1);
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket_forward WHERE complaint_ticket_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 0);

    // Layanan Pelanggan (juga bersama sub-peran lain) berhasil.
    let staff = f
        .staff_with(&[AdminSubRole::CustomerService, AdminSubRole::Auditor])
        .await;
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(r.json()["data"]["patient_id"].is_string());
    assert!(r.json()["data"].get("full_name").is_none());

    // Endpoint pasien: tanpa token dan token admin = 401; token pasien lain = 404 (bukan 403).
    let admin = f.staff().await;
    let patient_endpoints = [
        ("GET", OWN.to_string(), Value::Null),
        (
            "POST",
            OWN.to_string(),
            json!({ "category": "service", "body": "x" }),
        ),
        ("GET", format!("{OWN}/{id}"), Value::Null),
        (
            "POST",
            format!("{OWN}/{id}/replies"),
            json!({ "body": "x" }),
        ),
    ];
    for (method, path, body) in &patient_endpoints {
        let r = call(method, path.clone(), body.clone(), None).await;
        assert_eq!(r.status, 401, "{method} {path} tanpa token");
        let r = call(method, path.clone(), body.clone(), Some(admin.clone())).await;
        assert_eq!(r.status, 401, "{method} {path} token admin");
    }
}

// trace: ADR-005 (endpoint tidak berjalan tanpa enkripsi)
#[tokio::test]
async fn endpoints_answer_503_when_the_keyring_is_not_installed() {
    let f = Fixture::with_keyring(false).await;
    let p = new_patient(&f.pool).await;
    let staff = f.staff().await;
    let r = f
        .post(
            OWN,
            &f.patient_token(&p),
            &json!({ "category": "service", "body": "x" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (503, "5030001"));
    let r = f.get(STAFF, &staff).await;
    assert_eq!((r.status, code(&r).as_str()), (503, "5030001"));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket t JOIN app.patient p ON p.id = t.patient_id \
         WHERE p.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
}

// trace: security M-1, KEPUTUSAN-568 (batas tiket per hari dan tiket terbuka; Valkey, nilai sementara)
#[tokio::test]
async fn ticket_limits_are_enforced_per_patient_and_per_day() {
    let f = Fixture::with(Options {
        limits: ComplaintLimits {
            tickets_per_day: 3,
            open_tickets: 2,
            ..ROOMY
        },
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let other = new_patient(&f.pool).await;
    let body = json!({ "category": "service", "body": "x" });
    let (a, _) = f.create(&p, "satu").await;
    let (b, _) = f.create(&p, "dua").await;
    // Tiket terbuka sudah 2: ditolak tanpa efek dan tanpa menaikkan penghitung harian.
    let r = f.post(OWN, &f.patient_token(&p), &body).await;
    assert_eq!((r.status, code(&r).as_str()), (429, "4290001"));
    // Pasien lain tidak terpengaruh.
    f.create(&other, "lain").await;
    // Menutup satu tiket membuka ruang; penghitung harian (3) kini habis sesudah tiket ketiga.
    assert_eq!(f.set_status(&staff, a, "closed").await.status, 200);
    f.create(&p, "tiga").await;
    assert_eq!(f.set_status(&staff, b, "closed").await.status, 200);
    let r = f.post(OWN, &f.patient_token(&p), &body).await;
    assert_eq!((r.status, code(&r).as_str()), (429, "4290001"));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket WHERE patient_id = \
         (SELECT id FROM app.patient WHERE account_id = $1)",
    )
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 3);
}

// trace: security M-1 (balasan per hari dan pesan per tiket)
#[tokio::test]
async fn reply_limits_and_message_cap_are_enforced() {
    let f = Fixture::with(Options {
        limits: ComplaintLimits {
            replies_per_day: 2,
            messages_per_ticket: 4,
            ..ROOMY
        },
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    assert_eq!(f.patient_reply(&p, id, "satu").await.status, 201);
    assert_eq!(f.patient_reply(&p, id, "dua").await.status, 201);
    // Balasan harian ketiga ditolak tanpa efek.
    let r = f.patient_reply(&p, id, "tiga").await;
    assert_eq!((r.status, code(&r).as_str()), (429, "4290001"));
    assert_eq!(f.message_count(id).await, 3);
    // Batas pesan per tiket (4) berlaku juga untuk staf: pesan keempat boleh, kelima tidak.
    let reply = |body: &str| json!({ "body": body });
    let r = f
        .post(&format!("{STAFF}/{id}/replies"), &staff, &reply("ok"))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = f
        .post(&format!("{STAFF}/{id}/replies"), &staff, &reply("penuh"))
        .await;
    assert_eq!((r.status, code(&r).as_str()), (429, "4290001"));
    assert_eq!(f.message_count(id).await, 4);
    // Detail tetap terbatas dan utuh.
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.json()["data"]["messages"].as_array().unwrap().len(), 4);
}

// trace: security M-1 (gagal-tertutup seperti batas NIK): Valkey mati = 503, tanpa efek
#[tokio::test]
async fn limits_fail_closed_when_valkey_is_unavailable() {
    let f = Fixture::with(Options {
        valkey: false,
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let r = f
        .post(
            OWN,
            &f.patient_token(&p),
            &json!({ "category": "service", "body": "x" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (503, "5030001"));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket t JOIN app.patient p ON p.id = t.patient_id \
         WHERE p.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
    // Balasan pasien juga gagal-tertutup; jalur staf tanpa penghitung tetap berjalan.
    let ok = Fixture::new().await;
    let q = new_patient(&ok.pool).await;
    let (id, _) = ok.create(&q, "keluhan").await;
    let r = f.patient_reply(&q, id, "x").await;
    assert_eq!((r.status, code(&r).as_str()), (503, "5030001"));
    assert_eq!(ok.message_count(id).await, 1);
    let r = f.get(STAFF, &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
}

// trace: KEPUTUSAN-567 (penerusan rekanan mati bawaan; jawaban jelas, tanpa efek)
#[tokio::test]
async fn forwarding_is_refused_when_disabled_by_configuration() {
    let f = Fixture::with(Options {
        forwarding: false,
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    let r = f
        .post(
            &format!("{STAFF}/{id}/forwards"),
            &staff,
            &json!({ "partner_id": new_id().to_string(), "partner_note": "catatan" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (403, "4031101"));
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket_forward WHERE complaint_ticket_id = $1",
    )
    .bind(id)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(n, 0);
    assert_eq!(f.message_count(id).await, 1, "tidak ada catatan tertulis");
    // Peran lain tetap 403 dengan kode berbeda (tidak membocorkan konfigurasi).
    let other = f.staff_with(&[AdminSubRole::Content]).await;
    let r = f
        .post(
            &format!("{STAFF}/{id}/forwards"),
            &other,
            &json!({ "partner_id": new_id().to_string(), "partner_note": "x" }),
        )
        .await;
    assert_eq!(r.status, 403);
    assert_ne!(code(&r), "4031101");
}

// trace: DBA C-3, KEPUTUSAN-569 (cursor antrean = nilai baris terakhir; status baris terakhir berubah tidak melompati)
#[tokio::test]
async fn queue_cursor_survives_a_status_change_of_the_last_row_of_a_page() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    // Jam jauh di depan tiket test lain supaya tiket ini berada di ujung antrean.
    let base = T0 + Duration::days(365);
    let mut mine = Vec::new();
    for i in 0..3 {
        f.clock.set(base + Duration::minutes(i));
        mine.push(
            f.create(&p, &format!("keluhan {i}"))
                .await
                .0
                .hyphenated()
                .to_string(),
        );
    }
    // Telusuri halaman satu per satu sampai halaman yang memuat tiket pertama kita.
    let mut cursor: Option<String> = None;
    let next_cursor = loop {
        let path = match &cursor {
            Some(c) => format!("{STAFF}?limit=1&cursor={c}"),
            None => format!("{STAFF}?limit=1"),
        };
        let r = f.get(&path, &staff).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let j = r.json();
        let first = j["data"][0]["ticket_id"].as_str().unwrap().to_string();
        let next = j["meta"]["next_cursor"].as_str().map(str::to_string);
        if first == mine[0] {
            break next.expect("masih ada halaman berikutnya");
        }
        cursor = Some(next.expect("tiket kita ada di antrean"));
    };
    // Status baris terakhir halaman itu berubah (waktu masuk status bergeser ke belakang antrean).
    f.clock.set(base + Duration::hours(1));
    assert_eq!(
        f.set_status(&staff, mine[0].parse().unwrap(), "in_progress")
            .await
            .status,
        200
    );
    // Halaman berikutnya tetap dimulai dari tiket kedua; tidak ada yang terlompati.
    let r = f
        .get(&format!("{STAFF}?limit=1&cursor={next_cursor}"), &staff)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(ids(&r), [mine[1].clone()]);
}
