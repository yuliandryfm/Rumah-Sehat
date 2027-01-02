//! Antarmuka publik modul `identity`.
//!
//! F1-T34: pengambil event Keycloak E-01–E-04 ke `audit_outbox` (ADR-011 butir 10) untuk subcommand
//! `rs-backend worker`: konfigurasi bertipe [`KeycloakEventConfig`], klien Admin REST [`KeycloakClient`],
//! satu putaran [`Puller::round`] (dipakai test), dan perulangan proses [`run_puller`].
//!
//! F1-T65 (US-208): [`AdminAccounts`] untuk bootstrap Super Admin pertama (perintah
//! `rs-backend bootstrap-super-admin`, persetujuan orang kedua lewat Control Group OpenBao), pembuatan akun
//! admin beserta undangan aktivasi sekali pakai 24 jam, perubahan sub-peran, dan penonaktifan, semuanya
//! dengan E-10/E-11 lewat `audit::in_audited_tx`.
//!
//! F1-T107 (US-1904 AC2, AC5): [`CorporateHrAccounts`] daftar dan penonaktifan anggota HR perusahaan
//! (invarian HR aktif terakhir, E-10/E-11), dengan antarmuka penyedia realm `korporat`
//! [`CorporateIdentityProvisioner`] yang belum punya implementasi produksi ([`ProvisionerNotConfigured`]).
//!
//! F1-T33: resolver akun dan penjaga sesi yang dicabut untuk perakitan aplikasi dan modul lain:
//! - [`AccountDirectory`]: dipasang ke `authz::Enforcement::new(auth, directory.clone(), directory, denials)`
//!   sebagai resolver akun dan penjaga sesi yang dicabut.
//! - Pencabutan sesi: [`AccountDirectory::record_revocation`] di transaksi use case pemanggil (misalnya
//!   keluar F1-T54, penonaktifan US-207), lalu [`AccountDirectory::publish_revocation`] setelah commit.
//! - Penulis status akun memanggil [`AccountDirectory::refresh_account`] setelah commit.
//! - Aksi berisiko memakai [`AccountDirectory::resolve_fresh`] (tanpa cache, M-13).
//! - Job berkala: [`AccountDirectory::purge_expired_revocations`]; saat start atau setelah isi Valkey
//!   hilang: [`AccountDirectory::rebuild_revocation_cache`] (juga dipicu otomatis di latar belakang).

use foundation::{Sensitive, Uuid};
use observability::{ConfigError, EnvSource};
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::str::FromStr;
use std::time::Duration;

pub use super::admin_domain::{
    ACTIVATION_INVITE_LIFESPAN_SECONDS, AdminRuleViolation, AppDiff, INVITATION_CANCELLED,
    RoleDiff, is_sensitive,
};
pub use super::admin_service::{
    AccountChangeListener, AdminAccounts, AdminActor, AdminIdentityProvider, AdminListRow,
    BootstrapApproval, CancelledInvitation, CreatedAdmin, Deactivated, IdpFailure, IdpFuture,
    IdpNotConfigured, InviteDelivery, InvitedAdmin, KeycloakAdminUsers, NewAdminInput,
    NoAccountCache, StaffNikIndex, staff_nik_index,
};
pub use super::corporate_hr_domain::HrRuleViolation;
pub use super::corporate_hr_invite::{
    HrInviteError, normalize_hr_email, register_hr_invitation, register_hr_self_registration,
};
pub use super::corporate_hr_service::{
    CorporateHrAccounts, CorporateIdentityProvisioner, HrDeactivated, HrIdpFailure, HrIdpFuture,
    HrMemberView, ProvisionerNotConfigured,
};
pub use super::domain::{IdpRealm, Mapped, PULLED_TYPES, map_event, reason_code};
pub use super::error::IdentityError;
pub use super::idp_config::{
    DEFAULT_IDP_WORKER_CLIENT_ID, IDP_WORKER_ALLOWED_REALMS, IDP_WORKER_KV_FIELD, IdpRealms,
    IdpSecretError, IdpWorkerConfig, load_idp_credentials,
};
pub use super::idp_domain::{
    ADMIN_ACTIVATION_ACTIONS, EMAIL_CHANGE_RETENTION, EMAIL_CHANGE_SESSIONS_PER_JOB,
    HR_ACTIVATION_ACTIONS, HR_ACTIVATION_LIFESPAN_SECONDS, INTENT_ATTRIBUTE, IdpJobKind,
    IntentPurpose, IntentStatus, KcUserFacts, PAYLOAD_INTENT_KEY, RECOVERY_CODES_CREDENTIAL,
    Refusal, ResetPending, WA_PHONE_ATTRIBUTE, WA_PHONE_PENDING_ATTRIBUTE,
    WA_RECOVERY_EMAIL_COOL_OFF, WA_REENROLL_ACTIONS, WA_REENROLL_LIFESPAN_SECONDS,
    WA_RESET_PENDING_ATTRIBUTE, wa_recovery_cooling_off,
};
pub use super::idp_repo::RepoError as IntentRepoError;
pub use super::idp_service::{
    IDP_JOB_DEDUPE_PURPOSE, IDP_JOB_MAX_ATTEMPTS, IntentActor, IntentError, IntentRequest,
    PendingAccount, PendingAccountRequest, record_intent, register_pending_account,
};
pub use super::idp_worker::{
    EMAIL_CHANGE_SWEEP_BATCH, IdpWorker, InvalidIdpWorkerConfig, LOG_CONTACT_CHANGE_LOST_UPDATE,
    LOG_CONTACT_CHANGE_PROOF_UNAVAILABLE, LOG_CONTACT_CHANGE_SETTLE_DEFERRED,
    LOG_RESET_LOST_UPDATE, LOG_WA_BUFFER_OPENER_MISSING, LOG_WA_REENROLL_WRITES_UNAVAILABLE,
    LOG_WA_RESET_DAILY_LIMIT, LOG_WA_RESET_SESSIONS_REMAINING, LOG_WA_RESET_WRITES_UNAVAILABLE,
    PHONE_PURGE_BATCH, PROVISIONING_FAILED_REASON, ResetWriteSettings,
    SESSIONS_REMAINING_ALERT_ATTEMPT, idp_job_types, run_idp_worker, sweep_email_change_once,
};
pub use super::idp_worker_client::{
    BruteForceStatus, CreateOutcome, EMAIL_BODY_KEYS, HTTP_SENDS_PER_ADMIN_CALL, IdpAdminCalls,
    IdpUserAdmin, KcCredentialRef, KcUserSnapshot, LEASE_MARGIN_SECS, MAX_ADMIN_CALLS_PER_JOB,
    MAX_IN_JOB_WAIT_SECS, RESET_BODY_KEYS, RESET_DIFF_VOLATILE_KEYS, RESET_FORBIDDEN_ATTRIBUTES,
    RESET_REMOVED_ATTRIBUTES, ResetDrift, check_email_body,
};
pub use super::jobs::{
    LOGOUT_REVOCATION_TTL, MAX_PAGES_PER_ROUND, PAGE_SIZE_RANGE, PULLER_LOCK_CONNECTIONS,
    PULLER_POOL_MAX_CONNECTIONS, PullError, PullOptions, Puller, PullerSettings, RoundReport,
    SAME_MS_LIMIT, pull_realm, run_puller,
};
pub use super::keycloak::{
    ACTIVATION_ACTIONS, InvalidKeycloakAddress, KeycloakAddress, KeycloakClient, KeycloakError,
    RealmCredential,
};
pub use super::phone_pending::{
    DEFAULT_PHONE_TRANSIT_KEY, PHONE_PENDING_TTL, PhoneCryptoError, PhoneFuture, PhoneOpener,
    PhoneSealer, SealedPhone, TransitPhoneCrypto,
};
pub use super::service::{
    AccountDirectory, DEFAULT_ACCOUNT_CACHE_TTL_SECONDS, RecordedRevocation, RevocationReason,
};
// F1-T50/F1-T51: pendaftaran pasien dan kirim ulang verifikasi (tanpa klien Admin REST di api, ADR-030).
pub use super::email::{
    EMAIL_PATTERN, matches_email_pattern, normalize_email as normalize_patient_email,
};
pub use super::email_change::{
    EmailChangeState, JOB_EMAIL_CHANGE_LINK, JOB_EMAIL_CHANGE_PENDING_NOTICE,
    JOB_EMAIL_CHANGED_NOTICE, JOB_EMAIL_TAKEN_NOTICE, PATIENT_APP_CLIENT,
    TOKEN_CHARS as EMAIL_CHANGE_TOKEN_CHARS, email_change_applied_at,
    wa_recovery_blocked_by_email_change,
};
pub use super::error::{EmailChangeError, RegistrationError};
pub use super::notice::{
    CHANGE_LINK_SUBJECT, EMAIL_CHANGE_PENDING_SUBJECT, EMAIL_CHANGED_SUBJECT, EMAIL_TAKEN_SUBJECT,
    EXISTS_BODY, EXISTS_SUBJECT, EmailChangeLinkUrl, EmailChangeNoticeSettings,
    InvalidEmailChangeLinkUrl, JOB_EXISTS_NOTICE, NoticeError, NoticeFuture, NoticeJobSettings,
    NoticeJobs, NoticeSender, ProviderNoticeSender, SupportText, exists_message, mask_email,
    run_notice_jobs, text_message,
};
// US-207 AC5: atur ulang faktor kedua pasien oleh Layanan Pelanggan.
pub use super::notice::{FACTOR_RESET_LINK_SUBJECT, FACTOR_RESET_NOTICE_SUBJECT};
pub use super::patient_factor_reset::{
    FactorResetState, JOB_FACTOR_RESET_LINK, JOB_FACTOR_RESET_NOTICE,
    MAX_REQUESTS_PER_DAY as FACTOR_RESET_MAX_REQUESTS_PER_DAY,
    TOKEN_CHARS as FACTOR_RESET_TOKEN_CHARS,
};
pub use super::quota::{EmailQuota, NoticeKind};
// US-110 (TD-699): batas laju aksi sesi pasien per akun.
pub use super::rate::{
    Decision as PatientRateDecision, DistributedLimiter, RateLimitSettings,
    Scope as PatientRateScope,
};
pub use super::session_list::{SESSION_ACTION_BUDGET, SessionLimits};
// TD-700: pengawas umur entri potret daftar sesi (proses `worker`).
pub use super::session_watch::{
    STALE_ENTRY_ALERT_SECONDS as SESSION_LIST_STALE_ALERT_SECONDS, SessionListAge,
    SessionListWatchFailed, WATCH_INTERVAL as SESSION_LIST_WATCH_INTERVAL, check_session_list_age,
    run_session_list_watch,
};
// A32-T13b: dukungan pemulihan akses HR korporat (fakta akun, niat reset faktor WhatsApp).
pub use super::recovery_support::{
    RecoveryAccount, RecoveryAccountLookupFailed, WA_RESET_JOB_TYPE, WA_RESET_OPERATION,
    WA_RESET_PURPOSE, record_wa_reset_intent, recovery_accounts, wa_reset_handler_available,
};
pub use super::registration::{
    CONSENT_ITEMS_MAX, NewPatientRegistration, PatientRegistrationDeps, PatientRegistrationGuard,
    register_patient, resend_verification,
};
pub use super::registration_expiry::{
    EXPIRED_REASON, ExpirySettings, SweepReport, reader_lag_ok, run_expiry_sweep,
    sweep_if_reader_healthy, sweep_once,
};

/// Galat baca alamat penerima notifikasi (tanpa isi; alamat dan teks pustaka tidak diteruskan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecipientLookupFailed;

/// Galat baca umum data akun (tanpa isi; ID akun dan teks pustaka tidak diteruskan). Dipakai pembacaan akun yang bukan
/// pencarian penerima notifikasi (TD-942), misalnya penyaringan akun tenaga kesehatan aktif untuk pencarian pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AccountLookupFailed;

/// Alamat email pasien `account_id` untuk modul `notification` (US-1001); hanya baca. `None` bila akun tidak ada,
/// bukan pasien, terhapus, dianonimkan, belum/tidak aktif, atau alamatnya bukan bentuk [`normalize_patient_email`]
/// (gagal-tertutup).
pub async fn patient_notification_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::idp_repo::active_patient_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email
        .filter(|e| normalize_patient_email(e).as_deref() == Some(e.as_str()))
        .map(Sensitive::new))
}

/// Alamat email akun pasien `account_id` untuk tampilan profil (US-105, wireframe a03; TD-690); hanya baca, sumber
/// `app.account.email` (salinan yang diperbarui alur ubah email US-105 AC4). `None` bila akun tidak ada, bukan pasien,
/// terhapus, dianonimkan, atau tidak aktif. Berbeda dari [`patient_notification_email`], alamat tidak disaring bentuk
/// normalisasi: yang tampil adalah yang tersimpan. Alamat hanya di [`Sensitive`]; tidak pernah ke log.
pub async fn patient_account_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::idp_repo::active_patient_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email.map(Sensitive::new))
}

/// Alamat email akun HR korporat `account_id` untuk email aplikasi korporat modul `notification` (CR-047 Paket 4,
/// US-1909 AC7, KEPUTUSAN-1290); hanya baca. `None` bila akun tidak ada, bukan HR realm `korporat`, terhapus,
/// dianonimkan, belum/tidak aktif (termasuk `pending_activation`), atau alamatnya bukan bentuk [`normalize_hr_email`]
/// (gagal-tertutup). Keanggotaan dan status perusahaan diperiksa pemanggil lewat `corporate::api`. Sumbernya
/// `app.account.email`, bukan email terikat Keycloak ([`bound_email`], khusus pemberitahuan pemulihan akses,
/// KEPUTUSAN-1025): email ini hanya pemberitahuan tanpa tautan bertoken, isinya dibaca di member area.
pub async fn corporate_hr_notification_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::idp_repo::active_corporate_hr_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email
        .filter(|e| normalize_hr_email(e).as_deref() == Some(e.as_str()))
        .map(Sensitive::new))
}

/// Alamat email admin Ruang Sehat `account_id` untuk email pemberitahuan admin modul `notification` (US-1003 bagian
/// admin, US-208 AC8); hanya baca, dibaca saat kirim. `Some` hanya bila akun itu SAAT INI Super Admin atau Auditor
/// aktif (belum dihapus, tidak dianonimkan) dan alamatnya berbentuk email admin ternormalisasi; selain itu `None`
/// (gagal-tertutup: admin yang dinonaktifkan atau dicabut sub-perannya setelah job dijadwalkan tidak menerima email).
pub async fn admin_notification_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::admin_repo::notice_recipient_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email
        .filter(|e| super::admin_domain::normalize_email(e).as_deref() == Some(e.as_str()))
        .map(Sensitive::new))
}

/// Alamat email akun `account_id` untuk email admin yang hanya ditujukan ke Super Admin (eskalasi klaim refund, US-807
/// AC5, TD-2894); hanya baca, dibaca saat kirim. `Some` hanya bila akun itu SAAT INI Super Admin aktif (belum dihapus,
/// tidak dianonimkan) dan alamatnya berbentuk email admin ternormalisasi; selain itu `None` (gagal-tertutup).
pub async fn super_admin_notification_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::admin_repo::super_admin_notice_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email
        .filter(|e| super::admin_domain::normalize_email(e).as_deref() == Some(e.as_str()))
        .map(Sensitive::new))
}

/// Semua akun Super Admin aktif, urut ID, di transaksi pemanggil (penerima email eskalasi klaim refund, US-807 AC5,
/// TD-2894). Pekerja email memeriksa ulang setiap penerima saat kirim ([`super_admin_notification_email`]).
pub async fn active_super_admin_accounts(
    conn: &mut sqlx::PgConnection,
) -> Result<Vec<Uuid>, RecipientLookupFailed> {
    super::admin_repo::active_super_admin_ids(conn)
        .await
        .map_err(|_| RecipientLookupFailed)
}

/// Nama dan email satu pihak pemberian sub-peran (akun admin Ruang Sehat). Hanya di [`Sensitive`]; tidak ke log.
#[derive(Debug, Clone)]
pub struct GrantPartyFacts {
    /// `account.full_name`.
    pub full_name: Sensitive<String>,
    /// `account.email`.
    pub email: Sensitive<String>,
}

/// Rincian satu pemberian sub-peran sensitif untuk email pemberitahuan admin (US-208 AC8: siapa memberi, kepada
/// siapa, sub-peran apa, kapan).
#[derive(Debug, Clone)]
pub struct SensitiveGrantFacts {
    /// Sub-peran yang diberikan (selalu sensitif menurut [`is_sensitive`]).
    pub sub_role: authz::AdminSubRole,
    /// Waktu pemberian (`rs_admin_role.created_at`).
    pub granted_at: time::OffsetDateTime,
    /// Pemberi; `None` = perintah bootstrap (aktor sistem, US-208 AC4).
    pub granted_by: Option<GrantPartyFacts>,
    /// Penerima sub-peran.
    pub granted_to: GrantPartyFacts,
}

/// Rincian pemberian `grant_id` (`rs_admin_role.id`) untuk modul `notification`; hanya baca, dibaca saat kirim.
/// `None` (gagal-tertutup) bila baris tidak ada, sub-perannya bukan sub-peran sensitif, penerima atau pemberinya tidak
/// dapat dibaca (bukan admin Ruang Sehat, tanpa nama, dianonimkan), atau pemberi tercatat tetapi akunnya tidak dapat
/// dibaca. Pemberian yang sudah dicabut tetap dibaca: pemberitahuan menyangkut pemberian yang sudah terjadi.
pub async fn sensitive_grant_facts(
    pool: &sqlx::PgPool,
    grant_id: Uuid,
) -> Result<Option<SensitiveGrantFacts>, RecipientLookupFailed> {
    let Some(row) = super::admin_repo::grant_row(pool, grant_id)
        .await
        .map_err(|_| RecipientLookupFailed)?
    else {
        return Ok(None);
    };
    let party = |(full_name, email): (String, String)| GrantPartyFacts {
        full_name: Sensitive::new(full_name),
        email: Sensitive::new(email),
    };
    let Some(sub_role) = authz::AdminSubRole::parse(&row.sub_role).filter(|r| is_sensitive(*r))
    else {
        return Ok(None);
    };
    let Some(granted_to) = row.granted_to.map(party) else {
        return Ok(None);
    };
    let granted_by = match (row.granted_by_id, row.granted_by) {
        (None, _) => None,
        (Some(_), Some(p)) => Some(party(p)),
        (Some(_), None) => return Ok(None),
    };
    Ok(Some(SensitiveGrantFacts {
        sub_role,
        granted_at: row.granted_at,
        granted_by,
        granted_to,
    }))
}

/// Dari `account_ids`, akun HR korporat yang aktif (syarat sama dengan [`corporate_hr_notification_email`] tanpa
/// membaca alamat), urut ID; dipakai penjadwal email korporat di transaksi pemanggil.
pub async fn active_corporate_hr_accounts(
    conn: &mut sqlx::PgConnection,
    account_ids: &[Uuid],
) -> Result<Vec<Uuid>, RecipientLookupFailed> {
    super::idp_repo::active_corporate_hr_ids(conn, account_ids)
        .await
        .map_err(|_| RecipientLookupFailed)
}

/// Alamat email tenaga kesehatan `account_id` untuk email notifikasi tenaga kesehatan modul `notification` (US-1003,
/// TD-1003); hanya baca, dibaca saat kirim. `None` bila akun tidak ada, bukan tenaga kesehatan realm `nakes`, terhapus,
/// dianonimkan, belum/tidak aktif, atau alamatnya bukan bentuk [`normalize_patient_email`] (normalisasi yang sama
/// dengan pendaftaran tenaga kesehatan; gagal-tertutup). Alamat hanya di [`Sensitive`]; tidak pernah ke log.
pub async fn health_worker_notification_email(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let email = super::idp_repo::active_health_worker_email(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(email
        .filter(|e| normalize_patient_email(e).as_deref() == Some(e.as_str()))
        .map(Sensitive::new))
}

/// `true` bila `account_id` adalah akun tenaga kesehatan (jenis `health_worker`, realm `nakes`) yang belum terhapus dan
/// tidak dianonimkan, apa pun status aktivasinya; dibaca di transaksi pemanggil. Dipakai modul `notification` sebagai
/// penjaga penerima kejadian tenaga kesehatan (TD-1003): kejadian tenaga kesehatan tidak pernah ditulis ke akun lain.
pub async fn is_health_worker_account(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
) -> Result<bool, AccountLookupFailed> {
    super::idp_repo::health_worker_account_exists(conn, account_id)
        .await
        .map_err(|_| AccountLookupFailed)
}

/// TD-1584: mengunci akun pasien `account_id` bersama (`FOR KEY SHARE`) di transaksi pemanggil. Dipanggil konfirmasi
/// pembayaran pesanan sebelum pesanan menjadi Terkonfirmasi, supaya penonaktifan akun pasien (US-207 AC3, yang mengunci
/// akun `FOR UPDATE` lalu membaca pesanan terbayar) tidak melewatkan pesanan yang baru terbayar. `false` bila akun
/// tidak ada (pesanan tetap dikonfirmasi: dana sudah diterima).
pub async fn lock_patient_account_shared(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
) -> Result<bool, AccountLookupFailed> {
    super::patient_account_repo::lock_account_shared(conn, account_id)
        .await
        .map_err(|_| AccountLookupFailed)
}

/// Dari `account_ids`, akun tenaga kesehatan yang aktif: realm `nakes`, jenis `health_worker`, status `active`,
/// belum terhapus, dan tidak dianonimkan; urut ID. Dipakai pencarian tenaga kesehatan oleh pasien (US-303 AC1, AB-54
/// "akunnya aktif"); hanya baca, tanpa data akun lain.
pub async fn active_health_worker_accounts(
    pool: &sqlx::PgPool,
    account_ids: &[Uuid],
) -> Result<Vec<Uuid>, AccountLookupFailed> {
    super::idp_repo::active_health_worker_ids(pool, account_ids)
        .await
        .map_err(|_| AccountLookupFailed)
}

/// Akun `account_id` adalah akun tenaga kesehatan aktif (syarat sama dengan [`active_health_worker_accounts`]), dibaca
/// di koneksi atau transaksi pemanggil: syarat "akun aktif" tenaga kesehatan siap melayani saat memesan, membayar, dan
/// mengonfirmasi sesi konsultasi (US-304, ADR-038 butir 3.3, 3.4, 3.6). Hanya baca.
pub async fn health_worker_account_active(
    conn: &mut sqlx::PgConnection,
    account_id: Uuid,
) -> Result<bool, AccountLookupFailed> {
    super::idp_repo::health_worker_account_active(conn, account_id)
        .await
        .map_err(|_| AccountLookupFailed)
}

/// Nama tampilan HR `account_id` untuk kerangka member area HR (`GET /v1/corporate/me`, TD-500); hanya baca, tanpa
/// email atau data lain. `Ok(None)` bila akun bukan HR realm `korporat`, terhapus, dianonimkan, atau namanya kosong (HR
/// undangan yang belum mengisi nama). Keanggotaan dan status perusahaan sudah ditegakkan middleware pemanggil.
pub async fn corporate_hr_display_name(
    pool: &sqlx::PgPool,
    account_id: Uuid,
) -> Result<Option<Sensitive<String>>, RecipientLookupFailed> {
    let name = super::corporate_hr_repo::hr_display_name(pool, account_id)
        .await
        .map_err(|_| RecipientLookupFailed)?;
    Ok(name
        .flatten()
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .map(Sensitive::new))
}

/// Akun HR korporat AKTIF dengan email ternormalisasi `email` untuk pengajuan pemulihan akses (A32-T13, ADR-032
/// butir 7.3); hanya baca. `None` untuk email tak dikenal, akun belum/tidak aktif, terhapus, atau dianonimkan;
/// pemanggil menjawab seragam untuk semua kasus itu.
pub async fn corporate_hr_account_by_email(
    pool: &sqlx::PgPool,
    email: &str,
) -> Result<Option<Uuid>, RecipientLookupFailed> {
    super::idp_repo::active_corporate_hr_by_email(pool, email)
        .await
        .map_err(|_| RecipientLookupFailed)
}

/// `client_id` bawaan klien layanan pembaca event di setiap realm (`infra/keycloak/realms/*.json`).
pub const DEFAULT_EVENT_CLIENT_ID: &str = "rs-backend-event-reader";

/// Daftar realm yang diambil: dipisah koma, tanpa duplikat, minimal satu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealmList(Vec<IdpRealm>);

impl RealmList {
    /// Realm, urut sesuai konfigurasi.
    pub fn realms(&self) -> &[IdpRealm] {
        &self.0
    }
}

impl FromStr for RealmList {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut out = Vec::new();
        for part in s.split(',') {
            let r: IdpRealm = part.trim().parse()?;
            if out.contains(&r) {
                return Err(());
            }
            out.push(r);
        }
        if out.is_empty() {
            Err(())
        } else {
            Ok(Self(out))
        }
    }
}

/// Ukuran halaman Admin REST, [`PAGE_SIZE_RANGE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSize(usize);

impl FromStr for PageSize {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<usize>() {
            Ok(n) if PAGE_SIZE_RANGE.contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

/// Batas waktu satu permintaan ke Keycloak, 1–30 detik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeoutSecs(u64);

impl FromStr for TimeoutSecs {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.parse::<u64>() {
            Ok(n) if (1..=30).contains(&n) => Ok(Self(n)),
            _ => Err(()),
        }
    }
}

/// Realm bawaan pengambil event (KEPUTUSAN-380). Daftar eksplisit `KEYCLOAK_EVENT_REALMS` yang menghilangkan salah
/// satunya padahal `KEYCLOAK_EVENT_SECRET_<REALM>`-nya diset ditolak saat start.
pub const DEFAULT_EVENT_REALMS: [IdpRealm; 3] =
    [IdpRealm::Pasien, IdpRealm::Admin, IdpRealm::Korporat];

/// Konfigurasi pengambil event Keycloak (KEPUTUSAN-132: struct bertipe, gagal cepat, tanpa nilai di galat).
#[derive(Debug, Clone)]
pub struct KeycloakEventConfig {
    /// `KEYCLOAK_ADMIN_URL`: `http://<ip-loopback>:<port>` (TLS lintas host belum diterapkan).
    pub keycloak_url: KeycloakAddress,
    /// `KEYCLOAK_EVENT_REALMS` (bawaan `pasien,admin,korporat`, realm yang sudah ada sebagai kode; `korporat`
    /// sejak F1-T109, KEPUTUSAN-380: E-01–E-04 akun HR).
    pub realms: RealmList,
    /// `KEYCLOAK_EVENT_CLIENT_ID` (bawaan [`DEFAULT_EVENT_CLIENT_ID`]).
    pub client_id: String,
    /// `KEYCLOAK_EVENT_SECRET_<REALM>` per realm (rahasia, dari OpenBao lewat skrip deploy).
    pub credentials: HashMap<IdpRealm, RealmCredential>,
    /// `KEYCLOAK_EVENT_POLL_SECS` (bawaan 60, ADR-011 butir 10 "setiap menit").
    pub poll_secs: NonZeroU64,
    /// `KEYCLOAK_EVENT_OVERLAP_SECS` (bawaan 120): jendela pembacaan ulang.
    pub overlap_secs: NonZeroU64,
    /// `KEYCLOAK_EVENT_PAGE_SIZE` (bawaan 100).
    pub page_size: PageSize,
    /// `KEYCLOAK_EVENT_LAG_ALERT_SECS` (bawaan 300, ADR-011 butir 10 "lebih dari 5 menit").
    pub lag_alert_secs: NonZeroU64,
    /// `KEYCLOAK_EVENT_TIMEOUT_SECS` (bawaan 10).
    pub timeout_secs: TimeoutSecs,
    /// `KEYCLOAK_EVENT_RETRY_SECS` (bawaan 15): jeda coba ulang sesi dan saat siaga.
    pub retry_secs: NonZeroU64,
}

fn nz(v: u64) -> NonZeroU64 {
    NonZeroU64::new(v).unwrap_or(NonZeroU64::MIN)
}

impl KeycloakEventConfig {
    /// Memuat dari sumber; rahasia wajib untuk setiap realm yang dikonfigurasi.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        let realms: RealmList = env.optional_or(
            "KEYCLOAK_EVENT_REALMS",
            RealmList(DEFAULT_EVENT_REALMS.to_vec()),
        )?;
        let client_id: String = env.optional_or(
            "KEYCLOAK_EVENT_CLIENT_ID",
            DEFAULT_EVENT_CLIENT_ID.to_string(),
        )?;
        let mut credentials = HashMap::new();
        for realm in realms.realms() {
            let name = format!(
                "KEYCLOAK_EVENT_SECRET_{}",
                realm.as_str().to_ascii_uppercase()
            );
            credentials.insert(
                *realm,
                RealmCredential {
                    client_id: client_id.clone(),
                    secret: env.required_secret(&name)?,
                },
            );
        }
        // F1-T109 (review keamanan butir 5, KEPUTUSAN-380): daftar eksplisit yang menghilangkan realm bawaan padahal
        // rahasia realm itu dikirim skrip deploy hampir pasti sisa konfigurasi lama; E-01–E-04 realm itu akan hilang
        // diam-diam. Ditolak saat start (gagal cepat), tanpa nilai di galat.
        for realm in DEFAULT_EVENT_REALMS {
            let secret = format!(
                "KEYCLOAK_EVENT_SECRET_{}",
                realm.as_str().to_ascii_uppercase()
            );
            if !realms.realms().contains(&realm) && env.required_secret(&secret).is_ok() {
                return Err(ConfigError::invalid("KEYCLOAK_EVENT_REALMS"));
            }
        }
        Ok(Self {
            keycloak_url: env.required("KEYCLOAK_ADMIN_URL")?,
            realms,
            client_id,
            credentials,
            poll_secs: env.optional_or("KEYCLOAK_EVENT_POLL_SECS", nz(60))?,
            overlap_secs: env.optional_or("KEYCLOAK_EVENT_OVERLAP_SECS", nz(120))?,
            page_size: env.optional_or("KEYCLOAK_EVENT_PAGE_SIZE", PageSize(100))?,
            lag_alert_secs: env.optional_or("KEYCLOAK_EVENT_LAG_ALERT_SECS", nz(300))?,
            timeout_secs: env.optional_or("KEYCLOAK_EVENT_TIMEOUT_SECS", TimeoutSecs(10))?,
            retry_secs: env.optional_or("KEYCLOAK_EVENT_RETRY_SECS", nz(15))?,
        })
    }

    /// Pengaturan putaran.
    pub fn options(&self) -> PullOptions {
        PullOptions {
            realms: self.realms.realms().to_vec(),
            page_size: self.page_size.0,
            overlap: time::Duration::seconds(i64::try_from(self.overlap_secs.get()).unwrap_or(120)),
            lag_alert: time::Duration::seconds(
                i64::try_from(self.lag_alert_secs.get()).unwrap_or(300),
            ),
        }
    }

    /// Klien Admin REST.
    pub fn client(&self) -> Result<KeycloakClient, InvalidKeycloakAddress> {
        KeycloakClient::new(
            self.keycloak_url,
            Duration::from_secs(self.timeout_secs.0),
            self.credentials.clone(),
        )
    }

    /// Jeda antar-putaran.
    pub fn poll_interval(&self) -> Duration {
        Duration::from_secs(self.poll_secs.get())
    }

    /// Jeda coba ulang.
    pub fn retry_interval(&self) -> Duration {
        Duration::from_secs(self.retry_secs.get())
    }
}

/// Galat baca alamat email terikat (tanpa isi; alamat, ID pengguna Keycloak, dan jawaban Keycloak tidak diteruskan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoundEmailError {
    /// Akun tidak ada/terhapus/dianonimkan, tanpa `idp_subject`, realm tidak dilayani, atau pengikatan
    /// KEPUTUSAN-986 gagal (atribut `rs_intent_id` pengguna Keycloak bukan niat `create_user` sukses akun ini).
    NotBound,
    /// Pengguna Keycloak `idp_subject` tidak ada atau tanpa email.
    Missing,
    /// Database atau Keycloak tidak tersedia/menjawab tidak sah (dicoba ulang pemanggil).
    Unavailable,
    /// Anggaran panggilan Admin REST atau sisa sewa job habis (`KeycloakError::CallBudget`, review keamanan B3-B4
    /// L-3): tanpa panggilan; pemanggil menunda job dan melanjutkan dengan anggaran baru (A32-T14 B8a).
    CallBudget,
}

/// Alamat email akun `account_id` dibaca dari Keycloak lewat pengikatan KEPUTUSAN-986 (rancangan A32-T14 §4.1,
/// review keamanan S-6): `account.idp_subject` ada, lalu `GET users/{id}` dan atribut `rs_intent_id` pengguna itu
/// tepat satu nilai yang sama dengan niat `create_user` akun ini yang riwayatnya `succeeded`. `app.account.email`
/// tidak dipakai. Hanya baca; DB dibaca lewat `pool` sebelum panggilan Keycloak sehingga tidak ada transaksi terbuka
/// selama HTTP (KEPUTUSAN-125). Alamat hanya di [`Sensitive`]; tidak pernah ke log.
pub async fn bound_email(
    pool: &sqlx::PgPool,
    kc: &IdpAdminCalls<'_>,
    account_id: Uuid,
) -> Result<Sensitive<String>, BoundEmailError> {
    let facts = super::idp_repo::binding_facts(pool, account_id)
        .await
        .map_err(|_| BoundEmailError::Unavailable)?
        .ok_or(BoundEmailError::NotBound)?;
    let realm = IdpRealm::from_str(&facts.idp_realm).map_err(|_| BoundEmailError::NotBound)?;
    let subject = facts.idp_subject.ok_or(BoundEmailError::NotBound)?;
    if !kc.serves(realm) {
        return Err(BoundEmailError::NotBound);
    }
    // Satu panggilan dari anggaran job pemanggil (catatan review gate-2): pemakai di job (B8a) memberi
    // `IdpAdminCalls` jobnya sendiri, sehingga batas jumlah panggilan dan sisa sewa (review keamanan B3-B4 L-3) ikut
    // menghitung panggilan ini.
    let user = match kc.user_full(realm, &subject).await {
        Ok(Some(u)) => u,
        Ok(None) | Err(KeycloakError::NotFound) => return Err(BoundEmailError::Missing),
        // `idp_subject` yang tidak aman untuk path (review keamanan B3-B4 L-2) bukan pengikatan yang sah.
        Err(KeycloakError::UnsafeRequest) => return Err(BoundEmailError::NotBound),
        Err(KeycloakError::CallBudget) => return Err(BoundEmailError::CallBudget),
        Err(_) => return Err(BoundEmailError::Unavailable),
    };
    // Fakta pengikatan dari representasi yang sama dengan sumber alamat (tanpa kredensial: tidak relevan di sini).
    if !user.facts(&[]).bound_to(&facts.create_intents) {
        return Err(BoundEmailError::NotBound);
    }
    user.email().ok_or(BoundEmailError::Missing)
}

/// Future satu pembacaan alamat terikat.
pub type BoundEmailFuture<'a> = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Sensitive<String>, BoundEmailError>> + Send + 'a>,
>;

/// Pembaca alamat email terikat untuk pemberitahuan pemulihan akses HR (rancangan A32-T14 §4.1, B8a; review keamanan
/// S-6; KEPUTUSAN-1025). Modul `corporate` memakai trait ini tanpa memegang klien Admin REST worker IdP (ADR-030
/// langkah 3, arch-check `idp-admin-client`); implementasi produksi [`KeycloakBoundEmails`] dirakit di subcommand
/// `worker`. Satu [`BoundEmailScope`] per job: semua pembacaan satu job memakai satu anggaran panggilan dan sisa sewa
/// job itu (`IdpUserAdmin::job`).
pub trait BoundEmailReader: Send + Sync {
    /// Lingkup pembacaan satu job; `lease_until` = akhir sewa job (`Lease::locked_until`).
    fn for_job(&self, lease_until: Option<time::OffsetDateTime>) -> Box<dyn BoundEmailScope + '_>;
}

/// Pembacaan alamat dalam satu job (lihat [`BoundEmailReader`]).
pub trait BoundEmailScope: Send + Sync {
    /// Alamat email akun `account_id` dari Keycloak lewat pengikatan KEPUTUSAN-986 ([`bound_email`]).
    fn email(&self, account_id: Uuid) -> BoundEmailFuture<'_>;
}

/// [`BoundEmailReader`] produksi: [`bound_email`] dengan klien worker IdP dan pool database `worker`.
pub struct KeycloakBoundEmails {
    pool: sqlx::PgPool,
    admin: std::sync::Arc<IdpUserAdmin>,
    clock: std::sync::Arc<dyn foundation::Clock>,
}

impl KeycloakBoundEmails {
    /// Pembaca dengan klien Admin REST worker IdP yang sama dengan [`IdpWorker`].
    pub fn new(
        pool: sqlx::PgPool,
        admin: std::sync::Arc<IdpUserAdmin>,
        clock: std::sync::Arc<dyn foundation::Clock>,
    ) -> Self {
        Self { pool, admin, clock }
    }
}

impl std::fmt::Debug for KeycloakBoundEmails {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeycloakBoundEmails")
            .finish_non_exhaustive()
    }
}

struct KeycloakBoundEmailScope<'a> {
    pool: &'a sqlx::PgPool,
    kc: IdpAdminCalls<'a>,
}

impl BoundEmailReader for KeycloakBoundEmails {
    fn for_job(&self, lease_until: Option<time::OffsetDateTime>) -> Box<dyn BoundEmailScope + '_> {
        Box::new(KeycloakBoundEmailScope {
            pool: &self.pool,
            kc: self.admin.job(self.clock.as_ref(), lease_until),
        })
    }
}

impl BoundEmailScope for KeycloakBoundEmailScope<'_> {
    fn email(&self, account_id: Uuid) -> BoundEmailFuture<'_> {
        Box::pin(bound_email(self.pool, &self.kc, account_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use observability::ConfigErrorKind;

    fn base<'a>() -> Vec<(&'a str, &'a str)> {
        vec![
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "rahasia-pasien"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "rahasia-admin"),
            ("KEYCLOAK_EVENT_SECRET_KORPORAT", "rahasia-korporat"),
        ]
    }

    #[test]
    fn defaults_follow_adr_011() {
        let c = KeycloakEventConfig::load(&EnvSource::from_pairs(base())).unwrap();
        assert_eq!(
            c.realms.realms(),
            &[IdpRealm::Pasien, IdpRealm::Admin, IdpRealm::Korporat]
        );
        assert_eq!(c.client_id, DEFAULT_EVENT_CLIENT_ID);
        assert_eq!(c.poll_interval(), Duration::from_secs(60));
        let o = c.options();
        assert_eq!(o.lag_alert, time::Duration::minutes(5));
        assert_eq!(o.overlap, time::Duration::seconds(120));
        assert_eq!(o.page_size, 100);
        assert!(!format!("{c:?}").contains("rahasia"), "Debug tanpa rahasia");
    }

    #[test]
    fn each_configured_realm_needs_its_own_secret() {
        let mut v = base();
        v.push(("KEYCLOAK_EVENT_REALMS", "pasien,admin,nakes"));
        let e = KeycloakEventConfig::load(&EnvSource::from_pairs(v)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Missing, "KEYCLOAK_EVENT_SECRET_NAKES")
        );
        let only = EnvSource::from_pairs([
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_REALMS", "admin"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "x"),
        ]);
        assert_eq!(
            KeycloakEventConfig::load(&only).unwrap().credentials.len(),
            1
        );
    }

    // trace: F1-T109 review keamanan butir 5 (KEPUTUSAN-380): daftar eksplisit tanpa realm bawaan yang rahasianya
    // dikirim deploy ditolak; tanpa rahasianya (dev/test satu realm) tetap boleh.
    #[test]
    fn explicit_list_dropping_a_realm_whose_secret_is_deployed_is_rejected() {
        let mut v = base();
        v.push(("KEYCLOAK_EVENT_REALMS", "pasien,admin"));
        let e = KeycloakEventConfig::load(&EnvSource::from_pairs(v)).unwrap_err();
        assert_eq!(
            (e.kind(), e.name()),
            (ConfigErrorKind::Invalid, "KEYCLOAK_EVENT_REALMS")
        );
        assert!(!e.to_string().contains("rahasia"), "{e}");
        let without_secret = EnvSource::from_pairs([
            ("KEYCLOAK_ADMIN_URL", "http://127.0.0.1:18081"),
            ("KEYCLOAK_EVENT_REALMS", "pasien,admin"),
            ("KEYCLOAK_EVENT_SECRET_PASIEN", "x"),
            ("KEYCLOAK_EVENT_SECRET_ADMIN", "y"),
        ]);
        assert_eq!(
            KeycloakEventConfig::load(&without_secret)
                .unwrap()
                .realms
                .realms(),
            &[IdpRealm::Pasien, IdpRealm::Admin]
        );
    }

    #[test]
    fn invalid_values_fail_fast() {
        for (k, v) in [
            ("KEYCLOAK_EVENT_REALMS", "pasien,pasien"),
            ("KEYCLOAK_EVENT_REALMS", "rme"),
            ("KEYCLOAK_EVENT_REALMS", ""),
            ("KEYCLOAK_EVENT_PAGE_SIZE", "0"),
            ("KEYCLOAK_EVENT_PAGE_SIZE", "501"),
            ("KEYCLOAK_EVENT_TIMEOUT_SECS", "31"),
            ("KEYCLOAK_EVENT_POLL_SECS", "0"),
            ("KEYCLOAK_EVENT_LAG_ALERT_SECS", "-1"),
            ("KEYCLOAK_ADMIN_URL", "https://keycloak.example:8443"),
            ("KEYCLOAK_ADMIN_URL", "http://10.0.0.5:8080"),
        ] {
            let mut env = base();
            env.retain(|(n, _)| *n != k);
            env.push((k, v));
            let e = KeycloakEventConfig::load(&EnvSource::from_pairs(env)).unwrap_err();
            assert!(
                matches!(e.kind(), ConfigErrorKind::Invalid | ConfigErrorKind::Empty),
                "{k}={v}: {e}"
            );
            assert_eq!(e.name(), k);
        }
    }
}
