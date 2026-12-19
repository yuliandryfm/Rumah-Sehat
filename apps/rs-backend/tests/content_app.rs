//! Konten di aplikasi pasien tanpa login (US-1102 AC1, AC2; ADR-012 butir 3, ADR-027 butir 5) terhadap PostgreSQL 18
//! (role `rs_app`): hanya konten Tayang kanal aplikasi (`app`, `app_and_site`), urut jadwal tayang terbaru; draf,
//! terjadwal, berakhir, diarsipkan, terhapus, dan konten kanal situs saja tidak tampil (404 identik dengan ID acak);
//! tujuan tautan banner yang diturunkan = 404 ("konten tidak tersedia"); tanpa cookie, `no-store`; batas laju. Konten
//! disiapkan lewat API backoffice sungguhan (admin Konten dengan token realm uji).
//!
//! Epoch berbeda dari berkas konten lain (2030, 2031) dan per test (bulan berbeda di 2033), sehingga konten test lain
//! selalu lebih lama atau belum tayang: urutan teratas daftar selalu milik test itu.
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

const ROOMY: RateBudget = RateBudget {
    per_source: 10_000,
    global: 10_000,
};
const MIN: time::Duration = time::Duration::minutes(1);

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
    let sub = format!("uji-konten-app-{}", id.simple());
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
         VALUES ($1, 'rs_admin', 'admin', $2, $3, 'active', now(), 'Admin Konten Sintetis')",
    )
    .bind(id)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, 'content') RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .bind(id)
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
    async fn new(t0: OffsetDateTime, budget: RateBudget) -> Self {
        let pool = app_pool().await;
        let keys = TestKeys::generate();
        let clock = Arc::new(FixedClock::new(t0));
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

    async fn get(&self, path: &str) -> Resp {
        request(self.addr, "GET", path, &[]).await
    }

    async fn admin(&self, method: &str, path: &str, body: &Value) -> Resp {
        request_json(self.addr, method, path, &[&self.bearer], body).await
    }

    /// Draf baru lalu (bila `live`) dijadwalkan tayang mulai jam uji saat ini.
    async fn content(&self, body: Value, live: bool) -> String {
        let r = self.admin("POST", "/backoffice/v1/contents", &body).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let id = r.json()["data"]["content_id"].as_str().unwrap().to_string();
        if live {
            self.schedule(&id, json!({})).await;
        }
        id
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

    async fn action(&self, id: &str, action: &str, body: Value) {
        let r = self
            .admin(
                "POST",
                &format!("/backoffice/v1/contents/{id}/{action}"),
                &body,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
    }
}

fn rfc(t: OffsetDateTime) -> String {
    t.format(&Rfc3339).unwrap()
}

fn ids(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["content_id"].as_str().unwrap().to_string())
        .collect()
}

fn without_cid(r: &Resp) -> Value {
    let mut v = r.json();
    v.as_object_mut().unwrap().remove("correlation_id");
    v
}

// trace: US-1102 AC1 (konten Tayang tampil urut jadwal tayang, boleh belum masuk), ADR-034 butir 3 (paginasi cursor)
#[tokio::test(flavor = "multi_thread")]
async fn app_list_shows_only_live_app_content_newest_first_without_login() {
    let t0 = datetime!(2033-01-01 01:00:00 UTC);
    let f = Fixture::new(t0, ROOMY).await;
    let banner = f
        .content(
            json!({"content_type": "banner", "title": "Banner aplikasi", "channel": "app"}),
            true,
        )
        .await;
    f.clock.set(t0 + MIN);
    let article = f
        .content(
            json!({"content_type": "article", "title": "Artikel aplikasi dan situs", "body": "## Isi\n\nTeks sintetis.",
                   "category": "Edukasi", "channel": "app_and_site", "site_page": "articles"}),
            true,
        )
        .await;
    f.clock.set(t0 + MIN * 2);
    let info = f
        .content(
            json!({"content_type": "info_page", "title": "Info aplikasi", "body": "Teks sintetis.", "channel": "app"}),
            true,
        )
        .await;
    let site_only = f
        .content(
            json!({"content_type": "article", "title": "Situs saja", "channel": "site", "site_page": "articles"}),
            true,
        )
        .await;
    let draft = f
        .content(
            json!({"content_type": "banner", "title": "Draf", "channel": "app"}),
            false,
        )
        .await;
    let ended = f
        .content(
            json!({"content_type": "promo", "title": "Berakhir", "channel": "app"}),
            false,
        )
        .await;
    f.schedule(&ended, json!({"publish_end_at": rfc(t0 + MIN * 3)}))
        .await;
    let future = f
        .content(
            json!({"content_type": "banner", "title": "Nanti", "channel": "app"}),
            false,
        )
        .await;
    f.schedule(&future, json!({"publish_start_at": rfc(t0 + MIN * 60)}))
        .await;
    f.clock.set(t0 + MIN * 10);

    let r = f.get("/patient/v1/contents?limit=100").await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("GET", "/patient/v1/contents", &r);
    common::assert_sukses("GET", "/patient/v1/contents");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.header("set-cookie"), None);
    let got = ids(&r);
    assert_eq!(got[..3], [info.clone(), article.clone(), banner.clone()]);
    for hidden in [&site_only, &draft, &ended, &future] {
        assert!(!got.contains(hidden), "{hidden} bocor");
    }
    let first = &r.json()["data"]["items"][1];
    assert_eq!(first["title"], "Artikel aplikasi dan situs");
    assert_eq!(first["body"], "## Isi\n\nTeks sintetis.");
    assert_eq!(first["published_at"], rfc(t0 + MIN));
    let keys: Vec<String> = first.as_object().unwrap().keys().cloned().collect();
    for hidden in [
        "editorial_status",
        "display_status",
        "deleted_at",
        "created_at",
        "channel",
    ] {
        assert!(
            !keys.iter().any(|k| k == hidden),
            "{hidden} bocor: {keys:?}"
        );
    }

    // Saringan jenis (beranda: banner) dan paginasi cursor.
    let r = f
        .get("/patient/v1/contents?content_type=banner&limit=100")
        .await;
    assert_eq!(ids(&r)[0], banner);
    assert!(
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["content_type"] == "banner")
    );
    let p1 = f.get("/patient/v1/contents?limit=1").await;
    assert_eq!(ids(&p1), std::slice::from_ref(&info));
    assert_eq!(p1.json()["data"]["has_more"], true);
    let cursor = p1.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let p2 = f
        .get(&format!("/patient/v1/contents?limit=1&cursor={cursor}"))
        .await;
    assert_eq!(ids(&p2), [article]);
    // ID draf sebagai cursor = daftar kosong (jadwal tidak bocor).
    let r = f.get(&format!("/patient/v1/contents?cursor={draft}")).await;
    assert_eq!(r.json()["data"]["items"], json!([]));
}

// trace: US-1102 AC2 (tujuan banner tersedia terbuka; tidak lagi tersedia = 404 "konten tidak tersedia"), US-1101 AC2
#[tokio::test(flavor = "multi_thread")]
async fn app_detail_opens_live_target_and_hides_everything_else_identically() {
    let t0 = datetime!(2033-02-01 01:00:00 UTC);
    let f = Fixture::new(t0, ROOMY).await;
    let random = Uuid::from_u128(0x0193_6f8e_9c01_7e02_8f03_1a2b_3c4d_5e78);
    let baseline = f.get(&format!("/patient/v1/contents/{random}")).await;
    assert_eq!(baseline.status, 404);
    let baseline = without_cid(&baseline);

    let target = f
        .content(
            json!({"content_type": "article", "title": "Artikel tujuan", "body": "Teks sintetis.", "channel": "app"}),
            true,
        )
        .await;
    let banner = f
        .content(
            json!({"content_type": "banner", "title": "Banner bertautan", "channel": "app",
                   "link_target_type": "article", "link_target_ref": target}),
            true,
        )
        .await;
    let r = f.get(&format!("/patient/v1/contents/{banner}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["link_target_type"], "article");
    assert_eq!(r.json()["data"]["link_target_ref"], target.as_str());
    let r = f.get(&format!("/patient/v1/contents/{target}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_envelope("GET", "/patient/v1/contents/{content_id}", &r);
    common::assert_sukses("GET", "/patient/v1/contents/{content_id}");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    assert_eq!(r.json()["data"]["content_id"], target.as_str());
    assert_eq!(r.json()["data"]["body"], "Teks sintetis.");

    let site_only = f
        .content(
            json!({"content_type": "article", "title": "Situs saja", "channel": "site", "site_page": "articles"}),
            true,
        )
        .await;
    let draft = f
        .content(
            json!({"content_type": "article", "title": "Draf", "channel": "app"}),
            false,
        )
        .await;
    let deleted = f
        .content(
            json!({"content_type": "article", "title": "Terhapus", "channel": "app"}),
            true,
        )
        .await;
    f.action(&deleted, "delete", json!({"delete_reason": "uji"}))
        .await;
    // Tujuan banner diarsipkan: tidak lagi tersedia.
    f.action(&target, "archive", json!({})).await;
    f.clock.set(t0 + MIN);
    for (label, id) in [
        ("situs saja", &site_only),
        ("draf", &draft),
        ("terhapus", &deleted),
        ("tujuan diarsipkan", &target),
    ] {
        let r = f.get(&format!("/patient/v1/contents/{id}")).await;
        assert_eq!(r.status, 404, "{label}");
        assert_eq!(without_cid(&r), baseline, "{label}");
    }
    let r = f.get("/patient/v1/contents/bukan-uuid").await;
    assert_eq!(r.status, 404, "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/contents/{content_id}");
}

// trace: KU-01 (saringan tidak valid), ADR-027 butir 5 (batas laju jalur tanpa login)
#[tokio::test(flavor = "multi_thread")]
async fn invalid_filters_are_rejected_and_requests_are_rate_limited() {
    let f = Fixture::new(datetime!(2033-03-01 01:00:00 UTC), ROOMY).await;
    for q in [
        "limit=0",
        "limit=101",
        "cursor=bukan-uuid",
        "content_type=tidak_dikenal",
        "lain=1",
    ] {
        let r = f.get(&format!("/patient/v1/contents?{q}")).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(r.json()["metadata"]["rc"], "1001", "{q}");
    }
    common::assert_gagal("GET", "/patient/v1/contents");

    let tight = Fixture::new(
        datetime!(2033-03-01 01:00:00 UTC),
        RateBudget {
            per_source: 1,
            global: 10_000,
        },
    )
    .await;
    assert_eq!(tight.get("/patient/v1/contents").await.status, 200);
    let r = tight.get("/patient/v1/contents").await;
    assert_eq!(r.status, 429, "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
}
