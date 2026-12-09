//! Antrean dan keputusan Verifikator atas pengajuan perubahan data legal perusahaan (CR-054 P2 Bagian B; jawaban pemilik
//! Q4, KEPUTUSAN-1600). Semua rute berkebijakan `Policy::rs_admin(&[Verifier])` (pola verifikasi perusahaan US-1902;
//! sub-peran lain termasuk Super Admin `403`, token realm lain `401`).
//!
//! - **Antrean** ([`queue`]): pengajuan yang belum diputuskan, terlama dulu, kursor `(created_at, id)`. Tanpa NIB/NPWP.
//! - **Detail** ([`detail`]): data lama dan data baru (NIB dan NPWP lengkap untuk Verifikator, Terbatas DD A20; dibawa
//!   [`Sensitive`] sampai DTO), jenis dokumen, pengaju (nama akun atau email tersamar), keputusan. Pembukaan detail
//!   mencatat E-05 `corporate_legal_change_detail_opened` yang di-commit sebelum data dikembalikan (pola CR-037).
//! - **Dokumen** ([`document_url`]): URL unduh berumur pendek lewat modul `platform` (`FileAccess::StaffCorporate`,
//!   E-05 sebelum URL terbit), hanya untuk berkas yang terikat pada pengajuan itu.
//! - **Keputusan** ([`approve`], [`reject`]): satu `in_audited_tx` yang mengunci baris perusahaan `FOR UPDATE` (berurutan
//!   dengan pengajuan HR), memeriksa keputusan belum ada (`3005`, keputusan pertama menang, juga dijaga UQ
//!   `request_id`), pemisahan tugas (email akun Verifikator = email akun HR pengaju setelah dinormalisasi = `3117`, pola
//!   KEPUTUSAN-940), lalu untuk persetujuan: perusahaan masih Aktif (`3005`), NIB baru belum dipakai perusahaan Aktif lain
//!   (`3116`, CR-035), `UPDATE corporate_client` hanya field yang diajukan (Master, ADR-003; nilai sebelumnya disimpan di
//!   baris keputusan). Penolakan wajib kode alasan aktif dari daftar alasan penolakan perusahaan (konteks
//!   `corporate_rejection`, pola US-1902) dan tidak mengubah data perusahaan.
//! - **Invoice** yang sudah terbit menyalin data perusahaan saat terbit (KEPUTUSAN-1323), jadi tidak berubah; invoice
//!   berikutnya memakai data baru (Q4).
//! - **Email** (Q4): di transaksi keputusan, email ke semua HR aktif perusahaan (`notification::enqueue_corporate`)
//!   dengan templat katalog statis tanpa NPWP, NIB, atau nama baru (detail dibaca di member area).
//! - **Audit**: E-10 `corporate_legal_change_approved`/`_rejected` atas objek pengajuan (keputusan dan kode alasan), dan
//!   saat disetujui E-10 `corporate_client_legal_data_changed` atas perusahaan dengan nilai sebelum/sesudah menurut
//!   [`LEGAL_DATA_POLICY`] (nama teks disaring, NIB/NPWP 4 digit terakhir). Penolakan aturan tercatat E-10 hasil gagal.

use super::domain::{RequestStatus, last4};
use super::repo;
use super::{
    AuditWork, DETAIL_POLICY, LEGAL_DATA_POLICY, LEGAL_REQUEST_POLICY, audit_code, code_value,
    digits_value, record_failed,
};
use crate::modules::corporate::domain::{
    DocumentKind, QueueCursor, REJECTION_CONTEXT, RejectionReason,
};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::recovery_corporate::account_display;
use crate::modules::identity::api::{normalize_hr_email, recovery_accounts};
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileStorage, UploadPurpose,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, CorporateClientStatus, Principal};
use envelope::{FieldError, Meta};
use foundation::{Clock, Sensitive, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::convert::Infallible;
use std::fmt;
use std::net::IpAddr;
use time::OffsetDateTime;

/// Sub-peran yang boleh membuka dokumen pengajuan (sama dengan kebijakan rute).
const VERIFIER_ROLES: &[AdminSubRole] = &[AdminSubRole::Verifier];
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

const DETAIL_OPENED_ACTION: &str = "corporate_legal_change_detail_opened";
const APPROVED_ACTION: &str = "corporate_legal_change_approved";
const REJECTED_ACTION: &str = "corporate_legal_change_rejected";
const DATA_CHANGED_ACTION: &str = "corporate_client_legal_data_changed";

/// Rute dokumen untuk security log.
pub(super) const DOCUMENT_ROUTE: &str = "/backoffice/v1/corporate-legal-change-requests/{request_id}/documents/{document_kind}/download-url";

fn db(_: sqlx::Error) -> CorporateError {
    CorporateError::Database
}

fn client_ip(principal: &Principal, route: &str) -> Result<IpAddr, CorporateError> {
    principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })
}

pub(super) fn audit_context(principal: &Principal, ip: IpAddr) -> AuditContext {
    AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    )
}

pub(super) fn staff_actor(principal: &Principal) -> Result<Actor, CorporateError> {
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

/// Email akun `a` ternormalisasi sama dengan email akun `b` (pemeriksaan "staf terkait", KEPUTUSAN-940).
pub(super) async fn same_person(
    conn: &mut PgConnection,
    a: Uuid,
    b: Uuid,
) -> Result<bool, CorporateError> {
    let accounts = recovery_accounts(conn, &[a, b])
        .await
        .map_err(|_| CorporateError::Database)?;
    let email = |id: Uuid| {
        accounts
            .iter()
            .find(|x| x.id == id)
            .and_then(|x| normalize_hr_email(x.email.expose()))
    };
    Ok(matches!((email(a), email(b)), (Some(x), Some(y)) if x == y))
}

/// Satu item antrean.
#[derive(Debug)]
pub(super) struct QueueItemView {
    pub(super) request_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) legal_name: String,
    pub(super) changed_fields: Vec<&'static str>,
    pub(super) submitted_at: OffsetDateTime,
}

fn fields(name: bool, nib: bool, npwp: bool) -> Vec<&'static str> {
    [(name, "legal_name"), (nib, "nib"), (npwp, "npwp")]
        .into_iter()
        .filter_map(|(on, f)| on.then_some(f))
        .collect()
}

/// Antrean pengajuan yang belum diputuskan.
pub(super) async fn queue(
    pool: &PgPool,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<QueueItemView>, Meta), CorporateError> {
    let limit = limit.unwrap_or(DEFAULT_PAGE_SIZE).clamp(1, MAX_PAGE_SIZE);
    let mut conn = pool.acquire().await.map_err(db)?;
    let mut rows = repo::queue(
        &mut conn,
        cursor.as_ref().map(|c| c.submitted_at),
        cursor.as_ref().map(|c| c.id),
        limit + 1,
    )
    .await
    .map_err(db)?;
    let has_more = i64::try_from(rows.len()).unwrap_or(i64::MAX) > limit;
    rows.truncate(usize::try_from(limit).unwrap_or(0));
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.created_at, r.id).encode())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| QueueItemView {
            request_id: r.id,
            corporate_client_id: r.corporate_client_id,
            legal_name: r.legal_name,
            changed_fields: fields(r.changes_legal_name, r.changes_nib, r.changes_npwp),
            submitted_at: r.created_at,
        })
        .collect();
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Detail pengajuan untuk Verifikator. NPWP lama dan baru lengkap (Terbatas): [`Sensitive`], `Debug` manual.
pub(super) struct DetailView {
    pub(super) request_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) company_status: CorporateClientStatus,
    pub(super) status: RequestStatus,
    pub(super) current_legal_name: String,
    pub(super) current_nib: String,
    pub(super) current_npwp: Sensitive<String>,
    pub(super) new_legal_name: Option<String>,
    pub(super) new_nib: Option<String>,
    pub(super) new_npwp: Option<Sensitive<String>>,
    pub(super) documents: Vec<DocumentKind>,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) submitted_by: String,
    pub(super) decided_at: Option<OffsetDateTime>,
    pub(super) reason_code: Option<String>,
    pub(super) nib_in_use_by_active: bool,
    pub(super) can_decide: bool,
    pub(super) submitted_by_related_staff: bool,
}

impl fmt::Debug for DetailView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DetailView")
            .field("request_id", &self.request_id)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Detail pengajuan; E-05 di-commit sebelum data dikembalikan. Tidak ada = `404` tanpa event.
pub(super) async fn detail(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<DetailView, CorporateError> {
    let ip = client_ip(principal, route)?;
    let mut conn = pool.acquire().await.map_err(db)?;
    let r = repo::request(&mut conn, request_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let client = repo::client_detail(&mut conn, r.corporate_client_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let status = RequestStatus::from_decision(r.decision.as_deref())
        .ok_or(CorporateError::Internal("legal_change_decision_invalid"))?;
    let company_status = CorporateClientStatus::parse(&client.status)
        .ok_or(CorporateError::Internal("corporate_client_status"))?;
    let documents = repo::documents(&mut conn, request_id)
        .await
        .map_err(db)?
        .iter()
        .map(|d| {
            DocumentKind::parse(&d.document_kind)
                .ok_or(CorporateError::Internal("legal_change_document_kind"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let nib_in_use_by_active = match &r.new_nib {
        Some(n) => repo::nib_used_by_other_active(&mut conn, r.corporate_client_id, n)
            .await
            .map_err(db)?,
        None => false,
    };
    let related = same_person(&mut conn, principal.account_id(), r.created_by).await?;
    let accounts = recovery_accounts(&mut conn, &[r.created_by])
        .await
        .map_err(|_| CorporateError::Database)?;
    drop(conn);
    let submitted_by = accounts
        .first()
        .map_or_else(|| "***".to_owned(), account_display);

    let event = AuditEvent::new(
        EventCode::E05,
        audit_code(DETAIL_OPENED_ACTION)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&DETAIL_POLICY, r.corporate_client_id),
    )
    .tenant(r.corporate_client_id)
    .outcome(Outcome::success())
    .context(&audit_context(principal, ip));
    in_audited_tx(pool, clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    })?;

    Ok(DetailView {
        request_id,
        corporate_client_id: r.corporate_client_id,
        company_status,
        status,
        current_legal_name: client.legal_name,
        current_nib: client.nib,
        current_npwp: Sensitive::new(client.npwp),
        new_legal_name: r.new_legal_name,
        new_nib: r.new_nib,
        new_npwp: r.new_npwp.map(Sensitive::new),
        documents,
        submitted_at: r.created_at,
        submitted_by,
        decided_at: r.decided_at,
        reason_code: r.reason_code,
        nib_in_use_by_active,
        can_decide: status == RequestStatus::Pending
            && company_status == CorporateClientStatus::Active
            && !related,
        submitted_by_related_staff: related,
    })
}

/// URL unduh dokumen `kind` pengajuan `request_id` (berkas lain = `404`).
pub(super) async fn document_url(
    pool: &PgPool,
    clock: &dyn Clock,
    storage: &FileStorage,
    principal: &Principal,
    request_id: Uuid,
    kind: &str,
) -> Result<DownloadTicket, CorporateError> {
    let ip = client_ip(principal, DOCUMENT_ROUTE)?;
    let kind = DocumentKind::parse(kind).ok_or(CorporateError::NotFound)?;
    let mut conn = pool.acquire().await.map_err(db)?;
    let r = repo::request(&mut conn, request_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let file = repo::documents(&mut conn, request_id)
        .await
        .map_err(db)?
        .into_iter()
        .find(|d| d.document_kind == kind.as_str())
        .ok_or(CorporateError::NotFound)?
        .stored_file_id;
    drop(conn);
    files::issue_download_url(
        pool,
        clock,
        storage,
        principal,
        &audit_context(principal, ip),
        DownloadRequest {
            stored_file_id: file,
            purpose: UploadPurpose::CorporateDocument,
            route: DOCUMENT_ROUTE,
            access: FileAccess::StaffCorporate {
                roles: VERIFIER_ROLES,
                corporate_client_id: r.corporate_client_id,
            },
        },
    )
    .await
    .map_err(CorporateError::File)
}

/// Hasil keputusan.
#[derive(Debug)]
pub(super) struct DecisionView {
    pub(super) request_id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) decided_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Rule {
    AlreadyDecided,
    Related,
    NotActive,
    NibInUse,
    ReasonInactive,
}

impl Rule {
    fn reason(self) -> &'static str {
        match self {
            Self::AlreadyDecided => "already_decided",
            Self::Related => "separation_of_duties",
            Self::NotActive => "company_not_active",
            Self::NibInUse => "nib_in_use_by_active_company",
            Self::ReasonInactive => "reason_inactive",
        }
    }

    fn error(self) -> CorporateError {
        match self {
            Self::AlreadyDecided | Self::NotActive => CorporateError::AlreadyDecided,
            Self::Related => CorporateError::SeparationOfDuties,
            Self::NibInUse => CorporateError::NibInUseByActive,
            Self::ReasonInactive => invalid_reason(),
        }
    }
}

fn invalid_reason() -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(
        "reason_code",
        "invalid_choice",
        "Pilih alasan penolakan dari daftar",
    )])
}

/// Verifikator menyetujui pengajuan: data perusahaan diganti.
pub(super) async fn approve(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
) -> Result<DecisionView, CorporateError> {
    decide(pool, clock, principal, route, request_id, None).await
}

/// Verifikator menolak pengajuan dengan kode alasan; data perusahaan tidak berubah.
pub(super) async fn reject(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
    reason_code: &str,
) -> Result<DecisionView, CorporateError> {
    let reason = RejectionReason::parse(reason_code).ok_or_else(invalid_reason)?;
    decide(pool, clock, principal, route, request_id, Some(reason)).await
}

fn decision_event(
    principal: &Principal,
    ctx: &AuditContext,
    client: Uuid,
    request_id: Uuid,
    action: &str,
    outcome: Outcome,
) -> Result<AuditEvent, CorporateError> {
    Ok(AuditEvent::new(
        EventCode::E10,
        audit_code(action)?,
        staff_actor(principal)?,
        ObjectRef::with_uuid(&LEGAL_REQUEST_POLICY, request_id),
    )
    .tenant(client)
    .outcome(outcome)
    .context(ctx))
}

async fn decide(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    route: &str,
    request_id: Uuid,
    reason: Option<RejectionReason>,
) -> Result<DecisionView, CorporateError> {
    let ip = client_ip(principal, route)?;
    let ctx = audit_context(principal, ip);
    let (approve, action) = match reason {
        None => (true, APPROVED_ACTION),
        Some(_) => (false, REJECTED_ACTION),
    };
    // Pengajuan tidak ada = 404 tanpa event; perusahaan pengajuan dibaca dulu untuk kunci baris dan tenant audit.
    let mut conn = pool.acquire().await.map_err(db)?;
    let client = repo::request(&mut conn, request_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?
        .corporate_client_id;
    drop(conn);

    let staff = principal.account_id();
    let now = clock.now();
    let tx_principal = principal.clone();
    let tx_ctx = ctx.clone();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = repo::lock_client(conn, client)
                .await?
                .ok_or(AuditWork::Corporate(CorporateError::NotFound))?;
            let r = repo::request(conn, request_id)
                .await?
                .ok_or(AuditWork::Corporate(CorporateError::NotFound))?;
            if r.decision.is_some() {
                return Err(AuditWork::Rule(Rule::AlreadyDecided));
            }
            if same_person(conn, staff, r.created_by)
                .await
                .map_err(AuditWork::Corporate)?
            {
                return Err(AuditWork::Rule(Rule::Related));
            }
            let mut events = Vec::with_capacity(2);
            let mut decision_ev = decision_event(
                &tx_principal,
                &tx_ctx,
                client,
                request_id,
                action,
                Outcome::success(),
            )
            .map_err(AuditWork::Corporate)?
            .change(FieldChange::new(
                "decision",
                None,
                Some(
                    code_value(if approve { "approved" } else { "rejected" })
                        .map_err(AuditWork::Corporate)?,
                ),
            ));
            let (prev_name, prev_nib, prev_npwp) = if approve {
                if current.status != CorporateClientStatus::Active.as_str() {
                    return Err(AuditWork::Rule(Rule::NotActive));
                }
                if let Some(n) = &r.new_nib
                    && repo::nib_used_by_other_active(conn, client, n).await?
                {
                    return Err(AuditWork::Rule(Rule::NibInUse));
                }
                let updated = repo::update_client_legal(
                    conn,
                    client,
                    r.new_legal_name.as_deref(),
                    r.new_nib.as_deref(),
                    r.new_npwp.as_deref(),
                    staff,
                    now,
                )
                .await?;
                if !updated {
                    // Tidak mungkin di bawah kunci baris (status sudah diperiksa); batalkan seluruhnya.
                    return Err(AuditWork::Corporate(CorporateError::Database));
                }
                let mut data_ev = AuditEvent::new(
                    EventCode::E10,
                    audit_code(DATA_CHANGED_ACTION).map_err(AuditWork::Corporate)?,
                    staff_actor(&tx_principal).map_err(AuditWork::Corporate)?,
                    ObjectRef::with_uuid(&LEGAL_DATA_POLICY, client),
                )
                .tenant(client)
                .outcome(Outcome::success())
                .context(&tx_ctx);
                if let Some(n) = &r.new_legal_name {
                    data_ev = data_ev.change(FieldChange::new(
                        "legal_name",
                        Some(Value::text(&current.legal_name)),
                        Some(Value::text(n)),
                    ));
                }
                if let Some(n) = &r.new_nib {
                    data_ev = data_ev.change(FieldChange::new(
                        "nib",
                        Some(digits_value(&current.nib)),
                        Some(digits_value(n)),
                    ));
                }
                if let Some(n) = &r.new_npwp {
                    data_ev = data_ev.change(FieldChange::new(
                        "npwp",
                        Some(digits_value(&current.npwp)),
                        Some(digits_value(n)),
                    ));
                }
                events.push(data_ev);
                (
                    r.new_legal_name
                        .as_ref()
                        .map(|_| current.legal_name.clone()),
                    r.new_nib.as_ref().map(|_| last4(&current.nib)),
                    r.new_npwp.as_ref().map(|_| last4(&current.npwp)),
                )
            } else {
                let code = reason.map(RejectionReason::as_str).unwrap_or_default();
                let active = files::active_reason_codes(conn, REJECTION_CONTEXT)
                    .await
                    .map_err(|_| AuditWork::Corporate(CorporateError::Database))?;
                if !active.iter().any(|a| a.code == code) {
                    return Err(AuditWork::Rule(Rule::ReasonInactive));
                }
                decision_ev = decision_ev.change(FieldChange::new(
                    "reason_code",
                    None,
                    Some(code_value(code).map_err(AuditWork::Corporate)?),
                ));
                (None, None, None)
            };
            let inserted = repo::insert_decision(
                conn,
                &repo::NewDecision {
                    id: new_id(),
                    created_by: staff,
                    request_id,
                    corporate_client_id: client,
                    decision: if approve { "approved" } else { "rejected" },
                    reason_code: reason.map(RejectionReason::as_str),
                    previous_legal_name: prev_name.as_deref(),
                    previous_nib_last4: prev_nib.as_deref(),
                    previous_npwp_last4: prev_npwp.as_deref(),
                    now,
                },
            )
            .await?;
            if !inserted {
                // Kunci baris perusahaan menserialkan keputusan; tetap dijaga UQ (AB-36).
                return Err(AuditWork::Rule(Rule::AlreadyDecided));
            }
            let event = if approve {
                CorporateNotificationEvent::LegalChangeApproved
            } else {
                CorporateNotificationEvent::LegalChangeRejected
            };
            let clock = foundation::FixedClock::new(now);
            enqueue_corporate(&mut *conn, event, client, request_id, &clock)
                .await
                .map_err(|_| {
                    AuditWork::Corporate(CorporateError::Internal("legal_change_notification"))
                })?;
            events.insert(0, decision_ev);
            Ok((
                DecisionView {
                    request_id,
                    status: if approve {
                        RequestStatus::Approved
                    } else {
                        RequestStatus::Rejected
                    },
                    decided_at: now,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(AuditedTxError::Work(AuditWork::Rule(rule))) => {
            match audit_code(rule.reason()).and_then(|r| {
                decision_event(
                    principal,
                    &ctx,
                    client,
                    request_id,
                    action,
                    Outcome::failure(r),
                )
            }) {
                Ok(ev) => record_failed(pool, clock, ev).await,
                Err(_) => tracing::error!("failed_outcome_audit_not_built"),
            }
            Err(rule.error())
        }
        Err(AuditedTxError::Work(AuditWork::Corporate(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(CorporateError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(CorporateError::Database),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_fields_follow_fixed_order() {
        assert_eq!(fields(true, false, true), ["legal_name", "npwp"]);
        assert_eq!(fields(false, true, false), ["nib"]);
        assert!(fields(false, false, false).is_empty());
    }

    #[test]
    fn rule_errors_map_to_registered_codes() {
        use envelope::ApiError;
        assert_eq!(
            Rule::AlreadyDecided.error().response_code().as_str(),
            "3005"
        );
        assert_eq!(Rule::NotActive.error().response_code().as_str(), "3005");
        assert_eq!(Rule::Related.error().response_code().as_str(), "3117");
        assert_eq!(Rule::NibInUse.error().response_code().as_str(), "3116");
        assert_eq!(
            Rule::ReasonInactive.error().response_code().as_str(),
            "1001"
        );
    }
}
