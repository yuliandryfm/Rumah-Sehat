//! CR-055 Beranda staf backoffice (keputusan pemilik "B" Telegram 2026-12-08): `GET /backoffice/v1/work-queue-summary`,
//! `GET /backoffice/v1/me/decision-summary` (modul `identity`, angka dari `profile::api` dan `corporate::api`), dan
//! `GET /backoffice/v1/overdue-invoice-summary` beserta saringan `status` daftar invoice Keuangan (modul `corporate`),
//! lewat proses `api` lengkap (router produksi, resolver akun sungguhan) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`). Tanpa variabel `RS_TEST_DB_*` test GAGAL. Data sintetis, dibuat
//! langsung lewat SQL (pola `corporate_home.rs`); jam aplikasi `FixedClock` supaya batas hari WIB dapat diuji persis.
//!
//! Angka antrean dan invoice lewat jatuh tempo bersifat global (lintas perusahaan dan pasien), jadi semua test berkas
//! ini berjalan berurutan (`SERIAL`; fixture keputusan sempat membuat item menunggu sesaat) dan test angka global
//! membandingkan selisih sebelum/sesudah data dibuat.
//!
//! Negatif yang dicakup: keputusan staf lain, pembatalan, langkah Layanan Pelanggan, dan pencatatan sendiri tidak
//! dihitung; keputusan di luar jendela 7 hari WIB tidak dihitung; jatuh tempo hari ini belum lewat; invoice Dibatalkan
//! dan perusahaan dengan dokumen belum lengkap tidak dihitung; antrean/jenis keputusan disaring per sub-peran; tanpa
//! token, token realm lain, akun nonaktif `401`; sub-peran lain `403`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;

use common::{ADMIN_AUD, ADMIN_ISS, KORPORAT_AUD, KORPORAT_ISS, Resp, TestKeys, token};
use foundation::{FixedClock, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::app::{AppServices, AppState};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use time::macros::{date, datetime};
use time::{Date, Duration, OffsetDateTime};

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const QUEUES: &str = "/backoffice/v1/work-queue-summary";
const DECISIONS: &str = "/backoffice/v1/me/decision-summary";
const OVERDUE: &str = "/backoffice/v1/overdue-invoice-summary";
const INVOICES: &str = "/backoffice/v1/corporate-invoices";
/// Total harga terkunci satu pesanan fixture: 10 peserta x Rp110.000 + PPN 11% (pola harness isolasi).
const INVOICE_TOTAL: i64 = 1_221_000;
/// 23:59:59 WIB, 10 November 2026.
const LAST_SECOND_OF_NOV_10_WIB: OffsetDateTime = datetime!(2026-11-10 16:59:59 UTC);
/// 00:00:00 WIB, 11 November 2026.
const MIDNIGHT_NOV_11_WIB: OffsetDateTime = datetime!(2026-11-10 17:00:00 UTC);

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

/// Waktu yang sangat lama dan unik per pemanggilan (untuk "terlama" antrean global).
fn ancient() -> OffsetDateTime {
    let mut b = [0u8; 4];
    crypto::fill_random(&mut b).unwrap();
    datetime!(1991-01-01 00:00 UTC) + Duration::seconds(i64::from(u32::from_le_bytes(b) % 86_400))
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    clock: Arc<FixedClock>,
}

struct Staff {
    id: Uuid,
    token: String,
}

async fn world(now: OffsetDateTime) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let keys = TestKeys::generate();
    let clock = Arc::new(FixedClock::new(now));
    let files = Arc::new(common::unused_file_storage());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock) as Arc<dyn foundation::Clock>,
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
    World {
        addr,
        keys,
        app,
        clock,
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

impl World {
    async fn staff(&self, roles: &[&str]) -> Staff {
        self.staff_with_status(roles, "active").await
    }

    async fn staff_with_status(&self, roles: &[&str], status: &str) -> Staff {
        let id = new_id();
        let sub = format!("uji-beranda-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, full_name) \
             VALUES ($1, 'rs_admin', 'admin', $2, $3, $4, now(), 'Admin Sintetis')",
        )
        .bind(id)
        .bind(&sub)
        .bind(format!("{sub}@example.com"))
        .bind(status)
        .execute(&self.app)
        .await
        .unwrap();
        for r in roles {
            sqlx::query(
                "WITH r AS (INSERT INTO app.rs_admin_role (id, account_id, sub_role) VALUES ($1, $2, $3) RETURNING account_id) INSERT INTO app.rs_admin_app_access (id, account_id, app) SELECT uuidv7(), r.account_id, v.app FROM r CROSS JOIN (VALUES ('patient_app'), ('practitioner_app'), ('corporate_web'), ('partner_portal'), ('public_site'), ('general')) AS v(app) ON CONFLICT (account_id, app) WHERE deleted_at IS NULL DO NOTHING",
            )
            .bind(new_id())
            .bind(id)
            .bind(*r)
            .execute(&self.app)
            .await
            .unwrap();
        }
        Staff {
            id,
            token: token(&self.keys.admin, ADMIN_ISS, ADMIN_AUD, &sub),
        }
    }

    /// Staf aktif dengan sub-peran `roles` dan hanya aplikasi Back Office `apps` (CR-063).
    async fn staff_with_apps(&self, roles: &[&str], apps: &[&str]) -> Staff {
        let who = self.staff(roles).await;
        sqlx::query(
            "UPDATE app.rs_admin_app_access SET deleted_at = now(), deleted_by = $1, delete_reason = 'uji_cr063', updated_at = now() \
             WHERE account_id = $1 AND deleted_at IS NULL AND NOT (app = ANY($2))",
        )
        .bind(who.id)
        .bind(apps)
        .execute(&self.app)
        .await
        .unwrap();
        who
    }

    /// GET dengan token `who`; envelope diperiksa dengan jalur OpenAPI `spec`.
    async fn get_as(&self, token: Option<&str>, path: &str, spec: &str) -> Resp {
        let h = token.map(|t| format!("Authorization: Bearer {t}"));
        let extra: Vec<&str> = h.iter().map(String::as_str).collect();
        let r = common::request(self.addr, "GET", path, &extra).await;
        common::assert_envelope("GET", spec, &r);
        r
    }

    async fn get(&self, who: &Staff, path: &str) -> Value {
        let spec = path.split('?').next().unwrap();
        let r = self.get_as(Some(&who.token), path, spec).await;
        assert_eq!(r.status, 200, "{path}: {}", r.body);
        assert_eq!(r.header("cache-control"), Some("no-store"), "{path}");
        r.json()["data"].clone()
    }
}

// ----- fixture verifikasi identitas (tabel modul profile) -----

async fn stored_file(pool: &PgPool) -> Uuid {
    let file = new_id();
    sqlx::query(
        "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
         VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
    )
    .bind(file)
    .bind(format!("uji/{}", random_hex(12)))
    .execute(pool)
    .await
    .unwrap();
    file
}

fn envelope_bytes() -> Vec<u8> {
    let mut b = vec![1u8];
    b.extend(std::iter::repeat_n(7u8, 40));
    b
}

/// Pengajuan identitas "Menunggu verifikasi" yang diajukan pada `submitted_at`; mengembalikan ID permintaan.
async fn pending_identity(pool: &PgPool, submitted_at: OffsetDateTime) -> Uuid {
    let (account, patient, recipient, key, doc, request) =
        (new_id(), new_id(), new_id(), new_id(), new_id(), new_id());
    let sub = format!("pasien-beranda-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
    )
    .bind(account)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.patient (id, account_id, processing_status) VALUES ($1, $2, 'normal')",
    )
    .bind(patient)
    .bind(account)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
         VALUES ($1, $2, true, 'Pasien Beranda Sintetis', DATE '1990-01-01', 'female')",
    )
    .bind(recipient)
    .bind(patient)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'identity_document', $2, '\\x01', 'uji')",
    )
    .bind(key)
    .bind(doc)
    .execute(pool)
    .await
    .unwrap();
    let file = stored_file(pool).await;
    let mut bidx = [0u8; 32];
    crypto::fill_random(&mut bidx).unwrap();
    sqlx::query(
        "INSERT INTO app.identity_document (id, care_recipient_id, document_type, nik_enc, nik_bidx, \
                                            nik_bidx_key_version, nik_last4, data_key_id, file_id) \
         VALUES ($1, $2, 'ktp', $3, $4, 1, '1234', $5, $6)",
    )
    .bind(doc)
    .bind(recipient)
    .bind(envelope_bytes())
    .bind(bidx.to_vec())
    .bind(key)
    .bind(file)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request (id, created_at, care_recipient_id, identity_document_id, trigger_type) \
         VALUES ($1, $2, $3, $4, 'document_submitted')",
    )
    .bind(request)
    .bind(submitted_at)
    .bind(recipient)
    .bind(doc)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request_status_event \
           (id, identity_verification_request_id, version, to_status, actor_type, actor_account_id, correlation_id, created_at) \
         VALUES ($1, $2, 1, 'pending', 'patient', $3, $4, $5)",
    )
    .bind(new_id())
    .bind(request)
    .bind(account)
    .bind(new_id())
    .bind(submitted_at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.identity_verification_request_state (identity_verification_request_id, status, version) \
         VALUES ($1, 'pending', 1)",
    )
    .bind(request)
    .execute(pool)
    .await
    .unwrap();
    request
}

/// Keputusan (atau pembatalan) staf `actor` atas pengajuan menunggu pada `at`.
async fn decide_identity(pool: &PgPool, request: Uuid, actor: Uuid, to: &str, at: OffsetDateTime) {
    let reason = (to == "rejected").then_some("photo_unreadable");
    sqlx::query(
        "INSERT INTO app.identity_verification_request_status_event \
           (id, identity_verification_request_id, version, from_status, to_status, reason_code, actor_type, \
            actor_account_id, correlation_id, created_at) \
         VALUES ($1, $2, 2, 'pending', $3, $4, 'rs_admin', $5, $6, $7)",
    )
    .bind(new_id())
    .bind(request)
    .bind(to)
    .bind(reason)
    .bind(actor)
    .bind(new_id())
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.identity_verification_request_state SET status = $2, version = 2 \
         WHERE identity_verification_request_id = $1",
    )
    .bind(request)
    .bind(to)
    .execute(pool)
    .await
    .unwrap();
}

async fn identity_decision(pool: &PgPool, actor: Uuid, to: &str, at: OffsetDateTime) {
    let request = pending_identity(pool, at - Duration::hours(1)).await;
    decide_identity(pool, request, actor, to, at).await;
}

// ----- fixture modul corporate -----

async fn company(pool: &PgPool, status: &str, submitted_at: OffsetDateTime) -> Uuid {
    let id = new_id();
    sqlx::query(
        "INSERT INTO app.corporate_client (id, legal_name, nib, npwp, office_address, office_phone, status, origin, submitted_at) \
         VALUES ($1, $2, $3, $4, 'Jl. Uji Beranda No. 1', '0210000000', $5, 'self_registered', $6)",
    )
    .bind(id)
    .bind(format!("PT Beranda Staf {}", random_hex(4).to_uppercase()))
    .bind(format!("NIB{}", random_hex(8)))
    .bind(format!("NPWP{}", random_hex(8)))
    .bind(status)
    .bind(submitted_at)
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn company_documents(pool: &PgPool, client: Uuid, kinds: &[&str]) {
    for kind in kinds {
        let file = stored_file(pool).await;
        sqlx::query(
            "INSERT INTO app.corporate_client_document (id, corporate_client_id, document_kind, stored_file_id) \
             VALUES ($1, $2, $3, $4)",
        )
        .bind(new_id())
        .bind(client)
        .bind(*kind)
        .bind(file)
        .execute(pool)
        .await
        .unwrap();
    }
}

async fn company_decision(pool: &PgPool, decider: Uuid, at: OffsetDateTime) {
    let client = company(pool, "active", at - Duration::days(1)).await;
    sqlx::query(
        "INSERT INTO app.corporate_verification_decision \
           (id, created_at, created_by, corporate_client_id, submission_round, decision, decided_by) \
         VALUES ($1, $2, $3, $4, 1, 'approved', $3)",
    )
    .bind(new_id())
    .bind(at)
    .bind(decider)
    .bind(client)
    .execute(pool)
    .await
    .unwrap();
}

/// Permintaan pemulihan akses HR dengan riwayat `steps` (`(status, pelaku staf, waktu)`, sesudah `new`), proyeksi di
/// versi terakhir dengan `updated_at` = waktu langkah terakhir (atau `new_at`).
async fn recovery_request(
    pool: &PgPool,
    new_at: OffsetDateTime,
    steps: &[(&str, Uuid, OffsetDateTime)],
) -> Uuid {
    let client = company(pool, "active", new_at - Duration::days(30)).await;
    let (hr, member, request, key) = (new_id(), new_id(), new_id(), new_id());
    let sub = format!("hr-beranda-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
    )
    .bind(hr)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id, created_at) \
         VALUES ($1, $2, $3, now() - interval '30 days')",
    )
    .bind(member)
    .bind(hr)
    .bind(client)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
         VALUES ($1, 'corporate_access_recovery', $2, '\\x01', 'uji')",
    )
    .bind(key)
    .bind(request)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_access_recovery_request \
           (id, created_at, corporate_client_id, hr_account_id, corporate_member_id, channel, reason_code, \
            requester_name_enc, data_key_id) \
         VALUES ($1, now() - interval '1 hour', $2, $3, $4, 'public_form', 'lost_number', $5, $6)",
    )
    .bind(request)
    .bind(client)
    .bind(hr)
    .bind(member)
    .bind(envelope_bytes())
    .bind(key)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_access_recovery_request_status_event \
           (id, request_id, version, to_status, actor_type, correlation_id, created_at) \
         VALUES ($1, $2, 1, 'new', 'anonymous', $3, $4)",
    )
    .bind(new_id())
    .bind(request)
    .bind(new_id())
    .bind(new_at)
    .execute(pool)
    .await
    .unwrap();
    let (mut from, mut version, mut last_at) = ("new".to_string(), 1_i32, new_at);
    for (to, actor, at) in steps {
        version += 1;
        let reason = matches!(*to, "rejected" | "cancelled").then_some("staff_decision");
        sqlx::query(
            "INSERT INTO app.corporate_access_recovery_request_status_event \
               (id, request_id, version, from_status, to_status, reason_code, actor_type, actor_account_id, \
                correlation_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, 'rs_admin', $7, $8, $9)",
        )
        .bind(new_id())
        .bind(request)
        .bind(version)
        .bind(&from)
        .bind(*to)
        .bind(reason)
        .bind(*actor)
        .bind(new_id())
        .bind(*at)
        .execute(pool)
        .await
        .unwrap();
        from = (*to).to_string();
        last_at = *at;
    }
    sqlx::query(
        "INSERT INTO app.corporate_access_recovery_request_state \
           (request_id, status, version, hr_account_id, corporate_client_id, updated_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(request)
    .bind(&from)
    .bind(version)
    .bind(hr)
    .bind(client)
    .bind(last_at)
    .execute(pool)
    .await
    .unwrap();
    request
}

/// Mutasi bank dicatat `recorder` pada `at` (menunggu persetujuan); mengembalikan ID mutasi.
async fn pending_entry(pool: &PgPool, recorder: Uuid, at: OffsetDateTime) -> Uuid {
    let id = new_id();
    let reference = format!("REF{}", random_hex(8).to_uppercase());
    let file = stored_file(pool).await;
    let value_date = date!(2026 - 11 - 01);
    sqlx::query(
        "INSERT INTO app.bank_statement_entry (id, created_by, destination_bank_name, destination_account_number, \
                                               value_date, bank_reference, amount_idr, payer_name, payer_account_last4, \
                                               proof_stored_file_id) \
         VALUES ($1, $2, 'Bank Contoh Uji', '0000012345', $3, $4, 100000, 'PT Pembayar Sintetis', '1234', $5)",
    )
    .bind(id)
    .bind(recorder)
    .bind(value_date)
    .bind(&reference)
    .bind(file)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.bank_statement_entry_status_event \
           (id, bank_statement_entry_id, version, to_status, statement_checked, actor_account_id, correlation_id, created_at) \
         VALUES ($1, $2, 1, 'pending_approval', false, $3, $4, $5)",
    )
    .bind(new_id())
    .bind(id)
    .bind(recorder)
    .bind(new_id())
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.bank_statement_entry_state (bank_statement_entry_id, status, version, \
                                                     destination_account_number, value_date, bank_reference) \
         VALUES ($1, 'pending_approval', 1, '0000012345', $2, $3)",
    )
    .bind(id)
    .bind(value_date)
    .bind(&reference)
    .execute(pool)
    .await
    .unwrap();
    id
}

/// Persetujuan orang kedua `approver` atas mutasi menunggu pada `at`.
async fn approve_entry(pool: &PgPool, entry: Uuid, approver: Uuid, at: OffsetDateTime) {
    sqlx::query(
        "INSERT INTO app.bank_statement_entry_status_event \
           (id, bank_statement_entry_id, version, from_status, to_status, statement_checked, actor_account_id, \
            correlation_id, created_at) \
         VALUES ($1, $2, 2, 'pending_approval', 'effective', true, $3, $4, $5)",
    )
    .bind(new_id())
    .bind(entry)
    .bind(approver)
    .bind(new_id())
    .bind(at)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.bank_statement_entry_state SET status = 'effective', version = 2 WHERE bank_statement_entry_id = $1",
    )
    .bind(entry)
    .execute(pool)
    .await
    .unwrap();
}

// ----- fixture invoice B2B -----

struct Offer {
    offer: Uuid,
    partner: Uuid,
    price: Uuid,
    margin: Uuid,
    rate: Uuid,
}

async fn offer(pool: &PgPool) -> Offer {
    let (partner, st, offer, price, margin, rate) =
        (new_id(), new_id(), new_id(), new_id(), new_id(), new_id());
    sqlx::query(
        "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                  city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                  integration_status_changed_at) \
         VALUES ($1, $2, $2, 'clinic', 'Jl. Uji No. 2', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                 'own_system', 'active', 'active', now())",
    )
    .bind(partner)
    .bind(format!("Klinik Beranda Staf {}", random_hex(4)))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO app.service_type (id, code, name, package_kind) VALUES ($1, $2, $3, 'mass_mcu')")
        .bind(st)
        .bind(format!("mcu_{}", random_hex(4)))
        .bind(format!("Paket MCU Beranda Staf {}", random_hex(4)))
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_offer (id, partner_id, service_type_id) VALUES ($1, $2, $3)",
    )
    .bind(offer)
    .bind(partner)
    .bind(st)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.partner_service_price (id, partner_service_offer_id, price_idr, min_participants, \
                                                max_participants, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 100000, 1, 100, now(), now(), 'fixture beranda staf')",
    )
    .bind(price)
    .bind(offer)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, $2, 'percent', 1000, now(), now(), 'fixture beranda staf')",
    )
    .bind(margin)
    .bind(partner)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.tax_rate (id, tax_code, rate_bp, effective_from, deleted_at, delete_reason) \
         VALUES ($1, 'ppn', 1100, now(), now(), 'fixture beranda staf')",
    )
    .bind(rate)
    .execute(pool)
    .await
    .unwrap();
    Offer {
        offer,
        partner,
        price,
        margin,
        rate,
    }
}

/// HR perusahaan Aktif (pembuat pesanan fixture).
async fn hr_company(pool: &PgPool) -> (Uuid, Uuid) {
    let client = company(pool, "active", datetime!(2014-01-01 00:00 UTC)).await;
    let hr = new_id();
    let sub = format!("hr-invoice-{}", random_hex(8));
    sqlx::query(
        "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
         VALUES ($1, 'corporate_admin', 'korporat', $2, $3, 'active', now())",
    )
    .bind(hr)
    .bind(&sub)
    .bind(format!("{sub}@example.com"))
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_member (id, account_id, corporate_client_id) VALUES ($1, $2, $3)",
    )
    .bind(new_id())
    .bind(hr)
    .bind(client)
    .execute(pool)
    .await
    .unwrap();
    (client, hr)
}

/// Invoice Terbit (pesanan sendiri) dengan jatuh tempo `due` (terbit 14 hari sebelumnya); mengembalikan nomor.
async fn invoice(pool: &PgPool, client: Uuid, hr: Uuid, o: &Offer, due: Date) -> (Uuid, String) {
    let order = new_id();
    sqlx::query(
        "INSERT INTO app.corporate_order (id, created_by, corporate_client_id, partner_service_offer_id, \
                                          partner_id, location_kind, participant_count) \
         VALUES ($1, $2, $3, $4, $5, 'partner_site', 10)",
    )
    .bind(order)
    .bind(hr)
    .bind(client)
    .bind(o.offer)
    .bind(o.partner)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_order_status_event \
             (id, corporate_order_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'awaiting_payment', 'corporate_admin', $3, $4)",
    )
    .bind(new_id())
    .bind(order)
    .bind(hr)
    .bind(new_id())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_order_state (corporate_order_id, status, version, corporate_client_id) \
         VALUES ($1, 'awaiting_payment', 1, $2)",
    )
    .bind(order)
    .bind(client)
    .execute(pool)
    .await
    .unwrap();
    let mut tax_tx = pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO app.corporate_order_price_lock \
             (id, created_by, corporate_order_id, quote_id, priced_at, partner_service_offer_id, partner_id, service_name, \
              partner_name, partner_service_price_id, partner_unit_price_idr, margin_rule_id, margin_type, \
              margin_percent_bp, unit_margin_idr, unit_price_idr, min_participants, max_participants, \
              billed_participants, subtotal_idr, tax_treatment, tax_rate_id, tax_rate_bp, tax_base_idr, tax_idr, \
              partner_tax_idr, platform_tax_idr, total_idr) \
         VALUES ($1, $2, $3, $4, now(), $5, $6, 'Paket MCU Beranda Staf', 'Klinik Beranda Staf', $7, 100000, $8, \
                 'percent', 1000, 10000, 110000, 1, 100, 10, 1100000, 'taxable', $9, 1100, 1100000, 121000, 110000, \
                 11000, 1221000)",
    )
    .bind(new_id())
    .bind(hr)
    .bind(order)
    .bind(new_id())
    .bind(o.offer)
    .bind(o.partner)
    .bind(o.price)
    .bind(o.margin)
    .bind(o.rate)
    .execute(&mut *tax_tx)
    .await
    .unwrap();
    common::fixture_tax_lock(&mut tax_tx, order).await;
    tax_tx.commit().await.unwrap();
    let id = new_id();
    let issue = due - Duration::days(14);
    let number: String = sqlx::query_scalar(
        r#"INSERT INTO app.b2b_invoice
             (id, created_by, invoice_number, corporate_client_id, corporate_order_id, issued_at, issue_date,
              payment_term_days, due_date, company_legal_name, company_npwp, company_office_address, bank_name,
              bank_account_holder, bank_account_number, subtotal_idr, tax_treatment, tax_rate_bp, tax_idr, total_idr)
           SELECT $1, $2, 'IV-' || to_char($3::date, 'YYMMDD') || '-' || $4, c.id, $5, $3::date + time '03:00', $3::date,
                  14, $3::date + 14, c.legal_name, c.npwp, c.office_address, 'Bank Contoh Beranda',
                  'PT Ruang Sehat Beranda', '0000054321', 1100000, 'taxable', 1100, 121000, 1221000
           FROM app.corporate_client c
           WHERE c.id = $6
           RETURNING invoice_number"#,
    )
    .bind(id)
    .bind(hr)
    .bind(issue)
    .bind(random_hex(3).to_uppercase())
    .bind(order)
    .bind(client)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.b2b_invoice_line (id, created_by, b2b_invoice_id, line_no, description, quantity, \
                                           unit_price_idr, amount_idr) \
         VALUES ($1, $2, $3, 1, 'Paket MCU Beranda Staf', 10, 110000, 1100000)",
    )
    .bind(new_id())
    .bind(hr)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.b2b_invoice_status_event \
             (id, b2b_invoice_id, version, to_status, actor_type, actor_account_id, correlation_id) \
         VALUES ($1, $2, 1, 'issued', 'corporate_admin', $3, $4)",
    )
    .bind(new_id())
    .bind(id)
    .bind(hr)
    .bind(new_id())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO app.b2b_invoice_state (b2b_invoice_id, status, version, corporate_client_id) \
         VALUES ($1, 'issued', 1, $2)",
    )
    .bind(id)
    .bind(client)
    .execute(pool)
    .await
    .unwrap();
    (id, number)
}

async fn cancel_invoice(pool: &PgPool, invoice: Uuid) {
    sqlx::query(
        "INSERT INTO app.b2b_invoice_status_event \
             (id, b2b_invoice_id, version, from_status, to_status, reason_code, actor_type, correlation_id) \
         VALUES ($1, $2, 2, 'issued', 'cancelled', 'other', 'system', $3)",
    )
    .bind(new_id())
    .bind(invoice)
    .bind(new_id())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE app.b2b_invoice_state SET status = 'cancelled', version = 2 WHERE b2b_invoice_id = $1")
        .bind(invoice)
        .execute(pool)
        .await
        .unwrap();
}

// ----- pembantu pembacaan -----

fn queue<'a>(data: &'a Value, code: &str) -> &'a Value {
    data["queues"]
        .as_array()
        .unwrap()
        .iter()
        .find(|q| q["queue"] == code)
        .unwrap_or_else(|| panic!("antrean {code} tidak ada: {data}"))
}

fn queue_codes(data: &Value) -> Vec<String> {
    data["queues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|q| q["queue"].as_str().unwrap().to_string())
        .collect()
}

fn waiting(data: &Value, code: &str) -> i64 {
    queue(data, code)["waiting_count"].as_i64().unwrap()
}

fn series<'a>(data: &'a Value, code: &str) -> &'a Value {
    data["series"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["decision_type"] == code)
        .unwrap_or_else(|| panic!("jenis keputusan {code} tidak ada: {data}"))
}

fn series_codes(data: &Value) -> Vec<String> {
    data["series"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["decision_type"].as_str().unwrap().to_string())
        .collect()
}

fn rfc3339(t: OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

// ----- test -----

// trace: CR-055 (angka antrean persis per antrean yang boleh dilihat sub-peran), TD-596 (antrean pemulihan `new` saja)
#[tokio::test]
async fn work_queue_summary_counts_every_waiting_item_per_visible_queue() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    let verifier = w.staff(&["verifier"]).await;
    let cs = w.staff(&["customer_service"]).await;
    let finance = w.staff(&["finance"]).await;
    let super_admin = w.staff(&["super_admin"]).await;
    let all = w.staff(&["verifier", "finance"]).await;
    let recorder = w.staff(&["finance"]).await;

    let before = w.get(&all, QUEUES).await;

    let oldest_identity = ancient();
    pending_identity(&w.app, oldest_identity).await;
    pending_identity(&w.app, datetime!(2026-11-01 00:00 UTC)).await;
    // Sudah diputuskan: bukan antrean.
    identity_decision(
        &w.app,
        verifier.id,
        "approved",
        datetime!(2026-11-02 00:00 UTC),
    )
    .await;

    let oldest_company = ancient();
    let ready = company(&w.app, "pending_verification", oldest_company).await;
    company_documents(&w.app, ready, &["nib", "npwp", "authority_proof"]).await;
    // Dokumen belum lengkap: bukan antrean bawaan "siap diverifikasi".
    let incomplete = company(&w.app, "pending_verification", ancient()).await;
    company_documents(&w.app, incomplete, &["nib", "npwp"]).await;

    let oldest_recovery = ancient();
    recovery_request(&w.app, oldest_recovery, &[]).await;
    // Sudah diambil Layanan Pelanggan sebelum permintaan `new` terlama: masuk tahap Layanan Pelanggan (`intake`), tetapi
    // bukan antrean `new` (tab "Baru", TD-596), sehingga "terlama" kedua antrean berbeda.
    let oldest_taken = oldest_recovery - Duration::days(400);
    recovery_request(
        &w.app,
        oldest_taken - Duration::hours(1),
        &[("awaiting_verification", cs.id, oldest_taken)],
    )
    .await;
    // Ditolak: bukan antrean.
    recovery_request(
        &w.app,
        datetime!(2026-11-01 00:00 UTC),
        &[("rejected", verifier.id, datetime!(2026-11-01 02:00 UTC))],
    )
    .await;

    let oldest_finance = ancient();
    pending_entry(&w.app, recorder.id, oldest_finance).await;
    pending_entry(&w.app, recorder.id, datetime!(2026-11-01 00:00 UTC)).await;
    let done = pending_entry(&w.app, recorder.id, datetime!(2026-11-01 00:00 UTC)).await;
    approve_entry(&w.app, done, finance.id, datetime!(2026-11-01 01:00 UTC)).await;

    let after = w.get(&all, QUEUES).await;
    common::assert_sukses("GET", "/backoffice/v1/work-queue-summary");
    let delta = |code: &str| waiting(&after, code) - waiting(&before, code);
    assert_eq!(delta("identity_verification"), 2);
    assert_eq!(delta("corporate_verification"), 1);
    assert_eq!(delta("corporate_access_recovery_intake"), 2);
    assert_eq!(delta("corporate_access_recovery_new"), 1);
    assert_eq!(delta("corporate_access_recovery_approval"), 0);
    assert_eq!(delta("finance_approval"), 2);
    let oldest = |code: &str| queue(&after, code)["oldest_waiting_since"].clone();
    assert_eq!(
        oldest("identity_verification"),
        json!(rfc3339(oldest_identity))
    );
    assert_eq!(
        oldest("corporate_verification"),
        json!(rfc3339(oldest_company))
    );
    assert_eq!(
        oldest("corporate_access_recovery_intake"),
        json!(rfc3339(oldest_taken))
    );
    assert_eq!(
        oldest("corporate_access_recovery_new"),
        json!(rfc3339(oldest_recovery))
    );
    assert_eq!(oldest("finance_approval"), json!(rfc3339(oldest_finance)));
    assert_eq!(after["as_of"], json!(rfc3339(LAST_SECOND_OF_NOV_10_WIB)));

    // Visibilitas per sub-peran = kebijakan rute daftar antreannya (urutan tetap). Integrasi rekanan Terganggu
    // (US-1405 AC2): Super Admin dan Verifikator.
    assert_eq!(
        queue_codes(&after),
        [
            "identity_verification",
            "corporate_verification",
            "corporate_access_recovery_intake",
            "corporate_access_recovery_new",
            "corporate_access_recovery_approval",
            "finance_approval",
            "partner_integration_disrupted"
        ]
    );
    assert_eq!(
        queue_codes(&w.get(&verifier, QUEUES).await),
        [
            "identity_verification",
            "corporate_verification",
            "corporate_access_recovery_intake",
            "corporate_access_recovery_new",
            "corporate_access_recovery_approval",
            "partner_integration_disrupted"
        ]
    );
    assert_eq!(
        queue_codes(&w.get(&cs, QUEUES).await),
        [
            "corporate_access_recovery_intake",
            "corporate_access_recovery_new",
            "corporate_access_recovery_approval"
        ]
    );
    assert_eq!(
        queue_codes(&w.get(&finance, QUEUES).await),
        ["finance_approval"]
    );
    let sa = w.get(&super_admin, QUEUES).await;
    assert_eq!(
        queue_codes(&sa),
        ["finance_approval", "partner_integration_disrupted"]
    );
    assert_eq!(
        waiting(&sa, "finance_approval"),
        waiting(&after, "finance_approval")
    );
}

// trace: CR-055 (keputusan Anda 7 hari kalender WIB; keputusan staf lain tidak dihitung)
#[tokio::test]
async fn decision_summary_counts_only_the_callers_decisions_per_wib_day() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    let me = w.staff(&["verifier", "finance"]).await;
    let other = w.staff(&["verifier", "finance"]).await;
    let cs = w.staff(&["customer_service"]).await;

    // Verifikasi identitas: hari pertama (00:00 WIB 4 Nov) dan hari terakhir (23:59:59 WIB 10 Nov).
    identity_decision(&w.app, me.id, "approved", datetime!(2026-11-03 17:00 UTC)).await;
    identity_decision(&w.app, me.id, "rejected", LAST_SECOND_OF_NOV_10_WIB).await;
    // Di luar jendela: 23:59:59 WIB 3 Nov dan 00:00 WIB 11 Nov.
    identity_decision(
        &w.app,
        me.id,
        "approved",
        datetime!(2026-11-03 16:59:59 UTC),
    )
    .await;
    identity_decision(&w.app, me.id, "approved", MIDNIGHT_NOV_11_WIB).await;
    // Bukan keputusan Anda / bukan keputusan.
    identity_decision(
        &w.app,
        other.id,
        "approved",
        datetime!(2026-11-07 05:00 UTC),
    )
    .await;
    identity_decision(&w.app, me.id, "cancelled", datetime!(2026-11-07 05:00 UTC)).await;

    // Verifikasi perusahaan: 12:00 WIB 7 Nov (hari ke-4).
    company_decision(&w.app, me.id, datetime!(2026-11-07 05:00 UTC)).await;
    company_decision(&w.app, other.id, datetime!(2026-11-07 05:00 UTC)).await;

    // Pemulihan akses: tolak 8 Nov WIB; langkah Layanan Pelanggan dan pembatalan bukan keputusan.
    recovery_request(
        &w.app,
        datetime!(2026-11-08 01:00 UTC),
        &[
            (
                "awaiting_verification",
                cs.id,
                datetime!(2026-11-08 02:00 UTC),
            ),
            ("rejected", me.id, datetime!(2026-11-08 03:00 UTC)),
        ],
    )
    .await;
    recovery_request(
        &w.app,
        datetime!(2026-11-08 01:00 UTC),
        &[("cancelled", me.id, datetime!(2026-11-08 04:00 UTC))],
    )
    .await;
    recovery_request(
        &w.app,
        datetime!(2026-11-08 01:00 UTC),
        &[("rejected", other.id, datetime!(2026-11-08 04:00 UTC))],
    )
    .await;

    // Persetujuan Keuangan: Anda menyetujui catatan rekan pada 9 Nov WIB; catatan Anda yang disetujui rekan bukan
    // keputusan Anda.
    let theirs = pending_entry(&w.app, other.id, datetime!(2026-11-09 01:00 UTC)).await;
    approve_entry(&w.app, theirs, me.id, datetime!(2026-11-09 02:00 UTC)).await;
    let mine = pending_entry(&w.app, me.id, datetime!(2026-11-09 01:00 UTC)).await;
    approve_entry(&w.app, mine, other.id, datetime!(2026-11-09 02:00 UTC)).await;

    let d = w.get(&me, DECISIONS).await;
    common::assert_sukses("GET", "/backoffice/v1/me/decision-summary");
    assert_eq!(
        d["dates"],
        json!([
            "2026-11-04",
            "2026-11-05",
            "2026-11-06",
            "2026-11-07",
            "2026-11-08",
            "2026-11-09",
            "2026-11-10"
        ])
    );
    assert_eq!(
        series_codes(&d),
        [
            "identity_verification",
            "corporate_verification",
            "corporate_access_recovery",
            "finance_approval"
        ]
    );
    assert_eq!(
        series(&d, "identity_verification")["daily_counts"],
        json!([1, 0, 0, 0, 0, 0, 1])
    );
    assert_eq!(series(&d, "identity_verification")["total"], 2);
    assert_eq!(
        series(&d, "corporate_verification")["daily_counts"],
        json!([0, 0, 0, 1, 0, 0, 0])
    );
    assert_eq!(
        series(&d, "corporate_access_recovery")["daily_counts"],
        json!([0, 0, 0, 0, 1, 0, 0])
    );
    assert_eq!(
        series(&d, "finance_approval")["daily_counts"],
        json!([0, 0, 0, 0, 0, 1, 0])
    );
    assert_eq!(d["daily_totals"], json!([1, 0, 0, 1, 1, 1, 1]));
    assert_eq!(d["total"], 5);

    // 00:00 WIB 11 Nov: jendela bergeser; 4 Nov keluar, keputusan 00:00 WIB 11 Nov masuk hari terakhir.
    w.clock.set(MIDNIGHT_NOV_11_WIB);
    let d = w.get(&me, DECISIONS).await;
    assert_eq!(d["dates"][0], "2026-11-05");
    assert_eq!(d["dates"][6], "2026-11-11");
    assert_eq!(
        series(&d, "identity_verification")["daily_counts"],
        json!([0, 0, 0, 0, 0, 1, 1])
    );
    assert_eq!(d["total"], 5);

    // Staf lain hanya melihat keputusannya sendiri.
    let theirs = w.get(&other, DECISIONS).await;
    assert_eq!(series(&theirs, "identity_verification")["total"], 1);
    assert_eq!(series(&theirs, "corporate_verification")["total"], 1);
    assert_eq!(series(&theirs, "corporate_access_recovery")["total"], 1);
    assert_eq!(series(&theirs, "finance_approval")["total"], 1);
}

// trace: CR-055 (jenis keputusan disaring per sub-peran yang dapat memutuskannya)
#[tokio::test]
async fn decision_summary_lists_only_the_types_each_role_can_decide() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    for (roles, expected) in [
        (
            &["verifier"][..],
            &[
                "identity_verification",
                "corporate_verification",
                "corporate_access_recovery",
            ][..],
        ),
        (&["finance"][..], &["finance_approval"][..]),
        (&["super_admin"][..], &["finance_approval"][..]),
    ] {
        let who = w.staff(roles).await;
        let d = w.get(&who, DECISIONS).await;
        assert_eq!(series_codes(&d), expected, "{roles:?}");
        assert_eq!(d["total"], 0, "{roles:?}");
        assert_eq!(d["daily_totals"], json!([0, 0, 0, 0, 0, 0, 0]), "{roles:?}");
    }
}

// trace: CR-063, KEPUTUSAN-1850 (akses endpoint = sub-peran DAN aplikasi Back Office; NEGATIF: sub-peran benar tanpa
// aplikasi rute = 403 2003; Beranda tanpa syarat aplikasi tetapi antrean dan keputusan disaring per aplikasi)
#[tokio::test]
async fn endpoints_require_the_route_app_and_home_summaries_follow_held_apps() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    // Invoice lewat jatuh tempo milik Web Korporat: Keuangan tanpa Web Korporat ditolak, dengan Web Korporat boleh.
    let finance_general = w.staff_with_apps(&["finance"], &["general"]).await;
    let r = w
        .get_as(Some(&finance_general.token), OVERDUE, OVERDUE)
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(rc(&r), "2003");
    let finance_corporate = w.staff_with_apps(&["finance"], &["corporate_web"]).await;
    let d = w.get(&finance_corporate, OVERDUE).await;
    assert!(d["overdue_count"].is_number(), "{d}");
    // Beranda (Session): boleh tanpa aplikasi tertentu, isinya disaring per aplikasi.
    let verifier_patient = w.staff_with_apps(&["verifier"], &["patient_app"]).await;
    let q = w.get(&verifier_patient, QUEUES).await;
    assert_eq!(queue_codes(&q), ["identity_verification"]);
    let d = w.get(&verifier_patient, DECISIONS).await;
    assert_eq!(series_codes(&d), ["identity_verification"]);
    let verifier_corporate = w.staff_with_apps(&["verifier"], &["corporate_web"]).await;
    let q = w.get(&verifier_corporate, QUEUES).await;
    assert_eq!(
        queue_codes(&q),
        [
            "corporate_verification",
            "corporate_access_recovery_intake",
            "corporate_access_recovery_new",
            "corporate_access_recovery_approval"
        ]
    );
    // US-1405 AC2: integrasi rekanan Terganggu milik Portal Rekanan.
    let verifier_partner = w.staff_with_apps(&["verifier"], &["partner_portal"]).await;
    let q = w.get(&verifier_partner, QUEUES).await;
    assert_eq!(queue_codes(&q), ["partner_integration_disrupted"]);
    // NEGATIF TD-596: Layanan Pelanggan tanpa Web Korporat tidak menerima antrean pemulihan mana pun (termasuk `new`).
    let cs_patient = w
        .staff_with_apps(&["customer_service"], &["patient_app"])
        .await;
    let q = w.get(&cs_patient, QUEUES).await;
    assert!(queue_codes(&q).is_empty(), "{q}");
    // Keuangan tanpa Umum: tidak ada antrean Persetujuan Keuangan dan tidak ada jenis keputusan. NEGATIF TD-596:
    // Web Korporat saja tidak cukup untuk antrean pemulihan (`new` dan lainnya) tanpa sub-peran Layanan Pelanggan atau
    // Verifikator.
    let q = w.get(&finance_corporate, QUEUES).await;
    assert!(queue_codes(&q).is_empty(), "{q}");
    let d = w.get(&finance_corporate, DECISIONS).await;
    assert!(series_codes(&d).is_empty(), "{d}");
    let q = w.get(&finance_general, QUEUES).await;
    assert_eq!(queue_codes(&q), ["finance_approval"]);
    // Daftar invoice korporat (Web Korporat ATAU Umum untuk detail, daftar = Web Korporat): Keuangan tanpa keduanya 403.
    let finance_patient = w.staff_with_apps(&["finance"], &["patient_app"]).await;
    let r = w
        .get_as(Some(&finance_patient.token), INVOICES, INVOICES)
        .await;
    assert_eq!(r.status, 403, "{}", r.body);
    assert_eq!(rc(&r), "2003");
}

/// Semua nomor invoice daftar Keuangan dengan saringan `status` (semua halaman).
async fn listed_numbers(w: &World, who: &Staff, status: &str) -> Vec<String> {
    let mut numbers = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let path = match &cursor {
            None => format!("{INVOICES}?status={status}&limit=100"),
            Some(c) => format!("{INVOICES}?status={status}&limit=100&cursor={c}"),
        };
        let d = w.get(who, &path).await;
        for item in d["items"].as_array().unwrap() {
            assert_eq!(item["status"], status, "{item}");
            numbers.push(item["invoice_number"].as_str().unwrap().to_string());
        }
        if d["has_more"] != json!(true) {
            break;
        }
        cursor = d["next_cursor"].as_str().map(str::to_string);
    }
    numbers
}

// trace: CR-055 (invoice lewat jatuh tempo lintas perusahaan), KEPUTUSAN-1561 (jatuh tempo hari ini belum lewat)
#[tokio::test]
async fn overdue_summary_follows_wib_due_dates_and_skips_cancelled_invoices() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    let finance = w.staff(&["finance"]).await;
    let super_admin = w.staff(&["super_admin"]).await;
    let before = w.get(&finance, OVERDUE).await;

    let o = offer(&w.app).await;
    let (client, hr) = hr_company(&w.app).await;
    let (_, oldest) = invoice(&w.app, client, hr, &o, date!(2015 - 01 - 01)).await;
    let (_, yesterday) = invoice(&w.app, client, hr, &o, date!(2026 - 11 - 09)).await;
    let (_, today) = invoice(&w.app, client, hr, &o, date!(2026 - 11 - 10)).await;
    let (cancelled_id, cancelled) = invoice(&w.app, client, hr, &o, date!(2015 - 01 - 01)).await;
    cancel_invoice(&w.app, cancelled_id).await;

    let s = w.get(&finance, OVERDUE).await;
    common::assert_sukses("GET", "/backoffice/v1/overdue-invoice-summary");
    assert_eq!(s["as_of_date"], "2026-11-10");
    let count = |v: &Value| v["overdue_count"].as_i64().unwrap();
    let total = |v: &Value| v["overdue_total_idr"].as_i64().unwrap();
    assert_eq!(count(&s) - count(&before), 2);
    assert_eq!(total(&s) - total(&before), 2 * INVOICE_TOTAL);
    let items = s["items"].as_array().unwrap();
    assert!(items.len() <= 5);
    let first = &items[0];
    assert_eq!(first["invoice_number"], oldest.as_str());
    assert_eq!(first["due_date"], "2015-01-01");
    assert_eq!(first["total_idr"], INVOICE_TOTAL);
    assert_eq!(
        first["days_overdue"],
        (date!(2026 - 11 - 10) - date!(2015 - 01 - 01)).whole_days()
    );
    assert!(
        first["company_legal_name"]
            .as_str()
            .unwrap()
            .starts_with("PT Beranda Staf")
    );
    for i in items {
        assert!(i["days_overdue"].as_i64().unwrap() >= 1, "{i}");
        assert_ne!(i["invoice_number"], cancelled.as_str());
        assert_ne!(i["invoice_number"], today.as_str());
    }
    // Super Admin melihat ringkasan yang sama.
    let sa = w.get(&super_admin, OVERDUE).await;
    assert_eq!(count(&sa), count(&s));

    // Daftar Keuangan dengan saringan status: sama dengan aturan ringkasan.
    let overdue = listed_numbers(&w, &finance, "overdue").await;
    common::assert_sukses("GET", "/backoffice/v1/corporate-invoices");
    assert!(overdue.contains(&oldest) && overdue.contains(&yesterday));
    assert!(!overdue.contains(&today) && !overdue.contains(&cancelled));
    assert!(
        listed_numbers(&w, &finance, "issued")
            .await
            .contains(&today)
    );
    assert!(
        listed_numbers(&w, &finance, "cancelled")
            .await
            .contains(&cancelled)
    );

    // 00:00 WIB 11 Nov: jatuh tempo 10 Nov kini lewat 1 hari.
    w.clock.set(MIDNIGHT_NOV_11_WIB);
    let s = w.get(&finance, OVERDUE).await;
    assert_eq!(s["as_of_date"], "2026-11-11");
    assert_eq!(count(&s) - count(&before), 3);
    let overdue = listed_numbers(&w, &finance, "overdue").await;
    assert!(overdue.contains(&today));
}

// trace: CR-055; coding-standards §7.3 butir 1-4 (tanpa token, realm lain, akun nonaktif, sub-peran salah)
#[tokio::test]
async fn staff_home_endpoints_refuse_missing_session_other_realms_and_other_roles() {
    let _serial = SERIAL.lock().await;
    let w = world(LAST_SECOND_OF_NOV_10_WIB).await;
    let hr_token = token(
        &w.keys.korporat,
        KORPORAT_ISS,
        KORPORAT_AUD,
        "hr-tanpa-akun",
    );
    let inactive = w
        .staff_with_status(&["verifier", "finance"], "inactive")
        .await;
    for path in [QUEUES, DECISIONS, OVERDUE] {
        let r = w.get_as(None, path, path).await;
        assert_eq!(r.status, 401, "{path}");
        let r = w.get_as(Some(&hr_token), path, path).await;
        assert_eq!(r.status, 401, "{path}");
        let r = w.get_as(Some(&inactive.token), path, path).await;
        assert_eq!(r.status, 401, "{path}");
    }
    for (path, refused) in [
        (QUEUES, &["content", "auditor", "privacy_officer"][..]),
        (
            DECISIONS,
            &["customer_service", "content", "auditor", "privacy_officer"][..],
        ),
        (
            OVERDUE,
            &[
                "verifier",
                "customer_service",
                "content",
                "auditor",
                "privacy_officer",
            ][..],
        ),
    ] {
        for role in refused {
            let who = w.staff(&[role]).await;
            let r = w.get_as(Some(&who.token), path, path).await;
            assert_eq!(r.status, 403, "{path} {role}: {}", r.body);
            assert_eq!(rc(&r), "2003", "{path} {role}");
        }
    }
    // Daftar invoice tetap hanya Keuangan; saringan status tidak dikenal 422.
    let sa = w.staff(&["super_admin"]).await;
    let r = w
        .get_as(
            Some(&sa.token),
            &format!("{INVOICES}?status=overdue"),
            INVOICES,
        )
        .await;
    assert_eq!(r.status, 403);
    let finance = w.staff(&["finance"]).await;
    let r = w
        .get_as(
            Some(&finance.token),
            &format!("{INVOICES}?status=unpaid"),
            INVOICES,
        )
        .await;
    assert_eq!(r.status, 422, "{}", r.body);
    assert_eq!(rc(&r), "1001");
}
