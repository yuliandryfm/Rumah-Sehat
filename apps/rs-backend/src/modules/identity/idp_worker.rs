//! Worker IdP (ADR-030 butir 1-6, KEPUTUSAN-302, KEPUTUSAN-305): menjalankan job IdP dari `app.job` di proses
//! `worker`. Satu-satunya pemakai [`IdpUserAdmin`] (arch-check `idp-admin-client`).
//!
//! Alur satu job (tanpa transaksi terbuka selama panggilan Keycloak, KEPUTUSAN-125):
//! 1. `job_type` di luar [`IdpJobKind`] atau muatan selain ID niat → job `failed` tanpa panggilan Keycloak dan
//!    tanpa menyentuh niat. Job `idp_*` tak dikenal yang masih `queued` digagalkan di awal setiap putaran
//!    ([`platform_jobs::fail_unknown_types`]) karena `claim` hanya mengambil jenis yang dikenal.
//! 2. Niat dibaca; niat yang sudah berakhir → job selesai tanpa panggilan Keycloak (job diulang setelah hasil
//!    tercatat).
//! 3. Prasyarat diperiksa terhadap keadaan **Keycloak** (atribut `rs_intent_id`, kredensial, `enabled`), bukan
//!    hanya status di database aplikasi (ADR-030 butir 3).
//! 4. Hasil (status niat, perubahan akun, niat lanjutan, event audit E-10) ditulis dalam SATU transaksi
//!    `audit::in_audited_tx` bersama `platform_jobs::complete`/`fail`. Sewa hilang → transaksi dibatalkan
//!    seluruhnya, sehingga hasil dan audit tidak pernah tercatat dua kali (ADR-030 butir 6).
//!
//! Idempotensi `idp_create_user`: sebelum `POST users`, worker mencari pengguna beratribut `rs_intent_id` = ID
//! niat; bila ada (worker mati setelah `POST` berhasil, atau sewa hilang), pengguna itu diadopsi, tidak dibuat
//! ulang. 409 tanpa pengguna beratribut cocok = email sudah dipakai: niat `failed`, akun dihapus lunak.
//!
//! Kegagalan akhir `idp_create_user` (percobaan habis, prasyarat ditolak): akun `pending_provisioning` dihapus
//! lunak dengan alasan penyediaan gagal dan niat `idp_delete_orphan` dicatat (ADR-030 butir 5); pengguna
//! Keycloak hanya dihapus bila atributnya sama persis dan tanpa kredensial.
//!
//! Belum di sini (ADR-030 langkah 7-8, task lanjutan): pengambil admin event dan pembanding pemanggil, serta
//! rekonsiliasi terjadwal niat yang tertahan `pending` atau job yang digagalkan penyapu sewa.

use super::admin_repo;
use super::domain::IdpRealm;
use super::email::normalize_email;
use super::email_change::{JOB_EMAIL_CHANGED_NOTICE, PATIENT_APP_CLIENT};
use super::email_change_repo;
use super::idp_domain::{
    EMAIL_CHANGE_RETENTION, EMAIL_CHANGE_SESSIONS_PER_JOB, IdpJobKind, IntentPurpose, IntentRules,
    IntentStatus, RECOVERY_CODES_CREDENTIAL, RESET_PENDING_AUDIT_FIELD, Refusal, ResetGate,
    WA_PHONE_AUDIT_FIELD, WA_RESET_DAILY_LIMIT, activation_plan, email_change_stale,
    execution_stale, history_has_terminal, intent_id_from_payload, login_proof_window,
    may_delete_cancelled_invitation, may_delete_expired, may_delete_orphan, may_send_activation,
    may_send_reenroll, reenroll_origin_settled, reenroll_plan, reset_gate, valid_combination,
};
use super::idp_repo::{
    self, Admission, IntentEventDetails, IntentRow, IntentStatusStore, RepoError,
};
use super::idp_service::{
    IntentActor, IntentError, IntentRequest, record_intent, record_reenroll_intent,
};
use super::idp_worker_client::{
    CreateOutcome, IdpAdminCalls, IdpUserAdmin, KcSessionDetail, KcUserSnapshot,
};
use super::keycloak::{KeycloakClient, KeycloakError};
use super::patient_factor_reset::JOB_FACTOR_RESET_NOTICE;
use super::patient_factor_reset_repo as factor_reset_repo;
use super::phone_pending::{PhoneCryptoError, PhoneOpener};
use super::registration;
use super::registration_expiry::{FinalizeError, finalize_expired};
use super::service::{AccountDirectory, RevocationReason, record_worker_revocations};
use super::session_repo;
use crate::modules::corporate::api as corporate;
use crate::modules::practitioner::api as practitioner;
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use phone_id::LoginPhone;
use platform_jobs::{
    BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobPayload, JobType, Lease,
    LeaseOutcome, MaxAttempts, NewJob, WorkerConfig, complete, defer, fail, fail_unknown_types,
    run_batch, sweep_expired,
};
use sqlx::{PgConnection, PgPool};
use std::sync::Arc;
use std::time::Duration;

/// Alasan hapus lunak akun yang penyediaannya gagal (`account.delete_reason`, ADR-030 butir 5).
pub const PROVISIONING_FAILED_REASON: &str = "idp_provisioning_failed";

/// Kebijakan audit objek akun untuk hasil worker IdP (E-10). Email, nama, dan ID pengguna Keycloak tidak dicatat
/// nilainya.
static IDP_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("status"),
        FieldRule::name_only("idp_subject"),
        FieldRule::value("idp_intent_id"),
        FieldRule::value("idp_operation"),
        FieldRule::name_only("activation_email"),
        FieldRule::value("idp_enabled"),
        FieldRule::name_only("idp_sessions"),
        FieldRule::name_only("idp_user"),
        FieldRule::value("idp_user_found"),
        FieldRule::name_only("delete_reason"),
        FieldRule::name_only("expiry_account_unchanged"),
        // US-208 TD-653: undangan admin yang ditinggalkan atau dibatalkan (sub-peran = kode; NIK staf nama saja).
        FieldRule::value("sub_role"),
        FieldRule::name_only("staff_nik"),
        FieldRule::name_only("cancel_account_unchanged"),
        FieldRule::value("patient_id"),
        FieldRule::value("care_recipient_id"),
        // US-202 B1: profil tenaga kesehatan yang ikut dihapus lunak saat penyediaan gagal (ID saja).
        FieldRule::value("health_worker_id"),
        // E-04 reset faktor WhatsApp dan email daftar ulang (rancangan A32-T14 §3.2, §3.3, KEPUTUSAN-1196): nama saja.
        // Kode pemulihan dicatat sebagai `backup_codes`: pustaka audit menolak nama field bertoken `recovery`
        // (`is_forbidden_field_name`), sehingga nama rancangan `recovery_codes` tidak dapat dipakai (KEPUTUSAN-1196).
        FieldRule::name_only(WA_PHONE_AUDIT_FIELD),
        FieldRule::name_only("backup_codes"),
        FieldRule::name_only(RESET_PENDING_AUDIT_FIELD),
        FieldRule::name_only("reenroll_email"),
        // E-04 `email_changed` (F1-T57, ADR-030 amandemen 2026-12-07): nama saja, tanpa alamat lama atau baru.
        FieldRule::name_only("account_email"),
        // US-110 (ADR-030 amandemen 2026-12-13): potret daftar sesi dibuat (nama saja, tanpa ID sesi atau alamat IP).
        FieldRule::name_only("session_list"),
    ],
);

// trace: F1-T109 (US-1501 AC2, PRD §7.3): hasil worker IdP atas akun HR tidak memuat email, nama, atau ID pengguna
// Keycloak sebagai nilai (hanya nama field).
#[cfg(test)]
#[test]
fn idp_account_policy_records_no_identifier_value() {
    assert!(IDP_ACCOUNT_POLICY.validate().is_ok());
    for f in [
        "email",
        "full_name",
        "username",
        "password",
        "activation_link",
    ] {
        assert!(
            IDP_ACCOUNT_POLICY.fields().iter().all(|r| r.name() != f),
            "{f}"
        );
    }
    for f in [
        "idp_subject",
        "activation_email",
        "idp_user",
        "delete_reason",
        WA_PHONE_AUDIT_FIELD,
        "backup_codes",
        RESET_PENDING_AUDIT_FIELD,
        "reenroll_email",
        "account_email",
    ] {
        assert!(
            IDP_ACCOUNT_POLICY
                .fields()
                .iter()
                .any(|r| r.name() == f && r.kind() == audit::FieldKind::NameOnly),
            "{f}"
        );
    }
}

/// Hasil akhir yang akan ditulis.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Finish {
    /// Efek Keycloak terjadi (atau sudah ada). `adopt` = ID pengguna yang diadopsi ke `idp_subject`.
    Succeeded {
        adopt: Option<String>,
        found: Option<bool>,
    },
    /// Prasyarat ditolak.
    Rejected(Refusal),
    /// Penghapusan kedaluwarsa dibatalkan karena pengguna sudah menyelesaikan login pertama: niat ditolak, akun
    /// aplikasi diaktivasi (balapan dengan pembaca event login).
    LoggedIn,
    /// Gagal permanen.
    Failed(Refusal),
    /// Email Keycloak pasien sudah alamat baru (`idp_update_email`, GET verifikasi). Transaksi hasil mengunci baris akun,
    /// memeriksa ulang "pengajuan terakhir", lalu dalam satu transaksi: salinan `account.email`, alamat lama, job
    /// pemberitahuannya, dan niat lanjutan `end_other_sessions` (review keamanan US-105 BLOKIR-1 a, b, d).
    EmailUpdated(Box<EmailUpdate>),
    /// Email Keycloak berubah ke alamat di luar rencana sesudah PUT (ID konfirmasi): niat gagal untuk rekonsiliasi,
    /// email lama tetap diberi tahu.
    EmailDiverged(Uuid),
    /// Potret daftar sesi (`idp_list_sessions`, US-110 AC1): entri ditulis di transaksi hasil untuk permintaan itu.
    SessionsListed {
        request_id: Uuid,
        sessions: Vec<KcSessionDetail>,
    },
    /// Nomor WhatsApp terverifikasi terbaca (`idp_sync_wa_phone`, KEPUTUSAN-752): disalin ke nomor HP profil di
    /// transaksi hasil. `Debug` [`LoginPhone`] hanya empat digit terakhir.
    WaPhoneRead(LoginPhone),
}

/// Hasil `idp_update_email` untuk transaksi hasil. Alamat tidak pernah ke `Debug` atau log.
#[derive(Clone, PartialEq, Eq)]
struct EmailUpdate {
    confirmation_id: Uuid,
    new_email: String,
}

/// Sasaran `idp_update_email` yang sudah terbaca dari database. Alamat tidak pernah ke `Debug` atau log.
struct EmailTarget {
    confirmation_id: Uuid,
    new_email: String,
    subject: String,
}

impl EmailTarget {
    fn updated(&self) -> Finish {
        Finish::EmailUpdated(Box::new(EmailUpdate {
            confirmation_id: self.confirmation_id,
            new_email: self.new_email.clone(),
        }))
    }
}

impl std::fmt::Debug for EmailUpdate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EmailUpdate")
            .field("confirmation_id", &self.confirmation_id)
            .finish_non_exhaustive()
    }
}

/// Log batas harian reset lapis IdP (rancangan A32-T14 §11.2, KEPUTUSAN-1051).
pub const LOG_WA_RESET_DAILY_LIMIT: &str = "idp_wa_reset_daily_limit";
/// Log sakelar tulis reset mati (KEPUTUSAN-1049, KEPUTUSAN-1190): semua prasyarat reset lulus tetapi worker dirakit
/// tanpa [`IdpWorker::with_reset_writes`]; job ditunda tanpa panggilan tulis dan niat tetap `pending`.
pub const LOG_WA_RESET_WRITES_UNAVAILABLE: &str = "idp_wa_reset_writes_unavailable";
/// Log sakelar tulis mati untuk `idp_send_wa_reenroll` (KEPUTUSAN-1190): job ditunda tanpa `execute-actions-email`.
pub const LOG_WA_REENROLL_WRITES_UNAVAILABLE: &str = "idp_wa_reenroll_writes_unavailable";
/// Security log diff penuh sesudah urutan tulis reset menemukan perubahan di luar rencana (rancangan A32-T14 §2.5
/// langkah 8, §11.2, review keamanan S-2): job gagal permanen, tanpa penulisan ulang.
pub const LOG_RESET_LOST_UPDATE: &str = "idp_reset_lost_update";
/// Security log sesi Keycloak masih ada sesudah logout pada percobaan job ke-[`SESSIONS_REMAINING_ALERT_ATTEMPT`] atau
/// sesudahnya (rancangan A32-T14 §2.5 langkah 8, §11.2).
pub const LOG_WA_RESET_SESSIONS_REMAINING: &str = "idp_wa_reset_sessions_remaining";
/// Log worker tanpa klien pembaca event (bukti A4 `idp_update_email`): job ditunda tanpa panggilan Keycloak dan niat
/// tetap `pending` (gagal-tertutup).
pub const LOG_CONTACT_CHANGE_PROOF_UNAVAILABLE: &str = "idp_email_change_proof_unavailable";
/// Security log GET verifikasi sesudah PUT ubah email menemukan keadaan di luar rencana: gagal permanen.
pub const LOG_CONTACT_CHANGE_LOST_UPDATE: &str = "idp_email_change_lost_update";
/// Log hasil akhir gagal `idp_update_email` yang tidak dapat dipastikan karena GET pengguna gagal (review keamanan
/// US-105 BLOKIR-1 c): job ditunda tanpa menghabiskan percobaan, sehingga email yang mungkin sudah berganti tidak
/// pernah dicatat gagal tanpa pemberitahuan ke email lama.
pub const LOG_CONTACT_CHANGE_SETTLE_DEFERRED: &str = "idp_email_change_settle_deferred";
/// Batas baris sesi aktif per putaran penyapu retensi (US-110, pola A1.9).
pub const SESSION_SWEEP_BATCH: i64 = 500;
/// Batas baris ubah email per putaran penyapu retensi (pola A1.9).
pub const EMAIL_CHANGE_SWEEP_BATCH: i64 = 500;
/// Percobaan maksimal job pemberitahuan ke email lama.
const EMAIL_CHANGED_NOTICE_ATTEMPTS: i16 = 6;
/// Percobaan job reset mulai menulis [`LOG_WA_RESET_SESSIONS_REMAINING`].
pub const SESSIONS_REMAINING_ALERT_ATTEMPT: i16 = 3;
/// Log worker tanpa pembuka nomor sementara niat `create_user` punya baris penyangga (CR-048 B48-T5): salah rakit,
/// job dicoba ulang lalu gagal.
pub const LOG_WA_BUFFER_OPENER_MISSING: &str = "idp_wa_buffer_opener_missing";
/// Jumlah baris penyangga nomor kedaluwarsa yang dihapus per putaran worker (KEPUTUSAN-1353).
pub const PHONE_PURGE_BATCH: i64 = 500;
/// Penundaan job reset/reenroll (batas harian, atau sakelar tulis mati).
const WA_RESET_DEFER: time::Duration = time::Duration::hours(1);

/// Pengaturan urutan tulis reset faktor WhatsApp (B5b, rancangan A32-T14 §2.5) dan email reenroll (B6). Hanya dipasang
/// lewat [`IdpWorker::with_reset_writes`]; worker production (`cli.rs`) TIDAK memasangnya sampai prasyarat email
/// pemilik B8a ada (catatan review gate-1, KEPUTUSAN-1190; arch-check `reset-writes-switch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetWriteSettings {
    /// Jeda percobaan ulang cepat `POST users/{id}/logout` di dalam job (rancangan A32-T14 §2.5 langkah 7, review keamanan S-13).
    pub logout_retry_delays: [Duration; 3],
}

impl Default for ResetWriteSettings {
    /// 2, 4, dan 8 detik (total 14 detik = `MAX_IN_JOB_WAIT_SECS`).
    fn default() -> Self {
        Self {
            logout_retry_delays: [
                Duration::from_secs(2),
                Duration::from_secs(4),
                Duration::from_secs(8),
            ],
        }
    }
}

/// Langkah handler: hasil akhir niat, atau tunda job tanpa mengubah niat.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Finish(Finish),
    Defer(&'static str),
}

/// Galat di dalam transaksi hasil.
#[derive(Debug)]
enum Work {
    LeaseLost,
    Db,
    Audit,
}

impl From<RepoError> for Work {
    fn from(_: RepoError) -> Self {
        Self::Db
    }
}

impl From<IntentError> for Work {
    fn from(_: IntentError) -> Self {
        Self::Db
    }
}

impl From<JobError> for Work {
    fn from(_: JobError) -> Self {
        Self::Db
    }
}

/// Niat yang sudah divalidasi.
#[derive(Debug, Clone)]
struct Intent {
    id: Uuid,
    account_id: Uuid,
    realm: IdpRealm,
    kind: IdpJobKind,
    purpose: IntentPurpose,
    origin: Option<Uuid>,
    correlation: CorrelationId,
    account_status: String,
    account_deleted: bool,
    idp_subject: Option<String>,
}

/// Worker IdP.
pub struct IdpWorker {
    pool: PgPool,
    clock: Arc<dyn Clock>,
    admin: Arc<IdpUserAdmin>,
    cfg: WorkerConfig,
    known: Vec<JobType>,
    reset_writes: Option<ResetWriteSettings>,
    revocations: Option<Arc<AccountDirectory>>,
    phone_opener: Option<Arc<dyn PhoneOpener>>,
    login_events: Option<Arc<KeycloakClient>>,
}

impl std::fmt::Debug for IdpWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdpWorker")
            .field("admin", &self.admin)
            .field("reset_writes", &self.reset_writes)
            .finish_non_exhaustive()
    }
}

/// Semua `job_type` IdP.
pub fn idp_job_types() -> Result<Vec<JobType>, JobError> {
    IdpJobKind::ALL
        .into_iter()
        .map(|k| JobType::new(k.job_type()))
        .collect()
}

fn code(s: &str) -> ErrorCode {
    // Semua kode di modul ini konstanta yang lolos `ErrorCode::new` (diuji `refusal_codes_are_job_error_codes`).
    ErrorCode::or_invalid(s)
}

fn transient_code(e: KeycloakError) -> &'static str {
    match e {
        KeycloakError::Token(_) => "keycloak_auth",
        // Anggaran panggilan atau sisa sewa habis (review keamanan B3-B4 L-3; catatan review kode B4): dicoba ulang
        // dengan anggaran baru, tidak disamarkan sebagai Keycloak tidak tersedia.
        KeycloakError::CallBudget => "idp_call_budget",
        KeycloakError::Json | KeycloakError::Body => "keycloak_invalid_response",
        _ => "keycloak_unavailable",
    }
}

/// Konfigurasi worker IdP tidak sah (jenis job tidak tepat daftar IdP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidIdpWorkerConfig;

impl IdpWorker {
    /// `cfg.job_types()` wajib tepat semua jenis IdP (tidak lebih, tidak kurang).
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        admin: Arc<IdpUserAdmin>,
        cfg: WorkerConfig,
    ) -> Result<Self, InvalidIdpWorkerConfig> {
        let known = idp_job_types().map_err(|_| InvalidIdpWorkerConfig)?;
        let mut a: Vec<&str> = cfg.job_types().iter().map(JobType::as_str).collect();
        let mut b: Vec<&str> = known.iter().map(JobType::as_str).collect();
        a.sort_unstable();
        b.sort_unstable();
        if a != b {
            return Err(InvalidIdpWorkerConfig);
        }
        Ok(Self {
            pool,
            clock,
            admin,
            cfg,
            known,
            reset_writes: None,
            revocations: None,
            phone_opener: None,
            login_events: None,
        })
    }

    /// Klien pembaca event Keycloak (`view-events`, F1-T34) untuk bukti A4 `idp_update_email` (ADR-030 amandemen
    /// 2026-12-07). Tanpa ini job ubah email ditunda ([`LOG_CONTACT_CHANGE_PROOF_UNAVAILABLE`]) dan email tidak pernah
    /// diganti.
    pub fn with_login_events(mut self, client: Arc<KeycloakClient>) -> Self {
        self.login_events = Some(client);
        self
    }

    /// Pembuka nomor WhatsApp penyangga pendaftaran (CR-048 B48-T5, OpenBao Transit `idp-phone`, token worker hanya
    /// `decrypt`). Tanpa ini niat `create_user` yang punya baris penyangga dicoba ulang lalu gagal
    /// ([`LOG_WA_BUFFER_OPENER_MISSING`]); nomor tidak pernah dilewati diam-diam.
    pub fn with_phone_opener(mut self, opener: Arc<dyn PhoneOpener>) -> Self {
        self.phone_opener = Some(opener);
        self
    }

    /// Menyalakan urutan tulis reset faktor WhatsApp dan `execute-actions-email` reenroll (B5b, B6). HANYA untuk test,
    /// dan untuk perakitan production sesudah prasyarat email pemilik B8a ada (catatan review gate-1,
    /// KEPUTUSAN-1190): arch-check `reset-writes-switch` menolak pemanggilan di berkas non-test selain modul ini.
    /// Tanpa ini prasyarat tetap diperiksa (hanya GET) lalu job ditunda ([`LOG_WA_RESET_WRITES_UNAVAILABLE`]).
    pub fn with_reset_writes(mut self, settings: ResetWriteSettings) -> Self {
        self.reset_writes = Some(settings);
        self
    }

    /// Menyalin pencabutan sesi `factor_reset` ke Valkey sesudah commit (rancangan A32-T14 §2.5 langkah 5; pertanyaan
    /// terbuka 12, KEPUTUSAN-1194: proses `worker` memegang Valkey lewat [`AccountDirectory`] yang sama dengan
    /// pengambil event). Tanpa ini baris PostgreSQL tetap ditulis dan API membacanya lewat jalur cadangan.
    pub fn with_revocations(mut self, directory: Arc<AccountDirectory>) -> Self {
        self.revocations = Some(directory);
        self
    }

    /// Satu putaran: gagalkan job `idp_*` tak dikenal, sapu sewa kedaluwarsa, lalu jalankan satu batch.
    pub async fn round(&self) -> Result<BatchReport, JobError> {
        let clock = self.clock.as_ref();
        let refused = fail_unknown_types(
            &self.pool,
            IdpJobKind::JOB_TYPE_PREFIX,
            &self.known,
            &code(Refusal::UnknownJobType.code()),
            clock,
        )
        .await?;
        for (id, _) in &refused {
            tracing::warn!(
                job_id = %id,
                reason_code = Refusal::UnknownJobType.code(),
                security_relevant = Refusal::UnknownJobType.is_security_relevant(),
                "idp_job_refused"
            );
        }
        sweep_expired(&self.pool, &self.known, clock).await?;
        self.purge_expired_phones().await;
        self.sweep_email_change().await;
        self.sweep_session_requests().await;
        run_batch(&self.pool, &self.cfg, clock, |job| self.handle(job)).await
    }

    /// Menjalankan satu job yang sudah diambil (dipakai [`Self::round`] dan test).
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let lease = job.lease().clone();
        let attempt = job.attempt();
        let last_attempt = attempt >= job.max_attempts();
        let Some(kind) = IdpJobKind::from_job_type(job.job_type().as_str()) else {
            return refuse_job(None, Refusal::UnknownJobType);
        };
        let Ok(payload) = job.payload() else {
            return refuse_job(None, Refusal::InvalidPayload);
        };
        let intent_id = match intent_id_from_payload(&payload) {
            Ok(id) => id,
            Err(r) => return refuse_job(None, r),
        };
        let row = {
            let mut conn = match self.pool.acquire().await {
                Ok(c) => c,
                Err(_) => return JobOutcome::Retry(code("database")),
            };
            let row = match idp_repo::load_intent(&mut conn, intent_id).await {
                Ok(Some(r)) => r,
                Ok(None) => return refuse_job(Some(intent_id), Refusal::IntentNotFound),
                Err(_) => return JobOutcome::Retry(code("database")),
            };
            // Semua jenis job (review keamanan B5a L-A, KEPUTUSAN-1193): "sudah terminal" dibaca dari riwayat
            // append-only (versi mana pun), sebelum proyeksi (KEPUTUSAN-1024, TD-265 butir 1). Hasil sah selalu
            // tercatat bersama penandaan job di satu transaksi, sehingga job yang masih berjalan untuk niat terminal
            // adalah pemutaran ulang: niat tidak disentuh (riwayatnya sudah final), job gagal, nol panggilan Keycloak.
            match idp_repo::intent_history(&mut conn, intent_id).await {
                Ok(h) if history_has_terminal(&h) => {
                    return refuse_job(Some(intent_id), Refusal::IntentReplayed);
                }
                Ok(_) => {}
                Err(_) => return JobOutcome::Retry(code("database")),
            }
            row
        };
        match row.status.as_deref().map(IntentStatus::parse) {
            Some(Some(IntentStatus::Pending)) => {}
            // Proyeksi bukan `pending` tanpa riwayat terminal: tidak konsisten, tidak dijalankan.
            _ => return refuse_job(Some(intent_id), Refusal::InvalidIntent),
        }
        if IdpJobKind::from_operation(&row.operation) != Some(kind) {
            // Job tidak sesuai niatnya: job ditolak, niat (dan job miliknya yang sah) tidak disentuh.
            return refuse_job(Some(intent_id), Refusal::KindMismatch);
        }
        let intent = match validate(row, kind) {
            Ok(i) => i,
            Err((intent, r)) => {
                return match intent {
                    Some(i) => self.finish(&i, &lease, Finish::Rejected(r)).await,
                    None => refuse_job(Some(intent_id), r),
                };
            }
        };
        if !self.admin.serves(intent.realm) {
            return self
                .transient(&intent, &lease, last_attempt, "realm_not_configured")
                .await;
        }
        // Anggaran panggilan Admin REST job ini: batas jumlah dan sisa sewa (review keamanan B3-B4 L-3).
        let kc = self
            .admin
            .job(self.clock.as_ref(), Some(lease.locked_until()));
        let stepped = match intent.kind {
            IdpJobKind::CreateUser => self.create_user(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::SendActivation => {
                self.send_activation(&intent, &kc).await.map(Step::Finish)
            }
            IdpJobKind::DisableUser => self.disable_user(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::LogoutUser => self.logout_user(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::DeleteOrphan => self.delete_orphan(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::Reconcile => self.reconcile(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::ResetWaFactor => self.reset_wa_factor(&intent, &kc, attempt).await,
            IdpJobKind::SendWaReenroll => self.send_wa_reenroll(&intent, &kc).await,
            IdpJobKind::UpdateEmail => self.update_email(&intent, &kc, last_attempt).await,
            IdpJobKind::EndOtherSessions => self
                .end_other_sessions(&intent, &kc, last_attempt)
                .await
                .map(Step::Finish),
            IdpJobKind::ListSessions => self.list_sessions(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::EndSession => self.end_session(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::EnableUser => self.enable_user(&intent, &kc).await.map(Step::Finish),
            IdpJobKind::SyncWaPhone => self.sync_wa_phone(&intent, &kc).await.map(Step::Finish),
        };
        match stepped {
            Ok(Step::Finish(finish)) => self.finish(&intent, &lease, finish).await,
            Ok(Step::Defer(why)) => self.defer_job(&intent, &lease, why).await,
            Err(c) => self.transient(&intent, &lease, last_attempt, c).await,
        }
    }

    async fn origin_status(
        &self,
        origin: Uuid,
    ) -> Result<Option<(String, Option<String>)>, &'static str> {
        let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
        idp_repo::origin_state(&mut conn, origin)
            .await
            .map_err(|_| "database")
    }

    async fn account_email(&self, account: Uuid) -> Result<Option<String>, &'static str> {
        let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
        idp_repo::account_email(&mut conn, account)
            .await
            .map_err(|_| "database")
    }

    /// Penyapu baris penyangga nomor yang kedaluwarsa (CR-048 B48-T5, KEPUTUSAN-1353): satu batch per putaran.
    /// Gagal hanya dicatat; putaran berikut mencoba lagi (baris kedaluwarsa tidak pernah dibaca).
    async fn purge_expired_phones(&self) {
        let now = self.clock.now();
        let Ok(mut conn) = self.pool.acquire().await else {
            tracing::warn!("idp_phone_pending_purge_failed");
            return;
        };
        match idp_repo::delete_expired_phone_pending(&mut conn, now, PHONE_PURGE_BATCH).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(rows = n, "idp_phone_pending_purged"),
            Err(_) => tracing::warn!("idp_phone_pending_purge_failed"),
        }
    }

    /// Penyapu retensi ubah email (review DBA US-105 B1 b, pola A1.9): satu batch pengajuan lama per putaran. Gagal hanya dicatat; putaran berikut mencoba lagi.
    async fn sweep_email_change(&self) {
        match sweep_email_change_once(&self.pool, self.clock.as_ref()).await {
            Ok(0) => {}
            Ok(requests) => tracing::info!(requests, "idp_email_change_swept"),
            Err(_) => tracing::warn!("idp_email_change_sweep_failed"),
        }
    }

    /// Penyapu retensi sesi aktif (US-110, pola A1.9): entri potret (alamat IP) lewat umur bukti kepemilikan dan
    /// permintaan final lewat 24 jam, satu batch per putaran. Gagal hanya dicatat.
    async fn sweep_session_requests(&self) {
        match session_repo::sweep(&self.pool, SESSION_SWEEP_BATCH).await {
            Ok(0) => {}
            Ok(rows) => tracing::info!(rows, "idp_session_requests_swept"),
            Err(_) => tracing::warn!("idp_session_requests_sweep_failed"),
        }
    }

    /// Nomor WhatsApp belum terverifikasi milik niat dari penyangga (CR-048 B48-T5). `None` = tidak ada baris yang
    /// masih berlaku (pendaftaran sebelum B48-T5 atau kedaluwarsa): pengguna dibuat tanpa nomor dan halaman pertama
    /// login meminta nomor (alur P1). Isi rusak (dekripsi berhasil tetapi bukan nomor) juga `None` dengan peringatan.
    async fn pending_phone(&self, intent: Uuid) -> Result<Option<LoginPhone>, &'static str> {
        let sealed = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            idp_repo::load_phone_pending(&mut conn, intent, self.clock.now())
                .await
                .map_err(|_| "database")?
        };
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        let Some(opener) = self.phone_opener.as_ref() else {
            tracing::warn!(intent_id = %intent, "{}", LOG_WA_BUFFER_OPENER_MISSING);
            return Err("phone_opener_missing");
        };
        match opener.open(&sealed, intent).await {
            Ok(phone) => Ok(Some(phone)),
            Err(PhoneCryptoError::Invalid) => {
                tracing::warn!(intent_id = %intent, "idp_phone_pending_invalid");
                Ok(None)
            }
            Err(PhoneCryptoError::Unavailable) => Err("phone_open"),
        }
    }

    async fn create_user(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        if i.account_deleted
            || i.account_status != "pending_provisioning"
            || i.idp_subject.is_some()
        {
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        // Adopsi dulu: pengguna dari percobaan sebelumnya yang sudah dibuat tidak pernah dibuat ulang.
        if let Some(id) = kc
            .find_by_intent(i.realm, i.id)
            .await
            .map_err(transient_code)?
        {
            return Ok(Finish::Succeeded {
                adopt: Some(id),
                found: None,
            });
        }
        let Some(email) = self.account_email(i.account_id).await? else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        let phone = self.pending_phone(i.id).await?;
        match kc
            .create_user(i.realm, &email, i.id, phone.as_ref())
            .await
            .map_err(transient_code)?
        {
            CreateOutcome::Created(id) => Ok(Finish::Succeeded {
                adopt: Some(id),
                found: None,
            }),
            CreateOutcome::Conflict => {
                // Balapan dengan percobaan lain niat yang sama: cari lagi menurut atribut.
                match kc
                    .find_by_intent(i.realm, i.id)
                    .await
                    .map_err(transient_code)?
                {
                    Some(id) => Ok(Finish::Succeeded {
                        adopt: Some(id),
                        found: None,
                    }),
                    None => Ok(Finish::Failed(Refusal::EmailTaken)),
                }
            }
        }
    }

    async fn send_activation(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(origin) = i.origin else {
            return Ok(Finish::Rejected(Refusal::OriginState));
        };
        match self.origin_status(origin).await? {
            Some((op, Some(st))) if op == "create_user" && st == "succeeded" => {}
            _ => return Ok(Finish::Rejected(Refusal::OriginState)),
        }
        if i.account_deleted || i.account_status != "pending_activation" {
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        let Some(plan) = activation_plan(i.realm, i.purpose) else {
            return Ok(Finish::Rejected(Refusal::InvalidIntent));
        };
        let Some(facts) = kc
            .user_facts(i.realm, subject)
            .await
            .map_err(transient_code)?
        else {
            return Ok(Finish::Rejected(Refusal::IdpUserMissing));
        };
        if let Err(r) = may_send_activation(&facts, origin) {
            return Ok(Finish::Rejected(r));
        }
        match kc.send_actions_email(i.realm, subject, plan).await {
            Ok(()) => Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            }),
            Err(KeycloakError::NotFound) => Ok(Finish::Rejected(Refusal::IdpUserMissing)),
            Err(e) => Err(transient_code(e)),
        }
    }

    async fn disable_user(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        // ADR-030 butir 3: akun di database aplikasi sudah `inactive` (KU-10 sudah menolak akses) sebelum pengguna
        // Keycloak dinonaktifkan; selain itu ditolak tanpa panggilan Keycloak.
        if i.account_status != "inactive" {
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        // US-207 AC1/AC4 (KU-10; review keamanan US-207 catatan 1): PUT `enabled=false` DULU, sehingga tidak ada celah
        // bagi sesi baru di antara pembacaan daftar sesi dan penonaktifan; baru sesudahnya setiap sesi online dicabut di
        // `session_revocation` (alasan `account_deactivated`) SEBELUM logout, pola reset faktor (KEPUTUSAN-1023).
        self.disable_and_close(i, kc, subject).await?;
        Ok(Finish::Succeeded {
            adopt: None,
            found: None,
        })
    }

    /// `PUT users/{id}` `enabled=false`, lalu [`Self::close_sessions`] (penonaktifan dan pembalik gagal-tertutup
    /// `enable_user`).
    async fn disable_and_close(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        subject: &str,
    ) -> Result<(), &'static str> {
        match kc.disable(i.realm, subject).await {
            Ok(()) | Err(KeycloakError::NotFound) => {}
            Err(e) => return Err(transient_code(e)),
        }
        self.close_sessions(i, kc, subject).await
    }

    /// `GET users/{id}/sessions`, pencabutan setiap sesi online di `session_revocation` (alasan `account_deactivated`),
    /// lalu `POST users/{id}/logout` (US-207; pengguna tidak ada = tanpa sesi). Status `inactive` sudah menolak semua
    /// token akun ini; pencabutan per sesi menjaga token akses yang masih hidup tetap ditolak sesudah akun diaktifkan
    /// kembali.
    async fn close_sessions(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        subject: &str,
    ) -> Result<(), &'static str> {
        let sessions = match kc.sessions(i.realm, subject).await {
            Ok(Some(s)) => s,
            Ok(None) | Err(KeycloakError::NotFound) => Vec::new(),
            Err(e) => return Err(transient_code(e)),
        };
        self.revoke_sessions(i, &sessions, RevocationReason::AccountDeactivated)
            .await?;
        match kc.logout(i.realm, subject).await {
            Ok(()) | Err(KeycloakError::NotFound) => Ok(()),
            Err(e) => Err(transient_code(e)),
        }
    }

    /// Pencabutan sesi oleh worker di transaksi singkat sendiri, lalu salinan Valkey (gagal disalin = tetap tercatat di
    /// PostgreSQL; penjaga sesi jatuh ke PostgreSQL saat Valkey tidak lengkap).
    async fn revoke_sessions(
        &self,
        i: &Intent,
        sessions: &[String],
        reason: RevocationReason,
    ) -> Result<(), &'static str> {
        let recorded = record_worker_revocations(
            &self.pool,
            i.account_id,
            sessions,
            reason,
            self.clock.as_ref(),
        )
        .await
        .map_err(|_| "database")?;
        for rec in &recorded {
            match self.revocations.as_deref() {
                Some(d) => {
                    if d.publish_revocation(rec).await.is_err() {
                        tracing::warn!(intent_id = %i.id, "idp_revocation_publish_deferred");
                    }
                }
                None => tracing::warn!(intent_id = %i.id, "idp_revocation_not_published"),
            }
        }
        Ok(())
    }

    /// US-207 AC4 (usulan amandemen ADR-030 2026-12-14): pengguna Keycloak diaktifkan kembali hanya bila akun aplikasi
    /// `active` (admin sudah mengaktifkannya di transaksi beraudit). Sebelum PUT `enabled=true`, setiap sesi yang masih
    /// tersisa dicabut dan di-logout ([`Self::close_sessions`], review keamanan US-207 BLOKIR-2): sesi penyerang yang
    /// lolos karena niat `disable_user` gagal tidak hidup lagi. Sesudah PUT status dibaca ulang: akun yang dinonaktifkan
    /// lagi selama job berjalan dikembalikan ke `enabled=false` beserta pencabutan dan logout, lalu niat ditolak
    /// `account_state`, sehingga pengguna Keycloak tidak pernah tertinggal aktif untuk akun nonaktif.
    ///
    /// Akun yang tidak lagi `active` saat job dimulai (misalnya percobaan ulang sesudah PUT berhasil tetapi hasil gagal
    /// dicatat): `GET users/{id}` dan bila pengguna masih `enabled`, dinonaktifkan kembali (gagal-tertutup, catatan 3).
    async fn enable_user(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        if i.account_status != "active" || i.account_deleted {
            let still_enabled = match kc.user_full(i.realm, subject).await {
                Ok(Some(u)) => u.enabled(),
                Ok(None) | Err(KeycloakError::NotFound) => false,
                Err(e) => return Err(transient_code(e)),
            };
            if still_enabled {
                tracing::warn!(
                    intent_id = %i.id,
                    account_id = %i.account_id,
                    security_relevant = true,
                    "idp_enable_reverted_account_inactive"
                );
                self.disable_and_close(i, kc, subject).await?;
            }
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        self.close_sessions(i, kc, subject).await?;
        match kc.enable(i.realm, subject).await {
            Ok(()) => {}
            Err(KeycloakError::NotFound) => return Ok(Finish::Rejected(Refusal::IdpUserMissing)),
            Err(e) => return Err(transient_code(e)),
        }
        let status = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            idp_repo::live_account_status(&mut conn, i.account_id)
                .await
                .map_err(|_| "database")?
        };
        if status.as_deref() == Some("active") {
            return Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            });
        }
        tracing::warn!(
            intent_id = %i.id,
            account_id = %i.account_id,
            security_relevant = true,
            "idp_enable_reverted_account_inactive"
        );
        self.disable_and_close(i, kc, subject).await?;
        Ok(Finish::Rejected(Refusal::AccountState))
    }

    async fn logout_user(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        match kc.logout(i.realm, subject).await {
            Ok(()) | Err(KeycloakError::NotFound) => Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            }),
            Err(e) => Err(transient_code(e)),
        }
    }

    async fn delete_orphan(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(origin) = i.origin else {
            return Ok(Finish::Rejected(Refusal::OriginState));
        };
        let expiry = i.purpose == IntentPurpose::RegistrationExpiry;
        let cancellation = i.purpose == IntentPurpose::AdminInvitationCancellation;
        match self.origin_status(origin).await? {
            // Batal undangan admin (US-208 TD-653): niat pembuatan berhasil dan akun aplikasi sudah `inactive` karena
            // pembatalan (alasan diperiksa di bawah dan lagi saat akun dihapus lunak di transaksi hasil). Akun aktif,
            // menunggu aktivasi, dinonaktifkan biasa, atau sudah terhapus tidak pernah dibersihkan lewat jalur ini.
            Some((op, Some(st)))
                if cancellation
                    && op == "create_user"
                    && st == "succeeded"
                    && !i.account_deleted
                    && i.account_status == "inactive" => {}
            _ if cancellation => return Ok(Finish::Rejected(Refusal::OriginState)),
            // Kompensasi: niat pembuatan gagal atau ditolak.
            Some((op, Some(st)))
                if !expiry && op == "create_user" && (st == "failed" || st == "rejected") => {}
            // Kedaluwarsa (KEPUTUSAN-526): niat pembuatan berhasil, akun aplikasi masih hidup dan menunggu aktivasi
            // (penyapu hanya mencatat niat; akun dihapus lunak di transaksi hasil sesudah pengguna Keycloak
            // terhapus). Akun aktif, nonaktif, atau sudah terhapus tidak pernah dibersihkan lewat jalur ini.
            Some((op, Some(st)))
                if expiry
                    && op == "create_user"
                    && st == "succeeded"
                    && !i.account_deleted
                    && i.account_status == "pending_activation" => {}
            _ => return Ok(Finish::Rejected(Refusal::OriginState)),
        }
        if cancellation {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            if !admin_repo::is_cancelled_invitation(&mut conn, i.account_id)
                .await
                .map_err(|_| "database")?
            {
                return Ok(Finish::Rejected(Refusal::AccountState));
            }
        }
        // Sasaran dicari menurut atribut niat asal, tidak pernah dari `idp_subject` atau muatan job.
        let Some(user) = kc
            .find_by_intent(i.realm, origin)
            .await
            .map_err(transient_code)?
        else {
            return Ok(Finish::Succeeded {
                adopt: None,
                found: Some(false),
            });
        };
        let Some(facts) = kc
            .user_facts(i.realm, &user)
            .await
            .map_err(transient_code)?
        else {
            return Ok(Finish::Succeeded {
                adopt: None,
                found: Some(false),
            });
        };
        let allowed = if expiry {
            may_delete_expired(&facts, origin)
        } else if cancellation {
            may_delete_cancelled_invitation(&facts, origin)
        } else {
            may_delete_orphan(&facts, origin)
        };
        match allowed {
            Ok(()) => {}
            Err(Refusal::AlreadyLoggedIn) => return Ok(Finish::LoggedIn),
            Err(r) => return Ok(Finish::Rejected(r)),
        }
        // Pagar pendaftaran ulang: pengguna yang dipegang akun hidup lain (email yang sama didaftarkan lagi)
        // tidak pernah dihapus lewat niat akun lama; untuk kedaluwarsa, pemegangnya hanya boleh akun niat ini.
        let holder = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            idp_repo::live_account_holding_subject(&mut conn, i.realm.as_str(), &user)
                .await
                .map_err(|_| "database")?
        };
        if holder.is_some_and(|h| !(expiry || cancellation) || h != i.account_id) {
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        kc.delete(i.realm, &user).await.map_err(transient_code)?;
        Ok(Finish::Succeeded {
            adopt: None,
            found: Some(true),
        })
    }

    async fn reconcile(&self, i: &Intent, kc: &IdpAdminCalls<'_>) -> Result<Finish, &'static str> {
        let Some(origin) = i.origin else {
            return Ok(Finish::Rejected(Refusal::OriginState));
        };
        match self.origin_status(origin).await? {
            Some((op, _)) if op == "create_user" => {}
            _ => return Ok(Finish::Rejected(Refusal::OriginState)),
        }
        let found = kc
            .find_by_intent(i.realm, origin)
            .await
            .map_err(transient_code)?;
        let adoptable = i.account_status == "pending_provisioning"
            && !i.account_deleted
            && i.idp_subject.is_none();
        Ok(Finish::Succeeded {
            found: Some(found.is_some()),
            adopt: found.filter(|_| adoptable),
        })
    }

    /// `idp_reset_wa_factor` (rancangan A32-T14 §2.5, §3.2, §9 B5a dan B5b).
    ///
    /// Prasyarat (B5a): konteks eksekusi DB (tautan, permintaan `executed`, masa tunggu, pemisahan peran, keanggotaan;
    /// KEPUTUSAN-985), akun tautan = akun niat, umur eksekusi ≤ 48 jam (KEPUTUSAN-1024), keadaan akun, fakta pengikatan,
    /// batas harian lapis IdP dengan reservasi (KEPUTUSAN-1051, KEPUTUSAN-1191), lalu GET pengguna dan GET kredensial
    /// Keycloak (hanya baca) untuk pengikatan, `enabled`, dan aturan `rs_wa_reset_pending` (KEPUTUSAN-986, -988). Setiap
    /// penolakan = niat `rejected` tanpa panggilan tulis.
    ///
    /// Sakelar tulis mati (production sampai B8a, KEPUTUSAN-1190): semua lulus = ditunda tanpa panggilan tulis.
    /// Sakelar hidup: urutan tulis [`Self::reset_writes`].
    async fn reset_wa_factor(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        attempt: i16,
    ) -> Result<Step, &'static str> {
        let reject = |r| Ok(Step::Finish(Finish::Rejected(r)));
        // Konteks eksekusi per tujuan: pemulihan akses HR (permintaan `executed`, KEPUTUSAN-985) atau atur ulang faktor
        // pasien (konfirmasi tautan email akun yang mengikat niat ini, US-207 AC5). Akun konteks = akun niat, umur ≤ 48
        // jam (jam server DB).
        let ctx = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            match i.purpose {
                IntentPurpose::HrAccessRecovery => {
                    corporate::recovery_execution_context(&mut conn, i.id)
                        .await
                        .map_err(|_| "database")?
                        .map(|c| (c.hr_account_id, c.executed_at, c.db_now))
                }
                IntentPurpose::PatientFactorReset => {
                    factor_reset_repo::execution_context(&mut conn, i.id)
                        .await
                        .map_err(|_| "database")?
                        .map(|c| (c.account_id, c.confirmed_at, c.db_now))
                }
                _ => return reject(Refusal::InvalidIntent),
            }
        };
        let Some((ctx_account, executed_at, db_now)) = ctx else {
            return reject(Refusal::RecoveryNotExecuted);
        };
        if ctx_account != i.account_id {
            return reject(Refusal::RecoveryLinkMismatch);
        }
        if execution_stale(executed_at, db_now) {
            return reject(Refusal::StaleExecution);
        }
        if i.account_status != "active" || i.account_deleted {
            return reject(Refusal::AccountState);
        }
        let Some(binding) = idp_repo::binding_facts(&self.pool, i.account_id)
            .await
            .map_err(|_| "database")?
        else {
            return reject(Refusal::AccountState);
        };
        if binding.idp_realm != i.realm.as_str() {
            return reject(Refusal::InvalidIntent);
        }
        let Some(subject) = binding.idp_subject else {
            return reject(Refusal::IdpBindingMismatch);
        };
        let writes = self.reset_writes;
        if self.admission(i.id, writes.is_some()).await? == Admission::Limited {
            return Ok(Step::Defer(LOG_WA_RESET_DAILY_LIMIT));
        }
        let user = match kc.user_full(i.realm, &subject).await {
            Ok(Some(u)) => u,
            Ok(None) | Err(KeycloakError::NotFound) => return reject(Refusal::IdpUserMissing),
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::IdpBindingMismatch),
            Err(e) => return Err(transient_code(e)),
        };
        let credentials = match kc.credentials(i.realm, &subject).await {
            Ok(Some(c)) => c,
            Ok(None) | Err(KeycloakError::NotFound) => return reject(Refusal::IdpUserMissing),
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::IdpBindingMismatch),
            Err(e) => return Err(transient_code(e)),
        };
        match reset_gate(&user.facts(&credentials), &binding.create_intents, i.id) {
            Err(r) => return reject(r),
            Ok(ResetGate::Proceed) => {}
            Ok(ResetGate::NeedsPriorCheck(prior)) => {
                let settled = idp_repo::reset_settled(&self.pool, i.account_id, prior)
                    .await
                    .map_err(|_| "database")?;
                if !settled {
                    return reject(Refusal::ResetPendingConflict);
                }
            }
        }
        let Some(writes) = writes else {
            return Ok(Step::Defer(LOG_WA_RESET_WRITES_UNAVAILABLE));
        };
        self.reset_writes(i, kc, attempt, writes, &subject, &user, &credentials)
            .await
            .map(Step::Finish)
    }

    /// Urutan tulis reset (rancangan A32-T14 §2.5 langkah 3-8, KEPUTUSAN-987, -1023, -1029; review keamanan S-2, S-4,
    /// S-13). Tanpa transaksi DB terbuka selama HTTP (KEPUTUSAN-125). Setiap percobaan ulang job mengulang seluruh
    /// urutan dari GET awal: PUT kedua dengan `rs_wa_reset_pending` = niat ini idempoten, sesi dibaca dan pencabutan
    /// dicatat ulang, sehingga TTL 360 detik selalu menutup sampai logout berhasil.
    #[allow(clippy::too_many_arguments)]
    async fn reset_writes(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        attempt: i16,
        writes: ResetWriteSettings,
        subject: &str,
        before: &KcUserSnapshot,
        credentials: &[super::idp_worker_client::KcCredentialRef],
    ) -> Result<Finish, &'static str> {
        // Langkah 3: PUT badan daftar izin. Sesudah ini gerbang `rs-wa-gate` menolak login baru.
        match kc
            .put_reset_attributes(i.realm, subject, before, i.id)
            .await
        {
            Ok(()) => {}
            Err(KeycloakError::NotFound) => return Ok(Finish::Rejected(Refusal::IdpUserMissing)),
            Err(KeycloakError::UnsafeRequest) => {
                return Ok(Finish::Rejected(Refusal::IdpBindingMismatch));
            }
            Err(e) => return Err(transient_code(e)),
        }
        // Langkah 4: sesi online (lengkap karena penjaga sudah aktif).
        let sessions = match kc.sessions(i.realm, subject).await {
            Ok(Some(s)) => s,
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Finish::Failed(Refusal::IdpUserMissing));
            }
            Err(e) => return Err(transient_code(e)),
        };
        // Langkah 5: pencabutan per sesi SEBELUM logout (S-4), transaksi singkat sendiri, lalu salinan Valkey.
        let recorded = record_worker_revocations(
            &self.pool,
            i.account_id,
            &sessions,
            RevocationReason::FactorReset,
            self.clock.as_ref(),
        )
        .await
        .map_err(|_| "database")?;
        for rec in &recorded {
            match self.revocations.as_deref() {
                Some(d) => {
                    if d.publish_revocation(rec).await.is_err() {
                        tracing::warn!(intent_id = %i.id, "idp_wa_reset_revocation_publish_deferred");
                    }
                }
                None => tracing::warn!(intent_id = %i.id, "idp_wa_reset_revocation_not_published"),
            }
        }
        // Langkah 6: hapus kredensial kode pemulihan (jenis dibaca dari GET kredensial; sudah hilang = beres).
        for c in credentials
            .iter()
            .filter(|c| c.kind() == RECOVERY_CODES_CREDENTIAL)
        {
            match kc.delete_credential(i.realm, subject, c).await {
                Ok(()) | Err(KeycloakError::NotFound) => {}
                Err(e) => return Err(transient_code(e)),
            }
        }
        // Langkah 7: logout dengan percobaan ulang cepat di dalam job (S-13).
        let mut last = None;
        for delay in std::iter::once(None).chain(writes.logout_retry_delays.into_iter().map(Some)) {
            if let Some(d) = delay {
                tokio::time::sleep(d).await;
            }
            match kc.logout(i.realm, subject).await {
                Ok(()) | Err(KeycloakError::NotFound) => {
                    last = None;
                    break;
                }
                Err(KeycloakError::CallBudget) => {
                    return Err(transient_code(KeycloakError::CallBudget));
                }
                Err(e) => last = Some(e),
            }
        }
        if let Some(e) = last {
            tracing::warn!(intent_id = %i.id, attempt, "idp_wa_reset_logout_failed");
            return Err(transient_code(e));
        }
        // Langkah 8a: diff penuh terhadap GET awal (S-2). Selisih tak terduga = gagal permanen tanpa tulis ulang.
        let after = match kc.user_full(i.realm, subject).await {
            Ok(Some(u)) => u,
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Finish::Failed(Refusal::IdpUserMissing));
            }
            Err(e) => return Err(transient_code(e)),
        };
        if let Err(drift) = before.reset_diff(&after, i.id) {
            tracing::warn!(
                intent_id = %i.id,
                account_id = %i.account_id,
                drifted = %drift.0.join(","),
                security_relevant = true,
                "{}",
                LOG_RESET_LOST_UPDATE
            );
            return Ok(Finish::Failed(Refusal::ResetLostUpdate));
        }
        // Langkah 8b: sesi online wajib kosong (sesi offline: KEPUTUSAN-1197, dibuktikan B7a).
        match kc.sessions(i.realm, subject).await {
            Ok(Some(s)) if s.is_empty() => {}
            Ok(Some(s)) => {
                if attempt >= SESSIONS_REMAINING_ALERT_ATTEMPT {
                    tracing::warn!(
                        intent_id = %i.id,
                        account_id = %i.account_id,
                        sessions = s.len(),
                        attempt,
                        security_relevant = true,
                        "{}",
                        LOG_WA_RESET_SESSIONS_REMAINING
                    );
                }
                return Err("idp_sessions_remaining");
            }
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Finish::Failed(Refusal::IdpUserMissing));
            }
            Err(e) => return Err(transient_code(e)),
        }
        Ok(Finish::Succeeded {
            adopt: None,
            found: None,
        })
    }

    /// `idp_send_wa_reenroll` (rancangan A32-T14 §3.3, KEPUTUSAN-990, TD-264): riwayat niat asal tepat satu terminal
    /// `succeeded` yang terakhir (riwayat niat ini sudah diperiksa [`Self::handle`]), niat asal `reset_wa_factor` akun
    /// yang sama, akun aktif, pengikatan (KEPUTUSAN-986), lalu GET Keycloak: aktif, `rs_wa_reset_pending` tepat niat
    /// asal, tanpa nomor terverifikasi. Penolakan = niat `rejected` tanpa `execute-actions-email`. Alamat email tidak
    /// pernah dari muatan; Keycloak mengirim ke alamat akun.
    async fn send_wa_reenroll(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Step, &'static str> {
        let reject = |r| Ok(Step::Finish(Finish::Rejected(r)));
        let Some(origin) = i.origin else {
            return reject(Refusal::OriginState);
        };
        let history = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            idp_repo::origin_history(&mut conn, origin)
                .await
                .map_err(|_| "database")?
        };
        match history {
            Some(h)
                if h.operation == IdpJobKind::ResetWaFactor.operation()
                    && h.account_id == i.account_id
                    && reenroll_origin_settled(&h.statuses) => {}
            _ => return reject(Refusal::OriginState),
        }
        if i.account_status != "active" || i.account_deleted {
            return reject(Refusal::AccountState);
        }
        let Some(binding) = idp_repo::binding_facts(&self.pool, i.account_id)
            .await
            .map_err(|_| "database")?
        else {
            return reject(Refusal::AccountState);
        };
        if binding.idp_realm != i.realm.as_str() {
            return reject(Refusal::InvalidIntent);
        }
        let Some(subject) = binding.idp_subject else {
            return reject(Refusal::IdpBindingMismatch);
        };
        let user = match kc.user_full(i.realm, &subject).await {
            Ok(Some(u)) => u,
            Ok(None) | Err(KeycloakError::NotFound) => return reject(Refusal::IdpUserMissing),
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::IdpBindingMismatch),
            Err(e) => return Err(transient_code(e)),
        };
        if let Err(r) = may_send_reenroll(&user.facts(&[]), &binding.create_intents, origin) {
            return reject(r);
        }
        if self.reset_writes.is_none() {
            return Ok(Step::Defer(LOG_WA_REENROLL_WRITES_UNAVAILABLE));
        }
        match kc
            .send_actions_email(i.realm, &subject, reenroll_plan())
            .await
        {
            Ok(()) => Ok(Step::Finish(Finish::Succeeded {
                adopt: None,
                found: None,
            })),
            Err(KeycloakError::NotFound) => reject(Refusal::IdpUserMissing),
            Err(e) => Err(transient_code(e)),
        }
    }

    /// `idp_update_email` (US-105 AC4d, F1-T57; ADR-030 amandemen 2026-12-07, **Diusulkan**).
    ///
    /// Prasyarat database (tidak cukup sendiri, A1): konfirmasi yang mengikat niat ini untuk akun niat, pengajuan
    /// `link` yang masih terakhir, konfirmasi dibuat sebelum pengajuan kedaluwarsa dan berumur ≤ 48 jam, akun aktif,
    /// pengikatan KEPUTUSAN-986. Prasyarat Keycloak: event `LOGIN` pengguna itu dari klien aplikasi pasien di jendela
    /// [pengajuan − 360 detik, pengajuan + 60 detik] (bukti A4, dibaca dengan klien pembaca event), lalu GET pengguna
    /// (pengikatan, `enabled`). Setiap penolakan = niat `rejected` tanpa panggilan tulis.
    ///
    /// Urutan tulis: alamat dipegang akun hidup lain di database atau pengguna Keycloak lain = `rejected`
    /// `email_taken` (sub-butir 2 KEPUTUSAN-1530); PUT dua kunci (409 = `email_taken`); GET verifikasi; pencabutan
    /// sesi lain dicatat SEBELUM `DELETE sessions/{id}`. Percobaan ulang sesudah PUT berhasil melewati PUT (email
    /// Keycloak sudah alamat baru) dan mengambil alamat lama dari `account.email` yang belum diganti.
    /// Niat `update_email` (ADR-030 amandemen 2026-12-07). Pemeriksaan database dan bukti A4 lebih dulu, lalu PUT dan GET
    /// verifikasi. Setiap hasil akhir gagal (ditolak, gagal, atau percobaan habis) didahului GET pengguna (review
    /// keamanan US-105 BLOKIR-1 c): bila email Keycloak sudah alamat baru, hasilnya "email berganti", bukan gagal,
    /// sehingga salinan email akun dan pemberitahuan ke email lama tidak pernah tertinggal. GET itu gagal = job ditunda
    /// tanpa menghabiskan percobaan ([`LOG_CONTACT_CHANGE_SETTLE_DEFERRED`]).
    async fn update_email(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        last_attempt: bool,
    ) -> Result<Step, &'static str> {
        let reject = |r| Ok(Step::Finish(Finish::Rejected(r)));
        let change = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            email_change_repo::confirmed_change(&mut conn, i.id, i.account_id)
                .await
                .map_err(|_| "database")?
        };
        let Some(change) = change else {
            return reject(Refusal::EmailChangeNotConfirmed);
        };
        let Some(new_email) = change
            .new_email
            .clone()
            .filter(|_| change.delivery == "link")
        else {
            return reject(Refusal::EmailChangeNotConfirmed);
        };
        if normalize_email(&new_email).as_deref() != Some(new_email.as_str()) {
            return reject(Refusal::InvalidIntent);
        }
        let Some(binding) = idp_repo::binding_facts(&self.pool, i.account_id)
            .await
            .map_err(|_| "database")?
        else {
            return reject(Refusal::AccountState);
        };
        if binding.idp_realm != i.realm.as_str() {
            return reject(Refusal::InvalidIntent);
        }
        let Some(subject) = binding.idp_subject.clone() else {
            return reject(Refusal::IdpBindingMismatch);
        };
        let target = EmailTarget {
            confirmation_id: change.confirmation_id,
            new_email,
            subject,
        };
        let stepped = self
            .update_email_steps(i, kc, &change, &binding.create_intents, &target)
            .await;
        let terminal = match &stepped {
            Ok(Step::Finish(Finish::Rejected(_) | Finish::Failed(_))) => true,
            Err(_) => last_attempt,
            Ok(_) => false,
        };
        if !terminal {
            return stepped;
        }
        match kc.user_full(i.realm, &target.subject).await {
            Ok(Some(u)) if u.email_is(&target.new_email) => {
                tracing::warn!(
                    intent_id = %i.id,
                    account_id = %i.account_id,
                    security_relevant = true,
                    "idp_email_change_applied_on_failure_path"
                );
                Ok(Step::Finish(target.updated()))
            }
            Ok(_) | Err(KeycloakError::NotFound) => stepped,
            Err(_) => Ok(Step::Defer(LOG_CONTACT_CHANGE_SETTLE_DEFERRED)),
        }
    }

    /// Langkah `update_email` sesudah konteks database terbaca; hasil akhir gagalnya diperiksa ulang pemanggil.
    async fn update_email_steps(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        change: &email_change_repo::ConfirmedChange,
        create_intents: &[Uuid],
        t: &EmailTarget,
    ) -> Result<Step, &'static str> {
        let reject = |r| Ok(Step::Finish(Finish::Rejected(r)));
        if !change.latest {
            return reject(Refusal::EmailChangeSuperseded);
        }
        if email_change_stale(change.requested_at, change.confirmed_at, self.clock.now()) {
            return reject(Refusal::EmailChangeStale);
        }
        if i.account_status != "active" || i.account_deleted || i.realm != IdpRealm::Pasien {
            return reject(Refusal::AccountState);
        }
        // Bukti A4: event Keycloak, bukan baris `rs_app`. Klien pembaca event tidak dirakit = ditunda (gagal-tertutup).
        let Some(events) = self.login_events.as_deref() else {
            return Ok(Step::Defer(LOG_CONTACT_CHANGE_PROOF_UNAVAILABLE));
        };
        let Some((from_ms, to_ms)) = login_proof_window(change.requested_at) else {
            return reject(Refusal::InvalidIntent);
        };
        let logins = match events
            .fetch_user_logins(
                i.realm,
                &t.subject,
                PATIENT_APP_CLIENT,
                from_ms,
                to_ms,
                self.clock.as_ref(),
            )
            .await
        {
            Ok(l) => l,
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::IdpBindingMismatch),
            Err(e) => return Err(transient_code(e)),
        };
        if logins.is_empty() {
            return reject(Refusal::LoginProofMissing);
        }
        let before = match kc.user_full(i.realm, &t.subject).await {
            Ok(Some(u)) => u,
            Ok(None) | Err(KeycloakError::NotFound) => return reject(Refusal::IdpUserMissing),
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::IdpBindingMismatch),
            Err(e) => return Err(transient_code(e)),
        };
        if !before.facts(&[]).bound_to(create_intents) {
            return reject(Refusal::IdpBindingMismatch);
        }
        if !before.enabled() {
            return reject(Refusal::IdpUserDisabled);
        }
        if before.email_is(&t.new_email) {
            // Percobaan ulang sesudah PUT berhasil: email Keycloak sudah berganti; hasilnya dicatat tanpa menulis ulang.
            if !before.email_change_applied(&before, &t.new_email) {
                self.email_drift(i);
            }
            return Ok(Step::Finish(t.updated()));
        }
        let taken = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            email_change_repo::other_live_account_with_email(&mut conn, i.account_id, &t.new_email)
                .await
                .map_err(|_| "database")?
        };
        if taken {
            return reject(Refusal::EmailTaken);
        }
        match kc.find_by_email_exact(i.realm, &t.new_email).await {
            Ok(ids) if ids.iter().any(|id| *id != t.subject) => {
                return reject(Refusal::EmailTaken);
            }
            Ok(_) => {}
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::InvalidIntent),
            Err(e) => return Err(transient_code(e)),
        }
        match kc.put_email(i.realm, &t.subject, &t.new_email).await {
            Ok(()) => {}
            Err(KeycloakError::Conflict) => return reject(Refusal::EmailTaken),
            Err(KeycloakError::NotFound) => return reject(Refusal::IdpUserMissing),
            Err(KeycloakError::UnsafeRequest) => return reject(Refusal::InvalidIntent),
            Err(e) => return Err(transient_code(e)),
        }
        let after = match kc.user_full(i.realm, &t.subject).await {
            Ok(Some(u)) => u,
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Step::Finish(Finish::Failed(Refusal::IdpUserMissing)));
            }
            Err(e) => return Err(transient_code(e)),
        };
        if after.email_is(&t.new_email) {
            // Email sudah berganti: hasil "email berganti" dicatat sekarang juga (BLOKIR-1 a); bagian lain di luar
            // rencana hanya security log (tanpa nilai).
            if !before.email_change_applied(&after, &t.new_email) {
                self.email_drift(i);
            }
            return Ok(Step::Finish(t.updated()));
        }
        self.email_drift(i);
        let unchanged = match (before.email(), after.email()) {
            (Some(b), Some(a)) => b.expose().eq_ignore_ascii_case(a.expose()),
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            // Email Keycloak tidak berubah sama sekali: tidak ada yang perlu diberitahukan.
            Ok(Step::Finish(Finish::Failed(Refusal::EmailChangeLostUpdate)))
        } else {
            // Email Keycloak berubah ke alamat di luar rencana: email lama tetap diberi tahu, niat gagal (rekonsiliasi).
            Ok(Step::Finish(Finish::EmailDiverged(t.confirmation_id)))
        }
    }

    /// GET sesudah PUT ubah email menemukan keadaan di luar rencana: security log tanpa nilai.
    fn email_drift(&self, i: &Intent) {
        tracing::warn!(
            intent_id = %i.id,
            account_id = %i.account_id,
            security_relevant = true,
            "{}",
            LOG_CONTACT_CHANGE_LOST_UPDATE
        );
    }

    /// Niat lanjutan `end_other_sessions` (BLOKIR-1 b): sesi selain sesi penukar token diakhiri sesudah email berganti.
    /// Pencabutan semua sesi lain dicatat lebih dulu (API menolaknya sejak itu), lalu paling banyak
    /// [`EMAIL_CHANGE_SESSIONS_PER_JOB`] `DELETE` per percobaan; sisanya dicoba ulang. Percobaan terakhir yang masih
    /// menyisakan sesi memakai `POST users/{id}/logout` ([`Self::end_all_sessions`]). Kegagalannya tidak menyentuh
    /// hasil ubah email.
    async fn end_other_sessions(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        last_attempt: bool,
    ) -> Result<Finish, &'static str> {
        let keep = if i.purpose == IntentPurpose::UserRequest {
            // US-110 AC3: sesi yang dipertahankan = sesi pemohon, dari permintaannya.
            match self.session_request(i).await? {
                Some(r) => Some(r.current_session_id),
                None => return Ok(Finish::Rejected(Refusal::SessionRequestMissing)),
            }
        } else {
            let Some(origin) = i.origin else {
                return Ok(Finish::Rejected(Refusal::OriginState));
            };
            match self.origin_status(origin).await? {
                Some((op, Some(st)))
                    if op == IdpJobKind::UpdateEmail.operation()
                        && st == IntentStatus::Succeeded.as_str() => {}
                _ => return Ok(Finish::Rejected(Refusal::OriginState)),
            }
            let keep = {
                let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
                email_change_repo::keep_session_for_intent(&mut conn, origin, i.account_id)
                    .await
                    .map_err(|_| "database")?
            };
            let Some(keep) = keep else {
                return Ok(Finish::Rejected(Refusal::OriginState));
            };
            keep
        };
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        let sessions = match kc.sessions(i.realm, subject).await {
            Ok(Some(s)) => s,
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Finish::Rejected(Refusal::IdpUserMissing));
            }
            Err(e) => return Err(transient_code(e)),
        };
        let (kept, others): (Vec<String>, Vec<String>) = sessions
            .into_iter()
            .partition(|s| keep.as_deref() == Some(s.as_str()));
        self.revoke_and_publish(i, &others).await?;
        // Review keamanan US-105 catatan 1: di percobaan terakhir, sesi yang masih tersisa (melebihi anggaran atau
        // DELETE gagal) diakhiri sekaligus lewat `POST users/{id}/logout`, termasuk sesi penukar token.
        if last_attempt && others.len() > EMAIL_CHANGE_SESSIONS_PER_JOB {
            return self.end_all_sessions(i, kc, subject, &kept).await;
        }
        for sid in others.iter().take(EMAIL_CHANGE_SESSIONS_PER_JOB) {
            match kc.delete_session(i.realm, sid).await {
                Ok(()) | Err(KeycloakError::NotFound) => {}
                Err(_) if last_attempt => {
                    return self.end_all_sessions(i, kc, subject, &kept).await;
                }
                Err(e) => return Err(transient_code(e)),
            }
        }
        if others.len() > EMAIL_CHANGE_SESSIONS_PER_JOB {
            tracing::warn!(
                intent_id = %i.id,
                sessions = others.len(),
                "idp_email_change_sessions_over_budget"
            );
            return Err("idp_call_budget");
        }
        Ok(Finish::Succeeded {
            adopt: None,
            found: None,
        })
    }

    /// Cadangan percobaan terakhir `end_other_sessions`: sesi penukar token ikut dicabut di API lebih dulu, lalu
    /// `POST users/{id}/logout` mengakhiri semua sesi pengguna (1 panggilan; anggaran tetap ≤ 12).
    async fn end_all_sessions(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
        subject: &str,
        kept: &[String],
    ) -> Result<Finish, &'static str> {
        tracing::warn!(
            intent_id = %i.id,
            account_id = %i.account_id,
            security_relevant = true,
            "idp_email_change_sessions_logout_fallback"
        );
        self.revoke_and_publish(i, kept).await?;
        match kc.logout(i.realm, subject).await {
            Ok(()) => Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            }),
            Err(KeycloakError::NotFound) => Ok(Finish::Rejected(Refusal::IdpUserMissing)),
            Err(e) => Err(transient_code(e)),
        }
    }

    /// Permintaan sesi aktif milik niat (US-110); `None` = tidak ada untuk akun niat.
    async fn session_request(
        &self,
        i: &Intent,
    ) -> Result<Option<session_repo::RequestRow>, &'static str> {
        let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
        session_repo::request_for_intent(&mut conn, i.id, i.account_id)
            .await
            .map_err(|_| "database")
    }

    /// `idp_list_sessions` (US-110 AC1): satu `GET users/{id}/sessions`; hasilnya potret yang ditulis di transaksi hasil.
    async fn list_sessions(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(request) = self.session_request(i).await? else {
            return Ok(Finish::Rejected(Refusal::SessionRequestMissing));
        };
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        match kc.session_details(i.realm, subject).await {
            Ok(Some(sessions)) => Ok(Finish::SessionsListed {
                request_id: request.id,
                sessions,
            }),
            Ok(None) | Err(KeycloakError::NotFound) => {
                Ok(Finish::Rejected(Refusal::IdpUserMissing))
            }
            Err(e) => Err(transient_code(e)),
        }
    }

    /// `idp_sync_wa_phone` (KEPUTUSAN-752 satu nomor, TD-460): satu `GET users/{id}` (hanya baca), lalu nomor
    /// `rs_wa_phone` terverifikasi disalin ke nomor HP profil di transaksi hasil. Akun harus pasien yang belum dihapus,
    /// berstatus `pending_activation` (event pengikatan saat aktivasi datang sebelum event `LOGIN` yang mengaktifkan)
    /// atau `active`, dan punya `idp_subject`. Pengguna nonaktif tetap dibaca (nomor tetap faktor masuknya). Tanpa
    /// tepat satu nomor bentuk simpan = ditolak, profil tidak diubah.
    async fn sync_wa_phone(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        if i.account_deleted
            || !matches!(i.account_status.as_str(), "pending_activation" | "active")
        {
            return Ok(Finish::Rejected(Refusal::AccountState));
        }
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        match kc.user_full(i.realm, subject).await {
            Ok(Some(user)) => Ok(match user.verified_wa_phone() {
                Some(phone) => Finish::WaPhoneRead(phone),
                None => Finish::Rejected(Refusal::WaPhoneMissing),
            }),
            Ok(None) | Err(KeycloakError::NotFound) => {
                Ok(Finish::Rejected(Refusal::IdpUserMissing))
            }
            Err(e) => Err(transient_code(e)),
        }
    }

    /// `idp_end_session` (US-110 AC2, AC5): sesi sasaran harus ada di `GET users/{id}/sessions` pengguna akun niat
    /// (kepemilikan diperiksa terhadap Keycloak, bukan hanya database yang dapat ditulis `api`). Tidak ada = niat ditolak
    /// tanpa panggilan tulis. Ada = pencabutan dicatat ulang (idempoten) lalu `DELETE sessions/{id}`.
    async fn end_session(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<Finish, &'static str> {
        let Some(request) = self.session_request(i).await? else {
            return Ok(Finish::Rejected(Refusal::SessionRequestMissing));
        };
        let Some(target) = request.target_session_id else {
            return Ok(Finish::Rejected(Refusal::SessionRequestMissing));
        };
        let Some(subject) = i.idp_subject.as_deref() else {
            return Ok(Finish::Rejected(Refusal::AccountState));
        };
        let sessions = match kc.sessions(i.realm, subject).await {
            Ok(Some(s)) => s,
            Ok(None) | Err(KeycloakError::NotFound) => {
                return Ok(Finish::Rejected(Refusal::IdpUserMissing));
            }
            Err(e) => return Err(transient_code(e)),
        };
        if !sessions.contains(&target) {
            return Ok(Finish::Rejected(Refusal::SessionNotListed));
        }
        self.revoke_and_publish(i, std::slice::from_ref(&target))
            .await?;
        match kc.delete_session(i.realm, &target).await {
            Ok(()) | Err(KeycloakError::NotFound) => Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            }),
            Err(e) => Err(transient_code(e)),
        }
    }

    /// Mencatat pencabutan sesi (alasan `email_changed`, atau `user_revoke` untuk permintaan pemilik US-110) lalu
    /// menyalinnya ke Valkey bila tersedia.
    async fn revoke_and_publish(
        &self,
        i: &Intent,
        sessions: &[String],
    ) -> Result<(), &'static str> {
        if sessions.is_empty() {
            return Ok(());
        }
        let reason = if i.purpose == IntentPurpose::UserRequest {
            RevocationReason::UserRevoke
        } else {
            RevocationReason::EmailChanged
        };
        let recorded = record_worker_revocations(
            &self.pool,
            i.account_id,
            sessions,
            reason,
            self.clock.as_ref(),
        )
        .await
        .map_err(|_| "database")?;
        for rec in &recorded {
            match self.revocations.as_deref() {
                Some(d) => {
                    if d.publish_revocation(rec).await.is_err() {
                        tracing::warn!(intent_id = %i.id, "idp_session_revocation_publish_deferred");
                    }
                }
                None => {
                    tracing::warn!(intent_id = %i.id, "idp_session_revocation_not_published")
                }
            }
        }
        Ok(())
    }

    /// Penerimaan batas harian reset lapis IdP di transaksi singkat berkunci, sebelum panggilan Keycloak
    /// (KEPUTUSAN-125, -1051, -1191; TD-259). `reserve` = sakelar tulis hidup: tiket penerimaan niat ini disisipkan di
    /// transaksi yang sama dengan hitungan.
    async fn admission(&self, intent: Uuid, reserve: bool) -> Result<Admission, &'static str> {
        let mut tx = self.pool.begin().await.map_err(|_| "database")?;
        let a = idp_repo::wa_reset_admission(&mut tx, intent, reserve)
            .await
            .map_err(|_| "database")?;
        tx.commit().await.map_err(|_| "database")?;
        Ok(a)
    }

    /// Menunda job satu jam tanpa menghabiskan percobaan dan tanpa mengubah niat.
    async fn defer_job(&self, i: &Intent, lease: &Lease, why: &'static str) -> JobOutcome {
        if why == LOG_WA_RESET_DAILY_LIMIT {
            tracing::warn!(intent_id = %i.id, limit = WA_RESET_DAILY_LIMIT, "{}", LOG_WA_RESET_DAILY_LIMIT);
        } else {
            tracing::info!(intent_id = %i.id, "{}", why);
        }
        let clock = self.clock.as_ref();
        match defer(&self.pool, lease, clock.now() + WA_RESET_DEFER, clock).await {
            Ok(o) => JobOutcome::Deferred(o),
            Err(_) => JobOutcome::Retry(code("database")),
        }
    }

    /// Gagal sementara: dicoba ulang, atau hasil akhir `failed` bila percobaan habis.
    async fn transient(
        &self,
        i: &Intent,
        lease: &Lease,
        last_attempt: bool,
        error: &'static str,
    ) -> JobOutcome {
        if last_attempt {
            tracing::warn!(intent_id = %i.id, error_code = error, "idp_job_retries_exhausted");
            self.finish(i, lease, Finish::Failed(Refusal::RetriesExhausted))
                .await
        } else {
            JobOutcome::Retry(code(error))
        }
    }

    /// Menulis hasil dalam satu transaksi bersama penandaan job.
    async fn finish(&self, i: &Intent, lease: &Lease, finish: Finish) -> JobOutcome {
        if let Finish::Rejected(r) | Finish::Failed(r) = &finish {
            tracing::warn!(
                intent_id = %i.id,
                job_type = i.kind.job_type(),
                reason_code = r.code(),
                security_relevant = r.is_security_relevant() && !account_already_active(i, *r),
                "idp_intent_refused"
            );
        }
        let intent = i.clone();
        let tx_lease = lease.clone();
        let clock = Arc::clone(&self.clock);
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(
                async move { write_result(conn, &intent, &tx_lease, finish, clock.as_ref()).await },
            )
        })
        .await;
        match result {
            Ok(Some(c)) => JobOutcome::FailedInTx(LeaseOutcome::Applied, c),
            Ok(None) => JobOutcome::Completed(LeaseOutcome::Applied),
            Err(AuditedTxError::Work(Work::LeaseLost)) => {
                JobOutcome::Completed(LeaseOutcome::LeaseLost)
            }
            Err(_) => JobOutcome::Retry(code("result_write")),
        }
    }
}

/// Penolakan `origin_state` atas niat kedaluwarsa untuk akun yang sudah aktif bukan penyalahgunaan: login pertama
/// selesai sesudah niat dicatat (balapan yang wajar), jadi tidak memicu peringatan keamanan.
fn account_already_active(i: &Intent, r: Refusal) -> bool {
    r == Refusal::OriginState
        && i.purpose == IntentPurpose::RegistrationExpiry
        && i.account_status == "active"
}

/// Job ditolak tanpa menyentuh niat (review keamanan B5a L-B): security log memuat ID niat bila sudah terbaca dan
/// penanda `security_relevant` menurut alasan.
fn refuse_job(intent: Option<Uuid>, r: Refusal) -> JobOutcome {
    let security_relevant = r.is_security_relevant();
    match intent {
        Some(id) => tracing::warn!(
            intent_id = %id,
            reason_code = r.code(),
            security_relevant,
            "idp_job_refused"
        ),
        None => tracing::warn!(reason_code = r.code(), security_relevant, "idp_job_refused"),
    }
    JobOutcome::Fail(code(r.code()))
}

fn validate(row: IntentRow, kind: IdpJobKind) -> Result<Intent, (Option<Box<Intent>>, Refusal)> {
    let realm: Option<IdpRealm> = row.realm.parse().ok();
    let purpose = IntentPurpose::parse(&row.purpose);
    let correlation = CorrelationId::parse(&row.correlation_id.hyphenated().to_string()).ok();
    let (Some(realm), Some(purpose), Some(correlation)) = (realm, purpose, correlation) else {
        return Err((None, Refusal::InvalidIntent));
    };
    // Lapis kedua di belakang FK komposit (account_id, idp_realm): realm Keycloak yang dipanggil selalu realm akun.
    let realm_matches = row.account_realm == row.realm;
    let intent = Intent {
        id: row.id,
        account_id: row.account_id,
        realm,
        kind,
        purpose,
        origin: row.origin_intent_id,
        correlation,
        account_status: row.account_status,
        account_deleted: row.account_deleted,
        idp_subject: row.idp_subject,
    };
    if !realm_matches
        || !valid_combination(kind, purpose, realm)
        || kind.needs_origin(purpose) != intent.origin.is_some()
    {
        return Err((Some(Box::new(intent)), Refusal::InvalidIntent));
    }
    Ok(intent)
}

/// Job pemberitahuan sesudah reset faktor pasien (US-207 AC5). Konfirmasi tidak ditemukan = tidak ada pemberitahuan
/// (tidak dapat terjadi: prasyarat reset sudah membaca konfirmasi yang sama); ditandai untuk rekonsiliasi.
async fn enqueue_factor_reset_notice(
    conn: &mut PgConnection,
    i: &Intent,
    clock: &dyn Clock,
) -> Result<(), Work> {
    let Some(confirmation_id) = factor_reset_repo::confirmation_for_intent(conn, i.id)
        .await
        .map_err(|_| Work::Db)?
    else {
        tracing::warn!(intent_id = %i.id, "idp_factor_reset_notice_confirmation_missing");
        return Ok(());
    };
    let bad = |_| Work::Db;
    let job = NewJob::new(
        JobType::new(JOB_FACTOR_RESET_NOTICE).map_err(bad)?,
        JobPayload::new()
            .with_id("confirmation_id", confirmation_id)
            .map_err(bad)?,
        clock.now(),
        MaxAttempts::new(6).map_err(bad)?,
    );
    platform_jobs::enqueue(&mut *conn, &job)
        .await
        .map_err(|_| Work::Db)?;
    Ok(())
}

fn audit_code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Audit)
}

/// E-11 pencabutan sub-peran undangan admin yang ditinggalkan worker (US-208 TD-653): aktor sistem, alasan
/// `admin_invitation_abandoned` (di `rs_admin_role`), sub-peran sebagai kode; tanpa email, nama, atau NIK.
fn admin_role_released_event(i: &Intent, role: &str) -> Result<AuditEvent, Work> {
    let ctx = AuditContext::new(i.correlation, Source::component(SourceComponent::Worker));
    Ok(AuditEvent::new(
        EventCode::E11,
        audit_code("sub_role_revoked")?,
        Actor::system(),
        ObjectRef::with_uuid(&IDP_ACCOUNT_POLICY, i.account_id),
    )
    .outcome(Outcome::success())
    .context(&ctx)
    .change(FieldChange::new(
        "idp_intent_id",
        None,
        Some(Value::Uuid(i.id)),
    ))
    .change(FieldChange::new(
        "sub_role",
        Some(Value::Code(audit_code(role)?)),
        None,
    ))
    .change(FieldChange::changed("delete_reason")))
}

fn base_event(
    i: &Intent,
    tenant: Option<Uuid>,
    action: &str,
    outcome: Outcome,
) -> Result<AuditEvent, Work> {
    // Reset faktor dan email daftar ulang yang berhasil = perubahan faktor autentikasi (E-04, KEPUTUSAN-1196);
    // penolakan dan hasil job lain = E-10.
    let event_code = match (i.kind, matches!(outcome, Outcome::Success(_))) {
        (
            IdpJobKind::ResetWaFactor | IdpJobKind::SendWaReenroll | IdpJobKind::UpdateEmail,
            true,
        ) => EventCode::E04,
        _ => EventCode::E10,
    };
    let ctx = AuditContext::new(i.correlation, Source::component(SourceComponent::Worker));
    let event = AuditEvent::new(
        event_code,
        audit_code(action)?,
        Actor::system(),
        ObjectRef::with_uuid(&IDP_ACCOUNT_POLICY, i.account_id),
    )
    .outcome(outcome)
    .context(&ctx)
    .change(FieldChange::new(
        "idp_intent_id",
        None,
        Some(Value::Uuid(i.id)),
    ))
    .change(FieldChange::new(
        "idp_operation",
        None,
        Some(Value::Code(audit_code(i.kind.operation())?)),
    ));
    Ok(match tenant {
        Some(t) => event.tenant(t),
        None => event,
    })
}

/// Perusahaan tenant event hasil job atas akun HR realm `korporat` (F1-T109, KEPUTUSAN-381); realm lain tanpa
/// tenant.
async fn intent_tenant(conn: &mut PgConnection, i: &Intent) -> Result<Option<Uuid>, Work> {
    if i.realm != IdpRealm::Korporat {
        return Ok(None);
    }
    corporate::hr_account_tenant(conn, i.account_id)
        .await
        .map_err(|_| Work::Db)
}

fn status_value(s: &str) -> Result<Value, Work> {
    Ok(Value::Code(audit_code(s)?))
}

async fn transition(
    conn: &mut PgConnection,
    i: &Intent,
    to: IntentStatus,
    reason: Option<&'static str>,
) -> Result<(), Work> {
    let mut store = IntentStatusStore {
        conn,
        intent_id: i.id,
        details: IntentEventDetails {
            event_id: new_id(),
            reason_code: reason,
            actor_type: "system",
            actor_account_id: None,
            correlation_id: i.correlation.as_uuid(),
        },
    };
    status_flow::transition(&mut store, &IntentRules, to)
        .await
        .map_err(|_| Work::Db)?;
    Ok(())
}

/// Isi transaksi hasil. `Ok(Some(code))` = job ditandai `failed` dengan kode itu.
async fn write_result(
    conn: &mut PgConnection,
    i: &Intent,
    lease: &Lease,
    finish: Finish,
    clock: &dyn Clock,
) -> Result<(Option<ErrorCode>, Vec<AuditEvent>), Work> {
    let mut finish = finish;
    // Adopsi hanya bila akun masih menunggu penyediaan (dikunci baris; keadaan bisa berubah sejak dibaca).
    if let Finish::Succeeded {
        adopt: Some(subject),
        ..
    } = &finish
    {
        let adopted = idp_repo::adopt_subject(conn, i.account_id, subject, clock.now()).await?;
        if !adopted {
            if i.kind == IdpJobKind::CreateUser {
                finish = Finish::Rejected(Refusal::AccountState);
            } else {
                // Rekonsiliasi: akun sudah tidak menunggu; tidak ada yang diadopsi.
                finish = Finish::Succeeded {
                    adopt: None,
                    found: Some(true),
                };
            }
        }
    }
    // CR-048 B48-T5 (KEPUTUSAN-1353): niat `create_user` berakhir (berhasil, ditolak, atau gagal) = baris penyangga
    // nomor tidak diperlukan lagi; dihapus di transaksi hasil yang sama. Nomor sudah ada di atribut Keycloak atau
    // pengguna tidak dibuat.
    if i.kind == IdpJobKind::CreateUser {
        idp_repo::delete_phone_pending(conn, i.id).await?;
    }
    let tenant = intent_tenant(conn, i).await?;
    let mut events = Vec::new();
    let rejected = matches!(finish, Finish::Rejected(_));
    let failed = match finish {
        Finish::Succeeded { adopt, found } => {
            transition(conn, i, IntentStatus::Succeeded, None).await?;
            let mut e = base_event(
                i,
                tenant,
                success_action(i.kind, i.purpose),
                Outcome::success(),
            )?;
            if adopt.is_some() {
                e = e
                    .change(FieldChange::new(
                        "status",
                        Some(status_value("pending_provisioning")?),
                        Some(status_value("pending_activation")?),
                    ))
                    .change(FieldChange::changed("idp_subject"));
                if matches!(
                    i.purpose,
                    IntentPurpose::HrSelfRegistration
                        | IntentPurpose::HrInvitation
                        | IntentPurpose::PatientSelfRegistration
                        | IntentPurpose::AdminInvitation
                        | IntentPurpose::HealthWorkerSelfRegistration
                ) {
                    record_intent(
                        conn,
                        &IntentRequest {
                            account_id: i.account_id,
                            realm: i.realm,
                            kind: IdpJobKind::SendActivation,
                            purpose: i.purpose,
                            origin_intent_id: Some(origin_of(i)),
                            actor: IntentActor::SYSTEM,
                            correlation_id: i.correlation,
                        },
                        clock,
                    )
                    .await?;
                }
            }
            // Kedaluwarsa: pengguna Keycloak sudah tiada (atau memang tidak ada), baru sekarang akun, pasien, dan
            // penerima layanannya dihapus lunak, di transaksi yang sama dengan hasil ini.
            if i.kind == IdpJobKind::DeleteOrphan && i.purpose == IntentPurpose::RegistrationExpiry
            {
                let gone = finalize_expired(conn, i.account_id, clock.now())
                    .await
                    .map_err(|e| match e {
                        FinalizeError::Db => Work::Db,
                        FinalizeError::Audit => Work::Audit,
                    })?;
                if gone.is_empty() && found == Some(true) {
                    // Jendela antara "belum ada OTP" dan DELETE: pengguna Keycloak sudah terhapus, tetapi akun
                    // aplikasi sudah tidak menunggu (mis. diaktivasi pembaca event login pada saat itu), sehingga
                    // tidak ada yang dihapus lunak. Tanpa data pribadi; ditandai di audit dan log untuk rekonsiliasi.
                    tracing::warn!(
                        intent_id = %i.id,
                        account_id = %i.account_id,
                        "idp_expiry_keycloak_user_deleted_account_not_pending"
                    );
                    e = e.change(FieldChange::changed("expiry_account_unchanged"));
                }
                events.extend(gone);
            }
            // Batal undangan admin (US-208 TD-653): pengguna Keycloak sudah tiada (atau memang tidak ada), baru sekarang
            // akun undangan dihapus lunak (email bebas lagi), di transaksi yang sama dengan hasil ini.
            if i.kind == IdpJobKind::DeleteOrphan
                && i.purpose == IntentPurpose::AdminInvitationCancellation
            {
                if admin_repo::finalize_cancelled_invitation(conn, i.account_id, clock.now())
                    .await
                    .map_err(|_| Work::Db)?
                {
                    e = e.change(FieldChange::changed("delete_reason"));
                } else {
                    // Tidak dapat terjadi selama hanya pembatalan yang mencatat niat ini (akun dikunci dan diperiksa
                    // sebelum pengguna Keycloak dihapus); ditandai untuk rekonsiliasi, tanpa data pribadi.
                    tracing::warn!(
                        intent_id = %i.id,
                        account_id = %i.account_id,
                        "idp_invitation_cancel_account_not_cancelled"
                    );
                    e = e.change(FieldChange::changed("cancel_account_unchanged"));
                }
            }
            e = match i.kind {
                IdpJobKind::SendActivation => e.change(FieldChange::changed("activation_email")),
                IdpJobKind::DisableUser => e
                    .change(FieldChange::new(
                        "idp_enabled",
                        None,
                        Some(Value::Bool(false)),
                    ))
                    .change(FieldChange::changed("idp_sessions")),
                IdpJobKind::EnableUser => e.change(FieldChange::new(
                    "idp_enabled",
                    None,
                    Some(Value::Bool(true)),
                )),
                IdpJobKind::LogoutUser => e.change(FieldChange::changed("idp_sessions")),
                IdpJobKind::DeleteOrphan => e
                    .change(FieldChange::new(
                        "idp_user_found",
                        None,
                        Some(Value::Bool(found.unwrap_or(false))),
                    ))
                    .change(FieldChange::changed("idp_user")),
                IdpJobKind::Reconcile => e.change(FieldChange::new(
                    "idp_user_found",
                    None,
                    Some(Value::Bool(found.unwrap_or(false))),
                )),
                // E-04 `wa_factor_reset` (rancangan A32-T14 §3.2, KEPUTUSAN-1196, TD-279 butir 3): nama field saja.
                IdpJobKind::ResetWaFactor => e
                    .change(FieldChange::changed(WA_PHONE_AUDIT_FIELD))
                    .change(FieldChange::changed("backup_codes"))
                    .change(FieldChange::changed("idp_sessions"))
                    .change(FieldChange::changed(RESET_PENDING_AUDIT_FIELD)),
                IdpJobKind::SendWaReenroll => e.change(FieldChange::changed("reenroll_email")),
                IdpJobKind::EndOtherSessions | IdpJobKind::EndSession => {
                    e.change(FieldChange::changed("idp_sessions"))
                }
                IdpJobKind::ListSessions => e.change(FieldChange::changed("session_list")),
                IdpJobKind::CreateUser | IdpJobKind::UpdateEmail | IdpJobKind::SyncWaPhone => e,
            };
            if i.kind == IdpJobKind::ResetWaFactor {
                // Niat `send_wa_reenroll` (asal = niat ini) beserta jobnya di transaksi hasil yang sama (§3.2 "Hasil").
                // Sudah ada = tidak disisipkan ulang (ON CONFLICT, TD-264 C-1).
                record_reenroll_intent(
                    conn,
                    &IntentRequest {
                        account_id: i.account_id,
                        realm: i.realm,
                        kind: IdpJobKind::SendWaReenroll,
                        purpose: i.purpose,
                        origin_intent_id: Some(i.id),
                        actor: IntentActor::SYSTEM,
                        correlation_id: i.correlation,
                    },
                    clock,
                )
                .await?;
                // US-207 AC5: reset faktor pasien berlaku = email pemberitahuan dengan kontak Layanan Pelanggan ke email
                // akun, di transaksi hasil yang sama (muatan: ID konfirmasi saja).
                if i.purpose == IntentPurpose::PatientFactorReset {
                    enqueue_factor_reset_notice(conn, i, clock).await?;
                }
            }
            events.push(e);
            None
        }
        Finish::EmailUpdated(u) => {
            email_change_result(
                conn,
                i,
                tenant,
                u.confirmation_id,
                Some(&u.new_email),
                clock,
                &mut events,
            )
            .await?
        }
        Finish::SessionsListed {
            request_id,
            sessions,
        } => {
            transition(conn, i, IntentStatus::Succeeded, None).await?;
            session_repo::insert_entries(conn, request_id, &sessions).await?;
            events.push(
                base_event(
                    i,
                    tenant,
                    success_action(i.kind, i.purpose),
                    Outcome::success(),
                )?
                .change(FieldChange::changed("session_list")),
            );
            None
        }
        Finish::WaPhoneRead(phone) => {
            transition(conn, i, IntentStatus::Succeeded, None).await?;
            let ctx = AuditContext::new(i.correlation, Source::component(SourceComponent::Worker));
            let synced = profile::sync_owner_phone_in_tx(conn, i.account_id, &phone, &ctx)
                .await
                .map_err(|_| Work::Db)?;
            // Event hasil job: nama field nomor saja, ditandai hanya bila profil benar-benar berubah (ADR-005).
            let mut e = base_event(
                i,
                tenant,
                success_action(i.kind, i.purpose),
                Outcome::success(),
            )?;
            if synced.is_some() {
                e = e.change(FieldChange::changed(WA_PHONE_AUDIT_FIELD));
            }
            events.push(e);
            events.extend(synced);
            None
        }
        Finish::EmailDiverged(confirmation_id) => {
            email_change_result(conn, i, tenant, confirmation_id, None, clock, &mut events).await?
        }
        Finish::LoggedIn => {
            let reason = Refusal::AlreadyLoggedIn.code();
            transition(conn, i, IntentStatus::Rejected, Some(reason)).await?;
            events.push(base_event(
                i,
                tenant,
                failure_action(i.kind, i.purpose),
                Outcome::failure(audit_code(reason)?),
            )?);
            let ctx = AuditContext::new(i.correlation, Source::component(SourceComponent::Worker));
            match registration::activate_on_first_login(
                conn,
                i.account_id,
                Actor::system(),
                &ctx,
                clock.now(),
            )
            .await
            {
                Ok(Some(ev)) => events.push(ev),
                Ok(None) => {}
                Err(_) => return Err(Work::Db),
            }
            None
        }
        Finish::Rejected(r) | Finish::Failed(r) => {
            let to = if rejected {
                IntentStatus::Rejected
            } else {
                IntentStatus::Failed
            };
            transition(conn, i, to, Some(r.code())).await?;
            let mut e = base_event(
                i,
                tenant,
                failure_action(i.kind, i.purpose),
                Outcome::failure(audit_code(r.code())?),
            )?;
            let mut extra: Vec<AuditEvent> = Vec::new();
            if i.kind == IdpJobKind::CreateUser {
                // US-208 TD-653: undangan admin yang ditinggalkan melepas sub-peran dan NIK stafnya. Kunci tabel
                // `rs_admin_role` diambil SEBELUM baris akun dikunci, urutan yang sama dengan semua use case akun admin
                // (termasuk batal undangan), supaya keduanya tidak saling mengunci.
                if i.realm == IdpRealm::Admin {
                    admin_repo::lock_admin_roles(conn)
                        .await
                        .map_err(|_| Work::Db)?;
                }
                // ADR-030 butir 5: akun tidak pernah tertinggal `pending_provisioning`; email bebas lagi.
                if idp_repo::abandon_pending_account(conn, i.account_id, PROVISIONING_FAILED_REASON)
                    .await?
                {
                    e = e.change(FieldChange::changed("delete_reason"));
                    if i.realm == IdpRealm::Admin {
                        let (roles, nik) = admin_repo::release_abandoned_invitation(
                            conn,
                            i.account_id,
                            clock.now(),
                        )
                        .await
                        .map_err(|_| Work::Db)?;
                        if nik {
                            e = e.change(FieldChange::changed("staff_nik"));
                        }
                        for role in roles {
                            extra.push(admin_role_released_event(i, &role)?);
                        }
                    }
                    if i.realm == IdpRealm::Nakes {
                        // US-202 B1: profil tenaga kesehatan dan nomor izinnya yang dibuat saat pendaftaran ikut
                        // dihapus lunak; event merujuk profil itu (ADR-005).
                        let gone = practitioner::abandon_health_worker_of_account(
                            conn,
                            i.account_id,
                            PROVISIONING_FAILED_REASON,
                        )
                        .await
                        .map_err(|_| Work::Db)?;
                        if let Some(id) = gone {
                            e = e.change(FieldChange::new(
                                "health_worker_id",
                                None,
                                Some(Value::Uuid(id)),
                            ));
                        }
                    }
                    if i.realm == IdpRealm::Pasien {
                        // Pasien dan penerima layanan pemilik yang dibuat saat pendaftaran ikut dihapus lunak.
                        let gone = profile::abandon_patient_of_account(
                            conn,
                            i.account_id,
                            PROVISIONING_FAILED_REASON,
                        )
                        .await
                        .map_err(|_| Work::Db)?;
                        // ADR-005: event merujuk pasien dan penerima layanan yang ikut dihapus lunak.
                        if let Some(id) = gone.patient_id {
                            e = e.change(FieldChange::new(
                                "patient_id",
                                None,
                                Some(Value::Uuid(id)),
                            ));
                        }
                        // Perubahan dengan nama sama tidak boleh ganda: penerima layanan pertama pada event
                        // utama, sisanya masing-masing satu event tambahan, sehingga SEMUA ID tercatat.
                        let mut ids = gone.care_recipient_ids.iter();
                        if let Some(id) = ids.next() {
                            e = e.change(FieldChange::new(
                                "care_recipient_id",
                                None,
                                Some(Value::Uuid(*id)),
                            ));
                        }
                        for id in ids {
                            extra.push(
                                base_event(
                                    i,
                                    tenant,
                                    failure_action(i.kind, i.purpose),
                                    Outcome::failure(audit_code(r.code())?),
                                )?
                                .change(FieldChange::new(
                                    "care_recipient_id",
                                    None,
                                    Some(Value::Uuid(*id)),
                                )),
                            );
                        }
                    }
                }
                if r != Refusal::EmailTaken {
                    record_intent(
                        conn,
                        &IntentRequest {
                            account_id: i.account_id,
                            realm: i.realm,
                            kind: IdpJobKind::DeleteOrphan,
                            purpose: IntentPurpose::ProvisioningCompensation,
                            origin_intent_id: Some(i.id),
                            actor: IntentActor::SYSTEM,
                            correlation_id: i.correlation,
                        },
                        clock,
                    )
                    .await?;
                }
            }
            events.push(e);
            events.extend(extra);
            Some(code(r.code()))
        }
    };
    let outcome = match &failed {
        None => complete(&mut *conn, lease, clock).await?,
        Some(c) => fail(&mut *conn, lease, c, clock).await?,
    };
    if outcome == LeaseOutcome::LeaseLost {
        return Err(Work::LeaseLost);
    }
    Ok((failed, events))
}

/// Satu putaran penyapu retensi ubah email (review DBA US-105 B1 b): paling banyak [`EMAIL_CHANGE_SWEEP_BATCH`]
/// pengajuan yang lebih tua dari [`EMAIL_CHANGE_RETENTION`] menurut `clock` (beserta token, pemberitahuan, dan
/// konfirmasinya; yang niatnya masih `pending` dilewati). Jumlah pengajuan terhapus. Baris pemberitahuan yang
/// jobnya selesai dihapus pekerja email ([`super::notice`]).
pub async fn sweep_email_change_once(
    pool: &PgPool,
    clock: &dyn Clock,
) -> Result<u64, &'static str> {
    let cutoff = clock.now() - EMAIL_CHANGE_RETENTION;
    email_change_repo::sweep_email_change(pool, cutoff, EMAIL_CHANGE_SWEEP_BATCH)
        .await
        .map_err(|_| "database")
}

/// Hasil ubah email di transaksi hasil (review keamanan US-105 BLOKIR-1 a, c, d). Baris akun dikunci lebih dulu,
/// sehingga hasil niat `update_email` yang bertumpuk untuk akun yang sama berurutan. `new_email` = email Keycloak sudah
/// alamat baru; `None` = berubah ke alamat di luar rencana. Email lama (salinan akun sebelum hasil ini) SELALU diberi
/// tahu bila Keycloak berganti, apa pun hasil penggantian salinannya:
/// - pengajuan masih terakhir dan salinan berhasil diganti = berhasil (E-04), ditambah niat `end_other_sessions`;
/// - pengajuan sudah digantikan, atau Keycloak berubah ke alamat lain = gagal `email_change_lost_update`;
/// - alamat sudah tercatat pada akun pasien hidup lain (diperiksa eksplisit; `app.account` tanpa indeks unik email)
///   atau akun tidak hidup = gagal `email_change_account_conflict`.
///
/// Kegagalan di sini adalah hasil rekonsiliasi (niat `failed` dengan kode alasannya), bukan percobaan ulang.
async fn email_change_result(
    conn: &mut PgConnection,
    i: &Intent,
    tenant: Option<Uuid>,
    confirmation_id: Uuid,
    new_email: Option<&str>,
    clock: &dyn Clock,
    events: &mut Vec<AuditEvent>,
) -> Result<Option<ErrorCode>, Work> {
    let previous = email_change_repo::lock_account_email(conn, i.account_id)
        .await?
        .and_then(|e| normalize_email(&e));
    let latest = email_change_repo::confirmation_is_latest(conn, confirmation_id).await?;
    let outcome = match (new_email, previous.is_some(), latest) {
        (Some(_), false, _) => Err(Refusal::EmailChangeAccountConflict),
        (Some(_), true, false) | (None, _, _) => Err(Refusal::EmailChangeLostUpdate),
        (Some(email), true, true) => {
            match email_change_repo::set_account_email(conn, i.account_id, email).await? {
                email_change_repo::AccountEmailSet::Set => Ok(()),
                email_change_repo::AccountEmailSet::NotLive
                | email_change_repo::AccountEmailSet::Taken => {
                    Err(Refusal::EmailChangeAccountConflict)
                }
            }
        }
    };
    let notify = previous.filter(|p| Some(p.as_str()) != new_email);
    if let Some(p) = &notify {
        email_change_repo::insert_notice(conn, new_id(), confirmation_id, p).await?;
        let bad = |_| Work::Db;
        let job = NewJob::new(
            JobType::new(JOB_EMAIL_CHANGED_NOTICE).map_err(bad)?,
            JobPayload::new()
                .with_id("confirmation_id", confirmation_id)
                .map_err(bad)?,
            clock.now(),
            MaxAttempts::new(EMAIL_CHANGED_NOTICE_ATTEMPTS).map_err(bad)?,
        );
        platform_jobs::enqueue(&mut *conn, &job).await?;
    }
    match outcome {
        Ok(()) => {
            transition(conn, i, IntentStatus::Succeeded, None).await?;
            record_intent(
                conn,
                &IntentRequest {
                    account_id: i.account_id,
                    realm: i.realm,
                    kind: IdpJobKind::EndOtherSessions,
                    purpose: IntentPurpose::EmailChange,
                    origin_intent_id: Some(i.id),
                    actor: IntentActor::SYSTEM,
                    correlation_id: i.correlation,
                },
                clock,
            )
            .await?;
            events.push(
                base_event(
                    i,
                    tenant,
                    success_action(i.kind, i.purpose),
                    Outcome::success(),
                )?
                .change(FieldChange::changed("account_email")),
            );
            Ok(None)
        }
        Err(r) => {
            tracing::warn!(
                intent_id = %i.id,
                account_id = %i.account_id,
                reason_code = r.code(),
                previous_notified = notify.is_some(),
                security_relevant = true,
                "idp_email_change_needs_reconciliation"
            );
            transition(conn, i, IntentStatus::Failed, Some(r.code())).await?;
            events.push(base_event(
                i,
                tenant,
                failure_action(i.kind, i.purpose),
                Outcome::failure(audit_code(r.code())?),
            )?);
            Ok(Some(code(r.code())))
        }
    }
}

/// Niat `create_user` pembuat pengguna: niat ini sendiri (create) atau asalnya (rekonsiliasi).
fn origin_of(i: &Intent) -> Uuid {
    i.origin.unwrap_or(i.id)
}

fn success_action(kind: IdpJobKind, purpose: IntentPurpose) -> &'static str {
    match kind {
        IdpJobKind::CreateUser => "idp_user_provisioned",
        IdpJobKind::SendActivation => "idp_activation_email_sent",
        IdpJobKind::DisableUser => "idp_user_disabled",
        IdpJobKind::LogoutUser => "idp_sessions_ended",
        IdpJobKind::DeleteOrphan => "idp_orphan_deleted",
        IdpJobKind::Reconcile => "idp_user_reconciled",
        IdpJobKind::ResetWaFactor => "wa_factor_reset",
        IdpJobKind::SendWaReenroll => "wa_reenroll_email_sent",
        IdpJobKind::UpdateEmail => "email_changed",
        IdpJobKind::EndOtherSessions if purpose == IntentPurpose::UserRequest => {
            "other_sessions_ended"
        }
        IdpJobKind::EndOtherSessions => "email_change_sessions_ended",
        IdpJobKind::ListSessions => "session_list_built",
        IdpJobKind::EndSession => "session_ended",
        IdpJobKind::EnableUser => "idp_user_enabled",
        IdpJobKind::SyncWaPhone => "wa_phone_synced",
    }
}

fn failure_action(kind: IdpJobKind, purpose: IntentPurpose) -> &'static str {
    match kind {
        IdpJobKind::CreateUser => "idp_user_provisioning_failed",
        IdpJobKind::SendActivation => "idp_activation_email_refused",
        IdpJobKind::DisableUser => "idp_user_disable_failed",
        IdpJobKind::LogoutUser => "idp_sessions_end_failed",
        IdpJobKind::DeleteOrphan => "idp_orphan_delete_refused",
        IdpJobKind::Reconcile => "idp_user_reconcile_failed",
        IdpJobKind::ResetWaFactor => "wa_factor_reset_refused",
        IdpJobKind::SendWaReenroll => "wa_reenroll_email_refused",
        IdpJobKind::UpdateEmail => "email_change_refused",
        IdpJobKind::EndOtherSessions if purpose == IntentPurpose::UserRequest => {
            "other_sessions_end_failed"
        }
        IdpJobKind::EndOtherSessions => "email_change_sessions_end_failed",
        IdpJobKind::ListSessions => "session_list_failed",
        IdpJobKind::EndSession => "session_end_refused",
        IdpJobKind::EnableUser => "idp_user_enable_failed",
        IdpJobKind::SyncWaPhone => "wa_phone_sync_refused",
    }
}

/// Perulangan proses `worker`: satu putaran tiap `poll_interval`; galat putaran dicatat lalu dicoba lagi.
pub async fn run_idp_worker(worker: IdpWorker, poll_interval: Duration) {
    loop {
        match worker.round().await {
            Ok(r) if r.claimed > 0 => {
                tracing::info!(
                    claimed = r.claimed,
                    succeeded = r.succeeded,
                    requeued = r.requeued,
                    failed = r.failed,
                    lease_lost = r.lease_lost,
                    "idp_worker_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "idp_worker_round_failed"),
        }
        tokio::time::sleep(poll_interval).await;
    }
}

// TD-1964 (review DBA p16, US-110 bagian Back Office): niat sesi realm `admin` dan worker IdP versi lama.
//
// Realm adalah kolom eksplisit niat (`idp_realm`, diikat FK komposit ke realm akun) dan [`validate`] memeriksanya
// terhadap [`valid_combination`] versi worker itu SEBELUM panggilan Keycloak apa pun. Kombinasi yang tidak dikenal versi
// worker = `Err((Some(niat), InvalidIntent))`, yang di [`IdpWorker::handle`] menjadi `Finish::Rejected` (niat `rejected`
// terminal di transaksi hasil, job tidak dicoba ulang, log `idp_intent_refused` dengan `reason_code`). Worker sebelum
// migrasi 20261225430000 (commit 8c56d501^) hanya mengizinkan `user_request` di realm `pasien`, jadi niat sesi realm
// `admin` ditolak terminal di sana: tidak pernah dijalankan di realm lain dan tidak dicoba ulang tanpa akhir.
#[cfg(test)]
mod realm_gate_tests {
    use super::{
        IdpJobKind, IdpRealm, IntentPurpose, IntentRow, Refusal, valid_combination, validate,
    };
    use foundation::new_id;

    const REALMS: [IdpRealm; 4] = [
        IdpRealm::Pasien,
        IdpRealm::Nakes,
        IdpRealm::Admin,
        IdpRealm::Korporat,
    ];
    const SESSION_KINDS: [IdpJobKind; 3] = [
        IdpJobKind::EndOtherSessions,
        IdpJobKind::ListSessions,
        IdpJobKind::EndSession,
    ];

    fn row(kind: IdpJobKind, realm: &str, account_realm: &str) -> IntentRow {
        IntentRow {
            id: new_id(),
            account_id: new_id(),
            realm: realm.to_string(),
            operation: kind.operation().to_string(),
            purpose: IntentPurpose::UserRequest.as_str().to_string(),
            origin_intent_id: None,
            correlation_id: new_id(),
            status: Some("pending".to_string()),
            account_status: "active".to_string(),
            account_realm: account_realm.to_string(),
            account_deleted: false,
            idp_subject: Some("kc-uji".to_string()),
        }
    }

    /// Salinan `valid_combination` worker sebelum migrasi 20261229200000 (tip 94454844, `idp_domain.rs`): belum ada
    /// `sync_wa_phone`/`wa_phone_sync`; `user_request` di realm `pasien` dan `admin` (migrasi 20261225430000).
    fn previous_worker(kind: IdpJobKind, purpose: IntentPurpose, realm: IdpRealm) -> bool {
        use IdpJobKind as K;
        use IntentPurpose as P;
        let pair = match kind {
            K::CreateUser | K::SendActivation => matches!(
                purpose,
                P::HrSelfRegistration
                    | P::HrInvitation
                    | P::PatientSelfRegistration
                    | P::AdminInvitation
                    | P::HealthWorkerSelfRegistration
            ),
            K::DisableUser => purpose == P::AccountDeactivation,
            K::EnableUser => purpose == P::AccountReactivation,
            K::LogoutUser => purpose == P::SessionRevocation,
            K::DeleteOrphan => matches!(
                purpose,
                P::ProvisioningCompensation
                    | P::RegistrationExpiry
                    | P::AdminInvitationCancellation
            ),
            K::Reconcile => purpose == P::Reconciliation,
            K::ResetWaFactor | K::SendWaReenroll => {
                matches!(purpose, P::HrAccessRecovery | P::PatientFactorReset)
            }
            K::UpdateEmail => purpose == P::EmailChange,
            K::EndOtherSessions => matches!(purpose, P::EmailChange | P::UserRequest),
            K::ListSessions | K::EndSession => purpose == P::UserRequest,
            K::SyncWaPhone => false,
        };
        let hr = matches!(
            purpose,
            P::HrSelfRegistration | P::HrInvitation | P::HrAccessRecovery
        );
        let patient = matches!(
            purpose,
            P::PatientSelfRegistration
                | P::RegistrationExpiry
                | P::EmailChange
                | P::PatientFactorReset
        );
        let own_sessions = purpose == P::UserRequest;
        let admin = matches!(purpose, P::AdminInvitation | P::AdminInvitationCancellation);
        let health_worker = purpose == P::HealthWorkerSelfRegistration;
        pair && (!hr || realm == IdpRealm::Korporat)
            && (!patient || realm == IdpRealm::Pasien)
            && (!own_sessions || matches!(realm, IdpRealm::Pasien | IdpRealm::Admin))
            && (!admin || realm == IdpRealm::Admin)
            && (!health_worker || realm == IdpRealm::Nakes)
    }

    // trace: TD-1964, US-110 AC1-AC3 bagian Back Office: niat sesi realm admin dijalankan di realm admin (realm dari
    // baris niat, bukan dari muatan job atau konfigurasi).
    #[test]
    fn admin_session_intent_runs_in_admin_realm_only() {
        for kind in SESSION_KINDS {
            let intent = validate(row(kind, "admin", "admin"), kind)
                .unwrap_or_else(|_| panic!("{kind:?} realm admin ditolak"));
            assert_eq!(intent.realm, IdpRealm::Admin, "{kind:?}");
            assert_eq!(intent.purpose, IntentPurpose::UserRequest, "{kind:?}");
        }
    }

    // trace: TD-1964 (NEGATIF): niat sesi di realm yang tidak dikenal aturan worker ini ditolak sebagai niat (terminal),
    // bukan job yang dicoba ulang, dan alasannya relevan keamanan (tercatat di security log).
    #[test]
    fn session_intent_in_realm_unknown_to_worker_is_rejected_terminally() {
        for kind in SESSION_KINDS {
            for realm in ["korporat", "nakes"] {
                match validate(row(kind, realm, realm), kind) {
                    Err((Some(intent), Refusal::InvalidIntent)) => {
                        assert_eq!(intent.realm.as_str(), realm, "{kind:?}");
                    }
                    other => panic!("{kind:?} {realm}: {:?}", other.map(|i| i.realm)),
                }
            }
        }
        assert!(Refusal::InvalidIntent.is_security_relevant());
    }

    // trace: TD-1964 (NEGATIF): realm niat yang berbeda dari realm akun, atau realm yang tidak dikenal sama sekali,
    // tidak pernah membuat worker memanggil realm lain.
    #[test]
    fn session_intent_realm_must_match_account_and_be_known() {
        for kind in SESSION_KINDS {
            for (realm, account_realm) in [("admin", "pasien"), ("pasien", "admin")] {
                assert!(
                    matches!(
                        validate(row(kind, realm, account_realm), kind),
                        Err((Some(_), Refusal::InvalidIntent))
                    ),
                    "{kind:?} {realm}/{account_realm}"
                );
            }
            for unknown in ["rme", "Admin", ""] {
                assert!(
                    matches!(
                        validate(row(kind, unknown, unknown), kind),
                        Err((None, Refusal::InvalidIntent))
                    ),
                    "{kind:?} {unknown:?}"
                );
            }
        }
    }

    // trace: TD-1964, TD-460: satu-satunya kombinasi yang dapat dibuat sekarang tetapi tidak dikenal worker versi sebelum
    // migrasi 20261229200000 adalah niat `sync_wa_phone` (`wa_phone_sync`, realm `pasien`); job `idp_sync_wa_phone` untuk
    // worker versi itu digagalkan penyapu jenis tak dikenal tanpa panggilan Keycloak. Bila rilis berikutnya menambah
    // kombinasi, test ini merah: perbarui `previous_worker` ke aturan versi sebelumnya dan ikuti urutan deploy "worker
    // IdP lebih dulu" di docs/05-stack.md (checklist deploy).
    #[test]
    fn only_wa_phone_sync_intents_are_new_since_previous_worker() {
        let mut new_combinations = Vec::new();
        for kind in IdpJobKind::ALL {
            for purpose in IntentPurpose::ALL {
                for realm in REALMS {
                    let now = valid_combination(kind, purpose, realm);
                    let before = previous_worker(kind, purpose, realm);
                    assert!(!before || now, "{kind:?} {purpose:?} {realm:?} dicabut");
                    if now && !before {
                        new_combinations.push((kind, purpose, realm));
                    }
                }
            }
        }
        assert_eq!(
            new_combinations,
            vec![(
                IdpJobKind::SyncWaPhone,
                IntentPurpose::WaPhoneSync,
                IdpRealm::Pasien
            )]
        );
    }
}
