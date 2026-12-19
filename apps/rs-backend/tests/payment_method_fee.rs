//! CR-057 Paket 1C (T1 harga dan pembayaran, ADR-015, ADR-036 butir 5): tarif biaya layanan pembayaran segmen korporat
//! (US-1927, DD A6.4) lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`), plus pembacaan tarif berlaku untuk perhitungan biaya invoice korporat (`payment::api`). Tanpa variabel
//! `RS_TEST_DB_*` test GAGAL. Tarif di sini angka sintetis, bukan tarif DOKU sungguhan (PT-36).
//!
//! Deret tarif per metode dipakai bersama test lain: test ini memakai kode virtual account acak per run dan menulis QRIS
//! hanya pada waktu berlaku jauh di masa depan, sehingga tarif yang berlaku sekarang bagi test lain tidak berubah.
//!
//! Negatif yang dicakup: QRIS dibebankan ke pembayar `422 1001` (US-1927 AC2), metode non-QRIS dipotong dari bagian klinik
//! `422`, metode di luar VA/QRIS/kartu kredit `422`, komponen tarif tidak sesuai jenisnya `422`, isian tidak dikenal
//! (nominal, rekening) `422`, tanggal lampau `422`, waktu berlaku bentrok `409 3005`, sub-peran selain Keuangan `403`,
//! realm korporat `401`; semuanya tanpa baris baru. Metode tanpa tarif berlaku tidak ada di hasil (AC3); tarif mendatang
//! yang dibatalkan tidak dipakai.
//!
//! Segmen pasien (TD-749(g), AB-12, KEPUTUSAN-1802) lewat `/backoffice/v1/patient-payment-method-fees`: aturan yang sama
//! (berlaku-mulai, E-14, tanpa empat mata), pembebanan `patient`/`partner_share`, deret terpisah dari segmen korporat.
//! Negatif: QRIS dibebankan ke pasien `422`, non-QRIS dipotong dari bagian rekanan `422`, `payer` `422`, kode metode
//! tidak berformat `422`, tanggal lampau `422`, bentrok `409 3005`, sub-peran selain Keuangan `403`, token korporat dan
//! pasien `401`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use audit_support::assert_events_complete;
use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{Idr, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::payment::api::{
    ChargedTo, FeeFormula, QRIS_METHOD_CODE, corporate_charges, corporate_method_fees_at,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const FEES: &str = "/backoffice/v1/corporate-payment-method-fees";
const PATIENT_FEES: &str = "/backoffice/v1/patient-payment-method-fees";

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

/// Kode virtual account acak per run (deret per metode tidak bentrok antarjalan test).
fn va_code() -> String {
    let b = new_id();
    let tail: String = b.as_bytes()[10..]
        .iter()
        .map(|x| char::from(b'A' + x % 26))
        .collect();
    format!("VIRTUAL_ACCOUNT_UJI_{tail}")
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

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn post(&self, sub: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", FEES, &[&self.bearer(sub)], body).await
    }

    async fn get(&self, sub: &str) -> Resp {
        common::request(self.addr, "GET", FEES, &[&self.bearer(sub)]).await
    }

    async fn post_patient(&self, sub: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", PATIENT_FEES, &[&self.bearer(sub)], body).await
    }

    async fn get_patient(&self, sub: &str) -> Resp {
        common::request(self.addr, "GET", PATIENT_FEES, &[&self.bearer(sub)]).await
    }

    async fn rows(&self, segment: &str, method_code: &str) -> Vec<(String, String)> {
        sqlx::query!(
            "SELECT charged_to, fee_type FROM app.payment_method_fee \
             WHERE segment = $1 AND method_code = $2 ORDER BY effective_from",
            segment,
            method_code,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.charged_to, r.fee_type))
        .collect()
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

    async fn count(&self, method_code: &str) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.payment_method_fee WHERE method_code = $1"#,
            method_code,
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
}

// trace: US-1927 AC1 (berlaku-mulai, E-14 nilai lama dan baru, tarif lama tetap), AC3 (tanpa tarif = tidak ditawarkan),
// AC4 (QRIS: HR tanpa biaya, MDR dipotong dari bagian klinik), ADR-036 butir 5
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sets_effective_dated_corporate_fees_with_audit() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let va = va_code();

    // Tarif VA berlaku segera, lalu tarif pengganti mendatang: E-14 dengan nilai berlaku sebelumnya.
    let r = w
        .post(
            &finance,
            &json!({"method_code": va, "display_name": " Virtual account  Uji ", "fee_type": "fixed",
                    "fixed_idr": 4000, "charged_to": "payer"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let first = uuid(&r.json()["data"]["payment_method_fee_id"]);
    let ev = w.events_of(first).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "payment_method_fee_set");
    assert_eq!(ev[0]["after_values"]["fixed_idr"], 4000);
    assert_eq!(ev[0]["after_values"]["display_name"], "Virtual account Uji");
    assert!(ev[0]["before_values"]["fee_type"].is_null());

    let later = far_future();
    let r = w
        .post(
            &finance,
            &json!({"method_code": va, "display_name": "Virtual account Uji", "fee_type": "fixed_plus_percent",
                    "fixed_idr": 1000, "percent_bp": 25, "charged_to": "payer", "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["payment_method_fee_id"]);
    let ev = w.events_of(second).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["before_values"]["fee_type"], "fixed");
    assert_eq!(ev[0]["before_values"]["fixed_idr"], 4000);
    assert_eq!(ev[0]["after_values"]["fee_type"], "fixed_plus_percent");
    assert_eq!(ev[0]["after_values"]["percent_bp"], 25);
    assert_eq!(ev[0]["after_values"]["charged_to"], "payer");

    // Waktu berlaku yang sama untuk metode yang sama: 3005 tanpa baris baru.
    let r = w
        .post(
            &finance,
            &json!({"method_code": va, "display_name": "X", "fee_type": "none", "charged_to": "payer",
                    "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.count(&va).await, 2);

    // QRIS (deret bersama): hanya baris jauh di masa depan, dibebankan ke bagian klinik.
    let qris_at = far_future();
    let r = w
        .post(
            &finance,
            &json!({"method_code": "QRIS", "display_name": "QRIS", "fee_type": "percent", "percent_bp": 70,
                    "charged_to": "partner_share", "effective_from": rfc(qris_at)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let qris_id = uuid(&r.json()["data"]["payment_method_fee_id"]);

    // Daftar Back Office: tarif berlaku dan mendatang per metode.
    let r = w.get(&finance).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let mine: Vec<&Value> = items
        .iter()
        .filter(|i| i["method_code"] == va.as_str())
        .collect();
    assert_eq!(mine.len(), 2, "{items:?}");
    assert_eq!(mine[0]["payment_method_fee_id"], second.to_string());
    assert_eq!(mine[1]["fee_type"], "fixed");
    assert_eq!(mine[1]["fixed_idr"], 4000);
    assert!(mine[1]["percent_bp"].is_null());
    assert!(
        items
            .iter()
            .any(|i| i["payment_method_fee_id"] == qris_id.to_string()
                && i["charged_to"] == "partner_share")
    );
    common::assert_sukses("GET", "/backoffice/v1/corporate-payment-method-fees");
    common::assert_sukses("POST", "/backoffice/v1/corporate-payment-method-fees");

    // Tarif berlaku per instan untuk perhitungan invoice korporat (Paket 3).
    let mut conn = w.app.acquire().await.unwrap();
    let now = sqlx::query_scalar!(r#"SELECT now() AS "n!""#)
        .fetch_one(&mut *conn)
        .await
        .unwrap();
    let at_now = corporate_method_fees_at(&mut conn, now).await.unwrap();
    let f = at_now.iter().find(|f| f.method_code == va).unwrap();
    assert_eq!(f.id, first);
    assert_eq!(f.formula, FeeFormula::Fixed { fixed_idr: 4000 });
    assert_eq!(f.charged_to, ChargedTo::Payer);
    let at_later = corporate_method_fees_at(&mut conn, later).await.unwrap();
    assert_eq!(
        at_later.iter().find(|f| f.method_code == va).unwrap().id,
        second
    );
    // AC3: sebelum tarif pertama metode ini berlaku, metode tidak ada di hasil (tidak ditawarkan).
    let before = corporate_method_fees_at(&mut conn, time::macros::datetime!(2000-01-01 00:00 UTC))
        .await
        .unwrap();
    assert!(before.iter().all(|f| f.method_code != va));

    // AC4: QRIS pada waktunya = HR membayar total invoice tanpa biaya, MDR 0,7% × total dipotong dari bagian klinik.
    let at_qris = corporate_method_fees_at(&mut conn, qris_at).await.unwrap();
    let q = at_qris
        .iter()
        .find(|f| f.method_code == QRIS_METHOD_CODE)
        .unwrap();
    assert_eq!(q.id, qris_id);
    let charges = corporate_charges(std::slice::from_ref(q), Idr::new(12_210_000)).unwrap();
    assert_eq!(charges[0].payer_fee, Idr::ZERO);
    assert_eq!(charges[0].amount, Idr::new(12_210_000));
    assert_eq!(charges[0].partner_share_deduction, Idr::new(85_470));

    // Tarif mendatang dibatalkan (hapus lunak) sebelum berlaku: tarif sebelumnya tetap dipakai.
    let n = sqlx::query!(
        "UPDATE app.payment_method_fee SET deleted_at = now(), delete_reason = 'batal uji' WHERE id = $1",
        second,
    )
    .execute(&mut *conn)
    .await
    .unwrap()
    .rows_affected();
    assert_eq!(n, 1);
    let at_later = corporate_method_fees_at(&mut conn, later).await.unwrap();
    assert_eq!(
        at_later.iter().find(|f| f.method_code == va).unwrap().id,
        first
    );
}

// trace: US-1927 AC2 (QRIS ke pembayar ditolak 1001), ADR-036 butir 5 dan 12 (isian uang klien ditolak), [USER] P3
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_fees_are_refused_without_effect() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let va = va_code();
    let qris_at = far_future();
    let cases = [
        (
            json!({"method_code": "QRIS", "display_name": "QRIS", "fee_type": "percent", "percent_bp": 70,
                   "charged_to": "payer", "effective_from": rfc(qris_at)}),
            "charged_to",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "fixed", "fixed_idr": 1,
                   "charged_to": "partner_share"}),
            "charged_to",
        ),
        (
            json!({"method_code": "OVO", "display_name": "OVO", "fee_type": "none", "charged_to": "payer"}),
            "method_code",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "percent", "fixed_idr": 1,
                   "percent_bp": 10, "charged_to": "payer"}),
            "fixed_idr",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "percent", "percent_bp": 10001,
                   "charged_to": "payer"}),
            "percent_bp",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "payer",
                   "effective_from": "2020-01-01T00:00:00+07:00"}),
            "effective_from",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "payer",
                   "amount_idr": 1}),
            "$",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "patient"}),
            "$",
        ),
    ];
    for (body, field) in cases {
        let r = w.post(&finance, &body).await;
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
    assert_eq!(w.count(&va).await, 0);
    let qris_rows = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.payment_method_fee WHERE method_code = 'QRIS' AND effective_from = $1"#,
        qris_at,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(qris_rows, 0);
}

// trace: US-1927 (diatur Keuangan), ADR-036 butir 12 (hak minimum)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_reads_and_writes_corporate_fees() {
    let w = world().await;
    let va = va_code();
    let body =
        json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "payer"});
    for roles in [&["verifier"][..], &["super_admin"], &["customer_service"]] {
        let sub = w.admin(roles).await;
        let r = w.get(&sub).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        let r = w.post(&sub, &body).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
    }
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji-tarif")
    );
    let r = common::request(w.addr, "GET", FEES, &[&hr]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = common::request_json(w.addr, "POST", FEES, &[&hr], &body).await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(w.count(&va).await, 0);
}

fn items_of(r: &Resp, method_code: &str) -> Vec<Value> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|i| i["method_code"] == method_code)
        .cloned()
        .collect()
}

// trace: TD-749(g), AB-12, BR-044, KEPUTUSAN-1802 (segmen pasien: non-QRIS ditambahkan ke total pasien, QRIS dipotong
// dari bagian rekanan), ADR-015 butir 8 (diatur Keuangan, E-14), US-1927 AC1 (pola berlaku-mulai yang sama)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sets_effective_dated_patient_fees_with_audit() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let va = va_code();

    // Metode yang sama sudah bertarif di segmen korporat: deret pasien terpisah (nilai sebelum E-14 kosong).
    let r = w
        .post(
            &finance,
            &json!({"method_code": va, "display_name": "VA korporat", "fee_type": "fixed", "fixed_idr": 9000,
                    "charged_to": "payer"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);

    let r = w
        .post_patient(
            &finance,
            &json!({"method_code": va, "display_name": " Virtual account  Uji ", "fee_type": "fixed",
                    "fixed_idr": 2500, "charged_to": "patient"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let first = uuid(&r.json()["data"]["payment_method_fee_id"]);
    let ev = w.events_of(first).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "payment_method_fee_set");
    assert_eq!(ev[0]["after_values"]["segment"], "patient");
    assert_eq!(ev[0]["after_values"]["charged_to"], "patient");
    assert_eq!(ev[0]["after_values"]["fixed_idr"], 2500);
    assert_eq!(ev[0]["after_values"]["display_name"], "Virtual account Uji");
    assert!(ev[0]["before_values"]["fee_type"].is_null(), "{ev:?}");

    // Koreksi terjadwal: tarif pengganti mendatang, E-14 dengan nilai berlaku sebelumnya di segmen pasien.
    let later = far_future();
    let r = w
        .post_patient(
            &finance,
            &json!({"method_code": va, "display_name": "Virtual account Uji", "fee_type": "fixed_plus_percent",
                    "fixed_idr": 1000, "percent_bp": 50, "charged_to": "patient", "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["payment_method_fee_id"]);
    let ev = w.events_of(second).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["before_values"]["fee_type"], "fixed");
    assert_eq!(ev[0]["before_values"]["fixed_idr"], 2500);
    assert_eq!(ev[0]["before_values"]["charged_to"], "patient");
    assert_eq!(ev[0]["after_values"]["percent_bp"], 50);

    // Waktu berlaku yang sama untuk metode yang sama di segmen pasien: 3005 tanpa baris baru.
    let r = w
        .post_patient(
            &finance,
            &json!({"method_code": va, "display_name": "X", "fee_type": "none", "charged_to": "patient",
                    "effective_from": rfc(later)}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // QRIS pasien (deret bersama): hanya jauh di masa depan, dipotong dari bagian rekanan.
    let qris_at = far_future();
    let r = w
        .post_patient(
            &finance,
            &json!({"method_code": "QRIS", "display_name": "QRIS", "fee_type": "percent", "percent_bp": 70,
                    "charged_to": "partner_share", "effective_from": rfc(qris_at)}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let qris_id = uuid(&r.json()["data"]["payment_method_fee_id"]);

    // Daftar pasien: tarif berlaku dan mendatang segmen pasien saja.
    let r = w.get_patient(&finance).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let mine = items_of(&r, &va);
    assert_eq!(mine.len(), 2, "{mine:?}");
    assert_eq!(mine[0]["payment_method_fee_id"], second.to_string());
    assert_eq!(mine[1]["payment_method_fee_id"], first.to_string());
    assert_eq!(mine[1]["charged_to"], "patient");
    assert_eq!(mine[1]["fixed_idr"], 2500);
    assert!(mine[1]["percent_bp"].is_null());
    assert!(
        items_of(&r, QRIS_METHOD_CODE)
            .iter()
            .any(|i| i["payment_method_fee_id"] == qris_id.to_string()
                && i["charged_to"] == "partner_share")
    );
    common::assert_sukses("GET", "/backoffice/v1/patient-payment-method-fees");
    common::assert_sukses("POST", "/backoffice/v1/patient-payment-method-fees");

    // Daftar korporat tidak memuat baris pasien.
    let r = w.get(&finance).await;
    let corp = items_of(&r, &va);
    assert_eq!(corp.len(), 1, "{corp:?}");
    assert_eq!(corp[0]["charged_to"], "payer");
    assert!(
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["payment_method_fee_id"] != qris_id.to_string())
    );

    // Baris tersimpan sesuai segmen (dibaca ringkasan pembayaran pasien, US-802 slice 2).
    assert_eq!(
        w.rows("patient", &va).await,
        [
            ("patient".to_string(), "fixed".to_string()),
            ("patient".to_string(), "fixed_plus_percent".to_string())
        ]
    );
    assert_eq!(
        w.rows("corporate", &va).await,
        [("payer".to_string(), "fixed".to_string())]
    );
}

// trace: TD-749(g), AB-12, BR-044 [SRC-24] (QRIS tidak dibebankan ke pasien), KEPUTUSAN-1802, ADR-036 butir 12
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn invalid_patient_fees_are_refused_without_effect() {
    let w = world().await;
    let finance = w.admin(&["finance"]).await;
    let va = va_code();
    let qris_at = far_future();
    let cases = [
        (
            json!({"method_code": "QRIS", "display_name": "QRIS", "fee_type": "percent", "percent_bp": 70,
                   "charged_to": "patient", "effective_from": rfc(qris_at)}),
            "charged_to",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "fixed", "fixed_idr": 1,
                   "charged_to": "partner_share"}),
            "charged_to",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "payer"}),
            "$",
        ),
        (
            json!({"method_code": "virtual_account_bca", "display_name": "VA", "fee_type": "none",
                   "charged_to": "patient"}),
            "method_code",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "fixed", "charged_to": "patient"}),
            "fixed_idr",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "percent", "percent_bp": -1,
                   "charged_to": "patient"}),
            "percent_bp",
        ),
        (
            json!({"method_code": va, "display_name": "", "fee_type": "none", "charged_to": "patient"}),
            "display_name",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "patient",
                   "effective_from": "2020-01-01T00:00:00+07:00"}),
            "effective_from",
        ),
        (
            json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "patient",
                   "segment": "corporate"}),
            "$",
        ),
    ];
    for (body, field) in cases {
        let r = w.post_patient(&finance, &body).await;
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
    assert_eq!(w.count(&va).await, 0);
    let qris_rows = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.payment_method_fee WHERE method_code = 'QRIS' AND effective_from = $1"#,
        qris_at,
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(qris_rows, 0);
}

// trace: TD-749(g) (diatur Keuangan, ADR-015 butir 8), ADR-012 butir 1 (default deny), ADR-036 butir 12
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_finance_reads_and_writes_patient_fees() {
    let w = world().await;
    let va = va_code();
    let body = json!({"method_code": va, "display_name": "VA", "fee_type": "none", "charged_to": "patient"});
    for roles in [&["verifier"][..], &["super_admin"], &["customer_service"]] {
        let sub = w.admin(roles).await;
        let r = w.get_patient(&sub).await;
        assert_eq!(r.status, 403, "{roles:?}: {}", r.body);
        let r = w.post_patient(&sub, &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (403, "2003"),
            "{roles:?}: {}",
            r.body
        );
    }
    let foreign = [
        token(
            &w.keys.korporat,
            KORPORAT_ISS,
            KORPORAT_AUD,
            "hr-uji-tarif-pasien",
        ),
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, "pasien-uji-tarif"),
    ];
    for t in foreign {
        let h = format!("Authorization: Bearer {t}");
        let r = common::request(w.addr, "GET", PATIENT_FEES, &[&h]).await;
        assert_eq!(r.status, 401, "{}", r.body);
        let r = common::request_json(w.addr, "POST", PATIENT_FEES, &[&h], &body).await;
        assert_eq!(r.status, 401, "{}", r.body);
    }
    assert_eq!(w.count(&va).await, 0);
}
