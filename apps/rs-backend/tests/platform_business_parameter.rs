//! US-812 AC1-AC3 (parameter bisnis PB-01-PB-10, PB-15-PB-20; DD A6.3, pola berlaku-mulai §0.8) lewat router produksi
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`), plus pembacaan nilai berlaku
//! per instan untuk modul pemakai (`platform::api::business_parameter_at`, AC2). Tanpa variabel `RS_TEST_DB_*` test
//! GAGAL. Nilai yang ditulis test adalah angka sintetis.
//!
//! Setiap test memakai parameter yang berbeda (deret per parameter dipakai bersama antartest dalam satu database):
//! PB-19 alur utama, PB-18 isian tidak valid, PB-17 hak akses, PB-16 konkurensi. Nilai awal dari migrasi (PRD §3.7)
//! diperiksa lewat nilai "sebelum" di E-14 dan lewat pembacaan per instan.
//!
//! Negatif yang dicakup: nilai kosong, nol, negatif, di atas batas teknis, bertipe salah `422 1001` (AC3); parameter di
//! luar PB-01-PB-10/PB-15-PB-20 (PB-14, PB-21), lingkup salah, field tidak dikenal (termasuk `unit`), tanggal lampau atau
//! tanpa offset `422`; waktu berlaku bentrok `409 3005` (juga saat bersamaan); membatalkan nilai yang sudah berlaku
//! `409 3005`, yang sudah dibatalkan atau tidak ada `404 3001`, alasan kosong `422`; semua sub-peran selain Super Admin
//! `403` dan realm korporat `401`; semuanya tanpa baris baru.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use audit_support::assert_events_complete;
use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::platform::api::{ParameterKey, ParameterUnit, business_parameter_at};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const PARAMS: &str = "/backoffice/v1/business-parameters";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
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
    let files = Arc::new(common::unused_file_storage());
    let keys = TestKeys::generate();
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

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn uuid(v: &Value) -> Uuid {
    v.as_str().unwrap().parse().unwrap()
}

/// Waktu berlaku jauh di masa depan, acak per panggilan.
fn far_future() -> OffsetDateTime {
    let b = new_id();
    let r = u32::from_le_bytes([
        b.as_bytes()[12],
        b.as_bytes()[13],
        b.as_bytes()[14],
        b.as_bytes()[15],
    ]);
    time::macros::datetime!(2090-01-01 00:00 UTC)
        + time::Duration::seconds(i64::from(r % 300_000_000))
}

fn rfc(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

fn cancel_path(id: &str) -> String {
    format!("{PARAMS}/{id}/cancel")
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn post(&self, sub: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", PARAMS, &[&self.bearer(sub)], body).await
    }

    async fn cancel(&self, sub: &str, id: &str, reason: &str) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            &cancel_path(id),
            &[&self.bearer(sub)],
            &json!({ "reason": reason }),
        )
        .await
    }

    async fn get(&self, sub: &str) -> Resp {
        common::request(self.addr, "GET", PARAMS, &[&self.bearer(sub)]).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-parameter-{}", id.simple());
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Sintetis')",
            id,
            sub,
            format!("{sub}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query!(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
                new_id(),
                id,
                *r,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        sub
    }

    /// Jumlah baris (termasuk yang dibatalkan) satu parameter.
    async fn count(&self, code: &str) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.business_parameter WHERE param_code = $1"#,
            code,
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar!(
            r#"SELECT payload AS "payload!" FROM app.audit_outbox
               WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id"#,
            id.hyphenated().to_string(),
        )
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    async fn db_now(&self) -> OffsetDateTime {
        sqlx::query_scalar!(r#"SELECT clock_timestamp() AS "n!""#)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }
}

fn item(list: &Resp, code: &str, scope: &str) -> Value {
    list.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["param_code"] == code && i["scope_key"] == scope)
        .cloned()
        .unwrap_or_else(|| panic!("{code}/{scope} tidak ada: {}", list.body))
}

// trace: US-812 AC1 (berlaku segera atau mendatang, riwayat, E-14 nilai lama dan baru), AC2 (nilai saat pembayaran
// dibuat yang dipakai, AB-17), PRD §3.7 (nilai awal, perubahan dicatat sebagai perubahan konfigurasi), DD §0.8
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn super_admin_sets_schedules_and_cancels_parameters_with_audit() {
    let w = world().await;
    let admin = w.admin(&["super_admin"]).await;
    let key = ParameterKey::new("pb_19", "").unwrap();
    let before_change = w.db_now().await;

    // Daftar awal: semua parameter US-812 dengan nilai awal PRD §3.7 dan satuan yang ditentukan.
    let r = w.get(&admin).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 20);
    let pb01 = item(&r, "pb_01", "home_visit");
    assert_eq!(pb01["unit"], "hour");
    assert_eq!(pb01["current"]["value"], 24);
    assert_eq!(item(&r, "pb_08", "reminder_2")["current"]["value"], 1);
    assert_eq!(item(&r, "pb_10", "")["unit"], "count");
    assert_eq!(item(&r, "pb_05", "")["unit"], "workday");
    let seed = item(&r, "pb_19", "");
    assert_eq!(
        (seed["unit"].as_str(), seed["current"]["value"].as_i64()),
        (Some("hour"), Some(48))
    );
    let seed_id = uuid(&seed["current"]["business_parameter_id"]);

    // Nilai berlaku segera: E-14 dengan nilai sebelumnya (nilai awal 48 jam).
    let r = w
        .post(&admin, &json!({"param_code": "pb_19", "value": 72}))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let now_id = uuid(&r.json()["data"]["business_parameter_id"]);
    let ev = w.events_of(now_id).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "business_parameter_set");
    assert_eq!(ev[0]["object_type"], "business_parameter");
    assert_eq!(ev[0]["before_values"]["value_number"], 48);
    assert_eq!(ev[0]["after_values"]["value_number"], 72);
    assert_eq!(ev[0]["after_values"]["param_code"], "pb_19");
    assert_eq!(ev[0]["after_values"]["unit"], "hour");
    assert!(ev[0]["after_values"]["scope_key"].is_null());

    // Nilai mendatang: E-14 dengan nilai berlaku sekarang (72).
    let later = far_future();
    let r = w
        .post(&admin, &json!({"param_code": "pb_19", "scope_key": "", "value": 96, "effective_from": rfc(later)}))
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let later_id = uuid(&r.json()["data"]["business_parameter_id"]);
    assert_eq!(r.json()["data"]["effective_from"], rfc(later));
    let ev = w.events_of(later_id).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["before_values"]["value_number"], 72);
    assert_eq!(ev[0]["after_values"]["value_number"], 96);

    // Waktu berlaku yang sama untuk parameter yang sama: 3005 tanpa baris baru.
    let rows = w.count("pb_19").await;
    let r = w
        .post(
            &admin,
            &json!({"param_code": "pb_19", "value": 1, "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.count("pb_19").await, rows);

    // Riwayat: berlaku 72, mendatang 96, riwayat memuat nilai awal 48.
    let r = w.get(&admin).await;
    let p = item(&r, "pb_19", "");
    assert_eq!(p["current"]["business_parameter_id"], now_id.to_string());
    assert_eq!(
        p["scheduled"][0]["business_parameter_id"],
        later_id.to_string()
    );
    assert_eq!(
        p["history"][0]["business_parameter_id"],
        seed_id.to_string()
    );
    assert_eq!(p["history"][0]["value"], 48);

    // AC2: nilai yang berlaku pada waktu pembayaran dibuat, bukan waktu evaluasi.
    let mut conn = w.app.acquire().await.unwrap();
    let v = business_parameter_at(&mut conn, key, before_change)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((v.id, v.value, v.unit), (seed_id, 48, ParameterUnit::Hour));
    let v = business_parameter_at(&mut conn, key, w.db_now().await)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((v.id, v.value), (now_id, 72));
    let v = business_parameter_at(&mut conn, key, later)
        .await
        .unwrap()
        .unwrap();
    assert_eq!((v.id, v.value), (later_id, 96));
    // Sebelum ada nilai sama sekali: kosong (pemakai gagal tertutup).
    let none = business_parameter_at(
        &mut conn,
        key,
        time::macros::datetime!(2000-01-01 00:00 UTC),
    )
    .await
    .unwrap();
    assert!(none.is_none());

    // Nilai yang sudah berlaku tidak dapat dibatalkan (AB-17).
    let r = w.cancel(&admin, &now_id.to_string(), "salah isi").await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    // Alasan kosong ditolak.
    let r = w.cancel(&admin, &later_id.to_string(), "   ").await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);

    // Pembatalan nilai mendatang: E-14, hilang dari daftar, nilai sebelumnya tetap dipakai pada waktu itu.
    let r = w
        .cancel(&admin, &later_id.to_string(), "jadwal salah")
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["cancelled"], true);
    let ev = w.events_of(later_id).await;
    assert_events_complete(&ev, &["e_14", "e_14"]);
    assert_eq!(ev[1]["action_name"], "business_parameter_cancel");
    assert_eq!(ev[1]["before_values"]["value_number"], 96);
    assert!(ev[1]["after_values"]["deleted_at"].is_string());
    assert!(
        !ev[1].to_string().contains("jadwal salah"),
        "alasan bebas tidak masuk audit"
    );
    let v = business_parameter_at(&mut conn, key, later)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(v.id, now_id);
    let r = w.get(&admin).await;
    assert!(
        item(&r, "pb_19", "")["scheduled"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // Sudah dibatalkan, tidak ada, atau bukan UUID: 404.
    for id in [
        later_id.to_string(),
        new_id().to_string(),
        "bukan-uuid".to_string(),
    ] {
        let r = w.cancel(&admin, &id, "lagi").await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{id}: {}",
            r.body
        );
    }
    common::assert_sukses("GET", "/backoffice/v1/business-parameters");
    common::assert_sukses("POST", "/backoffice/v1/business-parameters");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/business-parameters/{business_parameter_id}/cancel",
    );
}

// trace: US-812 AC3 (kosong, negatif, nol ditolak, KU-01), AC1 (satuan ditentukan; PB-14 dan PB-21 bukan jalur ini)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_values_are_refused_without_effect() {
    let w = world().await;
    let admin = w.admin(&["super_admin"]).await;
    let rows = w.count("pb_18").await;
    let cases = [
        (json!({"param_code": "pb_18"}), "value"),
        (json!({"param_code": "pb_18", "value": null}), "value"),
        (json!({"param_code": "pb_18", "value": 0}), "value"),
        (json!({"param_code": "pb_18", "value": -7}), "value"),
        (
            json!({"param_code": "pb_18", "value": 2_147_483_648_i64}),
            "value",
        ),
        (json!({"param_code": "pb_18", "value": "7"}), "$"),
        (json!({"param_code": "pb_18", "value": 7.5}), "$"),
        (
            json!({"param_code": "pb_18", "value": 7, "unit": "hour"}),
            "$",
        ),
        (
            json!({"param_code": "pb_18", "value": 7, "scope_key": "consultation"}),
            "scope_key",
        ),
        (json!({"param_code": "pb_01", "value": 7}), "scope_key"),
        (json!({"param_code": "pb_14", "value": 7}), "param_code"),
        (json!({"param_code": "pb_21", "value": 7}), "param_code"),
        (
            json!({"param_code": "pb_18", "value": 7, "effective_from": "2020-01-01T00:00:00+07:00"}),
            "effective_from",
        ),
        (
            json!({"param_code": "pb_18", "value": 7, "effective_from": "2099-01-01T08:00"}),
            "effective_from",
        ),
    ];
    for (body, field) in cases {
        let r = w.post(&admin, &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{body}: {}",
            r.body
        );
        let errors = r.json()["metadata"]["errors"].clone();
        assert!(
            errors
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["field"] == field),
            "{body}: {errors}"
        );
    }
    assert_eq!(w.count("pb_18").await, rows);
    assert_eq!(w.count("pb_14").await, 0);
}

// trace: US-812 ("Sebagai Super Admin"), PRD §3.7 kolom "Diatur oleh", KU-03 (default deny)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_super_admin_reads_and_writes_parameters() {
    let w = world().await;
    let rows = w.count("pb_17").await;
    let owner = w.admin(&["super_admin"]).await;
    let later = far_future();
    let r = w
        .post(
            &owner,
            &json!({"param_code": "pb_17", "value": 50, "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let scheduled = r.json()["data"]["business_parameter_id"]
        .as_str()
        .unwrap()
        .to_string();
    let rows = rows + 1;
    let body = json!({"param_code": "pb_17", "value": 49});
    for roles in [
        &["verifier"][..],
        &["finance"],
        &["customer_service"],
        &["content"],
        &["auditor"],
        &["privacy_officer"],
        &["finance", "verifier", "auditor"],
    ] {
        let sub = w.admin(roles).await;
        let r = w.get(&sub).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        let r = w.post(&sub, &body).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        let r = w.cancel(&sub, &scheduled, "bukan hak").await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
    }
    let hr = format!(
        "Authorization: Bearer {}",
        token(
            &w.keys.korporat,
            KORPORAT_ISS,
            KORPORAT_AUD,
            "hr-uji-parameter"
        )
    );
    let r = common::request(w.addr, "GET", PARAMS, &[&hr]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = common::request_json(w.addr, "POST", PARAMS, &[&hr], &body).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = common::request_json(
        w.addr,
        "POST",
        &cancel_path(&scheduled),
        &[&hr],
        &json!({"reason": "x"}),
    )
    .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(w.count("pb_17").await, rows);
    let still = sqlx::query_scalar!(
        r#"SELECT deleted_at IS NULL AS "aktif!" FROM app.business_parameter WHERE id = $1"#,
        uuid(&json!(scheduled)),
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(still, "pembatalan oleh sub-peran lain tidak boleh berlaku");
}

// trace: US-812 AC1 (satu nilai per waktu berlaku), DD §0.8 butir 3: dua penyimpanan bersamaan pada waktu yang sama,
// tepat satu menang dan yang lain 409
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_saves_at_the_same_time_keep_one_row() {
    let w = world().await;
    let admin = w.admin(&["super_admin"]).await;
    let rows = w.count("pb_16").await;
    let at = rfc(far_future());
    let a = json!({"param_code": "pb_16", "value": 2, "effective_from": at});
    let b = json!({"param_code": "pb_16", "value": 4, "effective_from": at});
    let (ra, rb) = tokio::join!(w.post(&admin, &a), w.post(&admin, &b));
    let mut statuses = [ra.status, rb.status];
    statuses.sort_unstable();
    assert_eq!(statuses, [201, 409], "{} / {}", ra.body, rb.body);
    assert_eq!(w.count("pb_16").await, rows + 1);
}
