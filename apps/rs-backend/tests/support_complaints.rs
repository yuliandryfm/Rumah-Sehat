//! Tiket keluhan (US-1103 backend, US-1104; CR-047) lewat HTTP sungguhan: router lengkap proses `api`
//! (`build_router`: penegak kebijakan, validator token realm `admin` dan `pasien` dengan kunci realm uji,
//! resolver akun dan penjaga sesi modul identity di atas PostgreSQL efemeral `scripts/db-ephemeral.sh`, role
//! runtime `rs_api`). KEK uji di memori (bukan OpenBao), jam server tetap yang dapat digeser (`FixedClock`, jauh
//! di depan jam database supaya pemakaian `now()` database ketahuan). Tanpa variabel database, test GAGAL.
//!
//! Skenario: pasien membuat tiket (status Baru, nomor `TK-YYMMDD-XXXXXX`, teks terenkripsi di database) dan
//! hanya melihat tiketnya sendiri (tiket pasien lain = 404 identik dengan tiket tidak ada, juga untuk balasan
//! dan cursor); antrean terlama lebih dulu dengan filter dan halaman; tabel transisi status (tidak sah = 409);
//! pembukaan kembali tepat dalam 7 hari menurut Clock (lewat 1 detik = 3701, tanpa efek); balasan pasien saat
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

mod audit_support;
mod common;
mod files;
mod identity_support;
mod valkey_support;

use audit_support::assert_event_complete;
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
const NOT_FOUND: &str = "3001";
const CONFLICT: &str = "3005";
const WINDOW_ELAPSED: &str = "3701";
const INVALID: &str = "1001";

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
    /// `false` = server dilayani tanpa alamat peer TCP, sehingga `ClientIp` tidak ada (uji gagal-tertutup).
    peer: bool,
}

impl Options {
    fn standard() -> Self {
        Self {
            keyring: true,
            limits: ROOMY,
            forwarding: true,
            valkey: true,
            peer: true,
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
        let peer = o.peer;
        tokio::spawn(async move {
            if peer {
                app.serve_with_peer_addr(listener, std::future::pending())
                    .await
                    .unwrap();
            } else {
                app.serve(listener, std::future::pending()).await.unwrap();
            }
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

    /// Akun Layanan Pelanggan: (ID akun, token).
    async fn staff_with_id(&self) -> (Uuid, String) {
        let (id, sub) = new_admin(&self.pool, &[AdminSubRole::CustomerService]).await;
        (id, self.admin_token(&sub))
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

/// Payload E-05 di `audit_outbox` (dibaca role relay) atas tiket `ticket` dengan aksi `action`.
/// Notifikasi di dalam aplikasi milik pasien `p` yang menunjuk tiket `ticket` (US-1001 slice 3): kode kejadian dan
/// parameter.
async fn reply_notices(f: &Fixture, p: &Patient, ticket: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT event_type, params::text FROM app.in_app_notification \
         WHERE recipient_account_id = $1 AND target_type = 'complaint_ticket' AND target_id = $2 \
         ORDER BY created_at, id",
    )
    .bind(p.account_id)
    .bind(ticket)
    .fetch_all(&f.pool)
    .await
    .unwrap()
}

async fn e05_payloads(ticket: Uuid, action: &str) -> Vec<Value> {
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_RELAY_URL")
        .unwrap_or_else(|_| panic!("RS_TEST_DB_RELAY_URL tidak diset"));
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url.expose())
        .await
        .unwrap();
    sqlx::query_scalar::<_, Value>(
        "SELECT payload FROM app.audit_outbox WHERE payload ->> 'event_code' = 'e_05' \
         AND payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 ORDER BY occurred_at, id",
    )
    .bind(ticket.hyphenated().to_string())
    .bind(action)
    .fetch_all(&pool)
    .await
    .unwrap()
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn ids(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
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
        for t in j["data"]["items"].as_array().unwrap() {
            out.push((
                t["ticket_id"].as_str().unwrap().to_string(),
                t["status_changed_at"].as_str().unwrap().to_string(),
            ));
        }
        if !j["data"]["has_more"].as_bool().unwrap() {
            return out;
        }
        cursor = Some(j["data"]["next_cursor"].as_str().unwrap().to_string());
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
    // Tabel tiket tidak memuat data pribadi selain FK pasien (dan FK pesanan terkait opsional).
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
            "data_key_id",
            "patient_order_id"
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
    common::assert_sukses("GET", "/patient/v1/complaints");
    common::assert_sukses("POST", "/patient/v1/complaints");
    common::assert_sukses("GET", "/patient/v1/complaints/{ticket_id}");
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
        // Pesanan terkait harus UUID string (US-1103 AC1); pesanan yang tidak ada = 404 (test pesanan terkait).
        json!({ "category": "service", "body": "x", "patient_order_id": 123 }),
        json!({ "category": "service", "body": "x", "patient_order_id": "bukan-uuid" }),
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
    // Tiket pasien B dibuat LEBIH DULU, lalu tiket A (terbaru): cursor tiket A untuk B harus kosong, bukan
    // "tiket B yang lebih lama" (uji L-3: filter pasien pada subquery cursor).
    let (own_b, _) = f.create(&b, "Keluhan pasien B (sintetis)").await;
    f.clock.advance(Duration::minutes(1));
    let (own_b2, _) = f.create(&b, "Keluhan kedua pasien B (sintetis)").await;
    f.clock.advance(Duration::minutes(1));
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

    // KEPUTUSAN-580: percobaan membuka dan membalas tiket pasien lain tercatat E-05 hasil gagal atas subjek
    // pemilik tiket; tiket yang tidak ada tidak menghasilkan event. Jawaban tetap 404 yang sama (di atas).
    let denied = e05_payloads(ticket, "complaint_ticket_open_denied").await;
    assert_eq!(denied.len(), 2, "satu untuk detail, satu untuk balasan");
    for p in &denied {
        assert_event_complete(p, "e_05");
        assert_eq!(p["outcome_reason_code"], "access_denied");
        assert_eq!(
            p["subjects"][0]["subject_id"],
            a.owner_care_recipient_id.hyphenated().to_string()
        );
        let text = p.to_string();
        assert!(!text.contains("pasien A") && !text.contains("bukan pemilik"));
        assert!(
            text.contains(&b.account_id.hyphenated().to_string()),
            "pelaku = pasien B"
        );
    }
    assert!(
        e05_payloads(missing, "complaint_ticket_open_denied")
            .await
            .is_empty()
    );

    // Daftar B hanya tiket B. Cursor berisi ID tiket A (lebih baru dari semua tiket B) menghasilkan halaman kosong,
    // tidak membocorkan urutan tiket A.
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
    assert_eq!(r.json()["data"]["items"], json!([]));
    assert_eq!(r.json()["data"]["has_more"], false);
    // Bukti bahwa data uji membedakan: tanpa filter pasien pada subquery cursor (mutasi), query yang sama
    // mengembalikan tiket B. Jadi test di atas GAGAL bila filter itu dibuang.
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket t WHERE t.patient_id = \
             (SELECT id FROM app.patient WHERE account_id = $1) \
           AND (t.created_at, t.id) < (SELECT c.created_at, c.id FROM app.complaint_ticket c WHERE c.id = $2)",
    )
    .bind(b.account_id)
    .bind(ticket)
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(
        leaked, 2,
        "tanpa filter pasien cursor A akan membocorkan tiket B"
    );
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
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(r.json()["data"]["has_more"], true);
    // Antrean tanpa nama atau kontak pasien.
    for t in r.json()["data"]["items"].as_array().unwrap() {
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
    common::assert_sukses("GET", "/backoffice/v1/complaints");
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
    common::assert_sukses("GET", "/backoffice/v1/complaints/{ticket_id}");
    common::assert_sukses("POST", "/backoffice/v1/complaints/{ticket_id}/status");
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
    common::assert_sukses("POST", "/patient/v1/complaints/{ticket_id}/replies");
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
    assert_eq!(r.json()["metadata"]["errors"][0]["field"], "ticket");

    assert!(reply_notices(&f, &p, id).await.is_empty());
    // Balasan staf biasa: terlihat pasien, tidak terlihat rekanan.
    let r = f
        .post(
            &format!("{STAFF}/{id}/replies"),
            &staff,
            &json!({ "body": "Kami cek dulu ya." }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // trace: US-1103 AC2 "pasien diberi tahu" lewat US-1001 (di dalam aplikasi; tanpa teks balasan, AB-73; tanpa
    // email sampai kanal email diputuskan)
    assert_eq!(
        reply_notices(&f, &p, id).await,
        vec![("complaint_replied".to_string(), "{}".to_string())]
    );
    let jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.job WHERE job_type = 'notification_email' AND dedupe_key LIKE $1",
    )
    .bind(format!("%:complaint_replied:{}:%", id.hyphenated()))
    .fetch_one(&f.pool)
    .await
    .unwrap();
    assert_eq!(jobs, 0);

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
    common::assert_sukses("POST", "/backoffice/v1/complaints/{ticket_id}/forwards");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/complaints/{ticket_id}/partner-responses",
    );
    common::assert_sukses("POST", "/backoffice/v1/complaints/{ticket_id}/replies");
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
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
    let r = f.get(STAFF, &staff).await;
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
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
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
    // Pasien lain tidak terpengaruh.
    f.create(&other, "lain").await;
    // Menutup satu tiket membuka ruang; penghitung harian (3) kini habis sesudah tiket ketiga.
    assert_eq!(f.set_status(&staff, a, "closed").await.status, 200);
    f.create(&p, "tiga").await;
    assert_eq!(f.set_status(&staff, b, "closed").await.status, 200);
    let r = f.post(OWN, &f.patient_token(&p), &body).await;
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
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

// trace: security M-1 (kuota balasan per hari; batas pesan per sisi diuji di test berikutnya)
#[tokio::test]
async fn daily_reply_quota_is_enforced() {
    let f = Fixture::with(Options {
        limits: ComplaintLimits {
            replies_per_day: 2,
            messages_per_ticket: 200,
            ..ROOMY
        },
        ..Options::standard()
    })
    .await;
    let p = new_patient(&f.pool).await;
    let (id, _) = f.create(&p, "keluhan").await;
    assert_eq!(f.patient_reply(&p, id, "satu").await.status, 201);
    assert_eq!(f.patient_reply(&p, id, "dua").await.status, 201);
    // Balasan harian ketiga ditolak tanpa efek.
    let r = f.patient_reply(&p, id, "tiga").await;
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
    assert_eq!(f.message_count(id).await, 3);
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
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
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
    assert_eq!((r.status, code(&r).as_str()), (503, "9003"));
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
    assert_eq!((r.status, code(&r).as_str()), (403, "3702"));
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
    assert_ne!(code(&r), "3702");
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
        let first = j["data"]["items"][0]["ticket_id"]
            .as_str()
            .unwrap()
            .to_string();
        let next = j["data"]["next_cursor"].as_str().map(str::to_string);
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

// trace: KEPUTUSAN-580 (menyelesaikan TD-95), KEPUTUSAN-07: staf membuka isi tiket = E-05 tanpa teks pesan
#[tokio::test]
async fn staff_opening_a_ticket_records_e05_without_text_and_patient_own_view_is_not_audited() {
    let f = Fixture::new().await;
    let (staff_id, staff) = f.staff_with_id().await;
    let p = new_patient(&f.pool).await;
    let text = "Saya diabetes, minta dicek RAHASIA-KLINIS (sintetis)";
    let (id, _) = f.create(&p, text).await;
    assert!(e05_payloads(id, "complaint_ticket_opened").await.is_empty());

    // Antrean (daftar tanpa isi) tidak diaudit.
    assert_eq!(f.get(STAFF, &staff).await.status, 200);
    assert!(e05_payloads(id, "complaint_ticket_opened").await.is_empty());

    // Pasien membuka tiketnya sendiri: subjeknya dirinya sendiri, tanpa E-05.
    assert_eq!(
        f.get(&format!("{OWN}/{id}"), &f.patient_token(&p))
            .await
            .status,
        200
    );
    assert!(e05_payloads(id, "complaint_ticket_opened").await.is_empty());

    // Staf membuka isi: isi tampil dan tepat satu E-05 tercatat; dua kali membuka = dua event.
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["messages"][0]["body"], text);
    let events = e05_payloads(id, "complaint_ticket_opened").await;
    assert_eq!(events.len(), 1);
    let ev = &events[0];
    assert_event_complete(ev, "e_05");
    let dump = ev.to_string();
    assert!(
        !dump.contains("RAHASIA-KLINIS") && !dump.contains("diabetes"),
        "tanpa teks pesan: {dump}"
    );
    assert!(
        dump.contains(&staff_id.hyphenated().to_string()),
        "pelaku = staf"
    );
    assert_eq!(
        ev["subjects"][0]["subject_id"],
        p.owner_care_recipient_id.hyphenated().to_string()
    );
    assert!(ev.get("outcome_reason_code").is_none_or(Value::is_null));
    assert_eq!(f.get(&format!("{STAFF}/{id}"), &staff).await.status, 200);
    assert_eq!(e05_payloads(id, "complaint_ticket_opened").await.len(), 2);

    // Tiket yang tidak ada: 404 tanpa event; peran lain 403 tanpa event.
    let ghost = new_id();
    assert_eq!(f.get(&format!("{STAFF}/{ghost}"), &staff).await.status, 404);
    let other = f.staff_with(&[AdminSubRole::Auditor]).await;
    assert_eq!(f.get(&format!("{STAFF}/{id}"), &other).await.status, 403);
    assert_eq!(
        e05_payloads(ghost, "complaint_ticket_opened").await.len(),
        0
    );
    assert_eq!(e05_payloads(id, "complaint_ticket_opened").await.len(), 2);
}

// trace: security L-3/N-2 dan code 1, KEPUTUSAN-568: batas pesan per sisi, kuota hanya dipakai balasan yang diterima
#[tokio::test]
async fn staff_is_not_blocked_by_a_patient_filled_cap_and_rejected_replies_use_no_quota() {
    let f = Fixture::with(Options {
        limits: ComplaintLimits {
            replies_per_day: 3,
            messages_per_ticket: 3,
            ..ROOMY
        },
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    // Batas pasien 3: pesan awal + dua balasan; balasan berikutnya ditolak oleh batas pesan (bukan kuota).
    let (id, _) = f.create(&p, "keluhan").await;
    assert_eq!(f.patient_reply(&p, id, "satu").await.status, 201);
    assert_eq!(f.patient_reply(&p, id, "dua").await.status, 201);
    let r = f.patient_reply(&p, id, "penuh").await;
    assert_eq!((r.status, code(&r).as_str()), (429, "1006"));
    // Sisi pasien penuh, tetapi staf tetap dapat membalas, meneruskan, dan mencatat tanggapan (batas sisi staf 3).
    let reply = |t: &str| json!({ "body": t });
    assert_eq!(
        f.post(&format!("{STAFF}/{id}/replies"), &staff, &reply("a"))
            .await
            .status,
        201
    );
    for t in ["b", "c"] {
        assert_eq!(
            f.post(&format!("{STAFF}/{id}/replies"), &staff, &reply(t))
                .await
                .status,
            201
        );
    }
    let r = f
        .post(&format!("{STAFF}/{id}/replies"), &staff, &reply("d"))
        .await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (429, "1006"),
        "sisi staf punya batas sendiri"
    );
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.json()["data"]["messages"].as_array().unwrap().len(), 6);

    // Kuota harian (3) sudah terpakai 2 oleh balasan sah di atas; balasan yang ditolak (batas pesan, jendela 7 hari)
    // tidak memakainya, sehingga satu balasan sah lagi masih diterima dan sesudahnya ditolak kuota.
    let (old, _) = f.create(&p, "tiket lama").await;
    f.clock.set(T0 + Duration::hours(1));
    assert_eq!(f.set_status(&staff, old, "closed").await.status, 200);
    let (fresh, _) = f.create(&p, "tiket baru").await;
    f.clock.set(T0 + Duration::days(9));
    for _ in 0..3 {
        let r = f.patient_reply(&p, old, "terlambat").await;
        assert_eq!((r.status, code(&r).as_str()), (409, WINDOW_ELAPSED));
    }
    assert_eq!(f.patient_reply(&p, fresh, "sah 1").await.status, 201);
    let r = f.patient_reply(&p, fresh, "sah 2").await;
    assert_eq!(
        (r.status, code(&r).as_str()),
        (429, "1006"),
        "kuota 3 sudah terpakai"
    );
}

// trace: KEPUTUSAN-580, R-1 (T1 negatif): tanpa IP klien, E-05 tidak dapat ditulis, jadi isi tidak boleh keluar
#[tokio::test]
async fn staff_open_without_client_ip_fails_closed_and_leaks_no_text() {
    let f = Fixture::with(Options {
        peer: false,
        ..Options::standard()
    })
    .await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let text = "Riwayat penyakit jantung RAHASIA-IP (sintetis)";
    let (id, _) = f.create(&p, text).await;
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!((r.status, code(&r).as_str()), (500, "9001"), "{}", r.body);
    assert!(!r.body.contains("RAHASIA-IP") && !r.body.contains("jantung"));
    assert!(e05_payloads(id, "complaint_ticket_opened").await.is_empty());
    // Antrean (tanpa isi) tidak memerlukan audit dan tetap berjalan.
    assert_eq!(f.get(STAFF, &staff).await.status, 200);
}

// trace: KEPUTUSAN-580, R-1 (T1 negatif): penulisan outbox audit gagal = isi tidak keluar (gagal-tertutup)
#[tokio::test]
async fn staff_open_fails_closed_when_the_audit_write_fails() {
    let f = Fixture::new().await;
    let staff = f.staff().await;
    let p = new_patient(&f.pool).await;
    let text = "Hasil lab positif RAHASIA-OUTBOX (sintetis)";
    let (id, _) = f.create(&p, text).await;
    // Penyuntikan galat paling sempit: trigger di audit_outbox yang menolak HANYA event pembukaan tiket INI
    // (test lain di database yang sama tidak terpengaruh), dipasang lewat role pemilik skema dan dilepas sesudahnya.
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_OWNER_URL")
        .unwrap_or_else(|_| panic!("RS_TEST_DB_OWNER_URL tidak diset"));
    let owner = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url.expose())
        .await
        .unwrap();
    let suffix = id.simple().to_string();
    let func = format!("app.fn_uji_tolak_outbox_{suffix}");
    let trig = format!("tg_uji_tolak_outbox_{suffix}");
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE FUNCTION {func}() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN \
           IF NEW.payload ->> 'object_id' = '{id}' AND NEW.payload ->> 'action_name' = 'complaint_ticket_opened' THEN \
             RAISE EXCEPTION 'uji: outbox ditolak'; END IF; RETURN NEW; END $f$"
    )))
    .execute(&owner)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE TRIGGER {trig} BEFORE INSERT ON app.audit_outbox FOR EACH ROW EXECUTE FUNCTION {func}()"
    )))
    .execute(&owner)
    .await
    .unwrap();

    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    let blocked = (r.status, r.body.clone());
    // Lepas penyuntikan sebelum menegaskan, supaya kegagalan test tidak meninggalkan trigger.
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP TRIGGER {trig} ON app.audit_outbox"
    )))
    .execute(&owner)
    .await
    .unwrap();
    sqlx::query(sqlx::AssertSqlSafe(format!("DROP FUNCTION {func}()")))
        .execute(&owner)
        .await
        .unwrap();
    assert!(
        blocked.0 == 503 || blocked.0 == 500,
        "{}: {}",
        blocked.0,
        blocked.1
    );
    assert!(
        !blocked.1.contains("RAHASIA-OUTBOX") && !blocked.1.contains("Hasil lab"),
        "isi tidak boleh keluar bila E-05 gagal ditulis"
    );
    assert!(e05_payloads(id, "complaint_ticket_opened").await.is_empty());
    // Kontrol positif: tanpa penyuntikan, pembukaan berhasil dan tercatat.
    let r = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(e05_payloads(id, "complaint_ticket_opened").await.len(), 1);
}

/// Enam karakter alfabet nomor pesanan (tanpa I, L, O, U).
fn order_code() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = [0u8; 6];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

/// Pesanan pendaftaran klinik sintetis milik pasien `p` (hanya baris `patient_order` + rekanan; tanpa status, jadwal,
/// atau harga, sehingga tidak tersentuh sapuan pesanan): (ID, nomor).
async fn order_of(f: &Fixture, p: &Patient) -> (Uuid, String) {
    let patient_id: Uuid = sqlx::query_scalar("SELECT id FROM app.patient WHERE account_id = $1")
        .bind(p.account_id)
        .fetch_one(&f.pool)
        .await
        .unwrap();
    let partner = new_id();
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 7', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .bind(format!("Klinik Keluhan {}", order_code()))
    .execute(&f.pool)
    .await
    .unwrap();
    let (id, number) = (new_id(), format!("RS-270110-{}", order_code()));
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, 'clinic_registration', $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(p.account_id)
    .bind(&number)
    .bind(patient_id)
    .bind(p.owner_care_recipient_id)
    .bind(partner)
    .bind(new_id())
    .execute(&f.pool)
    .await
    .unwrap();
    (id, number)
}

async fn ticket_count(f: &Fixture, p: &Patient) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.complaint_ticket t JOIN app.patient pa ON pa.id = t.patient_id \
         WHERE pa.account_id = $1",
    )
    .bind(p.account_id)
    .fetch_one(&f.pool)
    .await
    .unwrap()
}

// trace: US-1103 AC1 (pesanan terkait opsional; pesanan akun lain/tidak ada = 404 tanpa efek, KU-03), TD-94
#[tokio::test]
async fn patient_links_an_own_order_and_foreign_or_unknown_orders_are_not_found() {
    let f = Fixture::new().await;
    let p = new_patient(&f.pool).await;
    let other = new_patient(&f.pool).await;
    let (own_order, own_number) = order_of(&f, &p).await;
    let (foreign_order, _) = order_of(&f, &other).await;
    let token = f.patient_token(&p);

    let r = f
        .post(
            OWN,
            &token,
            &json!({ "category": "service", "body": "Klinik tutup saat saya datang (sintetis).",
                     "patient_order_id": own_order.hyphenated().to_string() }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/complaints");
    let id: Uuid = r.json()["data"]["ticket_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    let stored: Option<Uuid> =
        sqlx::query_scalar("SELECT patient_order_id FROM app.complaint_ticket WHERE id = $1")
            .bind(id)
            .fetch_one(&f.pool)
            .await
            .unwrap();
    assert_eq!(stored, Some(own_order));

    // Detail pasien dan Layanan Pelanggan memuat nomor pesanan terkait (tanpa harga atau jadwal).
    let expected = json!({
        "order_id": own_order.hyphenated().to_string(),
        "order_number": own_number,
        "order_kind": "clinic_registration",
    });
    let d = f.get(&format!("{OWN}/{id}"), &token).await;
    assert_eq!(d.status, 200, "{}", d.body);
    common::assert_sukses("GET", "/patient/v1/complaints/{ticket_id}");
    assert_eq!(d.json()["data"]["related_order"], expected);
    let staff = f.staff().await;
    let s = f.get(&format!("{STAFF}/{id}"), &staff).await;
    assert_eq!(s.status, 200, "{}", s.body);
    common::assert_sukses("GET", "/backoffice/v1/complaints/{ticket_id}");
    assert_eq!(s.json()["data"]["related_order"], expected);

    // Tanpa pesanan terkait: `null` di kedua tampilan.
    let (plain, _) = f.create(&p, "Keluhan tanpa pesanan (sintetis).").await;
    let d = f.get(&format!("{OWN}/{plain}"), &token).await;
    assert_eq!(d.json()["data"]["related_order"], Value::Null, "{}", d.body);
    let s = f.get(&format!("{STAFF}/{plain}"), &staff).await;
    assert_eq!(s.json()["data"]["related_order"], Value::Null, "{}", s.body);

    // Pesanan pasien lain dan pesanan yang tidak ada: 404 3001 yang sama, tanpa tiket baru.
    let before = ticket_count(&f, &p).await;
    for order in [foreign_order, new_id()] {
        let r = f
            .post(
                OWN,
                &token,
                &json!({ "category": "service", "body": "Coba pesanan lain (sintetis).",
                         "patient_order_id": order.hyphenated().to_string() }),
            )
            .await;
        assert_eq!(
            (r.status, code(&r).as_str()),
            (404, NOT_FOUND),
            "{}",
            r.body
        );
        common::assert_gagal("POST", "/patient/v1/complaints");
    }
    // Bukan UUID: 422 pada field itu.
    let r = f
        .post(
            OWN,
            &token,
            &json!({ "category": "service", "body": "ID rusak (sintetis).",
                     "patient_order_id": "RS-270110-AAAAAA" }),
        )
        .await;
    assert_eq!((r.status, code(&r).as_str()), (422, INVALID), "{}", r.body);
    assert!(r.body.contains("patient_order_id"), "{}", r.body);
    assert_eq!(ticket_count(&f, &p).await, before);

    // Pemilik pesanan lain tetap dapat merujuk pesanannya sendiri.
    let r = f
        .post(
            OWN,
            &f.patient_token(&other),
            &json!({ "category": "payment", "body": "Pesanan saya (sintetis).",
                     "patient_order_id": foreign_order.hyphenated().to_string() }),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
}
