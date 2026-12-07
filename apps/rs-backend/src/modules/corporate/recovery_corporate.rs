//! Use case pemulihan akses HR korporat, bagian member area HR (A32-T13b; rancangan §3.4; ADR-032 butir 7.3;
//! KEPUTUSAN-905, -910, -919, -945, -948, -949). Semua jalur memakai `CorporateScope` (perusahaan dari keanggotaan
//! sesi, ADR-028 butir 1) dan kebijakan `Policy::corporate_hr()` (perusahaan Aktif).
//!
//! - **Daftar**: permintaan terbuka di perusahaan pemanggil. Permintaan HR lain yang belum ia jawab ditampilkan
//!   dengan identitas akun dari DB (nama akun, selain itu email tersamar `b***@domain`), BUKAN nama/keterangan
//!   isian pemohon yang dikendalikan penyerang (rancangan R2.6, KEPUTUSAN-919). Permintaan milik pemanggil sendiri
//!   ikut ditampilkan supaya HR yang menemukan ponselnya dapat membatalkan. Permintaan HR lain yang sudah
//!   dikonfirmasi pemanggil tampil terpisah (`confirmed_by_me`, rancangan A32-T15 K-11, KEPUTUSAN-1070) sampai final,
//!   supaya rekan itu dapat membatalkan selama masa tunggu (ADR-032 7.3); butir rekan memuat status.
//! - **Jawaban rekan (J1)**: objek dicari lebih dulu dan objek perusahaan lain atau milik pemanggil sendiri dijawab
//!   `404` `3001` (dicatat `corporate_object`); baru sesudah itu autentikasi ulang diperiksa (`auth_time` ≤ 5 menit,
//!   bila tidak `401` `2008`, KEPUTUSAN-910/945), sehingga kode 2008 tidak membocorkan keberadaan objek. Semua jawaban
//!   menuntut keanggotaan aktif di perusahaan yang sama (dikunci `FOR SHARE`). KONFIRMASI saja (R2.1, KEPUTUSAN-905,
//!   -951) menuntut syarat saksi: keanggotaan dibuat sebelum permintaan (`[USER]` Q-06), tanpa permintaan pemulihan
//!   terbuka sendiri, dan tidak dipulihkan dalam jendela `recent_recovery_block` (≥ 7 hari); bila tidak `409` `3117`
//!   (KEPUTUSAN-948); konfirmasi hanya di `new`/`awaiting_verification` (selain itu `409` `3005`). Penolakan tanpa
//!   syarat saksi (arah aman). Satu jawaban per rekan per permintaan (UQ, jawaban kedua `409` `3005`).
//!   Penolakan satu rekan menghentikan permintaan seketika: `rejected` `peer_rejected` sebelum disetujui, atau
//!   `cancelled` `peer_rejected` bila sudah `approved` (KEPUTUSAN-933), job eksekusi antre dibatalkan.
//! - **Batal lewat sesi**: pemilik (`owner_session`) atau HR rekan (`peer_cancelled`) membatalkan permintaan terbuka
//!   di perusahaannya; pembatalan pemilik tidak menghabiskan kuota (sama dengan `owner_token`).
//! - **Audit (ADR-005)**: E-04 per aksi dengan aktor akun HR, tenant perusahaan, dan hanya field kode
//!   (`status`, `reason_code`, `response`).

use super::recovery_domain::{Actor as FlowActor, RecoveryStatus, RecoveryTimings};
use super::recovery_reauth::require_recent_authentication;
use super::recovery_repo::{self as repo, EventDetails, Evidence, RepoError};
use super::recovery_service::{
    REQUEST_CANCELLED_ACTION, REQUEST_POLICY, RecoveryError, audit_code, cancel_execute_job,
    enqueue_cancel_notice, enqueue_kind_notice, repo_error, transition, transition_error,
};
use crate::modules::identity::api::{RecoveryAccount, recovery_accounts};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange,
    ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{CorporateScope, corporate_object};
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Pola rute (security log dan audit), bukan URL berisi ID.
pub(super) const PEER_RESPONSE_ROUTE: &str =
    "/v1/corporate/access-recovery-requests/{request_id}/peer-responses";
pub(super) const CANCEL_ROUTE: &str = "/v1/corporate/access-recovery-requests/{request_id}/cancel";

const PEER_RESPONDED_ACTION: &str = "corporate_access_recovery_peer_responded";
pub(super) const PEER_REJECTED_REASON: &str = "peer_rejected";
pub(super) const OWNER_SESSION_REASON: &str = "owner_session";
pub(super) const PEER_CANCELLED_REASON: &str = "peer_cancelled";
/// Alasan E-04 gagal untuk rekan yang tidak memenuhi syarat saksi (tanpa rincian syarat yang gagal di respons).
const PEER_NOT_ELIGIBLE: &str = "peer_not_eligible";

/// Ketergantungan satu pemanggilan use case korporat.
pub(super) struct HrCtx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) timings: RecoveryTimings,
    pub(super) client_ip: Option<IpAddr>,
}

/// Jawaban rekan HR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PeerAnswer {
    Confirm,
    Reject,
}

impl PeerAnswer {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Reject => "reject",
        }
    }
}

/// Permintaan terbuka HR lain: menunggu jawaban pemanggil, atau sudah ia konfirmasi.
#[derive(Debug)]
pub(super) struct PeerRequestView {
    pub(super) request_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: RecoveryStatus,
    /// Nama akun pemohon dari DB bila ada, selain itu email akun tersamar.
    pub(super) requester_display: String,
}

/// Permintaan terbuka milik pemanggil sendiri.
#[derive(Debug)]
pub(super) struct OwnRequestView {
    pub(super) request_id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) status: RecoveryStatus,
}

/// Isi daftar korporat.
#[derive(Debug)]
pub(super) struct HrRecoveryList {
    pub(super) awaiting_my_response: Vec<PeerRequestView>,
    pub(super) my_open_requests: Vec<OwnRequestView>,
    /// Permintaan terbuka HR lain yang sudah dikonfirmasi pemanggil (K-11).
    pub(super) confirmed_by_me: Vec<PeerRequestView>,
}

/// Jawaban rekan yang tercatat di DB (nilai CHECK `ck_car_peer_response_response`).
const CONFIRM_RESPONSE: &str = "confirm";

/// Ke daftar mana satu baris permintaan terbuka masuk untuk pemanggil.
#[derive(Debug, PartialEq, Eq)]
enum ListPlacement {
    Own,
    AwaitingMyResponse,
    ConfirmedByMe,
    /// Sudah ditolak pemanggil (permintaan semestinya final) atau nilai jawaban tidak dikenal: tidak ditampilkan.
    Hidden,
}

fn placement(is_mine: bool, my_response: Option<&str>) -> ListPlacement {
    match (is_mine, my_response) {
        (true, _) => ListPlacement::Own,
        (false, None) => ListPlacement::AwaitingMyResponse,
        (false, Some(CONFIRM_RESPONSE)) => ListPlacement::ConfirmedByMe,
        (false, Some(_)) => ListPlacement::Hidden,
    }
}

/// Email tersamar untuk ditampilkan: huruf pertama bagian lokal + `***` + `@domain` (KEPUTUSAN-911, -919).
/// Email tanpa `@` atau dengan bagian lokal kosong = `***`.
pub(super) fn mask_email(email: &str) -> String {
    match email.split_once('@') {
        Some((local, domain)) if !local.is_empty() && !domain.is_empty() => {
            let first: String = local.chars().take(1).collect();
            format!("{first}***@{domain}")
        }
        _ => "***".to_owned(),
    }
}

/// Identitas akun untuk ditampilkan ke rekan atau staf: nama akun bila ada, selain itu email tersamar.
pub(super) fn account_display(a: &RecoveryAccount) -> String {
    match &a.full_name {
        Some(n) if !n.expose().trim().is_empty() => n.expose().trim().to_owned(),
        _ => mask_email(a.email.expose()),
    }
}

fn hr_actor(scope: &CorporateScope) -> Result<AuditActor, RecoveryError> {
    let principal = scope.principal();
    let code = |v: &str| Code::new(v).map_err(|_| RecoveryError::Internal("actor"));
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

fn hr_audit_context(scope: &CorporateScope, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        scope.principal().correlation_id(),
        Source::component(SourceComponent::CorporatePortal).ip(ip),
    )
}

fn code_value(v: &str) -> Result<Value, RecoveryError> {
    Value::code(v).map_err(|_| RecoveryError::Internal("audit_value"))
}

fn audited_error(e: AuditedTxError<RecoveryError>) -> RecoveryError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => RecoveryError::Internal("audit"),
        AuditedTxError::Database { .. } => RecoveryError::Unavailable,
    }
}

/// Daftar permintaan terbuka di perusahaan pemanggil (tanpa isian pemohon).
pub(super) async fn list_for_hr(
    ctx: &HrCtx<'_>,
    scope: &CorporateScope,
) -> Result<HrRecoveryList, RecoveryError> {
    let me = scope.account_id();
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let rows = repo::open_requests_for_client(&mut conn, scope.corporate_client_id(), me)
        .await
        .map_err(repo_error)?;
    let others: Vec<Uuid> = rows
        .iter()
        .filter(|r| {
            matches!(
                placement(r.hr_account_id == me, r.my_response.as_deref()),
                ListPlacement::AwaitingMyResponse | ListPlacement::ConfirmedByMe
            )
        })
        .map(|r| r.hr_account_id)
        .collect();
    let accounts = recovery_accounts(&mut conn, &others)
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let mut list = HrRecoveryList {
        awaiting_my_response: Vec::new(),
        my_open_requests: Vec::new(),
        confirmed_by_me: Vec::new(),
    };
    for r in rows {
        let status =
            RecoveryStatus::parse(&r.status).ok_or(RecoveryError::Internal("corrupt_row"))?;
        let place = placement(r.hr_account_id == me, r.my_response.as_deref());
        if place == ListPlacement::Own {
            list.my_open_requests.push(OwnRequestView {
                request_id: r.request_id,
                created_at: r.created_at,
                status,
            });
            continue;
        }
        let target = match place {
            ListPlacement::AwaitingMyResponse => &mut list.awaiting_my_response,
            ListPlacement::ConfirmedByMe => &mut list.confirmed_by_me,
            ListPlacement::Own | ListPlacement::Hidden => continue,
        };
        let account = accounts
            .iter()
            .find(|a| a.id == r.hr_account_id)
            .ok_or(RecoveryError::Internal("account_missing"))?;
        target.push(PeerRequestView {
            request_id: r.request_id,
            created_at: r.created_at,
            status,
            requester_display: account_display(account),
        });
    }
    Ok(list)
}

/// Permintaan `request_id` milik perusahaan pemanggil (selain itu `404`, percobaan lintas perusahaan dicatat).
async fn visible_request(
    ctx: &HrCtx<'_>,
    scope: &CorporateScope,
    route: &str,
    request_id: Uuid,
) -> Result<repo::RequestOwner, RecoveryError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| RecoveryError::Unavailable)?;
    let found = repo::request_owner(&mut conn, request_id)
        .await
        .map_err(repo_error)?;
    corporate_object(scope, route, found, |o| o.corporate_client_id)
        .map_err(|_| RecoveryError::NotFound)
}

/// Jawaban rekan HR (J1) atas permintaan HR lain di perusahaannya.
pub(super) async fn respond_as_peer(
    ctx: &HrCtx<'_>,
    scope: &CorporateScope,
    request_id: Uuid,
    answer: Result<PeerAnswer, RecoveryError>,
) -> Result<(), RecoveryError> {
    let ip = ctx.client_ip.ok_or(RecoveryError::Internal("client_ip"))?;
    let owner = visible_request(ctx, scope, PEER_RESPONSE_ROUTE, request_id).await?;
    let me = scope.account_id();
    // Permintaan milik sendiri bukan objek aksi rekan (rancangan §3.4): 404 seperti objek tidak ada.
    if owner.hr_account_id == me {
        return Err(RecoveryError::NotFound);
    }
    // Autentikasi ulang SESUDAH objek terbukti milik perusahaan pemanggil (kode 2008 tidak membocorkan objek).
    require_recent_authentication(scope.principal(), ctx.clock.now())
        .map_err(|_| RecoveryError::ReauthRequired)?;
    // Isian dibaca sesudah objek dan autentikasi ulang (urutan 404 → 2008 → 422), supaya isian rusak tidak
    // mendahului penolakan objek perusahaan lain.
    let answer = answer?;
    let now = ctx.clock.now();
    let since = now - ctx.timings.recent_recovery_block;
    let client_id = scope.corporate_client_id();
    let correlation_id = scope.principal().correlation_id();
    let audit_ctx = hr_audit_context(scope, ip);
    let actor = hr_actor(scope)?;
    let result = in_audited_tx(ctx.pool, ctx.clock, |conn| {
        let actor = actor.clone();
        let audit_ctx = audit_ctx.clone();
        Box::pin(async move {
            // Kunci-dulu (KEPUTUSAN-934): keanggotaan rekan, lalu proyeksi permintaan.
            let membership = repo::lock_active_membership(conn, me)
                .await
                .map_err(repo_error)?
                .filter(|m| m.corporate_client_id == client_id)
                .ok_or(RecoveryError::SeparationOfDuties)?;
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_error)?
                .filter(|s| s.corporate_client_id == client_id)
                .ok_or(RecoveryError::NotFound)?;
            let status = RecoveryStatus::parse(&state.status)
                .ok_or(RecoveryError::Internal("corrupt_row"))?;
            if !status.is_open() {
                return Err(RecoveryError::StatusConflict);
            }
            if answer == PeerAnswer::Confirm {
                // Konfirmasi hanya sebelum verifikasi selesai (rancangan R2.2; review keamanan 16e605c L-1).
                if !matches!(
                    status,
                    RecoveryStatus::New | RecoveryStatus::AwaitingVerification
                ) {
                    return Err(RecoveryError::StatusConflict);
                }
                // Syarat saksi hanya untuk konfirmasi (KEPUTUSAN-905, R2.1; review 16e605c M-1): tanpa permintaan
                // terbuka sendiri, tidak baru dipulihkan, dan keanggotaan dibuat SEBELUM permintaan (`[USER]` Q-06,
                // KEPUTUSAN-920/951; dibaca di transaksi yang sama, keanggotaan terkunci FOR SHARE).
                // Jam server di kedua sisi (KEPUTUSAN-966); permintaan lama tanpa recorded_at = tidak memenuhi.
                let request_recorded_at = repo::request_recorded_at(conn, request_id)
                    .await
                    .map_err(repo_error)?
                    .ok_or(RecoveryError::NotFound)?;
                if request_recorded_at.is_none_or(|r| membership.recorded_at >= r)
                    || repo::has_open_request(conn, me).await.map_err(repo_error)?
                    || repo::executed_since(conn, me, since)
                        .await
                        .map_err(repo_error)?
                {
                    return Err(RecoveryError::SeparationOfDuties);
                }
            }
            repo::insert_peer_response(
                conn,
                &repo::NewPeerResponse {
                    id: new_id(),
                    created_at: now,
                    request_id,
                    requester_account_id: state.hr_account_id,
                    hr_account_id: me,
                    corporate_member_id: membership.member_id,
                    corporate_client_id: client_id,
                    response: answer.as_str(),
                },
            )
            .await
            .map_err(|e| match e {
                RepoError::PeerAlreadyResponded => RecoveryError::StatusConflict,
                other => repo_error(other),
            })?;
            let mut event = AuditEvent::new(
                EventCode::E04,
                audit_code(PEER_RESPONDED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&audit_ctx)
            .change(FieldChange::new(
                "response",
                None,
                Some(code_value(answer.as_str())?),
            ));
            if answer == PeerAnswer::Reject {
                let to = if status == RecoveryStatus::Approved {
                    RecoveryStatus::Cancelled
                } else {
                    RecoveryStatus::Rejected
                };
                transition(
                    conn,
                    request_id,
                    FlowActor::CorporateAdmin,
                    EventDetails {
                        event_id: new_id(),
                        actor: FlowActor::CorporateAdmin,
                        actor_account_id: Some(me),
                        reason_code: Some(PEER_REJECTED_REASON),
                        correlation_id,
                        at: now,
                        hr_account_id: state.hr_account_id,
                        corporate_client_id: client_id,
                        evidence: Evidence::default(),
                    },
                    to,
                )
                .await
                .map_err(transition_error)?;
                cancel_execute_job(conn, request_id, now).await?;
                // `kind` daftar tertutup (rancangan A32-T14 §4.1, §4.3 butir 1): penolakan rekan adalah transisi ke
                // `rejected` atau `cancelled`, jadi pemberitahuannya `request_rejected`/`request_cancelled` tanpa kunci
                // dedupe `request_created` (A32-T14 B8a).
                if to == RecoveryStatus::Cancelled {
                    enqueue_cancel_notice(conn, request_id, now).await?;
                } else {
                    enqueue_kind_notice(conn, "request_rejected", request_id, now).await?;
                }
                event = event
                    .change(FieldChange::new(
                        "status",
                        Some(code_value(status.as_str())?),
                        Some(code_value(to.as_str())?),
                    ))
                    .change(FieldChange::new(
                        "reason_code",
                        None,
                        Some(code_value(PEER_REJECTED_REASON)?),
                    ));
            }
            Ok(((), vec![event]))
        })
    })
    .await
    .map_err(audited_error);
    if matches!(result, Err(RecoveryError::SeparationOfDuties)) {
        record_peer_refusal(ctx, scope, request_id, client_id, ip).await;
    }
    result
}

/// E-04 hasil gagal untuk rekan yang tidak memenuhi syarat saksi (transaksi terpisah; galat hanya ke log).
async fn record_peer_refusal(
    ctx: &HrCtx<'_>,
    scope: &CorporateScope,
    request_id: Uuid,
    client_id: Uuid,
    ip: IpAddr,
) {
    let Ok(actor) = hr_actor(scope) else {
        return;
    };
    let audit_ctx = hr_audit_context(scope, ip);
    let r = in_audited_tx(ctx.pool, ctx.clock, |_conn| {
        let actor = actor.clone();
        let audit_ctx = audit_ctx.clone();
        Box::pin(async move {
            let event = AuditEvent::new(
                EventCode::E04,
                audit_code(PEER_RESPONDED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(client_id)
            .outcome(Outcome::failure(audit_code(PEER_NOT_ELIGIBLE)?))
            .context(&audit_ctx);
            Ok::<_, RecoveryError>(((), vec![event]))
        })
    })
    .await;
    if r.is_err() {
        tracing::error!("corporate_recovery_peer_refusal_audit_failed");
    }
}

/// Pembatalan lewat sesi HR: pemilik atau rekan di perusahaan yang sama.
pub(super) async fn cancel_by_session(
    ctx: &HrCtx<'_>,
    scope: &CorporateScope,
    request_id: Uuid,
) -> Result<(), RecoveryError> {
    let ip = ctx.client_ip.ok_or(RecoveryError::Internal("client_ip"))?;
    visible_request(ctx, scope, CANCEL_ROUTE, request_id).await?;
    let me = scope.account_id();
    let now = ctx.clock.now();
    let client_id = scope.corporate_client_id();
    let correlation_id = scope.principal().correlation_id();
    let audit_ctx = hr_audit_context(scope, ip);
    let actor = hr_actor(scope)?;
    in_audited_tx(ctx.pool, ctx.clock, |conn| {
        let actor = actor.clone();
        let audit_ctx = audit_ctx.clone();
        Box::pin(async move {
            let state = repo::lock_state(conn, request_id)
                .await
                .map_err(repo_error)?
                .filter(|s| s.corporate_client_id == client_id)
                .ok_or(RecoveryError::NotFound)?;
            let status = RecoveryStatus::parse(&state.status)
                .ok_or(RecoveryError::Internal("corrupt_row"))?;
            if !status.is_open() {
                return Err(RecoveryError::StatusConflict);
            }
            let reason = if state.hr_account_id == me {
                OWNER_SESSION_REASON
            } else {
                PEER_CANCELLED_REASON
            };
            transition(
                conn,
                request_id,
                FlowActor::CorporateAdmin,
                EventDetails {
                    event_id: new_id(),
                    actor: FlowActor::CorporateAdmin,
                    actor_account_id: Some(me),
                    reason_code: Some(reason),
                    correlation_id,
                    at: now,
                    hr_account_id: state.hr_account_id,
                    corporate_client_id: client_id,
                    evidence: Evidence::default(),
                },
                RecoveryStatus::Cancelled,
            )
            .await
            .map_err(transition_error)?;
            cancel_execute_job(conn, request_id, now).await?;
            enqueue_cancel_notice(conn, request_id, now).await?;
            let event = AuditEvent::new(
                EventCode::E04,
                audit_code(REQUEST_CANCELLED_ACTION)?,
                actor,
                ObjectRef::with_uuid(&REQUEST_POLICY, request_id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&audit_ctx)
            .change(FieldChange::new(
                "status",
                Some(code_value(status.as_str())?),
                Some(code_value(RecoveryStatus::Cancelled.as_str())?),
            ))
            .change(FieldChange::new(
                "reason_code",
                None,
                Some(code_value(reason)?),
            ));
            Ok(((), vec![event]))
        })
    })
    .await
    .map_err(audited_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: rancangan A32-T15 K-11, KEPUTUSAN-1070 (NEGATIF): hanya jawaban `confirm` pemanggil yang masuk
    // `confirmed_by_me`; milik sendiri selalu `Own`; penolakan atau nilai lain tidak ditampilkan
    #[test]
    fn list_placement_puts_only_confirmations_of_others_in_confirmed_by_me() {
        assert_eq!(placement(true, None), ListPlacement::Own);
        assert_eq!(placement(true, Some("confirm")), ListPlacement::Own);
        assert_eq!(placement(false, None), ListPlacement::AwaitingMyResponse);
        assert_eq!(
            placement(false, Some("confirm")),
            ListPlacement::ConfirmedByMe
        );
        assert_eq!(placement(false, Some("reject")), ListPlacement::Hidden);
        assert_eq!(placement(false, Some("CONFIRM")), ListPlacement::Hidden);
        assert_eq!(placement(false, Some("")), ListPlacement::Hidden);
    }

    // trace: rancangan R2.6, KEPUTUSAN-911/919: email ditampilkan tersamar, tidak pernah utuh
    #[test]
    fn email_is_masked_to_first_character_and_domain() {
        assert_eq!(mask_email("budi.santoso@contoh.co.id"), "b***@contoh.co.id");
        assert_eq!(mask_email("a@b.id"), "a***@b.id");
        assert_eq!(mask_email("@b.id"), "***");
        assert_eq!(mask_email("tanpa-at"), "***");
        assert_eq!(mask_email("x@"), "***");
    }
}
