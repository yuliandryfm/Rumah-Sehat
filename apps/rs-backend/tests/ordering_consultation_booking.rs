//! Pemesanan dan pembayaran sesi konsultasi (US-304 AC1–AC3, ADR-038) lewat HTTP sungguhan (`build_router` lengkap,
//! role runtime `rs_api`, PostgreSQL efemeral), DOKU tiruan (KEPUTUSAN-1797), dan keyring DEK dengan KEK uji.
//!
//! Skenario: pesan → bayar QRIS → "Terkonfirmasi" satu kali (slot dipesan, penahanan dihapus, snapshot PB-01/02/03,
//! E-09 tanpa isi keluhan), kiriman ulang idempoten per akun (`3006` untuk isian atau keluhan berbeda), rute jenis lain
//! `404`; penolakan tanpa efek dan tanpa DEK (sakelar mati `3213`, jenis/slot lain/tenaga kesehatan tidak siap `3208`,
//! PPN profesi `3213`, harga `3209`, sisa waktu bayar < 5 menit `3208`, slot sedang ditahan `3208`); batas pesanan
//! menunggu bayar `3226` (hanya penahanan aktif), batas laju `1006`, jeda sesudah tiga kedaluwarsa PB-07 `1006`; job
//! PB-07 mengedaluwarsakan pesanan konsultasi dan menghapus penahanannya; pengambilalihan penahanan habis; dana untuk
//! pesanan yang slotnya sudah ditahan pasien lain = `late_unavailable` tanpa tangkapan; dana sesudah penahanan habis
//! tetapi sebelum batas konfirmasi dari snapshot = tertangkap (Q2 = C); nominal berbeda = "Kedaluwarsa" dan slot bebas.
//! Paket 2: pembatalan oleh akun lain tidak menunggu kunci pesanan pemiliknya (TD-1309); jam pemesanan dibaca ulang
//! sesudah slot dikunci (TD-1311); job acuan retensi `consultation_unpaid` untuk pesanan kedaluwarsa sesudah sesi
//! berakhir, termasuk dana terlambat sesudah acuan = `late_unavailable` (TD-1301, TD-1315).
//! US-310 AC1/AC3 (TD-1306): riwayat konsultasi pasien untuk diri dan anggota keluarga (termasuk yang sudah dihapus),
//! filter, halaman, dan penolakan penerima layanan akun lain (`3001` + E-05 hasil gagal).
//! TD-1604 (US-805/US-806 untuk konsultasi): syarat pembatalan dan batal sesudah bayar dengan konfirmasi nominal (RF-01
//! dari PB-01 snapshot, RF-02 dengan konfirmasi 0), slot sesi dilepas, acuan retensi sesi, refund dan kewajiban klinik,
//! `3230`/`3231`/`3005` (termasuk "Berlangsung") tanpa efek. TD-1581: `3207` pemesanan konsultasi untuk penerima layanan
//! yang belum disetujui, `3219` hapus anggota keluarga dengan sesi Terkonfirmasi/Berlangsung. TD-1642: detail pesanan
//! akun lain `3001` identik dengan "tidak ada" + E-05 hasil gagal. TD-1640: detail pesanan anggota keluarga (juga yang
//! sudah dihapus) dicatat E-05 hasil berhasil; detail sendiri dan akun lain tidak.
//! US-303 AC1 (TD-1002, TD-1204): daftar slot dan kartu tenaga kesehatan hanya menawarkan slot yang akan diterima
//! pemesanan (tidak sedang ditahan, sisa waktu bayar ≥ 5 menit menurut jam aplikasi, profesi bertanda PPN `exempt`,
//! durasi kelipatan menit penuh); PB belum berlaku = `9003`. US-305/US-306 (bagian pasien): masuk ruang sesi `3239`/`3240`
//! di luar jendela (juga saat masih Terkonfirmasi), `3005` untuk status lain (termasuk Dibatalkan pasien dan
//! Kedaluwarsa), dan dua permintaan bersamaan memulai sesi dan mencatat kehadiran tepat sekali.
//! Tanpa variabel database, test GAGAL (tidak dilewati).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod audit_support;
mod common;

use authz::{DenialAuditor, DenialSink};
use common::{PASIEN_AUD, PASIEN_ISS, Resp, TestKeys, token};
use crypto::{
    Container, CryptoError, DataKey, DataKeyFuture, DataKeyRecord, DataKeyring, GeneratedDek,
    KeyEncryptionKey, Keyring, KeyringConfig, NewDataKey, SecretBytes, System, secret_bytes,
};
use foundation::{Clock, FixedClock, Idr, Sensitive, SystemClock, Uuid, new_id};
use observability::EnvSource;
use rs_backend::access_audit::AuditDenialRecorder;
use rs_backend::app::{AppServices, AppState};
use rs_backend::modules::ordering::api::{
    ConsultationBooking, ConsultationBookingLimits, NoShowOutcome, UnpaidAnchorSettings,
    close_consultation_no_show, consultation_no_show_candidates, sweep_appointment_reminders,
    sweep_consultation_unpaid_anchors, warn_if_cursor_stalled,
};
use rs_backend::modules::payment::api::{
    DokuSimulation, GatewayOrderRef, NotificationProcessor, PatientPaymentSink, PatientPayments,
    PaymentGateway, ProcessOutcome, SimulatedOutcome, SinkOutcome, UnpaidExpiry,
    expire_unpaid_registration,
};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

const BOOK: &str = "/patient/v1/consultation-bookings";
/// Tarif tenaga kesehatan sintetis; margin klinik 10% → harga 110.000.
const FEE: i64 = 100_000;
const PRICE: i64 = 110_000;
const QRIS_FROM: &str = "2020-01-01T00:00:00Z";
const SIM_PAGE: &str = "http://localhost:3000/bayar/simulasi";
/// Keluhan sintetis yang tidak boleh muncul di respons atau audit.
const COMPLAINT: &str = "Keluhan sintetis rahasia batuk tiga hari";

const LIMITS: ConsultationBookingLimits = ConsultationBookingLimits {
    unpaid_per_account: 2,
    unpaid_per_health_worker: 1,
    attempts_per_window: 1_000,
    window: Duration::from_secs(3_600),
    cooldown_after: 3,
    cooldown: Duration::from_secs(7_200),
};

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

/// KEK uji (bentuk produksi = OpenBao Transit, diuji di `crates/crypto/tests`).
struct TestKek;

impl KeyEncryptionKey for TestKek {
    async fn generate_dek(&self) -> Result<GeneratedDek, CryptoError> {
        let mut dek = vec![0u8; crypto::DEK_LEN];
        crypto::fill_random(&mut dek)?;
        let hex: String = dek.iter().map(|b| format!("{b:02x}")).collect();
        Ok(GeneratedDek {
            plaintext: secret_bytes(dek),
            wrapped: Sensitive::new(format!("uji:{hex}")),
            kek_ref: "uji-kek:v1".to_string(),
        })
    }

    async fn unwrap_dek(&self, wrapped: &str, kek_ref: &str) -> Result<SecretBytes, CryptoError> {
        if kek_ref != "uji-kek:v1" {
            return Err(CryptoError::KekMismatch);
        }
        let hex = wrapped
            .strip_prefix("uji:")
            .ok_or(CryptoError::MalformedWrappedKey)?;
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| CryptoError::MalformedWrappedKey)?;
        Ok(secret_bytes(bytes))
    }
}

/// Keyring asli yang menghitung pembuatan DEK: penolakan sebelum transaksi tidak boleh memanggil OpenBao (ADR-038
/// butir 3.3).
struct CountingKeyring {
    inner: Keyring<TestKek>,
    created: Arc<AtomicUsize>,
}

impl DataKeyring for CountingKeyring {
    fn create_data_key(&self, container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        self.created.fetch_add(1, Ordering::SeqCst);
        DataKeyring::create_data_key(&self.inner, container)
    }

    fn open_data_key<'a>(
        &'a self,
        record: &'a DataKeyRecord,
        expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        DataKeyring::open_data_key(&self.inner, record, expected)
    }
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    relay: PgPool,
    owner: PgPool,
    created_keys: Arc<AtomicUsize>,
}

struct Patient {
    account_id: Uuid,
    token: String,
    owner: Uuid,
}

/// Tenaga kesehatan siap melayani di klinik baru.
struct Fixture {
    health_worker_id: Uuid,
    /// Akun realm `nakes` (penerima notifikasi sesi baru, US-304 AC2).
    account_id: Uuid,
}

async fn world(limits: Option<ConsultationBookingLimits>) -> World {
    world_with(limits, Arc::new(SystemClock)).await
}

/// Aplikasi dengan jam aplikasi `clock`; token tetap divalidasi dengan jam sistem.
async fn world_with(limits: Option<ConsultationBookingLimits>, clock: Arc<dyn Clock>) -> World {
    let app = pool("RS_TEST_DB_APP_URL").await;
    let relay = pool("RS_TEST_DB_RELAY_URL").await;
    let owner = pool("RS_TEST_DB_OWNER_URL").await;
    sqlx::query(
        "INSERT INTO app.payment_method_fee (id, segment, method_code, display_name, fee_type, percent_bp, \
             charged_to, effective_from) \
         VALUES ($1, 'patient', 'QRIS', 'QRIS', 'percent', 70, 'partner_share', $2::timestamptz) \
         ON CONFLICT (segment, method_code, effective_from) WHERE deleted_at IS NULL DO NOTHING",
    )
    .bind(new_id())
    .bind(QRIS_FROM)
    .execute(&owner)
    .await
    .unwrap();
    // PPN per profesi (KEPUTUSAN-2287): dokter "Bebas PPN", psikolog `taxable` (ditolak sampai kolom pajak diputuskan).
    for (profession, tax) in [("doctor", "exempt"), ("psychologist", "taxable")] {
        sqlx::query(
            "INSERT INTO app.consultation_tax_treatment (id, profession, tax_treatment) VALUES ($1, $2, $3) \
             ON CONFLICT (profession) WHERE deleted_at IS NULL DO NOTHING",
        )
        .bind(new_id())
        .bind(profession)
        .bind(tax)
        .execute(&owner)
        .await
        .unwrap();
    }
    let keys = TestKeys::generate();
    let files = Arc::new(common::unused_file_storage());
    let created_keys = Arc::new(AtomicUsize::new(0));
    let keyring = CountingKeyring {
        inner: Keyring::new(
            TestKek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::minutes(5),
                cache_capacity: 64,
            },
            Arc::clone(&clock),
        )
        .unwrap(),
        created: Arc::clone(&created_keys),
    };
    let booking = match limits {
        None => ConsultationBooking::disabled(),
        Some(l) => ConsultationBooking::enabled(Arc::new(keyring), None, l),
    };
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock: Arc::clone(&clock),
            identity: common::unused_identity_services(app.clone(), Arc::clone(&files)),
            files,
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(app.clone()),
        },
    )
    .with_consultation_booking(booking)
    .with_patient_payments(
        PatientPayments::simulated(
            app.clone(),
            Arc::clone(&clock),
            Arc::new(DokuSimulation::new(app.clone(), SIM_PAGE).unwrap()),
            60,
        )
        .unwrap(),
    );
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    // Penolakan atas data sensitif ditulis E-05 hasil gagal oleh perekam sungguhan (US-310, KU-03).
    let recorder: Arc<dyn DenialAuditor> =
        Arc::new(AuditDenialRecorder::new(app.clone(), Arc::new(SystemClock)));
    let denials = DenialSink::start(64, 1, Some(recorder)).unwrap();
    let addr =
        common::spawn_app_with_denials(state, auth, directory.clone(), directory, denials).await;
    World {
        addr,
        keys,
        app,
        relay,
        owner,
        created_keys,
    }
}

/// Jam aplikasi = jam sistem + geseran yang dapat diubah test di tengah permintaan (TD-1311).
#[derive(Default)]
struct ShiftClock {
    offset_secs: AtomicI64,
}

impl ShiftClock {
    fn shift(&self, d: time::Duration) {
        self.offset_secs.store(d.whole_seconds(), Ordering::SeqCst);
    }
}

impl Clock for ShiftClock {
    fn now(&self) -> time::OffsetDateTime {
        SystemClock.now() + time::Duration::seconds(self.offset_secs.load(Ordering::SeqCst))
    }
}

fn rc(r: &Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

fn order_of(r: &Resp) -> Uuid {
    r.json()["data"]["order_id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}

impl World {
    /// Pasien dengan identitas disetujui dan persetujuan versi berlaku (syarat pemesanan, US-107, US-104 AC5).
    async fn patient(&self) -> Patient {
        let (account_id, patient, owner) = (new_id(), new_id(), new_id());
        let sub = format!("pasien-konsul-{}", random_hex(8));
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at) \
             VALUES ($1, 'patient', 'pasien', $2, $3, 'active', now())",
        )
        .bind(account_id)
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
        .bind(account_id)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
             VALUES ($1, $2, true, 'Pasien Konsultasi Sintetis', DATE '1990-01-01', 'female')",
        )
        .bind(owner)
        .bind(patient)
        .execute(&self.app)
        .await
        .unwrap();
        self.approved_identity(account_id, owner).await;
        self.seed_consent(patient).await;
        Patient {
            account_id,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            owner,
        }
    }

    /// Pasien `p` yang sama dengan token dari kunci realm aplikasi ini.
    async fn same_patient(&self, p: &Patient) -> Patient {
        let sub: String = sqlx::query_scalar("SELECT idp_subject FROM app.account WHERE id = $1")
            .bind(p.account_id)
            .fetch_one(&self.app)
            .await
            .unwrap();
        Patient {
            account_id: p.account_id,
            token: token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, &sub),
            owner: p.owner,
        }
    }

    async fn seed_consent(&self, patient: Uuid) {
        let items: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT i.consent_text_version_id, i.id FROM app.consent_item i \
              WHERE i.deleted_at IS NULL AND i.is_required AND i.consent_text_version_id = \
                    (SELECT v.id FROM app.consent_text_version v \
                      WHERE v.consent_type = 'patient_data_processing' AND v.deleted_at IS NULL \
                        AND v.published_at IS NOT NULL AND v.effective_from <= now() \
                      ORDER BY v.effective_from DESC, v.id DESC LIMIT 1)",
        )
        .fetch_all(&self.app)
        .await
        .unwrap();
        assert!(!items.is_empty(), "versi teks berlaku tanpa butir wajib");
        for (version, item) in items {
            sqlx::query(
                "INSERT INTO app.consent_record \
                   (id, patient_id, consent_text_version_id, consent_item_id, action, channel, correlation_id) \
                 VALUES ($1, $2, $3, $4, 'granted', 'patient_app', $5)",
            )
            .bind(new_id())
            .bind(patient)
            .bind(version)
            .bind(item)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
        }
    }

    /// Pengajuan identitas sintetis disetujui (jalur tulis sungguhan diuji di `profile_identity_*`).
    async fn approved_identity(&self, account_id: Uuid, recipient: Uuid) {
        let (key, doc, request, file) = (new_id(), new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'identity_document', $2, '\\x01', 'uji')",
        )
        .bind(key)
        .bind(doc)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.stored_file (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'corporate_document', 'image/jpeg', 1024, '\\x00', now())",
        )
        .bind(file)
        .bind(format!("uji/{}", random_hex(12)))
        .execute(&self.app)
        .await
        .unwrap();
        let mut bidx = [0u8; 32];
        crypto::fill_random(&mut bidx).unwrap();
        let mut nik_enc = vec![1u8];
        nik_enc.extend(std::iter::repeat_n(7u8, 40));
        sqlx::query(
            "INSERT INTO app.identity_document (id, care_recipient_id, document_type, nik_enc, nik_bidx, \
                                                nik_bidx_key_version, nik_last4, data_key_id, file_id) \
             VALUES ($1, $2, 'ktp', $3, $4, 1, '1234', $5, $6)",
        )
        .bind(doc)
        .bind(recipient)
        .bind(nik_enc)
        .bind(bidx.to_vec())
        .bind(key)
        .bind(file)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.identity_verification_request (id, care_recipient_id, identity_document_id, trigger_type) \
             VALUES ($1, $2, $3, 'document_submitted')",
        )
        .bind(request)
        .bind(recipient)
        .bind(doc)
        .execute(&self.app)
        .await
        .unwrap();
        for (version, from, to, actor, actor_account) in [
            (1, None, "pending", "patient", Some(account_id)),
            (2, Some("pending"), "approved", "rs_admin", None),
        ] {
            sqlx::query(
                "INSERT INTO app.identity_verification_request_status_event \
                   (id, identity_verification_request_id, version, from_status, to_status, actor_type, \
                    actor_account_id, correlation_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
            )
            .bind(new_id())
            .bind(request)
            .bind(version)
            .bind(from)
            .bind(to)
            .bind(actor)
            .bind(actor_account)
            .bind(new_id())
            .execute(&self.app)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO app.identity_verification_request_state (identity_verification_request_id, status, version) \
             VALUES ($1, 'approved', 2)",
        )
        .bind(request)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE app.care_recipient SET latest_verification_request_id = $1 WHERE id = $2",
        )
        .bind(request)
        .bind(recipient)
        .execute(&self.app)
        .await
        .unwrap();
    }

    async fn stored_file(&self) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.stored_file \
               (id, bucket, object_key, category, mime_type, size_bytes, sha256, validated_at) \
             VALUES ($1, 'license_document', $2, 'health_worker_license_document', 'image/jpeg', 1024, '\\x00', now())",
        )
        .bind(id)
        .bind(format!("uji/{}", random_hex(12)))
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    /// Klinik aktif dengan margin 10%.
    async fn clinic(&self) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, \
                                      city_name, time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'clinic', 'Jl. Contoh No. 7', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(id)
        .bind(format!("Klinik Konsultasi {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.margin_rule (id, partner_id, margin_type, percent_bp, effective_from) \
             VALUES ($1, $2, 'percent', 1000, clock_timestamp())",
        )
        .bind(new_id())
        .bind(id)
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    /// Tenaga kesehatan berprofesi `profession` di klinik baru: terverifikasi, STR disetujui, SIP berlaku `sip_days`
    /// hari lagi (negatif = sudah berakhir), tarif chat [`FEE`] 30 menit.
    async fn health_worker(&self, profession: &str, sip_days: i32) -> Fixture {
        let partner_id = self.clinic().await;
        let account = new_id();
        sqlx::query(
            "INSERT INTO app.account (id, account_type, idp_realm, idp_subject, email, status, status_changed_at, \
                                      full_name) \
             VALUES ($1, 'health_worker', 'nakes', $2, $3, 'active', now(), 'Nakes Sintetis')",
        )
        .bind(account)
        .bind(format!("sub-nakes-{}", account.simple()))
        .bind(format!("nakes-{}@contoh.invalid", account.simple()))
        .execute(&self.app)
        .await
        .unwrap();
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.health_worker (id, account_id, partner_id, full_name, profession, verification_status, \
                                            approved_at) \
             VALUES ($1, $2, $3, 'Nakes Sintetis', $4, 'approved', now())",
        )
        .bind(id)
        .bind(account)
        .bind(partner_id)
        .bind(profession)
        .execute(&self.app)
        .await
        .unwrap();
        for (kind, days) in [("str", None), ("sip", Some(sip_days))] {
            sqlx::query(
                "INSERT INTO app.health_worker_license (id, health_worker_id, document_type_code, document_number, \
                                                        expires_on, file_id, review_status, reviewed_at, reviewed_by) \
                 VALUES ($1, $2, $3, 'NOMOR-SINTETIS', (now() AT TIME ZONE 'Asia/Jakarta')::date + $4::int, $5, \
                         'approved', now(), $6)",
            )
            .bind(new_id())
            .bind(id)
            .bind(kind)
            .bind(days)
            .bind(self.stored_file().await)
            .bind(account)
            .execute(&self.app)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO app.consultation_rate (id, health_worker_id, consultation_mode, fee_idr, duration_minutes, \
                                                effective_from) \
             VALUES ($1, $2, 'chat', $3, 30, clock_timestamp())",
        )
        .bind(new_id())
        .bind(id)
        .bind(FEE)
        .execute(&self.app)
        .await
        .unwrap();
        Fixture {
            health_worker_id: id,
            account_id: account,
        }
    }

    /// Slot chat 30 menit yang mulai `start_minutes` menit dari sekarang (negatif = sudah mulai).
    async fn slot(&self, hw: Uuid, start_minutes: i32) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
             VALUES ($1, $2, 'chat', date_trunc('minute', now()) + make_interval(mins => $3), \
                     date_trunc('minute', now()) + make_interval(mins => $3 + 30))",
        )
        .bind(id)
        .bind(hw)
        .bind(start_minutes)
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn book_with(&self, p: &Patient, key: Uuid, body: &Value) -> Resp {
        let r = common::request_json(
            self.addr,
            "POST",
            BOOK,
            &[
                &format!("Authorization: Bearer {}", p.token),
                &format!("Idempotency-Key: {key}"),
            ],
            body,
        )
        .await;
        common::assert_envelope("POST", BOOK, &r);
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r
    }

    async fn book(&self, p: &Patient, hw: Uuid, slot: Uuid) -> Resp {
        self.book_with(p, new_id(), &body(p, hw, slot, None, PRICE))
            .await
    }

    async fn get(&self, p: &Patient, path: &str) -> Resp {
        let r = common::request(
            self.addr,
            "GET",
            path,
            &[&format!("Authorization: Bearer {}", p.token)],
        )
        .await;
        common::assert_envelope("GET", path, &r);
        r
    }

    async fn post(&self, p: &Patient, path: &str, key: Option<Uuid>, body: &Value) -> Resp {
        let auth = format!("Authorization: Bearer {}", p.token);
        let idem = key.map(|k| format!("Idempotency-Key: {k}"));
        let mut headers = vec![auth.as_str()];
        if let Some(h) = idem.as_deref() {
            headers.push(h);
        }
        let r = common::request_json(self.addr, "POST", path, &headers, body).await;
        common::assert_envelope("POST", path, &r);
        r
    }

    /// Bayar QRIS lewat rute konsultasi; mengembalikan referensi `PP-`.
    async fn pay_qris(&self, p: &Patient, order: Uuid) -> String {
        let r = self
            .get(p, &format!("{BOOK}/{order}/payment-options"))
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let opts = r.json()["data"].clone();
        assert_eq!(opts["payable"], true, "{opts}");
        assert_eq!(opts["service_price_idr"], PRICE);
        let qris = opts["methods"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["method_code"] == "QRIS")
            .unwrap()
            .clone();
        let r = self
            .post(
                p,
                &format!("{BOOK}/{order}/payment-attempts"),
                Some(new_id()),
                &json!({
                    "method_code": "QRIS",
                    "payment_method_fee_id": qris["payment_method_fee_id"],
                    "total_idr": qris["total_idr"],
                }),
            )
            .await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let attempt: Uuid = r.json()["data"]["attempt"]["payment_attempt_id"]
            .as_str()
            .unwrap()
            .parse()
            .unwrap();
        sqlx::query_scalar("SELECT gateway_order_ref FROM app.payment_attempt WHERE id = $1")
            .bind(attempt)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Notifikasi DOKU tiruan langsung (nominal bebas), lalu diproses penerima kanal pasien.
    async fn notify(&self, reference: &str, amount: i64) -> ProcessOutcome {
        self.notify_with(reference, amount, Arc::new(SystemClock))
            .await
    }

    /// Seperti [`World::notify`], dengan jam aplikasi penerima kanal pasien `clock` (TD-2520).
    async fn notify_with(
        &self,
        reference: &str,
        amount: i64,
        clock: Arc<dyn Clock>,
    ) -> ProcessOutcome {
        let sim = Arc::new(DokuSimulation::new(self.app.clone(), SIM_PAGE).unwrap());
        let ingested = sim
            .notify(
                &SystemClock,
                &GatewayOrderRef::parse(reference).unwrap(),
                Idr::new(amount),
                SimulatedOutcome::Paid,
            )
            .await
            .unwrap();
        NotificationProcessor::new(
            self.app.clone(),
            Arc::clone(&sim) as Arc<dyn PaymentGateway>,
        )
        .with_patient_sink(Arc::new(PatientPaymentSink::new(self.app.clone(), clock)))
        .process(ingested.notification_id)
        .await
    }

    /// (status, alasan event terakhir).
    async fn status(&self, order: Uuid) -> (String, Option<String>) {
        sqlx::query_as(
            "SELECT s.status, e.reason_code FROM app.order_state s \
               JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version \
              WHERE s.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    async fn holds(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.inventory_hold WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn booked_by(&self, slot: Uuid) -> Option<Uuid> {
        sqlx::query_scalar("SELECT booked_order_id FROM app.consultation_slot WHERE id = $1")
            .bind(slot)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    async fn orders_of(&self, p: &Patient) -> i64 {
        sqlx::query_scalar(
            "SELECT count(*) FROM app.patient_order o JOIN app.patient pt ON pt.id = o.patient_id \
              WHERE pt.account_id = $1",
        )
        .bind(p.account_id)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }

    /// Notifikasi di dalam aplikasi tenaga kesehatan untuk pesanan `order`: (akun penerima, kode kejadian).
    async fn practitioner_inbox(&self, order: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type FROM app.in_app_notification \
              WHERE target_id = $1 AND event_type LIKE 'practitioner_%' ORDER BY created_at",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Payload job email tenaga kesehatan untuk pesanan `order` (kunci deduplikasi memuat ID entitas).
    async fn practitioner_email_jobs(&self, order: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.job WHERE job_type = 'notification_practitioner_email' AND dedupe_key LIKE $1",
        )
        .bind(format!("%:{}:%", order.hyphenated()))
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Tepat satu notifikasi di dalam aplikasi dan satu job email untuk tenaga kesehatan `f`, kode `event`; payload job
    /// hanya kode kejadian dan ID akun tenaga kesehatan (tanpa data pasien, keluhan, atau ID pesanan).
    async fn assert_practitioner_notified_once(&self, order: Uuid, f: &Fixture, event: &str) {
        assert_eq!(
            self.practitioner_inbox(order).await,
            [(f.account_id, event.to_string())]
        );
        let jobs = self.practitioner_email_jobs(order).await;
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        let payload = jobs[0].as_object().expect("payload objek");
        let mut keys: Vec<&str> = payload.keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(keys.len(), 2, "{payload:?}");
        let text = jobs[0].to_string();
        assert!(text.contains(event), "{text}");
        assert!(
            text.contains(&f.account_id.hyphenated().to_string()),
            "{text}"
        );
        for forbidden in [
            COMPLAINT,
            "batuk",
            "Pasien",
            "@contoh",
            &order.hyphenated().to_string(),
        ] {
            assert!(
                !text.contains(forbidden),
                "payload memuat {forbidden}: {text}"
            );
        }
    }

    async fn captures(&self, order: Uuid) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM app.payment_capture WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Penahanan pesanan dibuat habis (pemilik skema; kelas O).
    async fn elapse_hold(&self, order: Uuid) {
        sqlx::query(
            "UPDATE app.inventory_hold SET created_at = now() - interval '2 hours', \
                    expires_at = now() - interval '1 second' WHERE patient_order_id = $1",
        )
        .bind(order)
        .execute(&self.owner)
        .await
        .unwrap();
    }

    async fn events_of(&self, id: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox WHERE payload ->> 'object_id' = $1 ORDER BY occurred_at, id",
        )
        .bind(id.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }

    fn keys_created(&self) -> usize {
        self.created_keys.load(Ordering::SeqCst)
    }
}

fn body(p: &Patient, hw: Uuid, slot: Uuid, complaint: Option<&str>, price: i64) -> Value {
    json!({
        "health_worker_id": hw.hyphenated().to_string(),
        "consultation_slot_id": slot.hyphenated().to_string(),
        "consultation_mode": "chat",
        "care_recipient_id": p.owner.hyphenated().to_string(),
        "chief_complaint": complaint,
        "quoted_price_idr": price,
    })
}

fn actions(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .map(|e| e["action_name"].as_str().unwrap_or_default().to_string())
        .collect()
}

// trace: US-304 AC1 (pesan dengan keluhan, menunggu bayar, slot ditahan), AC2 (bayar → Terkonfirmasi), AC3 (penanda
// tanpa refund), ADR-038 butir 3.3, 3.4, 4 (snapshot), 5 (dua DEK, keluhan tersegel, tidak dikembalikan), 7 (E-09), 12
// (replay per akun, rute per jenis)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_books_pays_and_the_session_is_confirmed_once() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let key = new_id();
    let req = body(&p, f.health_worker_id, slot, Some(COMPLAINT), PRICE);
    let r = w.book_with(&p, key, &req).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert!(
        !r.body.contains(COMPLAINT),
        "keluhan tidak boleh dikembalikan"
    );
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "awaiting_payment");
    assert_eq!(d["has_chief_complaint"], true);
    assert_eq!(d["unit_price_idr"], PRICE);
    assert_eq!(d["duration_minutes"], 30);
    // Slot 2 jam lagi < PB-01 24 jam: pembatalan sesudah bayar tanpa refund (US-304 AC3).
    assert_eq!(d["non_refundable_cancellation"], true);
    assert!(d["payment_due_at"].is_string());
    let order = order_of(&r);
    assert_eq!(w.keys_created(), 2);

    // Dua DEK wadah sesi, keluhan tersegel, penahanan atas slot, ringkasan harga dari tarif.
    let (session, chat_type, clinical_type, sealed): (Uuid, String, String, Option<Vec<u8>>) =
        sqlx::query_as(
            "SELECT cs.id, kc.container_type, kk.container_type, cs.chief_complaint_enc \
               FROM app.consultation_session cs \
               JOIN app.data_key kc ON kc.id = cs.chat_data_key_id AND kc.container_id = cs.id \
               JOIN app.data_key kk ON kk.id = cs.clinical_data_key_id AND kk.container_id = cs.id \
              WHERE cs.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&w.owner)
        .await
        .unwrap();
    assert_eq!(
        (chat_type.as_str(), clinical_type.as_str()),
        ("consultation_chat", "consultation_clinical")
    );
    let sealed = sealed.expect("keluhan tersimpan");
    assert!(!String::from_utf8_lossy(&sealed).contains("batuk"));
    let (hold_slot, rate_source): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT h.consultation_slot_id, q.consultation_rate_id FROM app.inventory_hold h \
           JOIN app.order_price_quote q ON q.patient_order_id = h.patient_order_id WHERE h.patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(hold_slot, Some(slot));
    assert!(rate_source.is_some());
    assert_ne!(session, order);

    // E-09 dibuat: lengkap, tanpa keluhan.
    let created = w.events_of(order).await;
    assert_eq!(actions(&created), ["patient_order_created"]);
    audit_support::assert_events_complete(&created, &["e_09"]);
    assert!(!created[0].to_string().contains("batuk"));

    // Kiriman ulang: isian sama = pesanan yang sama tanpa DEK atau event baru; keluhan atau slot berbeda = 3006.
    let again = w.book_with(&p, key, &req).await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    assert_eq!(order_of(&again), order);
    let other = w
        .book_with(
            &p,
            key,
            &body(&p, f.health_worker_id, slot, Some("Lain"), PRICE),
        )
        .await;
    assert_eq!((other.status, rc(&other).as_str()), (409, "3006"));
    let other = w
        .book_with(&p, key, &body(&p, f.health_worker_id, slot, None, PRICE))
        .await;
    assert_eq!((other.status, rc(&other).as_str()), (409, "3006"));
    assert_eq!(w.keys_created(), 2);
    assert_eq!(w.events_of(order).await.len(), 1);
    // Kunci yang sama milik akun lain = permintaan baru akun itu (bukan pesanan akun pertama).
    let q = w.patient().await;
    let theirs = w
        .book_with(&q, key, &body(&q, f.health_worker_id, slot, None, PRICE))
        .await;
    assert_eq!((theirs.status, rc(&theirs).as_str()), (409, "3208"));

    // Detail lewat rute konsultasi; rute klinik/lab dan pembayaran klinik/lab = 404 (bentuk kueri per jenis).
    let detail = w.get(&p, &format!("{BOOK}/{order}")).await;
    assert_eq!((detail.status, rc(&detail).as_str()), (200, "0000"));
    assert!(!detail.body.contains(COMPLAINT));
    for path in [
        format!("/patient/v1/clinic-lab-registrations/{order}"),
        format!("/patient/v1/clinic-lab-registrations/{order}/payment-options"),
    ] {
        let r = w.get(&p, &path).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{path}");
    }
    let foreign = w.get(&q, &format!("{BOOK}/{order}")).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));

    // Bayar: harga terkunci menyalin PB-01/02/03; konfirmasi satu kali; slot dipesan; penahanan dihapus.
    let reference = w.pay_qris(&p, order).await;
    let snapshot: Vec<String> = sqlx::query_scalar(
        "SELECT s.param_code FROM app.order_parameter_snapshot s \
           JOIN app.payment_attempt a ON a.order_price_lock_id = s.order_price_lock_id \
          WHERE a.gateway_order_ref = $1 ORDER BY s.param_code",
    )
    .bind(&reference)
    .fetch_all(&w.app)
    .await
    .unwrap();
    assert_eq!(snapshot, ["pb_01", "pb_02", "pb_03"]);
    let paid = w
        .post(
            &p,
            &format!("/patient/v1/payment-simulations/{reference}/outcomes"),
            None,
            &json!({ "outcome": "paid" }),
        )
        .await;
    assert_eq!(
        (paid.status, rc(&paid).as_str()),
        (200, "0000"),
        "{}",
        paid.body
    );
    assert_eq!(
        w.status(order).await,
        (
            "confirmed".to_string(),
            Some("payment_captured".to_string())
        )
    );
    assert_eq!(w.booked_by(slot).await, Some(order));
    assert_eq!(w.holds(order).await, 0);
    assert_eq!(w.captures(order).await, 1);
    match w.notify(&reference, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::AlreadyApplied,
        } => {}
        other => panic!("notifikasi ganda: {other:?}"),
    }
    assert_eq!(w.captures(order).await, 1);
    // US-304 AC2: tenaga kesehatan diberi tahu tepat sekali (notifikasi ganda tidak memberi tahu lagi); sesi 2 jam lagi
    // = templat "sesi baru".
    w.assert_practitioner_notified_once(order, &f, "practitioner_consultation_booked")
        .await;
    // Detail oleh akun lain di atas tercatat E-05 hasil gagal atas objek pesanan ini (TD-1642, ditulis di latar
    // belakang); diperiksa di test khususnya, di sini hanya event pesanan.
    let events: Vec<Value> = w
        .events_of(order)
        .await
        .into_iter()
        .filter(|e| e["event_code"] != "e_05")
        .collect();
    assert_eq!(
        actions(&events),
        ["patient_order_created", "patient_order_paid"]
    );
    audit_support::assert_events_complete(&events, &["e_09"]);
    // Bukti pembayaran lewat rute konsultasi; rute klinik/lab = 404.
    let receipt = w.get(&p, &format!("{BOOK}/{order}/payment-receipt")).await;
    assert_eq!((receipt.status, rc(&receipt).as_str()), (200, "0000"));
    let wrong = w
        .get(
            &p,
            &format!("/patient/v1/clinic-lab-registrations/{order}/payment-receipt"),
        )
        .await;
    assert_eq!((wrong.status, rc(&wrong).as_str()), (404, "3001"));
    let detail = w.get(&p, &format!("{BOOK}/{order}")).await;
    assert_eq!(detail.json()["data"]["status"], "confirmed");
    assert_eq!(detail.json()["data"]["payment_due_at"], Value::Null);
    // Penanda bukti jalur sukses (endpoint_envelope_coverage); envelope tiap respons diperiksa di `World::get/post`.
    common::assert_sukses("POST", "/patient/v1/consultation-bookings");
    common::assert_sukses("GET", "/patient/v1/consultation-bookings/{order_id}");
    common::assert_sukses(
        "GET",
        "/patient/v1/consultation-bookings/{order_id}/payment-options",
    );
    common::assert_sukses(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/payment-attempts",
    );
    common::assert_sukses(
        "GET",
        "/patient/v1/consultation-bookings/{order_id}/payment-receipt",
    );
}

// trace: ADR-038 butir 3.3, 4, 6, 9 (sakelar), KEPUTUSAN-2287 (PPN profesi), US-304 AC1 (validasi tanpa gema): penolakan
// tanpa efek dan tanpa DEK
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rejected_bookings_write_nothing_and_create_no_keys() {
    let off = world(None).await;
    let p = off.patient().await;
    let f = off.health_worker("doctor", 365).await;
    let slot = off.slot(f.health_worker_id, 120).await;
    let r = off.book(&p, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3213"), "sakelar mati");
    // Sakelar diperiksa sebelum badan dinilai.
    let r = off.book_with(&p, new_id(), &json!({"x": 1})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3213"));
    assert_eq!(off.orders_of(&p).await, 0);

    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let other = w.health_worker("doctor", 365).await;
    let taxable = w.health_worker("psychologist", 365).await;
    let expired_sip = w.health_worker("doctor", -1).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let cases = [
        // Slot milik tenaga kesehatan lain.
        (
            body(&p, other.health_worker_id, slot, None, PRICE),
            409,
            "3208",
        ),
        // Jenis berbeda dari slot.
        (
            {
                let mut b = body(&p, f.health_worker_id, slot, None, PRICE);
                b["consultation_mode"] = json!("video");
                b
            },
            409,
            "3208",
        ),
        // SIP berakhir: tidak siap melayani.
        (
            body(
                &p,
                expired_sip.health_worker_id,
                w.slot(expired_sip.health_worker_id, 120).await,
                None,
                PRICE,
            ),
            409,
            "3208",
        ),
        // PPN profesi `taxable`.
        (
            body(
                &p,
                taxable.health_worker_id,
                w.slot(taxable.health_worker_id, 120).await,
                None,
                PRICE,
            ),
            409,
            "3213",
        ),
        // Harga berbeda.
        (
            body(&p, f.health_worker_id, slot, None, PRICE - 1),
            409,
            "3209",
        ),
        // Sesi mulai 20 menit lalu: B = mulai + 15 menit sudah lewat.
        (
            body(
                &p,
                f.health_worker_id,
                w.slot(f.health_worker_id, -20).await,
                None,
                PRICE,
            ),
            409,
            "3208",
        ),
        // Sesi mulai 12 menit lalu: B − sekarang < 5 menit.
        (
            body(
                &p,
                f.health_worker_id,
                w.slot(f.health_worker_id, -12).await,
                None,
                PRICE,
            ),
            409,
            "3208",
        ),
        // Slot tidak ada.
        (
            body(&p, f.health_worker_id, new_id(), None, PRICE),
            409,
            "3208",
        ),
        // Keluhan terlalu panjang: 1001 tanpa menggemakan nilai.
        (
            body(
                &p,
                f.health_worker_id,
                slot,
                Some(&"rahasia".repeat(80)),
                PRICE,
            ),
            422,
            "1001",
        ),
    ];
    for (b, status, code) in cases {
        let r = w.book_with(&p, new_id(), &b).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (status, code),
            "{b} → {}",
            r.body
        );
        assert!(!r.body.contains("rahasiarahasia"));
    }
    // Penerima layanan akun lain = 3001.
    let q = w.patient().await;
    let mut foreign = body(&p, f.health_worker_id, slot, None, PRICE);
    foreign["care_recipient_id"] = json!(q.owner.hyphenated().to_string());
    let r = w.book_with(&p, new_id(), &foreign).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    assert_eq!(w.orders_of(&p).await, 0);
    assert_eq!(w.keys_created(), 0, "penolakan tidak memanggil OpenBao");

    // Slot yang sedang ditahan pasien lain = 3208 tanpa efek.
    let held = w.book(&q, f.health_worker_id, slot).await;
    assert_eq!((held.status, rc(&held).as_str()), (201, "0000"));
    let r = w.book(&p, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"));
    assert_eq!(w.orders_of(&p).await, 0);
}

// trace: ADR-038 butir 13 (3226 hanya menghitung penahanan aktif; per akun dan per akun + tenaga kesehatan), butir 3.5
// (job PB-07 menghapus penahanan), jeda 1006 sesudah tiga kedaluwarsa PB-07 berturut-turut
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unpaid_limits_count_active_holds_and_repeated_expiries_start_a_cooldown() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let a = w.health_worker("doctor", 365).await;
    let b = w.health_worker("doctor", 365).await;
    let c = w.health_worker("doctor", 365).await;
    let first = w
        .book(
            &p,
            a.health_worker_id,
            w.slot(a.health_worker_id, 120).await,
        )
        .await;
    assert_eq!((first.status, rc(&first).as_str()), (201, "0000"));
    let first = order_of(&first);
    // Per akun + tenaga kesehatan = 1.
    let r = w
        .book(
            &p,
            a.health_worker_id,
            w.slot(a.health_worker_id, 180).await,
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3226"));
    let second = w
        .book(
            &p,
            b.health_worker_id,
            w.slot(b.health_worker_id, 120).await,
        )
        .await;
    assert_eq!((second.status, rc(&second).as_str()), (201, "0000"));
    // Per akun = 2.
    let c_slot = w.slot(c.health_worker_id, 120).await;
    let r = w.book(&p, c.health_worker_id, c_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3226"));
    let keys_before = w.keys_created();

    // Penahanan yang habis tidak dihitung walau job belum berjalan.
    w.elapse_hold(first).await;
    let third = w.book(&p, c.health_worker_id, c_slot).await;
    assert_eq!((third.status, rc(&third).as_str()), (201, "0000"));
    assert_eq!(w.keys_created(), keys_before + 2);

    // Job PB-07: "Kedaluwarsa" (pb_07_elapsed), penahanan dihapus; idempoten.
    match expire_unpaid_registration(&w.app, &SystemClock, first)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    assert_eq!(
        w.status(first).await,
        ("expired".to_string(), Some("pb_07_elapsed".to_string()))
    );
    assert_eq!(w.holds(first).await, 0);
    match expire_unpaid_registration(&w.app, &SystemClock, first)
        .await
        .unwrap()
    {
        UnpaidExpiry::Skipped => {}
        other => panic!("ulang: {other:?}"),
    }
    let expired = w.events_of(first).await;
    assert_eq!(
        actions(&expired),
        ["patient_order_created", "patient_order_expired"]
    );
    audit_support::assert_events_complete(&expired, &["e_09"]);

    // Dua pesanan lain kedaluwarsa juga → tiga berturut-turut → jeda 1006 tanpa efek.
    for order in [order_of(&second), order_of(&third)] {
        w.elapse_hold(order).await;
        expire_unpaid_registration(&w.app, &SystemClock, order)
            .await
            .unwrap();
    }
    let d = w.health_worker("doctor", 365).await;
    let r = w
        .book(
            &p,
            d.health_worker_id,
            w.slot(d.health_worker_id, 120).await,
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"), "{}", r.body);
    assert_eq!(w.orders_of(&p).await, 3);
}

// trace: ADR-038 butir 13 (batas laju per akun sebelum validasi badan, 1006)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn booking_attempts_are_rate_limited_per_account() {
    let w = world(Some(ConsultationBookingLimits {
        attempts_per_window: 2,
        ..LIMITS
    }))
    .await;
    let p = w.patient().await;
    for _ in 0..2 {
        let r = w.book_with(&p, new_id(), &json!({"x": 1})).await;
        assert_eq!((r.status, rc(&r).as_str()), (422, "1001"));
    }
    let r = w.book_with(&p, new_id(), &json!({"x": 1})).await;
    assert_eq!((r.status, rc(&r).as_str()), (429, "1006"));
    // Akun lain tidak terpengaruh.
    let q = w.patient().await;
    let r = w.book_with(&q, new_id(), &json!({"x": 1})).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"));
}

// trace: ADR-038 butir 3.3 (pengambilalihan penahanan habis: pemilik lama "Kedaluwarsa" pb_07_elapsed), 3.4 langkah 5
// dan 7 (dana untuk slot yang ditahan pesanan lain = late_unavailable tanpa tangkapan), butir 3.4 (dana sesudah
// penahanan habis tetapi sebelum batas konfirmasi snapshot = tertangkap, Q2 = C), nominal berbeda = Kedaluwarsa
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn late_funds_are_captured_only_while_the_session_can_still_be_served() {
    let w = world(Some(LIMITS)).await;
    let a = w.patient().await;
    let b = w.patient().await;
    let f = w.health_worker("doctor", 365).await;

    // Pengambilalihan: penahanan A habis, B memesan slot yang sama; dana A kemudian = late_unavailable.
    let slot = w.slot(f.health_worker_id, 120).await;
    let order_a = order_of(&w.book(&a, f.health_worker_id, slot).await);
    let reference_a = w.pay_qris(&a, order_a).await;
    w.elapse_hold(order_a).await;
    let r = w.book(&b, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let order_b = order_of(&r);
    assert_eq!(
        w.status(order_a).await,
        ("expired".to_string(), Some("pb_07_elapsed".to_string()))
    );
    assert_eq!(w.holds(order_a).await, 0);
    match w.notify(&reference_a, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("dana A: {other:?}"),
    }
    let outcome: String = sqlx::query_scalar(
        "SELECT r.outcome FROM app.payment_receipt r JOIN app.payment_attempt t ON t.id = r.payment_attempt_id \
          WHERE t.gateway_order_ref = $1",
    )
    .bind(&reference_a)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(outcome, "late_unavailable");
    assert_eq!(w.captures(order_a).await, 0);
    // US-304 AC2 negatif: dana yang tidak mengonfirmasi tidak memberi tahu tenaga kesehatan.
    assert!(w.practitioner_inbox(order_a).await.is_empty());
    assert!(w.practitioner_email_jobs(order_a).await.is_empty());
    assert_eq!(w.status(order_a).await.0, "expired");
    assert_eq!(w.booked_by(slot).await, None);
    assert_eq!(w.holds(order_b).await, 1);

    // Q2 = C: penahanan B habis tetapi belum diambil siapa pun dan sebelum batas konfirmasi → dana B tertangkap.
    let reference_b = w.pay_qris(&b, order_b).await;
    w.elapse_hold(order_b).await;
    match w.notify(&reference_b, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("dana B: {other:?}"),
    }
    assert_eq!(w.status(order_b).await.0, "confirmed");
    w.assert_practitioner_notified_once(order_b, &f, "practitioner_consultation_booked")
        .await;
    assert_eq!(w.booked_by(slot).await, Some(order_b));
    assert_eq!(w.holds(order_b).await, 0);

    // Nominal berbeda: "Kedaluwarsa" (amount_mismatch), penahanan dihapus, slot bebas lagi untuk pasien lain.
    let slot2 = w.slot(f.health_worker_id, 240).await;
    let order_c = order_of(&w.book(&a, f.health_worker_id, slot2).await);
    let reference_c = w.pay_qris(&a, order_c).await;
    w.notify(&reference_c, PRICE - 1).await;
    assert_eq!(
        w.status(order_c).await,
        ("expired".to_string(), Some("amount_mismatch".to_string()))
    );
    assert_eq!(w.holds(order_c).await, 0);
    assert_eq!(w.captures(order_c).await, 0);
    assert!(w.practitioner_inbox(order_c).await.is_empty());
    assert!(w.practitioner_email_jobs(order_c).await.is_empty());
    let c = w.patient().await;
    let r = w.book(&c, f.health_worker_id, slot2).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let events = w.events_of(order_c).await;
    audit_support::assert_events_complete(&events, &["e_09"]);
}

// trace: US-304 AC2 (tenaga kesehatan diberi tahu), ADR-038 butir 9 dan 11, `[USER]` KEPUTUSAN-2026 (pesanan yang
// dikonfirmasi sesudah jam mulai: templat "sesi sudah dimulai, pasien menunggu", tepat satu kali)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn funds_after_the_start_notify_the_health_worker_that_the_patient_is_waiting() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    // Mulai 5 menit lalu: batas konfirmasi = mulai + PB-02 (15 menit) masih 10 menit lagi (> M 5 menit).
    let slot = w.slot(f.health_worker_id, -5).await;
    let r = w.book(&p, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let order = order_of(&r);
    assert!(
        w.practitioner_inbox(order).await.is_empty(),
        "belum dibayar"
    );
    let reference = w.pay_qris(&p, order).await;
    for _ in 0..2 {
        w.notify(&reference, PRICE).await;
    }
    assert_eq!(w.status(order).await.0, "confirmed");
    w.assert_practitioner_notified_once(order, &f, "practitioner_consultation_booked_started")
        .await;
}

// trace: ADR-038 butir 3.5 (batal sebelum bayar: penahanan dihapus, slot bebas), butir 5 (acuan retensi
// consultation_unpaid untuk kedua DEK), PRD §3.6, KU-05 (kiriman ulang tanpa efek), KU-03 (akun lain 404), 3227
// (instruksi masih berlaku), 3005 (sudah dibayar)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_cancels_an_unpaid_booking_and_the_slot_is_free_again() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let order = order_of(&w.book(&p, f.health_worker_id, slot).await);
    let cancel = format!("{BOOK}/{order}/cancel");

    // Akun lain = 404 tanpa efek; rute klinik/lab untuk pesanan konsultasi = 404.
    let r = w.post(&q, &cancel, None, &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
    let r = w
        .post(
            &p,
            &format!("/patient/v1/clinic-lab-registrations/{order}/cancel"),
            None,
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));

    // Instruksi pembayaran masih berlaku = 3227 tanpa efek.
    w.pay_qris(&p, order).await;
    let r = w.post(&p, &cancel, None, &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3227"), "{}", r.body);
    assert_eq!(w.status(order).await.0, "awaiting_payment");
    assert_eq!(w.holds(order).await, 1);
    // 45 menit kemudian menurut jam aplikasi (instruksi berakhir bersama penahanan PB-07 30 menit, job belum berjalan):
    // pembatalan menutup instruksi yang lewat masa berlaku lalu membatalkan pesanan.
    let later_at = whole_second(SystemClock.now() + time::Duration::minutes(45));
    let later = world_with(Some(LIMITS), Arc::new(FixedClock::new(later_at))).await;
    let lp = later.same_patient(&p).await;
    let r = later.post(&lp, &cancel, None, &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "cancelled_by_patient");
    // TD-2520: waktu event pembatalan = jam aplikasi, bukan jam DB.
    assert_eq!(
        status_event_times(&w, order).await.last(),
        Some(&("cancelled_by_patient".to_string(), later_at))
    );
    common::assert_sukses(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/cancel",
    );
    assert_eq!(r.json()["data"]["payment_due_at"], Value::Null);
    assert_eq!(w.holds(order).await, 0);
    let attempt: (String, Option<String>) = sqlx::query_as(
        "SELECT s.status, e.reason_code FROM app.payment_attempt a \
           JOIN app.payment_attempt_state s ON s.payment_attempt_id = a.id \
           JOIN app.payment_attempt_status_event e \
             ON e.payment_attempt_id = s.payment_attempt_id AND e.version = s.version \
          WHERE a.patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        attempt,
        (
            "expired".to_string(),
            Some("instruction_expired".to_string())
        )
    );
    let anchors: Vec<String> = sqlx::query_scalar(
        "SELECT a.retention_category FROM app.data_key_retention_anchor a \
           JOIN app.consultation_session cs ON a.data_key_id IN (cs.chat_data_key_id, cs.clinical_data_key_id) \
          WHERE cs.patient_order_id = $1 ORDER BY 1",
    )
    .bind(order)
    .fetch_all(&w.owner)
    .await
    .unwrap();
    assert_eq!(anchors, ["consultation_unpaid", "consultation_unpaid"]);
    // Kiriman ulang = 200 tanpa event baru.
    let again = later.post(&lp, &cancel, None, &json!({})).await;
    assert_eq!((again.status, rc(&again).as_str()), (200, "0000"));
    let events = w.events_of(order).await;
    assert_eq!(
        actions(&events),
        ["patient_order_created", "patient_order_cancelled"]
    );
    audit_support::assert_events_complete(&events, &["e_09"]);
    // Slot bebas untuk pasien lain.
    let r = w.book(&q, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);

    // Sudah dibayar = 3005.
    let slot2 = w.slot(f.health_worker_id, 240).await;
    let paid = order_of(&w.book(&p, f.health_worker_id, slot2).await);
    let reference = w.pay_qris(&p, paid).await;
    w.notify(&reference, PRICE).await;
    assert_eq!(w.status(paid).await.0, "confirmed");
    let r = w
        .post(&p, &format!("{BOOK}/{paid}/cancel"), None, &json!({}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"));
}

/// Acuan retensi (kategori, waktu acuan) kedua DEK sesi pesanan `order`, urut kategori lalu waktu.
async fn anchors_of(w: &World, order: Uuid) -> Vec<(String, time::OffsetDateTime)> {
    sqlx::query_as(
        "SELECT a.retention_category, a.retention_anchor_at FROM app.data_key_retention_anchor a \
           JOIN app.consultation_session cs ON a.data_key_id IN (cs.chat_data_key_id, cs.clinical_data_key_id) \
          WHERE cs.patient_order_id = $1 ORDER BY 1, 2",
    )
    .bind(order)
    .fetch_all(&w.owner)
    .await
    .unwrap()
}

/// Kunci kursor job acuan `consultation_unpaid` untuk pesanan `order`: `(order_state.updated_at, patient_order_id)`.
async fn sweep_key(w: &World, order: Uuid) -> (time::OffsetDateTime, Uuid) {
    let at: time::OffsetDateTime =
        sqlx::query_scalar("SELECT updated_at FROM app.order_state WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&w.owner)
            .await
            .unwrap();
    (at, order)
}

/// Posisi kursor job acuan `consultation_unpaid` (TD-1380).
async fn unpaid_anchor_cursor(w: &World) -> Option<(time::OffsetDateTime, Uuid)> {
    sqlx::query_as(
        "SELECT position_updated_at, position_order_id FROM app.order_sweep_cursor \
          WHERE sweep_name = 'consultation_unpaid_anchor'",
    )
    .fetch_optional(&w.owner)
    .await
    .unwrap()
}

/// Meletakkan kursor job acuan `consultation_unpaid` di `position` tanpa syarat (hanya test; boleh mundur).
async fn put_unpaid_anchor_cursor(w: &World, position: (time::OffsetDateTime, Uuid)) {
    sqlx::query(
        "INSERT INTO app.order_sweep_cursor (id, sweep_name, position_updated_at, position_order_id) \
         VALUES ($1, 'consultation_unpaid_anchor', $2, $3) \
         ON CONFLICT (sweep_name) DO UPDATE \
            SET position_updated_at = EXCLUDED.position_updated_at, position_order_id = EXCLUDED.position_order_id",
    )
    .bind(new_id())
    .bind(position.0)
    .bind(position.1)
    .execute(&w.owner)
    .await
    .unwrap();
}

/// Kunci proyeksi status pesanan `order` dipegang transaksi pemilik skema sampai transaksi itu di-rollback.
async fn hold_order_lock(w: &World, order: Uuid) -> sqlx::Transaction<'static, sqlx::Postgres> {
    let mut tx = w.owner.begin().await.unwrap();
    sqlx::query("SELECT 1 FROM app.order_state WHERE patient_order_id = $1 FOR UPDATE")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

// trace: TD-1309 (bentuk kueri kepemilikan ADR-038 butir 12 di kueri kunci batal): akun lain mendapat 404 seketika
// walau pesanan pemiliknya sedang dikunci transaksi lain, dan pesanan itu tidak berubah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_by_another_account_never_waits_on_the_owners_order_lock() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let order = order_of(&w.book(&p, f.health_worker_id, slot).await);
    let cancel = format!("{BOOK}/{order}/cancel");

    let lock = hold_order_lock(&w, order).await;
    let r = tokio::time::timeout(
        Duration::from_secs(5),
        w.post(&q, &cancel, None, &json!({})),
    )
    .await
    .expect("pembatalan akun lain menunggu kunci pesanan pemiliknya (TD-1309)");
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    lock.rollback().await.unwrap();
    assert_eq!(w.status(order).await.0, "awaiting_payment");
    assert_eq!(w.holds(order).await, 1);
    // Pemilik tetap dapat membatalkan.
    let r = w.post(&p, &cancel, None, &json!({})).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
}

// trace: TD-1311 (ADR-038 butir 3.1, 3.3): jam dibaca ulang SESUDAH slot dikunci. B menunggu kunci slot; selama menunggu,
// penahanan A habis menurut jam aplikasi. Penilaian dengan jam lama = 3208; dengan jam sesudah kunci = A diambil alih
// ("Kedaluwarsa" pb_07_elapsed) dan B memegang slot dengan batas bayar dari jam baru.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn booking_reads_the_clock_again_after_locking_the_slot() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let a = w.patient().await;
    let b = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let order_a = order_of(&w.book(&a, f.health_worker_id, slot).await);
    assert_eq!(w.holds(order_a).await, 1);

    // Slot dikunci transaksi lain; B mulai memesan dengan jam yang masih di dalam penahanan A.
    let mut lock = w.owner.begin().await.unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    sqlx::query("SELECT 1 FROM app.consultation_slot WHERE id = $1 FOR UPDATE")
        .bind(slot)
        .execute(&mut *lock)
        .await
        .unwrap();
    let release = async {
        // Tunggu sampai transaksi pemesanan B benar-benar terhalang kunci slot ini.
        let mut blocked = false;
        for _ in 0..200 {
            let n: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity a WHERE $1 = ANY (pg_blocking_pids(a.pid))",
            )
            .bind(holder)
            .fetch_one(&w.owner)
            .await
            .unwrap();
            if n > 0 {
                blocked = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(blocked, "pemesanan B tidak pernah menunggu kunci slot");
        // Selama B menunggu: penahanan A (30 menit) habis menurut jam aplikasi.
        clock.shift(time::Duration::minutes(31));
        lock.rollback().await.unwrap();
    };
    let (r, ()) = tokio::join!(w.book(&b, f.health_worker_id, slot), release);
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let order_b = order_of(&r);
    assert_eq!(
        w.status(order_a).await,
        ("expired".to_string(), Some("pb_07_elapsed".to_string()))
    );
    assert_eq!(w.holds(order_a).await, 0);
    // Penahanan B dihitung dari jam sesudah kunci (+31 menit), bukan dari jam sebelum menunggu.
    let (created_at, expires_at): (time::OffsetDateTime, time::OffsetDateTime) = sqlx::query_as(
        "SELECT created_at, expires_at FROM app.inventory_hold WHERE patient_order_id = $1",
    )
    .bind(order_b)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert!(
        created_at > SystemClock.now() + time::Duration::minutes(30),
        "{created_at}"
    );
    assert_eq!(expires_at - created_at, time::Duration::minutes(30));
}

// trace: TD-1301, TD-1315, ADR-038 butir 5 (KEPUTUSAN-2286), TD-1380 (kursor: pesanan di belakang kursor tidak
// dibaca lagi, kursor maju melewati pesanan yang selesai dan tidak mundur), TD-2200 (penahan kursor dilaporkan): acuan consultation_unpaid untuk pesanan
// "Kedaluwarsa" tanpa bayar hanya sesudah scheduled_end_at; pesanan yang dikunci dilewati; ditulis sekali (putaran ulang tanpa efek), dengan
// waktu event "Kedaluwarsa"; pesanan Terkonfirmasi tidak pernah diberi acuan; acuan pembatalan tidak disentuh; dana yang
// masuk sesudah acuan = late_unavailable tanpa tangkapan (US-802 AC5 hanya sebelum batas konfirmasi B <= akhir sesi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn expired_unpaid_sessions_are_anchored_only_after_they_end() {
    let w = world(Some(LIMITS)).await;
    // Slot sudah mulai 5 menit lalu (berakhir 25 menit lagi): batas bayar = mulai + PB-02 (10 menit lagi). Slot test lain
    // berakhir paling cepat 150 menit lagi, sehingga jam job +40 menit hanya melewati akhir sesi di test ini.
    let after_end = || FixedClock::new(SystemClock.now() + time::Duration::minutes(40));
    let pa = w.patient().await;
    let fa = w.health_worker("doctor", 365).await;
    let order_a = order_of(
        &w.book(
            &pa,
            fa.health_worker_id,
            w.slot(fa.health_worker_id, -5).await,
        )
        .await,
    );
    let reference_a = w.pay_qris(&pa, order_a).await;
    w.elapse_hold(order_a).await;
    match expire_unpaid_registration(&w.app, &SystemClock, order_a)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    let expired_at: time::OffsetDateTime = sqlx::query_scalar(
        "SELECT e.created_at FROM app.order_status_event e WHERE e.patient_order_id = $1 AND e.to_status = 'expired'",
    )
    .bind(order_a)
    .fetch_one(&w.app)
    .await
    .unwrap();

    // Sesi belum berakhir: tanpa acuan (konfirmasi terlambat masih mungkin sampai B).
    let r = sweep_consultation_unpaid_anchors(&w.app, &SystemClock, 50, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    assert!(anchors_of(&w, order_a).await.is_empty());

    // Sesi berakhir, tetapi pesanan sedang dipegang transaksi lain (misalnya penerima dana): dilewati tanpa tulis.
    let lock = hold_order_lock(&w, order_a).await;
    let r = tokio::time::timeout(
        Duration::from_secs(10),
        sweep_consultation_unpaid_anchors(&w.app, &after_end(), 50, Duration::ZERO),
    )
    .await
    .expect("job menunggu kunci pesanan (harus SKIP LOCKED)")
    .unwrap();
    assert!(r.skipped >= 1, "{r:?}");
    assert!(anchors_of(&w, order_a).await.is_empty());
    lock.rollback().await.unwrap();

    // TD-1380: pesanan di belakang kursor tidak dibaca lagi. Kursor diletakkan tepat di A (seolah A sudah selesai): putaran
    // tidak menyentuh A walau sesinya berakhir dan DEK-nya belum beracuan, dan kursor tidak mundur.
    let a_key = sweep_key(&w, order_a).await;
    put_unpaid_anchor_cursor(&w, a_key).await;
    let r = sweep_consultation_unpaid_anchors(&w.app, &after_end(), 50, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    assert!(anchors_of(&w, order_a).await.is_empty());
    assert!(unpaid_anchor_cursor(&w).await.unwrap() >= a_key);
    // Kursor dipindah tepat sebelum A (hanya test; aplikasi tidak pernah memundurkan kursor).
    put_unpaid_anchor_cursor(&w, (a_key.0 - time::Duration::microseconds(1), a_key.1)).await;

    // TD-2200: A tepat sesudah kursor, sesinya sudah berakhir (±15 menit pada jam job), tetapi dipegang transaksi lain:
    // putaran melaporkan A sebagai penahan kursor; peringatan hanya bila melewati ambang.
    let lock = hold_order_lock(&w, order_a).await;
    let r = sweep_consultation_unpaid_anchors(&w.app, &after_end(), 50, Duration::ZERO)
        .await
        .unwrap();
    lock.rollback().await.unwrap();
    let stall = r.stalled.unwrap_or_else(|| panic!("{r:?}"));
    assert_eq!(stall.patient_order_id, order_a, "{r:?}");
    assert!(
        stall.ended_for >= Duration::from_secs(14 * 60)
            && stall.ended_for <= Duration::from_secs(17 * 60),
        "{r:?}"
    );
    assert!(warn_if_cursor_stalled(&r, Duration::from_secs(60)));
    assert!(!warn_if_cursor_stalled(
        &r,
        UnpaidAnchorSettings::DEFAULT.stall_alert
    ));

    // Sesudah kunci lepas: kedua DEK beracuan consultation_unpaid pada waktu event "Kedaluwarsa"; halaman kecil (1)
    // menguji pemindaian berhalaman.
    let r = sweep_consultation_unpaid_anchors(&w.app, &after_end(), 1, Duration::ZERO)
        .await
        .unwrap();
    assert!(r.anchored >= 1 && r.failed == 0, "{r:?}");
    // A selesai dan mengendap (jeda 0): kursor maju melewatinya, sehingga putaran berikutnya mulai sesudah A.
    assert!(unpaid_anchor_cursor(&w).await.unwrap() >= a_key);
    let expected = vec![
        ("consultation_unpaid".to_string(), expired_at),
        ("consultation_unpaid".to_string(), expired_at),
    ];
    assert_eq!(anchors_of(&w, order_a).await, expected);
    // Putaran ulang tanpa efek dan tanpa galat (acuan sekali-isi tidak ditulis dua kali).
    let r = sweep_consultation_unpaid_anchors(&w.app, &after_end(), 50, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    assert_eq!(anchors_of(&w, order_a).await, expected);

    // Dana yang tetap masuk sesudah acuan (TD-1315): late_unavailable (antrean Keuangan RF-13), tanpa tangkapan, status
    // tetap "Kedaluwarsa", slot tidak dipesan.
    match w.notify(&reference_a, PRICE).await {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("dana A: {other:?}"),
    }
    let outcome: String = sqlx::query_scalar(
        "SELECT r.outcome FROM app.payment_receipt r JOIN app.payment_attempt t ON t.id = r.payment_attempt_id \
          WHERE t.gateway_order_ref = $1",
    )
    .bind(&reference_a)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(outcome, "late_unavailable");
    assert_eq!(w.captures(order_a).await, 0);
    assert_eq!(w.status(order_a).await.0, "expired");

    // Pesanan Terkonfirmasi yang sesinya berakhir tidak pernah diberi acuan consultation_unpaid.
    let pb = w.patient().await;
    let fb = w.health_worker("doctor", 365).await;
    let order_b = order_of(
        &w.book(
            &pb,
            fb.health_worker_id,
            w.slot(fb.health_worker_id, -5).await,
        )
        .await,
    );
    let reference_b = w.pay_qris(&pb, order_b).await;
    w.notify(&reference_b, PRICE).await;
    assert_eq!(w.status(order_b).await.0, "confirmed");

    // Pesanan yang dibatalkan sebelum bayar sudah beracuan di transaksi pembatalan; job tidak menyentuhnya.
    let pc = w.patient().await;
    let fc = w.health_worker("doctor", 365).await;
    let order_c = order_of(
        &w.book(
            &pc,
            fc.health_worker_id,
            w.slot(fc.health_worker_id, -5).await,
        )
        .await,
    );
    let r = w
        .post(&pc, &format!("{BOOK}/{order_c}/cancel"), None, &json!({}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let cancelled = anchors_of(&w, order_c).await;
    assert_eq!(cancelled.len(), 2);

    let r = sweep_consultation_unpaid_anchors(&w.app, &after_end(), 50, Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
    assert!(anchors_of(&w, order_b).await.is_empty());
    assert_eq!(anchors_of(&w, order_c).await, cancelled);
    assert_eq!(anchors_of(&w, order_a).await, expected);
}

impl World {
    /// Anggota keluarga (anak) pasien `p` dengan identitas disetujui (syarat memesan, US-107).
    async fn family_member(&self, p: &Patient) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             SELECT $1, pt.id, false, 'child', 'Anak Konsultasi Sintetis', DATE '2015-01-01', 'male' \
               FROM app.patient pt WHERE pt.account_id = $2",
        )
        .bind(id)
        .bind(p.account_id)
        .execute(&self.app)
        .await
        .unwrap();
        self.approved_identity(p.account_id, id).await;
        id
    }

    /// Riwayat konsultasi pasien `p` dengan query `query` (tanpa `?`).
    async fn history(&self, p: &Patient, query: &str) -> Resp {
        let path = if query.is_empty() {
            BOOK.to_string()
        } else {
            format!("{BOOK}?{query}")
        };
        let r = self.get(p, &path).await;
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r
    }

    /// Event E-05 di `audit_outbox` untuk subjek `subject`.
    async fn e05_of_subject(&self, subject: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
              WHERE payload ->> 'event_code' = 'e_05' AND payload -> 'subjects' -> 0 ->> 'subject_id' = $1",
        )
        .bind(subject.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn history_orders(r: &Resp) -> Vec<String> {
    r.json()["data"]["items"]
        .as_array()
        .unwrap_or_else(|| panic!("bukan halaman: {}", r.body))
        .iter()
        .map(|i| i["order_id"].as_str().unwrap().to_string())
        .collect()
}

// trace: US-310 AC1 (daftar sesi diri atau anggota keluarga dengan tanggal, tenaga kesehatan, jenis, status;
// TC-US-310-1), AC3 (anggota keluarga yang sudah dihapus tetap dapat dilihat; TC-US-310-5), KU-03 (penerima layanan
// akun lain = 3001 + E-05 hasil gagal; TC-US-310-4), KEPUTUSAN-07 (daftar ringkas tanpa E-05 berhasil)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_sees_consultation_history_for_self_and_family_but_never_for_another_account() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let child = w.family_member(&p).await;

    // Belum ada sesi: halaman kosong.
    let r = w.history(&p, "").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(history_orders(&r).is_empty());
    assert_eq!(r.json()["data"]["has_more"], false);

    // Sesi diri sendiri dibayar (Terkonfirmasi); sesi anak dengan keluhan menunggu bayar; sesi pasien lain.
    let slot_self = w.slot(f.health_worker_id, 120).await;
    let own = order_of(&w.book(&p, f.health_worker_id, slot_self).await);
    let reference = w.pay_qris(&p, own).await;
    w.notify(&reference, PRICE).await;
    assert_eq!(w.status(own).await.0, "confirmed");
    let slot_child = w.slot(f.health_worker_id, 240).await;
    let mut req = body(&p, f.health_worker_id, slot_child, Some(COMPLAINT), PRICE);
    req["care_recipient_id"] = json!(child.hyphenated().to_string());
    let r = w.book_with(&p, new_id(), &req).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let for_child = order_of(&r);
    let slot_other = w.slot(f.health_worker_id, 360).await;
    let foreign = order_of(&w.book(&q, f.health_worker_id, slot_other).await);

    // AC1: semua sesi milik akun, terbaru dulu, dengan tanggal, tenaga kesehatan, jenis, dan status.
    let r = w.history(&p, "").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/consultation-bookings");
    assert_eq!(history_orders(&r), [for_child.to_string(), own.to_string()]);
    assert!(
        !r.body.contains(COMPLAINT),
        "keluhan tidak boleh ke riwayat"
    );
    assert!(!r.body.contains(&foreign.to_string()));
    let items = r.json()["data"]["items"].clone();
    let (c, o) = (&items[0], &items[1]);
    assert_eq!(c["status"], "awaiting_payment");
    assert_eq!(o["status"], "confirmed");
    assert_eq!(c["care_recipient_id"], child.hyphenated().to_string());
    assert_eq!(c["care_recipient_name"], "Anak Konsultasi Sintetis");
    assert_eq!(o["care_recipient_name"], "Pasien Konsultasi Sintetis");
    for item in [c, o] {
        assert_eq!(item["consultation_mode"], "chat");
        assert_eq!(item["duration_minutes"], 30);
        assert_eq!(item["price_idr"], PRICE);
        assert_eq!(
            item["health_worker"]["id"],
            f.health_worker_id.hyphenated().to_string()
        );
        assert_eq!(item["health_worker"]["full_name"], "Nakes Sintetis");
        assert_eq!(item["health_worker"]["profession"], "doctor");
        assert!(
            item["clinic"]["display_name"]
                .as_str()
                .unwrap()
                .starts_with("Klinik Konsultasi")
        );
        assert!(item["scheduled_start_at"].as_str().is_some());
        assert!(item.get("chief_complaint").is_none());
    }

    // Memilih diri sendiri atau anggota keluarga; filter status.
    let r = w
        .history(&p, &format!("care_recipient_id={}", p.owner))
        .await;
    assert_eq!(history_orders(&r), [own.to_string()]);
    let r = w.history(&p, &format!("care_recipient_id={child}")).await;
    assert_eq!(history_orders(&r), [for_child.to_string()]);
    let r = w.history(&p, "status=confirmed").await;
    assert_eq!(history_orders(&r), [own.to_string()]);

    // Halaman keyset: limit 1 → cursor → halaman kedua terakhir; cursor pesanan akun lain = halaman kosong.
    let r = w.history(&p, "limit=1").await;
    assert_eq!(history_orders(&r), [for_child.to_string()]);
    assert_eq!(r.json()["data"]["has_more"], true);
    let cursor = r.json()["data"]["next_cursor"]
        .as_str()
        .unwrap()
        .to_string();
    let r = w.history(&p, &format!("limit=1&cursor={cursor}")).await;
    assert_eq!(history_orders(&r), [own.to_string()]);
    assert_eq!(r.json()["data"]["has_more"], false);
    let r = w.history(&p, &format!("cursor={foreign}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"));
    assert!(history_orders(&r).is_empty());

    // Parameter tidak valid = 1001.
    for bad in [
        "limit=0",
        "limit=101",
        "care_recipient_id=bukan-uuid",
        "cursor=bukan-uuid",
        "status=dibayar",
        "tidak_dikenal=1",
    ] {
        let r = w.history(&p, bad).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }

    // KU-03: pasien lain tidak melihat sesi p, dan penerima layanan p sebagai filter = 3001 yang sama dengan ID acak.
    let r = w.history(&q, "").await;
    assert_eq!(history_orders(&r), [foreign.to_string()]);
    let denied = w.history(&q, &format!("care_recipient_id={child}")).await;
    let missing = w
        .history(&q, &format!("care_recipient_id={}", new_id()))
        .await;
    assert_eq!((denied.status, rc(&denied).as_str()), (404, "3001"));
    assert_eq!((missing.status, rc(&missing).as_str()), (404, "3001"));
    assert!(!denied.body.contains(&child.to_string()));
    // E-05 hasil gagal atas subjek anak p, pelaku q, ditulis di latar belakang.
    let mut events = Vec::new();
    for _ in 0..100 {
        events = w.e05_of_subject(child).await;
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_event_complete(&events[0], "e_05");
    assert_eq!(events[0]["outcome"], "failure");
    assert_eq!(events[0]["outcome_reason_code"], "access_denied");
    assert_eq!(
        events[0]["actor_account_id"],
        q.account_id.hyphenated().to_string()
    );
    // Daftar ringkas milik sendiri tidak mencatat E-05 berhasil (KEPUTUSAN-07).
    assert!(w.e05_of_subject(p.owner).await.is_empty());

    // AC3: anggota keluarga dihapus (dan profil tenaga kesehatan dinonaktifkan): riwayatnya tetap dapat dilihat, juga
    // lewat filter, dengan nama penerima layanan dan tenaga kesehatan.
    sqlx::query(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji riwayat' WHERE id = $1",
    )
    .bind(child)
    .execute(&w.owner)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = 'uji riwayat' WHERE id = $1",
    )
    .bind(f.health_worker_id)
    .execute(&w.owner)
    .await
    .unwrap();
    let r = w.history(&p, "").await;
    assert_eq!(history_orders(&r), [for_child.to_string(), own.to_string()]);
    let r = w.history(&p, &format!("care_recipient_id={child}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(history_orders(&r), [for_child.to_string()]);
    let item = &r.json()["data"]["items"][0];
    assert_eq!(item["care_recipient_name"], "Anak Konsultasi Sintetis");
    assert_eq!(item["health_worker"]["full_name"], "Nakes Sintetis");
    // Anggota keluarga yang dihapus tetap milik akun lain bagi q: 3001.
    let r = w.history(&q, &format!("care_recipient_id={child}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"));
}

// trace: TD-1907, KEPUTUSAN-2810 [USER] (US-310 AC1): tanpa saringan status, riwayat menyembunyikan pesanan yang tidak
// jadi dibayar (Kedaluwarsa; Dibatalkan pasien sebelum bayar); batal sesudah bayar tetap tampil; saringan status
// eksplisit tetap menampilkan keduanya; cursor tetap benar melewati pesanan tersembunyi (juga cursor yang menunjuk
// pesanan tersembunyi)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn history_hides_orders_that_were_never_paid_unless_their_status_is_asked_for() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let mut hw = Vec::new();
    for _ in 0..5 {
        hw.push(w.health_worker("doctor", 365).await);
    }
    // Urutan dibuat (lama ke baru): terkonfirmasi, kedaluwarsa, batal sesudah bayar, batal sebelum bayar, menunggu bayar.
    let (confirmed, _) = w.confirmed(&p, &hw[0], 3 * 24 * 60).await;
    let slot = w.slot(hw[1].health_worker_id, 120).await;
    let expired = order_of(&w.book(&p, hw[1].health_worker_id, slot).await);
    w.elapse_hold(expired).await;
    match expire_unpaid_registration(&w.app, &SystemClock, expired)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    assert_eq!(w.status(expired).await.0, "expired");
    let (paid_cancel, _) = w.confirmed(&p, &hw[2], 3 * 24 * 60).await;
    let r = w.cancel_paid(&p, paid_cancel, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let slot = w.slot(hw[3].health_worker_id, 120).await;
    let unpaid_cancel = order_of(&w.book(&p, hw[3].health_worker_id, slot).await);
    let r = w
        .post(
            &p,
            &format!("{BOOK}/{unpaid_cancel}/cancel"),
            None,
            &json!({}),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    for o in [paid_cancel, unpaid_cancel] {
        assert_eq!(w.status(o).await.0, "cancelled_by_patient");
    }
    let slot = w.slot(hw[4].health_worker_id, 120).await;
    let awaiting = order_of(&w.book(&p, hw[4].health_worker_id, slot).await);
    let ids = |v: &[Uuid]| v.iter().map(|o| o.to_string()).collect::<Vec<_>>();

    // Bawaan: tanpa pesanan yang tidak jadi dibayar.
    let r = w.history(&p, "").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(history_orders(&r), ids(&[awaiting, paid_cancel, confirmed]));
    assert_eq!(r.json()["data"]["has_more"], false);

    // Saringan eksplisit tetap menampilkannya; "Dibatalkan pasien" memuat batal sebelum dan sesudah bayar.
    let r = w.history(&p, "status=expired").await;
    assert_eq!(history_orders(&r), ids(&[expired]));
    let r = w.history(&p, "status=cancelled_by_patient").await;
    assert_eq!(history_orders(&r), ids(&[unpaid_cancel, paid_cancel]));
    let r = w.history(&p, "status=awaiting_payment").await;
    assert_eq!(history_orders(&r), ids(&[awaiting]));

    // Cursor: limit 1 melangkah melewati pesanan tersembunyi tanpa halaman kosong atau item yang hilang.
    let mut seen = Vec::new();
    let mut query = "limit=1".to_string();
    loop {
        let r = w.history(&p, &query).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let page = history_orders(&r);
        assert_eq!(page.len(), 1, "{}", r.body);
        seen.extend(page);
        if r.json()["data"]["has_more"] == false {
            assert!(r.json()["data"]["next_cursor"].is_null(), "{}", r.body);
            break;
        }
        let cursor = r.json()["data"]["next_cursor"]
            .as_str()
            .unwrap()
            .to_string();
        query = format!("limit=1&cursor={cursor}");
    }
    assert_eq!(seen, ids(&[awaiting, paid_cancel, confirmed]));
    let r = w.history(&p, "limit=2").await;
    assert_eq!(history_orders(&r), ids(&[awaiting, paid_cancel]));
    assert_eq!(r.json()["data"]["has_more"], true);
    // Cursor yang menunjuk pesanan tersembunyi tetap sah: lanjut dari posisinya.
    let r = w.history(&p, &format!("cursor={unpaid_cancel}")).await;
    assert_eq!(history_orders(&r), ids(&[paid_cancel, confirmed]));
    let r = w.history(&p, &format!("cursor={expired}")).await;
    assert_eq!(history_orders(&r), ids(&[confirmed]));
    // Saringan eksplisit dengan cursor.
    let r = w
        .history(
            &p,
            &format!("status=cancelled_by_patient&limit=1&cursor={unpaid_cancel}"),
        )
        .await;
    assert_eq!(history_orders(&r), ids(&[paid_cancel]));
    assert_eq!(r.json()["data"]["has_more"], false);
}

// --- TD-1604 (pembatalan sesudah bayar), TD-1581 (3207, 3219), TD-1642 (E-05 detail akun lain) ---

const FAMILY_MEMBER: &str = "/patient/v1/family-members/{care_recipient_id}";

impl World {
    /// Pesanan untuk penerima layanan `recipient` milik `p` pada slot baru `start_minutes` menit lagi, dibayar QRIS dan
    /// "Terkonfirmasi". Mengembalikan (pesanan, slot).
    async fn confirmed_for(
        &self,
        p: &Patient,
        f: &Fixture,
        recipient: Uuid,
        start_minutes: i32,
    ) -> (Uuid, Uuid) {
        let slot = self.slot(f.health_worker_id, start_minutes).await;
        let mut b = body(p, f.health_worker_id, slot, None, PRICE);
        b["care_recipient_id"] = json!(recipient.hyphenated().to_string());
        let r = self.book_with(p, new_id(), &b).await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        let order = order_of(&r);
        let reference = self.pay_qris(p, order).await;
        self.notify(&reference, PRICE).await;
        assert_eq!(self.status(order).await.0, "confirmed");
        assert_eq!(self.booked_by(slot).await, Some(order));
        (order, slot)
    }

    async fn confirmed(&self, p: &Patient, f: &Fixture, start_minutes: i32) -> (Uuid, Uuid) {
        self.confirmed_for(p, f, p.owner, start_minutes).await
    }

    async fn cancel_paid(&self, p: &Patient, order: Uuid, accepted: Value) -> Resp {
        self.post(
            p,
            &format!("{BOOK}/{order}/cancel-paid"),
            None,
            &json!({ "accepted_refund_idr": accepted }),
        )
        .await
    }

    /// Transisi status pesanan `from` → `to` sebagai versi `version` oleh sistem (sesi berjalan, US-305 belum ada).
    async fn advance(&self, order: Uuid, version: i32, from: &str, to: &str) {
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id) \
             SELECT $1, o.id, o.order_kind, $3, $4, $5, 'system', $6 FROM app.patient_order o WHERE o.id = $2",
        )
        .bind(new_id())
        .bind(order)
        .bind(version)
        .bind(from)
        .bind(to)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let n = sqlx::query(
            "UPDATE app.order_state SET status = $3, version = $2, updated_at = now() \
              WHERE patient_order_id = $1 AND version = $2 - 1",
        )
        .bind(order)
        .bind(version)
        .bind(to)
        .execute(&self.app)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(n, 1, "proyeksi status tidak berpindah");
    }

    async fn version_of(&self, order: Uuid) -> i32 {
        sqlx::query_scalar("SELECT version FROM app.order_state WHERE patient_order_id = $1")
            .bind(order)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Refund pesanan: (id, kasus, kelompok penanggung, nominal).
    async fn refunds(&self, order: Uuid) -> Vec<(Uuid, String, String, i64)> {
        sqlx::query_as(
            "SELECT id, refund_case, liability_group, amount_idr FROM app.refund WHERE patient_order_id = $1",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Kewajiban rekanan refund: (klinik, kelompok, nominal, status).
    async fn obligations(&self, refund: Uuid) -> Vec<(Uuid, String, i64, String)> {
        sqlx::query_as(
            "SELECT o.partner_id, o.liability_group, o.amount_idr, s.status \
               FROM app.partner_obligation o JOIN app.partner_obligation_state s ON s.partner_obligation_id = o.id \
              WHERE o.refund_id = $1",
        )
        .bind(refund)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    async fn clinic_of(&self, f: &Fixture) -> Uuid {
        sqlx::query_scalar("SELECT partner_id FROM app.health_worker WHERE id = $1")
            .bind(f.health_worker_id)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Anggota keluarga `p` tanpa pengajuan identitas (belum disetujui, US-107).
    async fn unverified_member(&self, p: &Patient) -> Uuid {
        let id = new_id();
        sqlx::query(
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, relationship, full_name, birth_date, sex) \
             SELECT $1, pt.id, false, 'spouse', 'Pasangan Belum Terverifikasi', DATE '1991-02-02', 'male' \
               FROM app.patient pt WHERE pt.account_id = $2",
        )
        .bind(id)
        .bind(p.account_id)
        .execute(&self.app)
        .await
        .unwrap();
        id
    }

    async fn delete_member(&self, p: &Patient, member: Uuid) -> Resp {
        let path = format!("/patient/v1/family-members/{member}");
        let r = common::request(
            self.addr,
            "DELETE",
            &path,
            &[&format!("Authorization: Bearer {}", p.token)],
        )
        .await;
        common::assert_envelope("DELETE", FAMILY_MEMBER, &r);
        r
    }

    async fn member_deleted(&self, member: Uuid) -> bool {
        sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM app.care_recipient WHERE id = $1")
            .bind(member)
            .fetch_one(&self.app)
            .await
            .unwrap()
    }

    /// Event E-05 di `audit_outbox` untuk objek `object`.
    async fn e05_of_object(&self, object: Uuid) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT payload FROM app.audit_outbox \
              WHERE payload ->> 'event_code' = 'e_05' AND payload ->> 'object_id' = $1",
        )
        .bind(object.hyphenated().to_string())
        .fetch_all(&self.relay)
        .await
        .unwrap()
    }
}

fn action_of<'a>(events: &'a [Value], action: &str) -> &'a Value {
    events
        .iter()
        .find(|e| e["action_name"] == action)
        .unwrap_or_else(|| panic!("event {action} tidak ada: {events:?}"))
}

// trace: TD-1604; US-805 AC1 (nominal refund tampil dan wajib dikonfirmasi; nominal lain 3230 tanpa efek), AC2
// ("Dibatalkan pasien", slot sesi dilepas, RF-01 otomatis, E-08 dan E-09), US-806 AC1 (refund tanpa persetujuan manual,
// kewajiban klinik penaung = tarif tenaga kesehatan penuh, AB-34), AC2 (refund kedua tidak dibuat), AB-17 (PB-01 dari
// snapshot harga terkunci, KEPUTUSAN-2860), ADR-038 butir 3.7 (slot dilepas hanya untuk pesanan batal) dan butir 5
// (acuan consultation_chat/consultation_clinical), KU-05 (kiriman ulang tanpa efek), KU-03 (akun lain 404 tanpa efek)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_cancels_a_paid_consultation_the_slot_is_released_and_rf_01_is_created() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    // Sesi 3 hari lagi: di luar PB-01 (24 jam) = RF-01.
    let (order, slot) = w.confirmed(&p, &f, 3 * 24 * 60).await;
    let terms_path = format!("{BOOK}/{order}/cancellation-terms");

    // Detail: dapat dibatalkan sesudah bayar, belum ada refund.
    let r = w.get(&p, &format!("{BOOK}/{order}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["can_cancel_paid"], true, "{}", r.body);
    assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);

    // Akun lain dan ID bukan UUID = 404 tanpa efek.
    for (who, path) in [
        (&q, terms_path.clone()),
        (&p, format!("{BOOK}/bukan-uuid/cancellation-terms")),
    ] {
        let r = w.get(who, &path).await;
        assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    }
    let r = w.cancel_paid(&q, order, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);
    // Rute klinik/lab untuk pesanan konsultasi = 404 (rute per jenis, ADR-038 butir 12).
    let r = w
        .get(
            &p,
            &format!("/patient/v1/clinic-lab-registrations/{order}/cancellation-terms"),
        )
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (404, "3001"), "{}", r.body);

    // Syarat: RF-01 = harga layanan tanpa biaya transaksi; batas = mulai sesi - PB-01 snapshot.
    let r = w.get(&p, &terms_path).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.header("cache-control"), Some("no-store"));
    common::assert_sukses(
        "GET",
        "/patient/v1/consultation-bookings/{order_id}/cancellation-terms",
    );
    let t = r.json()["data"].clone();
    assert_eq!(t["order_id"], order.hyphenated().to_string());
    assert_eq!(t["can_cancel"], true, "{t}");
    assert_eq!(t["refund"]["eligible"], true, "{t}");
    assert_eq!(t["refund"]["amount_idr"], PRICE, "{t}");
    assert_eq!(t["refund"]["window_hours"], 24, "{t}");
    let start = time::OffsetDateTime::parse(
        t["scheduled_start_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let cutoff = time::OffsetDateTime::parse(
        t["refund"]["cutoff_at"].as_str().unwrap(),
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    assert_eq!(cutoff, start - time::Duration::hours(24));

    // Badan salah: nominal negatif 422, bukan angka 422, tanpa efek.
    let r = w.cancel_paid(&p, order, json!(-1)).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    let r = w.cancel_paid(&p, order, json!("110000")).await;
    assert_eq!((r.status, rc(&r).as_str()), (422, "1001"), "{}", r.body);
    // Nominal yang tidak sama dengan perhitungan server (layar basi, atau 0 padahal RF-01) = 3230 tanpa efek.
    let before = w.events_of(order).await.len();
    for wrong in [PRICE + 1, 0, FEE] {
        let r = w.cancel_paid(&p, order, json!(wrong)).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3230"), "{}", r.body);
    }
    common::assert_gagal(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/cancel-paid",
    );
    assert_eq!(w.status(order).await.0, "confirmed");
    assert_eq!(w.booked_by(slot).await, Some(order));
    assert!(w.refunds(order).await.is_empty());
    assert_eq!(w.events_of(order).await.len(), before);
    assert!(anchors_of(&w, order).await.is_empty());

    // Konfirmasi nominal yang benar.
    let r = w.cancel_paid(&p, order, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/cancel-paid",
    );
    assert_eq!(r.header("cache-control"), Some("no-store"));
    let d = r.json()["data"].clone();
    assert_eq!(d["status"], "cancelled_by_patient", "{d}");
    assert_eq!(d["can_cancel_paid"], false, "{d}");
    assert_eq!(d["refund"]["status"], "processing", "{d}");
    assert_eq!(d["refund"]["amount_idr"], PRICE, "{d}");
    assert!(!r.body.contains(COMPLAINT));
    assert_eq!(
        w.status(order).await,
        ("cancelled_by_patient".to_string(), None)
    );
    assert_eq!(w.booked_by(slot).await, None, "slot sesi dilepas");
    assert_eq!(w.holds(order).await, 0);
    let anchors: Vec<String> = anchors_of(&w, order)
        .await
        .into_iter()
        .map(|a| a.0)
        .collect();
    assert_eq!(anchors, ["consultation_chat", "consultation_clinical"]);

    // RF-01 Diproses; kewajiban klinik penaung = tarif tenaga kesehatan penuh (AB-34), Terbuka.
    let refunds = w.refunds(order).await;
    assert_eq!(refunds.len(), 1, "{refunds:?}");
    let (refund, case, group, amount) = refunds[0].clone();
    assert_eq!(
        (case.as_str(), group.as_str(), amount),
        ("rf_01", "patient_cancellation", PRICE)
    );
    let clinic = w.clinic_of(&f).await;
    assert_eq!(
        w.obligations(refund).await,
        [(
            clinic,
            "patient_cancellation".to_string(),
            FEE,
            "open".to_string()
        )]
    );

    // Audit: E-09 pesanan (jenis konsultasi, tenant klinik), E-08 refund; tanpa keluhan dan referensi penyedia.
    let events = w.events_of(order).await;
    let cancelled = action_of(&events, "patient_order_cancelled_paid");
    audit_support::assert_event_complete(cancelled, "e_09");
    assert_eq!(
        cancelled["actor_account_id"],
        p.account_id.hyphenated().to_string()
    );
    assert_eq!(cancelled["tenant_id"], clinic.hyphenated().to_string());
    assert!(
        cancelled.to_string().contains("consultation"),
        "{cancelled}"
    );
    assert!(!cancelled.to_string().contains(COMPLAINT));
    let refund_events = w.events_of(refund).await;
    let created = action_of(&refund_events, "refund_created");
    audit_support::assert_event_complete(created, "e_08");
    assert!(!created.to_string().contains("PP-"), "{created}");

    // Kiriman ulang: pesanan yang sama tanpa refund atau event kedua.
    let counts = (
        w.events_of(order).await.len(),
        w.events_of(refund).await.len(),
    );
    let again = w.cancel_paid(&p, order, json!(PRICE)).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(again.json()["data"]["status"], "cancelled_by_patient");
    assert_eq!(w.refunds(order).await.len(), 1);
    assert_eq!(
        (
            w.events_of(order).await.len(),
            w.events_of(refund).await.len()
        ),
        counts
    );
    // Sesudah batal: syarat tidak lagi dapat dibatalkan; detail memuat refund.
    let r = w.get(&p, &terms_path).await;
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);
    let r = w.get(&p, &format!("{BOOK}/{order}")).await;
    assert_eq!(
        r.json()["data"]["refund"]["amount_idr"],
        PRICE,
        "{}",
        r.body
    );

    // Slot yang dilepas dapat dipesan pasien lain.
    let r = w.book(&q, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
}

// trace: TD-1604; US-805 AC3 (RF-02: di dalam PB-01 tanpa refund, konfirmasi 0, tetap "Dibatalkan pasien" dan slot
// dilepas), AC4 (konsultasi "Berlangsung", belum dibayar, dan status akhir tidak dapat dibatalkan: 3005), 3231 (sesi
// sudah mulai), semuanya tanpa efek
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_consultation_cancellation_follows_pb_01_and_is_refused_outside_its_rules() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;

    // RF-02: sesi 2 jam lagi.
    let (order, slot) = w.confirmed(&p, &f, 120).await;
    let r = w
        .get(&p, &format!("{BOOK}/{order}/cancellation-terms"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let t = r.json()["data"].clone();
    assert_eq!(t["can_cancel"], true, "{t}");
    assert_eq!(t["refund"]["eligible"], false, "{t}");
    assert_eq!(t["refund"]["amount_idr"], 0, "{t}");
    let r = w.cancel_paid(&p, order, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3230"), "{}", r.body);
    assert_eq!(w.booked_by(slot).await, Some(order));
    let r = w.cancel_paid(&p, order, json!(0)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "cancelled_by_patient");
    assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);
    assert_eq!(w.booked_by(slot).await, None);
    assert!(w.refunds(order).await.is_empty());
    audit_support::assert_event_complete(
        action_of(&w.events_of(order).await, "patient_order_cancelled_paid"),
        "e_09",
    );
    assert_eq!(anchors_of(&w, order).await.len(), 2);

    // 3231: sesi sudah mulai menurut jam aplikasi; syarat menyatakan tidak dapat dibatalkan.
    let (started, started_slot) = w.confirmed(&p, &f, 240).await;
    let later = world_with(
        Some(LIMITS),
        Arc::new(FixedClock::new(
            SystemClock.now() + time::Duration::minutes(245),
        )),
    )
    .await;
    let lp = later.same_patient(&p).await;
    let r = later
        .get(&lp, &format!("{BOOK}/{started}/cancellation-terms"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);
    let r = later.cancel_paid(&lp, started, json!(0)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3231"), "{}", r.body);
    assert_eq!(w.status(started).await.0, "confirmed");
    assert_eq!(w.booked_by(started_slot).await, Some(started));

    // 3005: "Berlangsung" (tidak ada di status klinik/lab) dan status akhir.
    let (running, running_slot) = w.confirmed(&p, &f, 300).await;
    let v = w.version_of(running).await;
    w.advance(running, v + 1, "confirmed", "in_progress").await;
    let r = w
        .get(&p, &format!("{BOOK}/{running}/cancellation-terms"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    let r = w.cancel_paid(&p, running, json!(0)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.booked_by(running_slot).await, Some(running));
    w.advance(running, v + 2, "in_progress", "completed").await;
    let r = w.cancel_paid(&p, running, json!(0)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);

    // 3005: belum dibayar (jalur batal sebelum bayar tetap /cancel).
    let unpaid_slot = w.slot(f.health_worker_id, 360).await;
    let unpaid = order_of(&w.book(&p, f.health_worker_id, unpaid_slot).await);
    let r = w
        .get(&p, &format!("{BOOK}/{unpaid}/cancellation-terms"))
        .await;
    assert_eq!(r.json()["data"]["can_cancel"], false, "{}", r.body);
    let r = w.cancel_paid(&p, unpaid, json!(0)).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert_eq!(w.status(unpaid).await.0, "awaiting_payment");
    assert_eq!(w.holds(unpaid).await, 1);
}

/// Baris PB-01 konsultasi masa lalu untuk TD-2808 ([`PAST_PB01_FROM`], [`PAST_PB01_HOURS`]): berlaku hanya untuk jam
/// sebelum baris seed (migrasi 20261210810000), jadi tidak pernah menjadi nilai sekarang bagi test lain di basis data
/// bersama. Dibuat sekali (`ON CONFLICT DO NOTHING` pada uqp_business_parameter_param_code_scope_key_effective_from);
/// pemilik skema boleh memundurkan waktu berlaku (`util.fn_effective_row_no_backdate('rs_migration')`).
const PAST_PB01_FROM: &str = "2020-01-01T00:00:00Z";
/// Jam aplikasi pembaca TD-2808: sesudah [`PAST_PB01_FROM`], sebelum baris seed.
const PAST_PB01_READ_AT: &str = "2020-06-01T00:00:00Z";
/// Nilai PB-01 konsultasi masa lalu; berbeda dari seed PRD §3.7 (24 jam).
const PAST_PB01_HOURS: i64 = 6;

// trace: TD-2808 dan TD-1041 (paruh pertama, lanjutan TD-1608), AB-17, US-801 AC3, US-812 AC2; ringkasan pembayaran
// pesanan konsultasi yang SUDAH DIBAYAR menampilkan aturan pembatalan dari salinan PB-01 lingkup `consultation` di harga
// terkunci, bukan nilai PB-01 yang berlaku pada jam pembacaan. Nilai yang berlaku dibuat berbeda tanpa baris berlaku
// mendatang (TD-2810): pembacaan memakai jam aplikasi di masa lalu, ketika baris PB-01 masa lalu ([`PAST_PB01_HOURS`])
// yang berlaku. Negatif: nilai yang berlaku pada jam baca tidak pernah bocor ke pesanan yang sudah dibayar (ringkasan
// pembayaran dan syarat pembatalan). Kontrol pada jam sekarang: pesanan yang menunggu pembayaran memakai nilai yang
// berlaku, dan pesanan yang tidak pernah dibayar tetap tanpa aturan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_consultation_payment_options_show_the_locked_pb_01_not_the_changed_current_value() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let rfc = &time::format_description::well_known::Rfc3339;
    let options_path = |order: Uuid| format!("{BOOK}/{order}/payment-options");

    // Baris PB-01 konsultasi masa lalu, dan bukti bahwa baris itulah yang berlaku pada jam baca (tidak ada baris lain
    // di antaranya). Pemilihnya sama dengan platform::business_parameter_at.
    sqlx::query(
        "INSERT INTO app.business_parameter (id, param_code, scope_key, value_number, unit, effective_from) \
         VALUES ($1, 'pb_01', 'consultation', $2, 'hour', $3::timestamptz) ON CONFLICT DO NOTHING",
    )
    .bind(new_id())
    .bind(PAST_PB01_HOURS)
    .bind(PAST_PB01_FROM)
    .execute(&w.owner)
    .await
    .unwrap();
    let at_read: i64 = sqlx::query_scalar(
        "SELECT value_number FROM app.business_parameter \
          WHERE param_code = 'pb_01' AND scope_key = 'consultation' AND deleted_at IS NULL \
            AND effective_from <= $1::timestamptz ORDER BY effective_from DESC LIMIT 1",
    )
    .bind(PAST_PB01_READ_AT)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(at_read, PAST_PB01_HOURS);

    // Dibayar sesi 3 hari lagi pada jam sekarang; salinan PB-01 = nilai yang berlaku saat bayar.
    let (order, _) = w.confirmed(&p, &f, 3 * 24 * 60).await;
    let locked_hours: i64 = sqlx::query_scalar(
        "SELECT value_number FROM app.order_parameter_snapshot s \
           JOIN app.order_price_lock l ON l.id = s.order_price_lock_id \
          WHERE l.patient_order_id = $1 AND s.param_code = 'pb_01' AND s.scope_key = 'consultation'",
    )
    .bind(order)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    // Skenario hanya bermakna bila nilai terkunci berbeda dari nilai yang berlaku pada jam baca.
    assert_ne!(locked_hours, PAST_PB01_HOURS);
    let r = w.get(&p, &options_path(order)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let before = r.json()["data"].clone();
    assert_eq!(before["payable"], false, "{before}");
    assert_eq!(
        before["cancellation_policy"]["refund_window_hours"], locked_hours,
        "{before}"
    );

    // Pesanan pembanding yang menunggu pembayaran, dipesan pada jam sekarang.
    let waiting_slot = w.slot(f.health_worker_id, 3 * 24 * 60 + 90).await;
    let waiting = order_of(&w.book(&p, f.health_worker_id, waiting_slot).await);

    // Jam aplikasi pada PAST_PB01_READ_AT: nilai yang berlaku = PAST_PB01_HOURS, tetapi pesanan yang dibayar tetap
    // memakai salinannya (cutoff = mulai sesi - nilai terkunci).
    let read_at = time::OffsetDateTime::parse(PAST_PB01_READ_AT, rfc).unwrap();
    let earlier = world_with(Some(LIMITS), Arc::new(FixedClock::new(read_at))).await;
    let ep = earlier.same_patient(&p).await;
    let r = earlier.get(&ep, &options_path(order)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let after = r.json()["data"].clone();
    let policy = &after["cancellation_policy"];
    assert_eq!(policy["refund_window_hours"], locked_hours, "{after}");
    assert_ne!(policy["refund_window_hours"], PAST_PB01_HOURS, "{after}");
    let start = session_start(&w, order).await;
    let cutoff =
        time::OffsetDateTime::parse(policy["refund_cutoff_at"].as_str().unwrap(), rfc).unwrap();
    assert_eq!(
        cutoff,
        start - time::Duration::hours(locked_hours),
        "{after}"
    );
    // Sama dengan syarat pembatalan sesudah bayar.
    let r = earlier
        .get(&ep, &format!("{BOOK}/{order}/cancellation-terms"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        r.json()["data"]["refund"]["window_hours"],
        locked_hours,
        "{}",
        r.body
    );

    // Kontrol pada jam sekarang (pada jam baca masa lalu, parameter lain seperti tarif dan batas bayar belum berlaku,
    // jadi ringkasan pesanan yang belum dibayar memang 9003): pesanan yang menunggu pembayaran memakai nilai yang
    // berlaku sekarang dari business_parameter (bukan salinan), dan pesanan yang tidak pernah dibayar (dibatalkan
    // sebelum bayar) tanpa aturan. Bukti bahwa nilai yang berlaku pada jam baca berbeda ada di `at_read` di atas
    // (pemilih yang sama dengan platform::business_parameter_at).
    let current_hours: i64 = sqlx::query_scalar(
        "SELECT value_number FROM app.business_parameter \
          WHERE param_code = 'pb_01' AND scope_key = 'consultation' AND deleted_at IS NULL \
            AND effective_from <= now() ORDER BY effective_from DESC LIMIT 1",
    )
    .fetch_one(&w.owner)
    .await
    .unwrap();
    let r = w.get(&p, &options_path(waiting)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        r.json()["data"]["cancellation_policy"]["refund_window_hours"],
        current_hours,
        "{}",
        r.body
    );
    let r = w
        .post(&p, &format!("{BOOK}/{waiting}/cancel"), None, &json!({}))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let r = w.get(&p, &options_path(waiting)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(
        r.json()["data"]["cancellation_policy"],
        Value::Null,
        "{}",
        r.body
    );

    // Hanya membaca: pesanan tetap "Terkonfirmasi" tanpa refund.
    assert_eq!(w.status(order).await.0, "confirmed");
    assert!(w.refunds(order).await.is_empty());
}

// trace: TD-1581; US-107 AC1 (penerima layanan yang identitasnya belum disetujui tidak dapat memesan konsultasi: 3207
// tanpa pesanan, tanpa DEK, tanpa penahanan), US-109 AC2 (anggota keluarga dengan sesi konsultasi Terkonfirmasi atau
// Berlangsung tidak dapat dihapus: 3219 tanpa efek; Selesai melepas, KEPUTUSAN-2660)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unverified_recipients_cannot_book_and_members_with_open_sessions_cannot_be_deleted() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;

    // 3207: penerima layanan milik akun ini tetapi identitasnya belum disetujui.
    let unverified = w.unverified_member(&p).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let mut b = body(&p, f.health_worker_id, slot, Some(COMPLAINT), PRICE);
    b["care_recipient_id"] = json!(unverified.hyphenated().to_string());
    let keys_before = w.keys_created();
    let r = w.book_with(&p, new_id(), &b).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3207"), "{}", r.body);
    assert!(!r.body.contains(COMPLAINT));
    assert_eq!(w.orders_of(&p).await, 0);
    assert_eq!(w.keys_created(), keys_before, "DEK tidak dibuat");
    let held: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.inventory_hold WHERE consultation_slot_id = $1",
    )
    .bind(slot)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(held, 0);
    // Slot tetap dapat dipesan untuk pemilik akun yang sudah disetujui.
    let r = w.book(&p, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);

    // 3219: anggota keluarga dengan sesi konsultasi Terkonfirmasi (tenaga kesehatan lain: pesanan menunggu bayar di
    // atas sudah memenuhi batas per tenaga kesehatan).
    let member = w.family_member(&p).await;
    let f2 = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed_for(&p, &f2, member, 240).await;
    let r = w.delete_member(&p, member).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3219"), "{}", r.body);
    assert!(!w.member_deleted(member).await);
    common::assert_gagal("DELETE", FAMILY_MEMBER);
    // Berlangsung tetap menahan; Selesai melepas.
    let v = w.version_of(order).await;
    w.advance(order, v + 1, "confirmed", "in_progress").await;
    let r = w.delete_member(&p, member).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3219"), "{}", r.body);
    assert!(!w.member_deleted(member).await);
    w.advance(order, v + 2, "in_progress", "completed").await;
    let r = w.delete_member(&p, member).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.member_deleted(member).await);
}

// trace: TD-1642; KU-03 (pesanan akun lain dijawab 404 3001 identik dengan "tidak ada") dan E-05 hasil gagal atas data
// kesehatan (AB-70) dengan subjek penerima layanan pesanan itu; pemilik tidak mencatat E-05 gagal; ID yang tidak ada
// tidak mencatat apa pun
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_another_accounts_consultation_is_not_found_and_recorded_as_failed_e05() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let order = order_of(&w.book(&p, f.health_worker_id, slot).await);

    let r = w.get(&p, &format!("{BOOK}/{order}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    let foreign = w.get(&q, &format!("{BOOK}/{order}")).await;
    let missing_id = new_id();
    let missing = w.get(&q, &format!("{BOOK}/{missing_id}")).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!((missing.status, rc(&missing).as_str()), (404, "3001"));
    // Respons identik selain ID korelasi.
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };
    assert_eq!(strip(&foreign), strip(&missing));

    // E-05 hasil gagal atas pesanan itu, pelaku q, subjek penerima layanan p; ditulis di latar belakang.
    let mut events = Vec::new();
    for _ in 0..100 {
        events = w.e05_of_object(order).await;
        if !events.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_event_complete(&events[0], "e_05");
    assert_eq!(events[0]["outcome"], "failure");
    assert_eq!(events[0]["outcome_reason_code"], "access_denied");
    assert_eq!(events[0]["object_type"], "patient_order");
    assert_eq!(
        events[0]["actor_account_id"],
        q.account_id.hyphenated().to_string()
    );
    assert_eq!(
        events[0]["subjects"][0]["subject_id"],
        p.owner.hyphenated().to_string()
    );
    // ID yang tidak ada dan pembacaan oleh pemilik tidak mencatat E-05 gagal.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(w.e05_of_object(missing_id).await.is_empty());
    assert_eq!(w.e05_of_object(order).await.len(), 1);
}

// trace: TD-1640 (US-310 AC2 "Audit: E-05", TC-US-310-2, AB-71, PRD §3.1 KEPUTUSAN-07): pemilik akun membuka detail
// pesanan konsultasi anggota keluarga = E-05 hasil berhasil (objek pesanan, subjek anggota keluarga, pelaku pemilik
// akun) yang sudah di-commit saat detail diterima; juga sesudah anggota keluarga dihapus (US-310 AC3, KEPUTUSAN-2722);
// detail sesi sendiri tanpa E-05; akun lain = 3001 tanpa isi dan tanpa E-05 berhasil (KU-03, TC-US-310-4)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn opening_a_family_members_consultation_records_e05_but_never_for_own_or_foreign() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let child = w.family_member(&p).await;
    let slot_self = w.slot(f.health_worker_id, 120).await;
    let own = order_of(&w.book(&p, f.health_worker_id, slot_self).await);
    let reference = w.pay_qris(&p, own).await;
    w.notify(&reference, PRICE).await;
    assert_eq!(w.status(own).await.0, "confirmed");
    let slot = w.slot(f.health_worker_id, 240).await;
    let mut req = body(&p, f.health_worker_id, slot, Some(COMPLAINT), PRICE);
    req["care_recipient_id"] = json!(child.hyphenated().to_string());
    let r = w.book_with(&p, new_id(), &req).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let for_child = order_of(&r);
    let successes = |events: Vec<Value>| -> Vec<Value> {
        events
            .into_iter()
            .filter(|e| e["outcome"] == "success")
            .collect()
    };
    // Membuat pesanan bukan membuka detail: belum ada E-05.
    assert!(w.e05_of_object(for_child).await.is_empty());

    // Detail sesi sendiri: tanpa E-05 (bukan akses pihak selain subjek).
    let r = w.get(&p, &format!("{BOOK}/{own}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert!(w.e05_of_object(own).await.is_empty());

    // Detail sesi anak: tampil, tanpa isi keluhan, dan E-05 berhasil sudah tercatat saat respons diterima.
    let r = w.get(&p, &format!("{BOOK}/{for_child}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    common::assert_sukses("GET", "/patient/v1/consultation-bookings/{order_id}");
    assert_eq!(
        r.json()["data"]["care_recipient_id"],
        child.hyphenated().to_string()
    );
    assert!(!r.body.contains(COMPLAINT), "keluhan tidak boleh ke detail");
    let events = successes(w.e05_of_object(for_child).await);
    assert_eq!(events.len(), 1, "{events:?}");
    audit_support::assert_event_complete(&events[0], "e_05");
    assert_eq!(events[0]["object_type"], "patient_order");
    assert_eq!(events[0]["action_name"], "access");
    assert_eq!(
        events[0]["actor_account_id"],
        p.account_id.hyphenated().to_string()
    );
    assert_eq!(
        events[0]["subjects"][0]["subject_id"],
        child.hyphenated().to_string()
    );
    assert!(
        !events[0].to_string().contains(COMPLAINT),
        "keluhan tidak boleh ke audit"
    );

    // Akun lain: 3001 tanpa isi; tidak pernah E-05 berhasil (hanya E-05 gagal dari antrean penolakan).
    let denied = w.get(&q, &format!("{BOOK}/{for_child}")).await;
    assert_eq!((denied.status, rc(&denied).as_str()), (404, "3001"));
    assert!(!denied.body.contains(&child.to_string()));
    tokio::time::sleep(Duration::from_millis(200)).await;
    let all = w.e05_of_object(for_child).await;
    assert_eq!(successes(all.clone()).len(), 1, "{all:?}");
    assert!(
        all.iter()
            .filter(|e| e["outcome"] == "failure")
            .all(|e| e["actor_account_id"] == q.account_id.hyphenated().to_string())
    );

    // AC3: anak dihapus lunak, detail tetap dapat dibuka pemilik akun dan tetap dicatat E-05.
    sqlx::query(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji riwayat' WHERE id = $1",
    )
    .bind(child)
    .execute(&w.owner)
    .await
    .unwrap();
    let r = w.get(&p, &format!("{BOOK}/{for_child}")).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(successes(w.e05_of_object(for_child).await).len(), 2);

    // TD-1641 (opsi B): anak yang dihapus tetap ada di pilihan "Tampilkan untuk" karena punya riwayat konsultasi,
    // ditandai `is_deleted`; anggota terhapus tanpa riwayat tidak ikut; pemilik akun selalu ikut.
    let idle = w.family_member(&p).await;
    sqlx::query(
        "UPDATE app.care_recipient SET deleted_at = now(), delete_reason = 'uji riwayat' WHERE id = $1",
    )
    .bind(idle)
    .execute(&w.owner)
    .await
    .unwrap();
    let r = w.get(&p, "/patient/v1/history-recipients").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].clone();
    let ids: Vec<&str> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["care_recipient_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            p.owner.hyphenated().to_string(),
            child.hyphenated().to_string()
        ]
    );
    assert_eq!(items[1]["is_deleted"], true);
    assert_eq!(items[1]["full_name"], "Anak Konsultasi Sintetis");
    assert!(!r.body.contains(&idle.to_string()));
    let denied = w.get(&q, &format!("{BOOK}/{for_child}")).await;
    assert_eq!((denied.status, rc(&denied).as_str()), (404, "3001"));
    assert!(w.e05_of_object(own).await.is_empty());
}

// trace: TD-1880, TD-1584 (US-207 AC3, KEPUTUSAN-2960; cabang konsultasi `confirm_consultation_paid_in_tx`):
// penonaktifan akun yang belum di-commit memegang kunci akun `FOR UPDATE` (seperti `lock_patient`); konfirmasi
// pembayaran konsultasi menunggu kunci itu sebelum pesanan Terkonfirmasi, tidak menyelip di antara pemeriksaan pesanan
// terbayar dan penonaktifan, lalu tetap mengonfirmasi sesudahnya (dana sudah diterima)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consultation_payment_confirmation_waits_for_an_account_deactivation_holding_the_account_lock()
 {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let slot = w.slot(f.health_worker_id, 120).await;
    let r = w.book(&p, f.health_worker_id, slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let order = order_of(&r);
    let reference = w.pay_qris(&p, order).await;

    let mut tx = w.app.begin().await.unwrap();
    sqlx::query("SELECT id FROM app.account WHERE id = $1 FOR UPDATE")
        .bind(p.account_id)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let holder: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let confirm = w.notify(&reference, PRICE);
    let deactivate = async {
        let mut waited = false;
        for _ in 0..200 {
            let blocked: i64 = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity WHERE $1 = ANY(pg_blocking_pids(pid))",
            )
            .bind(holder)
            .fetch_one(&w.owner)
            .await
            .unwrap();
            if blocked > 0 {
                waited = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let during = w.status(order).await.0;
        // Penonaktifan selesai lebih dulu; konfirmasi berlanjut sesudahnya.
        sqlx::query(
            "UPDATE app.account SET status = 'inactive', status_reason = 'uji', status_changed_at = now() \
              WHERE id = $1",
        )
        .bind(p.account_id)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        (waited, during)
    };
    let (outcome, (waited, during)) = tokio::join!(confirm, deactivate);
    assert!(
        waited,
        "konfirmasi pembayaran konsultasi tidak menunggu kunci akun"
    );
    assert_eq!(during, "awaiting_payment");
    match outcome {
        ProcessOutcome::Delivered {
            channel: "patient",
            outcome: SinkOutcome::Applied,
        } => {}
        other => panic!("konfirmasi sesudah penonaktifan: {other:?}"),
    }
    assert_eq!(w.status(order).await.0, "confirmed");
    assert_eq!(w.captures(order).await, 1);
}

// --- TD-1781 (status khusus konsultasi), TD-1782 (E-05 gagal syarat dan pembatalan akun lain) ---

// trace: TD-1781; PRD §3.6 "Konsultasi online" (Berlangsung, Tenaga kesehatan tidak hadir, Pasien tidak hadir, Selesai,
// Dibatalkan rekanan): detail, opsi bayar, syarat pembatalan, dan riwayat menjawab 200 dengan kode statusnya (bukan
// 500); pembatalan sebelum dan sesudah bayar 3005 tanpa efek (US-805 AC4); filter riwayat per status, status
// klinik/lab di filter = 422 1001
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consultation_only_statuses_are_shown_everywhere_and_never_cancellable() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;

    // (pesanan, slot, jalur transisi sistem sesudah "Terkonfirmasi").
    let paths: [&[&str]; 5] = [
        &["in_progress"],
        &["health_worker_no_show"],
        &["in_progress", "health_worker_no_show"],
        &["in_progress", "patient_no_show"],
        &["cancelled_by_partner"],
    ];
    let mut orders = Vec::new();
    for (i, path) in paths.iter().enumerate() {
        let start = 300 + 60 * i32::try_from(i).unwrap();
        let (order, slot) = w.confirmed(&p, &f, start).await;
        let mut from = "confirmed";
        let mut v = w.version_of(order).await;
        for to in path.iter() {
            v += 1;
            w.advance(order, v, from, to).await;
            from = to;
        }
        orders.push((order, slot, from));
    }

    for (order, slot, status) in &orders {
        let r = w.get(&p, &format!("{BOOK}/{order}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (200, "0000"),
            "{status}: {}",
            r.body
        );
        let d = r.json()["data"].clone();
        assert_eq!(d["status"], *status, "{d}");
        assert_eq!(d["can_cancel_paid"], false, "{d}");
        assert!(d["payment_due_at"].is_null(), "{d}");
        assert!(d["non_refundable_cancellation"].is_null(), "{d}");

        // Opsi bayar: bukan "Menunggu pembayaran" = tidak dapat dibayar, bukan galat.
        let r = w.get(&p, &format!("{BOOK}/{order}/payment-options")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (200, "0000"),
            "{status}: {}",
            r.body
        );
        assert_eq!(r.json()["data"]["payable"], false, "{status}: {}", r.body);

        let r = w
            .get(&p, &format!("{BOOK}/{order}/cancellation-terms"))
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (200, "0000"),
            "{status}: {}",
            r.body
        );
        assert_eq!(
            r.json()["data"]["can_cancel"],
            false,
            "{status}: {}",
            r.body
        );
        assert!(r.json()["data"]["refund"].is_null(), "{}", r.body);

        let before = w.events_of(*order).await.len();
        let r = w.cancel_paid(&p, *order, json!(0)).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3005"),
            "{status}: {}",
            r.body
        );
        let r = w
            .post(&p, &format!("{BOOK}/{order}/cancel"), None, &json!({}))
            .await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (409, "3005"),
            "{status}: {}",
            r.body
        );
        assert_eq!(w.status(*order).await.0, *status);
        assert!(w.refunds(*order).await.is_empty());
        assert_eq!(w.events_of(*order).await.len(), before);
        if *status != "cancelled_by_partner" {
            assert_eq!(w.booked_by(*slot).await, Some(*order), "{status}");
        }
    }

    // Riwayat: semua sesi tampil dengan statusnya; filter per status khusus konsultasi.
    let r = w.history(&p, "").await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let items = r.json()["data"]["items"].as_array().unwrap().clone();
    for (order, _, status) in &orders {
        let item = items
            .iter()
            .find(|i| i["order_id"] == order.hyphenated().to_string())
            .unwrap_or_else(|| panic!("{order} tidak ada di riwayat: {items:?}"));
        assert_eq!(item["status"], *status, "{item}");
    }
    let ids = |status: &str| -> Vec<String> {
        let mut v: Vec<String> = orders
            .iter()
            .filter(|o| o.2 == status)
            .map(|o| o.0.hyphenated().to_string())
            .collect();
        v.sort();
        v
    };
    for status in [
        "in_progress",
        "health_worker_no_show",
        "patient_no_show",
        "cancelled_by_partner",
    ] {
        let r = w.history(&p, &format!("status={status}")).await;
        assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
        let mut got = history_orders(&r);
        got.sort();
        assert_eq!(got, ids(status), "{status}");
    }
    // Status pendaftaran klinik/lab dan kode tidak dikenal bukan filter riwayat konsultasi.
    for bad in ["checked_in", "cancelled_by_system", "berlangsung"] {
        let r = w.history(&p, &format!("status={bad}")).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (422, "1001"),
            "{bad}: {}",
            r.body
        );
    }
}

// trace: TD-1782; KU-03 (syarat pembatalan dan pembatalan sesudah bayar untuk pesanan konsultasi akun lain = 404 3001
// identik dengan ID yang tidak ada), E-05 hasil gagal per percobaan (objek `patient_order`, subjek penerima layanan
// pesanan, pelaku pemanggil; KEPUTUSAN-2862); ID yang tidak ada dan pemilik tanpa catatan; pesanan tidak berubah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn another_accounts_consultation_cancellation_is_not_found_and_recorded_as_failed_e05() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, slot) = w.confirmed(&p, &f, 3 * 24 * 60).await;
    let missing = new_id();
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };

    let r = w
        .get(&p, &format!("{BOOK}/{order}/cancellation-terms"))
        .await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);

    let foreign = w
        .get(&q, &format!("{BOOK}/{order}/cancellation-terms"))
        .await;
    let none = w
        .get(&q, &format!("{BOOK}/{missing}/cancellation-terms"))
        .await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));
    let foreign = w.cancel_paid(&q, order, json!(PRICE)).await;
    let none = w.cancel_paid(&q, missing, json!(PRICE)).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!(strip(&foreign), strip(&none));

    let mut events = Vec::new();
    for _ in 0..100 {
        events = w.e05_of_object(order).await;
        if events.len() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(events.len(), 2, "{events:?}");
    for e in &events {
        audit_support::assert_event_complete(e, "e_05");
        assert_eq!(e["outcome"], "failure", "{e}");
        assert_eq!(e["outcome_reason_code"], "access_denied", "{e}");
        assert_eq!(e["object_type"], "patient_order", "{e}");
        assert_eq!(e["actor_account_id"], q.account_id.hyphenated().to_string());
        assert_eq!(
            e["subjects"][0]["subject_id"],
            p.owner.hyphenated().to_string()
        );
        assert!(!e.to_string().contains(COMPLAINT), "{e}");
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(w.e05_of_object(missing).await.is_empty());
    assert_eq!(w.e05_of_object(order).await.len(), 2);
    assert_eq!(w.status(order).await.0, "confirmed");
    assert_eq!(w.booked_by(slot).await, Some(order));
    assert!(w.refunds(order).await.is_empty());
}

// trace: TD-1943, US-802 AC6 (dana untuk pembayaran lain atas pesanan yang sudah dibayar = pembayaran ganda RF-12,
// tercatat untuk antrean Keuangan), ADR-038 butir 3.4 (penerima menilai pesanan konsultasi menurut statusnya), PRD §3.6
// ("Berlangsung", "Tenaga kesehatan tidak hadir", status akhir). Sebelum TD-1943 dana ini ditolak permanen sebagai
// `order_corrupt` dan tidak pernah tercatat.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn funds_during_or_after_a_paid_session_are_recorded_as_duplicate_payments() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let paths: [&[(&str, &str)]; 4] = [
        &[("confirmed", "in_progress")],
        &[("confirmed", "health_worker_no_show")],
        &[
            ("confirmed", "in_progress"),
            ("in_progress", "health_worker_no_show"),
        ],
        &[("confirmed", "in_progress"), ("in_progress", "completed")],
    ];
    for (i, path) in paths.iter().enumerate() {
        let minutes = 600 + 60 * i32::try_from(i).unwrap();
        let slot = w.slot(f.health_worker_id, minutes).await;
        let order = order_of(&w.book(&p, f.health_worker_id, slot).await);
        // Instruksi pertama digantikan instruksi kedua (US-802 AC4), lalu instruksi kedua dibayar.
        let first = w.pay_qris(&p, order).await;
        let second = w.pay_qris(&p, order).await;
        assert_ne!(first, second);
        w.notify(&second, PRICE).await;
        assert_eq!(w.status(order).await.0, "confirmed");
        let v = w.version_of(order).await;
        for (n, (from, to)) in path.iter().enumerate() {
            w.advance(order, v + 1 + i32::try_from(n).unwrap(), from, to)
                .await;
        }
        let target = path.last().unwrap().1;
        let inbox_before = w.practitioner_inbox(order).await.len();

        // Dana untuk instruksi pertama tiba saat sesi berjalan, tenaga kesehatan tidak hadir, atau sesudah selesai.
        match w.notify(&first, PRICE).await {
            ProcessOutcome::Delivered {
                channel: "patient",
                outcome: SinkOutcome::Applied,
            } => {}
            other => panic!("{target}: {other:?}"),
        }
        let (attempt, outcome): (Uuid, String) = sqlx::query_as(
            "SELECT t.id, r.outcome FROM app.payment_receipt r \
               JOIN app.payment_attempt t ON t.id = r.payment_attempt_id WHERE t.gateway_order_ref = $1",
        )
        .bind(&first)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(outcome, "duplicate", "{target}");
        // Status dan tangkapan dana tidak berubah; tanpa pemberitahuan baru ke tenaga kesehatan.
        assert_eq!(w.status(order).await.0, target);
        assert_eq!(w.captures(order).await, 1, "{target}");
        assert_eq!(
            w.practitioner_inbox(order).await.len(),
            inbox_before,
            "{target}"
        );
        let events = w.events_of(attempt).await;
        assert!(
            events
                .iter()
                .any(|e| e["action_name"] == "payment_receipt_recorded"),
            "{target}: {events:?}"
        );
        audit_support::assert_events_complete(&events, &["e_08", "e_09"]);
        // Kiriman ulang dana yang sama: tanpa penerimaan kedua.
        match w.notify(&first, PRICE).await {
            ProcessOutcome::Delivered {
                outcome: SinkOutcome::AlreadyApplied,
                ..
            } => {}
            other => panic!("{target} ulang: {other:?}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// US-1002 untuk konsultasi (TD-743(a)): pengingat jadwal PB-08 (seed migrasi US-812: `reminder_1` = 24 jam,
// `reminder_2` = 1 jam) atas sesi konsultasi "Terkonfirmasi" yang dipesan dan dibayar lewat jalur sungguhan.
// Isolasi (DB dipakai bersama secara paralel): sesi dijadwalkan puluhan tahun ke depan (offset berbeda per test, jauh
// dari tahun 2081-2087 milik `ordering_appointment_reminder`) dan putaran memakai jam aplikasi tetap dekat jadwal itu,
// sehingga putaran hanya melihat pesanan test ini; pemeriksaan per pesanan/akun.

/// Menit dari sekarang ke sekitar 63 tahun lagi (jauh dari jadwal test lain); `extra_hours` memisahkan slot satu test.
fn far_future_minutes(years: i32, extra_hours: i32) -> i32 {
    years * 525_960 + extra_hours * 60
}

/// Jam mulai sesi pesanan (disalin dari slot saat memesan).
async fn session_start(w: &World, order: Uuid) -> time::OffsetDateTime {
    sqlx::query_scalar(
        "SELECT scheduled_start_at FROM app.consultation_session WHERE patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

async fn remind(w: &World, at: time::OffsetDateTime) {
    let r = sweep_appointment_reminders(&w.app, &FixedClock::new(at), 200)
        .await
        .unwrap();
    assert_eq!(r.failed, 0, "{r:?}");
}

/// Lingkup pengingat yang tercatat untuk pesanan: `(reminder_key, outcome)` urut lingkup.
async fn reminders_of(w: &World, order: Uuid) -> Vec<(String, String)> {
    sqlx::query_as(
        "SELECT reminder_key, outcome FROM app.order_reminder WHERE patient_order_id = $1 ORDER BY reminder_key",
    )
    .bind(order)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

/// Notifikasi pengingat (kejadian `%_reminder`) di kotak akun: `(event_type, template_code, target_type, target_id,
/// params)`.
async fn reminder_inbox(
    w: &World,
    account: Uuid,
) -> Vec<(String, String, Option<String>, Option<Uuid>, String)> {
    sqlx::query_as(
        "SELECT event_type, template_code, target_type, target_id, params::text FROM app.in_app_notification \
          WHERE recipient_account_id = $1 AND event_type LIKE '%\\_reminder' ORDER BY created_at, id",
    )
    .bind(account)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

/// Payload job email pengingat untuk akun (payload hanya kode kejadian dan ID akun).
async fn reminder_email_jobs(w: &World, account: Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT payload::text FROM app.job WHERE job_type = 'notification_email' AND dedupe_key LIKE $1 \
            AND payload ->> 'event' LIKE '%\\_reminder' ORDER BY created_at, id",
    )
    .bind(format!("%:{}", account.hyphenated()))
    .fetch_all(&w.app)
    .await
    .unwrap()
}

fn reminder_pairs(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter()
        .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
        .collect()
}

// trace: US-1002 AC1 untuk konsultasi (TD-743(a); PB-08 24 jam dan 1 jam sebelum sesi; matriks EP-10 email + di dalam
// aplikasi), TC-US-1002-1, AB-73 (isi hanya kode kejadian dan ID pesanan, tanpa keluhan atau nama tenaga kesehatan),
// ADR-007 (sekali per lingkup); sesi untuk anggota keluarga diingatkan ke akun pemesan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn paid_consultations_are_reminded_24h_and_1h_before_the_session_once_each() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let child = w.family_member(&p).await;
    let f = w.health_worker("doctor", 30_000).await;
    let slot = w.slot(f.health_worker_id, far_future_minutes(63, 0)).await;
    let mut b = body(&p, f.health_worker_id, slot, Some(COMPLAINT), PRICE);
    b["care_recipient_id"] = json!(child.hyphenated().to_string());
    let r = w.book_with(&p, new_id(), &b).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let order = order_of(&r);
    let reference = w.pay_qris(&p, order).await;
    w.notify(&reference, PRICE).await;
    assert_eq!(w.status(order).await.0, "confirmed");
    let start = session_start(&w, order).await;

    remind(
        &w,
        start - time::Duration::hours(24) - time::Duration::minutes(1),
    )
    .await;
    assert!(reminders_of(&w, order).await.is_empty());
    assert!(reminder_inbox(&w, p.account_id).await.is_empty());

    remind(&w, start - time::Duration::hours(24)).await;
    assert_eq!(
        reminders_of(&w, order).await,
        reminder_pairs(&[("reminder_1", "sent")])
    );
    let items = reminder_inbox(&w, p.account_id).await;
    assert_eq!(items.len(), 1, "{items:?}");
    let (event, template, target_type, target_id, params) = &items[0];
    assert_eq!(
        (
            event.as_str(),
            template.as_str(),
            target_type.as_deref(),
            *target_id
        ),
        (
            "consultation_reminder",
            "consultation_reminder",
            Some("patient_order"),
            Some(order)
        )
    );
    assert_eq!(params, "{}");
    let jobs = reminder_email_jobs(&w, p.account_id).await;
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert!(jobs[0].contains("consultation_reminder"), "{}", jobs[0]);
    for forbidden in [
        COMPLAINT,
        "batuk",
        "Nakes",
        "Anak",
        &order.hyphenated().to_string(),
    ] {
        assert!(
            !jobs[0].contains(forbidden),
            "payload memuat {forbidden}: {}",
            jobs[0]
        );
    }
    // Akun lain tidak menerima apa pun.
    assert!(reminder_inbox(&w, q.account_id).await.is_empty());

    // Putaran ulang sebelum 1 jam: tidak ada yang baru (idempoten).
    remind(&w, start - time::Duration::hours(24)).await;
    remind(&w, start - time::Duration::hours(2)).await;
    assert_eq!(reminder_inbox(&w, p.account_id).await.len(), 1);

    remind(&w, start - time::Duration::hours(1)).await;
    assert_eq!(
        reminders_of(&w, order).await,
        reminder_pairs(&[("reminder_1", "sent"), ("reminder_2", "sent")])
    );
    let items = reminder_inbox(&w, p.account_id).await;
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(
        items
            .iter()
            .all(|i| i.0 == "consultation_reminder" && i.3 == Some(order))
    );

    // Sesudah keduanya dan setelah sesi mulai: tidak ada pengingat lagi.
    remind(&w, start - time::Duration::minutes(10)).await;
    remind(&w, start + time::Duration::minutes(10)).await;
    assert_eq!(reminder_inbox(&w, p.account_id).await.len(), 2);
}

// trace: US-1002 AC3 untuk konsultasi (TD-743(a)), TC-US-1002-3: sesi dibatalkan pasien sesudah bayar tidak
// diingatkan; NEG: belum dibayar ("Menunggu pembayaran"), sudah "Berlangsung", dan tenaga kesehatan tidak hadir
// (bukan "Terkonfirmasi") tidak diingatkan; sesi Terkonfirmasi di putaran yang sama tetap diingatkan
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_unpaid_or_running_consultations_are_never_reminded() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 30_000).await;
    let base = far_future_minutes(64, 0);

    let (cancelled, _) = w.confirmed(&p, &f, base).await;
    let r = w.cancel_paid(&p, cancelled, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(w.status(cancelled).await.0, "cancelled_by_patient");

    let (running, _) = w.confirmed(&p, &f, base + 120).await;
    let v = w.version_of(running).await;
    w.advance(running, v + 1, "confirmed", "in_progress").await;

    let (no_show, _) = w.confirmed(&p, &f, base + 180).await;
    let v = w.version_of(no_show).await;
    w.advance(no_show, v + 1, "confirmed", "health_worker_no_show")
        .await;

    let (kept, _) = w.confirmed(&p, &f, base + 240).await;

    // Dipesan terakhir: batas satu pesanan menunggu bayar per tenaga kesehatan (LIMITS).
    let unpaid_slot = w.slot(f.health_worker_id, base + 60).await;
    let r = w.book(&p, f.health_worker_id, unpaid_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let unpaid = order_of(&r);

    let first = session_start(&w, cancelled).await;
    let last = session_start(&w, kept).await;
    // Setiap waktu pengingat setiap sesi tiba (24 jam dan 1 jam sebelum sesi paling akhir mencakup semuanya).
    remind(&w, last - time::Duration::hours(24)).await;
    // Email pengingat pertama sudah terkirim (job selesai) sebelum pengingat kedua; job email yang masih menunggu
    // menyerap kejadian sama berikutnya (deduplikasi antrean).
    sqlx::query(
        "UPDATE app.job SET status = 'succeeded', finished_at = now() \
          WHERE job_type = 'notification_email' AND dedupe_key LIKE $1",
    )
    .bind(format!("%:{}", p.account_id.hyphenated()))
    .execute(&w.owner)
    .await
    .unwrap();
    remind(&w, first - time::Duration::hours(1)).await;
    remind(&w, last - time::Duration::hours(1)).await;
    for order in [cancelled, unpaid, running, no_show] {
        assert!(reminders_of(&w, order).await.is_empty(), "{order}");
    }
    assert_eq!(
        reminders_of(&w, kept).await,
        reminder_pairs(&[("reminder_1", "sent"), ("reminder_2", "sent")])
    );
    let items = reminder_inbox(&w, p.account_id).await;
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items.iter().all(|i| i.3 == Some(kept)), "{items:?}");
    assert_eq!(reminder_email_jobs(&w, p.account_id).await.len(), 2);
}

/// Jam `t` tanpa pecahan detik (presisi `timestamptz` mikrodetik; perbandingan persis dengan nilai DB).
fn whole_second(t: time::OffsetDateTime) -> time::OffsetDateTime {
    t.replace_nanosecond(0).unwrap()
}

/// Riwayat status pesanan `(to_status, created_at)` urut versi.
async fn status_event_times(w: &World, order: Uuid) -> Vec<(String, time::OffsetDateTime)> {
    sqlx::query_as(
        "SELECT to_status, created_at FROM app.order_status_event WHERE patient_order_id = $1 ORDER BY version",
    )
    .bind(order)
    .fetch_all(&w.app)
    .await
    .unwrap()
}

// trace: TD-2520 (waktu event status pesanan = jam aplikasi `Clock`, KEPUTUSAN-131, bukan `DEFAULT now()` DB); US-1002
// AC2 batas inklusif (`domain::plan_reminders`: pengingat yang waktunya tepat pada saat terkonfirmasi tetap dikirim);
// NEG: terkonfirmasi satu detik sesudah waktu pengingat 1 jam = tidak diingatkan, walau jam DB saat transaksi lebih awal
// dari waktu pengingat itu (sebelum TD-2520 pengingat ini terkirim karena waktu event diambil dari jam DB)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn order_status_events_use_the_application_clock_so_the_reminder_boundary_holds() {
    // Jam aplikasi pemesanan 5 menit di depan jam DB (selisih jam DB dan aplikasi).
    let booked_at = whole_second(SystemClock.now() + time::Duration::minutes(5));
    let w = world_with(Some(LIMITS), Arc::new(FixedClock::new(booked_at))).await;
    let p = w.patient().await;
    let f1 = w.health_worker("doctor", 365).await;
    let f2 = w.health_worker("doctor", 365).await;
    // Sesi ±91 menit lagi menurut jam DB: waktu pengingat 1 jam ±31 menit lagi, masih di dalam penahanan PB-07 (30 menit
    // dari jam pemesanan, ±35 menit lagi), dan jauh sesudah jam DB saat dana diproses.
    let on_time_slot = w.slot(f1.health_worker_id, 91).await;
    let late_slot = w.slot(f2.health_worker_id, 91).await;
    let r = w.book(&p, f1.health_worker_id, on_time_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let on_time = order_of(&r);
    let r = w.book(&p, f2.health_worker_id, late_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    let late = order_of(&r);
    for order in [on_time, late] {
        assert_eq!(
            status_event_times(&w, order).await,
            [("awaiting_payment".to_string(), booked_at)]
        );
    }

    // Dana diterima dengan jam aplikasi penerima: tepat pada waktu pengingat 1 jam, dan satu detik sesudahnya.
    let on_time_at = session_start(&w, on_time).await - time::Duration::hours(1);
    let late_at =
        session_start(&w, late).await - time::Duration::hours(1) + time::Duration::seconds(1);
    for (order, at) in [(on_time, on_time_at), (late, late_at)] {
        let reference = w.pay_qris(&p, order).await;
        w.notify_with(&reference, PRICE, Arc::new(FixedClock::new(at)))
            .await;
        assert_eq!(w.status(order).await.0, "confirmed");
        assert_eq!(
            status_event_times(&w, order).await,
            [
                ("awaiting_payment".to_string(), booked_at),
                ("confirmed".to_string(), at)
            ]
        );
    }
    // Jam DB sesudah konfirmasi masih jauh sebelum waktu pengingat pesanan `late`: dengan `DEFAULT now()` waktu event
    // lebih awal dari waktu pengingat dan pengingat itu terkirim (batas bergeser).
    let db_now: time::OffsetDateTime = sqlx::query_scalar("SELECT now()")
        .fetch_one(&w.app)
        .await
        .unwrap();
    assert!(
        db_now < late_at - time::Duration::minutes(20),
        "{db_now} {late_at}"
    );

    // Tepat pada saat terkonfirmasi (batas inklusif): pengingat 1 jam dikirim; pengingat 24 jam sudah lewat.
    remind(&w, on_time_at).await;
    assert_eq!(
        reminders_of(&w, on_time).await,
        reminder_pairs(&[("reminder_2", "sent")])
    );
    // NEG: terkonfirmasi sesudah waktu pengingat 1 jam = tidak ada pengingat sama sekali.
    remind(&w, late_at).await;
    remind(&w, late_at + time::Duration::minutes(10)).await;
    assert!(reminders_of(&w, late).await.is_empty());
    let items = reminder_inbox(&w, p.account_id).await;
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(items[0].3, Some(on_time), "{items:?}");
}

// --- TD-2281: US-1002 AC2 untuk konsultasi (dikonfirmasi sesudah waktu pengingat lewat) -------------------------

impl World {
    /// Pesanan pada slot baru `start_minutes` menit lagi (dipesan dan dicoba bayar QRIS lewat rute sungguhan) yang
    /// "Terkonfirmasi" tepat `before` sebelum jadwal sesinya. Isolasi waktu konfirmasi (TD-2281):
    /// `order_status_event.created_at` = jam penerima pembayaran (TD-2520), dan jalur bayar sungguhan butuh jam itu
    /// sebelum kedaluwarsa slot, sehingga tidak dapat diletakkan dekat jadwal sesi puluhan tahun ke depan. Karena itu penerimaan dan
    /// tangkapan dana percobaan itu (syarat `tg_order_state_paid_guard`) ditulis role migrasi, lalu transisi Menunggu
    /// pembayaran → Terkonfirmasi ditulis langsung dengan waktu eksplisit (pola `ordering_appointment_reminder::event`).
    /// Jalur pembayaran sungguhan sudah diuji test AC1/AC3 di atas. Mengembalikan (pesanan, jadwal).
    async fn confirmed_before_start(
        &self,
        p: &Patient,
        f: &Fixture,
        start_minutes: i32,
        before: time::Duration,
    ) -> (Uuid, time::OffsetDateTime) {
        let slot = self.slot(f.health_worker_id, start_minutes).await;
        let r = self.book(p, f.health_worker_id, slot).await;
        assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
        let order = order_of(&r);
        assert_eq!(self.status(order).await.0, "awaiting_payment");
        let start = session_start(self, order).await;
        let confirmed_at = start - before;
        let reference = self.pay_qris(p, order).await;
        let (attempt, amount): (Uuid, i64) = sqlx::query_as(
            "SELECT id, amount_idr FROM app.payment_attempt WHERE gateway_order_ref = $1",
        )
        .bind(&reference)
        .fetch_one(&self.app)
        .await
        .unwrap();
        let receipt = new_id();
        let mut tx = self.owner.begin().await.unwrap();
        sqlx::query(
            "INSERT INTO app.payment_receipt (id, payment_attempt_id, patient_order_id, amount_received_idr, \
                 received_at, outcome) VALUES ($1, $2, $3, $4, $5, 'captured')",
        )
        .bind(receipt)
        .bind(attempt)
        .bind(order)
        .bind(amount)
        .bind(confirmed_at)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.payment_capture (id, patient_order_id, payment_receipt_id, payment_attempt_id, \
                 amount_idr) VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(new_id())
        .bind(order)
        .bind(receipt)
        .bind(attempt)
        .bind(amount)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let version = self.version_of(order).await + 1;
        sqlx::query(
            "INSERT INTO app.order_status_event \
               (id, patient_order_id, order_kind, version, from_status, to_status, actor_type, correlation_id, \
                created_at) \
             SELECT $1, o.id, o.order_kind, $3, 'awaiting_payment', 'confirmed', 'system', $4, $5 \
               FROM app.patient_order o WHERE o.id = $2",
        )
        .bind(new_id())
        .bind(order)
        .bind(version)
        .bind(new_id())
        .bind(confirmed_at)
        .execute(&self.app)
        .await
        .unwrap();
        let n = sqlx::query(
            "UPDATE app.order_state SET status = 'confirmed', version = $2, updated_at = now() \
              WHERE patient_order_id = $1 AND version = $2 - 1",
        )
        .bind(order)
        .bind(version)
        .execute(&self.app)
        .await
        .unwrap()
        .rows_affected();
        assert_eq!(n, 1, "proyeksi status tidak berpindah");
        assert_eq!(self.status(order).await.0, "confirmed");
        // Dasar aturan AC2 = waktu event "Terkonfirmasi" yang berlaku, bukan jam sistem saat test berjalan.
        let at: time::OffsetDateTime = sqlx::query_scalar(
            "SELECT e.created_at FROM app.order_state s \
               JOIN app.order_status_event e ON e.patient_order_id = s.patient_order_id AND e.version = s.version \
              WHERE s.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap();
        assert_eq!(at, confirmed_at);
        (order, start)
    }
}

// trace: US-1002 AC2 untuk konsultasi (TD-743(a), TD-2281), TC-US-1002-2: sesi dikonfirmasi 23 jam sebelum mulai
// (waktu pengingat 24 jam sudah lewat) hanya menerima pengingat 1 jam; pengingat 24 jam yang basi tidak dikirim, tidak
// dicatat, dan tidak menyusul. NEG: putaran sebelum waktu pengingat 1 jam tidak mengirim apa pun; putaran sesudahnya
// tidak mengirim ulang
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consultation_booked_after_the_first_reminder_time_only_gets_the_remaining_one() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 30_000).await;
    let (order, start) = w
        .confirmed_before_start(&p, &f, far_future_minutes(65, 0), time::Duration::hours(23))
        .await;

    for at in [
        start - time::Duration::hours(23),
        start - time::Duration::hours(22),
        start - time::Duration::hours(2),
        start - time::Duration::hours(1) - time::Duration::seconds(1),
    ] {
        remind(&w, at).await;
    }
    assert!(reminders_of(&w, order).await.is_empty());
    assert!(reminder_inbox(&w, p.account_id).await.is_empty());
    assert!(reminder_email_jobs(&w, p.account_id).await.is_empty());

    remind(&w, start - time::Duration::minutes(45)).await;
    assert_eq!(
        reminders_of(&w, order).await,
        reminder_pairs(&[("reminder_2", "sent")])
    );
    let items = reminder_inbox(&w, p.account_id).await;
    assert_eq!(items.len(), 1, "{items:?}");
    assert_eq!(
        (items[0].0.as_str(), items[0].3),
        ("consultation_reminder", Some(order))
    );
    assert_eq!(reminder_email_jobs(&w, p.account_id).await.len(), 1);

    remind(&w, start - time::Duration::minutes(5)).await;
    remind(&w, start + time::Duration::minutes(5)).await;
    assert_eq!(
        reminders_of(&w, order).await,
        reminder_pairs(&[("reminder_2", "sent")])
    );
    assert_eq!(reminder_inbox(&w, p.account_id).await.len(), 1);
}

// trace: US-1002 AC2 untuk konsultasi (TD-2281), TC-US-1002-2 batas: NEG dikonfirmasi 30 menit sebelum mulai (kedua
// waktu pengingat sudah lewat) tidak menerima pengingat apa pun sampai sesi mulai; NEG dikonfirmasi satu detik sesudah
// waktu pengingat 24 jam tidak menerima pengingat 24 jam (hanya 1 jam); dikonfirmasi tepat pada waktu pengingat 24 jam
// masih menerimanya (batas inklusif, `domain::plan_reminders`)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn consultation_confirmed_after_a_reminder_time_never_gets_that_reminder() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 30_000).await;
    let base = far_future_minutes(66, 0);
    let (late, late_start) = w
        .confirmed_before_start(&p, &f, base, time::Duration::minutes(30))
        .await;
    let (just_after, after_start) = w
        .confirmed_before_start(
            &p,
            &f,
            base + 120,
            time::Duration::hours(24) - time::Duration::seconds(1),
        )
        .await;
    let (on_time, on_time_start) = w
        .confirmed_before_start(&p, &f, base + 240, time::Duration::hours(24))
        .await;

    // Waktu pengingat 24 jam setiap sesi (urut waktu), lalu 1 jam, 10 menit sebelum, dan sesudah tiap sesi mulai.
    for start in [late_start, after_start, on_time_start] {
        remind(&w, start - time::Duration::hours(24)).await;
    }
    assert!(reminders_of(&w, late).await.is_empty());
    assert!(reminders_of(&w, just_after).await.is_empty());
    assert_eq!(
        reminders_of(&w, on_time).await,
        reminder_pairs(&[("reminder_1", "sent")])
    );
    for start in [late_start, after_start, on_time_start] {
        remind(&w, start - time::Duration::hours(1)).await;
        remind(&w, start - time::Duration::minutes(10)).await;
        remind(&w, start + time::Duration::minutes(5)).await;
    }
    assert!(reminders_of(&w, late).await.is_empty(), "{late}");
    assert_eq!(
        reminders_of(&w, just_after).await,
        reminder_pairs(&[("reminder_2", "sent")])
    );
    assert_eq!(
        reminders_of(&w, on_time).await,
        reminder_pairs(&[("reminder_1", "sent"), ("reminder_2", "sent")])
    );
    let items = reminder_inbox(&w, p.account_id).await;
    let per_order = |o: Uuid| items.iter().filter(|i| i.3 == Some(o)).count();
    assert_eq!(
        (per_order(late), per_order(just_after), per_order(on_time)),
        (0, 1, 2),
        "{items:?}"
    );
    assert_eq!(items.len(), 3, "{items:?}");
}

impl World {
    async fn enter_room(&self, p: &Patient, order: Uuid) -> Resp {
        let r = self
            .post(p, &format!("{BOOK}/{order}/room-entries"), None, &json!({}))
            .await;
        assert_eq!(r.header("cache-control"), Some("no-store"));
        r
    }

    /// Kejadian kehadiran sesi pesanan `order`: (peran, akun, jenis, waktu).
    async fn attendance(&self, order: Uuid) -> Vec<(String, Uuid, String, time::OffsetDateTime)> {
        sqlx::query_as(
            "SELECT a.participant_role, a.account_id, a.event_type, a.created_at \
               FROM app.consultation_attendance_event a \
               JOIN app.consultation_session s ON s.id = a.consultation_session_id \
              WHERE s.patient_order_id = $1 ORDER BY a.created_at, a.id",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Tenaga kesehatan `f` bergabung di sesi pesanan `order` pada jam `at` (bagian aplikasi tenaga kesehatan belum ada).
    async fn health_worker_joins(&self, f: &Fixture, order: Uuid, at: time::OffsetDateTime) {
        sqlx::query(
            "INSERT INTO app.consultation_attendance_event \
               (id, created_at, created_by, consultation_session_id, participant_role, account_id, event_type) \
             SELECT $1, $2, $3, s.id, 'health_worker', $3, 'joined' \
               FROM app.consultation_session s WHERE s.patient_order_id = $4",
        )
        .bind(new_id())
        .bind(at)
        .bind(f.account_id)
        .bind(order)
        .execute(&self.app)
        .await
        .unwrap();
    }

    fn started_events(events: &[Value]) -> usize {
        events
            .iter()
            .filter(|e| e["action_name"] == "patient_order_started")
            .count()
    }
}

// trace: US-305 AC1, US-306 AC1 (bagian pasien; PRD §3.5, ADR-016 butir 3, ADR-038 butir 2): ruang sesi terbuka sejak
// waktu mulai menurut jam server; waktu bergabung dicatat server; pihak pertama yang bergabung = "Terkonfirmasi →
// Berlangsung" oleh sistem (alasan participant_joined, E-09) tepat sekali; membuka ulang tidak menambah baris, tidak
// menggeser waktu bergabung pertama, dan tidak menulis event baru (KU-05); kehadiran tenaga kesehatan terlihat.
// NEG: sebelum mulai = 3239 tanpa efek; sesudah akhir jadwal = 3240 tanpa efek (US-305 AC4, US-306 AC3)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn patient_opens_the_room_from_the_start_and_the_first_join_starts_the_session_once() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _slot) = w.confirmed(&p, &f, 120).await;
    let confirmed_version = w.version_of(order).await;
    let start = session_start(&w, order).await;

    // Sebelum waktu mulai: 3239, tanpa kehadiran dan tanpa perubahan status.
    clock.shift(time::Duration::minutes(100));
    let early = w.enter_room(&p, order).await;
    assert_eq!(
        (early.status, rc(&early).as_str()),
        (409, "3239"),
        "{}",
        early.body
    );
    common::assert_gagal(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/room-entries",
    );
    assert!(w.attendance(order).await.is_empty());
    assert_eq!(w.status(order).await.0, "confirmed");

    // Pihak pertama bergabung: Berlangsung, kehadiran pasien dicatat dengan jam server aplikasi.
    clock.shift(time::Duration::minutes(121));
    let first = w.enter_room(&p, order).await;
    assert_eq!(
        (first.status, rc(&first).as_str()),
        (200, "0000"),
        "{}",
        first.body
    );
    common::assert_sukses(
        "POST",
        "/patient/v1/consultation-bookings/{order_id}/room-entries",
    );
    let data = first.json()["data"].clone();
    assert_eq!(data["order_id"], order.hyphenated().to_string());
    assert_eq!(data["status"], "in_progress");
    assert_eq!(data["consultation_mode"], "chat");
    assert_eq!(data["health_worker_joined"], false);
    let joined_at = data["patient_joined_at"].as_str().unwrap().to_string();
    assert_eq!(
        w.status(order).await,
        (
            "in_progress".to_string(),
            Some("participant_joined".to_string())
        )
    );
    assert_eq!(w.version_of(order).await, confirmed_version + 1);
    let actor: String = sqlx::query_scalar(
        "SELECT actor_type FROM app.order_status_event \
          WHERE patient_order_id = $1 AND to_status = 'in_progress'",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(actor, "system");
    let rows = w.attendance(order).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(
        (rows[0].0.as_str(), rows[0].1, rows[0].2.as_str()),
        ("patient", p.account_id, "joined")
    );
    // Jam aplikasi (digeser 121 menit), bukan jam database.
    assert!(rows[0].3 >= start, "{rows:?}");
    let events = w.events_of(order).await;
    let started = action_of(&events, "patient_order_started");
    audit_support::assert_event_complete(started, "e_09");
    assert!(started.to_string().contains("in_progress"), "{started}");
    assert!(!started.to_string().contains(COMPLAINT));

    // Membuka ulang ruang: waktu bergabung pertama tetap, tanpa baris, versi, atau event baru.
    clock.shift(time::Duration::minutes(125));
    let again = w.enter_room(&p, order).await;
    assert_eq!(
        (again.status, rc(&again).as_str()),
        (200, "0000"),
        "{}",
        again.body
    );
    assert_eq!(
        again.json()["data"]["patient_joined_at"],
        joined_at.as_str()
    );
    assert_eq!(w.attendance(order).await.len(), 1);
    assert_eq!(w.version_of(order).await, confirmed_version + 1);
    assert_eq!(World::started_events(&w.events_of(order).await), 1);

    // Tenaga kesehatan sudah bergabung: terlihat oleh pasien.
    w.health_worker_joins(&f, order, start + time::Duration::minutes(3))
        .await;
    let both = w.enter_room(&p, order).await;
    assert_eq!(
        (both.status, rc(&both).as_str()),
        (200, "0000"),
        "{}",
        both.body
    );
    assert_eq!(both.json()["data"]["health_worker_joined"], true);
    assert_eq!(both.json()["data"]["patient_joined_at"], joined_at.as_str());

    // Sesudah akhir jadwal: 3240 tanpa efek (status tetap Berlangsung sampai aturan US-307).
    clock.shift(time::Duration::minutes(151));
    let late = w.enter_room(&p, order).await;
    assert_eq!(
        (late.status, rc(&late).as_str()),
        (409, "3240"),
        "{}",
        late.body
    );
    assert_eq!(w.attendance(order).await.len(), 2);
    assert_eq!(w.status(order).await.0, "in_progress");
}

// trace: US-305 AC5/KU-03 (akun lain = 3001 identik dengan "tidak ada", E-05 hasil gagal, tanpa kehadiran), PRD §3.6
// (ruang hanya untuk Terkonfirmasi/Berlangsung: belum dibayar dan Selesai = 3005 tanpa efek), ADR-038 butir 2 (sesi
// yang sudah Berlangsung karena tenaga kesehatan bergabung lebih dulu tidak berpindah status lagi; pasien hanya dicatat
// hadir, tanpa E-09 baru)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_entry_is_refused_for_other_accounts_and_sessions_that_are_not_paid_or_running() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let p = w.patient().await;
    let q = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (running, _) = w.confirmed(&p, &f, 120).await;
    let (finished, _) = w.confirmed(&p, &f, 180).await;
    let unpaid_slot = w.slot(f.health_worker_id, 240).await;
    let unpaid = order_of(&w.book(&p, f.health_worker_id, unpaid_slot).await);
    clock.shift(time::Duration::minutes(121));

    // Akun lain: 3001 identik dengan pesanan yang tidak ada, E-05 hasil gagal, tanpa kehadiran dan status tetap.
    let foreign = w.enter_room(&q, running).await;
    let missing = w.enter_room(&q, new_id()).await;
    assert_eq!((foreign.status, rc(&foreign).as_str()), (404, "3001"));
    assert_eq!((missing.status, rc(&missing).as_str()), (404, "3001"));
    let strip = |r: &Resp| {
        let mut v = r.json();
        v["metadata"]["correlation_id"] = Value::Null;
        v
    };
    assert_eq!(strip(&foreign), strip(&missing));
    assert!(w.attendance(running).await.is_empty());
    assert_eq!(w.status(running).await.0, "confirmed");
    let mut denied = Vec::new();
    for _ in 0..100 {
        denied = w.e05_of_object(running).await;
        if !denied.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(denied.len(), 1, "{denied:?}");
    assert_eq!(denied[0]["outcome"], "failure");
    assert_eq!(
        denied[0]["actor_account_id"],
        q.account_id.hyphenated().to_string()
    );

    // Belum dibayar: 3005 tanpa efek (status diperiksa sebelum jendela waktu).
    let r = w.enter_room(&p, unpaid).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert!(w.attendance(unpaid).await.is_empty());
    assert_eq!(w.status(unpaid).await.0, "awaiting_payment");

    // Selesai: 3005 tanpa efek.
    let v = w.version_of(finished).await;
    w.advance(finished, v + 1, "confirmed", "in_progress").await;
    w.advance(finished, v + 2, "in_progress", "completed").await;
    let r = w.enter_room(&p, finished).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert!(w.attendance(finished).await.is_empty());

    // Sudah Berlangsung (tenaga kesehatan lebih dulu): pasien dicatat hadir, tanpa event status baru.
    let v = w.version_of(running).await;
    w.advance(running, v + 1, "confirmed", "in_progress").await;
    let r = w.enter_room(&p, running).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(r.json()["data"]["status"], "in_progress");
    assert_eq!(w.version_of(running).await, v + 1);
    let rows = w.attendance(running).await;
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!((rows[0].0.as_str(), rows[0].1), ("patient", p.account_id));
    assert_eq!(World::started_events(&w.events_of(running).await), 0);
}

/// ID slot halaman pertama daftar slot pasien satu tenaga kesehatan (US-303), atau status + kode bila bukan `200`.
async fn offered_slots(w: &World, p: &Patient, hw: Uuid) -> Result<Vec<Uuid>, (u16, String)> {
    let r = w
        .get(
            p,
            &format!("/patient/v1/health-workers/{hw}/slots?limit=100"),
        )
        .await;
    if r.status != 200 {
        return Err((r.status, rc(&r)));
    }
    Ok(r.json()["data"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"].as_str().unwrap().parse().unwrap())
        .collect())
}

/// Slot terdekat kartu tenaga kesehatan (US-303 AC2), atau status + kode bila bukan `200`.
async fn card_next_slot(w: &World, p: &Patient, hw: Uuid) -> Result<String, (u16, String)> {
    let r = w.get(p, &format!("/patient/v1/health-workers/{hw}")).await;
    if r.status != 200 {
        return Err((r.status, rc(&r)));
    }
    Ok(r.json()["data"]["next_slot_start_at"]
        .as_str()
        .unwrap()
        .to_string())
}

async fn slot_start_text(w: &World, slot: Uuid) -> String {
    let t: time::OffsetDateTime =
        sqlx::query_scalar("SELECT start_at FROM app.consultation_slot WHERE id = $1")
            .bind(slot)
            .fetch_one(&w.app)
            .await
            .unwrap();
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

// trace: US-303 AC1 diselaraskan dengan US-304 AC1 (TD-1002: slot yang sedang ditahan tidak ditawarkan; TD-1204,
// TD-1304, KEPUTUSAN-2282: slot tampil bila now ≤ B − M dengan jam aplikasi; KEPUTUSAN-2287: profesi tanpa tanda PPN
// `exempt` tidak tampil) — daftar slot dan kartu sama dengan hasil pemesanan
#[tokio::test]
async fn patients_are_offered_only_slots_the_booking_would_accept() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let a = w.patient().await;
    let b = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let hw = f.health_worker_id;
    // Mulai menit ini (B = mulai + PB-02 15 menit, sisa ≥ 14 menit): sudah mulai tetapi masih dapat dipesan (Q2 = C).
    let started = w.slot(hw, 0).await;
    // Mulai 12 menit lalu: B − now < M = 5 menit, pemesanan `3208`, jadi tidak ditawarkan.
    let closing = w.slot(hw, -12).await;
    let held = w.slot(hw, 120).await;
    let free = w.slot(hw, 180).await;

    assert_eq!(
        offered_slots(&w, &b, hw).await.unwrap(),
        [started, held, free]
    );
    assert_eq!(
        card_next_slot(&w, &b, hw).await.unwrap(),
        slot_start_text(&w, started).await
    );
    let r = w.book(&b, hw, closing).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);

    // A menahan slot `held`: tidak ditawarkan ke pasien lain maupun ke A sendiri.
    let order_a = order_of(&w.book(&a, hw, held).await);
    assert_eq!(w.holds(order_a).await, 1);
    assert_eq!(offered_slots(&w, &b, hw).await.unwrap(), [started, free]);
    assert_eq!(offered_slots(&w, &a, hw).await.unwrap(), [started, free]);
    let r = w.book(&b, hw, held).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);

    // Tenaga kesehatan yang satu-satunya slotnya ditahan tidak tampil (kartu dan slot `404` seragam).
    let lone = w.health_worker("doctor", 365).await;
    let lone_slot = w.slot(lone.health_worker_id, 60).await;
    let order_lone = order_of(&w.book(&a, lone.health_worker_id, lone_slot).await);
    let not_found = (404, "3001".to_string());
    assert_eq!(
        card_next_slot(&w, &b, lone.health_worker_id)
            .await
            .unwrap_err(),
        not_found
    );
    assert_eq!(
        offered_slots(&w, &b, lone.health_worker_id)
            .await
            .unwrap_err(),
        not_found
    );
    // Penahanan habis (pesanan masih menunggu bayar): ditawarkan lagi, dan pemesanan mengambil alih.
    w.elapse_hold(order_lone).await;
    assert_eq!(
        offered_slots(&w, &b, lone.health_worker_id).await.unwrap(),
        [lone_slot]
    );
    let r = w.book(&b, lone.health_worker_id, lone_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (201, "0000"), "{}", r.body);
    assert_eq!(
        offered_slots(&w, &a, lone.health_worker_id)
            .await
            .unwrap_err(),
        not_found
    );

    // Jam aplikasi (bukan jam database) menentukan batas: 11 menit kemudian slot `started` tidak lagi ditawarkan.
    clock.shift(time::Duration::minutes(11));
    assert_eq!(offered_slots(&w, &b, hw).await.unwrap(), [free]);
    assert_eq!(
        card_next_slot(&w, &b, hw).await.unwrap(),
        slot_start_text(&w, free).await
    );
    let r = w.book(&b, hw, started).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);
    clock.shift(time::Duration::ZERO);

    // Profesi bertanda `taxable` (pemesanan `3213`) tidak ditawarkan.
    let taxable = w.health_worker("psychologist", 365).await;
    let taxable_slot = w.slot(taxable.health_worker_id, 60).await;
    assert_eq!(
        card_next_slot(&w, &b, taxable.health_worker_id)
            .await
            .unwrap_err(),
        not_found
    );
    assert_eq!(
        offered_slots(&w, &b, taxable.health_worker_id)
            .await
            .unwrap_err(),
        not_found
    );
    let r = w.book(&b, taxable.health_worker_id, taxable_slot).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3213"), "{}", r.body);
}

// trace: US-303 AC1 negatif (TD-1204: PB-02/03/07 dibaca dengan fungsi yang sama dengan pemesanan; tanpa baris yang
// berlaku pada jam aplikasi = 503 9003 di pencarian, kartu, dan daftar slot, bukan daftar kosong atau slot yang lolos)
#[tokio::test]
async fn slot_visibility_without_pb_parameters_is_unavailable_9003() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let hw = f.health_worker_id;
    let slot = w.slot(hw, 60).await;
    assert_eq!(offered_slots(&w, &p, hw).await.unwrap(), [slot]);

    // Jam aplikasi sebelum baris PB pertama mana pun (seed PRD §3.7 dan baris PB-01 masa lalu TD-2808 sesudahnya).
    let before = time::OffsetDateTime::parse(
        "2019-06-01T00:00:00Z",
        &time::format_description::well_known::Rfc3339,
    )
    .unwrap();
    let effective: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.business_parameter \
          WHERE param_code IN ('pb_01', 'pb_02', 'pb_03', 'pb_07') AND effective_from <= $1",
    )
    .bind(before)
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert_eq!(effective, 0, "skenario butuh PB yang belum berlaku");
    let past = world_with(Some(LIMITS), Arc::new(FixedClock::new(before))).await;
    let pp = past.same_patient(&p).await;
    for path in [
        "/patient/v1/health-workers?limit=5".to_string(),
        format!("/patient/v1/health-workers/{hw}"),
        format!("/patient/v1/health-workers/{hw}/slots?limit=100"),
    ] {
        let r = past.get(&pp, &path).await;
        assert_eq!(
            (r.status, rc(&r).as_str()),
            (503, "9003"),
            "{path}: {}",
            r.body
        );
        // Amplop galat tanpa isi: tidak ada kartu atau slot yang lolos.
        assert_eq!(r.json()["data"], json!({}), "{path}: {}", r.body);
    }
}

// trace: US-303 AC1 diselaraskan dengan US-304 AC1 (TD-1002: slot yang durasinya bukan kelipatan menit penuh ditolak
// pemesanan `3208` (`slot_minutes`), jadi juga tidak ditawarkan di daftar slot dan kartu)
#[tokio::test]
async fn slots_whose_duration_is_not_whole_minutes_are_not_offered() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let hw = f.health_worker_id;
    // Lebih awal dari slot yang sah, supaya kartu menunjukkan slot terdekat yang benar-benar dapat dipesan.
    let odd = new_id();
    sqlx::query(
        "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
         VALUES ($1, $2, 'chat', date_trunc('minute', now()) + interval '60 minutes', \
                 date_trunc('minute', now()) + interval '90 minutes 30 seconds')",
    )
    .bind(odd)
    .bind(hw)
    .execute(&w.app)
    .await
    .unwrap();
    let whole = w.slot(hw, 120).await;

    assert_eq!(offered_slots(&w, &p, hw).await.unwrap(), [whole]);
    assert_eq!(
        card_next_slot(&w, &p, hw).await.unwrap(),
        slot_start_text(&w, whole).await
    );
    let r = w.book(&p, hw, odd).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3208"), "{}", r.body);

    // Tenaga kesehatan yang satu-satunya slotnya berdurasi tidak bulat (selisih setengah detik) tidak tampil.
    let lone = w.health_worker("doctor", 365).await;
    sqlx::query(
        "INSERT INTO app.consultation_slot (id, health_worker_id, consultation_mode, start_at, end_at) \
         VALUES ($1, $2, 'chat', date_trunc('minute', now()) + interval '60 minutes', \
                 date_trunc('minute', now()) + interval '90 minutes 0.5 seconds')",
    )
    .bind(new_id())
    .bind(lone.health_worker_id)
    .execute(&w.app)
    .await
    .unwrap();
    assert_eq!(
        offered_slots(&w, &p, lone.health_worker_id)
            .await
            .unwrap_err(),
        (404, "3001".to_string())
    );
}

// trace: US-305 AC4 / US-306 AC3 negatif pada pesanan yang masih "Terkonfirmasi" (belum ada yang bergabung): satu detik
// sebelum mulai = 3239, sesudah akhir jadwal = 3240; tanpa kehadiran, tanpa event status, tanpa E-09
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_entry_outside_the_window_leaves_a_confirmed_session_untouched() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 120).await;
    let version = w.version_of(order).await;
    let start = session_start(&w, order).await;
    let end = start + time::Duration::minutes(30);
    let now = SystemClock.now();

    // Sebelum mulai (geseran ShiftClock per detik; sisa detik jam sungguhan tidak melewati mulai).
    clock.shift(start - now - time::Duration::seconds(2));
    let r = w.enter_room(&p, order).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3239"), "{}", r.body);
    w.assert_room_untouched(order, version).await;

    // Sesudah akhir jadwal tanpa ada yang pernah bergabung: 3240, status tetap "Terkonfirmasi".
    for after_end in [time::Duration::seconds(1), time::Duration::minutes(30)] {
        clock.shift(end - now + after_end);
        let r = w.enter_room(&p, order).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3240"), "{}", r.body);
        w.assert_room_untouched(order, version).await;
    }
}

impl World {
    /// Masuk ruang yang ditolak tidak meninggalkan efek: tanpa kehadiran, status dan versi tetap, tanpa E-09.
    async fn assert_room_untouched(&self, order: Uuid, version: i32) {
        assert!(self.attendance(order).await.is_empty());
        assert_eq!(self.version_of(order).await, version);
        assert_eq!(World::started_events(&self.events_of(order).await), 0);
    }
}

// trace: PRD §3.6 (ruang hanya untuk Terkonfirmasi/Berlangsung): pesanan "Dibatalkan pasien" sesudah bayar dan
// "Kedaluwarsa" tanpa bayar = 3005 di dalam jendela waktu sesinya, tanpa kehadiran dan tanpa event status baru
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn room_entry_is_refused_for_cancelled_and_expired_orders() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let g = w.health_worker("doctor", 365).await;
    let start_minutes = 3 * 24 * 60;
    let (cancelled, _) = w.confirmed(&p, &f, start_minutes).await;
    let r = w.cancel_paid(&p, cancelled, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    assert_eq!(w.status(cancelled).await.0, "cancelled_by_patient");
    let slot = w.slot(g.health_worker_id, start_minutes).await;
    let expired = order_of(&w.book(&p, g.health_worker_id, slot).await);
    w.elapse_hold(expired).await;
    match expire_unpaid_registration(&w.app, &SystemClock, expired)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    assert_eq!(w.status(expired).await.0, "expired");

    // Di dalam jendela waktu kedua sesi (1 menit sesudah mulai).
    clock.shift(time::Duration::minutes(i64::from(start_minutes) + 1));
    for order in [cancelled, expired] {
        let version = w.version_of(order).await;
        let before = w.status(order).await;
        let r = w.enter_room(&p, order).await;
        assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
        w.assert_room_untouched(order, version).await;
        assert_eq!(w.status(order).await, before);
    }
}

// trace: US-305 AC1 / US-306 AC1, KU-05 (dua permintaan masuk ruang yang benar-benar bersamaan dari pasien yang sama
// pada pesanan "Terkonfirmasi": tepat satu event status `in_progress`, satu E-09, dan satu baris kehadiran; keduanya 200
// dengan waktu bergabung yang sama). Diulang pada beberapa pesanan agar urutan penjadwalan berbeda ikut teruji
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_room_entries_start_the_session_and_record_the_join_exactly_once() {
    let clock = Arc::new(ShiftClock::default());
    let w = world_with(Some(LIMITS), Arc::clone(&clock) as Arc<dyn Clock>).await;
    let p = w.patient().await;
    let mut orders = Vec::new();
    for i in 0..4 {
        let f = w.health_worker("doctor", 365).await;
        orders.push(w.confirmed(&p, &f, 120 + 60 * i).await.0);
    }
    for (i, order) in orders.iter().copied().enumerate() {
        let start = session_start(&w, order).await;
        clock.shift(start - SystemClock.now() + time::Duration::minutes(1));
        let version = w.version_of(order).await;
        let barrier = tokio::sync::Barrier::new(2);
        // Kedua permintaan dilepas bersamaan; server melayani keduanya di task terpisah (runtime multi-thread).
        let (a, b) = tokio::join!(
            async {
                barrier.wait().await;
                w.enter_room(&p, order).await
            },
            async {
                barrier.wait().await;
                w.enter_room(&p, order).await
            }
        );
        for r in [&a, &b] {
            assert_eq!((r.status, rc(r).as_str()), (200, "0000"), "{i}: {}", r.body);
            assert_eq!(r.json()["data"]["status"], "in_progress", "{}", r.body);
        }
        assert_eq!(
            a.json()["data"]["patient_joined_at"],
            b.json()["data"]["patient_joined_at"]
        );
        let in_progress: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.order_status_event \
              WHERE patient_order_id = $1 AND to_status = 'in_progress'",
        )
        .bind(order)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(in_progress, 1, "{i}");
        assert_eq!(w.version_of(order).await, version + 1, "{i}");
        let rows = w.attendance(order).await;
        assert_eq!(rows.len(), 1, "{i}: {rows:?}");
        assert_eq!((rows[0].0.as_str(), rows[0].1), ("patient", p.account_id));
        assert_eq!(World::started_events(&w.events_of(order).await), 1, "{i}");
    }
}

// ---------------------------------------------------------------- US-307 AC1–AC3: ketidakhadiran sesi konsultasi

impl World {
    /// Job ketidakhadiran US-307 untuk satu pesanan pada jam aplikasi `at`.
    async fn no_show_at(&self, order: Uuid, at: time::OffsetDateTime) -> NoShowOutcome {
        close_consultation_no_show(&self.app, Arc::new(FixedClock::new(at)), order)
            .await
            .unwrap()
    }

    /// Peserta `role` (akun `account`) bergabung di sesi pesanan `order` pada jam `at` (bagian aplikasi tenaga kesehatan
    /// belum ada; baris pasien = hasil masuk ruang sesi).
    async fn joins(&self, role: &str, account: Uuid, order: Uuid, at: time::OffsetDateTime) {
        sqlx::query(
            "INSERT INTO app.consultation_attendance_event \
               (id, created_at, created_by, consultation_session_id, participant_role, account_id, event_type) \
             SELECT $1, $2, $3, s.id, $4, $3, 'joined' \
               FROM app.consultation_session s WHERE s.patient_order_id = $5",
        )
        .bind(new_id())
        .bind(at)
        .bind(account)
        .bind(role)
        .bind(order)
        .execute(&self.app)
        .await
        .unwrap();
    }

    /// Pihak pertama `role` bergabung: kehadiran dicatat dan pesanan "Terkonfirmasi → Berlangsung" (pola test masuk ruang).
    async fn first_joins(&self, role: &str, account: Uuid, order: Uuid, at: time::OffsetDateTime) {
        self.joins(role, account, order, at).await;
        let v = self.version_of(order).await;
        self.advance(order, v + 1, "confirmed", "in_progress").await;
    }

    /// Notifikasi pasien untuk pesanan `order` dari kejadian US-307: (akun penerima, kode kejadian).
    async fn no_show_inbox(&self, order: Uuid) -> Vec<(Uuid, String)> {
        sqlx::query_as(
            "SELECT recipient_account_id, event_type FROM app.in_app_notification \
              WHERE target_id = $1 AND event_type IN ('refund_created', 'consultation_patient_no_show') \
              ORDER BY created_at",
        )
        .bind(order)
        .fetch_all(&self.app)
        .await
        .unwrap()
    }

    /// Harga terkunci percobaan yang dibayar pesanan `order`.
    async fn paid_lock(&self, order: Uuid) -> Uuid {
        sqlx::query_scalar(
            "SELECT a.order_price_lock_id FROM app.payment_capture c \
               JOIN app.payment_attempt a ON a.id = c.payment_attempt_id WHERE c.patient_order_id = $1",
        )
        .bind(order)
        .fetch_one(&self.app)
        .await
        .unwrap()
    }
}

/// Pesanan `order` termasuk calon job ketidakhadiran pada jam `at` (semua halaman; baca-saja).
async fn no_show_listed(w: &World, order: Uuid, at: time::OffsetDateTime) -> bool {
    let mut after = None;
    loop {
        let (due, last) = consultation_no_show_candidates(&w.app, at, after, 500)
            .await
            .unwrap();
        if due.contains(&order) {
            return true;
        }
        match last {
            Some(l) => after = Some(l),
            None => return false,
        }
    }
}

/// Teks audit pesanan `order` beserta refund-nya tidak memuat data pribadi fixture (keluhan, nama, email).
fn assert_no_personal_data(text: &str) {
    for forbidden in [
        COMPLAINT,
        "batuk",
        "Pasien Konsultasi Sintetis",
        "@example.com",
        "pasien-konsul-",
    ] {
        assert!(!text.contains(forbidden), "memuat {forbidden}: {text}");
    }
}

// trace: US-307 AC1 + AC3 (keduanya tidak bergabung = tenaga kesehatan tidak hadir), RF-04 seluruh pembayaran, AB-34
// kelompok penyebab rekanan (kewajiban klinik penaung "Terbuka"), AB-36, PRD §3.6 (system: confirmed →
// health_worker_no_show, alasan rf_04, E-09 + E-08), ADR-038 butir 5 (acuan retensi status akhir), matriks EP-10
// ("tenaga kesehatan tidak hadir, refund dibuat"). NEG (T1): satu detik sebelum batas = tanpa efek; empat job bersamaan
// dan putaran ulang = tepat satu transisi, satu refund, satu kewajiban, dan satu notifikasi; ruang sesi sesudahnya 3005
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn absent_health_worker_closes_the_session_and_refunds_the_whole_payment_exactly_once() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, slot) = w.confirmed(&p, &f, 120).await;
    let start = session_start(&w, order).await;
    let deadline = start + time::Duration::minutes(15);
    let version = w.version_of(order).await;

    // Sebelum batas PB-03: tanpa efek.
    for at in [
        start - time::Duration::minutes(1),
        deadline - time::Duration::seconds(1),
    ] {
        assert_eq!(w.no_show_at(order, at).await, NoShowOutcome::Untouched);
    }
    assert_eq!(w.version_of(order).await, version);
    assert!(w.refunds(order).await.is_empty());
    // Calon pindaian hanya sesudah sesi mulai (baca-saja).
    assert!(!no_show_listed(&w, order, start - time::Duration::seconds(1)).await);
    assert!(no_show_listed(&w, order, start).await);

    // Empat job bersamaan tepat pada batas: satu menutup, lainnya tanpa efek.
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let pool = w.app.clone();
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            close_consultation_no_show(&pool, Arc::new(FixedClock::new(deadline)), order)
                .await
                .unwrap()
        }));
    }
    let mut outcomes = Vec::new();
    for t in tasks {
        outcomes.push(t.await.unwrap());
    }
    let closed = outcomes
        .iter()
        .filter(|o| {
            **o == NoShowOutcome::HealthWorkerNoShow {
                refund_created: true,
            }
        })
        .count();
    assert_eq!(closed, 1, "{outcomes:?}");
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == NoShowOutcome::Untouched)
            .count(),
        3
    );
    // Putaran ulang sesudahnya: tanpa efek.
    assert_eq!(
        w.no_show_at(order, deadline + time::Duration::hours(1))
            .await,
        NoShowOutcome::Untouched
    );

    assert_eq!(
        w.status(order).await,
        (
            "health_worker_no_show".to_string(),
            Some("rf_04".to_string())
        )
    );
    assert_eq!(w.version_of(order).await, version + 1);
    let (actor, at): (String, time::OffsetDateTime) = sqlx::query_as(
        "SELECT actor_type, created_at FROM app.order_status_event \
          WHERE patient_order_id = $1 AND to_status = 'health_worker_no_show'",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!((actor.as_str(), at), ("system", deadline));
    // RF-04 = seluruh pembayaran (QRIS: tanpa biaya transaksi), kewajiban klinik = harga rekanan (margin oleh RS).
    let refunds = w.refunds(order).await;
    assert_eq!(refunds.len(), 1, "{refunds:?}");
    let (refund, case, group, amount) = refunds[0].clone();
    assert_eq!(
        (case.as_str(), group.as_str(), amount),
        ("rf_04", "partner_cause", PRICE)
    );
    assert_eq!(
        w.obligations(refund).await,
        [(
            w.clinic_of(&f).await,
            "partner_cause".to_string(),
            FEE,
            "open".to_string()
        )]
    );
    // Pasien diberi tahu tepat sekali (email + di dalam aplikasi lewat "refund dibuat").
    assert_eq!(
        w.no_show_inbox(order).await,
        [(p.account_id, "refund_created".to_string())]
    );
    // Sesi berakhir: kedua DEK beracuan, slot tetap tercatat dipesan sesi ini.
    let anchors = anchors_of(&w, order).await;
    assert_eq!(
        anchors.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(),
        ["consultation_chat", "consultation_clinical"]
    );
    assert!(anchors.iter().all(|a| a.1 == deadline), "{anchors:?}");
    assert_eq!(w.booked_by(slot).await, Some(order));
    // E-09 status dan E-08 refund + kewajiban, lengkap dan tanpa data pribadi.
    let events = w.events_of(order).await;
    let closed_event = action_of(&events, "patient_order_health_worker_no_show");
    audit_support::assert_event_complete(closed_event, "e_09");
    assert!(closed_event.to_string().contains("health_worker_no_show"));
    let refund_events = w.events_of(refund).await;
    audit_support::assert_events_complete(&refund_events, &["e_08"]);
    assert_eq!(
        refund_events
            .iter()
            .filter(|e| e["action_name"] == "refund_created")
            .count(),
        1
    );
    assert_no_personal_data(&format!("{events:?}{refund_events:?}"));
    // Ruang sesi tidak dapat dibuka lagi.
    let r = w.enter_room(&p, order).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
}

// trace: US-307 AC2 (tenaga kesehatan bergabung, pasien belum saat PB-02 habis), RF-03 tanpa refund, PRD §3.6 (system:
// in_progress → patient_no_show, alasan rf_03), matriks EP-10 "Perubahan status lain" (di dalam aplikasi saja).
// NEG: sebelum batas tanpa efek; tanpa refund dan tanpa kewajiban; putaran ulang tanpa notifikasi kedua
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn absent_patient_closes_the_session_without_a_refund() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 180).await;
    let start = session_start(&w, order).await;
    w.first_joins(
        "health_worker",
        f.account_id,
        order,
        start + time::Duration::minutes(2),
    )
    .await;
    let deadline = start + time::Duration::minutes(15);
    assert_eq!(
        w.no_show_at(order, deadline - time::Duration::seconds(1))
            .await,
        NoShowOutcome::Untouched
    );
    assert_eq!(w.status(order).await.0, "in_progress");

    assert_eq!(
        w.no_show_at(order, deadline).await,
        NoShowOutcome::PatientNoShow
    );
    assert_eq!(
        w.no_show_at(order, deadline + time::Duration::minutes(5))
            .await,
        NoShowOutcome::Untouched
    );
    assert_eq!(
        w.status(order).await,
        ("patient_no_show".to_string(), Some("rf_03".to_string()))
    );
    assert!(w.refunds(order).await.is_empty());
    assert_eq!(
        w.no_show_inbox(order).await,
        [(p.account_id, "consultation_patient_no_show".to_string())]
    );
    let email_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM app.job WHERE job_type = 'notification_email' AND payload ->> 'event' = \
         'consultation_patient_no_show'",
    )
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(email_jobs, 0, "di dalam aplikasi saja");
    assert_eq!(anchors_of(&w, order).await.len(), 2);
    let events = w.events_of(order).await;
    let closed = action_of(&events, "patient_order_no_show");
    audit_support::assert_event_complete(closed, "e_09");
    assert!(closed.to_string().contains("patient_no_show"));
    assert_no_personal_data(&format!("{events:?}"));
}

// trace: US-307 AC1 (pasien sudah bergabung, tenaga kesehatan belum: tetap tenaga kesehatan tidak hadir dari
// "Berlangsung" + RF-04), AC3 dengan batas yang dihitung dari konfirmasi sesudah jam mulai (ADR-038 butir 9:
// A = max(mulai, terkonfirmasi)). NEG: kedua pihak hadir = tidak pernah dinyatakan tidak hadir; sebelum akhir sesi tanpa
// efek (sesudah akhir sesi menjadi "Selesai", US-305 AC4/US-306 AC3, test `both_parties_complete_the_session_...`)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn waiting_patient_still_gets_rf_04_and_sessions_with_both_parties_are_never_marked_absent() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let g = w.health_worker("doctor", 365).await;
    let (waiting, _) = w.confirmed(&p, &f, 240).await;
    let start = session_start(&w, waiting).await;
    w.first_joins(
        "patient",
        p.account_id,
        waiting,
        start + time::Duration::minutes(1),
    )
    .await;
    assert_eq!(
        w.no_show_at(waiting, start + time::Duration::minutes(15))
            .await,
        NoShowOutcome::HealthWorkerNoShow {
            refund_created: true
        }
    );
    assert_eq!(w.status(waiting).await.0, "health_worker_no_show");
    assert_eq!(w.refunds(waiting).await.len(), 1);

    // Konfirmasi 8 menit sesudah jam mulai: batas tenaga kesehatan = konfirmasi + PB-03.
    let (late, late_start) = w
        .confirmed_before_start(
            &p,
            &g,
            far_future_minutes(66, 0),
            -time::Duration::minutes(8),
        )
        .await;
    assert_eq!(
        w.no_show_at(late, late_start + time::Duration::minutes(22))
            .await,
        NoShowOutcome::Untouched
    );
    assert_eq!(
        w.no_show_at(late, late_start + time::Duration::minutes(23))
            .await,
        NoShowOutcome::HealthWorkerNoShow {
            refund_created: true
        }
    );

    let h = w.health_worker("doctor", 365).await;
    let (both, _) = w.confirmed(&p, &h, 300).await;
    let both_start = session_start(&w, both).await;
    w.first_joins(
        "patient",
        p.account_id,
        both,
        both_start + time::Duration::minutes(1),
    )
    .await;
    w.joins(
        "health_worker",
        h.account_id,
        both,
        both_start + time::Duration::minutes(14),
    )
    .await;
    for at in [15, 29] {
        assert_eq!(
            w.no_show_at(both, both_start + time::Duration::minutes(at))
                .await,
            NoShowOutcome::Untouched
        );
    }
    assert_eq!(w.status(both).await.0, "in_progress");
    assert_eq!(
        w.no_show_at(both, both_start + time::Duration::minutes(31))
            .await,
        NoShowOutcome::Completed
    );
    assert!(w.refunds(both).await.is_empty());
}

// trace: US-307 AC1 negatif (T1: tenaga kesehatan yang bergabung tepat sebelum batas menang atas job). Bergabung yang
// sedang memegang kunci pesanan (seperti masuk ruang sesi) membuat job melewati pesanan tanpa menunggu dan tanpa efek;
// sesudah bergabung itu tersimpan, job menilai ulang dan tidak menutup sesi
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_join_just_before_the_deadline_wins_over_the_job() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 360).await;
    let start = session_start(&w, order).await;
    let deadline = start + time::Duration::minutes(15);
    w.first_joins(
        "patient",
        p.account_id,
        order,
        start + time::Duration::minutes(1),
    )
    .await;
    let version = w.version_of(order).await;

    let mut tx = hold_order_lock(&w, order).await;
    sqlx::query(
        "INSERT INTO app.consultation_attendance_event \
           (id, created_at, created_by, consultation_session_id, participant_role, account_id, event_type) \
         SELECT $1, $2, $3, s.id, 'health_worker', $3, 'joined' \
           FROM app.consultation_session s WHERE s.patient_order_id = $4",
    )
    .bind(new_id())
    .bind(deadline - time::Duration::seconds(1))
    .bind(f.account_id)
    .bind(order)
    .execute(&mut *tx)
    .await
    .unwrap();
    let r = tokio::time::timeout(
        Duration::from_secs(10),
        w.no_show_at(order, deadline + time::Duration::seconds(5)),
    )
    .await
    .expect("job menunggu kunci pesanan (harus SKIP LOCKED)");
    assert_eq!(r, NoShowOutcome::Untouched);
    tx.commit().await.unwrap();

    assert_eq!(
        w.no_show_at(order, deadline + time::Duration::seconds(6))
            .await,
        NoShowOutcome::Untouched
    );
    assert_eq!(w.version_of(order).await, version);
    assert_eq!(w.status(order).await.0, "in_progress");
    assert!(w.refunds(order).await.is_empty());
    assert!(w.no_show_inbox(order).await.is_empty());
}

// trace: US-307 gagal-tertutup (PB-02/PB-03 snapshot harga terkunci tidak ada = pesanan tidak diproses, log
// `consultation_no_show_pb_missing`, tanpa angka bawaan; ADR-038 butir 4). NEG: tanpa transisi, refund, notifikasi, atau
// event; log tanpa data pribadi
#[tokio::test]
async fn missing_attendance_parameters_leave_the_session_untouched() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 420).await;
    let start = session_start(&w, order).await;
    let lock = w.paid_lock(order).await;
    // Salinan PB-03 dihapus lewat pemilik skema (trigger penolak T dimatikan sesaat di transaksi yang sama).
    let mut tx = w.owner.begin().await.unwrap();
    sqlx::query(
        "ALTER TABLE app.order_parameter_snapshot DISABLE TRIGGER tg_order_parameter_snapshot_reject_ud",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    let deleted = sqlx::query(
        "DELETE FROM app.order_parameter_snapshot WHERE order_price_lock_id = $1 AND param_code = 'pb_03'",
    )
    .bind(lock)
    .execute(&mut *tx)
    .await
    .unwrap()
    .rows_affected();
    sqlx::query(
        "ALTER TABLE app.order_parameter_snapshot ENABLE TRIGGER tg_order_parameter_snapshot_reject_ud",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(deleted, 1);
    let version = w.version_of(order).await;
    let events_before = w.events_of(order).await.len();

    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let r = close_consultation_no_show(
        &w.app,
        Arc::new(FixedClock::new(start + time::Duration::hours(2))),
        order,
    )
    .await;
    drop(guard);

    assert!(
        matches!(
            r,
            Err(rs_backend::modules::ordering::api::OrderingError::Unavailable)
        ),
        "{r:?}"
    );
    assert_eq!(w.version_of(order).await, version);
    assert_eq!(w.status(order).await.0, "confirmed");
    assert!(w.refunds(order).await.is_empty());
    assert!(w.no_show_inbox(order).await.is_empty());
    assert_eq!(w.events_of(order).await.len(), events_before);
    let logs = app.text();
    let line = logs
        .lines()
        .find(|l| l.contains("\"consultation_no_show_pb_missing\""))
        .unwrap_or_else(|| panic!("log tidak ada: {logs}"));
    assert!(line.contains(&order.hyphenated().to_string()), "{line}");
    assert_no_personal_data(&logs);
}

// trace: US-307 (log job hanya ID, status, dan kode alasan; tanpa data pribadi), KEPUTUSAN-131 (jam aplikasi)
#[tokio::test]
async fn the_no_show_log_carries_ids_and_codes_only() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 480).await;
    let start = session_start(&w, order).await;
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let r = close_consultation_no_show(
        &w.app,
        Arc::new(FixedClock::new(start + time::Duration::minutes(20))),
        order,
    )
    .await
    .unwrap();
    drop(guard);
    assert_eq!(
        r,
        NoShowOutcome::HealthWorkerNoShow {
            refund_created: true
        }
    );
    let logs = app.text();
    let line = logs
        .lines()
        .find(|l| l.contains("\"consultation_no_show_closed\""))
        .unwrap_or_else(|| panic!("log tidak ada: {logs}"));
    assert!(line.contains("health_worker_no_show"), "{line}");
    assert_no_personal_data(&format!("{logs}{}", sec.text()));
}

// trace: US-307 NEG (hanya Terkonfirmasi/Berlangsung yang dinilai): pesanan "Dibatalkan pasien" sesudah bayar (RF-01) dan
// "Kedaluwarsa" tanpa bayar tidak pernah disentuh job, juga jauh sesudah batasnya; refund RF-01 tidak bertambah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_and_expired_orders_are_never_marked_absent() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let g = w.health_worker("doctor", 365).await;
    let start_minutes = 4 * 24 * 60;
    let (cancelled, _) = w.confirmed(&p, &f, start_minutes).await;
    let r = w.cancel_paid(&p, cancelled, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let slot = w.slot(g.health_worker_id, start_minutes).await;
    let expired = order_of(&w.book(&p, g.health_worker_id, slot).await);
    w.elapse_hold(expired).await;
    match expire_unpaid_registration(&w.app, &SystemClock, expired)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    for order in [cancelled, expired] {
        let before = (w.status(order).await, w.version_of(order).await);
        let refunds = w.refunds(order).await;
        let inbox = w.no_show_inbox(order).await;
        let start = session_start(&w, order).await;
        for at in [16, 60, 24 * 60] {
            assert_eq!(
                w.no_show_at(order, start + time::Duration::minutes(at))
                    .await,
                NoShowOutcome::Untouched
            );
        }
        assert_eq!((w.status(order).await, w.version_of(order).await), before);
        assert_eq!(w.refunds(order).await, refunds);
        assert_eq!(w.no_show_inbox(order).await, inbox);
    }
    assert_eq!(w.refunds(cancelled).await.len(), 1);
    assert_eq!(w.refunds(cancelled).await[0].1, "rf_01");
}

// ---------------------------------------------------------------- US-305 AC4 / US-306 AC3: sesi "Selesai"

/// Akhir jadwal sesi pesanan `order`.
async fn session_end(w: &World, order: Uuid) -> time::OffsetDateTime {
    sqlx::query_scalar(
        "SELECT scheduled_end_at FROM app.consultation_session WHERE patient_order_id = $1",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap()
}

/// Semua notifikasi di dalam aplikasi untuk pesanan `order`.
async fn inbox_count(w: &World, order: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM app.in_app_notification WHERE target_id = $1")
        .bind(order)
        .fetch_one(&w.app)
        .await
        .unwrap()
}

/// Pesanan konsultasi Berlangsung yang kedua pihaknya bergabung (pasien lebih dulu, menit 1; tenaga kesehatan menit 3).
async fn running_with_both(w: &World, p: &Patient, f: &Fixture, start_minutes: i32) -> Uuid {
    let (order, _) = w.confirmed(p, f, start_minutes).await;
    let start = session_start(w, order).await;
    w.first_joins(
        "patient",
        p.account_id,
        order,
        start + time::Duration::minutes(1),
    )
    .await;
    w.joins(
        "health_worker",
        f.account_id,
        order,
        start + time::Duration::minutes(3),
    )
    .await;
    order
}

// trace: US-305 AC4, US-306 AC3 (durasi habis + kedua pihak pernah bergabung = "Selesai"), PRD §3.6 (system:
// in_progress → completed, tanpa refund; seed 20261224610000), E-09 `patient_order_completed` alasan `duration_elapsed`,
// ADR-038 butir 5 (acuan retensi status akhir `completed`). NEG (T1): satu detik sebelum akhir = tanpa efek; empat job
// bersamaan dan putaran ulang = tepat satu transisi; tanpa refund dan tanpa notifikasi; ruang
// sesi sesudahnya 3005; sesudah "Selesai" pesanan keluar dari pindaian (batas pindaian pesanan terbuka)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_parties_complete_the_session_at_its_end_exactly_once() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let order = running_with_both(&w, &p, &f, 540).await;
    let end = session_end(&w, order).await;
    let version = w.version_of(order).await;
    let inbox_before = inbox_count(&w, order).await;
    let events_before = w.events_of(order).await.len();

    // Sebelum akhir: tanpa efek (sesi yang sedang berjalan tetap calon pindaian, dinilai ulang tiap putaran).
    let before = end - time::Duration::seconds(1);
    assert_eq!(w.no_show_at(order, before).await, NoShowOutcome::Untouched);
    assert_eq!(w.version_of(order).await, version);
    assert_eq!(w.status(order).await.0, "in_progress");
    assert!(no_show_listed(&w, order, end).await);

    // Empat job bersamaan tepat pada akhir sesi: satu menyelesaikan, lainnya tanpa efek.
    let barrier = Arc::new(tokio::sync::Barrier::new(4));
    let mut tasks = Vec::new();
    for _ in 0..4 {
        let pool = w.app.clone();
        let barrier = Arc::clone(&barrier);
        tasks.push(tokio::spawn(async move {
            barrier.wait().await;
            close_consultation_no_show(&pool, Arc::new(FixedClock::new(end)), order)
                .await
                .unwrap()
        }));
    }
    let mut outcomes = Vec::new();
    for t in tasks {
        outcomes.push(t.await.unwrap());
    }
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == NoShowOutcome::Completed)
            .count(),
        1,
        "{outcomes:?}"
    );
    assert_eq!(
        outcomes
            .iter()
            .filter(|o| **o == NoShowOutcome::Untouched)
            .count(),
        3
    );
    // Putaran ulang jauh sesudahnya: tanpa efek.
    assert_eq!(
        w.no_show_at(order, end + time::Duration::days(1)).await,
        NoShowOutcome::Untouched
    );

    assert_eq!(
        w.status(order).await,
        (
            "completed".to_string(),
            Some("duration_elapsed".to_string())
        )
    );
    assert_eq!(w.version_of(order).await, version + 1);
    let (actor, from, at): (String, String, time::OffsetDateTime) = sqlx::query_as(
        "SELECT actor_type, from_status, created_at FROM app.order_status_event \
          WHERE patient_order_id = $1 AND to_status = 'completed'",
    )
    .bind(order)
    .fetch_one(&w.app)
    .await
    .unwrap();
    assert_eq!(
        (actor.as_str(), from.as_str(), at),
        ("system", "in_progress", end)
    );
    // Tanpa refund dan tanpa notifikasi.
    assert!(w.refunds(order).await.is_empty());
    assert_eq!(inbox_count(&w, order).await, inbox_before);
    // Kedua DEK beracuan pada akhir sesi.
    let anchors = anchors_of(&w, order).await;
    assert_eq!(
        anchors.iter().map(|a| a.0.as_str()).collect::<Vec<_>>(),
        ["consultation_chat", "consultation_clinical"]
    );
    assert!(anchors.iter().all(|a| a.1 == end), "{anchors:?}");
    // Satu E-09 baru, lengkap dan tanpa data pribadi.
    let events = w.events_of(order).await;
    assert_eq!(events.len(), events_before + 1);
    let completed = action_of(&events, "patient_order_completed");
    audit_support::assert_event_complete(completed, "e_09");
    assert!(completed.to_string().contains("completed"));
    assert_eq!(
        events
            .iter()
            .filter(|e| e["action_name"] == "patient_order_completed")
            .count(),
        1
    );
    assert_no_personal_data(&format!("{events:?}"));
    // Ruang sesi tidak dapat dibuka lagi, dan pesanan tidak lagi dipindai.
    let r = w.enter_room(&p, order).await;
    assert_eq!((r.status, rc(&r).as_str()), (409, "3005"), "{}", r.body);
    assert!(!no_show_listed(&w, order, end + time::Duration::days(1)).await);
}

// trace: US-305 AC4, US-306 AC3 NEG ("Selesai" hanya bila kedua pihak pernah bergabung; selain itu berlaku US-307):
// hanya tenaga kesehatan yang bergabung = "Pasien tidak hadir" (RF-03), hanya pasien = "Tenaga kesehatan tidak hadir"
// (RF-04), keduanya tidak = "Tenaga kesehatan tidak hadir"; tidak satu pun menjadi "Selesai", juga jauh sesudah akhir
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_where_a_party_never_joined_is_never_completed() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let g = w.health_worker("doctor", 365).await;
    let h = w.health_worker("doctor", 365).await;

    let (hw_only, _) = w.confirmed(&p, &f, 600).await;
    let start = session_start(&w, hw_only).await;
    w.first_joins(
        "health_worker",
        f.account_id,
        hw_only,
        start + time::Duration::minutes(1),
    )
    .await;
    let (patient_only, _) = w.confirmed(&p, &g, 600).await;
    let start = session_start(&w, patient_only).await;
    w.first_joins(
        "patient",
        p.account_id,
        patient_only,
        start + time::Duration::minutes(1),
    )
    .await;
    let (nobody, _) = w.confirmed(&p, &h, 600).await;

    for (order, expected, status) in [
        (hw_only, NoShowOutcome::PatientNoShow, "patient_no_show"),
        (
            patient_only,
            NoShowOutcome::HealthWorkerNoShow {
                refund_created: true,
            },
            "health_worker_no_show",
        ),
        (
            nobody,
            NoShowOutcome::HealthWorkerNoShow {
                refund_created: true,
            },
            "health_worker_no_show",
        ),
    ] {
        let end = session_end(&w, order).await;
        assert_eq!(w.no_show_at(order, end).await, expected, "{status}");
        assert_eq!(
            w.no_show_at(order, end + time::Duration::days(1)).await,
            NoShowOutcome::Untouched
        );
        assert_eq!(w.status(order).await.0, status);
        let completed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM app.order_status_event WHERE patient_order_id = $1 AND to_status = 'completed'",
        )
        .bind(order)
        .fetch_one(&w.app)
        .await
        .unwrap();
        assert_eq!(completed, 0, "{status}");
        assert!(
            !action_names(&w.events_of(order).await)
                .contains(&"patient_order_completed".to_string())
        );
    }
}

fn action_names(events: &[Value]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| e["action_name"].as_str().map(str::to_string))
        .collect()
}

// trace: US-305 AC4 / US-306 AC3 NEG (hanya "Berlangsung" yang dapat menjadi "Selesai", PRD §3.6): pesanan "Dibatalkan
// pasien" sesudah bayar dan "Kedaluwarsa" tanpa bayar yang tercatat dihadiri kedua pihak tidak pernah disentuh job, juga
// jauh sesudah akhir sesi; refund RF-01 tidak bertambah
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelled_and_expired_orders_are_never_completed() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let g = w.health_worker("doctor", 365).await;
    let start_minutes = 5 * 24 * 60;
    let (cancelled, _) = w.confirmed(&p, &f, start_minutes).await;
    let r = w.cancel_paid(&p, cancelled, json!(PRICE)).await;
    assert_eq!((r.status, rc(&r).as_str()), (200, "0000"), "{}", r.body);
    let slot = w.slot(g.health_worker_id, start_minutes).await;
    let expired = order_of(&w.book(&p, g.health_worker_id, slot).await);
    w.elapse_hold(expired).await;
    match expire_unpaid_registration(&w.app, &SystemClock, expired)
        .await
        .unwrap()
    {
        UnpaidExpiry::Expired { .. } => {}
        other => panic!("kedaluwarsa: {other:?}"),
    }
    for (order, hw) in [(cancelled, f.account_id), (expired, g.account_id)] {
        let start = session_start(&w, order).await;
        // Baris kehadiran kedua pihak (data tidak konsisten yang disengaja): status tetap penentu.
        w.joins(
            "patient",
            p.account_id,
            order,
            start + time::Duration::minutes(1),
        )
        .await;
        w.joins(
            "health_worker",
            hw,
            order,
            start + time::Duration::minutes(2),
        )
        .await;
        let before = (w.status(order).await, w.version_of(order).await);
        let refunds = w.refunds(order).await;
        let end = session_end(&w, order).await;
        for at in [end, end + time::Duration::days(1)] {
            assert_eq!(w.no_show_at(order, at).await, NoShowOutcome::Untouched);
        }
        assert!(!no_show_listed(&w, order, end).await);
        assert_eq!((w.status(order).await, w.version_of(order).await), before);
        assert_eq!(w.refunds(order).await, refunds);
    }
    assert_eq!(w.refunds(cancelled).await.len(), 1);
}

// trace: US-305 AC4 / US-306 AC3 (log job "Selesai" hanya ID, status, dan kode; tanpa data pribadi), KEPUTUSAN-131 (jam
// aplikasi)
#[tokio::test]
async fn the_completion_log_carries_ids_and_codes_only() {
    use observability::LogLevel;
    use observability::log::{Component, JsonLogLayer, LogSink, MemorySink, set_default_for_test};
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let order = running_with_both(&w, &p, &f, 660).await;
    let end = session_end(&w, order).await;
    let app = MemorySink::default();
    let sec = MemorySink::default();
    let layer = JsonLogLayer::new(Component::Worker, LogLevel::Info, Arc::new(SystemClock))
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
    let guard = set_default_for_test(layer);
    let r = close_consultation_no_show(&w.app, Arc::new(FixedClock::new(end)), order)
        .await
        .unwrap();
    drop(guard);
    assert_eq!(r, NoShowOutcome::Completed);
    let logs = app.text();
    let line = logs
        .lines()
        .find(|l| l.contains("\"consultation_no_show_closed\""))
        .unwrap_or_else(|| panic!("log tidak ada: {logs}"));
    assert!(line.contains("\"completed\""), "{line}");
    assert!(line.contains(&order.hyphenated().to_string()), "{line}");
    assert_no_personal_data(&format!("{logs}{}", sec.text()));
}

// trace: US-307 AC1 NEG (T1, review keamanan M2ai BLOKIR: kehadiran = bergabung pertama sebelum batas, PRD "belum
// bergabung saat batas habis"): tenaga kesehatan bergabung batas+1 dtk (baris tersimpan sebelum job), job batas+5 dtk =
// "Tenaga kesehatan tidak hadir" + refund RF-04; bukan "Selesai" walau kedua pihak tercatat bergabung
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_health_worker_joining_after_the_deadline_is_still_absent() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 720).await;
    let start = session_start(&w, order).await;
    let deadline = start + time::Duration::minutes(15);
    w.first_joins(
        "patient",
        p.account_id,
        order,
        start + time::Duration::minutes(1),
    )
    .await;
    w.joins(
        "health_worker",
        f.account_id,
        order,
        deadline + time::Duration::seconds(1),
    )
    .await;
    assert_eq!(
        w.no_show_at(order, deadline + time::Duration::seconds(5))
            .await,
        NoShowOutcome::HealthWorkerNoShow {
            refund_created: true
        }
    );
    assert_eq!(
        w.status(order).await,
        (
            "health_worker_no_show".to_string(),
            Some("rf_04".to_string())
        )
    );
    assert_eq!(w.refunds(order).await.len(), 1);
    let end = session_end(&w, order).await;
    assert_eq!(w.no_show_at(order, end).await, NoShowOutcome::Untouched);
}

// trace: US-307 AC2 NEG (cermin AC1): tenaga kesehatan hadir, pasien bergabung sesudah PB-02 (baris tersimpan sebelum
// job) = "Pasien tidak hadir" tanpa refund; bukan "Selesai" sesudah akhir sesi
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_patient_joining_after_the_deadline_is_still_absent() {
    let w = world(Some(LIMITS)).await;
    let p = w.patient().await;
    let f = w.health_worker("doctor", 365).await;
    let (order, _) = w.confirmed(&p, &f, 780).await;
    let start = session_start(&w, order).await;
    let deadline = start + time::Duration::minutes(15);
    w.first_joins(
        "health_worker",
        f.account_id,
        order,
        start + time::Duration::minutes(1),
    )
    .await;
    w.joins(
        "patient",
        p.account_id,
        order,
        deadline + time::Duration::seconds(1),
    )
    .await;
    assert_eq!(
        w.no_show_at(order, deadline + time::Duration::seconds(5))
            .await,
        NoShowOutcome::PatientNoShow
    );
    assert_eq!(
        w.status(order).await,
        ("patient_no_show".to_string(), Some("rf_03".to_string()))
    );
    assert!(w.refunds(order).await.is_empty());
}
