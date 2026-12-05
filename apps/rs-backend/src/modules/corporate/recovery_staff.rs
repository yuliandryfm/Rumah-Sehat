//! Use case pemulihan akses HR korporat, jalur petugas backoffice (A32-T13b bagian 3; rancangan §3.3, §3.5–§3.7,
//! R2.4, R2.7, R3.2; ADR-032 butir 7.3 dan 12). Pola reference implementation US-201: handler
//! (`recovery_staff_http.rs`) → fungsi di sini → `recovery_staff_repo`/`recovery_repo` → `status-flow`, semua tulisan
//! di satu `audit::in_audited_tx`, panggilan Transit sebelum transaksi.
//!
//! - **Peran (`[USER]` Q-02 A, KEPUTUSAN-920)**: Layanan Pelanggan mencatat permintaan, mengambil, dan memverifikasi;
//!   Verifikator membuka bukti kewenangan, menyetujui, menolak, dan menutup sebagai penyalahgunaan; keduanya membaca
//!   antrean/detail dan membatalkan. Super Admin dan sub-peran lain `403` (middleware).
//! - **Pemisahan tugas (`3117`)**: pemverifikasi bukan pencatat permintaan, penyetuju bukan pemverifikasi, pencatat,
//!   atau pemohon (lapis DB `ck_car_verification_not_intake`, `ck_car_approval_two_person`), dan email akun petugas
//!   tidak sama dengan email akun HR target setelah dinormalisasi (`[USER]` Q-04 A, cakupan terbatas KEPUTUSAN-940)
//!   untuk setiap aksi petugas yang mengubah permintaan.
//! - **J1/J3 (KEPUTUSAN-905, -918, -951)**: J1 menunjuk konfirmasi rekan permintaan yang sama, saksi masih anggota
//!   aktif dengan keanggotaan lebih dulu dari permintaan. J3 hanya bila tidak ada HR aktif lain (dihitung apa adanya)
//!   atau jendela rekan lewat (`3120`), nomor kantor tidak dikoreksi dalam jendela (`3118`), dan pemohon pendaftar
//!   berkas (`3119`); persetujuan J3 wajib pembukaan bukti oleh penyetuju sendiri sesudah verifikasi (DB FK).
//! - **Bukti terikat (KEPUTUSAN-931; review DBA r2 butir 1)**: `verified` mengikat verifikasi `confirmed` yang baru
//!   dicatat; persetujuan memakai verifikasi yang terikat di proyeksi (bukan yang terbaru), dan bukti `approved`
//!   (`verification_id`, `approval_id`) diambil dari baris persetujuan yang tersimpan.
//! - **Urutan kunci (KEPUTUSAN-934, -955)**: keanggotaan (`FOR SHARE`, pemohon lalu saksi), perusahaan
//!   (`FOR NO KEY UPDATE`), proyeksi (`FOR UPDATE`), job.
//! - **Email (KEPUTUSAN-911)**: email akun HR selalu tersamar di layar petugas; pencocokan dilakukan server.
//! - **Audit (ADR-005)**: E-04 per aksi (aktor akun + sub-peran), hanya field kode; E-05 sebelum isian pemohon atau
//!   nama penerima telepon didekripsi (pengecualian sempit KEPUTUSAN-941); aksi yang ditolak aturan pemulihan dicatat
//!   E-04 hasil gagal di transaksi tersendiri.
//! - **Batas laju (KEPUTUSAN-936, -953)**: pencatatan permintaan dan verifikasi memakai pembatas per akun petugas,
//!   tidak berbagi anggaran formulir publik.

use super::domain::QueueCursor;
use super::recovery_corporate::{
    OWNER_SESSION_REASON, PEER_CANCELLED_REASON, PEER_REJECTED_REASON, mask_email,
};
use super::recovery_domain::{
    ACCOUNT_WINDOW, Actor as FlowActor, Channel, NAME_MAX_CHARS, NOTE_MAX_CHARS, OPEN_PER_COMPANY,
    REQUESTS_PER_ACCOUNT_WINDOW, ReasonCode, RecoveryStatus, normalize_text,
};
use super::recovery_repo::{self as repo, EventDetails, Evidence, NewRequest, RepoError};
use super::recovery_service::{
    CorporateRecoveryServices, EXECUTE_DEDUPE_PURPOSE, OWNER_TOKEN_REASON, RecoveryError,
    cancel_execute_job, enqueue_cancel_notice, enqueue_kind_notice, enqueue_notice, transition,
};
use super::recovery_staff_repo::{self as staff_repo, NewApproval, NewVerification};
use crate::modules::identity::api::{
    RecoveryAccount, corporate_hr_account_by_email, normalize_hr_email, recovery_accounts,
};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, DownloadTxHook, FileAccess, FileError,
    FileStorage, UploadPurpose,
};
use crate::rate_limit::Verdict;
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange,
    FieldRule, ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, EncryptionContext, insert_data_key,
    load_data_key, secret_bytes,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, Sensitive, Uuid, new_id};
use platform_jobs::{DedupeKey, JobPayload, JobType, MaxAttempts, NewJob, enqueue};
use sqlx::{PgConnection, PgPool};
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Jenis job eksekusi pemulihan (masa tunggu sejak persetujuan, KEPUTUSAN-908); handler dibangun di A32-T13b bagian 3d.
pub const EXECUTE_JOB_TYPE: &str = "corporate_recovery_execute";
/// Kunci payload job eksekusi.
pub(super) const EXECUTE_REQUEST_KEY: &str = "request_id";
const EXECUTE_MAX_ATTEMPTS: i16 = 10;

/// Objek event petugas: permintaan pemulihan; hanya field kode (ADR-005). Jenis objek sama dengan jalur publik dan
/// HR, dengan tambahan rute dan hasil verifikasi.
static STAFF_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    audit::CORPORATE_ACCESS_RECOVERY_OBJECT_TYPE,
    &[
        FieldRule::value("channel"),
        FieldRule::value("reason_code"),
        FieldRule::value("status"),
        FieldRule::value("route"),
        FieldRule::value("outcome"),
    ],
);
static ATTEMPT_POLICY: ObjectPolicy =
    ObjectPolicy::non_clinical("corporate_access_recovery_attempt", &[]);

const DETAIL_OPENED_ACTION: &str = "corporate_access_recovery_detail_opened";
const RECORDED_ACTION: &str = "corporate_access_recovery_requested";
const REFUSED_ACTION: &str = "corporate_access_recovery_request_refused";
const CLAIMED_ACTION: &str = "corporate_access_recovery_claimed";
const VERIFIED_ACTION: &str = "corporate_access_recovery_verification_recorded";
const APPROVED_ACTION: &str = "corporate_access_recovery_approved";
const REJECTED_ACTION: &str = "corporate_access_recovery_rejected";
const CLOSED_ACTION: &str = "corporate_access_recovery_closed_as_abuse";
const CANCELLED_ACTION: &str = "corporate_access_recovery_cancelled";

const STAFF_CANCELLED_REASON: &str = "staff_cancelled";
const ABUSE_REASON: &str = "abuse";

/// Pola rute (security log dan audit).
pub(super) const PROOF_ROUTE: &str =
    "/backoffice/v1/corporate-access-recovery-requests/{request_id}/authority-proof-url";

/// Alasan penolakan Verifikator (daftar tertutup teknis, KEPUTUSAN-957; daftar bisnis final `[TIDAK DIKETAHUI]`,
/// menunggu SOP A32-T16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RejectReason {
    VerificationFailed,
    IdentityMismatch,
    Duplicate,
    Other,
}

impl RejectReason {
    #[cfg(test)]
    pub(super) const ALL: [Self; 4] = [
        Self::VerificationFailed,
        Self::IdentityMismatch,
        Self::Duplicate,
        Self::Other,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::VerificationFailed => "verification_failed",
            Self::IdentityMismatch => "identity_mismatch",
            Self::Duplicate => "duplicate",
            Self::Other => "other",
        }
    }
}

/// Rute verifikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Route {
    J1,
    J3,
}

impl Route {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::J1 => "j1",
            Self::J3 => "j3",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "j1" => Some(Self::J1),
            "j3" => Some(Self::J3),
            _ => None,
        }
    }
}

/// Ketergantungan satu pemanggilan use case petugas.
pub(super) struct StaffCtx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) services: &'a CorporateRecoveryServices,
    pub(super) files: &'a FileStorage,
}

fn code(v: &str) -> Result<Code, RecoveryError> {
    Code::new(v).map_err(|_| RecoveryError::Internal("audit_code"))
}

fn code_value(v: &str) -> Result<Value, RecoveryError> {
    Value::code(v).map_err(|_| RecoveryError::Internal("audit_value"))
}

fn ip(principal: &Principal) -> Result<IpAddr, RecoveryError> {
    principal
        .client_ip()
        .ok_or(RecoveryError::Internal("client_ip"))
}

fn audit_ctx(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

/// Aktor audit petugas: akun + sub-peran (rancangan R2.10 butir 11).
fn staff_actor(principal: &Principal) -> Result<AuditActor, RecoveryError> {
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AuditActor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

fn audited<T>(r: Result<T, AuditedTxError<RecoveryError>>) -> Result<T, RecoveryError> {
    r.map_err(|e| match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => RecoveryError::Internal("audit"),
        AuditedTxError::Database { .. } => RecoveryError::Unavailable,
    })
}

fn repo_err(e: RepoError) -> RecoveryError {
    super::recovery_service::repo_error(e)
}

fn crypto_err(e: CryptoError) -> RecoveryError {
    tracing::warn!(error = %e, "corporate_recovery_crypto_failed");
    RecoveryError::Unavailable
}

fn transition_err(e: status_flow::TransitionError<RecoveryStatus, RepoError>) -> RecoveryError {
    match e {
        status_flow::TransitionError::NotAllowed { .. } => RecoveryError::StatusConflict,
        other => super::recovery_service::transition_error(other),
    }
}

/// Alasan kode E-04 hasil gagal untuk penolakan aturan pemulihan.
fn refusal_reason(e: &RecoveryError) -> Option<&'static str> {
    match e {
        RecoveryError::SeparationOfDuties => Some("separation_of_duties"),
        RecoveryError::OfficePhoneRecentlyChanged => Some("office_phone_recently_changed"),
        RecoveryError::NotRegistrant => Some("not_registrant"),
        RecoveryError::PeerConfirmationPending => Some("peer_confirmation_pending"),
        _ => None,
    }
}

/// E-04 hasil gagal untuk aksi petugas yang ditolak aturan pemulihan (transaksi tersendiri; galat hanya ke log).
async fn record_refused_action(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    action: &'static str,
    request_id: Uuid,
    client_id: Uuid,
    e: &RecoveryError,
) {
    let Some(reason) = refusal_reason(e) else {
        return;
    };
    let Ok(ip) = ip(principal) else { return };
    let event = staff_actor(principal).and_then(|actor| {
        Ok(AuditEvent::new(
            EventCode::E04,
            code(action)?,
            actor,
            ObjectRef::with_uuid(&STAFF_POLICY, request_id),
        )
        .tenant(client_id)
        .outcome(Outcome::failure(code(reason)?))
        .context(&audit_ctx(principal, ip)))
    });
    let Ok(event) = event else { return };
    let r = in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await;
    if r.is_err() {
        tracing::error!(action, "corporate_recovery_staff_refusal_audit_failed");
    }
}

fn staff_limit(ctx: &StaffCtx<'_>, principal: &Principal) -> Result<(), RecoveryError> {
    match ctx.services.staff_limiter.check(principal.account_id()) {
        Verdict::Allowed => Ok(()),
        _ => {
            observability::security::rate_limited(
                Some(principal.account_id()),
                "/backoffice/v1/corporate-access-recovery-requests",
            );
            Err(RecoveryError::RateLimited)
        }
    }
}

/// Email akun petugas (ternormalisasi) untuk pemeriksaan "staf terkait" (KEPUTUSAN-940).
async fn staff_email(
    conn: &mut PgConnection,
    staff: Uuid,
) -> Result<Option<String>, RecoveryError> {
    let accounts = recovery_accounts(conn, &[staff])
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    Ok(accounts
        .first()
        .and_then(|a| normalize_hr_email(a.email.expose())))
}

/// Benar bila email akun petugas sama dengan email akun HR `hr` setelah dinormalisasi.
async fn related_to_staff(
    conn: &mut PgConnection,
    staff: Uuid,
    hr: Uuid,
) -> Result<bool, RecoveryError> {
    let Some(mine) = staff_email(conn, staff).await? else {
        return Ok(false);
    };
    let accounts = recovery_accounts(conn, &[hr])
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    Ok(accounts
        .first()
        .and_then(|a| normalize_hr_email(a.email.expose()))
        .is_some_and(|theirs| theirs == mine))
}

/// DEK wadah permintaan (sebelum transaksi, KEPUTUSAN-125). `None` bila DEK sudah dimusnahkan.
async fn open_key(
    pool: &PgPool,
    services: &CorporateRecoveryServices,
    request_id: Uuid,
    data_key_id: Uuid,
) -> Result<Option<DataKey>, RecoveryError> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_err)?
        .ok_or(RecoveryError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    let key = services
        .keyring
        .open_data_key(
            &record,
            Container::new(ContainerType::CorporateAccessRecovery, request_id),
        )
        .await
        .map_err(crypto_err)?;
    Ok(Some(key))
}

fn open_text(
    key: Option<&DataKey>,
    context: EncryptionContext,
    row_id: Uuid,
    enc: &[u8],
) -> Result<Option<Sensitive<String>>, RecoveryError> {
    let Some(key) = key else { return Ok(None) };
    let plain = key.open(context, row_id, enc).map_err(crypto_err)?;
    String::from_utf8(plain.expose().to_vec())
        .map(|s| Some(Sensitive::new(s)))
        .map_err(|_| RecoveryError::Internal("utf8"))
}

// --- Antrean ------------------------------------------------------------------------------------------------------

/// Satu baris antrean (tanpa isian terdekripsi; email tersamar).
#[derive(Debug)]
pub(super) struct QueueItemView {
    pub(super) request_id: Uuid,
    pub(super) status: RecoveryStatus,
    pub(super) channel: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_legal_name: String,
    pub(super) requester_email_masked: String,
    pub(super) last_reason_code: Option<String>,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

const DEFAULT_PAGE: i64 = 20;
const MAX_PAGE: i64 = 100;

/// Kode alasan riwayat status yang menandai permintaan "perlu diselidiki" (TD-251, rancangan A32-T15 K-10,
/// KEPUTUSAN-1044): penolakan rekan (R2.2, F15), pembatalan rekan, dan pembatalan pemilik lewat tautan email atau
/// member area (ADR-032 butir 7.3: pembatalan "menandai akun"). Ditetapkan server, bukan parameter bebas klien.
pub(super) const INVESTIGATE_REASON_CODES: [&str; 4] = [
    PEER_REJECTED_REASON,
    PEER_CANCELLED_REASON,
    OWNER_TOKEN_REASON,
    OWNER_SESSION_REASON,
];

/// Antrean petugas, urut `updated_at` naik (KEPUTUSAN-954). `investigate` = hanya permintaan yang kode alasan
/// terakhirnya ada di [`INVESTIGATE_REASON_CODES`]; dapat digabung dengan `status`, urutan dan cursor sama.
pub(super) async fn queue(
    ctx: &StaffCtx<'_>,
    status: Option<RecoveryStatus>,
    investigate: bool,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<QueueItemView>, Meta), RecoveryError> {
    let limit = match limit {
        None => DEFAULT_PAGE,
        Some(n) if (1..=MAX_PAGE).contains(&n) => n,
        Some(_) => {
            return Err(RecoveryError::Validation(vec![FieldError::new(
                "limit",
                "out_of_range",
                "Jumlah item harus 1 sampai 100",
            )]));
        }
    };
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let reason_codes: Option<Vec<String>> = investigate.then(|| {
        INVESTIGATE_REASON_CODES
            .iter()
            .map(|c| (*c).to_owned())
            .collect()
    });
    let mut rows = staff_repo::staff_queue(
        &mut conn,
        status.map(RecoveryStatus::as_str),
        reason_codes.as_deref(),
        cursor.map(|c| (c.submitted_at, c.id)),
        limit.saturating_add(1),
    )
    .await
    .map_err(repo_err)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| RecoveryError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.updated_at, r.request_id).encode())
    } else {
        None
    };
    let ids: Vec<Uuid> = rows.iter().map(|r| r.hr_account_id).collect();
    let accounts = recovery_accounts(&mut conn, &ids)
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let items = rows
        .into_iter()
        .map(|r| {
            let email = accounts
                .iter()
                .find(|a| a.id == r.hr_account_id)
                .map_or_else(|| "***".to_owned(), |a| mask_email(a.email.expose()));
            Ok(QueueItemView {
                request_id: r.request_id,
                status: RecoveryStatus::parse(&r.status)
                    .ok_or(RecoveryError::Internal("corrupt_row"))?,
                channel: r.channel,
                corporate_client_id: r.corporate_client_id,
                corporate_legal_name: r.legal_name,
                requester_email_masked: email,
                last_reason_code: r.last_reason_code,
                created_at: r.created_at,
                updated_at: r.updated_at,
            })
        })
        .collect::<Result<Vec<_>, RecoveryError>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

// --- Detail -------------------------------------------------------------------------------------------------------

/// Jawaban rekan untuk petugas (tanpa identitas rekan).
#[derive(Debug)]
pub(super) struct PeerView {
    pub(super) id: Uuid,
    pub(super) response: String,
    pub(super) created_at: OffsetDateTime,
}

/// Verifikasi untuk petugas.
pub(super) struct VerificationView {
    pub(super) id: Uuid,
    pub(super) route: String,
    pub(super) outcome: String,
    pub(super) verified_by_me: bool,
    pub(super) bound: bool,
    pub(super) contact_name: Option<Sensitive<String>>,
    pub(super) note: Option<Sensitive<String>>,
    pub(super) created_at: OffsetDateTime,
}

impl fmt::Debug for VerificationView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerificationView")
            .field("id", &self.id)
            .field("route", &self.route)
            .field("outcome", &self.outcome)
            .finish_non_exhaustive()
    }
}

/// Riwayat status untuk petugas.
#[derive(Debug)]
pub(super) struct HistoryView {
    pub(super) version: i32,
    pub(super) from_status: Option<String>,
    pub(super) to_status: String,
    pub(super) reason_code: Option<String>,
    pub(super) actor_type: String,
    pub(super) created_at: OffsetDateTime,
}

/// Detail permintaan untuk petugas. Isian pemohon diberi label "belum diverifikasi" di DTO (rancangan R2.5).
pub(super) struct DetailView {
    pub(super) request_id: Uuid,
    pub(super) status: RecoveryStatus,
    pub(super) channel: String,
    pub(super) reason_code: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) requester_input_name: Option<Sensitive<String>>,
    pub(super) requester_input_note: Option<Sensitive<String>>,
    pub(super) account_display: String,
    pub(super) account_email_masked: String,
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_legal_name: String,
    /// Hanya untuk Layanan Pelanggan (telepon balik J2); tidak masuk audit.
    pub(super) office_phone: Option<Sensitive<String>>,
    pub(super) other_active_hr: i64,
    pub(super) j3_available_at: OffsetDateTime,
    pub(super) office_phone_recently_changed: bool,
    pub(super) requester_is_registrant: bool,
    pub(super) recorded_by_me: bool,
    pub(super) peers: Vec<PeerView>,
    pub(super) verifications: Vec<VerificationView>,
    pub(super) approved_at: Option<OffsetDateTime>,
    pub(super) history: Vec<HistoryView>,
}

impl fmt::Debug for DetailView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DetailView")
            .field("request_id", &self.request_id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Jumlah HR aktif lain di perusahaan (akun `corporate_admin` aktif dengan keanggotaan belum dicabut, selain
/// pemohon), dihitung apa adanya (KEPUTUSAN-905).
async fn other_active_hr(
    conn: &mut PgConnection,
    client_id: Uuid,
    requester: Uuid,
) -> Result<i64, RecoveryError> {
    let ids = staff_repo::member_accounts(conn, client_id, requester)
        .await
        .map_err(repo_err)?;
    let accounts = recovery_accounts(conn, &ids)
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let n = accounts
        .iter()
        .filter(|a| a.active && a.account_type == "corporate_admin")
        .count();
    i64::try_from(n).map_err(|_| RecoveryError::Internal("count"))
}

fn is_registrant(client: &staff_repo::ClientFacts, hr: Uuid) -> bool {
    client.origin == "self_registered" && client.created_by == Some(hr)
}

fn account_display(a: Option<&RecoveryAccount>) -> (String, String) {
    match a {
        Some(a) => (
            super::recovery_corporate::account_display(a),
            mask_email(a.email.expose()),
        ),
        None => ("***".to_owned(), "***".to_owned()),
    }
}

/// Detail permintaan; E-05 di-commit sebelum isian pemohon dan nama penerima telepon dikembalikan (KEPUTUSAN-941).
pub(super) async fn detail(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<DetailView, RecoveryError> {
    let ip = ip(principal)?;
    let me = principal.account_id();
    let timings = ctx.services.timings;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let r = staff_repo::request_row(&mut conn, request_id)
        .await
        .map_err(repo_err)?
        .ok_or(RecoveryError::NotFound)?;
    let client = staff_repo::client_facts(&mut conn, r.corporate_client_id)
        .await
        .map_err(repo_err)?
        .ok_or(RecoveryError::Internal("client_missing"))?;
    let now = ctx.clock.now();
    let other = other_active_hr(&mut conn, r.corporate_client_id, r.hr_account_id).await?;
    let changed = staff_repo::office_phone_changed_since(
        &mut conn,
        r.corporate_client_id,
        now - timings.office_phone_block,
    )
    .await
    .map_err(repo_err)?;
    let peers = staff_repo::peer_rows(&mut conn, request_id)
        .await
        .map_err(repo_err)?;
    let verifications = staff_repo::verification_rows(&mut conn, request_id)
        .await
        .map_err(repo_err)?;
    let approved_at = staff_repo::approved_at(&mut conn, request_id)
        .await
        .map_err(repo_err)?;
    let history = staff_repo::history(&mut conn, request_id)
        .await
        .map_err(repo_err)?;
    let accounts = recovery_accounts(&mut conn, &[r.hr_account_id])
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    drop(conn);
    let (display, masked) = account_display(accounts.first());
    let status = RecoveryStatus::parse(&r.status).ok_or(RecoveryError::Internal("corrupt_row"))?;

    // E-05 dulu (gagal mencatat = tanpa data), lalu dekripsi.
    let event = AuditEvent::new(
        EventCode::E05,
        code(DETAIL_OPENED_ACTION)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&STAFF_POLICY, request_id),
    )
    .tenant(r.corporate_client_id)
    .outcome(Outcome::success())
    .context(&audit_ctx(principal, ip));
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => RecoveryError::Internal("audit"),
        AuditedTxError::Database { .. } => RecoveryError::Unavailable,
    })?;

    let key = open_key(ctx.pool, ctx.services, request_id, r.data_key_id).await?;
    let name = open_text(
        key.as_ref(),
        EncryptionContext::CAR_REQUEST_REQUESTER_NAME,
        request_id,
        &r.requester_name_enc,
    )?;
    let note = match &r.note_enc {
        Some(n) => open_text(
            key.as_ref(),
            EncryptionContext::CAR_REQUEST_NOTE,
            request_id,
            n,
        )?,
        None => None,
    };
    let verifications = verifications
        .into_iter()
        .map(|v| {
            Ok(VerificationView {
                id: v.id,
                verified_by_me: v.verified_by == me,
                bound: r.verification_id == Some(v.id),
                contact_name: match &v.contact_name_enc {
                    Some(c) => open_text(
                        key.as_ref(),
                        EncryptionContext::CAR_VERIFICATION_CONTACT_NAME,
                        v.id,
                        c,
                    )?,
                    None => None,
                },
                note: match &v.note_enc {
                    Some(c) => open_text(
                        key.as_ref(),
                        EncryptionContext::CAR_VERIFICATION_NOTE,
                        v.id,
                        c,
                    )?,
                    None => None,
                },
                route: v.route,
                outcome: v.outcome,
                created_at: v.created_at,
            })
        })
        .collect::<Result<Vec<_>, RecoveryError>>()?;
    drop(key);
    let j3_available_at = if other == 0 {
        r.created_at
    } else {
        r.created_at + timings.peer_window
    };
    Ok(DetailView {
        request_id,
        status,
        channel: r.channel,
        reason_code: r.reason_code,
        created_at: r.created_at,
        requester_input_name: name,
        requester_input_note: note,
        account_display: display,
        account_email_masked: masked,
        corporate_client_id: r.corporate_client_id,
        requester_is_registrant: is_registrant(&client, r.hr_account_id),
        corporate_legal_name: client.legal_name,
        office_phone: principal
            .has_sub_role(AdminSubRole::CustomerService)
            .then(|| Sensitive::new(client.office_phone)),
        other_active_hr: other,
        j3_available_at,
        office_phone_recently_changed: changed,
        recorded_by_me: r.created_by == Some(me),
        peers: peers
            .into_iter()
            .map(|p| PeerView {
                id: p.id,
                response: p.response,
                created_at: p.created_at,
            })
            .collect(),
        verifications,
        approved_at,
        history: history
            .into_iter()
            .map(|h| HistoryView {
                version: h.version,
                from_status: h.from_status,
                to_status: h.to_status,
                reason_code: h.reason_code,
                actor_type: h.actor_type,
                created_at: h.created_at,
            })
            .collect(),
    })
}

// --- Catat permintaan (Layanan Pelanggan) -------------------------------------------------------------------------

/// Isian pencatatan permintaan oleh Layanan Pelanggan. Email, nama, dan catatan dibungkus [`Sensitive`].
pub(super) struct StaffSubmission {
    pub(super) email: Sensitive<String>,
    pub(super) requester_name: Sensitive<String>,
    pub(super) reason: ReasonCode,
    pub(super) channel: Channel,
    pub(super) note: Option<Sensitive<String>>,
}

impl fmt::Debug for StaffSubmission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaffSubmission")
            .field("channel", &self.channel)
            .finish_non_exhaustive()
    }
}

/// Penolakan pencatatan (hanya untuk E-04 gagal; tidak pernah ke respons, KEPUTUSAN-904).
enum Intake {
    Refused(&'static str),
    Failed(RecoveryError),
}

impl From<RepoError> for Intake {
    fn from(e: RepoError) -> Self {
        match e {
            RepoError::OpenRequestExists => Self::Refused("open_request_exists"),
            other => Self::Failed(repo_err(other)),
        }
    }
}

impl From<RecoveryError> for Intake {
    fn from(e: RecoveryError) -> Self {
        Self::Failed(e)
    }
}

/// Pencatatan permintaan dari kanal resmi oleh Layanan Pelanggan (rancangan §3.3). Jawaban seragam `Ok(())` untuk
/// email tidak terdaftar, akun tidak memenuhi syarat, kuota habis, dan permintaan terbuka (KEPUTUSAN-904), dengan
/// waktu minimum yang sama dengan formulir publik. Flag mati = `404` (KEPUTUSAN-914). Email sendiri = `3117`.
pub(super) async fn record(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    input: &StaffSubmission,
) -> Result<(), RecoveryError> {
    if !ctx.services.enabled {
        return Err(RecoveryError::NotFound);
    }
    let ip = ip(principal)?;
    staff_limit(ctx, principal)?;
    let started = tokio::time::Instant::now();
    let r = record_inner(ctx, principal, ip, input).await;
    // Waktu minimum juga untuk petugas (anti-enumerasi oleh orang dalam, KEPUTUSAN-904); validasi isian dan 3117
    // (email petugas sendiri, sudah diketahui petugas) tidak bergantung keberadaan akun.
    if r.is_ok() {
        tokio::time::sleep_until(started + ctx.services.min_response).await;
    }
    r
}

fn validate_staff(
    input: &StaffSubmission,
) -> Result<(String, String, Option<String>), RecoveryError> {
    let mut errors = Vec::new();
    let email = normalize_hr_email(input.email.expose());
    if email.is_none() {
        errors.push(FieldError::new(
            "email",
            "invalid",
            "Email harus berupa alamat email yang sah",
        ));
    }
    let name = normalize_text(
        "requester_name",
        input.requester_name.expose(),
        NAME_MAX_CHARS,
        false,
    )
    .map_err(|e| errors.push(e))
    .ok();
    let note = match &input.note {
        Some(n) if !n.expose().trim().is_empty() => {
            normalize_text("note", n.expose(), NOTE_MAX_CHARS, true)
                .map_err(|e| errors.push(e))
                .ok()
        }
        _ => None,
    };
    if input.channel == Channel::PublicForm {
        errors.push(FieldError::new("channel", "invalid", "Kanal tidak dikenal"));
    }
    match (email, name) {
        (Some(e), Some(n)) if errors.is_empty() => Ok((e, n, note)),
        _ => Err(RecoveryError::Validation(errors)),
    }
}

async fn record_inner(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    ip: IpAddr,
    input: &StaffSubmission,
) -> Result<(), RecoveryError> {
    let (email, name, note) = validate_staff(input)?;
    let me = principal.account_id();
    {
        let mut conn = ctx
            .pool
            .acquire()
            .await
            .map_err(|_| RecoveryError::Unavailable)?;
        if staff_email(&mut conn, me).await?.as_deref() == Some(email.as_str()) {
            drop(conn);
            let attempt = new_id();
            record_refused_attempt(ctx, principal, ip, attempt, "separation_of_duties").await;
            return Err(RecoveryError::SeparationOfDuties);
        }
    }
    let name = secret_bytes(name.into_bytes());
    let note = note.map(|n| secret_bytes(n.into_bytes()));
    // DEK sebelum pencarian akun, sama dengan formulir publik (KEPUTUSAN-915).
    let request_id = new_id();
    let (key_row, key) = ctx
        .services
        .keyring
        .create_data_key(Container::new(
            ContainerType::CorporateAccessRecovery,
            request_id,
        ))
        .await
        .map_err(crypto_err)?;
    let name_enc = key
        .seal(
            EncryptionContext::CAR_REQUEST_REQUESTER_NAME,
            request_id,
            name.expose(),
        )
        .map_err(crypto_err)?;
    let note_enc = match &note {
        Some(n) => Some(
            key.seal(EncryptionContext::CAR_REQUEST_NOTE, request_id, n.expose())
                .map_err(crypto_err)?,
        ),
        None => None,
    };
    drop((name, note));
    let data_key_id = key.id();
    drop(key);
    let hr = corporate_hr_account_by_email(ctx.pool, &email)
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let Some(hr) = hr else {
        record_refused_attempt(ctx, principal, ip, new_id(), "not_eligible").await;
        return Ok(());
    };
    let now = ctx.clock.now();
    let since = now - ACCOUNT_WINDOW;
    let correlation_id = principal.correlation_id();
    let actor = staff_actor(principal)?;
    let context = audit_ctx(principal, ip);
    let channel = input.channel;
    let reason = input.reason;
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let Some(m) = repo::lock_active_membership(conn, hr).await? else {
                return Err(Intake::Refused("not_eligible"));
            };
            match repo::lock_client_status(conn, m.corporate_client_id).await? {
                Some(s) if s == "active" => {}
                _ => return Err(Intake::Refused("not_eligible")),
            }
            if repo::has_open_request(conn, hr).await? {
                return Err(Intake::Refused("open_request_exists"));
            }
            if repo::counted_requests_since(conn, hr, since).await? >= REQUESTS_PER_ACCOUNT_WINDOW {
                return Err(Intake::Refused("account_quota_exceeded"));
            }
            if repo::open_count_for_client(conn, m.corporate_client_id).await? >= OPEN_PER_COMPANY {
                return Err(Intake::Refused("company_quota_exceeded"));
            }
            if related_to_staff(conn, me, hr).await? {
                return Err(Intake::Failed(RecoveryError::SeparationOfDuties));
            }
            insert_data_key(&mut *conn, &key_row)
                .await
                .map_err(|e| Intake::Failed(crypto_err(e)))?;
            repo::insert_request(
                conn,
                &NewRequest {
                    id: request_id,
                    created_at: now,
                    created_by: Some(me),
                    corporate_client_id: m.corporate_client_id,
                    hr_account_id: hr,
                    corporate_member_id: m.member_id,
                    channel: channel.as_str(),
                    reason_code: reason.as_str(),
                    requester_name_enc: &name_enc,
                    note_enc: note_enc.as_deref(),
                    data_key_id,
                },
            )
            .await?;
            transition(
                conn,
                request_id,
                FlowActor::CustomerService,
                EventDetails {
                    event_id: new_id(),
                    actor: FlowActor::CustomerService,
                    actor_account_id: Some(me),
                    reason_code: None,
                    correlation_id,
                    at: now,
                    hr_account_id: hr,
                    corporate_client_id: m.corporate_client_id,
                    evidence: Evidence::default(),
                },
                RecoveryStatus::New,
            )
            .await
            .map_err(|e| match e {
                status_flow::TransitionError::Store(RepoError::OpenRequestExists) => {
                    Intake::Refused("open_request_exists")
                }
                other => Intake::Failed(transition_err(other)),
            })?;
            enqueue_notice(conn, "request_created", request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                code(RECORDED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&STAFF_POLICY, request_id),
            )
            .tenant(m.corporate_client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "channel",
                None,
                Some(code_value(channel.as_str())?),
            ))
            .change(FieldChange::new(
                "reason_code",
                None,
                Some(code_value(reason.as_str())?),
            ));
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) => Ok(()),
        Err(AuditedTxError::Work(Intake::Refused(why))) => {
            record_refused_attempt(ctx, principal, ip, new_id(), why).await;
            Ok(())
        }
        Err(AuditedTxError::Work(Intake::Failed(RecoveryError::SeparationOfDuties))) => {
            record_refused_attempt(ctx, principal, ip, new_id(), "separation_of_duties").await;
            Err(RecoveryError::SeparationOfDuties)
        }
        Err(AuditedTxError::Work(Intake::Failed(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(RecoveryError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(RecoveryError::Unavailable),
    }
}

/// E-04 hasil gagal pencatatan petugas: objek = ID percobaan baru, aktor petugas, tanpa email atau akun target.
async fn record_refused_attempt(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    ip: IpAddr,
    attempt: Uuid,
    reason: &'static str,
) {
    let event = staff_actor(principal).and_then(|actor| {
        Ok(AuditEvent::new(
            EventCode::E04,
            code(REFUSED_ACTION)?,
            actor,
            ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt),
        )
        .outcome(Outcome::failure(code(reason)?))
        .context(&audit_ctx(principal, ip)))
    });
    let Ok(event) = event else { return };
    let r = in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await;
    if r.is_err() {
        tracing::error!(reason, "corporate_recovery_refusal_audit_failed");
    }
}

// --- Ambil, tolak, tutup, batal ----------------------------------------------------------------------------------

/// Transisi sederhana petugas (ambil, tolak, tutup penyalahgunaan, batal): kunci proyeksi, pemeriksaan "staf
/// terkait", transisi lewat `status-flow` (status tidak sah = `3005`), efek samping, E-04.
#[derive(Debug, Clone, Copy)]
pub(super) enum SimpleAction {
    Claim,
    Reject(RejectReason),
    CloseAsAbuse,
    Cancel,
}

impl SimpleAction {
    fn spec(
        self,
        principal: &Principal,
    ) -> (
        FlowActor,
        RecoveryStatus,
        Option<&'static str>,
        &'static str,
    ) {
        match self {
            Self::Claim => (
                FlowActor::CustomerService,
                RecoveryStatus::AwaitingVerification,
                None,
                CLAIMED_ACTION,
            ),
            Self::Reject(r) => (
                FlowActor::Verifier,
                RecoveryStatus::Rejected,
                Some(r.as_str()),
                REJECTED_ACTION,
            ),
            Self::CloseAsAbuse => (
                FlowActor::Verifier,
                RecoveryStatus::ClosedAbuse,
                Some(ABUSE_REASON),
                CLOSED_ACTION,
            ),
            Self::Cancel => (
                if principal.has_sub_role(AdminSubRole::Verifier) {
                    FlowActor::Verifier
                } else {
                    FlowActor::CustomerService
                },
                RecoveryStatus::Cancelled,
                Some(STAFF_CANCELLED_REASON),
                CANCELLED_ACTION,
            ),
        }
    }
}

pub(super) async fn simple_action(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    request_id: Uuid,
    action: SimpleAction,
) -> Result<(), RecoveryError> {
    let ip = ip(principal)?;
    let me = principal.account_id();
    let now = ctx.clock.now();
    let correlation_id = principal.correlation_id();
    let actor = staff_actor(principal)?;
    let context = audit_ctx(principal, ip);
    let (flow_actor, to, reason, action_name) = action.spec(principal);
    let r = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_err)?
                .ok_or(RecoveryError::NotFound)?;
            let from = RecoveryStatus::parse(&state.status)
                .ok_or(RecoveryError::Internal("corrupt_row"))?;
            if related_to_staff(conn, me, state.hr_account_id).await? {
                return Err(RecoveryError::SeparationOfDuties);
            }
            transition(
                conn,
                request_id,
                flow_actor,
                EventDetails {
                    event_id: new_id(),
                    actor: flow_actor,
                    actor_account_id: Some(me),
                    reason_code: reason,
                    correlation_id,
                    at: now,
                    hr_account_id: state.hr_account_id,
                    corporate_client_id: state.corporate_client_id,
                    evidence: Evidence::default(),
                },
                to,
            )
            .await
            .map_err(transition_err)?;
            match to {
                RecoveryStatus::Cancelled => {
                    cancel_execute_job(conn, request_id, now).await?;
                    enqueue_cancel_notice(conn, request_id, now).await?;
                }
                RecoveryStatus::Rejected | RecoveryStatus::ClosedAbuse => {
                    enqueue_kind_notice(conn, "request_rejected", request_id, now).await?;
                }
                _ => {}
            }
            let mut event = AuditEvent::new(
                EventCode::E04,
                code(action_name)?,
                actor,
                ObjectRef::with_uuid(&STAFF_POLICY, request_id),
            )
            .tenant(state.corporate_client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(from.as_str())?),
                Some(code_value(to.as_str())?),
            ));
            if let Some(reason) = reason {
                event = event.change(FieldChange::new(
                    "reason_code",
                    None,
                    Some(code_value(reason)?),
                ));
            }
            Ok((state.corporate_client_id, vec![event]))
        })
    })
    .await;
    match audited(r) {
        Ok(_) => Ok(()),
        Err(e) => {
            if let Some(client) = refusal_client(ctx, request_id, &e).await {
                record_refused_action(ctx, principal, action_name, request_id, client, &e).await;
            }
            Err(e)
        }
    }
}

/// Perusahaan permintaan untuk E-04 gagal (hanya bila galat adalah penolakan aturan pemulihan).
async fn refusal_client(ctx: &StaffCtx<'_>, request_id: Uuid, e: &RecoveryError) -> Option<Uuid> {
    refusal_reason(e)?;
    let mut conn = ctx.pool.acquire().await.ok()?;
    repo::request_owner(&mut conn, request_id)
        .await
        .ok()
        .flatten()
        .map(|o| o.corporate_client_id)
}

// --- Verifikasi (Layanan Pelanggan) -------------------------------------------------------------------------------

/// Isian verifikasi.
pub(super) struct VerificationInput {
    pub(super) route: Route,
    pub(super) confirmed: bool,
    pub(super) peer_response_id: Option<Uuid>,
    pub(super) office_phone_called: bool,
    pub(super) requester_confirmed_in_person: bool,
    pub(super) contact_name: Option<Sensitive<String>>,
    pub(super) note: Option<Sensitive<String>>,
}

impl fmt::Debug for VerificationInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VerificationInput")
            .field("route", &self.route)
            .field("confirmed", &self.confirmed)
            .finish_non_exhaustive()
    }
}

fn validate_verification(
    v: &VerificationInput,
) -> Result<(Option<String>, Option<String>), RecoveryError> {
    let mut errors = Vec::new();
    let contact = match &v.contact_name {
        Some(c) if !c.expose().trim().is_empty() => {
            normalize_text("contact_name", c.expose(), NAME_MAX_CHARS, false)
                .map_err(|e| errors.push(e))
                .ok()
        }
        _ => None,
    };
    let note = match &v.note {
        Some(n) if !n.expose().trim().is_empty() => {
            normalize_text("note", n.expose(), NOTE_MAX_CHARS, true)
                .map_err(|e| errors.push(e))
                .ok()
        }
        _ => None,
    };
    match v.route {
        Route::J1 => {
            if v.peer_response_id.is_none() {
                errors.push(FieldError::new(
                    "peer_response_id",
                    "required",
                    "Wajib diisi untuk J1",
                ));
            }
            if v.office_phone_called || v.requester_confirmed_in_person || contact.is_some() {
                errors.push(FieldError::new(
                    "route",
                    "invalid_combination",
                    "Isian telepon balik hanya untuk J3",
                ));
            }
        }
        Route::J3 => {
            if v.peer_response_id.is_some() {
                errors.push(FieldError::new(
                    "peer_response_id",
                    "invalid_combination",
                    "J3 tidak memakai konfirmasi rekan",
                ));
            }
            if v.confirmed
                && !(v.office_phone_called && v.requester_confirmed_in_person && contact.is_some())
            {
                errors.push(FieldError::new(
                    "contact_name",
                    "required",
                    "J3 berhasil wajib telepon balik, konfirmasi pemohon, dan nama penerima",
                ));
            }
        }
    }
    if errors.is_empty() {
        Ok((contact, note))
    } else {
        Err(RecoveryError::Validation(errors))
    }
}

/// Saksi J1 masih memenuhi syarat: keanggotaan tercatat masih aktif (dikunci), perusahaan sama, tercatat (jam server)
/// sebelum permintaan (`[USER]` Q-06, KEPUTUSAN-951, -966; permintaan tanpa `recorded_at` = tidak memenuhi), dan akunnya
/// aktif.
async fn witness_still_eligible(
    conn: &mut PgConnection,
    peer_member_id: Uuid,
    peer_account: Uuid,
    client_id: Uuid,
    request_recorded_at: Option<OffsetDateTime>,
) -> Result<bool, RecoveryError> {
    let Some(m) = staff_repo::lock_member(conn, peer_member_id)
        .await
        .map_err(repo_err)?
    else {
        return Ok(false);
    };
    if m.account_id != peer_account
        || m.corporate_client_id != client_id
        || request_recorded_at.is_none_or(|r| m.recorded_at >= r)
    {
        return Ok(false);
    }
    let accounts = recovery_accounts(conn, &[peer_account])
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    Ok(accounts.first().is_some_and(|a| a.active))
}

/// Mencatat verifikasi (rancangan §3.5). `confirmed` memindahkan `awaiting_verification → verified` dengan bukti
/// terikat; `failed` hanya mencatat baris.
pub(super) async fn verify(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    request_id: Uuid,
    input: &VerificationInput,
) -> Result<(), RecoveryError> {
    let ip = ip(principal)?;
    staff_limit(ctx, principal)?;
    let (contact, note) = validate_verification(input)?;
    let me = principal.account_id();
    let request = {
        let mut conn = ctx
            .pool
            .acquire()
            .await
            .map_err(|_| RecoveryError::Unavailable)?;
        staff_repo::request_row(&mut conn, request_id)
            .await
            .map_err(repo_err)?
            .ok_or(RecoveryError::NotFound)?
    };
    // Transit sebelum transaksi (KEPUTUSAN-125).
    let verification_id = new_id();
    let (contact_enc, note_enc) = if contact.is_some() || note.is_some() {
        let key = open_key(ctx.pool, ctx.services, request_id, request.data_key_id)
            .await?
            .ok_or(RecoveryError::StatusConflict)?;
        let seal = |ctx_: EncryptionContext, v: &Option<String>| {
            v.as_ref()
                .map(|s| key.seal(ctx_, verification_id, s.as_bytes()))
                .transpose()
                .map_err(crypto_err)
        };
        (
            seal(EncryptionContext::CAR_VERIFICATION_CONTACT_NAME, &contact)?,
            seal(EncryptionContext::CAR_VERIFICATION_NOTE, &note)?,
        )
    } else {
        (None, None)
    };
    drop((contact, note));
    let now = ctx.clock.now();
    let timings = ctx.services.timings;
    let correlation_id = principal.correlation_id();
    let actor = staff_actor(principal)?;
    let context = audit_ctx(principal, ip);
    let route = input.route;
    let confirmed = input.confirmed;
    let peer_response_id = input.peer_response_id;
    let office_phone_called = input.office_phone_called;
    let in_person = input.requester_confirmed_in_person;
    let client_id = request.corporate_client_id;
    let r = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            // Urutan kunci: keanggotaan pemohon, keanggotaan saksi, perusahaan, proyeksi (KEPUTUSAN-955).
            let requester_member = staff_repo::lock_member(conn, request.corporate_member_id)
                .await
                .map_err(repo_err)?;
            if requester_member.is_none() {
                return Err(RecoveryError::StatusConflict);
            }
            let peers = staff_repo::peer_rows(conn, request_id)
                .await
                .map_err(repo_err)?;
            let peer = match (route, peer_response_id) {
                (Route::J1, Some(pid)) => {
                    let p = peers
                        .iter()
                        .find(|p| p.id == pid && p.response == "confirm")
                        .ok_or_else(|| {
                            RecoveryError::Validation(vec![FieldError::new(
                                "peer_response_id",
                                "not_a_confirmation",
                                "Bukan konfirmasi rekan untuk permintaan ini",
                            )])
                        })?;
                    if !witness_still_eligible(
                        conn,
                        p.corporate_member_id,
                        p.hr_account_id,
                        client_id,
                        request.recorded_at,
                    )
                    .await?
                    {
                        return Err(RecoveryError::SeparationOfDuties);
                    }
                    Some(pid)
                }
                _ => None,
            };
            let client_status = repo::lock_client_status(conn, client_id)
                .await
                .map_err(repo_err)?;
            if client_status.as_deref() != Some("active") {
                return Err(RecoveryError::StatusConflict);
            }
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_err)?
                .ok_or(RecoveryError::NotFound)?;
            if state.status != RecoveryStatus::AwaitingVerification.as_str() {
                return Err(RecoveryError::StatusConflict);
            }
            if request.created_by == Some(me)
                || related_to_staff(conn, me, state.hr_account_id).await?
            {
                return Err(RecoveryError::SeparationOfDuties);
            }
            if route == Route::J3 {
                let client = staff_repo::client_facts(conn, client_id)
                    .await
                    .map_err(repo_err)?
                    .ok_or(RecoveryError::StatusConflict)?;
                let other = other_active_hr(conn, client_id, state.hr_account_id).await?;
                if other > 0 && now < request.created_at + timings.peer_window {
                    return Err(RecoveryError::PeerConfirmationPending);
                }
                if staff_repo::office_phone_changed_since(
                    conn,
                    client_id,
                    now - timings.office_phone_block,
                )
                .await
                .map_err(repo_err)?
                {
                    return Err(RecoveryError::OfficePhoneRecentlyChanged);
                }
                if !is_registrant(&client, state.hr_account_id) {
                    return Err(RecoveryError::NotRegistrant);
                }
            }
            let outcome = if confirmed { "confirmed" } else { "failed" };
            staff_repo::insert_verification(
                conn,
                &NewVerification {
                    id: verification_id,
                    created_at: now,
                    request_id,
                    corporate_client_id: client_id,
                    requester_account_id: state.hr_account_id,
                    request_created_by: request.created_by,
                    verified_by: me,
                    route: route.as_str(),
                    outcome,
                    peer_response_id: peer,
                    office_phone_called,
                    requester_confirmed_in_person: in_person,
                    contact_name_enc: contact_enc.as_deref(),
                    note_enc: note_enc.as_deref(),
                    data_key_id: request.data_key_id,
                },
            )
            .await
            .map_err(repo_err)?;
            let mut event = AuditEvent::new(
                EventCode::E04,
                code(VERIFIED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&STAFF_POLICY, request_id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "route",
                None,
                Some(code_value(route.as_str())?),
            ))
            .change(FieldChange::new(
                "outcome",
                None,
                Some(code_value(outcome)?),
            ));
            if confirmed {
                transition(
                    conn,
                    request_id,
                    FlowActor::CustomerService,
                    EventDetails {
                        event_id: new_id(),
                        actor: FlowActor::CustomerService,
                        actor_account_id: Some(me),
                        reason_code: None,
                        correlation_id,
                        at: now,
                        hr_account_id: state.hr_account_id,
                        corporate_client_id: client_id,
                        evidence: Evidence {
                            verification_id: Some(verification_id),
                            approval_id: None,
                        },
                    },
                    RecoveryStatus::Verified,
                )
                .await
                .map_err(transition_err)?;
                event = event.change(FieldChange::new(
                    "status",
                    Some(code_value(RecoveryStatus::AwaitingVerification.as_str())?),
                    Some(code_value(RecoveryStatus::Verified.as_str())?),
                ));
            }
            Ok(((), vec![event]))
        })
    })
    .await;
    let r = audited(r);
    if let Err(e) = &r {
        record_refused_action(ctx, principal, VERIFIED_ACTION, request_id, client_id, e).await;
    }
    r
}

// --- Bukti kewenangan (Verifikator) ------------------------------------------------------------------------------

/// URL bukti kewenangan untuk persetujuan J3 (rancangan R2.7, R3.2): hanya bila permintaan `verified` lewat J3.
/// Baris `proof_view` (dokumen bukti aktif milik perusahaan pemohon, dikunci) disisipkan di transaksi yang sama
/// dengan E-05 berkas (KEPUTUSAN-912, -944); dokumen tidak ada, bukan bukti kewenangan, atau terhapus = `404`.
pub(super) async fn proof_url(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    request_id: Uuid,
) -> Result<DownloadTicket, RecoveryError> {
    let ip = ip(principal)?;
    let me = principal.account_id();
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let r = staff_repo::request_row(&mut conn, request_id)
        .await
        .map_err(repo_err)?
        .ok_or(RecoveryError::NotFound)?;
    if r.status != RecoveryStatus::Verified.as_str() {
        return Err(RecoveryError::StatusConflict);
    }
    let bound = staff_repo::verification_rows(&mut conn, request_id)
        .await
        .map_err(repo_err)?
        .into_iter()
        .find(|v| Some(v.id) == r.verification_id)
        .ok_or(RecoveryError::Internal("verification_missing"))?;
    if bound.route != Route::J3.as_str() {
        return Err(RecoveryError::NotFound);
    }
    let doc = staff_repo::authority_proof(&mut conn, r.corporate_client_id)
        .await
        .map_err(repo_err)?
        .ok_or(RecoveryError::NotFound)?;
    drop(conn);
    let client_id = r.corporate_client_id;
    let now = ctx.clock.now();
    let (doc_id, file_id) = (doc.id, doc.stored_file_id);
    let hook: DownloadTxHook = Box::new(move |conn| {
        Box::pin(async move {
            let ok = staff_repo::lock_authority_proof(conn, doc_id, client_id, file_id)
                .await
                .map_err(|_| FileError::Internal("proof_view"))?;
            if !ok {
                return Err(FileError::NotFound);
            }
            staff_repo::insert_proof_view(conn, new_id(), now, request_id, client_id, me, doc_id)
                .await
                .map_err(|_| FileError::Internal("proof_view"))
        })
    });
    files::issue_download_url_in_tx(
        ctx.pool,
        ctx.clock,
        ctx.files,
        principal,
        &audit_ctx(principal, ip),
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::CorporateDocument,
            route: PROOF_ROUTE,
            access: FileAccess::StaffCorporate {
                roles: &[AdminSubRole::Verifier],
                corporate_client_id: client_id,
            },
        },
        hook,
    )
    .await
    .map_err(|e| match e {
        FileError::NotFound => RecoveryError::NotFound,
        FileError::StorageUnavailable | FileError::Busy => RecoveryError::Unavailable,
        _ => RecoveryError::Internal("proof_url"),
    })
}

// --- Persetujuan (Verifikator) -----------------------------------------------------------------------------------

/// Persetujuan (rancangan §3.6): memakai verifikasi yang terikat di proyeksi; aturan dua orang (`3117`); J1 saksi
/// masih memenuhi syarat; J3 pendaftar (`3119`), nomor kantor (`3118`), atestasi `registrant_match`, dan pembukaan
/// bukti oleh penyetuju sesudah verifikasi. Bukti `approved` diambil dari baris persetujuan tersimpan; job eksekusi
/// dijadwalkan pada `approval.created_at` (jam server) + masa tunggu.
pub(super) async fn approve(
    ctx: &StaffCtx<'_>,
    principal: &Principal,
    request_id: Uuid,
    registrant_match: bool,
) -> Result<(), RecoveryError> {
    let ip = ip(principal)?;
    let me = principal.account_id();
    let request = {
        let mut conn = ctx
            .pool
            .acquire()
            .await
            .map_err(|_| RecoveryError::Unavailable)?;
        staff_repo::request_row(&mut conn, request_id)
            .await
            .map_err(repo_err)?
            .ok_or(RecoveryError::NotFound)?
    };
    let now = ctx.clock.now();
    let timings = ctx.services.timings;
    let correlation_id = principal.correlation_id();
    let actor = staff_actor(principal)?;
    let context = audit_ctx(principal, ip);
    let client_id = request.corporate_client_id;
    let r = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            // Urutan kunci: keanggotaan pemohon (harus tetap keanggotaan tercatat, R2.8), saksi, perusahaan,
            // proyeksi (KEPUTUSAN-955).
            let requester_member = staff_repo::lock_member(conn, request.corporate_member_id)
                .await
                .map_err(repo_err)?;
            if requester_member.is_none_or(|m| m.account_id != request.hr_account_id) {
                return Err(RecoveryError::StatusConflict);
            }
            let verifications = staff_repo::verification_rows(conn, request_id)
                .await
                .map_err(repo_err)?;
            // Verifikasi yang terikat di proyeksi saat dibaca; diperiksa ulang sesudah kunci proyeksi.
            let bound_id = request
                .verification_id
                .ok_or(RecoveryError::StatusConflict)?;
            let bound = verifications
                .iter()
                .find(|v| v.id == bound_id && v.outcome == "confirmed")
                .ok_or(RecoveryError::StatusConflict)?;
            let route = Route::parse(&bound.route).ok_or(RecoveryError::Internal("corrupt_row"))?;
            if route == Route::J1 {
                let pid = bound
                    .peer_response_id
                    .ok_or(RecoveryError::Internal("corrupt_row"))?;
                let peers = staff_repo::peer_rows(conn, request_id)
                    .await
                    .map_err(repo_err)?;
                let p = peers
                    .iter()
                    .find(|p| p.id == pid)
                    .ok_or(RecoveryError::Internal("corrupt_row"))?;
                if !witness_still_eligible(
                    conn,
                    p.corporate_member_id,
                    p.hr_account_id,
                    client_id,
                    request.recorded_at,
                )
                .await?
                {
                    return Err(RecoveryError::SeparationOfDuties);
                }
            }
            let client_status = repo::lock_client_status(conn, client_id)
                .await
                .map_err(repo_err)?;
            if client_status.as_deref() != Some("active") {
                return Err(RecoveryError::StatusConflict);
            }
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_err)?
                .ok_or(RecoveryError::NotFound)?;
            if state.status != RecoveryStatus::Verified.as_str() {
                return Err(RecoveryError::StatusConflict);
            }
            let current = staff_repo::request_row(conn, request_id)
                .await
                .map_err(repo_err)?
                .ok_or(RecoveryError::NotFound)?;
            if current.verification_id != Some(bound_id) {
                return Err(RecoveryError::StatusConflict);
            }
            if bound.verified_by == me
                || request.created_by == Some(me)
                || related_to_staff(conn, me, state.hr_account_id).await?
            {
                return Err(RecoveryError::SeparationOfDuties);
            }
            let mut proof_view_id = None;
            if route == Route::J3 {
                let client = staff_repo::client_facts(conn, client_id)
                    .await
                    .map_err(repo_err)?
                    .ok_or(RecoveryError::StatusConflict)?;
                if !is_registrant(&client, state.hr_account_id) {
                    return Err(RecoveryError::NotRegistrant);
                }
                if staff_repo::office_phone_changed_since(
                    conn,
                    client_id,
                    now - timings.office_phone_block,
                )
                .await
                .map_err(repo_err)?
                {
                    return Err(RecoveryError::OfficePhoneRecentlyChanged);
                }
                if !registrant_match {
                    return Err(RecoveryError::Validation(vec![FieldError::new(
                        "registrant_match",
                        "required",
                        "Nama pada bukti kewenangan wajib cocok dengan penerima telepon",
                    )]));
                }
                proof_view_id =
                    staff_repo::proof_view_since(conn, request_id, me, bound.created_at)
                        .await
                        .map_err(repo_err)?;
                if proof_view_id.is_none() {
                    return Err(RecoveryError::Validation(vec![FieldError::new(
                        "authority_proof",
                        "not_viewed",
                        "Buka bukti kewenangan sebelum menyetujui",
                    )]));
                }
            }
            let stored = staff_repo::insert_approval(
                conn,
                &NewApproval {
                    id: new_id(),
                    request_id,
                    corporate_client_id: client_id,
                    requester_account_id: state.hr_account_id,
                    request_created_by: request.created_by,
                    verification_id: bound_id,
                    verified_by: bound.verified_by,
                    route: route.as_str().to_owned(),
                    approved_by: me,
                    registrant_match: route == Route::J3 && registrant_match,
                    proof_view_id,
                },
            )
            .await
            .map_err(repo_err)?;
            transition(
                conn,
                request_id,
                FlowActor::Verifier,
                EventDetails {
                    event_id: new_id(),
                    actor: FlowActor::Verifier,
                    actor_account_id: Some(me),
                    reason_code: None,
                    correlation_id,
                    at: now,
                    hr_account_id: state.hr_account_id,
                    corporate_client_id: client_id,
                    // Review DBA r2 butir 1: kedua bukti dari baris persetujuan tersimpan.
                    evidence: Evidence {
                        verification_id: Some(stored.verification_id),
                        approval_id: Some(stored.id),
                    },
                },
                RecoveryStatus::Approved,
            )
            .await
            .map_err(transition_err)?;
            enqueue_execute(conn, request_id, stored.created_at + timings.waiting).await?;
            enqueue_kind_notice(conn, "request_approved", request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                code(APPROVED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&STAFF_POLICY, request_id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "route",
                None,
                Some(code_value(route.as_str())?),
            ))
            .change(FieldChange::new(
                "status",
                Some(code_value(RecoveryStatus::Verified.as_str())?),
                Some(code_value(RecoveryStatus::Approved.as_str())?),
            ));
            Ok(((), vec![event]))
        })
    })
    .await;
    // Dua Verifikator bersamaan: yang kalah membaca ulang proyeksi sesudah kunci (3005); bila tetap sampai ke UQ
    // `uq_car_approval_request_id`, `map_db` memetakannya sendiri ke 3005. Galat DB lain tetap Internal (9001,
    // dicatat), tidak disamarkan sebagai konflik (review keamanan 73186d5 L-1, review kode N1).
    let r = audited(r);
    if let Err(e) = &r {
        record_refused_action(ctx, principal, APPROVED_ACTION, request_id, client_id, e).await;
    }
    r
}

/// Job eksekusi satu per permintaan (`car_execute:<id>`, KEPUTUSAN-947) pada `run_at` dari jam server.
async fn enqueue_execute(
    conn: &mut PgConnection,
    request_id: Uuid,
    run_at: OffsetDateTime,
) -> Result<(), RecoveryError> {
    let queue = |_| RecoveryError::Internal("queue");
    let job = NewJob::new(
        JobType::new(EXECUTE_JOB_TYPE).map_err(queue)?,
        JobPayload::new()
            .with_id(EXECUTE_REQUEST_KEY, request_id)
            .map_err(queue)?,
        run_at,
        MaxAttempts::new(EXECUTE_MAX_ATTEMPTS).map_err(queue)?,
    )
    .dedupe_key(DedupeKey::for_entity(EXECUTE_DEDUPE_PURPOSE, request_id).map_err(queue)?);
    enqueue(&mut *conn, &job).await.map_err(queue)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_reasons_are_codes_and_routes_round_trip() {
        for r in RejectReason::ALL {
            assert!(Code::new(r.as_str()).is_ok());
        }
        assert_eq!(Route::parse("j1"), Some(Route::J1));
        assert_eq!(Route::parse("j2"), None);
    }
}
