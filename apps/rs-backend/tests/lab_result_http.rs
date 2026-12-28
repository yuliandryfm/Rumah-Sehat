//! US-901 slice 1 (PDF) dan US-902 (T1; ADR-014, ADR-018, ADR-013, ADR-004, ADR-009): lab rekanan mengirim hasil lab
//! berupa PDF lewat Partner Integration API (slot unggah milik rekanan, validasi isi, kunci idempotensi), koreksi sebagai
//! versi baru beralasan, notifikasi tanpa nilai hasil, dan pasien melihat serta mengunduh PDF hasilnya sendiri dan
//! anggota keluarganya. TD-1100: hasil berupa nilai terstruktur `tests[]` (dengan atau tanpa PDF), terenkripsi, dan
//! dibuka pasien per versi (E-05 untuk anggota keluarga). Proses `api` lengkap (router produksi, Partner Integration API aktif, jam aplikasi tetap)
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
use crypto::{
    Container, CryptoError, DataKey, DataKeyFuture, DataKeyRecord, DataKeyring, Keyring,
    KeyringConfig, NewDataKey, System,
};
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
use std::sync::atomic::{AtomicUsize, Ordering};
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
    /// Terbayar ("Terkonfirmasi"), check-in belum dicatat.
    Confirmed,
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
    kms: Arc<FlakyKeyring>,
}

/// Keyring test yang dapat dibuat gagal sementara (`KmsUnavailable`) untuk `fail_next` panggilan berikutnya, seperti
/// OpenBao yang tidak dapat dihubungi (TD-1108).
struct FlakyKeyring {
    inner: Keyring<TestKek>,
    fail_next: AtomicUsize,
}

impl FlakyKeyring {
    fn fails(&self) -> bool {
        self.fail_next
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
    }
}

impl DataKeyring for FlakyKeyring {
    fn create_data_key(&self, container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        if self.fails() {
            return Box::pin(async { Err(CryptoError::KmsUnavailable) });
        }
        DataKeyring::create_data_key(&self.inner, container)
    }

    fn open_data_key<'a>(
        &'a self,
        record: &'a DataKeyRecord,
        expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        if self.fails() {
            return Box::pin(async { Err(CryptoError::KmsUnavailable) });
        }
        DataKeyring::open_data_key(&self.inner, record, expected)
    }
}

async fn world() -> World {
    world_on(files::app_pool().await).await
}

/// Seperti [`world`], dengan pool proses `api` milik pemanggil (mis. ditandai `application_name` untuk titik tahan
/// test balapan, TD-1660).
async fn world_on(app: PgPool) -> World {
    let sw = SeaweedFs::start().await;
    let storage = sw
        .file_storage(UploadMethod::Post, std::time::Duration::from_secs(600))
        .await
        .with_pdf_inspector(Arc::new(StubInspector));
    sw.create_other_buckets(&storage).await;
    let storage = Arc::new(storage);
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
    let kms = Arc::new(FlakyKeyring {
        inner: keyring,
        fail_next: AtomicUsize::new(0),
    });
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
    .with_lab_results(Arc::clone(&kms) as Arc<dyn DataKeyring>);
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
        kms,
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
            Fate::AwaitingPayment | Fate::Confirmed => {}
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
        self.list_query(p, "").await
    }

    /// Daftar hasil dengan query `q` (tanpa `?`, kosong = tanpa query).
    async fn list_query(&self, p: &Patient, q: &str) -> Resp {
        let path = if q.is_empty() {
            LIST.to_string()
        } else {
            format!("{LIST}?{q}")
        };
        common::request(
            self.addr,
            "GET",
            &path,
            &[&format!("Authorization: Bearer {}", self.patient_token(p))],
        )
        .await
    }

    /// `(sanitized_object_key, consumed_at terisi)` slot unggah `slot`.
    async fn slot_state(&self, slot: &str) -> (Option<String>, bool) {
        sqlx::query_as(
            "SELECT sanitized_object_key, consumed_at IS NOT NULL FROM app.upload_slot WHERE id = $1::uuid",
        )
        .bind(slot)
        .fetch_one(&self.app)
        .await
        .unwrap()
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

    // Belum dibayar dan dibatalkan (setelah dibayar): 409 3225 (KEPUTUSAN-2800, TD-1720).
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

// trace: TD-1721, KEPUTUSAN-2801 (keputusan owner 2026-12-24, menggantikan KEPUTUSAN-2185): hasil lab anggota keluarga
// yang sudah dihapus tetap tampil (hanya baca) dan dapat diunduh pemilik akun, tetap dengan E-12 + E-05; akun lain
// tetap 404 3001 dengan E-05 hasil gagal. US-902 AC1, AC2; US-109 AC3, AC4; KU-03
#[tokio::test]
async fn results_of_a_deleted_family_member_stay_readable_by_the_account_owner() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let a = w.patient().await;
    let b = w.patient().await;
    let gone = w.family(&a).await;
    let o = w
        .order(&lab, &a, gone, "lab_registration", Fate::CheckedIn)
        .await;
    let slot = w.uploaded(&lab, &pdf("anggota-dihapus")).await;
    let r = w
        .send(&lab, &key(), &result_body(&o, "HSL-G1", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result_id, _) = w.results_of(o.id).await[0];
    sqlx::query(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(gone)
    .execute(&w.app)
    .await
    .unwrap();

    // Daftar pemilik akun: hasil tetap tampil dengan nama anggota keluarga.
    let r = w.list(&a).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["id"], result_id.to_string());
    assert_eq!(items[0]["care_recipient_id"], gone.to_string());
    assert_eq!(items[0]["care_recipient_name"], "Anak Hasil Sintetis");
    let version = items[0]["versions"][0]["id"].as_str().unwrap().to_string();

    // Unduh: 200 dengan isi PDF apa adanya; E-12 dan E-05 (membuka data klinis anggota keluarga) tercatat.
    let r = w.download(&a, &version).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        fetch(r.json()["data"]["url"].as_str().unwrap()),
        pdf("anggota-dihapus")
    );
    let downloads = w.events(result_id, "lab_result_downloaded").await;
    assert_eq!(downloads.len(), 1, "{downloads:?}");
    audit_support::assert_event_complete(&downloads[0], "e_12");
    assert!(downloads[0].to_string().contains(&gone.to_string()));
    let opened = w.events(result_id, "access").await;
    assert_eq!(opened.len(), 1, "{opened:?}");
    audit_support::assert_event_complete(&opened[0], "e_05");
    assert_eq!(opened[0]["outcome"], "success", "{}", opened[0]);

    // Akun lain: daftar tanpa hasil ini dan unduh 404 3001 seragam, tanpa E-12 tambahan.
    let r = w.list(&b).await;
    assert_eq!(r.json()["data"]["items"], json!([]), "{}", r.body);
    let r = w.download(&b, &version).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    assert_eq!(w.events(result_id, "lab_result_downloaded").await.len(), 1);
}

// trace: TD-1641 (US-310 AC3, US-109 AC3; KEPUTUSAN-2722, KEPUTUSAN-2801): anggota keluarga yang sudah dihapus dan
// hanya punya hasil lab (tanpa riwayat konsultasi) tetap menjadi pilihan "Tampilkan untuk" dengan `is_deleted: true`;
// anggota terhapus tanpa riwayat tidak ikut; akun lain tidak melihatnya (KU-03)
#[tokio::test]
async fn deleted_family_member_with_a_lab_result_stays_in_history_recipients() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let a = w.patient().await;
    let b = w.patient().await;
    let gone = w.family(&a).await;
    let idle = w.family(&a).await;
    let o = w
        .order(&lab, &a, gone, "lab_registration", Fate::CheckedIn)
        .await;
    let slot = w.uploaded(&lab, &pdf("riwayat-penerima")).await;
    let r = w
        .send(&lab, &key(), &result_body(&o, "HSL-HR1", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    for id in [gone, idle] {
        sqlx::query(
            "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
        )
        .bind(id)
        .execute(&w.app)
        .await
        .unwrap();
    }

    let bearer = format!("Authorization: Bearer {}", w.patient_token(&a));
    let r = common::request(w.addr, "GET", "/patient/v1/history-recipients", &[&bearer]).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    let summary: Vec<(String, bool, bool)> = items
        .iter()
        .map(|i| {
            (
                i["care_recipient_id"].as_str().unwrap().to_string(),
                i["is_account_owner"].as_bool().unwrap(),
                i["is_deleted"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        summary,
        vec![
            (a.owner_recipient.to_string(), true, false),
            (gone.to_string(), false, true),
        ],
        "{}",
        r.body
    );
    let deleted = &items[1];
    assert_eq!(deleted["full_name"], "Anak Hasil Sintetis");
    assert_eq!(deleted["relationship"], "child");
    assert!(!r.body.contains(&idle.to_string()), "{}", r.body);

    // Akun lain tidak pernah melihat anggota keluarga akun ini.
    let other = format!("Authorization: Bearer {}", w.patient_token(&b));
    let r = common::request(w.addr, "GET", "/patient/v1/history-recipients", &[&other]).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(!r.body.contains(&gone.to_string()), "{}", r.body);
}

// trace: TD-1108 (US-901; ADR-014 butir 4 "kirim ulang dengan kunci yang sama"; ADR-018 butir 2): gagal sementara
// (layanan kunci tidak tersedia) sesudah slot divalidasi tidak menghabiskan slot; kiriman ulang dengan kunci dan slot
// yang sama berhasil dan isi PDF tetap utuh. Layanan kunci tidak dipanggil untuk slot yang tidak dapat dipakai.
#[tokio::test]
async fn a_transient_failure_does_not_burn_the_upload_slot() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let other_lab = w.partner("lab").await;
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

    // Slot milik rekanan lain: 422 tanpa memanggil layanan kunci (kegagalan yang disiapkan tidak terpakai).
    w.kms.fail_next.store(1, Ordering::SeqCst);
    let foreign = w.uploaded(&other_lab, &pdf("slot-lain")).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-T", &foreign, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(w.kms.fail_next.load(Ordering::SeqCst), 1);

    // Hasil baru: layanan kunci gagal sesudah slot divalidasi = 503; klaim dilepas, slot belum dipakai.
    let v1 = pdf("hasil-sementara-v1");
    let slot = w.uploaded(&lab, &v1).await;
    let k1 = key();
    let body1 = result_body(&own, "HSL-T", &slot, None);
    let r = w.send(&lab, &k1, &body1).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert_eq!(w.kms.fail_next.load(Ordering::SeqCst), 0);
    assert!(w.results_of(own.id).await.is_empty());
    assert_eq!(w.slot_state(&slot).await, (None, false));

    // Kirim ulang kunci dan slot sama: berhasil sekali, lalu kiriman ulang berikutnya = jawaban tersimpan.
    let r = w.send(&lab, &k1, &body1).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 1);
    let again = w.send(&lab, &k1, &body1).await;
    assert_eq!(again.json()["data"], r.json()["data"], "{}", again.body);
    let (result_id, _) = w.results_of(own.id).await[0];
    let (_, consumed) = w.slot_state(&slot).await;
    assert!(consumed);

    // Koreksi: membuka DEK wadah gagal = 503; kirim ulang kunci dan slot sama = versi 2.
    let v2 = pdf("hasil-sementara-v2");
    let slot2 = w.uploaded(&lab, &v2).await;
    let k2 = key();
    let body2 = result_body(&own, "HSL-T", &slot2, Some("Koreksi nilai rujukan"));
    w.kms.fail_next.store(1, Ordering::SeqCst);
    let r = w.send(&lab, &k2, &body2).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert_eq!(w.results_of(own.id).await, vec![(result_id, 1)]);
    let r = w.send(&lab, &k2, &body2).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 2);
    assert_eq!(w.results_of(own.id).await, vec![(result_id, 2)]);

    // Isi berkas yang dicatat sesudah dilepas dan divalidasi ulang = PDF yang diunggah, apa adanya.
    let items = w.list(&p).await.json()["data"]["items"].clone();
    let versions = items[0]["versions"].as_array().unwrap().clone();
    assert_eq!(versions.len(), 2);
    for (v, expected) in versions.iter().zip([&v2, &v1]) {
        let r = w.download(&p, v["id"].as_str().unwrap()).await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert_eq!(&fetch(r.json()["data"]["url"].as_str().unwrap()), expected);
    }
}

// trace: TD-1720, KEPUTUSAN-2800 (keputusan owner 2026-12-24, menggantikan batas KEPUTUSAN-2181): pendaftaran lab
// yang sudah dibayar ("Terkonfirmasi") menerima hasil walau check-in belum dicatat; status pendaftaran tidak berubah;
// pasien melihat hasilnya. US-901 AC1, US-902 AC1
#[tokio::test]
async fn a_paid_registration_without_check_in_accepts_a_result() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let p = w.patient().await;
    let paid = w
        .order(
            &lab,
            &p,
            p.owner_recipient,
            "lab_registration",
            Fate::Confirmed,
        )
        .await;
    let slot = w.uploaded(&lab, &pdf("terbayar-belum-check-in")).await;
    let r = w
        .send(&lab, &key(), &result_body(&paid, "HSL-K1", &slot, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 1, "{}", r.body);
    assert_eq!(w.results_of(paid.id).await.len(), 1);
    let status: String =
        sqlx::query_scalar("SELECT status FROM app.order_state WHERE patient_order_id = $1")
            .bind(paid.id)
            .fetch_one(&w.app)
            .await
            .unwrap();
    assert_eq!(
        status, "confirmed",
        "hasil lab tidak mengubah status pendaftaran"
    );
    let items = w.list(&p).await.json()["data"]["items"].clone();
    assert_eq!(items.as_array().map(Vec::len), Some(1), "{items}");
}

// trace: TD-1108, TD-1483 (pesan identik bersamaan: yang kalah mendapat jawaban tersimpan atau 503 "kirim ulang", bukan
// 422 "minta slot baru" maupun 422 `correction_reason`); ADR-014 butir 4
#[tokio::test]
async fn a_slot_in_use_by_another_request_is_retryable_not_unknown() {
    let w = world().await;
    let lab = w.partner("lab").await;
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

    // Slot sedang divalidasi permintaan lain (klaim dipegang): 503 tanpa hasil; setelah klaim lepas, kunci sama berhasil.
    let slot = w.uploaded(&lab, &pdf("sedang-diproses")).await;
    sqlx::query(
        "UPDATE app.upload_slot SET sanitized_object_key = 'files/' || gen_random_uuid() WHERE id = $1::uuid",
    )
    .bind(&slot)
    .execute(&w.app)
    .await
    .unwrap();
    let k = key();
    let body = result_body(&own, "HSL-C1", &slot, None);
    let r = w.send(&lab, &k, &body).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert!(w.results_of(own.id).await.is_empty());
    sqlx::query("UPDATE app.upload_slot SET sanitized_object_key = NULL WHERE id = $1::uuid")
        .bind(&slot)
        .execute(&w.app)
        .await
        .unwrap();
    let r = w.send(&lab, &k, &body).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    // Slot yang sudah dipakai pesan lain (kunci berbeda): tetap 422 upload_slot_id.
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-C9", &slot, None))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(r.json()["metadata"]["errors"][0]["field"], "upload_slot_id");

    // Kiriman identik bersamaan (TD-1483: termasuk yang kalah sesudah pemeriksaan kunci awal tetapi sebelum pemeriksaan
    // versi; TD-2022: termasuk yang kalah saat validasi slot ketika pemenang commit di antara pemeriksaan slot dan kunci):
    // satu versi saja; masing-masing 200 (sama) atau 503 yang lalu berhasil dikirim ulang, tidak pernah 422. Beberapa
    // putaran supaya urutan yang kalah ikut teruji (jendela TD-2022 sempit: dua kueri berurutan). Urutan kalah di klaim
    // slot diuji deterministik di `the_losing_slot_claim_gets_503_then_the_stored_answer` (TD-2363); urutan kalah sesudah
    // pemeriksaan kunci awal (TD-1483) di `the_message_losing_after_the_key_check_gets_the_stored_answer` (TD-1660).
    for round in 0..12 {
        let slot = w.uploaded(&lab, &pdf(&format!("bersamaan-{round}"))).await;
        let k = key();
        let ext = format!("HSL-C2-{round}");
        let body = result_body(&own, &ext, &slot, None);
        let (a, b, c, d) = tokio::join!(
            w.send(&lab, &k, &body),
            w.send(&lab, &k, &body),
            w.send(&lab, &k, &body),
            w.send(&lab, &k, &body)
        );
        let mut data = Vec::new();
        for r in [&a, &b, &c, &d] {
            match r.status {
                200 => data.push(r.json()["data"].clone()),
                503 => {
                    let again = w.send(&lab, &k, &body).await;
                    assert_eq!(again.status, 200, "{}", again.body);
                    data.push(again.json()["data"].clone());
                }
                _ => panic!("kiriman bersamaan putaran {round}: {} {}", r.status, r.body),
            }
        }
        assert!(data.iter().all(|x| *x == data[0]), "{data:?}");
        assert_eq!(data[0]["version"], 1);
        let versions: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.lab_result_version v JOIN app.lab_result r ON r.id = v.lab_result_id \
              WHERE r.patient_order_id = $1 AND r.external_result_id = $2",
        )
        .bind(own.id)
        .bind(&ext)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(versions, 1);
    }
}

/// Teks pernyataan klaim slot (`platform::repo::claim_slot`) di `pg_stat_activity`.
const CLAIM_SQL: &str = "UPDATE app.upload_slot SET sanitized_object_key = $3 WHERE%";
/// Batas tunggu satu titik sinkronisasi (deterministik: gagal jelas, bukan menggantung).
const LOCK_WAIT_POLLS: usize = 600;

/// Menunggu sampai `want` backend sedang menunggu kunci di pernyataan klaim slot karena `holder` (langsung, atau
/// karena backend klaim lain yang menunggu `holder`: penunggu kedua mengantre di kunci baris milik penunggu pertama).
async fn wait_claims_blocked_by(locks: &PgPool, holder: i32, want: i64) {
    for _ in 0..LOCK_WAIT_POLLS {
        let n: i64 = sqlx::query_scalar(
            "WITH first AS (SELECT pid FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))) \
             SELECT count(*) FROM pg_stat_activity \
              WHERE query LIKE $2 AND wait_event_type = 'Lock' \
                AND pg_blocking_pids(pid) && (ARRAY(SELECT pid FROM first) || $1)",
        )
        .bind(holder)
        .bind(CLAIM_SQL)
        .fetch_one(locks)
        .await
        .unwrap();
        if n >= want {
            assert_eq!(
                n, want,
                "penunggu klaim slot lebih banyak dari yang dikirim"
            );
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("{want} permintaan tidak pernah menunggu klaim slot");
}

/// Menunggu sampai transaksi yang sudah memakai slot `slot` (belum commit; `xmax` versi baris = ID transaksinya)
/// sedang menunggu kunci tabel `app.inbound_idempotency_key` yang dipegang `holder`, yaitu `INSERT` kunci idempotensi
/// pemenang. Hanya transaksi pemenang yang dapat memegang baris slot ini (test lain memakai slot sendiri).
async fn wait_winner_at_key_insert(locks: &PgPool, slot: &str, holder: i32) {
    for _ in 0..LOCK_WAIT_POLLS {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS ( \
               SELECT 1 FROM app.upload_slot s \
                 JOIN pg_locks h ON h.locktype = 'transactionid' AND h.transactionid = s.xmax AND h.granted \
                 JOIN pg_locks k ON k.pid = h.pid AND k.locktype = 'relation' AND NOT k.granted \
                                AND k.relation = 'app.inbound_idempotency_key'::regclass \
                WHERE s.id = $1::uuid AND $2 = ANY(pg_blocking_pids(h.pid)))",
        )
        .bind(slot)
        .bind(holder)
        .fetch_one(locks)
        .await
        .unwrap();
        if waiting {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("pemenang tidak pernah menunggu INSERT kunci idempotensi");
}

// trace: TD-2363 (menggantikan TD-2302 dan TD-2160; KEPUTUSAN-3444), TD-2022, TD-1483, TD-1108; US-901; ADR-014 butir 4:
// balapan klaim slot unggah hasil lab dibuat deterministik tanpa kait di kode produksi. Titik tahan: transaksi test A
// memegang baris slot (`FOR UPDATE`) sehingga dua kiriman identik W lalu L sama-sama menunggu `UPDATE` klaim slot
// (dipastikan lewat `pg_blocking_pids`); transaksi test B memegang `LOCK TABLE app.inbound_idempotency_key IN EXCLUSIVE
// MODE` sehingga transaksi W (sesudah memakai slot) tertahan di `INSERT` kunci idempotensi. A dilepas: W menang klaim
// (antrean kunci baris FIFO), L kalah (klaim 0 baris) dan melihat slot masih terbuka (pemakaian slot W belum commit)
// = 503 `9003` "kirim ulang", bukan 422. B dilepas: W 200; L kirim ulang kunci dan slot sama = jawaban tersimpan W
// (200 isi sama); tepat satu versi.
#[tokio::test]
async fn the_losing_slot_claim_gets_503_then_the_stored_answer() {
    let w = world().await;
    let lab = w.partner("lab").await;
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
    let slot = w.uploaded(&lab, &pdf("balapan-deterministik")).await;
    let k = key();
    let body = result_body(&own, "HSL-D1", &slot, None);
    // Koneksi test sendiri (role runtime yang sama): pool server tidak ikut terpakai.
    let locks = corporate_documents_support::pool_from("RS_TEST_DB_APP_URL", 3).await;

    let mut key_tx = locks.begin().await.unwrap();
    let key_holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *key_tx)
        .await
        .unwrap();
    sqlx::query("LOCK TABLE app.inbound_idempotency_key IN EXCLUSIVE MODE")
        .execute(&mut *key_tx)
        .await
        .unwrap();
    let mut slot_tx = locks.begin().await.unwrap();
    let slot_holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *slot_tx)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM app.upload_slot WHERE id = $1::uuid FOR UPDATE")
        .bind(&slot)
        .execute(&mut *slot_tx)
        .await
        .unwrap();

    let (winner, loser) = tokio::join!(w.send(&lab, &k, &body), async {
        // W menunggu klaim lebih dulu, baru L dikirim: urutan antrean kunci baris = W lalu L.
        wait_claims_blocked_by(&locks, slot_holder, 1).await;
        let (loser, ()) = tokio::join!(w.send(&lab, &k, &body), async {
            wait_claims_blocked_by(&locks, slot_holder, 2).await;
            slot_tx.rollback().await.unwrap();
        });
        // L sudah dijawab sementara W tertahan di INSERT kunci (B masih dipegang): belum ada hasil tersimpan.
        wait_winner_at_key_insert(&locks, &slot, key_holder).await;
        assert!(w.results_of(own.id).await.is_empty());
        key_tx.rollback().await.unwrap();
        loser
    });

    assert_eq!(
        (loser.status, rc(&loser).as_str()),
        (503, "9003"),
        "{}",
        loser.body
    );
    assert_eq!(
        (winner.status, rc(&winner).as_str()),
        (200, "0000"),
        "{}",
        winner.body
    );
    assert_eq!(winner.json()["data"]["version"], 1);
    let (_, consumed) = w.slot_state(&slot).await;
    assert!(consumed, "slot dipakai pemenang");

    // L kirim ulang kunci dan slot sama: jawaban tersimpan pemenang, tanpa versi kedua.
    let again = w.send(&lab, &k, &body).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"], winner.json()["data"]);
    let results = w.results_of(own.id).await;
    assert_eq!(results.len(), 1, "{results:?}");
    let versions: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.lab_result_version v JOIN app.lab_result r ON r.id = v.lab_result_id \
          WHERE r.patient_order_id = $1 AND r.external_result_id = 'HSL-D1'",
    )
    .bind(own.id)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(versions, 1);
    assert_eq!(w.events(results[0].0, "lab_result_received").await.len(), 1);
}

// trace: TD-1101 (US-902 AC1, AC2): paginasi kursor per hasil, anggota keluarga ikut (juga yang sudah dihapus,
// KEPUTUSAN-2801/TD-1721), akun lain tidak; parameter tidak sah 422
#[tokio::test]
async fn patient_lab_results_are_paged_with_a_cursor() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let a = w.patient().await;
    let child = w.family(&a).await;
    let gone = w.family(&a).await;
    let b = w.patient().await;
    let mut expected = Vec::new();
    for (recipient, ext) in [
        (a.owner_recipient, "HSL-P1"),
        (child, "HSL-P2"),
        (a.owner_recipient, "HSL-P3"),
    ] {
        let o = w
            .order(&lab, &a, recipient, "lab_registration", Fate::CheckedIn)
            .await;
        let slot = w.uploaded(&lab, &pdf(ext)).await;
        let r = w
            .send(&lab, &key(), &result_body(&o, ext, &slot, None))
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        expected.push(w.results_of(o.id).await[0].0.to_string());
    }
    let gone_order = w
        .order(&lab, &a, gone, "lab_registration", Fate::CheckedIn)
        .await;
    let slot = w.uploaded(&lab, &pdf("dihapus")).await;
    let r = w
        .send(
            &lab,
            &key(),
            &result_body(&gone_order, "HSL-P4", &slot, None),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    expected.push(w.results_of(gone_order.id).await[0].0.to_string());
    let b_order = w
        .order(
            &lab,
            &b,
            b.owner_recipient,
            "lab_registration",
            Fate::CheckedIn,
        )
        .await;
    let slot = w.uploaded(&lab, &pdf("milik-b")).await;
    let r = w
        .send(&lab, &key(), &result_body(&b_order, "HSL-B1", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    sqlx::query(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji' WHERE id = $1",
    )
    .bind(gone)
    .execute(&w.app)
    .await
    .unwrap();
    expected.reverse();

    // Halaman 1 (2 hasil) lalu halaman 2 (2 hasil): terbaru lebih dulu, tanpa ganda, hasil anggota yang dihapus ikut.
    let r = w.list_query(&a, "limit=2").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["has_more"], true, "{d}");
    let cursor = d["next_cursor"].as_str().unwrap().to_string();
    let mut seen: Vec<String> = d["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(seen.len(), 2);
    let r = w.list_query(&a, &format!("limit=2&cursor={cursor}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["has_more"], false, "{d}");
    assert_eq!(d["next_cursor"], Value::Null, "{d}");
    seen.extend(
        d["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_string()),
    );
    assert_eq!(seen, expected);
    let all = w.list(&a).await.json()["data"]["items"].clone();
    let kid = all
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["care_recipient_id"] == child.to_string())
        .cloned()
        .unwrap();
    assert_eq!(kid["care_recipient_name"], "Anak Hasil Sintetis");

    // Akun lain hanya melihat hasilnya sendiri, juga dengan cursor milik akun A.
    let r = w.list(&b).await;
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0]["order_number"], b_order.number.as_str());
    let r = w.list_query(&b, &format!("cursor={cursor}")).await;
    assert_eq!(r.status, 200, "{}", r.body);
    for i in r.json()["data"]["items"].as_array().unwrap() {
        assert_eq!(i["order_number"], b_order.number.as_str());
    }

    // Parameter tidak sah: 422 1001.
    for (q, field) in [
        ("limit=0", "limit"),
        ("limit=101", "limit"),
        ("cursor=bukan-cursor", "cursor"),
        ("cursor=1.bukan-uuid", "cursor"),
        ("limit=abc", "$query"),
        ("halaman=2", "$query"),
    ] {
        let r = w.list_query(&a, q).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{q}: {}",
            r.body
        );
        assert_eq!(r.json()["metadata"]["errors"][0]["field"], field, "{q}");
    }
}

/// Path nilai satu versi hasil (TD-1100).
fn detail_path(version_id: &str) -> String {
    format!("/patient/v1/lab-result-versions/{version_id}")
}

impl World {
    async fn detail(&self, p: &Patient, version_id: &str) -> Resp {
        common::request(
            self.addr,
            "GET",
            &detail_path(version_id),
            &[&format!("Authorization: Bearer {}", self.patient_token(p))],
        )
        .await
    }

    /// `(id versi, pdf ada, payload_enc)` versi `version` hasil `result`.
    async fn version_row(&self, result: Uuid, version: i32) -> (Uuid, bool, Option<Vec<u8>>) {
        sqlx::query_as(
            "SELECT id, pdf_file_id IS NOT NULL, payload_enc FROM app.lab_result_version \
              WHERE lab_result_id = $1 AND version = $2",
        )
        .bind(result)
        .bind(version)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

/// Dua pemeriksaan sintetis: satu berkode LOINC lengkap, satu teks tanpa kode/satuan.
fn values_v1() -> Value {
    json!([
        {"code_system": "http://loinc.org", "code": "718-7", "display": "  Hemoglobin ", "value": "13,5",
         "unit": "g/dL", "reference_range": "12-16"},
        {"display": "Golongan darah", "value": "O"}
    ])
}

fn values_body(order: &Order, external: &str, tests: Value) -> Value {
    json!({"order_number": order.number, "external_result_id": external, "tests": tests})
}

// trace: TD-1100; US-901 AC1 (PDF dan/atau nilai terstruktur; notifikasi tanpa nilai, AB-73), AC3 (koreksi = versi
// baru, versi lama tetap dan ditandai); US-902 AC1 (hasil tampil di aplikasi); DD A10.8 tests[]; ADR-013 (payload_enc
// terenkripsi DEK wadah); PRD §7.1 E-06, E-05 (pemilik akun membuka hasil anggota keluarga; hasil sendiri tanpa E-05)
#[tokio::test]
async fn lab_partner_sends_structured_values_and_the_patient_reads_them() {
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

    // Hasil baru hanya nilai (tanpa PDF): versi 1, payload terenkripsi, tanpa berkas.
    let k1 = key();
    let body1 = values_body(&own, "HSL-N1", values_v1());
    let r = w.send(&lab, &k1, &body1).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 1);
    let again = w.send(&lab, &k1, &body1).await;
    assert_eq!(again.json()["data"], r.json()["data"], "{}", again.body);
    let (result_id, latest) = w.results_of(own.id).await[0];
    assert_eq!(latest, 1);
    let (v1_id, v1_pdf, v1_enc) = w.version_row(result_id, 1).await;
    assert!(!v1_pdf);
    let v1_enc = v1_enc.expect("payload_enc terisi");
    assert!(
        !v1_enc.windows(10).any(|x| x == b"Hemoglobin")
            && !v1_enc.windows(5).any(|x| x == b"loinc"),
        "nilai tersimpan terenkripsi"
    );

    // E-06: nama field `values` saja, tanpa `pdf_file`, tanpa nilai.
    let received = w.events(result_id, "lab_result_received").await;
    assert_eq!(received.len(), 1, "{received:?}");
    audit_support::assert_event_complete(&received[0], "e_06");
    assert_eq!(
        received[0]["changed_fields"],
        json!(["values"]),
        "{}",
        received[0]
    );
    assert!(!received[0].to_string().contains("Hemoglobin"));
    // Notifikasi tanpa nilai (AB-73) tetap terkirim untuk hasil tanpa PDF.
    assert_eq!(
        w.notices(result_id).await,
        vec![(p.account, "lab_result_available".to_string())]
    );

    // Daftar: versi bernilai tanpa PDF.
    let items = w.list(&p).await.json()["data"]["items"].clone();
    let mine = items
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["id"] == result_id.to_string())
        .unwrap()
        .clone();
    assert_eq!(mine["versions"][0]["has_values"], true);
    assert_eq!(mine["versions"][0]["has_pdf"], false);

    // Nilai hasil sendiri: urutan dan isi sesuai kiriman (spasi tepi dibuang), tanpa E-05.
    let r = w.detail(&p, &v1_id.to_string()).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/lab-result-versions/{version_id}");
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["id"], v1_id.to_string());
    assert_eq!(d["lab_result_id"], result_id.to_string());
    assert_eq!(d["version"], 1);
    assert_eq!(d["corrected"], false);
    assert_eq!(d["has_pdf"], false);
    assert_eq!(d["has_values"], true);
    assert_eq!(
        d["tests"],
        json!([
            {"code_system": "http://loinc.org", "code": "718-7", "display": "Hemoglobin", "value": "13,5",
             "unit": "g/dL", "reference_range": "12-16"},
            {"code_system": null, "code": null, "display": "Golongan darah", "value": "O", "unit": null,
             "reference_range": null}
        ])
    );
    assert!(w.events(result_id, "access").await.is_empty());
    // Unduh versi tanpa PDF = 404 (tidak ada berkas).
    let r = w.download(&p, &v1_id.to_string()).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Koreksi berisi PDF dan nilai baru: versi 2 berdiri sendiri; versi 1 ditandai dikoreksi dan nilainya tetap.
    let slot = w.uploaded(&lab, &pdf("hasil-nilai-v2")).await;
    let mut body2 = values_body(
        &own,
        "HSL-N1",
        json!([{"display": "Hemoglobin", "value": "14,1", "unit": "g/dL"}]),
    );
    body2["upload_slot_id"] = json!(slot);
    body2["correction_reason"] = json!("Koreksi nilai hemoglobin");
    let r = w.send(&lab, &key(), &body2).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["version"], 2);
    let (v2_id, v2_pdf, v2_enc) = w.version_row(result_id, 2).await;
    assert!(v2_pdf && v2_enc.is_some());
    let corrected = w.events(result_id, "lab_result_corrected").await;
    assert_eq!(
        corrected[0]["changed_fields"],
        json!(["pdf_file", "values", "correction_reason"]),
        "{}",
        corrected[0]
    );
    let d = w.detail(&p, &v2_id.to_string()).await.json()["data"].clone();
    assert_eq!(
        (d["version"].clone(), d["has_pdf"].clone()),
        (json!(2), json!(true))
    );
    assert_eq!(d["tests"][0]["value"], "14,1");
    assert_eq!(d["tests"].as_array().unwrap().len(), 1);
    let d = w.detail(&p, &v1_id.to_string()).await.json()["data"].clone();
    assert_eq!(d["corrected"], true);
    assert_eq!(d["tests"][0]["value"], "13,5");

    // Versi hanya PDF: `tests` kosong.
    let slot = w.uploaded(&lab, &pdf("hasil-pdf-saja")).await;
    let r = w
        .send(&lab, &key(), &result_body(&own, "HSL-N2", &slot, None))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let pdf_only = w
        .results_of(own.id)
        .await
        .into_iter()
        .find(|(id, _)| *id != result_id)
        .unwrap()
        .0;
    let (pdf_version, _, enc) = w.version_row(pdf_only, 1).await;
    assert!(enc.is_none());
    let d = w.detail(&p, &pdf_version.to_string()).await.json()["data"].clone();
    assert_eq!(
        (d["has_values"].clone(), d["tests"].clone()),
        (json!(false), json!([]))
    );

    // Hasil anak: membuka nilainya dicatat E-05 (pemilik akun membuka data klinis anggota keluarga).
    let r = w
        .send(&lab, &key(), &values_body(&kid, "HSL-N3", values_v1()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (kid_result, _) = w.results_of(kid.id).await[0];
    let (kid_version, _, _) = w.version_row(kid_result, 1).await;
    let r = w.detail(&p, &kid_version.to_string()).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["tests"][1]["value"], "O");
    let opened = w.events(kid_result, "access").await;
    assert_eq!(opened.len(), 1, "{opened:?}");
    audit_support::assert_event_complete(&opened[0], "e_05");
    assert!(opened[0].to_string().contains(&child.to_string()));
    assert!(!opened[0].to_string().contains("Golongan"));

    // Layanan kunci tidak tersedia: 503 tanpa nilai dan tanpa E-05 tambahan.
    w.kms.fail_next.store(1, Ordering::SeqCst);
    let r = w.detail(&p, &kid_version.to_string()).await;
    assert_eq!((r.status, rc(&r).as_str()), (503, "9003"), "{}", r.body);
    assert!(!r.body.contains("Golongan"), "{}", r.body);
    assert_eq!(w.events(kid_result, "access").await.len(), 1);
}

// trace: TD-1100 negatif (US-901 AC1 minimal salah satu PDF/nilai; ADR-014 butir 4 seluruh isian divalidasi; US-902
// AC2 + KU-03: nilai hasil akun lain 404 seragam dengan E-05 hasil gagal)
#[tokio::test]
async fn structured_value_rejections_and_foreign_access() {
    let w = world().await;
    let lab = w.partner("lab").await;
    let a = w.patient().await;
    let b = w.patient().await;
    let own = w
        .order(
            &lab,
            &a,
            a.owner_recipient,
            "lab_registration",
            Fate::CheckedIn,
        )
        .await;

    // Isian tidak valid: 422 1001 dengan field per butir; tidak ada hasil tersimpan.
    let too_many: Vec<Value> = (0..201)
        .map(|i| json!({"display": format!("Uji {i}"), "value": "1"}))
        .collect();
    let cases = [
        (
            json!({"order_number": own.number, "external_result_id": "HSL-X"}),
            "tests",
        ),
        (values_body(&own, "HSL-X", json!([])), "tests"),
        (values_body(&own, "HSL-X", Value::Array(too_many)), "tests"),
        (
            values_body(
                &own,
                "HSL-X",
                json!([{"display": "Hemoglobin", "value": "  "}]),
            ),
            "tests[0].value",
        ),
        (
            values_body(
                &own,
                "HSL-X",
                json!([{"display": "Hemoglobin", "value": "13", "code": "718-7"}]),
            ),
            "tests[0].code_system",
        ),
        (
            values_body(
                &own,
                "HSL-X",
                json!([{"display": "Hemoglobin\u{0007}", "value": "13"}]),
            ),
            "tests[0].display",
        ),
        // Isian tak dikenal di butir pemeriksaan ditolak, bukan dibuang diam-diam.
        (
            values_body(
                &own,
                "HSL-X",
                json!([{"display": "Hemoglobin", "value": "13", "diagnosis": "x"}]),
            ),
            "$",
        ),
    ];
    for (body, field) in cases {
        let r = w.send(&lab, &key(), &body).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{field}: {}",
            r.body
        );
        assert_eq!(
            r.json()["metadata"]["errors"][0]["field"],
            field,
            "{}",
            r.body
        );
    }
    assert!(w.results_of(own.id).await.is_empty());

    // Hasil milik akun A; akun B membuka nilainya = 404 sama dengan versi tidak ada dan ID rusak.
    let r = w
        .send(&lab, &key(), &values_body(&own, "HSL-Y", values_v1()))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    let (result_id, _) = w.results_of(own.id).await[0];
    let (version_id, _, _) = w.version_row(result_id, 1).await;
    let foreign = w.detail(&b, &version_id.to_string()).await;
    let unknown = w.detail(&b, &new_id().to_string()).await;
    let malformed = w.detail(&b, "bukan-uuid").await;
    for r in [&foreign, &unknown, &malformed] {
        assert_eq!((r.status, rc(r).as_str()), (404, "3001"), "{}", r.body);
        assert_eq!(r.json()["data"], json!({}), "{}", r.body);
        assert!(!r.body.contains("Hemoglobin"));
    }
    assert_eq!(foreign.json()["metadata"], unknown.json()["metadata"]);
    common::assert_gagal("GET", "/patient/v1/lab-result-versions/{version_id}");
    let r = common::request(w.addr, "GET", &detail_path(&version_id.to_string()), &[]).await;
    assert_eq!(r.status, 401, "{}", r.body);

    // Percobaan atas hasil yang ada dicatat E-05 hasil gagal dengan subjek penerima layanan akun A.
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
    assert_eq!(denied[0]["outcome"], "failure", "{}", denied[0]);
    assert!(
        denied[0]
            .to_string()
            .contains(&a.owner_recipient.to_string())
    );
}

/// Pool `rs_api` proses `api` satu test, ditandai `application_name` unik supaya backend miliknya dapat dikenali di
/// `pg_stat_activity` walau DB uji dipakai bersama test lain secara paralel (pola `corporate_access_recovery_staff`).
async fn tagged_app_pool(tag: &str) -> PgPool {
    let url = observability::EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat scripts/db-ephemeral.sh")
        });
    let options: sqlx::postgres::PgConnectOptions = url.expose().parse().unwrap();
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect_with(options.application_name(tag))
        .await
        .unwrap()
}

/// Menunggu sampai backend ber-`application_name` `app` menunggu kunci relasi `relation` yang (langsung atau di
/// antrean kunci) ditahan backend `holder`; jumlahnya wajib tepat satu.
async fn wait_tagged_blocked(locks: &PgPool, app: &str, relation: &str, holder: i32) {
    for _ in 0..LOCK_WAIT_POLLS {
        let n: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity a \
               JOIN pg_locks l ON l.pid = a.pid AND l.locktype = 'relation' AND NOT l.granted \
              WHERE a.application_name = $1 AND l.relation = $2::regclass \
                AND $3 = ANY(pg_blocking_pids(a.pid))",
        )
        .bind(app)
        .bind(relation)
        .bind(holder)
        .fetch_one(locks)
        .await
        .unwrap();
        if n >= 1 {
            assert_eq!(n, 1, "lebih dari satu permintaan menunggu {relation}");
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("permintaan test tidak pernah menunggu kunci {relation}");
}

/// Menunggu sampai backend `pid` sedang menunggu kunci relasi `relation` (pernyataan `LOCK TABLE` test masuk antrean).
/// Dibaca dari `pg_locks`, bukan `pg_stat_activity`: kolom tunggu `pg_stat_activity` kosong bagi role pemanggil yang
/// berbeda dari role sesi (koneksi pemilik memakai `SET role`).
async fn wait_lock_requested(locks: &PgPool, pid: i32, relation: &str) {
    for _ in 0..LOCK_WAIT_POLLS {
        let waiting: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE pid = $1 AND locktype = 'relation' \
                              AND relation = $2::regclass AND NOT granted)",
        )
        .bind(pid)
        .bind(relation)
        .fetch_one(locks)
        .await
        .unwrap();
        if waiting {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("LOCK TABLE test tidak pernah menunggu");
}

// trace: TD-1660 (menggantikan test stres acak TD-1483; pola titik tahan kunci DB KEPUTUSAN-3383/3444/3460), TD-1483,
// KEPUTUSAN-2741; US-901; ADR-014 butir 4: jendela balapan TD-1483 dibuat deterministik tanpa kait di kode produksi.
// Pesan nilai saja (tanpa slot). Titik tahan: transaksi test B memegang `LOCK TABLE app.inbound_idempotency_key IN
// EXCLUSIVE MODE` sehingga W (sesudah mencatat hasil, belum commit) tertahan di `INSERT` kunci idempotensi; lalu
// transaksi test C meminta `ACCESS EXCLUSIVE` atas `app.lab_result` (antre di belakang W). L dikirim: pemeriksaan kunci
// awal tidak melihat kunci (W belum commit), lalu L tertahan di pemeriksaan versi (`existing_result`) di belakang C.
// B dilepas: W commit (200), C mendapat kuncinya dan langsung dilepas; L melihat hasil W sebagai "sudah ada" (koreksi
// tanpa alasan) dan, berkat pemeriksaan ulang kunci (`plan_rejected`), menerima jawaban tersimpan W (200 isi sama),
// bukan `422` `correction_reason`. Tepat satu versi dan satu E-06. Negatif: pesan berbeda (kunci lain) untuk hasil yang
// sama tanpa alasan koreksi tetap `422` `correction_reason` (pemeriksaan ulang tidak menutupi penolakan asli).
#[tokio::test]
async fn the_message_losing_after_the_key_check_gets_the_stored_answer() {
    let tag = format!("lab_td1660_{}", random_hex(6));
    let w = world_on(tagged_app_pool(&tag).await).await;
    let lab = w.partner("lab").await;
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
    let k = key();
    let body = values_body(&own, "HSL-T1660", values_v1());
    // Role pemilik: `ACCESS EXCLUSIVE` atas tabel transaksi butuh hak di luar role runtime (hanya SELECT, INSERT).
    let locks = corporate_documents_support::pool_from("RS_TEST_DB_OWNER_URL", 3).await;

    let mut key_tx = locks.begin().await.unwrap();
    let key_holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *key_tx)
        .await
        .unwrap();
    sqlx::query("LOCK TABLE app.inbound_idempotency_key IN EXCLUSIVE MODE")
        .execute(&mut *key_tx)
        .await
        .unwrap();
    let mut result_tx = locks.begin().await.unwrap();
    let result_holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *result_tx)
        .await
        .unwrap();

    let (winner, loser) = tokio::join!(w.send(&lab, &k, &body), async {
        // W sudah mencatat hasil (belum commit) dan tertahan di INSERT kunci idempotensi.
        wait_tagged_blocked(&locks, &tag, "app.inbound_idempotency_key", key_holder).await;
        let ((), loser) = tokio::join!(
            async {
                sqlx::query("LOCK TABLE app.lab_result IN ACCESS EXCLUSIVE MODE")
                    .execute(&mut *result_tx)
                    .await
                    .unwrap();
                // C mendapat kunci = transaksi W sudah selesai; L dilepas.
                result_tx.rollback().await.unwrap();
            },
            async {
                wait_lock_requested(&locks, result_holder, "app.lab_result").await;
                let (loser, ()) = tokio::join!(w.send(&lab, &k, &body), async {
                    // L lolos pemeriksaan kunci awal dan tertahan di pemeriksaan versi, di belakang C.
                    wait_tagged_blocked(&locks, &tag, "app.lab_result", result_holder).await;
                    key_tx.rollback().await.unwrap();
                });
                loser
            }
        );
        loser
    });

    assert_eq!(
        (winner.status, rc(&winner).as_str()),
        (200, "0000"),
        "{}",
        winner.body
    );
    assert_eq!(
        (loser.status, rc(&loser).as_str()),
        (200, "0000"),
        "{}",
        loser.body
    );
    assert_eq!(loser.json()["data"], winner.json()["data"]);
    assert_eq!(winner.json()["data"]["version"], 1);
    let results = w.results_of(own.id).await;
    assert_eq!(results, vec![(results[0].0, 1)], "{results:?}");
    assert_eq!(w.events(results[0].0, "lab_result_received").await.len(), 1);

    // Negatif: pesan lain (kunci berbeda) untuk hasil yang sama tanpa alasan koreksi = penolakan asli.
    let r = w.send(&lab, &key(), &body).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(
        r.json()["metadata"]["errors"][0]["field"],
        "correction_reason"
    );
    assert_eq!(w.results_of(own.id).await.len(), 1);
}
