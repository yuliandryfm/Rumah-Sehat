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

use super::domain::IdpRealm;
use super::idp_domain::{
    IdpJobKind, IntentPurpose, IntentRules, IntentStatus, Refusal, ResetGate, WA_RESET_DAILY_LIMIT,
    activation_plan, execution_stale, history_has_terminal, intent_id_from_payload,
    may_delete_expired, may_delete_orphan, may_send_activation, reset_gate, valid_combination,
};
use super::idp_repo::{self, IntentEventDetails, IntentRow, IntentStatusStore, RepoError};
use super::idp_service::{IntentActor, IntentError, IntentRequest, record_intent};
use super::idp_worker_client::{CreateOutcome, IdpAdminCalls, IdpUserAdmin};
use super::keycloak::KeycloakError;
use super::registration;
use super::registration_expiry::{FinalizeError, finalize_expired};
use crate::modules::corporate::api as corporate;
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use foundation::{Clock, CorrelationId, Uuid, new_id};
use platform_jobs::{
    BatchReport, ClaimedJob, ErrorCode, JobError, JobOutcome, JobType, Lease, LeaseOutcome,
    WorkerConfig, complete, defer, fail, fail_unknown_types, run_batch, sweep_expired,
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
        FieldRule::value("patient_id"),
        FieldRule::value("care_recipient_id"),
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
}

/// Log batas harian reset lapis IdP (rancangan A32-T14 §11.2, KEPUTUSAN-1051).
pub const LOG_WA_RESET_DAILY_LIMIT: &str = "idp_wa_reset_daily_limit";
/// Log B5a: semua prasyarat reset lulus tetapi urutan tulis (B5b) belum ada; job ditunda tanpa panggilan tulis dan
/// niat tetap `pending` (KEPUTUSAN-1049).
pub const LOG_WA_RESET_WRITES_UNAVAILABLE: &str = "idp_wa_reset_writes_unavailable";
/// Penundaan job reset (batas harian, atau urutan tulis belum ada).
const WA_RESET_DEFER: time::Duration = time::Duration::hours(1);

/// Langkah handler reset faktor: hasil akhir niat, atau tunda job tanpa mengubah niat.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ResetStep {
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
}

impl std::fmt::Debug for IdpWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdpWorker")
            .field("admin", &self.admin)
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
        })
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
            tracing::warn!(job_id = %id, reason_code = Refusal::UnknownJobType.code(), "idp_job_refused");
        }
        sweep_expired(&self.pool, &self.known, clock).await?;
        run_batch(&self.pool, &self.cfg, clock, |job| self.handle(job)).await
    }

    /// Menjalankan satu job yang sudah diambil (dipakai [`Self::round`] dan test).
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let lease = job.lease().clone();
        let last_attempt = job.attempt() >= job.max_attempts();
        let Some(kind) = IdpJobKind::from_job_type(job.job_type().as_str()) else {
            return refuse_job(Refusal::UnknownJobType);
        };
        let Ok(payload) = job.payload() else {
            return refuse_job(Refusal::InvalidPayload);
        };
        let intent_id = match intent_id_from_payload(&payload) {
            Ok(id) => id,
            Err(r) => return refuse_job(r),
        };
        let row = {
            let mut conn = match self.pool.acquire().await {
                Ok(c) => c,
                Err(_) => return JobOutcome::Retry(code("database")),
            };
            let row = match idp_repo::load_intent(&mut conn, intent_id).await {
                Ok(Some(r)) => r,
                Ok(None) => return refuse_job(Refusal::IntentNotFound),
                Err(_) => return JobOutcome::Retry(code("database")),
            };
            // Reset faktor: "sudah terminal" dibaca dari riwayat append-only (versi mana pun), sebelum proyeksi
            // (KEPUTUSAN-1024, TD-265 butir 1). Niat tidak disentuh (riwayatnya sudah final); job gagal.
            if kind == IdpJobKind::ResetWaFactor {
                match idp_repo::intent_history(&mut conn, intent_id).await {
                    Ok(h) if history_has_terminal(&h) => {
                        tracing::warn!(
                            intent_id = %intent_id,
                            reason_code = Refusal::IntentReplayed.code(),
                            security_relevant = true,
                            "idp_job_refused"
                        );
                        return JobOutcome::Fail(code(Refusal::IntentReplayed.code()));
                    }
                    Ok(_) => {}
                    Err(_) => return JobOutcome::Retry(code("database")),
                }
            }
            row
        };
        match row.status.as_deref().map(IntentStatus::parse) {
            Some(Some(IntentStatus::Pending)) => {}
            // Hasil sudah tercatat: selesaikan job tanpa panggilan Keycloak.
            Some(Some(_)) => return JobOutcome::Succeeded,
            _ => return refuse_job(Refusal::InvalidIntent),
        }
        if IdpJobKind::from_operation(&row.operation) != Some(kind) {
            // Job tidak sesuai niatnya: job ditolak, niat (dan job miliknya yang sah) tidak disentuh.
            return refuse_job(Refusal::KindMismatch);
        }
        let intent = match validate(row, kind) {
            Ok(i) => i,
            Err((intent, r)) => {
                return match intent {
                    Some(i) => self.finish(&i, &lease, Finish::Rejected(r)).await,
                    None => refuse_job(r),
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
        let decision = match intent.kind {
            IdpJobKind::CreateUser => self.create_user(&intent, &kc).await,
            IdpJobKind::SendActivation => self.send_activation(&intent, &kc).await,
            IdpJobKind::DisableUser => self.disable_user(&intent, &kc).await,
            IdpJobKind::LogoutUser => self.logout_user(&intent, &kc).await,
            IdpJobKind::DeleteOrphan => self.delete_orphan(&intent, &kc).await,
            IdpJobKind::Reconcile => self.reconcile(&intent, &kc).await,
            IdpJobKind::ResetWaFactor => match self.reset_wa_factor(&intent, &kc).await {
                Ok(ResetStep::Finish(f)) => Ok(f),
                Ok(ResetStep::Defer(why)) => return self.defer_reset(&intent, &lease, why).await,
                Err(c) => Err(c),
            },
        };
        match decision {
            Ok(finish) => self.finish(&intent, &lease, finish).await,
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
        match kc
            .create_user(i.realm, &email, i.id)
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
        match kc.disable(i.realm, subject).await {
            Ok(()) | Err(KeycloakError::NotFound) => {}
            Err(e) => return Err(transient_code(e)),
        }
        match kc.logout(i.realm, subject).await {
            Ok(()) | Err(KeycloakError::NotFound) => Ok(Finish::Succeeded {
                adopt: None,
                found: None,
            }),
            Err(e) => Err(transient_code(e)),
        }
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
        match self.origin_status(origin).await? {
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
        if holder.is_some_and(|h| !expiry || h != i.account_id) {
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

    /// Prasyarat `idp_reset_wa_factor` (rancangan A32-T14 §3.2, §9 B5a). Urutan: konteks eksekusi DB (tautan,
    /// permintaan `executed`, masa tunggu, pemisahan peran, keanggotaan; KEPUTUSAN-985), akun tautan = akun niat, umur
    /// eksekusi ≤ 48 jam (KEPUTUSAN-1024), keadaan akun, fakta pengikatan, batas harian lapis IdP (KEPUTUSAN-1051),
    /// lalu GET pengguna dan GET kredensial Keycloak (hanya baca) untuk pengikatan, `enabled`, dan aturan
    /// `rs_wa_reset_pending` (KEPUTUSAN-986, -988). Setiap penolakan = niat `rejected` tanpa panggilan tulis. Semua
    /// lulus = ditunda (B5a belum menulis; KEPUTUSAN-1049).
    async fn reset_wa_factor(
        &self,
        i: &Intent,
        kc: &IdpAdminCalls<'_>,
    ) -> Result<ResetStep, &'static str> {
        let reject = |r| Ok(ResetStep::Finish(Finish::Rejected(r)));
        let ctx = {
            let mut conn = self.pool.acquire().await.map_err(|_| "database")?;
            corporate::recovery_execution_context(&mut conn, i.id)
                .await
                .map_err(|_| "database")?
        };
        let Some(ctx) = ctx else {
            return reject(Refusal::RecoveryNotExecuted);
        };
        if ctx.hr_account_id != i.account_id {
            return reject(Refusal::RecoveryLinkMismatch);
        }
        if execution_stale(ctx.executed_at, ctx.db_now) {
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
        if self.wa_resets_last_day().await? >= WA_RESET_DAILY_LIMIT {
            return Ok(ResetStep::Defer(LOG_WA_RESET_DAILY_LIMIT));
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
        Ok(ResetStep::Defer(LOG_WA_RESET_WRITES_UNAVAILABLE))
    }

    /// Jumlah reset `succeeded` 24 jam terakhir di bawah kunci advisory batas harian (transaksi singkat, sebelum
    /// panggilan Keycloak; KEPUTUSAN-125, -1051). Sisa risiko job serentak melewati batas: TD-259.
    async fn wa_resets_last_day(&self) -> Result<i64, &'static str> {
        let mut tx = self.pool.begin().await.map_err(|_| "database")?;
        let n = idp_repo::wa_resets_last_day(&mut tx)
            .await
            .map_err(|_| "database")?;
        tx.commit().await.map_err(|_| "database")?;
        Ok(n)
    }

    /// Menunda job reset satu jam tanpa menghabiskan percobaan dan tanpa mengubah niat.
    async fn defer_reset(&self, i: &Intent, lease: &Lease, why: &'static str) -> JobOutcome {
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

fn refuse_job(r: Refusal) -> JobOutcome {
    tracing::warn!(reason_code = r.code(), "idp_job_refused");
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
        || kind.needs_origin() != intent.origin.is_some()
    {
        return Err((Some(Box::new(intent)), Refusal::InvalidIntent));
    }
    Ok(intent)
}

fn audit_code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Audit)
}

fn base_event(
    i: &Intent,
    tenant: Option<Uuid>,
    action: &str,
    outcome: Outcome,
) -> Result<AuditEvent, Work> {
    let ctx = AuditContext::new(i.correlation, Source::component(SourceComponent::Worker));
    let event = AuditEvent::new(
        EventCode::E10,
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
    let tenant = intent_tenant(conn, i).await?;
    let mut events = Vec::new();
    let rejected = matches!(finish, Finish::Rejected(_));
    let failed = match finish {
        Finish::Succeeded { adopt, found } => {
            transition(conn, i, IntentStatus::Succeeded, None).await?;
            let mut e = base_event(i, tenant, success_action(i.kind), Outcome::success())?;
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
            e = match i.kind {
                IdpJobKind::SendActivation => e.change(FieldChange::changed("activation_email")),
                IdpJobKind::DisableUser => e
                    .change(FieldChange::new(
                        "idp_enabled",
                        None,
                        Some(Value::Bool(false)),
                    ))
                    .change(FieldChange::changed("idp_sessions")),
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
                // B5a tidak pernah menghasilkan `Succeeded` untuk reset; peristiwa E-04 `wa_factor_reset` di B5b
                // (rancangan A32-T14 §3.2, TD-279 butir 3).
                IdpJobKind::CreateUser | IdpJobKind::ResetWaFactor => e,
            };
            events.push(e);
            None
        }
        Finish::LoggedIn => {
            let reason = Refusal::AlreadyLoggedIn.code();
            transition(conn, i, IntentStatus::Rejected, Some(reason)).await?;
            events.push(base_event(
                i,
                tenant,
                failure_action(i.kind),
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
                failure_action(i.kind),
                Outcome::failure(audit_code(r.code())?),
            )?;
            let mut extra: Vec<AuditEvent> = Vec::new();
            if i.kind == IdpJobKind::CreateUser {
                // ADR-030 butir 5: akun tidak pernah tertinggal `pending_provisioning`; email bebas lagi.
                if idp_repo::abandon_pending_account(conn, i.account_id, PROVISIONING_FAILED_REASON)
                    .await?
                {
                    e = e.change(FieldChange::changed("delete_reason"));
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
                                    failure_action(i.kind),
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

/// Niat `create_user` pembuat pengguna: niat ini sendiri (create) atau asalnya (rekonsiliasi).
fn origin_of(i: &Intent) -> Uuid {
    i.origin.unwrap_or(i.id)
}

fn success_action(kind: IdpJobKind) -> &'static str {
    match kind {
        IdpJobKind::CreateUser => "idp_user_provisioned",
        IdpJobKind::SendActivation => "idp_activation_email_sent",
        IdpJobKind::DisableUser => "idp_user_disabled",
        IdpJobKind::LogoutUser => "idp_sessions_ended",
        IdpJobKind::DeleteOrphan => "idp_orphan_deleted",
        IdpJobKind::Reconcile => "idp_user_reconciled",
        IdpJobKind::ResetWaFactor => "wa_factor_reset",
    }
}

fn failure_action(kind: IdpJobKind) -> &'static str {
    match kind {
        IdpJobKind::CreateUser => "idp_user_provisioning_failed",
        IdpJobKind::SendActivation => "idp_activation_email_refused",
        IdpJobKind::DisableUser => "idp_user_disable_failed",
        IdpJobKind::LogoutUser => "idp_sessions_end_failed",
        IdpJobKind::DeleteOrphan => "idp_orphan_delete_refused",
        IdpJobKind::Reconcile => "idp_user_reconcile_failed",
        IdpJobKind::ResetWaFactor => "wa_factor_reset_refused",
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
