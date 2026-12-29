//! US-1908 "Undangan peserta dan penautan akun pasien" (T1 undangan peserta dan isolasi tenant ADR-028, audit ADR-009)
//! lewat proses `api` lengkap (router produksi, resolver akun dan pembaca keanggotaan sungguhan) dan pekerja undangan
//! (`invitation_round`) dengan pengirim email tiruan, terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`,
//! role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Pesanan dibuat langsung lewat SQL (status pesanan
//! lewat riwayat + proyeksi). Data sintetis.
//!
//! Negatif yang dicakup: undangan tidak dikirim sebelum lunas (PT-63 bawaan); token bentuk salah, tidak dikenal,
//! kedaluwarsa, sudah dipakai, atau dibatalkan kirim ulang `3136` tanpa nama perusahaan (AC5); email akun berbeda `3137`,
//! E-13 gagal, tanpa penautan (AC4); HR perusahaan lain `404` (KU-03); respons HR tanpa data akun pasien (AC8); kirim
//! ulang saat masih antre, pesanan belum lunas, atau sudah diterima `3139`; batas laju per peserta `3138`; pengaturan
//! tidak lengkap `503`; gagal kirim permanen = `send_failed` (AC7); kirim ulang ke peserta yang baris snapshot-nya
//! dihapus atau dianonimkan `404` `3001` seragam tanpa efek, dispatcher melewatinya, dan undangan antre dibatalkan tanpa
//! email (TD-2120); tautan undangan yang sudah terkirim ke peserta yang baris snapshot-nya kemudian dihapus atau
//! dianonimkan = `409` `3136` seragam dengan token tidak dikenal, tanpa penautan, status, maupun audit (TD-2182);
//! menerima dengan akun yang identitasnya "Disetujui" atas nama atau tanggal lahir lain = `409` `3136`, E-13 gagal
//! `identity_mismatch`, tanpa penautan (temuan P-1).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{KORPORAT_AUD, KORPORAT_ISS, PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use foundation::{Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::corporate::api::{
    CorporateInvitations, InvitationLinkUrl, InvitationSettings, InvitationSupportContact,
    InvitationWorkerSettings, SendAfter, invitation_round,
};
use rs_backend::modules::identity::api::{NoticeError, NoticeFuture, NoticeSender};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

const PREVIEWS: &str = "/patient/v1/corporate-invitation-previews";
const ACCEPTANCES: &str = "/patient/v1/corporate-invitation-acceptances";
const DECLINES: &str = "/patient/v1/corporate-invitation-declines";
const LINK_BASE: &str = "https://ruangsehat.example/undangan";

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

/// Nomor HP sintetis `+628` + 10 digit acak (format DD A20).
fn random_phone() -> String {
    let mut b = [0u8; 10];
    crypto::fill_random(&mut b).unwrap();
    let digits: String = b.iter().map(|x| char::from(b'0' + x % 10)).collect();
    format!("+628{digits}")
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Pengirim email tiruan: mencatat (alamat, badan) dan menjawab sesuai `outcome`.
struct FakeSender {
    sent: Mutex<Vec<(String, String)>>,
    outcome: Mutex<Result<(), NoticeError>>,
}

impl FakeSender {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            sent: Mutex::new(Vec::new()),
            outcome: Mutex::new(Ok(())),
        })
    }

    fn fail_with(&self, e: NoticeError) {
        *self.outcome.lock().unwrap() = Err(e);
    }

    /// Token dari email terakhir ke `to` (fragmen `#t=`).
    fn token_for(&self, to: &str) -> String {
        let sent = self.sent.lock().unwrap();
        let (_, body) = sent
            .iter()
            .rev()
            .find(|(t, _)| t == to)
            .unwrap_or_else(|| panic!("tidak ada email ke {to}"));
        let start = body.find("#t=").expect("tautan bertoken") + 3;
        body[start..start + 43].to_string()
    }

    fn count_to(&self, to: &str) -> usize {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .filter(|(t, _)| t == to)
            .count()
    }
}

impl NoticeSender for FakeSender {
    fn send_account_exists<'a>(&'a self, _to: &'a str) -> NoticeFuture<'a> {
        Box::pin(async { Ok(()) })
    }

    fn send_text<'a>(
        &'a self,
        to: &'a str,
        _subject: &'static str,
        body: &'a Sensitive<String>,
    ) -> NoticeFuture<'a> {
        let outcome = *self.outcome.lock().unwrap();
        if outcome.is_ok() {
            self.sent
                .lock()
                .unwrap()
                .push((to.to_string(), body.expose().clone()));
        }
        Box::pin(async move { outcome })
    }
}

struct World {
    _serial: tokio::sync::MutexGuard<'static, ()>,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
    sender: Arc<FakeSender>,
    worker: InvitationWorkerSettings,
}

struct Company {
    client: Uuid,
    hr_account: Uuid,
    hr: String,
    legal_name: String,
}

struct Participant {
    id: Uuid,
    email: String,
}

struct Patient {
    sub: String,
    account: Uuid,
    care_recipient: Uuid,
}

fn settings() -> InvitationSettings {
    InvitationSettings::new(SendAfter::Paid, Some(72), Some(1), Some(50)).unwrap()
}

async fn world() -> World {
    world_with(settings()).await
}

/// Test di berkas ini berurutan: dispatcher memindai seluruh database, jadi putaran satu test dapat mengirim undangan
/// pesanan test lain lewat pengirim tiruannya.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn world_with(s: InvitationSettings) -> World {
    let serial = SERIAL.lock().await;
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
    )
    .with_corporate_invitations(CorporateInvitations::new(s));
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let addr = common::spawn_app(state, auth, directory.clone(), directory).await;
    let worker = InvitationWorkerSettings::new(
        s,
        Some(InvitationLinkUrl::parse(LINK_BASE, false).unwrap()),
        InvitationSupportContact::parse("cs@ruangsehat.example"),
    )
    .unwrap();
    World {
        _serial: serial,
        addr,
        keys,
        app,
        relay,
        sender: FakeSender::new(),
        worker,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl World {
    fn hr_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.korporat, KORPORAT_ISS, KORPORAT_AUD, sub)
        )
    }

    fn patient_bearer(&self, sub: &str) -> String {
        format!(
            "Authorization: Bearer {}",
            token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, sub)
        )
    }

    /// Putaran pekerja sampai tidak ada lagi undangan baru atau job kirim yang jatuh tempo. Dispatcher memindai
    /// lintas perusahaan, jadi pesanan Lunas dari berkas test lain di database yang sama ikut terkuras.
    async fn round(&self) {
        for _ in 0..50 {
            let r = invitation_round(&self.app, &SystemClock, self.sender.as_ref(), &self.worker)
                .await
                .unwrap();
            if r.queued == 0 && r.send.claimed == 0 {
                return;
            }
        }
        panic!("pekerja undangan tidak selesai dalam 50 putaran");
    }

    async fn participants(&self, hr: &str, order: Uuid) -> Resp {
        common::request(
            self.addr,
            "GET",
            &format!("/v1/corporate/orders/{order}/participants"),
            &[&self.hr_bearer(hr)],
        )
        .await
    }

    /// Status undangan peserta `p` di daftar peserta pesanan untuk HR.
    async fn hr_invitation(&self, hr: &str, order: Uuid, p: Uuid) -> Value {
        let r = self.participants(hr, order).await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["corporate_participant_id"] == json!(p.to_string()))
            .unwrap()["invitation"]
            .clone()
    }

    async fn resend(&self, hr: &str, order: Uuid, p: Uuid) -> Resp {
        common::request(
            self.addr,
            "POST",
            &format!("/v1/corporate/orders/{order}/participants/{p}/invitation-resends"),
            &[&self.hr_bearer(hr)],
        )
        .await
    }

    async fn patient_post(&self, sub: &str, path: &str, t: &str) -> Resp {
        common::request_json(
            self.addr,
            "POST",
            path,
            &[&self.patient_bearer(sub)],
            &json!({ "token": t }),
        )
        .await
    }

    async fn company(&self) -> Company {
        let client = new_id();
        let legal_name = format!("PT Undangan Sintetis {}", random_hex(3).to_uppercase());
        sqlx::query!(
            "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin) \
             VALUES ($1, $2, $3, $4, 'Jl. Uji Undangan No. 1', '0210000000', 'active', 'self_registered')",
            client,
            legal_name,
            format!("NIB{}", random_hex(8)),
            format!("NPWP{}", random_hex(8)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        let hr_account = new_id();
        let hr = format!("hr-undangan-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
            hr_account,
            hr,
            format!("{hr}@example.com"),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
            new_id(),
            hr_account,
            client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Company {
            client,
            hr_account,
            hr,
            legal_name,
        }
    }

    /// Pesanan Menunggu pembayaran dengan harga terkunci (nama layanan) dan peserta beku `n` orang (beremail) ditambah
    /// satu peserta tanpa email.
    async fn order(&self, c: &Company, n: usize) -> (Uuid, Vec<Participant>, Uuid) {
        let (partner, st, offer, order) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query!(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
            partner,
            format!("Klinik Undangan {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_lab')",
            st,
            format!("lab_{}", random_hex(4)),
            format!("Paket Lab Undangan {}", random_hex(4)),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
            offer,
            partner,
            st,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let count = i32::try_from(n + 1).unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, partner_id, \
                                              location_kind, participant_count) \
             VALUES ($1, $2, $3, $4, $5, 'partner_site', $6)",
            order,
            c.hr_account,
            c.client,
            offer,
            partner,
            count,
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
             VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
            new_id(),
            order,
            c.hr_account,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
             VALUES ($1, 'awaiting_payment', 1, $2)",
            order,
            c.client,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let mut people = Vec::new();
        for i in 0..=n {
            let id = new_id();
            let email = (i < n).then(|| format!("peserta-{}@contoh.co.id", random_hex(6)));
            let phone = random_phone();
            sqlx::query!(
                "INSERT INTO app.corporate_participant (id, created_by, updated_by, corporate_client_id, full_name, email, phone, birth_date) \
                 VALUES ($1, $2, $2, $3, $4, $5, $6, DATE '1990-01-01')",
                id,
                c.hr_account,
                c.client,
                format!("Peserta Undangan {i}"),
                email,
                phone,
            )
            .execute(&self.app)
            .await
            .unwrap();
            sqlx::query!(
                "INSERT INTO app.corporate_order_participant \
                   (id, corporate_order_id, corporate_client_id, corporate_participant_id, full_name, email, phone, birth_date) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, DATE '1990-01-01')",
                new_id(),
                order,
                c.client,
                id,
                format!("Peserta Undangan {i}"),
                email,
                phone,
            )
            .execute(&self.app)
            .await
            .unwrap();
            if let Some(email) = email {
                people.push(Participant { id, email });
            } else {
                return (order, people, id);
            }
        }
        unreachable!()
    }

    /// Pesanan → Lunas, menunggu jadwal (pelaku sistem).
    async fn mark_paid(&self, order: Uuid) {
        sqlx::query!(
            "INSERT INTO app.corporate_order_status_event \
                 (id, corporate_order_id, version, from_status, to_status, actor_type, correlation_id) \
             VALUES ($1, $2, 2, 'awaiting_payment', 'paid_awaiting_schedule', 'system', $3)",
            new_id(),
            order,
            new_id(),
        )
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query!(
            "UPDATE app.corporate_order_state SET status = 'paid_awaiting_schedule', version = 2, updated_at = now() \
             WHERE corporate_order_id = $1",
            order,
        )
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Akun pasien beremail `email` dengan data pasien dan penerima layanan pemilik akun.
    async fn patient(&self, email: &str) -> Patient {
        let account = new_id();
        let sub = format!("pasien-undangan-{}", random_hex(8));
        sqlx::query!(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
            account,
            sub,
            email,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let patient = new_id();
        sqlx::query!(
            "INSERT INTO app.patient (id, account_id, processing_status) VALUES ($1, $2, 'normal')",
            patient,
            account,
        )
        .execute(&self.app)
        .await
        .unwrap();
        let care_recipient = new_id();
        sqlx::query!(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, true, NULL, 'Pasien Undangan', DATE '1990-01-01', 'female')",
            care_recipient,
            patient,
        )
        .execute(&self.app)
        .await
        .unwrap();
        Patient {
            sub,
            account,
            care_recipient,
        }
    }

    /// Akun pasien beremail `email` dengan penerima layanan pemilik bernama `name`, lahir `birth` (`YYYY-MM-DD`), dan
    /// pengajuan identitas berstatus `identity` (temuan P-1).
    async fn patient_as(&self, email: &str, name: &str, birth: &str, identity: &str) -> Patient {
        let p = self.patient(email).await;
        sqlx::query("UPDATE app.care_recipient SET full_name = $2, birth_date = $3::text::date WHERE id = $1")
            .bind(p.care_recipient)
            .bind(name)
            .bind(birth)
            .execute(&self.app)
            .await
            .unwrap();
        common::identity_request(&self.app, p.account, p.care_recipient, identity).await;
        p
    }

    async fn invitations_of(&self, order: Uuid, p: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query!(
            r#"SELECT i.id, s.status FROM app.corporate_invitation i
               JOIN app.corporate_invitation_state s ON s.corporate_invitation_id = i.id
               WHERE i.corporate_order_id = $1 AND i.corporate_participant_id = $2
               ORDER BY i.created_at, i.id"#,
            order,
            p,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.id, r.status))
        .collect()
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

    async fn responses(&self, invitation: Uuid) -> Vec<(String, Option<Uuid>)> {
        sqlx::query!(
            "SELECT decision, care_recipient_id FROM app.corporate_invitation_response WHERE corporate_invitation_id = $1",
            invitation,
        )
        .fetch_all(&self.app)
        .await
        .unwrap()
        .into_iter()
        .map(|r| (r.decision, r.care_recipient_id))
        .collect()
    }
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap_or_default().to_string())
        .collect()
}

// trace: US-1908 AC1 (sesudah lunas, email snapshot, pemberitahuan), AC2 (tukar sesudah login, aksi peserta), AC3
// (penautan), AC5 (sekali pakai), AC8 (HR tanpa data akun pasien), AC9 (E-18, E-13, E-10)
#[tokio::test]
async fn invitation_is_sent_after_payment_and_accepting_links_the_patient_account() {
    let w = world().await;
    let c = w.company().await;
    let (order, people, no_email) = w.order(&c, 2).await;
    let p = &people[0];

    // Belum lunas: tanpa undangan (PT-63 bawaan gagal-tertutup).
    w.round().await;
    assert!(w.invitations_of(order, p.id).await.is_empty());
    let inv = w.hr_invitation(&c.hr, order, p.id).await;
    assert_eq!(inv["status"], "not_sent");
    assert_eq!(inv["resend_available"], false);
    assert_eq!(
        w.hr_invitation(&c.hr, order, no_email).await["status"],
        "no_email"
    );

    w.mark_paid(order).await;
    w.round().await;
    let list = w.invitations_of(order, p.id).await;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].1, "sent");
    // Tiap peserta beremail tepat satu email; peserta tanpa email tidak diundang.
    assert_eq!(w.sender.count_to(&p.email), 1);
    assert_eq!(w.sender.count_to(&people[1].email), 1);
    assert!(w.invitations_of(order, no_email).await.is_empty());
    // Putaran berikut tidak menggandakan undangan.
    w.round().await;
    assert_eq!(w.sender.count_to(&p.email), 1);
    let inv = w.hr_invitation(&c.hr, order, p.id).await;
    assert_eq!(inv["status"], "sent");
    assert!(inv["expires_at"].is_string());

    // Badan email: tautan fragmen, pemberitahuan pemrosesan data, tanpa nama perusahaan/peserta.
    let body = {
        let sent = w.sender.sent.lock().unwrap();
        sent.iter().find(|(t, _)| t == &p.email).unwrap().1.clone()
    };
    assert!(body.contains(&format!("{LINK_BASE}#t=")), "{body}");
    assert!(body.contains("Pemberitahuan pemrosesan data"));
    assert!(body.contains("cs@ruangsehat.example"));
    assert!(!body.contains(&c.legal_name));
    assert!(!body.contains("Peserta Undangan"));
    // Hanya hash token yang tersimpan.
    let t = w.sender.token_for(&p.email);
    let stored: Vec<Vec<u8>> = sqlx::query_scalar!(
        "SELECT token_hash FROM app.corporate_invitation_token WHERE corporate_invitation_id = $1",
        list[0].0
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(stored, vec![crypto::sha256(t.as_bytes()).to_vec()]);

    let pt = w.patient(&p.email).await;
    let r = w.patient_post(&pt.sub, PREVIEWS, &t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["company_name"], json!(c.legal_name));
    assert!(
        r.json()["data"]["service_name"].is_null() || r.json()["data"]["service_name"].is_string()
    );
    common::assert_sukses("POST", "/patient/v1/corporate-invitation-previews");
    // Pratinjau tidak menautkan apa pun (AC2).
    assert!(w.responses(list[0].0).await.is_empty());

    let r = w.patient_post(&pt.sub, ACCEPTANCES, &t).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["decision"], "accepted");
    common::assert_sukses("POST", "/patient/v1/corporate-invitation-acceptances");
    assert_eq!(
        w.responses(list[0].0).await,
        vec![("accepted".to_string(), Some(pt.care_recipient))]
    );

    // Sekali pakai (AC5): penukaran ulang ditolak tanpa nama perusahaan.
    for path in [PREVIEWS, ACCEPTANCES, DECLINES] {
        let r = w.patient_post(&pt.sub, path, &t).await;
        assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{path}");
        assert!(!r.body.contains(&c.legal_name));
    }
    common::assert_gagal("POST", "/patient/v1/corporate-invitation-previews");
    common::assert_gagal("POST", "/patient/v1/corporate-invitation-acceptances");
    common::assert_gagal("POST", "/patient/v1/corporate-invitation-declines");

    // HR melihat Diterima tanpa data akun pasien (AC8); kirim ulang tidak tersedia.
    let r = w.participants(&c.hr, order).await;
    assert_eq!(r.status, 200);
    for leak in [
        pt.account.to_string(),
        pt.care_recipient.to_string(),
        pt.sub.clone(),
        "Pasien Undangan".to_string(),
    ] {
        assert!(!r.body.contains(&leak), "respons HR memuat {leak}");
    }
    let inv = w.hr_invitation(&c.hr, order, p.id).await;
    assert_eq!(inv["status"], "accepted");
    assert_eq!(inv["resend_available"], false);
    let r = w.resend(&c.hr, order, p.id).await;
    assert_eq!((r.status, rc(&r)), (409, "3139".to_string()));

    // Audit: E-18 antre + terkirim, E-13 diterima (objek undangan), E-10 penautan (objek jawaban).
    let events = w.events_of(list[0].0).await;
    assert_eq!(
        actions(&events),
        [
            "corporate_invitation_queued",
            "corporate_invitation_sent",
            "corporate_invitation_accepted"
        ]
    );
    let response_id: Uuid = sqlx::query_scalar!(
        "SELECT id FROM app.corporate_invitation_response WHERE corporate_invitation_id = $1",
        list[0].0
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    let linked = w.events_of(response_id).await;
    assert_eq!(actions(&linked), ["corporate_participant_account_linked"]);
    let all: Vec<Value> = events.iter().chain(&linked).cloned().collect();
    audit_support::assert_corporate_events_clean(
        &all,
        &["e_18", "e_13", "e_10"],
        Some(&c.client.to_string()),
        &[&p.email, &c.legal_name, &t],
    );
    let accepted = &events[2];
    let subjects = accepted.to_string();
    assert!(subjects.contains(&pt.care_recipient.to_string()));
    assert!(subjects.contains(&p.id.to_string()));
}

// trace: US-1908 AC4 (email berbeda: tolak netral + E-13 gagal), AC5 (bentuk salah, tidak dikenal, kedaluwarsa,
// dibatalkan), AC6 (tolak tanpa alasan dan tanpa penautan), AC1b (kirim ulang membatalkan tautan lama)
#[tokio::test]
async fn refusals_are_neutral_and_never_link() {
    let w = world().await;
    let c = w.company().await;
    let (order, people, _) = w.order(&c, 2).await;
    w.mark_paid(order).await;
    w.round().await;
    let (a, b) = (&people[0], &people[1]);
    let ta = w.sender.token_for(&a.email);

    // Email akun berbeda (AC4): 3137, tanpa penautan, E-13 gagal.
    let stranger = w
        .patient(&format!("lain-{}@contoh.co.id", random_hex(4)))
        .await;
    for path in [PREVIEWS, ACCEPTANCES, DECLINES] {
        let r = w.patient_post(&stranger.sub, path, &ta).await;
        assert_eq!((r.status, rc(&r)), (409, "3137".to_string()), "{path}");
        assert!(!r.body.contains(&c.legal_name));
    }
    let inv_a = w.invitations_of(order, a.id).await[0].0;
    assert!(w.responses(inv_a).await.is_empty());
    let events = w.events_of(inv_a).await;
    let refused: Vec<Value> = events
        .iter()
        .filter(|e| e["action_name"] == "corporate_invitation_answer_refused")
        .cloned()
        .collect();
    assert_eq!(refused.len(), 3);
    audit_support::assert_corporate_events_clean(
        &refused,
        &["e_13"],
        Some(&c.client.to_string()),
        &[&a.email, &c.legal_name, &ta],
    );
    assert_eq!(refused[0]["outcome"], "failure");

    // Bentuk salah dan token tidak dikenal (AC5): 3136 seragam.
    let owner = w.patient(&a.email).await;
    for bad in ["pendek", &"A".repeat(43), &format!("{}=", &ta[..42])] {
        let r = w.patient_post(&owner.sub, PREVIEWS, bad).await;
        assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{bad}");
    }

    // Kirim ulang HR membatalkan tautan lama (AC1b, AC5).
    let r = w.resend(&c.hr, order, a.id).await;
    assert_eq!(r.status, 201, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "queued");
    let r = w.patient_post(&owner.sub, ACCEPTANCES, &ta).await;
    assert_eq!((r.status, rc(&r)), (409, "3136".to_string()));
    w.round().await;
    let ta2 = w.sender.token_for(&a.email);
    assert_ne!(ta, ta2);
    let statuses: Vec<String> = w
        .invitations_of(order, a.id)
        .await
        .into_iter()
        .map(|(_, s)| s)
        .collect();
    assert_eq!(statuses, ["cancelled", "sent"]);

    // Tolak (AC6): tanpa penautan; HR melihat Ditolak.
    let r = w.patient_post(&owner.sub, DECLINES, &ta2).await;
    assert_eq!(r.status, 200, "{}", r.body);
    common::assert_sukses("POST", "/patient/v1/corporate-invitation-declines");
    let inv_a2 = w.invitations_of(order, a.id).await[1].0;
    assert_eq!(
        w.responses(inv_a2).await,
        vec![("declined".to_string(), None)]
    );
    assert_eq!(
        w.hr_invitation(&c.hr, order, a.id).await["status"],
        "declined"
    );

    // Kedaluwarsa (AC5): undangan B lewat batas berlaku (baris dibuat langsung, T tanpa UPDATE).
    let tb_raw = format!("{}{}", random_hex(21), "x");
    let tb = &tb_raw[..43];
    let expired = new_id();
    sqlx::query!(
        "INSERT INTO app.corporate_invitation (id, created_at, corporate_client_id, corporate_order_id, \
                                               corporate_participant_id, expires_at) \
         VALUES ($1, now() - interval '2 days', $2, $3, $4, now() - interval '1 day')",
        expired,
        c.client,
        order,
        b.id,
    )
    .execute(&w.app)
    .await
    .unwrap();
    sqlx::query!(
        "INSERT INTO app.corporate_invitation_token (id, corporate_invitation_id, corporate_client_id, token_hash) \
         VALUES ($1, $2, $3, $4)",
        new_id(),
        expired,
        c.client,
        &crypto::sha256(tb.as_bytes())[..],
    )
    .execute(&w.app)
    .await
    .unwrap();
    let pb = w.patient(&b.email).await;
    let r = w.patient_post(&pb.sub, ACCEPTANCES, tb).await;
    assert_eq!((r.status, rc(&r)), (409, "3136".to_string()));
    assert!(!r.body.contains(&c.legal_name));
    assert!(w.responses(expired).await.is_empty());
}

// trace: temuan keamanan P-1 (email undangan diisi HR; akun yang identitas terverifikasinya orang lain tidak boleh
// tertaut), ADR-028 butir 2-3, US-1908 AC3, US-201 (identitas "Disetujui"); identitas belum disetujui tetap boleh
// menerima (hasil ditahan di gerbang rilis, `corporate_lab_result.rs`)
#[tokio::test]
async fn accepting_with_a_verified_identity_of_someone_else_never_links() {
    let w = world().await;
    let c = w.company().await;
    let (order, people, _) = w.order(&c, 3).await;
    w.mark_paid(order).await;
    w.round().await;
    let (a, b, d) = (&people[0], &people[1], &people[2]);

    // Akun dengan email undangan A (dipasang HR) tetapi identitas disetujui atas nama dan tanggal lahir orang lain.
    let ta = w.sender.token_for(&a.email);
    let hr_like = w
        .patient_as(&a.email, "Rina Personalia", "1985-02-03", "approved")
        .await;
    // Pratinjau tidak menautkan apa pun dan tetap diizinkan (pemeriksaan identitas hanya saat menerima).
    let r = w.patient_post(&hr_like.sub, PREVIEWS, &ta).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let r = w.patient_post(&hr_like.sub, ACCEPTANCES, &ta).await;
    assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{}", r.body);
    assert!(!r.body.contains(&c.legal_name));
    assert!(!r.body.contains("Peserta Undangan"));
    let inv_a = w.invitations_of(order, a.id).await[0].0;
    assert!(w.responses(inv_a).await.is_empty());
    assert_eq!(w.invitations_of(order, a.id).await[0].1, "sent");
    let events = w.events_of(inv_a).await;
    let refused: Vec<Value> = events
        .iter()
        .filter(|e| e["action_name"] == "corporate_invitation_answer_refused")
        .cloned()
        .collect();
    assert_eq!(refused.len(), 1, "{events:?}");
    assert_eq!(refused[0]["outcome"], "failure");
    assert_eq!(refused[0]["outcome_reason_code"], "identity_mismatch");
    audit_support::assert_corporate_events_clean(
        &refused,
        &["e_13"],
        Some(&c.client.to_string()),
        &[
            &a.email,
            &c.legal_name,
            &ta,
            "Rina Personalia",
            "Peserta Undangan",
        ],
    );
    // Tanggal lahir sama tetapi nama berbeda, dan nama sama tetapi tanggal lahir berbeda: sama-sama ditolak.
    for (name, birth) in [
        ("Peserta Lain", "1990-01-01"),
        ("Peserta Undangan 0", "1990-01-02"),
    ] {
        let p = w.patient_as(&a.email, name, birth, "approved").await;
        let r = w.patient_post(&p.sub, ACCEPTANCES, &ta).await;
        assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{name}");
    }
    assert!(w.responses(inv_a).await.is_empty());

    // BLOKIR-1 review DBA k33: identitas Disetujui atas nama sendiri -> KTP baru Menunggu -> profil diubah ke nama dan
    // tanggal lahir A -> batal. Status kembali "Disetujui" dan profil memuat data A, tetapi yang disetujui tetap nama
    // sendiri (nilai yang dipaku saat pengajuan): ditolak 3136, tanpa penautan.
    let swapped = w
        .patient_as(&a.email, "Rina Personalia", "1985-02-03", "approved")
        .await;
    common::approved_identity_then_profile_swapped(
        &w.app,
        swapped.account,
        swapped.care_recipient,
        "Peserta Undangan 0",
        "1990-01-01",
    )
    .await;
    let r = w.patient_post(&swapped.sub, ACCEPTANCES, &ta).await;
    assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{}", r.body);
    assert!(w.responses(inv_a).await.is_empty());

    // Peserta A sebenarnya (identitas disetujui, kapitalisasi berbeda) tetap dapat menerima undangannya.
    let real_a = w
        .patient_as(&a.email, "peserta undangan 0", "1990-01-01", "approved")
        .await;
    let r = w.patient_post(&real_a.sub, ACCEPTANCES, &ta).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(
        w.responses(inv_a).await,
        vec![("accepted".to_string(), Some(real_a.care_recipient))]
    );

    // Identitas belum disetujui (menunggu atau ditolak), walau namanya berbeda: penautan tetap terjadi; hasil lab ditahan
    // di gerbang rilis sampai identitas disetujui dan cocok.
    for (p, status) in [(b, "pending"), (d, "rejected")] {
        let t = w.sender.token_for(&p.email);
        let acc = w
            .patient_as(&p.email, "Nama Lain Sama Sekali", "1980-05-05", status)
            .await;
        let r = w.patient_post(&acc.sub, ACCEPTANCES, &t).await;
        assert_eq!(r.status, 200, "{status}: {}", r.body);
        let inv = w.invitations_of(order, p.id).await[0].0;
        assert_eq!(
            w.responses(inv).await,
            vec![("accepted".to_string(), Some(acc.care_recipient))]
        );
    }

    // Menolak undangan tidak memeriksa identitas (tanpa penautan).
    let (order2, people2, _) = w.order(&c, 1).await;
    w.mark_paid(order2).await;
    w.round().await;
    let e = &people2[0];
    let te = w.sender.token_for(&e.email);
    let other = w
        .patient_as(&e.email, "Bukan Peserta", "1970-07-07", "approved")
        .await;
    let r = w.patient_post(&other.sub, DECLINES, &te).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let inv_e = w.invitations_of(order2, e.id).await[0].0;
    assert_eq!(
        w.responses(inv_e).await,
        vec![("declined".to_string(), None)]
    );
}

// trace: US-1908 AC1b (kirim ulang: status, batas laju per peserta, pesanan belum lunas), KU-03 (perusahaan lain 404)
#[tokio::test]
async fn hr_resend_follows_status_rate_limit_and_tenant_rules() {
    let w = world().await;
    let c = w.company().await;
    let other = w.company().await;
    let (unpaid, unpaid_people, _) = w.order(&c, 1).await;
    // Belum lunas: kirim ulang tidak tersedia.
    let r = w.resend(&c.hr, unpaid, unpaid_people[0].id).await;
    assert_eq!((r.status, rc(&r)), (409, "3139".to_string()));

    let (order, people, no_email) = w.order(&c, 1).await;
    w.mark_paid(order).await;
    let p = &people[0];
    // Perusahaan lain: 404 sama dengan tidak ada, tanpa efek.
    let r = w.resend(&other.hr, order, p.id).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".to_string()));
    let r = w.participants(&other.hr, order).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".to_string()));
    // Peserta di luar snapshot pesanan: 404.
    let r = w.resend(&c.hr, order, unpaid_people[0].id).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".to_string()));
    // Tanpa email: 3139.
    let r = w.resend(&c.hr, order, no_email).await;
    assert_eq!((r.status, rc(&r)), (409, "3139".to_string()));

    // Terkirim lalu kirim ulang (201, antre); kirim ulang lagi saat masih antre = 3139.
    w.round().await;
    assert_eq!(w.sender.count_to(&p.email), 1);
    assert_eq!(
        w.hr_invitation(&c.hr, order, p.id).await["resend_available"],
        true
    );
    let r = w.resend(&c.hr, order, p.id).await;
    assert_eq!(r.status, 201, "{}", r.body);
    let r = w.resend(&c.hr, order, p.id).await;
    assert_eq!((r.status, rc(&r)), (409, "3139".to_string()));
    w.round().await;
    assert_eq!(w.sender.count_to(&p.email), 2);
    // Batas per peserta (1 per 24 jam pada pengaturan uji): 3138.
    let r = w.resend(&c.hr, order, p.id).await;
    assert_eq!((r.status, rc(&r)), (429, "3138".to_string()));
    common::assert_sukses(
        "POST",
        "/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends",
    );
    common::assert_gagal(
        "POST",
        "/v1/corporate/orders/{corporate_order_id}/participants/{corporate_participant_id}/invitation-resends",
    );
    assert_eq!(w.invitations_of(order, p.id).await.len(), 2);
    let inv = w.invitations_of(order, p.id).await[1].0;
    let events = w.events_of(inv).await;
    assert_eq!(
        actions(&events),
        ["corporate_invitation_resent", "corporate_invitation_sent"]
    );
    let first = w.invitations_of(order, p.id).await[0].0;
    assert_eq!(
        actions(&w.events_of(first).await),
        [
            "corporate_invitation_queued",
            "corporate_invitation_sent",
            "corporate_invitation_cancelled"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_18"],
        Some(&c.client.to_string()),
        &[&p.email, &c.legal_name],
    );
}

// trace: US-1908 AC1b (batas kirim ulang per perusahaan per hari: ditolak tanpa efek walau batas per peserta belum
// tercapai; perusahaan lain punya anggaran sendiri)
#[tokio::test]
async fn hr_resend_stops_at_company_daily_limit_without_effect() {
    let w =
        world_with(InvitationSettings::new(SendAfter::Paid, Some(72), Some(5), Some(2)).unwrap())
            .await;
    let c = w.company().await;
    let other = w.company().await;
    let (order, people, _) = w.order(&c, 3).await;
    w.mark_paid(order).await;
    // Undangan pertama oleh sistem (dispatcher) tidak memakai anggaran kirim ulang HR.
    w.round().await;
    for p in &people[..2] {
        let r = w.resend(&c.hr, order, p.id).await;
        assert_eq!(r.status, 201, "{}", r.body);
    }
    let third = &people[2];
    let before = w.invitations_of(order, third.id).await;
    let r = w.resend(&c.hr, order, third.id).await;
    assert_eq!((r.status, rc(&r)), (429, "3138".to_string()));
    assert_eq!(w.invitations_of(order, third.id).await, before);
    assert_eq!(
        w.hr_invitation(&c.hr, order, third.id).await["status"],
        "sent"
    );

    let (other_order, other_people, _) = w.order(&other, 1).await;
    w.mark_paid(other_order).await;
    w.round().await;
    let r = w.resend(&other.hr, other_order, other_people[0].id).await;
    assert_eq!(r.status, 201, "{}", r.body);
}

// trace: US-1908 AC1b (pengaturan belum diputuskan = tidak aktif, gagal-tertutup)
#[tokio::test]
async fn resend_is_unavailable_without_complete_settings() {
    let w =
        world_with(InvitationSettings::new(SendAfter::Paid, Some(72), None, None).unwrap()).await;
    let c = w.company().await;
    let (order, people, _) = w.order(&c, 1).await;
    w.mark_paid(order).await;
    let r = w.resend(&c.hr, order, people[0].id).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert_eq!(
        w.hr_invitation(&c.hr, order, people[0].id).await["resend_available"],
        false
    );
    let by_hr: i64 = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.corporate_invitation WHERE corporate_order_id = $1 AND created_by IS NOT NULL"#,
        order
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(by_hr, 0);
}

// trace: US-1908 AC7 (gagal kirim: dicoba ulang, lalu status gagal kirim untuk HR)
#[tokio::test]
async fn delivery_failures_are_retried_then_marked_send_failed() {
    let w = world().await;
    let c = w.company().await;
    let (order, people, _) = w.order(&c, 2).await;
    w.mark_paid(order).await;
    // Gagal sementara: tetap antre, job dijadwalkan ulang.
    w.sender.fail_with(NoticeError::Temporary);
    w.round().await;
    let p = &people[0];
    assert_eq!(w.invitations_of(order, p.id).await[0].1, "queued");
    assert_eq!(
        w.hr_invitation(&c.hr, order, p.id).await["status"],
        "queued"
    );
    let attempts: Vec<i16> = sqlx::query_scalar!(
        "SELECT attempt_count FROM app.job WHERE job_type = 'corporate_invitation_send' AND status = 'queued' \
           AND payload ->> 'invitation_id' = $1",
        w.invitations_of(order, p.id).await[0].0.to_string(),
    )
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(attempts, vec![1]);

    // Ditolak permanen: langsung gagal kirim; HR dapat mengirim ulang.
    let (order2, people2, _) = w.order(&c, 1).await;
    w.mark_paid(order2).await;
    w.sender.fail_with(NoticeError::Permanent);
    w.round().await;
    let q = &people2[0];
    assert_eq!(w.invitations_of(order2, q.id).await[0].1, "send_failed");
    let inv = w.hr_invitation(&c.hr, order2, q.id).await;
    assert_eq!(inv["status"], "send_failed");
    assert_eq!(inv["resend_available"], true);
    let events = w.events_of(w.invitations_of(order2, q.id).await[0].0).await;
    assert_eq!(
        actions(&events),
        [
            "corporate_invitation_queued",
            "corporate_invitation_send_failed"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_18"],
        Some(&c.client.to_string()),
        &[&q.email, &c.legal_name],
    );
}

/// Jawaban tanpa nilai yang berbeda per permintaan (ID korelasi, waktu).
fn uniform(r: &Resp) -> (u16, Value) {
    let mut v = r.json();
    v["metadata"]["correlation_id"] = Value::Null;
    v["metadata"]["timestamp"] = Value::Null;
    if let Some(o) = v.as_object_mut() {
        o.remove("correlation_id");
    }
    (r.status, v)
}

/// Menandai baris snapshot peserta `p` di pesanan `order` dihapus (`deleted`) atau dianonimkan, seperti pekerja privasi
/// (TD-1840). Email dan nama snapshot sengaja dibiarkan: server sendiri yang wajib tidak memakainya.
async fn remove_snapshot(owner: &PgPool, order: Uuid, p: Uuid, deleted: bool) {
    let sql = if deleted {
        "UPDATE app.corporate_order_participant SET deleted_at = now(), delete_reason = 'Uji hapus' \
         WHERE corporate_order_id = $1 AND corporate_participant_id = $2"
    } else {
        "UPDATE app.corporate_order_participant SET anonymized_at = now() \
         WHERE corporate_order_id = $1 AND corporate_participant_id = $2"
    };
    let n = sqlx::query(sql)
        .bind(order)
        .bind(p)
        .execute(owner)
        .await
        .unwrap()
        .rows_affected();
    assert_eq!(n, 1);
}

/// Jumlah undangan yang dibuat HR (kirim ulang) untuk pesanan `order`.
async fn hr_created(app: &PgPool, order: Uuid) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM app.corporate_invitation WHERE corporate_order_id = $1 AND created_by IS NOT NULL",
    )
    .bind(order)
    .fetch_one(app)
    .await
    .unwrap()
}

// trace: TD-2120, KEPUTUSAN-3106, US-1908 AC1b, KU-03, ADR-028 butir 1. Kirim ulang undangan ke peserta yang baris
// snapshot pesanannya dihapus atau dianonimkan = `404` `3001` dengan isi jawaban sama persis dengan peserta yang tidak
// ada (tanpa petunjuk keberadaan), tanpa undangan baru, job, audit kirim ulang, maupun email. HR perusahaan lain tetap
// `404` `3001`. Dispatcher tidak pernah membuat undangan untuk baris itu, dan undangan yang sudah antre sebelum baris
// dihapus dibatalkan pengirim (`participant_removed`) tanpa email.
#[tokio::test]
async fn resend_to_deleted_or_anonymized_participants_is_not_found_and_sends_nothing() {
    let w = world().await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let c = w.company().await;
    let other = w.company().await;
    let (order, people, _) = w.order(&c, 4).await;
    w.mark_paid(order).await;
    w.round().await;
    let (hapus, anonim, aktif, antre) = (&people[0], &people[1], &people[2], &people[3]);
    for p in &people {
        assert_eq!(w.sender.count_to(&p.email), 1);
    }
    remove_snapshot(&owner, order, hapus.id, true).await;
    remove_snapshot(&owner, order, anonim.id, false).await;

    // Peserta yang tidak ada di pesanan ini: pembanding jawaban seragam.
    let missing = w.resend(&c.hr, order, new_id()).await;
    assert_eq!((missing.status, rc(&missing)), (404, "3001".to_string()));
    for p in [hapus, anonim] {
        let before = w.invitations_of(order, p.id).await;
        let r = w.resend(&c.hr, order, p.id).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".to_string()), "{}", r.body);
        assert_eq!(uniform(&r), uniform(&missing));
        assert!(!r.body.contains(&p.email));
        // HR perusahaan lain juga 404 yang sama.
        let r = w.resend(&other.hr, order, p.id).await;
        assert_eq!((r.status, rc(&r)), (404, "3001".to_string()), "{}", r.body);
        assert_eq!(w.invitations_of(order, p.id).await, before);
        // Undangan lama tidak dibatalkan dan tidak ada audit kirim ulang.
        assert_eq!(
            actions(&w.events_of(before[0].0).await),
            ["corporate_invitation_queued", "corporate_invitation_sent"]
        );
    }
    let r = w.resend(&other.hr, order, aktif.id).await;
    assert_eq!((r.status, rc(&r)), (404, "3001".to_string()), "{}", r.body);
    assert_eq!(hr_created(&w.app, order).await, 0);
    w.round().await;
    assert_eq!(w.sender.count_to(&hapus.email), 1);
    assert_eq!(w.sender.count_to(&anonim.email), 1);
    // Peserta yang masih terdaftar tetap dapat dikirim ulang.
    let r = w.resend(&c.hr, order, aktif.id).await;
    assert_eq!(r.status, 201, "{}", r.body);

    // Undangan antre lalu baris snapshot dihapus sebelum terkirim: pengirim membatalkannya tanpa email.
    let r = w.resend(&c.hr, order, antre.id).await;
    assert_eq!(r.status, 201, "{}", r.body);
    remove_snapshot(&owner, order, antre.id, true).await;
    w.round().await;
    assert_eq!(w.sender.count_to(&antre.email), 1);
    assert_eq!(w.sender.count_to(&aktif.email), 2);
    let invs = w.invitations_of(order, antre.id).await;
    assert_eq!(invs.len(), 2);
    assert_eq!(invs[1].1, "cancelled");
    let events = w.events_of(invs[1].0).await;
    assert_eq!(
        actions(&events),
        [
            "corporate_invitation_resent",
            "corporate_invitation_cancelled"
        ]
    );
    audit_support::assert_corporate_events_clean(
        &events,
        &["e_18"],
        Some(&c.client.to_string()),
        &[&antre.email, &c.legal_name],
    );
    let reason: Option<String> = sqlx::query_scalar(
        "SELECT reason_code FROM app.corporate_invitation_status_event \
         WHERE corporate_invitation_id = $1 AND to_status = 'cancelled'",
    )
    .bind(invs[1].0)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(reason.as_deref(), Some("participant_removed"));

    // Dispatcher: peserta yang dihapus atau dianonimkan sebelum pengiriman awal tidak pernah diundang.
    let (order2, people2, _) = w.order(&c, 3).await;
    remove_snapshot(&owner, order2, people2[0].id, true).await;
    remove_snapshot(&owner, order2, people2[1].id, false).await;
    w.mark_paid(order2).await;
    w.round().await;
    for p in &people2[..2] {
        assert!(w.invitations_of(order2, p.id).await.is_empty());
        assert_eq!(w.sender.count_to(&p.email), 0);
    }
    assert_eq!(w.sender.count_to(&people2[2].email), 1);
}

// trace: TD-2182, KEPUTUSAN-3263, US-1908 AC2, AC3, AC4, AC5, ADR-028 butir 1. Tautan undangan yang sudah terkirim tidak
// berlaku lagi begitu baris snapshot peserta dihapus atau dianonimkan: pratinjau, terima, dan tolak = `409` `3136` dengan
// isi jawaban sama persis dengan token tidak dikenal (tanpa nama perusahaan), tanpa penautan, jawaban, perubahan status,
// maupun audit (juga bukan E-13 gagal email: akun lain mendapat `3136`, bukan `3137`). Kontrol: peserta yang masih
// terdaftar di pesanan yang sama tetap dapat menerima.
#[tokio::test]
async fn invitation_links_of_deleted_or_anonymized_participants_are_invalid() {
    let w = world().await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    let c = w.company().await;
    let (order, people, _) = w.order(&c, 3).await;
    w.mark_paid(order).await;
    w.round().await;
    let (hapus, anonim, aktif) = (&people[0], &people[1], &people[2]);
    let tokens: Vec<String> = [hapus, anonim, aktif]
        .iter()
        .map(|p| w.sender.token_for(&p.email))
        .collect();
    // Akun pasien beremail sama dibuat sebelum baris dihapus: tanpa TD-2182 mereka akan lolos pemeriksaan email.
    let (pt_hapus, pt_anonim, pt_aktif) = (
        w.patient(&hapus.email).await,
        w.patient(&anonim.email).await,
        w.patient(&aktif.email).await,
    );
    remove_snapshot(&owner, order, hapus.id, true).await;
    remove_snapshot(&owner, order, anonim.id, false).await;

    // Pembanding: token berbentuk sah yang tidak dikenal, oleh akun lain (anggaran batas laju terpisah).
    let unknown_raw = format!("{}x", random_hex(21));
    let unknown = &unknown_raw[..43];
    let pembanding = w
        .patient(&format!("pembanding-{}@contoh.co.id", random_hex(4)))
        .await;
    let mut baseline = Vec::new();
    for path in [PREVIEWS, ACCEPTANCES, DECLINES] {
        let r = w.patient_post(&pembanding.sub, path, unknown).await;
        assert_eq!((r.status, rc(&r)), (409, "3136".to_string()), "{path}");
        baseline.push(uniform(&r));
    }

    let stranger = w
        .patient(&format!("lain-{}@contoh.co.id", random_hex(4)))
        .await;
    for (p, pt, t) in [
        (hapus, &pt_hapus, &tokens[0]),
        (anonim, &pt_anonim, &tokens[1]),
    ] {
        let invs = w.invitations_of(order, p.id).await;
        assert_eq!(invs.len(), 1);
        assert_eq!(invs[0].1, "sent");
        for (i, path) in [PREVIEWS, ACCEPTANCES, DECLINES].into_iter().enumerate() {
            let r = w.patient_post(&pt.sub, path, t).await;
            assert_eq!(
                (r.status, rc(&r)),
                (409, "3136".to_string()),
                "{path}: {}",
                r.body
            );
            assert_eq!(uniform(&r), baseline[i], "{path}");
            assert!(!r.body.contains(&c.legal_name));
            assert!(!r.body.contains(&p.email));
        }
        // Akun lain dengan tautan yang sama: tetap 3136 seragam, bukan 3137 + E-13 gagal.
        let r = w.patient_post(&stranger.sub, ACCEPTANCES, t).await;
        assert_eq!(uniform(&r), baseline[1]);
        // Tanpa penautan, jawaban, perubahan status, maupun audit baru.
        assert!(w.responses(invs[0].0).await.is_empty());
        assert_eq!(w.invitations_of(order, p.id).await, invs);
        assert_eq!(
            actions(&w.events_of(invs[0].0).await),
            ["corporate_invitation_queued", "corporate_invitation_sent"]
        );
    }
    for pt in [&pt_hapus, &pt_anonim, &stranger] {
        let linked: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.corporate_invitation_response WHERE account_id = $1",
        )
        .bind(pt.account)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(linked, 0);
    }

    // Kontrol: peserta yang masih terdaftar tetap dapat melihat pratinjau dan menerima.
    let r = w.patient_post(&pt_aktif.sub, PREVIEWS, &tokens[2]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["company_name"], json!(c.legal_name));
    let r = w.patient_post(&pt_aktif.sub, ACCEPTANCES, &tokens[2]).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let inv = w.invitations_of(order, aktif.id).await[0].0;
    assert_eq!(
        w.responses(inv).await,
        vec![("accepted".to_string(), Some(pt_aktif.care_recipient))]
    );
}
