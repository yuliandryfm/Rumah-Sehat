//! Pemilihan subcommand dan siklus hidup proses. Satu biner, satu argumen: nama subcommand.
//!
//! Semua subcommand berfungsi: `api`, `worker` (F1-T34: pengambil event Keycloak, kunci 7001002; antrean job
//! menyusul di task pemakainya), `audit-relay` (F1-T24), `audit-verify` (F1-T25), `email-relay` (F1-T36,
//! ADR-026), dan `otp-relay` (A32-T3, ADR-032).

use crate::access_audit::AuditDenialRecorder;
use crate::app::{AppServices, AppState, build_router};
use crate::config::{
    ApiConfig, AuditRelayConfig, AuditVerifyConfig, DeployEnv, EmailProviderConfig,
    EmailRelayConfig, OtpInboundKind, OtpRelayConfig, OtpSenderKind, StaticCodeSource,
    WorkerConfig,
};
use crate::http_support::EnvelopeRenderer;
use crate::modules::audit_log::api::{AuditLogReader, reader_pool};
use crate::modules::content_support::api::ComplaintServices;
use crate::modules::corporate::api::CorporateRecoveryServices;
use crate::modules::identity::api::{
    AccountChangeListener, AccountDirectory, AdminAccounts, CorporateHrAccounts, EmailQuota,
    IdpNotConfigured, PatientRegistrationGuard, ProvisionerNotConfigured,
};
use crate::modules::platform::api::{
    DatabaseReadiness, FileStorage, QpdfInspector, ReadinessCheck,
};
use crate::modules::privacy::api::ConsentTextReadiness;
use crate::modules::profile::api::IdentityServices;
use crate::rate_limit::RateLimiter;
use audit_store::anchor::{AnchorStore, FileAnchorStore};
use audit_store::verify::{VerifierSettings, VerifyOutcome};
use authn::{
    Algorithm, AuthState, Authenticator, AuthnConfig, Backend, HttpJwksSource, Realm, RealmConfig,
};
use authz::{DEFAULT_DENIAL_AUDIT_CONCURRENCY, DEFAULT_DENIAL_QUEUE_CAPACITY, DenialSink};
use crypto::{
    DataKeyring, KeyEncryptionKey, Keyring, KeyringConfig, System, TransitConfig, TransitKek,
    constant_time_eq,
};
use foundation::{Clock, Sensitive, SystemClock};
use observability::{BaseConfig, Component, ConfigError, EnvSource, JsonLogLayer, install};
use platform_jobs::lock::RS_KEYCLOAK_EVENT_PULLER;
use sqlx::postgres::PgPoolOptions;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use valkey::{Valkey, ValkeyConfig};

/// Teks bantuan.
pub const USAGE: &str = "pemakaian: rs-backend <api|worker|audit-relay|audit-verify|email-relay|otp-relay|bootstrap-super-admin>";

/// Subcommand yang dikenal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Server HTTP API.
    Api,
    /// Pekerja latar: pengambil event Keycloak (F1-T34).
    Worker,
    /// Relay audit (F1-T24).
    AuditRelay,
    /// Verifikasi rantai audit (F1-T25).
    AuditVerify,
    /// Relay SMTP ke SES API v2 (F1-T36, ADR-026).
    EmailRelay,
    /// Relay kode masuk WhatsApp untuk Keycloak (A32-T3, ADR-032).
    OtpRelay,
    /// Bootstrap Super Admin pertama, perintah satu kali (F1-T65, US-208 AC4).
    BootstrapSuperAdmin,
}

/// Galat argumen baris perintah. Nilai argumen tidak pernah disertakan di pesan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliError {
    /// Tidak ada subcommand.
    Missing,
    /// Nama subcommand tidak dikenal.
    Unknown,
    /// Argumen lebih dari satu.
    Extra,
}

impl Command {
    /// Mengurai argumen setelah nama program.
    pub fn parse(args: &[String]) -> Result<Self, CliError> {
        let mut it = args.iter();
        let name = it.next().ok_or(CliError::Missing)?;
        if it.next().is_some() {
            return Err(CliError::Extra);
        }
        match name.as_str() {
            "api" => Ok(Self::Api),
            "worker" => Ok(Self::Worker),
            "audit-relay" => Ok(Self::AuditRelay),
            "audit-verify" => Ok(Self::AuditVerify),
            "email-relay" => Ok(Self::EmailRelay),
            "otp-relay" => Ok(Self::OtpRelay),
            "bootstrap-super-admin" => Ok(Self::BootstrapSuperAdmin),
            _ => Err(CliError::Unknown),
        }
    }

    /// Nilai field `component` di log (coding-standards §4.1).
    pub fn component(self) -> Component {
        match self {
            Self::Api => Component::Api,
            Self::Worker => Component::Worker,
            Self::AuditRelay => Component::AuditRelay,
            Self::AuditVerify => Component::AuditVerify,
            Self::EmailRelay => Component::EmailRelay,
            Self::OtpRelay => Component::OtpRelay,
            Self::BootstrapSuperAdmin => Component::AdminBootstrap,
        }
    }

    /// Nama subcommand.
    pub fn name(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Worker => "worker",
            Self::AuditRelay => "audit-relay",
            Self::AuditVerify => "audit-verify",
            Self::EmailRelay => "email-relay",
            Self::OtpRelay => "otp-relay",
            Self::BootstrapSuperAdmin => "bootstrap-super-admin",
        }
    }
}

/// Konfigurasi bertipe per subcommand (KEPUTUSAN-132): setiap proses hanya memuat yang dibutuhkannya.
enum Loaded {
    Api(Box<ApiConfig>),
    Worker(Box<WorkerConfig>),
    AuditRelay(AuditRelayConfig),
    AuditVerify(AuditVerifyConfig),
    EmailRelay(Box<EmailRelayConfig>),
    OtpRelay(Box<OtpRelayConfig>),
    BootstrapSuperAdmin(Box<crate::admin_bootstrap::BootstrapConfig>),
}

impl Loaded {
    fn load(command: Command, env: &EnvSource) -> Result<Self, ConfigError> {
        Ok(match command {
            Command::Api => Self::Api(Box::new(ApiConfig::load(env)?)),
            Command::Worker => Self::Worker(Box::new(WorkerConfig::load(env)?)),
            Command::AuditRelay => Self::AuditRelay(AuditRelayConfig::load(env)?),
            Command::AuditVerify => Self::AuditVerify(AuditVerifyConfig::load(env)?),
            Command::EmailRelay => Self::EmailRelay(Box::new(EmailRelayConfig::load(env)?)),
            Command::OtpRelay => Self::OtpRelay(Box::new(OtpRelayConfig::load(env)?)),
            Command::BootstrapSuperAdmin => Self::BootstrapSuperAdmin(Box::new(
                crate::admin_bootstrap::BootstrapConfig::load(env)?,
            )),
        })
    }

    fn base(&self) -> &BaseConfig {
        match self {
            Self::Api(c) => &c.base,
            Self::Worker(c) => &c.base,
            Self::AuditRelay(c) => &c.base,
            Self::AuditVerify(c) => &c.base,
            Self::EmailRelay(c) => &c.base,
            Self::OtpRelay(c) => &c.base,
            Self::BootstrapSuperAdmin(c) => &c.base,
        }
    }
}

/// Menjalankan proses. `args` adalah argumen setelah nama program.
pub fn run(args: &[String], env: &EnvSource) -> ExitCode {
    let command = match Command::parse(args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{USAGE} ({e:?})");
            return ExitCode::from(2);
        }
    };
    let loaded = match Loaded::load(command, env) {
        Ok(c) => c,
        Err(e) => {
            // ConfigError tidak memuat nilai, hanya nama variabel dan jenis galat.
            eprintln!("konfigurasi tidak valid: {e}");
            return ExitCode::from(78);
        }
    };
    let layer = JsonLogLayer::new(
        command.component(),
        loaded.base().log_level,
        Arc::new(SystemClock),
    );
    if install(layer).is_err() {
        eprintln!("subscriber log global sudah terpasang");
        return ExitCode::FAILURE;
    }
    crate::response_guard::install_panic_hook();
    match loaded {
        Loaded::Api(config) => run_api(*config),
        Loaded::Worker(config) => run_worker(*config),
        Loaded::AuditRelay(config) => run_audit_relay(config),
        Loaded::AuditVerify(config) => run_audit_verify(config),
        Loaded::EmailRelay(config) => run_email_relay(*config),
        Loaded::OtpRelay(config) => run_otp_relay(*config),
        Loaded::BootstrapSuperAdmin(config) => crate::admin_bootstrap::run(*config),
    }
}

fn runtime() -> Option<tokio::runtime::Runtime> {
    match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(r) => Some(r),
        Err(_) => {
            tracing::error!("runtime_start_failed");
            None
        }
    }
}

/// `audit-relay`: satu relay aktif (kunci 7001001), instans lain siaga; berhenti pada SIGINT/SIGTERM.
fn run_audit_relay(config: AuditRelayConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let anchors: Arc<dyn AnchorStore> = match FileAnchorStore::new(&config.anchor_dir) {
        Ok(s) => Arc::new(s),
        Err(_) => {
            tracing::error!("audit_anchor_dir_unusable");
            return ExitCode::FAILURE;
        }
    };
    let settings = audit::relay::RelaySettings {
        lock_key: platform_jobs::lock::RS_AUDIT_RELAY,
        app_database_url: config.app_database_url,
        audit_database_url: config.audit_database_url,
        batch_size: config.batch_size.get(),
        poll_interval: Duration::from_millis(config.poll_ms),
        retry_interval: Duration::from_millis(config.retry_ms),
        anchors,
        anchor_interval: Duration::from_secs(config.anchor_interval_secs),
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    tracing::info!(lock_key = settings.lock_key.key(), "audit_relay_starting");
    runtime.block_on(async move {
        tokio::select! {
            () = audit::relay::run_relay(settings, clock) => {}
            () = shutdown_signal() => {}
        }
    });
    tracing::info!("audit_relay_stopped");
    ExitCode::SUCCESS
}

/// Batas waktu satu permintaan ke OpenBao saat memuat kredensial penyedia email (SES/SMTP).
const OPENBAO_TIMEOUT: Duration = Duration::from_secs(5);

/// Batas waktu seluruh panggilan `encrypt` nomor WhatsApp di transaksi pendaftaran pasien (CR-048 B48-T5, catatan
/// review 1): koneksi database dan kunci baris akun baru tertahan selama panggilan, jadi lebih ketat dari
/// [`OPENBAO_TIMEOUT`]. Lewat batas = pendaftaran `503` dan transaksi dibatalkan.
const PHONE_SEAL_TIMEOUT: Duration = Duration::from_secs(2);

/// `email-relay` (F1-T36, ADR-026; CR-059): memuat sertifikat TLS relay dan kredensial penyedia email (kunci akses
/// SES atau username/password SMTP, sesuai `EMAIL_PROVIDER`) dari OpenBao KV saat start (rotasi = restart proses),
/// lalu melayani SMTP sampai SIGINT/SIGTERM. Galat start keluar dengan kode gagal tanpa mencetak nilai rahasia.
fn run_email_relay(config: EmailRelayConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    runtime.block_on(async move {
        let tls = match email_relay::server_tls(&config.tls_cert_file, &config.tls_key_file) {
            Ok(t) => t,
            Err(e) => {
                tracing::error!(error = %e, "relay_tls_setup_failed");
                return ExitCode::FAILURE;
            }
        };
        let openbao = crypto::OpenBaoConfig {
            address: config.openbao_addr.clone(),
            token: config.openbao_token.clone(),
            timeout: OPENBAO_TIMEOUT,
        };
        let sender = match &config.provider {
            EmailProviderConfig::Ses(ses_cfg) => {
                let credentials =
                    match ses::load_from_openbao(&openbao, &ses_cfg.kv_mount, &ses_cfg.kv_path)
                        .await
                    {
                        Ok(c) => c,
                        Err(e) => {
                            tracing::error!(error = %e, "relay_ses_credentials_failed");
                            return ExitCode::FAILURE;
                        }
                    };
                match ses::SesClient::new(&ses_config(ses_cfg, credentials)) {
                    Ok(c) => email_relay::ProviderSender::Ses(email_relay::SesSender::new(
                        c,
                        Arc::new(SystemClock),
                    )),
                    Err(e) => {
                        tracing::error!(error = %e, "relay_ses_setup_failed");
                        return ExitCode::FAILURE;
                    }
                }
            }
            EmailProviderConfig::Smtp(smtp_cfg) => {
                let credentials = match smtp_submit::load_from_openbao(
                    &openbao,
                    &smtp_cfg.kv_mount,
                    &smtp_cfg.kv_path,
                )
                .await
                {
                    Ok(c) => c,
                    Err(e) => {
                        tracing::error!(error = %e, "relay_smtp_credentials_failed");
                        return ExitCode::FAILURE;
                    }
                };
                match smtp_submit::SmtpClient::new(&smtp_config(smtp_cfg, credentials)) {
                    Ok(c) => email_relay::ProviderSender::Smtp(email_relay::SmtpSender::new(c)),
                    Err(e) => {
                        tracing::error!(error = %e, "relay_smtp_setup_failed");
                        return ExitCode::FAILURE;
                    }
                }
            }
        };
        tracing::info!(provider = sender.label(), "relay_email_provider");
        let relay = match email_relay::Relay::new(config.relay_settings(), tls, sender) {
            Ok(r) => r,
            Err(e) => {
                tracing::error!(error = %e, "relay_setup_failed");
                return ExitCode::FAILURE;
            }
        };
        let listener = match TcpListener::bind(config.bind).await {
            Ok(l) => l,
            Err(_) => {
                tracing::error!("relay_bind_failed");
                return ExitCode::FAILURE;
            }
        };
        match listener.local_addr() {
            Ok(addr) => tracing::info!(bind = %addr, "relay_listening"),
            Err(_) => tracing::info!("relay_listening"),
        }
        tokio::select! {
            () = relay.serve(listener) => {}
            () = shutdown_signal() => {}
        }
        tracing::info!("relay_stopped");
        ExitCode::SUCCESS
    })
}

/// `otp-relay` (A32-T3, ADR-032): memuat TLS, token pembawa, dan `K_host` dari OpenBao KV saat start, lalu melayani
/// HTTPS sampai SIGINT/SIGTERM. Galat start tidak mencetak nilai.
fn run_otp_relay(config: OtpRelayConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    runtime.block_on(async move {
        let parts = match otp_relay_parts(&config).await {
            Ok(p) => p,
            Err(stage) => {
                tracing::error!(stage = stage, "challenge_relay_setup_failed");
                return ExitCode::FAILURE;
            }
        };
        observability::security::mfa_relay_started(parts.relay.sender_mode().as_str());
        let settings = otp_relay::ServerSettings {
            max_connections: 64,
            connection_timeout: Duration::from_secs(10),
            summary_log_interval: Duration::from_secs(60),
        };
        // Listener webhook publik WhatsApp Cloud API (TD-785) hanya bila `OTP_INBOUND=meta_cloud_api`; berhenti
        // bersama listener Keycloak.
        let webhook_parts = parts.webhook;
        let webhook = async move {
            match webhook_parts {
                Some((listener, hook, verifier)) => {
                    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
                    let settings = otp_relay::webhook::WebhookSettings::standard();
                    otp_relay::webhook::serve_webhook(listener, hook, verifier, clock, settings)
                        .await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            () = otp_relay::serve(parts.listener, parts.tls, parts.relay, parts.bearer, settings) => {}
            () = webhook => {}
            () = shutdown_signal() => {}
        }
        tracing::info!("challenge_relay_stopped");
        ExitCode::SUCCESS
    })
}

/// Listener webhook publik, rahasia Meta, dan penyimpanan tantangan bersama (TD-785).
type OtpWebhookParts = (
    TcpListener,
    otp_relay::meta::MetaWebhook,
    Arc<otp_relay::reverse::ReverseVerifier>,
);

struct OtpRelayParts {
    tls: otp_relay::TlsAcceptor,
    relay: otp_relay::Relay<otp_relay::ConfiguredSender>,
    bearer: otp_relay::BearerKey,
    listener: TcpListener,
    webhook: Option<OtpWebhookParts>,
}

async fn otp_relay_parts(config: &OtpRelayConfig) -> Result<OtpRelayParts, &'static str> {
    let tls =
        otp_relay::server_tls(&config.tls_cert_file, &config.tls_key_file).map_err(|_| "tls")?;
    let openbao = crypto::OpenBaoConfig {
        address: config.openbao_addr.clone(),
        token: config.openbao_token.clone(),
        timeout: OPENBAO_TIMEOUT,
    };
    let mut kv = crypto::read_kv_secret(&openbao, &config.kv_mount, &config.kv_path)
        .await
        .map_err(|_| "openbao")?;
    let bearer = kv
        .take("bearer")
        .and_then(|t| otp_relay::BearerKey::new(&t))
        .ok_or("bearer_key")?;
    let (key, id) = kv
        .take("mac_key")
        .zip(kv.take("mac_key_id"))
        .ok_or("mac_key")?;
    let key = otp_relay::MacKey::new(id.expose(), key.expose()).map_err(|_| "mac_key")?;
    // Kode tetap dan WABLAS hanya dengan DemoEnv (production: `None`, konfigurasi sudah menolak keduanya).
    let sender = match (config.sender, &config.static_code, config.demo_env) {
        (OtpSenderKind::Disabled, _, _) => {
            otp_relay::ConfiguredSender::Disabled(otp_relay::DisabledSender)
        }
        (OtpSenderKind::Static, Some(source), Some(demo_env)) => {
            let code = match source {
                StaticCodeSource::Env(c) => c.clone(),
                StaticCodeSource::Kv(path) => {
                    crypto::read_kv_secret(&openbao, &config.kv_mount, path)
                        .await
                        .map_err(|_| "openbao")?
                        .take("code")
                        .ok_or("static_sender")?
                }
            };
            otp_relay::ConfiguredSender::Static(
                otp_relay::StaticSender::new(demo_env, code.expose())
                    .map_err(|_| "static_sender")?,
            )
        }
        (OtpSenderKind::Static, _, _) => return Err("static_sender"),
        // WABLAS hanya dengan DemoEnv (production: konfigurasi sudah menolak; A32-T10, KEPUTUSAN-4010). Kredensial dari
        // entri KV terpisah `OTP_RELAY_WABLAS_KV_PATH` (field `token`, `secret_key`).
        (OtpSenderKind::Wablas, _, Some(demo_env)) => {
            let w = config.wablas.as_ref().ok_or("wablas_sender")?;
            let mut kv = crypto::read_kv_secret(&openbao, &config.kv_mount, &w.kv_path)
                .await
                .map_err(|_| "openbao")?;
            let (token, secret_key) = kv
                .take("token")
                .zip(kv.take("secret_key"))
                .ok_or("wablas_sender")?;
            otp_relay::ConfiguredSender::Wablas(
                otp_relay::wablas::WablasSender::new(
                    demo_env,
                    otp_relay::wablas::WablasSettings {
                        endpoint: &w.base_url,
                        ca_file: &w.ca_file,
                        timeout: otp_relay::wablas::MAX_TIMEOUT,
                        credentials: otp_relay::wablas::WablasCredentials { token, secret_key },
                    },
                )
                .map_err(|_| "wablas_sender")?,
            )
        }
        (OtpSenderKind::Wablas, _, None) => return Err("wablas_sender"),
    };
    // Angka ADR-032 butir 5; anggaran global dari konfigurasi.
    let limits = otp_relay::RelayLimits {
        per_account: 5,
        per_number: 10,
        numbers_per_account: 3,
        global_per_minute: config.global_per_minute,
    };
    let relay = otp_relay::Relay::new(key, sender, limits).map_err(|_| "random")?;
    // Reverse OTP (ADR-037): rute menyala hanya bila `OTP_INBOUND` diisi; simulator hanya dari DemoEnv (lapis 1).
    let relay = match (config.inbound, config.demo_env) {
        (None, _) => relay,
        (Some(OtpInboundKind::Simulator), Some(demo_env)) => relay
            .with_reverse(otp_relay::reverse::simulator(demo_env), limits)
            .map_err(|_| "random")?,
        (Some(OtpInboundKind::Simulator), None) => return Err("inbound"),
        (Some(OtpInboundKind::MetaCloudApi), _) => relay
            .with_reverse(otp_relay::reverse::meta_cloud_api(), limits)
            .map_err(|_| "random")?,
    };
    // Webhook WhatsApp Cloud API (ADR-037 butir 8a, TD-785): App Secret dan verify token dari KV OpenBao.
    let webhook = match (&config.webhook, relay.reverse_shared()) {
        (None, _) => None,
        (Some(w), Some(verifier)) => {
            let mut kv = crypto::read_kv_secret(&openbao, &config.kv_mount, &w.kv_path)
                .await
                .map_err(|_| "openbao")?;
            let (secret, token) = kv
                .take("app_secret")
                .zip(kv.take("verify_token"))
                .ok_or("meta_webhook")?;
            let hook = otp_relay::meta::MetaWebhook::from_config(
                secret.expose().as_bytes(),
                token.expose().as_bytes(),
            )
            .map_err(|_| "meta_webhook")?;
            let listener = TcpListener::bind(w.bind)
                .await
                .map_err(|_| "webhook_bind")?;
            Some((listener, hook, verifier))
        }
        (Some(_), None) => return Err("inbound"),
    };
    let listener = TcpListener::bind(config.bind).await.map_err(|_| "bind")?;
    Ok(OtpRelayParts {
        tls,
        relay,
        bearer,
        listener,
        webhook,
    })
}

/// Koneksi `rs_worker` paling banyak per instans `rs-backend worker` (skema fisik §10.3: 10 per instans, dua
/// instans = batas koneksi role `rs_worker` 20 di `db/roles/app.sql`).
pub const WORKER_CONNECTIONS_PER_INSTANCE: u32 = 10;

/// Ukuran pool bersama semua pekerja selain pengambil event Keycloak (TD-775): sisa anggaran per instans setelah pool
/// pengambil dan koneksi kunci 7001002-nya.
pub const WORKER_SHARED_POOL_MAX_CONNECTIONS: u32 = WORKER_CONNECTIONS_PER_INSTANCE
    - crate::modules::identity::api::PULLER_POOL_MAX_CONNECTIONS
    - crate::modules::identity::api::PULLER_LOCK_CONNECTIONS;

/// Koneksi `rs_worker` yang dapat dibuka satu proses worker: pool bersama, pool pengambil, dan koneksi kuncinya.
pub const WORKER_CONNECTION_BUDGET: u32 = WORKER_SHARED_POOL_MAX_CONNECTIONS
    + crate::modules::identity::api::PULLER_POOL_MAX_CONNECTIONS
    + crate::modules::identity::api::PULLER_LOCK_CONNECTIONS;

const _: () = assert!(WORKER_SHARED_POOL_MAX_CONNECTIONS >= 2);
const _: () = assert!(WORKER_CONNECTION_BUDGET <= WORKER_CONNECTIONS_PER_INSTANCE);

/// Pool bersama pekerja (§10.3: acquire 5 dtk, idle 10 mnt, umur 30 mnt). Galat hanya bila URL tidak valid.
fn worker_pool(url: &Sensitive<String>) -> Result<sqlx::PgPool, sqlx::Error> {
    PgPoolOptions::new()
        .max_connections(WORKER_SHARED_POOL_MAX_CONNECTIONS)
        .acquire_timeout(Duration::from_secs(5))
        .idle_timeout(Duration::from_secs(600))
        .max_lifetime(Duration::from_secs(1800))
        .connect_lazy(url.expose())
}

/// `worker`: pengambil event Keycloak E-01–E-04 ke `audit_outbox`, satu aktif (kunci 7001002), instans lain
/// siaga; berhenti pada SIGINT/SIGTERM (ADR-011 butir 10, F1-T34).
fn run_worker(config: WorkerConfig) -> ExitCode {
    use crate::modules::identity::api::{PullerSettings, run_idp_worker, run_puller};
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let events = config.keycloak_events;
    let client = match events.client() {
        Ok(c) => Arc::new(c),
        Err(_) => {
            tracing::error!("keycloak_event_client_invalid");
            return ExitCode::FAILURE;
        }
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let valkey_config = ValkeyConfig {
        url: config.valkey_url.clone(),
        op_timeout: Duration::from_millis(config.valkey_op_timeout_ms),
    };
    let directory_url = config.database_url.clone();
    let idp_config = config.idp.clone();
    let notice = config.notice_email.clone();
    let notification = config.notice_email.clone();
    let recovery_notice_email = config.notice_email.clone();
    let recovery_cancel_url = config.corporate_recovery_cancel_url.clone();
    let email_change_notices = config.email_change_notices.clone();
    let recovery_timings = config.corporate_recovery_timings;
    let corporate_notification = config.notice_email.clone();
    let admin_notification = config.notice_email.clone();
    let practitioner_notification = config.notice_email.clone();
    let invitation_email = config.notice_email.clone();
    let invitation_worker = config.corporate_invitation_worker.clone();
    let corporate_payments = config.corporate_payments.clone();
    let patient_payments = config.patient_payments.clone();
    let partner_delivery = config.partner_delivery.clone();
    let consultation_no_show_enabled = config.consultation_no_show_enabled;
    let expiry = config.registration_expiry;
    let recovery_settings = crate::modules::corporate::api::RecoveryWorkerSettings::new(
        config.corporate_recovery_enabled,
        config.corporate_recovery_timings,
    );
    let settings = PullerSettings {
        options: events.options(),
        database_url: config.database_url,
        poll_interval: events.poll_interval(),
        retry_interval: events.retry_interval(),
    };
    tracing::info!(
        lock_key = RS_KEYCLOAK_EVENT_PULLER.key(),
        realms = settings.options.realms.len(),
        "worker_starting"
    );
    let started = runtime.block_on(async move {
        // Pencabutan sesi dari event LOGOUT (TD-27): PostgreSQL sumber kebenaran, Valkey salinan (F1-T33).
        let Ok(valkey) = Valkey::connect_lazy(&valkey_config) else {
            tracing::error!("worker_valkey_url_invalid");
            return false;
        };
        // Satu pool `rs_worker` untuk semua pekerja selain pengambil event (TD-775): sebelumnya tiap pekerja membuat
        // pool sendiri sehingga kapasitas total melampaui batas koneksi role dan pekerja yang jarang berjalan
        // (pengingat jadwal) kehabisan koneksi setiap putaran.
        let Ok(shared) = worker_pool(&directory_url) else {
            tracing::error!("worker_database_url_invalid");
            return false;
        };
        let directory = Arc::new(AccountDirectory::new(
            shared.clone(),
            valkey,
            Arc::clone(&clock),
            Duration::from_secs(crate::modules::identity::api::DEFAULT_ACCOUNT_CACHE_TTL_SECONDS),
        ));
        // Worker IdP (ADR-030): rahasia klien manage-users dibaca dari OpenBao KV di sini, gagal-tertutup.
        // Salinan Valkey pencabutan sesi `factor_reset` (rancangan A32-T14 §2.5 langkah 5, KEPUTUSAN-1194): direktori
        // akun yang sama dengan pengambil event. Sakelar tulis reset TIDAK dipasang di sini (catatan review gate-1,
        // KEPUTUSAN-1190): prasyarat email pemilik sudah ditegakkan sejak A32-T14 B8a, tetapi pemasangan sakelar
        // menunggu keputusan TD-371.
        // Bukti A4 ubah email pasien (ADR-030 amandemen 2026-12-07): event LOGIN dibaca dengan klien pembaca event yang
        // sama dengan pengambil (`view-events`), bukan klien `manage-users`.
        let login_events = Arc::clone(&client);
        let (idp, idp_admin) =
            match idp_worker(&idp_config, shared.clone(), Arc::clone(&clock)).await {
                Ok(Some((w, admin))) => (
                    Some(
                        w.with_revocations(Arc::clone(&directory))
                            .with_login_events(login_events),
                    ),
                    Some(admin),
                ),
                Ok(None) => (None, None),
                Err(stage) => {
                    tracing::error!(stage, "idp_worker_start_failed");
                    return false;
                }
            };
        // Pemberitahuan email pemulihan akses HR (A32-T14 B8b, rancangan §4): alamat dibaca dari Keycloak lewat klien
        // worker IdP yang sama (KEPUTUSAN-1025), email lewat SES email aplikasi. Mati (gagal-tertutup: job tetap antre
        // dan eksekusi menunggu email pemilik) bila worker IdP, NOTICE_EMAIL_FROM, atau CORPORATE_RECOVERY_CANCEL_URL
        // tidak dikonfigurasi. Gagal memuat kunci SES tidak menghentikan worker lain (dicoba lagi tiap 60 detik).
        let recovery_notice_pool = shared.clone();
        let recovery_notice_clock = Arc::clone(&clock);
        let recovery_notice_loop = async move {
            let (Some(admin), Some(email), Some(cancel_url)) =
                (idp_admin, recovery_notice_email, recovery_cancel_url)
            else {
                tracing::warn!("corporate_recovery_notice_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            let pool = recovery_notice_pool;
            let addresses: Arc<dyn crate::modules::identity::api::BoundEmailReader> =
                Arc::new(crate::modules::identity::api::KeycloakBoundEmails::new(
                    pool.clone(),
                    admin,
                    Arc::clone(&recovery_notice_clock),
                ));
            loop {
                match recovery_notice_worker(
                    &email,
                    pool.clone(),
                    Arc::clone(&addresses),
                    recovery_timings,
                    cancel_url.clone(),
                    Arc::clone(&recovery_notice_clock),
                )
                .await
                {
                    Ok(jobs) => {
                        crate::modules::corporate::api::run_recovery_notice_jobs(jobs).await;
                        return;
                    }
                    Err(stage) => {
                        tracing::error!(stage, "corporate_recovery_notice_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Email aplikasi "Anda sudah punya akun" (F1-T50, US-101 AC3): hanya bila NOTICE_EMAIL_FROM diisi. Gagal
        // memuat kunci SES (OpenBao, entri KV khusus worker) TIDAK menghentikan worker IdP (review S3): pekerja
        // email mencoba lagi tiap 60 detik, job email tetap antre.
        let notice_pool = shared.clone();
        let notice_clock = Arc::clone(&clock);
        let notice_loop = async move {
            let Some(cfg) = notice else {
                tracing::info!("notice_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                match notice_worker(
                    Some(&cfg),
                    notice_pool.clone(),
                    Arc::clone(&notice_clock),
                    email_change_notices.clone(),
                )
                .await
                {
                    Ok(Some((jobs, settings))) => {
                        crate::modules::identity::api::run_notice_jobs(jobs, settings).await;
                        return;
                    }
                    Ok(None) => return,
                    Err(stage) => {
                        tracing::error!(stage, "notice_worker_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Notifikasi pasien (US-1001): mati bila NOTICE_EMAIL_FROM, NOTICE_APP_LINK, atau NOTICE_SUPPORT_CONTACT tidak
        // diisi (gagal-tertutup, job tetap antre). Gagal memuat kunci SES tidak menghentikan worker lain (review S3).
        let notification_pool = shared.clone();
        let notification_clock = Arc::clone(&clock);
        let notification_loop = async move {
            let Some((cfg, branding)) =
                notification.and_then(|c| c.branding.clone().map(|b| (c, b)))
            else {
                tracing::warn!("notification_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                let started = notification_worker(
                    &cfg,
                    branding.clone(),
                    notification_pool.clone(),
                    Arc::clone(&notification_clock),
                )
                .await;
                match started {
                    Ok(jobs) => jobs.run(Duration::from_secs(2)).await,
                    Err(stage) => {
                        tracing::error!(stage, "notification_worker_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Email HR korporat (CR-047 Paket 4, KEPUTUSAN-1292): mati bila NOTICE_EMAIL_FROM, NOTICE_CORPORATE_APP_LINK, atau
        // NOTICE_SUPPORT_CONTACT tidak diisi (gagal-tertutup, job tetap antre). Antrean terpisah dari email pasien.
        let corporate_pool = shared.clone();
        let corporate_clock = Arc::clone(&clock);
        let corporate_notification_loop = async move {
            let Some((cfg, branding)) =
                corporate_notification.and_then(|c| c.corporate_branding.clone().map(|b| (c, b)))
            else {
                tracing::warn!("notification_corporate_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                let started = corporate_notification_worker(
                    &cfg,
                    branding.clone(),
                    corporate_pool.clone(),
                    Arc::clone(&corporate_clock),
                )
                .await;
                match started {
                    Ok(jobs) => jobs.run(Duration::from_secs(2)).await,
                    Err(stage) => {
                        tracing::error!(
                            stage,
                            "notification_corporate_worker_start_failed_retrying"
                        );
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Email admin Ruang Sehat (US-1003 bagian admin, US-208 AC8): mati bila NOTICE_EMAIL_FROM,
        // NOTICE_BACKOFFICE_APP_LINK, atau NOTICE_SUPPORT_CONTACT tidak diisi (gagal-tertutup, job tetap antre). Antrean
        // terpisah dari email pasien dan HR korporat.
        let admin_pool = shared.clone();
        let admin_clock = Arc::clone(&clock);
        let admin_notification_loop = async move {
            let Some((cfg, branding)) =
                admin_notification.and_then(|c| c.admin_branding.clone().map(|b| (c, b)))
            else {
                tracing::warn!("notification_admin_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                let started = admin_notification_worker(
                    &cfg,
                    branding.clone(),
                    admin_pool.clone(),
                    Arc::clone(&admin_clock),
                )
                .await;
                match started {
                    Ok(jobs) => jobs.run(Duration::from_secs(2)).await,
                    Err(stage) => {
                        tracing::error!(stage, "notification_admin_worker_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Email tenaga kesehatan (US-1003, TD-1003): mati bila NOTICE_EMAIL_FROM, NOTICE_PRACTITIONER_APP_LINK, atau
        // NOTICE_SUPPORT_CONTACT tidak diisi (gagal-tertutup, job tetap antre). Antrean terpisah dari email lain.
        let practitioner_pool = shared.clone();
        let practitioner_clock = Arc::clone(&clock);
        let practitioner_notification_loop = async move {
            let Some((cfg, branding)) = practitioner_notification
                .and_then(|c| c.practitioner_branding.clone().map(|b| (c, b)))
            else {
                tracing::warn!("notification_practitioner_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                let started = practitioner_notification_worker(
                    &cfg,
                    branding.clone(),
                    practitioner_pool.clone(),
                    Arc::clone(&practitioner_clock),
                )
                .await;
                match started {
                    Ok(jobs) => jobs.run(Duration::from_secs(2)).await,
                    Err(stage) => {
                        tracing::error!(
                            stage,
                            "notification_practitioner_worker_start_failed_retrying"
                        );
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Pembersihan pendaftaran pasien yang tidak diaktivasi dalam 7 hari (KEPUTUSAN-526). Penyapu per akun memakai
        // FOR UPDATE SKIP LOCKED, aman dijalankan semua instans worker.
        let expiry_loop = crate::modules::identity::api::run_expiry_sweep(
            shared.clone(),
            Arc::clone(&clock),
            expiry,
        );
        // Pengingat jadwal PB-08 (US-1002): penguncian proyeksi FOR UPDATE SKIP LOCKED + catatan unik per pesanan dan
        // lingkup, aman dijalankan semua instans worker. Email ikut antrean notifikasi pasien (US-1001).
        let reminder_loop = crate::modules::ordering::api::run_appointment_reminders(
            shared.clone(),
            Arc::clone(&clock),
            crate::modules::ordering::api::ReminderSettings::DEFAULT,
        );
        // Kedaluwarsa batas bayar PB-07 pesanan pendaftaran klinik/lab (TD-749 butir d): kunci proyeksi FOR UPDATE SKIP
        // LOCKED dan pemeriksaan ulang di bawah kunci, aman dijalankan semua instans worker. Selalu berjalan; instruksi
        // yang ditutup dibatalkan di penyedia hanya bila pembayaran pasien dikonfigurasi (saat ini DOKU tiruan,
        // KEPUTUSAN-1797, yang tidak mendukung pembatalan).
        let unpaid_expiry_loop = {
            let p = shared.clone();
            let gateway: Option<Arc<dyn crate::modules::payment::api::PaymentGateway>> =
                match &patient_payments {
                    None => None,
                    Some(settings) => {
                        let Ok(simulation) = crate::modules::payment::api::DokuSimulation::new(
                            p.clone(),
                            &settings.simulation_page_url,
                        ) else {
                            tracing::error!("patient_payment_expiry_simulation_invalid");
                            return false;
                        };
                        tracing::warn!("patient_payment_expiry_simulation_mode");
                        Some(Arc::new(simulation))
                    }
                };
            crate::modules::payment::api::run_unpaid_registration_expiry(
                p,
                Arc::clone(&clock),
                gateway,
                crate::modules::payment::api::UnpaidExpirySettings::DEFAULT,
            )
        };
        // Kedatangan pendaftaran klinik/lab (US-404 AC2, AC3): "Check-in" menjadi "Selesai" di akhir hari kalender
        // rekanan dan "Terkonfirmasi" yang sudah diterima rekanan menjadi "Pasien tidak hadir" setelah jadwal berakhir.
        // Kunci proyeksi FOR UPDATE SKIP LOCKED dan pemeriksaan ulang di bawah kunci, aman dijalankan semua instans worker.
        let attendance_loop = crate::modules::ordering::api::run_registration_attendance(
            shared.clone(),
            Arc::clone(&clock),
            crate::modules::ordering::api::AttendanceSweepSettings::DEFAULT,
        );
        // Acuan retensi consultation_unpaid untuk pesanan konsultasi kedaluwarsa tanpa bayar sesudah jadwal sesi berakhir
        // (ADR-038 butir 5, TD-1301): kunci proyeksi FOR UPDATE SKIP LOCKED dan pemeriksaan ulang di bawah kunci, acuan
        // hanya untuk DEK yang belum beracuan, aman dijalankan semua instans worker. Tanpa pemusnahan (KEPUTUSAN-2027).
        let unpaid_anchor_loop = crate::modules::ordering::api::run_consultation_unpaid_anchors(
            shared.clone(),
            Arc::clone(&clock),
            crate::modules::ordering::api::UnpaidAnchorSettings::DEFAULT,
        );
        // Ketidakhadiran sesi konsultasi (US-307 AC1–AC3): "Tenaga kesehatan tidak hadir" + refund RF-04 atau "Pasien
        // tidak hadir" sesudah batas PB-03/PB-02 snapshot. Kunci proyeksi FOR UPDATE SKIP LOCKED dan penilaian ulang di
        // bawah kunci, aman dijalankan semua instans worker. Sakelar `CONSULTATION_NO_SHOW_ENABLED` (bawaan mati, ditolak
        // di production): jalur bergabung tenaga kesehatan belum ada (TD-2859), jadi pekerja yang menyala akan menjadikan
        // setiap sesi "Tenaga kesehatan tidak hadir" dengan refund RF-04 yang immutable.
        let no_show_loop = {
            let pool = shared.clone();
            let clock = Arc::clone(&clock);
            async move {
                if !consultation_no_show_enabled {
                    tracing::info!("consultation_no_show_worker_disabled");
                    std::future::pending::<()>().await;
                }
                crate::modules::ordering::api::run_consultation_no_shows(
                    pool,
                    clock,
                    crate::modules::ordering::api::NoShowSweepSettings::DEFAULT,
                )
                .await;
            }
        };
        // Pekerja refund (US-808, KEPUTUSAN-2682): tanpa penyedia refund (adaptor DOKU asli menunggu TD-1606, penyedia
        // tiruan tidak pernah dipasang di sini), putaran hanya menandai refund "Diproses" yang melewati PB-19 menjadi
        // "Perlu dicek" untuk ditangani Keuangan secara manual, dan menandai tereskalasi klaim refund yang melewati batas
        // keputusan PB-05 (US-807 AC5, AB-33). Kunci baris dan pemeriksaan ulang di bawah kunci, aman dijalankan semua
        // instans worker.
        let refund_loop = crate::modules::payment::api::run_refund_executor(
            shared.clone(),
            Arc::clone(&clock),
            None,
            crate::modules::payment::api::RefundSettings::DEFAULT,
        );
        // Kesehatan integrasi rekanan (US-1405 AC2): Aktif tanpa sinkron berhasil 30 menit menjadi Terganggu dan
        // pulih saat sinkron kembali berhasil. Mengunci baris rekanan dan memeriksa ulang di bawah kunci, aman dijalankan
        // semua instans worker.
        let integration_health_loop =
            crate::modules::integration_gateway::api::run_integration_health_sweep(
                shared.clone(),
                Arc::clone(&clock),
                crate::modules::integration_gateway::api::HealthSweepSettings::DEFAULT,
            );
        // Pemulihan akses HR (A32-T13b bagian 3e): eksekusi, kedaluwarsa, dan pembersihan token. Antrean memakai
        // FOR UPDATE SKIP LOCKED dan kunci advisory batas harian, aman dijalankan semua instans worker.
        let recovery_loop = crate::modules::corporate::api::run_recovery_worker(
            shared.clone(),
            Arc::clone(&clock),
            recovery_settings,
        );
        // Email undangan peserta korporat (US-1908): mati bila NOTICE_EMAIL_FROM, masa berlaku tautan (PB-24),
        // CORPORATE_INVITATION_LINK_URL, atau NOTICE_SUPPORT_CONTACT tidak diisi (gagal-tertutup, undangan tidak dibuat).
        // Gagal memuat kunci SES tidak menghentikan worker lain (dicoba lagi tiap 60 detik).
        let invitation_pool = shared.clone();
        let invitation_clock = Arc::clone(&clock);
        let invitation_loop = async move {
            let (Some(cfg), Some(settings)) = (invitation_email, invitation_worker) else {
                tracing::warn!("corporate_invitation_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            let pool = invitation_pool;
            loop {
                match notice_email_sender(&cfg, Arc::clone(&invitation_clock)).await {
                    Ok(provider) => {
                        let sender: Arc<dyn crate::modules::identity::api::NoticeSender> =
                            Arc::new(crate::modules::identity::api::ProviderNoticeSender::new(
                                provider,
                                cfg.from_address.clone(),
                                cfg.from_header(),
                                Arc::clone(&invitation_clock),
                            ));
                        crate::modules::corporate::api::run_invitation_worker(
                            pool,
                            Arc::clone(&invitation_clock),
                            sender,
                            settings,
                        )
                        .await;
                        return;
                    }
                    Err(stage) => {
                        tracing::error!(stage, "corporate_invitation_worker_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        // Rekonsiliasi harian pembayaran korporat (US-1924): mati bila pembayaran korporat tidak dikonfigurasi. Saat ini
        // hanya DOKU tiruan (KEPUTUSAN-1773; status dibaca dari database, sama dengan proses API). Putaran terjadwal unik
        // per tanggal bisnis (UQ parsial), aman dijalankan semua instans worker.
        let reconciliation_loop = match corporate_payments {
            None => {
                tracing::info!("corporate_reconciliation_disabled");
                None
            }
            Some(settings) => {
                let pool = shared.clone();
                let Ok(simulation) = crate::modules::payment::api::DokuSimulation::new(
                    pool.clone(),
                    &settings.simulation_page_url,
                ) else {
                    tracing::error!("corporate_reconciliation_simulation_invalid");
                    return false;
                };
                let Ok(payments) = crate::modules::corporate::api::CorporatePayments::simulated(
                    pool.clone(),
                    Arc::clone(&clock),
                    Arc::new(simulation),
                    settings.max_instruction_minutes,
                ) else {
                    tracing::error!("corporate_reconciliation_payments_invalid");
                    return false;
                };
                tracing::warn!("corporate_reconciliation_simulation_mode");
                Some(
                    crate::modules::corporate::api::run_reconciliation_scheduler(
                        pool,
                        Arc::clone(&clock),
                        Arc::new(payments),
                        Duration::from_secs(600),
                    ),
                )
            }
        };
        let reconciliation_loop = async move {
            match reconciliation_loop {
                Some(l) => l.await,
                None => std::future::pending::<()>().await,
            }
        };
        // Pekerja outbox integrasi keluar ke rekanan (TD-1320; US-402 AC2, US-1911): mati bila PARTNER_DELIVERY_ENABLED
        // tidak hidup (bawaan, gagal-aman: pesan tetap antre, dicatat sekali). Gagal merakit (OpenBao, berkas CA) tidak
        // menghentikan worker lain dan dicoba lagi tiap 60 detik. Pengambilan pesan memakai sewa
        // (`claim_integration_messages`), aman dijalankan semua instans worker.
        let delivery_pool = shared.clone();
        let delivery_clock = Arc::clone(&clock);
        let partner_delivery_loop = async move {
            let Some(cfg) = partner_delivery else {
                tracing::info!("partner_delivery_worker_disabled");
                std::future::pending::<()>().await;
                return;
            };
            loop {
                match partner_delivery_worker(
                    &cfg,
                    delivery_pool.clone(),
                    Arc::clone(&delivery_clock),
                )
                .await
                {
                    Ok(worker) => {
                        tracing::info!("partner_delivery_worker_starting");
                        worker.run(PARTNER_DELIVERY_POLL).await;
                        return;
                    }
                    Err(stage) => {
                        tracing::error!(stage, "partner_delivery_worker_start_failed_retrying");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                    }
                }
            }
        };
        let poll = idp_config.poll_interval();
        let idp_loop = async move {
            match idp {
                Some(w) => run_idp_worker(w, poll).await,
                None => std::future::pending::<()>().await,
            }
        };
        // Pengawas umur potret daftar sesi (US-110, TD-700): perulangan terpisah dari putaran worker IdP, sehingga
        // penyapu yang berhenti (worker IdP macet atau tidak menyala) tetap memicu `idp_session_list_stale`. Hanya
        // membaca; aman dijalankan semua instans worker.
        let session_watch_loop = crate::modules::identity::api::run_session_list_watch(
            shared.clone(),
            crate::modules::identity::api::SESSION_LIST_WATCH_INTERVAL,
        );
        tokio::select! {
            () = run_puller(settings, client, Arc::clone(&clock), directory) => {}
            () = idp_loop => {}
            () = session_watch_loop => {}
            () = notice_loop => {}
            () = notification_loop => {}
            () = corporate_notification_loop => {}
            () = admin_notification_loop => {}
            () = practitioner_notification_loop => {}
            () = expiry_loop => {}
            () = reminder_loop => {}
            () = unpaid_expiry_loop => {}
            () = attendance_loop => {}
            () = unpaid_anchor_loop => {}
            () = no_show_loop => {}
            () = refund_loop => {}
            () = integration_health_loop => {}
            () = recovery_loop => {}
            () = recovery_notice_loop => {}
            () = invitation_loop => {}
            () = reconciliation_loop => {}
            () = partner_delivery_loop => {}
            () = shutdown_signal() => {}
        }
        true
    });
    if !started {
        return ExitCode::FAILURE;
    }
    tracing::info!("worker_stopped");
    ExitCode::SUCCESS
}

/// Merakit pekerja email aplikasi (F1-T50): kredensial penyedia dari OpenBao saat start (rotasi = restart), adaptor
/// SES v2 langsung (ADR-026 butir 7) atau SMTP kotak surat (CR-059). `Ok(None)` = `NOTICE_EMAIL_FROM` tidak diisi.
/// Galat = tahap (tanpa nilai rahasia).
async fn notice_worker(
    notice: Option<&crate::config::NoticeEmailConfig>,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
    email_change: crate::modules::identity::api::EmailChangeNoticeSettings,
) -> Result<
    Option<(
        Arc<crate::modules::identity::api::NoticeJobs>,
        crate::modules::identity::api::NoticeJobSettings,
    )>,
    &'static str,
> {
    use crate::modules::identity::api::{
        NoticeJobSettings, NoticeJobs, NoticeSender, ProviderNoticeSender,
    };
    let Some(notice) = notice else {
        tracing::info!("notice_worker_disabled");
        return Ok(None);
    };
    let provider = notice_email_sender(notice, Arc::clone(&clock)).await?;
    let sender: Arc<dyn NoticeSender> = Arc::new(ProviderNoticeSender::new(
        provider,
        notice.from_address.clone(),
        notice.from_header(),
        Arc::clone(&clock),
    ));
    let jobs = Arc::new(NoticeJobs::new(pool, sender, clock).with_email_change(email_change));
    let settings = NoticeJobSettings {
        poll_interval: Duration::from_secs(2),
        lease: time::Duration::seconds(60),
        backoff: (time::Duration::seconds(30), time::Duration::minutes(30)),
    };
    tracing::info!("notice_worker_starting");
    Ok(Some((jobs, settings)))
}

/// Konfigurasi klien SES dari pengaturan proses.
fn ses_config(
    cfg: &crate::config::SesSettings,
    credentials: ses::AwsCredentials,
) -> ses::SesConfig {
    ses::SesConfig {
        local_endpoint: cfg.local_endpoint.clone(),
        ca_file: cfg.ca_file.clone(),
        timeout: Duration::from_millis(cfg.timeout_ms),
        configuration_set: cfg.configuration_set.clone(),
        credentials,
    }
}

/// Konfigurasi klien SMTP dari pengaturan proses (CR-059).
fn smtp_config(
    cfg: &crate::config::SmtpSettings,
    credentials: smtp_submit::SmtpCredentials,
) -> smtp_submit::SmtpConfig {
    smtp_submit::SmtpConfig {
        host: cfg.host.clone(),
        port: cfg.port,
        tls_mode: cfg.tls_mode,
        ca_file: cfg.ca_file.clone(),
        timeout: Duration::from_millis(cfg.timeout_ms),
        credentials,
    }
}

/// Penyedia email aplikasi: kredensial dari entri KV khusus worker (SES atau SMTP sesuai `EMAIL_PROVIDER`). Galat =
/// tahap (tanpa nilai rahasia).
async fn notice_email_sender(
    notice: &crate::config::NoticeEmailConfig,
    clock: Arc<dyn Clock>,
) -> Result<email_relay::ProviderSender, &'static str> {
    let openbao = crypto::OpenBaoConfig {
        address: notice.openbao_addr.clone(),
        token: notice.openbao_token.clone(),
        timeout: OPENBAO_TIMEOUT,
    };
    match &notice.provider {
        EmailProviderConfig::Ses(cfg) => {
            let credentials = ses::load_from_openbao(&openbao, &cfg.kv_mount, &cfg.kv_path)
                .await
                .map_err(|_| "notice_ses_credentials")?;
            let client = ses::SesClient::new(&ses_config(cfg, credentials))
                .map_err(|_| "notice_ses_setup")?;
            Ok(email_relay::ProviderSender::Ses(
                email_relay::SesSender::new(client, clock),
            ))
        }
        EmailProviderConfig::Smtp(cfg) => {
            let credentials = smtp_submit::load_from_openbao(&openbao, &cfg.kv_mount, &cfg.kv_path)
                .await
                .map_err(|_| "notice_smtp_credentials")?;
            let client = smtp_submit::SmtpClient::new(&smtp_config(cfg, credentials))
                .map_err(|_| "notice_smtp_setup")?;
            Ok(email_relay::ProviderSender::Smtp(
                email_relay::SmtpSender::new(client),
            ))
        }
    }
}

/// Merakit pekerja pemberitahuan pemulihan akses HR (A32-T14 B8b): kredensial penyedia email aplikasi dari OpenBao saat
/// start.
/// Galat = tahap (tanpa nilai rahasia).
async fn recovery_notice_worker(
    cfg: &crate::config::NoticeEmailConfig,
    pool: sqlx::PgPool,
    addresses: Arc<dyn crate::modules::identity::api::BoundEmailReader>,
    timings: crate::modules::corporate::api::RecoveryTimings,
    cancel_url: crate::modules::corporate::api::CancelUrl,
    clock: Arc<dyn Clock>,
) -> Result<Arc<crate::modules::corporate::api::RecoveryNoticeJobs>, &'static str> {
    use crate::modules::corporate::api::{
        ProviderRecoveryNoticeMailer, RecoveryNoticeJobs, RecoveryNoticeSettings,
    };
    let mailer = ProviderRecoveryNoticeMailer::new(
        notice_email_sender(cfg, Arc::clone(&clock)).await?,
        cfg.from_address.clone(),
        cfg.from_header(),
        Arc::clone(&clock),
    );
    let jobs = RecoveryNoticeJobs::new(
        pool,
        Arc::new(mailer),
        addresses,
        clock,
        RecoveryNoticeSettings::new(timings, cancel_url),
    )
    .map_err(|_| "corporate_recovery_notice_config")?;
    Ok(Arc::new(jobs))
}

/// Merakit pekerja notifikasi pasien (US-1001 slice 2). Galat = tahap (tanpa nilai rahasia).
async fn notification_worker(
    cfg: &crate::config::NoticeEmailConfig,
    branding: email_template::Branding,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<crate::modules::notification::api::NotificationJobs, &'static str> {
    use crate::modules::notification::api::{
        IdentityRecipientDirectory, NotificationJobs, ProviderMailSender, worker_config,
    };
    let sender = ProviderMailSender::new(
        notice_email_sender(cfg, Arc::clone(&clock)).await?,
        cfg.from_address.clone(),
        cfg.from_header(),
        Arc::clone(&clock),
    );
    let directory = IdentityRecipientDirectory::new(pool.clone());
    // Bukti pembayaran email "Pembayaran berhasil dan bukti bayar" (US-804 AC1) dibaca dari modul `payment`.
    let receipts = crate::modules::payment::api::PatientReceiptSource::new(pool.clone());
    let config = worker_config().map_err(|_| "notification_worker_config")?;
    tracing::info!("notification_worker_starting");
    Ok(NotificationJobs::new(
        pool,
        Arc::new(directory),
        Arc::new(receipts),
        Arc::new(sender),
        branding,
        clock,
        config,
    ))
}

/// Merakit pekerja email HR korporat (CR-047 Paket 4). Galat = tahap (tanpa nilai rahasia).
async fn corporate_notification_worker(
    cfg: &crate::config::NoticeEmailConfig,
    branding: email_template::Branding,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<crate::modules::notification::api::CorporateNotificationJobs, &'static str> {
    use crate::modules::notification::api::{
        CorporateHrRecipientDirectory, CorporateNotificationJobs, ProviderMailSender,
        corporate_worker_config,
    };
    let sender = ProviderMailSender::new(
        notice_email_sender(cfg, Arc::clone(&clock)).await?,
        cfg.from_address.clone(),
        cfg.from_header(),
        Arc::clone(&clock),
    );
    let directory = CorporateHrRecipientDirectory::new(pool.clone());
    let config = corporate_worker_config().map_err(|_| "notification_corporate_worker_config")?;
    tracing::info!("notification_corporate_worker_starting");
    Ok(CorporateNotificationJobs::new(
        pool,
        Arc::new(directory),
        Arc::new(sender),
        branding,
        clock,
        config,
    ))
}

/// Merakit pekerja email admin Ruang Sehat (US-1003 bagian admin). Galat = tahap (tanpa nilai rahasia).
async fn admin_notification_worker(
    cfg: &crate::config::NoticeEmailConfig,
    branding: email_template::Branding,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<crate::modules::notification::api::AdminNotificationJobs, &'static str> {
    use crate::modules::notification::api::{
        AdminIdentityRecipientDirectory, AdminNotificationJobs, ProviderMailSender,
        admin_worker_config,
    };
    let sender = ProviderMailSender::new(
        notice_email_sender(cfg, Arc::clone(&clock)).await?,
        cfg.from_address.clone(),
        cfg.from_header(),
        Arc::clone(&clock),
    );
    let directory = AdminIdentityRecipientDirectory::new(pool.clone());
    let config = admin_worker_config().map_err(|_| "notification_admin_worker_config")?;
    tracing::info!("notification_admin_worker_starting");
    Ok(AdminNotificationJobs::new(
        pool,
        Arc::new(directory),
        Arc::new(sender),
        branding,
        clock,
        config,
    ))
}

/// Merakit pekerja email tenaga kesehatan (US-1003, TD-1003); pola [`admin_notification_worker`].
async fn practitioner_notification_worker(
    cfg: &crate::config::NoticeEmailConfig,
    branding: email_template::Branding,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<crate::modules::notification::api::PractitionerNotificationJobs, &'static str> {
    use crate::modules::notification::api::{
        PractitionerIdentityRecipientDirectory, PractitionerNotificationJobs, ProviderMailSender,
        practitioner_worker_config,
    };
    let sender = ProviderMailSender::new(
        notice_email_sender(cfg, Arc::clone(&clock)).await?,
        cfg.from_address.clone(),
        cfg.from_header(),
        Arc::clone(&clock),
    );
    let directory = PractitionerIdentityRecipientDirectory::new(pool.clone());
    let config =
        practitioner_worker_config().map_err(|_| "notification_practitioner_worker_config")?;
    tracing::info!("notification_practitioner_worker_starting");
    Ok(PractitionerNotificationJobs::new(
        pool,
        Arc::new(directory),
        Arc::new(sender),
        branding,
        clock,
        config,
    ))
}

/// Merakit worker IdP (ADR-030) bila `IDP_WORKER_REALMS` diisi; `Ok(None)` = tidak dikonfigurasi. Klien Admin REST
/// ikut dikembalikan untuk pembaca alamat pemberitahuan pemulihan (A32-T14 B8b, KEPUTUSAN-1025). Galat = tahap (tanpa
/// nilai rahasia).
async fn idp_worker(
    cfg: &crate::modules::identity::api::IdpWorkerConfig,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<
    Option<(
        crate::modules::identity::api::IdpWorker,
        Arc<crate::modules::identity::api::IdpUserAdmin>,
    )>,
    &'static str,
> {
    use crate::modules::identity::api::{
        IdpUserAdmin, IdpWorker, idp_job_types, load_idp_credentials,
    };
    if !cfg.enabled() {
        tracing::info!("idp_worker_disabled");
        return Ok(None);
    }
    let credentials = load_idp_credentials(cfg)
        .await
        .map_err(|_| "idp_worker_credentials")?;
    let addr = cfg.keycloak_url.ok_or("idp_worker_keycloak_url")?;
    let admin = Arc::new(
        IdpUserAdmin::new(addr, cfg.timeout(), credentials)
            .map_err(|_| "idp_worker_keycloak_url")?,
    );
    let jobs = platform_jobs::WorkerConfig::new(
        platform_jobs::WorkerId::new("idp_worker").map_err(|_| "idp_worker_config")?,
        idp_job_types().map_err(|_| "idp_worker_config")?,
        cfg.batch_size(),
        time::Duration::seconds(i64::from(cfg.lease_secs)),
        platform_jobs::Backoff::new(time::Duration::seconds(5), time::Duration::minutes(10))
            .map_err(|_| "idp_worker_config")?,
    )
    .map_err(|_| "idp_worker_config")?;
    let worker =
        IdpWorker::new(pool, clock, Arc::clone(&admin), jobs).map_err(|_| "idp_worker_config")?;
    // CR-048 B48-T5 (KEPUTUSAN-1351): pembuka nomor penyangga pendaftaran pasien; token worker hanya `decrypt`
    // kunci `idp-phone`. Dekripsi butuh ciphertext sungguhan, jadi tidak diperiksa saat start: hak yang salah
    // terlihat sebagai job `idp_create_user` yang dicoba ulang (`phone_open`).
    let worker = match cfg.secrets.as_ref() {
        Some(s)
            if cfg
                .realms
                .realms()
                .contains(&crate::modules::identity::api::IdpRealm::Pasien) =>
        {
            let opener = crate::modules::identity::api::TransitPhoneCrypto::new(
                &crypto::OpenBaoConfig {
                    address: s.openbao_addr.clone(),
                    token: s.openbao_token.clone(),
                    timeout: cfg.timeout(),
                },
                s.phone_transit_mount.clone(),
                s.phone_transit_key.clone(),
            )
            .map_err(|_| "idp_worker_phone_transit")?;
            worker.with_phone_opener(Arc::new(opener))
        }
        _ => worker,
    };
    tracing::info!(realms = cfg.realms.realms().len(), "idp_worker_starting");
    Ok(Some((worker, admin)))
}

/// `audit-verify`: verifikasi rantai harian (kunci 7001003) atau sekali (`AUDIT_VERIFY_ONCE`).
fn run_audit_verify(config: AuditVerifyConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let anchors: Arc<dyn AnchorStore> = match FileAnchorStore::new(&config.anchor_dir) {
        Ok(s) => Arc::new(s),
        Err(_) => {
            tracing::error!("audit_anchor_dir_unusable");
            return ExitCode::FAILURE;
        }
    };
    let settings = VerifierSettings {
        lock_key: platform_jobs::lock::RS_AUDIT_VERIFY,
        database_url: config.database_url,
        anchors,
        interval: Duration::from_secs(config.interval_secs),
        retry_interval: Duration::from_millis(config.retry_ms),
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    tracing::info!(
        lock_key = settings.lock_key.key(),
        once = config.once,
        "audit_verify_starting"
    );
    if config.once {
        let result = runtime.block_on(audit_store::verify::verify_once(&settings, clock.as_ref()));
        return match result {
            Ok((report, Some(_))) if report.outcome == VerifyOutcome::Match => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }
    runtime.block_on(async move {
        tokio::select! {
            () = audit_store::verify::run_verifier(settings, clock) => {}
            () = shutdown_signal() => {}
        }
    });
    tracing::info!("audit_verify_stopped");
    ExitCode::SUCCESS
}

fn run_api(config: ApiConfig) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    match runtime.block_on(serve(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => {
            tracing::error!("api_stopped_with_error");
            ExitCode::FAILURE
        }
    }
}

async fn serve(config: ApiConfig) -> std::io::Result<()> {
    let listener = TcpListener::bind(config.base.http_bind).await?;
    // Galat penyiapan dicatat dengan nama bagian saja (tanpa nilai konfigurasi, KEPUTUSAN-132).
    let setup_failed = |part: &'static str| {
        tracing::error!(part = part, "api_setup_failed");
        std::io::Error::other("api_setup_failed")
    };
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let pool = PgPoolOptions::new()
        // Skema fisik §10.3 (KEPUTUSAN-139): acquire 3 dtk untuk api, idle 10 mnt, umur 30 mnt.
        .max_connections(config.database_max_connections.get())
        .acquire_timeout(Duration::from_secs(3))
        .idle_timeout(Duration::from_secs(600))
        .max_lifetime(Duration::from_secs(1800))
        .connect_lazy(config.database_url.expose())
        .map_err(|_| setup_failed("api_database_url"))?;
    // Pembaca database audit untuk halaman Audit Log (US-1502): login `rs_audit_reader_login` (hanya SELECT).
    // Pool dibangun `reader_pool` (baca-saja, batas waktu 10 dtk, rencana kustom; KEPUTUSAN-557).
    let audit_reader = match &config.audit_reader_database_url {
        None => {
            tracing::warn!("audit_log_reader_not_configured");
            None
        }
        Some(url) => Some(AuditLogReader::new(
            reader_pool(url.expose()).map_err(|_| setup_failed("api_audit_reader_database_url"))?,
        )),
    };
    let mut file_storage =
        FileStorage::new(&config.files).map_err(|_| setup_failed("object_storage"))?;
    // F1-T102: pemeriksa PDF (qpdf, KEPUTUSAN-86) hanya bila dikonfigurasi; tanpa itu PDF ditolak.
    if let Some(qpdf) = &config.pdf_inspector {
        // Direktori berkas sementara 0700 dan sisa `rs-pdf-*` proses sebelumnya dibersihkan (gagal cepat).
        QpdfInspector::prepare(qpdf).map_err(|_| setup_failed("pdf_inspector_temp_dir"))?;
        file_storage = file_storage.with_pdf_inspector(Arc::new(QpdfInspector::new(qpdf.clone())));
    }
    let files = Arc::new(file_storage);
    let jwks = HttpJwksSource::new(&config.admin_realm.jwks_url, Duration::from_secs(5))
        .map_err(|_| setup_failed("auth_admin_jwks_url"))?;
    let patient_jwks = HttpJwksSource::new(&config.patient_realm.jwks_url, Duration::from_secs(5))
        .map_err(|_| setup_failed("auth_patient_jwks_url"))?;
    let corporate_jwks =
        HttpJwksSource::new(&config.corporate_realm.jwks_url, Duration::from_secs(5))
            .map_err(|_| setup_failed("auth_corporate_jwks_url"))?;
    let health_worker_jwks =
        HttpJwksSource::new(&config.health_worker_realm.jwks_url, Duration::from_secs(5))
            .map_err(|_| setup_failed("auth_health_worker_jwks_url"))?;
    // Realm integrasi (US-1401, ADR-014 butir 3): hanya bila dikonfigurasi; tanpanya API rekanan tidak aktif (404).
    let integration_realm = match &config.integration_realm {
        None => None,
        Some(realm) => {
            let integration_jwks = HttpJwksSource::new(&realm.jwks_url, Duration::from_secs(5))
                .map_err(|_| setup_failed("auth_integration_jwks_url"))?;
            // Klien (`azp`) dipetakan ke rekanan lewat database di setiap permintaan, bukan daftar statis di sini.
            Some(RealmConfig {
                realm: Realm::Integrasi,
                issuer: realm.issuer.clone(),
                audiences: vec![realm.audience.clone()],
                algorithms: vec![Algorithm::RS256],
                authorized_parties: Vec::new(),
                jwks: Arc::new(integration_jwks),
            })
        }
    };
    let partner_api_enabled = integration_realm.is_some();
    let authenticator = Authenticator::new(
        AuthnConfig::with_defaults(
            Backend::RuangSehat,
            [
                RealmConfig {
                    realm: Realm::Admin,
                    issuer: config.admin_realm.issuer.clone(),
                    audiences: vec![config.admin_realm.audience.clone()],
                    algorithms: vec![Algorithm::RS256],
                    authorized_parties: Vec::new(),
                    jwks: Arc::new(jwks),
                },
                // Realm pasien (F1-T61): endpoint /patient/v1, pola yang sama dengan realm admin.
                RealmConfig {
                    realm: Realm::Pasien,
                    issuer: config.patient_realm.issuer.clone(),
                    audiences: vec![config.patient_realm.audience.clone()],
                    algorithms: vec![Algorithm::RS256],
                    authorized_parties: Vec::new(),
                    jwks: Arc::new(patient_jwks),
                },
                // Realm korporat (F1-T100): endpoint /v1/corporate untuk HR perusahaan, audience sendiri
                // (ADR-027 butir 2); token realm ini ditolak di endpoint lain dan sebaliknya.
                RealmConfig {
                    realm: Realm::Korporat,
                    issuer: config.corporate_realm.issuer.clone(),
                    audiences: vec![config.corporate_realm.audience.clone()],
                    algorithms: vec![Algorithm::RS256],
                    authorized_parties: Vec::new(),
                    jwks: Arc::new(corporate_jwks),
                },
                // Realm nakes (US-202 B2): endpoint /practitioner/v1 terautentikasi, pola sama dengan realm pasien
                // (audience sendiri, bukti faktor kedua `amr` wajib).
                RealmConfig {
                    realm: Realm::Nakes,
                    issuer: config.health_worker_realm.issuer.clone(),
                    audiences: vec![config.health_worker_realm.audience.clone()],
                    algorithms: vec![Algorithm::RS256],
                    authorized_parties: Vec::new(),
                    jwks: Arc::new(health_worker_jwks),
                },
            ]
            .into_iter()
            .chain(integration_realm)
            .collect(),
        ),
        Arc::clone(&clock),
    )
    .map_err(|_| setup_failed("auth_realms"))?;

    let auth = AuthState::new(
        Arc::new(authenticator),
        Arc::new(EnvelopeRenderer::new(&config.problem_type_base)),
    );
    let valkey = Valkey::connect_lazy(&ValkeyConfig {
        url: config.valkey_url.clone(),
        op_timeout: Duration::from_millis(config.valkey_op_timeout_ms),
    })
    .map_err(|_| setup_failed("api_valkey_url"))?;
    // Kuota email per alamat tujuan untuk pendaftaran pasien dan kirim ulang verifikasi (F1-T50/F1-T51).
    let email_quota = EmailQuota::new(valkey.clone());
    let rate_valkey = valkey.clone();
    // Penghitung batas tiket keluhan (US-1103, KEPUTUSAN-568), gagal-tertutup.
    let complaint_valkey = valkey.clone();
    // Batas laju pemesanan konsultasi per akun (ADR-038 butir 13).
    let valkey_for_consultation = valkey.clone();
    let (identity, dek_keyring) = identity_services(
        &config,
        pool.clone(),
        Arc::clone(&clock),
        &files,
        valkey.clone(),
    )
    .await
    .map_err(setup_failed)?;
    let staff_nik_index = identity.blind_index();
    // Resolver akun + penjaga sesi yang dicabut (F1-T33): Valkey dengan cadangan PostgreSQL (RT-18).
    let directory = Arc::new(AccountDirectory::new(
        pool.clone(),
        valkey,
        Arc::clone(&clock),
        Duration::from_secs(crate::modules::identity::api::DEFAULT_ACCOUNT_CACHE_TTL_SECONDS),
    ));
    // Penolakan objek data sensitif dicatat E-05 hasil gagal (F1-T38).
    let denials = DenialSink::start(
        DEFAULT_DENIAL_QUEUE_CAPACITY,
        DEFAULT_DENIAL_AUDIT_CONCURRENCY,
        Some(Arc::new(AuditDenialRecorder::new(
            pool.clone(),
            Arc::clone(&clock),
        ))),
    )
    .map_err(|_| setup_failed("denial_sink"))?;
    // Kelola anggota HR (F1-T107). Penyedia realm `korporat` belum dipasang (ADR-030: klien
    // `manage-users` hanya di worker, pemasangan task terpisah): tanpa Admin REST.
    let corporate_hr = Arc::new(CorporateHrAccounts::new(
        pool.clone(),
        Arc::clone(&clock),
        Arc::clone(&directory),
        Arc::new(ProvisionerNotConfigured),
    ));
    // Kelola akun admin (F1-T67, US-208): daftar dan ganti sub-peran. `api` tanpa klien Keycloak
    // `manage-users` (ADR-030, TD-26): pembuatan dan penonaktifan lewat HTTP belum dipasang.
    let admin_accounts = AdminAccounts::new(
        pool.clone(),
        Arc::new(IdpNotConfigured),
        Arc::clone(&directory) as Arc<dyn AccountChangeListener>,
        Arc::clone(&clock),
    )
    .with_staff_nik_index(staff_nik_index);
    let production = config.deploy_env == DeployEnv::Production;
    let mut readiness: Vec<Arc<dyn ReadinessCheck>> =
        vec![Arc::new(DatabaseReadiness::new(pool.clone()))];
    // KEPUTUSAN-289: production tidak siap selama teks persetujuan yang berlaku masih draf.
    if production {
        readiness.push(Arc::new(ConsentTextReadiness::new(
            pool.clone(),
            Arc::clone(&clock),
        )));
    }
    let state = AppState::new(
        &config.problem_type_base,
        readiness,
        AppServices {
            pool,
            clock,
            files,
            identity: Arc::new(identity),
            public_content_limit: Arc::new(RateLimiter::new(config.public_rate)),
            public_image_limit: Arc::new(RateLimiter::new(config.public_rate)),
            corporate_hr,
            consent_text_limit: Arc::new(RateLimiter::new(config.public_rate)),
        },
    );
    // KEPUTUSAN-400 (TD-22): X-Forwarded-For hanya dipercaya dari proxy di TRUSTED_PROXY_CIDRS. Hanya jumlahnya
    // yang dicatat. Production tanpa daftar sudah ditolak saat memuat konfigurasi (KEPUTUSAN-403).
    tracing::info!(
        networks = config.trusted_proxies.len(),
        "trusted_proxies_loaded"
    );
    let state = state.with_trusted_proxies(config.trusted_proxies.clone());
    // US-1103/US-1104: tiket keluhan memakai keyring DEK yang sama dengan use case identitas.
    // A32-T13: pemulihan akses HR memakai keyring DEK yang sama (wadah `corporate_access_recovery`).
    let state = state.with_corporate_recovery(CorporateRecoveryServices::new(
        Arc::clone(&dek_keyring),
        config.corporate_recovery_enabled,
        config.corporate_recovery_timings,
    ));
    // CR-057 Paket 1: rekening settlement rekanan memakai keyring DEK yang sama (wadah `partner_bank_account`).
    let state = state.with_partner_settlement(Arc::clone(&dek_keyring));
    // US-1925: catatan penyelesaian kasus khusus dan penutupan manual memakai keyring DEK yang sama (wadah
    // `manual_settlement_note`, `order_manual_closure`).
    let state = state.with_manual_settlement(Arc::clone(&dek_keyring));
    // TD-2740: alasan pengajuan pembalikan kewajiban rekanan Selesai memakai keyring DEK yang sama (wadah `status_note`).
    let state = state.with_obligation_correction(Arc::clone(&dek_keyring));
    // US-1914: ringkasan hasil peserta korporat memakai keyring DEK yang sama (wadah `corporate_result_summary`).
    let state = state.with_corporate_result_summary(Arc::clone(&dek_keyring));
    // US-1602: permintaan hak subjek data memakai keyring DEK yang sama (wadah `data_subject_request`).
    let state = state.with_data_subject_requests(Arc::clone(&dek_keyring));
    // US-901: hasil lab dari rekanan memakai keyring DEK yang sama (wadah `lab_result`).
    let state = state.with_lab_results(Arc::clone(&dek_keyring));
    let state = state.with_refund_claims(Arc::clone(&dek_keyring));
    // US-304 (ADR-038 butir 9, 13; KEPUTUSAN-2293): sakelar pemesanan konsultasi bawaan mati; menyala = DEK sesi lewat
    // keyring yang sama (wadah `consultation_chat`, `consultation_clinical`) dan batas laju per akun di Valkey.
    let state = match config.consultation_booking {
        None => {
            tracing::info!(enabled = false, "consultation_booking_loaded");
            state
        }
        Some(limits) => {
            tracing::info!(enabled = true, "consultation_booking_loaded");
            state.with_consultation_booking(
                crate::modules::ordering::api::ConsultationBooking::enabled(
                    Arc::clone(&dek_keyring),
                    Some(valkey_for_consultation),
                    limits,
                ),
            )
        }
    };
    let state = state.with_complaints(ComplaintServices::new(
        dek_keyring,
        complaint_valkey,
        config.complaint_limits,
        config.complaint_partner_forwarding,
    ));
    // CR-048 B48-T5 (KEPUTUSAN-1351): nomor WhatsApp pendaftaran dienkripsi Transit `idp-phone` (token api hanya
    // `encrypt`); diperiksa saat start, gagal = start gagal (nomor wajib, pendaftaran tanpa penyangga tidak mungkin).
    let phone_sealer = patient_phone_sealer(&config.identity_keys)
        .await
        .map_err(setup_failed)?;
    let state = state.with_patient_registration_guard(
        PatientRegistrationGuard::with_settings(
            config.patient_rate,
            Some(rate_valkey),
            Some(email_quota),
        )
        .with_phone_sealer(phone_sealer),
    );
    let state = state.with_admin_accounts(admin_accounts);
    // US-110: pengakhiran sesi oleh pemiliknya menyalin pencabutan ke Valkey lewat penjaga sesi yang sama.
    let state = state.with_session_revocations(Arc::clone(&directory));
    // CR-047 Paket 5a: rekening transfer manual (US-1910) ada atau tidak, dan jangka jatuh tempo. Invoice tidak memuat
    // rekening sejak US-1909 AC7. Hanya status dan jangka yang dicatat, tidak pernah nilai rekening.
    tracing::info!(
        active = config.corporate_billing.account().is_some(),
        payment_term_days = config.corporate_billing.payment_term_days(),
        "corporate_billing_loaded"
    );
    let state = state.with_corporate_billing(config.corporate_billing.clone());
    // US-1908: pengaturan undangan peserta; masa berlaku dan batas laju tanpa nilai bawaan (kirim ulang `503` bila
    // tidak diisi). Hanya status aktif dan syarat kirim yang dicatat.
    tracing::info!(
        resend_active = config.corporate_invitations.validity().is_some(),
        "corporate_invitations_loaded"
    );
    let state = state.with_corporate_invitations(
        crate::modules::corporate::api::CorporateInvitations::new(config.corporate_invitations),
    );
    // CR-057 Paket 2A (ADR-033): rute notifikasi DOKU hanya bila path KV diisi; Client-Id dan Secret Key dibaca dari
    // OpenBao saat start, gagal = start gagal (tanpa mode lewati verifikasi).
    let state = match &config.payment_notifications {
        None => {
            tracing::info!("payment_notifications_not_configured");
            state
        }
        Some(settings) => {
            let verifier = doku_notification_verifier(settings, &config.identity_keys)
                .await
                .map_err(setup_failed)?;
            tracing::info!(
                per_source = settings.rate.per_source,
                global = settings.rate.global,
                max_concurrency = settings.max_concurrency,
                "payment_notifications_loaded"
            );
            state.with_payment_notifications(
                crate::modules::payment::api::PaymentNotificationServices::new(
                    Arc::new(verifier),
                    settings.rate,
                    settings.max_concurrency,
                ),
            )
        }
    };
    // CR-057 Paket 3 (KEPUTUSAN-1773): pembayaran invoice korporat hanya dalam mode simulasi (DOKU tiruan); mode itu
    // sudah ditolak saat memuat konfigurasi di production. Tanpa konfigurasi = tidak dipasang (`409` `3151`).
    let state = match &config.corporate_payments {
        None => {
            tracing::info!("corporate_payments_not_configured");
            state
        }
        Some(settings) => {
            let pool = state.pool().clone();
            let clock = state.shared_clock();
            let simulation = Arc::new(
                crate::modules::payment::api::DokuSimulation::new(
                    pool.clone(),
                    &settings.simulation_page_url,
                )
                .map_err(|_| setup_failed("corporate_payment_simulation"))?,
            );
            let payments = crate::modules::corporate::api::CorporatePayments::simulated(
                pool,
                clock,
                simulation,
                settings.max_instruction_minutes,
            )
            .map_err(|_| setup_failed("corporate_payments"))?;
            tracing::warn!(
                max_instruction_minutes = settings.max_instruction_minutes,
                "corporate_payments_simulation_mode"
            );
            state.with_corporate_payments(payments)
        }
    };
    // US-802 slice 2 (KEPUTUSAN-1797): pembayaran pesanan pasien hanya dalam mode simulasi (DOKU tiruan); mode itu sudah
    // ditolak saat memuat konfigurasi di production. Tanpa konfigurasi = tidak dipasang (`409` `3213`).
    let state = match &config.patient_payments {
        None => {
            tracing::info!("patient_payments_not_configured");
            state
        }
        Some(settings) => {
            let pool = state.pool().clone();
            let clock = state.shared_clock();
            let simulation = Arc::new(
                crate::modules::payment::api::DokuSimulation::new(
                    pool.clone(),
                    &settings.simulation_page_url,
                )
                .map_err(|_| setup_failed("patient_payment_simulation"))?,
            );
            let payments = crate::modules::payment::api::PatientPayments::simulated(
                pool,
                clock,
                simulation,
                settings.max_instruction_minutes,
            )
            .map_err(|_| setup_failed("patient_payments"))?;
            tracing::warn!(
                max_instruction_minutes = settings.max_instruction_minutes,
                "patient_payments_simulation_mode"
            );
            state.with_patient_payments(payments)
        }
    };
    let state = match audit_reader {
        Some(reader) => state.with_audit_log(reader),
        None => state,
    };
    // US-1401: Partner Integration API hanya bila realm `integrasi` dikonfigurasi.
    let state = if partner_api_enabled {
        tracing::info!(
            per_client = config.partner_api_rate.per_source,
            global = config.partner_api_rate.global,
            "partner_api_loaded"
        );
        state.with_partner_api(
            crate::modules::integration_gateway::api::PartnerApiServices::new(
                config.partner_api_rate,
            ),
        )
    } else {
        state
    };
    // KEPUTUSAN-289: production juga menolak teks draf di jalur layanan, bukan hanya di probe kesiapan.
    let state = if production {
        state.reject_consent_drafts()
    } else {
        state
    };
    let router = build_router(state, auth, directory.clone(), directory, denials).map_err(|e| {
        // Rute tanpa kebijakan atau kebijakan tidak valid: start gagal (KEPUTUSAN-127).
        tracing::error!("policy_setup_failed: {e}");
        std::io::Error::other("policy_setup_failed")
    })?;
    tracing::info!(bind = %listener.local_addr()?, "api_listening");
    // Alamat peer TCP (ConnectInfo -> authz::ClientIp) untuk sumber audit dan batas laju per sumber; dari proxy
    // tepercaya diganti alamat klien dari X-Forwarded-For (KEPUTUSAN-400).
    router
        .serve_with_peer_addr(listener, shutdown_signal())
        .await
}

/// Verifikator notifikasi DOKU dari OpenBao KV v2 (ADR-033 butir 1, CR-057 Paket 2A): field `client_id` dan
/// `secret_key` di `<mount>/data/<path>`. Galat = tahap (tanpa nilai rahasia).
async fn doku_notification_verifier(
    settings: &crate::config::DokuNotificationSettings,
    keys: &crate::config::IdentityKeysConfig,
) -> Result<crate::modules::payment::api::DokuNotificationVerifier, &'static str> {
    use crate::modules::payment::api::{
        DokuNotificationConfig, DokuNotificationVerifier, FreshnessWindow,
    };
    let openbao = crypto::OpenBaoConfig {
        address: keys.openbao_addr.clone(),
        token: keys.openbao_token.clone(),
        timeout: Duration::from_secs(5),
    };
    let mut secret = crypto::read_kv_secret(&openbao, &settings.kv_mount, &settings.kv_path)
        .await
        .map_err(|_| "doku_notification_kv")?;
    let client_id = secret
        .take("client_id")
        .ok_or("doku_notification_client_id")?;
    let secret_key = secret
        .take("secret_key")
        .ok_or("doku_notification_secret_key")?;
    DokuNotificationVerifier::new(DokuNotificationConfig {
        client_id: client_id.expose().clone(),
        secret_key,
        notification_path: settings.notification_path.clone(),
        freshness: FreshnessWindow::default(),
    })
    .map_err(|_| "doku_notification_config")
}

/// KEPUTUSAN-293 (review F1-T61): akses Transit diverifikasi saat start dengan satu putaran `datakey` lalu
/// `decrypt` memakai kunci yang dikonfigurasi (hak yang memang dipakai proses api, KEPUTUSAN-79). Mount atau
/// kunci salah, token tanpa hak, OpenBao tidak terjangkau, atau hasil buka yang tidak sama = start gagal.
/// DEK percobaan tidak disimpan di mana pun dan dibuang (zeroize) saat keluar fungsi.
async fn probe_transit<K: KeyEncryptionKey>(kek: &K) -> Result<(), ()> {
    let generated = kek.generate_dek().await.map_err(|_| ())?;
    let opened = kek
        .unwrap_dek(generated.wrapped.expose(), &generated.kek_ref)
        .await
        .map_err(|_| ())?;
    if constant_time_eq(opened.expose(), generated.plaintext.expose()) {
        Ok(())
    } else {
        Err(())
    }
}

/// Jeda putaran pekerja outbox integrasi keluar saat antrean kosong (angka teknis; jeda percobaan ulang per pesan
/// tetap ADR-014 butir 4 lewat `DeliverySettings::adr_014`).
const PARTNER_DELIVERY_POLL: Duration = Duration::from_secs(5);

/// Penyusun isi pesan outbox integrasi keluar proses `worker` (TD-1320, bagian TD-732/TD-749 butir b): satu pekerja
/// untuk pesanan korporat (`corporate_order`, US-1911/US-1917) dan pendaftaran klinik/lab pasien (`patient_order`,
/// US-402 AC2, KEPUTUSAN-2400). Jenis entitas lain dihentikan tanpa dikirim (`ComposeError::Gone`); setiap penyusun
/// juga menghentikan pesan yang rekanan tujuannya bukan rekanan pelaksana pesanan.
pub fn partner_delivery_composer() -> crate::modules::integration_gateway::api::ComposerByEntity {
    use crate::modules::corporate::api::{CORPORATE_ORDER_ENTITY, CorporateOrderComposer};
    use crate::modules::ordering::api::{PATIENT_ORDER_ENTITY, PatientOrderComposer};
    crate::modules::integration_gateway::api::ComposerByEntity::new()
        .for_entity(CORPORATE_ORDER_ENTITY, Arc::new(CorporateOrderComposer))
        .for_entity(PATIENT_ORDER_ENTITY, Arc::new(PatientOrderComposer))
}

/// Merakit pekerja outbox integrasi keluar (TD-1320): keyring DEK lewat OpenBao Transit (hanya membuka DEK tersimpan
/// wadah `integration_client`; tanpa probe `datakey` karena proses ini tidak membuat DEK), klien HTTPS keluar dengan CA
/// `PARTNER_CA_FILE` dan pencegahan SSRF produksi, penyusun [`partner_delivery_composer`], dan jeda ADR-014 butir 4.
/// Galat dikembalikan sebagai nama bagian saja.
async fn partner_delivery_worker(
    cfg: &crate::config::PartnerDeliveryConfig,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
) -> Result<crate::modules::integration_gateway::api::DeliveryWorker, &'static str> {
    use crate::modules::integration_gateway::api::{
        DeliverySettings, DeliveryWorker, HttpsPartnerOutbound, PartnerHttpClient,
    };
    let openbao = crypto::OpenBaoConfig {
        address: cfg.openbao_addr.clone(),
        token: cfg.openbao_token.clone(),
        timeout: OPENBAO_TIMEOUT,
    };
    let kek = TransitKek::new(
        &openbao,
        TransitConfig {
            mount: cfg.transit_mount.clone(),
            key_name: cfg.transit_key.clone(),
        },
    )
    .map_err(|_| "openbao_transit")?;
    let keyring: Arc<dyn DataKeyring> = Arc::new(
        Keyring::new(
            kek,
            KeyringConfig {
                system: System::RuangSehat,
                cache_ttl: time::Duration::seconds(i64::from(cfg.dek_cache_ttl.seconds())),
                cache_capacity: cfg.dek_cache_capacity.get(),
            },
            Arc::clone(&clock),
        )
        .map_err(|_| "dek_keyring")?,
    );
    let http = PartnerHttpClient::new(&cfg.ca_file).map_err(|_| "partner_ca_file")?;
    let port = HttpsPartnerOutbound::new(
        pool.clone(),
        Some(keyring),
        Some(Arc::new(http)),
        Arc::clone(&clock),
    );
    let settings = DeliverySettings::adr_014().map_err(|_| "partner_delivery_settings")?;
    Ok(DeliveryWorker::new(
        pool,
        clock,
        Arc::new(port),
        Arc::new(partner_delivery_composer()),
        settings,
    ))
}

/// CR-048 B48-T5: enkripsi nomor WhatsApp pendaftaran pasien (OpenBao Transit, kunci turunan, context = ID niat).
/// Galat dikembalikan sebagai nama bagian saja.
async fn patient_phone_sealer(
    keys: &crate::config::IdentityKeysConfig,
) -> Result<Arc<dyn crate::modules::identity::api::PhoneSealer>, &'static str> {
    let openbao = crypto::OpenBaoConfig {
        address: keys.openbao_addr.clone(),
        token: keys.openbao_token.clone(),
        timeout: PHONE_SEAL_TIMEOUT,
    };
    let sealer = crate::modules::identity::api::TransitPhoneCrypto::new(
        &openbao,
        keys.transit_mount.clone(),
        keys.phone_transit_key.clone(),
    )
    .map_err(|_| "openbao_phone_transit")?;
    sealer
        .probe_encrypt()
        .await
        .map_err(|_| "openbao_phone_transit_probe")?;
    Ok(Arc::new(sealer))
}

/// F1-T61 (KEPUTUSAN-293): keyring DEK lewat OpenBao Transit dan kunci blind index NIK dari OpenBao KV,
/// dimuat saat start (gagal cepat, pola `email-relay`). Galat dikembalikan sebagai nama bagian saja.
async fn identity_services(
    config: &ApiConfig,
    pool: sqlx::PgPool,
    clock: Arc<dyn Clock>,
    files: &Arc<FileStorage>,
    valkey: Valkey,
) -> Result<(IdentityServices, Arc<dyn DataKeyring>), &'static str> {
    let keys = &config.identity_keys;
    let openbao = crypto::OpenBaoConfig {
        address: keys.openbao_addr.clone(),
        token: keys.openbao_token.clone(),
        timeout: OPENBAO_TIMEOUT,
    };
    let kek = TransitKek::new(
        &openbao,
        TransitConfig {
            mount: keys.transit_mount.clone(),
            key_name: keys.transit_key.clone(),
        },
    )
    .map_err(|_| "openbao_transit")?;
    probe_transit(&kek)
        .await
        .map_err(|_| "openbao_transit_probe")?;
    let keyring = Keyring::new(
        kek,
        KeyringConfig {
            system: System::RuangSehat,
            cache_ttl: time::Duration::seconds(i64::from(keys.dek_cache_ttl.seconds())),
            cache_capacity: keys.dek_cache_capacity.get(),
        },
        Arc::clone(&clock),
    )
    .map_err(|_| "dek_keyring")?;
    let blind_index = crypto::load_nik_blind_index_keyring(
        &openbao,
        &keys.blind_index_kv_mount,
        &keys.blind_index_kv_path,
    )
    .await
    .map_err(|_| "nik_blind_index_keys")?;
    let keyring: Arc<dyn DataKeyring> = Arc::new(keyring);
    // Keyring yang sama dipakai tiket keluhan (wadah `complaint_ticket`, US-1103).
    Ok((
        IdentityServices::new(
            pool,
            clock,
            Arc::clone(files),
            Arc::clone(&keyring),
            Arc::new(blind_index),
            valkey,
        ),
        keyring,
    ))
}

/// Selesai pada SIGINT atau SIGTERM (Docker Compose mengirim SIGTERM).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = term.recv() => {}
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crypto::{CryptoError, GeneratedDek, SecretBytes, secret_bytes};
    use foundation::Sensitive;

    /// KEK uji untuk probe Transit: `open` menentukan hasil `unwrap_dek`.
    struct ProbeKek {
        generate_ok: bool,
        open: Option<Vec<u8>>,
    }

    impl KeyEncryptionKey for ProbeKek {
        async fn generate_dek(&self) -> Result<GeneratedDek, CryptoError> {
            if !self.generate_ok {
                // Mount atau kunci salah / token tanpa hak: OpenBao menolak (403/404).
                return Err(CryptoError::KmsRejected { status: 404 });
            }
            Ok(GeneratedDek {
                plaintext: secret_bytes(vec![7u8; crypto::DEK_LEN]),
                wrapped: Sensitive::new("uji:dibungkus".to_string()),
                kek_ref: "uji-kek:v1".to_string(),
            })
        }

        async fn unwrap_dek(&self, _w: &str, _r: &str) -> Result<SecretBytes, CryptoError> {
            self.open
                .clone()
                .map(secret_bytes)
                .ok_or(CryptoError::KmsUnavailable)
        }
    }

    // trace: KEPUTUSAN-293 (akses Transit diverifikasi saat start; mount/kunci salah = start gagal)
    #[tokio::test]
    async fn transit_probe_fails_closed() {
        let ok = ProbeKek {
            generate_ok: true,
            open: Some(vec![7u8; crypto::DEK_LEN]),
        };
        assert_eq!(probe_transit(&ok).await, Ok(()));
        let wrong_mount_or_key = ProbeKek {
            generate_ok: false,
            open: None,
        };
        assert_eq!(probe_transit(&wrong_mount_or_key).await, Err(()));
        let decrypt_denied = ProbeKek {
            generate_ok: true,
            open: None,
        };
        assert_eq!(probe_transit(&decrypt_denied).await, Err(()));
        let different_key = ProbeKek {
            generate_ok: true,
            open: Some(vec![8u8; crypto::DEK_LEN]),
        };
        assert_eq!(probe_transit(&different_key).await, Err(()));
    }

    fn a(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn parses_known_commands() {
        assert_eq!(Command::parse(&a(&["api"])), Ok(Command::Api));
        assert_eq!(Command::parse(&a(&["worker"])), Ok(Command::Worker));
        assert_eq!(
            Command::parse(&a(&["audit-relay"])),
            Ok(Command::AuditRelay)
        );
        assert_eq!(
            Command::parse(&a(&["audit-verify"])),
            Ok(Command::AuditVerify)
        );
        assert_eq!(
            Command::parse(&a(&["email-relay"])),
            Ok(Command::EmailRelay)
        );
        assert_eq!(Command::parse(&a(&["otp-relay"])), Ok(Command::OtpRelay));
        assert_eq!(
            Command::parse(&a(&["bootstrap-super-admin"])),
            Ok(Command::BootstrapSuperAdmin)
        );
    }

    #[test]
    fn rejects_missing_unknown_and_extra() {
        assert_eq!(Command::parse(&[]), Err(CliError::Missing));
        assert_eq!(Command::parse(&a(&["realtime"])), Err(CliError::Unknown));
        assert_eq!(Command::parse(&a(&["API"])), Err(CliError::Unknown));
        assert_eq!(Command::parse(&a(&["api", "x"])), Err(CliError::Extra));
    }

    #[test]
    fn names_roundtrip() {
        for c in [
            Command::Api,
            Command::Worker,
            Command::AuditRelay,
            Command::AuditVerify,
            Command::EmailRelay,
            Command::OtpRelay,
            Command::BootstrapSuperAdmin,
        ] {
            assert_eq!(Command::parse(&a(&[c.name()])), Ok(c));
        }
    }
}
