//! Konfigurasi proses `api` (KEPUTUSAN-132): struct bertipe, gagal cepat, tanpa membaca env langsung.

use crate::http_support::TrustedProxies;
use crate::modules::content_support::api::ComplaintLimits;
use crate::modules::corporate::api::{
    BankAccount, BankAccountError, CancelUrl, CorporateBilling, DEFAULT_PAYMENT_TERM_DAYS,
    InvitationConfigError, InvitationLinkUrl, InvitationSettings, InvitationSupportContact,
    InvitationWorkerSettings, MAX_PAYMENT_TERM_DAYS, RecoveryTimings, SendAfter,
};
use crate::modules::identity::api::{
    ExpirySettings, IdpWorkerConfig, KeycloakEventConfig, RateLimitSettings,
};
use crate::modules::ordering::api::ConsultationBookingLimits;
use crate::modules::platform::api::{
    DEFAULT_PDF_INSPECT_TIMEOUT_SECONDS, FileStorageConfig, QpdfConfig,
};
use crate::rate_limit::RateBudget;
use foundation::Sensitive;
use observability::{BaseConfig, ConfigError, ConfigErrorKind, EnvSource};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Awalan URI `type` RFC 9457 bila `PROBLEM_TYPE_BASE` tidak diisi. Domain dokumentasi jenis masalah
/// `[TIDAK DIKETAHUI]` (docs/05-response-codes.md §4.7); TLD `.invalid` dicadangkan RFC 2606 sehingga
/// tidak pernah menunjuk situs nyata.
pub const DEFAULT_PROBLEM_TYPE_BASE: &str = "https://problems.ruang-sehat.invalid";

/// Konfigurasi `rs-backend api`.
#[derive(Debug)]
pub struct ApiConfig {
    /// `LOG_LEVEL` dan `HTTP_BIND`.
    pub base: BaseConfig,
    /// `DEPLOY_ENV` (`local`|`staging`|`production`), diurai sekali (KEPUTUSAN-998). Keempat pemeriksaan production
    /// di [`ApiConfig::load`], kesiapan teks persetujuan, dan lingkungan object storage
    /// ([`deploy_env_to_deployment`]) memakai nilai ini. Nilai tidak dikenal = start gagal.
    pub deploy_env: DeployEnv,
    /// `PROBLEM_TYPE_BASE`: awalan URI `type` pada respons galat.
    pub problem_type_base: String,
    /// `API_DATABASE_URL`: login `rs_api` (anggota `rs_app`) ke `ruang_sehat` (rahasia, F1-T92).
    pub database_url: Sensitive<String>,
    /// `API_DATABASE_MAX_CONNECTIONS` (bawaan 20 = skema fisik §10.3, 1..=100).
    pub database_max_connections: PoolSize,
    /// `API_VALKEY_URL`: Valkey aplikasi untuk cache akun dan pencabutan sesi (F1-T33; rahasia). Bila Valkey
    /// tidak tersedia, resolver memakai PostgreSQL (RT-18).
    pub valkey_url: Sensitive<String>,
    /// `API_VALKEY_OP_TIMEOUT_MS` (bawaan `valkey::DEFAULT_OP_TIMEOUT_MS`).
    pub valkey_op_timeout_ms: u64,
    /// Validasi token realm `admin` untuk endpoint backoffice (ADR-011 butir 3 dan 8).
    pub admin_realm: RealmAuthConfig,
    /// Validasi token realm `pasien` untuk endpoint `/patient/v1` (F1-T61, ADR-011 butir 3 dan 8).
    pub patient_realm: RealmAuthConfig,
    /// Validasi token realm `korporat` untuk endpoint `/v1/corporate` (F1-T100, ADR-027 butir 2 dan 3, ADR-011
    /// butir 8). Realm Keycloak korporat sebagai kode dibuat F1-T85.
    pub corporate_realm: RealmAuthConfig,
    /// Validasi token realm `nakes` untuk endpoint `/practitioner/v1` (US-202 B2, ADR-011 butir 3 dan 8; realm sebagai
    /// kode KEPUTUSAN-1741, audience klien `rs-nakes-mobile`).
    pub health_worker_realm: RealmAuthConfig,
    /// Validasi token realm `integrasi` untuk Partner Integration API `/partner/v1` (US-1401, ADR-014 butir 3):
    /// `AUTH_INTEGRATION_ISSUER`, `AUTH_INTEGRATION_JWKS_URL`, `AUTH_INTEGRATION_AUDIENCE`, ketiganya atau tidak sama
    /// sekali (sebagian = start gagal). Tidak diisi = API rekanan tidak diaktifkan: semua rute `/partner/v1/` dijawab
    /// `404` `3001`. Realm Keycloak `integrasi` sebagai kode belum dibuat (task terpisah).
    pub integration_realm: Option<RealmAuthConfig>,
    /// Anggaran batas laju Partner Integration API per menit (ADR-014 butir 7): `PARTNER_API_RATE_PER_CLIENT_PER_MINUTE`
    /// (bawaan 120, per rekanan) dan `PARTNER_API_RATE_GLOBAL_PER_MINUTE` (bawaan 1200, seluruh rekanan). Angka teknis
    /// awal; volume rekanan `[TIDAK DIKETAHUI]`.
    pub partner_api_rate: RateBudget,
    /// Kunci data identitas (F1-T61, KEPUTUSAN-293): OpenBao Transit untuk DEK dan kunci blind index NIK
    /// dari OpenBao KV yang dimuat saat start (gagal cepat).
    pub identity_keys: IdentityKeysConfig,
    /// Object storage untuk berkas (F1-T29; gambar konten F1-T93).
    pub files: FileStorageConfig,
    /// Pemeriksa PDF qpdf (F1-T102, KEPUTUSAN-86): `PDF_INSPECTOR_QPDF_PATH` (path biner `qpdf`; kosong atau tidak
    /// diisi = PDF belum didukung, slot unggah PDF ditolak `415`) dan `PDF_INSPECTOR_TIMEOUT_SECONDS` (bawaan
    /// 10, 1..=60), `PDF_INSPECTOR_TEMP_DIR` (direktori khusus berkas sementara, dibuat 0700 saat start; bawaan
    /// `<tmp>/rs-pdf-inspect`).
    pub pdf_inspector: Option<QpdfConfig>,
    /// Anggaran batas laju endpoint publik per menit (F1-T94): `PUBLIC_RATE_LIMIT_PER_SOURCE_PER_MINUTE`
    /// (bawaan 300) dan `PUBLIC_RATE_LIMIT_GLOBAL_PER_MINUTE` (bawaan 3000). Angka bawaan adalah usulan
    /// teknis; lalu lintas situs yang diharapkan `[TIDAK DIKETAHUI]`. Berlaku terpisah untuk konten, gambar, dan teks
    /// persetujuan pendaftaran (F1-T49).
    pub public_rate: RateBudget,
    /// Batas penggunaan tiket keluhan (US-1103, KEPUTUSAN-568): `COMPLAINT_TICKETS_PER_DAY` (bawaan 5),
    /// `COMPLAINT_REPLIES_PER_DAY` (30), `COMPLAINT_OPEN_TICKETS_PER_PATIENT` (10), `COMPLAINT_MESSAGES_PER_TICKET`
    /// (200); semua 1..=10000. NILAI SEMENTARA, menunggu konfirmasi user (PRD tidak menetapkan angkanya).
    pub complaint_limits: ComplaintLimits,
    /// `COMPLAINT_PARTNER_FORWARDING_ENABLED` (bawaan `false`, KEPUTUSAN-567, TD-94): endpoint penerusan tiket ke
    /// rekanan. Di `DEPLOY_ENV=production` nilai `true` menggagalkan start sampai tabel partner dan FK ada.
    pub complaint_partner_forwarding: bool,
    /// Pemesanan sesi konsultasi (US-304, ADR-038 butir 9 dan 13, KEPUTUSAN-2293): `None` = sakelar
    /// `CONSULTATION_BOOKING_ENABLED` mati (bawaan; pemesanan `3213`). Menyala = keenam nilai batas
    /// `CONSULTATION_BOOKING_*` wajib tanpa nilai bawaan (Q6 `[TIDAK DIKETAHUI]`). Di `DEPLOY_ENV=production` sakelar
    /// menyala menggagalkan start sampai mesin refund ada dan nilai Q6 dikonfirmasi pemilik.
    pub consultation_booking: Option<ConsultationBookingLimits>,
    /// `CORPORATE_RECOVERY_ENABLED` (bawaan `false`, KEPUTUSAN-914): pengajuan pemulihan akses HR baru dan eksekusinya.
    /// Di `DEPLOY_ENV=production` nilai `true` menggagalkan start sampai penyusun email pemberitahuan dan pelaksana reset
    /// (A32-T14) ada (TD-242).
    pub corporate_recovery_enabled: bool,
    /// Nilai waktu pemulihan (KEPUTUSAN-916, `[USER]` KEPUTUSAN-920): `CORPORATE_RECOVERY_WAITING_HOURS` (≥ 24),
    /// `CORPORATE_RECOVERY_PEER_WINDOW_HOURS` (≥ 48), `CORPORATE_RECOVERY_OFFICE_PHONE_BLOCK_DAYS` (≥ 30),
    /// `CORPORATE_RECOVERY_RECENT_RECOVERY_BLOCK_DAYS` (≥ 7), `CORPORATE_RECOVERY_EXPIRY_DAYS` (≥ 7, dan ≥ masa
    /// tunggu + 1 hari, KEPUTUSAN-938). Nilai di bawah batas bawah menggagalkan start.
    pub corporate_recovery_timings: RecoveryTimings,
    /// Batas laju pendaftaran pasien dan kirim ulang verifikasi, terdistribusi di Valkey (F1-T50, review S2):
    /// `PATIENT_REGISTRATION_RATE_*`.
    pub patient_rate: RateLimitSettings,
    /// `TRUSTED_PROXY_CIDRS` (KEPUTUSAN-400, TD-22): alamat atau CIDR proxy tepercaya dipisah koma (alamat Caddy di
    /// depan API, `/32`). Tidak diisi = tidak ada proxy tepercaya (alamat klien = peer TCP); di
    /// `DEPLOY_ENV=production` wajib diisi (KEPUTUSAN-403). Diisi tetapi kosong
    /// atau tidak valid (prefiks 0, bit host, nama host, port, zona, lebih dari 64 entri) = start gagal tanpa
    /// mencetak nilainya.
    pub trusted_proxies: TrustedProxies,
    /// `API_AUDIT_READER_DATABASE_URL`: login `rs_audit_reader_login` ke `ruang_sehat_audit` (hanya `SELECT`;
    /// rahasia, US-1502, ADR-009 butir 8, skema fisik §3.2 (b)). Tidak diisi = endpoint Audit Log menjawab `503`
    /// (gagal tertutup); di `DEPLOY_ENV=production` wajib diisi. Diisi tetapi kosong = start gagal.
    pub audit_reader_database_url: Option<Sensitive<String>>,
    /// Penagihan korporat (CR-047 Paket 5a, KEPUTUSAN-1321, -1322, -1324): `CORPORATE_BILLING_BANK_NAME`,
    /// `CORPORATE_BILLING_ACCOUNT_HOLDER`, `CORPORATE_BILLING_ACCOUNT_NUMBER` (5-34 digit) diisi ketiganya atau tidak
    /// sama sekali; tidak diisi atau kosong = rekening transfer manual tidak ada (pencatatan mutasi bank US-1910 `409`
    /// `3124`; invoice tidak memuat rekening sejak US-1909 AC7).
    /// Sebagian terisi atau tidak valid = start gagal tanpa mencetak nilainya. Nomor seluruhnya nol (dummy lokal/demo)
    /// ditolak di `DEPLOY_ENV=production`. `CORPORATE_INVOICE_PAYMENT_TERM_DAYS` (bawaan 14 hari kalender, 1..=365;
    /// `[USER]` 2026-12-06). Perubahan rekening lewat deploy, belum E-14 + orang kedua (US-1909 AC7, TD-440).
    pub corporate_billing: CorporateBilling,
    /// Undangan peserta korporat (US-1908): `CORPORATE_INVITATION_SEND_AFTER` (`paid` bawaan gagal-tertutup, atau
    /// `confirmed`; PT-63), `CORPORATE_INVITATION_VALIDITY_HOURS` (1..=8760; PB-24), dan
    /// `CORPORATE_INVITATION_RESEND_PER_PARTICIPANT_PER_DAY` (1..=100) serta
    /// `CORPORATE_INVITATION_RESEND_PER_COMPANY_PER_DAY` (1..=1000000). Masa berlaku dan batas laju belum diputuskan
    /// pemilik sehingga tanpa nilai bawaan: tidak diisi = kirim ulang HR `503` dan pengiriman mati. Nilai tidak sah =
    /// start gagal tanpa mencetak nilai.
    pub corporate_invitations: InvitationSettings,
    /// Rute notifikasi DOKU (CR-057 Paket 2A, ADR-033, TD-126). Lihat [`DokuNotificationSettings`]; tidak diisi = rute
    /// tidak aktif (`404` `3001`). Di `DEPLOY_ENV=production` diisi = start gagal sampai uji sandbox DOKU (TD-125) dan
    /// gerbang G-25 terpenuhi.
    pub payment_notifications: Option<DokuNotificationSettings>,
    /// Pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3, ADR-036). `None` = tidak dipasang (HR tidak
    /// ditawari metode, `409` `3151`). Saat ini hanya mode simulasi (KEPUTUSAN-1773); lihat
    /// [`CorporatePaymentSettings`].
    pub corporate_payments: Option<CorporatePaymentSettings>,
    /// Pembayaran pesanan pasien lewat payment gateway (US-802 slice 2). `None` = tidak dipasang (pasien tidak ditawari
    /// metode, `409` `3213`). Saat ini hanya mode simulasi (KEPUTUSAN-1797); lihat [`PatientPaymentSettings`].
    pub patient_payments: Option<PatientPaymentSettings>,
}

/// Konfigurasi rute notifikasi DOKU (ADR-033). Client-Id dan Secret Key hanya dari OpenBao KV v2 (field `client_id` dan
/// `secret_key`, butir 1), dibaca saat start; gagal membaca = start gagal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DokuNotificationSettings {
    /// `DOKU_NOTIFICATION_KV_MOUNT` (bawaan `secret`).
    pub kv_mount: String,
    /// `DOKU_NOTIFICATION_KV_PATH`: path KV pasangan Client-Id dan Secret Key (sandbox dan production terpisah). Tidak
    /// diisi = rute tidak aktif.
    pub kv_path: String,
    /// `DOKU_NOTIFICATION_PATH` (bawaan path rute): path Notification URL yang didaftarkan di DOKU, komponen
    /// `Request-Target` tanda tangan (butir 2). Berbeda dari path rute hanya bila proxy menambah awalan.
    pub notification_path: String,
    /// `DOKU_NOTIFICATION_RATE_PER_SOURCE_PER_MINUTE` (bawaan 120) dan `DOKU_NOTIFICATION_RATE_GLOBAL_PER_MINUTE`
    /// (bawaan 1200); volume DOKU `[TIDAK DIKETAHUI]` (butir 4).
    pub rate: RateBudget,
    /// `DOKU_NOTIFICATION_MAX_CONCURRENCY` (bawaan 32, 1..=1024).
    pub max_concurrency: usize,
}

/// Konfigurasi rute notifikasi DOKU; `None` bila `DOKU_NOTIFICATION_KV_PATH` tidak diisi.
/// Pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3). Mode simulasi = DOKU tiruan untuk demo
/// (KEPUTUSAN-1773).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CorporatePaymentSettings {
    /// URL halaman bayar tiruan di web korporat (tanpa referensi; referensi `KP-` ditambahkan di belakang).
    pub simulation_page_url: String,
    /// Batas atas masa berlaku instruksi pembayaran (menit); bawaan 60 = bawaan DOKU Checkout `[SRC-1947]`.
    pub max_instruction_minutes: u32,
}

/// `CORPORATE_PAYMENT_GATEWAY`: `off` (bawaan) atau `simulation`. Nilai lain ditolak (termasuk `doku`: transport HTTPS
/// DOKU belum ada, TD-636). `simulation` di `DEPLOY_ENV=production` = start gagal (KEPUTUSAN-1773).
fn load_corporate_payments(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<Option<CorporatePaymentSettings>, ConfigError> {
    use crate::modules::corporate::api::MAX_INSTRUCTION_MINUTES;
    use crate::modules::payment::api::valid_simulation_page_url;
    const MODE: &str = "CORPORATE_PAYMENT_GATEWAY";
    const PAGE: &str = "DOKU_SIMULATION_PAGE_URL";
    const MINUTES: &str = "CORPORATE_PAYMENT_MAX_INSTRUCTION_MINUTES";
    match optional_text(env, MODE)?.as_deref() {
        None | Some("off") => return Ok(None),
        Some("simulation") => {}
        Some(_) => return Err(ConfigError::invalid(MODE)),
    }
    // KEPUTUSAN-1773: DOKU tiruan tidak pernah berjalan di production.
    if deploy_env == DeployEnv::Production {
        return Err(ConfigError::invalid(MODE));
    }
    let simulation_page_url =
        optional_text(env, PAGE)?.ok_or_else(|| ConfigError::invalid(PAGE))?;
    if !valid_simulation_page_url(&simulation_page_url) {
        return Err(ConfigError::invalid(PAGE));
    }
    let max_instruction_minutes: u32 = env.optional_or(MINUTES, 60)?;
    if !(1..=MAX_INSTRUCTION_MINUTES).contains(&max_instruction_minutes) {
        return Err(ConfigError::invalid(MINUTES));
    }
    Ok(Some(CorporatePaymentSettings {
        simulation_page_url,
        max_instruction_minutes,
    }))
}

/// Pembayaran pesanan pasien lewat payment gateway (US-802 slice 2). Mode simulasi = DOKU tiruan untuk demo
/// (KEPUTUSAN-1773, KEPUTUSAN-1797).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatientPaymentSettings {
    /// URL halaman bayar tiruan aplikasi pasien (tanpa referensi; referensi `PP-` ditambahkan di belakang).
    pub simulation_page_url: String,
    /// Batas atas masa berlaku instruksi pembayaran (menit); bawaan 60 = bawaan DOKU Checkout `[SRC-1947]`. Instruksi
    /// tetap tidak melewati penahanan slot PB-07.
    pub max_instruction_minutes: u32,
}

/// `PATIENT_PAYMENT_GATEWAY`: `off` (bawaan) atau `simulation`. Nilai lain ditolak (termasuk `doku`: transport HTTPS
/// DOKU belum ada, TD-636). `simulation` di `DEPLOY_ENV=production` = start gagal (KEPUTUSAN-1773).
fn load_patient_payments(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<Option<PatientPaymentSettings>, ConfigError> {
    use crate::modules::payment::api::{
        MAX_PATIENT_INSTRUCTION_MINUTES, valid_simulation_page_url,
    };
    const MODE: &str = "PATIENT_PAYMENT_GATEWAY";
    const PAGE: &str = "PATIENT_PAYMENT_SIMULATION_PAGE_URL";
    const MINUTES: &str = "PATIENT_PAYMENT_MAX_INSTRUCTION_MINUTES";
    match optional_text(env, MODE)?.as_deref() {
        None | Some("off") => return Ok(None),
        Some("simulation") => {}
        Some(_) => return Err(ConfigError::invalid(MODE)),
    }
    if deploy_env == DeployEnv::Production {
        return Err(ConfigError::invalid(MODE));
    }
    let simulation_page_url =
        optional_text(env, PAGE)?.ok_or_else(|| ConfigError::invalid(PAGE))?;
    if !valid_simulation_page_url(&simulation_page_url) {
        return Err(ConfigError::invalid(PAGE));
    }
    let max_instruction_minutes: u32 = env.optional_or(MINUTES, 60)?;
    if !(1..=MAX_PATIENT_INSTRUCTION_MINUTES).contains(&max_instruction_minutes) {
        return Err(ConfigError::invalid(MINUTES));
    }
    Ok(Some(PatientPaymentSettings {
        simulation_page_url,
        max_instruction_minutes,
    }))
}

fn load_doku_notifications(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<Option<DokuNotificationSettings>, ConfigError> {
    use crate::modules::payment::api::{
        DEFAULT_NOTIFICATION_CONCURRENCY, DEFAULT_NOTIFICATION_RATE, DOKU_NOTIFICATION_ROUTE,
    };
    const PATH: &str = "DOKU_NOTIFICATION_KV_PATH";
    const CONCURRENCY: &str = "DOKU_NOTIFICATION_MAX_CONCURRENCY";
    const SIGNED_PATH: &str = "DOKU_NOTIFICATION_PATH";
    let Some(kv_path) = optional_text(env, PATH)? else {
        return Ok(None);
    };
    // TD-125 (uji sandbox DOKU) dan G-25 belum terpenuhi: production tidak boleh menerima notifikasi pembayaran.
    if deploy_env == DeployEnv::Production {
        return Err(ConfigError::invalid(PATH));
    }
    let max_concurrency: usize = env.optional_or(CONCURRENCY, DEFAULT_NOTIFICATION_CONCURRENCY)?;
    if !(1..=1_024).contains(&max_concurrency) {
        return Err(ConfigError::invalid(CONCURRENCY));
    }
    let notification_path: String =
        env.optional_or(SIGNED_PATH, DOKU_NOTIFICATION_ROUTE.to_string())?;
    if !notification_path.ends_with(DOKU_NOTIFICATION_ROUTE) {
        return Err(ConfigError::invalid(SIGNED_PATH));
    }
    let rate = RateBudget {
        per_source: env.optional_or(
            "DOKU_NOTIFICATION_RATE_PER_SOURCE_PER_MINUTE",
            DEFAULT_NOTIFICATION_RATE.per_source,
        )?,
        global: env.optional_or(
            "DOKU_NOTIFICATION_RATE_GLOBAL_PER_MINUTE",
            DEFAULT_NOTIFICATION_RATE.global,
        )?,
    };
    Ok(Some(DokuNotificationSettings {
        kv_mount: env.optional_or("DOKU_NOTIFICATION_KV_MOUNT", "secret".to_string())?,
        kv_path,
        notification_path,
        rate,
        max_concurrency,
    }))
}

/// Konfigurasi validasi token satu realm. Alamat JWKS dikonfigurasi terpisah dari issuer dan tidak
/// pernah diturunkan dari token (crate `authn`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealmAuthConfig {
    /// Nilai `iss` yang diharapkan (sama persis).
    pub issuer: String,
    /// Alamat JWKS realm (saat ini hanya `http://<loopback>:<port>/...`, `authn::HttpJwksSource`).
    pub jwks_url: String,
    /// Audience API ini; token wajib memuatnya. Nilai per lingkungan `[TIDAK DIKETAHUI]` sampai klien
    /// audience backoffice ditetapkan di realm sebagai kode.
    pub audience: String,
}

/// Kunci data identitas proses `api` (F1-T61, KEPUTUSAN-293, ADR-013, KEPUTUSAN-79).
#[derive(Debug)]
pub struct IdentityKeysConfig {
    /// `OPENBAO_ADDR`: alamat OpenBao.
    pub openbao_addr: String,
    /// `OPENBAO_TOKEN`: token OpenBao proses api (identitas proses, KEPUTUSAN-79; rahasia).
    pub openbao_token: Sensitive<String>,
    /// `API_DEK_TRANSIT_MOUNT` (bawaan `transit`): mount Transit.
    pub transit_mount: String,
    /// `API_DEK_TRANSIT_KEY` (bawaan `rs-dek-kek`, skema fisik §7.3): kunci Transit KEK Ruang Sehat.
    pub transit_key: String,
    /// `NIK_BLIND_INDEX_KV_MOUNT` (bawaan `secret`): mount KV v2 kunci blind index NIK.
    pub blind_index_kv_mount: String,
    /// `NIK_BLIND_INDEX_KV_PATH`: path KV kunci blind index NIK (wajib; tanpa nilai bawaan).
    pub blind_index_kv_path: String,
    /// `API_DEK_CACHE_TTL_SECONDS` (1..=3600): umur DEK di cache memori. Wajib eksplisit: nilai production
    /// belum ditetapkan dokumen mana pun (crate `crypto`, `KeyringConfig`).
    pub dek_cache_ttl: DekCacheTtl,
    /// `API_DEK_CACHE_CAPACITY` (1..=100000): jumlah DEK maksimum di cache. Wajib eksplisit.
    pub dek_cache_capacity: DekCacheCapacity,
    /// `IDP_PHONE_TRANSIT_KEY` (bawaan `idp-phone`, CR-048 B48-T5, KEPUTUSAN-1351): kunci Transit turunan penyangga
    /// nomor WhatsApp pendaftaran, di mount `API_DEK_TRANSIT_MOUNT`. Token api hanya berhak `encrypt`.
    pub phone_transit_key: String,
}

/// Umur cache DEK dalam detik `1..=3600`; di luar rentang = tidak valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DekCacheTtl(u32);

impl DekCacheTtl {
    /// Nilai dalam detik.
    pub fn seconds(self) -> u32 {
        self.0
    }
}

impl std::str::FromStr for DekCacheTtl {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<u32>() {
            Ok(n) if (1..=3_600).contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

/// Kapasitas cache DEK `1..=100000`; di luar rentang = tidak valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DekCacheCapacity(usize);

impl DekCacheCapacity {
    /// Nilai.
    pub fn get(self) -> usize {
        self.0
    }
}

impl std::str::FromStr for DekCacheCapacity {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<usize>() {
            Ok(n) if (1..=100_000).contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

/// Ukuran pool koneksi `1..=100`; di luar rentang = tidak valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolSize(u32);

impl PoolSize {
    /// Nilai.
    pub fn get(self) -> u32 {
        self.0
    }
}

impl std::str::FromStr for PoolSize {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<u32>() {
            Ok(n) if (1..=100).contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

impl ApiConfig {
    /// Memuat dari sumber; nilai tidak valid menggagalkan start tanpa mencetak nilainya.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        let config = Self {
            base: BaseConfig::load(env)?,
            deploy_env,
            problem_type_base: env
                .optional_or("PROBLEM_TYPE_BASE", DEFAULT_PROBLEM_TYPE_BASE.to_string())?,
            database_url: env.required_secret("API_DATABASE_URL")?,
            database_max_connections: env
                .optional_or("API_DATABASE_MAX_CONNECTIONS", PoolSize(20))?,
            valkey_url: env.required_secret("API_VALKEY_URL")?,
            valkey_op_timeout_ms: env
                .optional_or("API_VALKEY_OP_TIMEOUT_MS", valkey::DEFAULT_OP_TIMEOUT_MS)?,
            admin_realm: RealmAuthConfig {
                issuer: env.required("AUTH_ADMIN_ISSUER")?,
                jwks_url: env.required("AUTH_ADMIN_JWKS_URL")?,
                audience: env.required("AUTH_ADMIN_AUDIENCE")?,
            },
            patient_realm: RealmAuthConfig {
                issuer: env.required("AUTH_PATIENT_ISSUER")?,
                jwks_url: env.required("AUTH_PATIENT_JWKS_URL")?,
                audience: env.required("AUTH_PATIENT_AUDIENCE")?,
            },
            corporate_realm: RealmAuthConfig {
                issuer: env.required("AUTH_CORPORATE_ISSUER")?,
                jwks_url: env.required("AUTH_CORPORATE_JWKS_URL")?,
                audience: env.required("AUTH_CORPORATE_AUDIENCE")?,
            },
            health_worker_realm: RealmAuthConfig {
                issuer: env.required("AUTH_HEALTH_WORKER_ISSUER")?,
                jwks_url: env.required("AUTH_HEALTH_WORKER_JWKS_URL")?,
                audience: env.required("AUTH_HEALTH_WORKER_AUDIENCE")?,
            },
            integration_realm: load_integration_realm(env)?,
            partner_api_rate: RateBudget {
                per_source: env.optional_or(
                    "PARTNER_API_RATE_PER_CLIENT_PER_MINUTE",
                    crate::modules::integration_gateway::api::DEFAULT_PARTNER_API_RATE.per_source,
                )?,
                global: env.optional_or(
                    "PARTNER_API_RATE_GLOBAL_PER_MINUTE",
                    crate::modules::integration_gateway::api::DEFAULT_PARTNER_API_RATE.global,
                )?,
            },
            identity_keys: IdentityKeysConfig {
                openbao_addr: env.required("OPENBAO_ADDR")?,
                openbao_token: env.required_secret("OPENBAO_TOKEN")?,
                transit_mount: env.optional_or("API_DEK_TRANSIT_MOUNT", "transit".to_string())?,
                transit_key: env.optional_or("API_DEK_TRANSIT_KEY", "rs-dek-kek".to_string())?,
                blind_index_kv_mount: env
                    .optional_or("NIK_BLIND_INDEX_KV_MOUNT", "secret".to_string())?,
                blind_index_kv_path: env.required("NIK_BLIND_INDEX_KV_PATH")?,
                dek_cache_ttl: env.required("API_DEK_CACHE_TTL_SECONDS")?,
                dek_cache_capacity: env.required("API_DEK_CACHE_CAPACITY")?,
                phone_transit_key: env.optional_or(
                    "IDP_PHONE_TRANSIT_KEY",
                    crate::modules::identity::api::DEFAULT_PHONE_TRANSIT_KEY.to_string(),
                )?,
            },
            files: FileStorageConfig::load_for(env, deploy_env_to_deployment(deploy_env))?,
            pdf_inspector: load_pdf_inspector(env)?,
            patient_rate: RateLimitSettings::load(env)?,
            public_rate: RateBudget {
                per_source: env.optional_or("PUBLIC_RATE_LIMIT_PER_SOURCE_PER_MINUTE", 300)?,
                global: env.optional_or("PUBLIC_RATE_LIMIT_GLOBAL_PER_MINUTE", 3_000)?,
            },
            trusted_proxies: env.optional_or("TRUSTED_PROXY_CIDRS", TrustedProxies::none())?,
            complaint_limits: load_complaint_limits(env)?,
            complaint_partner_forwarding: env
                .optional_or("COMPLAINT_PARTNER_FORWARDING_ENABLED", false)?,
            consultation_booking: if env.optional_or("CONSULTATION_BOOKING_ENABLED", false)? {
                Some(ConsultationBookingLimits::load(env)?)
            } else {
                None
            },
            corporate_recovery_enabled: env.optional_or("CORPORATE_RECOVERY_ENABLED", false)?,
            corporate_recovery_timings: load_recovery_timings(env)?,
            corporate_billing: load_corporate_billing(env, deploy_env)?,
            corporate_invitations: load_invitation_settings(env)?,
            payment_notifications: load_doku_notifications(env, deploy_env)?,
            corporate_payments: load_corporate_payments(env, deploy_env)?,
            patient_payments: load_patient_payments(env, deploy_env)?,
            audit_reader_database_url: match env.required_secret("API_AUDIT_READER_DATABASE_URL") {
                Ok(url) => Some(url),
                Err(e) if e.kind() == ConfigErrorKind::Missing => None,
                Err(e) => return Err(e),
            },
        };
        // KEPUTUSAN-567: rekanan tujuan penerusan belum divalidasi (tabel partner belum ada) dan baris penerusan tidak
        // dapat dibersihkan; di production endpoint wajib mati.
        if config.deploy_env == DeployEnv::Production && config.complaint_partner_forwarding {
            return Err(ConfigError::invalid("COMPLAINT_PARTNER_FORWARDING_ENABLED"));
        }
        // KEPUTUSAN-2293: nilai batas Q6 belum dikonfirmasi dan jalur bergabung tenaga kesehatan belum ada (TD-2859;
        // tanpa itu setiap sesi terbayar berakhir "Tenaga kesehatan tidak hadir", US-307); di production sakelar wajib
        // mati. Pekerja ketidakhadiran punya sakelarnya sendiri (`CONSULTATION_NO_SHOW_ENABLED`, WorkerConfig).
        if config.deploy_env == DeployEnv::Production && config.consultation_booking.is_some() {
            return Err(ConfigError::invalid("CONSULTATION_BOOKING_ENABLED"));
        }
        // TD-242: pemberitahuan dan reset faktor (A32-T14) belum ada; di production flag pemulihan wajib mati.
        if config.deploy_env == DeployEnv::Production && config.corporate_recovery_enabled {
            return Err(ConfigError::invalid("CORPORATE_RECOVERY_ENABLED"));
        }
        // KEPUTUSAN-403: production selalu di balik Caddy; tanpa proxy tepercaya batas laju per sumber menjadi
        // global (ADR-031), jadi `TRUSTED_PROXY_CIDRS` wajib diisi (start gagal bila tidak).
        if config.deploy_env == DeployEnv::Production && config.trusted_proxies.is_empty() {
            return Err(ConfigError::invalid("TRUSTED_PROXY_CIDRS"));
        }
        // US-1502: production tanpa pembaca database audit berarti halaman Audit Log mati; start gagal.
        if config.deploy_env == DeployEnv::Production && config.audit_reader_database_url.is_none()
        {
            return Err(ConfigError::invalid("API_AUDIT_READER_DATABASE_URL"));
        }
        Ok(config)
    }
}

/// Realm `integrasi` (US-1401): ketiga variabel atau tidak sama sekali.
fn load_integration_realm(env: &EnvSource) -> Result<Option<RealmAuthConfig>, ConfigError> {
    const ISSUER: &str = "AUTH_INTEGRATION_ISSUER";
    const JWKS: &str = "AUTH_INTEGRATION_JWKS_URL";
    const AUDIENCE: &str = "AUTH_INTEGRATION_AUDIENCE";
    let issuer = optional_text(env, ISSUER)?;
    let jwks_url = optional_text(env, JWKS)?;
    let audience = optional_text(env, AUDIENCE)?;
    match (issuer, jwks_url, audience) {
        (None, None, None) => Ok(None),
        (Some(issuer), Some(jwks_url), Some(audience)) => Ok(Some(RealmAuthConfig {
            issuer,
            jwks_url,
            audience,
        })),
        (None, _, _) => Err(ConfigError::invalid(ISSUER)),
        (_, None, _) => Err(ConfigError::invalid(JWKS)),
        (_, _, None) => Err(ConfigError::invalid(AUDIENCE)),
    }
}

/// Nilai opsional: tidak diset atau kosong = `None`.
fn optional_text(env: &EnvSource, name: &str) -> Result<Option<String>, ConfigError> {
    match env.required::<String>(name) {
        Ok(v) => Ok(Some(v)),
        Err(e) if matches!(e.kind(), ConfigErrorKind::Missing | ConfigErrorKind::Empty) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Undangan peserta korporat (US-1908). Lihat [`ApiConfig::corporate_invitations`].
fn load_invitation_settings(env: &EnvSource) -> Result<InvitationSettings, ConfigError> {
    const SEND_AFTER: &str = "CORPORATE_INVITATION_SEND_AFTER";
    const VALIDITY: &str = "CORPORATE_INVITATION_VALIDITY_HOURS";
    const PER_PARTICIPANT: &str = "CORPORATE_INVITATION_RESEND_PER_PARTICIPANT_PER_DAY";
    const PER_COMPANY: &str = "CORPORATE_INVITATION_RESEND_PER_COMPANY_PER_DAY";
    let send_after = match optional_text(env, SEND_AFTER)? {
        None => SendAfter::Paid,
        Some(v) => SendAfter::parse(&v).ok_or_else(|| ConfigError::invalid(SEND_AFTER))?,
    };
    let number = |name: &str| -> Result<Option<u32>, ConfigError> {
        optional_text(env, name)?
            .map(|v| v.parse::<u32>().map_err(|_| ConfigError::invalid(name)))
            .transpose()
    };
    InvitationSettings::new(
        send_after,
        number(VALIDITY)?,
        number(PER_PARTICIPANT)?,
        number(PER_COMPANY)?,
    )
    .map_err(|e| {
        ConfigError::invalid(match e {
            InvitationConfigError::Validity => VALIDITY,
            InvitationConfigError::PerParticipant => PER_PARTICIPANT,
            InvitationConfigError::PerCompany => PER_COMPANY,
        })
    })
}

/// Pekerja email undangan (US-1908): pengaturan [`load_invitation_settings`] ditambah `CORPORATE_INVITATION_LINK_URL`
/// (URL dasar halaman App Links/Universal Links, `<url>#t=<token>`; `https://` wajib di luar `local`; domain
/// `[TIDAK DIKETAHUI]`, TD-549) dan `NOTICE_SUPPORT_CONTACT` (ASCII). `None` bila masa berlaku, URL, atau kontak tidak
/// diisi (pengiriman mati, gagal-tertutup). URL tidak sah = start gagal tanpa mencetak nilai.
fn load_invitation_worker(
    env: &EnvSource,
) -> Result<Option<InvitationWorkerSettings>, ConfigError> {
    const LINK: &str = "CORPORATE_INVITATION_LINK_URL";
    let settings = load_invitation_settings(env)?;
    let link_url = match optional_text(env, LINK)? {
        None => None,
        Some(v) => {
            let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
            Some(
                InvitationLinkUrl::parse(&v, deploy_env == DeployEnv::Local)
                    .map_err(|_| ConfigError::invalid(LINK))?,
            )
        }
    };
    let support = optional_text(env, "NOTICE_SUPPORT_CONTACT")?
        .and_then(|v| InvitationSupportContact::parse(&v));
    Ok(InvitationWorkerSettings::new(settings, link_url, support))
}

/// Penagihan korporat (KEPUTUSAN-1321, -1322, -1324). Lihat [`ApiConfig::corporate_billing`].
fn load_corporate_billing(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<CorporateBilling, ConfigError> {
    const BANK: &str = "CORPORATE_BILLING_BANK_NAME";
    const HOLDER: &str = "CORPORATE_BILLING_ACCOUNT_HOLDER";
    const NUMBER: &str = "CORPORATE_BILLING_ACCOUNT_NUMBER";
    const TERM: &str = "CORPORATE_INVOICE_PAYMENT_TERM_DAYS";
    let term: u16 = env.optional_or(TERM, DEFAULT_PAYMENT_TERM_DAYS)?;
    // Divalidasi juga saat penagihan tidak aktif, supaya nilai salah tidak tersembunyi sampai rekening diisi.
    if !(1..=MAX_PAYMENT_TERM_DAYS).contains(&term) {
        return Err(ConfigError::invalid(TERM));
    }
    let parts = (
        optional_text(env, BANK)?,
        optional_text(env, HOLDER)?,
        optional_text(env, NUMBER)?,
    );
    let (bank, holder, number) = match parts {
        // Jangka tetap berlaku tanpa rekening: invoice terbit tanpa rekening (US-1909 AC7).
        (None, None, None) => {
            return CorporateBilling::without_account(term)
                .ok_or_else(|| ConfigError::invalid(TERM));
        }
        (Some(b), Some(h), Some(n)) => (b, h, n),
        (None, _, _) => return Err(ConfigError::invalid(BANK)),
        (_, None, _) => return Err(ConfigError::invalid(HOLDER)),
        (_, _, None) => return Err(ConfigError::invalid(NUMBER)),
    };
    let account = BankAccount::new(&bank, &holder, &number).map_err(|e| {
        ConfigError::invalid(match e {
            BankAccountError::BankName => BANK,
            BankAccountError::Holder => HOLDER,
            BankAccountError::Number => NUMBER,
        })
    })?;
    if deploy_env == DeployEnv::Production && account.is_placeholder() {
        return Err(ConfigError::invalid(NUMBER));
    }
    CorporateBilling::active(account, term).ok_or_else(|| ConfigError::invalid(TERM))
}

/// Batas tiket keluhan (nilai sementara, KEPUTUSAN-568); di luar 1..=10000 = start gagal.
fn load_complaint_limits(env: &EnvSource) -> Result<ComplaintLimits, ConfigError> {
    let d = ComplaintLimits::DEFAULT;
    let get = |name: &str, default: i64| -> Result<i64, ConfigError> {
        let v: i64 = env.optional_or(name, default)?;
        if (1..=10_000).contains(&v) {
            Ok(v)
        } else {
            Err(ConfigError::invalid(name))
        }
    };
    Ok(ComplaintLimits {
        tickets_per_day: get("COMPLAINT_TICKETS_PER_DAY", d.tickets_per_day)?,
        replies_per_day: get("COMPLAINT_REPLIES_PER_DAY", d.replies_per_day)?,
        open_tickets: get("COMPLAINT_OPEN_TICKETS_PER_PATIENT", d.open_tickets)?,
        messages_per_ticket: get("COMPLAINT_MESSAGES_PER_TICKET", d.messages_per_ticket)?,
    })
}

fn load_recovery_timings(env: &EnvSource) -> Result<RecoveryTimings, ConfigError> {
    const HOUR: u64 = 3_600;
    const DAY: u64 = 86_400;
    let m = RecoveryTimings::MINIMUM;
    let get = |name: &str, unit: u64, default: Duration| -> Result<Duration, ConfigError> {
        let v: u64 = env.optional_or(name, default.as_secs() / unit)?;
        v.checked_mul(unit)
            .filter(|s| *s <= 365 * DAY)
            .map(Duration::from_secs)
            .ok_or_else(|| ConfigError::invalid(name))
    };
    let t = RecoveryTimings {
        waiting: get("CORPORATE_RECOVERY_WAITING_HOURS", HOUR, m.waiting)?,
        peer_window: get("CORPORATE_RECOVERY_PEER_WINDOW_HOURS", HOUR, m.peer_window)?,
        office_phone_block: get(
            "CORPORATE_RECOVERY_OFFICE_PHONE_BLOCK_DAYS",
            DAY,
            m.office_phone_block,
        )?,
        recent_recovery_block: get(
            "CORPORATE_RECOVERY_RECENT_RECOVERY_BLOCK_DAYS",
            DAY,
            m.recent_recovery_block,
        )?,
        expiry: get("CORPORATE_RECOVERY_EXPIRY_DAYS", DAY, m.expiry)?,
    };
    t.validate().map_err(|field| {
        ConfigError::invalid(match field {
            "waiting" => "CORPORATE_RECOVERY_WAITING_HOURS",
            "peer_window" => "CORPORATE_RECOVERY_PEER_WINDOW_HOURS",
            "office_phone_block" => "CORPORATE_RECOVERY_OFFICE_PHONE_BLOCK_DAYS",
            "recent_recovery_block" => "CORPORATE_RECOVERY_RECENT_RECOVERY_BLOCK_DAYS",
            _ => "CORPORATE_RECOVERY_EXPIRY_DAYS",
        })
    })
}

/// Memuat konfigurasi pemeriksa PDF; path kosong atau tidak diisi = tidak dipasang (PDF ditolak).
fn load_pdf_inspector(env: &EnvSource) -> Result<Option<QpdfConfig>, ConfigError> {
    let path: String = env.optional_or("PDF_INSPECTOR_QPDF_PATH", String::new())?;
    let timeout: u64 = env.optional_or(
        "PDF_INSPECTOR_TIMEOUT_SECONDS",
        DEFAULT_PDF_INSPECT_TIMEOUT_SECONDS,
    )?;
    if path.trim().is_empty() {
        return Ok(None);
    }
    // Jalur absolut wajib: jalur relatif bergantung pada direktori kerja proses dan PATH (lingkungan anak dikosongkan).
    if !Path::new(path.trim()).is_absolute() {
        return Err(ConfigError::invalid("PDF_INSPECTOR_QPDF_PATH"));
    }
    if !(1..=60).contains(&timeout) {
        return Err(ConfigError::invalid("PDF_INSPECTOR_TIMEOUT_SECONDS"));
    }
    let temp_dir: String = env.optional_or("PDF_INSPECTOR_TEMP_DIR", String::new())?;
    let mut config = QpdfConfig::new(path.trim());
    config.timeout = Duration::from_secs(timeout);
    config.cpu_limit_seconds = timeout + 5;
    if !temp_dir.trim().is_empty() {
        config.temp_dir = PathBuf::from(temp_dir.trim());
    }
    Ok(Some(config))
}

/// Ukuran batch relay audit `1..=64` (`audit_store::MAX_BATCH_EVENTS`); di luar rentang = tidak valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayBatchSize(usize);

impl RelayBatchSize {
    /// Nilai.
    pub fn get(self) -> usize {
        self.0
    }
}

impl std::str::FromStr for RelayBatchSize {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<usize>() {
            Ok(n) if (1..=audit_store::MAX_BATCH_EVENTS).contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

/// Penanda lingkungan yang mengizinkan jangkar berkas lokal (`DEPLOY_ENV`). Hanya `local` yang diterima:
/// `FileAnchorStore` bukan WORM, dan implementasi Object Lock NEO untuk staging/production belum ada, jadi
/// nilai lain (`staging`, `production`, ...) menggagalkan start (fail-closed, review F1-T24/T25).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalAnchorEnv;

impl std::str::FromStr for LocalAnchorEnv {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        if s == "local" { Ok(Self) } else { Err(()) }
    }
}

/// Konfigurasi `rs-backend audit-relay` (F1-T24; ADR-009 butir 3, skema fisik §3.3): proses ini hanya
/// memegang kredensial `rs_audit_relay_login` (database aplikasi) dan `rs_audit_writer_login` (database
/// audit), tidak memegang kredensial lain (coding-standards §1.4).
#[derive(Debug, Clone)]
pub struct AuditRelayConfig {
    /// `LOG_LEVEL` (dan `HTTP_BIND`, tidak dipakai proses ini).
    pub base: BaseConfig,
    /// `AUDIT_RELAY_DATABASE_URL`: login `rs_audit_relay_login` ke `ruang_sehat` (rahasia).
    pub app_database_url: Sensitive<String>,
    /// `AUDIT_WRITER_DATABASE_URL`: login `rs_audit_writer_login` ke `ruang_sehat_audit` (rahasia).
    pub audit_database_url: Sensitive<String>,
    /// `AUDIT_RELAY_BATCH_SIZE` (bawaan 50, 1..=64).
    pub batch_size: RelayBatchSize,
    /// `AUDIT_RELAY_POLL_MS`: jeda saat outbox kosong (bawaan 1000).
    pub poll_ms: u64,
    /// `AUDIT_RELAY_RETRY_MS`: jeda coba ulang setelah galat / saat siaga (bawaan 5000).
    pub retry_ms: u64,
    /// `AUDIT_ANCHOR_DIR`: direktori jangkar kepala rantai (implementasi berkas lokal, F1-T25). Staging
    /// memakai Object Lock NEO (implementasinya belum ada; skema fisik §3.3).
    pub anchor_dir: PathBuf,
    /// `AUDIT_ANCHOR_INTERVAL_SECS`: jeda minimum antar-jangkar (bawaan 3600, ADR-009 butir 5).
    pub anchor_interval_secs: u64,
    /// `DEPLOY_ENV` wajib `local` selama jangkar memakai berkas lokal.
    pub anchor_env: LocalAnchorEnv,
}

impl AuditRelayConfig {
    /// Memuat dari sumber; gagal cepat tanpa mencetak nilai.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        Ok(Self {
            base: BaseConfig::load(env)?,
            app_database_url: env.required_secret("AUDIT_RELAY_DATABASE_URL")?,
            audit_database_url: env.required_secret("AUDIT_WRITER_DATABASE_URL")?,
            batch_size: env.optional_or(
                "AUDIT_RELAY_BATCH_SIZE",
                RelayBatchSize(audit::relay::DEFAULT_BATCH_SIZE),
            )?,
            poll_ms: env.optional_or("AUDIT_RELAY_POLL_MS", 1_000)?,
            retry_ms: env.optional_or("AUDIT_RELAY_RETRY_MS", 5_000)?,
            anchor_dir: env.required("AUDIT_ANCHOR_DIR")?,
            anchor_interval_secs: env.optional_or("AUDIT_ANCHOR_INTERVAL_SECS", 3_600)?,
            anchor_env: env.required("DEPLOY_ENV")?,
        })
    }
}

/// Konfigurasi `rs-backend audit-verify` (F1-T25; ADR-009 butir 5, KEPUTUSAN-141, skema fisik §3.3):
/// hanya kredensial `rs_audit_verifier_login` dan akses baca jangkar WORM.
#[derive(Debug, Clone)]
pub struct AuditVerifyConfig {
    /// `LOG_LEVEL` (dan `HTTP_BIND`, tidak dipakai proses ini).
    pub base: BaseConfig,
    /// `AUDIT_VERIFIER_DATABASE_URL`: login `rs_audit_verifier_login` ke `ruang_sehat_audit` (rahasia).
    pub database_url: Sensitive<String>,
    /// `AUDIT_ANCHOR_DIR`: direktori jangkar kepala rantai (berkas lokal).
    pub anchor_dir: PathBuf,
    /// `DEPLOY_ENV` wajib `local` selama jangkar memakai berkas lokal.
    pub anchor_env: LocalAnchorEnv,
    /// `AUDIT_VERIFY_INTERVAL_SECS`: jeda antar-verifikasi (bawaan 86400, harian).
    pub interval_secs: u64,
    /// `AUDIT_VERIFY_RETRY_MS`: jeda coba ulang setelah galat / saat siaga (bawaan 60000).
    pub retry_ms: u64,
    /// `AUDIT_VERIFY_ONCE`: `true` = satu verifikasi lalu keluar (pemicu manual; kode keluar 0 hanya bila
    /// `match`). Bawaan `false`.
    pub once: bool,
}

impl AuditVerifyConfig {
    /// Memuat dari sumber; gagal cepat tanpa mencetak nilai.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        Ok(Self {
            base: BaseConfig::load(env)?,
            database_url: env.required_secret("AUDIT_VERIFIER_DATABASE_URL")?,
            anchor_dir: env.required("AUDIT_ANCHOR_DIR")?,
            anchor_env: env.required("DEPLOY_ENV")?,
            interval_secs: env.optional_or("AUDIT_VERIFY_INTERVAL_SECS", 86_400)?,
            retry_ms: env.optional_or("AUDIT_VERIFY_RETRY_MS", 60_000)?,
            once: env.optional_or("AUDIT_VERIFY_ONCE", false)?,
        })
    }
}

/// Lingkungan penerapan (`DEPLOY_ENV`): `local`, `staging`, atau `production`. Satu tipe untuk `api` (pemeriksaan
/// production, KEPUTUSAN-998), `worker` (flag pemulihan, KEPUTUSAN-980), `email-relay`, dan `otp-relay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeployEnv {
    /// Laptop developer dan test.
    Local,
    /// Staging.
    Staging,
    /// Production.
    Production,
}

/// Lingkungan object storage dari [`DeployEnv`] (KEPUTUSAN-998). Pemetaan lengkap tanpa wildcard, sehingga varian baru
/// di salah satu tipe gagal dikompilasi; test memastikan kedua pengurai menerima dan menolak teks yang sama.
pub const fn deploy_env_to_deployment(env: DeployEnv) -> object_storage::Deployment {
    match env {
        DeployEnv::Local => object_storage::Deployment::Local,
        DeployEnv::Staging => object_storage::Deployment::Staging,
        DeployEnv::Production => object_storage::Deployment::Production,
    }
}

impl std::str::FromStr for DeployEnv {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "local" => Ok(Self::Local),
            "staging" => Ok(Self::Staging),
            "production" => Ok(Self::Production),
            _ => Err(()),
        }
    }
}

/// Daftar izin pengirim `EMAIL_RELAY_ALLOWED_FROM` (dipisah koma, minimal satu alamat valid).
#[derive(Debug, Clone)]
pub struct AllowedFrom(pub Vec<email_relay::address::Mailbox>);

impl std::str::FromStr for AllowedFrom {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let list = s
            .split(',')
            .map(|a| email_relay::address::Mailbox::parse(a.trim()).ok_or(()))
            .collect::<Result<Vec<_>, _>>()?;
        if list.is_empty() {
            Err(())
        } else {
            Ok(Self(list))
        }
    }
}

/// Konfigurasi `rs-backend email-relay` (F1-T36, ADR-026): relay SMTP per host ke SES API v2 Jakarta atau, bila
/// `EMAIL_PROVIDER=smtp`, ke server SMTP kotak surat Hostinger (CR-059). Proses ini hanya memegang token OpenBao yang
/// dapat membaca kredensial penyedia (policy per host, KEPUTUSAN-79) dan sertifikat TLS relay; tidak memegang
/// kredensial database.
#[derive(Debug, Clone)]
pub struct EmailRelayConfig {
    /// `LOG_LEVEL` (dan `HTTP_BIND`, tidak dipakai proses ini).
    pub base: BaseConfig,
    /// `DEPLOY_ENV`: `SES_LOCAL_ENDPOINT` hanya diterima bila `local`; `EMAIL_PROVIDER=smtp` di production butuh
    /// `EMAIL_SMTP_PRODUCTION_ACK`.
    pub deploy_env: DeployEnv,
    /// `EMAIL_RELAY_BIND`: alamat listen SMTP di jaringan Docker khusus host (wajib, tanpa bawaan).
    pub bind: std::net::SocketAddr,
    /// `EMAIL_RELAY_HOSTNAME` (bawaan `email-relay`): nama di sapaan/EHLO, sama dengan SAN sertifikat.
    pub hostname: String,
    /// `EMAIL_RELAY_TLS_CERT_FILE`: rantai sertifikat PEM relay (CA internal).
    pub tls_cert_file: PathBuf,
    /// `EMAIL_RELAY_TLS_KEY_FILE`: kunci privat PEM relay.
    pub tls_key_file: PathBuf,
    /// `EMAIL_RELAY_ALLOWED_FROM`: daftar izin pengirim.
    pub allowed_from: AllowedFrom,
    /// `EMAIL_RELAY_MAX_MESSAGE_BYTES` (bawaan 262144).
    pub max_message_bytes: usize,
    /// `EMAIL_RELAY_GLOBAL_PER_MINUTE` (bawaan 60; kuota SES bawaan 1 email/detik [SRC-294]).
    pub global_per_minute: u32,
    /// `EMAIL_RELAY_PER_RECIPIENT_PER_HOUR` (bawaan 5).
    pub per_recipient_per_hour: u32,
    /// `EMAIL_RELAY_MAX_CONNECTIONS` (bawaan 16).
    pub max_connections: usize,
    /// `EMAIL_RELAY_IDLE_TIMEOUT_SECS` (bawaan 30).
    pub idle_timeout_secs: u64,
    /// `EMAIL_RELAY_SESSION_TIMEOUT_SECS` (bawaan 120).
    pub session_timeout_secs: u64,
    /// Penyedia (`EMAIL_PROVIDER`, bawaan `ses`). SES: `SES_CONFIGURATION_SET` (configuration set email Keycloak,
    /// wajib TLS ke penerima, KEPUTUSAN-229), `SES_TIMEOUT_MS`, `SES_CA_FILE`, `SES_LOCAL_ENDPOINT`,
    /// `SES_CREDENTIALS_KV_MOUNT`, `SES_CREDENTIALS_KV_PATH` (`access_key_id`, `secret_access_key`). SMTP: `SMTP_*`
    /// dengan `SMTP_CREDENTIALS_KV_MOUNT`/`SMTP_CREDENTIALS_KV_PATH` (`username`, `password`).
    pub provider: EmailProviderConfig,
    /// `OPENBAO_ADDR`: alamat OpenBao.
    pub openbao_addr: String,
    /// `OPENBAO_TOKEN`: token OpenBao proses relay (rahasia).
    pub openbao_token: Sensitive<String>,
}

impl EmailRelayConfig {
    /// Memuat dari sumber; gagal cepat tanpa mencetak nilai.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        let ses_local_endpoint = ses_local_endpoint(env, deploy_env)?;
        let provider = match email_provider_kind(env, deploy_env)? {
            EmailProviderKind::Ses => EmailProviderConfig::Ses(SesSettings {
                configuration_set: env.required("SES_CONFIGURATION_SET")?,
                timeout_ms: ses_timeout_ms(env)?,
                ca_file: env.optional_or("SES_CA_FILE", PathBuf::from(DEFAULT_CA_FILE))?,
                local_endpoint: ses_local_endpoint,
                kv_mount: env.optional_or("SES_CREDENTIALS_KV_MOUNT", "secret".to_string())?,
                kv_path: env.required("SES_CREDENTIALS_KV_PATH")?,
            }),
            EmailProviderKind::Smtp => EmailProviderConfig::Smtp(smtp_settings(
                env,
                env.optional_or("SMTP_CREDENTIALS_KV_MOUNT", "secret".to_string())?,
                env.required("SMTP_CREDENTIALS_KV_PATH")?,
            )?),
        };
        Ok(Self {
            base: BaseConfig::load(env)?,
            deploy_env,
            bind: env.required("EMAIL_RELAY_BIND")?,
            hostname: env.optional_or("EMAIL_RELAY_HOSTNAME", "email-relay".to_string())?,
            tls_cert_file: env.required("EMAIL_RELAY_TLS_CERT_FILE")?,
            tls_key_file: env.required("EMAIL_RELAY_TLS_KEY_FILE")?,
            allowed_from: env.required("EMAIL_RELAY_ALLOWED_FROM")?,
            max_message_bytes: env.optional_or("EMAIL_RELAY_MAX_MESSAGE_BYTES", 262_144)?,
            global_per_minute: env.optional_or("EMAIL_RELAY_GLOBAL_PER_MINUTE", 60)?,
            per_recipient_per_hour: env.optional_or("EMAIL_RELAY_PER_RECIPIENT_PER_HOUR", 5)?,
            max_connections: env.optional_or("EMAIL_RELAY_MAX_CONNECTIONS", 16)?,
            idle_timeout_secs: env.optional_or("EMAIL_RELAY_IDLE_TIMEOUT_SECS", 30)?,
            session_timeout_secs: env.optional_or("EMAIL_RELAY_SESSION_TIMEOUT_SECS", 120)?,
            provider,
            openbao_addr: env.required("OPENBAO_ADDR")?,
            openbao_token: env.required_secret("OPENBAO_TOKEN")?,
        })
    }

    /// Pengaturan relay (divalidasi lagi oleh `email_relay::Relay::new`).
    pub fn relay_settings(&self) -> email_relay::RelaySettings {
        email_relay::RelaySettings {
            hostname: self.hostname.clone(),
            allowed_from: self.allowed_from.0.clone(),
            max_message_bytes: self.max_message_bytes,
            global_per_minute: self.global_per_minute,
            per_recipient_per_hour: self.per_recipient_per_hour,
            max_connections: self.max_connections,
            idle_timeout: std::time::Duration::from_secs(self.idle_timeout_secs),
            session_timeout: std::time::Duration::from_secs(self.session_timeout_secs),
        }
    }
}

/// Pengirim kode relay (`OTP_SENDER`): `static` (kode tetap demo), `wablas` (kode CSPRNG lewat gateway WhatsApp
/// WABLAS, hanya local/staging; A32-T10, KEPUTUSAN-4010), atau `none` (jalur kode keluar mati; satu-satunya pilihan
/// production, ADR-037 butir 8a, TD-785). Nilai lain menggagalkan start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtpSenderKind {
    /// Kode tetap demo.
    Static,
    /// `none`: rute `/otp/v1/challenges` 404.
    Disabled,
    /// `wablas`: kode keluar lewat WABLAS (`sender_mode=whatsapp`).
    Wablas,
}

impl std::str::FromStr for OtpSenderKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "static" => Ok(Self::Static),
            "none" => Ok(Self::Disabled),
            "wablas" => Ok(Self::Wablas),
            _ => Err(()),
        }
    }
}

/// Sumber pesan masuk reverse OTP (`OTP_INBOUND`, ADR-037). Pilihan: simulator (khusus local dan staging) atau
/// webhook WhatsApp Cloud API langsung dari Meta (KEPUTUSAN-1849), yang menjadi satu-satunya sumber production
/// (ADR-037 butir 8a, TD-785).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OtpInboundKind {
    /// Simulator demo.
    Simulator,
    /// WhatsApp Cloud API (Meta): listener webhook publik di belakang Caddy.
    MetaCloudApi,
}

impl std::str::FromStr for OtpInboundKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "simulator" => Ok(Self::Simulator),
            "meta_cloud_api" => Ok(Self::MetaCloudApi),
            _ => Err(()),
        }
    }
}

/// Sumber kode tetap.
#[derive(Debug, Clone)]
pub enum StaticCodeSource {
    /// `OTP_STATIC_CODE` (hanya `DEPLOY_ENV=local`).
    Env(Sensitive<String>),
    /// `OTP_STATIC_CODE_KV_PATH`: entri KV OpenBao, field `code`.
    Kv(String),
}

/// Listener webhook publik WhatsApp Cloud API (`OTP_INBOUND=meta_cloud_api`; ADR-037 butir 8a, TD-785).
#[derive(Debug, Clone)]
pub struct OtpWebhookConfig {
    /// `OTP_WEBHOOK_BIND`: alamat listener HTTP di jaringan Docker yang hanya dibagi dengan Caddy.
    pub bind: std::net::SocketAddr,
    /// `OTP_META_KV_PATH`: entri KV OpenBao (mount `OTP_RELAY_KV_MOUNT`), field `app_secret` dan `verify_token`.
    pub kv_path: String,
}

/// Bawaan `OTP_RELAY_WABLAS_KV_PATH` (demo/staging; terpisah dari `OTP_RELAY_KV_PATH` yang ditimpa penyemai demo).
pub const DEFAULT_WABLAS_KV_PATH: &str = "ruang-sehat/otp-relay-wablas";

/// Pengirim WABLAS (`OTP_SENDER=wablas`; A32-T10, KEPUTUSAN-4010 s.d. 4013).
#[derive(Debug, Clone)]
pub struct OtpWablasConfig {
    /// `OTP_WABLAS_BASE_URL` (bawaan `https://smg.wablas.com`); di staging hanya domain `wablas.com` port 443, host
    /// lain (tiruan) hanya `DEPLOY_ENV=local`.
    pub base_url: String,
    /// `OTP_WABLAS_CA_FILE` (bawaan `/etc/ssl/certs/ca-certificates.crt`).
    pub ca_file: PathBuf,
    /// `OTP_RELAY_WABLAS_KV_PATH` (bawaan [`DEFAULT_WABLAS_KV_PATH`]): entri KV OpenBao (mount `OTP_RELAY_KV_MOUNT`),
    /// field `token` dan `secret_key`.
    pub kv_path: String,
}

/// Konfigurasi `rs-backend otp-relay` (A32-T3, ADR-032 butir 3-5; ADR-037 butir 8a). Penjaga lapis 1: kode tetap dan
/// simulator tidak pernah di production; production hanya dapat start dengan `OTP_SENDER=none` dan
/// `OTP_INBOUND=meta_cloud_api` (TD-785).
#[derive(Debug, Clone)]
pub struct OtpRelayConfig {
    /// `LOG_LEVEL` (dan `HTTP_BIND`, tidak dipakai proses ini).
    pub base: BaseConfig,
    /// `DEPLOY_ENV` bila bukan production; `None` = production (tanpa nilai [`otp_relay::DemoEnv`], sehingga kode
    /// tetap dan simulator tidak dapat dibuat).
    pub demo_env: Option<otp_relay::DemoEnv>,
    /// `OTP_SENDER` (wajib, tanpa bawaan).
    pub sender: OtpSenderKind,
    /// Sumber kode tetap; ada tepat bila `OTP_SENDER=static`.
    pub static_code: Option<StaticCodeSource>,
    /// Pengirim WABLAS; ada tepat bila `OTP_SENDER=wablas`.
    pub wablas: Option<OtpWablasConfig>,
    /// `OTP_INBOUND` (opsional): sumber pesan masuk reverse OTP; `None` = rute reverse mati.
    pub inbound: Option<OtpInboundKind>,
    /// Listener webhook publik; ada tepat bila `OTP_INBOUND=meta_cloud_api`.
    pub webhook: Option<OtpWebhookConfig>,
    /// `OTP_RELAY_BIND` (wajib).
    pub bind: std::net::SocketAddr,
    /// `OTP_RELAY_TLS_CERT_FILE`.
    pub tls_cert_file: PathBuf,
    /// `OTP_RELAY_TLS_KEY_FILE`.
    pub tls_key_file: PathBuf,
    /// `OTP_RELAY_GLOBAL_PER_MINUTE` (wajib: angka dipilih saat pemasangan; `1..=otp_relay::MAX_GLOBAL_PER_MINUTE`).
    pub global_per_minute: usize,
    /// `OPENBAO_ADDR`.
    pub openbao_addr: String,
    /// `OPENBAO_TOKEN` (rahasia).
    pub openbao_token: Sensitive<String>,
    /// `OTP_RELAY_KV_MOUNT` (bawaan `secret`).
    pub kv_mount: String,
    /// `OTP_RELAY_KV_PATH`: field `bearer`, `mac_key`, `mac_key_id`. Token pembawa hanya dipegang relay dan
    /// Keycloak (KEPUTUSAN-757 syarat d; policy OpenBao A32-T9).
    pub kv_path: String,
}

/// Nilai variabel bila ada; variabel kosong tetap dihitung ada.
fn present(env: &EnvSource, name: &str) -> Option<Sensitive<String>> {
    match env.required::<String>(name) {
        Ok(v) => Some(Sensitive::new(v)),
        Err(e) if e.kind() == ConfigErrorKind::Missing => None,
        Err(_) => Some(Sensitive::new(String::new())),
    }
}

impl OtpRelayConfig {
    /// Memuat dari sumber; gagal cepat tanpa mencetak nilai.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        let from_env = present(env, "OTP_STATIC_CODE");
        let from_kv = present(env, "OTP_STATIC_CODE_KV_PATH");
        let inbound_raw = present(env, "OTP_INBOUND");
        // Diperiksa sebelum hal lain: di production adanya variabel kode tetap saja sudah menggagalkan start.
        let demo_env = match deploy_env {
            DeployEnv::Local => Some(otp_relay::DemoEnv::Local),
            DeployEnv::Staging => Some(otp_relay::DemoEnv::Staging),
            DeployEnv::Production if from_env.is_some() => {
                return Err(ConfigError::invalid("OTP_STATIC_CODE"));
            }
            DeployEnv::Production if from_kv.is_some() => {
                return Err(ConfigError::invalid("OTP_STATIC_CODE_KV_PATH"));
            }
            // Simulator pesan masuk reverse OTP tidak pernah di production (ADR-037 butir 7, lapis 1); satu-satunya
            // sumber production adalah webhook Meta (ADR-037 butir 8a, TD-785).
            DeployEnv::Production
                if inbound_raw
                    .as_ref()
                    .is_some_and(|v| v.expose() != "meta_cloud_api") =>
            {
                return Err(ConfigError::invalid("OTP_INBOUND"));
            }
            DeployEnv::Production => None,
        };
        let sender: OtpSenderKind = env.required("OTP_SENDER")?;
        // Production: jalur kode keluar wajib mati (hanya `none`; `static` tidak pernah).
        if demo_env.is_none() && sender != OtpSenderKind::Disabled {
            return Err(ConfigError::invalid("OTP_SENDER"));
        }
        // Tidak diset = rute reverse mati (mode keluar saja); nilai lain dari daftar, termasuk kosong, gagal start.
        let inbound = match inbound_raw {
            None => None,
            Some(v) => Some(
                v.expose()
                    .parse::<OtpInboundKind>()
                    .map_err(|()| ConfigError::invalid("OTP_INBOUND"))?,
            ),
        };
        if demo_env.is_none() && inbound != Some(OtpInboundKind::MetaCloudApi) {
            return Err(ConfigError::invalid("OTP_INBOUND"));
        }
        let static_code = match sender {
            OtpSenderKind::Disabled | OtpSenderKind::Wablas if from_env.is_some() => {
                return Err(ConfigError::invalid("OTP_STATIC_CODE"));
            }
            OtpSenderKind::Disabled | OtpSenderKind::Wablas if from_kv.is_some() => {
                return Err(ConfigError::invalid("OTP_STATIC_CODE_KV_PATH"));
            }
            OtpSenderKind::Disabled | OtpSenderKind::Wablas => None,
            OtpSenderKind::Static => Some(match (from_env, from_kv) {
                (Some(code), None) if deploy_env == DeployEnv::Local => {
                    if !otp_relay::is_code_format(code.expose()) {
                        return Err(ConfigError::invalid("OTP_STATIC_CODE"));
                    }
                    StaticCodeSource::Env(code)
                }
                (Some(_), _) => return Err(ConfigError::invalid("OTP_STATIC_CODE")),
                (None, Some(path)) if !path.expose().is_empty() => {
                    StaticCodeSource::Kv(path.into_inner())
                }
                (None, Some(_)) => return Err(ConfigError::invalid("OTP_STATIC_CODE_KV_PATH")),
                (None, None) => env
                    .required("OTP_STATIC_CODE_KV_PATH")
                    .map(StaticCodeSource::Kv)?,
            }),
        };
        // Variabel WABLAS tanpa `OTP_SENDER=wablas` = gagal start (konfigurasi yang tidak dipakai tidak didiamkan).
        let wablas = match (sender, demo_env) {
            (OtpSenderKind::Wablas, Some(demo)) => {
                let base_url = env.optional_or(
                    "OTP_WABLAS_BASE_URL",
                    otp_relay::wablas::DEFAULT_ENDPOINT.to_string(),
                )?;
                otp_relay::wablas::Endpoint::parse(&base_url, demo)
                    .map_err(|_| ConfigError::invalid("OTP_WABLAS_BASE_URL"))?;
                let kv_path = env.optional_or(
                    "OTP_RELAY_WABLAS_KV_PATH",
                    DEFAULT_WABLAS_KV_PATH.to_string(),
                )?;
                Some(OtpWablasConfig {
                    base_url,
                    ca_file: env
                        .optional_or("OTP_WABLAS_CA_FILE", PathBuf::from(DEFAULT_CA_FILE))?,
                    kv_path,
                })
            }
            (OtpSenderKind::Wablas, None) => return Err(ConfigError::invalid("OTP_SENDER")),
            _ => {
                for name in [
                    "OTP_WABLAS_BASE_URL",
                    "OTP_WABLAS_CA_FILE",
                    "OTP_RELAY_WABLAS_KV_PATH",
                ] {
                    if present(env, name).is_some() {
                        return Err(ConfigError::invalid(name));
                    }
                }
                None
            }
        };
        let bind: std::net::SocketAddr = env.required("OTP_RELAY_BIND")?;
        let webhook_bind = present(env, "OTP_WEBHOOK_BIND");
        let meta_kv = present(env, "OTP_META_KV_PATH");
        // Listener publik hanya dibuka bila `meta_cloud_api` dipilih; variabelnya tanpa mode itu = gagal start.
        let webhook = match inbound {
            Some(OtpInboundKind::MetaCloudApi) => {
                let webhook_bind: std::net::SocketAddr = env.required("OTP_WEBHOOK_BIND")?;
                if webhook_bind == bind {
                    return Err(ConfigError::invalid("OTP_WEBHOOK_BIND"));
                }
                let kv_path: String = env.required("OTP_META_KV_PATH")?;
                if kv_path.is_empty() {
                    return Err(ConfigError::invalid("OTP_META_KV_PATH"));
                }
                Some(OtpWebhookConfig {
                    bind: webhook_bind,
                    kv_path,
                })
            }
            _ if webhook_bind.is_some() => return Err(ConfigError::invalid("OTP_WEBHOOK_BIND")),
            _ if meta_kv.is_some() => return Err(ConfigError::invalid("OTP_META_KV_PATH")),
            _ => None,
        };
        let global_per_minute: usize = env.required("OTP_RELAY_GLOBAL_PER_MINUTE")?;
        if !(1..=otp_relay::MAX_GLOBAL_PER_MINUTE).contains(&global_per_minute) {
            return Err(ConfigError::invalid("OTP_RELAY_GLOBAL_PER_MINUTE"));
        }
        Ok(Self {
            base: BaseConfig::load(env)?,
            demo_env,
            sender,
            static_code,
            wablas,
            inbound,
            webhook,
            bind,
            tls_cert_file: env.required("OTP_RELAY_TLS_CERT_FILE")?,
            tls_key_file: env.required("OTP_RELAY_TLS_KEY_FILE")?,
            global_per_minute,
            openbao_addr: env.required("OPENBAO_ADDR")?,
            openbao_token: env.required_secret("OPENBAO_TOKEN")?,
            kv_mount: env.optional_or("OTP_RELAY_KV_MOUNT", "secret".to_string())?,
            kv_path: env.required("OTP_RELAY_KV_PATH")?,
        })
    }
}

/// Konfigurasi email aplikasi yang dikirim `worker` langsung lewat adaptor SES v2 (ADR-026 butir 7; F1-T50) atau,
/// bila `EMAIL_PROVIDER=smtp`, lewat SMTP kotak surat (CR-059). Nama variabel SES/SMTP sama dengan `email-relay`
/// (proses berbeda); configuration set SES dan entri KV kredensial terpisah.
#[derive(Debug, Clone)]
pub struct NoticeEmailConfig {
    /// `DEPLOY_ENV`: `SES_LOCAL_ENDPOINT` hanya diterima bila `local`; `EMAIL_PROVIDER=smtp` di production butuh
    /// `EMAIL_SMTP_PRODUCTION_ACK`.
    pub deploy_env: DeployEnv,
    /// `NOTICE_EMAIL_FROM`: alamat pengirim (terverifikasi SES / kotak surat SMTP; alamat saja).
    pub from_address: String,
    /// `NOTICE_EMAIL_FROM_NAME` (bawaan `Ruang Sehat`): nama tampilan pengirim (ASCII).
    pub from_name: String,
    /// Penyedia (`EMAIL_PROVIDER`, bawaan `ses`). SES: `NOTICE_SES_CONFIGURATION_SET`, `SES_TIMEOUT_MS`,
    /// `SES_CA_FILE`, `SES_LOCAL_ENDPOINT`, `NOTICE_SES_CREDENTIALS_KV_MOUNT`, `NOTICE_SES_CREDENTIALS_KV_PATH` (entri KV
    /// KHUSUS worker dengan kunci IAM SES sendiri, review keamanan S3; tidak boleh sama dengan `SES_CREDENTIALS_KV_PATH`
    /// relay dan hanya dapat dibaca identitas OpenBao worker, `rs-worker.hcl`). SMTP: `SMTP_*` dengan
    /// `NOTICE_SMTP_CREDENTIALS_KV_MOUNT`/`NOTICE_SMTP_CREDENTIALS_KV_PATH` (tidak boleh sama dengan
    /// `SMTP_CREDENTIALS_KV_PATH` relay).
    pub provider: EmailProviderConfig,
    /// `OPENBAO_ADDR`.
    pub openbao_addr: String,
    /// `OPENBAO_TOKEN`: token OpenBao proses worker (rahasia).
    pub openbao_token: Sensitive<String>,
    /// Notifikasi pasien (US-1001): `NOTICE_APP_LINK` (tujuan tombol) dan `NOTICE_SUPPORT_CONTACT` (kaki email).
    /// Keduanya tanpa nilai bawaan; `None` bila salah satunya tidak diisi, sehingga pekerja notifikasi mati
    /// (gagal-tertutup) dan job notifikasi tetap antre (KEPUTUSAN-716).
    pub branding: Option<email_template::Branding>,
    /// Email HR korporat (CR-047 Paket 4, KEPUTUSAN-1292): `NOTICE_CORPORATE_APP_LINK` (member area web korporat)
    /// dan `NOTICE_SUPPORT_CONTACT` yang sama. Tanpa nilai bawaan; `None` bila salah satunya tidak diisi, sehingga
    /// pekerja email korporat mati dan job `notification_corporate_email` tetap antre (gagal-tertutup).
    pub corporate_branding: Option<email_template::Branding>,
    /// Email admin Ruang Sehat (US-1003 bagian admin, US-208 AC8): `NOTICE_BACKOFFICE_APP_LINK` (Back Office) dan
    /// `NOTICE_SUPPORT_CONTACT` yang sama. Tanpa nilai bawaan; `None` bila salah satunya tidak diisi, sehingga pekerja
    /// email admin mati dan job `notification_admin_email` tetap antre (gagal-tertutup, pola KEPUTUSAN-1292).
    pub admin_branding: Option<email_template::Branding>,
    /// Email tenaga kesehatan (US-1003, TD-1003): `NOTICE_PRACTITIONER_APP_LINK` (aplikasi tenaga kesehatan) dan
    /// `NOTICE_SUPPORT_CONTACT` yang sama. Tanpa nilai bawaan; `None` bila salah satunya tidak diisi, sehingga pekerja
    /// email tenaga kesehatan mati dan job `notification_practitioner_email` tetap antre (gagal-tertutup, pola
    /// KEPUTUSAN-1292).
    pub practitioner_branding: Option<email_template::Branding>,
}

/// `SES_TIMEOUT_MS` (bawaan 8000): 1 ms sampai [`ses::MAX_TIMEOUT`] (9 detik), ditolak saat start bila di luar itu.
fn ses_timeout_ms(env: &EnvSource) -> Result<u64, ConfigError> {
    const NAME: &str = "SES_TIMEOUT_MS";
    let ms: u64 = env.optional_or(NAME, 8_000)?;
    if ms == 0 || std::time::Duration::from_millis(ms) > ses::MAX_TIMEOUT {
        return Err(ConfigError::invalid(NAME));
    }
    Ok(ms)
}

/// `NOTICE_APP_LINK` dan `NOTICE_SUPPORT_CONTACT`: nilai yang diisi tetapi tidak valid ditolak saat start.
fn notice_branding(env: &EnvSource) -> Result<Option<email_template::Branding>, ConfigError> {
    branding_from(env, "NOTICE_APP_LINK")
}

/// `NOTICE_CORPORATE_APP_LINK` dan `NOTICE_SUPPORT_CONTACT` (email HR korporat); aturan sama dengan
/// [`notice_branding`].
fn notice_corporate_branding(
    env: &EnvSource,
) -> Result<Option<email_template::Branding>, ConfigError> {
    branding_from(env, "NOTICE_CORPORATE_APP_LINK")
}

/// `NOTICE_BACKOFFICE_APP_LINK` dan `NOTICE_SUPPORT_CONTACT` (email admin Ruang Sehat); aturan sama dengan
/// [`notice_branding`].
fn notice_admin_branding(env: &EnvSource) -> Result<Option<email_template::Branding>, ConfigError> {
    branding_from(env, "NOTICE_BACKOFFICE_APP_LINK")
}

/// `NOTICE_PRACTITIONER_APP_LINK` dan `NOTICE_SUPPORT_CONTACT` (email tenaga kesehatan); aturan sama dengan
/// [`notice_branding`].
fn notice_practitioner_branding(
    env: &EnvSource,
) -> Result<Option<email_template::Branding>, ConfigError> {
    branding_from(env, "NOTICE_PRACTITIONER_APP_LINK")
}

fn branding_from(
    env: &EnvSource,
    link_name: &'static str,
) -> Result<Option<email_template::Branding>, ConfigError> {
    const CONTACT: &str = "NOTICE_SUPPORT_CONTACT";
    let link = match env.optional_or(link_name, String::new())? {
        v if v.is_empty() => None,
        v => Some(email_template::AppLink::new(&v).map_err(|_| ConfigError::invalid(link_name))?),
    };
    let support = match env.optional_or(CONTACT, String::new())? {
        v if v.is_empty() => None,
        v => Some(
            email_template::SupportContact::new(&v).map_err(|_| ConfigError::invalid(CONTACT))?,
        ),
    };
    Ok(link
        .zip(support)
        .map(|(app_link, support)| email_template::Branding { app_link, support }))
}

/// Nama tampilan pengirim: ASCII tercetak tanpa karakter khusus header (`"`, `<`, `>`, `\`), 1-64 karakter.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DisplayName(String);

impl std::str::FromStr for DisplayName {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let ok = (1..=64).contains(&s.len())
            && s.bytes()
                .all(|b| (0x20..0x7f).contains(&b) && !matches!(b, b'"' | b'<' | b'>' | b'\\'));
        if ok { Ok(Self(s.to_string())) } else { Err(()) }
    }
}

/// Alamat email pengirim tunggal.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FromAddress(String);

impl std::str::FromStr for FromAddress {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        email_relay::address::Mailbox::parse(s.trim())
            .map(|m| Self(m.as_str().to_string()))
            .ok_or(())
    }
}

/// Path KV kredensial worker (`worker_name`): wajib, dan tidak boleh sama dengan entri `email-relay` (`relay_name`):
/// kredensial worker terpisah (review keamanan S3; berlaku untuk SES dan SMTP).
fn notice_kv_path(
    env: &EnvSource,
    worker_name: &'static str,
    relay_name: &'static str,
) -> Result<String, ConfigError> {
    let path: String = env.required(worker_name)?;
    let relay: String = env.optional_or(relay_name, String::new())?;
    if !relay.is_empty() && relay == path {
        return Err(ConfigError::invalid(worker_name));
    }
    Ok(path)
}

/// Bundel CA bawaan kontainer untuk TLS ke penyedia email.
const DEFAULT_CA_FILE: &str = "/etc/ssl/certs/ca-certificates.crt";
/// Variabel pengakuan penilaian hukum L-16 (CR-059): SMTP Hostinger menyimpan data di Prancis/Jerman, pengecualian
/// "semua di Indonesia" hanya untuk email dan bersyarat L-16. Di production `EMAIL_PROVIDER=smtp` ditolak kecuali
/// variabel ini bernilai tepat [`SMTP_PRODUCTION_ACK_VALUE`].
pub const SMTP_PRODUCTION_ACK: &str = "EMAIL_SMTP_PRODUCTION_ACK";
/// Nilai pengakuan yang diterima.
pub const SMTP_PRODUCTION_ACK_VALUE: &str = "L-16";

/// `EMAIL_PROVIDER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmailProviderKind {
    /// Amazon SES API v2 Jakarta (ADR-026), bawaan.
    Ses,
    /// SMTP kotak surat Hostinger (CR-059).
    Smtp,
}

impl std::str::FromStr for EmailProviderKind {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "ses" => Ok(Self::Ses),
            "smtp" => Ok(Self::Smtp),
            _ => Err(()),
        }
    }
}

/// Pengaturan adaptor SES satu proses.
#[derive(Debug, Clone)]
pub struct SesSettings {
    /// Configuration set SES.
    pub configuration_set: String,
    /// `SES_TIMEOUT_MS` (bawaan 8000, maksimum 9000; < batas tulis Keycloak 10000 ms).
    pub timeout_ms: u64,
    /// `SES_CA_FILE` (bawaan `/etc/ssl/certs/ca-certificates.crt`): CA tepercaya untuk TLS ke SES.
    pub ca_file: PathBuf,
    /// `SES_LOCAL_ENDPOINT` (opsional, hanya `DEPLOY_ENV=local`): tiruan SES HTTPS untuk test.
    pub local_endpoint: Option<String>,
    /// Mount KV v2 kunci SES (bawaan `secret`).
    pub kv_mount: String,
    /// Path rahasia berisi `access_key_id` dan `secret_access_key`.
    pub kv_path: String,
}

/// Pengaturan klien SMTP satu proses (CR-059).
#[derive(Debug, Clone)]
pub struct SmtpSettings {
    /// `SMTP_HOST` (wajib; Hostinger: `smtp.hostinger.com`).
    pub host: String,
    /// `SMTP_PORT` (wajib; Hostinger: 465 untuk `implicit`, 587 untuk `starttls`).
    pub port: u16,
    /// `SMTP_TLS_MODE` (wajib): `implicit` atau `starttls`; tidak ada mode teks polos.
    pub tls_mode: smtp_submit::TlsMode,
    /// `SMTP_CA_FILE` (bawaan `/etc/ssl/certs/ca-certificates.crt`): CA tepercaya untuk TLS ke server SMTP.
    pub ca_file: PathBuf,
    /// `SMTP_TIMEOUT_MS` (bawaan 8000, maksimum 9000; < batas tulis Keycloak 10000 ms).
    pub timeout_ms: u64,
    /// Mount KV v2 kredensial SMTP (bawaan `secret`).
    pub kv_mount: String,
    /// Path rahasia berisi `username` dan `password`.
    pub kv_path: String,
}

/// Penyedia email terpilih beserta pengaturannya.
#[derive(Debug, Clone)]
pub enum EmailProviderConfig {
    /// Amazon SES API v2.
    Ses(SesSettings),
    /// SMTP kotak surat.
    Smtp(SmtpSettings),
}

/// `EMAIL_PROVIDER` (bawaan `ses`, sehingga tidak ada yang berubah diam-diam). `smtp` di production ditolak kecuali
/// [`SMTP_PRODUCTION_ACK`] = [`SMTP_PRODUCTION_ACK_VALUE`] (penilaian hukum L-16). Nilai pengakuan lain selalu
/// ditolak (cegah salah ketik dianggap setuju).
fn email_provider_kind(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<EmailProviderKind, ConfigError> {
    let kind: EmailProviderKind = env.optional_or("EMAIL_PROVIDER", EmailProviderKind::Ses)?;
    let ack: String = env.optional_or(SMTP_PRODUCTION_ACK, String::new())?;
    if !ack.is_empty() && ack != SMTP_PRODUCTION_ACK_VALUE {
        return Err(ConfigError::invalid(SMTP_PRODUCTION_ACK));
    }
    if kind == EmailProviderKind::Smtp && deploy_env == DeployEnv::Production && ack.is_empty() {
        return Err(ConfigError::invalid(SMTP_PRODUCTION_ACK));
    }
    Ok(kind)
}

/// `SES_LOCAL_ENDPOINT`: endpoint selain SES Jakarta hanya untuk tiruan SES lokal (ADR-026: region ap-southeast-3).
/// Diperiksa apa pun penyedianya (gagal-tertutup).
fn ses_local_endpoint(
    env: &EnvSource,
    deploy_env: DeployEnv,
) -> Result<Option<String>, ConfigError> {
    match env.optional_or("SES_LOCAL_ENDPOINT", String::new())? {
        v if v.is_empty() => Ok(None),
        _ if deploy_env != DeployEnv::Local => Err(ConfigError::invalid("SES_LOCAL_ENDPOINT")),
        v => Ok(Some(v)),
    }
}

/// `SMTP_HOST`, `SMTP_PORT`, `SMTP_TLS_MODE`, `SMTP_CA_FILE`, `SMTP_TIMEOUT_MS`; nilai tidak valid ditolak saat start
/// tanpa mencetak nilai.
fn smtp_settings(
    env: &EnvSource,
    kv_mount: String,
    kv_path: String,
) -> Result<SmtpSettings, ConfigError> {
    let host: String = env.required("SMTP_HOST")?;
    if !smtp_submit::valid_host(&host) {
        return Err(ConfigError::invalid("SMTP_HOST"));
    }
    let port: u16 = env.required("SMTP_PORT")?;
    if port == 0 {
        return Err(ConfigError::invalid("SMTP_PORT"));
    }
    let timeout_ms: u64 = env.optional_or("SMTP_TIMEOUT_MS", 8_000)?;
    if timeout_ms == 0 || std::time::Duration::from_millis(timeout_ms) > smtp_submit::MAX_TIMEOUT {
        return Err(ConfigError::invalid("SMTP_TIMEOUT_MS"));
    }
    Ok(SmtpSettings {
        host,
        port,
        tls_mode: env.required("SMTP_TLS_MODE")?,
        ca_file: env.optional_or("SMTP_CA_FILE", PathBuf::from(DEFAULT_CA_FILE))?,
        timeout_ms,
        kv_mount,
        kv_path,
    })
}

impl NoticeEmailConfig {
    /// Memuat dari sumber. Opsional: tanpa `NOTICE_EMAIL_FROM` email aplikasi tidak dikirim (job "Anda sudah
    /// punya akun" tetap antre) dan tidak ada variabel lain yang diwajibkan; bila diisi, semuanya wajib lengkap
    /// (gagal cepat tanpa mencetak nilai).
    pub fn load(env: &EnvSource) -> Result<Option<Self>, ConfigError> {
        if env
            .optional_or("NOTICE_EMAIL_FROM", String::new())?
            .is_empty()
        {
            return Ok(None);
        }
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        let ses_local_endpoint = ses_local_endpoint(env, deploy_env)?;
        let provider = match email_provider_kind(env, deploy_env)? {
            EmailProviderKind::Ses => EmailProviderConfig::Ses(SesSettings {
                configuration_set: env.required("NOTICE_SES_CONFIGURATION_SET")?,
                timeout_ms: ses_timeout_ms(env)?,
                ca_file: env.optional_or("SES_CA_FILE", PathBuf::from(DEFAULT_CA_FILE))?,
                local_endpoint: ses_local_endpoint,
                kv_mount: env
                    .optional_or("NOTICE_SES_CREDENTIALS_KV_MOUNT", "secret".to_string())?,
                kv_path: notice_kv_path(
                    env,
                    "NOTICE_SES_CREDENTIALS_KV_PATH",
                    "SES_CREDENTIALS_KV_PATH",
                )?,
            }),
            EmailProviderKind::Smtp => EmailProviderConfig::Smtp(smtp_settings(
                env,
                env.optional_or("NOTICE_SMTP_CREDENTIALS_KV_MOUNT", "secret".to_string())?,
                notice_kv_path(
                    env,
                    "NOTICE_SMTP_CREDENTIALS_KV_PATH",
                    "SMTP_CREDENTIALS_KV_PATH",
                )?,
            )?),
        };
        let from: FromAddress = env.required("NOTICE_EMAIL_FROM")?;
        let name: DisplayName =
            env.optional_or("NOTICE_EMAIL_FROM_NAME", DisplayName("Ruang Sehat".into()))?;
        Ok(Some(Self {
            deploy_env,
            from_address: from.0,
            from_name: name.0,
            provider,
            openbao_addr: env.required("OPENBAO_ADDR")?,
            openbao_token: env.required_secret("OPENBAO_TOKEN")?,
            branding: notice_branding(env)?,
            corporate_branding: notice_corporate_branding(env)?,
            admin_branding: notice_admin_branding(env)?,
            practitioner_branding: notice_practitioner_branding(env)?,
        }))
    }

    /// Nilai header `From`.
    pub fn from_header(&self) -> String {
        format!("{} <{}>", self.from_name, self.from_address)
    }
}

/// Konfigurasi `rs-backend worker` (F1-T34): login `rs_worker` ke `ruang_sehat` dan pengambil event Keycloak
/// (ADR-011 butir 10). Proses ini tidak memegang kredensial relay/penulis audit (ADR-009 butir 3).
#[derive(Debug, Clone)]
pub struct WorkerConfig {
    /// `LOG_LEVEL` (dan `HTTP_BIND`, tidak dipakai proses ini).
    pub base: BaseConfig,
    /// `WORKER_DATABASE_URL`: login `rs_worker` (anggota `rs_app`) ke `ruang_sehat` (rahasia).
    pub database_url: Sensitive<String>,
    /// Pengambil event Keycloak (`KEYCLOAK_ADMIN_URL`, `KEYCLOAK_EVENT_*`).
    pub keycloak_events: KeycloakEventConfig,
    /// `WORKER_VALKEY_URL`: Valkey aplikasi yang sama dengan `API_VALKEY_URL`, untuk menyalin pencabutan sesi
    /// dari event LOGOUT Keycloak (TD-27; rahasia). Valkey mati tidak menghentikan pengambil: pencabutan tetap
    /// di PostgreSQL dan API memakai jalur cadangan (RT-18).
    pub valkey_url: Sensitive<String>,
    /// `WORKER_VALKEY_OP_TIMEOUT_MS` (bawaan `valkey::DEFAULT_OP_TIMEOUT_MS`).
    pub valkey_op_timeout_ms: u64,
    /// Worker IdP (ADR-030): realm `IDP_WORKER_REALMS`; rahasia klien `manage-users` dibaca dari OpenBao KV saat
    /// start, tidak dari lingkungan. `ApiConfig` tidak punya padanannya (KEPUTUSAN-305).
    pub idp: IdpWorkerConfig,
    /// Email aplikasi "Anda sudah punya akun" lewat SES (F1-T50, US-101 AC3, ADR-026 butir 7); `None` bila
    /// `NOTICE_EMAIL_FROM` tidak diisi.
    pub notice_email: Option<NoticeEmailConfig>,
    /// Pembersihan pendaftaran pasien yang tidak diaktivasi (F1-T50, `[USER]` S1): `PATIENT_REGISTRATION_EXPIRY_*`.
    pub registration_expiry: ExpirySettings,
    /// `CORPORATE_RECOVERY_ENABLED` (bawaan `false`): eksekusi pemulihan akses HR. Hidup hanya bila build ini punya
    /// pelaksana reset faktor WhatsApp (A32-T14); bila tidak, start gagal (KEPUTUSAN-946, -960; TD-242). Nilai `true`
    /// juga menuntut `DEPLOY_ENV` non-production (KEPUTUSAN-980).
    pub corporate_recovery_enabled: bool,
    /// Masa tunggu dan kedaluwarsa pemulihan (`CORPORATE_RECOVERY_*`), sama dengan `ApiConfig` (A32-T13b bagian 3e).
    pub corporate_recovery_timings: RecoveryTimings,
    /// `CORPORATE_RECOVERY_CANCEL_URL` (A32-T14 B8b, rancangan §4.3 butir 6, KEPUTUSAN-1006): URL dasar halaman batal
    /// untuk tautan email pemilik (`<url>#t=<token>`). `None` bila tidak diisi: pekerja pemberitahuan pemulihan mati
    /// (gagal-tertutup, job tetap antre dan eksekusi menunggu email pemilik). `https://` wajib di luar `local`.
    pub corporate_recovery_cancel_url: Option<CancelUrl>,
    /// Email ubah email pasien (F1-T57): `EMAIL_CHANGE_LINK_URL` (URL dasar halaman App Links, `<url>#t=<token>`;
    /// `https://` wajib di luar `local`) dan `NOTICE_SUPPORT_CONTACT` versi ASCII untuk pemberitahuan ke email lama.
    /// Yang tidak diisi = jenis job email itu tidak diambil (gagal-tertutup, job tetap antre).
    pub email_change_notices: crate::modules::identity::api::EmailChangeNoticeSettings,
    /// Pekerja email undangan peserta korporat (US-1908, lihat `load_invitation_worker`). `None` = pengiriman mati.
    pub corporate_invitation_worker: Option<InvitationWorkerSettings>,
    /// Rekonsiliasi harian pembayaran korporat (US-1924): penyedia yang sama dengan `ApiConfig::corporate_payments`
    /// (variabel yang sama). `None` = job harian mati. Mode simulasi menuntut `DEPLOY_ENV` terisi dan bukan
    /// `production` (KEPUTUSAN-1773; gagal-tertutup).
    pub corporate_payments: Option<CorporatePaymentSettings>,
    /// Pembayaran pesanan pasien untuk job kedaluwarsa PB-07 (TD-749 butir d): penyedia yang sama dengan
    /// `ApiConfig::patient_payments` (variabel yang sama), hanya untuk membatalkan instruksi yang ditutup di penyedia.
    /// `None` = job tetap berjalan tanpa pembatalan di penyedia. Mode simulasi menuntut `DEPLOY_ENV` terisi dan bukan
    /// `production` (KEPUTUSAN-1797; gagal-tertutup).
    pub patient_payments: Option<PatientPaymentSettings>,
    /// Pekerja outbox integrasi keluar ke rekanan (TD-1320, bagian TD-732/TD-749 butir b): `None` = mati (bawaan;
    /// pesan tetap antre di outbox). Lihat [`load_partner_delivery`].
    pub partner_delivery: Option<PartnerDeliveryConfig>,
    /// `CONSULTATION_NO_SHOW_ENABLED` (bawaan `false`): pekerja ketidakhadiran dan "Selesai" sesi konsultasi (US-307
    /// AC1–AC3, US-305 AC4/US-306 AC3). Lihat [`load_consultation_no_show`].
    pub consultation_no_show_enabled: bool,
}

/// `CONSULTATION_NO_SHOW_ENABLED` (bawaan `false`): pekerja ketidakhadiran sesi konsultasi (US-307 AC1–AC3). Gerbang
/// keras: jalur bergabung tenaga kesehatan belum ada (TD-2859; hanya pasien yang mencatat bergabung), sehingga pekerja
/// yang menyala akan menjadikan setiap sesi "Tenaga kesehatan tidak hadir" dengan refund RF-04 dan kewajiban klinik yang
/// immutable. Hidup menuntut `DEPLOY_ENV` terisi dan bukan `production` (pola [`load_partner_delivery`],
/// KEPUTUSAN-980); `DEPLOY_ENV` yang diisi selalu diurai (nilai tidak dikenal menggagalkan start walau flag mati).
fn load_consultation_no_show(env: &EnvSource) -> Result<bool, ConfigError> {
    const NAME: &str = "CONSULTATION_NO_SHOW_ENABLED";
    let deploy_env = match env.required::<DeployEnv>("DEPLOY_ENV") {
        Err(e) if e.kind() != ConfigErrorKind::Missing => return Err(e),
        parsed => parsed,
    };
    if !env.optional_or(NAME, false)? {
        return Ok(false);
    }
    match deploy_env? {
        DeployEnv::Production => Err(ConfigError::invalid(NAME)),
        DeployEnv::Local | DeployEnv::Staging => Ok(true),
    }
}

/// Pekerja outbox integrasi keluar proses `worker` (TD-1320): keyring DEK untuk membuka rahasia penandatangan klien
/// integrasi (wadah `integration_client`) dan CA tepercaya untuk HTTPS ke endpoint rekanan.
#[derive(Clone)]
pub struct PartnerDeliveryConfig {
    /// `OPENBAO_ADDR` (sama dengan worker IdP).
    pub openbao_addr: String,
    /// `OPENBAO_TOKEN`: token identitas proses worker yang sudah ada (rahasia). Membuka DEK menuntut hak `decrypt` kunci
    /// Transit `WORKER_DEK_TRANSIT_KEY` pada policy `rs-worker` (belum diberikan; keputusan keamanan TD-740 butir c).
    pub openbao_token: Sensitive<String>,
    /// `WORKER_DEK_TRANSIT_MOUNT` (bawaan `transit`).
    pub transit_mount: String,
    /// `WORKER_DEK_TRANSIT_KEY` (bawaan `rs-dek-kek`, KEK yang sama dengan proses `api`).
    pub transit_key: String,
    /// `WORKER_DEK_CACHE_TTL_SECONDS` (1..=3600, wajib eksplisit seperti `API_DEK_CACHE_TTL_SECONDS`).
    pub dek_cache_ttl: DekCacheTtl,
    /// `WORKER_DEK_CACHE_CAPACITY` (1..=100000, wajib eksplisit).
    pub dek_cache_capacity: DekCacheCapacity,
    /// `PARTNER_CA_FILE` (bawaan `/etc/ssl/certs/ca-certificates.crt`): CA tepercaya untuk HTTPS ke rekanan.
    pub ca_file: PathBuf,
}

impl std::fmt::Debug for PartnerDeliveryConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PartnerDeliveryConfig")
            .field("openbao_addr", &self.openbao_addr)
            .field("transit_mount", &self.transit_mount)
            .field("transit_key", &self.transit_key)
            .field("dek_cache_ttl", &self.dek_cache_ttl)
            .field("dek_cache_capacity", &self.dek_cache_capacity)
            .field("ca_file", &self.ca_file)
            .finish_non_exhaustive()
    }
}

/// `PARTNER_DELIVERY_ENABLED` (bawaan `false`): pekerja outbox integrasi keluar (TD-1320). Mati = `None` tanpa membaca
/// variabel lain (gagal-aman: pesan tetap antre, tidak ada yang terkirim). Hidup menuntut `DEPLOY_ENV` terisi dan
/// bukan `production` (pola KEPUTUSAN-980): sebelum production, keputusan keamanan hak dekripsi DEK proses worker
/// (TD-740 butir c) dan gerbang data peserta korporat nyata G-26 (TD-144) wajib selesai lebih dulu. `DEPLOY_ENV` yang
/// diisi selalu diurai (nilai tidak dikenal menggagalkan start walau flag mati).
fn load_partner_delivery(env: &EnvSource) -> Result<Option<PartnerDeliveryConfig>, ConfigError> {
    let deploy_env = match env.required::<DeployEnv>("DEPLOY_ENV") {
        Err(e) if e.kind() != ConfigErrorKind::Missing => return Err(e),
        parsed => parsed,
    };
    if !env.optional_or("PARTNER_DELIVERY_ENABLED", false)? {
        return Ok(None);
    }
    match deploy_env? {
        DeployEnv::Production => Err(ConfigError::invalid("PARTNER_DELIVERY_ENABLED")),
        DeployEnv::Local | DeployEnv::Staging => Ok(Some(PartnerDeliveryConfig {
            openbao_addr: env.required("OPENBAO_ADDR")?,
            openbao_token: env.required_secret("OPENBAO_TOKEN")?,
            transit_mount: env.optional_or("WORKER_DEK_TRANSIT_MOUNT", "transit".to_string())?,
            transit_key: env.optional_or("WORKER_DEK_TRANSIT_KEY", "rs-dek-kek".to_string())?,
            dek_cache_ttl: env.required("WORKER_DEK_CACHE_TTL_SECONDS")?,
            dek_cache_capacity: env.required("WORKER_DEK_CACHE_CAPACITY")?,
            ca_file: env.optional_or("PARTNER_CA_FILE", PathBuf::from(DEFAULT_CA_FILE))?,
        })),
    }
}

impl WorkerConfig {
    /// Memuat dari sumber; gagal cepat tanpa mencetak nilai.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        Ok(Self {
            base: BaseConfig::load(env)?,
            database_url: env.required_secret("WORKER_DATABASE_URL")?,
            keycloak_events: KeycloakEventConfig::load(env)?,
            valkey_url: env.required_secret("WORKER_VALKEY_URL")?,
            valkey_op_timeout_ms: env
                .optional_or("WORKER_VALKEY_OP_TIMEOUT_MS", valkey::DEFAULT_OP_TIMEOUT_MS)?,
            idp: IdpWorkerConfig::load(env)?,
            notice_email: NoticeEmailConfig::load(env)?,
            registration_expiry: ExpirySettings::load(env)?,
            corporate_recovery_enabled: worker_recovery_flag(env)?,
            corporate_recovery_timings: load_recovery_timings(env)?,
            corporate_recovery_cancel_url: recovery_cancel_url(env)?,
            email_change_notices: email_change_notices(env)?,
            corporate_invitation_worker: load_invitation_worker(env)?,
            corporate_payments: load_worker_corporate_payments(env)?,
            patient_payments: load_worker_patient_payments(env)?,
            partner_delivery: load_partner_delivery(env)?,
            consultation_no_show_enabled: load_consultation_no_show(env)?,
        })
    }
}

/// Pembayaran pasien untuk job kedaluwarsa worker (TD-749 butir d). `DEPLOY_ENV` worker boleh tidak diisi selama
/// `PATIENT_PAYMENT_GATEWAY` mati; bila hidup, `DEPLOY_ENV` wajib dan aturan [`load_patient_payments`] berlaku.
fn load_worker_patient_payments(
    env: &EnvSource,
) -> Result<Option<PatientPaymentSettings>, ConfigError> {
    if matches!(
        optional_text(env, "PATIENT_PAYMENT_GATEWAY")?.as_deref(),
        None | Some("off")
    ) {
        return Ok(None);
    }
    let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
    load_patient_payments(env, deploy_env)
}

/// Pembayaran korporat untuk job rekonsiliasi worker (US-1924). `DEPLOY_ENV` worker boleh tidak diisi selama
/// `CORPORATE_PAYMENT_GATEWAY` mati; bila hidup, `DEPLOY_ENV` wajib dan aturan [`load_corporate_payments`] berlaku.
fn load_worker_corporate_payments(
    env: &EnvSource,
) -> Result<Option<CorporatePaymentSettings>, ConfigError> {
    if matches!(
        optional_text(env, "CORPORATE_PAYMENT_GATEWAY")?.as_deref(),
        None | Some("off")
    ) {
        return Ok(None);
    }
    let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
    load_corporate_payments(env, deploy_env)
}

/// `EMAIL_CHANGE_LINK_URL` dan `NOTICE_SUPPORT_CONTACT` untuk email ubah email pasien (F1-T57). URL diisi tetapi tidak
/// sah menggagalkan start tanpa mencetak nilai. Kontak non-ASCII tidak dipakai untuk email 7bit ini (`None`).
fn email_change_notices(
    env: &EnvSource,
) -> Result<crate::modules::identity::api::EmailChangeNoticeSettings, ConfigError> {
    use crate::modules::identity::api::{
        EmailChangeLinkUrl, EmailChangeNoticeSettings, SupportText,
    };
    const NAME: &str = "EMAIL_CHANGE_LINK_URL";
    let value: String = env.optional_or(NAME, String::new())?;
    let link_url = if value.is_empty() {
        None
    } else {
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        Some(
            EmailChangeLinkUrl::parse(&value, deploy_env == DeployEnv::Local)
                .map_err(|_| ConfigError::invalid(NAME))?,
        )
    };
    let contact: String = env.optional_or("NOTICE_SUPPORT_CONTACT", String::new())?;
    let support = SupportText::parse(&contact);
    // Review keamanan US-105 catatan 4: tanpa kontak, pemberitahuan ke email lama (sebelum dan sesudah perubahan) tidak
    // terkirim sementara worker IdP tetap dapat mengganti email. Di luar `local` (termasuk `DEPLOY_ENV` tidak diisi,
    // gagal-tertutup) worker tidak start.
    if support.is_none() {
        let local = matches!(
            env.required::<DeployEnv>("DEPLOY_ENV"),
            Ok(DeployEnv::Local)
        );
        if !local {
            return Err(ConfigError::invalid("NOTICE_SUPPORT_CONTACT"));
        }
    }
    // US-207 AC5: URL dasar tautan konfirmasi atur ulang faktor kedua pasien; aturan sama dengan EMAIL_CHANGE_LINK_URL.
    const RESET_NAME: &str = "PATIENT_FACTOR_RESET_LINK_URL";
    let reset_value: String = env.optional_or(RESET_NAME, String::new())?;
    let factor_reset_link_url = if reset_value.is_empty() {
        None
    } else {
        let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
        Some(
            EmailChangeLinkUrl::parse(&reset_value, deploy_env == DeployEnv::Local)
                .map_err(|_| ConfigError::invalid(RESET_NAME))?,
        )
    };
    Ok(EmailChangeNoticeSettings {
        link_url,
        support,
        factor_reset_link_url,
    })
}

/// `CORPORATE_RECOVERY_CANCEL_URL` (A32-T14 B8b): kosong = `None`; diisi = `DEPLOY_ENV` wajib dan `https://` wajib
/// kecuali `local` (rancangan §4.3 butir 6). Nilai tidak sah menggagalkan start tanpa mencetak nilai.
fn recovery_cancel_url(env: &EnvSource) -> Result<Option<CancelUrl>, ConfigError> {
    const NAME: &str = "CORPORATE_RECOVERY_CANCEL_URL";
    let value: String = env.optional_or(NAME, String::new())?;
    if value.is_empty() {
        return Ok(None);
    }
    let deploy_env: DeployEnv = env.required("DEPLOY_ENV")?;
    CancelUrl::parse(&value, deploy_env == DeployEnv::Local)
        .map(Some)
        .map_err(|_| ConfigError::invalid(NAME))
}

/// Penjaga start worker (review keamanan L-3, KEPUTUSAN-946, -960): flag pemulihan hidup tanpa pelaksana job
/// `idp_reset_wa_factor` akan menandai permintaan `executed` tanpa reset faktor, jadi start ditolak.
fn worker_recovery_flag(env: &EnvSource) -> Result<bool, ConfigError> {
    check_worker_recovery_flag(
        env,
        crate::modules::identity::api::wa_reset_handler_available(),
    )
}

/// Penjaga flag pemulihan worker. Lapis kedua di samping pelaksana reset faktor (review keamanan 07774a0 L-1,
/// KEPUTUSAN-980; padanan `ApiConfig`, TD-242): flag hidup menuntut `DEPLOY_ENV` terisi dan bukan `production`
/// (kosong atau tidak dikenal = start gagal, gagal-tertutup). `DEPLOY_ENV` yang diisi selalu diurai (KEPUTUSAN-998),
/// jadi nilai kosong atau tidak dikenal menggagalkan start walau flag mati; hanya `DEPLOY_ENV` yang tidak diisi sama
/// sekali yang diterima selama flag mati.
fn check_worker_recovery_flag(
    env: &EnvSource,
    wa_reset_handler_available: bool,
) -> Result<bool, ConfigError> {
    // Galat selain `Missing` langsung menggagalkan start; `Missing` disimpan dan baru dikembalikan bila flag hidup.
    let deploy_env = match env.required::<DeployEnv>("DEPLOY_ENV") {
        Err(e) if e.kind() != ConfigErrorKind::Missing => return Err(e),
        parsed => parsed,
    };
    let enabled = env.optional_or("CORPORATE_RECOVERY_ENABLED", false)?;
    if !enabled {
        return Ok(false);
    }
    if !wa_reset_handler_available {
        return Err(ConfigError::invalid("CORPORATE_RECOVERY_ENABLED"));
    }
    match deploy_env? {
        DeployEnv::Production => Err(ConfigError::invalid("CORPORATE_RECOVERY_ENABLED")),
        DeployEnv::Local | DeployEnv::Staging => Ok(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use observability::ConfigErrorKind;

    #[test]
    fn audit_relay_requires_both_credentials_and_bounds_batch_size() {
        let ok = EnvSource::from_pairs([
            (
                "AUDIT_RELAY_DATABASE_URL",
                "postgres://relay@localhost/ruang_sehat",
            ),
            (
                "AUDIT_WRITER_DATABASE_URL",
                "postgres://writer@localhost/ruang_sehat_audit",
            ),
            ("AUDIT_ANCHOR_DIR", "/var/lib/ruang-sehat/anchor"),
            ("DEPLOY_ENV", "local"),
        ]);
        let c = AuditRelayConfig::load(&ok).unwrap();
        assert_eq!(c.batch_size.get(), 50);
        assert_eq!((c.poll_ms, c.retry_ms), (1_000, 5_000));
        assert_eq!(c.anchor_interval_secs, 3_600);
        // Debug tidak membocorkan URL berkredensial.
        assert!(!format!("{c:?}").contains("postgres://"));

        let missing = EnvSource::from_pairs([("AUDIT_RELAY_DATABASE_URL", "postgres://x")]);
        let e = AuditRelayConfig::load(&missing).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Missing, "AUDIT_WRITER_DATABASE_URL")
        );

        for bad in ["0", "65", "-1", "x"] {
            let env = EnvSource::from_pairs([
                ("AUDIT_RELAY_DATABASE_URL", "postgres://x"),
                ("AUDIT_WRITER_DATABASE_URL", "postgres://y"),
                ("AUDIT_RELAY_BATCH_SIZE", bad),
                ("AUDIT_ANCHOR_DIR", "/tmp/a"),
                ("DEPLOY_ENV", "local"),
            ]);
            let e = AuditRelayConfig::load(&env).unwrap_err();
            assert_eq!(e.kind(), ConfigErrorKind::Invalid, "batch {bad}");
        }
    }

    #[test]
    fn audit_verify_needs_verifier_credential_and_anchor_dir() {
        let ok = EnvSource::from_pairs([
            (
                "AUDIT_VERIFIER_DATABASE_URL",
                "postgres://verifier@localhost/a",
            ),
            ("AUDIT_ANCHOR_DIR", "/var/lib/ruang-sehat/anchor"),
            ("DEPLOY_ENV", "local"),
        ]);
        let c = AuditVerifyConfig::load(&ok).unwrap();
        assert_eq!(
            (c.interval_secs, c.retry_ms, c.once),
            (86_400, 60_000, false)
        );
        assert!(!format!("{c:?}").contains("postgres://"));
        let no_dir =
            EnvSource::from_pairs([("AUDIT_VERIFIER_DATABASE_URL", "postgres://verifier@x/a")]);
        assert_eq!(
            AuditVerifyConfig::load(&no_dir).unwrap_err().name(),
            "AUDIT_ANCHOR_DIR"
        );
        let bad_once = EnvSource::from_pairs([
            ("AUDIT_VERIFIER_DATABASE_URL", "postgres://verifier@x/a"),
            ("AUDIT_ANCHOR_DIR", "/tmp/a"),
            ("DEPLOY_ENV", "local"),
            ("AUDIT_VERIFY_ONCE", "ya"),
        ]);
        assert_eq!(
            AuditVerifyConfig::load(&bad_once).unwrap_err().kind(),
            ConfigErrorKind::Invalid
        );
    }

    #[test]
    fn file_anchor_store_is_rejected_outside_local() {
        for deploy in [Some("staging"), Some("production"), Some("Local"), None] {
            let mut relay = vec![
                ("AUDIT_RELAY_DATABASE_URL", "postgres://x"),
                ("AUDIT_WRITER_DATABASE_URL", "postgres://y"),
                ("AUDIT_ANCHOR_DIR", "/tmp/a"),
            ];
            let mut verify = vec![
                ("AUDIT_VERIFIER_DATABASE_URL", "postgres://z"),
                ("AUDIT_ANCHOR_DIR", "/tmp/a"),
            ];
            if let Some(d) = deploy {
                relay.push(("DEPLOY_ENV", d));
                verify.push(("DEPLOY_ENV", d));
            }
            let e = AuditRelayConfig::load(&EnvSource::from_pairs(relay)).unwrap_err();
            assert_eq!(e.name(), "DEPLOY_ENV", "{deploy:?}");
            let e = AuditVerifyConfig::load(&EnvSource::from_pairs(verify)).unwrap_err();
            assert_eq!(e.name(), "DEPLOY_ENV", "{deploy:?}");
        }
    }

    fn api_env(extra: &[(&'static str, &'static str)]) -> EnvSource {
        let mut all = vec![
            ("API_DATABASE_URL", "postgres://127.0.0.1:15432/ruang_sehat"),
            ("API_VALKEY_URL", "redis://127.0.0.1:16379"),
            (
                "AUTH_ADMIN_ISSUER",
                "https://auth.ruang-sehat.invalid/realms/admin",
            ),
            (
                "AUTH_ADMIN_JWKS_URL",
                "http://127.0.0.1:18081/realms/admin/protocol/openid-connect/certs",
            ),
            ("AUTH_ADMIN_AUDIENCE", "rs-backoffice-api"),
            (
                "AUTH_PATIENT_ISSUER",
                "https://auth.ruang-sehat.invalid/realms/pasien",
            ),
            (
                "AUTH_PATIENT_JWKS_URL",
                "http://127.0.0.1:18081/realms/pasien/protocol/openid-connect/certs",
            ),
            ("AUTH_PATIENT_AUDIENCE", "rs-patient-api"),
            (
                "AUTH_CORPORATE_ISSUER",
                "https://auth.ruang-sehat.invalid/realms/korporat",
            ),
            (
                "AUTH_CORPORATE_JWKS_URL",
                "http://127.0.0.1:18081/realms/korporat/protocol/openid-connect/certs",
            ),
            ("AUTH_CORPORATE_AUDIENCE", "rs-corporate-api"),
            (
                "AUTH_HEALTH_WORKER_ISSUER",
                "https://auth.ruang-sehat.invalid/realms/nakes",
            ),
            (
                "AUTH_HEALTH_WORKER_JWKS_URL",
                "http://127.0.0.1:18081/realms/nakes/protocol/openid-connect/certs",
            ),
            ("AUTH_HEALTH_WORKER_AUDIENCE", "rs-health-worker-api"),
            ("OPENBAO_ADDR", "http://127.0.0.1:18200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis-api"),
            ("NIK_BLIND_INDEX_KV_PATH", "ruang-sehat/blind-index/nik"),
            ("API_DEK_CACHE_TTL_SECONDS", "300"),
            ("API_DEK_CACHE_CAPACITY", "64"),
            ("DEPLOY_ENV", "local"),
            ("OBJECT_STORAGE_ENDPOINT", "http://127.0.0.1:18333"),
            ("OBJECT_STORAGE_REGION", "us-east-1"),
            ("OBJECT_STORAGE_ADDRESSING", "path"),
            ("OBJECT_STORAGE_ACCESS_KEY_ID", "sintetis-lokal-s3-akses"),
            (
                "OBJECT_STORAGE_SECRET_ACCESS_KEY",
                "sintetis-uji-rahasia-0123456789abcdef",
            ),
            ("OBJECT_STORAGE_BUCKET_PREFIX", "rs-local-"),
        ];
        for (k, v) in extra {
            all.retain(|(ek, _)| ek != k);
            all.push((k, v));
        }
        EnvSource::from_pairs(all)
    }

    // trace: ADR-030 langkah 3 (api tanpa rahasia manage-users)
    #[test]
    fn api_config_never_carries_idp_worker_secret() {
        let c = ApiConfig::load(&api_env(&[
            ("IDP_WORKER_REALMS", "korporat"),
            (
                "IDP_WORKER_KV_PATH_KORPORAT",
                "rs/keycloak/korporat/idp-worker",
            ),
            ("IDP_WORKER_CLIENT_SECRET", "rahasia-sintetis-manage-users"),
        ]))
        .unwrap();
        let dump = format!("{c:?}");
        assert!(!dump.contains("rahasia-sintetis-manage-users"));
        assert!(!dump.contains("idp-worker"));
        assert!(!dump.contains("IdpWorker"));
    }

    #[test]
    fn worker_idp_is_disabled_unless_configured_and_then_fails_closed() {
        let base = [
            (
                "WORKER_DATABASE_URL",
                "postgres://rs_worker@127.0.0.1/ruang_sehat",
            ),
            ("WORKER_VALKEY_URL", "redis://127.0.0.1:16379"),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18080"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "s1"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "s2"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "s3"),
        ];
        let c = WorkerConfig::load(&EnvSource::from_pairs(base)).unwrap();
        assert!(!c.idp.enabled());
        let mut with_realm: Vec<(&str, &str)> = base.to_vec();
        with_realm.push(("IDP_WORKER_REALMS", "korporat"));
        let e = WorkerConfig::load(&EnvSource::from_pairs(with_realm.clone())).unwrap_err();
        assert_eq!(e.kind(), ConfigErrorKind::Missing);
        with_realm.push((
            "IDP_WORKER_KV_PATH_KORPORAT",
            "rs/keycloak/korporat/idp-worker",
        ));
        with_realm.push(("OPENBAO_ADDR", "http://127.0.0.1:18200"));
        with_realm.push(("OPENBAO_TOKEN", "token-uji-sintetis-worker"));
        let c = WorkerConfig::load(&EnvSource::from_pairs(with_realm)).unwrap();
        assert!(c.idp.enabled());
        assert!(!format!("{c:?}").contains("token-uji-sintetis-worker"));
    }

    // trace: US-1924 AC1, KEPUTUSAN-1773 (job rekonsiliasi worker: penyedia sama dengan API; simulasi menuntut
    // DEPLOY_ENV non-production, gagal-tertutup)
    #[test]
    fn worker_reconciliation_follows_corporate_payment_mode_and_fails_closed() {
        let base = [
            (
                "WORKER_DATABASE_URL",
                "postgres://rs_worker@127.0.0.1/ruang_sehat",
            ),
            ("WORKER_VALKEY_URL", "redis://127.0.0.1:16379"),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18080"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "s1"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "s2"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "s3"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan"),
        ];
        let load = |extra: &[(&'static str, &'static str)]| {
            let mut v = base.to_vec();
            v.extend_from_slice(extra);
            WorkerConfig::load(&EnvSource::from_pairs(v))
        };
        assert_eq!(load(&[]).unwrap().corporate_payments, None);
        assert_eq!(
            load(&[("CORPORATE_PAYMENT_GATEWAY", "off")])
                .unwrap()
                .corporate_payments,
            None
        );
        let page = (
            "DOKU_SIMULATION_PAGE_URL",
            "https://korporat.demo.invalid/tagihan/simulasi-pembayaran",
        );
        let on = ("CORPORATE_PAYMENT_GATEWAY", "simulation");
        let e = load(&[on, page]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Missing, "DEPLOY_ENV")
        );
        let e = load(&[on, page, ("DEPLOY_ENV", "production")]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_PAYMENT_GATEWAY")
        );
        let e = load(&[
            ("CORPORATE_PAYMENT_GATEWAY", "doku"),
            ("DEPLOY_ENV", "staging"),
        ])
        .unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_PAYMENT_GATEWAY")
        );
        let s = load(&[on, page, ("DEPLOY_ENV", "staging")])
            .unwrap()
            .corporate_payments
            .unwrap();
        assert_eq!(s.max_instruction_minutes, 60);

        // TD-749 butir d: pembayaran pasien worker (pembatalan instruksi di penyedia oleh job kedaluwarsa PB-07).
        assert_eq!(load(&[]).unwrap().patient_payments, None);
        let patient_page = (
            "PATIENT_PAYMENT_SIMULATION_PAGE_URL",
            "https://pasien.demo.invalid/bayar/simulasi",
        );
        let patient_on = ("PATIENT_PAYMENT_GATEWAY", "simulation");
        let e = load(&[patient_on, patient_page]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Missing, "DEPLOY_ENV")
        );
        let e = load(&[patient_on, patient_page, ("DEPLOY_ENV", "production")]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "PATIENT_PAYMENT_GATEWAY")
        );
        let p = load(&[patient_on, patient_page, ("DEPLOY_ENV", "staging")])
            .unwrap()
            .patient_payments
            .unwrap();
        assert_eq!(p.max_instruction_minutes, 60);
    }

    fn otp_env(set: &[(&'static str, &'static str)], drop: &[&str]) -> EnvSource {
        let mut v = std::collections::BTreeMap::from([
            ("DEPLOY_ENV", "local"),
            ("OTP_SENDER", "static"),
            ("OTP_STATIC_CODE", "ZZ9ZZ9"),
            ("OTP_RELAY_BIND", "127.0.0.1:8444"),
            ("OTP_RELAY_TLS_CERT_FILE", "/run/relay/cert.pem"),
            ("OTP_RELAY_TLS_KEY_FILE", "/run/relay/key.pem"),
            ("OTP_RELAY_GLOBAL_PER_MINUTE", "60"),
            ("OPENBAO_ADDR", "http://openbao:8200"),
            ("OPENBAO_TOKEN", "token-uji"),
            ("OTP_RELAY_KV_PATH", "otp-relay/uji"),
        ]);
        v.extend(set.iter().copied());
        v.retain(|k, _| !drop.contains(k));
        EnvSource::from_pairs(v)
    }

    const KV: (&str, &str) = ("OTP_STATIC_CODE_KV_PATH", "otp-relay/kode-uji");

    #[test]
    fn otp_relay_accepts_only_the_intended_combinations() {
        let local = OtpRelayConfig::load(&otp_env(&[], &[])).unwrap();
        assert!(matches!(local.static_code, Some(StaticCodeSource::Env(_))));
        let top = OtpRelayConfig::load(&otp_env(&[("OTP_RELAY_GLOBAL_PER_MINUTE", "5000")], &[]));
        assert_eq!(
            top.unwrap().global_per_minute,
            otp_relay::MAX_GLOBAL_PER_MINUTE
        );
        assert!(!format!("{local:?}").contains("ZZ9ZZ9"));
        for env in ["local", "staging"] {
            let c =
                OtpRelayConfig::load(&otp_env(&[("DEPLOY_ENV", env), KV], &["OTP_STATIC_CODE"]));
            assert!(matches!(
                c.unwrap().static_code,
                Some(StaticCodeSource::Kv(_))
            ));
        }
    }

    // trace: A32-T10 (KEPUTUSAN-4010): `wablas` hanya local/staging, variabelnya hanya bersama `OTP_SENDER=wablas`
    #[test]
    fn otp_relay_wablas_sender_combinations() {
        let wablas = ("OTP_SENDER", "wablas");
        let no_code = ["OTP_STATIC_CODE"];
        for env in ["local", "staging"] {
            let c =
                OtpRelayConfig::load(&otp_env(&[wablas, ("DEPLOY_ENV", env)], &no_code)).unwrap();
            assert_eq!(c.sender, OtpSenderKind::Wablas);
            assert!(c.static_code.is_none());
            let w = c.wablas.unwrap();
            assert_eq!(w.base_url, "https://smg.wablas.com");
            assert_eq!(w.kv_path, "ruang-sehat/otp-relay-wablas");
            assert_eq!(
                w.ca_file,
                PathBuf::from("/etc/ssl/certs/ca-certificates.crt")
            );
        }
        // Tiruan lokal hanya `local`; staging hanya domain WABLAS.
        let fake = ("OTP_WABLAS_BASE_URL", "https://localhost:9443");
        assert!(OtpRelayConfig::load(&otp_env(&[wablas, fake], &no_code)).is_ok());
        let invalid = |set: &[(&'static str, &'static str)], drop: &[&str]| {
            let e = OtpRelayConfig::load(&otp_env(set, drop)).unwrap_err();
            assert_eq!(e.kind(), ConfigErrorKind::Invalid, "{}", e.name());
            e.name().to_string()
        };
        assert_eq!(
            invalid(&[wablas, fake, ("DEPLOY_ENV", "staging")], &no_code),
            "OTP_WABLAS_BASE_URL"
        );
        assert_eq!(
            invalid(
                &[wablas, ("OTP_WABLAS_BASE_URL", "http://smg.wablas.com")],
                &no_code
            ),
            "OTP_WABLAS_BASE_URL"
        );
        // Kode tetap bersama `wablas` ditolak.
        assert_eq!(invalid(&[wablas], &[]), "OTP_STATIC_CODE");
        assert_eq!(invalid(&[wablas, KV], &no_code), "OTP_STATIC_CODE_KV_PATH");
        // Variabel WABLAS tanpa `wablas` ditolak.
        for var in [
            "OTP_WABLAS_BASE_URL",
            "OTP_WABLAS_CA_FILE",
            "OTP_RELAY_WABLAS_KV_PATH",
        ] {
            assert_eq!(invalid(&[(var, "x")], &[]), var);
        }
        let e = OtpRelayConfig::load(&otp_env(
            &[wablas, ("OTP_RELAY_WABLAS_KV_PATH", "")],
            &no_code,
        ))
        .unwrap_err();
        assert_eq!(e.name(), "OTP_RELAY_WABLAS_KV_PATH");
        // Production: `wablas` tidak pernah (lapis 1), juga bersama inbound Meta yang sah.
        let prod = [
            wablas,
            ("DEPLOY_ENV", "production"),
            ("OTP_INBOUND", "meta_cloud_api"),
            ("OTP_WEBHOOK_BIND", "127.0.0.1:8080"),
            ("OTP_META_KV_PATH", "rs/otp-relay/meta-webhook"),
        ];
        assert_eq!(invalid(&prod, &no_code), "OTP_SENDER");
    }

    // trace: ADR-032 butir 4 (penjaga lapis 1: kode tetap mustahil di production)
    #[test]
    fn otp_relay_never_starts_in_production() {
        for (set, drop) in [
            (vec![], vec![]),
            (vec![KV], vec!["OTP_STATIC_CODE"]),
            (vec![KV], vec![]),
            (vec![], vec!["OTP_STATIC_CODE"]),
            (vec![("OTP_STATIC_CODE", "")], vec![]),
            (
                vec![("OTP_STATIC_CODE_KV_PATH", "")],
                vec!["OTP_STATIC_CODE"],
            ),
            (vec![("OTP_SENDER", "whatsapp")], vec![]),
            (vec![("OTP_SENDER", "whatsapp")], vec!["OTP_STATIC_CODE"]),
            (vec![], vec!["OTP_STATIC_CODE", "OTP_SENDER"]),
        ] {
            let mut set = set;
            set.push(("DEPLOY_ENV", "production"));
            let e = OtpRelayConfig::load(&otp_env(&set, &drop)).unwrap_err();
            assert!(e.name().starts_with("OTP_S"), "{}", e.name());
            assert!(!e.to_string().contains("ZZ9ZZ9"));
        }
    }

    // trace: ADR-037 butir 7 (penjaga lapis 1 simulator: tidak pernah di production; nilai di luar daftar gagal)
    #[test]
    fn otp_inbound_simulator_only_in_demo_environments() {
        let off = OtpRelayConfig::load(&otp_env(&[], &[])).unwrap();
        assert_eq!(off.inbound, None);
        let on = OtpRelayConfig::load(&otp_env(&[("OTP_INBOUND", "simulator")], &[])).unwrap();
        assert_eq!(on.inbound, Some(OtpInboundKind::Simulator));
        let staging = OtpRelayConfig::load(&otp_env(
            &[("DEPLOY_ENV", "staging"), KV, ("OTP_INBOUND", "simulator")],
            &["OTP_STATIC_CODE"],
        ))
        .unwrap();
        assert_eq!(staging.inbound, Some(OtpInboundKind::Simulator));
        for v in ["", "Simulator", "whatsapp", "provider", "simulator "] {
            let e = OtpRelayConfig::load(&otp_env(&[("OTP_INBOUND", v)], &[])).unwrap_err();
            assert_eq!(e.name(), "OTP_INBOUND", "{v:?}");
        }
        for (set, drop) in [
            (vec![("OTP_INBOUND", "simulator")], vec!["OTP_STATIC_CODE"]),
            (vec![("OTP_INBOUND", "")], vec!["OTP_STATIC_CODE"]),
        ] {
            let mut set = set;
            set.push(("DEPLOY_ENV", "production"));
            let e = OtpRelayConfig::load(&otp_env(&set, &drop)).unwrap_err();
            assert_eq!(e.name(), "OTP_INBOUND");
        }
    }

    #[test]
    fn otp_relay_fails_closed_by_variable_name() {
        for (set, drop, name) in [
            (vec![], vec!["DEPLOY_ENV"], "DEPLOY_ENV"),
            (vec![("DEPLOY_ENV", "")], vec![], "DEPLOY_ENV"),
            (vec![("DEPLOY_ENV", "Local")], vec![], "DEPLOY_ENV"),
            (vec![("DEPLOY_ENV", "dev")], vec![], "DEPLOY_ENV"),
            (vec![], vec!["OTP_SENDER"], "OTP_SENDER"),
            (vec![("OTP_SENDER", "whatsapp")], vec![], "OTP_SENDER"),
            (vec![("OTP_SENDER", "")], vec![], "OTP_SENDER"),
            (vec![("DEPLOY_ENV", "staging")], vec![], "OTP_STATIC_CODE"),
            (
                vec![("DEPLOY_ENV", "staging"), KV],
                vec![],
                "OTP_STATIC_CODE",
            ),
            (vec![KV], vec![], "OTP_STATIC_CODE"),
            (
                vec![("OTP_STATIC_CODE", "zz9zz9")],
                vec![],
                "OTP_STATIC_CODE",
            ),
            (vec![("OTP_STATIC_CODE", "")], vec![], "OTP_STATIC_CODE"),
            (vec![], vec!["OTP_STATIC_CODE"], "OTP_STATIC_CODE_KV_PATH"),
            (
                vec![("OTP_RELAY_GLOBAL_PER_MINUTE", "0")],
                vec![],
                "OTP_RELAY_GLOBAL_PER_MINUTE",
            ),
            (
                vec![("OTP_RELAY_GLOBAL_PER_MINUTE", "5001")],
                vec![],
                "OTP_RELAY_GLOBAL_PER_MINUTE",
            ),
            (vec![], vec!["OTP_RELAY_KV_PATH"], "OTP_RELAY_KV_PATH"),
            (vec![], vec!["OPENBAO_TOKEN"], "OPENBAO_TOKEN"),
        ] {
            let e = OtpRelayConfig::load(&otp_env(&set, &drop)).unwrap_err();
            assert_eq!(e.name(), name);
            assert!(!e.to_string().contains("ZZ9ZZ9"));
        }
    }

    /// Variabel mode Meta production yang sah (tanpa kode tetap): `OTP_SENDER=none`, `OTP_INBOUND=meta_cloud_api`.
    const META: [(&str, &str); 4] = [
        ("OTP_SENDER", "none"),
        ("OTP_INBOUND", "meta_cloud_api"),
        ("OTP_WEBHOOK_BIND", "0.0.0.0:8080"),
        ("OTP_META_KV_PATH", "rs/otp-relay/meta-webhook"),
    ];

    // trace: ADR-037 butir 8a, TD-785 (production hanya reverse Meta + kode keluar mati; listener publik hanya bila
    // meta_cloud_api)
    #[test]
    fn otp_relay_production_only_with_meta_inbound_and_outbound_disabled() {
        let mut set = META.to_vec();
        set.push(("DEPLOY_ENV", "production"));
        let prod = OtpRelayConfig::load(&otp_env(&set, &["OTP_STATIC_CODE"])).unwrap();
        assert_eq!(prod.demo_env, None);
        assert_eq!(prod.sender, OtpSenderKind::Disabled);
        assert!(prod.static_code.is_none());
        assert_eq!(prod.inbound, Some(OtpInboundKind::MetaCloudApi));
        let w = prod.webhook.unwrap();
        assert_eq!(w.bind.port(), 8080);
        assert_eq!(w.kv_path, "rs/otp-relay/meta-webhook");
        // Local/staging juga boleh memakai Meta (nomor uji), dan `none` boleh tanpa Meta di local.
        for env in ["local", "staging"] {
            let mut s = META.to_vec();
            s.push(("DEPLOY_ENV", env));
            let c = OtpRelayConfig::load(&otp_env(&s, &["OTP_STATIC_CODE"])).unwrap();
            assert!(c.demo_env.is_some());
            assert!(c.webhook.is_some());
        }
        let none_local =
            OtpRelayConfig::load(&otp_env(&[("OTP_SENDER", "none")], &["OTP_STATIC_CODE"]))
                .unwrap();
        assert!(none_local.static_code.is_none() && none_local.webhook.is_none());
        // Production: setiap penyimpangan gagal start dengan nama variabel saja.
        for (extra, drop, name) in [
            (vec![("OTP_SENDER", "static")], vec![], "OTP_SENDER"),
            (vec![], vec!["OTP_SENDER"], "OTP_SENDER"),
            (
                vec![("OTP_STATIC_CODE", "ZZ9ZZ9")],
                vec![],
                "OTP_STATIC_CODE",
            ),
            (vec![KV], vec![], "OTP_STATIC_CODE_KV_PATH"),
            (vec![("OTP_INBOUND", "simulator")], vec![], "OTP_INBOUND"),
            (vec![("OTP_INBOUND", "")], vec![], "OTP_INBOUND"),
            (vec![], vec!["OTP_INBOUND"], "OTP_INBOUND"),
            (vec![], vec!["OTP_WEBHOOK_BIND"], "OTP_WEBHOOK_BIND"),
            (
                vec![("OTP_WEBHOOK_BIND", "127.0.0.1:8444")],
                vec![],
                "OTP_WEBHOOK_BIND",
            ),
            (
                vec![("OTP_WEBHOOK_BIND", "bukan-alamat")],
                vec![],
                "OTP_WEBHOOK_BIND",
            ),
            (vec![], vec!["OTP_META_KV_PATH"], "OTP_META_KV_PATH"),
            (vec![("OTP_META_KV_PATH", "")], vec![], "OTP_META_KV_PATH"),
        ] {
            let mut s: Vec<(&'static str, &'static str)> = META.to_vec();
            s.push(("DEPLOY_ENV", "production"));
            s.extend(extra);
            let mut d = drop;
            if !s.iter().any(|(k, _)| *k == "OTP_STATIC_CODE") {
                d.push("OTP_STATIC_CODE");
            }
            let e = OtpRelayConfig::load(&otp_env(&s, &d)).unwrap_err();
            assert_eq!(e.name(), name);
            assert!(!e.to_string().contains("ZZ9ZZ9"));
        }
        // Variabel listener publik tanpa meta_cloud_api = gagal (listener tidak pernah terbuka tanpa sengaja).
        for (var, value) in [
            ("OTP_WEBHOOK_BIND", "0.0.0.0:8080"),
            ("OTP_META_KV_PATH", "rs/otp-relay/meta-webhook"),
        ] {
            for inbound in [None, Some("simulator")] {
                let mut s = vec![(var, value)];
                if let Some(i) = inbound {
                    s.push(("OTP_INBOUND", i));
                }
                let e = OtpRelayConfig::load(&otp_env(&s, &[])).unwrap_err();
                assert_eq!(e.name(), var);
            }
        }
        // Kode tetap bersama `none` = gagal (tidak ada nilai yang diam-diam diabaikan).
        for (set, name) in [
            (vec![("OTP_SENDER", "none")], "OTP_STATIC_CODE"),
            (vec![("OTP_SENDER", "none"), KV], "OTP_STATIC_CODE_KV_PATH"),
        ] {
            let drop: &[&str] = if name == "OTP_STATIC_CODE" {
                &[]
            } else {
                &["OTP_STATIC_CODE"]
            };
            let e = OtpRelayConfig::load(&otp_env(&set, drop)).unwrap_err();
            assert_eq!(e.name(), name);
        }
    }

    fn email_relay_env(extra: &[(&'static str, &'static str)]) -> EnvSource {
        let mut v = vec![
            ("DEPLOY_ENV", "local"),
            ("EMAIL_RELAY_BIND", "127.0.0.1:2525"),
            ("EMAIL_RELAY_TLS_CERT_FILE", "/run/relay/cert.pem"),
            ("EMAIL_RELAY_TLS_KEY_FILE", "/run/relay/key.pem"),
            (
                "EMAIL_RELAY_ALLOWED_FROM",
                "noreply@uji.invalid, alert@uji.invalid",
            ),
            ("SES_CONFIGURATION_SET", "rs-keycloak"),
            ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis"),
            ("SES_CREDENTIALS_KV_PATH", "ruang-sehat/ses/email-relay"),
        ];
        v.extend_from_slice(extra);
        EnvSource::from_pairs(v)
    }

    #[test]
    fn email_relay_loads_with_defaults_and_hides_token() {
        let c = EmailRelayConfig::load(&email_relay_env(&[])).unwrap();
        assert_eq!(c.allowed_from.0.len(), 2);
        let EmailProviderConfig::Ses(ses) = &c.provider else {
            panic!("bawaan EMAIL_PROVIDER harus ses");
        };
        assert_eq!((ses.timeout_ms, c.max_message_bytes), (8_000, 262_144));
        assert_eq!((c.global_per_minute, c.per_recipient_per_hour), (60, 5));
        assert_eq!(ses.kv_mount, "secret");
        assert!(ses.local_endpoint.is_none());
        assert!(c.relay_settings().validate().is_ok());
        assert!(!format!("{c:?}").contains("token-uji-sintetis"));
    }

    #[test]
    fn email_relay_rejects_invalid_values_by_name() {
        for (k, v) in [
            ("EMAIL_RELAY_ALLOWED_FROM", "bukan-alamat"),
            ("EMAIL_RELAY_ALLOWED_FROM", "a@uji.invalid,,b@uji.invalid"),
            ("EMAIL_RELAY_BIND", "semua"),
            ("DEPLOY_ENV", "dev"),
            ("SES_TIMEOUT_MS", "x"),
            ("SES_TIMEOUT_MS", "0"),
            ("SES_TIMEOUT_MS", "9001"),
        ] {
            let e = EmailRelayConfig::load(&email_relay_env(&[(k, v)])).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, k),
                "{k}={v}"
            );
        }
        let missing = EnvSource::from_pairs([("DEPLOY_ENV", "local")]);
        assert_eq!(
            EmailRelayConfig::load(&missing).unwrap_err().kind(),
            ConfigErrorKind::Missing
        );
    }

    #[test]
    fn ses_local_endpoint_only_in_local() {
        let ok = EmailRelayConfig::load(&email_relay_env(&[(
            "SES_LOCAL_ENDPOINT",
            "https://127.0.0.1:18443",
        )]))
        .unwrap();
        let EmailProviderConfig::Ses(ses) = &ok.provider else {
            panic!("ses");
        };
        assert_eq!(
            ses.local_endpoint.as_deref(),
            Some("https://127.0.0.1:18443")
        );
        for d in ["staging", "production"] {
            let env = EnvSource::from_pairs([
                ("DEPLOY_ENV", d),
                ("SES_LOCAL_ENDPOINT", "https://127.0.0.1:18443"),
            ]);
            let e = EmailRelayConfig::load(&env).unwrap_err();
            assert_eq!(e.name(), "SES_LOCAL_ENDPOINT", "{d}");
        }
    }

    #[test]
    fn defaults() {
        let c = ApiConfig::load(&api_env(&[])).unwrap();
        assert_eq!(c.problem_type_base, DEFAULT_PROBLEM_TYPE_BASE);
        assert_eq!(c.base.http_bind.port(), 8080);
        assert_eq!(c.database_max_connections.get(), 20);
        assert_eq!(c.admin_realm.audience, "rs-backoffice-api");
        assert_eq!(c.patient_realm.audience, "rs-patient-api");
        assert_eq!(c.corporate_realm.audience, "rs-corporate-api");
        assert_eq!(c.health_worker_realm.audience, "rs-health-worker-api");
        // US-1401: tanpa realm `integrasi` Partner Integration API tidak aktif.
        assert_eq!(c.integration_realm, None);
        assert_eq!(
            c.partner_api_rate,
            RateBudget {
                per_source: 120,
                global: 1_200
            }
        );
        assert_eq!(c.identity_keys.transit_mount, "transit");
        assert_eq!(c.identity_keys.transit_key, "rs-dek-kek");
        assert_eq!(c.identity_keys.blind_index_kv_mount, "secret");
        assert_eq!(c.identity_keys.dek_cache_ttl.seconds(), 300);
        assert_eq!(c.identity_keys.dek_cache_capacity.get(), 64);
        assert_eq!(
            c.public_rate,
            RateBudget {
                per_source: 300,
                global: 3_000
            }
        );
        assert!(c.trusted_proxies.is_empty(), "bawaan tanpa proxy tepercaya");
        // Rahasia tidak muncul di Debug (KEPUTUSAN-132).
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("postgres://"), "{dbg}");
        assert!(!dbg.contains("0123456789abcdef"), "{dbg}");
        assert!(!dbg.contains("token-uji-sintetis-api"), "{dbg}");
    }

    // trace: TD-22, KEPUTUSAN-400 (daftar proxy tepercaya; nilai tidak valid = start gagal tanpa mencetak nilai)
    #[test]
    fn trusted_proxy_cidrs_are_parsed_and_invalid_values_fail_start() {
        let c = ApiConfig::load(&api_env(&[(
            "TRUSTED_PROXY_CIDRS",
            "172.30.0.10/32, 10.10.0.0/24",
        )]))
        .unwrap();
        assert_eq!(c.trusted_proxies.len(), 2);
        assert!(!format!("{c:?}").contains("172.30.0.10"));
        for bad in [
            "",
            "0.0.0.0/0",
            "10.0.0.1/8",
            "caddy",
            "10.0.0.0/8,",
            "198.51.100.77:80",
        ] {
            let e = ApiConfig::load(&api_env(&[("TRUSTED_PROXY_CIDRS", bad)])).unwrap_err();
            assert_eq!(e.name(), "TRUSTED_PROXY_CIDRS", "{bad:?}");
            let shown = e.to_string();
            assert!(
                !shown.contains("198.51.100.77") && !shown.contains("caddy"),
                "{shown}"
            );
        }
    }

    // trace: ADR-033 butir 1, 4; TD-125 (rute notifikasi DOKU mati bawaan, terlarang di production sebelum G-25)
    #[test]
    fn doku_notifications_are_off_by_default_bounded_and_forbidden_in_production() {
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        assert_eq!(
            ApiConfig::load(&api_env(&staging))
                .unwrap()
                .payment_notifications,
            None
        );
        let mut on = staging.to_vec();
        on.push(("DOKU_NOTIFICATION_KV_PATH", "ruang-sehat/doku-sandbox"));
        let s = ApiConfig::load(&api_env(&on))
            .unwrap()
            .payment_notifications
            .unwrap();
        assert_eq!(s.kv_mount, "secret");
        assert_eq!(s.notification_path, "/webhook/doku/payment-notifications");
        assert_eq!(s.rate.per_source, 120);
        assert_eq!(s.rate.global, 1_200);
        assert_eq!(s.max_concurrency, 32);
        for (name, bad) in [
            ("DOKU_NOTIFICATION_MAX_CONCURRENCY", "0"),
            ("DOKU_NOTIFICATION_MAX_CONCURRENCY", "1025"),
            ("DOKU_NOTIFICATION_PATH", "/lain"),
        ] {
            let mut v = on.clone();
            v.push((name, bad));
            let e = ApiConfig::load(&api_env(&v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Invalid, name));
        }
        let prod = [
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
            ("DOKU_NOTIFICATION_KV_PATH", "ruang-sehat/doku"),
        ];
        let e = ApiConfig::load(&api_env(&prod)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "DOKU_NOTIFICATION_KV_PATH")
        );
    }

    // trace: KEPUTUSAN-1773 (DOKU tiruan hanya lewat konfigurasi eksplisit; start gagal di production)
    #[test]
    fn corporate_payment_simulation_is_explicit_bounded_and_forbidden_in_production() {
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        assert_eq!(
            ApiConfig::load(&api_env(&staging))
                .unwrap()
                .corporate_payments,
            None
        );
        let mut off = staging.to_vec();
        off.push(("CORPORATE_PAYMENT_GATEWAY", "off"));
        assert_eq!(
            ApiConfig::load(&api_env(&off)).unwrap().corporate_payments,
            None
        );
        let mut on = staging.to_vec();
        on.push(("CORPORATE_PAYMENT_GATEWAY", "simulation"));
        on.push((
            "DOKU_SIMULATION_PAGE_URL",
            "https://korporat.demo.invalid/tagihan/simulasi-pembayaran",
        ));
        let s = ApiConfig::load(&api_env(&on))
            .unwrap()
            .corporate_payments
            .unwrap();
        assert_eq!(s.max_instruction_minutes, 60);
        assert_eq!(
            s.simulation_page_url,
            "https://korporat.demo.invalid/tagihan/simulasi-pembayaran"
        );
        for (name, bad) in [
            ("CORPORATE_PAYMENT_GATEWAY", "doku"),
            ("CORPORATE_PAYMENT_GATEWAY", "SIMULATION"),
            ("DOKU_SIMULATION_PAGE_URL", "/tagihan/simulasi"),
            ("DOKU_SIMULATION_PAGE_URL", "https://x/y?a=1"),
            ("CORPORATE_PAYMENT_MAX_INSTRUCTION_MINUTES", "0"),
            ("CORPORATE_PAYMENT_MAX_INSTRUCTION_MINUTES", "1000000"),
        ] {
            let mut v: Vec<_> = on.iter().filter(|(n, _)| *n != name).copied().collect();
            v.push((name, bad));
            let e = ApiConfig::load(&api_env(&v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Invalid, name));
        }
        let no_page: Vec<_> = on
            .iter()
            .filter(|(n, _)| *n != "DOKU_SIMULATION_PAGE_URL")
            .copied()
            .collect();
        let e = ApiConfig::load(&api_env(&no_page)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "DOKU_SIMULATION_PAGE_URL")
        );
        let prod = [
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
            ("CORPORATE_PAYMENT_GATEWAY", "simulation"),
            (
                "DOKU_SIMULATION_PAGE_URL",
                "https://korporat.ruang-sehat.invalid/tagihan/simulasi-pembayaran",
            ),
        ];
        let e = ApiConfig::load(&api_env(&prod)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_PAYMENT_GATEWAY")
        );
    }

    // trace: KEPUTUSAN-1797 (pembayaran pasien: DOKU tiruan hanya lewat konfigurasi eksplisit; start gagal di production)
    #[test]
    fn patient_payment_simulation_is_explicit_bounded_and_forbidden_in_production() {
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        assert_eq!(
            ApiConfig::load(&api_env(&staging))
                .unwrap()
                .patient_payments,
            None
        );
        let mut on = staging.to_vec();
        on.push(("PATIENT_PAYMENT_GATEWAY", "simulation"));
        on.push((
            "PATIENT_PAYMENT_SIMULATION_PAGE_URL",
            "https://pasien.demo.invalid/bayar/simulasi",
        ));
        let s = ApiConfig::load(&api_env(&on))
            .unwrap()
            .patient_payments
            .unwrap();
        assert_eq!(s.max_instruction_minutes, 60);
        for (name, bad) in [
            ("PATIENT_PAYMENT_GATEWAY", "doku"),
            ("PATIENT_PAYMENT_SIMULATION_PAGE_URL", "/bayar/simulasi"),
            ("PATIENT_PAYMENT_MAX_INSTRUCTION_MINUTES", "0"),
            ("PATIENT_PAYMENT_MAX_INSTRUCTION_MINUTES", "1000000"),
        ] {
            let mut v: Vec<_> = on.iter().filter(|(n, _)| *n != name).copied().collect();
            v.push((name, bad));
            let e = ApiConfig::load(&api_env(&v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Invalid, name));
        }
        let prod = [
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
            ("PATIENT_PAYMENT_GATEWAY", "simulation"),
            (
                "PATIENT_PAYMENT_SIMULATION_PAGE_URL",
                "https://pasien.ruang-sehat.invalid/bayar/simulasi",
            ),
        ];
        let e = ApiConfig::load(&api_env(&prod)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "PATIENT_PAYMENT_GATEWAY")
        );
    }

    // trace: ADR-038 butir 9 dan 13 (KEPUTUSAN-2293: sakelar konsultasi mati bawaan, terlarang di production, nilai batas
    // wajib tanpa bawaan bila menyala)
    #[test]
    fn consultation_booking_is_off_by_default_requires_limits_and_is_forbidden_in_production() {
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        assert!(
            ApiConfig::load(&api_env(&staging))
                .unwrap()
                .consultation_booking
                .is_none()
        );
        let mut on = staging.to_vec();
        on.push(("CONSULTATION_BOOKING_ENABLED", "true"));
        let e = ApiConfig::load(&api_env(&on)).unwrap_err();
        assert_eq!(e.kind(), ConfigErrorKind::Missing);
        let limits = [
            ("CONSULTATION_BOOKING_UNPAID_PER_ACCOUNT", "2"),
            ("CONSULTATION_BOOKING_UNPAID_PER_HEALTH_WORKER", "1"),
            ("CONSULTATION_BOOKING_ATTEMPTS_PER_WINDOW", "20"),
            ("CONSULTATION_BOOKING_ATTEMPT_WINDOW_SECONDS", "3600"),
            ("CONSULTATION_BOOKING_COOLDOWN_AFTER", "3"),
            ("CONSULTATION_BOOKING_COOLDOWN_SECONDS", "7200"),
        ];
        on.extend(limits);
        let c = ApiConfig::load(&api_env(&on)).unwrap();
        assert_eq!(
            c.consultation_booking.map(|l| l.unpaid_per_account),
            Some(2)
        );
        let mut prod_on = vec![
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
            ("CONSULTATION_BOOKING_ENABLED", "true"),
        ];
        prod_on.extend(limits);
        let e = ApiConfig::load(&api_env(&prod_on)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CONSULTATION_BOOKING_ENABLED")
        );
    }

    // trace: KEPUTUSAN-567, KEPUTUSAN-568 (penerusan rekanan mati bawaan dan terlarang di production; batas tiket)
    #[test]
    fn complaint_forwarding_is_off_by_default_forbidden_in_production_and_limits_are_bounded() {
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        let c = ApiConfig::load(&api_env(&staging)).unwrap();
        assert!(!c.complaint_partner_forwarding);
        assert_eq!(c.complaint_limits, ComplaintLimits::DEFAULT);
        let mut on = staging.to_vec();
        on.push(("COMPLAINT_PARTNER_FORWARDING_ENABLED", "true"));
        assert!(
            ApiConfig::load(&api_env(&on))
                .unwrap()
                .complaint_partner_forwarding
        );
        let prod_on = [
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
            ("COMPLAINT_PARTNER_FORWARDING_ENABLED", "true"),
        ];
        let e = ApiConfig::load(&api_env(&prod_on)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (
                ConfigErrorKind::Invalid,
                "COMPLAINT_PARTNER_FORWARDING_ENABLED"
            )
        );
        // A32-T13 (KEPUTUSAN-914, -916): flag pemulihan mati bawaan, dilarang di production; nilai waktu di bawah
        // batas bawah konstanta menggagalkan start.
        assert!(!c.corporate_recovery_enabled);
        assert_eq!(c.corporate_recovery_timings, RecoveryTimings::MINIMUM);
        let mut prod_recovery = prod_on.to_vec();
        prod_recovery.retain(|(k, _)| *k != "COMPLAINT_PARTNER_FORWARDING_ENABLED");
        prod_recovery.push(("CORPORATE_RECOVERY_ENABLED", "true"));
        let e = ApiConfig::load(&api_env(&prod_recovery)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_RECOVERY_ENABLED")
        );
        let mut longer = staging.to_vec();
        longer.push(("CORPORATE_RECOVERY_WAITING_HOURS", "48"));
        longer.push(("CORPORATE_RECOVERY_ENABLED", "true"));
        let c2 = ApiConfig::load(&api_env(&longer)).unwrap();
        assert!(c2.corporate_recovery_enabled);
        assert_eq!(
            c2.corporate_recovery_timings.waiting,
            Duration::from_secs(48 * 3_600)
        );
        for (name, value) in [
            ("CORPORATE_RECOVERY_WAITING_HOURS", "23"),
            ("CORPORATE_RECOVERY_PEER_WINDOW_HOURS", "47"),
            ("CORPORATE_RECOVERY_OFFICE_PHONE_BLOCK_DAYS", "29"),
            ("CORPORATE_RECOVERY_RECENT_RECOVERY_BLOCK_DAYS", "6"),
            ("CORPORATE_RECOVERY_EXPIRY_DAYS", "6"),
            ("CORPORATE_RECOVERY_EXPIRY_DAYS", "100000"),
            ("CORPORATE_RECOVERY_WAITING_HOURS", "abc"),
        ] {
            let mut v = staging.to_vec();
            v.push((name, value));
            let e = ApiConfig::load(&api_env(&v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Invalid, name));
        }
        // Kedaluwarsa 7 hari (bawaan) kurang dari masa tunggu 145 jam + 1 hari: nilai kedaluwarsa yang ditolak
        // (rancangan R2.12, KEPUTUSAN-938).
        let mut tight = staging.to_vec();
        tight.push(("CORPORATE_RECOVERY_WAITING_HOURS", "145"));
        let e = ApiConfig::load(&api_env(&tight)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_RECOVERY_EXPIRY_DAYS")
        );
        let mut edge = staging.to_vec();
        edge.push(("CORPORATE_RECOVERY_WAITING_HOURS", "144"));
        assert!(ApiConfig::load(&api_env(&edge)).is_ok(), "tepat 6 + 1 hari");
        for (name, value) in [
            ("COMPLAINT_TICKETS_PER_DAY", "0"),
            ("COMPLAINT_REPLIES_PER_DAY", "10001"),
            ("COMPLAINT_OPEN_TICKETS_PER_PATIENT", "-1"),
            ("COMPLAINT_MESSAGES_PER_TICKET", "abc"),
        ] {
            let mut v = staging.to_vec();
            v.push((name, value));
            let e = ApiConfig::load(&api_env(&v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Invalid, name));
        }
    }

    // trace: KEPUTUSAN-403 (production tanpa proxy tepercaya = start gagal; staging/local boleh tanpa)
    #[test]
    fn production_requires_trusted_proxy_cidrs() {
        let prod = [
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        let e = ApiConfig::load(&api_env(&prod)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "TRUSTED_PROXY_CIDRS")
        );
        let mut with = prod.to_vec();
        with.push(("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"));
        with.push((
            "API_AUDIT_READER_DATABASE_URL",
            "postgres://rs_audit_reader_login@127.0.0.1:15432/ruang_sehat_audit",
        ));
        assert_eq!(
            ApiConfig::load(&api_env(&with))
                .unwrap()
                .trusted_proxies
                .len(),
            1
        );
        let staging = [
            ("DEPLOY_ENV", "staging"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
        ];
        assert!(ApiConfig::load(&api_env(&staging)).is_ok());
    }

    // trace: US-1502 (production tanpa pembaca database audit = start gagal; di luar production tanpa nilai =
    // endpoint Audit Log 503; nilai kosong = start gagal)
    #[test]
    fn audit_reader_url_is_optional_except_in_production_and_never_empty() {
        let none = ApiConfig::load(&api_env(&[])).unwrap();
        assert!(none.audit_reader_database_url.is_none());
        let some = ApiConfig::load(&api_env(&[(
            "API_AUDIT_READER_DATABASE_URL",
            "postgres://rs_audit_reader_login@127.0.0.1:15432/ruang_sehat_audit",
        )]))
        .unwrap();
        assert!(some.audit_reader_database_url.is_some());
        let empty =
            ApiConfig::load(&api_env(&[("API_AUDIT_READER_DATABASE_URL", "")])).unwrap_err();
        assert_eq!(
            (empty.kind(), empty.name()),
            (ConfigErrorKind::Empty, "API_AUDIT_READER_DATABASE_URL")
        );
        let prod = ApiConfig::load(&api_env(&[
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
        ]))
        .unwrap_err();
        assert_eq!(
            (prod.kind(), prod.name()),
            (ConfigErrorKind::Invalid, "API_AUDIT_READER_DATABASE_URL")
        );
    }

    #[test]
    fn overrides_and_propagates_base_errors() {
        let env = api_env(&[("PROBLEM_TYPE_BASE", "https://d.example/p")]);
        assert_eq!(
            ApiConfig::load(&env).unwrap().problem_type_base,
            "https://d.example/p"
        );
        let bad = api_env(&[("HTTP_BIND", "bukan-alamat")]);
        assert!(ApiConfig::load(&bad).is_err());
    }

    #[test]
    fn api_requires_database_auth_and_storage_and_bounds_pool() {
        for missing in [
            "API_DATABASE_URL",
            "API_VALKEY_URL",
            "AUTH_ADMIN_ISSUER",
            "AUTH_ADMIN_JWKS_URL",
            "AUTH_ADMIN_AUDIENCE",
            "AUTH_PATIENT_ISSUER",
            "AUTH_PATIENT_JWKS_URL",
            "AUTH_PATIENT_AUDIENCE",
            "AUTH_CORPORATE_ISSUER",
            "AUTH_CORPORATE_JWKS_URL",
            "AUTH_CORPORATE_AUDIENCE",
            "AUTH_HEALTH_WORKER_ISSUER",
            "AUTH_HEALTH_WORKER_JWKS_URL",
            "AUTH_HEALTH_WORKER_AUDIENCE",
            "OPENBAO_ADDR",
            "OPENBAO_TOKEN",
            "NIK_BLIND_INDEX_KV_PATH",
            "API_DEK_CACHE_TTL_SECONDS",
            "API_DEK_CACHE_CAPACITY",
            "OBJECT_STORAGE_ENDPOINT",
        ] {
            let pairs: Vec<(&str, &str)> = [
                ("API_DATABASE_URL", "postgres://x"),
                ("API_VALKEY_URL", "redis://127.0.0.1:1"),
                ("AUTH_ADMIN_ISSUER", "https://i"),
                ("AUTH_ADMIN_JWKS_URL", "http://127.0.0.1:1/j"),
                ("AUTH_ADMIN_AUDIENCE", "a"),
                ("AUTH_PATIENT_ISSUER", "https://p"),
                ("AUTH_PATIENT_JWKS_URL", "http://127.0.0.1:1/p"),
                ("AUTH_PATIENT_AUDIENCE", "p"),
                ("AUTH_CORPORATE_ISSUER", "https://k"),
                ("AUTH_CORPORATE_JWKS_URL", "http://127.0.0.1:1/k"),
                ("AUTH_CORPORATE_AUDIENCE", "k"),
                ("AUTH_HEALTH_WORKER_ISSUER", "https://n"),
                ("AUTH_HEALTH_WORKER_JWKS_URL", "http://127.0.0.1:1/n"),
                ("AUTH_HEALTH_WORKER_AUDIENCE", "n"),
                ("OPENBAO_ADDR", "http://127.0.0.1:1"),
                ("OPENBAO_TOKEN", "t"),
                ("NIK_BLIND_INDEX_KV_PATH", "rs/nik"),
                ("API_DEK_CACHE_TTL_SECONDS", "300"),
                ("API_DEK_CACHE_CAPACITY", "64"),
                ("DEPLOY_ENV", "local"),
                ("OBJECT_STORAGE_ENDPOINT", "http://127.0.0.1:18333"),
                ("OBJECT_STORAGE_REGION", "us-east-1"),
                ("OBJECT_STORAGE_ADDRESSING", "path"),
                ("OBJECT_STORAGE_ACCESS_KEY_ID", "k"),
                (
                    "OBJECT_STORAGE_SECRET_ACCESS_KEY",
                    "sintetis-uji-rahasia-0123456789abcdef",
                ),
                ("OBJECT_STORAGE_BUCKET_PREFIX", "rs-local-"),
            ]
            .into_iter()
            .filter(|(k, _)| *k != missing)
            .collect();
            let e = ApiConfig::load(&EnvSource::from_pairs(pairs)).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Missing, missing),
                "{missing}"
            );
        }
        for bad in ["0", "101", "x"] {
            let e =
                ApiConfig::load(&api_env(&[("API_DATABASE_MAX_CONNECTIONS", bad)])).unwrap_err();
            assert_eq!(e.name(), "API_DATABASE_MAX_CONNECTIONS", "{bad}");
        }
        for (k, bad) in [
            ("API_DEK_CACHE_TTL_SECONDS", "0"),
            ("API_DEK_CACHE_TTL_SECONDS", "3601"),
            ("API_DEK_CACHE_CAPACITY", "0"),
            ("API_DEK_CACHE_CAPACITY", "100001"),
        ] {
            let e = ApiConfig::load(&api_env(&[(k, bad)])).unwrap_err();
            assert_eq!(e.name(), k, "{k}={bad}");
        }
    }

    fn notice_env(extra: &[(&'static str, &'static str)]) -> EnvSource {
        let mut v = vec![
            ("DEPLOY_ENV", "local"),
            ("NOTICE_EMAIL_FROM", "noreply@example.com"),
            ("NOTICE_SES_CONFIGURATION_SET", "rs-notice"),
            ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis"),
            ("NOTICE_SES_CREDENTIALS_KV_PATH", "rs/ses/notice-worker"),
        ];
        v.extend_from_slice(extra);
        EnvSource::from_pairs(v)
    }

    // trace: US-1001 (KEPUTUSAN-716): tanpa tautan atau kontak tidak ada nilai bawaan dan pekerja notifikasi mati;
    // konfigurasi email "sudah punya akun" tetap terbentuk.
    #[test]
    fn notification_branding_needs_both_values_and_has_no_default() {
        let link = ("NOTICE_APP_LINK", "https://app.example.test/buka");
        let contact = ("NOTICE_SUPPORT_CONTACT", "bantuan@example.test");
        for (extra, enabled) in [
            (vec![], false),
            (vec![link], false),
            (vec![contact], false),
            (vec![link, contact], true),
        ] {
            let c = NoticeEmailConfig::load(&notice_env(&extra))
                .unwrap()
                .unwrap();
            assert_eq!(c.branding.is_some(), enabled);
        }
        let without_from = EnvSource::from_pairs([link, contact]);
        assert!(NoticeEmailConfig::load(&without_from).unwrap().is_none());
    }

    // trace: CR-047 Paket 4 (KEPUTUSAN-1292): tautan email HR korporat terpisah dari tautan pasien, tanpa nilai bawaan;
    // nilai tidak sah ditolak saat start tanpa mencetak nilainya.
    #[test]
    fn corporate_branding_has_its_own_link_and_no_default() {
        let patient = ("NOTICE_APP_LINK", "https://app.example.test/buka");
        let corporate = (
            "NOTICE_CORPORATE_APP_LINK",
            "https://korporat.example.test/tagihan",
        );
        let contact = ("NOTICE_SUPPORT_CONTACT", "bantuan@example.test");
        for (extra, patient_on, corporate_on) in [
            (vec![patient, contact], true, false),
            (vec![corporate], false, false),
            (vec![corporate, contact], false, true),
            (vec![patient, corporate, contact], true, true),
        ] {
            let c = NoticeEmailConfig::load(&notice_env(&extra))
                .unwrap()
                .unwrap();
            assert_eq!(c.branding.is_some(), patient_on);
            assert_eq!(c.corporate_branding.is_some(), corporate_on);
        }
        let c = NoticeEmailConfig::load(&notice_env(&[patient, corporate, contact]))
            .unwrap()
            .unwrap();
        assert_ne!(
            c.branding.unwrap().app_link,
            c.corporate_branding.unwrap().app_link
        );
        for bad in [
            "http://korporat.example.test/rahasia",
            "https://korporat.example.test/x?token=rahasia",
        ] {
            let e = NoticeEmailConfig::load(&notice_env(&[
                ("NOTICE_CORPORATE_APP_LINK", bad),
                contact,
            ]))
            .unwrap_err();
            assert_eq!(e.name(), "NOTICE_CORPORATE_APP_LINK");
            assert!(!format!("{e} {e:?}").contains("rahasia"));
        }
    }

    // trace: US-1003 bagian admin, US-208 AC8: tautan email admin ke Back Office terpisah, tanpa nilai bawaan; nilai
    // tidak sah ditolak saat start tanpa mencetak nilainya.
    #[test]
    fn admin_branding_has_its_own_link_and_no_default() {
        let corporate = (
            "NOTICE_CORPORATE_APP_LINK",
            "https://korporat.example.test/tagihan",
        );
        let admin = (
            "NOTICE_BACKOFFICE_APP_LINK",
            "https://backoffice.example.test",
        );
        let contact = ("NOTICE_SUPPORT_CONTACT", "bantuan@example.test");
        for (extra, corporate_on, admin_on) in [
            (vec![corporate, contact], true, false),
            (vec![admin], false, false),
            (vec![admin, contact], false, true),
            (vec![corporate, admin, contact], true, true),
        ] {
            let c = NoticeEmailConfig::load(&notice_env(&extra))
                .unwrap()
                .unwrap();
            assert_eq!(c.corporate_branding.is_some(), corporate_on);
            assert_eq!(c.admin_branding.is_some(), admin_on);
        }
        for bad in [
            "http://backoffice.example.test/rahasia",
            "https://backoffice.example.test/x?token=rahasia",
        ] {
            let e = NoticeEmailConfig::load(&notice_env(&[
                ("NOTICE_BACKOFFICE_APP_LINK", bad),
                contact,
            ]))
            .unwrap_err();
            assert_eq!(e.name(), "NOTICE_BACKOFFICE_APP_LINK");
            assert!(!format!("{e} {e:?}").contains("rahasia"));
        }
    }

    // trace: US-1003 bagian tenaga kesehatan, TD-1003: tautan email tenaga kesehatan ke aplikasi tenaga kesehatan
    // terpisah, tanpa nilai bawaan; nilai tidak sah ditolak saat start tanpa mencetak nilainya.
    #[test]
    fn practitioner_branding_has_its_own_link_and_no_default() {
        let patient = ("NOTICE_APP_LINK", "https://pasien.example.test/buka");
        let practitioner = (
            "NOTICE_PRACTITIONER_APP_LINK",
            "https://nakes.example.test/buka",
        );
        let contact = ("NOTICE_SUPPORT_CONTACT", "bantuan@example.test");
        for (extra, patient_on, practitioner_on) in [
            (vec![patient, contact], true, false),
            (vec![practitioner], false, false),
            (vec![practitioner, contact], false, true),
            (vec![patient, practitioner, contact], true, true),
        ] {
            let c = NoticeEmailConfig::load(&notice_env(&extra))
                .unwrap()
                .unwrap();
            assert_eq!(c.branding.is_some(), patient_on);
            assert_eq!(c.practitioner_branding.is_some(), practitioner_on);
        }
        for bad in [
            "http://nakes.example.test/rahasia",
            "https://nakes.example.test/x?token=rahasia",
        ] {
            let e = NoticeEmailConfig::load(&notice_env(&[
                ("NOTICE_PRACTITIONER_APP_LINK", bad),
                contact,
            ]))
            .unwrap_err();
            assert_eq!(e.name(), "NOTICE_PRACTITIONER_APP_LINK");
            assert!(!format!("{e} {e:?}").contains("rahasia"));
        }
    }

    // trace: US-1401 (ADR-014 butir 3): realm `integrasi` lengkap atau tidak sama sekali
    #[test]
    fn integration_realm_is_all_or_nothing() {
        let full = [
            (
                "AUTH_INTEGRATION_ISSUER",
                "https://auth.example.test/realms/integrasi",
            ),
            (
                "AUTH_INTEGRATION_JWKS_URL",
                "http://127.0.0.1:1/realms/integrasi/certs",
            ),
            ("AUTH_INTEGRATION_AUDIENCE", "rs-partner-api"),
        ];
        let c = ApiConfig::load(&api_env(&full)).unwrap();
        let realm = c.integration_realm.unwrap();
        assert_eq!(realm.audience, "rs-partner-api");
        for missing in 0..full.len() {
            let partial: Vec<_> = full
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != missing)
                .map(|(_, kv)| *kv)
                .collect();
            let e = ApiConfig::load(&api_env(&partial)).unwrap_err();
            assert_eq!(e.name(), full[missing].0);
        }
        let c = ApiConfig::load(&api_env(&[
            ("PARTNER_API_RATE_PER_CLIENT_PER_MINUTE", "7"),
            ("PARTNER_API_RATE_GLOBAL_PER_MINUTE", "70"),
        ]))
        .unwrap();
        assert_eq!(
            c.partner_api_rate,
            RateBudget {
                per_source: 7,
                global: 70
            }
        );
    }

    #[test]
    fn ses_timeout_is_bounded_at_load() {
        for ok in ["1", "9000"] {
            let c = NoticeEmailConfig::load(&notice_env(&[("SES_TIMEOUT_MS", ok)]))
                .unwrap()
                .unwrap();
            let EmailProviderConfig::Ses(ses) = &c.provider else {
                panic!("ses");
            };
            assert_eq!(ses.timeout_ms.to_string(), ok);
        }
        for bad in ["0", "9001", "30000", "18446744073709551615", "-1"] {
            let e = NoticeEmailConfig::load(&notice_env(&[("SES_TIMEOUT_MS", bad)])).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, "SES_TIMEOUT_MS"),
                "{bad}"
            );
        }
    }

    #[test]
    fn invalid_notification_branding_fails_fast_without_the_value() {
        let contact = ("NOTICE_SUPPORT_CONTACT", "bantuan@example.test");
        for bad in [
            "http://app.example.test/rahasia",
            "https://app.example.test/buka?token=rahasia",
            "https://u:rahasia@app.example.test/",
            "",
        ] {
            let e = NoticeEmailConfig::load(&notice_env(&[("NOTICE_APP_LINK", bad), contact]))
                .unwrap_err();
            assert_eq!(e.name(), "NOTICE_APP_LINK");
            assert!(!format!("{e} {e:?}").contains("rahasia"));
        }
        let e = NoticeEmailConfig::load(&notice_env(&[
            ("NOTICE_APP_LINK", "https://app.example.test/buka"),
            ("NOTICE_SUPPORT_CONTACT", "  "),
        ]))
        .unwrap_err();
        assert_eq!(e.name(), "NOTICE_SUPPORT_CONTACT");
    }

    // trace: review keamanan US-105 catatan 4: di luar `local` worker tidak start tanpa kontak Layanan Pelanggan
    // (pemberitahuan ke email lama ubah email); `DEPLOY_ENV` tidak diisi diperlakukan sama (gagal-tertutup).
    #[test]
    fn worker_refuses_to_start_without_support_contact_outside_local() {
        for (deploy, contact) in [
            (Some("staging"), None),
            (Some("production"), None),
            (Some("production"), Some("   ")),
            (Some("production"), Some("Layanan Pelanggan \u{2014} 1500")),
            (None, None),
        ] {
            let mut pairs = Vec::new();
            if let Some(d) = deploy {
                pairs.push(("DEPLOY_ENV", d));
            }
            if let Some(c) = contact {
                pairs.push(("NOTICE_SUPPORT_CONTACT", c));
            }
            let e = email_change_notices(&EnvSource::from_pairs(pairs)).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, "NOTICE_SUPPORT_CONTACT"),
                "{deploy:?}"
            );
        }
        let ok = email_change_notices(&EnvSource::from_pairs([
            ("DEPLOY_ENV", "production"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan 1500-000"),
        ]))
        .unwrap();
        assert!(ok.support.is_some());
        let local =
            email_change_notices(&EnvSource::from_pairs([("DEPLOY_ENV", "local")])).unwrap();
        assert!(local.support.is_none());
    }

    // trace: US-307 gerbang keras TD-2859 (NEGATIF): pekerja ketidakhadiran konsultasi mati bawaan, production ditolak,
    // tanpa DEPLOY_ENV ditolak saat menyala, nilai flag/DEPLOY_ENV tidak sah menggagalkan start; local/staging boleh
    #[test]
    fn consultation_no_show_is_off_by_default_and_never_on_in_production() {
        let load = |v: &[(&'static str, &'static str)]| {
            load_consultation_no_show(&EnvSource::from_pairs(v.to_vec()))
        };
        const FLAG: &str = "CONSULTATION_NO_SHOW_ENABLED";
        assert_eq!(load(&[]), Ok(false));
        assert_eq!(load(&[("DEPLOY_ENV", "production")]), Ok(false));
        assert_eq!(
            load(&[(FLAG, "false"), ("DEPLOY_ENV", "production")]),
            Ok(false)
        );
        assert_eq!(
            load(&[(FLAG, "true"), ("DEPLOY_ENV", "production")])
                .unwrap_err()
                .name(),
            FLAG
        );
        assert_eq!(load(&[(FLAG, "true")]).unwrap_err().name(), "DEPLOY_ENV");
        assert_eq!(
            load(&[(FLAG, "ya"), ("DEPLOY_ENV", "local")])
                .unwrap_err()
                .name(),
            FLAG
        );
        assert_eq!(
            load(&[("DEPLOY_ENV", "prod")]).unwrap_err().name(),
            "DEPLOY_ENV"
        );
        assert_eq!(load(&[(FLAG, "true"), ("DEPLOY_ENV", "local")]), Ok(true));
        assert_eq!(load(&[(FLAG, "true"), ("DEPLOY_ENV", "staging")]), Ok(true));
    }

    // trace: TD-1320 (pekerja outbox rekanan mati bawaan; hidup hanya di luar production sampai TD-740 butir c dan
    // G-26; konfigurasi tidak lengkap menggagalkan start; Debug tanpa token)
    #[test]
    fn partner_delivery_is_off_by_default_and_never_on_in_production() {
        let on = |deploy: Option<&'static str>, extra: &[(&'static str, &'static str)]| {
            let mut v: Vec<(&str, &str)> = vec![("PARTNER_DELIVERY_ENABLED", "true")];
            if let Some(d) = deploy {
                v.push(("DEPLOY_ENV", d));
            }
            v.extend_from_slice(extra);
            load_partner_delivery(&EnvSource::from_pairs(v))
        };
        let full: &[(&str, &str)] = &[
            ("OPENBAO_ADDR", "http://127.0.0.1:18200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis-kirim"),
            ("WORKER_DEK_CACHE_TTL_SECONDS", "300"),
            ("WORKER_DEK_CACHE_CAPACITY", "64"),
        ];
        // Mati: tanpa flag, flag false, atau production tanpa flag; variabel lain tidak dibaca.
        assert!(
            load_partner_delivery(&EnvSource::from_pairs([]))
                .unwrap()
                .is_none()
        );
        assert!(
            load_partner_delivery(&EnvSource::from_pairs([
                ("PARTNER_DELIVERY_ENABLED", "false"),
                ("DEPLOY_ENV", "production"),
            ]))
            .unwrap()
            .is_none()
        );
        // Hidup di production atau tanpa DEPLOY_ENV = start gagal (gagal-tertutup).
        assert_eq!(
            on(Some("production"), full).unwrap_err().name(),
            "PARTNER_DELIVERY_ENABLED"
        );
        assert_eq!(on(None, full).unwrap_err().name(), "DEPLOY_ENV");
        assert_eq!(
            load_partner_delivery(&EnvSource::from_pairs([("DEPLOY_ENV", "prod")]))
                .unwrap_err()
                .name(),
            "DEPLOY_ENV"
        );
        assert_eq!(
            load_partner_delivery(&EnvSource::from_pairs([("PARTNER_DELIVERY_ENABLED", "ya")]))
                .unwrap_err()
                .name(),
            "PARTNER_DELIVERY_ENABLED"
        );
        // Hidup di staging/local: semua bagian wajib ada.
        for (missing, name) in [
            (0, "OPENBAO_ADDR"),
            (1, "OPENBAO_TOKEN"),
            (2, "WORKER_DEK_CACHE_TTL_SECONDS"),
            (3, "WORKER_DEK_CACHE_CAPACITY"),
        ] {
            let partial: Vec<(&str, &str)> = full
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != missing)
                .map(|(_, p)| *p)
                .collect();
            assert_eq!(on(Some("staging"), &partial).unwrap_err().name(), name);
        }
        let zero_ttl: Vec<(&str, &str)> = full
            .iter()
            .map(|&(k, v)| {
                if k == "WORKER_DEK_CACHE_TTL_SECONDS" {
                    (k, "0")
                } else {
                    (k, v)
                }
            })
            .collect();
        assert_eq!(
            on(Some("local"), &zero_ttl).unwrap_err().name(),
            "WORKER_DEK_CACHE_TTL_SECONDS"
        );
        let c = on(Some("staging"), full).unwrap().unwrap();
        assert_eq!(
            (c.transit_mount.as_str(), c.transit_key.as_str()),
            ("transit", "rs-dek-kek")
        );
        assert_eq!(c.ca_file, PathBuf::from(DEFAULT_CA_FILE));
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("token-uji-sintetis-kirim"), "{dbg}");
    }

    #[test]
    fn worker_needs_database_and_keycloak_event_credentials() {
        let ok = EnvSource::from_pairs([
            (
                "WORKER_DATABASE_URL",
                "postgres://rs_worker@localhost/ruang_sehat",
            ),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "rahasia-pasien"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "rahasia-admin"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "rahasia-korporat"),
            (
                "WORKER_VALKEY_URL",
                "redis://:rahasia-valkey@127.0.0.1:16379",
            ),
        ]);
        let c = WorkerConfig::load(&ok).unwrap();
        assert!(!c.corporate_recovery_enabled);
        assert_eq!(c.keycloak_events.options().realms.len(), 3);
        assert_eq!(c.valkey_op_timeout_ms, valkey::DEFAULT_OP_TIMEOUT_MS);
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("postgres://") && !dbg.contains("rahasia"));
        let no_valkey = EnvSource::from_pairs([
            ("WORKER_DATABASE_URL", "postgres://x"),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "x"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "x"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "x"),
        ]);
        assert_eq!(
            WorkerConfig::load(&no_valkey).unwrap_err().name(),
            "WORKER_VALKEY_URL"
        );
        let no_db = EnvSource::from_pairs([("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081")]);
        assert_eq!(
            WorkerConfig::load(&no_db).unwrap_err().name(),
            "WORKER_DATABASE_URL"
        );
        let no_secret = EnvSource::from_pairs([
            ("WORKER_DATABASE_URL", "postgres://x"),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "x"),
        ]);
        assert_eq!(
            WorkerConfig::load(&no_secret).unwrap_err().name(),
            "KEYCLOAK_EVENT_SECRET_ADMIN"
        );
    }

    // trace: rancangan A32-T14 §4.3 butir 6, §9 B8b (NEGATIF): URL halaman batal opsional; `http://` di staging atau
    // production menggagalkan start; tanpa DEPLOY_ENV ditolak; query/fragmen ditolak; `http://` hanya di local
    #[test]
    fn worker_cancel_url_requires_https_outside_local() {
        let base = [
            (
                "WORKER_DATABASE_URL",
                "postgres://rs_worker@localhost/ruang_sehat",
            ),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "x"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "x"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "x"),
            ("WORKER_VALKEY_URL", "redis://:x@127.0.0.1:16379"),
        ];
        let load = |extra: &[(&'static str, &'static str)]| {
            let mut v = base.to_vec();
            v.extend_from_slice(extra);
            WorkerConfig::load(&EnvSource::from_pairs(v))
        };
        assert!(load(&[]).unwrap().corporate_recovery_cancel_url.is_none());
        const NAME: &str = "CORPORATE_RECOVERY_CANCEL_URL";
        let https = "https://korporat.ruang-sehat.invalid/bantuan-akses/batal";
        let http = "http://localhost:3002/bantuan-akses/batal";
        for env in ["staging", "production"] {
            assert!(
                load(&[("DEPLOY_ENV", env), (NAME, https)])
                    .unwrap()
                    .corporate_recovery_cancel_url
                    .is_some()
            );
            let e = load(&[("DEPLOY_ENV", env), (NAME, http)]).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, NAME),
                "{env}"
            );
            assert!(!e.to_string().contains("localhost"), "{e}");
        }
        assert!(
            load(&[("DEPLOY_ENV", "local"), (NAME, http)])
                .unwrap()
                .corporate_recovery_cancel_url
                .is_some()
        );
        let e = load(&[(NAME, https)]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Missing, "DEPLOY_ENV")
        );
        for bad in [
            "https://korporat.ruang-sehat.invalid/batal?t=1",
            "https://korporat.ruang-sehat.invalid/batal#t=1",
            "ftp://korporat.ruang-sehat.invalid/batal",
        ] {
            let e = load(&[("DEPLOY_ENV", "local"), (NAME, bad)]).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, NAME),
                "{bad}"
            );
        }
    }

    // trace: review keamanan 16e605c L-3, review kode F6, KEPUTUSAN-946, -960, TD-242: worker menolak start bila flag
    // pemulihan hidup sementara pelaksana reset faktor WhatsApp (A32-T14) belum ada
    #[test]
    fn worker_refuses_to_start_with_recovery_enabled_before_the_wa_reset_handler_exists() {
        let mut pairs = vec![
            (
                "WORKER_DATABASE_URL",
                "postgres://rs_worker@localhost/ruang_sehat",
            ),
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "x"),
            ("NOTICE_SUPPORT_CONTACT", "Layanan Pelanggan"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "x"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "x"),
            ("WORKER_VALKEY_URL", "redis://:x@127.0.0.1:16379"),
            ("CORPORATE_RECOVERY_ENABLED", "false"),
        ];
        assert!(
            !WorkerConfig::load(&EnvSource::from_pairs(pairs.clone()))
                .unwrap()
                .corporate_recovery_enabled
        );
        pairs.pop();
        pairs.push(("CORPORATE_RECOVERY_ENABLED", "true"));
        assert!(!crate::modules::identity::api::wa_reset_handler_available());
        let e = WorkerConfig::load(&EnvSource::from_pairs(pairs)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_RECOVERY_ENABLED")
        );
    }

    // trace: review keamanan 07774a0 L-1, KEPUTUSAN-980, TD-242 (NEGATIF): walau pelaksana reset faktor kelak ada,
    // worker menolak flag pemulihan hidup di production dan tanpa DEPLOY_ENV yang sah; flag mati tidak membaca
    // DEPLOY_ENV
    #[test]
    fn worker_refuses_recovery_enabled_in_production_even_with_a_wa_reset_handler() {
        let check = |pairs: &[(&'static str, &'static str)]| {
            check_worker_recovery_flag(&EnvSource::from_pairs(pairs.to_vec()), true)
        };
        let on = ("CORPORATE_RECOVERY_ENABLED", "true");
        let refused = |r: Result<bool, ConfigError>| {
            let e = r.unwrap_err();
            (e.kind(), e.name().to_owned())
        };
        assert_eq!(
            refused(check(&[on, ("DEPLOY_ENV", "production")])),
            (
                ConfigErrorKind::Invalid,
                "CORPORATE_RECOVERY_ENABLED".to_owned()
            )
        );
        assert_eq!(
            refused(check(&[on])),
            (ConfigErrorKind::Missing, "DEPLOY_ENV".to_owned())
        );
        for bad in [
            "",
            "Production",
            "prod",
            "PRODUCTION",
            "production ",
            "LOCAL",
        ] {
            assert_eq!(
                refused(check(&[on, ("DEPLOY_ENV", bad)])).1,
                "DEPLOY_ENV",
                "{bad:?}"
            );
        }
        // Kontrol positif: lingkungan non-production dengan pelaksana tersedia diterima.
        assert!(check(&[on, ("DEPLOY_ENV", "local")]).unwrap());
        assert!(check(&[on, ("DEPLOY_ENV", "staging")]).unwrap());
        // Flag mati: DEPLOY_ENV tidak diwajibkan dan production tidak ditolak (nilai tidak dikenal tetap ditolak,
        // KEPUTUSAN-998, test di bawah).
        assert!(!check(&[("DEPLOY_ENV", "production")]).unwrap());
        assert!(!check(&[("CORPORATE_RECOVERY_ENABLED", "false")]).unwrap());
        // Tanpa pelaksana: tetap ditolak di lingkungan apa pun, juga tanpa DEPLOY_ENV (KEPUTUSAN-960).
        for pairs in [vec![on, ("DEPLOY_ENV", "local")], vec![on]] {
            let e = check_worker_recovery_flag(&EnvSource::from_pairs(pairs), false).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, "CORPORATE_RECOVERY_ENABLED")
            );
        }
    }

    // trace: rancangan A32-T14 §3.5, KEPUTUSAN-998 (NEGATIF): DEPLOY_ENV tidak dikenal menggagalkan start worker
    // walaupun flag pemulihan mati; DEPLOY_ENV tidak diisi tetap diterima selama flag mati (KEPUTUSAN-980)
    #[test]
    fn worker_refuses_an_unknown_deploy_env_even_with_the_recovery_flag_off() {
        // Huruf besar dan spasi di depan/belakang tidak dinormalisasi (review kode B1-B2 butir 2).
        for bad in [
            "",
            "dev",
            "Production",
            "prod",
            " local",
            "local ",
            "LOCAL",
            "PRODUCTION",
            "production ",
        ] {
            for flag in [vec![], vec![("CORPORATE_RECOVERY_ENABLED", "false")]] {
                let mut pairs = flag.clone();
                pairs.push(("DEPLOY_ENV", bad));
                let e =
                    check_worker_recovery_flag(&EnvSource::from_pairs(pairs), true).expect_err(bad);
                assert_eq!(e.name(), "DEPLOY_ENV", "{bad:?}");
            }
        }
        assert!(!check_worker_recovery_flag(&EnvSource::from_pairs([]), true).unwrap());
    }

    // trace: rancangan A32-T14 §3.5, KEPUTUSAN-998: DeployEnv dan object_storage::Deployment menerima dan menolak teks
    // yang sama, dan pemetaannya tetap per nilai (kedua tipe tidak dapat menyimpang)
    #[test]
    fn deploy_env_maps_to_the_object_storage_deployment_for_every_value() {
        use object_storage::Deployment;
        for (text, env, dep) in [
            ("local", DeployEnv::Local, Deployment::Local),
            ("staging", DeployEnv::Staging, Deployment::Staging),
            ("production", DeployEnv::Production, Deployment::Production),
        ] {
            assert_eq!(text.parse::<DeployEnv>(), Ok(env), "{text}");
            assert_eq!(text.parse::<Deployment>(), Ok(dep), "{text}");
            assert_eq!(deploy_env_to_deployment(env), dep, "{text}");
        }
        // Review kode B0-B2 ulang R2: huruf besar dan spasi belakang ikut daftar.
        for bad in [
            "",
            "dev",
            "Production",
            "prod",
            " local",
            "local ",
            "LOCAL",
            "PRODUCTION",
            "production ",
        ] {
            assert!(bad.parse::<DeployEnv>().is_err(), "{bad:?}");
            assert!(bad.parse::<Deployment>().is_err(), "{bad:?}");
        }
    }

    // trace: rancangan A32-T14 §3.5, KEPUTUSAN-998 (NEGATIF dan positif): ApiConfig mengurai DEPLOY_ENV sekali; nilai
    // tidak dikenal menggagalkan start; object storage memakai lingkungan yang sama dengan pemeriksaan production
    #[test]
    fn api_config_parses_deploy_env_once_and_refuses_unknown_values() {
        // Huruf besar dan spasi di depan/belakang tidak dinormalisasi (review kode B1-B2 butir 2).
        for bad in [
            "",
            "dev",
            "Production",
            "prod",
            " local",
            "local ",
            "LOCAL",
            "PRODUCTION",
            "production ",
        ] {
            let e = ApiConfig::load(&api_env(&[("DEPLOY_ENV", bad)])).unwrap_err();
            assert_eq!(e.name(), "DEPLOY_ENV", "{bad:?}");
        }
        let https = (
            "OBJECT_STORAGE_ENDPOINT",
            "https://objek.ruang-sehat.invalid",
        );
        for (pairs, want) in [
            (vec![("DEPLOY_ENV", "local")], DeployEnv::Local),
            (vec![("DEPLOY_ENV", "staging"), https], DeployEnv::Staging),
            (
                vec![
                    ("DEPLOY_ENV", "production"),
                    https,
                    ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
                    (
                        "API_AUDIT_READER_DATABASE_URL",
                        "postgres://127.0.0.1:15433/ruang_sehat_audit",
                    ),
                ],
                DeployEnv::Production,
            ),
        ] {
            let c = ApiConfig::load(&api_env(&pairs)).unwrap();
            assert_eq!(c.deploy_env, want);
            assert_eq!(
                c.files.object_storage.deployment,
                deploy_env_to_deployment(want)
            );
        }
    }

    // trace: review T1 F1-T102 (jalur qpdf wajib absolut; kosong = tidak dipasang; temp dir dari env)
    #[test]
    fn pdf_inspector_requires_an_absolute_qpdf_path() {
        let load = |pairs: &[(&'static str, &'static str)]| {
            load_pdf_inspector(&EnvSource::from_pairs(pairs.to_vec()))
        };
        assert!(load(&[]).unwrap().is_none());
        assert!(
            load(&[("PDF_INSPECTOR_QPDF_PATH", "  ")])
                .unwrap()
                .is_none()
        );
        for relative in ["qpdf", "./qpdf", "bin/qpdf", "../qpdf"] {
            let e = load(&[("PDF_INSPECTOR_QPDF_PATH", relative)]).unwrap_err();
            assert_eq!(e.name(), "PDF_INSPECTOR_QPDF_PATH", "{relative}");
        }
        let c = load(&[
            ("PDF_INSPECTOR_QPDF_PATH", "/usr/bin/qpdf"),
            ("PDF_INSPECTOR_TEMP_DIR", "/var/lib/ruang-sehat/pdf"),
            ("PDF_INSPECTOR_TIMEOUT_SECONDS", "20"),
        ])
        .unwrap()
        .unwrap();
        assert_eq!(c.program, PathBuf::from("/usr/bin/qpdf"));
        assert_eq!(c.temp_dir, PathBuf::from("/var/lib/ruang-sehat/pdf"));
        assert_eq!((c.timeout.as_secs(), c.cpu_limit_seconds), (20, 25));
        let e = load(&[
            ("PDF_INSPECTOR_QPDF_PATH", "/usr/bin/qpdf"),
            ("PDF_INSPECTOR_TIMEOUT_SECONDS", "0"),
        ])
        .unwrap_err();
        assert_eq!(e.name(), "PDF_INSPECTOR_TIMEOUT_SECONDS");
    }

    // trace: US-101 AC3, review keamanan S3 (kunci SES worker terpisah dari relay, opsional)
    #[test]
    fn notice_email_uses_its_own_ses_kv_path_and_is_optional() {
        let base = [
            ("DEPLOY_ENV", "local"),
            ("OPENBAO_ADDR", "http://127.0.0.1:18200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis-worker"),
            ("NOTICE_EMAIL_FROM", "noreply@uji.example"),
            ("NOTICE_SES_CONFIGURATION_SET", "notice-uji"),
        ];
        assert!(
            NoticeEmailConfig::load(&EnvSource::from_pairs([("DEPLOY_ENV", "local")]))
                .unwrap()
                .is_none()
        );
        let load = |extra: &[(&str, &str)]| {
            let mut pairs = base.to_vec();
            pairs.extend_from_slice(extra);
            NoticeEmailConfig::load(&EnvSource::from_pairs(pairs))
        };
        // Wajib punya path sendiri; path lama bersama relay tidak diterima sebagai pengganti.
        assert!(load(&[]).is_err());
        assert!(load(&[("SES_CREDENTIALS_KV_PATH", "ruang-sehat/ses/email-relay")]).is_err());
        // Sama dengan entri relay ditolak.
        assert!(
            load(&[
                ("SES_CREDENTIALS_KV_PATH", "ruang-sehat/ses/email-relay"),
                (
                    "NOTICE_SES_CREDENTIALS_KV_PATH",
                    "ruang-sehat/ses/email-relay"
                ),
            ])
            .is_err()
        );
        let ok = load(&[
            ("SES_CREDENTIALS_KV_PATH", "ruang-sehat/ses/email-relay"),
            ("NOTICE_SES_CREDENTIALS_KV_PATH", "rs/ses/notice-worker"),
        ])
        .unwrap()
        .unwrap();
        let EmailProviderConfig::Ses(ses) = &ok.provider else {
            panic!("ses");
        };
        assert_eq!(ses.kv_path, "rs/ses/notice-worker");
        assert_eq!(ses.kv_mount, "secret");
    }

    fn smtp_pairs() -> Vec<(&'static str, &'static str)> {
        vec![
            ("EMAIL_PROVIDER", "smtp"),
            ("SMTP_HOST", "smtp.hostinger.com"),
            ("SMTP_PORT", "465"),
            ("SMTP_TLS_MODE", "implicit"),
        ]
    }

    // trace: CR-059 — EMAIL_PROVIDER=smtp memuat pengaturan SMTP tanpa variabel SES; bawaan tetap ses.
    #[test]
    fn email_relay_and_worker_load_smtp_provider_without_ses_variables() {
        let mut relay = vec![
            ("DEPLOY_ENV", "staging"),
            ("EMAIL_RELAY_BIND", "127.0.0.1:2525"),
            ("EMAIL_RELAY_TLS_CERT_FILE", "/run/relay/cert.pem"),
            ("EMAIL_RELAY_TLS_KEY_FILE", "/run/relay/key.pem"),
            ("EMAIL_RELAY_ALLOWED_FROM", "noreply@uji.invalid"),
            ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis"),
            ("SMTP_CREDENTIALS_KV_PATH", "ruang-sehat/smtp/email-relay"),
        ];
        relay.extend(smtp_pairs());
        let c = EmailRelayConfig::load(&EnvSource::from_pairs(relay.clone())).unwrap();
        let EmailProviderConfig::Smtp(smtp) = &c.provider else {
            panic!("smtp");
        };
        assert_eq!(
            (smtp.host.as_str(), smtp.port, smtp.tls_mode),
            ("smtp.hostinger.com", 465, smtp_submit::TlsMode::Implicit)
        );
        assert_eq!((smtp.timeout_ms, smtp.kv_mount.as_str()), (8_000, "secret"));
        assert_eq!(smtp.kv_path, "ruang-sehat/smtp/email-relay");
        assert_eq!(smtp.ca_file, PathBuf::from(DEFAULT_CA_FILE));
        assert!(!format!("{c:?}").contains("token-uji-sintetis"));

        let mut worker = vec![
            ("DEPLOY_ENV", "local"),
            ("NOTICE_EMAIL_FROM", "noreply@uji.invalid"),
            ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis"),
            ("SMTP_TLS_MODE", "starttls"),
            ("SMTP_CREDENTIALS_KV_PATH", "ruang-sehat/smtp/email-relay"),
            (
                "NOTICE_SMTP_CREDENTIALS_KV_PATH",
                "ruang-sehat/smtp/notice-worker",
            ),
        ];
        worker.extend(
            smtp_pairs()
                .into_iter()
                .filter(|(k, _)| *k != "SMTP_TLS_MODE"),
        );
        let c = NoticeEmailConfig::load(&EnvSource::from_pairs(worker.clone()))
            .unwrap()
            .unwrap();
        let EmailProviderConfig::Smtp(smtp) = &c.provider else {
            panic!("smtp");
        };
        assert_eq!(smtp.tls_mode, smtp_submit::TlsMode::StartTls);
        assert_eq!(smtp.kv_path, "ruang-sehat/smtp/notice-worker");

        // Entri KV worker wajib ada dan tidak boleh sama dengan entri relay.
        let without: Vec<_> = worker
            .iter()
            .copied()
            .filter(|(k, _)| *k != "NOTICE_SMTP_CREDENTIALS_KV_PATH")
            .collect();
        let e = NoticeEmailConfig::load(&EnvSource::from_pairs(without)).unwrap_err();
        assert_eq!(e.name(), "NOTICE_SMTP_CREDENTIALS_KV_PATH");
        let mut same = worker.clone();
        same.push((
            "NOTICE_SMTP_CREDENTIALS_KV_PATH",
            "ruang-sehat/smtp/email-relay",
        ));
        let e = NoticeEmailConfig::load(&EnvSource::from_pairs(same)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "NOTICE_SMTP_CREDENTIALS_KV_PATH")
        );
    }

    // trace: CR-059 — nilai SMTP tidak valid ditolak saat start (gagal-tertutup), tanpa mode teks polos.
    #[test]
    fn smtp_settings_reject_invalid_values_by_name() {
        let base = || {
            let mut v = vec![
                ("DEPLOY_ENV", "local"),
                ("EMAIL_RELAY_BIND", "127.0.0.1:2525"),
                ("EMAIL_RELAY_TLS_CERT_FILE", "/run/relay/cert.pem"),
                ("EMAIL_RELAY_TLS_KEY_FILE", "/run/relay/key.pem"),
                ("EMAIL_RELAY_ALLOWED_FROM", "noreply@uji.invalid"),
                ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
                ("OPENBAO_TOKEN", "token-uji-sintetis"),
                ("SMTP_CREDENTIALS_KV_PATH", "ruang-sehat/smtp/email-relay"),
            ];
            v.extend(smtp_pairs());
            v
        };
        for (k, bad) in [
            ("EMAIL_PROVIDER", "hostinger"),
            ("EMAIL_PROVIDER", "SMTP"),
            ("SMTP_TLS_MODE", "none"),
            ("SMTP_TLS_MODE", "opportunistic"),
            ("SMTP_TLS_MODE", "plain"),
            ("SMTP_HOST", "smtp.hostinger.com:465"),
            ("SMTP_HOST", "SMTP.HOSTINGER.COM"),
            ("SMTP_PORT", "0"),
            ("SMTP_PORT", "70000"),
            ("SMTP_TIMEOUT_MS", "0"),
            ("SMTP_TIMEOUT_MS", "9001"),
        ] {
            let mut v: Vec<_> = base().into_iter().filter(|(n, _)| *n != k).collect();
            v.push((k, bad));
            let e = EmailRelayConfig::load(&EnvSource::from_pairs(v)).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, k),
                "{k}={bad}"
            );
        }
        for k in [
            "SMTP_HOST",
            "SMTP_PORT",
            "SMTP_TLS_MODE",
            "SMTP_CREDENTIALS_KV_PATH",
        ] {
            let v: Vec<_> = base().into_iter().filter(|(n, _)| *n != k).collect();
            let e = EmailRelayConfig::load(&EnvSource::from_pairs(v)).unwrap_err();
            assert_eq!((e.kind(), e.name()), (ConfigErrorKind::Missing, k), "{k}");
        }
    }

    // trace: CR-059 — production menolak SMTP (data Hostinger Mail di Prancis/Jerman) kecuali pengakuan L-16 tepat;
    // staging/local tidak butuh pengakuan; nilai pengakuan lain selalu ditolak.
    #[test]
    fn smtp_in_production_requires_the_l16_acknowledgement() {
        let relay = |deploy: &'static str, extra: &[(&'static str, &'static str)]| {
            let mut v = vec![
                ("DEPLOY_ENV", deploy),
                ("EMAIL_RELAY_BIND", "127.0.0.1:2525"),
                ("EMAIL_RELAY_TLS_CERT_FILE", "/run/relay/cert.pem"),
                ("EMAIL_RELAY_TLS_KEY_FILE", "/run/relay/key.pem"),
                ("EMAIL_RELAY_ALLOWED_FROM", "noreply@uji.invalid"),
                ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
                ("OPENBAO_TOKEN", "token-uji-sintetis"),
                ("SMTP_CREDENTIALS_KV_PATH", "ruang-sehat/smtp/email-relay"),
            ];
            v.extend(smtp_pairs());
            v.extend_from_slice(extra);
            EmailRelayConfig::load(&EnvSource::from_pairs(v))
        };
        let e = relay("production", &[]).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, SMTP_PRODUCTION_ACK)
        );
        for bad in ["1", "true", "yes", "l-16", "L16", " L-16"] {
            let e = relay("production", &[(SMTP_PRODUCTION_ACK, bad)]).unwrap_err();
            assert_eq!(e.name(), SMTP_PRODUCTION_ACK, "{bad}");
            // Salah ketik juga ditolak di luar production.
            let e = relay("staging", &[(SMTP_PRODUCTION_ACK, bad)]).unwrap_err();
            assert_eq!(e.name(), SMTP_PRODUCTION_ACK, "{bad}");
        }
        assert!(relay("production", &[(SMTP_PRODUCTION_ACK, "L-16")]).is_ok());
        assert!(relay("staging", &[]).is_ok());
        assert!(relay("local", &[]).is_ok());

        let worker = |deploy: &'static str, extra: &[(&'static str, &'static str)]| {
            let mut v = vec![
                ("DEPLOY_ENV", deploy),
                ("NOTICE_EMAIL_FROM", "noreply@uji.invalid"),
                ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
                ("OPENBAO_TOKEN", "token-uji-sintetis"),
                (
                    "NOTICE_SMTP_CREDENTIALS_KV_PATH",
                    "ruang-sehat/smtp/notice-worker",
                ),
            ];
            v.extend(smtp_pairs());
            v.extend_from_slice(extra);
            NoticeEmailConfig::load(&EnvSource::from_pairs(v))
        };
        assert_eq!(
            worker("production", &[]).unwrap_err().name(),
            SMTP_PRODUCTION_ACK
        );
        assert!(worker("production", &[(SMTP_PRODUCTION_ACK, "L-16")]).is_ok());
        // SES tetap bawaan dan tidak butuh pengakuan di production.
        let ses_prod = EnvSource::from_pairs([
            ("DEPLOY_ENV", "production"),
            ("NOTICE_EMAIL_FROM", "noreply@uji.invalid"),
            ("NOTICE_SES_CONFIGURATION_SET", "rs-notice"),
            ("OPENBAO_ADDR", "http://127.0.0.1:8200"),
            ("OPENBAO_TOKEN", "token-uji-sintetis"),
            ("NOTICE_SES_CREDENTIALS_KV_PATH", "rs/ses/notice-worker"),
        ]);
        let c = NoticeEmailConfig::load(&ses_prod).unwrap().unwrap();
        assert!(matches!(c.provider, EmailProviderConfig::Ses(_)));
    }

    // trace: KEPUTUSAN-1321 (rekening kosong = penagihan tidak aktif), KEPUTUSAN-1322 (14 hari kalender, 1..=365),
    // KEPUTUSAN-1324 (rekening lengkap atau tidak sama sekali; dummy nol ditolak di production; nilai tidak dicetak)
    #[test]
    fn corporate_billing_is_off_without_an_account_and_validated_when_set() {
        let c = ApiConfig::load(&api_env(&[])).unwrap();
        assert!(c.corporate_billing.account().is_none());
        assert_eq!(c.corporate_billing.payment_term_days(), 14);
        // Jangka berlaku walau tanpa rekening (US-1909 AC7: invoice tanpa rekening).
        let term_only =
            ApiConfig::load(&api_env(&[("CORPORATE_INVOICE_PAYMENT_TERM_DAYS", "21")])).unwrap();
        assert!(term_only.corporate_billing.account().is_none());
        assert_eq!(term_only.corporate_billing.payment_term_days(), 21);
        let empty = [
            ("CORPORATE_BILLING_BANK_NAME", ""),
            ("CORPORATE_BILLING_ACCOUNT_HOLDER", ""),
            ("CORPORATE_BILLING_ACCOUNT_NUMBER", ""),
        ];
        assert!(
            ApiConfig::load(&api_env(&empty))
                .unwrap()
                .corporate_billing
                .account()
                .is_none()
        );
        let full = [
            ("CORPORATE_BILLING_BANK_NAME", "Bank Contoh"),
            ("CORPORATE_BILLING_ACCOUNT_HOLDER", "PT Contoh Dummy"),
            ("CORPORATE_BILLING_ACCOUNT_NUMBER", "0000000000"),
            ("CORPORATE_INVOICE_PAYMENT_TERM_DAYS", "30"),
        ];
        let c = ApiConfig::load(&api_env(&full)).unwrap();
        assert_eq!(
            c.corporate_billing.account().map(|a| a.bank_name()),
            Some("Bank Contoh")
        );
        assert_eq!(c.corporate_billing.payment_term_days(), 30);
        for (drop, name) in [
            ("CORPORATE_BILLING_BANK_NAME", "CORPORATE_BILLING_BANK_NAME"),
            (
                "CORPORATE_BILLING_ACCOUNT_HOLDER",
                "CORPORATE_BILLING_ACCOUNT_HOLDER",
            ),
            (
                "CORPORATE_BILLING_ACCOUNT_NUMBER",
                "CORPORATE_BILLING_ACCOUNT_NUMBER",
            ),
        ] {
            let partial: Vec<_> = full.iter().copied().filter(|(k, _)| *k != drop).collect();
            let e = ApiConfig::load(&api_env(&partial)).unwrap_err();
            assert_eq!(
                (e.kind(), e.name()),
                (ConfigErrorKind::Invalid, name),
                "{drop}"
            );
        }
        let mut bad_number = full.to_vec();
        bad_number[2] = ("CORPORATE_BILLING_ACCOUNT_NUMBER", "1234-5678-90");
        let e = ApiConfig::load(&api_env(&bad_number)).unwrap_err();
        assert_eq!(e.name(), "CORPORATE_BILLING_ACCOUNT_NUMBER");
        assert!(!e.to_string().contains("1234"), "{e}");
        for term in ["0", "366", "x"] {
            let mut t = full.to_vec();
            t[3] = ("CORPORATE_INVOICE_PAYMENT_TERM_DAYS", term);
            let e = ApiConfig::load(&api_env(&t)).unwrap_err();
            assert_eq!(e.name(), "CORPORATE_INVOICE_PAYMENT_TERM_DAYS", "{term}");
            // Juga saat penagihan tidak aktif.
            let e = ApiConfig::load(&api_env(&[("CORPORATE_INVOICE_PAYMENT_TERM_DAYS", term)]))
                .unwrap_err();
            assert_eq!(e.name(), "CORPORATE_INVOICE_PAYMENT_TERM_DAYS", "{term}");
        }
        let mut prod = full.to_vec();
        prod.extend([
            ("DEPLOY_ENV", "production"),
            (
                "OBJECT_STORAGE_ENDPOINT",
                "https://objek.ruang-sehat.invalid",
            ),
            ("TRUSTED_PROXY_CIDRS", "172.30.0.10/32"),
        ]);
        let e = ApiConfig::load(&api_env(&prod)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "CORPORATE_BILLING_ACCOUNT_NUMBER")
        );
    }
}
