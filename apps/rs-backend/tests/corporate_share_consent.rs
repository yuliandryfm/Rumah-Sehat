//! US-1913 "Persetujuan berbagi ringkasan oleh peserta" (T1 persetujuan EP-16, AB-87; ADR-028 butir 3; audit ADR-009)
//! lewat proses `api` lengkap (router produksi, resolver akun sungguhan) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Penautan peserta (US-1908) dibuat langsung lewat SQL. Tanpa
//! variabel `RS_TEST_DB_*` test GAGAL. Data sintetis; setiap test membuat perusahaan, pesanan, dan akunnya sendiri.
//!
//! Positif: bawaan tidak berbagi; beri lalu tarik tercatat per versi teks, berlaku ke depan (baris lama tetap); E-13
//! bertenant perusahaan dan bersubjek peserta + penerima layanan tanpa nilai mentah; keputusan sama tidak dicatat ulang.
//!
//! Negatif: akun tertaut yang identitasnya belum "Disetujui" (belum diunggah, menunggu, ditolak) atau "Disetujui" atas
//! nama/tanggal lahir lain dari snapshot peserta tidak dapat MEMBERI persetujuan (`404 3001` seragam, tanpa bukti, E-13
//! hasil gagal tanpa nama), tetapi tetap dapat menarik (gerbang AB-87, temuan keamanan B-1);
//! versi teks bukan versi berlaku `409 3106` tanpa efek; isian rusak `422`/`404`; akun pasien lain, akun yang
//! menolak undangan, pesanan tidak ada, ID rusak `404 3001` yang sama tanpa efek (AC3); HR, admin, tanpa token, token
//! realm lain `401`; akun nonaktif dan sesi dicabut ditolak; teks draf di production `503`.
//! Status baca (TD-2872): belum terverifikasi dan tidak cocok sama-sama `identity_verification_required` dengan jawaban
//! identik (tanpa oracle); persetujuan tersimpan yang tidak dihormati HR (identitas tidak cocok/menunggu, penautan
//! ganda) tampil `decision: granted` dengan `sharing: false`; nama dan tanggal lahir tidak pernah ke log.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{
    ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, NAKES_AUD, NAKES_ISS, PASIEN_AUD, PASIEN_ISS,
    Resp, TestKeys, token,
};
use foundation::{Clock, SystemClock, Uuid, new_id};
use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
use observability::{EnvSource, LogLevel};
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;

/// Versi teks seed migrasi 20261217600000 (DRAF).
const TEXT_VERSION: &str = "01a2008d-7400-7000-8000-000000000d01";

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

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

struct Patient {
    sub: String,
    account: Uuid,
    care_recipient: Uuid,
}

/// Satu pesanan korporat dengan peserta tertaut ke `linked`, peserta yang menolak undangan, dan peserta belum dijawab.
struct Fixture {
    client: Uuid,
    legal_name: String,
    hr: String,
    order: Uuid,
    participant: Uuid,
    linked: Patient,
    declined: Patient,
}

async fn world(reject_drafts: bool) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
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
    if reject_drafts {
        state = state.reject_consent_drafts();
    }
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

fn path_of(order: impl std::fmt::Display) -> String {
    format!("/patient/v1/corporate-services/{order}/result-sharing-consent")
}

impl World {
    fn patient_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, sub)
        )
    }

    async fn get(&self, sub: &str, order: impl std::fmt::Display) -> Resp {
        common::request(
            self.addr,
            "GET",
            &path_of(order),
            &[&self.patient_bearer(sub)],
        )
        .await
    }

    async fn put(&self, sub: &str, order: impl std::fmt::Display, body: &Value) -> Resp {
        common::request_json(
            self.addr,
            "PUT",
            &path_of(order),
            &[&self.patient_bearer(sub)],
            body,
        )
        .await
    }

    async fn exec(&self, sql: &'static str, binds: &[Uuid]) {
        let mut q = sqlx::query(sql);
        for b in binds {
            q = q.bind(*b);
        }
        q.execute(&self.app).await.unwrap();
    }

    async fn account(&self, kind: &str, realm: &str, sub: &str) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, $2, $3, $4, $5, 'active', now())",
        )
        .bind(id)
        .bind(kind)
        .bind(realm)
        .bind(sub)
        .bind(format!("{sub}@contoh.invalid"))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn patient(&self) -> Patient {
        self.patient_as("Pasien Berbagi", "1990-01-01").await
    }

    /// Akun pasien dengan penerima layanan pemilik akun bernama `name` dan lahir `birth` (YYYY-MM-DD).
    async fn patient_as(&self, name: &str, birth: &str) -> Patient {
        let sub = format!("pasien-berbagi-{}", random_hex(8));
        let account = self.account("patient", "pasien", &sub).await;
        let patient = new_id();
        self.exec(
            "INSERT INTO app.patient (id, account_id, processing_status) VALUES ($1, $2, 'normal')",
            &[patient, account],
        )
        .await;
        let care_recipient = new_id();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, true, NULL, $3, $4::date, 'female')",
        )
        .bind(care_recipient)
        .bind(patient)
        .bind(name)
        .bind(birth)
        .execute(&self.app)
        .await
        .unwrap();
        Patient {
            sub,
            account,
            care_recipient,
        }
    }

    /// Undangan untuk peserta beku `participant` dengan jawaban `decision` oleh `p` (riwayat queued → jawaban).
    async fn answered(
        &self,
        client: Uuid,
        order: Uuid,
        participant: Uuid,
        p: &Patient,
        decision: &str,
    ) -> Uuid {
        let inv = new_id();
        self.exec(
            "INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '3 days')",
            &[inv, client, order, participant],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 1, 'queued', 'system', $3)",
            &[new_id(), inv, new_id()],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_invitation_state (corporate_invitation_id, status, version, corporate_client_id, corporate_order_id, corporate_participant_id) \
             VALUES ($1, 'queued', 1, $2, $3, $4)",
            &[inv, client, order, participant],
        )
        .await;
        sqlx::query(
            "INSERT INTO app.corporate_invitation_status_event (id, corporate_invitation_id, version, from_status, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 2, 'queued', $3, 'patient', $4, $5)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(decision)
        .bind(p.account)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.corporate_invitation_state SET status = $2, version = 2, updated_at = now() WHERE corporate_invitation_id = $1",
        )
        .bind(inv)
        .bind(decision)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id) \
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(new_id())
        .bind(inv)
        .bind(client)
        .bind(decision)
        .bind(p.account)
        .bind((decision == "accepted").then_some(p.care_recipient))
        .execute(&self.app)
        .await
        .unwrap();
        inv
    }

    /// Perusahaan dengan satu pesanan Lunas dan tiga peserta beku: tertaut, menolak undangan, belum dijawab.
    async fn fixture(&self) -> Fixture {
        let tag = random_hex(4).to_uppercase();
        let client = new_id();
        let legal_name = format!("PT Berbagi Sintetis {tag}");
        sqlx::query(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Berbagi No. 1', '0210000000', 'active', 'self_registered')",
        )
        .bind(client)
        .bind(&legal_name)
        .bind(format!("NIB{}", random_hex(8)))
        .bind(format!("NPWP{}", random_hex(8)))
        .execute(&self.app)
        .await
        .unwrap();
        let hr = format!("hr-berbagi-{}", random_hex(8));
        let hr_account = self.account("corporate_admin", "korporat", &hr).await;
        self.exec(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            &[new_id(), hr_account, client],
        )
        .await;
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Klinik Berbagi {tag}"))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')",
        )
        .bind(st)
        .bind(format!("mcu_berbagi_{}", random_hex(4)))
        .bind(format!("MCU Berbagi {tag}"))
        .execute(&self.app)
        .await
        .unwrap();
        self.exec(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
            &[offer, partner, st],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'partner_site', 3)",
            &[order, hr_account, client, offer, partner],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
            &[new_id(), order, hr_account, new_id()],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
            &[order, client],
        )
        .await;
        let mut people = Vec::new();
        for i in 0..3 {
            let id = new_id();
            let name = format!("Peserta Berbagi {i}");
            let email = format!("peserta-{}@contoh.invalid", random_hex(6));
            sqlx::query(
                "INSERT INTO app.corporate_participant (id, corporate_client_id, full_name, email, birth_date) \
                 VALUES ($1, $2, $3, $4, DATE '1990-01-01')",
            )
            .bind(id)
            .bind(client)
            .bind(&name)
            .bind(&email)
            .execute(&self.app)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO app.corporate_order_participant \
                   (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, birth_date) \
                 VALUES ($1, $2, $3, $4, $5, $6, DATE '1990-01-01')",
            )
            .bind(new_id())
            .bind(order)
            .bind(client)
            .bind(id)
            .bind(&name)
            .bind(&email)
            .execute(&self.app)
            .await
            .unwrap();
            people.push(id);
        }
        // Peserta tertaut berhak memberi persetujuan: identitas "Disetujui" sama dengan snapshot peserta (gerbang AB-87).
        let linked = self
            .verified_patient("Peserta Berbagi 0", "1990-01-01", "approved")
            .await;
        let declined = self.patient().await;
        self.answered(client, order, people[0], &linked, "accepted")
            .await;
        self.answered(client, order, people[1], &declined, "declined")
            .await;
        Fixture {
            client,
            legal_name,
            hr,
            order,
            participant: people[0],
            linked,
            declined,
        }
    }

    /// Akun pasien bernama `name`, lahir `birth`, dengan pengajuan identitas sintetis berstatus `status`.
    async fn verified_patient(&self, name: &str, birth: &str, status: &str) -> Patient {
        let p = self.patient_as(name, birth).await;
        common::identity_request(&self.app, p.account, p.care_recipient, status).await;
        p
    }

    /// E-13 hasil gagal (penolakan gerbang identitas) untuk peserta `participant`, urut waktu.
    async fn refusals_of(&self, participant: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'action_name' = 'corporate_result_sharing_granted' \
               AND payload ->> 'outcome' = 'failure' AND payload::text LIKE '%' || $1 || '%' \
             ORDER BY occurred_at, id",
        )
        .bind(participant.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Bukti tersimpan (aksi, versi teks) untuk pesanan `order`, urut waktu.
    async fn records(&self, order: Uuid) -> Vec<(Uuid, String, Uuid)> {
        sqlx::query_as::<_, (Uuid, String, Uuid)>(
            "SELECT id, action, consent_text_version_id FROM app.corporate_share_consent_record \
             WHERE corporate_order_id = $1 ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar::<_, Value>(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn body(version: &str, decision: &str) -> Value {
    json!({ "consent_text_version_id": version, "decision": decision })
}

// trace: US-1913 AC1 (bawaan tidak berbagi, perusahaan penerima, teks draf dengan tujuan dan jenis ringkasan, kotak
// tidak tercentang), AC2 (bukti per versi teks, penarikan berlaku ke depan), AC4 (teks draf menyatakan penarikan tidak
// menarik ekspor HR), E-13
#[tokio::test]
async fn linked_participant_grants_then_withdraws_with_evidence_per_text_version() {
    let w = world(false).await;
    let f = w.fixture().await;
    let sub = &f.linked.sub;

    let r = w.get(sub, f.order).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "GET",
        "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["corporate_order_id"], json!(f.order.to_string()));
    assert_eq!(d["company_name"], json!(f.legal_name));
    assert_eq!(d["sharing"], false);
    assert!(d["decision"].is_null());
    assert!(d["decided_at"].is_null());
    assert!(d["decided_text_version_id"].is_null());
    let text = &d["text"];
    assert_eq!(text["consent_text_version_id"], TEXT_VERSION);
    assert!(text["draft_notice"].as_str().unwrap().contains("L-18"));
    assert!(
        text["checkbox_label"]
            .as_str()
            .unwrap()
            .starts_with("[DRAF]")
    );
    let sections = text["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 7);
    let rights = sections
        .iter()
        .find(|s| s["code"] == "subject_rights")
        .unwrap();
    assert!(
        rights["body"]
            .as_str()
            .unwrap()
            .contains("tidak menarik ekspor yang sudah diunduh HR")
    );
    assert!(w.records(f.order).await.is_empty());

    // Beri persetujuan.
    let r = w.put(sub, f.order, &body(TEXT_VERSION, "granted")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses(
        "PUT",
        "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = &r.json()["data"];
    assert_eq!(d["sharing"], true);
    assert_eq!(d["decision"], "granted");
    assert_eq!(d["decided_text_version_id"], TEXT_VERSION);
    assert!(d["decided_at"].is_string());
    let rows = w.records(f.order).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].1, "granted");
    assert_eq!(rows[0].2, Uuid::parse_str(TEXT_VERSION).unwrap());
    // Bukti terikat ke peserta tertaut dan perusahaannya.
    let (client, participant): (Uuid, Uuid) = sqlx::query_as(
        "SELECT corporate_client_id, corporate_participant_id FROM app.corporate_share_consent_record WHERE id = $1",
    )
    .bind(rows[0].0)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!((client, participant), (f.client, f.participant));

    // E-13: bertenant perusahaan, bersubjek peserta dan penerima layanan, tanpa nama perusahaan atau email.
    let events = w.events_of(rows[0].0).await;
    assert_eq!(events.len(), 1);
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_13"],
        Some(&f.client.to_string()),
        &[&f.legal_name, &f.linked.sub],
    );
    let ev = &events[0];
    assert_eq!(ev["action_name"], "corporate_result_sharing_granted");
    let dump = ev.to_string();
    assert!(dump.contains(&f.participant.to_string()), "{ev}");
    assert!(dump.contains(&f.linked.care_recipient.to_string()), "{ev}");

    // Keputusan sama atas versi sama: tanpa baris dan event baru.
    let r = w.put(sub, f.order, &body(TEXT_VERSION, "granted")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["sharing"], true);
    assert_eq!(w.records(f.order).await.len(), 1);

    // Tarik: baris baru, baris lama tetap (berlaku ke depan).
    let r = w.put(sub, f.order, &body(TEXT_VERSION, "withdrawn")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(d["sharing"], false);
    assert_eq!(d["decision"], "withdrawn");
    let rows = w.records(f.order).await;
    assert_eq!(
        rows.iter().map(|r| r.1.as_str()).collect::<Vec<_>>(),
        ["granted", "withdrawn"]
    );
    let events = w.events_of(rows[1].0).await;
    assert_eq!(events.len(), 1);
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_13"],
        Some(&f.client.to_string()),
        &[&f.legal_name],
    );
    assert_eq!(
        events[0]["action_name"],
        "corporate_result_sharing_withdrawn"
    );

    // Bacaan berikutnya mengikuti keputusan terakhir.
    let r = w.get(sub, f.order).await;
    assert_eq!(r.json()["data"]["sharing"], false);
    assert_eq!(r.json()["data"]["decision"], "withdrawn");

    // Beri lagi sesudah menarik: baris ketiga.
    let r = w.put(sub, f.order, &body(TEXT_VERSION, "granted")).await;
    assert_eq!(r.json()["data"]["sharing"], true);
    assert_eq!(w.records(f.order).await.len(), 3);
}

// trace: US-1913 AC1 (bawaan tidak berbagi: menarik tanpa pernah memberi tidak menulis apa pun)
#[tokio::test]
async fn withdrawing_without_a_prior_grant_records_nothing() {
    let w = world(false).await;
    let f = w.fixture().await;
    let r = w
        .put(&f.linked.sub, f.order, &body(TEXT_VERSION, "withdrawn"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = &r.json()["data"];
    assert_eq!(d["sharing"], false);
    assert!(d["decision"].is_null());
    assert!(w.records(f.order).await.is_empty());
}

// trace: US-1913 AC2 (persetujuan hanya atas versi teks yang berlaku), validasi isian
#[tokio::test]
async fn outdated_or_malformed_decisions_are_rejected_without_effect() {
    let w = world(false).await;
    let f = w.fixture().await;
    let sub = &f.linked.sub;
    let r = w
        .put(sub, f.order, &body(&new_id().to_string(), "granted"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3106"), "{}", r.body);
    common::assert_gagal(
        "PUT",
        "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    );
    let r = w.put(sub, f.order, &body("bukan-uuid", "granted")).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.put(sub, f.order, &body(TEXT_VERSION, "shared")).await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .put(
            sub,
            f.order,
            &json!({ "consent_text_version_id": TEXT_VERSION }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = w
        .put(
            sub,
            f.order,
            &json!({ "consent_text_version_id": TEXT_VERSION, "decision": "granted", "company_id": f.client.to_string() }),
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let r = common::request_with_body(
        w.addr,
        "PUT",
        &path_of(f.order),
        &[&w.patient_bearer(sub)],
        Some(br#"{"decision":"granted"}"#),
    )
    .await;
    assert_eq!(r.status, 415, "{}", r.body);
    assert!(w.records(f.order).await.is_empty());
}

// trace: US-1913 AC3 (HR, admin, akun pasien lain ditolak), KU-03 (404 sama untuk tidak ada dan bukan milik),
// coding-standards §7.3 skenario 1-3 dan 5
#[tokio::test]
async fn only_the_linked_participant_can_read_or_decide() {
    let w = world(false).await;
    let f = w.fixture().await;
    let other = w.patient().await;
    // Peserta tertaut pesanan lain (perusahaan lain) tidak dapat memakai pesanan ini.
    let g = w.fixture().await;

    let grant = body(TEXT_VERSION, "granted");
    for (who, sub, order) in [
        ("akun pasien lain", other.sub.clone(), f.order.to_string()),
        (
            "akun yang menolak undangan",
            f.declined.sub.clone(),
            f.order.to_string(),
        ),
        (
            "peserta tertaut pesanan lain",
            g.linked.sub.clone(),
            f.order.to_string(),
        ),
        (
            "pesanan tidak ada",
            f.linked.sub.clone(),
            new_id().to_string(),
        ),
        ("ID rusak", f.linked.sub.clone(), "bukan-uuid".to_string()),
    ] {
        let r = w.get(&sub, &order).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "GET {who}: {}",
            r.body
        );
        let r = w.put(&sub, &order, &grant).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "PUT {who}: {}",
            r.body
        );
    }
    common::assert_gagal(
        "GET",
        "/patient/v1/corporate-services/{corporate_order_id}/result-sharing-consent",
    );

    // HR perusahaan pemesan, admin, tenaga kesehatan (realm lain), dan tanpa token: 401 di semua metode.
    let hr = format!(
        "Authorization: Bearer {}",
        token(&w.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, &f.hr)
    );
    let admin = format!(
        "Authorization: Bearer {}",
        token(&w.keys.admin, ADMIN_ISS, ADMIN_AUD, "admin-berbagi")
    );
    let nakes = format!(
        "Authorization: Bearer {}",
        token(&w.keys.nakes, NAKES_ISS, NAKES_AUD, "nakes-berbagi")
    );
    let wrong_aud = format!(
        "Authorization: Bearer {}",
        token(&w.keys.pasien, PASIEN_ISS, KORPORAT_AUD, &f.linked.sub)
    );
    for (who, header) in [
        ("HR", hr.as_str()),
        ("admin", admin.as_str()),
        ("nakes", nakes.as_str()),
        ("audience salah", wrong_aud.as_str()),
        ("tanpa token", "X-Uji: tanpa-token"),
    ] {
        let r = common::request(w.addr, "GET", &path_of(f.order), &[header]).await;
        assert_eq!(r.status, 401, "GET {who}: {}", r.body);
        let r = common::request_json(w.addr, "PUT", &path_of(f.order), &[header], &grant).await;
        assert_eq!(r.status, 401, "PUT {who}: {}", r.body);
    }

    // Tidak ada penolakan yang menulis bukti.
    assert!(w.records(f.order).await.is_empty());
    assert!(w.records(g.order).await.is_empty());

    // Peserta tertaut tetap dapat memutuskan untuk pesanannya sendiri saja.
    let r = w.put(&g.linked.sub, g.order, &grant).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.records(g.order).await.len(), 1);
    assert!(w.records(f.order).await.is_empty());
}

// trace: coding-standards §7.3 skenario 3 (akun nonaktif dan sesi dicabut dengan token masih berlaku), KU-10
#[tokio::test]
async fn inactive_account_and_revoked_session_are_refused() {
    let w = world(false).await;
    let f = w.fixture().await;
    let g = w.fixture().await;
    let grant = body(TEXT_VERSION, "granted");

    sqlx::query(
        "UPDATE app.account SET status = 'inactive', status_changed_at = now() WHERE id = $1",
    )
    .bind(f.linked.account)
    .execute(&w.app)
    .await
    .unwrap();
    let r = w.get(&f.linked.sub, f.order).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = w.put(&f.linked.sub, f.order, &grant).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // Sesi dicabut: token sah dengan `sid` unik milik test ini (bukan "sesi-uji" bersama test lain).
    let sid = format!("sesi-berbagi-{}", random_hex(6));
    sqlx::query(
        "INSERT INTO app.session_revocation (id, account_id, idp_session_id, reason_code, expires_at) \
         VALUES ($1, $2, $3, 'logout', now() + interval '1 hour')",
    )
    .bind(new_id())
    .bind(g.linked.account)
    .bind(&sid)
    .execute(&w.app)
    .await
    .unwrap();
    let now = SystemClock.now().unix_timestamp();
    let revoked = w
        .keys
        .pasien
        .sign(&json!({
            "iss": PASIEN_ISS, "aud": PASIEN_AUD, "sub": g.linked.sub, "typ": "Bearer", "sid": sid,
            "azp": "rs-pasien-mobile", "iat": now - 5, "exp": now + 300, "amr": ["pwd", "wa_otp"],
        }))
        .unwrap();
    let header = format!("Authorization: Bearer {revoked}");
    let r = common::request(w.addr, "GET", &path_of(g.order), &[&header]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    let r = common::request_json(w.addr, "PUT", &path_of(g.order), &[&header], &grant).await;
    assert_eq!(r.status, 401, "{}", r.body);
    // Token lain akun yang sama (sesi lain) tetap diterima: penolakan di atas karena sesinya.
    let r = w.get(&g.linked.sub, g.order).await;
    assert_eq!(r.status, 200, "{}", r.body);

    assert!(w.records(f.order).await.is_empty());
    assert!(w.records(g.order).await.is_empty());
}

// trace: KEPUTUSAN-289 (production tidak menyajikan dan tidak menerima persetujuan atas teks draf), US-1913 AC4
#[tokio::test]
async fn draft_text_is_refused_in_production() {
    let w = world(true).await;
    let f = w.fixture().await;
    let r = w.get(&f.linked.sub, f.order).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert!(!r.body.contains("DRAF"));
    let r = w
        .put(&f.linked.sub, f.order, &body(TEXT_VERSION, "granted"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert!(w.records(f.order).await.is_empty());
}

// trace: AB-87 / US-1913 AC2 + US-1914 AC1 (gerbang identitas pemberi persetujuan, temuan keamanan B-1),
// ADR-028 butir 3 (HR tidak boleh membuka kesimpulan lewat akun yang dikuasainya), US-201, ADR-009/ADR-005 (E-13 gagal
// tanpa data pribadi), KU-03 (404 seragam)
#[tokio::test]
async fn only_an_account_with_a_matching_approved_identity_can_grant() {
    let w = world(false).await;
    let grant = body(TEXT_VERSION, "granted");
    // Peserta "Peserta Berbagi 2" (lahir 1990-01-01) di fixture belum dijawab: setiap kasus menautkan akun baru ke
    // peserta itu di pesanan barunya sendiri.
    let cases = [
        (
            "HR atas namanya sendiri",
            "Rina Personalia",
            "1985-02-03",
            Some("approved"),
            "identity_mismatch",
        ),
        (
            "nama sama, tanggal lahir lain",
            "Peserta Berbagi 2",
            "1990-01-02",
            Some("approved"),
            "identity_mismatch",
        ),
        (
            "nama lain, tanggal lahir sama",
            "Peserta Berbagi Dua",
            "1990-01-01",
            Some("approved"),
            "identity_mismatch",
        ),
        (
            "cocok tetapi menunggu verifikasi",
            "Peserta Berbagi 2",
            "1990-01-01",
            Some("pending"),
            "identity_not_verified",
        ),
        (
            "cocok tetapi ditolak",
            "Peserta Berbagi 2",
            "1990-01-01",
            Some("rejected"),
            "identity_not_verified",
        ),
        (
            "cocok tetapi belum mengunggah",
            "Peserta Berbagi 2",
            "1990-01-01",
            None,
            "identity_not_verified",
        ),
    ];
    for (who, name, birth, status, reason) in cases {
        // Pesanan baru per kasus supaya tepat satu penautan per peserta (pola data produksi).
        let g = w.fixture().await;
        let peer: Uuid = sqlx::query_scalar(
            "SELECT corporate_participant_id FROM app.corporate_order_participant \
             WHERE corporate_order_id = $1 AND full_name = 'Peserta Berbagi 2'",
        )
        .bind(g.order)
        .fetch_one(&w.app)
        .await
        .unwrap();
        let p = match status {
            Some(st) => w.verified_patient(name, birth, st).await,
            None => w.patient_as(name, birth).await,
        };
        w.answered(g.client, g.order, peer, &p, "accepted").await;
        // Membaca keadaan tetap boleh (keputusan akunnya sendiri; tanpa data hasil).
        let r = w.get(&p.sub, g.order).await;
        assert_eq!(r.status, 200, "GET {who}: {}", r.body);
        let r = w.put(&p.sub, g.order, &grant).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (404, "3001"),
            "PUT {who}: {}",
            r.body
        );
        assert_eq!(r.header("cache-control"), Some("no-store"));
        // Jawaban tidak membedakan alasan (sama persis dengan pesanan yang tidak ditautkan).
        let foreign = w.put(&p.sub, new_id(), &grant).await;
        let msg = |r: &Resp| r.json()["metadata"]["message"].clone();
        assert_eq!(msg(&r), msg(&foreign), "{who}");
        assert!(w.records(g.order).await.is_empty(), "{who}");
        // E-13 hasil gagal: tenant perusahaan, subjek peserta + penerima layanan, alasan kode, tanpa nama atau email.
        let ev = w.refusals_of(peer).await;
        assert_eq!(ev.len(), 1, "{who}: {ev:?}");
        audit_support::assert_corporate_events_clean(
            &ev,
            &["e_13"],
            Some(&g.client.to_string()),
            &[name, &g.legal_name, &p.sub],
        );
        assert_eq!(ev[0]["outcome_reason_code"], reason, "{who}");
        assert!(!ev[0].to_string().contains(birth), "{who}: {}", ev[0]);
        assert!(ev[0].to_string().contains(&p.care_recipient.to_string()));
        // Menarik tidak digerbang (mengurangi pembagian selalu aman); tanpa pernah memberi = tanpa tulisan.
        let r = w
            .put(&p.sub, g.order, &body(TEXT_VERSION, "withdrawn"))
            .await;
        assert_eq!(r.status, 200, "withdraw {who}: {}", r.body);
        assert!(w.records(g.order).await.is_empty());
    }

    // Positif: identitas yang semula menunggu lalu disetujui (pengajuan baru) membuka pemberian persetujuan.
    let g = w.fixture().await;
    let peer: Uuid = sqlx::query_scalar(
        "SELECT corporate_participant_id FROM app.corporate_order_participant \
         WHERE corporate_order_id = $1 AND full_name = 'Peserta Berbagi 2'",
    )
    .bind(g.order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    // Kapitalisasi dan spasi berbeda tetap cocok (normalisasi nama yang sama dengan rilis hasil).
    let p = w
        .verified_patient("peserta  BERBAGI 2", "1990-01-01", "pending")
        .await;
    w.answered(g.client, g.order, peer, &p, "accepted").await;
    let r = w.put(&p.sub, g.order, &grant).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    common::identity_request(&w.app, p.account, p.care_recipient, "approved").await;
    let r = w.put(&p.sub, g.order, &grant).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["sharing"], true);
    assert_eq!(w.records(g.order).await.len(), 1);
}

/// Penangkap application log dan security log thread ini (runtime test satu thread: server uji ikut tertangkap).
fn capture_logs() -> (MemorySink, MemorySink, tracing::subscriber::DefaultGuard) {
    let (app, sec) = (MemorySink::default(), MemorySink::default());
    let layer = JsonLogLayer::new(Component::Api, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    (app, sec, set_default_for_test(layer))
}

impl World {
    /// ID peserta "Peserta Berbagi 2" (belum dijawab) pesanan fixture `order`.
    async fn unanswered_peer(&self, order: Uuid) -> Uuid {
        sqlx::query_scalar(
            "SELECT corporate_participant_id FROM app.corporate_order_participant \
             WHERE corporate_order_id = $1 AND full_name = 'Peserta Berbagi 2'",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Bukti `granted` yang tersimpan LANGSUNG (tanpa API) pada undangan `inv`: meniru persetujuan yang tercatat sebelum
    /// gerbang identitas ada (data lama), supaya status baca diuji terpisah dari gerbang memberi.
    async fn legacy_grant(&self, inv: Uuid) {
        sqlx::query(
            "INSERT INTO app.corporate_share_consent_record \
               (id, corporate_client_id, corporate_order_id, corporate_participant_id, corporate_invitation_id, \
                consent_text_version_id, action, channel, correlation_id) \
             SELECT $1, i.corporate_client_id, i.corporate_order_id, i.corporate_participant_id, i.id, $2, 'granted', \
                    'patient_app', $3 \
               FROM app.corporate_invitation i WHERE i.id = $4",
        )
        .bind(new_id())
        .bind(Uuid::parse_str(TEXT_VERSION).unwrap())
        .bind(new_id())
        .bind(inv)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Penautan menyimpang (TD-618): undangan kedua untuk peserta `participant` dengan jawaban `accepted` oleh `p`,
    /// tanpa proyeksi status (indeks unik `uqp_corp_inv_state_accepted` mencegahnya lewat jalur normal).
    async fn stray_link(&self, client: Uuid, order: Uuid, participant: Uuid, p: &Patient) {
        let inv = new_id();
        self.exec(
            "INSERT INTO app.corporate_invitation (id, corporate_client_id, corporate_order_id, corporate_participant_id, expires_at) \
             VALUES ($1, $2, $3, $4, now() + interval '3 days')",
            &[inv, client, order, participant],
        )
        .await;
        self.exec(
            "INSERT INTO app.corporate_invitation_response (id, corporate_invitation_id, corporate_client_id, decision, account_id, care_recipient_id) \
             VALUES ($1, $2, $3, 'accepted', $4, $5)",
            &[new_id(), inv, client, p.account, p.care_recipient],
        )
        .await;
    }
}

// trace: TD-2872, KEPUTUSAN-4003 (GET menyatakan "perlu verifikasi identitas" tanpa membedakan belum terverifikasi dari
// tidak cocok), KEPUTUSAN-4001 / US-1914 AC2b (`sharing` hanya true bila persetujuan dihormati HR: penautan tunggal dan
// identitas cocok saat dibaca), US-1913 AC1, AC3b; KU-03 (tanpa oracle); ADR-005 (tanpa data pribadi di log atau audit);
// TD-618 (penautan ganda)
#[tokio::test(flavor = "current_thread")]
async fn identity_status_never_reveals_a_mismatch_and_sharing_shows_only_an_honoured_consent() {
    let w = world(false).await;
    let grant = body(TEXT_VERSION, "granted");
    // Lima akun yang persetujuannya tidak akan dihormati, masing-masing dengan persetujuan lama yang tersimpan.
    let cases = [
        ("belum mengunggah", "Peserta Berbagi 2", "1990-01-01", None),
        (
            "menunggu verifikasi",
            "Peserta Berbagi 2",
            "1990-01-01",
            Some("pending"),
        ),
        (
            "ditolak",
            "Peserta Berbagi 2",
            "1990-01-01",
            Some("rejected"),
        ),
        (
            "nama lain (akun HR)",
            "Rina Personalia",
            "1985-02-03",
            Some("approved"),
        ),
        (
            "tanggal lahir lain",
            "Peserta Berbagi 2",
            "1990-01-02",
            Some("approved"),
        ),
    ];
    let mut refused = Vec::new();
    for (who, name, birth, status) in cases {
        let g = w.fixture().await;
        let peer = w.unanswered_peer(g.order).await;
        let p = match status {
            Some(st) => w.verified_patient(name, birth, st).await,
            None => w.patient_as(name, birth).await,
        };
        let inv = w.answered(g.client, g.order, peer, &p, "accepted").await;
        w.legacy_grant(inv).await;
        refused.push((who, g, peer, p));
    }
    // Cocok, lalu tertaut ganda; dan cocok, lalu identitas kembali menunggu.
    let ganda = w.fixture().await;
    let kedua = w
        .verified_patient("Peserta Berbagi 0", "1990-01-01", "approved")
        .await;
    let mundur = w.fixture().await;

    let (app_log, sec_log, guard) = capture_logs();
    let mut shapes = Vec::new();
    for (who, g, peer, p) in &refused {
        let r = w.get(&p.sub, g.order).await;
        assert_eq!(r.status, 200, "{who}: {}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        let mut d = r.json()["data"].clone();
        assert_eq!(
            d["identity_status"], "identity_verification_required",
            "{who}: {}",
            r.body
        );
        assert_eq!(d["sharing"], false, "{who}: {}", r.body);
        assert_eq!(d["decision"], "granted", "{who}: {}", r.body);
        // Membaca tidak menulis audit (keputusan akunnya sendiri).
        assert!(w.refusals_of(*peer).await.is_empty(), "{who}");
        d["corporate_order_id"] = Value::Null;
        d["company_name"] = Value::Null;
        d["decided_at"] = Value::Null;
        shapes.push(d);
    }
    // Tanpa oracle: belum terverifikasi dan tidak cocok menghasilkan jawaban yang sama persis.
    assert!(shapes.windows(2).all(|s| s[0] == s[1]), "{shapes:?}");

    // Cocok: siap; bawaan tidak berbagi; sesudah memberi, berbagi.
    let r = w.get(&ganda.linked.sub, ganda.order).await;
    assert_eq!(r.json()["data"]["identity_status"], "ready", "{}", r.body);
    assert_eq!(r.json()["data"]["sharing"], false);
    let r = w.put(&ganda.linked.sub, ganda.order, &grant).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["identity_status"], "ready");
    assert_eq!(r.json()["data"]["sharing"], true);
    // Akun kedua tertaut ke peserta yang sama (data menyimpang): HR tidak menghormati, jadi tidak tampil berbagi.
    w.stray_link(ganda.client, ganda.order, ganda.participant, &kedua)
        .await;
    let r = w.get(&ganda.linked.sub, ganda.order).await;
    let d = r.json()["data"].clone();
    assert_eq!(d["identity_status"], "ready", "{}", r.body);
    assert_eq!(d["decision"], "granted", "{}", r.body);
    assert_eq!(d["sharing"], false, "{}", r.body);

    // Identitas kembali "Menunggu verifikasi" (US-105 AC3): perlu verifikasi, tidak berbagi; menarik tetap boleh dan
    // responsnya membawa status yang sama.
    let r = w.put(&mundur.linked.sub, mundur.order, &grant).await;
    assert_eq!(r.json()["data"]["sharing"], true, "{}", r.body);
    common::identity_request(
        &w.app,
        mundur.linked.account,
        mundur.linked.care_recipient,
        "pending",
    )
    .await;
    let r = w.get(&mundur.linked.sub, mundur.order).await;
    let d = r.json()["data"].clone();
    assert_eq!(
        d["identity_status"], "identity_verification_required",
        "{}",
        r.body
    );
    assert_eq!(
        (d["decision"].clone(), d["sharing"].clone()),
        (json!("granted"), json!(false))
    );
    let r = w
        .put(
            &mundur.linked.sub,
            mundur.order,
            &body(TEXT_VERSION, "withdrawn"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        r.json()["data"]["identity_status"],
        "identity_verification_required"
    );
    assert_eq!(r.json()["data"]["sharing"], false);
    drop(guard);

    // Nama dan tanggal lahir tidak pernah ke application log atau security log.
    let logs = format!("{}\n{}", app_log.text(), sec_log.text());
    for secret in [
        "Peserta Berbagi",
        "Rina Personalia",
        "1990-01-01",
        "1990-01-02",
        "1985-02-03",
    ] {
        assert!(!logs.contains(secret), "{secret}: {logs}");
    }
}

// trace: TD-2872, KEPUTUSAN-4001 / US-1914 AC2b (`sharing` = syarat yang sama dengan pembacaan HR), KEPUTUSAN-3106
// (peserta yang baris snapshot pesanannya dihapus atau dianonimkan tidak lagi terdaftar; ringkasannya tidak tampil ke
// HR), review kode k37
/// Persetujuan yang sudah berlaku berhenti tampil `sharing: true` begitu baris snapshot peserta di pesanan dihapus atau
/// dianonimkan (penanda yang diisi pekerja privasi), karena HR tidak lagi melihat ringkasannya. Keputusan pasien tetap
/// tampil `granted`; tidak ada data yang ditulis.
#[tokio::test]
async fn sharing_is_false_once_the_order_snapshot_row_is_deleted_or_anonymized() {
    let w = world(false).await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let grant = body(TEXT_VERSION, "granted");
    for (marker, sql) in [
        (
            "dihapus",
            "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' \
             WHERE corporate_order_id = $1 AND corporate_participant_id = $2",
        ),
        (
            "dianonimkan",
            "UPDATE app.corporate_order_participant SET anonymized_at = now() \
             WHERE corporate_order_id = $1 AND corporate_participant_id = $2",
        ),
    ] {
        let g = w.fixture().await;
        let r = w.put(&g.linked.sub, g.order, &grant).await;
        assert_eq!(r.status, 200, "{marker}: {}", r.body);
        assert_eq!(r.json()["data"]["sharing"], true, "{marker}: {}", r.body);
        let records = w.records(g.order).await.len();
        sqlx::query(sql)
            .bind(g.order)
            .bind(g.participant)
            .execute(&owner)
            .await
            .unwrap();
        let r = w.get(&g.linked.sub, g.order).await;
        assert_eq!(r.status, 200, "{marker}: {}", r.body);
        let d = r.json()["data"].clone();
        assert_eq!(d["sharing"], false, "{marker}: {}", r.body);
        assert_eq!(d["decision"], "granted", "{marker}: {}", r.body);
        assert_eq!(w.records(g.order).await.len(), records, "{marker}");
    }
}
