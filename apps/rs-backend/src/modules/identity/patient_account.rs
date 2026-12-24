//! Penonaktifan dan pengaktifan kembali akun pasien oleh admin Ruang Sehat (US-207 AC1, AC4; BR-060; KU-10;
//! ADR-030; audit E-10).
//!
//! **Siapa** (PRD US-207 AC1): Super Admin dan Layanan Pelanggan untuk akun pasien. Kebijakan rute menolak sub-peran
//! lain (`403`); use case membaca ulang sub-peran pelaku dari database di dalam transaksi (M-13).
//!
//! **Urutan** (tanpa panggilan Keycloak dari `api`, ADR-030 butir 1; KEPUTUSAN-125): satu transaksi beraudit mengunci
//! baris akun, memeriksa aturan, mengubah status dan alasan, mencatat E-10, lalu niat worker IdP beserta job-nya:
//! - **Nonaktifkan**: hanya akun `active`; status `inactive`, niat `disable_user` (tujuan `account_deactivation`).
//!   Sesudah commit entri cache akun disegarkan, sehingga permintaan berikutnya dengan token apa pun milik akun itu
//!   ditolak (`401` `2004`, KU-10 butir b; resolver akun membaca status dari PostgreSQL). Worker IdP lalu mencabut
//!   setiap sesi online di `session_revocation` (alasan `account_deactivated`), menonaktifkan pengguna Keycloak
//!   (login baru ditolak dengan pesan seragam, KU-10 butir a) dan mengakhiri sesinya.
//! - **Nonaktifkan lagi** (review keamanan US-207 BLOKIR-2): akun `inactive` yang niat `disable_user` terbarunya
//!   `failed` atau `rejected` (atau tidak pernah ada) belum pasti sesinya dicabut; admin dapat mencatat niat
//!   `disable_user` baru dengan alasan, status tetap `inactive` (E-10 `patient_account_deactivation_retried`).
//! - **Aktifkan kembali**: hanya akun `inactive` yang belum dianonimkan dan yang niat `disable_user` terbarunya
//!   `succeeded` (sesi lama sudah dicabut dan di-logout); status `active`, niat `enable_user` (tujuan
//!   `account_reactivation`). Worker IdP mencabut sisa sesi lalu mengaktifkan pengguna Keycloak hanya bila akun masih
//!   `active`.
//!
//! Alasan wajib (1–500 karakter) untuk kedua aksi dan disimpan di `account.status_reason`; audit hanya mencatat nama
//! field-nya (alasan dapat memuat data pribadi). US-207 AC3: penonaktifan akun `active` ditolak (`409` `3005`, alasan
//! `has_paid_open_order`) selama pasien punya pesanan terbayar yang belum selesai di penerima layanan mana pun
//! (klinik/lab "Terkonfirmasi" atau "Check-in", konsultasi "Terkonfirmasi" atau "Berlangsung"), dibaca lewat
//! `ordering::api` di transaksi yang sama sesudah baris akun dikunci (KEPUTUSAN-2661). Pesanan Menunggu pembayaran
//! tidak menghalangi. "Nonaktifkan lagi" (akun sudah nonaktif) tidak diperiksa: statusnya tidak berubah.

use super::admin_domain::normalize_reason;
use super::admin_service::AdminActor;
use super::domain::IdpRealm;
use super::email::normalize_email;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_service::{IntentActor, IntentRequest, record_intent};
use super::patient_account_repo::{self as repo, PatientAccountRow};
use super::service::AccountDirectory;
use crate::modules::ordering::api as ordering;
use crate::modules::profile::api as profile;
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Value, in_audited_tx,
};
use authn::Realm;
use envelope::{ApiError, FieldError, ResponseCode, codes};
use foundation::{Clock, CorrelationId, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::fmt;
use std::sync::Arc;

/// Sub-peran yang boleh menonaktifkan dan mengaktifkan kembali akun pasien (PRD US-207 AC1).
pub const PATIENT_ACCOUNT_MANAGERS: [&str; 2] = ["super_admin", "customer_service"];

/// Pola rute untuk security log.
const DEACTIVATE_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/deactivate";
const REACTIVATE_ROUTE: &str = "/backoffice/v1/patient-accounts/{account_id}/reactivate";
const SEARCH_ROUTE: &str = "/backoffice/v1/patient-account-searches";

/// Aksi E-10.
pub const DEACTIVATED_ACTION: &str = "patient_account_deactivated";
/// Aksi E-10.
pub const REACTIVATED_ACTION: &str = "patient_account_reactivated";
/// Aksi E-10: niat `disable_user` baru untuk akun yang sudah nonaktif (penonaktifan sebelumnya gagal atau ditolak).
pub const DEACTIVATION_RETRIED_ACTION: &str = "patient_account_deactivation_retried";

/// Kebijakan audit objek akun pasien: status sebagai kode, alasan hanya nama field.
static PATIENT_ACCOUNT_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "account",
    &[
        FieldRule::value("status"),
        FieldRule::value("account_type"),
        FieldRule::name_only("status_reason"),
    ],
);

/// Aturan yang dilanggar (arti bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatientStatusRule {
    /// Pelaku bukan Super Admin atau Layanan Pelanggan aktif (dibaca ulang dari database).
    ActorNotAllowed,
    /// Nonaktifkan: akun belum aktif (pendaftaran belum selesai) atau sudah nonaktif dengan penonaktifan yang tuntas.
    TargetNotActive,
    /// Aktifkan kembali: akun tidak nonaktif.
    TargetNotInactive,
    /// Worker IdP belum selesai memproses penonaktifan sebelumnya (coba sesaat lagi).
    DeactivationPending,
    /// Aktifkan kembali: penonaktifan sebelumnya gagal atau ditolak sehingga pencabutan sesi belum pasti; nonaktifkan
    /// lagi dulu.
    DeactivationIncomplete,
    /// Aktifkan kembali: data pribadi akun sudah dianonimkan.
    Anonymized,
    /// Nonaktifkan: pasien masih punya pesanan terbayar yang belum selesai (US-207 AC3, UP-41).
    HasPaidOpenOrder,
}

impl PatientStatusRule {
    /// Kode alasan tertutup untuk log.
    pub const fn reason_code(self) -> &'static str {
        match self {
            Self::ActorNotAllowed => "actor_not_allowed",
            Self::TargetNotActive => "target_not_active",
            Self::TargetNotInactive => "target_not_inactive",
            Self::DeactivationPending => "deactivation_pending",
            Self::DeactivationIncomplete => "deactivation_incomplete",
            Self::Anonymized => "anonymized",
            Self::HasPaidOpenOrder => "has_paid_open_order",
        }
    }
}

/// Galat use case akun pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatientAccountError {
    /// Aturan dilanggar (`403` atau `409` `3005`).
    Rule(PatientStatusRule),
    /// Akun pasien tidak ada (`404`).
    NotFound,
    /// Isian tidak valid (`422`).
    Invalid(Vec<FieldError>),
    /// Badan tidak dapat dibaca (`400`).
    BadRequest,
    /// Badan bukan JSON (`415`).
    UnsupportedMediaType,
    /// Badan terlalu besar (`413`).
    PayloadTooLarge,
    /// Database atau cache akun tidak tersedia (`503`).
    Unavailable,
    /// Pencatatan audit gagal; aksi dibatalkan (`500`).
    Audit,
}

impl fmt::Display for PatientAccountError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rule(r) => write!(f, "aturan akun pasien dilanggar: {}", r.reason_code()),
            Self::NotFound => f.write_str("akun pasien tidak ditemukan"),
            Self::Invalid(_) => f.write_str("isian tidak valid"),
            Self::BadRequest => f.write_str("permintaan tidak dapat dibaca"),
            Self::UnsupportedMediaType => f.write_str("jenis media tidak didukung"),
            Self::PayloadTooLarge => f.write_str("permintaan terlalu besar"),
            Self::Unavailable => f.write_str("layanan tidak tersedia"),
            Self::Audit => f.write_str("pencatatan audit gagal"),
        }
    }
}

impl std::error::Error for PatientAccountError {}

impl PatientAccountError {
    /// Kode tetap untuk log.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Rule(r) => r.reason_code(),
            Self::NotFound => "not_found",
            Self::Invalid(_) => "invalid",
            Self::BadRequest => "bad_request",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::PayloadTooLarge => "payload_too_large",
            Self::Unavailable => "unavailable",
            Self::Audit => "audit",
        }
    }
}

impl ApiError for PatientAccountError {
    fn response_code(&self) -> ResponseCode {
        match self {
            Self::Rule(PatientStatusRule::ActorNotAllowed) => codes::FORBIDDEN,
            Self::Rule(_) => codes::STATUS_CONFLICT,
            Self::NotFound => codes::NOT_FOUND,
            Self::Invalid(_) => codes::INVALID,
            Self::BadRequest => codes::BAD_REQUEST,
            Self::UnsupportedMediaType => codes::UNSUPPORTED_MEDIA_TYPE,
            Self::PayloadTooLarge => codes::PAYLOAD_TOO_LARGE,
            Self::Unavailable => codes::UNAVAILABLE,
            Self::Audit => codes::INTERNAL,
        }
    }

    fn field_errors(&self) -> &[FieldError] {
        match self {
            Self::Invalid(e) => e,
            _ => &[],
        }
    }
}

/// Keadaan penonaktifan akun nonaktif dari niat `disable_user` terbarunya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeactivationState {
    /// Worker IdP masih memproses.
    Processing,
    /// Pengguna Keycloak dinonaktifkan, sesi dicabut dan di-logout.
    Completed,
    /// Niat terbaru `failed` atau `rejected`, atau tidak pernah ada: pencabutan sesi belum pasti.
    Incomplete,
}

impl DeactivationState {
    /// Dari status niat `disable_user` terbaru (`None` = belum pernah ada niat).
    pub fn from_last(last: Option<&str>) -> Self {
        match last {
            Some("pending") => Self::Processing,
            Some("succeeded") => Self::Completed,
            _ => Self::Incomplete,
        }
    }
}

/// Bentuk penonaktifan yang diizinkan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeactivationKind {
    /// Akun aktif menjadi nonaktif.
    Fresh,
    /// Akun sudah nonaktif tetapi penonaktifan sebelumnya tidak tuntas: niat baru, status tetap.
    Retry,
}

/// Aturan murni nonaktifkan (tanpa I/O): akun `active`, atau akun `inactive` yang penonaktifan terakhirnya tidak
/// tuntas (dinonaktifkan lagi).
pub fn check_deactivation(row: &PatientAccountRow) -> Result<DeactivationKind, PatientStatusRule> {
    match row.status.as_str() {
        "active" => Ok(DeactivationKind::Fresh),
        "inactive" => match DeactivationState::from_last(row.last_deactivation.as_deref()) {
            DeactivationState::Incomplete => Ok(DeactivationKind::Retry),
            DeactivationState::Processing => Err(PatientStatusRule::DeactivationPending),
            DeactivationState::Completed => Err(PatientStatusRule::TargetNotActive),
        },
        _ => Err(PatientStatusRule::TargetNotActive),
    }
}

/// Aturan murni aktifkan kembali (tanpa I/O): hanya akun `inactive` yang belum dianonimkan dan yang niat
/// `disable_user` terbarunya `succeeded` (review keamanan US-207 BLOKIR-2: niat gagal atau ditolak berarti sesi lama
/// mungkin belum dicabut).
pub fn check_reactivation(row: &PatientAccountRow) -> Result<(), PatientStatusRule> {
    if row.status != "inactive" {
        return Err(PatientStatusRule::TargetNotInactive);
    }
    if row.anonymized {
        return Err(PatientStatusRule::Anonymized);
    }
    match DeactivationState::from_last(row.last_deactivation.as_deref()) {
        DeactivationState::Completed => Ok(()),
        DeactivationState::Processing => Err(PatientStatusRule::DeactivationPending),
        DeactivationState::Incomplete => Err(PatientStatusRule::DeactivationIncomplete),
    }
}

enum Work {
    Rule(PatientStatusRule),
    NotFound,
    Db,
    Audit,
}

impl From<sqlx::Error> for Work {
    fn from(_: sqlx::Error) -> Self {
        Self::Db
    }
}

fn code(s: &str) -> Result<Code, Work> {
    Code::new(s).map_err(|_| Work::Audit)
}

fn map_tx(e: AuditedTxError<Work>) -> PatientAccountError {
    match e {
        AuditedTxError::Work(Work::Rule(r)) => PatientAccountError::Rule(r),
        AuditedTxError::Work(Work::NotFound) => PatientAccountError::NotFound,
        AuditedTxError::Work(Work::Db) | AuditedTxError::Database { .. } => {
            PatientAccountError::Unavailable
        }
        AuditedTxError::Work(Work::Audit) | AuditedTxError::Audit(_) => PatientAccountError::Audit,
    }
}

fn invalid_reason() -> PatientAccountError {
    PatientAccountError::Invalid(vec![FieldError::new(
        "reason",
        "invalid",
        "Alasan wajib diisi, maksimal 500 karakter",
    )])
}

/// Hasil perubahan status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusChanged {
    /// Niat worker IdP yang dicatat.
    pub intent_id: Uuid,
}

/// Arah perubahan status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Direction {
    Deactivate,
    Reactivate,
}

impl Direction {
    fn route_pattern(self) -> &'static str {
        match self {
            Self::Deactivate => DEACTIVATE_ROUTE,
            Self::Reactivate => REACTIVATE_ROUTE,
        }
    }
}

/// Use case akun pasien untuk backoffice.
pub struct PatientAccounts<'a> {
    pool: &'a PgPool,
    clock: Arc<dyn Clock>,
    directory: &'a AccountDirectory,
}

impl<'a> PatientAccounts<'a> {
    /// Use case dengan penyegar cache akun (wajib: tanpa penyegaran, entri cache lama dapat meloloskan token sampai TTL).
    pub fn new(pool: &'a PgPool, clock: Arc<dyn Clock>, directory: &'a AccountDirectory) -> Self {
        Self {
            pool,
            clock,
            directory,
        }
    }

    async fn require_actor(&self, actor: Uuid, route: &str) -> Result<(), PatientAccountError> {
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| PatientAccountError::Unavailable)?;
        let allowed = repo::actor_allowed(&mut conn, actor, &PATIENT_ACCOUNT_MANAGERS)
            .await
            .map_err(|_| PatientAccountError::Unavailable)?;
        if allowed {
            Ok(())
        } else {
            security::access_denied(Some(actor), route, AccessDenial::RoleNotAllowed);
            Err(PatientAccountError::Rule(
                PatientStatusRule::ActorNotAllowed,
            ))
        }
    }

    /// Mencari akun pasien dengan email persis (tanpa pencarian sebagian, supaya staf tidak dapat menelusuri daftar
    /// pasien). Hanya membaca, tanpa audit (email akun bukan data sensitif E-05).
    pub async fn search(
        &self,
        actor: Uuid,
        raw_email: &str,
    ) -> Result<Vec<PatientAccountRow>, PatientAccountError> {
        let email = normalize_email(raw_email).ok_or_else(|| {
            PatientAccountError::Invalid(vec![FieldError::new(
                "email",
                "invalid_format",
                "Email tidak valid",
            )])
        })?;
        self.require_actor(actor, SEARCH_ROUTE).await?;
        let mut conn = self
            .pool
            .acquire()
            .await
            .map_err(|_| PatientAccountError::Unavailable)?;
        repo::find_by_email(&mut conn, &email)
            .await
            .map_err(|_| PatientAccountError::Unavailable)
    }

    /// US-207 AC1: menonaktifkan akun pasien dengan alasan.
    pub async fn deactivate(
        &self,
        actor: &AdminActor,
        target: Uuid,
        reason: &str,
    ) -> Result<StatusChanged, PatientAccountError> {
        self.change(actor, target, reason, Direction::Deactivate)
            .await
    }

    /// US-207 AC4: mengaktifkan kembali akun pasien nonaktif dengan alasan.
    pub async fn reactivate(
        &self,
        actor: &AdminActor,
        target: Uuid,
        reason: &str,
    ) -> Result<StatusChanged, PatientAccountError> {
        self.change(actor, target, reason, Direction::Reactivate)
            .await
    }

    async fn change(
        &self,
        actor: &AdminActor,
        target: Uuid,
        reason: &str,
        direction: Direction,
    ) -> Result<StatusChanged, PatientAccountError> {
        let reason = normalize_reason(reason).ok_or_else(invalid_reason)?;
        let actor_id = actor.account_id;
        let correlation_id: CorrelationId = actor.correlation_id;
        let ctx: AuditContext = actor.context.clone();
        let now = self.clock.now();
        let clock = Arc::clone(&self.clock);
        // US-207 AC3: ID pasien dibaca lewat `profile::api` (modul pemilik tabel `patient`) sebelum transaksi; hubungan
        // akun-pasien tidak berubah, jadi aman. Hanya penonaktifan yang memerlukannya.
        let patient_id = match direction {
            Direction::Deactivate => profile::patient_id_of_account(self.pool, target)
                .await
                .map_err(|_| PatientAccountError::Unavailable)?,
            Direction::Reactivate => None,
        };
        let result = in_audited_tx(self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                // Hak pelaku dibaca ulang di transaksi (M-13); sub-peran yang baru dicabut tidak lolos lewat cache.
                let roles = admin_roles(conn, actor_id).await?;
                if roles.is_empty() {
                    return Err(Work::Rule(PatientStatusRule::ActorNotAllowed));
                }
                let locked = repo::lock_patient(conn, target)
                    .await?
                    .ok_or(Work::NotFound)?;
                let mut retry = false;
                let (from, to, kind, purpose, action) = match direction {
                    Direction::Deactivate => {
                        match check_deactivation(&locked.row).map_err(Work::Rule)? {
                            DeactivationKind::Fresh => {
                                // US-207 AC3: ditolak selama ada pesanan terbayar yang belum selesai (klinik/lab
                                // "Terkonfirmasi" atau "Check-in", konsultasi "Terkonfirmasi" atau "Berlangsung").
                                // Baris akun sudah terkunci; pesanan Menunggu pembayaran tidak menghalangi.
                                if let Some(patient_id) = patient_id
                                    && ordering::patient_has_paid_open_order_in_tx(conn, patient_id)
                                        .await
                                        .map_err(|e| {
                                            tracing::error!(error = %e, "patient_account_order_check_failed");
                                            Work::Db
                                        })?
                                {
                                    return Err(Work::Rule(PatientStatusRule::HasPaidOpenOrder));
                                }
                                (
                                    "active",
                                    "inactive",
                                    IdpJobKind::DisableUser,
                                    IntentPurpose::AccountDeactivation,
                                    DEACTIVATED_ACTION,
                                )
                            }
                            DeactivationKind::Retry => {
                                retry = true;
                                (
                                    "inactive",
                                    "inactive",
                                    IdpJobKind::DisableUser,
                                    IntentPurpose::AccountDeactivation,
                                    DEACTIVATION_RETRIED_ACTION,
                                )
                            }
                        }
                    }
                    Direction::Reactivate => {
                        check_reactivation(&locked.row).map_err(Work::Rule)?;
                        (
                            "inactive",
                            "active",
                            IdpJobKind::EnableUser,
                            IntentPurpose::AccountReactivation,
                            REACTIVATED_ACTION,
                        )
                    }
                };
                let subject = locked
                    .idp_subject
                    .clone()
                    .ok_or(Work::Rule(match direction {
                        Direction::Deactivate => PatientStatusRule::TargetNotActive,
                        Direction::Reactivate => PatientStatusRule::TargetNotInactive,
                    }))?;
                let written = if retry {
                    repo::set_inactive_reason(conn, target, &reason, actor_id, now).await?
                } else {
                    repo::set_status(conn, target, from, to, &reason, actor_id, now).await?
                };
                if !written {
                    return Err(Work::Rule(match direction {
                        Direction::Deactivate => PatientStatusRule::TargetNotActive,
                        Direction::Reactivate => PatientStatusRule::TargetNotInactive,
                    }));
                }
                let intent_id = record_intent(
                    conn,
                    &IntentRequest {
                        account_id: target,
                        realm: IdpRealm::Pasien,
                        kind,
                        purpose,
                        origin_intent_id: None,
                        actor: IntentActor {
                            actor_type: "rs_admin",
                            account_id: Some(actor_id),
                        },
                        correlation_id,
                    },
                    clock.as_ref(),
                )
                .await
                .map_err(|e| {
                    tracing::error!(error = %e, "patient_account_idp_intent_failed");
                    Work::Db
                })?;
                let actor = Actor::account(actor_id, code("rs_admin")?, roles);
                let mut e = AuditEvent::new(
                    EventCode::E10,
                    code(action)?,
                    actor,
                    ObjectRef::with_uuid(&PATIENT_ACCOUNT_POLICY, target),
                )
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "account_type",
                    None,
                    Some(Value::code("patient").map_err(|_| Work::Audit)?),
                ));
                if !retry {
                    e = e.change(FieldChange::new(
                        "status",
                        Some(Value::code(from).map_err(|_| Work::Audit)?),
                        Some(Value::code(to).map_err(|_| Work::Audit)?),
                    ));
                }
                let e = e.change(FieldChange::changed("status_reason"));
                Ok(((subject, intent_id), vec![e]))
            })
        })
        .await;
        let (subject, intent_id) = match result {
            Ok(v) => v,
            Err(AuditedTxError::Work(Work::Rule(PatientStatusRule::ActorNotAllowed))) => {
                security::access_denied(
                    Some(actor_id),
                    direction.route_pattern(),
                    AccessDenial::RoleNotAllowed,
                );
                return Err(PatientAccountError::Rule(
                    PatientStatusRule::ActorNotAllowed,
                ));
            }
            Err(e) => return Err(map_tx(e)),
        };
        // KU-10 "berikutnya": entri cache ditimpa dari PostgreSQL sebelum sukses dikembalikan ke pelaku. Gagal = entri
        // lama hidup paling lama TTL cache (30 detik); dicatat untuk peringatan (ADR-011 butir 8).
        if self
            .directory
            .refresh_account(Realm::Pasien, &subject)
            .await
            .is_err()
        {
            tracing::error!(account_id = %target, "patient_account_cache_refresh_failed");
        }
        Ok(StatusChanged { intent_id })
    }
}

/// Sub-peran pelaku yang berhak (kode audit), dibaca di transaksi. Kosong = tidak berhak.
async fn admin_roles(conn: &mut sqlx::PgConnection, actor: Uuid) -> Result<Vec<Code>, Work> {
    if !repo::actor_allowed(conn, actor, &PATIENT_ACCOUNT_MANAGERS).await? {
        return Ok(Vec::new());
    }
    let roles = repo::actor_roles(conn, actor).await?;
    roles.iter().map(|r| code(r)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::OffsetDateTime;

    fn row(status: &str, anonymized: bool) -> PatientAccountRow {
        PatientAccountRow {
            id: Uuid::from_u128(1),
            email: "pasien.sintetis@contoh.invalid".into(),
            full_name: None,
            status: status.into(),
            status_reason: None,
            status_changed_at: OffsetDateTime::UNIX_EPOCH,
            created_at: OffsetDateTime::UNIX_EPOCH,
            anonymized,
            last_deactivation: None,
        }
    }

    fn inactive(last: Option<&str>, anonymized: bool) -> PatientAccountRow {
        PatientAccountRow {
            last_deactivation: last.map(str::to_string),
            ..row("inactive", anonymized)
        }
    }

    // trace: US-207 AC1 (akun aktif dinonaktifkan; akun nonaktif hanya dinonaktifkan lagi bila penonaktifan terakhir
    // gagal, ditolak, atau tidak pernah ada; review keamanan US-207 BLOKIR-2)
    #[test]
    fn deactivation_requires_active_or_an_incomplete_previous_deactivation() {
        assert_eq!(
            check_deactivation(&row("active", false)),
            Ok(DeactivationKind::Fresh)
        );
        for s in ["pending_activation", "pending_provisioning"] {
            assert_eq!(
                check_deactivation(&row(s, false)),
                Err(PatientStatusRule::TargetNotActive),
                "{s}"
            );
        }
        for last in [Some("failed"), Some("rejected"), None] {
            assert_eq!(
                check_deactivation(&inactive(last, false)),
                Ok(DeactivationKind::Retry),
                "{last:?}"
            );
        }
        assert_eq!(
            check_deactivation(&inactive(Some("succeeded"), false)),
            Err(PatientStatusRule::TargetNotActive)
        );
        assert_eq!(
            check_deactivation(&inactive(Some("pending"), false)),
            Err(PatientStatusRule::DeactivationPending)
        );
    }

    // trace: US-207 AC4 (hanya akun nonaktif, belum dianonimkan, dengan penonaktifan terakhir yang tuntas; NEG: niat
    // gagal atau ditolak = sesi lama belum pasti dicabut, review keamanan US-207 BLOKIR-2)
    #[test]
    fn reactivation_requires_inactive_completed_deactivation_and_not_anonymized() {
        assert_eq!(
            check_reactivation(&inactive(Some("succeeded"), false)),
            Ok(())
        );
        for s in ["active", "pending_activation", "pending_provisioning"] {
            assert_eq!(
                check_reactivation(&row(s, false)),
                Err(PatientStatusRule::TargetNotInactive),
                "{s}"
            );
        }
        assert_eq!(
            check_reactivation(&inactive(Some("succeeded"), true)),
            Err(PatientStatusRule::Anonymized)
        );
        assert_eq!(
            check_reactivation(&inactive(Some("pending"), false)),
            Err(PatientStatusRule::DeactivationPending)
        );
        for last in [Some("failed"), Some("rejected"), None] {
            assert_eq!(
                check_reactivation(&inactive(last, false)),
                Err(PatientStatusRule::DeactivationIncomplete),
                "{last:?}"
            );
        }
    }

    #[test]
    fn audit_policy_records_reason_name_only_and_no_identifier() {
        assert!(PATIENT_ACCOUNT_POLICY.validate().is_ok());
        let dump = format!("{:?}", row("active", false));
        assert!(!dump.contains("pasien.sintetis"));
    }

    #[test]
    fn error_codes_map_to_registered_responses() {
        assert_eq!(
            PatientAccountError::Rule(PatientStatusRule::ActorNotAllowed)
                .response_code()
                .as_str(),
            "2003"
        );
        for r in [
            PatientStatusRule::TargetNotActive,
            PatientStatusRule::TargetNotInactive,
            PatientStatusRule::DeactivationPending,
            PatientStatusRule::DeactivationIncomplete,
            PatientStatusRule::Anonymized,
            PatientStatusRule::HasPaidOpenOrder,
        ] {
            assert_eq!(
                PatientAccountError::Rule(r).response_code().as_str(),
                "3005"
            );
        }
    }
}
