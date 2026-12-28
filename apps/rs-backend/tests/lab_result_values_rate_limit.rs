//! TD-1680 (T1; ADR-013 kunci data, ADR-018 berkas klinis): endpoint nilai satu versi hasil lab
//! (`GET /patient/v1/lab-result-versions/{version_id}`, TD-1100) membuka DEK wadah `lab_result` pada setiap permintaan,
//! sehingga dibatasi per akun pasien. Proses `api` lengkap (router produksi) terhadap PostgreSQL 18 sekali pakai
//! (`scripts/db-ephemeral.sh`, role runtime `rs_api`); object storage tidak dipakai.
//!
//! Negatif (aturan-kerja §1 T1): permintaan di atas anggaran dijawab `429` `1006` tanpa membuka DEK (penghitung
//! `open_data_key` keyring test tidak bertambah) dan tanpa menyentuh database; akun lain tidak ikut dibatasi. Keyring
//! test selalu gagal seperti OpenBao tidak terjangkau (`503`), jadi setiap permintaan yang lolos batas terbukti mencoba
//! membuka DEK.
//!
//! Isolasi (DB dipakai bersama secara paralel): data sintetis unik per test, tanpa hitungan global.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)] // berkas test

mod common;
mod files;

use authz::DenialSink;
use common::{PASIEN_AUD, PASIEN_ISS, TestKeys, token};
use crypto::{
    Container, CryptoError, DataKey, DataKeyFuture, DataKeyRecord, DataKeyring, NewDataKey,
};
use foundation::{Clock, SystemClock, Uuid, new_id};
use rs_backend::app::{AppServices, AppState, build_router};
use rs_backend::rate_limit::RateBudget;
use sqlx::PgPool;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpListener;

/// Anggaran kecil per akun untuk test (bawaan production `LAB_RESULT_VALUES_BUDGET`).
const PER_ACCOUNT: u32 = 3;

/// Keyring yang menghitung percobaan membuka DEK dan selalu gagal seperti OpenBao tidak terjangkau.
#[derive(Default)]
struct CountingKeyring {
    opens: AtomicUsize,
}

impl DataKeyring for CountingKeyring {
    fn create_data_key(&self, _container: Container) -> DataKeyFuture<'_, (NewDataKey, DataKey)> {
        Box::pin(async { Err(CryptoError::KmsUnavailable) })
    }

    fn open_data_key<'a>(
        &'a self,
        _record: &'a DataKeyRecord,
        _expected: Container,
    ) -> DataKeyFuture<'a, DataKey> {
        self.opens.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err(CryptoError::KmsUnavailable) })
    }
}

struct World {
    addr: SocketAddr,
    keys: TestKeys,
    app: PgPool,
    kms: Arc<CountingKeyring>,
}

fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    crypto::fill_random(&mut b).unwrap();
    b.iter().map(|x| format!("{x:02x}")).collect()
}

async fn world() -> World {
    let app = files::app_pool().await;
    let keys = TestKeys::generate();
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let storage = Arc::new(common::unused_file_storage());
    let kms = Arc::new(CountingKeyring::default());
    let state = AppState::new(
        common::TYPE_BASE,
        Vec::new(),
        AppServices {
            pool: app.clone(),
            clock,
            files: Arc::clone(&storage),
            identity: common::unused_identity_services(app.clone(), storage),
            public_content_limit: common::roomy_limiter(),
            public_image_limit: common::roomy_limiter(),
            consent_text_limit: common::roomy_limiter(),
            corporate_hr: common::corporate_hr(common::unreachable_pool()),
        },
    )
    .with_lab_results(Arc::clone(&kms) as Arc<dyn DataKeyring>)
    .with_lab_result_values_budget(RateBudget {
        per_source: PER_ACCOUNT,
        global: 1_000,
    });
    let auth = common::auth_state(&keys, Arc::new(SystemClock));
    let directory = common::account_directory(app.clone());
    let denials = DenialSink::start(64, 1, None).unwrap();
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
        addr,
        keys,
        app,
        kms,
    }
}

impl World {
    /// Pasien aktif baru; mengembalikan `(patient_id, care_recipient_id pemilik akun, sub)`.
    async fn patient(&self) -> (Uuid, Uuid, String) {
        let (account, patient, recipient) = (new_id(), new_id(), new_id());
        let sub = format!("pasien-laju-hasil-{}", random_hex(8));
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
            "INSERT INTO app.care_recipient (id, patient_id, is_account_owner, full_name, birth_date, sex) \
             VALUES ($1, $2, true, 'Pemilik Laju Sintetis', DATE '1990-01-01', 'female')",
        )
        .bind(recipient)
        .bind(patient)
        .execute(&self.app)
        .await
        .unwrap();
        (patient, recipient, sub)
    }

    /// Pendaftaran lab pasien dengan satu hasil versi 1 bernilai terstruktur (amplop sintetis; DEK tidak pernah
    /// benar-benar dibuka karena keyring test gagal). Mengembalikan ID versi.
    async fn version_with_values(&self, patient: Uuid, recipient: Uuid) -> Uuid {
        let partner = new_id();
        sqlx::query(
            "INSERT INTO app.partner (id, legal_name, display_name, partner_type, address_line, province_name, city_name, \
                                      time_zone, system_source, lifecycle_status, integration_status, \
                                      integration_status_changed_at) \
             VALUES ($1, $2, $2, 'lab', 'Jl. Contoh No. 9', 'DKI Jakarta', 'Jakarta Selatan', 'Asia/Jakarta', \
                     'own_system', 'active', 'active', now())",
        )
        .bind(partner)
        .bind(format!("Lab Laju Sintetis {}", random_hex(4)))
        .execute(&self.app)
        .await
        .unwrap();
        let order = new_id();
        sqlx::query(
            "INSERT INTO app.patient_order (id, order_number, order_kind, patient_id, care_recipient_id, partner_id, \
                                            client_request_id) \
             VALUES ($1, $2, 'lab_registration', $3, $4, $5, $6)",
        )
        .bind(order)
        .bind(format!("RS-060402-{}", random_hex(3).to_uppercase()))
        .bind(patient)
        .bind(recipient)
        .bind(partner)
        .bind(new_id())
        .execute(&self.app)
        .await
        .unwrap();
        let (result, data_key, version) = (new_id(), new_id(), new_id());
        sqlx::query(
            "INSERT INTO app.data_key (id, container_type, container_id, wrapped_dek, kek_ref) \
             VALUES ($1, 'lab_result', $2, '\\x0102', 'openbao-transit:transit:rs-dek-kek:v1')",
        )
        .bind(data_key)
        .bind(result)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.lab_result (id, patient_order_id, order_kind, partner_id, external_result_id, data_key_id) \
             VALUES ($1, $2, 'lab_registration', $3, $4, $5)",
        )
        .bind(result)
        .bind(order)
        .bind(partner)
        .bind(format!("laju-{}", random_hex(4)))
        .bind(data_key)
        .execute(&self.app)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO app.lab_result_version (id, lab_result_id, version, payload_enc, payload_schema_version) \
             VALUES ($1, $2, 1, $3, 1)",
        )
        .bind(version)
        .bind(result)
        .bind([vec![1u8], vec![0u8; 40]].concat())
        .execute(&self.app)
        .await
        .unwrap();
        version
    }

    async fn values(&self, sub: &str, version: Uuid) -> common::Resp {
        let bearer = token(&self.keys.pasien, PASIEN_ISS, PASIEN_AUD, sub);
        common::request(
            self.addr,
            "GET",
            &format!("/patient/v1/lab-result-versions/{version}"),
            &[&format!("Authorization: Bearer {bearer}")],
        )
        .await
    }

    fn opens(&self) -> usize {
        self.kms.opens.load(Ordering::SeqCst)
    }
}

fn rc(r: &common::Resp) -> String {
    r.json()["metadata"]["rc"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

// trace: TD-1680 (batas laju nilai hasil lab per akun; di atas anggaran 429 1006 tanpa membuka DEK; akun lain tidak
// terpengaruh)
#[tokio::test]
async fn opening_lab_values_beyond_the_budget_is_refused_without_opening_the_key() {
    let w = world().await;
    let (patient, recipient, sub) = w.patient().await;
    let version = w.version_with_values(patient, recipient).await;

    // Di dalam anggaran: setiap permintaan sampai ke DEK (keyring gagal = 503 9003).
    for n in 1..=PER_ACCOUNT {
        let r = w.values(&sub, version).await;
        assert_eq!(r.status, 503, "{}", r.body);
        assert_eq!(rc(&r), "9003");
        assert_eq!(w.opens(), usize::try_from(n).unwrap());
    }

    // Di atas anggaran: 429 1006, DEK tidak dibuka, tanpa cache.
    for _ in 0..2 {
        let r = w.values(&sub, version).await;
        assert_eq!(r.status, 429, "{}", r.body);
        assert_eq!(rc(&r), "1006");
        assert_eq!(r.header("cache-control"), Some("no-store"));
        common::assert_envelope("GET", "/patient/v1/lab-result-versions/{version_id}", &r);
        assert_eq!(w.opens(), usize::try_from(PER_ACCOUNT).unwrap());
    }

    // Versi yang tidak ada juga 1006, bukan 404: batas diperiksa sebelum database.
    let r = w.values(&sub, new_id()).await;
    assert_eq!(rc(&r), "1006");

    // Akun lain punya anggaran sendiri.
    let (other_patient, other_recipient, other_sub) = w.patient().await;
    let other_version = w.version_with_values(other_patient, other_recipient).await;
    let r = w.values(&other_sub, other_version).await;
    assert_eq!(r.status, 503, "{}", r.body);
    assert_eq!(w.opens(), usize::try_from(PER_ACCOUNT).unwrap() + 1);
}
