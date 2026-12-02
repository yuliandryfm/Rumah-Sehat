//! Halaman Audit Log backoffice `/backoffice/v1/audit-events` (US-1502, US-1504 AC1; ADR-009 butir 8) lewat
//! HTTP sungguhan: router lengkap proses `api` (`build_router`: penegak kebijakan, validator token realm
//! `admin`, `pasien`, dan `korporat` dengan kunci realm uji, resolver akun dan penjaga sesi modul identity di atas
//! PostgreSQL) dan database audit efemeral (`scripts/db-ephemeral.sh`). Event disemai ke rantai lewat
//! `audit_store::append_batch` dengan role penulis; endpoint membaca lewat login `rs_audit_reader_login`
//! (hanya SELECT), seperti proses `api`.
//!
//! Skenario: urut terbaru dan halaman keyset; setiap filter (rentang waktu, aktor, peran, jenis event, jenis dan
//! ID objek, subjek data termasuk subjek di tabel anak, hasil, alamat IP) dan kombinasinya; masukan salah atau
//! berbentuk injeksi ditolak 422; detail memuat semua field PRD §7.2 dengan nilai termasking §7.3 (data terlarang
//! yang lolos ke penyimpanan tetap tidak tampil); hanya Auditor dan Super Admin (sub-peran lain 403, tanpa
//! token atau realm lain 401); tidak ada rute ubah atau hapus; pembaca database audit tidak dikonfigurasi = 503;
//! dan role pembaca tidak dapat menulis. Ekspor CSV (US-1503): hanya Auditor (Super Admin dan sub-peran lain 403,
//! tanpa event), isi CSV termasking dan formula dinetralkan, event E-12 tercatat sebelum berkas dikirim (gagal
//! tulis = tanpa berkas), batas baris, dan batas laju bersama. Tanpa variabel database, test GAGAL.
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

use audit_store::{EventBody, EventSubject, append_batch, truncate_to_micros};
use authz::{AdminSubRole, DenialSink};
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys,
    request,
};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::new_admin;
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::audit_log::api::{AuditLogReader, reader_pool};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::net::TcpListener;

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const LIST: &str = "/backoffice/v1/audit-events";
const SYNC: &str = "/backoffice/v1/audit-sync-status";
const EXPORT: &str = "/backoffice/v1/audit-export";
const EXPORT_ACCESS: &str = "/backoffice/v1/audit-export/access";

fn secret_url(var: &str) -> String {
    EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"))
        .expose()
        .clone()
}

async fn pool_from(var: &str, max: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(max)
        .connect(&secret_url(var))
        .await
        .unwrap()
}

/// Pilihan fixture di luar bawaan.
#[derive(Default)]
struct Opts {
    budget: Option<RateBudget>,
    export_cap: Option<usize>,
    export_page: Option<usize>,
    broken_event_write: bool,
}

struct Fixture {
    addr: SocketAddr,
    keys: TestKeys,
    pool: PgPool,
}

impl Fixture {
    /// `with_reader` = pembaca database audit terpasang (seperti proses `api` yang dikonfigurasi).
    async fn new(with_reader: bool) -> Self {
        Self::build(with_reader, None).await
    }

    async fn build(with_reader: bool, budget: Option<RateBudget>) -> Self {
        Self::build_with(
            with_reader,
            Opts {
                budget,
                ..Opts::default()
            },
        )
        .await
    }

    async fn build_with(with_reader: bool, opts: Opts) -> Self {
        let pool = pool_from("RS_TEST_DB_APP_URL", 10).await;
        // Pool `AppState` (penulis event ekspor) dapat sengaja dirusak: pool ke database audit tidak punya
        // `app.audit_outbox`, jadi E-12 gagal ditulis.
        let state_pool = if opts.broken_event_write {
            pool_from("RS_TEST_DB_AUDIT_READER_URL", 2).await
        } else {
            pool.clone()
        };
        let keys = TestKeys::generate();
        let files = Arc::new(common::unused_file_storage());
        let mut state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: state_pool,
                clock: Arc::new(SystemClock),
                identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
                files,
                public_content_limit: common::roomy_limiter(),
                public_image_limit: common::roomy_limiter(),
                consent_text_limit: common::roomy_limiter(),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
            },
        );
        if with_reader {
            let pool = reader_pool(&secret_url("RS_TEST_DB_AUDIT_READER_URL")).unwrap();
            let mut reader = match opts.budget {
                None => AuditLogReader::new(pool),
                Some(b) => AuditLogReader::with_budget(pool, b),
            };
            if let Some(n) = opts.export_cap {
                reader = reader.with_export_max_rows(n);
            }
            if let Some(n) = opts.export_page {
                reader = reader.with_export_page_rows(n);
            }
            state = state.with_audit_log(reader);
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
        Self { addr, keys, pool }
    }

    /// Akun admin dengan sub-peran `role` (satu-satunya) dan tokennya.
    async fn admin(&self, role: AdminSubRole) -> String {
        let (_, sub) = new_admin(&self.pool, &[role]).await;
        common::token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
    }

    async fn auditor(&self) -> String {
        self.admin(AdminSubRole::Auditor).await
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
}

async fn writer() -> PgConnection {
    PgConnection::connect(&secret_url("RS_TEST_DB_AUDIT_WRITER_URL"))
        .await
        .unwrap()
}

/// Bahan satu event sintetis.
#[derive(Clone)]
struct Spec {
    code: &'static str,
    outcome: &'static str,
    ip: &'static str,
    roles: &'static [&'static str],
    object_type: &'static str,
    object_id: &'static str,
    /// `YYYY-MM-DDTHH:MM:SSZ`.
    at: &'static str,
    subjects: Vec<Uuid>,
}

impl Spec {
    fn base() -> Self {
        Self {
            code: "e_07",
            outcome: "success",
            ip: "198.51.100.1",
            roles: &["verifier"],
            object_type: "identity_verification_request",
            object_id: "obj-1",
            at: "2027-03-01T01:00:00Z",
            subjects: Vec::new(),
        }
    }
}

fn body_of(actor: Uuid, s: &Spec) -> EventBody {
    let subjects: Vec<EventSubject> = if s.subjects.len() > 1 {
        s.subjects
            .iter()
            .map(|id| EventSubject {
                subject_id: *id,
                subject_kind: "care_recipient".into(),
            })
            .collect()
    } else {
        Vec::new()
    };
    EventBody {
        event_id: new_id(),
        occurred_at: truncate_to_micros(OffsetDateTime::parse(s.at, &Rfc3339).unwrap()),
        event_code: s.code.into(),
        action_name: "uji_aksi".into(),
        actor_type: "account".into(),
        actor_account_id: Some(actor),
        actor_account_type: Some("rs_admin".into()),
        actor_roles: Some(s.roles.iter().map(|r| (*r).to_string()).collect()),
        actor_partner_id: None,
        object_type: s.object_type.into(),
        object_id: Some(s.object_id.into()),
        object_version: Some(3),
        subject_id: s.subjects.first().copied(),
        subject_count: i32::try_from(s.subjects.len()).unwrap(),
        tenant_id: None,
        source_component: "backoffice".into(),
        source_ip: Some(s.ip.parse::<IpAddr>().unwrap()),
        user_agent: Some("Mozilla/5.0 uji".into()),
        app_version: Some("1.2.3".into()),
        changed_fields: Some(vec!["status".into()]),
        before_values: Some(json!({"status": "pending"})),
        after_values: Some(json!({"status": "approved"})),
        disclosure_recipient: None,
        disclosure_data_categories: None,
        outcome: s.outcome.into(),
        outcome_reason_code: (s.outcome == "failure").then(|| "access_denied".to_string()),
        correlation_id: new_id(),
        subjects,
    }
}

/// Menambahkan event ke rantai berurutan (urutan `bodies` = urutan `seq` naik); mengembalikan ID event.
async fn seed(bodies: Vec<EventBody>) -> Vec<String> {
    let mut w = writer().await;
    let ids: Vec<String> = bodies
        .iter()
        .map(|b| b.event_id.hyphenated().to_string())
        .collect();
    let report = append_batch(&mut w, &bodies).await.unwrap();
    assert_eq!(report.appended.len(), bodies.len());
    ids
}

fn data_ids(r: &Resp) -> Vec<String> {
    assert_eq!(r.status, 200, "{}", r.body);
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["event_id"].as_str().unwrap().to_string())
        .collect()
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn rev(mut v: Vec<String>) -> Vec<String> {
    v.reverse();
    v
}

/// Urutan terbaru lebih dulu untuk event `idx` dari `ids` (indeks naik = lebih lama).
fn pick(ids: &[String], idx: &[usize]) -> Vec<String> {
    let mut v: Vec<String> = idx.iter().map(|i| ids[*i].clone()).collect();
    v.reverse();
    v
}

#[tokio::test]
async fn list_is_newest_first_and_pages_with_a_keyset_cursor() {
    // trace: US-1502 AC1 (hasil urut terbaru, berhalaman), TC-US-1502-5 (halaman terakhir dan batas)
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    let actor = new_id();
    let bodies: Vec<EventBody> = (0..7).map(|_| body_of(actor, &Spec::base())).collect();
    let ids = seed(bodies).await;
    let base = format!("{LIST}?actor_account_id={actor}");

    let all = f.get(&format!("{base}&limit=100"), &t).await;
    assert_eq!(data_ids(&all), rev(ids.clone()));
    assert_eq!(all.json()["data"]["has_more"], false);
    assert!(all.json()["data"]["next_cursor"].is_null());
    assert_eq!(all.header("cache-control"), Some("no-store"));

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    let mut pages = 0;
    loop {
        let url = match &cursor {
            None => format!("{base}&limit=3"),
            Some(c) => format!("{base}&limit=3&cursor={c}"),
        };
        let r = f.get(&url, &t).await;
        let got = data_ids(&r);
        assert!(got.len() <= 3);
        seen.extend(got);
        pages += 1;
        let meta = r.json()["data"].clone();
        if meta["has_more"] == true {
            cursor = Some(meta["next_cursor"].as_str().unwrap().to_string());
        } else {
            assert!(meta["next_cursor"].is_null());
            break;
        }
    }
    assert_eq!(pages, 3, "7 event, 3 per halaman");
    assert_eq!(
        seen,
        rev(ids.clone()),
        "tanpa duplikat atau celah antar halaman"
    );

    // Tepat satu halaman penuh: has_more false (batas halaman benar).
    let exact = f.get(&format!("{base}&limit=7"), &t).await;
    assert_eq!(data_ids(&exact).len(), 7);
    assert_eq!(exact.json()["data"]["has_more"], false);

    // Event baru yang masuk di tengah penelusuran tidak menggeser halaman berikutnya (keyset, bukan offset).
    let first = f.get(&format!("{base}&limit=3"), &t).await;
    let next = first.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    seed(vec![body_of(actor, &Spec::base())]).await;
    let second = f.get(&format!("{base}&limit=3&cursor={next}"), &t).await;
    assert_eq!(data_ids(&second), pick(&ids, &[1, 2, 3]));
    common::assert_sukses("GET", "/backoffice/v1/audit-events");
}

#[tokio::test]
async fn every_filter_and_their_combinations_narrow_the_list() {
    // trace: US-1502 AC1 (filter rentang waktu, aktor, peran, jenis event, jenis dan ID objek, subjek data, hasil, IP),
    // TC-US-1502-1
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    let actor = new_id();
    let other = new_id();
    let (s1, s2, s3) = (new_id(), new_id(), new_id());
    let specs = [
        // 0
        Spec {
            code: "e_01",
            at: "2027-03-01T01:00:00Z",
            subjects: vec![s1],
            ..Spec::base()
        },
        // 1
        Spec {
            code: "e_02",
            outcome: "failure",
            ip: "198.51.100.2",
            object_type: "account",
            object_id: "obj-2",
            at: "2027-03-02T01:00:00Z",
            ..Spec::base()
        },
        // 2 (dua subjek: s2 hanya di tabel anak)
        Spec {
            code: "e_07",
            ip: "2001:db8::7",
            roles: &["auditor"],
            object_id: "obj-3",
            at: "2027-03-03T01:00:00Z",
            subjects: vec![s3, s2],
            ..Spec::base()
        },
        // 3
        Spec {
            code: "e_07",
            outcome: "failure",
            roles: &["super_admin", "verifier"],
            object_type: "corporate_client",
            object_id: "obj-4",
            at: "2027-03-04T01:00:00Z",
            ..Spec::base()
        },
        // 4
        Spec {
            code: "e_12",
            roles: &["auditor"],
            object_type: "audit_log_export",
            object_id: "csv",
            at: "2027-03-05T01:00:00Z",
            ..Spec::base()
        },
    ];
    let mut bodies: Vec<EventBody> = specs.iter().map(|s| body_of(actor, s)).collect();
    // Pengecoh: aktor lain dengan atribut yang sama harus tidak ikut saat filter aktor dipasang.
    bodies.push(body_of(other, &specs[0]));
    bodies.push(body_of(other, &specs[2]));
    let mut ids = seed(bodies).await;
    ids.truncate(5);
    let q = |extra: &str| format!("{LIST}?actor_account_id={actor}&limit=100{extra}");
    let ask = |extra: String| {
        let (f, t) = (&f, &t);
        async move { data_ids(&f.get(&q(&extra), t).await) }
    };

    assert_eq!(
        ask(String::new()).await,
        rev(ids.clone()),
        "hanya aktor ini"
    );
    // Rentang waktu (inklusif), termasuk offset WIB (+07:00 ditulis %2B07:00).
    assert_eq!(
        ask("&occurred_from=2027-03-02T01:00:00Z&occurred_to=2027-03-04T01:00:00Z".into()).await,
        pick(&ids, &[1, 2, 3])
    );
    assert_eq!(
        ask("&occurred_from=2027-03-03T08:00:00%2B07:00".into()).await,
        pick(&ids, &[2, 3, 4]),
        "08:00 WIB = 01:00 UTC"
    );
    assert_eq!(
        ask("&occurred_to=2027-03-01T08:00:00%2B07:00".into()).await,
        pick(&ids, &[0])
    );
    assert_eq!(ask("&actor_role=auditor".into()).await, pick(&ids, &[2, 4]));
    assert_eq!(
        ask("&actor_role=verifier".into()).await,
        pick(&ids, &[0, 1, 3])
    );
    assert_eq!(
        ask("&actor_role=super_admin".into()).await,
        pick(&ids, &[3])
    );
    assert_eq!(ask("&event_code=e_07".into()).await, pick(&ids, &[2, 3]));
    assert_eq!(ask("&event_code=e_12".into()).await, pick(&ids, &[4]));
    assert_eq!(
        ask("&object_type=identity_verification_request".into()).await,
        pick(&ids, &[0, 2])
    );
    assert_eq!(ask("&object_id=obj-4".into()).await, pick(&ids, &[3]));
    assert_eq!(
        ask("&object_type=corporate_client&object_id=obj-4".into()).await,
        pick(&ids, &[3])
    );
    assert_eq!(
        ask("&object_type=account&object_id=obj-4".into()).await,
        Vec::<String>::new(),
        "jenis dan ID objek digabung dengan AND"
    );
    assert_eq!(ask(format!("&subject_id={s1}")).await, pick(&ids, &[0]));
    assert_eq!(
        ask(format!("&subject_id={s2}")).await,
        pick(&ids, &[2]),
        "subjek di tabel anak ikut"
    );
    assert_eq!(ask(format!("&subject_id={s3}")).await, pick(&ids, &[2]));
    assert_eq!(ask("&outcome=failure".into()).await, pick(&ids, &[1, 3]));
    assert_eq!(ask("&outcome=success".into()).await, pick(&ids, &[0, 2, 4]));
    assert_eq!(
        ask("&source_ip=198.51.100.2".into()).await,
        pick(&ids, &[1])
    );
    assert_eq!(ask("&source_ip=2001:db8::7".into()).await, pick(&ids, &[2]));
    // Kombinasi.
    assert_eq!(
        ask("&event_code=e_07&outcome=failure&actor_role=super_admin".into()).await,
        pick(&ids, &[3])
    );
    assert_eq!(
        ask("&event_code=e_07&actor_role=auditor&occurred_from=2027-03-03T00:00:00Z&source_ip=2001:db8::7".into())
            .await,
        pick(&ids, &[2])
    );
    assert_eq!(
        ask("&event_code=e_01&outcome=failure".into()).await,
        Vec::<String>::new()
    );
    // Aktor yang tidak punya event: kosong, bukan galat.
    let none = f
        .get(&format!("{LIST}?actor_account_id={}", new_id()), &t)
        .await;
    assert_eq!(data_ids(&none), Vec::<String>::new());
    // Tanpa filter aktor: tetap 200 dan memuat event ini.
    let all = f.get(&format!("{LIST}?limit=100"), &t).await;
    assert_eq!(all.status, 200);
}

#[tokio::test]
async fn invalid_or_injection_shaped_filters_are_rejected_without_a_search() {
    // trace: TC-US-1502-4 (input berisi karakter khusus/injeksi: tidak ada injeksi, hasil aman), US-1502 AC1
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    for q in [
        "actor_role=verifier%27%20OR%201%3D1%20--",
        "object_type=a%3Bdrop%20table%20audit_event",
        "object_id=x%27%20OR%20%271%27%3D%271",
        "event_code=e_07%27%20OR%201%3D1",
        "event_code=E-07",
        "event_code=e_19",
        "outcome=success%20OR%201%3D1",
        "outcome=sukses",
        "source_ip=10.0.0.1%2F8",
        "source_ip=10.0.0.1%3B%20select%201",
        "actor_account_id=bukan-uuid",
        "subject_id=0193a1b2c3d47e5f8a9b0c1d2e3f4a5b",
        "occurred_from=kemarin",
        "occurred_from=2027-03-02T00:00:00Z&occurred_to=2027-03-01T00:00:00Z",
        "cursor=bukan-kursor",
        "cursor=0.0193a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b",
        "limit=0",
        "limit=101",
        "limit=-1",
        "limit=abc",
        "tidak_dikenal=1",
    ] {
        let r = f.get(&format!("{LIST}?{q}"), &t).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(code(&r), "1001", "{q}");
        // Pesan galat tidak memantulkan masukan.
        assert!(!r.body.contains("drop table"), "{q}");
    }
    // Setelah semua penolakan, data tetap utuh dan terbaca.
    assert_eq!(f.get(LIST, &t).await.status, 200);
}

#[tokio::test]
async fn detail_shows_every_prd_7_2_field_with_prd_7_3_masking() {
    // trace: US-1502 AC2 (semua field §7.2 tampil dengan nilai termasking sesuai §7.3), TC-US-1502-2
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    let actor = new_id();
    let (s1, s2) = (new_id(), new_id());
    let mut leaky = body_of(
        actor,
        &Spec {
            code: "e_04",
            subjects: vec![s1, s2],
            ..Spec::base()
        },
    );
    leaky.actor_partner_id = Some(new_id());
    leaky.tenant_id = Some(new_id());
    leaky.user_agent = Some("Mozilla/5.0 Bearer abcdef0123456789abcdef0123456789".into());
    leaky.changed_fields = Some(vec!["status".into(), "password_hash".into()]);
    // Data terlarang yang lolos ke penyimpanan (cacat penulis atau perubahan langsung) tidak boleh tampil.
    leaky.before_values = Some(json!({
        "status": "pending",
        "password": "rahasia-lama-123",
        "nik": "3174012345678901",
        "card_number": "4111111111111111",
        "rekening": {"last4": "6789"},
        "access_token": "eyJhbGciOi.abc.def",
        "note": "hubungi 081234567890",
    }));
    leaky.after_values = Some(json!({
        "status": "approved",
        "pin": "123456",
        "mfa_secret": "JBSWY3DPEHPK3PXP",
        "nested": {"api_key": "kunci-rahasia-xyz", "bank_account_number": "1234567890"},
    }));
    leaky.disclosure_recipient = Some("satusehat".into());
    leaky.disclosure_data_categories = Some(vec!["identity".into()]);
    let id = leaky.event_id.hyphenated().to_string();
    seed(vec![leaky]).await;

    let r = f.get(&format!("{LIST}/{id}"), &t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    // Tidak ada nilai terlarang di mana pun dalam respons mentah.
    for leak in [
        "rahasia-lama-123",
        "3174012345678901",
        "4111111111111111",
        "eyJhbGciOi",
        "081234567890",
        "123456\"",
        "JBSWY3DPEHPK3PXP",
        "kunci-rahasia-xyz",
        "1234567890\"",
        "abcdef0123456789abcdef0123456789",
    ] {
        assert!(!r.body.contains(leak), "{leak} bocor: {}", r.body);
    }
    let d = r.json()["data"].clone();
    // Setiap field PRD §7.2 ada: ID event, waktu, aktor, aksi, objek, subjek data, sumber, before/after, hasil,
    // ID korelasi.
    for key in [
        "event_id",
        "occurred_at",
        "recorded_at",
        "actor_type",
        "actor_account_id",
        "actor_account_type",
        "actor_roles",
        "actor_partner_id",
        "event_code",
        "action_name",
        "object_type",
        "object_id",
        "object_version",
        "subject_ids",
        "subject_count",
        "tenant_id",
        "source_component",
        "source_ip",
        "user_agent",
        "app_version",
        "changed_fields",
        "before_values",
        "after_values",
        "disclosure_recipient",
        "disclosure_data_categories",
        "outcome",
        "outcome_reason_code",
        "correlation_id",
    ] {
        assert!(d.get(key).is_some(), "field {key} hilang: {d}");
    }
    assert_eq!(d["event_id"], id);
    assert_eq!(d["event_code"], "e_04");
    assert_eq!(d["actor_account_id"], actor.hyphenated().to_string());
    assert_eq!(d["actor_roles"], json!(["verifier"]));
    assert_eq!(d["object_type"], "identity_verification_request");
    assert_eq!(d["object_version"], 3);
    assert_eq!(d["source_ip"], "198.51.100.1");
    assert_eq!(d["subject_count"], 2);
    let subjects: Vec<&str> = d["subject_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    assert!(subjects.contains(&s1.hyphenated().to_string().as_str()));
    assert!(subjects.contains(&s2.hyphenated().to_string().as_str()));
    // Masking §7.3.
    assert_eq!(d["changed_fields"], json!(["status", "[DISAMARKAN]"]));
    let before = &d["before_values"];
    assert_eq!(before["status"], "pending");
    assert_eq!(before["password"], "[DISAMARKAN]");
    assert_eq!(before["access_token"], "[DISAMARKAN]");
    assert_eq!(before["nik"], "****8901");
    assert_eq!(before["card_number"], "****1111");
    assert_eq!(before["rekening"], json!({"last4": "6789"}));
    let after = &d["after_values"];
    assert_eq!(after["status"], "approved");
    assert_eq!(after["pin"], "[DISAMARKAN]");
    assert_eq!(after["mfa_secret"], "[DISAMARKAN]");
    assert_eq!(after["nested"]["api_key"], "[DISAMARKAN]");
    assert_eq!(after["nested"]["bank_account_number"], "****7890");
    assert_eq!(d["disclosure_recipient"], "satusehat");
    // Waktu RFC 3339 UTC.
    assert!(
        OffsetDateTime::parse(d["occurred_at"].as_str().unwrap(), &Rfc3339).is_ok(),
        "{d}"
    );
    // Nilai dan hash rantai tidak ditampilkan.
    assert!(d.get("event_hash").is_none() && d.get("prev_hash").is_none());
    common::assert_sukses("GET", "/backoffice/v1/audit-events/{event_id}");
}

#[tokio::test]
async fn unknown_or_malformed_event_ids_are_not_found() {
    // trace: US-1502 AC2, KU-03 (ID tidak ada dan bukan UUID: 404 yang sama)
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    for id in [
        new_id().hyphenated().to_string(),
        "bukan-uuid".to_string(),
        "0193a1b2c3d47e5f8a9b0c1d2e3f4a5b".to_string(),
        "1%27%20OR%201%3D1".to_string(),
    ] {
        let r = f.get(&format!("{LIST}/{id}"), &t).await;
        assert_eq!(r.status, 404, "{id}");
        assert_eq!(code(&r), "3001");
    }
}

#[tokio::test]
async fn sync_status_reports_the_last_recorded_event_time() {
    // trace: ADR-009 Konsekuensi (halaman menampilkan waktu event terakhir yang tersinkron)
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    seed(vec![body_of(new_id(), &Spec::base())]).await;
    let r = f.get(SYNC, &t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let at = r.json()["data"]["last_recorded_at"]
        .as_str()
        .unwrap()
        .to_string();
    let parsed = OffsetDateTime::parse(&at, &Rfc3339).unwrap();
    assert!(parsed > SystemClock.now() - time::Duration::minutes(10));
    common::assert_sukses("GET", "/backoffice/v1/audit-sync-status");
}

#[tokio::test]
async fn only_auditor_and_super_admin_may_open_the_audit_log() {
    // trace: US-1502 AC3 (selain Auditor dan Super Admin ditolak), TC-US-1502-3, TC-AUD-3, KU-03
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let id = seed(vec![body_of(new_id(), &Spec::base())]).await.remove(0);
    let paths = [LIST.to_string(), format!("{LIST}/{id}"), SYNC.to_string()];

    for ok_role in [AdminSubRole::Auditor, AdminSubRole::SuperAdmin] {
        let t = f.admin(ok_role).await;
        for p in &paths {
            assert_eq!(f.get(p, &t).await.status, 200, "{ok_role:?} {p}");
        }
    }
    for denied in [
        AdminSubRole::Verifier,
        AdminSubRole::CustomerService,
        AdminSubRole::Finance,
        AdminSubRole::Content,
        AdminSubRole::PrivacyOfficer,
    ] {
        let t = f.admin(denied).await;
        for p in &paths {
            let r = f.get(p, &t).await;
            assert_eq!(r.status, 403, "{denied:?} {p}");
            assert!(
                !r.body.contains(&id) && !r.body.contains("uji_aksi"),
                "tidak ada data pada penolakan"
            );
        }
    }
    // Tanpa token, token rusak, dan token realm lain (pasien, HR korporat): 401.
    let pasien = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien");
    let korporat = common::token(&f.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "uji-hr");
    let tak_dikenal = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, "uji-akun-tak-dikenal");
    for p in &paths {
        assert_eq!(request(f.addr, "GET", p, &[]).await.status, 401, "{p}");
        for bearer in [
            "bukan.token.sah",
            pasien.as_str(),
            korporat.as_str(),
            tak_dikenal.as_str(),
        ] {
            let r = f.get(p, bearer).await;
            assert_eq!(r.status, 401, "{p}");
            assert!(!r.body.contains(&id));
        }
    }
    // Sub-peran Auditor yang dicabut (akun nonaktif) ditolak.
    let (aid, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor]).await;
    let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    assert_eq!(f.get(LIST, &t).await.status, 200);
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now(), updated_at = now() WHERE id = $1",
        aid
    )
    .execute(&f.pool)
    .await
    .unwrap();
    assert_eq!(f.get(LIST, &t).await.status, 401);
}

#[tokio::test]
async fn there_is_no_way_to_change_or_delete_audit_events() {
    // trace: US-1504 AC1 (tidak ada fitur ubah atau hapus di API; permintaan langsung ditolak)
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let t = f.auditor().await;
    let actor = new_id();
    let id = seed(vec![body_of(actor, &Spec::base())]).await.remove(0);
    let before = f.get(&format!("{LIST}/{id}"), &t).await.json()["data"].clone();
    let auth = format!("Authorization: Bearer {t}");
    for path in [
        LIST.to_string(),
        format!("{LIST}/{id}"),
        SYNC.to_string(),
        EXPORT.to_string(),
        EXPORT_ACCESS.to_string(),
    ] {
        for method in ["POST", "PUT", "PATCH", "DELETE"] {
            let r = request(f.addr, method, &path, &[&auth]).await;
            assert_eq!(r.status, 404, "{method} {path}");
            assert_eq!(code(&r), "3001");
        }
    }
    // Event tetap sama dan tidak ada rute selain GET yang terdaftar untuk audit log.
    assert_eq!(
        f.get(&format!("{LIST}/{id}"), &t).await.json()["data"],
        before
    );
    let spec =
        std::fs::read_to_string(common::workspace_root().join("openapi/backoffice.json")).unwrap();
    let spec: Value = serde_json::from_str(&spec).unwrap();
    let mut audit_paths = 0;
    for (path, item) in spec["paths"].as_object().unwrap() {
        if path.contains("audit") {
            audit_paths += 1;
            let methods: Vec<&String> = item.as_object().unwrap().keys().collect();
            assert_eq!(methods, vec!["get"], "{path}");
        }
    }
    assert_eq!(
        audit_paths, 5,
        "daftar, detail, status sinkron, ekspor, hak ekspor"
    );
}

#[tokio::test]
async fn audit_log_is_unavailable_without_a_configured_reader_and_leaks_nothing() {
    // trace: US-1502, ADR-009 butir 8 (gagal tertutup bila database audit tidak dikonfigurasi)
    let _s = SERIAL.lock().await;
    let f = Fixture::new(false).await;
    let t = f.auditor().await;
    let id = seed(vec![body_of(new_id(), &Spec::base())]).await.remove(0);
    for p in [LIST.to_string(), format!("{LIST}/{id}"), SYNC.to_string()] {
        let r = f.get(&p, &t).await;
        assert_eq!(r.status, 503, "{p}");
        assert_eq!(code(&r), "9003");
        assert!(!r.body.contains(&id));
    }
    // Pembaca tak terjangkau sama dengan 503, bukan 500 atau daftar kosong.
    let dead = PgPoolOptions::new()
        .acquire_timeout(std::time::Duration::from_millis(300))
        .connect_lazy("postgres://uji:uji@127.0.0.1:9/uji")
        .unwrap();
    let pool = pool_from("RS_TEST_DB_APP_URL", 5).await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: pool.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(pool.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_audit_log(AuditLogReader::new(dead));
    let directory = common::account_directory(pool.clone());
    let app = build_router(
        state,
        common::auth_state(&keys, Arc::new(SystemClock)),
        directory.clone(),
        directory,
        DenialSink::start(8, 1, None).unwrap(),
    )
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        app.serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
    });
    let (_, sub) = new_admin(&pool, &[AdminSubRole::Auditor]).await;
    let token = common::token(&keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    let r = request(
        addr,
        "GET",
        LIST,
        &[&format!("Authorization: Bearer {token}")],
    )
    .await;
    assert_eq!(r.status, 503);
    assert_eq!(code(&r), "9003");
}

#[tokio::test]
async fn the_reader_login_can_only_select_audit_data() {
    // trace: US-1504 AC1 (tidak ada role aplikasi dengan UPDATE/DELETE/TRUNCATE), ADR-009 butir 3 dan 8:
    // login pembaca halaman Audit Log hanya SELECT
    let _s = SERIAL.lock().await;
    let mut r = PgConnection::connect(&secret_url("RS_TEST_DB_AUDIT_READER_URL"))
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM audit.audit_event")
        .fetch_one(&mut r)
        .await
        .unwrap();
    assert!(n >= 0);
    for sql in [
        "UPDATE audit.audit_event SET action_name = 'x'",
        "DELETE FROM audit.audit_event",
        "TRUNCATE audit.audit_event",
        "INSERT INTO audit.audit_event_key (event_id, seq, recorded_at) VALUES (gen_random_uuid(), 9999999999, now())",
        "UPDATE audit.audit_event_subject SET subject_kind = 'x'",
        "DELETE FROM audit.audit_event_subject",
        "SELECT * FROM audit.fn_chain_head()",
        "DROP TABLE audit.audit_event",
        "INSERT INTO audit.audit_event (event_id, recorded_at, seq) VALUES (gen_random_uuid(), now(), 1)",
        "INSERT INTO audit.audit_event_subject (id, recorded_at, event_id, subject_id, subject_kind) VALUES (gen_random_uuid(), now(), gen_random_uuid(), gen_random_uuid(), 'care_recipient')",
    ] {
        let e = sqlx::raw_sql(sql).execute(&mut r).await.unwrap_err();
        let state = e
            .as_database_error()
            .and_then(|d| d.code().map(|c| c.into_owned()));
        assert_eq!(state.as_deref(), Some("42501"), "{sql}");
    }
}

#[tokio::test]
async fn the_shared_reader_pool_sets_read_only_custom_plans_and_a_short_timeout() {
    // trace: US-1502 (review DBA C1, C5, C8: pool pembaca yang sama dengan cli.rs; baca-saja per sesi)
    let _s = SERIAL.lock().await;
    let pool = reader_pool(&secret_url("RS_TEST_DB_AUDIT_READER_URL")).unwrap();
    let ro: String = sqlx::query_scalar("SHOW default_transaction_read_only")
        .fetch_one(&pool)
        .await
        .unwrap();
    let plan: String = sqlx::query_scalar("SHOW plan_cache_mode")
        .fetch_one(&pool)
        .await
        .unwrap();
    let timeout: String = sqlx::query_scalar("SHOW statement_timeout")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ro, "on");
    assert_eq!(plan, "force_custom_plan");
    assert_eq!(timeout, "10s");
    // Transaksi baca-saja: menulis ditolak walau hak ada (25006) atau hak tidak ada (42501).
    let e = sqlx::raw_sql("CREATE TEMP TABLE x (a int)")
        .execute(&pool)
        .await
        .unwrap_err();
    assert!(e.as_database_error().is_some());
}

#[tokio::test]
async fn audit_routes_are_rate_limited_per_account() {
    // trace: US-1502 (review keamanan L-1: pembatas laju per akun pada rute audit-*)
    let _s = SERIAL.lock().await;
    let f = Fixture::build(
        true,
        Some(RateBudget {
            per_source: 3,
            global: 1000,
        }),
    )
    .await;
    let a = f.auditor().await;
    let b = f.auditor().await;
    for _ in 0..3 {
        assert_eq!(f.get(LIST, &a).await.status, 200);
    }
    let r = f.get(LIST, &a).await;
    assert_eq!(r.status, 429);
    assert_eq!(code(&r), "1006");
    // Semua rute audit berbagi satu anggaran per akun; akun lain tidak terdampak.
    assert_eq!(f.get(SYNC, &a).await.status, 429);
    assert_eq!(f.get(&format!("{LIST}/{}", new_id()), &a).await.status, 429);
    assert_eq!(f.get(LIST, &b).await.status, 200);
}

// ----- Ekspor CSV (US-1503) -----

/// Payload E-12 dari `audit_outbox` milik `actor` (dibaca dengan login relay, sebelum relay memindahkannya).
async fn e12_payloads(actor: Uuid) -> Vec<Value> {
    let mut c = PgConnection::connect(&secret_url("RS_TEST_DB_RELAY_URL"))
        .await
        .unwrap();
    let all: Vec<Value> =
        sqlx::query_scalar("SELECT payload FROM app.audit_outbox ORDER BY occurred_at, id")
            .fetch_all(&mut c)
            .await
            .unwrap();
    let actor = actor.hyphenated().to_string();
    all.into_iter()
        .filter(|p| {
            p["event_code"] == "e_12" && p["actor_account_id"].as_str() == Some(actor.as_str())
        })
        .collect()
}

/// Mengurai CSV RFC 4180 sederhana (sel berkutip, kutip digandakan, CRLF).
fn parse_csv(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    cell.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                cell.push(c);
            }
        } else {
            match c {
                '"' => quoted = true,
                ',' => row.push(std::mem::take(&mut cell)),
                '\r' => {}
                '\n' => {
                    row.push(std::mem::take(&mut cell));
                    rows.push(std::mem::take(&mut row));
                }
                other => cell.push(other),
            }
        }
    }
    assert!(
        !quoted && cell.is_empty() && row.is_empty(),
        "CSV terpotong"
    );
    rows
}

/// Jenis objek unik per test (huruf saja) supaya filter hanya menjangkau event milik test itu.
fn unique_object_type() -> &'static str {
    let letters: String = new_id()
        .simple()
        .to_string()
        .chars()
        .take(16)
        .map(|c| match c.to_digit(10) {
            Some(d) => char::from(b'g' + u8::try_from(d).unwrap()),
            None => c,
        })
        .collect();
    Box::leak(format!("exp_{letters}").into_boxed_str())
}

#[tokio::test]
async fn export_is_for_the_auditor_only_and_refusals_leave_no_event() {
    // trace: US-1503 AC2 (Super Admin tidak mendapat ekspor), TC-US-1503-2, KU-03
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let id = seed(vec![body_of(new_id(), &Spec::base())]).await.remove(0);

    for denied in [
        AdminSubRole::SuperAdmin,
        AdminSubRole::Verifier,
        AdminSubRole::CustomerService,
        AdminSubRole::Finance,
        AdminSubRole::Content,
        AdminSubRole::PrivacyOfficer,
    ] {
        let (account, sub) = new_admin(&f.pool, &[denied]).await;
        let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
        for p in [EXPORT, EXPORT_ACCESS] {
            let r = f.get(p, &t).await;
            assert_eq!(r.status, 403, "{denied:?} {p}");
            assert!(
                !r.body.contains(&id)
                    && !r.body.contains("event_id")
                    && !r.body.contains("uji_aksi"),
                "tidak ada data pada penolakan"
            );
        }
        assert!(
            e12_payloads(account).await.is_empty(),
            "{denied:?}: penolakan tidak mencatat E-12"
        );
    }
    // Super Admin tetap boleh membuka daftar (hanya ekspor yang khusus Auditor).
    let sa = f.admin(AdminSubRole::SuperAdmin).await;
    assert_eq!(f.get(LIST, &sa).await.status, 200);

    // Tanpa token, token rusak, dan token realm lain: 401.
    let pasien = common::token(&f.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien");
    for p in [EXPORT, EXPORT_ACCESS] {
        assert_eq!(request(f.addr, "GET", p, &[]).await.status, 401, "{p}");
        for bearer in ["bukan.token.sah", pasien.as_str()] {
            assert_eq!(f.get(p, bearer).await.status, 401, "{p}");
        }
    }
    // Auditor: hak ekspor ada.
    let a = f.auditor().await;
    let r = f.get(EXPORT_ACCESS, &a).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["allowed"], true);
    common::assert_sukses("GET", "/backoffice/v1/audit-export/access");
}

#[tokio::test]
async fn auditor_exports_the_filtered_rows_as_masked_csv_with_neutralised_formulas() {
    // trace: US-1503 AC1 (CSV hasil filter dengan masking §7.3), SRC-407 (penetralan formula), TC-US-1503-1, TC-US-1503-3
    let _s = SERIAL.lock().await;
    let f = Fixture::new(true).await;
    let (auditor, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor]).await;
    let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    let actor = new_id();
    let ot = unique_object_type();
    let spec = Spec {
        code: "e_09",
        object_type: ot,
        ..Spec::base()
    };
    let mut plain = body_of(actor, &spec);
    plain.action_name = "status_diubah".into();
    let mut formula = body_of(actor, &spec);
    formula.action_name = "=HYPERLINK(\"http://contoh.invalid\",\"klik\")".into();
    formula.object_id = Some("@evil".into());
    let mut fullwidth = body_of(actor, &spec);
    fullwidth.action_name = "\u{FF1D}1+1".into();
    let mut leaky = body_of(actor, &spec);
    leaky.action_name = "login Bearer abcdef0123456789abcdef0123456789 oleh 081234567890".into();
    let other = body_of(
        actor,
        &Spec {
            code: "e_09",
            object_type: "objek_lain",
            ..Spec::base()
        },
    );
    let (id_plain, id_other) = (
        plain.event_id.hyphenated().to_string(),
        other.event_id.hyphenated().to_string(),
    );
    seed(vec![plain, formula, fullwidth, leaky, other]).await;

    let r = f
        .get(&format!("{EXPORT}?object_type={ot}&event_code=e_09"), &t)
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("content-type"), Some("text/csv; charset=utf-8"));
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.header("x-content-type-options"), Some("nosniff"));
    let disposition = r.header("content-disposition").unwrap();
    assert!(
        disposition.starts_with("attachment; filename=\"audit-log-")
            && disposition.ends_with(".csv\""),
        "{disposition}"
    );

    let rows = parse_csv(&r.body);
    assert_eq!(rows.len(), 1 + 4, "judul + 4 event yang cocok filter");
    assert!(rows.iter().all(|r| r.len() == rows[0].len()));
    let col = |name: &str| rows[0].iter().position(|h| h == name).unwrap();
    assert!(
        !r.body.contains(&id_other),
        "event di luar filter tidak ikut"
    );
    assert!(r.body.contains(&id_plain));
    // Terbaru lebih dulu: event terakhir yang disemai (leaky) paling atas, yang pertama (plain) paling bawah.
    let actions: Vec<&str> = rows[1..]
        .iter()
        .map(|r| r[col("action_name")].as_str())
        .collect();
    assert!(actions[0].starts_with("login Bearer"), "{actions:?}");
    assert_eq!(actions[3], "status_diubah");

    // Masking §7.3: token dan nomor HP tidak ada di berkas.
    assert!(
        !r.body.contains("abcdef0123456789abcdef0123456789"),
        "token bocor"
    );
    assert!(!r.body.contains("081234567890"), "nomor HP bocor");
    // Penetralan formula: tidak ada sel yang diawali karakter rumus (termasuk varian lebar penuh).
    for c in rows.iter().flatten() {
        assert!(
            !c.starts_with([
                '=', '+', '-', '@', '\t', '\r', '\n', '\u{FF1D}', '\u{FF0B}', '\u{FF0D}',
                '\u{FF20}'
            ]),
            "sel rumus tidak dinetralkan: {c:?}"
        );
    }
    assert!(
        actions.contains(&"'=HYPERLINK(\"http://contoh.invalid\",\"klik\")"),
        "{actions:?}"
    );
    assert!(actions.contains(&"'\u{FF1D}1+1"), "{actions:?}");
    let object_ids: Vec<&str> = rows[1..]
        .iter()
        .map(|r| r[col("object_id")].as_str())
        .collect();
    assert!(object_ids.contains(&"'@evil"), "{object_ids:?}");

    // E-12: siapa, kapan, filter, jumlah baris; tanpa isi baris.
    let events = e12_payloads(auditor).await;
    assert_eq!(events.len(), 1, "{events:?}");
    let e = &events[0];
    audit_support::assert_event_complete(e, "e_12");
    assert_eq!(e["action_name"], "audit_log_exported");
    assert_eq!(e["actor_roles"], json!(["auditor"]));
    assert_eq!(e["outcome"], "success");
    assert!(e["source_ip"].is_string() && e["occurred_at"].is_string());
    assert_eq!(e["after_values"]["row_count"], 4);
    assert_eq!(e["after_values"]["event_code"], "e_09");
    assert_eq!(e["after_values"]["object_type"], ot);
    let dump = e.to_string();
    for forbidden in [
        "HYPERLINK",
        "contoh.invalid",
        "evil",
        "status_diubah",
        id_plain.as_str(),
        "081234567890",
    ] {
        assert!(
            !dump.contains(forbidden),
            "{forbidden} ada di event E-12: {dump}"
        );
    }
}

#[tokio::test]
async fn export_event_is_recorded_before_any_file_and_a_failed_write_yields_no_file() {
    // trace: US-1503 AC1 (event export tercatat), ADR-009 butir 2 (gagal tulis event = aksi batal)
    let _s = SERIAL.lock().await;
    let f = Fixture::build_with(
        true,
        Opts {
            broken_event_write: true,
            ..Opts::default()
        },
    )
    .await;
    let (auditor, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor]).await;
    let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    let ot = unique_object_type();
    seed(vec![body_of(
        new_id(),
        &Spec {
            object_type: ot,
            ..Spec::base()
        },
    )])
    .await;
    let r = f.get(&format!("{EXPORT}?object_type={ot}"), &t).await;
    assert_eq!(r.status, 500, "{}", r.body);
    assert_eq!(code(&r), "9001");
    assert!(
        !r.body.contains("event_id")
            && !r.body.contains("uji_aksi")
            && r.header("content-disposition").is_none(),
        "tidak ada berkas bila event gagal dicatat"
    );
    assert!(e12_payloads(auditor).await.is_empty());
}

#[tokio::test]
async fn export_over_the_row_limit_is_refused_instead_of_truncated() {
    // trace: US-1503 (batas baris per ekspor; nilai sementara, menunggu konfirmasi user)
    let _s = SERIAL.lock().await;
    let f = Fixture::build_with(
        true,
        Opts {
            export_cap: Some(3),
            ..Opts::default()
        },
    )
    .await;
    let (auditor, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor]).await;
    let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    let ot = unique_object_type();
    let actor = new_id();
    let ok_spec = Spec {
        object_type: ot,
        ..Spec::base()
    };
    let failed_spec = Spec {
        object_type: ot,
        outcome: "failure",
        ..Spec::base()
    };
    seed(vec![
        body_of(actor, &ok_spec),
        body_of(actor, &ok_spec),
        body_of(actor, &ok_spec),
        body_of(actor, &failed_spec),
    ])
    .await;

    let over = f.get(&format!("{EXPORT}?object_type={ot}"), &t).await;
    assert_eq!(over.status, 422, "{}", over.body);
    assert_eq!(code(&over), "1001");
    assert!(
        !over.body.contains("occurred_at") && over.header("content-disposition").is_none(),
        "tidak ada berkas terpotong"
    );
    assert!(
        e12_payloads(auditor).await.is_empty(),
        "ekspor ditolak tidak mencatat E-12"
    );

    // Tepat di batas (3 baris) lolos dan jumlah baris tercatat.
    let ok = f
        .get(&format!("{EXPORT}?object_type={ot}&outcome=success"), &t)
        .await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    assert_eq!(parse_csv(&ok.body).len(), 1 + 3);
    let events = e12_payloads(auditor).await;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["after_values"]["row_count"], 3);
}

#[tokio::test]
async fn export_rejects_bad_filters_and_paging_parameters_and_shares_the_rate_limit() {
    // trace: US-1503 (filter sama dengan daftar), KEPUTUSAN-556 (batas laju dan konkurensi dipakai ulang)
    let _s = SERIAL.lock().await;
    let f = Fixture::build(
        true,
        Some(RateBudget {
            per_source: 3,
            global: 1000,
        }),
    )
    .await;
    let (auditor, sub) = new_admin(&f.pool, &[AdminSubRole::Auditor]).await;
    let t = common::token(&f.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub);
    // Parameter yang tidak dikenal (termasuk `cursor` dan `limit`, bukan bagian ekspor) ditolak sebelum
    // menyentuh anggaran laju.
    for bad in [
        "cursor=1.0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
        "limit=5",
        "tak_dikenal=1",
    ] {
        let r = f.get(&format!("{EXPORT}?{bad}"), &t).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(code(&r), "1001");
    }
    // Nilai filter salah ditolak seperti di daftar; tiap percobaan memakai anggaran akun (3).
    for bad in [
        "event_code=e_99",
        "subject_id=bukan-uuid",
        "occurred_from=kemarin",
    ] {
        let r = f.get(&format!("{EXPORT}?{bad}"), &t).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(code(&r), "1001");
    }
    assert!(e12_payloads(auditor).await.is_empty());
    // Ekspor, daftar, dan hak ekspor berbagi satu anggaran per akun.
    for p in [EXPORT, LIST, EXPORT_ACCESS] {
        let r = f.get(p, &t).await;
        assert_eq!(r.status, 429, "{p}");
        assert_eq!(code(&r), "1006");
    }
}

#[tokio::test]
async fn export_reads_across_pages_without_duplicates_or_missing_rows() {
    // trace: US-1503 (pembacaan bertahap keyset: tanpa duplikat dan tanpa baris hilang), TC-US-1503-1
    let _s = SERIAL.lock().await;
    // 7 baris dibaca 3 per query: halaman 3 + 3 + 1, dengan satu halaman pas batas.
    let f = Fixture::build_with(
        true,
        Opts {
            export_page: Some(3),
            ..Opts::default()
        },
    )
    .await;
    let t = f.auditor().await;
    let ot = unique_object_type();
    let spec = Spec {
        object_type: ot,
        ..Spec::base()
    };
    let actor = new_id();
    let ids = seed((0..7).map(|_| body_of(actor, &spec)).collect()).await;
    let r = f.get(&format!("{EXPORT}?object_type={ot}"), &t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let rows = parse_csv(&r.body);
    let id_col = rows[0].iter().position(|h| h == "event_id").unwrap();
    let got: Vec<String> = rows[1..].iter().map(|r| r[id_col].clone()).collect();
    assert_eq!(
        got,
        rev(ids),
        "urutan terbaru dulu, tanpa duplikat atau celah"
    );
}
