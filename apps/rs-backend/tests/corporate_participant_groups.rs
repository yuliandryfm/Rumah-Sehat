//! CR-051 P3 "Kelola grup peserta: backend" (US-1919, dan saringan/kolom grup US-1918 AC1-AC3, AC10, AC11; T1: isolasi
//! tenant ADR-028, migrasi ADR-008): `/v1/corporate/participant-groups*` dan perubahan `/v1/corporate/participants*`
//! lewat proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan) terhadap PostgreSQL 18
//! sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data
//! sintetis.
//!
//! Negatif yang dicakup: grup perusahaan lain `404` `3001` identik dengan yang tidak ada untuk detail, ganti nama, hapus,
//! anggota, saringan daftar peserta, dan grup pilihan saat tambah peserta (AC9, US-1918 AC11); peserta perusahaan lain,
//! tidak ada, atau terhapus di kiriman anggota `404` tanpa perubahan apa pun (AC9, AC10); grup terhapus `404` (AC10);
//! nama kosong/terlalu panjang/kontrol `422`, nama ganda tanpa beda huruf `409` `3128`, perusahaan lain bukan ganda
//! (AC3); versi lama `409` `3129`; lebih dari 500 ID `422`, 500 ID diterima (AC5); kiriman ganda satu grup, ID dipakai
//! isian lain/perusahaan lain/grup terhapus `3006` (KU-05); perusahaan Menunggu verifikasi/Ditolak `403`, Nonaktif
//! `401` (AC11); event audit E-18/E-16 bertenant tanpa nama grup dan tanpa data peserta; event peserta bersubjek
//! `corporate_participant` (TD-510).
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

const PARTICIPANTS: &str = "/v1/corporate/participants";
const GROUPS: &str = "/v1/corporate/participant-groups";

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

/// Subjek Keycloak HR realm `korporat` dengan keanggotaan di `client_id`; mengembalikan (subjek, akun).
async fn insert_hr(pool: &PgPool, client_id: Uuid) -> (String, Uuid) {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
        account_id,
        subject,
        format!("{subject}@example.com"),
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
    (subject, account_id)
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
    account: Uuid,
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
            &format!("PT Grup {tag} {}", random_hex(4)),
        )
        .await;
        let (hr, account) = insert_hr(&self.app, client).await;
        Company {
            client,
            hr,
            account,
        }
    }

    /// Buat grup; mengharapkan `201` dan mengembalikan ID-nya.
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

    /// Tambah peserta; mengharapkan `201` dan mengembalikan ID-nya.
    async fn participant(&self, hr: &str, name: &str, email: &str, groups: &[&str]) -> String {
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
                    "group_ids": groups,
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
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'tenant_id' = $1 ORDER BY occurred_at, id"#,
            client.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn active_memberships(&self, group: &str) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_participant_group_member
               WHERE corporate_participant_group_id = $1 AND deleted_at IS NULL"#,
            Uuid::parse_str(group).unwrap()
        )
        .fetch_one(&self.app)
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

fn names(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| {
            i["full_name"]
                .as_str()
                .or_else(|| i["name"].as_str())
                .unwrap()
                .to_string()
        })
        .collect()
}

fn group_names(v: &Value) -> Vec<String> {
    v["groups"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| g["name"].as_str().unwrap().to_string())
        .collect()
}

fn path(group: &str, rest: &str) -> String {
    format!("{GROUPS}/{group}{rest}")
}

fn members(ids: &[&str]) -> Value {
    json!({ "corporate_participant_ids": ids })
}

// trace: US-1919 AC1, AC2, AC4-AC8 (alur grup lengkap), US-1918 AC1-AC3, AC10 (kolom grup, saringan, grup saat tambah,
// hapus peserta keluar dari semua grup), KEPUTUSAN-1412 (banyak grup), KEPUTUSAN-1421 (audit tanpa nama grup dan data
// peserta), KEPUTUSAN-1426 (hapus grup mengakhiri keanggotaan), TD-510 (subjek corporate_participant)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hr_manages_groups_end_to_end_with_clean_audit() {
    let w = world().await;
    let a = w.company("Alur").await;

    let empty = w.get(&a.hr, GROUPS).await;
    assert_eq!(empty.status, 200, "{}", empty.body);
    assert!(names(&empty).is_empty());

    let gid = new_id().to_string();
    let body = json!({"corporate_participant_group_id": gid, "name": "  Divisi Operasional "});
    let created = w.send(&a.hr, "POST", GROUPS, &body).await;
    assert_eq!(created.status, 201, "{}", created.body);
    assert_eq!(created.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/v1/corporate/participant-groups");
    let g = created.json()["data"].clone();
    assert_eq!(g["name"], "Divisi Operasional");
    assert_eq!(g["member_count"], 0);
    assert_eq!(g["version"], 1);
    // Kiriman ulang (bentuk normal sama): grup yang sama, tanpa event baru.
    let again = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": gid, "name": "Divisi Operasional"}),
        )
        .await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(again.json()["data"]["corporate_participant_group_id"], gid);
    let g2 = w.group(&a.hr, "Admin Gudang").await;

    // Peserta dengan grup saat tambah (US-1918 AC3), banyak grup (KEPUTUSAN-1412).
    let p1 = w
        .participant(&a.hr, "Budi Santoso", "budi@contoh.co.id", &[&gid, &g2])
        .await;
    let p2 = w
        .participant(&a.hr, "Citra Lestari", "citra@contoh.co.id", &[])
        .await;
    let p3 = w
        .participant(&a.hr, "Dodi Pratama", "dodi@contoh.co.id", &[])
        .await;
    let d = w.get(&a.hr, &format!("{PARTICIPANTS}/{p1}")).await;
    assert_eq!(d.status, 200, "{}", d.body);
    assert_eq!(
        group_names(&d.json()["data"]),
        ["Admin Gudang", "Divisi Operasional"]
    );

    let list = w.get(&a.hr, GROUPS).await;
    assert_eq!(list.header("cache-control"), Some("no-store"));
    common::assert_sukses("GET", "/v1/corporate/participant-groups");
    assert_eq!(names(&list), ["Admin Gudang", "Divisi Operasional"]);
    assert_eq!(list.json()["data"]["items"][1]["member_count"], 1);

    let detail = w.get(&a.hr, &path(&gid, "")).await;
    assert_eq!(detail.status, 200, "{}", detail.body);
    common::assert_sukses(
        "GET",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    );
    assert_eq!(detail.json()["data"]["member_count"], 1);

    // Ganti nama (AC4), lalu nama sama = tanpa perubahan dan tanpa event.
    let ren = w
        .send(
            &a.hr,
            "PUT",
            &path(&gid, ""),
            &json!({"version": 1, "name": "Divisi Operasional Jakarta"}),
        )
        .await;
    assert_eq!(ren.status, 200, "{}", ren.body);
    common::assert_sukses(
        "PUT",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    );
    assert_eq!(ren.json()["data"]["version"], 2);
    assert_eq!(ren.json()["data"]["name"], "Divisi Operasional Jakarta");
    let same = w
        .send(
            &a.hr,
            "PUT",
            &path(&gid, ""),
            &json!({"version": 2, "name": " Divisi Operasional Jakarta "}),
        )
        .await;
    assert_eq!(same.status, 200, "{}", same.body);
    assert_eq!(same.json()["data"]["version"], 2);

    // Tambah anggota (AC5): yang sudah anggota tidak digandakan; gandaan di kiriman dihitung sekali.
    let add = w
        .send(
            &a.hr,
            "POST",
            &path(&gid, "/members"),
            &members(&[&p1, &p2, &p2]),
        )
        .await;
    assert_eq!(add.status, 200, "{}", add.body);
    assert_eq!(add.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
    );
    assert_eq!(add.json()["data"]["changed_count"], 1);
    assert_eq!(add.json()["data"]["member_count"], 2);
    let noop = w
        .send(&a.hr, "POST", &path(&gid, "/members"), &members(&[&p1]))
        .await;
    assert_eq!(noop.json()["data"]["changed_count"], 0);
    assert_eq!(w.active_memberships(&gid).await, 2);

    // Anggota grup (AC8): bentuk daftar peserta, kontak tersamar, cari.
    let m = w.get(&a.hr, &path(&gid, "/members")).await;
    assert_eq!(m.status, 200, "{}", m.body);
    assert_eq!(m.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
    );
    assert_eq!(names(&m), ["Budi Santoso", "Citra Lestari"]);
    assert_eq!(
        m.json()["data"]["items"][0]["email_masked"],
        "b***@contoh.co.id"
    );
    assert!(!m.body.contains("budi@contoh"));
    let ms = w.get(&a.hr, &path(&gid, "/members?q=citra&limit=1")).await;
    assert_eq!(names(&ms), ["Citra Lestari"]);

    // Saringan daftar peserta (US-1918 AC2) dan kolom grup (AC1).
    let by_group = w.get(&a.hr, &format!("{PARTICIPANTS}?group_id={g2}")).await;
    assert_eq!(by_group.status, 200, "{}", by_group.body);
    assert_eq!(names(&by_group), ["Budi Santoso"]);
    let ungrouped = w
        .get(&a.hr, &format!("{PARTICIPANTS}?ungrouped=true"))
        .await;
    assert_eq!(names(&ungrouped), ["Dodi Pratama"]);
    let all = w.get(&a.hr, PARTICIPANTS).await;
    assert_eq!(
        group_names(&all.json()["data"]["items"][0]),
        ["Admin Gudang", "Divisi Operasional Jakarta"]
    );
    assert_eq!(
        group_names(&all.json()["data"]["items"][1]),
        ["Divisi Operasional Jakarta"]
    );

    // Keluarkan anggota (AC6): bukan anggota dilewati; peserta tetap ada dan tetap di grup lain.
    let rm = w
        .send(
            &a.hr,
            "POST",
            &path(&gid, "/members/remove"),
            &members(&[&p1, &p3]),
        )
        .await;
    assert_eq!(rm.status, 200, "{}", rm.body);
    common::assert_sukses(
        "POST",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove",
    );
    assert_eq!(rm.json()["data"]["changed_count"], 1);
    assert_eq!(rm.json()["data"]["member_count"], 1);
    let d = w.get(&a.hr, &format!("{PARTICIPANTS}/{p1}")).await;
    assert_eq!(group_names(&d.json()["data"]), ["Admin Gudang"]);
    // Dikeluarkan lalu dimasukkan lagi = keanggotaan baru (riwayat lama tetap terhapus lunak).
    let back = w
        .send(&a.hr, "POST", &path(&gid, "/members"), &members(&[&p1]))
        .await;
    assert_eq!(back.json()["data"]["changed_count"], 1);

    // Hapus peserta (US-1918 AC10): keluar dari semua grup, grup tetap.
    let del = w
        .send(
            &a.hr,
            "POST",
            &format!("{PARTICIPANTS}/{p1}/delete"),
            &json!({"delete_reason": "Resign"}),
        )
        .await;
    assert_eq!(del.status, 200, "{}", del.body);
    let reasons = sqlx::query_scalar!(
        r#"SELECT delete_reason AS "r!" FROM app.corporate_participant_group_member
           WHERE corporate_participant_id = $1 AND deleted_at IS NOT NULL ORDER BY delete_reason"#,
        Uuid::parse_str(&p1).unwrap()
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(
        reasons,
        [
            "participant_deleted",
            "participant_deleted",
            "removed_from_group"
        ]
    );
    let list = w.get(&a.hr, GROUPS).await;
    assert_eq!(list.json()["data"]["items"][0]["member_count"], 0);
    assert_eq!(list.json()["data"]["items"][1]["member_count"], 1);

    // Hapus grup (AC7): keanggotaan berakhir, peserta tidak terhapus, grup hilang dari daftar dan saringan.
    let gdel = w
        .send(
            &a.hr,
            "POST",
            &path(&gid, "/delete"),
            &json!({"delete_reason": "Divisi digabung"}),
        )
        .await;
    assert_eq!(gdel.status, 200, "{}", gdel.body);
    assert_eq!(gdel.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "POST",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/delete",
    );
    assert_eq!(gdel.json()["data"]["corporate_participant_group_id"], gid);
    assert_eq!(w.active_memberships(&gid).await, 0);
    assert_eq!(names(&w.get(&a.hr, GROUPS).await), ["Admin Gudang"]);
    assert_eq!(w.get(&a.hr, &path(&gid, "")).await.status, 404);
    assert_eq!(
        w.get(&a.hr, &format!("{PARTICIPANTS}?group_id={gid}"))
            .await
            .status,
        404
    );
    let d2 = w.get(&a.hr, &format!("{PARTICIPANTS}/{p2}")).await;
    assert_eq!(d2.status, 200, "{}", d2.body);
    assert!(group_names(&d2.json()["data"]).is_empty());
    assert_eq!(
        names(
            &w.get(&a.hr, &format!("{PARTICIPANTS}?ungrouped=true"))
                .await
        ),
        ["Citra Lestari", "Dodi Pratama"]
    );
    // Nama grup terhapus dapat dipakai lagi (unik parsial).
    w.group(&a.hr, "divisi operasional jakarta").await;

    let events = w.events(a.client).await;
    let actions: Vec<&str> = events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap())
        .collect();
    assert_eq!(
        actions,
        [
            "corporate_participant_group_created",
            "corporate_participant_group_created",
            "corporate_participant_created",
            // Satu event E-18 per grup pilihan, dalam transaksi tambah peserta.
            "corporate_participant_group_members_added",
            "corporate_participant_group_members_added",
            "corporate_participant_created",
            "corporate_participant_created",
            "corporate_participant_opened",
            "corporate_participant_group_renamed",
            "corporate_participant_group_members_added",
            "corporate_participant_group_members_removed",
            "corporate_participant_opened",
            "corporate_participant_group_members_added",
            "corporate_participant_deleted",
            "corporate_participant_group_deleted",
            "corporate_participant_opened",
            "corporate_participant_group_created",
        ],
        "{events:?}"
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_18", "e_16", "e_05"],
        Some(&a.client.to_string()),
        &[
            "Divisi",
            "Operasional",
            "Admin Gudang",
            "Budi",
            "Citra",
            "budi@",
            "contoh.co.id",
            "1990-05-17",
            "Resign",
            "digabung",
        ],
    );
    let changes = |e: &Value| -> Vec<(String, Value, Value)> {
        let before = e["before_values"].clone();
        let after = e["after_values"].clone();
        e["changed_fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|f| {
                let f = f.as_str().unwrap().to_string();
                (f.clone(), before[&f].clone(), after[&f].clone())
            })
            .collect()
    };
    for e in &events {
        let action = e["action_name"].as_str().unwrap();
        if action.starts_with("corporate_participant_group") {
            assert_eq!(e["object_type"], "corporate_participant_group", "{e}");
            assert!(
                e["subjects"].as_array().is_none_or(Vec::is_empty),
                "grup bukan subjek data: {e}"
            );
            // Event grup tidak membawa ID peserta (anggota hanya sebagai jumlah).
            let dump = e.to_string();
            assert!(
                !dump.contains(&p1) && !dump.contains(&p2) && !dump.contains(&p3),
                "{e}"
            );
        } else {
            assert_eq!(e["object_type"], "corporate_participant", "{e}");
            assert_eq!(
                e["subjects"],
                json!([{"subject_id": e["object_id"], "subject_kind": "corporate_participant"}]),
                "{e}"
            );
        }
    }
    // Nama grup hanya sebagai nama field.
    assert_eq!(
        changes(&events[0]),
        [("name".into(), Value::Null, Value::Null)]
    );
    let created_p1 = &events[2];
    assert!(
        changes(created_p1).contains(&("group_count".into(), Value::Null, json!(2))),
        "{created_p1}"
    );
    assert_eq!(
        changes(&events[9]),
        [("member_count".into(), json!(1), json!(2))]
    );
    assert_eq!(
        changes(&events[10]),
        [("member_count".into(), json!(2), json!(1))]
    );
    let p_deleted = &events[13];
    assert!(
        changes(p_deleted).contains(&("group_count".into(), json!(2), json!(0))),
        "{p_deleted}"
    );
    let g_deleted = &events[14];
    assert_eq!(g_deleted["event_code"], "e_16");
    assert!(
        changes(g_deleted).contains(&("member_count".into(), json!(1), json!(0))),
        "{g_deleted}"
    );
    assert_eq!(g_deleted["object_id"], gid);
}

// trace: US-1919 AC3 (nama kosong/terlalu panjang/ganda tanpa beda huruf ditolak per field), KEPUTUSAN-1424, KU-05
// (kiriman ganda), KEPUTUSAN-1504 (versi lama 3129)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn group_names_versions_and_idempotency_are_enforced() {
    let w = world().await;
    let a = w.company("Nama").await;
    let b = w.company("NamaLain").await;
    for (name, code) in [
        ("   ", "required"),
        (&*"a".repeat(101), "out_of_range"),
        ("Divisi\nIT", "invalid_format"),
    ] {
        let r = w
            .send(
                &a.hr,
                "POST",
                GROUPS,
                &json!({"corporate_participant_group_id": new_id().to_string(), "name": name}),
            )
            .await;
        assert_eq!(r.status, 422, "{name:?}: {}", r.body);
        assert_eq!(rc(&r), "1001");
        assert_eq!(field_codes(&r), [("name".into(), code.into())]);
    }
    let r = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": "00000000-0000-4000-8000-000000000000", "name": "X"}),
        )
        .await;
    assert_eq!(
        field_codes(&r),
        [(
            "corporate_participant_group_id".into(),
            "invalid_format".into()
        )]
    );
    let r = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": new_id().to_string(), "name": "X", "corporate_client_id": b.client.to_string()}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let it = w.group(&a.hr, "Divisi IT").await;
    let dup = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": new_id().to_string(), "name": " divisi it "}),
        )
        .await;
    assert_eq!(dup.status, 409, "{}", dup.body);
    assert_eq!(rc(&dup), "3128");
    assert_eq!(field_codes(&dup), [("name".into(), "duplicate".into())]);
    assert!(!dup.body.contains(&it));
    common::assert_gagal("POST", "/v1/corporate/participant-groups");
    // Perusahaan lain dengan nama sama: bukan ganda.
    w.group(&b.hr, "Divisi IT").await;

    // Ganti nama ke nama grup lain = ganda; versi lama = 3129 tanpa efek dan tanpa event.
    let hr_group = w.group(&a.hr, "Divisi HR").await;
    let r = w
        .send(
            &a.hr,
            "PUT",
            &path(&hr_group, ""),
            &json!({"version": 1, "name": "DIVISI IT"}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3128");
    common::assert_gagal(
        "PUT",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    );
    // Ganti huruf besar/kecil nama sendiri = perubahan sah.
    let r = w
        .send(
            &a.hr,
            "PUT",
            &path(&hr_group, ""),
            &json!({"version": 1, "name": "DIVISI HR"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let before = w.events(a.client).await.len();
    let stale = w
        .send(
            &a.hr,
            "PUT",
            &path(&hr_group, ""),
            &json!({"version": 1, "name": "Divisi SDM"}),
        )
        .await;
    assert_eq!(stale.status, 409, "{}", stale.body);
    assert_eq!(rc(&stale), "3129");
    assert_eq!(w.events(a.client).await.len(), before, "tanpa event");
    // Nama sama dengan versi lama tetap 3129 (versi diperiksa sebelum "tanpa perubahan").
    let stale_same = w
        .send(
            &a.hr,
            "PUT",
            &path(&hr_group, ""),
            &json!({"version": 1, "name": "DIVISI HR"}),
        )
        .await;
    assert_eq!(stale_same.status, 409, "{}", stale_same.body);
    assert_eq!(rc(&stale_same), "3129");
    assert_eq!(w.events(a.client).await.len(), before, "tanpa event");
    let r = w
        .send(
            &a.hr,
            "PUT",
            &path(&hr_group, ""),
            &json!({"version": 2, "name": ""}),
        )
        .await;
    assert_eq!(field_codes(&r), [("name".into(), "required".into())]);
    let d = w.get(&a.hr, &path(&hr_group, "")).await;
    assert_eq!(d.json()["data"]["name"], "DIVISI HR");
    assert_eq!(d.json()["data"]["version"], 2);

    // KU-05: ID sama isian lain, ID milik perusahaan lain, ID grup terhapus = 3006; jumlah grup tidak bertambah.
    let r = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": it, "name": "Divisi Lain"}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3006");
    let r = w
        .send(
            &b.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": it, "name": "Divisi IT"}),
        )
        .await;
    assert_eq!(r.status, 409, "{}", r.body);
    assert_eq!(rc(&r), "3006");
    assert!(!r.body.contains(&a.client.to_string()));
    w.send(
        &a.hr,
        "POST",
        &path(&it, "/delete"),
        &json!({"delete_reason": "Uji"}),
    )
    .await;
    let r = w
        .send(
            &a.hr,
            "POST",
            GROUPS,
            &json!({"corporate_participant_group_id": it, "name": "Divisi IT"}),
        )
        .await;
    assert_eq!(rc(&r), "3006");
    // Hapus ulang dan ganti nama grup terhapus = 404 (KU-04); alasan wajib.
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&it, "/delete"),
            &json!({"delete_reason": "Uji"}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/delete",
    );
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&hr_group, "/delete"),
            &json!({"delete_reason": "  "}),
        )
        .await;
    assert_eq!(
        field_codes(&r),
        [("delete_reason".into(), "required".into())]
    );
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_participant_group WHERE corporate_client_id = $1"#,
        a.client
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 2);

    // Daftar berhalaman kursor urut nama.
    for name in ["Gamma", "alpha", "Beta"] {
        w.group(&b.hr, name).await;
    }
    let p1 = w.get(&b.hr, &format!("{GROUPS}?limit=2")).await;
    assert_eq!(names(&p1), ["alpha", "Beta"]);
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = w
        .get(&b.hr, &format!("{GROUPS}?limit=2&cursor={cursor}"))
        .await;
    assert_eq!(names(&p2), ["Divisi IT", "Gamma"]);
    assert_eq!(p2.json()["data"]["has_more"], false);
    for bad in [
        format!("{GROUPS}?limit=0"),
        format!("{GROUPS}?limit=101"),
        format!("{GROUPS}?cursor=bukan"),
        format!("{GROUPS}?cursor={}", new_id()),
        format!("{GROUPS}?q=x"),
    ] {
        let r = w.get(&b.hr, &bad).await;
        assert_eq!(r.status, 422, "{bad}: {}", r.body);
    }
}

// trace: US-1919 AC5 (paling banyak 500 per kiriman), AC9-AC10 (ID tidak sah, terhapus, atau milik perusahaan lain =
// 404 tanpa perubahan apa pun), KEPUTUSAN-1424, KEPUTUSAN-1501
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_batches_are_bounded_and_all_or_nothing() {
    let w = world().await;
    let a = w.company("Batas").await;
    let b = w.company("BatasLain").await;
    let g = w.group(&a.hr, "Semua Pabrik").await;
    // 500 peserta sintetis langsung di database (role runtime).
    let ids: Vec<Uuid> = (0..500).map(|_| new_id()).collect();
    sqlx::query!(
        r#"INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, birth_date)
           SELECT u.id, $2, $2, $3, 'Peserta Massal', 'massal-' || u.id::text || '@contoh.co.id', DATE '1990-01-01'
           FROM unnest($1::uuid[]) AS u(id)"#,
        &ids,
        a.account,
        a.client,
    )
    .execute(&w.app)
    .await
    .unwrap();
    let raw: Vec<String> = ids.iter().map(Uuid::to_string).collect();
    let mut too_many = raw.clone();
    too_many.push(new_id().to_string());
    for (label, body, field) in [
        (
            "501 ID",
            json!({"corporate_participant_ids": too_many}),
            ("corporate_participant_ids", "out_of_range"),
        ),
        (
            "kosong",
            json!({"corporate_participant_ids": []}),
            ("corporate_participant_ids", "required"),
        ),
        (
            "bukan UUID",
            json!({"corporate_participant_ids": [raw[0], "bukan"]}),
            ("corporate_participant_ids", "invalid_format"),
        ),
    ] {
        let r = w.send(&a.hr, "POST", &path(&g, "/members"), &body).await;
        assert_eq!(r.status, 422, "{label}: {}", r.body);
        assert_eq!(
            field_codes(&r),
            [(field.0.into(), field.1.into())],
            "{label}"
        );
        common::assert_gagal(
            "POST",
            "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
        );
    }
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&g, "/members/remove"),
            &json!({"corporate_participant_ids": too_many}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    common::assert_gagal(
        "POST",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/members/remove",
    );
    assert_eq!(w.active_memberships(&g).await, 0);

    // Satu ID tidak sah = seluruh kiriman 404 tanpa keanggotaan dan tanpa event.
    let foreign = w
        .participant(&b.hr, "Orang Lain", "lain@contoh.co.id", &[])
        .await;
    let gone = w
        .participant(&a.hr, "Sudah Pergi", "pergi@contoh.co.id", &[])
        .await;
    w.send(
        &a.hr,
        "POST",
        &format!("{PARTICIPANTS}/{gone}/delete"),
        &json!({"delete_reason": "Resign"}),
    )
    .await;
    let before = w.events(a.client).await.len();
    for (label, bad) in [
        ("perusahaan lain", foreign.clone()),
        ("tidak ada", new_id().to_string()),
        ("terhapus", gone.clone()),
    ] {
        for rest in ["/members", "/members/remove"] {
            let r = w
                .send(
                    &a.hr,
                    "POST",
                    &path(&g, rest),
                    &members(&[&raw[0], &raw[1], &bad]),
                )
                .await;
            assert_eq!(r.status, 404, "{label} {rest}: {}", r.body);
            assert_eq!(rc(&r), "3001", "{label}");
            assert!(!r.body.contains(&foreign));
        }
    }
    assert_eq!(w.active_memberships(&g).await, 0);
    assert_eq!(w.events(a.client).await.len(), before);
    assert!(
        w.events(b.client)
            .await
            .iter()
            .all(|e| e["action_name"] == "corporate_participant_created")
    );

    // Tepat 500 ID diterima dalam satu kiriman.
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&g, "/members"),
            &json!({"corporate_participant_ids": raw}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["changed_count"], 500);
    assert_eq!(r.json()["data"]["member_count"], 500);
    let list = w.get(&a.hr, GROUPS).await;
    assert_eq!(list.json()["data"]["items"][0]["member_count"], 500);
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&g, "/members/remove"),
            &json!({"corporate_participant_ids": raw[..250]}),
        )
        .await;
    assert_eq!(r.json()["data"]["changed_count"], 250);
    assert_eq!(w.active_memberships(&g).await, 250);
}

// trace: US-1919 AC9, AC10, US-1918 AC11, KU-03, ADR-028 butir 1 (isolasi tenant; negatif T1), CR-051 §6.1 (FK
// komposit tenant)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn other_company_groups_are_not_found_and_never_linked() {
    let w = world().await;
    let a = w.company("Penyerang").await;
    let b = w.company("Korban").await;
    let theirs = w.group(&b.hr, "Rahasia Korban").await;
    let their_p = w
        .participant(&b.hr, "Karyawan Korban", "korban@contoh.co.id", &[&theirs])
        .await;
    let mine = w.group(&a.hr, "Grup Sendiri").await;
    let my_p = w
        .participant(&a.hr, "Karyawan Sendiri", "sendiri@contoh.co.id", &[])
        .await;

    let foreign = w.get(&a.hr, &path(&theirs, "")).await;
    let unknown = w.get(&a.hr, &path(&new_id().to_string(), "")).await;
    let malformed = w.get(&a.hr, &path("bukan-uuid", "")).await;
    for (label, r) in [
        ("milik B", &foreign),
        ("tidak ada", &unknown),
        ("bukan UUID", &malformed),
    ] {
        assert_eq!(r.status, 404, "{label}: {}", r.body);
        assert_eq!(rc(r), "3001", "{label}");
    }
    assert_eq!(foreign.body, unknown.body, "tidak dapat dibedakan");
    common::assert_gagal(
        "GET",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}",
    );
    for (method, rest, body) in [
        ("PUT", "", json!({"version": 1, "name": "Diambil Alih"})),
        ("POST", "/delete", json!({"delete_reason": "Serang"})),
        ("POST", "/members", members(&[&my_p])),
        ("POST", "/members/remove", members(&[&their_p])),
    ] {
        let r = w.send(&a.hr, method, &path(&theirs, rest), &body).await;
        assert_eq!(r.status, 404, "{method} {rest}: {}", r.body);
        assert_eq!(rc(&r), "3001");
        assert!(!r.body.contains("Rahasia") && !r.body.contains(&their_p));
    }
    let r = w.get(&a.hr, &path(&theirs, "/members")).await;
    assert_eq!(r.status, 404, "{}", r.body);
    common::assert_gagal(
        "GET",
        "/v1/corporate/participant-groups/{corporate_participant_group_id}/members",
    );
    // Peserta B ke grup sendiri: 404 tanpa keanggotaan.
    let r = w
        .send(
            &a.hr,
            "POST",
            &path(&mine, "/members"),
            &members(&[&their_p]),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.active_memberships(&mine).await, 0);
    // Saringan daftar peserta dan grup saat tambah peserta dengan grup B: 404, peserta tidak dibuat (US-1918 AC11).
    let r = w
        .get(&a.hr, &format!("{PARTICIPANTS}?group_id={theirs}"))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(rc(&r), "3001");
    common::assert_gagal("GET", "/v1/corporate/participants");
    let pid = new_id();
    let r = w
        .send(
            &a.hr,
            "POST",
            PARTICIPANTS,
            &json!({"corporate_participant_id": pid.to_string(), "full_name": "Baru", "email": "baru@contoh.co.id",
                    "birth_date": "1990-05-17", "group_ids": [mine, theirs]}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(rc(&r), "3001");
    // Grup sendiri yang sudah dihapus saat tambah peserta (KU-04): 404, peserta tidak dibuat.
    let old = w.group(&a.hr, "Grup Lama").await;
    w.send(
        &a.hr,
        "POST",
        &path(&old, "/delete"),
        &json!({"delete_reason": "Uji"}),
    )
    .await;
    let r = w
        .send(
            &a.hr,
            "POST",
            PARTICIPANTS,
            &json!({"corporate_participant_id": pid.to_string(), "full_name": "Baru", "email": "baru@contoh.co.id",
                    "birth_date": "1990-05-17", "group_ids": [mine, old]}),
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    for (label, bad) in [
        (
            "lebih dari 50",
            json!((0..51).map(|_| new_id().to_string()).collect::<Vec<_>>()),
        ),
        ("bukan UUID", json!(["x"])),
    ] {
        let r = w
            .send(
                &a.hr,
                "POST",
                PARTICIPANTS,
                &json!({"corporate_participant_id": pid.to_string(), "full_name": "Baru", "email": "baru@contoh.co.id",
                        "birth_date": "1990-05-17", "group_ids": bad}),
            )
            .await;
        assert_eq!(r.status, 422, "{label}: {}", r.body);
        assert_eq!(field_codes(&r)[0].0, "group_ids", "{label}");
    }
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_participant WHERE id = $1"#,
        pid
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 0, "tanpa peserta setengah jadi");
    assert_eq!(w.active_memberships(&mine).await, 0);
    // Grup terhapus: anggota dan saringan 404 (AC10).
    let r = w
        .send(&a.hr, "POST", &path(&old, "/members"), &members(&[&my_p]))
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(w.get(&a.hr, &path(&old, "/members")).await.status, 404);

    // Database menolak keanggotaan lintas perusahaan walau filter aplikasi terlewat (FK komposit tenant).
    let err = sqlx::query!(
        "INSERT INTO app.corporate_participant_group_member \
           (id, corporate_client_id, corporate_participant_group_id, corporate_participant_id) VALUES ($1, $2, $3, $4)",
        new_id(),
        a.client,
        Uuid::parse_str(&mine).unwrap(),
        Uuid::parse_str(&their_p).unwrap(),
    )
    .execute(&w.app)
    .await
    .unwrap_err();
    assert_eq!(
        err.as_database_error().and_then(|d| d.constraint()),
        Some("fk_corp_pgroup_member_participant_id_client_id")
    );

    // B tidak berubah: grup, nama, anggota, dan tanpa event dari percobaan A.
    let own = w.get(&b.hr, &path(&theirs, "")).await;
    assert_eq!(own.status, 200, "{}", own.body);
    assert_eq!(own.json()["data"]["name"], "Rahasia Korban");
    assert_eq!(own.json()["data"]["version"], 1);
    assert_eq!(own.json()["data"]["member_count"], 1);
    let b_actions: Vec<String> = w
        .events(b.client)
        .await
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        b_actions,
        [
            "corporate_participant_group_created",
            "corporate_participant_created",
            "corporate_participant_group_members_added"
        ]
    );
    let list = w.get(&a.hr, GROUPS).await;
    assert!(!list.body.contains("Rahasia") && !list.body.contains(&theirs));
}

// trace: US-1919 AC11 (perusahaan tidak Aktif seperti US-1905 AC4), ADR-011, ADR-027
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inactive_companies_and_missing_tokens_are_rejected() {
    let w = world().await;
    for path in [GROUPS.to_string(), format!("{GROUPS}/{}", new_id())] {
        let r = common::request(w.addr, "GET", &path, &[]).await;
        assert_eq!(r.status, 401, "{path}: {}", r.body);
    }
    for (status, expected, label) in [
        ("pending_verification", 403, "Menunggu verifikasi"),
        ("rejected", 403, "Ditolak"),
        ("inactive", 401, "Nonaktif"),
    ] {
        let client = insert_client(&w.app, status, &format!("PT {label} {}", random_hex(3))).await;
        let (hr, _) = insert_hr(&w.app, client).await;
        let r = w.get(&hr, GROUPS).await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        let r = w
            .send(
                &hr,
                "POST",
                GROUPS,
                &json!({"corporate_participant_group_id": new_id().to_string(), "name": "Grup"}),
            )
            .await;
        assert_eq!(r.status, expected, "{label}: {}", r.body);
        let n: i64 = sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_participant_group WHERE corporate_client_id = $1"#,
            client
        )
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(n, 0, "{label}");
    }
}

impl World {
    /// Jumlah keanggotaan aktif perusahaan `client` yang menunjuk grup atau peserta yang sudah terhapus (harus nol).
    async fn orphan_memberships(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!"
               FROM app.corporate_participant_group_member m
               JOIN app.corporate_participant_group g ON g.id = m.corporate_participant_group_id
               JOIN app.corporate_participant p ON p.id = m.corporate_participant_id
               WHERE m.corporate_client_id = $1 AND m.deleted_at IS NULL
                 AND (g.deleted_at IS NOT NULL OR p.deleted_at IS NOT NULL)"#,
            client,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

/// Huruf `A`-`Z` untuk angka kecil (nama peserta tidak boleh berisi angka, US-105 AC1a).
fn letter(n: usize) -> char {
    char::from(b'A' + u8::try_from(n % 26).unwrap())
}

// trace: TD-530 (uji konkurensi tambah anggota vs hapus grup/hapus peserta), US-1919 AC5, AC7, US-1918 AC10,
// KEPUTUSAN-1426 (keanggotaan berakhir di transaksi yang sama), KEPUTUSAN-1501 (kunci grup lalu peserta)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_member_changes_never_leave_active_memberships_on_deleted_rows() {
    let w = world().await;
    let a = w.company("Konkuren").await;
    let reason = json!({"delete_reason": "Uji konkurensi"});
    for round in 0..12 {
        let gid = w.group(&a.hr, &format!("Grup konkuren {round}")).await;
        let mut ps = Vec::new();
        for i in 0..3 {
            ps.push(
                w.participant(
                    &a.hr,
                    &format!("Peserta Konkuren {}{}", letter(round), letter(i)),
                    &format!("konkuren-{round}-{i}-{}@contoh.co.id", random_hex(3)),
                    &[],
                )
                .await,
            );
        }
        let refs: Vec<&str> = ps.iter().map(String::as_str).collect();
        let new_id_p = new_id().to_string();
        let new_person = json!({
            "corporate_participant_id": new_id_p,
            "full_name": format!("Peserta Baru {}", letter(round)),
            "email": format!("baru-{round}-{}@contoh.co.id", random_hex(3)),
            "birth_date": "1990-05-17",
            "group_ids": [gid],
        });
        let (members_a, members_b) = (members(&refs[..2]), members(&refs[1..]));
        let (members_path, group_delete_path) = (path(&gid, "/members"), path(&gid, "/delete"));
        let participant_delete_path = format!("{PARTICIPANTS}/{}/delete", ps[1]);
        let (add_a, add_b, del_group, del_participant, create) = tokio::join!(
            w.send(&a.hr, "POST", &members_path, &members_a),
            w.send(&a.hr, "POST", &members_path, &members_b),
            w.send(&a.hr, "POST", &group_delete_path, &reason),
            w.send(&a.hr, "POST", &participant_delete_path, &reason),
            w.send(&a.hr, "POST", PARTICIPANTS, &new_person),
        );
        for (name, r) in [
            ("tambah A", &add_a),
            ("tambah B", &add_b),
            ("hapus grup", &del_group),
            ("hapus peserta", &del_participant),
            ("buat peserta", &create),
        ] {
            assert!(
                matches!(r.status, 200 | 201 | 404),
                "ronde {round} {name}: status {} (bukan 5xx/kebuntuan): {}",
                r.status,
                r.body
            );
        }
        // Hapus menang selalu (tidak ada yang menolaknya karena kunci).
        assert_eq!(del_group.status, 200, "{}", del_group.body);
        assert_eq!(del_participant.status, 200, "{}", del_participant.body);
        assert_eq!(
            w.orphan_memberships(a.client).await,
            0,
            "ronde {round}: keanggotaan aktif pada grup atau peserta terhapus"
        );
        assert_eq!(w.active_memberships(&gid).await, 0, "ronde {round}");
    }
}
