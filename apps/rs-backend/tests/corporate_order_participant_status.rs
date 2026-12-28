//! TD-1360 (dari US-1908 HR): ringkasan jumlah per status undangan untuk seluruh pesanan dan saringan status undangan
//! (termasuk "Perlu tindakan" = gagal kirim + kedaluwarsa) di `GET /v1/corporate/orders/{corporate_order_id}/participants`
//! lewat proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan), terhadap PostgreSQL 18
//! sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Pesanan dan
//! undangan dibuat langsung lewat SQL (riwayat status + proyeksi, mengikuti rantai versi database). Data sintetis.
//!
//! T1 isolasi tenant (ADR-028 butir 1): endpoint ini sudah terdaftar di harness `tests/corporate_isolation.rs`; berkas ini
//! menambah kasus negatif khusus parameter baru: HR perusahaan lain dengan saringan apa pun (termasuk nilai tidak sah)
//! `404` `3001` tanpa jumlah atau nama peserta; token realm lain dan tanpa token `401`; jumlah dan saringan tidak pernah
//! memuat peserta pesanan atau perusahaan lain. Kesamaan rumus SQL dengan `HrInvitationStatus::derive`: setiap status HR
//! dibentuk, lalu status butir (diturunkan di Rust) = saringan (diturunkan di SQL) = ringkasan.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token,
};
use foundation::{SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::Value;
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::Arc;

/// Semua status undangan HR beserta saringan gabungan, urutan sama dengan `invitation_counts`.
const STATUSES: [&str; 9] = [
    "not_sent",
    "no_email",
    "queued",
    "sent",
    "expired",
    "send_failed",
    "accepted",
    "declined",
    "cancelled",
];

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

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
}

/// Status undangan yang dibentuk untuk satu peserta: `None` = tanpa undangan.
#[derive(Clone, Copy)]
enum Shape {
    /// Status tersimpan dengan batas berlaku di masa depan.
    Live(&'static str),
    /// Status tersimpan dengan batas berlaku yang sudah lewat.
    Past(&'static str),
}

async fn world() -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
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
    World { addr, keys, app }
}

impl World {
    fn hr_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    async fn get(&self, path: &str, headers: &[&str]) -> Resp {
        common::request(self.addr, "GET", path, headers).await
    }

    async fn list(&self, hr: &str, order: Uuid, query: &str) -> Resp {
        self.get(
            &format!("/v1/corporate/orders/{order}/participants{query}"),
            &[&self.hr_bearer(hr)],
        )
        .await
    }

    /// Semua peserta (ID -> status undangan butir) lewat semua halaman `query` (`limit` kecil supaya berhalaman).
    async fn all_pages(
        &self,
        hr: &str,
        order: Uuid,
        filter: Option<&str>,
    ) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..50 {
            let mut q = String::from("?limit=2");
            if let Some(f) = filter {
                q.push_str(&format!("&invitation_status={f}"));
            }
            if let Some(c) = &cursor {
                q.push_str(&format!("&cursor={c}"));
            }
            let r = self.list(hr, order, &q).await;
            assert_eq!(r.status, 200, "{}", r.body);
            let d = &r.json()["data"];
            for i in d["items"].as_array().unwrap() {
                out.push((
                    i["corporate_participant_id"].as_str().unwrap().to_string(),
                    i["invitation"]["status"].as_str().unwrap().to_string(),
                ));
            }
            if d["has_more"] != Value::Bool(true) {
                return out;
            }
            cursor = Some(d["next_cursor"].as_str().unwrap().to_string());
        }
        panic!("halaman tidak berakhir");
    }

    async fn company(&self) -> Company {
        let client = new_id();
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Status Undangan No. 1', '0210000000', 'active', 'self_registered')",
        )
        .bind(client)
        .bind(format!("PT Status Undangan {}", random_hex(3).to_uppercase()))
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-status-undangan-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
        )
        .bind(hr_account)
        .bind(&hr)
        .bind(format!("{hr}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
        )
        .bind(new_id())
        .bind(hr_account)
        .bind(client)
        .execute(&self.app)
        .await
        .unwrap();
        Company {
            client,
            hr_account,
            hr,
        }
    }

    /// Pesanan Lunas (menunggu jadwal) milik `c` dengan `n` peserta beku bernama `<awalan> NN`; peserta ke-`i` tanpa
    /// email bila `i` ada di `no_email`. Mengembalikan ID pesanan dan ID peserta urut nama.
    async fn order(
        &self,
        c: &Company,
        awalan: &str,
        n: usize,
        no_email: &[usize],
    ) -> (Uuid, Vec<Uuid>) {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Klinik Status Undangan {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
        )
        .bind(st)
        .bind(format!("lab_{}", random_hex(4)))
        .bind(format!("Paket Lab Status Undangan {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
        )
        .bind(offer)
        .bind(partner)
        .bind(st)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'partner_site', $6)",
        )
        .bind(order)
        .bind(c.hr_account)
        .bind(c.client)
        .bind(offer)
        .bind(partner)
        .bind(i32::try_from(n).unwrap())
        .execute(&self.app)
        .await
        .unwrap();
        for (v, from, to, actor) in [
            (1, None, "awaiting_payment", Some(c.hr_account)),
            (2, Some("awaiting_payment"), "paid_awaiting_schedule", None),
        ] {
            sqlx::query(
                "INSERT INTO app.corporate_order_status_event \
                     (id, corporate_order_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
                 VALUES ($1, $2, $3, $4, $5, CASE WHEN $6::uuid IS NULL THEN 'system' ELSE 'corporate_admin' END, $6, $7)",
            )
            .bind(new_id())
            .bind(order)
            .bind(v)
            .bind(from)
            .bind(to)
            .bind(actor)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
        }
        // Proyeksi lahir di versi 1 lalu maju satu versi (penjaga maju-saja database).
        sqlx::query(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
        )
        .bind(order)
        .bind(c.client)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, updated_at = now() \
             WHERE corporate_order_id = $1",
        )
        .bind(order)
        .execute(&self.app)
        .await
        .unwrap();
        let mut ids = Vec::with_capacity(n);
        for i in 0..n {
            let id = new_id();
            let name = format!("{awalan} {i:02}");
            let email =
                (!no_email.contains(&i)).then(|| format!("peserta-{}@contoh.co.id", random_hex(6)));
            // Database mewajibkan email atau telepon; peserta tanpa email dihubungi lewat telepon sintetis.
            let phone = email.is_none().then(|| {
                format!(
                    "+62812{:08}",
                    u32::from_str_radix(&random_hex(3), 16).unwrap() % 100_000_000
                )
            });
            sqlx::query(
                "INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, phone, birth_date) \
                 VALUES ($1, $2, $2, $3, $4, $5, $6, DATE '1990-01-01')",
            )
            .bind(id)
            .bind(c.hr_account)
            .bind(c.client)
            .bind(&name)
            .bind(&email)
            .bind(&phone)
            .execute(&self.app)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.corporate_order_participant \
                   (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, phone, birth_date) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, DATE '1990-01-01')",
            )
            .bind(new_id())
            .bind(order)
            .bind(c.client)
            .bind(id)
            .bind(&name)
            .bind(&email)
            .bind(&phone)
            .execute(&self.app)
            .await
            .unwrap();
            ids.push(id);
        }
        (order, ids)
    }

    /// Akun pasien sintetis (pelaku jawaban `accepted`/`declined`; database mewajibkan pelaku pasien).
    async fn patient(&self) -> Uuid {
        let account = new_id();
        let sub = format!("pasien-status-undangan-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
        )
        .bind(account)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .execute(&self.app)
        .await
        .unwrap();
        account
    }

    /// Undangan peserta `p` pesanan `order` dengan status tersimpan dan batas berlaku sesuai `shape`, dibuat
    /// `age_minutes` menit lalu (undangan yang lebih baru menang sebagai undangan terbaru).
    async fn invitation(
        &self,
        c: &Company,
        order: Uuid,
        p: Uuid,
        shape: Shape,
        age_minutes: i64,
        patient: Uuid,
    ) {
        let (status, past) = match shape {
            Shape::Live(s) => (s, false),
            Shape::Past(s) => (s, true),
        };
        let inv = new_id();
        // Kedaluwarsa: dibuat lebih dulu dan batasnya sudah lewat; hidup: batas 72 jam dari pembuatan.
        let (created_offset, expires_offset) = if past {
            (age_minutes + 120, age_minutes + 60)
        } else {
            (age_minutes, age_minutes - 72 * 60)
        };
        sqlx::query(
            "INSERT INTO app.corporate_invitation \
                 (id, created_at, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
             VALUES ($1, now() - make_interval(mins => $2::int), $3, $4, $5, now() - make_interval(mins => $6::int))",
        )
        .bind(inv)
        .bind(i32::try_from(created_offset).unwrap())
        .bind(c.client)
        .bind(order)
        .bind(p)
        .bind(i32::try_from(expires_offset).unwrap())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_status_event \
                 (id, corporate_invitation_id, version, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 1, 'queued', 'system', $3)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_state \
                 (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) \
             VALUES ($1, 'queued', 1, $2, $3, $4)",
        )
        .bind(inv)
        .bind(c.client)
        .bind(order)
        .bind(p)
        .execute(&self.app)
        .await
        .unwrap();
        if status == "queued" {
            return;
        }
        let actor_patient = matches!(status, "accepted" | "declined");
        sqlx::query(
            "INSERT INTO app.corporate_invitation_status_event \
                 (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 2, 'queued', $3, $4, $5, $6)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(status)
        .bind(if actor_patient { "patient" } else { "system" })
        .bind(actor_patient.then_some(patient))
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_invitation_state SET status = $2, version = 2, updated_at = now() \
             WHERE corporate_invitation_id = $1",
        )
        .bind(inv)
        .bind(status)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Pesanan berisi setiap status undangan HR. Mengembalikan pesanan dan status yang diharapkan per peserta.
    async fn order_with_every_status(
        &self,
        c: &Company,
        awalan: &str,
    ) -> (Uuid, BTreeMap<String, &'static str>) {
        // Urutan peserta (indeks) -> bentuk undangan dan status HR yang diharapkan.
        let plan: [(Option<Shape>, &'static str); 13] = [
            (None, "not_sent"),
            (None, "no_email"),
            (Some(Shape::Live("queued")), "queued"),
            (Some(Shape::Live("sent")), "sent"),
            (Some(Shape::Past("sent")), "expired"),
            (Some(Shape::Past("queued")), "expired"),
            (Some(Shape::Live("send_failed")), "send_failed"),
            // Gagal kirim yang batasnya lewat tetap gagal kirim (bukan kedaluwarsa), sama dengan derive.
            (Some(Shape::Past("send_failed")), "send_failed"),
            (Some(Shape::Live("accepted")), "accepted"),
            // Jawaban tidak menjadi kedaluwarsa walau batasnya lewat.
            (Some(Shape::Past("accepted")), "accepted"),
            (Some(Shape::Live("declined")), "declined"),
            (Some(Shape::Live("cancelled")), "cancelled"),
            // Diisi di bawah: undangan lama gagal kirim lalu undangan baru terkirim (terbaru menang).
            (None, "sent"),
        ];
        let (order, ids) = self.order(c, awalan, plan.len(), &[1]).await;
        let patient = self.patient().await;
        let mut expected = BTreeMap::new();
        for ((shape, want), id) in plan.iter().zip(&ids) {
            if let Some(s) = shape {
                self.invitation(c, order, *id, *s, 10, patient).await;
            }
            expected.insert(id.to_string(), *want);
        }
        let last = *ids.last().unwrap();
        self.invitation(c, order, last, Shape::Live("send_failed"), 30, patient)
            .await;
        self.invitation(c, order, last, Shape::Live("sent"), 5, patient)
            .await;
        (order, expected)
    }
}

fn counts_of(r: &Resp) -> BTreeMap<String, i64> {
    r.json()["data"]["invitation_counts"]
        .as_object()
        .unwrap_or_else(|| panic!("tanpa invitation_counts: {}", r.body))
        .iter()
        .map(|(k, v)| (k.clone(), v.as_i64().unwrap()))
        .collect()
}

fn expected_counts(expected: &BTreeMap<String, &'static str>) -> BTreeMap<String, i64> {
    let mut m: BTreeMap<String, i64> = STATUSES.iter().map(|s| ((*s).to_string(), 0)).collect();
    for s in expected.values() {
        *m.get_mut(*s).unwrap() += 1;
    }
    let needs = m["send_failed"] + m["expired"];
    m.insert("needs_action".into(), needs);
    m.insert("total".into(), i64::try_from(expected.len()).unwrap());
    m
}

// trace: TD-1360 (ringkasan jumlah seluruh pesanan per status; saringan per status dan "Perlu tindakan"), US-1908 AC6,
// AC7 (status ditolak/gagal kirim), AC5 (kedaluwarsa diturunkan dari batas berlaku)
#[tokio::test]
async fn counts_and_filters_match_item_status_for_every_status() {
    let w = world().await;
    let a = w.company().await;
    let (order, expected) = w.order_with_every_status(&a, "Status Semua").await;
    // Pesanan lain perusahaan yang sama dan pesanan perusahaan lain tidak ikut terhitung.
    let (other_order, _) = w.order_with_every_status(&a, "Status Lain").await;
    let b = w.company().await;
    let _ = w.order_with_every_status(&b, "Status Perusahaan B").await;

    let first = w.list(&a.hr, order, "").await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.header("cache-control"), Some("no-store"));
    let want = expected_counts(&expected);
    assert_eq!(counts_of(&first), want);
    assert_eq!(want["needs_action"], 4);
    assert_eq!(want["total"], 13);

    // Status butir (Rust) sama dengan rencana, lewat semua halaman.
    let all = w.all_pages(&a.hr, order, None).await;
    assert_eq!(all.len(), expected.len());
    for (id, status) in &all {
        assert_eq!(status, expected[id], "peserta {id}");
    }

    // Setiap saringan: tepat peserta dengan status itu (SQL = Rust), urut nama tanpa ganda, ringkasan tetap seluruh
    // pesanan.
    let mut filters: Vec<&str> = STATUSES.to_vec();
    filters.push("needs_action");
    for f in filters {
        let got = w.all_pages(&a.hr, order, Some(f)).await;
        let want_ids: BTreeSet<&String> = expected
            .iter()
            .filter(|(_, s)| {
                if f == "needs_action" {
                    matches!(**s, "send_failed" | "expired")
                } else {
                    **s == f
                }
            })
            .map(|(id, _)| id)
            .collect();
        let got_ids: BTreeSet<&String> = got.iter().map(|(id, _)| id).collect();
        assert_eq!(got_ids.len(), got.len(), "ganda pada saringan {f}");
        assert_eq!(got_ids, want_ids, "saringan {f}");
        for (_, s) in &got {
            if f == "needs_action" {
                assert!(matches!(s.as_str(), "send_failed" | "expired"), "{f}: {s}");
            } else {
                assert_eq!(s, f);
            }
        }
        let r = w
            .list(&a.hr, order, &format!("?invitation_status={f}"))
            .await;
        assert_eq!(counts_of(&r), want, "ringkasan berubah oleh saringan {f}");
    }

    // Pesanan lain perusahaan yang sama punya ringkasannya sendiri.
    let r = w.list(&a.hr, other_order, "").await;
    assert_eq!(counts_of(&r)["total"], 13);
}

// trace: TD-1360 (halaman sesudah saringan: kursor tetap urut nama dan tidak melompati peserta)
#[tokio::test]
async fn filtered_pages_follow_name_order_with_cursor() {
    let w = world().await;
    let a = w.company().await;
    let (order, ids) = w.order(&a, "Halaman Saring", 7, &[]).await;
    let patient = w.patient().await;
    // Peserta genap gagal kirim, ganjil terkirim.
    for (i, id) in ids.iter().enumerate() {
        let shape = if i % 2 == 0 {
            Shape::Live("send_failed")
        } else {
            Shape::Live("sent")
        };
        w.invitation(&a, order, *id, shape, 10, patient).await;
    }
    let got = w.all_pages(&a.hr, order, Some("needs_action")).await;
    let want: Vec<String> = ids
        .iter()
        .enumerate()
        .filter(|(i, _)| i % 2 == 0)
        .map(|(_, id)| id.to_string())
        .collect();
    assert_eq!(
        got.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>(),
        want
    );

    // Saringan tanpa hasil: daftar kosong, ringkasan tetap.
    let r = w.list(&a.hr, order, "?invitation_status=accepted").await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"].as_array().unwrap().len(), 0);
    assert_eq!(r.json()["data"]["has_more"], Value::Bool(false));
    assert_eq!(counts_of(&r)["needs_action"], 4);
    assert_eq!(counts_of(&r)["sent"], 3);
}

// trace: TD-2762 (NFR-PERF-01): ringkasan jumlah hanya di halaman pertama (tanpa cursor), dengan atau tanpa saringan;
// halaman lanjutan tanpa field `invitation_counts` (klien memakai jumlah halaman pertama), butirnya tetap lengkap.
#[tokio::test]
async fn counts_are_sent_only_on_the_first_page() {
    let w = world().await;
    let a = w.company().await;
    let (order, ids) = w.order(&a, "Halaman Jumlah", 5, &[]).await;
    let patient = w.patient().await;
    for id in &ids {
        w.invitation(&a, order, *id, Shape::Live("send_failed"), 10, patient)
            .await;
    }
    for filter in ["", "&invitation_status=needs_action"] {
        let first = w.list(&a.hr, order, &format!("?limit=2{filter}")).await;
        assert_eq!(first.status, 200, "{}", first.body);
        assert_eq!(counts_of(&first)["total"], 5, "{filter}");
        assert_eq!(counts_of(&first)["needs_action"], 5, "{filter}");
        let d = first.json()["data"].clone();
        assert_eq!(d["has_more"], Value::Bool(true), "{filter}");
        let cursor = d["next_cursor"].as_str().unwrap().to_string();
        let next = w
            .list(&a.hr, order, &format!("?limit=2{filter}&cursor={cursor}"))
            .await;
        assert_eq!(next.status, 200, "{}", next.body);
        assert!(
            next.json()["data"].get("invitation_counts").is_none(),
            "{filter}: {}",
            next.body
        );
        assert_eq!(
            next.json()["data"]["items"].as_array().unwrap().len(),
            2,
            "{filter}"
        );
    }
    // Semua halaman tetap memuat setiap peserta tepat sekali.
    assert_eq!(w.all_pages(&a.hr, order, None).await.len(), 5);
}

// trace: TD-1360 negatif (isolasi tenant ADR-028 butir 1, KU-03; realm lain ADR-011 butir 3; parameter tidak sah)
#[tokio::test]
async fn other_company_other_realm_and_bad_filter_are_rejected_without_leaks() {
    let w = world().await;
    let a = w.company().await;
    let (order, expected) = w.order_with_every_status(&a, "Rahasia Perusahaan A").await;
    let b = w.company().await;
    let (order_b, _) = w.order(&b, "Peserta B", 2, &[]).await;

    // HR B atas pesanan A: 404 3001 untuk setiap saringan, nilai tidak sah, dan parameter tak dikenal, tanpa jumlah atau
    // nama peserta A. Pesanan B sendiri dibaca normal (pembanding positif).
    let mut queries: Vec<String> = vec![String::new()];
    queries.extend(STATUSES.iter().map(|s| format!("?invitation_status={s}")));
    queries.push("?invitation_status=needs_action&limit=1".into());
    queries.push("?invitation_status=bukan_status".into());
    queries.push(format!("?corporate_client_id={}", a.client));
    for q in &queries {
        let r = w.list(&b.hr, order, q).await;
        assert_eq!(r.status, 404, "{q}: {}", r.body);
        assert_eq!(rc(&r), "3001", "{q}");
        assert_eq!(r.json()["data"], serde_json::json!({}), "{q}");
        assert!(!r.body.contains("Rahasia Perusahaan A"), "{q}");
        assert!(!r.body.contains("invitation_counts"), "{q}");
        for id in expected.keys() {
            assert!(!r.body.contains(id.as_str()), "{q}");
        }
    }
    let own = w.list(&b.hr, order_b, "?invitation_status=not_sent").await;
    assert_eq!(own.status, 200, "{}", own.body);
    assert_eq!(counts_of(&own)["total"], 2);
    assert_eq!(counts_of(&own)["not_sent"], 2);

    // Nilai saringan tidak sah pada pesanan sendiri: 422.
    for q in [
        "?invitation_status=bukan_status",
        "?invitation_status=",
        "?invitation_status=SENT",
    ] {
        let r = w.list(&a.hr, order, q).await;
        assert_eq!(r.status, 422, "{q}: {}", r.body);
        assert_eq!(rc(&r), "1001", "{q}");
    }

    // Token realm lain (pasien, admin) dan tanpa token: 401 tanpa data.
    let path = format!("/v1/corporate/orders/{order}/participants?invitation_status=needs_action");
    let pasien = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &a.hr)
    );
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, &a.hr)
    );
    // Token korporat dengan audience realm lain juga ditolak.
    let salah_aud = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, PASIEN_AUD, &a.hr)
    );
    for h in [pasien.as_str(), admin.as_str(), salah_aud.as_str()] {
        let r = w.get(&path, &[h]).await;
        assert_eq!(r.status, 401, "{}", r.body);
        assert_eq!(rc(&r), "2001");
        assert!(!r.body.contains("invitation_counts"));
    }
    let r = w.get(&path, &[]).await;
    assert_eq!(r.status, 401, "{}", r.body);
}
