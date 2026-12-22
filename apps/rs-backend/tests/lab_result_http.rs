//! US-901 slice 1 (PDF) dan US-902 (T1; ADR-014, ADR-018, ADR-013, ADR-004, ADR-009): lab rekanan mengirim hasil lab
//! berupa PDF lewat Partner Integration API (slot unggah milik rekanan, validasi isi, kunci idempotensi), koreksi sebagai
//! versi baru beralasan, notifikasi tanpa nilai hasil, dan pasien melihat serta mengunduh PDF hasilnya sendiri dan
//! anggota keluarganya. Proses `api` lengkap (router produksi, Partner Integration API aktif, jam aplikasi tetap)
//! terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role runtime `rs_api`) dan SeaweedFS efemeral
//! (Docker). Pemeriksa PDF pengganti ber-penanda (`StubInspector`, pola `corporate_documents_http`).
//!
//! Negatif (aturan-kerja §1 T1): pesanan rekanan lain, bukan pendaftaran lab, belum dibayar, dibatalkan; kunci sama isi
//! berbeda (`3006`) dan kiriman ulang tanpa versi kedua; isi bukan PDF, PDF berkonten aktif, ukuran berlebih; slot
//! milik rekanan lain; alasan koreksi wajib/dilarang; hasil milik pasien lain dan anggota keluarga akun lain (`404
//! 3001` seragam dengan E-05 hasil gagal); token pasien di API rekanan.
//!
//! Isolasi (DB dipakai bersama secara paralel): data sintetis unik per test, pemeriksaan per objek tanpa hitungan
//! global, tanpa baris `integration_outbox` `pending`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;
mod corporate_documents_support;
mod files;
mod identity_support;
mod valkey_support;

use authz::DenialSink;
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request_json, request_with_body, token};
use corporate_documents_support::{StubInspector, pdf};
use crypto::{Keyring, KeyringConfig, System};
use files::{SeaweedFs, png};
use foundation::{Clock, SystemClock, Uuid, new_id};
use identity_support::TestKek;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::modules::platform::api::{UploadInstruction, UploadMethod};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::SocketAddr;
use std::process::Command;
use std::sync::Arc;
use time::format_description::well_known::Rfc3339;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;

const FILES: &str = "/partner/v1/lab-result-files";
const RESULTS: &str = "/partner/v1/lab-results";
const LIST: &str = "/patient/v1/lab-results";
/// Jadwal sintetis (tahun 2006: jauh dari jadwal test lain; status pesanan ditulis langsung). Jam aplikasi = jam sistem
/// karena URL bertanda tangan object storage diperiksa terhadap waktu nyata.
const SCHEDULED: OffsetDateTime = datetime!(2006-04-03 02:00 UTC);

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn key() -> String {
    format!("uji-hasil-{}", random_hex(8))
}

fn download_path(version_id: &str) -> String {
    format!("/patient/v1/lab-result-versions/{version_id}/download-url")
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    AwaitingPayment,
    CheckedIn,
    Cancelled,
}

struct Partner {
    id: Uuid,
    offer: Uuid,
    bearer: String,
}

struct Patient {
    account: Uuid,
    patient: Uuid,
    owner_recipient: Uuid,
    sub: String,
}

struct Order {
    id: Uuid,
    number: String,
    recipient: Uuid,
}

struct World {
    _sw: SeaweedFs,
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world() -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, std::time::Duration::from_secs(600))
        .await
        .with_pdf_inspector(Arc::new(StubInspector));
    sw.create_other_buckets(&storage).await;
    let storage = Arc::new(storage);
    let app = files::app_pool().await;
    let relay = corporate_documents_support::pool_from("RS_TEST_DB_RELAY_URL", 2).await;
    let keys = TestKeys::generate();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let keyring = Keyring::new(
        TestKek,
        KeyringConfig {
            system: System::RuangSehat,
            cache_ttl: time::Duration::minutes(5),
            cache_capacity: 64,
        },
        Arc::clone(&clock),
    )
    .unwrap();
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock),
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(app.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_partner_api(PartnerApiServices::new(RateBudget {
        per_source: 10_000,
        global: 10_000,
    }))
    .with_lab_results(Arc::new(keyring));
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let denials = DenialSink::start(
        64,
        2,
        Some(Arc::new(AuditDenialRecorder::new(
            app.clone(),
            Arc::new(SystemClock),
        ))),
    )
    .unwrap();
    let router = build_router(state, auth, directory.clone(), directory, denials).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        router
            .serve_with_peer_addr(listener, std::future::pending())
            .await
            .unwrap();
    });
    World {
        _sw: sw,
        addr,
        keys,
        app,
        relay,
    }
}

impl World {
    /// Rekanan aktif berjenis `partner_type` dengan satu layanan dan klien integrasi aktif.
    async fn partner(&self, partner_type: &str) -> Partner {
        let (id, service_type, offer) = (new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, $3, 'Jl. Contoh No. 9', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(id)
        .bind(format!("Lab Hasil Sintetis {}", random_hex(4)))
        .bind(partner_type)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Cek darah lengkap')",
        )
        .bind(service_type)
        .bind(format!("hasil_{}", random_hex(6)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
             VALUES ($1, $2, $3, true)",
        )
        .bind(offer)
        .bind(id)
        .bind(service_type)
        .execute(&self.app)
        .await
        .unwrap();
        let (client, data_key) = (new_id(), new_id());
        let idp = format!("uji-hasil-{}", client.simple());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(data_key)
        .bind(client)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.integration_client (id, partner_id, idp_client_id, webhook_signing_secret_enc, data_key_id, \
                                                 secret_rotated_at, status) \
             VALUES ($1, $2, $3, $4, $5, now(), 'active')",
        )
        .bind(client)
        .bind(id)
        .bind(&idp)
        .bind([vec![1u8], vec![0u8; 60]].concat())
        .bind(data_key)
        .execute(&self.app)
        .await
        .unwrap();
        Partner {
            id,
            offer,
            bearer: common::client_token(&self.keys.integrasi, &idp),
        }
    }

    async fn patient(&self) -> Patient {
        let (account, patient, recipient) = (new_id(), new_id(), new_id());
        let sub = format!("pasien-hasil-{}", random_hex(8));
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
        sqlx::query(
            "INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) \
             VALUES ($1, $2, 'normal', now())",
        )
        .bind(patient)
        .bind(account)
        .execute(&self.app)
        .await
        .unwrap();
        self.recipient(patient, recipient, false).await;
        Patient {
            account,
            patient,
            owner_recipient: recipient,
            sub,
        }
    }

    async fn recipient(&self, patient: Uuid, id: Uuid, family: bool) {
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, NOT $3, CASE WHEN $3 THEN 'child' END, $4, DATE '1990-01-01', 'female')",
        )
        .bind(id)
        .bind(patient)
        .bind(family)
        .bind(if family {
            "Anak Hasil Sintetis"
        } else {
            "Pemilik Hasil Sintetis"
        })
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Anggota keluarga (anak) baru pasien `p`.
    async fn family(&self, p: &Patient) -> Uuid {
        let id = new_id();
        self.recipient(p.patient, id, true).await;
        id
    }

    #[allow(clippy::too_many_arguments)] // satu baris riwayat status lengkap
    async fn event(
        &self,
        order: Uuid,
        kind: &str,
        version: i32,
        from: Option<&str>,
        to: &str,
        actor: &str,
        account: Option<Uuid>,
        partner: Option<Uuid>,
        at: OffsetDateTime,
    ) {
        if to == "confirmed" && from == Some("awaiting_payment") {
            common::patient_order_capture_fixture(order).await;
        }
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
                actor_partner_id, correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(new_id())
        .bind(order)
        .bind(kind)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(actor)
        .bind(account)
        .bind(partner)
        .bind(new_id())
        .bind(at)
        .execute(&self.app)
        .await
        .unwrap();
        if version == 1 {
            sqlx::query("INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)")
                .bind(order)
                .bind(to)
                .execute(&self.app)
                .await
                .unwrap();
        } else {
            sqlx::query(
                "UPDATE app.order_state SET status = $2, version = $3, updated_at = now() \
                  WHERE patient_order_id = $1 AND version = $3 - 1",
            )
            .bind(order)
            .bind(to)
            .bind(version)
            .execute(&self.app)
            .await
            .unwrap();
        }
    }

    /// Pendaftaran berjenis `kind` pasien `p` untuk penerima layanan `recipient` di rekanan `partner`.
    async fn order(
        &self,
        partner: &Partner,
        p: &Patient,
        recipient: Uuid,
        kind: &str,
        fate: Fate,
    ) -> Order {
        let id = new_id();
        let number = format!("RS-060401-{}", random_code(6));
        sqlx::query(
            "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                            partner_id, client_request_id) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(id)
        .bind(p.account)
        .bind(&number)
        .bind(kind)
        .bind(p.patient)
        .bind(recipient)
        .bind(partner.id)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let start = SCHEDULED;
        let booked = start - Duration::days(2);
        self.event(
            id,
            kind,
            1,
            None,
            "awaiting_payment",
            "patient",
            Some(p.account),
            None,
            booked,
        )
        .await;
        sqlx::query(
            "INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
                                          partner_service_external_id, partner_slot_external_id, service_name_snapshot, \
                                          scheduled_start_at, scheduled_end_at, time_zone, check_in_code) \
             VALUES ($1, $2, $3, $4, $5, 'svc-lab', $6, 'Cek darah lengkap', $7, $8, 'Asia/Jakarta', $9)",
        )
        .bind(new_id())
        .bind(id)
        .bind(kind)
        .bind(partner.id)
        .bind(partner.offer)
        .bind(format!("slot-{}", random_hex(4)))
        .bind(start)
        .bind(start + Duration::minutes(30))
        .bind(random_code(8))
        .execute(&self.app)
        .await
        .unwrap();
        let paid = booked + Duration::minutes(5);
        if fate != Fate::AwaitingPayment {
            self.event(
                id,
                kind,
                2,
                Some("awaiting_payment"),
                "confirmed",
                "system",
                None,
                None,
                paid,
            )
            .await;
        }
        match fate {
            Fate::CheckedIn => {
                self.event(
                    id,
                    kind,
                    3,
                    Some("confirmed"),
                    "checked_in",
                    "partner_system",
                    None,
                    Some(partner.id),
                    start,
                )
                .await;
            }
            Fate::Cancelled => {
                self.event(
                    id,
                    kind,
                    3,
                    Some("confirmed"),
                    "cancelled_by_patient",
                    "patient",
                    Some(p.account),
                    None,
                    paid + Duration::hours(1),
                )
                .await;
            }
            Fate::AwaitingPayment => {}
        }
        Order {
            id,
            number,
            recipient,
        }
    }

    async fn partner_post(
        &self,
        bearer: &str,
        path: &str,
        idem: Option<&str>,
        body: &Value,
    ) -> Resp {
        let auth = format!("Authorization: Bearer {bearer}");
        let idem_header = idem.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers: Vec<&str> = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem_header {
            headers.push(h.as_str());
        }
        let bytes = serde_json::to_vec(body).unwrap();
        request_with_body(self.addr, "POST", path, &headers, Some(&bytes)).await
    }

    /// Slot unggah rekanan untuk `declared`/`size`; mengembalikan respons mentah.
    async fn slot(&self, partner: &Partner, declared: &str, size: usize) -> Resp {
        self.partner_post(
            &partner.bearer,
            FILES,
            None,
            &json!({"content_type": declared, "size_bytes": size}),
        )
        .await
    }

    /// Slot rekanan + unggah `bytes` (dinyatakan PDF); mengembalikan ID slot.
    async fn uploaded(&self, partner: &Partner, bytes: &[u8]) -> String {
        let r = self.slot(partner, "application/pdf", bytes.len()).await;
        assert_eq!(r.status, 201, "{}", r.body);
        let d = &r.json()["data"];
        assert_eq!(d["method"], "post");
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
        assert!(
            (200..300).contains(&files::upload(&instruction, bytes)),
            "unggah ke object storage gagal"
        );
        d["upload_slot_id"].as_str().unwrap().to_string()
    }

    async fn send(&self, partner: &Partner, idem: &str, body: &Value) -> Resp {
        self.partner_post(&partner.bearer, RESULTS, Some(idem), body)
            .await
    }

    fn patient_token(&self, p: &Patient) -> String {
        token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &p.sub)
    }

    async fn list(&self, p: &Patient) -> Resp {
        common::request(
            self.addr,
            "GET",
            LIST,
            &[&format!("Authorization: Bearer {}", self.patient_token(p))],
        )
        .await
    }

    async fn download(&self, p: &Patient, version_id: &str) -> Resp {
        request_json(
            self.addr,
            "POST",
            &download_path(version_id),
            &[&format!("Authorization: Bearer {}", self.patient_token(p))],
            &json!({}),
        )
        .await
    }

    /// `(id, latest version)` hasil lab pesanan `order` (sintetis unik per test).
    async fn results_of(&self, order: Uuid) -> Vec<(Uuid, i32)> {
        sqlx::query_as(
            "SELECT r.id, max(v.version) FROM app.lab_result r JOIN app.lab_result_version v ON v.lab_result_id = r.id \
              WHERE r.patient_order_id = $1 GROUP BY r.id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn events(&self, object: Uuid, action: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 ORDER BY occurred_at, id",
        )
        .bind(object.to_string())
        .bind(action)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Notifikasi di dalam aplikasi untuk hasil `result`: `(akun penerima, event_type)` urut waktu.
    async fn notices(&self, result: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type FROM app.in_app_notification \
              WHERE target_id = $1 ORDER BY created_at, id",
        )
        .bind(result)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }
}

fn result_body(order: &Order, external: &str, slot: &str, reason: Option<&str>) -> Value {
    let mut b = json!({"order_number": order.number, "external_result_id": external, "upload_slot_id": slot});
    if let Some(r) = reason {
        b["correction_reason"] = json!(r);
    }
    b
}

/// Mengambil isi URL unduh lewat curl.
fn fetch(url: &str) -> Vec<u8> {
    let out = Command::new("curl")
        .args(["-s", "-f", url])
        .output()
        .unwrap();
    assert!(out.status.success(), "unduh URL gagal");
    out.stdout
}

// trace: US-901 AC1, AC3; US-902 AC1; ADR-014 butir 2-4; ADR-018 butir 2, 3, 6; ADR-004; ADR-009 (E-06, E-12, E-05);
// AB-73 (notifikasi tanpa nilai hasil)
#[tokio::test]
async fn lab_partner_delivers_and_corrects_a_pdf_and_the_patient_downloads_it() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let p = w.patient().await;
    let child = w.family(&p).await;
    let own = w
        .order(
            &lab,
            &p,
            p.owner_recipient,
            "lab_registration",
            Fate::CheckedIn,
        )
        .await;
    let kid = w
        .order(&lab, &p, child, "lab_registration", Fate::CheckedIn)
        .await;

    // Hasil baru pemilik akun.
    let v1 = pdf("hasil-lab-sintetis-v1");
    let slot = w.uploaded(&lab, &v1).await;
    common::assert_sukses("POST", "/partner/v1/lab-result-files");
    let k1 = key();
    let body1 = result_body(&own, "HSL-0001", &slot, None);
    let r = w.send(&lab, &k1, &body1).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("POST", "/partner/v1/lab-results");
    let d = r.json()["data"].clone();
    assert_eq!(d["order_number"], own.number.as_str());
    assert_eq!(d["external_result_id"], "HSL-0001");
    assert_eq!(d["version"], 1);
    assert!(
        OffsetDateTime::parse(d["received_at"].as_str().unwrap(), &Rfc3339).is_ok(),
        "{d}"
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));

    // Kiriman ulang kunci dan isi sama: jawaban sama tanpa versi kedua; isi berbeda: 3006.
    let again = w.send(&lab, &k1, &body1).await;
    assert_eq!(
        (again.status, again.json()["data"].clone()),
        (200, d.clone()),
        "{}",
        again.body
    );
    let other_slot = w.uploaded(&lab, &pdf("lain")).await;
    let r = w
        .send(&lab, &k1, &result_body(&own, "HSL-0001", &other_slot, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3006"), "{}", r.body);
    let results = w.results_of(own.id).await;
    assert_eq!(results.len(), 1);
    let (result_id, latest) = results[0];
    assert_eq!(latest, 1);

    // Berkas: bucket klinis, pemilik = akun pemilik pesanan, wadah hasil lab, tanpa aktor akun.
    let (bucket, owner, container_type, container_id, created_by): (
        String,
        Option<Uuid>,
        Option<String>,
        Option<Uuid>,
        Option<Uuid>,
    ) = sqlx::query_as(
        "SELECT f.bucket, f.owner_account_id, f.container_type, f.container_id, f.created_by \
               FROM app.lab_result_version v JOIN app.stored_file f ON f.id = v.pdf_file_id \
              WHERE v.lab_result_id = $1 AND v.version = 1",
    )
    .bind(result_id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(bucket, "clinical");
    assert_eq!(owner, Some(p.account));
    assert_eq!(container_type.as_deref(), Some("lab_result"));
    assert_eq!(container_id, Some(result_id));
    assert_eq!(created_by, None);

    // Koreksi: kunci baru, slot baru, alasan wajib → versi 2; versi 1 tetap ada.
    let v2 = pdf("hasil-lab-sintetis-v2");
    let slot2 = w.uploaded(&lab, &v2).await;
    let r = w
        .send(
            &lab,
            &key(),
            &result_body(&own, "HSL-0001", &slot2, Some("Koreksi satuan hemoglobin")),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 2);
    assert_eq!(w.results_of(own.id).await, vec![(result_id, 2)]);
    let reason_enc: Vec<u8> = sqlx::query_scalar(
        "SELECT correction_reason_enc FROM app.lab_result_version WHERE lab_result_id = $1 AND version = 2",
    )
    .bind(result_id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(
        !reason_enc.windows(7).any(|x| x == b"Koreksi"),
        "alasan koreksi tersimpan terenkripsi"
    );

    // Hasil anak (anggota keluarga).
    let slot3 = w.uploaded(&lab, &pdf("hasil-anak")).await;
    let r = w
        .send(&lab, &key(), &result_body(&kid, "HSL-0002", &slot3, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (kid_result, _) = w.results_of(kid.id).await[0];

    // Audit E-06 per versi: aktor sistem rekanan, subjek penerima layanan, tanpa nilai/isi.
    let received = w.events(result_id, "lab_result_received").await;
    assert_eq!(received.len(), 1, "{received:?}");
    audit_support::assert_event_complete(&received[0], "e_06");
    assert_eq!(
        received[0]["actor_type"], "partner_system",
        "{}",
        received[0]
    );
    assert_eq!(received[0]["tenant_id"], lab.id.to_string());
    let corrected = w.events(result_id, "lab_result_corrected").await;
    assert_eq!(corrected.len(), 1, "{corrected:?}");
    audit_support::assert_event_complete(&corrected[0], "e_06");
    for e in received.iter().chain(&corrected) {
        let s = e.to_string();
        assert!(s.contains(&own.recipient.to_string()), "{s}");
        assert!(
            !s.contains("hemoglobin") && !s.contains("hasil-lab-sintetis"),
            "{s}"
        );
    }

    // Notifikasi ke akun pemilik pesanan: tersedia lalu dikoreksi; hasil anak juga ke pemilik akun.
    let n = w.notices(result_id).await;
    assert_eq!(
        n,
        vec![
            (p.account, "lab_result_available".to_string()),
            (p.account, "lab_result_corrected".to_string()),
        ]
    );
    assert_eq!(
        w.notices(kid_result).await,
        vec![(p.account, "lab_result_available".to_string())]
    );

    // Daftar pasien: dua hasil (dirinya dan anak); versi lama ditandai sudah dikoreksi.
    let r = w.list(&p).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/lab-results");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 2, "{items:?}");
    let mine = items
        .iter()
        .find(|i| i["id"] == result_id.to_string())
        .unwrap();
    assert_eq!(mine["order_number"], own.number.as_str());
    assert_eq!(mine["care_recipient_id"], p.owner_recipient.to_string());
    let versions = mine["versions"].as_array().unwrap();
    assert_eq!(
        versions
            .iter()
            .map(|v| (
                v["version"].as_i64().unwrap(),
                v["corrected"].as_bool().unwrap()
            ))
            .collect::<Vec<_>>(),
        vec![(2, false), (1, true)]
    );
    let kid_item = items
        .iter()
        .find(|i| i["id"] == kid_result.to_string())
        .unwrap();
    assert_eq!(kid_item["care_recipient_name"], "Anak Hasil Sintetis");

    // Unduh versi terbaru: E-12 dicatat, URL berumur pendek, isi = PDF versi 2 apa adanya.
    let latest_id = versions[0]["id"].as_str().unwrap().to_string();
    let r = w.download(&p, &latest_id).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/patient/v1/lab-result-versions/{version_id}/download-url",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let dd = r.json()["data"].clone();
    assert_eq!(dd["mime_type"], "application/pdf");
    assert_eq!(dd["size_bytes"].as_u64(), Some(v2.len() as u64));
    assert_eq!(fetch(dd["url"].as_str().unwrap()), v2);
    let downloads = w.events(result_id, "lab_result_downloaded").await;
    assert_eq!(downloads.len(), 1, "{downloads:?}");
    audit_support::assert_event_complete(&downloads[0], "e_12");
    assert!(
        downloads[0]
            .to_string()
            .contains(&p.owner_recipient.to_string())
    );
    assert!(!downloads[0].to_string().contains("X-Amz-Signature"));

    // Unduh hasil anak: E-12 dan E-05 (pemilik akun membuka data klinis anggota keluarga).
    let kid_version = kid_item["versions"][0]["id"].as_str().unwrap().to_string();
    let r = w.download(&p, &kid_version).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(w.events(kid_result, "lab_result_downloaded").await.len(), 1);
    let opened = w.events(kid_result, "access").await;
    assert_eq!(opened.len(), 1, "{opened:?}");
    audit_support::assert_event_complete(&opened[0], "e_05");
}

// trace: US-901 AC1 (hanya pendaftaran lab rekanan pengirim, status yang menerima hasil); ADR-014 butir 3, 4;
// ADR-018 butir 2, 6 (jenis dari isi, ukuran, konten aktif); NFR-SEC-08
#[tokio::test]
async fn partner_lab_result_rejections_leave_no_result() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let other_lab = w.partner("lab").await;
    let clinic = w.partner("clinic").await;
    let p = w.patient().await;
    let own = w
        .order(
            &lab,
            &p,
            p.owner_recipient,
            "lab_registration",
            Fate::CheckedIn,
        )
        .await;
    let unpaid = w
        .order(
            &lab,
            &p,
            p.owner_recipient,
            "lab_registration",
            Fate::AwaitingPayment,
        )
        .await;
    let cancelled = w
        .order(
            &lab,
            &p,
            p.owner_recipient,
            "lab_registration",
            Fate::Cancelled,
        )
        .await;
    let clinic_order = w
        .order(
            &clinic,
            &p,
            p.owner_recipient,
            "clinic_registration",
            Fate::CheckedIn,
        )
        .await;

    // Pesanan rekanan lain dan bukan pendaftaran lab: 422 field order_number, jawaban sama.
    let slot = w.uploaded(&other_lab, &pdf("rekanan-lain")).await;
    let r = w
        .send(&other_lab, &key(), &result_body(&own, "HSL-1", &slot, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "order_number",
        "{}",
        r.body
    );
    let slot = w.uploaded(&clinic, &pdf("klinik")).await;
    let r = w
        .send(
            &clinic,
            &key(),
            &result_body(&clinic_order, "HSL-1", &slot, None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "order_number",
        "{}",
        r.body
    );

    // Belum dibayar dan dibatalkan: 409 3225.
    for o in [&unpaid, &cancelled] {
        let slot = w.uploaded(&lab, &pdf("belum")).await;
        let r = w
            .send(&lab, &key(), &result_body(o, "HSL-1", &slot, None))
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3225"), "{}", r.body);
        assert!(w.results_of(o.id).await.is_empty());
    }

    // Slot milik rekanan lain: 422 field upload_slot_id.
    let foreign = w.uploaded(&other_lab, &pdf("slot-lain")).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &foreign, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "upload_slot_id",
        "{}",
        r.body
    );

    // Isi bukan PDF walau dinyatakan PDF, dan PDF berkonten aktif: 415, slot tidak dapat dipakai lagi.
    let fake = w.uploaded(&lab, &png(16, 16)).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &fake, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (415, "1004"), "{}", r.body);
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &fake, None))
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    let active = w.uploaded(&lab, &pdf("/JavaScript (app.alert(1))")).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &active, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (415, "1004"), "{}", r.body);

    // Jenis dan ukuran yang dinyatakan saat slot.
    let r = w.slot(&lab, "image/png", 100).await;
    assert_eq!((r.status, rc(&r).as_str()), (415, "1004"), "{}", r.body);
    let r = w.slot(&lab, "application/pdf", 10_485_761).await;
    assert_eq!((r.status, rc(&r).as_str()), (413, "1005"), "{}", r.body);
    common::assert_gagal("POST", "/partner/v1/lab-result-files");

    // Berkas di slot lebih besar dari batas (slot dinyatakan kecil): lihat platform_files_upload untuk HEAD; di sini
    // cukup bentuk alasan koreksi.
    let slot = w.uploaded(&lab, &pdf("alasan-dilarang")).await;
    let r = w
        .send(
            &lab,
            &key(),
            &result_body(&own, "HSL-1", &slot, Some("bukan koreksi")),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "correction_reason",
        "{}",
        r.body
    );
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let slot = w.uploaded(&lab, &pdf("tanpa-alasan")).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-1", &slot, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "correction_reason",
        "{}",
        r.body
    );
    assert_eq!(w.results_of(own.id).await.len(), 1);
    common::assert_gagal("POST", "/partner/v1/lab-results");

    // Tanpa Idempotency-Key: 400; token pasien di API rekanan: 401.
    let r = w
        .partner_post(
            &lab.bearer,
            RESULTS,
            None,
            &result_body(&own, "HSL-9", &slot, None),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"), "{}", r.body);
    let r = w
        .partner_post(
            &w.patient_token(&p),
            RESULTS,
            Some(&key()),
            &result_body(&own, "HSL-9", &slot, None),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
}

// trace: US-902 AC2 (hasil pasien lain tidak dapat diakses); KU-03 (404 seragam); ADR-012; PRD §7.1 E-05 hasil gagal
#[tokio::test]
async fn patient_cannot_see_or_download_results_of_another_account() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let a = w.patient().await;
    let a_child = w.family(&a).await;
    let b = w.patient().await;
    let a_order = w
        .order(&lab, &a, a_child, "lab_registration", Fate::CheckedIn)
        .await;
    let slot = w.uploaded(&lab, &pdf("milik-a")).await;
    let r = w
        .send(&lab, &key(), &result_body(&a_order, "HSL-A", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result_id, _) = w.results_of(a_order.id).await[0];
    let version_id: Uuid =
        sqlx::query_scalar("SELECT id FROM app.lab_result_version WHERE lab_result_id = $1")
            .bind(result_id)
            .fetch_one(&w.app)
            .await
            .unwrap();

    // Akun lain: daftar kosong; unduh hasil anggota keluarga akun A = 404 sama dengan versi yang tidak ada.
    let r = w.list(&b).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["items"], json!([]));
    let foreign = w.download(&b, &version_id.to_string()).await;
    let unknown = w.download(&b, &new_id().to_string()).await;
    let malformed = w.download(&b, "bukan-uuid").await;
    for r in [&foreign, &unknown, &malformed] {
        assert_eq!((r.status, rc(r).as_str()), (404, "3001"), "{}", r.body);
        assert_eq!(r.json()["data"], json!({}), "{}", r.body);
    }
    assert_eq!(foreign.json()["metadata"], unknown.json()["metadata"]);
    common::assert_gagal(
        "POST",
        "/patient/v1/lab-result-versions/{version_id}/download-url",
    );

    // Tanpa sesi: 401 (bukan daftar kosong).
    let r = common::request(w.addr, "GET", LIST, &[]).await;
    assert_eq!(r.status, 401, "{}", r.body);
    common::assert_gagal("GET", "/patient/v1/lab-results");
    assert!(
        w.events(result_id, "lab_result_downloaded")
            .await
            .is_empty()
    );

    // Percobaan atas hasil yang ada dicatat E-05 hasil gagal dengan subjek anggota keluarga akun A.
    let mut denied = Vec::new();
    for _ in 0..50 {
        denied = sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
              WHERE payload ->> 'object_id' = $1 AND payload ->> 'event_code' = 'e_05'",
        )
        .bind(result_id.to_string())
        .fetch_all(&w.relay)
        .await
        .unwrap();
        if !denied.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(denied.len(), 1, "{denied:?}");
    audit_support::assert_event_complete(&denied[0], "e_05");
    let s: Value = denied[0].clone();
    assert!(s.to_string().contains(&a_child.to_string()), "{s}");
    assert_eq!(s["outcome"], "failure", "{s}");
}
