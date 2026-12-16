//! CR-051 P5 "Impor peserta ke daftar peserta perusahaan: backend" (US-1907 slice 2; T1: impor data peserta, isolasi
//! tenant ADR-028, migrasi ADR-008): `POST /v1/corporate/participant-import-previews` dan
//! `POST /v1/corporate/participant-imports` lewat proses `api` lengkap terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis.
//!
//! Negatif yang dicakup: grup tujuan perusahaan lain, terhapus, atau tidak ada `404` sebelum berkas diproses dan tanpa
//! efek (AC8, AC14); jenis media salah, wadah OLE (XLS lama), ZIP bukan XLSX `415`; XLSX rusak, bermakro, zip bomb,
//! DTD `422` (AC11); berkas lebih dari 2 MiB `413`; bukan UTF-8, kutip
//! rusak, header tidak dikenali, tanpa baris, lebih dari 2.000 baris `422` seluruh berkas (AC3); baris galat dan ganda
//! (dalam berkas dan terhadap peserta tersimpan, termasuk satu baris yang menunjuk dua peserta) tidak diimpor (AC4,
//! AC5, KEPUTUSAN-1433); sel berawalan rumus ditolak dan tidak pernah digemakan (AC6, AC12); pratinjau basi atau sidik
//! palsu `409` `3132` tanpa efek; kiriman ulang `200` tanpa event baru, ID sama dengan berkas lain `409` `3006`,
//! konfirmasi bersamaan dengan ID sama hanya satu yang menulis (KU-05); impor tanpa perubahan `422`; perusahaan tidak
//! Aktif `403`/`401`; audit E-18 bertenant tanpa isi baris (AC2).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

const PREVIEWS: &str = "/v1/corporate/participant-import-previews";
const IMPORTS: &str = "/v1/corporate/participant-imports";
const PARTICIPANTS: &str = "/v1/corporate/participants";
const GROUPS: &str = "/v1/corporate/participant-groups";
const HEAD: &str = "nama,email,nomor_hp,tanggal_lahir,nomor_induk_karyawan\r\n";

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
    sqlx::query(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
    )
    .bind(id)
    .bind(name)
    .bind(format!("NIB{}", random_hex(8)))
    .bind(format!("NPWP{}", random_hex(8)))
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn insert_hr(pool: &PgPool, client_id: Uuid) -> String {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
    )
    .bind(account_id)
    .bind(&subject)
    .bind(format!("{subject}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
    )
    .bind(new_id())
    .bind(account_id)
    .bind(client_id)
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

    async fn company(&self, tag: &str) -> Company {
        let client = insert_client(
            &self.app,
            "active",
            &format!("PT Impor {tag} {}", random_hex(4)),
        )
        .await;
        let hr = insert_hr(&self.app, client).await;
        Company { client, hr }
    }

    async fn csv(&self, hr: &str, path: &str, bytes: &[u8]) -> Resp {
        self.raw(hr, path, "text/csv; charset=utf-8", bytes).await
    }

    async fn raw(&self, hr: &str, path: &str, content_type: &str, bytes: &[u8]) -> Resp {
        let ct = format!("Content-Type: {content_type}");
        common::request_with_body(
            self.addr,
            "POST",
            path,
            &[&self.bearer(hr), &ct],
            Some(bytes),
        )
        .await
    }

    async fn send(&self, hr: &str, method: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, method, path, &[&self.bearer(hr)], body).await
    }

    async fn group(&self, hr: &str, name: &str) -> String {
        let r = self
            .send(
                hr,
                "POST",
                GROUPS,
                &json!({"corporate_participant_group_id": new_id().to_string(), "name": name}),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["corporate_participant_group_id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn participant(&self, hr: &str, name: &str, email: &str) -> String {
        let r = self
            .send(
                hr,
                "POST",
                PARTICIPANTS,
                &json!({
                    "corporate_participant_id": new_id().to_string(),
                    "full_name": name,
                    "email": email,
                    "birth_date": "1990-05-17",
                }),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["corporate_participant_id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn events(&self, client: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(client.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn count(&self, sql: &'static str, client: Uuid) -> i64 {
        sqlx::query_scalar::<_, i64>(sql)
            .bind(client)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn participants(&self, client: Uuid) -> i64 {
        self.count(
            "SELECT count(*) FROM app.corporate_participant WHERE corporate_client_id = $1 AND deleted_at IS NULL",
            client,
        )
        .await
    }

    async fn batches(&self, client: Uuid) -> i64 {
        self.count(
            "SELECT count(*) FROM app.participant_import_batch WHERE corporate_client_id = $1",
            client,
        )
        .await
    }

    async fn members(&self, group: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM app.corporate_participant_group_member \
             WHERE corporate_participant_group_id = $1 AND deleted_at IS NULL",
        )
        .bind(Uuid::parse_str(group).unwrap())
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Pratinjau yang diharapkan `200`; mengembalikan `data`.
    async fn preview(&self, hr: &str, group: Option<&str>, bytes: &[u8]) -> Value {
        let r = self.csv(hr, &preview_path(group), bytes).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"].clone()
    }
}

fn preview_path(group: Option<&str>) -> String {
    match group {
        Some(g) => format!("{PREVIEWS}?participant_group_id={g}"),
        None => PREVIEWS.to_string(),
    }
}

fn confirm_path(id: &str, version: &str, group: Option<&str>) -> String {
    let mut p = format!("{IMPORTS}?participant_import_id={id}&preview_version={version}");
    if let Some(g) = group {
        p.push_str(&format!("&participant_group_id={g}"));
    }
    p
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

fn statuses(preview: &Value) -> Vec<String> {
    preview["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["status"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-1907 AC1, AC2, AC5 (CR-051), AC10, AC14, AC15; KEPUTUSAN-1431, KEPUTUSAN-1433 (cocok peserta tersimpan,
// data tidak ditimpa, dimasukkan ke grup); KU-05 (kiriman ulang); audit E-18 tanpa isi baris
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_imports_csv_into_master_list_and_group_with_clean_audit() {
    let w = world().await;
    let a = w.company("Alur").await;
    let group = w.group(&a.hr, "Divisi Gudang").await;
    let ani = w
        .participant(&a.hr, "Ani Lestari", "ani.lestari@contoh.co.id")
        .await;
    let before_events = w.events(a.client).await.len();

    // BOM UTF-8, pemisah titik koma, kolom NIK dan kolom lain di luar skema, tanggal ISO.
    let csv = "\u{FEFF}nama;email;nomor_hp;tanggal_lahir;nomor_induk_karyawan;nik;catatan\r\n\
               Budi Santoso;budi.santoso@contoh.co.id;0812-3456-7788;1988-03-14;KRY-002;3200000000000001;x\r\n\
               Ani L.;ANI.LESTARI@contoh.co.id;;1990-05-17;;;\r\n\
               Citra;bukan-email;;1991-01-01;;;\r\n\
               Dewi Anggraini;dewi@contoh.co.id;081234567788;1992-02-02;;;\r\n\
               ;;;;;;\r\n";
    let p = w.preview(&a.hr, Some(&group), csv.as_bytes()).await;
    assert_eq!(statuses(&p), ["new", "matched", "invalid", "duplicate"]);
    assert_eq!(p["counts"]["row_count"], 4);
    assert_eq!(p["counts"]["new_count"], 1);
    assert_eq!(p["counts"]["matched_count"], 1);
    assert_eq!(p["counts"]["added_to_group_count"], 2);
    assert_eq!(p["counts"]["invalid_count"], 1);
    assert_eq!(p["counts"]["duplicate_count"], 1);
    assert_eq!(p["discarded_columns"], json!([6, 7]));
    assert_eq!(p["nik_column_discarded"], true);
    let rows = p["rows"].as_array().unwrap();
    assert_eq!(rows[0]["row_number"], 2);
    assert_eq!(rows[0]["full_name"], "Budi Santoso");
    assert_eq!(rows[0]["email_masked"], "b***@contoh.co.id");
    assert_eq!(rows[0]["phone_masked"], "****7788");
    assert_eq!(rows[0]["employee_number"], "KRY-002");
    assert_eq!(rows[1]["corporate_participant_id"], ani.as_str());
    assert_eq!(rows[1]["already_in_group"], false);
    assert_eq!(rows[1]["differing_fields"], json!(["full_name"]));
    assert_eq!(
        rows[2]["issues"],
        json!([{"field": "email", "code": "invalid_format", "first_row": null}])
    );
    assert_eq!(
        rows[3]["issues"],
        json!([{"field": "phone", "code": "duplicate", "first_row": 2}])
    );
    let body = serde_json::to_string(&p).unwrap();
    assert!(
        !body.contains("bukan-email")
            && !body.contains("3200000000000001")
            && !body.contains("budi.santoso@")
    );
    // Pratinjau tidak menyimpan apa pun.
    assert_eq!(w.participants(a.client).await, 1);
    assert_eq!(w.batches(a.client).await, 0);
    assert_eq!(w.members(&group).await, 0);
    assert_eq!(w.events(a.client).await.len(), before_events);

    let version = p["preview_version"].as_str().unwrap().to_string();
    let id = new_id().to_string();
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&id, &version, Some(&group)),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/v1/corporate/participant-import-previews");
    common::assert_sukses("POST", "/v1/corporate/participant-imports");
    let d = r.json()["data"].clone();
    assert_eq!(d["participant_import_id"], id.as_str());
    assert_eq!(d["participant_group_id"], group.as_str());
    assert_eq!(d["counts"]["new_count"], 1);
    assert_eq!(d["counts"]["added_to_group_count"], 2);
    assert_eq!(w.participants(a.client).await, 2);
    assert_eq!(w.members(&group).await, 2);
    // Data tersimpan Ani tidak ditimpa (nama di berkas berbeda).
    let ani_name: String =
        sqlx::query_scalar("SELECT full_name FROM app.corporate_participant WHERE id = $1")
            .bind(Uuid::parse_str(&ani).unwrap())
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(ani_name, "Ani Lestari");
    let budi: (String, Option<String>, Option<String>) = sqlx::query_as(
        "SELECT email, phone, employee_number FROM app.corporate_participant \
         WHERE corporate_client_id = $1 AND full_name = 'Budi Santoso'",
    )
    .bind(a.client)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        budi,
        (
            "budi.santoso@contoh.co.id".to_string(),
            Some("+6281234567788".to_string()),
            Some("KRY-002".to_string())
        )
    );
    let batch: (i32, i32, i32, i32, i32, i32) = sqlx::query_as(
        "SELECT row_count, created_count, matched_count, added_to_group_count, invalid_count, duplicate_count \
         FROM app.participant_import_batch WHERE id = $1",
    )
    .bind(Uuid::parse_str(&id).unwrap())
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(batch, (4, 1, 1, 2, 1, 1));

    let events = w.events(a.client).await;
    let new_events = &events[before_events..];
    let actions: Vec<&str> = new_events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "participant_import_confirmed",
            "corporate_participant_group_members_added",
            "corporate_participant_created"
        ]
    );
    audit_support::assert_corporate_events_clean(
        new_events,
        &["e_18"],
        Some(&a.client.hyphenated().to_string()),
        &[
            "Budi",
            "Santoso",
            "budi.santoso",
            "6281234567788",
            "KRY-002",
            "Ani L.",
            "Dewi",
            "Citra",
        ],
    );
    let confirmed = &new_events[0];
    assert_eq!(confirmed["object_type"], "participant_import_batch");
    assert_eq!(confirmed["object_id"], id.as_str());
    let created = &new_events[2];
    assert_eq!(created["object_type"], "corporate_participant");
    assert_eq!(
        created["subjects"],
        json!([{"subject_id": created["object_id"], "subject_kind": "corporate_participant"}])
    );
    // Event grup tidak memuat ID peserta.
    let members = new_events[1].to_string();
    assert!(!members.contains(&ani) && !members.contains(created["object_id"].as_str().unwrap()));

    // Kiriman ulang: hasil yang sama, tanpa efek dan tanpa event.
    let again = w
        .csv(
            &a.hr,
            &confirm_path(&id, &version, Some(&group)),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(again.json()["data"]["counts"], d["counts"]);
    assert_eq!(w.participants(a.client).await, 2);
    assert_eq!(w.events(a.client).await.len(), events.len());
    // ID sama, berkas atau grup berbeda: 3006.
    let other = w
        .csv(
            &a.hr,
            &confirm_path(&id, &version, Some(&group)),
            format!("{csv}Eka;eka@contoh.co.id;;1990-01-01;;;\r\n").as_bytes(),
        )
        .await;
    assert_eq!(
        (other.status, rc(&other)),
        (409, "3006".into()),
        "{}",
        other.body
    );
    let other = w
        .csv(&a.hr, &confirm_path(&id, &version, None), csv.as_bytes())
        .await;
    assert_eq!(
        (other.status, rc(&other)),
        (409, "3006".into()),
        "{}",
        other.body
    );

    // Unggah ulang berkas yang sama sesudah impor: semua baris sah kini "sudah terdaftar" dan sudah di grup.
    let p2 = w.preview(&a.hr, Some(&group), csv.as_bytes()).await;
    assert_eq!(
        statuses(&p2),
        ["matched", "matched", "invalid", "duplicate"]
    );
    assert_eq!(p2["counts"]["added_to_group_count"], 0);
    assert_eq!(p2["rows"][0]["already_in_group"], true);
    let r = w
        .csv(
            &a.hr,
            &confirm_path(
                &new_id().to_string(),
                p2["preview_version"].as_str().unwrap(),
                Some(&group),
            ),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [("file".to_string(), "nothing_to_import".to_string())]
    );
}

// trace: US-1907 AC8, AC14 (CR-051): grup tujuan perusahaan lain, terhapus, tidak ada = 404 sebelum berkas diproses;
// KU-03, KU-04; isolasi pencocokan (peserta perusahaan lain dengan email sama bukan padanan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_deleted_or_unknown_target_group_is_not_found_without_effect() {
    let w = world().await;
    let a = w.company("A").await;
    let b = w.company("B").await;
    let b_group = w.group(&b.hr, "Grup B").await;
    let _b_person = w.participant(&b.hr, "Orang B", "sama@contoh.co.id").await;
    let csv = format!("{HEAD}Orang A,sama@contoh.co.id,,1990-01-01,\r\n");

    for path in [
        preview_path(Some(&b_group)),
        confirm_path(&new_id().to_string(), &"0".repeat(64), Some(&b_group)),
    ] {
        let r = w.csv(&a.hr, &path, csv.as_bytes()).await;
        assert_eq!(
            (r.status, rc(&r)),
            (404, "3001".into()),
            "{path}: {}",
            r.body
        );
        // Badan rusak pun tetap 404 lebih dulu (grup diperiksa sebelum berkas).
        let r = w.csv(&a.hr, &path, b"\xff\xfe").await;
        assert_eq!(r.status, 404, "{}", r.body);
    }
    common::assert_gagal("POST", "/v1/corporate/participant-import-previews");
    common::assert_gagal("POST", "/v1/corporate/participant-imports");
    let unknown = new_id().to_string();
    let r = w
        .csv(&a.hr, &preview_path(Some(&unknown)), csv.as_bytes())
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .csv(&a.hr, &preview_path(Some("bukan-uuid")), csv.as_bytes())
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [(
            "participant_group_id".to_string(),
            "invalid_format".to_string()
        )]
    );
    // Parameter tak dikenal (misalnya ID perusahaan) ditolak.
    let r = w
        .csv(
            &a.hr,
            &format!("{PREVIEWS}?corporate_client_id={}", b.client),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Grup sendiri yang sudah dihapus.
    let mine = w.group(&a.hr, "Grup Lama").await;
    let p = w.preview(&a.hr, Some(&mine), csv.as_bytes()).await;
    let r = w
        .send(
            &a.hr,
            "POST",
            &format!("{GROUPS}/{mine}/delete"),
            &json!({"delete_reason": "Tidak dipakai"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .csv(&a.hr, &preview_path(Some(&mine)), csv.as_bytes())
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let r = w
        .csv(
            &a.hr,
            &confirm_path(
                &new_id().to_string(),
                p["preview_version"].as_str().unwrap(),
                Some(&mine),
            ),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Tanpa grup: email yang sama di perusahaan lain bukan padanan; A mendapat peserta baru, B tidak tersentuh.
    let p = w.preview(&a.hr, None, csv.as_bytes()).await;
    assert_eq!(statuses(&p), ["new"]);
    let r = w
        .csv(
            &a.hr,
            &confirm_path(
                &new_id().to_string(),
                p["preview_version"].as_str().unwrap(),
                None,
            ),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(w.participants(a.client).await, 1);
    assert_eq!(w.participants(b.client).await, 1);
    assert_eq!(w.members(&b_group).await, 0);
    assert_eq!(w.batches(b.client).await, 0);
    assert!(!r.body.contains(&b.client.to_string()) && !r.body.contains("Orang B"));
}

// trace: US-1907 AC3 (seluruh berkas ditolak: jenis, ukuran PB-23, encoding, rusak, header, kosong, baris berlebih),
// AC11 (XLSX/OLE ditolak sebelum diurai), NFR-SEC-08
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_oversize_and_unsupported_files_are_rejected_whole() {
    let w = world().await;
    let a = w.company("Berkas").await;
    let ok_row = "Ani,ani@contoh.co.id,,1990-01-01,\r\n";

    let r = w.raw(&a.hr, PREVIEWS, "application/json", b"{}").await;
    assert_eq!((r.status, rc(&r)), (415, "1004".into()), "{}", r.body);
    let mut xlsx = b"PK\x03\x04".to_vec();
    xlsx.extend_from_slice(&[0; 64]);
    let r = w.csv(&a.hr, PREVIEWS, &xlsx).await;
    assert_eq!((r.status, rc(&r)), (422, "1001".into()), "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [("file".to_string(), "xlsx_malformed".to_string())]
    );
    let r = w
        .csv(
            &a.hr,
            PREVIEWS,
            &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0],
        )
        .await;
    assert_eq!(r.status, 415, "{}", r.body);

    let cases: Vec<(Vec<u8>, &str)> = vec![
        (
            format!("{HEAD}Ani,ani@contoh.co.id,,1990-01-01,\r\n")
                .replace("Ani", "An\u{e9}")
                .encode_latin1(),
            "invalid_encoding",
        ),
        (
            format!("{HEAD}\"Ani,ani@contoh.co.id,,1990-01-01,\r\n").into_bytes(),
            "malformed",
        ),
        (
            format!("kolom1,kolom2\r\n{ok_row}").into_bytes(),
            "header_not_recognized",
        ),
        (HEAD.as_bytes().to_vec(), "no_rows"),
        (Vec::new(), "empty"),
        (
            format!("{HEAD}{}", ok_row.repeat(2_001)).into_bytes(),
            "too_many_rows",
        ),
        (
            format!("{HEAD}{}{ok_row}", "A,".repeat(40)).into_bytes(),
            "too_many_columns",
        ),
        (
            format!("{HEAD}{},a@b.co,,1990-01-01,\r\n", "a".repeat(1_100)).into_bytes(),
            "cell_too_long",
        ),
        (
            b"nama,email,nama,tanggal_lahir\r\nA,a@b.co,B,1990-01-01\r\n".to_vec(),
            "duplicate_header",
        ),
        (
            format!("{HEAD}Ani\0,a@b.co,,1990-01-01,\r\n").into_bytes(),
            "nul_byte",
        ),
    ];
    for (bytes, code) in cases {
        let r = w.csv(&a.hr, PREVIEWS, &bytes).await;
        assert_eq!(
            (r.status, rc(&r)),
            (422, "1001".into()),
            "{code}: {}",
            r.body
        );
        assert_eq!(
            field_codes(&r),
            [("file".to_string(), code.to_string())],
            "{code}"
        );
    }
    // Lebih dari 2 MiB: 413 (batas badan HTTP = PB-23).
    let big = format!("{HEAD}{}", "x".repeat(2_097_152));
    let r = w.csv(&a.hr, PREVIEWS, big.as_bytes()).await;
    assert_eq!((r.status, rc(&r)), (413, "1005".into()), "{}", r.body);
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&new_id().to_string(), &"0".repeat(64), None),
            big.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 413, "{}", r.body);
    // Tepat 2.000 baris diterima.
    let rows: String = (0..2_000)
        .map(|i| format!("Peserta,p{i}@contoh.co.id,,1990-01-01,\r\n"))
        .collect();
    let p = w
        .preview(&a.hr, None, format!("{HEAD}{rows}").as_bytes())
        .await;
    assert_eq!(p["counts"]["new_count"], 2_000);
    assert_eq!(w.participants(a.client).await, 0);
    assert_eq!(w.batches(a.client).await, 0);
}

trait Latin1 {
    fn encode_latin1(&self) -> Vec<u8>;
}

impl Latin1 for String {
    fn encode_latin1(&self) -> Vec<u8> {
        self.chars()
            .map(|c| u8::try_from(u32::from(c)).unwrap())
            .collect()
    }
}

// trace: US-1907 AC6, AC12 (sel berawalan rumus ditolak sebagai nama/email/HP, tidak pernah digemakan; nomor induk
// karyawan berawalan tanda hubung diterima sebagai teks), AC4, AC15, KEPUTUSAN-774/775/1429
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn formula_cells_are_rejected_and_never_echoed() {
    let w = world().await;
    let a = w.company("Rumus").await;
    let csv = format!(
        "{HEAD}\"=HYPERLINK(\"\"http://jahat\"\")\",a@contoh.co.id,,1990-01-01,\r\n\
         +SUM(A1),b@contoh.co.id,,1990-01-01,\r\n\
         @cmd,c@contoh.co.id,,1990-01-01,\r\n\
         Dodi,=1+1@contoh.co.id,,1990-01-01,\r\n\
         Eka,e@contoh.co.id,=0812,1990-01-01,\r\n\
         Fajar,f@contoh.co.id,,1990-01-01,=KRY\r\n\
         \tGita\t,g@contoh.co.id,,1990-01-01,-KRY-7\r\n\
         Ha\tdi,h@contoh.co.id,,1990-01-01,\r\n"
    );
    let r = w.csv(&a.hr, PREVIEWS, csv.as_bytes()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for marker in [
        "HYPERLINK",
        "jahat",
        "SUM(",
        "@cmd",
        "=1+1",
        "=0812",
        "=KRY",
    ] {
        assert!(!r.body.contains(marker), "{marker} digemakan: {}", r.body);
    }
    let p = r.json()["data"].clone();
    assert_eq!(
        statuses(&p),
        [
            "invalid", "invalid", "invalid", "invalid", "invalid", "invalid", "new", "invalid"
        ]
    );
    let issue = |i: usize| {
        (
            p["rows"][i]["issues"][0]["field"].clone(),
            p["rows"][i]["issues"][0]["code"].clone(),
        )
    };
    assert_eq!(issue(0), (json!("full_name"), json!("invalid_format")));
    assert_eq!(issue(3), (json!("email"), json!("invalid_format")));
    assert_eq!(issue(4), (json!("phone"), json!("invalid_format")));
    assert_eq!(
        issue(5),
        (json!("employee_number"), json!("invalid_format"))
    );
    assert_eq!(issue(7), (json!("full_name"), json!("control_character")));
    // Tab di tepi nama dipangkas (KEPUTUSAN-774); tanda hubung di awal nomor induk tetap teks.
    assert_eq!(p["rows"][6]["full_name"], "Gita");
    assert_eq!(p["rows"][6]["employee_number"], "-KRY-7");
}

// trace: KEPUTUSAN-1423 pola (pratinjau basi = 3132 tanpa efek), KEPUTUSAN-1433 (baris menunjuk dua peserta), KU-05
// (konfirmasi bersamaan dengan ID sama: satu menulis, yang lain mendapat hasil yang sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_or_forged_preview_is_refused_and_concurrent_replays_write_once() {
    let w = world().await;
    let a = w.company("Basi").await;
    let group = w.group(&a.hr, "Grup Basi").await;
    let ani = w.participant(&a.hr, "Ani", "ani@contoh.co.id").await;
    let csv = format!(
        "{HEAD}Ani,ani@contoh.co.id,,1990-05-17,\r\nBudi,budi@contoh.co.id,,1990-01-01,\r\n"
    );
    let p = w.preview(&a.hr, Some(&group), csv.as_bytes()).await;
    let version = p["preview_version"].as_str().unwrap().to_string();

    // Sidik palsu.
    let forged = format!(
        "{}{}",
        &version[..63],
        if version.ends_with('0') { '1' } else { '0' }
    );
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&new_id().to_string(), &forged, Some(&group)),
            csv.as_bytes(),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3132".into()), "{}", r.body);
    // Sidik bentuk salah dan ID bukan UUIDv7.
    let r = w
        .csv(
            &a.hr,
            &confirm_path("bukan-id", "abc", Some(&group)),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [
            (
                "participant_import_id".to_string(),
                "invalid_format".to_string()
            ),
            ("preview_version".to_string(), "invalid_format".to_string())
        ]
    );
    // Berkas berbeda dengan sidik pratinjau berkas lain.
    let other = format!("{csv}Citra,citra@contoh.co.id,,1990-01-01,\r\n");
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&new_id().to_string(), &version, Some(&group)),
            other.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    // Data peserta tersimpan berubah sesudah pratinjau (HR lain mengubah Ani).
    let r = w
        .send(
            &a.hr,
            "PUT",
            &format!("{PARTICIPANTS}/{ani}"),
            &json!({"version": 1, "full_name": "Ani Baru", "email": "ani@contoh.co.id", "birth_date": "1990-05-17"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&new_id().to_string(), &version, Some(&group)),
            csv.as_bytes(),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (409, "3132".into()), "{}", r.body);
    assert_eq!(w.participants(a.client).await, 1);
    assert_eq!(w.members(&group).await, 0);
    assert_eq!(w.batches(a.client).await, 0);

    // Pratinjau baru, lalu dua konfirmasi bersamaan dengan ID yang sama.
    let p = w.preview(&a.hr, Some(&group), csv.as_bytes()).await;
    let version = p["preview_version"].as_str().unwrap().to_string();
    let id = new_id().to_string();
    let path = confirm_path(&id, &version, Some(&group));
    let (r1, r2) = tokio::join!(
        w.csv(&a.hr, &path, csv.as_bytes()),
        w.csv(&a.hr, &path, csv.as_bytes())
    );
    let mut got = [r1.status, r2.status];
    got.sort_unstable();
    assert_eq!(got, [200, 201], "{} / {}", r1.body, r2.body);
    assert_eq!(w.participants(a.client).await, 2);
    assert_eq!(w.members(&group).await, 2);
    assert_eq!(w.batches(a.client).await, 1);
    // Tanpa grup tujuan (tanpa kunci grup): yang kalah bersaing bentrok unik peserta, tetap dijawab kiriman ulang.
    let solo = format!("{HEAD}Fajar,fajar@contoh.co.id,,1990-01-01,\r\n");
    let p = w.preview(&a.hr, None, solo.as_bytes()).await;
    let path = confirm_path(
        &new_id().to_string(),
        p["preview_version"].as_str().unwrap(),
        None,
    );
    let (r1, r2) = tokio::join!(
        w.csv(&a.hr, &path, solo.as_bytes()),
        w.csv(&a.hr, &path, solo.as_bytes())
    );
    let mut got = [r1.status, r2.status];
    got.sort_unstable();
    assert_eq!(got, [200, 201], "{} / {}", r1.body, r2.body);
    assert_eq!(w.participants(a.client).await, 3);
    assert_eq!(w.batches(a.client).await, 2);

    // Satu baris yang pengenalnya menunjuk dua peserta tersimpan berbeda = galat, tanpa efek.
    let csv = format!("{HEAD}Campur,ani@contoh.co.id,,1990-01-01,\r\n");
    let r = w
        .send(
            &a.hr,
            "POST",
            PARTICIPANTS,
            &json!({"corporate_participant_id": new_id().to_string(), "full_name": "Pemilik HP", "phone": "081200001111", "birth_date": "1980-01-01"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let mixed = csv.replace(",,1990", ",081200001111,1990");
    let p = w.preview(&a.hr, None, mixed.as_bytes()).await;
    assert_eq!(statuses(&p), ["invalid"]);
    assert_eq!(
        p["rows"][0]["issues"],
        json!([{"field": "row", "code": "matches_multiple", "first_row": null}])
    );
}

// trace: US-1907 (perusahaan tidak Aktif seperti US-1905 AC4), ADR-011, ADR-027
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inactive_companies_and_missing_tokens_are_rejected() {
    let w = world().await;
    let csv = format!("{HEAD}Ani,ani@contoh.co.id,,1990-01-01,\r\n");
    for path in [PREVIEWS, IMPORTS] {
        let r = common::request_with_body(
            w.addr,
            "POST",
            path,
            &["Content-Type: text/csv"],
            Some(csv.as_bytes()),
        )
        .await;
        assert_eq!(r.status, 401, "{path}: {}", r.body);
    }
    for (status, expected, label) in [
        ("pending_verification", 403, "Menunggu verifikasi"),
        ("rejected", 403, "Ditolak"),
        ("inactive", 401, "Nonaktif"),
    ] {
        let client = insert_client(&w.app, status, &format!("PT {label} {}", random_hex(3))).await;
        let hr = insert_hr(&w.app, client).await;
        let r = w.csv(&hr, PREVIEWS, csv.as_bytes()).await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        let r = w
            .csv(
                &hr,
                &confirm_path(&new_id().to_string(), &"0".repeat(64), None),
                csv.as_bytes(),
            )
            .await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        assert_eq!(w.participants(client).await, 0);
        assert_eq!(w.batches(client).await, 0);
    }
}

const XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";
const SHEET_TYPE: &str =
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml";

/// Buku kerja satu lembar dari XML `sheetData` (sel teks sebaris atau serial bergaya tanggal `s="1"`), ditambah
/// entri lain dan tipe konten buku kerja yang dapat diganti (makro, XLSB).
fn workbook(sheet_data: &str, workbook_type: &str, extra: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    use zip::write::SimpleFileOptions;
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let o = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rel = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let pkg = "http://schemas.openxmlformats.org/package/2006";
    let parts: Vec<(String, String)> = vec![
        (
            "[Content_Types].xml".into(),
            format!(
                r#"<?xml version="1.0"?><Types xmlns="{pkg}/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/xl/workbook.xml" ContentType="{workbook_type}"/></Types>"#
            ),
        ),
        (
            "_rels/.rels".into(),
            format!(
                r#"<?xml version="1.0"?><Relationships xmlns="{pkg}/relationships"><Relationship Id="rId1" Type="{rel}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/workbook.xml".into(),
            format!(
                r#"<?xml version="1.0"?><workbook xmlns="{ns}" xmlns:r="{rel}"><sheets><sheet name="Peserta" sheetId="1" r:id="rId1"/></sheets></workbook>"#
            ),
        ),
        (
            "xl/_rels/workbook.xml.rels".into(),
            format!(
                r#"<?xml version="1.0"?><Relationships xmlns="{pkg}/relationships"><Relationship Id="rId1" Type="{rel}/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="{rel}/styles" Target="styles.xml"/></Relationships>"#
            ),
        ),
        (
            "xl/styles.xml".into(),
            format!(
                r#"<?xml version="1.0"?><styleSheet xmlns="{ns}"><cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="14" applyNumberFormat="1"/></cellXfs></styleSheet>"#
            ),
        ),
        (
            "xl/worksheets/sheet1.xml".into(),
            format!(
                r#"<?xml version="1.0"?><worksheet xmlns="{ns}"><sheetData>{sheet_data}</sheetData></worksheet>"#
            ),
        ),
    ];
    for (name, data) in parts
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_bytes()))
        .chain(extra.iter().copied())
    {
        z.start_file(name, o).unwrap();
        z.write_all(data).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn text_cell(r: &str, t: &str) -> String {
    format!(r#"<c r="{r}" t="inlineStr"><is><t>{t}</t></is></c>"#)
}

fn header_row() -> String {
    format!(
        r#"<row r="1">{}{}{}{}</row>"#,
        text_cell("A1", "nama"),
        text_cell("B1", "email"),
        text_cell("C1", "nomor_hp"),
        text_cell("D1", "tanggal_lahir")
    )
}

// trace: US-1907 AC1, AC2 (XLSX lembar pertama, tanggal Excel, nomor baris lembar), AC3, AC11 (XLSX rusak, bermakro,
// zip bomb, DTD, XLSB, XLS lama ditolak seluruhnya tanpa efek), AC12
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xlsx_is_previewed_and_confirmed_and_dangerous_workbooks_are_rejected() {
    let w = world().await;
    let a = w.company("Excel").await;
    // Baris 2 dan 4 (baris 3 kosong); tanggal sel Excel serial 32874 bergaya tanggal = 1990-01-01; nomor HP teks.
    let sheet = format!(
        r#"{}<row r="2">{}{}{}<c r="D2" s="1"><v>32874</v></c></row><row r="4">{}{}{}</row>"#,
        header_row(),
        text_cell("A2", "Hana Pertiwi"),
        text_cell("B2", "hana@contoh.co.id"),
        text_cell("C2", "081234567790"),
        text_cell("A4", "=HYPERLINK(1)"),
        text_cell("B4", "rumus@contoh.co.id"),
        text_cell("D4", "1990-01-01"),
    );
    let book = workbook(&sheet, SHEET_TYPE, &[]);
    let r = w.raw(&a.hr, PREVIEWS, XLSX, &book).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let p = r.json()["data"].clone();
    assert_eq!(statuses(&p), ["new", "invalid"]);
    let rows = p["rows"].as_array().unwrap();
    assert_eq!(rows[0]["row_number"], 2);
    assert_eq!(rows[0]["phone_masked"], "****7790");
    assert_eq!(rows[1]["row_number"], 4);
    assert!(!r.body.contains("HYPERLINK"));
    // Jenis dikenali dari isi: berkas yang sama berlabel text/csv tetap XLSX, sidiknya sama.
    let same = w.preview(&a.hr, None, &book).await;
    assert_eq!(same["preview_version"], p["preview_version"]);
    let version = p["preview_version"].as_str().unwrap().to_string();
    let r = w
        .raw(
            &a.hr,
            &confirm_path(&new_id().to_string(), &version, None),
            XLSX,
            &book,
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(w.participants(a.client).await, 1);
    // Tanggal Excel tersimpan sebagai tanggal yang benar, nomor HP utuh.
    let saved: (String, Option<String>) = sqlx::query_as(
        "SELECT birth_date::text, phone FROM app.corporate_participant WHERE corporate_client_id = $1",
    )
    .bind(a.client)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        saved,
        ("1990-01-01".to_string(), Some("+6281234567790".to_string()))
    );

    let bomb = vec![0u8; 40 * 1024 * 1024];
    let dtd: &[u8] =
        br#"<?xml version="1.0"?><!DOCTYPE x [<!ENTITY e SYSTEM "file:///etc/passwd">]><x>&e;</x>"#;
    let macro_type = "application/vnd.ms-excel.sheet.macroEnabled.main+xml";
    // Amplifikasi gaya (review keamanan, PoC c.xlsx): kode format angka panjang dirujuk banyak `<xf>`. Diletakkan di
    // folder lain dengan akhiran `styles.xml`: tetap diperiksa sebelum calamine membuka buku kerja.
    let style_bomb = format!(
        r#"<?xml version="1.0"?><styleSheet><numFmts><numFmt numFmtId="164" formatCode="{}"/></numFmts><cellXfs>{}</cellXfs></styleSheet>"#,
        "Ab9".repeat(20_000),
        r#"<xf numFmtId="164"/>"#.repeat(20_000)
    );
    let rejected: Vec<(Vec<u8>, &str)> = vec![
        (
            workbook(&sheet, SHEET_TYPE, &[("xl/vbaProject.bin", b"vba")]),
            "xlsx_macro",
        ),
        (workbook(&sheet, macro_type, &[]), "xlsx_macro"),
        (
            workbook(&sheet, SHEET_TYPE, &[("xl/media/bom.bin", &bomb)]),
            "archive_limit",
        ),
        (
            workbook(&sheet, SHEET_TYPE, &[("xl/lain.xml", dtd)]),
            "xml_dtd",
        ),
        (
            workbook(
                &sheet,
                SHEET_TYPE,
                &[("lain/Styles.xml", style_bomb.as_bytes())],
            ),
            "archive_limit",
        ),
        (book[..book.len() / 2].to_vec(), "xlsx_malformed"),
        (workbook(&header_row(), SHEET_TYPE, &[]), "no_rows"),
    ];
    for (bytes, code) in rejected {
        assert!(bytes.len() < 2_097_152, "{code}");
        let r = w.raw(&a.hr, PREVIEWS, XLSX, &bytes).await;
        assert_eq!(
            (r.status, rc(&r)),
            (422, "1001".into()),
            "{code}: {}",
            r.body
        );
        assert_eq!(field_codes(&r), [("file".to_string(), code.to_string())]);
    }
    // XLSB (ZIP bukan buku kerja XLSX) dan XLS lama / XLSX terkunci password (wadah OLE): 415.
    let xlsb_type = "application/vnd.ms-excel.sheet.binary.macroEnabled.main";
    let ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0, 0];
    for bytes in [workbook(&sheet, xlsb_type, &[]), ole] {
        let r = w.raw(&a.hr, PREVIEWS, XLSX, &bytes).await;
        assert_eq!((r.status, rc(&r)), (415, "1004".into()), "{}", r.body);
    }
    // Tidak ada efek dari berkas yang ditolak.
    assert_eq!(w.participants(a.client).await, 1);
    assert_eq!(w.batches(a.client).await, 1);
}

/// Tanggal lahir `years` tahun sebelum tanggal WIB hari ini (aturan tanggal aplikasi: `billing::domain::wib_date`),
/// ditambah `days` hari, sebagai `YYYY-MM-DD`.
fn wib_birth(years: i32, days: i64) -> String {
    use foundation::Clock as _;
    let today = SystemClock
        .now()
        .to_offset(time::UtcOffset::from_hms(7, 0, 0).unwrap())
        .date();
    let year = today.year() - years;
    let d = today.replace_year(year).unwrap_or_else(|_| {
        time::Date::from_calendar_date(year, time::Month::February, 28).unwrap()
    }) + time::Duration::days(days);
    format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
}

// trace: US-1907 AC8 (CR-051): ID impor (batch) milik perusahaan lain = 404 tanpa efek dan tanpa bocor hasil; AC7 (tabel
// batch hanya jumlah dan sidik, tanpa kolom isi baris)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_import_batch_is_not_found_and_batches_hold_no_row_content() {
    let w = world().await;
    let a = w.company("BatchA").await;
    let b = w.company("BatchB").await;
    let csv = format!("{HEAD}Ani Batch,ani.batch@contoh.co.id,,1990-01-01,\r\n");
    let p = w.preview(&a.hr, None, csv.as_bytes()).await;
    let version = p["preview_version"].as_str().unwrap().to_string();
    let id = new_id().to_string();
    let r = w
        .csv(&a.hr, &confirm_path(&id, &version, None), csv.as_bytes())
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    // HR B memakai ID batch A (berkas sama, sidik A atau sidik B sendiri): 404 seperti tidak ada, bukan hasil A.
    let pb = w.preview(&b.hr, None, csv.as_bytes()).await;
    for v in [version.as_str(), pb["preview_version"].as_str().unwrap()] {
        let r = w
            .csv(&b.hr, &confirm_path(&id, v, None), csv.as_bytes())
            .await;
        assert_eq!((r.status, rc(&r)), (404, "3001".into()), "{}", r.body);
        assert!(!r.body.contains(&a.client.to_string()) && !r.body.contains("counts"));
    }
    assert_eq!(w.participants(b.client).await, 0);
    assert_eq!(w.batches(b.client).await, 0);
    assert_eq!(w.batches(a.client).await, 1);
    // Pemilik tetap mendapat kiriman ulangnya.
    let again = w
        .csv(&a.hr, &confirm_path(&id, &version, None), csv.as_bytes())
        .await;
    assert_eq!(again.status, 200, "{}", again.body);

    // AC7: batch hanya menyimpan jumlah, grup, pembuat, waktu, dan sidik kiriman; tidak ada kolom isi berkas.
    let columns: Vec<String> = sqlx::query_scalar(
        "SELECT column_name::text FROM information_schema.columns \
         WHERE table_schema = 'app' AND table_name = 'participant_import_batch'",
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert!(!columns.is_empty());
    for c in &columns {
        assert!(
            c.ends_with("_count")
                || c.ends_with("_id")
                || c.ends_with("_at")
                || c.ends_with("_by")
                || c == "id"
                || c == "request_sha256",
            "kolom tak terduga: {c}"
        );
    }
}

// trace: US-1907 AC13 (`[USER]` owner AC13 = A 2026-12-16: di bawah 18 tahun ditolak, tepat 18 tahun hari ini WIB
// diterima), US-1918 AC4 (formulir memakai aturan yang sama), TD-589 (alias header, jebakan Excel nomor HP/tanggal
// sebagai angka), TD-622 (angka 16 digit)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn minors_excel_number_traps_and_header_aliases() {
    let w = world().await;
    let a = w.company("Umur").await;
    let adult = wib_birth(18, 0);
    let minor = wib_birth(18, 1);
    let csv = format!(
        "Nama Lengkap;Email;Nomor HP;Tanggal Lahir;Nomor Induk Karyawan\r\n\
         Tepat Delapan Belas;tepat@contoh.co.id;;{adult};\r\n\
         Kurang Sehari;kurang@contoh.co.id;;{minor};\r\n"
    );
    let p = w.preview(&a.hr, None, csv.as_bytes()).await;
    assert_eq!(statuses(&p), ["new", "invalid"]);
    assert_eq!(p["discarded_columns"], json!([]));
    assert_eq!(
        p["rows"][1]["issues"],
        json!([{"field": "birth_date", "code": "underage", "first_row": null}])
    );
    assert!(!serde_json::to_string(&p).unwrap().contains(&minor));
    let r = w
        .csv(
            &a.hr,
            &confirm_path(
                &new_id().to_string(),
                p["preview_version"].as_str().unwrap(),
                None,
            ),
            csv.as_bytes(),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(w.participants(a.client).await, 1);

    // Formulir tambah satu peserta (US-1918 AC4 = US-1907 AC13): aturan yang sama.
    let form = |birth: &str| {
        json!({
            "corporate_participant_id": new_id().to_string(),
            "full_name": "Peserta Formulir",
            "email": format!("form{}@contoh.co.id", random_hex(4)),
            "birth_date": birth,
        })
    };
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &form(&minor)).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        field_codes(&r),
        [("birth_date".to_string(), "underage".to_string())]
    );
    assert!(
        r.body
            .contains("Peserta di bawah 18 tahun belum dapat ditambahkan")
    );
    let r = w.send(&a.hr, "POST", PARTICIPANTS, &form(&adult)).await;
    assert_eq!(r.status, 201, "{}", r.body);

    // XLSX: nomor HP sebagai angka (0 depan hilang), tanggal lahir serial tanpa gaya tanggal, nomor induk 16 digit.
    let head = format!(
        r#"<row r="1">{}{}{}{}{}</row>"#,
        text_cell("A1", "Nama"),
        text_cell("B1", "Email"),
        text_cell("C1", "Nomor HP"),
        text_cell("D1", "Tanggal Lahir"),
        text_cell("E1", "Nomor Induk Karyawan")
    );
    let sheet = format!(
        r#"{head}<row r="2">{}{}<c r="C2"><v>81234567801</v></c>{}</row><row r="3">{}{}{}<c r="D3"><v>32874</v></c></row><row r="4">{}{}{}{}<c r="E4"><v>1234567890123456</v></c></row>"#,
        text_cell("A2", "Excel Satu"),
        text_cell("B2", "excel1@contoh.co.id"),
        text_cell("D2", "1990-01-01"),
        text_cell("A3", "Excel Dua"),
        text_cell("B3", "excel2@contoh.co.id"),
        text_cell("C3", "081234567802"),
        text_cell("A4", "Excel Tiga"),
        text_cell("B4", "excel3@contoh.co.id"),
        text_cell("C4", "081234567803"),
        text_cell("D4", "1990-01-01"),
    );
    let r = w
        .raw(&a.hr, PREVIEWS, XLSX, &workbook(&sheet, SHEET_TYPE, &[]))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let p = r.json()["data"].clone();
    assert_eq!(statuses(&p), ["invalid", "invalid", "invalid"]);
    let issues: Vec<Value> = p["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["issues"].clone())
        .collect();
    assert_eq!(
        issues,
        [
            json!([{"field": "phone", "code": "number_cell", "first_row": null}]),
            json!([{"field": "birth_date", "code": "number_cell", "first_row": null}]),
            json!([{"field": "employee_number", "code": "number_precision", "first_row": null}]),
        ]
    );
    assert!(!r.body.contains("81234567801") && !r.body.contains("1234567890123456"));
}

// trace: TD-589 (batas laju per akun HR untuk pratinjau dan konfirmasi impor, dihitung bersama; `429` `1006`; akun lain
// tidak terpengaruh)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn import_previews_and_confirms_are_rate_limited_per_account() {
    let w = world().await;
    let a = w.company("Laju").await;
    let b = w.company("LajuB").await;
    let csv = format!("{HEAD}Ani Laju,ani.laju@contoh.co.id,,1990-01-01,\r\n");
    let budget = rs_backend::app::CORPORATE_PARTICIPANT_IMPORT_BUDGET.per_source;
    for i in 0..budget {
        let r = w.csv(&a.hr, PREVIEWS, csv.as_bytes()).await;
        assert_eq!(r.status, 200, "{i}: {}", r.body);
    }
    let r = w.csv(&a.hr, PREVIEWS, csv.as_bytes()).await;
    assert_eq!((r.status, rc(&r)), (429, "1006".into()), "{}", r.body);
    common::assert_gagal("POST", "/v1/corporate/participant-import-previews");
    // Konfirmasi memakai anggaran yang sama: ditolak sebelum berkas diproses, tanpa efek.
    let r = w
        .csv(
            &a.hr,
            &confirm_path(&new_id().to_string(), &"0".repeat(64), None),
            csv.as_bytes(),
        )
        .await;
    assert_eq!((r.status, rc(&r)), (429, "1006".into()), "{}", r.body);
    common::assert_gagal("POST", "/v1/corporate/participant-imports");
    assert_eq!(w.batches(a.client).await, 0);
    // Akun HR lain tidak terpengaruh.
    let p = w.preview(&b.hr, None, csv.as_bytes()).await;
    assert_eq!(statuses(&p), ["new"]);
}
