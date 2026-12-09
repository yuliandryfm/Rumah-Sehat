//! CR-051 P1 "Kelola peserta perusahaan: backend" (US-1918; T1: isolasi tenant ADR-028, data pribadi, migrasi
//! ADR-008): `GET`/`POST /v1/corporate/participants`, `GET`/`PUT /v1/corporate/participants/{corporate_participant_id}`,
//! dan `POST .../{corporate_participant_id}/delete` lewat proses `api` lengkap (router produksi, resolver akun dan
//! pembaca keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: peserta perusahaan lain `404` `3001` identik dengan yang tidak ada, juga untuk ubah dan hapus,
//! dan tidak bocor di daftar (US-1918 AC11); grup perusahaan lain/tidak ada `404`; validasi per field tanpa gema isi
//! (AC4) dan NIK ditolak (AC6); duplikat email/HP/nomor induk per perusahaan `409` `3126` tanpa data peserta lain,
//! perusahaan lain bukan duplikat (AC5); versi lama `409` `3127` (AC9); peserta terhapus hilang dari daftar dan detail,
//! datanya dapat dipakai lagi (AC10); kiriman ganda satu peserta, ID dipakai isian lain/perusahaan lain/peserta
//! terhapus `3006` (AC13); perusahaan Menunggu verifikasi/Ditolak `403`, Nonaktif `401`, tanpa token dan realm lain
//! `401` (AC12); event audit E-18/E-05/E-16 bertenant tanpa data pribadi (AC3, AC7, AC8, AC10).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const PARTICIPANTS: &str = "/v1/corporate/participants";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(8)
        .connect(url.expose())
        .await
        .unwrap()
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn insert_client(pool: &PgPool, status: &str, name: &str) -> Uuid {
    let id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        id,
        name,
        format!("NIB{}", random_hex(8)),
        format!("NPWP{}", random_hex(8)),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Subjek Keycloak HR realm `korporat` dengan keanggotaan di `client_id`.
async fn insert_hr(pool: &PgPool, client_id: Uuid, status: &str) -> String {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now())",
        account_id,
        subject,
        format!("{subject}@example.com"),
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        new_id(),
        account_id,
        client_id,
    )
    .execute(pool)
    .await
    .unwrap();
    subject
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::new(SystemClock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        addr,
        keys,
        app,
        relay,
    }
}

/// Satu perusahaan Aktif dengan HR aktif.
struct Company {
    client: Uuid,
    hr: String,
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    async fn get(&self, hr: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(hr)]).await
    }

    async fn send(&self, hr: &str, method: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, method, path, &[&self.bearer(hr)], body).await
    }

    async fn company(&self, tag: &str) -> Company {
        let client = insert_client(
            &self.app,
            "active",
            &format!("PT Peserta {tag} {}", random_hex(4)),
        )
        .await;
        let hr = insert_hr(&self.app, client, "active").await;
        Company { client, hr }
    }

    /// Tambah peserta; mengharapkan `201` dan mengembalikan `data`.
    async fn create(&self, hr: &str, body: &Value) -> Value {
        let r = self.send(hr, "POST", PARTICIPANTS, body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"].clone()
    }

    async fn events(&self, client: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id"#,
            client.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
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

fn ids(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["corporate_participant_id"].as_str().unwrap().to_string())
        .collect()
}

fn person(id: Uuid, name: &str, email: Option<&str>, phone: Option<&str>) -> Value {
    let mut v = json!({
        "corporate_participant_id": id.to_string(),
        "full_name": name,
        "birth_date": "1990-05-17",
    });
    if let Some(e) = email {
        v["email"] = json!(e);
    }
    if let Some(p) = phone {
        v["phone"] = json!(p);
    }
    v
}

fn detail_path(id: &str) -> String {
    format!("{PARTICIPANTS}/{id}")
}

fn delete_path(id: &str) -> String {
    format!("{PARTICIPANTS}/{id}/delete")
}

// trace: US-1918 AC1, AC3, AC7, AC8, AC10 (alur lengkap HR), KEPUTUSAN-1421 (E-18/E-05/E-16 tanpa nilai),
// KEPUTUSAN-1422 (kontak tersamar di daftar, no-store), ADR-003 (hapus lunak dengan alasan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_manages_participants_end_to_end_with_clean_audit() {
    let w = world().await;
    let a = w.company("Alur").await;
    let id = new_id();
    let mut body = person(
        id,
        "  Budi Santoso ",
        Some(" Budi.Santoso@Contoh.CO.ID "),
        Some("0812-3456 7788"),
    );
    body["employee_number"] = json!(" KRY-001 ");
    let created = w.create(&a.hr, &body).await;
    common::assert_sukses("POST", "/v1/corporate/participants");
    assert_eq!(created["corporate_participant_id"], id.to_string());
    assert_eq!(created["full_name"], "Budi Santoso");
    assert_eq!(created["email"], "budi.santoso@contoh.co.id");
    assert_eq!(created["phone"], "+6281234567788");
    assert_eq!(created["birth_date"], "1990-05-17");
    assert_eq!(created["employee_number"], "KRY-001");
    assert!(created["nik_last4"].is_null());
    assert_eq!(created["version"], 1);

    let list = w.get(&a.hr, PARTICIPANTS).await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert_eq!(list.header("cache-control"), Some("no-store"));
    common::assert_sukses("GET", "/v1/corporate/participants");
    let item = list.json()["data"]["items"][0].clone();
    assert_eq!(item["full_name"], "Budi Santoso");
    assert_eq!(item["email_masked"], "b***@contoh.co.id");
    assert_eq!(item["phone_masked"], "****7788");
    assert_eq!(item["employee_number"], "KRY-001");
    assert!(
        !list.body.contains("budi.santoso@") && !list.body.contains("81234567788"),
        "daftar tanpa kontak lengkap: {}",
        list.body
    );

    let d = w.get(&a.hr, &detail_path(&id.to_string())).await;
    assert_eq!(d.status, 200, "{}", d.body);
    assert_eq!(d.header("cache-control"), Some("no-store"));
    assert_eq!(d.json()["data"]["email"], "budi.santoso@contoh.co.id");
    common::assert_sukses(
        "GET",
        "/v1/corporate/participants/{corporate_participant_id}",
    );

    let mut upd = body.clone();
    upd.as_object_mut()
        .unwrap()
        .remove("corporate_participant_id");
    upd["version"] = json!(1);
    upd["email"] = Value::Null;
    upd["employee_number"] = json!("KRY-002");
    let u = w
        .send(&a.hr, "PUT", &detail_path(&id.to_string()), &upd)
        .await;
    assert_eq!(u.status, 200, "{}", u.body);
    assert_eq!(u.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "PUT",
        "/v1/corporate/participants/{corporate_participant_id}",
    );
    assert_eq!(u.json()["data"]["version"], 2);
    assert!(u.json()["data"]["email"].is_null());
    assert_eq!(u.json()["data"]["employee_number"], "KRY-002");

    // Tanpa perubahan data: versi tersimpan, tanpa penulisan dan tanpa event.
    upd["version"] = json!(2);
    let same = w
        .send(&a.hr, "PUT", &detail_path(&id.to_string()), &upd)
        .await;
    assert_eq!(same.status, 200, "{}", same.body);
    assert_eq!(same.json()["data"]["version"], 2);

    let reason = "Karyawan resign akhir bulan";
    let del = w
        .send(
            &a.hr,
            "POST",
            &delete_path(&id.to_string()),
            &json!({ "delete_reason": reason }),
        )
        .await;
    assert_eq!(del.status, 200, "{}", del.body);
    assert_eq!(del.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/v1/corporate/participants/{corporate_participant_id}/delete",
    );
    assert_eq!(
        del.json()["data"]["corporate_participant_id"],
        id.to_string()
    );
    assert!(del.json()["data"]["deleted_at"].is_string());

    // Terhapus: hilang dari daftar dan detail; ubah dan hapus ulang 404 (KU-04).
    assert!(ids(&w.get(&a.hr, PARTICIPANTS).await).is_empty());
    assert_eq!(
        w.get(&a.hr, &detail_path(&id.to_string())).await.status,
        404
    );
    upd["version"] = json!(3);
    assert_eq!(
        w.send(&a.hr, "PUT", &detail_path(&id.to_string()), &upd)
            .await
            .status,
        404
    );
    let again = w
        .send(
            &a.hr,
            "POST",
            &delete_path(&id.to_string()),
            &json!({ "delete_reason": reason }),
        )
        .await;
    assert_eq!(again.status, 404, "{}", again.body);
    // Data peserta terhapus dapat dipakai peserta baru (indeks unik parsial).
    let readd = person(new_id(), "Budi Santoso", None, Some("081234567788"));
    w.create(&a.hr, &readd).await;

    let deleted = sqlx::query!(
        r#"SELECT deleted_at IS NOT NULL AS "deleted!", delete_reason, deleted_by IS NOT NULL AS "by!"
           FROM app.corporate_participant WHERE id = $1"#,
        id
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(deleted.deleted && deleted.by);
    assert_eq!(deleted.delete_reason.as_deref(), Some(reason));

    let events = w.events(a.client).await;
    let actions: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "corporate_participant_created",
            "corporate_participant_opened",
            "corporate_participant_updated",
            "corporate_participant_deleted",
            "corporate_participant_created",
        ],
        "{events:?}"
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_18", "e_05", "e_16"],
        Some(&a.client.to_string()),
        &[
            "Budi",
            "Santoso",
            "budi.santoso",
            "contoh.co.id",
            "81234567788",
            "1990-05-17",
            "KRY-00",
            reason,
        ],
    );
    let changed = |e: &Value| -> Vec<String> {
        e["changed_fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(
        changed(&events[0]),
        [
            "full_name",
            "birth_date",
            "email",
            "phone",
            "employee_number"
        ]
    );
    assert_eq!(changed(&events[2]), ["email", "employee_number"]);
    assert_eq!(changed(&events[3]), ["deleted_at", "delete_reason"]);
    for e in &events {
        assert_eq!(e["object_type"], "corporate_participant");
        assert!(
            e["before_values"]
                .as_object()
                .is_none_or(|m| m.keys().all(|k| k == "deleted_at"))
        );
    }
    assert_eq!(events[1]["object_id"], id.to_string());
}

// trace: US-1918 AC4 (per field, tanpa gema isi, KU-01), AC6 (NIK ditolak, KEPUTUSAN-1428), KEPUTUSAN-1429,
// coding-standards §5.2 (ID dari klien UUIDv7), ADR-003 (alasan hapus wajib)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_input_is_rejected_per_field_without_echo() {
    let w = world().await;
    let a = w.company("Validasi").await;
    let mut bad = person(new_id(), "=Budi99", Some("bukan-email@"), Some("12345"));
    bad["birth_date"] = json!("2999-01-01");
    bad["employee_number"] = json!("KRY 001#");
    bad["nik"] = json!("3171000000000001");
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &bad).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(rc(&r), "1001");
    assert_eq!(
        field_codes(&r),
        [
            ("full_name".into(), "invalid_format".into()),
            ("email".into(), "invalid_format".into()),
            ("phone".into(), "invalid_format".into()),
            ("birth_date".into(), "out_of_range".into()),
            ("employee_number".into(), "invalid_format".into()),
            ("nik".into(), "not_accepted".into()),
        ]
    );
    for raw in ["Budi99", "bukan-email", "KRY 001", "3171000000000001"] {
        assert!(!r.body.contains(raw), "menggemakan {raw}: {}", r.body);
    }

    // Kontak kosong, tanggal > 120 tahun, ID bukan UUIDv7, field tak dikenal.
    let mut no_contact = person(new_id(), "Budi", Some("  "), None);
    no_contact["birth_date"] = json!("1800-01-01");
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &no_contact).await;
    assert_eq!(
        field_codes(&r),
        [
            ("contact".into(), "required".into()),
            ("birth_date".into(), "out_of_range".into())
        ]
    );
    let mut v4 = person(new_id(), "Budi", Some("budi@contoh.co.id"), None);
    v4["corporate_participant_id"] = json!("00000000-0000-4000-8000-000000000000");
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &v4).await;
    assert_eq!(
        field_codes(&r),
        [("corporate_participant_id".into(), "invalid_format".into())]
    );
    let mut unknown = person(new_id(), "Budi", Some("budi@contoh.co.id"), None);
    unknown["status"] = json!("x");
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &unknown).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(field_codes(&r), [("$".into(), "invalid_format".into())]);

    // Ubah dan hapus: validasi sesudah kepemilikan; NIK ditolak juga saat ubah.
    let p = w
        .create(
            &a.hr,
            &person(new_id(), "Sari", Some("sari@contoh.co.id"), None),
        )
        .await;
    let pid = p["corporate_participant_id"].as_str().unwrap().to_string();
    let r = w
        .send(
            &a.hr,
            "PUT",
            &detail_path(&pid),
            &json!({"version": 1, "full_name": "Sari", "email": "sari@contoh.co.id",
                    "birth_date": "1990-05-17", "nik": "3171000000000001"}),
        )
        .await;
    assert_eq!(field_codes(&r), [("nik".into(), "not_accepted".into())]);
    for reason in ["", "   ", "baris\nbaru", &"a".repeat(501)] {
        let r = w
            .send(
                &a.hr,
                "POST",
                &delete_path(&pid),
                &json!({ "delete_reason": reason }),
            )
            .await;
        assert_eq!(r.status, 422, "{reason:?}: {}", r.body);
        assert_eq!(field_codes(&r)[0].0, "delete_reason");
    }
    assert_eq!(w.get(&a.hr, &detail_path(&pid)).await.status, 200);

    // Parameter daftar.
    for bad in [
        format!("{PARTICIPANTS}?limit=0"),
        format!("{PARTICIPANTS}?limit=101"),
        format!("{PARTICIPANTS}?cursor=bukan-kursor"),
        format!("{PARTICIPANTS}?cursor={}", new_id()),
        format!("{PARTICIPANTS}?q={}", "a".repeat(101)),
        format!("{PARTICIPANTS}?group_id={}&ungrouped=true", new_id()),
        format!("{PARTICIPANTS}?group_id=bukan-uuid"),
        format!("{PARTICIPANTS}?corporate_client_id={}", a.client),
    ] {
        let r = w.get(&a.hr, &bad).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{bad}");
    }
}

// trace: US-1918 AC5 (duplikat per field 409 tanpa data peserta lain, perusahaan lain bukan duplikat), KEPUTUSAN-1420
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn duplicates_are_rejected_within_a_company_only() {
    let w = world().await;
    let a = w.company("Ganda").await;
    let b = w.company("GandaLain").await;
    let mut first = person(
        new_id(),
        "Rina Wati",
        Some("rina@contoh.co.id"),
        Some("+6281300000001"),
    );
    first["employee_number"] = json!("EMP-7");
    let first = w.create(&a.hr, &first).await;
    let first_id = first["corporate_participant_id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut dup = person(
        new_id(),
        "Orang Lain",
        Some("RINA@contoh.co.id"),
        Some("081300000001"),
    );
    dup["employee_number"] = json!("emp-7");
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &dup).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3126");
    assert_eq!(
        field_codes(&r),
        [
            ("email".into(), "duplicate".into()),
            ("phone".into(), "duplicate".into()),
            ("employee_number".into(), "duplicate".into()),
        ]
    );
    assert!(!r.body.contains(&first_id) && !r.body.contains("Rina"));
    common::assert_gagal("POST", "/v1/corporate/participants");

    // Perusahaan lain dengan data sama: bukan duplikat.
    w.create(&b.hr, &dup).await;

    // Ubah ke data peserta lain = duplikat; ubah peserta itu sendiri dengan datanya = bukan duplikat.
    let second = w
        .create(
            &a.hr,
            &person(new_id(), "Dodi", Some("dodi@contoh.co.id"), None),
        )
        .await;
    let sid = second["corporate_participant_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .send(
            &a.hr,
            "PUT",
            &detail_path(&sid),
            &json!({"version": 1, "full_name": "Dodi", "phone": "081300000001", "birth_date": "1990-05-17"}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(field_codes(&r), [("phone".into(), "duplicate".into())]);
    let r = w
        .send(
            &a.hr,
            "PUT",
            &detail_path(&first_id),
            &json!({"version": 1, "full_name": "Rina W", "email": "rina@contoh.co.id",
                    "phone": "+6281300000001", "employee_number": "EMP-7", "birth_date": "1990-05-17"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_participant WHERE corporate_client_id = $1"#,
        a.client
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 2);
}

// trace: US-1918 AC9 (versi lama 409, muat ulang), KEPUTUSAN-1426, KEPUTUSAN-1450
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_version_is_rejected_without_effect() {
    let w = world().await;
    let a = w.company("Versi").await;
    let p = w
        .create(
            &a.hr,
            &person(new_id(), "Tono", Some("tono@contoh.co.id"), None),
        )
        .await;
    let path = detail_path(p["corporate_participant_id"].as_str().unwrap());
    let edit = |name: &str| json!({"version": 1, "full_name": name, "email": "tono@contoh.co.id", "birth_date": "1990-05-17"});
    assert_eq!(
        w.send(&a.hr, "PUT", &path, &edit("Tono Satu")).await.status,
        200
    );
    let before = w.events(a.client).await.len();
    let r = w.send(&a.hr, "PUT", &path, &edit("Tono Dua")).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3127");
    common::assert_gagal(
        "PUT",
        "/v1/corporate/participants/{corporate_participant_id}",
    );
    assert_eq!(w.events(a.client).await.len(), before, "tanpa event");
    let d = w.get(&a.hr, &path).await;
    assert_eq!(d.json()["data"]["full_name"], "Tono Satu");
    assert_eq!(d.json()["data"]["version"], 2);
}

// trace: US-1918 AC13 (kiriman ganda satu peserta), KU-05, coding-standards §5.2
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn create_is_idempotent_on_client_id() {
    let w = world().await;
    let a = w.company("Idem").await;
    let b = w.company("IdemLain").await;
    let id = new_id();
    let body = person(id, "Wati", Some("wati@contoh.co.id"), None);
    w.create(&a.hr, &body).await;
    let again = w.send(&a.hr, "POST", PARTICIPANTS, &body).await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(
        again.json()["data"]["corporate_participant_id"],
        id.to_string()
    );
    // Bentuk normal sama = ulangan juga.
    let spaced = person(id, " Wati ", Some("WATI@contoh.co.id"), None);
    assert_eq!(
        w.send(&a.hr, "POST", PARTICIPANTS, &spaced).await.status,
        200
    );
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_participant WHERE corporate_client_id = $1"#,
        a.client
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 1);
    let created = w
        .events(a.client)
        .await
        .iter()
        .filter(|e| e["action_name"] == "corporate_participant_created")
        .count();
    assert_eq!(created, 1);

    // ID sama dengan isian berbeda, ID milik perusahaan lain, ID peserta terhapus: 3006 tanpa isi.
    let other = person(id, "Wati Lain", Some("wati@contoh.co.id"), None);
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &other).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3006");
    let r = w
        .send(
            &b.hr,
            "POST",
            PARTICIPANTS,
            &person(id, "Wati", Some("wati@contoh.co.id"), None),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3006");
    assert!(!r.body.contains("Wati") && !r.body.contains(&a.client.to_string()));
    let gone = new_id();
    let gone_body = person(gone, "Hilang", Some("hilang@contoh.co.id"), None);
    w.create(&a.hr, &gone_body).await;
    w.send(
        &a.hr,
        "POST",
        &delete_path(&gone.to_string()),
        &json!({"delete_reason": "Uji"}),
    )
    .await;
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &gone_body).await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3006");
}

// trace: US-1918 AC11, US-1904 AC3, KU-03, ADR-028 butir 1 (isolasi tenant; negatif T1)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_company_participant_is_not_found_and_not_leaked() {
    let w = world().await;
    let a = w.company("Penyerang").await;
    let b = w.company("Korban").await;
    let mine = w
        .create(
            &a.hr,
            &person(new_id(), "Ani", Some("ani@contoh.co.id"), None),
        )
        .await;
    let theirs = w
        .create(
            &b.hr,
            &person(
                new_id(),
                "Rahasia Korban",
                Some("rahasia@korban.co.id"),
                None,
            ),
        )
        .await;
    let theirs_id = theirs["corporate_participant_id"]
        .as_str()
        .unwrap()
        .to_string();

    let foreign = w.get(&a.hr, &detail_path(&theirs_id)).await;
    let unknown = w.get(&a.hr, &detail_path(&new_id().to_string())).await;
    let malformed = w.get(&a.hr, &detail_path("bukan-uuid")).await;
    for (label, r) in [
        ("milik B", &foreign),
        ("tidak ada", &unknown),
        ("bukan UUID", &malformed),
    ] {
        assert_eq!(r.status, 404, "{label}: {}", r.body);
        assert_eq!(rc(r), "3001", "{label}");
    }
    assert_eq!(foreign.body, unknown.body, "tidak dapat dibedakan");
    let edit = json!({"version": 1, "full_name": "Diubah A", "email": "a@contoh.co.id", "birth_date": "1990-05-17"});
    let r = w.send(&a.hr, "PUT", &detail_path(&theirs_id), &edit).await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .send(
            &a.hr,
            "POST",
            &delete_path(&theirs_id),
            &json!({"delete_reason": "Serang"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/participants/{corporate_participant_id}/delete",
    );
    // Grup (perusahaan lain atau tidak ada; grup menyusul P3) = 404.
    let r = w
        .get(&a.hr, &format!("{PARTICIPANTS}?group_id={}", new_id()))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    let list = w.get(&a.hr, PARTICIPANTS).await;
    assert_eq!(
        ids(&list),
        [mine["corporate_participant_id"].as_str().unwrap()]
    );
    assert!(!list.body.contains("Rahasia") && !list.body.contains(&theirs_id));
    let search = w.get(&a.hr, &format!("{PARTICIPANTS}?q=rahasia")).await;
    assert!(ids(&search).is_empty());
    // B tidak berubah dan tetap dapat membuka pesertanya; tanpa event di perusahaan B dari percobaan A.
    let own = w.get(&b.hr, &detail_path(&theirs_id)).await;
    assert_eq!(own.status, 200, "{}", own.body);
    assert_eq!(own.json()["data"]["full_name"], "Rahasia Korban");
    assert_eq!(own.json()["data"]["version"], 1);
    let b_actions: Vec<String> = w
        .events(b.client)
        .await
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        b_actions,
        [
            "corporate_participant_created",
            "corporate_participant_opened"
        ]
    );
}

// trace: US-1918 AC12 (perusahaan tidak Aktif seperti US-1905 AC4), ADR-011, ADR-027, coding-standards §7.3
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_wrong_realm_and_inactive_callers_are_rejected() {
    let w = world().await;
    let a = w.company("Sah").await;
    let p = w
        .create(
            &a.hr,
            &person(new_id(), "Joko", Some("joko@contoh.co.id"), None),
        )
        .await;
    let detail = detail_path(p["corporate_participant_id"].as_str().unwrap());
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, "uji-admin")
    );
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "uji-pasien")
    );
    for path in [PARTICIPANTS, detail.as_str()] {
        for extra in [vec![], vec![admin.as_str()], vec![pasien.as_str()]] {
            let r = common::request(w.addr, "GET", path, &extra).await;
            assert_eq!(r.status, 401, "{path}: {}", r.body);
            assert!(!r.body.contains("Joko"));
        }
    }
    for (status, expected, label) in [
        ("pending_verification", 403, "Menunggu verifikasi"),
        ("rejected", 403, "Ditolak"),
        ("inactive", 401, "Nonaktif"),
    ] {
        let client = insert_client(&w.app, status, &format!("PT {label} {}", random_hex(3))).await;
        let hr = insert_hr(&w.app, client, "active").await;
        let r = w.get(&hr, PARTICIPANTS).await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        let r = w
            .send(
                &hr,
                "POST",
                PARTICIPANTS,
                &person(new_id(), "Joko", Some("joko2@contoh.co.id"), None),
            )
            .await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        let n: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_participant WHERE corporate_client_id = $1"#,
            client
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(n, 0, "{label}");
    }
}

// trace: US-1918 AC1 (urut nama, halaman 20 maks 100, halaman berikutnya), AC2 (cari nama/email/HP/nomor induk;
// "Tanpa grup"), KEPUTUSAN-1422 (NIK tidak dapat dicari)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_searches_and_pages_in_name_order() {
    let w = world().await;
    let a = w.company("Cari").await;
    let mut made = Vec::new();
    for (name, email, phone, emp) in [
        (
            "citra Lestari",
            Some("citra@contoh.co.id"),
            None,
            Some("IT-20"),
        ),
        ("Ahmad Fauzi", None, Some("081277770001"), None),
        ("Bayu Pratama", Some("bayu@lain.co.id"), None, Some("IT_20")),
    ] {
        let mut b = person(new_id(), name, email, phone);
        if let Some(e) = emp {
            b["employee_number"] = json!(e);
        }
        made.push(
            w.create(&a.hr, &b).await["corporate_participant_id"]
                .as_str()
                .unwrap()
                .to_string(),
        );
    }
    let names = |r: &Resp| -> Vec<String> {
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["full_name"].as_str().unwrap().to_string())
            .collect()
    };
    let page1 = w.get(&a.hr, &format!("{PARTICIPANTS}?limit=2")).await;
    assert_eq!(names(&page1), ["Ahmad Fauzi", "Bayu Pratama"]);
    assert_eq!(page1.json()["data"]["has_more"], true);
    let cursor = page1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let page2 = w
        .get(&a.hr, &format!("{PARTICIPANTS}?limit=2&cursor={cursor}"))
        .await;
    assert_eq!(names(&page2), ["citra Lestari"]);
    assert_eq!(page2.json()["data"]["has_more"], false);
    assert!(page2.json()["data"]["next_cursor"].is_null());

    for (q, expected) in [
        ("LESTARI", vec!["citra Lestari"]),
        ("lain.co", vec!["Bayu Pratama"]),
        ("0812-7777", vec!["Ahmad Fauzi"]),
        ("62812777", vec!["Ahmad Fauzi"]),
        ("it-2", vec!["citra Lestari"]),
        // `_` dan `%` di-escape: hanya cocok harfiah (tanpa escape, `T_2` cocok juga dengan `IT-20`).
        ("T_2", vec!["Bayu Pratama"]),
        ("%25", vec![]),
        ("tidak-ada", vec![]),
    ] {
        let r = w.get(&a.hr, &format!("{PARTICIPANTS}?q={q}")).await;
        assert_eq!(r.status, 200, "{q}: {}", r.body);
        assert_eq!(names(&r), expected, "q={q}");
    }
    let r = w
        .get(&a.hr, &format!("{PARTICIPANTS}?ungrouped=true"))
        .await;
    assert_eq!(names(&r).len(), 3);
}

impl World {
    /// Satu pesanan perusahaan `client` berstatus `status` dengan snapshot `participants` (fixture langsung ke tabel;
    /// versi 1 Menunggu pembayaran, bila `status` lain ditambah satu peristiwa versi 2 oleh sistem).
    async fn order_with(&self, client: Uuid, status: &str, participants: &[&str]) -> Uuid {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Hitung {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
            st,
            format!("lab_{}", random_hex(4)),
            format!("Paket Lab Hitung {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
            offer,
            partner,
            st,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order (id, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, 'partner_site', $5)",
            order,
            client,
            offer,
            partner,
            i32::try_from(participants.len()).unwrap(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'system', $3)",
            new_id(),
            order,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
            order,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        if status != "awaiting_payment" {
            sqlx::query!(
                "INSERT INTO app.corporate_order_status_event \
                     (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id) \
                 VALUES ($1, $2, 2, 'awaiting_payment', $3, 'system', $4)",
                new_id(),
                order,
                status,
                new_id(),
            )
            .execute(&self.app)
            .await
            .unwrap();
            sqlx::query!(
                "UPDATE app.corporate_order_state SET status = $2, version = 2 WHERE corporate_order_id = $1",
                order,
                status,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        for p in participants {
            let p: Uuid = p.parse().unwrap();
            sqlx::query!(
                "INSERT INTO app.corporate_order_participant \
                     (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) \
                 SELECT $1, $2, $3, p.id, p.full_name, p.email, p.birth_date \
                   FROM app.corporate_participant p WHERE p.id = $4",
                new_id(),
                order,
                client,
                p,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        order
    }
}

// trace: US-1918 AC10 (dialog hapus menyebut jumlah pesanan aktif yang memuat peserta; pesanan tidak berubah,
// KEPUTUSAN-1426), KEPUTUSAN-1611 (aktif = Menunggu pembayaran, Lunas-menunggu jadwal, Terjadwal), AC11 (isolasi
// tenant), ADR-004 (snapshot tidak berubah oleh hapus)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detail_counts_only_active_orders_of_own_company_and_delete_leaves_snapshots() {
    let w = world().await;
    let a = w.company("Hitung A").await;
    let b = w.company("Hitung B").await;
    let (p, q) = (new_id(), new_id());
    w.create(
        &a.hr,
        &person(p, "Hitung Satu", Some("h1@contoh.co.id"), None),
    )
    .await;
    w.create(
        &a.hr,
        &person(q, "Hitung Dua", Some("h2@contoh.co.id"), None),
    )
    .await;
    let pq = [p.to_string(), q.to_string()];
    let pq_refs = [pq[0].as_str(), pq[1].as_str()];
    let count = |r: &Resp| r.json()["data"]["active_order_count"].as_i64().unwrap();

    // Belum ada pesanan: nol.
    let r = w.get(&a.hr, &detail_path(&p.to_string())).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(count(&r), 0);

    // P ada di lima pesanan (tiga aktif, dua selesai/batal); Q hanya di satu aktif; B punya pesanan sendiri.
    for (status, who) in [
        ("awaiting_payment", &pq_refs[..1]),
        ("paid_awaiting_schedule", &pq_refs[..]),
        ("scheduled", &pq_refs[..1]),
        ("completed", &pq_refs[..1]),
        ("cancelled", &pq_refs[..1]),
    ] {
        w.order_with(a.client, status, who).await;
    }
    let pb = new_id();
    w.create(
        &b.hr,
        &person(pb, "Hitung Lain", Some("h3@contoh.co.id"), None),
    )
    .await;
    w.order_with(b.client, "scheduled", &[pb.to_string().as_str()])
        .await;

    let r = w.get(&a.hr, &detail_path(&p.to_string())).await;
    assert_eq!(count(&r), 3, "{}", r.body);
    let r = w.get(&a.hr, &detail_path(&q.to_string())).await;
    assert_eq!(count(&r), 1, "{}", r.body);

    // Isolasi: HR A tidak dapat membaca peserta B (404), jadi hitungan B tidak bocor.
    let r = w.get(&a.hr, &detail_path(&pb.to_string())).await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert!(!r.body.contains("active_order_count"), "{}", r.body);

    // Hapus peserta tidak mengubah snapshot maupun status pesanan.
    let snapshots = || async {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_order_participant WHERE corporate_participant_id = $1"#,
            p,
        )
        .fetch_one(&w.app)
        .await
        .unwrap()
    };
    assert_eq!(snapshots().await, 5);
    let r = w
        .send(
            &a.hr,
            "POST",
            &delete_path(&p.to_string()),
            &json!({"delete_reason": "Pindah perusahaan"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(snapshots().await, 5);
    let active = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_order_state s
           JOIN app.corporate_order_participant cp ON cp.corporate_order_id = s.corporate_order_id
           WHERE cp.corporate_participant_id = $1 AND s.status IN ('awaiting_payment','paid_awaiting_schedule','scheduled')"#,
        p,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(active, 3);
}
