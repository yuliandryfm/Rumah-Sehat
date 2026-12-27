//! US-404 "Check-in lewat sistem rekanan" dan US-1404 AC1-AC2 untuk pendaftaran klinik/lab: Partner Integration API
//! (ADR-014; realm `integrasi`, kunci idempotensi), tabel transisi PRD §3.6, audit E-09 (ADR-009), riwayat status
//! immutable (ADR-004). Proses `api` lengkap (router produksi, Partner Integration API aktif, jam aplikasi tetap) dan
//! pekerja penutup `sweep_registration_attendance` terhadap PostgreSQL 18 sekali pakai (`scripts/db-ephemeral.sh`, role
//! runtime `rs_api`). Pesanan "Terkonfirmasi" ditulis langsung lewat tabel modul (pola `ordering_appointment_reminder`,
//! tangkapan dana sintetis `common::patient_order_capture_fixture`).
//!
//! Positif: rekanan pelaksana check-in dengan kode tampilan (huruf kecil, tanda hubung) pada tanggal jadwal di zona
//! waktu jadwal, lalu selesai; kiriman ulang = respons sama tanpa efek kedua; status yang sama = `changed=false`;
//! pasien melihat status "Check-in" tanpa kode; pekerja menjadikan "Check-in" → "Selesai" di akhir hari kalender
//! rekanan (zona waktu berbeda) dan "Terkonfirmasi" → "Pasien tidak hadir" setelah jadwal berakhir hanya bila pesan
//! "pesanan terbayar" sudah diterima rekanan; dua putaran bersamaan = satu perubahan. Setiap perubahan memberi tahu akun
//! pemilik pesanan di dalam aplikasi (KEPUTUSAN-1831): tepat satu notifikasi per transisi, juga untuk penerima layanan
//! anggota keluarga, dan tampil di kotak notifikasi pemilik saja.
//!
//! Negatif: kode rekanan lain dan kode tidak ada `422` dengan jawaban sama tanpa efek; bentuk kode dan status salah
//! `422`; tanggal lain (termasuk tanggal UTC sama tetapi tanggal lokal beda) `409 3223`; belum dibayar, dibatalkan,
//! selesai sebelum check-in, check-in sesudah selesai `409 3224` dengan E-09 hasil gagal; kunci sama isi berbeda `409
//! 3006`; tanpa kunci `400 1003`; token pasien `401`. Pekerja: belum diterima rekanan, pesan ditinggalkan, rekanan
//! tanpa integrasi, jadwal belum berakhir, dan hari kalender belum berakhir tidak diubah. Notifikasi: kiriman ulang,
//! `changed=false`, penolakan, dua kiriman bersamaan dengan kunci berbeda, putaran pekerja bersamaan, dan pesanan yang
//! dilewati tidak menambah notifikasi; pasien lain tidak melihatnya.
//!
//! Isolasi (DB dipakai bersama secara paralel): test API memakai jadwal tahun 2005, test pekerja tahun 2003 (lebih awal
//! dari data test lain, sehingga putaran pekerja di sini hanya mengubah pesanannya sendiri); semua pemeriksaan per
//! pesanan, tanpa hitungan global; pesan outbox sintetis tidak pernah `pending`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, request_with_body, token};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::integration_gateway::api::PartnerApiServices;
use rs_backend::modules::ordering::api::{AttendanceSweepSettings, sweep_registration_attendance};
use rs_backend::rate_limit::RateBudget;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const PATH: &str = "/partner/v1/registration-status";

async fn pool(var: &str) -> PgPool {
    let url = EnvSource::from_process()
        .required_secret(var)
        .unwrap_or_else(|_| panic!("{var} tidak diset: jalankan lewat scripts/db-ephemeral.sh"));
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

/// Karakter alfabet nomor pesanan dan kode check-in (tanpa I, L, O, U).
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

/// Status pesanan sintetis.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    AwaitingPayment,
    Confirmed,
    CheckedIn,
    Cancelled,
}

struct Partner {
    id: Uuid,
    offer: Uuid,
}

struct Order {
    id: Uuid,
    account: Uuid,
    sub: String,
    recipient: Uuid,
    code: String,
}

struct World {
    addr: Option<SocketAddr>,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
}

async fn world(clock: Option<OffsetDateTime>) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let keys = TestKeys::generate();
    let addr = match clock {
        None => None,
        Some(at) => {
            let files = Arc::new(common::unused_file_storage());
            let state = AppState::new(
                common::TYPE_BASE,
                Vec::new(),
                AppServices {
                    pool: app.clone(),
                    clock: Arc::new(FixedClock::new(at)),
                    identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
                    files,
                    public_content_limit: common::roomy_limiter(),
                    public_image_limit: common::roomy_limiter(),
                    consent_text_limit: common::roomy_limiter(),
                    corporate_hr: common::corporate_hr(app.clone()),
                },
            )
            .with_partner_api(PartnerApiServices::new(RateBudget {
                per_source: 10_000,
                global: 10_000,
            }));
            let auth = common::auth_state(&keys, Arc::new(SystemClock));
            let directory = common::account_directory(app.clone());
            Some(common::spawn_app(state, auth, directory.clone(), directory).await)
        }
    };
    World {
        addr,
        keys,
        app,
        relay,
    }
}

impl World {
    /// Rekanan aktif berzona waktu `tz` dengan satu layanan.
    async fn partner(&self, tz: &str) -> Partner {
        let (id, service_type, offer) = (new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 4', 'DKI Jakarta', 'Jakarta Selatan', $3, \
                     'own_system', 'active', 'active', now())",
        )
        .bind(id)
        .bind(format!("Klinik Kedatangan {}", random_hex(4)))
        .bind(tz)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
        )
        .bind(service_type)
        .bind(format!("datang_{}", random_hex(6)))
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
        Partner { id, offer }
    }

    /// Klien integrasi aktif rekanan `partner`; mengembalikan token akses.
    async fn integrate(&self, partner: Uuid) -> String {
        let (client, key) = (new_id(), new_id());
        let idp = format!("uji-datang-{}", client.simple());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'integration_client', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(key)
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
        .bind(partner)
        .bind(&idp)
        .bind([vec![1u8], vec![0u8; 60]].concat())
        .bind(key)
        .execute(&self.app)
        .await
        .unwrap();
        common::client_token(&self.keys.integrasi, &idp)
    }

    #[allow(clippy::too_many_arguments)] // satu baris riwayat status lengkap
    async fn event(
        &self,
        order: Uuid,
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
             VALUES ($1, $2, 'clinic_registration', $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(new_id())
        .bind(order)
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
            sqlx::query(
                "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
            )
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

    /// Pasien baru dengan satu pendaftaran klinik di rekanan `p` berjadwal `start` (30 menit) dan status `fate`.
    async fn order(&self, p: &Partner, start: OffsetDateTime, tz: &str, fate: Fate) -> Order {
        self.order_for(p, start, tz, fate, false).await
    }

    /// Seperti [`Self::order`]; `family` = penerima layanan anggota keluarga pemilik akun (anak).
    async fn order_for(
        &self,
        p: &Partner,
        start: OffsetDateTime,
        tz: &str,
        fate: Fate,
        family: bool,
    ) -> Order {
        let (account, patient, recipient, id) = (new_id(), new_id(), new_id(), new_id());
        let sub = format!("pasien-datang-{}", random_hex(8));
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
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             VALUES ($1, $2, NOT $3, CASE WHEN $3 THEN 'child' END, 'Pasien Kedatangan Sintetis', DATE '1990-01-01', \
                     'female')",
        )
        .bind(recipient)
        .bind(patient)
        .bind(family)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                            partner_id, client_request_id) \
             VALUES ($1, $2, $3, 'clinic_registration', $4, $5, $6, $7)",
        )
        .bind(id)
        .bind(account)
        .bind(format!("RS-050101-{}", random_code(6)))
        .bind(patient)
        .bind(recipient)
        .bind(p.id)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let booked = start - Duration::days(2);
        self.event(
            id,
            1,
            None,
            "awaiting_payment",
            "patient",
            Some(account),
            None,
            booked,
        )
        .await;
        let code = random_code(8);
        sqlx::query(
            "INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
                                          partner_service_external_id, partner_slot_external_id, service_name_snapshot, \
                                          scheduled_start_at, scheduled_end_at, time_zone, check_in_code) \
             VALUES ($1, $2, 'clinic_registration', $3, $4, 'svc-umum', $5, 'Pemeriksaan umum', $6, $7, $8, $9)",
        )
        .bind(new_id())
        .bind(id)
        .bind(p.id)
        .bind(p.offer)
        .bind(format!("slot-{}", random_hex(4)))
        .bind(start)
        .bind(start + Duration::minutes(30))
        .bind(tz)
        .bind(&code)
        .execute(&self.app)
        .await
        .unwrap();
        let paid = booked + Duration::minutes(5);
        match fate {
            Fate::AwaitingPayment => {}
            Fate::Confirmed | Fate::CheckedIn | Fate::Cancelled => {
                self.event(
                    id,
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
        }
        match fate {
            Fate::CheckedIn => {
                self.event(
                    id,
                    3,
                    Some("confirmed"),
                    "checked_in",
                    "partner_system",
                    None,
                    Some(p.id),
                    start,
                )
                .await;
            }
            Fate::Cancelled => {
                self.event(
                    id,
                    3,
                    Some("confirmed"),
                    "cancelled_by_patient",
                    "patient",
                    Some(account),
                    None,
                    paid + Duration::hours(1),
                )
                .await;
            }
            _ => {}
        }
        Order {
            id,
            account,
            sub,
            recipient,
            code,
        }
    }

    /// Pesan "pesanan terbayar" sintetis berstatus `status` (`delivered`/`abandoned`, tidak pernah `pending`).
    async fn paid_message(&self, partner: Uuid, order: Uuid, status: &str) {
        sqlx::query(
            "INSERT INTO app.integration_outbox (id, event_id, partner_id, message_type, entity_type, entity_id, \
                                                 available_at, attempt_count, status, correlation_id) \
             VALUES ($1, $2, $3, 'order_paid', 'patient_order', $4, now(), 1, $5, $6)",
        )
        .bind(new_id())
        .bind(new_id())
        .bind(partner)
        .bind(order)
        .bind(status)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Salinan harga pemesanan (dibaca tampilan pasien) dari harga rekanan dan aturan margin 0% yang dibuat
    /// `patient_order_capture_fixture` saat pesanan dikonfirmasi.
    async fn quote(&self, p: &Partner, order: Uuid) {
        sqlx::query(
            "INSERT INTO app.order_price_quote (id, patient_order_id, partner_service_offer_id, partner_service_price_id, \
                                                margin_rule_id, margin_type, margin_percent_bp, unit_partner_price_idr, \
                                                unit_margin_idr, unit_price_idr, tax_pending) \
             SELECT $1, $2, $3, sp.id, mr.id, 'percent', 0, sp.price_idr, 0, sp.price_idr, true \
               FROM app.partner_service_price sp \
               JOIN app.partner_service_offer f ON f.id = sp.partner_service_offer_id \
               JOIN app.margin_rule mr ON mr.partner_id = f.partner_id AND mr.deleted_at IS NULL \
                    AND mr.effective_from = TIMESTAMPTZ '2000-01-01 00:00:00+00' \
              WHERE f.partner_id = $4 AND sp.deleted_at IS NULL \
              ORDER BY sp.effective_from LIMIT 1",
        )
        .bind(new_id())
        .bind(order)
        .bind(p.offer)
        .bind(p.id)
        .execute(&self.app)
        .await
        .unwrap();
    }

    async fn status(&self, order: Uuid) -> String {
        sqlx::query_scalar("SELECT status FROM app.order_state WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Riwayat status: `(to_status, actor_type, actor_partner_id, reason_code)` urut versi.
    async fn history(&self, order: Uuid) -> Vec<(String, String, Option<Uuid>, Option<String>)> {
        sqlx::query_as(
            "SELECT to_status, actor_type, actor_partner_id, reason_code FROM app.order_status_event \
              WHERE patient_order_id = $1 ORDER BY version",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Waktu event status terakhir (TD-2520: jam aplikasi pemanggil, bukan jam DB).
    async fn last_event_at(&self, order: Uuid) -> OffsetDateTime {
        sqlx::query_scalar(
            "SELECT created_at FROM app.order_status_event WHERE patient_order_id = $1 \
              ORDER BY version DESC LIMIT 1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn events_of(&self, order: Uuid, action: &str) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
             WHERE payload ->> 'object_id' = $1 AND payload ->> 'action_name' = $2 ORDER BY occurred_at, id",
        )
        .bind(order.to_string())
        .bind(action)
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    /// Notifikasi di dalam aplikasi untuk pesanan `order`: `(akun penerima, event_type, template_code, target_type)`
    /// urut waktu.
    async fn notices(&self, order: Uuid) -> Vec<(Uuid, String, String, Option<String>)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type, template_code, target_type FROM app.in_app_notification \
              WHERE target_id = $1 ORDER BY created_at, id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Kotak notifikasi pasien `o` lewat API: `(event_type, target_type, target_id)` halaman pertama (100 item).
    async fn inbox(&self, o: &Order) -> Vec<(String, String, String)> {
        let t = token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &o.sub);
        let r = common::request(
            self.addr.unwrap(),
            "GET",
            "/patient/v1/notifications?limit=100",
            &[&format!("Authorization: Bearer {t}")],
        )
        .await;
        assert_eq!(r.status, 200, "{}", r.body);
        r.json()["data"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["event_type"].as_str().unwrap_or_default().to_string(),
                    i["target_type"].as_str().unwrap_or_default().to_string(),
                    i["target_id"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect()
    }

    async fn error_log(&self, partner: Uuid) -> Vec<(String, String, i16)> {
        sqlx::query_as(
            "SELECT message_type, error_code, http_status FROM app.integration_error_log \
              WHERE partner_id = $1 ORDER BY created_at, id",
        )
        .bind(partner)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn send(&self, bearer: &str, key: Option<&str>, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {bearer}");
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str(), "Content-Type: application/json"];
        if let Some(h) = &idem {
            headers.push(h);
        }
        let text = body.to_string();
        request_with_body(
            self.addr.unwrap(),
            "POST",
            PATH,
            &headers,
            Some(text.as_bytes()),
        )
        .await
    }

    async fn patient_detail(&self, o: &Order) -> Resp {
        let t = token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &o.sub);
        common::request(
            self.addr.unwrap(),
            "GET",
            &format!("/patient/v1/clinic-lab-registrations/{}", o.id),
            &[&format!("Authorization: Bearer {t}")],
        )
        .await
    }
}

fn body(code: &str, status: &str) -> Value {
    json!({"check_in_code": code, "status": status})
}

fn display(code: &str) -> String {
    format!("{}-{}", &code[..4], &code[4..]).to_ascii_lowercase()
}

fn key() -> String {
    format!("datang-{}", random_hex(8))
}

/// Notifikasi di dalam aplikasi yang diharapkan untuk akun `account`.
fn notice(account: Uuid, event: &str) -> (Uuid, String, String, Option<String>) {
    (
        account,
        event.to_string(),
        event.to_string(),
        Some("patient_order".to_string()),
    )
}

// trace: US-404 AC1, AC2, AC4; US-1404 AC1, AC2; PRD §3.6 "Pendaftaran klinik dan lab"; AB-36, AB-40; ADR-014 butir 3,
// 4; ADR-009 (E-09 berhasil dan gagal); ADR-004
#[tokio::test]
async fn partner_checks_in_and_completes_on_the_service_day_and_wrong_requests_are_rejected() {
    // 10:00 WIB 2005-03-01.
    let now = datetime!(2005-03-01 03:00 UTC);
    let w = world(Some(now)).await;
    let p = w.partner("Asia/Jakarta").await;
    let other = w.partner("Asia/Jakarta").await;
    let bearer = w.integrate(p.id).await;
    let other_bearer = w.integrate(other.id).await;

    // Positif: kode tampilan (huruf kecil + tanda hubung) pada tanggal jadwal → Check-in oleh rekanan.
    let a = w
        .order(
            &p,
            datetime!(2005-03-01 02:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    let k1 = key();
    let r = w
        .send(
            &bearer,
            Some(k1.as_str()),
            &body(&display(&a.code), "checked_in"),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "checked_in");
    assert_eq!(d["changed"], true);
    assert_eq!(d["service_external_id"], "svc-umum");
    assert_eq!(d["time_zone"], "Asia/Jakarta");
    assert_eq!(d["scheduled_start_at"], "2005-03-01T02:00:00Z");
    assert_eq!(d["received_at"], "2005-03-01T03:00:00Z");
    assert!(d.get("care_recipient_name").is_none() && d.get("price_idr").is_none());
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses("POST", "/partner/v1/registration-status");
    assert_eq!(w.status(a.id).await, "checked_in");
    // TD-2520: waktu event = jam aplikasi (2005), bukan jam DB.
    assert_eq!(w.last_event_at(a.id).await, now);
    let h = w.history(a.id).await;
    assert_eq!(
        h.last().unwrap(),
        &(
            "checked_in".to_string(),
            "partner_system".to_string(),
            Some(p.id),
            None
        )
    );
    let ev = w.events_of(a.id, "patient_order_checked_in").await;
    assert_eq!(ev.len(), 1, "{ev:?}");
    audit_support::assert_event_complete(&ev[0], "e_09");
    assert_eq!(ev[0]["actor_type"], "partner_system", "{}", ev[0]);
    assert_eq!(ev[0]["tenant_id"], p.id.to_string(), "{}", ev[0]);
    assert!(
        ev[0].to_string().contains(&a.recipient.to_string()),
        "{}",
        ev[0]
    );
    assert!(
        !ev[0].to_string().contains(&a.code),
        "kode check-in tidak boleh di audit"
    );
    // Pemilik akun diberi tahu di dalam aplikasi, sekali, tujuan = pesanan (KEPUTUSAN-1831).
    assert_eq!(
        w.notices(a.id).await,
        vec![notice(a.account, "registration_checked_in")]
    );

    // Pasien melihat "Check-in"; kode tidak lagi tampil (hanya saat Terkonfirmasi).
    w.quote(&p, a.id).await;
    let r = w.patient_detail(&a).await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "checked_in", "{}", r.body);
    assert!(r.json()["data"]["check_in_code"].is_null(), "{}", r.body);

    // Kiriman ulang kunci sama = respons sama tanpa efek kedua; kunci sama isi berbeda = 3006.
    let r = w
        .send(
            &bearer,
            Some(k1.as_str()),
            &body(&display(&a.code), "checked_in"),
        )
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"], d);
    let r = w
        .send(&bearer, Some(k1.as_str()), &body(&a.code, "completed"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3006"), "{}", r.body);
    assert_eq!(w.events_of(a.id, "patient_order_checked_in").await.len(), 1);

    // Status sama dengan kunci baru = changed=false tanpa event; kiriman ulangnya tetap sama.
    let k2 = key();
    let r = w
        .send(&bearer, Some(k2.as_str()), &body(&a.code, "checked_in"))
        .await;
    assert_eq!(r.status, 200, "{}", r.body);
    assert_eq!(r.json()["data"]["changed"], false);
    assert_eq!(r.json()["data"]["status"], "checked_in");
    let r2 = w
        .send(&bearer, Some(k2.as_str()), &body(&a.code, "checked_in"))
        .await;
    assert_eq!(r2.json()["data"], r.json()["data"]);
    assert_eq!(w.history(a.id).await.len(), 3);
    // Kiriman ulang dan changed=false tidak memberi tahu lagi.
    assert_eq!(w.notices(a.id).await.len(), 1);

    // Selesai dari sistem rekanan.
    let r = w
        .send(&bearer, Some(key().as_str()), &body(&a.code, "completed"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "completed");
    assert_eq!(w.status(a.id).await, "completed");
    let ev = w.events_of(a.id, "patient_order_completed").await;
    assert_eq!(ev.len(), 1);
    audit_support::assert_event_complete(&ev[0], "e_09");
    assert_eq!(
        w.notices(a.id).await,
        vec![
            notice(a.account, "registration_checked_in"),
            notice(a.account, "registration_completed")
        ]
    );

    // Negatif: check-in sesudah selesai → 3224, E-09 hasil gagal, tanpa perubahan, tercatat di log galat integrasi.
    let r = w
        .send(&bearer, Some(key().as_str()), &body(&a.code, "checked_in"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3224"), "{}", r.body);
    common::assert_gagal("POST", "/partner/v1/registration-status");
    assert_eq!(w.status(a.id).await, "completed");
    assert_eq!(w.history(a.id).await.len(), 4);
    let ev = w.events_of(a.id, "patient_order_status_rejected").await;
    assert_eq!(ev.len(), 1, "{ev:?}");
    audit_support::assert_event_complete(&ev[0], "e_09");
    assert_eq!(ev[0]["outcome"], "failure", "{}", ev[0]);
    assert_eq!(
        ev[0]["outcome_reason_code"], "transition_not_allowed",
        "{}",
        ev[0]
    );
    // Penolakan tidak memberi tahu.
    assert_eq!(w.notices(a.id).await.len(), 2);

    // Negatif: kode pesanan rekanan lain = kode tidak ada (jawaban sama, tanpa efek).
    let b = w
        .order(
            &p,
            datetime!(2005-03-01 04:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    let r_other = w
        .send(
            &other_bearer,
            Some(key().as_str()),
            &body(&b.code, "checked_in"),
        )
        .await;
    let r_none = w
        .send(
            &other_bearer,
            Some(key().as_str()),
            &body("ZZZZ9999", "checked_in"),
        )
        .await;
    assert_eq!(
        (r_other.status, rc(&r_other).as_str()),
        (422, "1001"),
        "{}",
        r_other.body
    );
    assert_eq!(
        r_other.json()["metadata"]["errors"],
        r_none.json()["metadata"]["errors"]
    );
    assert_eq!(
        r_other.json()["metadata"]["message"],
        r_none.json()["metadata"]["message"]
    );
    assert_eq!(
        r_other.json()["metadata"]["errors"][0]["field"],
        "check_in_code"
    );
    assert_eq!(
        r_other.json()["metadata"]["errors"][0]["code"],
        "unknown_check_in_code"
    );
    assert_eq!(w.status(b.id).await, "confirmed");
    assert!(
        w.events_of(b.id, "patient_order_status_rejected")
            .await
            .is_empty()
    );
    assert!(w.notices(b.id).await.is_empty());

    // Kotak notifikasi lewat API: pemilik melihat keduanya (terbaru dulu); pasien lain tidak melihatnya.
    let a_id = a.id.to_string();
    let own: Vec<_> = w
        .inbox(&a)
        .await
        .into_iter()
        .filter(|(_, _, t)| *t == a_id)
        .collect();
    assert_eq!(
        own,
        vec![
            (
                "registration_completed".to_string(),
                "patient_order".to_string(),
                a_id.clone()
            ),
            (
                "registration_checked_in".to_string(),
                "patient_order".to_string(),
                a_id.clone()
            ),
        ]
    );
    assert!(w.inbox(&b).await.iter().all(|(_, _, t)| *t != a_id));
    let log = w.error_log(other.id).await;
    assert!(
        log.iter()
            .all(|(m, c, s)| m == "registration_status" && c == "1001" && *s == 422),
        "{log:?}"
    );
    assert_eq!(log.len(), 2);

    // Negatif bentuk: kode salah bentuk, status tidak dikenal, tanpa kunci, token pasien.
    let r = w
        .send(
            &bearer,
            Some(key().as_str()),
            &body("AB12-CDI4", "checked_in"),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    assert_eq!(r.json()["metadata"]["errors"][0]["code"], "invalid_format");
    let r = w
        .send(&bearer, Some(key().as_str()), &body(&b.code, "arrived"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w
        .send(
            &bearer,
            Some(key().as_str()),
            &json!({"check_in_code": b.code, "status": "checked_in", "partner_id": other.id.to_string()}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.send(&bearer, None, &body(&b.code, "checked_in")).await;
    assert_eq!((r.status, rc(&r).as_str()), (400, "1003"), "{}", r.body);
    let patient_token = token(&w.keys.pasien, PASIEN_ISS, PASIEN_AUD, &b.sub);
    let r = w
        .send(
            &patient_token,
            Some(key().as_str()),
            &body(&b.code, "checked_in"),
        )
        .await;
    assert_eq!(r.status, 401, "{}", r.body);
    assert_eq!(w.status(b.id).await, "confirmed");

    // Negatif: selesai sebelum check-in (urutan salah) → 3224.
    let r = w
        .send(&bearer, Some(key().as_str()), &body(&b.code, "completed"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3224"), "{}", r.body);
    assert_eq!(w.status(b.id).await, "confirmed");

    // Tanggal lain: besok; dan tanggal UTC sama tetapi tanggal WIB berbeda (01:00 WIB 2 Maret) → 3223.
    let tomorrow = w
        .order(
            &p,
            datetime!(2005-03-02 02:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    let late_utc = w
        .order(
            &p,
            datetime!(2005-03-01 18:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    for o in [&tomorrow, &late_utc] {
        let r = w
            .send(&bearer, Some(key().as_str()), &body(&o.code, "checked_in"))
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3223"), "{}", r.body);
        assert_eq!(w.status(o.id).await, "confirmed");
        assert!(w.notices(o.id).await.is_empty());
        let ev = w.events_of(o.id, "patient_order_status_rejected").await;
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0]["outcome_reason_code"], "not_service_day", "{}", ev[0]);
    }
    // Tanggal UTC berbeda tetapi tanggal WIB sama (06:00 WIB 1 Maret) → diterima.
    let early_utc = w
        .order(
            &p,
            datetime!(2005-02-28 23:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    let r = w
        .send(
            &bearer,
            Some(key().as_str()),
            &body(&early_utc.code, "checked_in"),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    // Pendaftaran yang tidak berlaku: belum dibayar, dibatalkan → 3224 tanpa perubahan.
    let unpaid = w
        .order(
            &p,
            datetime!(2005-03-01 05:00 UTC),
            "Asia/Jakarta",
            Fate::AwaitingPayment,
        )
        .await;
    let cancelled = w
        .order(
            &p,
            datetime!(2005-03-01 05:00 UTC),
            "Asia/Jakarta",
            Fate::Cancelled,
        )
        .await;
    for (o, before) in [
        (&unpaid, "awaiting_payment"),
        (&cancelled, "cancelled_by_patient"),
    ] {
        let r = w
            .send(&bearer, Some(key().as_str()), &body(&o.code, "checked_in"))
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3224"), "{}", r.body);
        assert_eq!(w.status(o.id).await, before);
        assert!(w.notices(o.id).await.is_empty());
    }

    // Dua kiriman check-in bersamaan dengan kunci berbeda: satu berubah, satu changed=false; satu notifikasi.
    let c = w
        .order(
            &p,
            datetime!(2005-03-01 06:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    let (k3, k4, both) = (key(), key(), body(&c.code, "checked_in"));
    let (r1, r2) = tokio::join!(
        w.send(&bearer, Some(k3.as_str()), &both),
        w.send(&bearer, Some(k4.as_str()), &both)
    );
    assert_eq!(
        (r1.status, r2.status),
        (200, 200),
        "{} {}",
        r1.body,
        r2.body
    );
    let mut changed = [
        r1.json()["data"]["changed"].as_bool().unwrap(),
        r2.json()["data"]["changed"].as_bool().unwrap(),
    ];
    changed.sort_unstable();
    assert_eq!(changed, [false, true]);
    assert_eq!(
        w.notices(c.id).await,
        vec![notice(c.account, "registration_checked_in")]
    );
}

// trace: US-404 AC2 (akhir hari kalender rekanan), AC3 (RF-03, hanya pesanan yang sudah diterima sistem rekanan);
// PRD §3.6; AB-40; ADR-014 butir 4; ADR-007 (aman di beberapa instans); ADR-009 (E-09 pelaku sistem)
#[tokio::test]
async fn worker_completes_at_partner_day_end_and_marks_no_show_only_after_partner_received_the_order()
 {
    let w = world(None).await;
    let settings = AttendanceSweepSettings {
        interval: std::time::Duration::from_secs(60),
        batch: 200,
        max_pages: 50,
    };
    let jakarta = w.partner("Asia/Jakarta").await;
    let jayapura = w.partner("Asia/Jayapura").await;
    let start = datetime!(2003-05-10 02:00 UTC); // 09:00 WIB, 11:00 WIT

    let in_wib = w
        .order(&jakarta, start, "Asia/Jakarta", Fate::CheckedIn)
        .await;
    let in_wit = w
        .order(&jayapura, start, "Asia/Jayapura", Fate::CheckedIn)
        .await;
    let received = w
        .order(&jakarta, start, "Asia/Jakarta", Fate::Confirmed)
        .await;
    w.paid_message(jakarta.id, received.id, "delivered").await;
    let abandoned = w
        .order(&jakarta, start, "Asia/Jakarta", Fate::Confirmed)
        .await;
    w.paid_message(jakarta.id, abandoned.id, "abandoned").await;
    let not_integrated = w
        .order(&jakarta, start, "Asia/Jakarta", Fate::Confirmed)
        .await;
    let later = w
        .order(
            &jakarta,
            datetime!(2003-05-10 20:00 UTC),
            "Asia/Jakarta",
            Fate::Confirmed,
        )
        .await;
    w.paid_message(jakarta.id, later.id, "delivered").await;
    let unpaid = w
        .order(&jakarta, start, "Asia/Jakarta", Fate::AwaitingPayment)
        .await;
    // Penerima layanan anggota keluarga: pemilik akun yang diberi tahu.
    let family = w
        .order_for(&jakarta, start, "Asia/Jakarta", Fate::Confirmed, true)
        .await;
    w.paid_message(jakarta.id, family.id, "delivered").await;

    // 23:59 WIB = 01:59 WIT hari berikutnya: hanya hari WIT yang sudah berakhir.
    let before_wib_midnight = FixedClock::new(datetime!(2003-05-10 16:59 UTC));
    sweep_registration_attendance(&w.app, &before_wib_midnight, settings)
        .await
        .unwrap();
    assert_eq!(w.status(in_wib.id).await, "checked_in");
    assert_eq!(w.status(in_wit.id).await, "completed");
    // TD-2520: waktu event transisi sistem = jam aplikasi putaran (2003), bukan jam DB.
    assert_eq!(
        w.last_event_at(in_wit.id).await,
        datetime!(2003-05-10 16:59 UTC)
    );
    // Slot `received` sudah berakhir tetapi hari WIB belum: tetap Terkonfirmasi, pasien terlambat masih dapat
    // check-in di hari yang sama (KEPUTUSAN-1827, owner B).
    for o in [&received, &abandoned, &not_integrated, &later] {
        assert_eq!(w.status(o.id).await, "confirmed");
    }
    assert_eq!(w.status(unpaid.id).await, "awaiting_payment");
    assert_eq!(
        w.history(in_wit.id).await.last().unwrap(),
        &(
            "completed".to_string(),
            "system".to_string(),
            None,
            Some("partner_day_ended".to_string())
        )
    );
    audit_support::assert_event_complete(
        &w.events_of(in_wit.id, "patient_order_completed").await[0],
        "e_09",
    );
    assert_eq!(
        w.notices(in_wit.id).await,
        vec![notice(in_wit.account, "registration_completed")]
    );
    for o in [
        &in_wib,
        &received,
        &abandoned,
        &not_integrated,
        &later,
        &unpaid,
        &family,
    ] {
        assert!(w.notices(o.id).await.is_empty());
    }

    // Tengah malam WIB: hari WIB berakhir; dua putaran bersamaan = satu perubahan per pesanan.
    let midnight = FixedClock::new(datetime!(2003-05-10 17:00 UTC));
    let (r1, r2) = tokio::join!(
        sweep_registration_attendance(&w.app, &midnight, settings),
        sweep_registration_attendance(&w.app, &midnight, settings)
    );
    r1.unwrap();
    r2.unwrap();
    assert_eq!(w.status(in_wib.id).await, "completed");
    assert_eq!(w.status(received.id).await, "patient_no_show");
    for o in [&in_wib, &received] {
        assert_eq!(w.last_event_at(o.id).await, datetime!(2003-05-10 17:00 UTC));
    }
    assert_eq!(
        w.history(received.id).await.last().unwrap(),
        &(
            "patient_no_show".to_string(),
            "system".to_string(),
            None,
            Some("no_check_in".to_string())
        )
    );
    let ev = w.events_of(received.id, "patient_order_no_show").await;
    assert_eq!(ev.len(), 1);
    audit_support::assert_event_complete(&ev[0], "e_09");
    assert_eq!(ev[0]["actor_type"], "system", "{}", ev[0]);
    for o in [&in_wib, &in_wit] {
        assert_eq!(w.events_of(o.id, "patient_order_completed").await.len(), 1);
        assert_eq!(w.history(o.id).await.len(), 4);
    }
    assert_eq!(
        w.events_of(received.id, "patient_order_no_show")
            .await
            .len(),
        1
    );
    assert_eq!(w.history(received.id).await.len(), 3);
    for o in [&abandoned, &not_integrated, &later] {
        assert_eq!(w.status(o.id).await, "confirmed");
    }
    // Satu notifikasi per transisi meski dua putaran bersamaan; pesanan yang dilewati tanpa notifikasi.
    for o in [&in_wib, &in_wit] {
        assert_eq!(
            w.notices(o.id).await,
            vec![notice(o.account, "registration_completed")]
        );
    }
    assert_eq!(w.status(family.id).await, "patient_no_show");
    for o in [&received, &family] {
        assert_eq!(
            w.notices(o.id).await,
            vec![notice(o.account, "registration_no_show")]
        );
    }
    for o in [&abandoned, &not_integrated, &later, &unpaid] {
        assert!(w.notices(o.id).await.is_empty());
    }

    // Slot `later` (03:00 WIB 11 Mei) sudah berakhir tetapi hari 11 Mei WIB belum: tetap Terkonfirmasi.
    let after_later_slot = FixedClock::new(datetime!(2003-05-10 20:30 UTC));
    sweep_registration_attendance(&w.app, &after_later_slot, settings)
        .await
        .unwrap();
    assert_eq!(w.status(later.id).await, "confirmed");
    // Tengah malam WIB sesudah 11 Mei: pesanan yang diterima rekanan menjadi tidak hadir.
    let next_day = FixedClock::new(datetime!(2003-05-11 17:00 UTC));
    sweep_registration_attendance(&w.app, &next_day, settings)
        .await
        .unwrap();
    assert_eq!(w.status(later.id).await, "patient_no_show");
    assert_eq!(w.status(abandoned.id).await, "confirmed");
    assert_eq!(w.status(not_integrated.id).await, "confirmed");
    assert_eq!(
        w.notices(later.id).await,
        vec![notice(later.account, "registration_no_show")]
    );
    // Putaran ulang sesudahnya tidak memberi tahu lagi.
    sweep_registration_attendance(&w.app, &next_day, settings)
        .await
        .unwrap();
    for o in [&in_wib, &in_wit, &received, &family, &later] {
        assert_eq!(w.notices(o.id).await.len(), 1);
    }

    // Kebersihan: pesan outbox sintetis dihapus (tidak pernah pending).
    sqlx::query("DELETE FROM app.integration_outbox WHERE entity_id = ANY($1)")
        .bind(vec![received.id, abandoned.id, later.id, family.id])
        .execute(&w.app)
        .await
        .unwrap();
}
