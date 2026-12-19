//! Pengingat jadwal (US-1002) terhadap PostgreSQL efemeral sungguhan (role runtime `rs_api`, PB-08 seed migrasi US-812:
//! `reminder_1` = 24 jam, `reminder_2` = 1 jam). Pesanan pendaftaran klinik/lab "Terkonfirmasi" ditulis langsung lewat
//! tabel modul (jalur pembayaran belum ada, PT-36; pola `confirm` di `ordering_clinic_lab_registration`), lalu satu putaran
//! pekerja `sweep_appointment_reminders` dijalankan dengan jam aplikasi tetap.
//!
//! Skenario: pengingat 24 jam dan 1 jam masing-masing sekali (email + kotak notifikasi, tujuan pesanan, isi hanya kode
//! dan ID), pemesanan setelah waktu pengingat pertama lewat hanya mendapat pengingat berikutnya (AC2), pesanan
//! dibatalkan, belum dibayar, atau sudah mulai tidak diingatkan (AC3), pekerja tertunda hanya mengirim pengingat terdekat,
//! dua putaran bersamaan tetap satu pengingat, dan pemilik tanpa akun aktif tidak diberi tahu.
//!
//! Isolasi (DB dipakai bersama secara paralel): setiap test memakai jadwal di tahun berbeda (2081-2086) sehingga
//! putaran test hanya melihat pesanannya sendiri; semua pemeriksaan per pesanan/akun, bukan hitungan global.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use foundation::{FixedClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::modules::ordering::api::{OrderingError, sweep_appointment_reminders};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

const BATCH: i64 = 200;

async fn pool() -> PgPool {
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap_or_else(|_| {
            panic!("RS_TEST_DB_APP_URL tidak diset: jalankan lewat `bash scripts/db-ephemeral.sh cargo test ...`")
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

/// Enam karakter alfabet nomor pesanan (tanpa I, L, O, U).
fn random_code(n: usize) -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter()
        .map(|x| char::from(ALPHABET[usize::from(x & 31)]))
        .collect()
}

struct Order {
    account_id: Uuid,
    patient_id: Uuid,
    order_id: Uuid,
}

/// Status akhir pesanan sintetis.
#[derive(Clone, Copy)]
enum Fate {
    /// "Menunggu pembayaran" saja.
    AwaitingPayment,
    /// "Terkonfirmasi" pada waktu ini.
    Confirmed(OffsetDateTime),
    /// "Terkonfirmasi" lalu "Dibatalkan pasien".
    Cancelled(OffsetDateTime),
}

#[allow(clippy::too_many_arguments)] // satu baris riwayat status lengkap
async fn event(
    app: &PgPool,
    order: Uuid,
    kind: &str,
    version: i32,
    from: Option<&str>,
    to: &str,
    actor_account: Option<Uuid>,
    at: OffsetDateTime,
) {
    let actor = if actor_account.is_some() {
        "patient"
    } else {
        "system"
    };
    sqlx::query(
        "INSERT INTO app.order_status_event \
           (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, actor_account_id, \
            correlation_id, created_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(new_id())
    .bind(order)
    .bind(kind)
    .bind(version)
    .bind(from)
    .bind(to)
    .bind(actor)
    .bind(actor_account)
    .bind(new_id())
    .bind(at)
    .execute(app)
    .await
    .unwrap();
    if version == 1 {
        sqlx::query(
            "INSERT INTO app.order_state (patient_order_id, status, version) VALUES ($1, $2, 1)",
        )
        .bind(order)
        .bind(to)
        .execute(app)
        .await
        .unwrap();
    } else {
        // Sejak US-802 slice 2 Terkonfirmasi dari Menunggu pembayaran wajib punya tangkapan dana.
        if to == "confirmed" && matches!(from, Some("awaiting_payment" | "expired")) {
            common::patient_order_capture_fixture(order).await;
        }
        sqlx::query(
            "UPDATE app.order_state SET status = $2, version = $3, updated_at = now() \
              WHERE patient_order_id = $1 AND version = $3 - 1",
        )
        .bind(order)
        .bind(to)
        .bind(version)
        .execute(app)
        .await
        .unwrap();
    }
}

/// Pasien baru dengan satu pendaftaran `kind` berjadwal `start` dan nasib `fate`.
async fn order(app: &PgPool, kind: &str, start: OffsetDateTime, fate: Fate) -> Order {
    let (account_id, patient_id, recipient, partner, service, offer, order_id) = (
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
        new_id(),
    );
    let sub = format!("pasien-ingat-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
    )
    .bind(account_id)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.patient (id, account_id, processing_status, profile_confirmed_at) \
         VALUES ($1, $2, 'normal', now())",
    )
    .bind(patient_id)
    .bind(account_id)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
         VALUES ($1, $2, true, 'Pasien Pengingat Sintetis', DATE '1990-01-01', 'female')",
    )
    .bind(recipient)
    .bind(patient_id)
    .execute(app)
    .await
    .unwrap();
    let partner_type = if kind == "lab_registration" {
        "lab"
    } else {
        "clinic"
    };
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                  time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, $3, 'Jl. Contoh No. 3', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .bind(format!("Rekanan Pengingat {}", random_hex(4)))
    .bind(partner_type)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.service_type (id, code, name) VALUES ($1, $2, 'Pemeriksaan umum')",
    )
    .bind(service)
    .bind(format!("ingat_{}", random_hex(6)))
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id, onsite_available) \
         VALUES ($1, $2, $3, true)",
    )
    .bind(offer)
    .bind(partner)
    .bind(service)
    .execute(app)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.patient_order (id, created_by, order_number, order_kind, patient_id, care_recipient_id, \
                                        partner_id, client_request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(order_id)
    .bind(account_id)
    .bind(format!("RS-810101-{}", random_code(6)))
    .bind(kind)
    .bind(patient_id)
    .bind(recipient)
    .bind(partner)
    .bind(new_id())
    .execute(app)
    .await
    .unwrap();
    let booked = match fate {
        Fate::AwaitingPayment => start - Duration::days(3),
        Fate::Confirmed(at) | Fate::Cancelled(at) => at - Duration::minutes(5),
    };
    event(
        app,
        order_id,
        kind,
        1,
        None,
        "awaiting_payment",
        Some(account_id),
        booked,
    )
    .await;
    sqlx::query(
        "INSERT INTO app.appointment (id, patient_order_id, order_kind, partner_id, partner_service_offer_id, \
                                      partner_service_external_id, partner_slot_external_id, service_name_snapshot, \
                                      scheduled_start_at, scheduled_end_at, time_zone, check_in_code) \
         VALUES ($1, $2, $3, $4, $5, 'svc-umum', $6, 'Pemeriksaan umum', $7, $8, 'Asia/Jakarta', $9)",
    )
    .bind(new_id())
    .bind(order_id)
    .bind(kind)
    .bind(partner)
    .bind(offer)
    .bind(format!("slot-{}", random_hex(4)))
    .bind(start)
    .bind(start + Duration::minutes(30))
    .bind(random_code(8))
    .execute(app)
    .await
    .unwrap();
    match fate {
        Fate::AwaitingPayment => {}
        Fate::Confirmed(at) => {
            event(
                app,
                order_id,
                kind,
                2,
                Some("awaiting_payment"),
                "confirmed",
                None,
                at,
            )
            .await;
        }
        Fate::Cancelled(at) => {
            event(
                app,
                order_id,
                kind,
                2,
                Some("awaiting_payment"),
                "confirmed",
                None,
                at,
            )
            .await;
            event(
                app,
                order_id,
                kind,
                3,
                Some("confirmed"),
                "cancelled_by_patient",
                Some(account_id),
                at + Duration::hours(1),
            )
            .await;
        }
    }
    Order {
        account_id,
        patient_id,
        order_id,
    }
}

/// Lingkup pengingat yang tercatat untuk pesanan: `(reminder_key, outcome)` urut lingkup.
async fn recorded(app: &PgPool, order: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT reminder_key, outcome FROM app.order_reminder WHERE patient_order_id = $1 ORDER BY reminder_key",
    )
    .bind(order)
    .fetch_all(app)
    .await
    .unwrap()
}

/// Notifikasi di dalam aplikasi untuk akun: `(event_type, template_code, target_type, target_id, params)`.
async fn inbox(
    app: &PgPool,
    account: Uuid,
) -> Vec<(String, String, Option<String>, Option<Uuid>, String)> {
    sqlx::query_as(
        "SELECT event_type, template_code, target_type, target_id, params::text \
           FROM app.in_app_notification WHERE recipient_account_id = $1 ORDER BY created_at, id",
    )
    .bind(account)
    .fetch_all(app)
    .await
    .unwrap()
}

/// Job email notifikasi pasien untuk akun (payload hanya kode kejadian dan ID akun).
async fn email_jobs(app: &PgPool, account: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload::text FROM app.job WHERE job_type = 'notification_email' AND dedupe_key LIKE $1 \
          ORDER BY created_at, id",
    )
    .bind(format!("%:{}", account.hyphenated()))
    .fetch_all(app)
    .await
    .unwrap()
}

async fn sweep(app: &PgPool, at: OffsetDateTime) {
    let r = sweep_appointment_reminders(app, &FixedClock::new(at), BATCH)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
}

fn pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

// trace: US-1002 AC1 (PB-08 24 jam dan 1 jam sebelum jadwal; matriks EP-10 email + di dalam aplikasi), TC-US-1002-1,
// AB-73 (isi tanpa data kesehatan: hanya kode kejadian dan ID pesanan), ADR-007 (idempoten per lingkup)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reminders_fire_24h_and_1h_before_the_schedule_once_each() {
    let app = pool().await;
    let start = datetime!(2081-03-10 02:00:00 UTC);
    let o = order(
        &app,
        "clinic_registration",
        start,
        Fate::Confirmed(start - Duration::days(3)),
    )
    .await;

    sweep(&app, start - Duration::hours(24) - Duration::minutes(1)).await;
    assert!(recorded(&app, o.order_id).await.is_empty());
    assert!(inbox(&app, o.account_id).await.is_empty());

    sweep(&app, start - Duration::hours(24)).await;
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_1", "sent")])
    );
    let items = inbox(&app, o.account_id).await;
    assert_eq!(items.len(), 1);
    let (event, template, target_type, target_id, params) = &items[0];
    assert_eq!(
        (
            event.as_str(),
            template.as_str(),
            target_type.as_deref(),
            *target_id
        ),
        (
            "appointment_reminder",
            "appointment_reminder",
            Some("patient_order"),
            Some(o.order_id)
        )
    );
    assert_eq!(params, "{}");
    let jobs = email_jobs(&app, o.account_id).await;
    assert_eq!(jobs.len(), 1);
    assert!(jobs[0].contains("appointment_reminder"), "{}", jobs[0]);
    assert!(
        !jobs[0].contains("Pemeriksaan"),
        "isi tanpa nama layanan: {}",
        jobs[0]
    );

    // Putaran berikutnya sebelum 1 jam: tidak ada yang baru (idempoten).
    sweep(&app, start - Duration::hours(24)).await;
    sweep(&app, start - Duration::hours(2)).await;
    assert_eq!(inbox(&app, o.account_id).await.len(), 1);

    // Email pertama sudah terkirim (job selesai) sebelum pengingat kedua.
    sqlx::query(
        "UPDATE app.job SET status = 'succeeded', finished_at = now() \
          WHERE job_type = 'notification_email' AND dedupe_key LIKE $1",
    )
    .bind(format!("%:{}", o.account_id.hyphenated()))
    .execute(&app)
    .await
    .unwrap();
    sweep(&app, start - Duration::hours(1) + Duration::seconds(30)).await;
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_1", "sent"), ("reminder_2", "sent")])
    );
    assert_eq!(inbox(&app, o.account_id).await.len(), 2);
    assert_eq!(email_jobs(&app, o.account_id).await.len(), 2);

    // Sesudah keduanya, dan setelah jadwal mulai: tidak ada pengingat lagi.
    sweep(&app, start - Duration::minutes(10)).await;
    sweep(&app, start + Duration::minutes(10)).await;
    assert_eq!(inbox(&app, o.account_id).await.len(), 2);
}

// trace: US-1002 AC2 (dipesan setelah waktu pengingat pertama lewat: hanya pengingat yang belum lewat), TC-US-1002-2;
// pendaftaran lab ikut diingatkan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn booking_after_the_first_reminder_time_only_gets_the_remaining_one() {
    let app = pool().await;
    let start = datetime!(2082-05-20 03:00:00 UTC);
    let o = order(
        &app,
        "lab_registration",
        start,
        Fate::Confirmed(start - Duration::hours(10)),
    )
    .await;
    for at in [
        start - Duration::hours(10),
        start - Duration::hours(9),
        start - Duration::hours(2),
    ] {
        sweep(&app, at).await;
    }
    assert!(recorded(&app, o.order_id).await.is_empty());
    assert!(inbox(&app, o.account_id).await.is_empty());

    sweep(&app, start - Duration::minutes(45)).await;
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_2", "sent")])
    );
    let items = inbox(&app, o.account_id).await;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].3, Some(o.order_id));
    sweep(&app, start - Duration::minutes(5)).await;
    assert_eq!(recorded(&app, o.order_id).await.len(), 1);
    assert_eq!(inbox(&app, o.account_id).await.len(), 1);
}

// trace: US-1002 AC3 (layanan dibatalkan tidak diingatkan), TC-US-1002-3; NEG: belum dibayar (bukan "Terkonfirmasi"),
// jadwal sudah mulai
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_unpaid_or_started_orders_are_never_reminded() {
    let app = pool().await;
    let start = datetime!(2083-07-01 01:00:00 UTC);
    let cancelled = order(
        &app,
        "clinic_registration",
        start,
        Fate::Cancelled(start - Duration::days(2)),
    )
    .await;
    let unpaid = order(&app, "clinic_registration", start, Fate::AwaitingPayment).await;
    // Jadwal sudah mulai sebelum putaran pertama.
    let started = order(
        &app,
        "clinic_registration",
        start - Duration::hours(25),
        Fate::Confirmed(start - Duration::days(3)),
    )
    .await;
    for at in [
        start - Duration::hours(24),
        start - Duration::hours(1),
        start - Duration::minutes(1),
    ] {
        sweep(&app, at).await;
    }
    for o in [&cancelled, &unpaid, &started] {
        assert!(recorded(&app, o.order_id).await.is_empty());
        assert!(inbox(&app, o.account_id).await.is_empty());
        assert!(email_jobs(&app, o.account_id).await.is_empty());
    }
}

// trace: US-1002 (pekerja tertunda: hanya pengingat terdekat, yang lama dilewati dan tidak menyusul)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delayed_worker_sends_only_the_nearest_reminder() {
    let app = pool().await;
    let start = datetime!(2084-09-15 04:00:00 UTC);
    let o = order(
        &app,
        "clinic_registration",
        start,
        Fate::Confirmed(start - Duration::days(4)),
    )
    .await;
    sweep(&app, start - Duration::minutes(30)).await;
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_1", "skipped"), ("reminder_2", "sent")])
    );
    assert_eq!(inbox(&app, o.account_id).await.len(), 1);
    assert_eq!(email_jobs(&app, o.account_id).await.len(), 1);
    sweep(&app, start - Duration::minutes(20)).await;
    assert_eq!(inbox(&app, o.account_id).await.len(), 1);
}

// trace: US-1002 AC1, TC-US-1002-4, ADR-007 (job idempoten; beberapa instans worker): putaran bersamaan tetap satu
// pengingat per pesanan
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_rounds_send_a_single_reminder() {
    let app = pool().await;
    let start = datetime!(2085-11-02 05:00:00 UTC);
    let mut orders = Vec::new();
    for _ in 0..3 {
        orders.push(
            order(
                &app,
                "clinic_registration",
                start,
                Fate::Confirmed(start - Duration::days(2)),
            )
            .await,
        );
    }
    let at = start - Duration::hours(23);
    let clock = FixedClock::new(at);
    let (a, b, c) = tokio::join!(
        sweep_appointment_reminders(&app, &clock, BATCH),
        sweep_appointment_reminders(&app, &clock, BATCH),
        sweep_appointment_reminders(&app, &clock, BATCH),
    );
    let total: usize = [a, b, c].into_iter().map(|r| r.unwrap().sent).sum();
    assert_eq!(total, 3);
    for o in &orders {
        assert_eq!(
            recorded(&app, o.order_id).await,
            pairs(&[("reminder_1", "sent")])
        );
        assert_eq!(inbox(&app, o.account_id).await.len(), 1);
        assert_eq!(email_jobs(&app, o.account_id).await.len(), 1);
    }
}

// trace: US-1002 NEG: pemilik pesanan sudah tidak punya data pasien aktif (terhapus) → tidak ada notifikasi, lingkup
// dicatat dilewati sehingga tidak dicoba terus
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleted_patient_is_not_notified_and_not_retried() {
    let app = pool().await;
    let start = datetime!(2086-01-20 06:00:00 UTC);
    let o = order(
        &app,
        "clinic_registration",
        start,
        Fate::Confirmed(start - Duration::days(2)),
    )
    .await;
    sqlx::query(
        "UPDATE app.patient SET deleted_at = now(), delete_reason = 'uji pengingat' WHERE id = $1",
    )
    .bind(o.patient_id)
    .execute(&app)
    .await
    .unwrap();
    sweep(&app, start - Duration::hours(24)).await;
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_1", "skipped")])
    );
    assert!(inbox(&app, o.account_id).await.is_empty());
    assert!(email_jobs(&app, o.account_id).await.is_empty());
}

// trace: TD-775 NEG (demo: `appointment_reminder_round_failed` "database tidak tersedia" tiap putaran). Pool pekerja
// yang semua koneksinya dipegang pihak lain membuat putaran gagal-tertutup sebagai `Database` tanpa mencatat atau
// mengirim pengingat; begitu koneksi tersedia lagi, putaran berikutnya mengirim pengingat yang tertunda.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starved_worker_pool_fails_the_round_closed_and_the_next_round_catches_up() {
    let app = pool().await;
    let start = datetime!(2087-04-12 02:00:00 UTC);
    let o = order(
        &app,
        "clinic_registration",
        start,
        Fate::Confirmed(start - Duration::days(2)),
    )
    .await;
    let url = EnvSource::from_process()
        .required_secret("RS_TEST_DB_APP_URL")
        .unwrap();
    let starved = PgPoolOptions::new()
        .max_connections(1)
        .acquire_timeout(std::time::Duration::from_millis(300))
        .connect(url.expose())
        .await
        .unwrap();
    let held = starved.acquire().await.unwrap();
    let at = start - Duration::hours(24);
    let err = sweep_appointment_reminders(&starved, &FixedClock::new(at), BATCH)
        .await
        .unwrap_err();
    assert!(matches!(err, OrderingError::Database), "{err}");
    assert!(recorded(&app, o.order_id).await.is_empty());
    assert!(inbox(&app, o.account_id).await.is_empty());
    drop(held);
    let r = sweep_appointment_reminders(&starved, &FixedClock::new(at), BATCH)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    assert_eq!(
        recorded(&app, o.order_id).await,
        pairs(&[("reminder_1", "sent")])
    );
}

// trace: TD-775 (penyebab), skema fisik §10.3 (worker 10 koneksi per instans, 2 instans): anggaran koneksi satu proses
// worker (pool bersama + pool pengambil event + koneksi kunci) dikali dua instans tidak melampaui batas koneksi role
// `rs_worker` di database sungguhan. Sebelum TD-775 tiap pekerja punya pool sendiri (kapasitas lebih dari 20 per
// proses) sehingga pekerja yang jarang berjalan kehabisan koneksi.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_connection_budget_fits_the_rs_worker_role_limit() {
    let app = pool().await;
    let limit: i32 = sqlx::query_scalar(
        "SELECT rolconnlimit FROM pg_catalog.pg_roles WHERE rolname = 'rs_worker'",
    )
    .fetch_one(&app)
    .await
    .unwrap();
    assert!(
        limit > 0,
        "rs_worker harus punya batas koneksi, dapat {limit}"
    );
    let budget = i32::try_from(rs_backend::cli::WORKER_CONNECTION_BUDGET).unwrap();
    assert!(
        2 * budget <= limit,
        "anggaran {budget} x 2 instans > batas {limit}"
    );
    assert_eq!(
        i32::try_from(rs_backend::cli::WORKER_CONNECTIONS_PER_INSTANCE).unwrap() * 2,
        limit
    );
}
