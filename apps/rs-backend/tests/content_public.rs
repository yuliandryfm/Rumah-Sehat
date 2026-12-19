//! Endpoint konten publik tanpa login (F1-T94; US-1801 AC1, AC3, AC5, US-1802 AC1-AC2, ADR-012 butir 3,
//! ADR-027 butir 5) terhadap PostgreSQL 18 (role `rs_app`): hanya konten Tayang kanal situs; draf,
//! terjadwal, berakhir, diarsipkan, terhapus, dan konten kanal aplikasi tidak bocor (404 identik dengan
//! ID acak); tanpa cookie; batas laju per sumber dan global. Konten disiapkan lewat API backoffice
//! sungguhan (admin Konten dengan token realm uji).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{ADMIN_AUD, ADMIN_ISS, Resp, TestKeys, request, request_json, token};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::rate_limit::{RateBudget, RateLimiter};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;

// Epoch berbeda dari tests/content_cms.rs (2030) supaya data uji berkas lain tidak sedang tayang di sini.
const T0: OffsetDateTime = datetime!(2031-05-01 01:00:00 UTC);
const ROOMY: RateBudget = RateBudget {
    per_source: 10_000,
    global: 10_000,
};

async fn app_pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`")
        });
    PgPoolOptions::new()
        .max_connections(4)
        .connect(url.expose())
        .await
        .unwrap()
}

async fn content_admin(pool: &PgPool) -> String {
    let id = new_id();
    let sub = format!("uji-konten-{}", id.simple());
    sqlx::query!(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Konten Sintetis')",
        id,
        sub,
        format!("{sub}@example.com"),
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query!(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'content') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
        new_id(),
        id,
    )
    .execute(pool)
    .await
    .unwrap();
    sub
}

struct Fixture {
    addr: SocketAddr,
    clock: Arc<FixedClock>,
    bearer: String,
}

impl Fixture {
    async fn new(budget: RateBudget) -> Self {
        let pool = app_pool().await;
        let keys = TestKeys::generate();
        let clock = Arc::new(FixedClock::new(T0));
        let state = AppState::new(
            common::TYPE_BASE,
            Vec::new(),
            AppServices {
                pool: pool.clone(),
                clock: clock.clone(),
                identity: common::unused_identity_services(
                    pool.clone(),
                    Arc::new(common::unused_file_storage()),
                ),
                files: Arc::new(common::unused_file_storage()),
                public_content_limit: Arc::new(RateLimiter::new(budget)),
                public_image_limit: Arc::new(RateLimiter::new(ROOMY)),
                corporate_hr: common::corporate_hr(common::unreachable_pool()),
                consent_text_limit: common::roomy_limiter(),
            },
        );
        let auth = common::auth_state(&keys, Arc::new(SystemClock));
        let addr = common::spawn_app(
            state,
            auth,
            common::account_directory(pool.clone()),
            common::account_directory(pool.clone()),
        )
        .await;
        let sub = content_admin(&pool).await;
        let bearer = format!(
            "Authorization: Bearer {}",
            token(&keys.admin, ADMIN_ISS, ADMIN_AUD, &sub)
        );
        Self {
            addr,
            clock,
            bearer,
        }
    }

    async fn public(&self, path: &str) -> Resp {
        request(self.addr, "GET", path, &[]).await
    }

    async fn admin(&self, method: &str, path: &str, body: &Value) -> Resp {
        request_json(self.addr, method, path, &[&self.bearer], body).await
    }

    async fn draft(&self, body: Value) -> String {
        let r = self.admin("POST", "/backoffice/v1/contents", &body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        r.json()["data"]["content_id"].as_str().unwrap().to_string()
    }

    async fn schedule(&self, id: &str, body: Value) {
        let r = self
            .admin(
                "POST",
                &format!("/backoffice/v1/contents/{id}/schedule"),
                &body,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

fn page(p: &str, title: &str, channel: &str) -> Value {
    json!({"content_type": "info_page", "title": title, "body": "## Isi\n\nTeks sintetis.", "channel": channel, "site_page": p})
}

fn rfc(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

/// Isi galat tanpa ID korelasi (yang selalu berbeda per permintaan).
fn without_cid(r: &Resp) -> Value {
    let mut v = r.json();
    v.as_object_mut().unwrap().remove("correlation_id");
    v
}

// trace: US-1801 AC1, US-1801 AC5
#[tokio::test(flavor = "multi_thread")]
async fn live_fixed_page_is_public_without_cookie_or_editorial_fields() {
    let f = Fixture::new(ROOMY).await;
    let id = f.draft(page("about", "Tentang Ruang Sehat", "site")).await;
    f.schedule(&id, json!({})).await;
    let r = f.public("/v1/public/content/pages/about").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("set-cookie"), None);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["content_id"], id.as_str());
    assert_eq!(d["title"], "Tentang Ruang Sehat");
    assert_eq!(d["published_at"], rfc(T0));
    let keys: Vec<&str> = d.as_object().unwrap().keys().map(String::as_str).collect();
    for hidden in [
        "editorial_status",
        "display_status",
        "deleted_at",
        "delete_reason",
        "created_at",
        "publish_end_at",
    ] {
        assert!(!keys.contains(&hidden), "{hidden} bocor: {keys:?}");
    }
    let item = f.public(&format!("/v1/public/content/items/{id}")).await;
    assert_eq!(item.status, 200);
    common::assert_sukses("GET", "/v1/public/content/pages/{site_page}");
    common::assert_sukses("GET", "/v1/public/content/items/{content_id}");
}

// trace: US-1801 AC3
#[tokio::test(flavor = "multi_thread")]
async fn draft_scheduled_ended_archived_deleted_and_app_only_content_do_not_leak() {
    let f = Fixture::new(ROOMY).await;
    let h = time::Duration::hours(1);
    let random = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e77);
    let baseline = f
        .public(&format!("/v1/public/content/items/{random}"))
        .await;
    assert_eq!(baseline.status, 404);
    let baseline = without_cid(&baseline);

    let draft = f.draft(page("home", "Beranda draf", "site")).await;
    let future = f.draft(page("services", "Layanan terjadwal", "site")).await;
    f.schedule(&future, json!({"publish_start_at": rfc(T0 + h)}))
        .await;
    let ended = f
        .draft(json!({"content_type": "article", "title": "Berakhir", "channel": "site", "site_page": "articles"}))
        .await;
    f.schedule(
        &ended,
        json!({"publish_end_at": rfc(T0 + time::Duration::minutes(1))}),
    )
    .await;
    let archived = f
        .draft(json!({"content_type": "promo", "title": "Promo", "channel": "site", "site_page": "home"}))
        .await;
    f.schedule(&archived, json!({})).await;
    let r = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{archived}/archive"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200);
    let deleted = f
        .draft(json!({"content_type": "article", "title": "Terhapus", "channel": "app_and_site", "site_page": "articles"}))
        .await;
    f.schedule(&deleted, json!({})).await;
    let r = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{deleted}/delete"),
            &json!({"delete_reason": "uji"}),
        )
        .await;
    assert_eq!(r.status, 200);
    let app_only = f
        .draft(json!({"content_type": "banner", "title": "Banner aplikasi", "channel": "app"}))
        .await;
    f.schedule(&app_only, json!({})).await;

    f.clock.set(T0 + time::Duration::minutes(5));
    for (label, id) in [
        ("draf", &draft),
        ("terjadwal", &future),
        ("berakhir", &ended),
        ("diarsipkan", &archived),
        ("terhapus", &deleted),
        ("kanal aplikasi", &app_only),
    ] {
        let r = f.public(&format!("/v1/public/content/items/{id}")).await;
        assert_eq!(r.status, 404, "{label}");
        assert_eq!(
            without_cid(&r),
            baseline,
            "{label}: isi 404 berbeda dari ID acak"
        );
        assert!(!r.body.contains(id.as_str()), "{label}");
    }
    // Halaman tetap draf/terjadwal: halaman tidak ditemukan, sama dengan halaman tanpa konten.
    for p in ["home", "services"] {
        let r = f.public(&format!("/v1/public/content/pages/{p}")).await;
        assert_eq!(r.status, 404, "{p}");
        assert_eq!(without_cid(&r), baseline, "{p}");
    }
    // Daftar publik tidak memuat satu pun.
    let list = f.public("/v1/public/content/items?limit=100").await;
    assert_eq!(list.status, 200);
    for id in [&draft, &future, &ended, &archived, &deleted, &app_only] {
        assert!(!list.body.contains(id.as_str()), "{id}");
    }
    // ID draf sebagai cursor = daftar kosong yang sama dengan cursor basi.
    let by_draft = f
        .public(&format!("/v1/public/content/items?cursor={draft}"))
        .await;
    assert_eq!(by_draft.json()["data"]["items"], json!([]));
    let by_random = f
        .public(&format!("/v1/public/content/items?cursor={random}"))
        .await;
    assert_eq!(by_random.json()["data"]["items"], json!([]));
    // Setelah waktu mulai tiba, konten terjadwal tampil (US-1101 AC2).
    f.clock.set(T0 + h);
    assert_eq!(
        f.public("/v1/public/content/pages/services").await.status,
        200
    );
}

// trace: US-1802 AC1, US-1802 AC2
#[tokio::test(flavor = "multi_thread")]
async fn site_list_follows_channel_page_and_new_fixed_page_version_replaces_old() {
    let f = Fixture::new(ROOMY).await;
    let h = time::Duration::hours(1);
    let a1 = f
        .draft(json!({"content_type": "article", "title": "Artikel 1", "channel": "app_and_site", "site_page": "download_app"}))
        .await;
    f.schedule(&a1, json!({})).await;
    f.clock.set(T0 + time::Duration::minutes(1));
    let a2 = f
        .draft(json!({"content_type": "article", "title": "Artikel 2", "channel": "site", "site_page": "download_app"}))
        .await;
    f.schedule(&a2, json!({})).await;
    let first = f
        .public("/v1/public/content/items?site_page=download_app&content_type=article&limit=1")
        .await
        .json();
    assert_eq!(first["data"]["items"][0]["content_id"], a2.as_str());
    assert_eq!(first["data"]["has_more"], true);
    let cursor = first["data"]["next_cursor"].as_str().unwrap();
    let second = f
        .public(&format!(
            "/v1/public/content/items?site_page=download_app&content_type=article&limit=1&cursor={cursor}"
        ))
        .await
        .json();
    assert_eq!(second["data"]["items"][0]["content_id"], a1.as_str());
    assert_eq!(second["data"]["has_more"], false);

    let v1 = f.draft(page("privacy_terms", "Kebijakan v1", "site")).await;
    f.schedule(&v1, json!({})).await;
    let v2 = f
        .draft(page("privacy_terms", "Kebijakan v2", "app_and_site"))
        .await;
    f.schedule(&v2, json!({"publish_start_at": rfc(T0 + h)}))
        .await;
    let now = f
        .public("/v1/public/content/pages/privacy_terms")
        .await
        .json();
    assert_eq!(now["data"]["content_id"], v1.as_str());
    f.clock.set(T0 + h);
    let later = f
        .public("/v1/public/content/pages/privacy_terms")
        .await
        .json();
    assert_eq!(later["data"]["content_id"], v2.as_str());
    assert_eq!(
        f.public(&format!("/v1/public/content/items/{v1}"))
            .await
            .status,
        404
    );
}

// trace: US-1801 AC3, US-1802 AC1, US-1802 AC3 (CR-058: daftar dan detail promo kanal situs)
#[tokio::test(flavor = "multi_thread")]
async fn site_promo_list_and_detail_show_only_live_site_promos_without_price_fields() {
    let f = Fixture::new(ROOMY).await;
    let h = time::Duration::hours(1);
    let promo = |title: &str, channel: &str| {
        let mut b = json!({"content_type": "promo", "title": title,
            "body": "Informasi promo sintetis.", "channel": channel});
        if channel != "app" {
            b["site_page"] = json!("home");
        }
        b
    };
    let live_site = f.draft(promo("Promo situs tayang", "site")).await;
    f.schedule(&live_site, json!({})).await;
    let live_both = f
        .draft(promo("Promo aplikasi dan situs tayang", "app_and_site"))
        .await;
    f.schedule(&live_both, json!({})).await;
    let draft = f.draft(promo("Promo draf", "site")).await;
    let future = f.draft(promo("Promo terjadwal", "site")).await;
    f.schedule(&future, json!({"publish_start_at": rfc(T0 + h)}))
        .await;
    let ended = f.draft(promo("Promo berakhir", "site")).await;
    f.schedule(
        &ended,
        json!({"publish_end_at": rfc(T0 + time::Duration::minutes(1))}),
    )
    .await;
    let archived = f.draft(promo("Promo diarsipkan", "site")).await;
    let r = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{archived}/archive"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let deleted = f.draft(promo("Promo terhapus", "site")).await;
    f.schedule(&deleted, json!({})).await;
    let r = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{deleted}/delete"),
            &json!({"delete_reason": "uji"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let app_only = f.draft(promo("Promo aplikasi saja", "app")).await;
    f.schedule(&app_only, json!({})).await;
    let article = f
        .draft(json!({"content_type": "article", "title": "Artikel tayang", "channel": "site", "site_page": "home"}))
        .await;
    f.schedule(&article, json!({})).await;
    f.clock.set(T0 + time::Duration::minutes(5));

    // Daftar promo situs: hanya promo tayang kanal situs, tanpa jenis lain; cache dan cookie sama dengan artikel.
    let list = f
        .public("/v1/public/content/items?content_type=promo&limit=100")
        .await;
    assert_eq!(list.status, 200, "{}", list.body);
    assert_eq!(list.header("cache-control"), Some("no-store"));
    assert_eq!(list.header("set-cookie"), None);
    let items = list.json()["data"]["items"].as_array().unwrap().clone();
    assert!(
        items.iter().all(|i| i["content_type"] == "promo"),
        "{items:?}"
    );
    let ids: Vec<&str> = items
        .iter()
        .map(|i| i["content_id"].as_str().unwrap())
        .collect();
    assert!(ids.contains(&live_site.as_str()));
    assert!(ids.contains(&live_both.as_str()));
    for (label, id) in [
        ("draf", &draft),
        ("terjadwal", &future),
        ("berakhir", &ended),
        ("diarsipkan", &archived),
        ("terhapus", &deleted),
        ("kanal aplikasi", &app_only),
        ("artikel", &article),
    ] {
        assert!(
            !list.body.contains(id.as_str()),
            "{label} bocor ke daftar promo"
        );
    }
    // Batas Beranda (3) dihormati.
    let three = f
        .public("/v1/public/content/items?content_type=promo&limit=3")
        .await;
    assert!(three.json()["data"]["items"].as_array().unwrap().len() <= 3);

    // Detail: promo tayang 200 tanpa field harga, potongan, atau voucher; selain itu 404 identik dengan ID acak.
    let random = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e78);
    let baseline = without_cid(
        &f.public(&format!("/v1/public/content/items/{random}"))
            .await,
    );
    for id in [&live_site, &live_both] {
        let r = f.public(&format!("/v1/public/content/items/{id}")).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        let d = r.json()["data"].clone();
        assert_eq!(d["content_type"], "promo");
        for k in d.as_object().unwrap().keys() {
            assert!(
                !["price", "discount", "voucher", "margin", "amount", "fee"]
                    .iter()
                    .any(|p| k.contains(p)),
                "field harga di respons publik: {k}"
            );
        }
    }
    for (label, id) in [
        ("draf", &draft),
        ("terjadwal", &future),
        ("berakhir", &ended),
        ("diarsipkan", &archived),
        ("terhapus", &deleted),
        ("kanal aplikasi", &app_only),
    ] {
        let r = f.public(&format!("/v1/public/content/items/{id}")).await;
        assert_eq!(r.status, 404, "{label}");
        assert_eq!(
            without_cid(&r),
            baseline,
            "{label}: isi 404 berbeda dari ID acak"
        );
    }
}

// trace: TD-668 Q1 dan Q2 (CR-058): promo kanal situs tanpa halaman tujuan; "Berlaku sampai" dari publish_end_at
#[tokio::test(flavor = "multi_thread")]
async fn site_promo_without_page_is_saved_and_exposes_end_only_for_promos() {
    let f = Fixture::new(ROOMY).await;
    let end = T0 + time::Duration::days(30);
    // Q2: promo kanal situs (dan aplikasi+situs) boleh tanpa halaman situs tujuan.
    let with_end = f
        .draft(
            json!({"content_type": "promo", "title": "Promo berbatas sintetis", "channel": "site"}),
        )
        .await;
    f.schedule(&with_end, json!({"publish_end_at": rfc(end)}))
        .await;
    let open = f
        .draft(json!({"content_type": "promo", "title": "Promo tanpa batas sintetis", "channel": "app_and_site"}))
        .await;
    f.schedule(&open, json!({})).await;
    let article = f
        .draft(json!({"content_type": "article", "title": "Artikel berbatas sintetis", "channel": "site", "site_page": "articles"}))
        .await;
    f.schedule(&article, json!({"publish_end_at": rfc(end)}))
        .await;
    f.clock.set(T0 + time::Duration::minutes(5));

    // Negatif Q2: jenis selain promo tetap wajib halaman situs; promo kanal aplikasi tetap tanpa halaman.
    for (label, body, field, code) in [
        (
            "artikel situs tanpa halaman",
            json!({"content_type": "article", "title": "x", "channel": "site"}),
            "site_page",
            "required",
        ),
        (
            "banner situs tanpa halaman",
            json!({"content_type": "banner", "title": "x", "channel": "app_and_site"}),
            "site_page",
            "required",
        ),
        (
            "promo aplikasi dengan halaman",
            json!({"content_type": "promo", "title": "x", "channel": "app", "site_page": "home"}),
            "site_page",
            "not_allowed",
        ),
    ] {
        let r = f.admin("POST", "/backoffice/v1/contents", &body).await;
        assert_eq!(r.status, 422, "{label}: {}", r.body);
        assert!(
            r.body.contains(field) && r.body.contains(code),
            "{label}: {}",
            r.body
        );
    }

    // Q1: detail promo membawa publish_end_at; promo tanpa batas akhir = null; jenis lain selalu null.
    let detail = |id: String| {
        let f = &f;
        async move {
            let r = f.public(&format!("/v1/public/content/items/{id}")).await;
            assert_eq!(r.status, 200, "{}", r.body);
            r.json()["data"].clone()
        }
    };
    let d = detail(with_end.clone()).await;
    assert_eq!(d["site_page"], Value::Null);
    let got = OffsetDateTime::parse(d["publish_end_at"].as_str().unwrap(), &Rfc3339).unwrap();
    assert_eq!(got, end);
    let d = detail(open.clone()).await;
    assert!(d.as_object().unwrap().contains_key("publish_end_at"), "{d}");
    assert_eq!(d["publish_end_at"], Value::Null);
    let d = detail(article.clone()).await;
    // Jenis lain: field tidak ada (lihat live_fixed_page_is_public_without_cookie_or_editorial_fields).
    assert!(
        !d.as_object().unwrap().contains_key("publish_end_at"),
        "batas akhir non-promo bocor: {d}"
    );

    // Daftar promo memuat keduanya (tanpa halaman situs) dengan publish_end_at yang sama dengan detail.
    let list = f
        .public("/v1/public/content/items?content_type=promo&limit=100")
        .await;
    assert_eq!(list.status, 200, "{}", list.body);
    let items = list.json()["data"]["items"].as_array().unwrap().clone();
    let find = |id: &str| {
        items
            .iter()
            .find(|i| i["content_id"] == id)
            .cloned()
            .unwrap_or_else(|| panic!("{id} tidak ada di daftar promo"))
    };
    assert!(find(&with_end)["publish_end_at"].is_string());
    assert_eq!(find(&open)["publish_end_at"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn invalid_page_and_filters_are_rejected_without_details() {
    let f = Fixture::new(ROOMY).await;
    for p in [
        "/v1/public/content/pages/admin",
        "/v1/public/content/pages/HOME",
        "/v1/public/content/items/bukan-uuid",
    ] {
        let r = f.public(p).await;
        assert_eq!(r.status, 404, "{p}");
        assert_eq!(r.json()["metadata"]["rc"], "3001");
    }
    for q in [
        "site_page=lain",
        "content_type=html",
        "limit=x",
        "limit=0",
        "limit=101",
        "cursor=bukan-uuid",
        "tidak_dikenal=1",
    ] {
        let r = f.public(&format!("/v1/public/content/items?{q}")).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(r.header("content-type"), Some("application/json"));
    }
    // Endpoint backoffice tetap wajib login walau dipanggil dari jalur yang sama (default deny).
    assert_eq!(f.public("/backoffice/v1/contents").await.status, 401);
    assert_eq!(f.public("/v1/public/content/lain").await.status, 404);
    common::assert_gagal("GET", "/v1/public/content/pages/{site_page}");
    common::assert_gagal("GET", "/v1/public/content/items/{content_id}");
    common::assert_gagal("GET", "/v1/public/content/items");
}

// trace: ADR-012 butir 3 (batas laju per sumber dan global)
#[tokio::test(flavor = "multi_thread")]
async fn public_endpoints_are_rate_limited_per_source() {
    let f = Fixture::new(RateBudget {
        per_source: 3,
        global: 1_000,
    })
    .await;
    for _ in 0..3 {
        assert_eq!(f.public("/v1/public/content/pages/admin").await.status, 404);
    }
    let r = f.public("/v1/public/content/items").await;
    assert_eq!(r.status, 429);
    assert_eq!(r.json()["metadata"]["rc"], "1006");
    assert_eq!(r.header("content-type"), Some("application/json"));
    // Backoffice memakai anggaran terpisah (M-47).
    let b = f
        .admin("GET", "/backoffice/v1/contents?limit=1", &json!(null))
        .await;
    assert_ne!(b.status, 429);
}

// trace: CR-043
#[tokio::test(flavor = "multi_thread")]
async fn site_texts_are_public_for_live_slots_only_and_never_leak_through_item_endpoints() {
    let f = Fixture::new(ROOMY).await;
    let r = f.public("/v1/public/content/site-texts").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.header("set-cookie"), None);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let data = r.json()["data"]["items"].as_array().unwrap().clone();
    // Teks awal hasil migrasi: tujuh slot, hanya slot dan isian (tanpa kolom editorial).
    let slots: Vec<&str> = data.iter().map(|d| d["slot"].as_str().unwrap()).collect();
    for s in [
        "hero_cards",
        "download_band_default",
        "download_band_services",
        "download_band_contact",
        "download_band_for_business",
        "security_banner",
        "service_tabs",
    ] {
        assert!(slots.contains(&s), "{s} tidak ada: {slots:?}");
    }
    let hero = data.iter().find(|d| d["slot"] == "hero_cards").unwrap();
    assert_eq!(hero["fields"]["card2_value"], "100% Transparan");
    assert_eq!(hero.as_object().unwrap().len(), 2);
    // Draf versi baru tidak bocor; setelah tayang menggantikan teks awal; setelah diarsipkan slot hilang
    // dari respons (situs memakai teks bawaannya).
    let id = f
        .draft(json!({"content_type": "site_text", "title": "", "channel": "site", "text_slot": "security_banner",
                      "text_fields": {"title": "Judul rahasia draf", "text": "Isi rahasia draf"}}))
        .await;
    let body = f.public("/v1/public/content/site-texts").await.body;
    assert!(!body.contains("rahasia draf"), "draf bocor: {body}");
    f.schedule(&id, json!({})).await;
    let r = f.public("/v1/public/content/site-texts").await.json();
    let banner = r["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["slot"] == "security_banner")
        .unwrap()
        .clone();
    assert_eq!(banner["fields"]["title"], "Judul rahasia draf");
    let a = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{id}/archive"),
            &json!({}),
        )
        .await;
    assert_eq!(a.status, 200, "{}", a.body);
    let r = f.public("/v1/public/content/site-texts").await.json();
    let slots: Vec<&str> = r["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["slot"].as_str().unwrap())
        .collect();
    assert!(!slots.contains(&"security_banner"), "{slots:?}");
    assert!(slots.contains(&"hero_cards"));
    // Jalur item dan daftar umum tidak pernah mengeluarkan teks situs, juga dengan saringan jenisnya.
    let list = f
        .public("/v1/public/content/items?content_type=site_text")
        .await
        .json();
    assert_eq!(list["data"]["items"].as_array().unwrap().len(), 0);
    let live = f
        .admin(
            "GET",
            "/backoffice/v1/contents?content_type=site_text&status=live&limit=100",
            &json!(null),
        )
        .await
        .json();
    let hero_id = live["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["text_slot"] == "hero_cards")
        .map(|c| c["content_id"].as_str().unwrap().to_string())
        .expect("teks awal hero");
    assert_eq!(
        f.public(&format!("/v1/public/content/items/{hero_id}"))
            .await
            .status,
        404
    );

    // S2: versi terjadwal yang mulainya di masa depan tidak keluar (teks awal tetap tayang). Memakai slot
    // lain dari pemeriksaan tujuh slot di atas, dan dalam test yang sama karena berbagi basis data.
    let h = time::Duration::hours(1);
    let slot_text = async |slot: &str| -> Option<Value> {
        let r = f.public("/v1/public/content/site-texts").await.json();
        r["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["slot"] == slot)
            .cloned()
    };
    let future = f
        .draft(json!({"content_type": "site_text", "title": "", "channel": "site", "text_slot": "download_band_default",
                      "text_fields": {"title": "Judul masa depan", "text": "Isi masa depan"}}))
        .await;
    f.schedule(&future, json!({"publish_start_at": rfc(T0 + h)}))
        .await;
    let body = f.public("/v1/public/content/site-texts").await.body;
    assert!(
        !body.contains("masa depan"),
        "versi mendatang bocor: {body}"
    );
    let seeded = slot_text("download_band_default").await.expect("teks awal");
    assert_eq!(
        seeded["fields"]["title"],
        "Mulai hidup lebih sehat bersama Ruang Sehat"
    );
    // Setelah waktu mulai tiba barulah keluar.
    f.clock.set(T0 + h);
    let now = slot_text("download_band_default").await.unwrap();
    assert_eq!(now["fields"]["title"], "Judul masa depan");
    f.clock.set(T0);

    // S2: baris terhapus lunak tidak keluar, walau berstatus terjadwal dan jendelanya terbuka.
    let gone = f
        .draft(json!({"content_type": "site_text", "title": "", "channel": "site", "text_slot": "download_band_for_business",
                      "text_fields": {"title": "Judul terhapus", "text": "Isi terhapus"}}))
        .await;
    f.schedule(&gone, json!({})).await;
    assert_eq!(
        slot_text("download_band_for_business").await.unwrap()["fields"]["title"],
        "Judul terhapus"
    );
    let r = f
        .admin(
            "POST",
            &format!("/backoffice/v1/contents/{gone}/delete"),
            &json!({"delete_reason": "Salah tayang"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let body = f.public("/v1/public/content/site-texts").await.body;
    assert!(
        !body.contains("Judul terhapus"),
        "baris terhapus bocor: {body}"
    );
    assert!(slot_text("download_band_for_business").await.is_none());
    common::assert_sukses("GET", "/v1/public/content/items");
    common::assert_sukses("GET", "/v1/public/content/site-texts");
}

// trace: CR-043 (S2), ADR-012 butir 3
#[tokio::test(flavor = "multi_thread")]
async fn site_texts_endpoint_is_rate_limited_and_the_429_body_carries_no_texts() {
    let f = Fixture::new(RateBudget {
        per_source: 2,
        global: 1_000,
    })
    .await;
    for _ in 0..2 {
        assert_eq!(f.public("/v1/public/content/site-texts").await.status, 200);
    }
    let r = f.public("/v1/public/content/site-texts").await;
    assert_eq!(r.status, 429);
    assert_eq!(r.json()["metadata"]["rc"], "1006");
    assert_eq!(r.header("content-type"), Some("application/json"));
    assert_eq!(r.json()["data"], json!({}), "{}", r.body);
    assert!(!r.body.contains("Transparan"), "{}", r.body);
    common::assert_gagal("GET", "/v1/public/content/site-texts");
}
