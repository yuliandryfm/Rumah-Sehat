//! CR-054 paket 2 Bagian A (T1; adendum ADR-028 2026-12-08; KEPUTUSAN-1586, KEPUTUSAN-1587; jawaban pemilik Q4):
//! peran Super Admin HR dan ubah kontak kantor lewat proses `api` lengkap (router produksi, resolver akun dan pembaca
//! keanggotaan sungguhan) terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`).
//! Tanpa variabel `RS_TEST_DB_*` test GAGAL.
//!
//! Yang diuji: Super Admin menaikkan, menurunkan, dan mundur (riwayat `corporate_member_role_event`, E-11
//! `corporate_member_role_changed` tanpa PII); Super Admin aktif terakhir tidak dapat mundur (`409` `3134`, E-11 gagal);
//! peran sama `422`; HR biasa `403` `2003` untuk ubah peran dan ubah kontak; keanggotaan perusahaan lain `404` `3001`;
//! dua Super Admin saling menurunkan bersamaan menyisakan tepat satu Super Admin; ubah alamat/telepon kantor oleh Super
//! Admin (baris `corporate_client_contact_change`, E-10 `corporate_client_contact_changed` tanpa NIB/NPWP/email),
//! perusahaan belum Aktif `403`, isian kosong/sama/tak dikenal `422`; email ubah kontak ke semua HR aktif perusahaan
//! (KEPUTUSAN-1618, TD-605), tidak ke HR belum aktif/nonaktif atau perusahaan lain, tidak saat ditolak atau tanpa
//! perubahan; email ubah peran Super Admin HR (dijadikan, dicabut, mundur) ke semua HR aktif perusahaan (usulan
//! KEPUTUSAN-1970, TD-605 sisa), tidak saat ditolak dan tidak lintas perusahaan.
//!
//! Isolasi lintas perusahaan untuk kedua endpoint juga dijalankan harness `corporate_isolation.rs`; undangan "jadikan
//! Super Admin" di `corporate_hr_invite.rs`; penolakan J3 setelah ubah telepon di `corporate_access_recovery_staff.rs`.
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

const CONTACT: &str = "/v1/corporate/company-profile/contact";

fn role_path(member: Uuid) -> String {
    format!("/v1/corporate/members/{member}/role")
}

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

/// Perusahaan uji; mengembalikan (ID, NIB, NPWP).
async fn insert_client(pool: &PgPool, status: &str) -> (Uuid, String, String) {
    let id = new_id();
    // Angka sintetis 13/16 digit seperti data asli supaya pemeriksa deret digit audit bermakna.
    let nib = format!("8{:012}", u64::from_str_radix(&random_hex(4), 16).unwrap());
    let npwp = format!("9{:015}", u64::from_str_radix(&random_hex(6), 16).unwrap());
    sqlx::query!(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji No. 1', '0210000000', $5, 'self_registered')",
        id,
        format!("PT Uji Super Admin {}", random_hex(4)),
        nib,
        npwp,
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    (id, nib, npwp)
}

#[derive(Clone)]
struct Hr {
    account_id: Uuid,
    member_id: Uuid,
    subject: String,
    email: String,
}

async fn insert_member(pool: &PgPool, client_id: Uuid, role: &str) -> Hr {
    insert_member_with_status(pool, client_id, role, "active").await
}

async fn insert_member_with_status(pool: &PgPool, client_id: Uuid, role: &str, status: &str) -> Hr {
    let account_id = new_id();
    let subject = format!("hr-{}", random_hex(8));
    let email = format!("{subject}@example.com");
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, $4, now())",
        account_id,
        subject,
        email,
        status,
    )
    .execute(pool)
    .await
    .unwrap();
    let member_id = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, member_role) VALUES ($1, $2, $3, $4)",
        member_id,
        account_id,
        client_id,
        role,
    )
    .execute(pool)
    .await
    .unwrap();
    Hr {
        account_id,
        member_id,
        subject,
        email,
    }
}

async fn admin(pool: &PgPool, client: Uuid) -> Hr {
    insert_member(pool, client, "super_admin").await
}

async fn regular(pool: &PgPool, client: Uuid) -> Hr {
    insert_member(pool, client, "hr").await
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

impl World {
    fn bearer(&self, hr: &Hr) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &hr.subject)
        )
    }

    async fn set_role(&self, actor: &Hr, member: Uuid, role: &str) -> Resp {
        common::request_json(
            self.addr,
            "PUT",
            &role_path(member),
            &[&self.bearer(actor)],
            &json!({ "role": role }),
        )
        .await
    }

    async fn patch_contact(&self, actor: &Hr, body: &Value) -> Resp {
        common::request_json(self.addr, "PATCH", CONTACT, &[&self.bearer(actor)], body).await
    }

    async fn role(&self, hr: &Hr) -> String {
        sqlx::query_scalar!(
            "SELECT member_role FROM app.corporate_member WHERE id = $1",
            hr.member_id
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Riwayat peran keanggotaan: (sebelum, sesudah, alasan, pelaku), urut waktu.
    async fn history(&self, hr: &Hr) -> Vec<(Option<String>, String, String, Option<Uuid>)> {
        sqlx::query!(
            r#"SELECT previous_role, new_role AS "new_role!", reason AS "reason!", created_by
               FROM app.corporate_member_role_event WHERE corporate_member_id = $1 ORDER BY created_at, id"#,
            hr.member_id
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.previous_role, r.new_role, r.reason, r.created_by))
        .collect()
    }

    async fn super_admins(&self, client: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.corporate_member m JOIN app.account a ON a.id = m.account_id
               WHERE m.corporate_client_id = $1 AND m.deleted_at IS NULL AND a.status = 'active'
                 AND m.member_role = 'super_admin'"#,
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Event audit untuk objek `id`, urut waktu.
    async fn events(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn contact(&self, client: Uuid) -> (String, String) {
        let r = sqlx::query!(
            "SELECT office_address, office_phone FROM app.corporate_client WHERE id = $1",
            client
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.office_address, r.office_phone)
    }

    async fn contact_changes(&self, client: Uuid) -> Vec<(Option<String>, Option<String>, Uuid)> {
        sqlx::query!(
            "SELECT previous_office_address, previous_office_phone, created_by \
             FROM app.corporate_client_contact_change WHERE corporate_client_id = $1 ORDER BY created_at, id",
            client
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.previous_office_address, r.previous_office_phone, r.created_by))
        .collect()
    }
}

/// Job email ubah kontak kantor perusahaan `client`: (ID baris perubahan dari kunci dedupe, ID akun penerima, payload
/// utuh), urut akun. Satu job per HR aktif per perubahan (KEPUTUSAN-1618).
async fn contact_mail_jobs(pool: &PgPool, client: Uuid) -> Vec<(String, String, Value)> {
    let mut rows: Vec<(String, String, Value)> = sqlx::query!(
        r#"SELECT dedupe_key AS "dedupe_key!", payload AS "payload!" FROM app.job
           WHERE job_type = 'notification_corporate_email'
             AND dedupe_key LIKE 'notification_corporate_email:corporate_office_contact_changed:%'
             AND payload ->> 'corporate_client_id' = $1"#,
        client.to_string(),
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| {
        let parts: Vec<&str> = r.dedupe_key.split(':').collect();
        assert_eq!(parts.len(), 4, "{}", r.dedupe_key);
        assert_eq!(parts[3], r.payload["account_id"].as_str().unwrap());
        (parts[2].to_string(), parts[3].to_string(), r.payload)
    })
    .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rows
}

fn code(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

fn role_events(evs: &[Value]) -> Vec<&Value> {
    evs.iter()
        .filter(|e| e["action_name"] == "corporate_member_role_changed")
        .collect()
}

// trace: CR-054 P2 (KEPUTUSAN-1587: Super Admin menaikkan/menurunkan; boleh lebih dari satu; mundur kecuali terakhir;
// adendum ADR-028 butir 4-5: riwayat peran append-only dan E-11)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_promotes_demotes_and_resigns_with_history_and_audit() {
    let w = world().await;
    let (client, nib, npwp) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;

    // Naikkan B.
    let r = w.set_role(&a, b.member_id, "super_admin").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        r.json()["data"],
        json!({ "corporate_member_id": b.member_id.to_string(), "role": "super_admin" })
    );
    assert_eq!(w.role(&b).await, "super_admin");
    // B kini Super Admin: daftar memuat perannya, dan B sendiri dapat menurunkan A (dua Super Admin).
    let r = w.set_role(&b, a.member_id, "hr").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.role(&a).await, "hr");
    // A (kini HR biasa) tidak dapat menaikkan dirinya kembali.
    let r = w.set_role(&a, a.member_id, "super_admin").await;
    assert_eq!(
        (r.status, code(&r)),
        (403, "2003".to_string()),
        "{}",
        r.body
    );
    // B menaikkan A lagi, lalu B mundur.
    assert_eq!(w.set_role(&b, a.member_id, "super_admin").await.status, 200);
    let r = w.set_role(&b, b.member_id, "hr").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.role(&b).await, "hr");
    assert_eq!(w.super_admins(client).await, 1);

    // Super Admin aktif terakhir (A) tidak dapat mundur: 409 3134, tanpa efek.
    let r = w.set_role(&a, a.member_id, "hr").await;
    assert_eq!(
        (r.status, code(&r)),
        (409, "3134".to_string()),
        "{}",
        r.body
    );
    assert_eq!(w.role(&a).await, "super_admin");
    // Peran sama: 422 tanpa efek.
    let r = w.set_role(&a, a.member_id, "super_admin").await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "role",
        "{}",
        r.body
    );

    assert_eq!(
        w.history(&b).await,
        vec![
            (
                Some("hr".into()),
                "super_admin".into(),
                "promoted".into(),
                Some(a.account_id)
            ),
            (
                Some("super_admin".into()),
                "hr".into(),
                "resigned".into(),
                Some(b.account_id)
            ),
        ]
    );
    assert_eq!(
        w.history(&a).await,
        vec![
            (
                Some("super_admin".into()),
                "hr".into(),
                "demoted".into(),
                Some(b.account_id)
            ),
            (
                Some("hr".into()),
                "super_admin".into(),
                "promoted".into(),
                Some(b.account_id)
            ),
        ]
    );

    // Audit E-11: sukses dengan before/after peran; gagal dengan kode alasan; tanpa PII.
    let evs_b = w.events(b.account_id).await;
    let evs_a = w.events(a.account_id).await;
    let tenant = client.to_string();
    for evs in [&evs_a, &evs_b] {
        audit_support::assert_corporate_events_clean(
            evs,
            &["e_11"],
            Some(&tenant),
            &[
                a.email.as_str(),
                b.email.as_str(),
                nib.as_str(),
                npwp.as_str(),
            ],
        );
    }
    let b_roles = role_events(&evs_b);
    assert_eq!(b_roles.len(), 2);
    assert_eq!(b_roles[0]["outcome"], "success");
    assert_eq!(b_roles[0]["before_values"]["member_role"], "hr");
    assert_eq!(b_roles[0]["after_values"]["member_role"], "super_admin");
    assert_eq!(b_roles[0]["actor_account_id"], a.account_id.to_string());
    assert_eq!(b_roles[1]["after_values"]["member_role"], "hr");
    let a_roles = role_events(&evs_a);
    let outcomes: Vec<(&str, &str)> = a_roles
        .iter()
        .map(|e| {
            (
                e["outcome"].as_str().unwrap(),
                e["outcome_reason_code"].as_str().unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        outcomes,
        vec![
            ("success", ""),
            ("success", ""),
            ("failure", "last_super_admin"),
            ("failure", "role_unchanged"),
        ]
    );
    common::assert_sukses("PUT", "/v1/corporate/members/{corporate_member_id}/role");
    common::assert_gagal("PUT", "/v1/corporate/members/{corporate_member_id}/role");
}

// trace: CR-054 P2 (KEPUTUSAN-1587: HR biasa ditolak menaikkan/menurunkan siapa pun, termasuk dirinya; 403 dari
// kebijakan rute, tanpa efek dan tanpa event)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn regular_hr_cannot_change_roles() {
    let w = world().await;
    let (client, _, _) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;
    let c = regular(&w.app, client).await;
    for (target, role) in [
        (&a, "hr"),
        (&b, "super_admin"),
        (&c, "super_admin"),
        (&a, "super_admin"),
    ] {
        let r = w.set_role(&b, target.member_id, role).await;
        assert_eq!(
            (r.status, code(&r)),
            (403, "2003".to_string()),
            "{}",
            r.body
        );
    }
    assert_eq!(
        (w.role(&a).await, w.role(&b).await, w.role(&c).await),
        ("super_admin".into(), "hr".into(), "hr".into())
    );
    for hr in [&a, &b, &c] {
        assert!(w.history(hr).await.is_empty());
        assert!(role_events(&w.events(hr.account_id).await).is_empty());
    }
}

// trace: CR-054 P2 (ADR-028 butir 1: keanggotaan perusahaan lain, tidak ada, atau ID rusak = 404 3001 sebelum badan
// dibaca; badan tidak sah 422; HR nonaktif tidak dapat dinaikkan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreign_unknown_inactive_and_invalid_role_requests_are_rejected() {
    let w = world().await;
    let (client, _, _) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;
    let (other, _, _) = insert_client(&w.app, "active").await;
    let foreign = regular(&w.app, other).await;

    for path in [
        role_path(foreign.member_id),
        role_path(new_id()),
        "/v1/corporate/members/bukan-uuid/role".to_string(),
    ] {
        for body in [json!({ "role": "super_admin" }), json!({ "role": "raja" })] {
            let r = common::request_json(w.addr, "PUT", &path, &[&w.bearer(&a)], &body).await;
            assert_eq!(
                (r.status, code(&r)),
                (404, "3001".to_string()),
                "{path}: {}",
                r.body
            );
        }
    }
    assert_eq!(w.role(&foreign).await, "hr");

    for body in [
        json!({ "role": "raja" }),
        json!({}),
        json!({ "role": "super_admin", "corporate_client_id": other.to_string() }),
    ] {
        let r = common::request_json(
            w.addr,
            "PUT",
            &role_path(b.member_id),
            &[&w.bearer(&a)],
            &body,
        )
        .await;
        assert_eq!(r.status, 422, "{body}: {}", r.body);
    }
    assert_eq!(w.role(&b).await, "hr");

    // HR yang sudah dinonaktifkan tidak dapat dinaikkan (409 3005).
    sqlx::query!(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
        b.account_id
    )
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.set_role(&a, b.member_id, "super_admin").await;
    assert_eq!(
        (r.status, code(&r)),
        (409, "3005".to_string()),
        "{}",
        r.body
    );
    assert_eq!(w.role(&b).await, "hr");
}

// trace: CR-054 P2 (adendum ADR-028 butir 4, pola KEPUTUSAN-290): dua Super Admin saling menurunkan bersamaan;
// kunci tabel menyerialkan sehingga tepat satu berhasil dan tepat satu Super Admin tersisa
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_super_admins_demoting_each_other_concurrently_leave_exactly_one() {
    let w = Arc::new(world().await);
    for _ in 0..5 {
        let (client, _, _) = insert_client(&w.app, "active").await;
        let a = admin(&w.app, client).await;
        let b = admin(&w.app, client).await;
        let (w1, w2) = (Arc::clone(&w), Arc::clone(&w));
        let (a1, b1, a2, b2) = (a.clone(), b.clone(), a.clone(), b.clone());
        let t1 = tokio::spawn(async move { w1.set_role(&a1, b1.member_id, "hr").await });
        let t2 = tokio::spawn(async move { w2.set_role(&b2, a2.member_id, "hr").await });
        let (r1, r2) = (t1.await.unwrap(), t2.await.unwrap());
        let mut statuses = [r1.status, r2.status];
        statuses.sort_unstable();
        assert_eq!(statuses[0], 200, "{} / {}", r1.body, r2.body);
        // Yang kalah: sudah HR biasa saat middleware (403 2003) atau di bawah kunci (403 2003), atau sasaran kini
        // Super Admin terakhir (409 3134).
        let loser = if r1.status == 200 { &r2 } else { &r1 };
        assert!(
            matches!(
                (loser.status, code(loser).as_str()),
                (403, "2003") | (409, "3134")
            ),
            "{}",
            loser.body
        );
        assert_eq!(
            w.super_admins(client).await,
            1,
            "tepat satu Super Admin tersisa"
        );
    }
}

// trace: CR-054 P2 (Q4: Super Admin mengubah alamat dan telepon kantor langsung dengan audit; adendum ADR-028 butir 6;
// NPWP tidak pernah di audit)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_changes_office_contact_with_history_and_clean_audit() {
    let w = world().await;
    let (client, nib, npwp) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;

    let r = w
        .patch_contact(&a, &json!({ "office_phone": " 0215550199 " }))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(
        r.json()["data"],
        json!({ "office_address": "Jl. Uji No. 1", "office_phone": "0215550199" })
    );
    assert_eq!(
        w.contact(client).await,
        ("Jl. Uji No. 1".into(), "0215550199".into())
    );
    let r = w
        .patch_contact(
            &a,
            &json!({ "office_address": "Jl. Baru Raya, Jakarta Selatan", "office_phone": "0215550199" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.contact_changes(client).await,
        vec![
            (None, Some("0210000000".into()), a.account_id),
            (Some("Jl. Uji No. 1".into()), None, a.account_id),
        ],
        "hanya field yang benar-benar berubah"
    );
    // Profil perusahaan menampilkan kontak baru.
    let p = common::request(
        w.addr,
        "GET",
        "/v1/corporate/company-profile",
        &[&w.bearer(&a)],
    )
    .await;
    assert_eq!(
        p.json()["data"]["office_address"],
        "Jl. Baru Raya, Jakarta Selatan"
    );

    let evs: Vec<Value> = w
        .events(client)
        .await
        .into_iter()
        .filter(|e| e["action_name"] == audit_support::CORPORATE_CONTACT_ACTION)
        .collect();
    assert_eq!(evs.len(), 2);
    audit_support::assert_events_complete(&evs, &["e_10"]);
    audit_support::assert_corporate_contact_events_clean(
        &evs,
        &["e_10"],
        &client.to_string(),
        &[nib.as_str(), npwp.as_str(), a.email.as_str()],
    );
    assert_eq!(
        evs[0]["after_values"]
            .as_object()
            .unwrap()
            .keys()
            .collect::<Vec<_>>(),
        vec!["office_phone"]
    );
    assert_eq!(
        evs[1]["after_values"]["office_address"],
        "Jl. Baru Raya, Jakarta Selatan"
    );
    assert_eq!(evs[1]["before_values"]["office_address"], "Jl. Uji No. 1");
    for e in &evs {
        assert_eq!(e["actor_account_id"], a.account_id.to_string());
        assert_eq!(e["outcome"], "success");
    }
    common::assert_sukses("PATCH", "/v1/corporate/company-profile/contact");
}

// trace: CR-054 P2 (KEPUTUSAN-1587: HR biasa profil hanya baca, 403; perusahaan belum Aktif 403; isian kosong, sama,
// atau memuat field tak dikenal seperti NPWP 422; semuanya tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn contact_change_is_rejected_for_regular_hr_unverified_company_and_invalid_input() {
    let w = world().await;
    let (client, _, _) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;
    let (pending, _, _) = insert_client(&w.app, "pending_verification").await;
    let p = admin(&w.app, pending).await;

    let good = json!({ "office_address": "Jl. Tidak Boleh No. 9" });
    let r = w.patch_contact(&b, &good).await;
    assert_eq!(
        (r.status, code(&r)),
        (403, "2003".to_string()),
        "{}",
        r.body
    );
    let r = w.patch_contact(&p, &good).await;
    assert_eq!(
        (r.status, code(&r)),
        (403, "2003".to_string()),
        "{}",
        r.body
    );

    for body in [
        json!({}),
        json!({ "office_address": "   " }),
        json!({ "office_phone": "" }),
        json!({ "office_address": "x".repeat(501) }),
        json!({ "office_phone": "0".repeat(33) }),
        json!({ "office_address": "Jl. Uji No. 1" }),
        json!({ "office_phone": "0210000000", "office_address": "Jl. Uji No. 1" }),
        json!({ "npwp": "1234567890123456" }),
        json!({ "legal_name": "PT Lain" }),
    ] {
        let r = w.patch_contact(&a, &body).await;
        assert_eq!(r.status, 422, "{body}: {}", r.body);
    }
    assert_eq!(
        w.contact(client).await,
        ("Jl. Uji No. 1".into(), "0210000000".into())
    );
    assert!(w.contact_changes(client).await.is_empty());
    assert!(w.contact_changes(pending).await.is_empty());
    assert!(
        contact_mail_jobs(&w.app, client).await.is_empty(),
        "penolakan tanpa email"
    );
    assert!(contact_mail_jobs(&w.app, pending).await.is_empty());
    common::assert_gagal("PATCH", "/v1/corporate/company-profile/contact");
}

// trace: CR-054 P2 Bagian A (KEPUTUSAN-1618, TD-605: ubah alamat/telepon kantor mengirim email ke semua HR aktif
// perusahaan termasuk pengubah, di transaksi yang sama; HR belum aktif/nonaktif dan perusahaan lain tidak; tanpa
// perubahan tidak ada email; job hanya memuat kode kejadian dan ID)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn office_contact_change_emails_every_active_hr_of_the_company_only() {
    let w = world().await;
    let (client, nib, npwp) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;
    let pending = insert_member_with_status(&w.app, client, "hr", "pending_activation").await;
    let inactive = insert_member_with_status(&w.app, client, "hr", "inactive").await;
    let (other, _, _) = insert_client(&w.app, "active").await;
    let o = admin(&w.app, other).await;

    let r = w
        .patch_contact(
            &a,
            &json!({ "office_address": "Jl. Notifikasi No. 7, Jakarta", "office_phone": "0215550123" }),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let changes: Vec<String> = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_client_contact_change WHERE corporate_client_id = $1 ORDER BY created_at, id",
        client
    )
    .fetch_all(&w.app)
    .await
    .unwrap()
    .into_iter()
    .map(|id| id.to_string())
    .collect();
    assert_eq!(changes.len(), 1);
    let mut expected = vec![a.account_id.to_string(), b.account_id.to_string()];
    expected.sort();
    let jobs = contact_mail_jobs(&w.app, client).await;
    assert_eq!(
        jobs.iter().map(|j| j.1.clone()).collect::<Vec<_>>(),
        expected,
        "semua HR aktif termasuk pengubah; belum aktif/nonaktif tidak"
    );
    for (subject, account, payload) in &jobs {
        assert_eq!(subject, &changes[0], "dedupe per baris perubahan");
        assert_ne!(account, &pending.account_id.to_string());
        assert_ne!(account, &inactive.account_id.to_string());
        assert_eq!(
            payload,
            &json!({
                "event": "corporate_office_contact_changed",
                "account_id": account,
                "corporate_client_id": client.to_string(),
            })
        );
        let raw = payload.to_string();
        for leak in ["Notifikasi", "0215550123", nib.as_str(), npwp.as_str(), "@"] {
            assert!(!raw.contains(leak), "{leak}");
        }
    }
    assert!(
        contact_mail_jobs(&w.app, other).await.is_empty(),
        "perusahaan lain"
    );
    assert!(
        !jobs.iter().any(|j| j.1 == o.account_id.to_string()),
        "HR perusahaan lain"
    );

    // Tanpa perubahan (isian sama dengan data tersimpan): 422, tanpa baris dan tanpa email baru.
    let r = w
        .patch_contact(&a, &json!({ "office_phone": "0215550123" }))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(contact_mail_jobs(&w.app, client).await.len(), 2);

    // Perubahan berikutnya (oleh Super Admin lain pun sama) = kejadian baru, email baru ke semua HR aktif.
    let r = w
        .patch_contact(&a, &json!({ "office_phone": "0215550124" }))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let jobs = contact_mail_jobs(&w.app, client).await;
    assert_eq!(jobs.len(), 4);
    assert_eq!(
        jobs.iter()
            .map(|j| j.0.clone())
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        2,
        "satu set job per perubahan"
    );
}

/// Job email ubah peran Super Admin HR perusahaan `client`: (ID baris riwayat peran dari kunci dedupe, ID akun
/// penerima, payload utuh), urut subjek lalu akun (KEPUTUSAN-1970).
async fn role_mail_jobs(pool: &PgPool, client: Uuid) -> Vec<(String, String, Value)> {
    let mut rows: Vec<(String, String, Value)> = sqlx::query!(
        r#"SELECT dedupe_key AS "dedupe_key!", payload AS "payload!" FROM app.job
           WHERE job_type = 'notification_corporate_email'
             AND dedupe_key LIKE 'notification_corporate_email:corporate_member_role_changed:%'
             AND payload ->> 'corporate_client_id' = $1"#,
        client.to_string(),
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|r| {
        let parts: Vec<&str> = r.dedupe_key.split(':').collect();
        assert_eq!(parts.len(), 4, "{}", r.dedupe_key);
        assert_eq!(parts[3], r.payload["account_id"].as_str().unwrap());
        (parts[2].to_string(), parts[3].to_string(), r.payload)
    })
    .collect();
    rows.sort_by(|a, b| (&a.0, &a.1).cmp(&(&b.0, &b.1)));
    rows
}

/// ID baris riwayat peran perusahaan `client` hasil ubah peran oleh HR (bukan backfill, undangan, atau Verifikator),
/// urut waktu.
async fn role_change_event_ids(pool: &PgPool, client: Uuid) -> Vec<String> {
    sqlx::query_scalar!(
        "SELECT id FROM app.corporate_member_role_event \
         WHERE corporate_client_id = $1 AND reason IN ('promoted', 'demoted', 'resigned') ORDER BY created_at, id",
        client
    )
    .fetch_all(pool)
    .await
    .unwrap()
    .into_iter()
    .map(|id| id.to_string())
    .collect()
}

// trace: CR-054 (TD-605 sisa, KEPUTUSAN-1970: ubah peran Super Admin HR (dijadikan, dicabut, mundur) mengirim
// email ke semua HR aktif perusahaan termasuk pengubah dan HR yang perannya berubah, di transaksi yang sama; satu set
// job per baris riwayat peran; HR belum aktif/nonaktif dan perusahaan lain tidak; penolakan 403/404/409/422 tanpa
// email; payload hanya kode kejadian dan ID)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_role_change_emails_every_active_hr_of_the_company_only() {
    let w = world().await;
    let (client, nib, npwp) = insert_client(&w.app, "active").await;
    let a = admin(&w.app, client).await;
    let b = regular(&w.app, client).await;
    let pending = insert_member_with_status(&w.app, client, "hr", "pending_activation").await;
    let inactive = insert_member_with_status(&w.app, client, "hr", "inactive").await;
    let (other, _, _) = insert_client(&w.app, "active").await;
    let o = admin(&w.app, other).await;
    let o2 = regular(&w.app, other).await;

    let mut active = vec![a.account_id.to_string(), b.account_id.to_string()];
    active.sort();

    // Dijadikan Super Admin: satu job per HR aktif (pengubah A dan B yang dinaikkan), subjek = baris riwayat peran.
    let r = w.set_role(&a, b.member_id, "super_admin").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let events = role_change_event_ids(&w.app, client).await;
    assert_eq!(events.len(), 1);
    let jobs = role_mail_jobs(&w.app, client).await;
    assert_eq!(
        jobs.iter().map(|j| j.1.clone()).collect::<Vec<_>>(),
        active,
        "semua HR aktif termasuk pengubah dan yang dinaikkan; belum aktif/nonaktif tidak"
    );
    for (subject, account, payload) in &jobs {
        assert_eq!(subject, &events[0], "dedupe per baris riwayat peran");
        assert_ne!(account, &pending.account_id.to_string());
        assert_ne!(account, &inactive.account_id.to_string());
        assert_eq!(
            payload,
            &json!({
                "event": "corporate_member_role_changed",
                "account_id": account,
                "corporate_client_id": client.to_string(),
            })
        );
        let raw = payload.to_string();
        for leak in [
            a.email.as_str(),
            b.email.as_str(),
            nib.as_str(),
            npwp.as_str(),
            "super_admin",
            "@",
        ] {
            assert!(!raw.contains(leak), "{leak}");
        }
    }

    // Peran sama: 422 tanpa email.
    let r = w.set_role(&a, b.member_id, "super_admin").await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(role_mail_jobs(&w.app, client).await.len(), 2);

    // Dicabut: B menurunkan A (kejadian baru, set job baru ke A dan B).
    let r = w.set_role(&b, a.member_id, "hr").await;
    assert_eq!(r.status, 200, "{}", r.body);
    // A kini HR biasa: ditolak 403 tanpa email.
    let r = w.set_role(&a, b.member_id, "hr").await;
    assert_eq!(
        (r.status, code(&r)),
        (403, "2003".to_string()),
        "{}",
        r.body
    );
    // B Super Admin aktif terakhir tidak dapat mundur: 409 3134 tanpa email.
    let r = w.set_role(&b, b.member_id, "hr").await;
    assert_eq!(
        (r.status, code(&r)),
        (409, "3134".to_string()),
        "{}",
        r.body
    );
    // Isolasi tenant: Super Admin perusahaan lain tidak dapat mengubah peran HR perusahaan ini (404 3001 sebelum badan
    // dibaca) dan tidak memicu email di perusahaan mana pun.
    for (target, role) in [(&b, "hr"), (&a, "super_admin")] {
        let r = w.set_role(&o, target.member_id, role).await;
        assert_eq!(
            (r.status, code(&r)),
            (404, "3001".to_string()),
            "{}",
            r.body
        );
    }
    assert_eq!(w.role(&b).await, "super_admin");
    assert_eq!(w.role(&a).await, "hr");
    let events = role_change_event_ids(&w.app, client).await;
    assert_eq!(events.len(), 2);
    assert_eq!(
        role_mail_jobs(&w.app, client).await.len(),
        4,
        "dua kejadian sukses × dua HR aktif"
    );

    // Mundur: B menaikkan A lalu mundur sendiri; setiap kejadian mengirim email ke A dan B.
    assert_eq!(w.set_role(&b, a.member_id, "super_admin").await.status, 200);
    let r = w.set_role(&b, b.member_id, "hr").await;
    assert_eq!(r.status, 200, "{}", r.body);
    let events = role_change_event_ids(&w.app, client).await;
    assert_eq!(events.len(), 4);
    let jobs = role_mail_jobs(&w.app, client).await;
    assert_eq!(jobs.len(), 8);
    for e in &events {
        let per_event: Vec<String> = jobs
            .iter()
            .filter(|j| &j.0 == e)
            .map(|j| j.1.clone())
            .collect();
        assert_eq!(per_event, active, "kejadian {e}");
    }

    // Perusahaan lain: tidak ada job ubah peran, dan HR-nya tidak menerima job dari perusahaan ini.
    assert!(role_mail_jobs(&w.app, other).await.is_empty());
    for hr in [&o, &o2] {
        let id = hr.account_id.to_string();
        assert!(!jobs.iter().any(|j| j.1 == id), "HR perusahaan lain");
    }
    common::assert_sukses("PUT", "/v1/corporate/members/{corporate_member_id}/role");
    common::assert_gagal("PUT", "/v1/corporate/members/{corporate_member_id}/role");
}
