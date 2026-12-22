//! Use case akun dan sub-peran admin Ruang Sehat (F1-T65, US-208 AC1–AC7, klarifikasi T-19, ADR-011,
//! ADR-012 butir 7). Semua perubahan lewat `audit::in_audited_tx` (E-10, E-11) setelah kunci tabel
//! `rs_admin_role` ([`admin_repo::lock_admin_roles`]).
//!
//! Sejak US-208 TD-102 (ADR-030 langkah 5) jalur Super Admin dari backoffice tidak memanggil Keycloak sama sekali:
//! [`AdminAccounts::create_admin`] mencatat akun `pending_provisioning` + niat `create_user` (tujuan
//! `admin_invitation`) dan [`AdminAccounts::deactivate_admin`] mencatat niat `disable_user`, masing-masing di
//! transaksi beraudit yang sama dengan perubahan bisnisnya; worker IdP (klien `rs-backend-idp-worker` realm `admin`)
//! menjalankan efek Keycloak. Jalur di bawah dengan [`AdminIdentityProvider`] hanya untuk perintah bootstrap (AC4)
//! dan undangan ulangnya.
//!
//! Urutan dengan Keycloak (tidak ada panggilan HTTP selama transaksi terbuka, KEPUTUSAN-125):
//! - **Buat akun bootstrap**: (1) pemeriksaan awal tanpa kunci supaya permintaan yang
//!   pasti ditolak tidak menyentuh Keycloak; (2) pengguna Keycloak dibuat (aktif, tanpa kredensial: tidak
//!   dapat masuk sebelum undangan dijalankan); (3) transaksi berkunci memeriksa ulang aturan, menyisipkan
//!   akun `pending_activation` + sub-peran, dan menulis E-10/E-11; bila ditolak atau gagal, pengguna
//!   Keycloak dihapus (kompensasi); (4) setelah commit, email undangan dikirim (sekali pakai, 24 jam) dan
//!   E-10 `activation_invite_sent` dicatat. Undangan yang gagal terkirim dilaporkan di hasil
//!   ([`InviteDelivery::Failed`]) dan dikirim ulang lewat [`AdminAccounts::resend_invite`] atau, untuk
//!   bootstrap, [`AdminAccounts::bootstrap_reissue`].
//! - **Nonaktifkan / ubah sub-peran**: transaksi berkunci (aturan + perubahan + audit, penonaktifan juga niat
//!   `disable_user`), lalu setelah commit cache akun disegarkan. Akses backend sudah tertutup oleh status di
//!   PostgreSQL (resolver akun, KU-10) walaupun worker IdP belum menonaktifkan pengguna Keycloak.
//!
//! Aktor bootstrap = "sistem (bootstrap)": `Actor::system()`, aksi `admin_account_bootstrapped`, ditambah
//! ID entitas OpenBao operator dan penyetuju dari Control Group (US-208 AC4). Pemberian sub-peran sensitif
//! (AC8) ditandai `sensitive_grant` di E-11 dan, di transaksi yang sama, dijadwalkan sebagai email ke semua Super Admin
//! dan Auditor aktif lewat kanal email admin US-1003 (`notification::api::enqueue_admin`, satu job per penerima per
//! baris pemberian); bila job tidak dapat ditulis, pemberian sub-peran ikut batal.
//!
//! NIK staf Verifikator (US-201 AC8, KEPUTUSAN-294 = jawaban user PT-57 opsi A): setiap kali sub-peran
//! Verifikator diberikan (akun baru atau perubahan sub-peran), NIK staf wajib dan disimpan sebagai blind
//! index saja (versi kunci terbaru, `account.staff_nik_bidx`) di transaksi yang sama dengan pemberian
//! sub-peran; E-11 hanya mencatat nama field `staff_nik`, tidak pernah nilainya. Pencabutan Verifikator
//! mengosongkan blind index itu (data minimal). Modul `profile` mencocokkannya lewat [`staff_nik_index`]
//! sebelum Verifikator memutuskan pengajuan identitas.

use super::admin_domain::{
    self, ACTIVATION_INVITE_LIFESPAN_SECONDS, AdminCensus, AdminRuleViolation, AppDiff, RoleDiff,
};
pub use super::admin_repo::AdminListRow;
use super::admin_repo::{self, NewAdmin};
use super::domain::IdpRealm;
use super::error::IdentityError;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_service::{
    IntentActor, IntentError, IntentRequest, PendingAccountRequest, record_intent,
    register_pending_account,
};
use super::keycloak::{KeycloakClient, KeycloakError};
use super::service::AccountDirectory;
use crate::modules::notification::api::{AdminNotificationEvent, enqueue_admin};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Value, in_audited_tx,
};
use authn::Realm;
use authz::{AccountStatus, AdminApp, AdminSubRole};
use crypto::{Nik, NikBlindIndexKeyring};
use foundation::{Clock, CorrelationId, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{PgConnection, PgPool};
use std::collections::BTreeSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use time::OffsetDateTime;

/// Future operasi penyedia identitas.
pub type IdpFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, IdpFailure>> + Send + 'a>>;

/// Kegagalan penyedia identitas (tanpa isi respons).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdpFailure {
    /// Username/email sudah dipakai.
    Conflict,
    /// Penyedia menolak atau tidak tersedia.
    Unavailable,
}

/// Operasi pengguna realm `admin` di Keycloak yang dibutuhkan use case ini (implementasi produksi:
/// [`super::keycloak::KeycloakClient`] dengan klien layanan `rs-backend-admin-manager`).
pub trait AdminIdentityProvider: Send + Sync {
    /// Membuat pengguna tanpa kredensial; mengembalikan ID pengguna (`account.idp_subject`).
    fn create_user<'a>(&'a self, email: &'a str) -> IdpFuture<'a, String>;
    /// Mengirim undangan aktivasi sekali pakai berlaku `lifespan_seconds`.
    fn send_activation<'a>(&'a self, subject: &'a str, lifespan_seconds: u32) -> IdpFuture<'a, ()>;
    /// Menonaktifkan pengguna dan mengakhiri semua sesinya.
    fn disable_user<'a>(&'a self, subject: &'a str) -> IdpFuture<'a, ()>;
    /// Menghapus pengguna (kompensasi).
    fn delete_user<'a>(&'a self, subject: &'a str) -> IdpFuture<'a, ()>;
}

/// Dipanggil setelah commit perubahan status/sub-peran akun (penyegaran cache akun, ADR-011 butir 8).
pub trait AccountChangeListener: Send + Sync {
    /// Akun `subject` (realm `admin`) berubah.
    fn account_changed<'a>(
        &'a self,
        subject: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>>;
}

/// Implementasi produksi [`AdminIdentityProvider`]: Admin REST Keycloak realm `admin` dengan klien layanan
/// `rs-backend-admin-manager` (hanya `manage-users`).
pub struct KeycloakAdminUsers {
    client: Arc<KeycloakClient>,
    clock: Arc<dyn Clock>,
}

impl KeycloakAdminUsers {
    /// `client` wajib memegang kredensial realm `admin`.
    pub fn new(client: Arc<KeycloakClient>, clock: Arc<dyn Clock>) -> Self {
        Self { client, clock }
    }
}

fn idp_failure(e: KeycloakError) -> IdpFailure {
    tracing::warn!(error = %e, "keycloak_admin_call_failed");
    match e {
        KeycloakError::Conflict => IdpFailure::Conflict,
        _ => IdpFailure::Unavailable,
    }
}

impl AdminIdentityProvider for KeycloakAdminUsers {
    fn create_user<'a>(&'a self, email: &'a str) -> IdpFuture<'a, String> {
        Box::pin(async move {
            self.client
                .create_user(IdpRealm::Admin, email, self.clock.as_ref())
                .await
                .map_err(idp_failure)
        })
    }

    fn send_activation<'a>(&'a self, subject: &'a str, lifespan_seconds: u32) -> IdpFuture<'a, ()> {
        Box::pin(async move {
            self.client
                .send_activation_email(
                    IdpRealm::Admin,
                    subject,
                    lifespan_seconds,
                    self.clock.as_ref(),
                )
                .await
                .map_err(idp_failure)
        })
    }

    fn disable_user<'a>(&'a self, subject: &'a str) -> IdpFuture<'a, ()> {
        Box::pin(async move {
            self.client
                .disable_user(IdpRealm::Admin, subject, self.clock.as_ref())
                .await
                .map_err(idp_failure)
        })
    }

    fn delete_user<'a>(&'a self, subject: &'a str) -> IdpFuture<'a, ()> {
        Box::pin(async move {
            self.client
                .delete_user(IdpRealm::Admin, subject, self.clock.as_ref())
                .await
                .map_err(idp_failure)
        })
    }
}

impl AccountChangeListener for AccountDirectory {
    fn account_changed<'a>(
        &'a self,
        subject: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async move { self.refresh_account(Realm::Admin, subject).await.is_ok() })
    }
}

/// Penyedia identitas realm `admin` untuk proses `api` (ADR-030 butir 1, TD-26): `api` tidak memegang klien
/// `rs-backend-admin-manager`, sehingga semua operasi Keycloak gagal-tertutup (`Unavailable`). Rute `api` hanya
/// memakai use case yang tidak menyentuh Keycloak: daftar, ubah sub-peran, serta buat dan nonaktifkan akun lewat
/// niat dan job worker IdP (US-208 TD-102, ADR-030 langkah 5).
pub struct IdpNotConfigured;

impl AdminIdentityProvider for IdpNotConfigured {
    fn create_user<'a>(&'a self, _email: &'a str) -> IdpFuture<'a, String> {
        Box::pin(async { Err(IdpFailure::Unavailable) })
    }

    fn send_activation<'a>(
        &'a self,
        _subject: &'a str,
        _lifespan_seconds: u32,
    ) -> IdpFuture<'a, ()> {
        Box::pin(async { Err(IdpFailure::Unavailable) })
    }

    fn disable_user<'a>(&'a self, _subject: &'a str) -> IdpFuture<'a, ()> {
        Box::pin(async { Err(IdpFailure::Unavailable) })
    }

    fn delete_user<'a>(&'a self, _subject: &'a str) -> IdpFuture<'a, ()> {
        Box::pin(async { Err(IdpFailure::Unavailable) })
    }
}

/// Tanpa cache (proses tanpa Valkey, misalnya perintah bootstrap).
pub struct NoAccountCache;

impl AccountChangeListener for NoAccountCache {
    fn account_changed<'a>(
        &'a self,
        _subject: &'a str,
    ) -> Pin<Box<dyn Future<Output = bool> + Send + 'a>> {
        Box::pin(async { true })
    }
}

/// Persetujuan orang kedua yang sudah diverifikasi lewat Control Group OpenBao (dibangun perintah
/// bootstrap dari `crypto::verify_control_group_approval`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapApproval {
    /// Entitas OpenBao operator.
    pub operator_entity_id: Uuid,
    /// Entitas OpenBao penyetuju (1..=3, berbeda dari operator).
    pub approver_entity_ids: Vec<Uuid>,
}

/// Admin pelaku (Super Admin) dan konteks audit permintaannya. Hak Super Admin dibaca ulang dari database
/// di dalam transaksi berkunci (M-13), bukan dipercaya dari token/cache.
#[derive(Debug, Clone)]
pub struct AdminActor {
    /// `account.id` pelaku.
    pub account_id: Uuid,
    /// ID korelasi permintaan (sama dengan yang ada di `context`); diteruskan ke niat penyediaan identitas
    /// supaya audit hasil worker IdP dapat dirangkai dengan permintaan ini.
    pub correlation_id: CorrelationId,
    /// Konteks audit (korelasi, sumber).
    pub context: AuditContext,
}

/// Masukan pembuatan akun admin.
#[derive(Debug, Clone)]
pub struct NewAdminInput {
    /// Email (username Keycloak).
    pub email: String,
    /// Nama lengkap.
    pub full_name: String,
    /// Sub-peran.
    pub sub_roles: BTreeSet<AdminSubRole>,
    /// Aplikasi Back Office yang boleh diakses (CR-063, minimal satu).
    pub apps: BTreeSet<AdminApp>,
    /// NIK staf 16 digit; wajib bila `sub_roles` memuat Verifikator (US-201 AC8, KEPUTUSAN-294), diabaikan
    /// bila tidak. Hanya blind index-nya yang disimpan.
    pub staff_nik: Option<Sensitive<String>>,
}

/// Blind index NIK staf akun admin (US-201 AC8, KEPUTUSAN-294) untuk dicocokkan modul `profile`.
#[derive(Clone, PartialEq, Eq)]
pub struct StaffNikIndex {
    /// Blind index HMAC 32 byte.
    pub bidx: Vec<u8>,
    /// Versi kunci blind index.
    pub key_version: i16,
}

impl std::fmt::Debug for StaffNikIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaffNikIndex")
            .field("key_version", &self.key_version)
            .finish_non_exhaustive()
    }
}

/// Blind index NIK staf akun admin `account_id`; `None` bila akun tidak ada atau belum punya NIK staf
/// (Verifikator tanpa NIK staf tidak boleh memutuskan pengajuan identitas: gagal-tertutup di pemanggil).
pub async fn staff_nik_index(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Option<StaffNikIndex>, IdentityError> {
    admin_repo::staff_nik(pool, account_id)
        .await
        .map(|r| r.map(|(bidx, key_version)| StaffNikIndex { bidx, key_version }))
        .map_err(|_| IdentityError::Database)
}

/// Status pengiriman undangan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InviteDelivery {
    /// Terkirim (berlaku 24 jam, sekali pakai).
    Sent,
    /// Gagal terkirim; akun tetap menunggu aktivasi, undangan dikirim ulang.
    Failed,
}

/// Hasil pembuatan akun admin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CreatedAdmin {
    /// `account.id`.
    pub account_id: Uuid,
    /// Status undangan.
    pub invite: InviteDelivery,
}

/// Hasil undangan akun admin oleh Super Admin (US-208 AC1, TD-102): akun `pending_provisioning`; pengguna
/// Keycloak dan email undangan dibuat worker IdP sesudah commit (ADR-030 butir 5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvitedAdmin {
    /// `account.id`.
    pub account_id: Uuid,
    /// ID niat `create_user` (nilai atribut `rs_intent_id` di Keycloak).
    pub intent_id: Uuid,
}

/// Hasil penonaktifan (US-208 AC2, AC5, AC7, TD-102): akun `inactive` di PostgreSQL (akses backend tertutup
/// seketika, KU-10); penonaktifan pengguna Keycloak dan pengakhiran sesinya dijalankan worker IdP lewat niat ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deactivated {
    /// ID niat `disable_user`.
    pub intent_id: Uuid,
}

/// Hasil batal undangan (US-208 TD-653). Akses backend dan aktivasi login pertama tertutup seketika (akun dihapus lunak
/// atau `inactive`, sub-peran dicabut, NIK staf dikosongkan); efek Keycloak oleh worker IdP lewat niat ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CancelledInvitation {
    /// ID niat worker IdP: `delete_orphan` (tujuan `admin_invitation_cancellation`, undangan lewat worker) atau
    /// `disable_user` (akun undangan bootstrap/lama tanpa niat `create_user`). `None` bila pengguna Keycloak belum
    /// dibuat (`pending_provisioning`): job `create_user` yang tersisa ditolak worker dan dikompensasi sendiri.
    pub intent_id: Option<Uuid>,
}

/// Kebijakan audit objek akun admin (E-10, E-11). Email dan nama tidak dicatat; alasan penonaktifan hanya
/// nama field-nya.
static ADMIN_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("status"),
        FieldRule::value("account_type"),
        FieldRule::value("sub_role"),
        FieldRule::value("admin_app"),
        FieldRule::value("sensitive_grant"),
        FieldRule::name_only("staff_nik"),
        FieldRule::name_only("status_reason"),
        FieldRule::value("delete_reason"),
        FieldRule::value("invite_expires_at"),
        FieldRule::value("bootstrap_operator_entity_id"),
        FieldRule::value("bootstrap_approver_1_entity_id"),
        FieldRule::value("bootstrap_approver_2_entity_id"),
        FieldRule::value("bootstrap_approver_3_entity_id"),
    ],
);

/// Pola rute untuk security log (bukan URL berisi ID).
const LIST_ROUTE: &str = "/backoffice/v1/admin-accounts";
const CHANGE_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/sub-roles";
const APPS_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/apps";
const DEACTIVATE_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/deactivate";
const CANCEL_ROUTE: &str = "/backoffice/v1/admin-accounts/{account_id}/cancel-invitation";
/// Nama aksi E-10 pembatalan undangan (US-208 TD-653): hasil sukses dan, untuk penolakan aturan, hasil gagal.
const INVITATION_CANCEL_ACTION: &str = "admin_invitation_cancelled";

/// `account.account_type` akun admin Ruang Sehat (juga `actor_type` niat dan kode audit).
const ADMIN_ACCOUNT_TYPE: &str = "rs_admin";
/// Status akun undangan yang belum dibuat worker IdP (ADR-030 butir 5).
const PENDING_PROVISIONING: &str = "pending_provisioning";
/// Nama aksi E-11 untuk penolakan perubahan sub-peran.
const ROLE_CHANGE_REJECTED: &str = "sub_role_change_rejected";

/// Alasan pencabutan sub-peran (`rs_admin_role.delete_reason`).
const ROLE_REVOKE_REASON: &str = "sub_role_revoked_by_super_admin";
/// Nama aksi E-11 untuk penolakan perubahan aplikasi Back Office (CR-063).
const APP_CHANGE_REJECTED: &str = "admin_app_change_rejected";
/// Alasan pencabutan aplikasi (`rs_admin_app_access.delete_reason`, CR-063).
const APP_REVOKE_REASON: &str = "admin_app_revoked_by_super_admin";

/// Use case akun admin.
pub struct AdminAccounts {
    pool: PgPool,
    idp: Arc<dyn AdminIdentityProvider>,
    cache: Arc<dyn AccountChangeListener>,
    clock: Arc<dyn Clock>,
    staff_nik_index: Option<Arc<NikBlindIndexKeyring>>,
}

enum Work {
    Rule(AdminRuleViolation),
    StaffNikRequired,
    NotFound,
    /// Sudah ada akun belum terhapus dengan email itu di realm `admin` (akun admin Ruang Sehat atau admin mitra).
    EmailInUse,
    Db,
    Audit,
}

impl From<IntentError> for Work {
    fn from(e: IntentError) -> Self {
        match e {
            IntentError::EmailInUse => Self::EmailInUse,
            IntentError::InvalidIntent | IntentError::Repo(_) | IntentError::Queue => {
                tracing::error!(error = %e, "admin_idp_intent_failed");
                Self::Db
            }
        }
    }
}

fn email_in_use() -> IdentityError {
    IdentityError::field(
        "email",
        "already_registered",
        "Email sudah terdaftar di realm admin",
    )
}

impl From<sqlx::Error> for Work {
    fn from(_: sqlx::Error) -> Self {
        Self::Db
    }
}

fn map_tx(e: AuditedTxError<Work>) -> IdentityError {
    match e {
        AuditedTxError::Work(Work::Rule(v)) => v.into(),
        AuditedTxError::Work(Work::NotFound) => IdentityError::NotFound,
        AuditedTxError::Work(Work::StaffNikRequired) => staff_nik_required(),
        AuditedTxError::Work(Work::EmailInUse) => email_in_use(),
        AuditedTxError::Work(Work::Db) | AuditedTxError::Database { .. } => IdentityError::Database,
        AuditedTxError::Work(Work::Audit) | AuditedTxError::Audit(_) => IdentityError::Audit,
    }
}

fn code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Audit)
}

fn role_codes(roles: &BTreeSet<AdminSubRole>) -> Result<Vec<Code>, Work> {
    roles.iter().map(|r| code(r.as_str())).collect()
}

async fn census(conn: &mut PgConnection) -> Result<AdminCensus, Work> {
    admin_repo::load_census(conn).await?.ok_or(Work::Db)
}

/// Memberi sub-peran `role` (baris `rs_admin_role` baru) dan, bila sensitif (US-208 AC8), menjadwalkan email
/// pemberitahuan ke semua Super Admin dan Auditor aktif menurut `census` di transaksi yang sama (US-1003 bagian
/// admin). Penerima ditetapkan dari sensus di bawah kunci `rs_admin_role`; pekerja memeriksa ulang saat kirim. Gagal
/// menulis job = transaksi batal (pemberian tanpa pemberitahuan tidak boleh terjadi).
async fn grant_and_notify(
    conn: &mut PgConnection,
    census: &AdminCensus,
    account_id: Uuid,
    role: AdminSubRole,
    by: Option<Uuid>,
    now: time::OffsetDateTime,
    clock: &dyn Clock,
) -> Result<(), Work> {
    let grant_id = new_id();
    admin_repo::grant_role(conn, grant_id, account_id, role, by, now).await?;
    if admin_domain::is_sensitive(role) {
        let recipients = admin_domain::notice_recipients(census);
        enqueue_admin(
            conn,
            AdminNotificationEvent::SensitiveRoleGranted,
            &recipients,
            grant_id,
            clock,
        )
        .await
        .map_err(|_| {
            tracing::error!("admin_sensitive_grant_notice_enqueue_failed");
            Work::Db
        })?;
    }
    Ok(())
}

/// Aktor audit admin dari sensus (sub-peran saat aksi).
fn admin_actor(census: &AdminCensus, id: Uuid) -> Result<Actor, Work> {
    let roles = census
        .get(id)
        .map(|a| a.sub_roles.clone())
        .unwrap_or_default();
    Ok(Actor::account(id, code("rs_admin")?, role_codes(&roles)?))
}

fn event(
    ev: EventCode,
    action: &str,
    actor: &Actor,
    target: Uuid,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    Ok(AuditEvent::new(
        ev,
        code(action)?,
        actor.clone(),
        ObjectRef::with_uuid(&ADMIN_ACCOUNT_POLICY, target),
    )
    .outcome(Outcome::success())
    .context(ctx))
}

fn role_value(r: AdminSubRole) -> Result<Value, Work> {
    Value::code(r.as_str()).map_err(|_| Work::Audit)
}

fn app_value(a: AdminApp) -> Result<Value, Work> {
    Value::code(a.as_str()).map_err(|_| Work::Audit)
}

/// E-11 pemberian akses aplikasi Back Office (CR-063): "perubahan hak akses atau peran" (PRD §7.1).
fn app_grant_event(
    actor: &Actor,
    target: Uuid,
    app: AdminApp,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    Ok(
        event(EventCode::E11, "admin_app_granted", actor, target, ctx)?.change(FieldChange::new(
            "admin_app",
            None,
            Some(app_value(app)?),
        )),
    )
}

/// E-11 pencabutan akses aplikasi Back Office (CR-063).
fn app_revoke_event(
    actor: &Actor,
    target: Uuid,
    app: AdminApp,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    Ok(
        event(EventCode::E11, "admin_app_revoked", actor, target, ctx)?.change(FieldChange::new(
            "admin_app",
            Some(app_value(app)?),
            None,
        )),
    )
}

fn status_value(s: AccountStatus) -> Result<Value, Work> {
    Value::code(s.as_str()).map_err(|_| Work::Audit)
}

fn grant_event(
    actor: &Actor,
    target: Uuid,
    role: AdminSubRole,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    let mut e = event(EventCode::E11, "sub_role_granted", actor, target, ctx)?
        .change(FieldChange::new("sub_role", None, Some(role_value(role)?)))
        .change(FieldChange::new(
            "sensitive_grant",
            None,
            Some(Value::Bool(admin_domain::is_sensitive(role))),
        ));
    if role == AdminSubRole::Verifier {
        // US-201 AC8: hanya nama field (NIK staf terdaftar), tanpa nilai apa pun (PRD §7.3).
        e = e.change(FieldChange::new("staff_nik", None, Some(Value::Bool(true))));
    }
    Ok(e)
}

/// Nama aksi E-10 undangan aktivasi: dicatat sebelum undangan dikirim (hasil sukses = undangan diminta dan
/// diteruskan ke Keycloak); bila Keycloak gagal mengirim, aksi yang sama dicatat lagi dengan hasil gagal.
const INVITE_ACTION: &str = "activation_invite_requested";
/// Kode alasan undangan yang gagal dikirim Keycloak.
const INVITE_FAILED_REASON: &str = "identity_provider_unavailable";
/// Percobaan menulis event hasil gagal (coding-standards §4.4 butir 3: "dicoba ulang").
const FAILED_AUDIT_ATTEMPTS: usize = 3;

async fn invite_actor(conn: &mut PgConnection, creator: &Creator) -> Result<Actor, Work> {
    match creator {
        Creator::Admin(id) => admin_actor(&census(conn).await?, *id),
        Creator::Bootstrap(_) => Ok(Actor::system()),
    }
}

fn invite_event(
    actor: &Actor,
    account_id: Uuid,
    creator: &Creator,
    ctx: &AuditContext,
    outcome: Outcome,
) -> Result<AuditEvent, Work> {
    let mut e = event(EventCode::E10, INVITE_ACTION, actor, account_id, ctx)?.outcome(outcome);
    if let Creator::Bootstrap(a) = creator {
        e = bootstrap_fields(e, a);
    }
    Ok(e)
}

fn staff_nik_required() -> IdentityError {
    IdentityError::field(
        "staff_nik",
        "required",
        "NIK staf 16 digit wajib untuk sub-peran Verifikator (pemisahan tugas verifikasi identitas)",
    )
}

/// Blind index NIK staf siap disimpan.
#[derive(Clone)]
struct StaffNik {
    bidx: Vec<u8>,
    key_version: i16,
}

fn revoke_event(
    actor: &Actor,
    target: Uuid,
    role: AdminSubRole,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    Ok(
        event(EventCode::E11, "sub_role_revoked", actor, target, ctx)?.change(FieldChange::new(
            "sub_role",
            Some(role_value(role)?),
            None,
        )),
    )
}

fn bootstrap_fields(mut e: AuditEvent, approval: &BootstrapApproval) -> AuditEvent {
    e = e.change(FieldChange::new(
        "bootstrap_operator_entity_id",
        None,
        Some(Value::Uuid(approval.operator_entity_id)),
    ));
    for (i, id) in approval.approver_entity_ids.iter().enumerate() {
        let field = match i {
            0 => "bootstrap_approver_1_entity_id",
            1 => "bootstrap_approver_2_entity_id",
            _ => "bootstrap_approver_3_entity_id",
        };
        e = e.change(FieldChange::new(field, None, Some(Value::Uuid(*id))));
    }
    e
}

/// Pembuat akun: Super Admin atau bootstrap.
#[derive(Clone)]
enum Creator {
    Admin(Uuid),
    Bootstrap(BootstrapApproval),
}

/// Hak awal akun baru: sub-peran dan aplikasi Back Office (CR-063).
struct Grants {
    roles: BTreeSet<AdminSubRole>,
    apps: BTreeSet<AdminApp>,
}

impl AdminAccounts {
    /// Use case dengan penyedia identitas dan pendengar perubahan akun.
    pub fn new(
        pool: PgPool,
        idp: Arc<dyn AdminIdentityProvider>,
        cache: Arc<dyn AccountChangeListener>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            pool,
            idp,
            cache,
            clock,
            staff_nik_index: None,
        }
    }

    /// Kunci blind index NIK (versi terbaru) untuk NIK staf Verifikator (US-201 AC8). Tanpa ini, pemberian
    /// sub-peran Verifikator ditolak (`503`, gagal-tertutup).
    #[must_use]
    pub fn with_staff_nik_index(mut self, index: Arc<NikBlindIndexKeyring>) -> Self {
        self.staff_nik_index = Some(index);
        self
    }

    /// Mengurai dan menghitung blind index NIK staf (tanpa I/O). `None` bila tidak diberikan.
    fn prepare_staff_nik(
        &self,
        raw: Option<&Sensitive<String>>,
    ) -> Result<Option<StaffNik>, IdentityError> {
        let Some(raw) = raw else { return Ok(None) };
        let nik = Nik::parse(raw.expose()).map_err(|_| {
            IdentityError::field("staff_nik", "invalid_format", "NIK harus 16 digit angka")
        })?;
        let Some(index) = &self.staff_nik_index else {
            tracing::error!("staff_nik_index_not_configured");
            return Err(IdentityError::Database);
        };
        let b = index.compute(&nik).map_err(|_| IdentityError::Database)?;
        Ok(Some(StaffNik {
            bidx: b.value.to_vec(),
            key_version: b.key_version,
        }))
    }

    async fn census_unlocked(&self) -> Result<AdminCensus, IdentityError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| IdentityError::Database)?;
        admin_repo::load_census(&mut conn)
            .await
            .map_err(|_| IdentityError::Database)?
            .ok_or(IdentityError::Database)
    }

    /// US-208: daftar akun admin untuk layar kelola admin. Hanya Super Admin aktif (dibaca ulang dari database,
    /// bukan dari token); aksi hanya membaca, tanpa audit (tidak ada perubahan; pembacaan data staf dibatasi
    /// kebijakan rute dan pemeriksaan ini).
    pub async fn list_admins(&self, actor: Uuid) -> Result<Vec<AdminListRow>, IdentityError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| IdentityError::Database)?;
        let rows = admin_repo::list_admins(&mut conn)
            .await
            .map_err(|_| IdentityError::Database)?
            .ok_or(IdentityError::Database)?;
        let allowed = rows.iter().any(|r| {
            r.id == actor
                && r.status == AccountStatus::Active
                && r.sub_roles.contains(&AdminSubRole::SuperAdmin)
        });
        if allowed {
            Ok(rows)
        } else {
            security::access_denied(Some(actor), LIST_ROUTE, AccessDenial::RoleNotAllowed);
            Err(AdminRuleViolation::ActorNotSuperAdmin.into())
        }
    }

    /// US-208 AC1 (TD-102, ADR-030 langkah 5): Super Admin membuat akun admin dengan satu atau lebih sub-peran.
    ///
    /// Satu transaksi beraudit tanpa panggilan Keycloak (KEPUTUSAN-125): kunci advisory (realm `admin`, email) lebih
    /// dulu lewat `register_pending_account` (akun `pending_provisioning` + niat `create_user` tujuan
    /// `admin_invitation` + job), lalu kunci tabel `rs_admin_role`, pemeriksaan ulang aturan di bawah kunci,
    /// sub-peran, NIK staf (Verifikator), dan E-10/E-11. Worker IdP kemudian membuat pengguna Keycloak tanpa
    /// kredensial, mengadopsinya (`pending_activation`), dan mengirim undangan sekali pakai 24 jam (verifikasi email,
    /// password, TOTP; MFA wajib saat pertama masuk). Proses `api` tidak pernah memegang klien `manage-users`.
    pub async fn create_admin(
        &self,
        actor: &AdminActor,
        input: NewAdminInput,
    ) -> Result<InvitedAdmin, IdentityError> {
        let (email, full_name) = validate_identity(&input.email, &input.full_name)?;
        let pre = self.census_unlocked().await?;
        if let Err(v) =
            admin_domain::check_creation(&pre, actor.account_id, &input.sub_roles, &input.apps)
        {
            if v == AdminRuleViolation::ActorNotSuperAdmin {
                security::access_denied(
                    Some(actor.account_id),
                    LIST_ROUTE,
                    AccessDenial::RoleNotAllowed,
                );
            }
            return Err(v.into());
        }
        let staff_nik = if input.sub_roles.contains(&AdminSubRole::Verifier) {
            Some(
                self.prepare_staff_nik(input.staff_nik.as_ref())?
                    .ok_or_else(staff_nik_required)?,
            )
        } else {
            None
        };
        let actor_id = actor.account_id;
        let correlation_id = actor.correlation_id;
        let ctx = actor.context.clone();
        let roles = input.sub_roles;
        let apps = input.apps;
        let clock = Arc::clone(&self.clock);
        in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                let now = clock.now();
                // Kunci advisory email WAJIB kunci pertama transaksi (kewajiban register_pending_account).
                let pending = register_pending_account(
                    conn,
                    &PendingAccountRequest {
                        account_type: ADMIN_ACCOUNT_TYPE,
                        realm: IdpRealm::Admin,
                        email: &email,
                        full_name: Some(&full_name),
                        purpose: IntentPurpose::AdminInvitation,
                        actor: IntentActor {
                            actor_type: ADMIN_ACCOUNT_TYPE,
                            account_id: Some(actor_id),
                        },
                        correlation_id,
                    },
                    clock.as_ref(),
                )
                .await?;
                admin_repo::lock_admin_roles(conn).await?;
                let census = census(conn).await?;
                admin_domain::check_creation(&census, actor_id, &roles, &apps)
                    .map_err(Work::Rule)?;
                let actor = admin_actor(&census, actor_id)?;
                let account_id = pending.account_id;
                let mut events = vec![
                    event(
                        EventCode::E10,
                        "admin_account_created",
                        &actor,
                        account_id,
                        &ctx,
                    )?
                    .change(FieldChange::new(
                        "account_type",
                        None,
                        Some(Value::code(ADMIN_ACCOUNT_TYPE).map_err(|_| Work::Audit)?),
                    ))
                    .change(FieldChange::new(
                        "status",
                        None,
                        Some(Value::code(PENDING_PROVISIONING).map_err(|_| Work::Audit)?),
                    )),
                ];
                if roles.contains(&AdminSubRole::Verifier) {
                    let n = staff_nik.as_ref().ok_or(Work::StaffNikRequired)?;
                    admin_repo::set_staff_nik(
                        conn,
                        account_id,
                        Some((&n.bidx, n.key_version)),
                        Some(actor_id),
                        now,
                    )
                    .await?;
                }
                for role in &roles {
                    grant_and_notify(
                        conn,
                        &census,
                        account_id,
                        *role,
                        Some(actor_id),
                        now,
                        clock.as_ref(),
                    )
                    .await?;
                    events.push(grant_event(&actor, account_id, *role, &ctx)?);
                }
                for app in &apps {
                    admin_repo::grant_app(conn, new_id(), account_id, *app, Some(actor_id), now)
                        .await?;
                    events.push(app_grant_event(&actor, account_id, *app, &ctx)?);
                }
                Ok((
                    InvitedAdmin {
                        account_id,
                        intent_id: pending.intent_id,
                    },
                    events,
                ))
            })
        })
        .await
        .map_err(map_tx)
    }

    /// US-208 AC4: bootstrap Super Admin pertama (perintah satu kali, persetujuan orang kedua sudah
    /// diverifikasi). Ditolak bila sudah ada Super Admin aktif atau menunggu aktivasi.
    pub async fn bootstrap(
        &self,
        approval: BootstrapApproval,
        email: &str,
        full_name: &str,
        context: &AuditContext,
    ) -> Result<CreatedAdmin, IdentityError> {
        validate_approval(&approval)?;
        let (email, full_name) = validate_identity(email, full_name)?;
        admin_domain::check_bootstrap(&self.census_unlocked().await?)?;
        let roles = BTreeSet::from([AdminSubRole::SuperAdmin]);
        // CR-063 (KEPUTUSAN-1850): Super Admin pertama memegang semua aplikasi Back Office, supaya dapat mengelola admin
        // (aplikasi Umum) dan memberi aplikasi ke admin lain.
        let apps = AdminApp::ALL.into_iter().collect();
        self.create(
            Creator::Bootstrap(approval),
            &email,
            &full_name,
            Grants { roles, apps },
            None,
            context,
        )
        .await
    }

    async fn create(
        &self,
        creator: Creator,
        email: &str,
        full_name: &str,
        grants: Grants,
        staff_nik: Option<StaffNik>,
        context: &AuditContext,
    ) -> Result<CreatedAdmin, IdentityError> {
        let Grants { roles, apps } = grants;
        let subject = match self.idp.create_user(email).await {
            Ok(s) => s,
            Err(IdpFailure::Conflict) => return Err(email_in_use()),
            Err(IdpFailure::Unavailable) => return Err(IdentityError::IdentityProvider),
        };
        let account_id = new_id();
        let now = self.clock.now();
        let tx = {
            let subject = subject.clone();
            let email = email.to_string();
            let full_name = full_name.to_string();
            let ctx = context.clone();
            let creator = creator.clone();
            let clock = Arc::clone(&self.clock);
            in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
                Box::pin(async move {
                    admin_repo::lock_admin_roles(conn).await?;
                    let census = census(conn).await?;
                    let (actor, created_by, action) = match &creator {
                        Creator::Admin(id) => {
                            admin_domain::check_creation(&census, *id, &roles, &apps)
                                .map_err(Work::Rule)?;
                            (
                                admin_actor(&census, *id)?,
                                Some(*id),
                                "admin_account_created",
                            )
                        }
                        Creator::Bootstrap(_) => {
                            admin_domain::check_bootstrap(&census).map_err(Work::Rule)?;
                            (Actor::system(), None, "admin_account_bootstrapped")
                        }
                    };
                    admin_repo::insert_admin(
                        conn,
                        &NewAdmin {
                            id: account_id,
                            idp_subject: &subject,
                            email: &email,
                            full_name: &full_name,
                            created_by,
                            now,
                        },
                    )
                    .await?;
                    let mut created = event(EventCode::E10, action, &actor, account_id, &ctx)?
                        .change(FieldChange::new(
                            "account_type",
                            None,
                            Some(Value::code("rs_admin").map_err(|_| Work::Audit)?),
                        ))
                        .change(FieldChange::new(
                            "status",
                            None,
                            Some(status_value(AccountStatus::PendingActivation)?),
                        ));
                    if let Creator::Bootstrap(a) = &creator {
                        created = bootstrap_fields(created, a);
                    }
                    let mut events = vec![created];
                    if roles.contains(&AdminSubRole::Verifier) {
                        let n = staff_nik.as_ref().ok_or(Work::StaffNikRequired)?;
                        admin_repo::set_staff_nik(
                            conn,
                            account_id,
                            Some((&n.bidx, n.key_version)),
                            created_by,
                            now,
                        )
                        .await?;
                    }
                    for role in &roles {
                        grant_and_notify(
                            conn,
                            &census,
                            account_id,
                            *role,
                            created_by,
                            now,
                            clock.as_ref(),
                        )
                        .await?;
                        let mut e = grant_event(&actor, account_id, *role, &ctx)?;
                        if let Creator::Bootstrap(a) = &creator {
                            e = bootstrap_fields(e, a);
                        }
                        events.push(e);
                    }
                    for app in &apps {
                        admin_repo::grant_app(conn, new_id(), account_id, *app, created_by, now)
                            .await?;
                        let mut e = app_grant_event(&actor, account_id, *app, &ctx)?;
                        if let Creator::Bootstrap(a) = &creator {
                            e = bootstrap_fields(e, a);
                        }
                        events.push(e);
                    }
                    Ok(((), events))
                })
            })
            .await
        };
        if let Err(e) = tx {
            // Kompensasi: pengguna Keycloak tanpa akun aplikasi dihapus (tidak memberi akses apa pun, tetapi
            // menahan email dan mengganggu percobaan berikutnya).
            if self.idp.delete_user(&subject).await.is_err() {
                tracing::error!("admin_idp_user_compensation_failed");
            }
            return Err(map_tx(e));
        }
        let invite = self
            .send_invite(account_id, &subject, &creator, context)
            .await;
        Ok(CreatedAdmin { account_id, invite })
    }

    async fn send_invite(
        &self,
        account_id: Uuid,
        subject: &str,
        creator: &Creator,
        context: &AuditContext,
    ) -> InviteDelivery {
        // US-1501 AC3 (F1-T69): E-10 dicatat dan di-commit SEBELUM undangan dikirim. Bila event tidak dapat
        // dicatat, undangan tidak dikirim dan pemanggil menerima `Failed` (aksi pengguna batal, security log
        // oleh pustaka). Mengirim dulu lalu mencatat akan meninggalkan efek eksternal tanpa jejak audit.
        let expires_at = self.clock.now()
            + time::Duration::seconds(i64::from(ACTIVATION_INVITE_LIFESPAN_SECONDS));
        let recorded = {
            let creator = creator.clone();
            let ctx = context.clone();
            in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
                Box::pin(async move {
                    let actor = invite_actor(conn, &creator).await?;
                    let e = invite_event(&actor, account_id, &creator, &ctx, Outcome::success())?
                        .change(FieldChange::new(
                            "invite_expires_at",
                            None,
                            Some(Value::Timestamp(expires_at)),
                        ));
                    Ok::<_, Work>(((), vec![e]))
                })
            })
            .await
        };
        if recorded.is_err() {
            tracing::error!(account_id = %account_id, "admin_activation_invite_audit_failed");
            return InviteDelivery::Failed;
        }
        if self
            .idp
            .send_activation(subject, ACTIVATION_INVITE_LIFESPAN_SECONDS)
            .await
            .is_err()
        {
            tracing::error!(account_id = %account_id, "admin_activation_invite_failed");
            self.record_invite_failure(account_id, creator, context)
                .await;
            return InviteDelivery::Failed;
        }
        InviteDelivery::Sent
    }

    /// Undangan yang sudah dicatat tetapi gagal dikirim Keycloak: event yang sama dengan hasil gagal di
    /// transaksi tersendiri, dicoba ulang; kegagalan pencatatan tidak mengubah hasil `Failed`
    /// (coding-standards §4.4 butir 3, US-1501 AC3 "event aksi gagal tetap dicoba dicatat").
    async fn record_invite_failure(
        &self,
        account_id: Uuid,
        creator: &Creator,
        context: &AuditContext,
    ) {
        for _ in 0..FAILED_AUDIT_ATTEMPTS {
            let creator = creator.clone();
            let ctx = context.clone();
            let written = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
                Box::pin(async move {
                    let actor = invite_actor(conn, &creator).await?;
                    let e = invite_event(
                        &actor,
                        account_id,
                        &creator,
                        &ctx,
                        Outcome::failure(code(INVITE_FAILED_REASON)?),
                    )?;
                    Ok::<_, Work>(((), vec![e]))
                })
            })
            .await;
            if written.is_ok() {
                return;
            }
        }
        tracing::error!(account_id = %account_id, "admin_activation_invite_failure_audit_failed");
    }

    /// Mengirim ulang undangan untuk akun admin yang masih menunggu aktivasi (undangan lama kedaluwarsa atau
    /// gagal terkirim). Hanya Super Admin aktif; bukan untuk akun sendiri.
    pub async fn resend_invite(
        &self,
        actor: &AdminActor,
        target: Uuid,
    ) -> Result<InviteDelivery, IdentityError> {
        let census = self.census_unlocked().await?;
        admin_domain::require_super_admin(&census, actor.account_id)?;
        match census.get(target) {
            None => return Err(IdentityError::NotFound),
            Some(a) if a.status != AccountStatus::PendingActivation => {
                return Err(AdminRuleViolation::TargetInactive.into());
            }
            Some(_) => {}
        }
        let subject = self.subject(target).await?;
        Ok(self
            .send_invite(
                target,
                &subject,
                &Creator::Admin(actor.account_id),
                &actor.context,
            )
            .await)
    }

    /// US-208 AC4 (undangan kedaluwarsa): perintah bootstrap yang sama, dengan persetujuan orang kedua baru,
    /// mengirim ulang undangan ke satu-satunya Super Admin yang menunggu aktivasi.
    pub async fn bootstrap_reissue(
        &self,
        approval: BootstrapApproval,
        context: &AuditContext,
    ) -> Result<(Uuid, InviteDelivery), IdentityError> {
        validate_approval(&approval)?;
        let target = admin_domain::bootstrap_reissue_target(&self.census_unlocked().await?)?;
        let subject = self.subject(target).await?;
        let invite = self
            .send_invite(target, &subject, &Creator::Bootstrap(approval), context)
            .await;
        Ok((target, invite))
    }

    async fn subject(&self, account_id: Uuid) -> Result<String, IdentityError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| IdentityError::Database)?;
        admin_repo::admin_subject(&mut conn, account_id)
            .await
            .map_err(|_| IdentityError::Database)?
            .ok_or(IdentityError::NotFound)
    }

    /// US-208 AC1–AC3, AC6, AC7: Super Admin mengganti sub-peran akun admin lain menjadi `wanted`, tanpa NIK
    /// staf (pemberian Verifikator ditolak; pakai [`Self::change_sub_roles_with_staff_nik`]).
    pub async fn change_sub_roles(
        &self,
        actor: &AdminActor,
        target: Uuid,
        wanted: BTreeSet<AdminSubRole>,
    ) -> Result<RoleDiff, IdentityError> {
        self.change_sub_roles_with_staff_nik(actor, target, wanted, None)
            .await
    }

    /// Seperti [`Self::change_sub_roles`]; `staff_nik` wajib bila sub-peran Verifikator baru diberikan
    /// (US-201 AC8, KEPUTUSAN-294). Pencabutan Verifikator mengosongkan blind index NIK staf.
    pub async fn change_sub_roles_with_staff_nik(
        &self,
        actor: &AdminActor,
        target: Uuid,
        wanted: BTreeSet<AdminSubRole>,
        staff_nik: Option<Sensitive<String>>,
    ) -> Result<RoleDiff, IdentityError> {
        let staff_nik = if wanted.contains(&AdminSubRole::Verifier) {
            self.prepare_staff_nik(staff_nik.as_ref())?
        } else {
            None
        };
        let actor_id = actor.account_id;
        let ctx = actor.context.clone();
        let now = self.clock.now();
        let clock = Arc::clone(&self.clock);
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                admin_repo::lock_admin_roles(conn).await?;
                let census = census(conn).await?;
                admin_domain::require_super_admin(&census, actor_id).map_err(Work::Rule)?;
                let account = census.get(target).cloned().ok_or(Work::NotFound)?;
                let diff = admin_domain::plan_role_change(&census, actor_id, &account, &wanted)
                    .map_err(Work::Rule)?;
                let actor = admin_actor(&census, actor_id)?;
                let mut events = Vec::new();
                if diff.granted.contains(&AdminSubRole::Verifier) {
                    let n = staff_nik.as_ref().ok_or(Work::StaffNikRequired)?;
                    admin_repo::set_staff_nik(
                        conn,
                        target,
                        Some((&n.bidx, n.key_version)),
                        Some(actor_id),
                        now,
                    )
                    .await?;
                } else if diff.revoked.contains(&AdminSubRole::Verifier) {
                    admin_repo::set_staff_nik(conn, target, None, Some(actor_id), now).await?;
                }
                for role in &diff.revoked {
                    admin_repo::revoke_role(conn, target, *role, actor_id, ROLE_REVOKE_REASON, now)
                        .await?;
                    events.push(revoke_event(&actor, target, *role, &ctx)?);
                }
                for role in &diff.granted {
                    grant_and_notify(
                        conn,
                        &census,
                        target,
                        *role,
                        Some(actor_id),
                        now,
                        clock.as_ref(),
                    )
                    .await?;
                    events.push(grant_event(&actor, target, *role, &ctx)?);
                }
                let subject = admin_repo::admin_subject(conn, target)
                    .await?
                    .ok_or(Work::NotFound)?;
                Ok(((diff, subject), events))
            })
        })
        .await;
        let (diff, subject) = match result {
            Ok(v) => v,
            Err(AuditedTxError::Work(Work::Rule(v))) => {
                if v == AdminRuleViolation::ActorNotSuperAdmin {
                    security::access_denied(
                        Some(actor_id),
                        CHANGE_ROUTE,
                        AccessDenial::RoleNotAllowed,
                    );
                }
                self.record_rejected(
                    EventCode::E11,
                    ROLE_CHANGE_REJECTED,
                    actor_id,
                    target,
                    v,
                    &actor.context,
                )
                .await;
                return Err(v.into());
            }
            Err(e) => return Err(map_tx(e)),
        };
        if !self.cache.account_changed(&subject).await {
            tracing::error!(account_id = %target, "admin_account_cache_refresh_failed");
        }
        Ok(diff)
    }

    /// CR-063 (KEPUTUSAN-1850): Super Admin mengganti aplikasi Back Office akun admin lain menjadi `wanted`.
    ///
    /// Satu transaksi beraudit di bawah kunci `rs_admin_role` (sama dengan pengubah sub-peran dan status): pelaku Super
    /// Admin aktif dibaca ulang, bukan akun sendiri, sasaran tidak nonaktif, minimal satu aplikasi, ada perubahan, dan
    /// Super Admin/Auditor aktif terakhir yang memegang aplikasi Umum tidak kehilangannya. Setiap aplikasi yang dicabut
    /// atau diberikan = satu E-11 (`admin_app_revoked`/`admin_app_granted`). Penolakan aturan dicatat E-11 hasil gagal
    /// (`admin_app_change_rejected`). Setelah commit, cache akun disegarkan supaya akses aplikasi berlaku seketika.
    pub async fn change_apps(
        &self,
        actor: &AdminActor,
        target: Uuid,
        wanted: BTreeSet<AdminApp>,
    ) -> Result<AppDiff, IdentityError> {
        let actor_id = actor.account_id;
        let ctx = actor.context.clone();
        let now = self.clock.now();
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                admin_repo::lock_admin_roles(conn).await?;
                let census = census(conn).await?;
                admin_domain::require_super_admin(&census, actor_id).map_err(Work::Rule)?;
                let account = census.get(target).cloned().ok_or(Work::NotFound)?;
                let diff = admin_domain::plan_app_change(&census, actor_id, &account, &wanted)
                    .map_err(Work::Rule)?;
                let actor = admin_actor(&census, actor_id)?;
                let mut events = Vec::new();
                for app in &diff.revoked {
                    admin_repo::revoke_app(conn, target, *app, actor_id, APP_REVOKE_REASON, now)
                        .await?;
                    events.push(app_revoke_event(&actor, target, *app, &ctx)?);
                }
                for app in &diff.granted {
                    admin_repo::grant_app(conn, new_id(), target, *app, Some(actor_id), now)
                        .await?;
                    events.push(app_grant_event(&actor, target, *app, &ctx)?);
                }
                // Akun undangan yang belum disediakan worker IdP belum punya subjek Keycloak (belum ada cache akun).
                let subject = admin_repo::admin_subject(conn, target).await?;
                Ok(((diff, subject), events))
            })
        })
        .await;
        let (diff, subject) = match result {
            Ok(v) => v,
            Err(AuditedTxError::Work(Work::Rule(v))) => {
                if v == AdminRuleViolation::ActorNotSuperAdmin {
                    security::access_denied(
                        Some(actor_id),
                        APPS_ROUTE,
                        AccessDenial::RoleNotAllowed,
                    );
                }
                self.record_rejected(
                    EventCode::E11,
                    APP_CHANGE_REJECTED,
                    actor_id,
                    target,
                    v,
                    &actor.context,
                )
                .await;
                return Err(v.into());
            }
            Err(e) => return Err(map_tx(e)),
        };
        if let Some(subject) = subject
            && !self.cache.account_changed(&subject).await
        {
            tracing::error!(account_id = %target, "admin_account_cache_refresh_failed");
        }
        Ok(diff)
    }

    /// Event hasil gagal (`ev`, aksi `action`) untuk penolakan aturan ganti sub-peran (E-11) atau batal undangan
    /// (E-10), di transaksi tersendiri dan dicoba ulang (coding-standards §4.4 butir 3); jawaban ke pengguna tidak
    /// berubah. Isi: pelaku, akun sasaran, kode alasan; tanpa email, nama, atau NIK.
    async fn record_rejected(
        &self,
        ev: EventCode,
        action: &str,
        actor_id: Uuid,
        target: Uuid,
        v: AdminRuleViolation,
        ctx: &AuditContext,
    ) {
        let roles = match self.census_unlocked().await {
            Ok(c) => c
                .get(actor_id)
                .map(|a| a.sub_roles.clone())
                .unwrap_or_default(),
            Err(_) => BTreeSet::new(),
        };
        let built = role_codes(&roles).and_then(|r| {
            let actor = Actor::account(actor_id, code("rs_admin")?, r);
            let e = event(ev, action, &actor, target, ctx)?;
            Ok(e.outcome(Outcome::failure(code(v.reason_code())?)))
        });
        let Ok(ev) = built else {
            tracing::error!("failed_outcome_audit_not_built");
            return;
        };
        for attempt in 1..=FAILED_AUDIT_ATTEMPTS {
            let e = ev.clone();
            let r = in_audited_tx(&self.pool, self.clock.as_ref(), move |_conn| {
                Box::pin(async move { Ok::<_, std::convert::Infallible>(((), vec![e])) })
            })
            .await;
            match r {
                Ok(()) => return,
                Err(_) if attempt < FAILED_AUDIT_ATTEMPTS => {}
                Err(_) => tracing::error!("failed_outcome_audit_not_written"),
            }
        }
    }

    /// US-208 AC2, AC5, AC7 (TD-102, ADR-030 langkah 5): Super Admin menonaktifkan akun admin lain dengan alasan.
    ///
    /// Satu transaksi beraudit: kunci tabel `rs_admin_role`, aturan (bukan diri sendiri, bukan Super Admin/Auditor
    /// aktif terakhir, bukan akun yang masih disediakan worker), status `inactive` + alasan, E-10, dan niat
    /// `disable_user` (tujuan `account_deactivation`) beserta job-nya. Akses backend tertutup seketika lewat status
    /// di PostgreSQL dan penyegaran cache akun (KU-10); worker IdP menonaktifkan pengguna Keycloak dan mengakhiri
    /// sesinya sesudah commit, tanpa klien `manage-users` di `api`.
    pub async fn deactivate_admin(
        &self,
        actor: &AdminActor,
        target: Uuid,
        reason: &str,
    ) -> Result<Deactivated, IdentityError> {
        let reason = admin_domain::normalize_reason(reason).ok_or_else(|| {
            IdentityError::field(
                "reason",
                "invalid",
                "Alasan wajib diisi, maksimal 500 karakter",
            )
        })?;
        let actor_id = actor.account_id;
        let correlation_id = actor.correlation_id;
        let ctx = actor.context.clone();
        let now = self.clock.now();
        let clock = Arc::clone(&self.clock);
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                admin_repo::lock_admin_roles(conn).await?;
                let census = census(conn).await?;
                admin_domain::require_super_admin(&census, actor_id).map_err(Work::Rule)?;
                let account = census.get(target).cloned().ok_or(Work::NotFound)?;
                admin_domain::check_deactivation(&census, actor_id, &account)
                    .map_err(Work::Rule)?;
                // Pengguna Keycloak sasaran wajib sudah ada (akun bukan `pending_provisioning`, dijaga aturan di atas
                // dan CHECK `ck_account_idp_subject`).
                let subject = admin_repo::admin_subject(conn, target)
                    .await?
                    .ok_or(Work::Rule(AdminRuleViolation::TargetProvisioning))?;
                if !admin_repo::deactivate(conn, target, actor_id, &reason, now).await? {
                    return Err(Work::Rule(AdminRuleViolation::TargetInactive));
                }
                let intent_id = record_intent(
                    conn,
                    &IntentRequest {
                        account_id: target,
                        realm: IdpRealm::Admin,
                        kind: IdpJobKind::DisableUser,
                        purpose: IntentPurpose::AccountDeactivation,
                        origin_intent_id: None,
                        actor: IntentActor {
                            actor_type: ADMIN_ACCOUNT_TYPE,
                            account_id: Some(actor_id),
                        },
                        correlation_id,
                    },
                    clock.as_ref(),
                )
                .await?;
                let actor = admin_actor(&census, actor_id)?;
                let e = event(
                    EventCode::E10,
                    "admin_account_deactivated",
                    &actor,
                    target,
                    &ctx,
                )?
                .change(FieldChange::new(
                    "status",
                    Some(status_value(account.status)?),
                    Some(status_value(AccountStatus::Inactive)?),
                ))
                .change(FieldChange::changed("status_reason"));
                Ok(((subject, intent_id), vec![e]))
            })
        })
        .await;
        let (subject, intent_id) = match result {
            Ok(v) => v,
            Err(AuditedTxError::Work(Work::Rule(AdminRuleViolation::ActorNotSuperAdmin))) => {
                security::access_denied(
                    Some(actor_id),
                    DEACTIVATE_ROUTE,
                    AccessDenial::RoleNotAllowed,
                );
                return Err(AdminRuleViolation::ActorNotSuperAdmin.into());
            }
            Err(e) => return Err(map_tx(e)),
        };
        if !self.cache.account_changed(&subject).await {
            tracing::error!(account_id = %target, "admin_account_cache_refresh_failed");
        }
        Ok(Deactivated { intent_id })
    }

    /// US-208 TD-653 (`[USER]` 2026-12-12 "A"): Super Admin membatalkan undangan admin yang belum diterima.
    ///
    /// Satu transaksi beraudit tanpa panggilan Keycloak (KEPUTUSAN-125, ADR-030 butir 1): kunci tabel `rs_admin_role`
    /// (urutan sama dengan semua pengubah sub-peran), pelaku dibaca ulang sebagai Super Admin aktif (M-13), lalu baris
    /// akun sasaran dikunci `FOR UPDATE` sehingga aktivasi login pertama dan adopsi worker IdP pada saat yang sama
    /// (keduanya `UPDATE` berpenjaga status pada baris itu) berurutan dengan pembatalan: yang kalah melihat status
    /// baru dan tidak berlaku (undangan yang baru diterima = `3005` `invitation_already_accepted`). Semua sub-peran
    /// dicabut dan blind index NIK staf dikosongkan; E-10 `admin_invitation_cancelled` + E-11 per sub-peran.
    /// - `pending_provisioning`: akun dihapus lunak seketika (email bebas); job `create_user` yang tersisa ditolak
    ///   worker dan, bila pengguna Keycloak sempat dibuat, dihapus lewat kompensasi worker.
    /// - `pending_activation`: akun `inactive` (alasan [`admin_domain::INVITATION_CANCELLED`]) dan niat `delete_orphan`
    ///   tujuan `admin_invitation_cancellation` (asal: niat `create_user`); worker menghapus pengguna Keycloak (tautan
    ///   undangan tidak berlaku lagi) lalu menghapus lunak akunnya. Akun tanpa niat `create_user` (bootstrap/lama):
    ///   niat `disable_user` (pengguna Keycloak dinonaktifkan, akun tetap `inactive`).
    ///
    /// Penolakan aturan dicatat E-10 hasil gagal di transaksi tersendiri; pelaku bukan Super Admin juga ke security log.
    pub async fn cancel_invitation(
        &self,
        actor: &AdminActor,
        target: Uuid,
    ) -> Result<CancelledInvitation, IdentityError> {
        let actor_id = actor.account_id;
        let correlation_id = actor.correlation_id;
        let ctx = actor.context.clone();
        let now = self.clock.now();
        let clock = Arc::clone(&self.clock);
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                admin_repo::lock_admin_roles(conn).await?;
                let census = census(conn).await?;
                admin_domain::require_super_admin(&census, actor_id).map_err(Work::Rule)?;
                let row = admin_repo::lock_invitation(conn, target)
                    .await?
                    .ok_or(Work::NotFound)?;
                let path = admin_domain::plan_invitation_cancel(admin_domain::InvitationState {
                    status: &row.status,
                    status_reason: row.status_reason.as_deref(),
                    deleted: row.deleted,
                    delete_reason: row.delete_reason.as_deref(),
                })
                .map_err(|r| match r {
                    admin_domain::CancelRefusal::NotFound => Work::NotFound,
                    admin_domain::CancelRefusal::Rule(v) => Work::Rule(v),
                })?;
                // Sub-peran dibaca di bawah kunci tabel (semua pemberian/pencabutan memegang kunci yang sama).
                let roles = census
                    .get(target)
                    .map(|a| a.sub_roles.clone())
                    .unwrap_or_default();
                let actor = admin_actor(&census, actor_id)?;
                let mut events = Vec::new();
                for role in &roles {
                    admin_repo::revoke_role(
                        conn,
                        target,
                        *role,
                        actor_id,
                        admin_domain::INVITATION_CANCELLED,
                        now,
                    )
                    .await?;
                    events.push(revoke_event(&actor, target, *role, &ctx)?);
                }
                if row.has_staff_nik {
                    admin_repo::set_staff_nik(conn, target, None, Some(actor_id), now).await?;
                }
                let mut e = event(
                    EventCode::E10,
                    INVITATION_CANCEL_ACTION,
                    &actor,
                    target,
                    &ctx,
                )?;
                if row.has_staff_nik {
                    // Hanya nama field (PRD §7.3, US-201 AC8): NIK staf dikosongkan.
                    e = e.change(FieldChange::new("staff_nik", Some(Value::Bool(true)), None));
                }
                let reason =
                    Value::code(admin_domain::INVITATION_CANCELLED).map_err(|_| Work::Audit)?;
                let (intent_id, subject) = match path {
                    admin_domain::CancelPath::Provisioning => {
                        if !admin_repo::cancel_pending_provisioning(conn, target, actor_id, now)
                            .await?
                        {
                            return Err(Work::Rule(AdminRuleViolation::InvitationAccepted));
                        }
                        e = e.change(FieldChange::new("delete_reason", None, Some(reason)));
                        (None, None)
                    }
                    admin_domain::CancelPath::Activation => {
                        if !admin_repo::cancel_pending_activation(conn, target, actor_id, now)
                            .await?
                        {
                            return Err(Work::Rule(AdminRuleViolation::InvitationAccepted));
                        }
                        let origin = admin_repo::succeeded_create_intent(conn, target).await?;
                        let (kind, purpose) = match origin {
                            Some(_) => (
                                IdpJobKind::DeleteOrphan,
                                IntentPurpose::AdminInvitationCancellation,
                            ),
                            None => (IdpJobKind::DisableUser, IntentPurpose::AccountDeactivation),
                        };
                        let intent_id = record_intent(
                            conn,
                            &IntentRequest {
                                account_id: target,
                                realm: IdpRealm::Admin,
                                kind,
                                purpose,
                                origin_intent_id: origin,
                                actor: IntentActor {
                                    actor_type: ADMIN_ACCOUNT_TYPE,
                                    account_id: Some(actor_id),
                                },
                                correlation_id,
                            },
                            clock.as_ref(),
                        )
                        .await?;
                        e = e
                            .change(FieldChange::new(
                                "status",
                                Some(status_value(AccountStatus::PendingActivation)?),
                                Some(status_value(AccountStatus::Inactive)?),
                            ))
                            .change(FieldChange::changed("status_reason"));
                        (Some(intent_id), row.idp_subject.clone())
                    }
                };
                events.insert(0, e);
                Ok(((intent_id, subject), events))
            })
        })
        .await;
        let (intent_id, subject) = match result {
            Ok(v) => v,
            Err(AuditedTxError::Work(Work::Rule(v))) => {
                if v == AdminRuleViolation::ActorNotSuperAdmin {
                    security::access_denied(
                        Some(actor_id),
                        CANCEL_ROUTE,
                        AccessDenial::RoleNotAllowed,
                    );
                }
                self.record_rejected(
                    EventCode::E10,
                    INVITATION_CANCEL_ACTION,
                    actor_id,
                    target,
                    v,
                    &actor.context,
                )
                .await;
                return Err(v.into());
            }
            Err(e) => return Err(map_tx(e)),
        };
        if let Some(subject) = subject
            && !self.cache.account_changed(&subject).await
        {
            tracing::error!(account_id = %target, "admin_account_cache_refresh_failed");
        }
        Ok(CancelledInvitation { intent_id })
    }
}

fn validate_identity(email: &str, full_name: &str) -> Result<(String, String), IdentityError> {
    let mut errors = Vec::new();
    let e = admin_domain::normalize_email(email);
    if e.is_none() {
        errors.push(envelope::FieldError::new(
            "email",
            "invalid_format",
            "Format email tidak valid",
        ));
    }
    let n = admin_domain::normalize_full_name(full_name);
    if n.is_none() {
        errors.push(envelope::FieldError::new(
            "full_name",
            "invalid",
            "Nama lengkap wajib diisi, maksimal 200 karakter",
        ));
    }
    match (e, n) {
        (Some(e), Some(n)) => Ok((e, n)),
        _ => Err(IdentityError::Invalid(errors)),
    }
}

fn validate_approval(a: &BootstrapApproval) -> Result<(), IdentityError> {
    let ok = (1..=3).contains(&a.approver_entity_ids.len())
        && !a.approver_entity_ids.contains(&a.operator_entity_id);
    if ok {
        Ok(())
    } else {
        Err(IdentityError::field(
            "approval",
            "no_second_party",
            "Persetujuan orang kedua tidak sah",
        ))
    }
}

/// Aktivasi pertama admin saat login berhasil pertama di realm `admin` (dipanggil pengambil event
/// Keycloak di transaksi teraudit event itu). Mengembalikan event E-10 `admin_account_activated` bila akun
/// berpindah dari `pending_activation` ke `active`.
pub(super) async fn activate_on_first_login(
    conn: &mut PgConnection,
    account_id: Uuid,
    roles: Vec<Code>,
    context: &AuditContext,
    at: OffsetDateTime,
) -> Result<Option<AuditEvent>, ActivationError> {
    if !admin_repo::activate_pending_admin(conn, account_id, at)
        .await
        .map_err(ActivationError::Db)?
    {
        return Ok(None);
    }
    let build = || -> Result<AuditEvent, Work> {
        let actor = Actor::account(account_id, code("rs_admin")?, roles);
        Ok(event(
            EventCode::E10,
            "admin_account_activated",
            &actor,
            account_id,
            context,
        )?
        .change(FieldChange::new(
            "status",
            Some(status_value(AccountStatus::PendingActivation)?),
            Some(status_value(AccountStatus::Active)?),
        )))
    };
    build().map(Some).map_err(|_| ActivationError::Audit)
}

/// Galat aktivasi pertama.
#[derive(Debug)]
pub(super) enum ActivationError {
    /// Query gagal.
    Db(sqlx::Error),
    /// Event tidak dapat disusun.
    Audit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_policy_is_valid_and_has_no_personal_fields() {
        assert!(ADMIN_ACCOUNT_POLICY.validate().is_ok());
        for f in ADMIN_ACCOUNT_POLICY.fields() {
            assert!(!["email", "full_name"].contains(&f.name()), "{}", f.name());
        }
    }

    #[test]
    fn approval_needs_a_distinct_second_party() {
        let op = Uuid::from_u128(1);
        let ok = BootstrapApproval {
            operator_entity_id: op,
            approver_entity_ids: vec![Uuid::from_u128(2)],
        };
        assert!(validate_approval(&ok).is_ok());
        for bad in [
            vec![],
            vec![op],
            vec![Uuid::from_u128(2), op],
            vec![Uuid::from_u128(2); 4],
        ] {
            let a = BootstrapApproval {
                operator_entity_id: op,
                approver_entity_ids: bad,
            };
            assert!(validate_approval(&a).is_err());
        }
    }

    #[test]
    fn identity_validation_reports_each_field() {
        match validate_identity("bukan-email", " ") {
            Err(IdentityError::Invalid(e)) => {
                let fields: Vec<_> = e.iter().map(|x| x.field.as_str()).collect();
                assert_eq!(fields, ["email", "full_name"]);
            }
            other => panic!("{other:?}"),
        }
    }
}
