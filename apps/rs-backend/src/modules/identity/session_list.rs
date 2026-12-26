//! Perangkat dan sesi aktif pasien (US-110 bagian pasien, realm `pasien`; UP-78 a, ASVS 7.5.2; KEPUTUSAN-195, -205;
//! ADR-030 amandemen 2026-12-13). Proses `api` tidak memanggil Keycloak (ADR-030 butir 1) dan tidak memegang peran admin
//! Keycloak apa pun: daftar dan pengakhiran sesi dijalankan worker IdP lewat niat dan job.
//!
//! Alur:
//! 1. [`request_session_list`] (`POST /patient/v1/session-lists`): niat `list_sessions` + permintaan + job dalam satu
//!    transaksi; permintaan daftar yang masih `pending` dan belum 2 menit dipakai ulang (klik ulang tidak menambah job).
//! 2. Worker IdP membaca `GET users/{id}/sessions` dan menulis potret (ID sesi, `clientId`, alamat IP seperti dicatat
//!    Keycloak, waktu mulai, terakhir aktif) di transaksi hasil.
//! 3. [`session_list`] (`GET /patient/v1/session-lists/{id}`): `pending`, `ready` (dengan sesi, penanda "Sesi ini"),
//!    `expired` (lebih dari 2 menit; minta daftar baru), atau `failed`. Daftar milik akun lain = `404` `3001` (KU-03).
//! 4. [`end_session`] (`DELETE /patient/v1/sessions/{id}`): autentikasi ulang ≤ 5 menit (`401` `2008`); sesi harus ada di
//!    potret milik akun pemanggil dari 10 menit terakhir, selain itu `404` `3001` tanpa efek (AC5). Satu transaksi
//!    beraudit: `session_revocation` (`user_revoke`, 90 hari), E-03 `session_ended_from_list`, niat `end_session`,
//!    permintaan, dan job. Sesudah commit pencabutan disalin ke Valkey, sehingga permintaan berikutnya dengan token sesi
//!    itu ditolak `4010001` (`2001`) seketika (AC2, KEPUTUSAN-193). Worker memeriksa ulang kepemilikan di Keycloak lalu
//!    `DELETE sessions/{id}`.
//! 5. [`end_other_sessions`] (`POST /patient/v1/sessions/end-others`): autentikasi ulang; semua sesi lain di potret 10
//!    menit terakhir dicabut seketika (E-03 per sesi), lalu niat `end_other_sessions` bertujuan `user_request` mengakhiri
//!    di Keycloak semua sesi selain "Sesi ini", termasuk sesi yang belum ada di potret (AC3).
//!
//! Batas laju (TD-699, [`SESSION_ACTION_BUDGET`]): meminta daftar dan mengakhiri sesi masing-masing 10 per akun per
//! menit, diperiksa sebelum validasi, autentikasi ulang, dan tulisan apa pun (`429` `1006` tanpa efek).
//!
//! "Sesi ini" tidak diakhiri lewat endpoint ini: `422` dan aplikasi memakai keluar (US-103 AC5, AC4). Tidak ada token,
//! alamat IP, atau ID sesi di log; audit hanya nama field (ADR-005).
//!
//! Bagian Back Office (US-110, realm `admin`, [`SessionChannel::Backoffice`]): use case yang sama dipakai
//! `/backoffice/v1/me/session-lists` dan `/backoffice/v1/me/sessions/*` (`admin_session_http`). Kanal menetapkan realm
//! niat, jenis akun yang diterima, aktor dan sumber audit, serta klien Keycloak yang ditandai sebagai aplikasinya;
//! principal berjenis akun lain ditolak sebelum tulisan apa pun walaupun kebijakan rute sudah menyaringnya.

use super::domain::IdpRealm;
use super::error::SessionError;
use super::idp_domain::{IdpJobKind, IntentPurpose};
use super::idp_service::{IntentActor, IntentRequest, record_intent};
use super::keycloak::valid_user_id;
use super::service::{
    AccountDirectory, RecordedRevocation, RevocationReason, USER_REVOCATION_TTL,
    record_revocation_in_tx,
};
use super::session_repo::{self as repo, NewSessionRequest};
use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, in_audited_tx,
};
use authz::{AccountType, Principal};
use envelope::FieldError;
use foundation::{Clock, CorrelationId, FixedClock, Uuid, new_id};
use sqlx::PgPool;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Klien Keycloak aplikasi pasien (`infra/keycloak/realms/pasien.json`).
const PATIENT_APP_CLIENT: &str = super::email_change::PATIENT_APP_CLIENT;
/// Klien Keycloak BFF Back Office (`infra/keycloak/realms/admin.json`).
const BACKOFFICE_CLIENT: &str = "rs-backoffice-bff";
const ENDED_ACTION: &str = "session_ended_from_list";

/// Objek E-03: akun pemanggil; sesi yang diakhiri hanya nama field (tanpa ID sesi, ADR-005).
static SESSION_OBJECT: ObjectPolicy =
    ObjectPolicy::non_clinical("account", &[FieldRule::name_only("idp_session")]);

/// Kanal pemakai layar "Perangkat dan sesi aktif" (US-110).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionChannel {
    /// Aplikasi pasien (realm `pasien`, `/patient/v1`).
    Patient,
    /// Back Office admin Ruang Sehat (realm `admin`, `/backoffice/v1/me`).
    Backoffice,
}

impl SessionChannel {
    /// Realm Keycloak niat worker.
    pub fn realm(self) -> IdpRealm {
        match self {
            Self::Patient => IdpRealm::Pasien,
            Self::Backoffice => IdpRealm::Admin,
        }
    }

    /// Jenis akun pemanggil yang diterima kanal ini.
    fn account_type(self) -> AccountType {
        match self {
            Self::Patient => AccountType::Patient,
            Self::Backoffice => AccountType::RsAdmin,
        }
    }

    /// Kode jenis aktor niat dan audit.
    fn actor_type(self) -> &'static str {
        match self {
            Self::Patient => "patient",
            Self::Backoffice => "rs_admin",
        }
    }

    fn source(self) -> SourceComponent {
        match self {
            Self::Patient => SourceComponent::PatientApp,
            Self::Backoffice => SourceComponent::Backoffice,
        }
    }
}

/// Dependensi per permintaan.
#[derive(Clone, Copy)]
pub struct SessionDeps<'a> {
    /// Kanal pemanggil (realm niat, aktor, dan sumber audit).
    pub channel: SessionChannel,
    /// Pool role aplikasi.
    pub pool: &'a PgPool,
    /// Jam server.
    pub clock: &'a dyn Clock,
    /// ID korelasi permintaan.
    pub correlation_id: CorrelationId,
    /// Alamat peer peminta (wajib untuk audit "Sumber").
    pub client_ip: Option<IpAddr>,
    /// Penjaga sesi proses `api` (salinan pencabutan ke Valkey); `None` = endpoint pengakhiran menjawab `503`.
    pub revocations: Option<&'a AccountDirectory>,
}

impl fmt::Debug for SessionDeps<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionDeps").finish_non_exhaustive()
    }
}

/// Anggaran batas laju aksi sesi per akun pasien per menit (TD-699): 10 per akun, 600 seluruh akun, terpisah untuk
/// meminta daftar dan untuk mengakhiri sesi (satu sesi dan semua sesi lain dihitung bersama). Setiap daftar baru dan
/// setiap pengakhiran menambah job worker IdP yang memanggil Admin REST Keycloak; pemakaian wajar (buka layar, akhiri
/// satu atau dua sesi) jauh di bawahnya, sedangkan penebakan ID sesi dan klik berulang dibatasi. Pembaca daftar (`GET`,
/// ditanya berulang sampai `ready`) tidak dibatasi. Pembatas dalam proses dengan kunci ID akun (pola KEPUTUSAN-389);
/// angka teknis keputusan implementasi, bukan angka PRD.
pub const SESSION_ACTION_BUDGET: RateBudget = RateBudget {
    per_source: 10,
    global: 600,
};

/// Aksi sesi yang dibatasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionAction {
    /// `POST /patient/v1/session-lists` dan `POST /backoffice/v1/me/session-lists`.
    List,
    /// Akhiri satu sesi dan akhiri semua sesi lain (anggaran bersama), di kedua kanal.
    End,
}

/// Pembatas laju aksi sesi per akun (TD-699), dipasang di `AppState` dan dipakai kedua kanal (kunci ID akun; akun
/// pasien dan akun admin selalu berbeda baris).
#[derive(Debug)]
pub struct SessionLimits {
    list: RateLimiter<Uuid>,
    end: RateLimiter<Uuid>,
}

impl Default for SessionLimits {
    fn default() -> Self {
        Self::new(SESSION_ACTION_BUDGET)
    }
}

impl SessionLimits {
    /// Pembatas dengan anggaran `budget` untuk tiap aksi.
    pub fn new(budget: RateBudget) -> Self {
        Self {
            list: RateLimiter::new(budget),
            end: RateLimiter::new(budget),
        }
    }

    /// Menghitung satu aksi akun pemanggil; di atas anggaran `429` `1006` tanpa efek, dan penolakan pertama per
    /// jendela dicatat di security log (tanpa ID sesi atau alamat IP).
    pub(super) fn check(
        &self,
        action: SessionAction,
        principal: &Principal,
        route: &'static str,
    ) -> Result<(), SessionError> {
        let limiter = match action {
            SessionAction::List => &self.list,
            SessionAction::End => &self.end,
        };
        match limiter.check(principal.account_id()) {
            Verdict::Allowed => Ok(()),
            Verdict::Limited { first } => {
                if first {
                    observability::security::rate_limited(Some(principal.account_id()), route);
                }
                Err(SessionError::RateLimited)
            }
        }
    }
}

/// Keadaan daftar sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionListState {
    /// Worker belum selesai membaca Keycloak; tanya lagi sebentar.
    Pending,
    /// Daftar siap.
    Ready,
    /// Daftar lebih tua dari 2 menit; minta daftar baru.
    Expired,
    /// Daftar gagal dibuat; minta daftar baru.
    Failed,
}

/// Aplikasi pemakai sesi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionApp {
    /// Aplikasi pasien (`rs-pasien-mobile`).
    PatientApp,
    /// Back Office (`rs-backoffice-bff`).
    Backoffice,
    /// Klien lain atau tidak tercatat.
    Other,
}

/// Satu sesi pada daftar.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionView {
    /// ID sesi (dipakai untuk mengakhiri).
    pub session_id: String,
    /// Aplikasi.
    pub app: SessionApp,
    /// Alamat IP seperti dicatat Keycloak (US-110 AC1).
    pub ip_address: Option<String>,
    /// Waktu mulai.
    pub started_at: Option<OffsetDateTime>,
    /// Waktu terakhir aktif.
    pub last_active_at: Option<OffsetDateTime>,
    /// Sesi yang sedang dipakai pemanggil.
    pub is_current: bool,
}

impl fmt::Debug for SessionView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SessionView")
            .field("app", &self.app)
            .field("is_current", &self.is_current)
            .finish_non_exhaustive()
    }
}

/// Daftar sesi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionListView {
    /// ID daftar.
    pub session_list_id: Uuid,
    /// Keadaan.
    pub state: SessionListState,
    /// Sesi (hanya untuk `ready`).
    pub sessions: Vec<SessionView>,
}

fn unavailable(stage: &'static str) -> SessionError {
    tracing::error!(stage, "account_session_failed");
    SessionError::Unavailable
}

/// `sid` token pemanggil dalam pola aman (authn mewajibkan `sid` di realm akun manusia).
fn current_session(principal: &Principal) -> Result<String, SessionError> {
    principal
        .auth()
        .session_id()
        .filter(|s| valid_user_id(s))
        .map(str::to_owned)
        .ok_or_else(|| unavailable("session_id_missing"))
}

/// Principal harus berjenis akun kanal (lapis kedua di belakang kebijakan rute): akun realm lain tidak pernah
/// membuat niat untuk realm kanal ini.
fn ensure_channel(deps: &SessionDeps<'_>, principal: &Principal) -> Result<(), SessionError> {
    if principal.account_type() == deps.channel.account_type() {
        Ok(())
    } else {
        Err(unavailable("channel_account_type_mismatch"))
    }
}

fn intent(
    channel: SessionChannel,
    principal: &Principal,
    kind: IdpJobKind,
    cid: CorrelationId,
) -> IntentRequest {
    IntentRequest {
        account_id: principal.account_id(),
        realm: channel.realm(),
        kind,
        purpose: IntentPurpose::UserRequest,
        origin_intent_id: None,
        actor: IntentActor {
            actor_type: channel.actor_type(),
            account_id: Some(principal.account_id()),
        },
        correlation_id: cid,
    }
}

/// Aplikasi dari `clientId` sesi.
fn app_of(client_ids: &[String]) -> SessionApp {
    if client_ids.iter().any(|c| c == PATIENT_APP_CLIENT) {
        SessionApp::PatientApp
    } else if client_ids.iter().any(|c| c == BACKOFFICE_CLIENT) {
        SessionApp::Backoffice
    } else {
        SessionApp::Other
    }
}

/// AC1: meminta daftar sesi baru (atau memakai permintaan `pending` yang masih baru). Mengembalikan ID daftar.
pub async fn request_session_list(
    deps: &SessionDeps<'_>,
    principal: &Principal,
) -> Result<Uuid, SessionError> {
    ensure_channel(deps, principal)?;
    let current = current_session(principal)?;
    let mut tx = deps
        .pool
        .begin()
        .await
        .map_err(|_| unavailable("tx_open"))?;
    if let Some(id) = repo::pending_list_request(&mut tx, principal.account_id())
        .await
        .map_err(|_| unavailable("pending_lookup"))?
    {
        tx.commit().await.map_err(|_| unavailable("tx_close"))?;
        return Ok(id);
    }
    let intent_id = record_intent(
        &mut tx,
        &intent(
            deps.channel,
            principal,
            IdpJobKind::ListSessions,
            deps.correlation_id,
        ),
        deps.clock,
    )
    .await
    .map_err(|_| unavailable("intent"))?;
    let id = new_id();
    repo::insert_request(
        &mut tx,
        &NewSessionRequest {
            id,
            account_id: principal.account_id(),
            intent_id,
            current_session_id: &current,
            target_session_id: None,
        },
    )
    .await
    .map_err(|_| unavailable("request"))?;
    tx.commit().await.map_err(|_| unavailable("tx_close"))?;
    Ok(id)
}

/// AC1: keadaan dan isi daftar `session_list_id` milik pemanggil. Milik akun lain atau tidak ada = `NotFound`.
pub async fn session_list(
    deps: &SessionDeps<'_>,
    principal: &Principal,
    session_list_id: Uuid,
) -> Result<SessionListView, SessionError> {
    ensure_channel(deps, principal)?;
    let row = repo::list_request(deps.pool, session_list_id, principal.account_id())
        .await
        .map_err(|_| unavailable("list_lookup"))?
        .ok_or(SessionError::NotFound)?;
    let state = match (row.status.as_deref(), row.fresh) {
        (Some("succeeded"), true) => SessionListState::Ready,
        (Some("succeeded"), false) => SessionListState::Expired,
        (Some("pending"), true) => SessionListState::Pending,
        (Some("pending"), false) => SessionListState::Expired,
        _ => SessionListState::Failed,
    };
    let sessions = if state == SessionListState::Ready {
        // Sesi "Sesi ini" diukur terhadap token permintaan ini (dapat berbeda dari pembuat daftar).
        let me = principal.auth().session_id().unwrap_or_default();
        repo::list_entries(deps.pool, session_list_id)
            .await
            .map_err(|_| unavailable("entries"))?
            .into_iter()
            .map(|e| SessionView {
                app: app_of(&e.client_ids),
                is_current: e.idp_session_id == me,
                session_id: e.idp_session_id,
                ip_address: e.ip_address,
                started_at: e.started_at,
                last_active_at: e.last_access_at,
            })
            .collect()
    } else {
        Vec::new()
    };
    Ok(SessionListView {
        session_list_id,
        state,
        sessions,
    })
}

fn current_session_field() -> SessionError {
    SessionError::Validation(vec![FieldError::new(
        "session_id",
        "current_session",
        "Sesi ini diakhiri lewat menu keluar",
    )])
}

fn audit_ctx(deps: &SessionDeps<'_>) -> Result<AuditContext, SessionError> {
    let ip = deps
        .client_ip
        .ok_or_else(|| unavailable("client_ip_missing"))?;
    Ok(AuditContext::new(
        deps.correlation_id,
        Source::component(deps.channel.source()).ip(ip),
    ))
}

/// Aktor E-03: akun pemanggil; admin Ruang Sehat beserta sub-perannya saat aksi (PRD §7.2).
fn actor(channel: SessionChannel, principal: &Principal) -> Result<Actor, SessionError> {
    let code = |s: &str| Code::new(s).map_err(|_| unavailable("audit_code"));
    let roles = match channel {
        SessionChannel::Patient => Vec::new(),
        SessionChannel::Backoffice => principal
            .sub_roles()
            .iter()
            .map(|r| code(r.as_str()))
            .collect::<Result<_, _>>()?,
    };
    Ok(Actor::account(
        principal.account_id(),
        code(channel.actor_type())?,
        roles,
    ))
}

/// Galat di dalam transaksi.
#[derive(Debug)]
enum Work {
    NotListed,
    Stage(&'static str),
}

/// E-03 "diakhiri dari daftar sesi" (AC8): pelaku pemilik akun, objek akunnya, hanya nama field sesi (tanpa ID sesi).
fn ended_event(actor: &Actor, account_id: Uuid, ctx: &AuditContext) -> Result<AuditEvent, Work> {
    let code = |s: &str| Code::new(s).map_err(|_| Work::Stage("audit_code"));
    Ok(AuditEvent::new(
        EventCode::E03,
        code(ENDED_ACTION)?,
        actor.clone(),
        ObjectRef::with_uuid(&SESSION_OBJECT, account_id),
    )
    .outcome(Outcome::success())
    .context(ctx)
    .change(FieldChange::changed("idp_session")))
}

/// E-03 hasil gagal `no_listed_session`: "akhiri semua sesi lain" tanpa sesi lain di potret.
fn nothing_listed_event(
    actor: &Actor,
    account_id: Uuid,
    ctx: &AuditContext,
) -> Result<AuditEvent, Work> {
    let code = |s: &str| Code::new(s).map_err(|_| Work::Stage("audit_code"));
    Ok(AuditEvent::new(
        EventCode::E03,
        code(ENDED_ACTION)?,
        actor.clone(),
        ObjectRef::with_uuid(&SESSION_OBJECT, account_id),
    )
    .outcome(Outcome::failure(code("no_listed_session")?))
    .context(ctx))
}

/// Menyalin pencabutan yang sudah di-commit ke Valkey. Gagal tidak membatalkan aksi: `publish_revocation` sudah
/// menghapus penanda salinan lengkap (semua proses membaca PostgreSQL) dan mencoba ulang di latar belakang.
async fn publish(
    deps: &SessionDeps<'_>,
    directory: &AccountDirectory,
    recs: &[RecordedRevocation],
) {
    for rec in recs {
        if directory.publish_revocation(rec).await.is_err() {
            tracing::warn!(
                correlation_id = %deps.correlation_id,
                "account_session_revocation_publish_deferred"
            );
        }
    }
}

/// AC2, AC5, AC8: mengakhiri satu sesi lain milik pemanggil.
pub async fn end_session(
    deps: &SessionDeps<'_>,
    principal: &Principal,
    raw_session_id: &str,
) -> Result<(), SessionError> {
    // Bentuk di luar pola tidak mungkin ada di potret: sama dengan tidak ditemukan (KU-03).
    ensure_channel(deps, principal)?;
    if !valid_user_id(raw_session_id) {
        return Err(SessionError::NotFound);
    }
    let now = deps.clock.now();
    crate::modules::corporate::api::require_recent_authentication(principal, now)
        .map_err(|_| SessionError::ReauthRequired)?;
    let current = current_session(principal)?;
    if raw_session_id == current {
        return Err(current_session_field());
    }
    let directory = deps
        .revocations
        .ok_or_else(|| unavailable("revocations_not_configured"))?;
    let ctx = audit_ctx(deps)?;
    let me = principal.account_id();
    let target = raw_session_id.to_owned();
    let req = intent(
        deps.channel,
        principal,
        IdpJobKind::EndSession,
        deps.correlation_id,
    );
    let who = actor(deps.channel, principal)?;
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            if !repo::session_listed_for(conn, me, &target)
                .await
                .map_err(|_| Work::Stage("ownership"))?
            {
                return Err(Work::NotListed);
            }
            let rec = record_revocation_in_tx(
                conn,
                me,
                &target,
                RevocationReason::UserRevoke,
                now + USER_REVOCATION_TTL,
                now,
            )
            .await
            .map_err(|_| Work::Stage("revocation"))?;
            let intent_id = record_intent(conn, &req, &FixedClock::new(now))
                .await
                .map_err(|_| Work::Stage("intent"))?;
            repo::insert_request(
                conn,
                &NewSessionRequest {
                    id: new_id(),
                    account_id: me,
                    intent_id,
                    current_session_id: &current,
                    target_session_id: Some(&target),
                },
            )
            .await
            .map_err(|_| Work::Stage("request"))?;
            Ok((vec![rec], vec![ended_event(&who, me, &tx_ctx)?]))
        })
    })
    .await;
    match result {
        Ok(recs) => {
            publish(deps, directory, &recs).await;
            Ok(())
        }
        Err(AuditedTxError::Work(Work::NotListed)) => Err(SessionError::NotFound),
        Err(AuditedTxError::Work(Work::Stage(stage))) => Err(unavailable(stage)),
        Err(_) => Err(unavailable("end_session")),
    }
}

/// AC3, AC8: mengakhiri semua sesi lain milik pemanggil; "Sesi ini" tetap berjalan. Mengembalikan jumlah sesi yang
/// dicabut seketika (dari potret); sesi lain yang belum ada di potret diakhiri worker.
pub async fn end_other_sessions(
    deps: &SessionDeps<'_>,
    principal: &Principal,
) -> Result<usize, SessionError> {
    ensure_channel(deps, principal)?;
    let now = deps.clock.now();
    crate::modules::corporate::api::require_recent_authentication(principal, now)
        .map_err(|_| SessionError::ReauthRequired)?;
    let current = current_session(principal)?;
    let directory = deps
        .revocations
        .ok_or_else(|| unavailable("revocations_not_configured"))?;
    let ctx = audit_ctx(deps)?;
    let me = principal.account_id();
    let req = intent(
        deps.channel,
        principal,
        IdpJobKind::EndOtherSessions,
        deps.correlation_id,
    );
    let who = actor(deps.channel, principal)?;
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(deps.pool, deps.clock, move |conn| {
        Box::pin(async move {
            let others = repo::listed_other_sessions(conn, me, &current)
                .await
                .map_err(|_| Work::Stage("others"))?;
            let mut recs = Vec::with_capacity(others.len());
            let mut events = Vec::with_capacity(others.len().max(1));
            for sid in &others {
                recs.push(
                    record_revocation_in_tx(
                        conn,
                        me,
                        sid,
                        RevocationReason::UserRevoke,
                        now + USER_REVOCATION_TTL,
                        now,
                    )
                    .await
                    .map_err(|_| Work::Stage("revocation"))?,
                );
                events.push(ended_event(&who, me, &tx_ctx)?);
            }
            let intent_id = record_intent(conn, &req, &FixedClock::new(now))
                .await
                .map_err(|_| Work::Stage("intent"))?;
            repo::insert_request(
                conn,
                &NewSessionRequest {
                    id: new_id(),
                    account_id: me,
                    intent_id,
                    current_session_id: &current,
                    target_session_id: None,
                },
            )
            .await
            .map_err(|_| Work::Stage("request"))?;
            if events.is_empty() {
                // Tidak ada sesi lain di potret: permintaan tetap tercatat (E-03 hasil gagal, tanpa sesi yang dicabut
                // seketika); worker mengakhiri sesi lain yang ditemukannya di Keycloak (E-10 hasil job).
                events.push(nothing_listed_event(&who, me, &tx_ctx)?);
            }
            Ok((recs, events))
        })
    })
    .await;
    match result {
        Ok(recs) => {
            publish(deps, directory, &recs).await;
            Ok(recs.len())
        }
        Err(AuditedTxError::Work(Work::NotListed)) => Err(SessionError::NotFound),
        Err(AuditedTxError::Work(Work::Stage(stage))) => Err(unavailable(stage)),
        Err(_) => Err(unavailable("end_other_sessions")),
    }
}
