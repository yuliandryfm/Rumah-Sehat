//! CR-057 Paket 1 (T1: rekening rekanan dan pajak, ADR-015, ADR-036; berkas ADR-018; enkripsi ADR-013): rekening
//! settlement DOKU klinik (US-1923, KEPUTUSAN-1641), penanda perjanjian korporat, dan pengaturan pajak berlaku-mulai
//! (US-1926 AC1) lewat router produksi terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime
//! `rs_api`) dan SeaweedFS efemeral (Docker). Tanpa variabel `RS_TEST_DB_*` atau Docker test GAGAL. Data sintetis;
//! nomor rekening, ID settlement, dan NPWP adalah angka dummy (bukan data sungguhan).
//!
//! Profil pajak Ruang Sehat dan perlakuan PPN biaya adalah deret bersama seluruh platform: test ini hanya menyisipkan
//! baris yang berlaku jauh di masa depan (acak per run), sehingga pengaturan yang berlaku sekarang bagi test lain tidak
//! berubah.
//!
//! Negatif yang dicakup: pemasuk = pemutus `3154` (juga bila punya dua sub-peran), rekening Menunggu kedua `3005`,
//! ID settlement milik rekening Aktif klinik lain `3158` (saat memasukkan dan saat menyetujui), memutuskan dua kali
//! `3005`, persetujuan tanpa centang DOKU / penolakan tanpa alasan / nama pemilik berbeda tanpa alasan `422`, tanpa
//! keyring `503` tanpa efek, sub-peran salah `403`, realm korporat `401`, NPWP wajib bila PKP dan 16 angka `422`,
//! tanggal berlaku lampau `422`; nomor rekening lengkap tidak pernah muncul di respons, kolom, maupun audit.
//! Biaya rekanan (US-810 AC1): hanya Keuangan, hanya klinik dan lab (`422` untuk outlet), nominal sesuai jenis.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod files;
mod identity_support;
mod valkey_support;

use audit_support::assert_events_complete;
use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use crypto::{Keyring, KeyringConfig, System};
use files::{SeaweedFs, png, random_hex};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

const LIST: &str = "/backoffice/v1/partner-finance";
const SLOTS: &str = "/backoffice/v1/settlement-account-document-upload-slots";
const TAX: &str = "/backoffice/v1/tax-settings";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| {
            panic!(
                "{var} tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`"
            )
        });
    PgPoolOptions::new()
        .max_connections(6)
        .connect(url.expose())
        .await
        .unwrap()
}

struct World {
    _sw: SeaweedFs,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world(with_keyring: bool) -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, Duration::from_secs(600))
        .await;
    sw.create_other_buckets(&storage).await;
    let files = Arc::new(storage);
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let mut state = AppState::new(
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
    if with_keyring {
        let keyring = Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::new(SystemClock) as Arc<dyn Clock>,
        )
        .unwrap();
        state = state.with_partner_settlement(Arc::new(keyring));
    }
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    World {
        _sw: sw,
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

/// Nomor rekening dummy acak 12 angka (diawali `000` supaya jelas bukan rekening sungguhan).
fn dummy_number() -> String {
    let mut b = [0u8; 9];
    crypto::fill_random(&mut b).unwrap();
    let tail: String = b.iter().map(|x| char::from(b'0' + x % 10)).collect();
    format!("000{tail}")
}

fn dummy_npwp() -> String {
    let mut b = [0u8; 13];
    crypto::fill_random(&mut b).unwrap();
    let tail: String = b.iter().map(|x| char::from(b'0' + x % 10)).collect();
    format!("000{tail}")
}

/// Waktu berlaku jauh di masa depan, acak per panggilan (deret bersama tidak bentrok antarjalan test).
fn far_future() -> String {
    let mut b = [0u8; 4];
    crypto::fill_random(&mut b).unwrap();
    let secs = i64::from(u32::from_le_bytes(b) % 300_000_000);
    let t = time::macros::datetime!(2090-01-01 00:00 UTC) + time::Duration::seconds(secs);
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

impl World {
    fn bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, sub)
        )
    }

    async fn post(&self, sub: &str, path: &str, body: &Value) -> Resp {
        common::request_json(self.addr, "POST", path, &[&self.bearer(sub)], body).await
    }

    async fn get(&self, sub: &str, path: &str) -> Resp {
        common::request(self.addr, "GET", path, &[&self.bearer(sub)]).await
    }

    /// Admin Ruang Sehat aktif dengan sub-peran `roles`; mengembalikan (ID akun, subjek token).
    async fn admin(&self, roles: &[&str]) -> (Uuid, String) {
        let id = new_id();
        let sub = format!("uji-rek-{}", id.simple());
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
                "INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3)",
                new_id(),
                id,
                *r,
            )
            .execute(&self.app)
            .await
            .unwrap();
        }
        (id, sub)
    }

    /// Klinik Aktif sintetis; mengembalikan (ID, nama badan).
    async fn clinic(&self) -> (Uuid, String) {
        let id = new_id();
        let legal = format!("PT Klinik Rekening {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji Rekening No. 1', 'DKI Jakarta', 'Jakarta Selatan', \
                     'Asia/Jakarta', 'own_system', 'active', 'active', now())",
            id,
            legal,
        )
        .execute(&self.app)
        .await
        .unwrap();
        (id, legal)
    }

    /// Rekanan Aktif sintetis berjenis `kind` (US-810: biaya rekanan hanya klinik dan lab); mengembalikan ID.
    async fn partner_of(&self, kind: &str) -> Uuid {
        let id = new_id();
        let legal = format!("PT Rekanan Biaya {}", random_hex(4).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, $3, 'Jl. Uji Biaya No. 1', 'DKI Jakarta', 'Jakarta Selatan', \
                     'Asia/Jakarta', 'own_system', 'active', 'active', now())",
            id,
            legal,
            kind,
        )
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn fee_rule_count(&self, partner: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.partner_fee_rule WHERE partner_id = $1"#,
            partner
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Dokumen kepemilikan rekening diunggah lewat slot; mengembalikan ID slot.
    async fn document(&self, finance: &str) -> String {
        let bytes = png(16, 16);
        let r = self
            .post(
                finance,
                SLOTS,
                &json!({"content_type": "image/png", "size_bytes": bytes.len()}),
            )
            .await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
        let instruction = UploadInstruction::Post {
            url: d["url"].as_str().unwrap().to_string(),
            fields: d["fields"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| {
                    (
                        f["name"].as_str().unwrap().to_string(),
                        f["value"].as_str().unwrap().to_string(),
                    )
                })
                .collect(),
        };
        let provider = files::upload(&instruction, &bytes);
        assert!((200..300).contains(&provider), "unggah {provider}");
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn enter(
        &self,
        finance: &str,
        partner: Uuid,
        holder: &str,
        number: &str,
        settlement_id: &str,
    ) -> Resp {
        let slot = self.document(finance).await;
        self.post(
            finance,
            &format!("/backoffice/v1/partners/{partner}/settlement-accounts"),
            &json!({
                "bank_name": "Bank Contoh Uji",
                "account_holder_name": holder,
                "account_number": number,
                "settlement_id": settlement_id,
                "upload_slot_id": slot,
            }),
        )
        .await
    }

    async fn decide(&self, verifier: &str, account: Uuid, body: &Value) -> Resp {
        self.post(
            verifier,
            &format!("/backoffice/v1/settlement-accounts/{account}/decision"),
            body,
        )
        .await
    }

    async fn status(&self, account: Uuid) -> String {
        sqlx::query_scalar!(
            "SELECT approval_status FROM app.partner_bank_account WHERE id = $1",
            account
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn account_count(&self, partner: Uuid) -> i64 {
        sqlx::query_scalar!(
            r#"SELECT count(*) AS "n!" FROM app.partner_bank_account WHERE partner_id = $1"#,
            partner
        )
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Event audit outbox untuk objek `id` (urut waktu).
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

fn approve() -> Value {
    json!({"decision": "approve", "gateway_verified_checked": true})
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap().to_string())
        .collect()
}

fn sid() -> String {
    format!("SETTLE-UJI-{}", random_hex(6).to_uppercase())
}

// trace: US-1923 AC1, AC2, AC4, AC5; KEPUTUSAN-1641; DD A5.4/A5.5
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_enters_and_another_verifier_approves_with_supersede_and_audit() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (partner, legal) = w.clinic().await;

    // Rekening pertama atas nama badan: disetujui tanpa alasan.
    let number_a = dummy_number();
    let r = w.enter(&finance, partner, &legal, &number_a, &sid()).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "pending_approval");
    let a = uuid(&r.json()["data"]["settlement_account_id"]);
    assert!(!r.body.contains(&number_a));
    // Kolom terenkripsi tidak memuat nomor lengkap; hanya 4 digit terakhir yang terbuka.
    let row = sqlx::query!(
        "SELECT account_number_enc, account_number_last4 FROM app.partner_bank_account WHERE id = $1",
        a
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(row.account_number_last4, number_a[number_a.len() - 4..]);
    assert!(
        !row.account_number_enc
            .windows(number_a.len())
            .any(|x| x == number_a.as_bytes())
    );

    let r = w.decide(&verifier, a, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "active");

    // Rekening pengganti atas nama lain: alasan wajib, lalu menggantikan rekening Aktif.
    let number_b = dummy_number();
    let r = w
        .enter(
            &finance,
            partner,
            "Yayasan Sehat Sintetis",
            &number_b,
            &sid(),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let b = uuid(&r.json()["data"]["settlement_account_id"]);
    let r = w.decide(&verifier, b, &approve()).await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert!(r.body.contains("holder_mismatch_reason"));
    assert_eq!(w.status(b).await, "pending_approval");
    let r = w
        .decide(
            &verifier,
            b,
            &json!({"decision": "approve", "gateway_verified_checked": true,
                    "holder_mismatch_reason": "Rekening yayasan pengelola klinik"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.status(a).await, "superseded");
    assert_eq!(w.status(b).await, "active");

    // Halaman keuangan: dua rekening, hanya 4 digit terakhir; Verifikator juga dapat membaca dan membuka dokumen.
    let r = w
        .get(
            &verifier,
            &format!("/backoffice/v1/partners/{partner}/finance"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&number_a) && !r.body.contains(&number_b));
    let accounts = r.json()["data"]["settlement_accounts"].clone();
    assert_eq!(accounts.as_array().unwrap().len(), 2);
    assert_eq!(accounts[0]["status"], "active");
    assert_eq!(
        accounts[0]["holder_mismatch_reason"],
        "Rekening yayasan pengelola klinik"
    );
    assert_eq!(accounts[1]["status"], "superseded");
    assert_eq!(
        r.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
            .map(|(_, v)| v.as_str()),
        Some("no-store")
    );
    let r = w.get(&finance, LIST).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let mine = r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["partner_id"] == partner.to_string())
        .cloned()
        .unwrap();
    assert_eq!(mine["active_account_last4"], number_b[number_b.len() - 4..]);
    assert_eq!(mine["has_pending_account"], false);
    let r = w
        .post(
            &verifier,
            &format!("/backoffice/v1/settlement-accounts/{b}/document-download-url"),
            &json!({}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["mime_type"], "image/png");

    // Audit E-10: dimasukkan, disetujui, digantikan; nomor hanya 4 digit terakhir.
    let ea = w.events_of(a).await;
    let eb = w.events_of(b).await;
    assert_eq!(
        actions(&ea),
        [
            "partner_bank_account_entered",
            "partner_bank_account_approved",
            "partner_bank_account_superseded"
        ]
    );
    assert_eq!(
        actions(&eb),
        [
            "partner_bank_account_entered",
            "partner_bank_account_approved"
        ]
    );
    assert_events_complete(&ea, &["e_10"]);
    assert_events_complete(&eb, &["e_10"]);
    for e in ea.iter().chain(&eb) {
        let s = e.to_string();
        assert!(!s.contains(&number_a) && !s.contains(&number_b), "{s}");
        assert!(!s.contains("Yayasan Sehat Sintetis"), "{s}");
        assert_eq!(e["tenant_id"], partner.to_string());
    }
    assert_eq!(
        ea[0]["after_values"]["account_number"],
        json!({"last4": &number_a[number_a.len() - 4..]})
    );
    common::assert_sukses("GET", "/backoffice/v1/partner-finance");
    common::assert_sukses("GET", "/backoffice/v1/partners/{partner_id}/finance");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/settlement-account-document-upload-slots",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partners/{partner_id}/settlement-accounts",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/settlement-accounts/{settlement_account_id}/decision",
    );
    common::assert_sukses(
        "POST",
        "/backoffice/v1/settlement-accounts/{settlement_account_id}/document-download-url",
    );
}

// trace: US-1923 AC3 (empat mata), satu rekening Menunggu, satu Aktif per klinik, DD A5.4 ID settlement unik (3158)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn four_eyes_single_pending_and_unique_settlement_id_are_enforced() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (_, both) = w.admin(&["finance", "verifier"]).await;
    let (p1, legal1) = w.clinic().await;
    let (p2, legal2) = w.clinic().await;
    let (p3, legal3) = w.clinic().await;

    // Pemasuk yang juga Verifikator tidak dapat memutuskan rekening yang ia masukkan.
    let r = w.enter(&both, p1, &legal1, &dummy_number(), &sid()).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let own = uuid(&r.json()["data"]["settlement_account_id"]);
    let r = w
        .get(&both, &format!("/backoffice/v1/partners/{p1}/finance"))
        .await;
    assert_eq!(
        r.json()["data"]["settlement_accounts"][0]["entered_by_me"],
        true
    );
    let r = w
        .get(&verifier, &format!("/backoffice/v1/partners/{p1}/finance"))
        .await;
    assert_eq!(
        r.json()["data"]["settlement_accounts"][0]["entered_by_me"],
        false
    );
    let r = w.decide(&both, own, &approve()).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3154"), "{}", r.body);
    assert_eq!(w.status(own).await, "pending_approval");
    assert_eq!(
        actions(&w.events_of(own).await),
        ["partner_bank_account_entered"]
    );

    // Rekening Menunggu kedua untuk klinik yang sama ditolak tanpa efek (berkas tidak tercatat).
    let r = w
        .enter(&finance, p1, &legal1, &dummy_number(), &sid())
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.account_count(p1).await, 1);

    // Validasi keputusan.
    let r = w
        .decide(&verifier, own, &json!({"decision": "approve"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .decide(&verifier, own, &json!({"decision": "reject"}))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    // Penolakan oleh Verifikator lain, lalu memutuskan lagi 3005.
    let r = w
        .decide(
            &verifier,
            own,
            &json!({"decision": "reject", "reason_code": "document_invalid"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "rejected");
    let r = w.decide(&verifier, own, &approve()).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // ID settlement yang sama untuk dua klinik: keduanya boleh Menunggu, tetapi hanya satu dapat Aktif.
    let shared = sid();
    let r = w
        .enter(&finance, p2, &legal2, &dummy_number(), &shared)
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let x = uuid(&r.json()["data"]["settlement_account_id"]);
    let r = w
        .enter(&finance, p3, &legal3, &dummy_number(), &shared)
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let y = uuid(&r.json()["data"]["settlement_account_id"]);
    let r = w.decide(&verifier, x, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.decide(&verifier, y, &approve()).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3158"), "{}", r.body);
    assert_eq!(w.status(y).await, "pending_approval");
    // Memasukkan ID yang sudah Aktif di klinik lain ditolak sejak awal.
    let r = w
        .decide(
            &verifier,
            y,
            &json!({"decision": "reject", "reason_code": "data_mismatch"}),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let before = w.account_count(p3).await;
    let r = w
        .enter(&finance, p3, &legal3, &dummy_number(), &shared)
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3158"), "{}", r.body);
    assert_eq!(w.account_count(p3).await, before);
    // Klinik yang sama boleh memakai ulang ID settlement-nya sendiri untuk rekening pengganti.
    let r = w
        .enter(&finance, p2, &legal2, &dummy_number(), &shared)
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

// trace: US-1923 AC1-AC3 (peran), ADR-013 (tanpa keyring tidak menyimpan)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn roles_realms_and_missing_keyring_are_refused_without_effect() {
    let w = world(false).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (_, cs) = w.admin(&["customer_service"]).await;
    let (_, sa) = w.admin(&["super_admin"]).await;
    let (partner, legal) = w.clinic().await;

    // Tanpa keyring: 503, tanpa rekening.
    let r = w
        .enter(&finance, partner, &legal, &dummy_number(), &sid())
        .await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert_eq!(w.account_count(partner).await, 0);

    let finance_path = format!("/backoffice/v1/partners/{partner}/finance");
    for sub in [&cs, &sa] {
        assert_eq!(w.get(sub, LIST).await.status, 403);
        assert_eq!(w.get(sub, &finance_path).await.status, 403);
        assert_eq!(w.get(sub, TAX).await.status, 403);
    }
    // Verifikator hanya membaca dan memutuskan; Keuangan tidak memutuskan.
    let r = w
        .post(
            &verifier,
            SLOTS,
            &json!({"content_type": "image/png", "size_bytes": 100}),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    let r = w
        .post(
            &verifier,
            &format!("/backoffice/v1/partners/{partner}/tax-profiles"),
            &json!({"is_pkp": false}),
        )
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(w.get(&verifier, TAX).await.status, 403);
    let r = w.decide(&finance, new_id(), &approve()).await;
    assert_eq!(r.status, 403, "{}", r.body);
    // Rekening tidak dikenal 404.
    let r = w.decide(&verifier, new_id(), &approve()).await;
    assert_eq!(r.status, 404, "{}", r.body);

    // Realm korporat (HR) tidak mencapai data rekening maupun pajak.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    for path in [LIST, finance_path.as_str(), TAX] {
        let r = common::request(w.addr, "GET", path, &[&hr]).await;
        assert_eq!(r.status, 401, "{path}");
    }
}

// trace: US-1926 AC1 (berlaku-mulai, tanpa lampau, NPWP wajib bila PKP, audit nilai lama/baru), KEPUTUSAN-1641
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tax_settings_are_effective_dated_and_audited_with_npwp_last4() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (partner, _) = w.clinic().await;
    let tax_path = format!("/backoffice/v1/partners/{partner}/tax-profiles");

    // Validasi: PKP tanpa NPWP, NPWP bukan 16 angka, tanggal lampau.
    for body in [
        json!({"is_pkp": true}),
        json!({"is_pkp": true, "npwp": "12345"}),
        json!({"is_pkp": false, "effective_from": "2020-01-01T00:00:00+07:00"}),
    ] {
        let r = w.post(&finance, &tax_path, &body).await;
        assert_eq!(r.status, 422, "{body}: {}", r.body);
    }

    // Bukan PKP lalu PKP: E-14 dengan nilai lama dan baru, NPWP hanya 4 digit terakhir.
    let r = w.post(&finance, &tax_path, &json!({"is_pkp": false})).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let first = uuid(&r.json()["data"]["id"]);
    let npwp = dummy_npwp();
    let r = w
        .post(
            &finance,
            &tax_path,
            &json!({"is_pkp": true, "npwp": npwp, "effective_from": far_future()}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["id"]);
    let e1 = w.events_of(first).await;
    let e2 = w.events_of(second).await;
    assert_events_complete(&e1, &["e_14"]);
    assert_events_complete(&e2, &["e_14"]);
    assert_eq!(e2[0]["before_values"]["is_pkp"], false);
    assert_eq!(e2[0]["after_values"]["is_pkp"], true);
    assert_eq!(
        e2[0]["after_values"]["npwp"],
        json!({"last4": &npwp[npwp.len() - 4..]})
    );
    assert!(!e2[0].to_string().contains(&npwp));
    assert_eq!(e2[0]["tenant_id"], partner.to_string());

    // Halaman keuangan memuat profil berlaku dan mendatang; NPWP hanya 4 digit terakhir.
    let r = w
        .get(
            &verifier,
            &format!("/backoffice/v1/partners/{partner}/finance"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&npwp));
    let profiles = r.json()["data"]["tax_profiles"].clone();
    assert_eq!(profiles.as_array().unwrap().len(), 2);
    assert_eq!(profiles[0]["npwp_last4"], npwp[npwp.len() - 4..]);

    // Perjanjian korporat (E-14).
    let r = w
        .post(
            &finance,
            &format!("/backoffice/v1/partners/{partner}/corporate-agreements"),
            &json!({"in_effect": true}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let ag = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(ag).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["after_values"]["in_effect"], true);

    // Pengaturan Ruang Sehat (deret bersama): hanya baris mendatang.
    let pnpwp = dummy_npwp();
    let r = w
        .post(
            &finance,
            "/backoffice/v1/platform-tax-profiles",
            &json!({"is_pkp": true, "npwp": pnpwp, "effective_from": far_future()}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let pp = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(pp).await;
    assert_events_complete(&ev, &["e_14"]);
    assert!(!ev[0].to_string().contains(&pnpwp));
    let r = w
        .post(
            &finance,
            "/backoffice/v1/corporate-fee-tax-treatments",
            &json!({"fee_kind": "platform_fee", "tax_treatment": "taxable", "effective_from": far_future()}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let ft = uuid(&r.json()["data"]["id"]);
    assert_events_complete(&w.events_of(ft).await, &["e_14"]);
    let r = w
        .post(
            &finance,
            "/backoffice/v1/corporate-fee-tax-treatments",
            &json!({"fee_kind": "admin_fee", "tax_treatment": "taxable"}),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);

    let r = w.get(&finance, TAX).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert!(!r.body.contains(&pnpwp));
    let d = r.json()["data"].clone();
    assert!(
        d["platform_tax_profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["tax_profile_id"] == pp.to_string())
    );
    assert!(
        d["fee_treatments"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["fee_treatment_id"] == ft.to_string())
    );
    common::assert_sukses("GET", "/backoffice/v1/tax-settings");
    common::assert_sukses("POST", "/backoffice/v1/platform-tax-profiles");
    common::assert_sukses("POST", "/backoffice/v1/corporate-fee-tax-treatments");
    common::assert_sukses("POST", "/backoffice/v1/partners/{partner_id}/tax-profiles");
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partners/{partner_id}/corporate-agreements",
    );
}

// trace: US-1923 DD A5.4 (3158 saat memasukkan), urutan sama dengan E2E KR-2..KR-4: klinik lain tanpa riwayat rekening
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settlement_id_active_at_another_clinic_is_refused_on_entry() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let (_, both) = w.admin(&["finance", "verifier"]).await;
    let (p1, legal1) = w.clinic().await;
    let (p2, legal2) = w.clinic().await;
    let shared = sid();
    let r = w.enter(&both, p1, &legal1, &dummy_number(), &shared).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let a = uuid(&r.json()["data"]["settlement_account_id"]);
    let r = w.decide(&verifier, a, &approve()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w
        .enter(&finance, p2, &legal2, &dummy_number(), &shared)
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3158"), "{}", r.body);
    assert_eq!(w.account_count(p2).await, 0);
}

// ------------------------------------------------------------------------------- US-809 margin per rekanan (T1)

// trace: US-809 AC1 (persen atau nominal, segera atau mendatang, riwayat tetap), AC4 (hanya Keuangan), E-14
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sets_effective_dated_margin_with_history_and_audit() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (partner, _) = w.clinic().await;
    let path = format!("/backoffice/v1/partners/{partner}/margin-rules");
    let detail = format!("/backoffice/v1/partners/{partner}/finance");

    // Belum diatur: riwayat kosong, margin default ditampilkan sebagai acuan (KEPUTUSAN-1310/1311).
    let r = w.get(&finance, &detail).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["margin_rules"], json!([]));
    assert!(r.json()["data"]["default_margin_percent_bp"].is_i64());

    // Segera: persen 15%.
    let r = w
        .post(
            &finance,
            &path,
            &json!({"margin_type": "percent", "percent_bp": 1500}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses("POST", "/backoffice/v1/partners/{partner_id}/margin-rules");
    let first = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(first).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "margin_rule_set");
    assert_eq!(ev[0]["after_values"]["margin_type"], "percent");
    assert_eq!(ev[0]["after_values"]["percent_bp"], 1500);
    assert!(ev[0]["before_values"]["margin_type"].is_null());

    // Segera lagi: nominal Rp25.000 (yang lama menjadi riwayat; E-14 mencatat nilai lama).
    let r = w
        .post(
            &finance,
            &path,
            &json!({"margin_type": "fixed", "fixed_idr": 25_000}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(second).await;
    assert_eq!(ev[0]["before_values"]["margin_type"], "percent");
    assert_eq!(ev[0]["before_values"]["percent_bp"], 1500);
    assert_eq!(ev[0]["after_values"]["fixed_idr"], 25_000);

    // Mendatang: 0% diperbolehkan (US-205 AC2).
    let future = far_future();
    let r = w
        .post(
            &finance,
            &path,
            &json!({"margin_type": "percent", "percent_bp": 0, "effective_from": future}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    // Waktu berlaku yang sama untuk rekanan yang sama: 409 3005, tanpa baris baru.
    let r = w
        .post(
            &finance,
            &path,
            &json!({"margin_type": "percent", "percent_bp": 100, "effective_from": future}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    let r = w.get(&finance, &detail).await;
    let rules = r.json()["data"]["margin_rules"].as_array().unwrap().clone();
    let states: Vec<(String, String)> = rules
        .iter()
        .map(|m| {
            (
                m["margin_type"].as_str().unwrap().to_string(),
                m["state"].as_str().unwrap().to_string(),
            )
        })
        .collect();
    let expected = [
        ("percent", "scheduled"),
        ("fixed", "in_effect"),
        ("percent", "superseded"),
    ]
    .map(|(a, b)| (a.to_string(), b.to_string()));
    assert_eq!(states, expected);
    assert_eq!(rules[1]["fixed_idr"], 25_000);
    assert!(rules[1]["percent_bp"].is_null());
    assert_eq!(rules[2]["percent_bp"], 1500);
}

// trace: US-809 AC1 batas nilai, AC4 (KU-03 bukan Keuangan ditolak), negatif tanpa efek
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn margin_rejects_non_finance_and_invalid_values_without_effect() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (partner, _) = w.clinic().await;
    let path = format!("/backoffice/v1/partners/{partner}/margin-rules");
    let ok = json!({"margin_type": "percent", "percent_bp": 1000});
    for role in [
        "verifier",
        "super_admin",
        "content",
        "customer_service",
        "auditor",
        "privacy_officer",
    ] {
        let (_, sub) = w.admin(&[role]).await;
        let r = w.post(&sub, &path, &ok).await;
        assert_eq!(r.status, 403, "{role} {}", r.body);
    }
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    let r = common::request_json(w.addr, "POST", &path, &[&hr], &ok).await;
    assert_eq!(r.status, 401);
    let cases = [
        (
            json!({"margin_type": "percent", "percent_bp": 10_001}),
            "percent_bp",
        ),
        (
            json!({"margin_type": "percent", "percent_bp": -1}),
            "percent_bp",
        ),
        (json!({"margin_type": "percent"}), "percent_bp"),
        (
            json!({"margin_type": "percent", "percent_bp": 10, "fixed_idr": 10}),
            "fixed_idr",
        ),
        (
            json!({"margin_type": "fixed", "fixed_idr": -5}),
            "fixed_idr",
        ),
        (
            json!({"margin_type": "fixed", "fixed_idr": 1_000_000_000_000_i64}),
            "fixed_idr",
        ),
        (json!({"margin_type": "fixed"}), "fixed_idr"),
        (
            json!({"margin_type": "percent", "percent_bp": 10, "effective_from": "2020-01-01T00:00:00Z"}),
            "effective_from",
        ),
        (
            json!({"margin_type": "percent", "percent_bp": 10, "effective_from": "besok"}),
            "effective_from",
        ),
    ];
    for (body, field) in cases {
        let r = w.post(&finance, &path, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], field, "{body}");
    }
    for body in [
        json!({"margin_type": "markup", "percent_bp": 10}),
        json!({"margin_type": "percent", "percent_bp": 10, "partner_id": "x"}),
    ] {
        let r = w.post(&finance, &path, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
    }
    let r = w
        .post(
            &finance,
            &format!("/backoffice/v1/partners/{}/margin-rules", new_id()),
            &ok,
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    let n: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.margin_rule WHERE partner_id = $1"#,
        partner
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(n, 0, "penolakan tanpa baris margin");
}

// ------------------------------------------------------------------------------- US-810 biaya rekanan (T1)

// trace: US-810 AC1 (jenis tidak ada/langganan/per pendaftaran, nilai, waktu berlaku, riwayat), E-14, baca Verifikator
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finance_sets_effective_dated_partner_fee_with_history_and_audit() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let (_, verifier) = w.admin(&["verifier"]).await;
    let lab = w.partner_of("lab").await;
    let path = format!("/backoffice/v1/partners/{lab}/partner-fee-rules");
    let detail = format!("/backoffice/v1/partners/{lab}/finance");

    // Belum diatur: riwayat kosong (bukan "tidak ada biaya").
    let r = w.get(&finance, &detail).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["partner_fee_rules"], json!([]));

    // Segera: langganan Rp500.000 per bulan.
    let r = w
        .post(
            &finance,
            &path,
            &json!({"fee_type": "monthly_subscription", "amount_idr": 500_000}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    common::assert_sukses(
        "POST",
        "/backoffice/v1/partners/{partner_id}/partner-fee-rules",
    );
    let first = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(first).await;
    assert_events_complete(&ev, &["e_14"]);
    assert_eq!(ev[0]["action_name"], "partner_fee_rule_set");
    assert_eq!(ev[0]["after_values"]["fee_type"], "monthly_subscription");
    assert_eq!(ev[0]["after_values"]["amount_idr"], 500_000);
    assert!(ev[0]["before_values"]["fee_type"].is_null());
    assert!(ev[0]["before_values"]["amount_idr"].is_null());

    // Segera lagi: per pendaftaran Rp0 (boleh nol); E-14 mencatat nilai lama.
    let r = w
        .post(
            &finance,
            &path,
            &json!({"fee_type": "per_registration", "amount_idr": 0}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let second = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(second).await;
    assert_eq!(ev[0]["before_values"]["fee_type"], "monthly_subscription");
    assert_eq!(ev[0]["before_values"]["amount_idr"], 500_000);
    assert_eq!(ev[0]["after_values"]["fee_type"], "per_registration");
    assert_eq!(ev[0]["after_values"]["amount_idr"], 0);

    // Mendatang: tidak ada biaya rekanan (tanpa nominal).
    let future = far_future();
    let r = w
        .post(
            &finance,
            &path,
            &json!({"fee_type": "none", "effective_from": future}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
    let third = uuid(&r.json()["data"]["id"]);
    let ev = w.events_of(third).await;
    assert_eq!(ev[0]["after_values"]["fee_type"], "none");
    assert!(ev[0]["after_values"]["amount_idr"].is_null());
    // Waktu berlaku yang sama untuk rekanan yang sama: 409 3005, tanpa baris baru.
    let r = w
        .post(
            &finance,
            &path,
            &json!({"fee_type": "monthly_subscription", "amount_idr": 1, "effective_from": future}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.fee_rule_count(lab).await, 3);

    // Riwayat terbaca Keuangan dan Verifikator (hak baca halaman keuangan rekanan).
    for sub in [&finance, &verifier] {
        let r = w.get(sub, &detail).await;
        assert_eq!(r.status, 200, "{}", r.body);
        let rules = r.json()["data"]["partner_fee_rules"]
            .as_array()
            .unwrap()
            .clone();
        let states: Vec<(String, String, Value)> = rules
            .iter()
            .map(|m| {
                (
                    m["fee_type"].as_str().unwrap().to_string(),
                    m["state"].as_str().unwrap().to_string(),
                    m["amount_idr"].clone(),
                )
            })
            .collect();
        assert_eq!(
            states,
            vec![
                ("none".to_string(), "scheduled".to_string(), Value::Null),
                (
                    "per_registration".to_string(),
                    "in_effect".to_string(),
                    json!(0)
                ),
                (
                    "monthly_subscription".to_string(),
                    "superseded".to_string(),
                    json!(500_000)
                ),
            ]
        );
    }

    // Klinik juga boleh.
    let clinic = w.partner_of("clinic").await;
    let r = w
        .post(
            &finance,
            &format!("/backoffice/v1/partners/{clinic}/partner-fee-rules"),
            &json!({"fee_type": "none"}),
        )
        .await;
    assert_eq!(r.status, 201, "{}", r.body);
}

// trace: US-810 AC1 (hanya klinik dan lab, batas nilai, nilai sesuai jenis), KU-03 (hanya Keuangan); negatif tanpa efek
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn partner_fee_rejects_non_finance_other_partner_types_and_invalid_values_without_effect() {
    let w = world(true).await;
    let (_, finance) = w.admin(&["finance"]).await;
    let clinic = w.partner_of("clinic").await;
    let path = format!("/backoffice/v1/partners/{clinic}/partner-fee-rules");
    let ok = json!({"fee_type": "monthly_subscription", "amount_idr": 100_000});
    for role in [
        "verifier",
        "super_admin",
        "content",
        "customer_service",
        "auditor",
        "privacy_officer",
    ] {
        let (_, sub) = w.admin(&[role]).await;
        let r = w.post(&sub, &path, &ok).await;
        assert_eq!(r.status, 403, "{role} {}", r.body);
    }
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, "hr-uji")
    );
    let r = common::request_json(w.addr, "POST", &path, &[&hr], &ok).await;
    assert_eq!(r.status, 401);

    // Rekanan selain klinik dan lab: 422 pada partner_id, tanpa baris.
    for kind in ["pharmacy", "beauty_store", "medical_device_store"] {
        let other = w.partner_of(kind).await;
        let r = w
            .post(
                &finance,
                &format!("/backoffice/v1/partners/{other}/partner-fee-rules"),
                &ok,
            )
            .await;
        assert_eq!(r.status, 422, "{kind} {}", r.body);
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], "partner_id");
        assert_eq!(
            r.json()["metadata"]["errors"][0]["code"],
            "partner_type_not_eligible"
        );
        assert_eq!(w.fee_rule_count(other).await, 0, "{kind}");
    }

    let cases = [
        (json!({"fee_type": "none", "amount_idr": 0}), "amount_idr"),
        (json!({"fee_type": "monthly_subscription"}), "amount_idr"),
        (
            json!({"fee_type": "per_registration", "amount_idr": -1}),
            "amount_idr",
        ),
        (
            json!({"fee_type": "per_registration", "amount_idr": 1_000_000_000_000_i64}),
            "amount_idr",
        ),
        (
            json!({"fee_type": "monthly_subscription", "amount_idr": 1, "effective_from": "2020-01-01T00:00:00Z"}),
            "effective_from",
        ),
        (
            json!({"fee_type": "monthly_subscription", "amount_idr": 1, "effective_from": "besok"}),
            "effective_from",
        ),
    ];
    for (body, field) in cases {
        let r = w.post(&finance, &path, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], field, "{body}");
    }
    for body in [
        json!({"fee_type": "percent", "amount_idr": 10}),
        json!({"fee_type": "none", "partner_id": "x"}),
        json!({"amount_idr": 10}),
    ] {
        let r = w.post(&finance, &path, &body).await;
        assert_eq!(r.status, 422, "{body} {}", r.body);
    }
    let r = w
        .post(
            &finance,
            &format!("/backoffice/v1/partners/{}/partner-fee-rules", new_id()),
            &ok,
        )
        .await;
    assert_eq!(r.status, 404, "{}", r.body);
    assert_eq!(
        w.fee_rule_count(clinic).await,
        0,
        "penolakan tanpa baris biaya rekanan"
    );
}
