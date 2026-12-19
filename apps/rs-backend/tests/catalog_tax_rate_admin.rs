//! US-812 AC4 (PB-21, CR-013; T1 harga dan pajak ADR-015, migrasi ADR-008, audit ADR-009): Keuangan mengatur tarif
//! PPN berlaku-mulai (segera atau tanggal mendatang), melihat riwayat, dan membatalkan tarif mendatang, lewat router
//! produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel
//! `RS_TEST_DB_*` test GAGAL. Tarif di sini nilai sintetis, bukan tarif PPN sungguhan (KEPUTUSAN-673: tarif diisi
//! Keuangan; batas bisnis `[TIDAK DIKETAHUI]` sisa PT-28).
//!
//! Deret tarif satu untuk seluruh platform (KEPUTUSAN-683) dan database dipakai bersama berkas test lain. Aturan urutan
//! (TD-380): `corporate_order_confirm.rs` dan berkas `corporate_*` lain meng-commit tarif yang berlaku sekarang, jadi
//! berkas ini wajib berjalan sebelum mereka; namanya `catalog_tax_rate_admin` (cargo menjalankan biner test berurutan
//! menurut nama, `catalog_*` < `corporate_*`), sesudah `catalog_corporate_quote` yang hanya menulis di transaksi
//! ROLLBACK. Hanya [`immediate_rate_applies_now_keeps_earlier_instants_and_cannot_be_cancelled`] yang
//! meng-commit tarif berlaku sekarang; test itu memegang [`CURRENT`] dan menghapus barisnya sendiri lewat koneksi
//! pemilik skema di akhir, sehingga deret kembali tanpa tarif berlaku. Test lain hanya menulis waktu jauh di masa
//! depan (acak per run).
//!
//! Negatif yang dicakup: semua sub-peran selain Keuangan (termasuk Super Admin) `403`, akun tanpa sub-peran `403`,
//! realm korporat dan tanpa token `401`, semuanya tanpa baris baru; tarif di luar 0-100%, bukan bilangan bulat, tarif 0%
//! tanpa konfirmasi, field tidak dikenal, tanggal lampau, tanpa offset, `infinity` `422`; waktu berlaku sama `409 3005`
//! (juga saat bersamaan, tepat satu `201`); membatalkan tarif yang sudah berlaku (termasuk yang waktunya lewat di antara
//! penjadwalan dan pembatalan) atau sudah dibatalkan `409 3005`, ID tidak ada `404`, alasan kosong `422`; pembatalan
//! bersamaan tepat satu `200`; alasan bebas tidak masuk audit; trigger K-2 menolak perubahan nilai tarif mendatang dan
//! pengaktifan kembali walau pernyataan langsung ke database.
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
use rs_backend::modules::catalog::api::{self as catalog, TaxRateError};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Mutex;

const RATES: &str = "/backoffice/v1/tax-rates";

/// Pemegang tarif berlaku sekarang di berkas ini (lihat dokumentasi berkas).
static CURRENT: Mutex<()> = Mutex::const_new(());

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

/// Waktu berlaku jauh di masa depan (2090 ke atas), acak per panggilan, supaya deret bersama tidak bentrok.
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
    format!("{RATES}/{id}/cancel")
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn set(&self, sub: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", RATES, &[&self.bearer(sub)], body).await
    }

    async fn history(&self, sub: &str, query: &str) -> Resp {
        common::request(
            self.addr,
            "GET",
            &format!("{RATES}{query}"),
            &[&self.bearer(sub)],
        )
        .await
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

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan subjek token.
    async fn admin(&self, roles: &[&str]) -> String {
        let id = new_id();
        let sub = format!("uji-tarif-{}", id.simple());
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

    /// Jumlah baris tarif (termasuk yang dibatalkan) yang dibuat akun bersubjek `subs`. Dihitung per pembuat, bukan
    /// seluruh deret, karena test lain di berkas ini menulis deret yang sama bersamaan.
    async fn count(&self, subs: &[&str]) -> i64 {
        let subs: Vec<String> = subs.iter().map(|s| (*s).to_string()).collect();
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.tax_rate t JOIN app.account a ON a.id = t.created_by
                WHERE a.idp_subject = ANY($1)"#,
            &subs[..],
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// (dibatalkan, pembatal) satu baris tarif.
    async fn cancelled(&self, id: Uuid) -> (bool, Option<Uuid>) {
        let r = sqlx::query!(
            r#"SELECT deleted_at IS NOT NULL AS "d!", deleted_by FROM app.tax_rate WHERE id = $1"#,
            id
        )
        .fetch_one(&self.app)
        .await
        .unwrap();
        (r.d, r.deleted_by)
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

/// Item riwayat dengan ID `id` (halaman pertama, 100 item, terbaru dulu); `None` bila tidak ada.
fn find(page: &Resp, id: Uuid) -> Option<(usize, Value)> {
    page.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .find(|(_, i)| i["tax_rate_id"] == id.to_string())
        .map(|(n, i)| (n, i.clone()))
}

// trace: US-812 AC4 (Keuangan mengatur PB-21 berlaku-mulai tanggal mendatang, riwayat, E-14), DD §0.8 butir 2
// (pembatalan baris mendatang), TD-123 butir (4) (E-14 di transaksi yang sama), (7)/K-5 (waktu sama 409), (8) (tarif 0
// wajib konfirmasi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_schedules_and_cancels_tax_rates_with_history_and_audit() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let a_at = far_future();
    let b_at = a_at + time::Duration::seconds(1);

    // Tarif mendatang A dan B (nilai sintetis).
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 1_234, "effective_from": rfc(a_at)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["effective_from"], rfc(a_at));
    let a = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(a).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "tax_rate_set");
    assert_eq!(ev[0]["object_type"], "tax_rate");
    assert_eq!(ev[0]["after_values"]["rate_bp"], 1_234);
    assert!(ev[0]["after_values"]["effective_from"].is_string());

    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 1_357, "effective_from": rfc(b_at)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let b = uuid(&r.json()["data"]["id"]);
    // E-14 nilai lama = tarif yang berlaku tepat sebelum waktu B (A).
    let ev = w.events_of(b).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["before_values"]["rate_bp"], 1_234);
    assert_eq!(ev[0]["after_values"]["rate_bp"], 1_357);

    // Pembacaan mesin harga per instan: A pada waktunya, B sesudahnya.
    assert_eq!(
        catalog::effective_tax_rate(&w.app, a_at).await.unwrap().id,
        a
    );
    assert_eq!(
        catalog::effective_tax_rate(&w.app, b_at).await.unwrap().id,
        b
    );

    // Waktu berlaku yang sama: 409 3005 tanpa baris baru (K-5).
    let rows = w.count(&[finance.as_str()]).await;
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 1, "effective_from": rfc(a_at)}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.count(&[finance.as_str()]).await, rows);

    // Tarif 0% hanya dengan konfirmasi eksplisit; tersimpan sebagai 0, bukan "belum diatur".
    let zero_at = b_at + time::Duration::seconds(1);
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 0, "effective_from": rfc(zero_at)}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "confirm_zero_rate"
    );
    assert_eq!(w.count(&[finance.as_str()]).await, rows);
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 0, "confirm_zero_rate": true, "effective_from": rfc(zero_at)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let zero = uuid(&r.json()["data"]["id"]);
    assert_eq!(
        catalog::effective_tax_rate(&w.app, zero_at)
            .await
            .unwrap()
            .rate_bp,
        0
    );

    // Riwayat: terbaru dulu, ketiganya "scheduled".
    let r = w.history(&finance, "?limit=100").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let (ia, ra) = find(&r, a).expect("A di riwayat");
    let (ib, rb) = find(&r, b).expect("B di riwayat");
    let (iz, _) = find(&r, zero).expect("tarif 0 di riwayat");
    assert!(iz < ib && ib < ia, "urutan terbaru dulu");
    assert_eq!(ra["state"], "scheduled");
    assert_eq!(ra["rate_bp"], 1_234);
    assert_eq!(rb["effective_from"], rfc(b_at));
    // Paginasi cursor: limit 1 memberi cursor; cursor rusak 422.
    let r = w.history(&finance, "?limit=1").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 1);
    assert_eq!(r.json()["data"]["has_more"], true);
    let next = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w
        .history(&finance, &format!("?limit=1&cursor={next}"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.history(&finance, "?cursor=rusak").await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.history(&finance, "?limit=0").await;
    assert_eq!(r.status, 422, "{}", r.body);

    // Pembatalan B: alasan wajib; E-14 memuat tarif yang dibatalkan tanpa teks alasan; A berlaku lagi setelah waktu B.
    let r = w.cancel(&finance, &b.to_string(), "  ").await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.cancel(&finance, &b.to_string(), "salah tanggal").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["cancelled"], true);
    let (gone, by) = w.cancelled(b).await;
    assert!(gone);
    assert!(by.is_some(), "aktor pembatal wajib (K-2)");
    let ev = w.events_of(b).await;
    assert_events_complete(&ev, &["e_14", "e_14"]);
    assert_eq!(actions(&ev), ["tax_rate_set", "tax_rate_cancel"]);
    assert_eq!(ev[1]["before_values"]["rate_bp"], 1_357);
    assert!(ev[1]["after_values"]["deleted_at"].is_string());
    assert!(
        !ev[1].to_string().contains("salah tanggal"),
        "alasan bebas tidak masuk audit"
    );
    assert_eq!(
        catalog::effective_tax_rate(&w.app, b_at).await.unwrap().id,
        a
    );
    let r = w.history(&finance, "?limit=100").await;
    assert!(find(&r, b).is_none(), "baris dibatalkan tidak tampil");

    // Sudah dibatalkan: 409 3005; tidak ada atau bukan UUID: 404.
    let r = w.cancel(&finance, &b.to_string(), "lagi").await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    for id in [new_id().to_string(), "bukan-uuid".to_string()] {
        let r = w.cancel(&finance, &id, "lagi").await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "{id}: {}",
            r.body
        );
    }

    // Lapis database K-2: nilai tarif mendatang tidak dapat diubah dan tarif dibatalkan tidak dapat diaktifkan kembali,
    // walau pernyataan langsung oleh role runtime.
    for (sql, id) in [
        ("UPDATE app.tax_rate SET rate_bp = 1 WHERE id = $1", a),
        (
            "UPDATE app.tax_rate SET deleted_at = NULL, deleted_by = NULL, delete_reason = NULL WHERE id = $1",
            b,
        ),
    ] {
        let e = sqlx::query(sql).bind(id).execute(&w.app).await.unwrap_err();
        assert_eq!(
            e.as_database_error().and_then(|d| d.code()).as_deref(),
            Some("42501"),
            "{sql}"
        );
    }

    common::assert_sukses("POST", "/backoffice/v1/tax-rates");
    common::assert_sukses("GET", "/backoffice/v1/tax-rates");
    common::assert_sukses("POST", "/backoffice/v1/tax-rates/{tax_rate_id}/cancel");
}

// trace: US-812 AC3/KU-01 (nilai tidak valid ditolak), TD-123 butir (8), (11) (waktu wajib dengan offset), N-6
// (`infinity` ditolak)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_tax_rate_input_is_refused_without_effect() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let rows = w.count(&[finance.as_str()]).await;
    let later = rfc(far_future());
    let cases = [
        json!({}),
        json!({"rate_bp": null, "effective_from": later}),
        json!({"rate_bp": -1, "effective_from": later}),
        json!({"rate_bp": 10_001, "effective_from": later}),
        json!({"rate_bp": 2_147_483_648_i64, "effective_from": later}),
        json!({"rate_bp": 11.5, "effective_from": later}),
        json!({"rate_bp": "1100", "effective_from": later}),
        json!({"rate_bp": 0, "effective_from": later}),
        json!({"rate_bp": 0, "confirm_zero_rate": false, "effective_from": later}),
        json!({"rate_bp": 1_100, "tax_code": "ppn", "effective_from": later}),
        json!({"rate_bp": 1_100, "effective_from": "2020-01-01T00:00:00+07:00"}),
        json!({"rate_bp": 1_100, "effective_from": "2099-01-01T08:00"}),
        json!({"rate_bp": 1_100, "effective_from": "2099-01-01"}),
        json!({"rate_bp": 1_100, "effective_from": "infinity"}),
        json!({"rate_bp": 1_100, "effective_from": "-infinity"}),
    ];
    for body in cases {
        let r = w.set(&finance, &body).await;
        assert!(
            r.status == 422 || r.status == 400,
            "{body}: {} {}",
            r.status,
            r.body
        );
    }
    assert_eq!(w.count(&[finance.as_str()]).await, rows, "tanpa baris baru");
}

// trace: US-812 AC4 ("Keuangan mengatur"), TD-123 butir (3) (hanya Keuangan, rute + use case), (9) (semua sub-peran,
// semua realm, tanpa token), (10) (penolakan tercatat middleware)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_reaches_tax_rates_other_roles_realms_and_anonymous_are_refused() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 1_111, "effective_from": rfc(far_future())}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let target = uuid(&r.json()["data"]["id"]);
    let mut others = Vec::new();
    for role in [
        "super_admin",
        "verifier",
        "customer_service",
        "content",
        "auditor",
        "privacy_officer",
    ] {
        others.push((role, w.admin(&[role]).await));
    }
    others.push(("tanpa sub-peran", w.admin(&[]).await));
    let mut all: Vec<&str> = others.iter().map(|(_, s)| s.as_str()).collect();
    all.push(finance.as_str());
    let rows = w.count(&all).await;
    for (role, sub) in &others {
        let r = w
            .set(
                sub,
                &json!({"rate_bp": 1, "effective_from": rfc(far_future())}),
            )
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (403, "2003"),
            "{role}: {}",
            r.body
        );
        let r = w.history(sub, "").await;
        assert_eq!(r.status, 403, "{role}: {}", r.body);
        let r = w.cancel(sub, &target.to_string(), "bukan hak").await;
        assert_eq!(r.status, 403, "{role}: {}", r.body);
    }

    // Realm korporat (HR) dan tanpa token: 401.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    for headers in [vec![hr.as_str()], vec![]] {
        let r = common::request_json(
            w.addr,
            "POST",
            RATES,
            &headers,
            &json!({"rate_bp": 1, "effective_from": rfc(far_future())}),
        )
        .await;
        assert_eq!(r.status, 401, "{}", r.body);
        let r = common::request(w.addr, "GET", RATES, &headers).await;
        assert_eq!(r.status, 401, "{}", r.body);
        let r = common::request_json(
            w.addr,
            "POST",
            &cancel_path(&target.to_string()),
            &headers,
            &json!({"reason": "x"}),
        )
        .await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
    assert_eq!(w.count(&all).await, rows, "tanpa baris baru");
    assert_eq!(w.cancelled(target).await, (false, None));
}

// trace: TD-123 N-5 (test konkurensi bagian US-812 AC4), F-2 (penulis diserialkan), K-5 (bentrok 409)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_writes_and_cancels_are_serialized() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let at = rfc(far_future());
    let body = json!({"rate_bp": 1_200, "effective_from": at});
    let rows = w.count(&[finance.as_str()]).await;
    let (a, b, c, d) = tokio::join!(
        w.set(&finance, &body),
        w.set(&finance, &body),
        w.set(&finance, &body),
        w.set(&finance, &body)
    );
    let mut got: Vec<(u16, String)> = [&a, &b, &c, &d].iter().map(|r| (r.status, rc(r))).collect();
    got.sort();
    assert_eq!(got[0].0, 201, "{got:?}");
    assert!(
        got[1..].iter().all(|g| *g == (409, "3005".to_string())),
        "{got:?}"
    );
    assert_eq!(w.count(&[finance.as_str()]).await, rows + 1);

    let created = [&a, &b, &c, &d]
        .into_iter()
        .find(|r| r.status == 201)
        .unwrap();
    let target = uuid(&created.json()["data"]["id"]);
    let id = target.to_string();
    let (x, y, z) = tokio::join!(
        w.cancel(&finance, &id, "bersamaan 1"),
        w.cancel(&finance, &id, "bersamaan 2"),
        w.cancel(&finance, &id, "bersamaan 3")
    );
    let mut got: Vec<(u16, String)> = [x, y, z].iter().map(|r| (r.status, rc(r))).collect();
    got.sort();
    assert_eq!(
        got,
        vec![
            (200, "0000".to_string()),
            (409, "3005".to_string()),
            (409, "3005".to_string())
        ]
    );
    assert_eq!(
        actions(&w.events_of(target).await),
        ["tax_rate_set", "tax_rate_cancel"]
    );
}

// trace: US-812 AC4 ("segera"; pesanan yang pembayarannya dibuat sebelum waktu berlaku memakai tarif lama, AB-17: instan
// sebelum perubahan tetap membaca tarif lama), TD-123 F-2 (waktu segera = jam database sesudah kunci), K-1 (waktu berlaku
// yang lewat di tengah permintaan tetap 409)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn immediate_rate_applies_now_keeps_earlier_instants_and_cannot_be_cancelled() {
    let _current = CURRENT.lock().await;
    let w = world().await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let finance = w.admin(&["finance"]).await;
    let before = w.db_now().await;
    let earlier = catalog::effective_tax_rate(&w.app, before).await;
    assert!(
        matches!(earlier, Err(TaxRateError::NotSet)),
        "prasyarat TD-380: belum ada tarif berlaku: {earlier:?}"
    );

    // Segera: waktu berlaku dari jam database (tidak dari masukan), E-14 tanpa nilai lama.
    let r = w.set(&finance, &json!({"rate_bp": 1_177})).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let now_id = uuid(&r.json()["data"]["id"]);
    let from = OffsetDateTime::parse(
        r.json()["data"]["effective_from"].as_str().unwrap(),
        &Rfc3339,
    )
    .unwrap();
    assert!(from > before && from <= w.db_now().await);
    let ev = w.events_of(now_id).await;
    assert_events_complete(&ev, &["e_14"]);
    assert!(ev[0]["before_values"]["rate_bp"].is_null(), "{}", ev[0]);
    assert_eq!(ev[0]["after_values"]["rate_bp"], 1_177);

    // AB-17: instan sebelum perubahan tetap tanpa tarif ini; sekarang tarif ini.
    assert!(matches!(
        catalog::effective_tax_rate(&w.app, before).await,
        Err(TaxRateError::NotSet)
    ));
    assert_eq!(
        catalog::effective_tax_rate(&w.app, w.db_now().await)
            .await
            .unwrap()
            .id,
        now_id
    );
    let r = w.history(&finance, "?limit=100").await;
    assert_eq!(find(&r, now_id).unwrap().1["state"], "in_effect");

    // Tarif yang sudah berlaku tidak dapat dibatalkan.
    let r = w.cancel(&finance, &now_id.to_string(), "salah isi").await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // Dijadwalkan 2 detik lagi, dibatalkan setelah waktunya lewat: 409 3005, baris tetap.
    let soon = w.db_now().await + time::Duration::seconds(2);
    let r = w
        .set(
            &finance,
            &json!({"rate_bp": 1_188, "effective_from": rfc(soon)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let soon_id = uuid(&r.json()["data"]["id"]);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let r = w.cancel(&finance, &soon_id.to_string(), "telat").await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.cancelled(soon_id).await, (false, None));
    let r = w.history(&finance, "?limit=100").await;
    assert_eq!(find(&r, soon_id).unwrap().1["state"], "in_effect");
    assert_eq!(find(&r, now_id).unwrap().1["state"], "superseded");

    // Pemulihan deret bersama (hanya test): baris berlaku milik test ini dihapus pemilik skema.
    let n = sqlx::query!(
        "DELETE FROM app.tax_rate WHERE id = ANY($1)",
        &[now_id, soon_id][..]
    )
    .execute(&owner)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(n, 2);
}
