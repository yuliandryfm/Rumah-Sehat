//! Koreksi kewajiban rekanan di Back Office (TD-2740, sisa TD-1800, TD-2780; keputusan owner `[USER]` Telegram
//! 2026-12-28 P1 dan P2, menggantikan bagian "ditolak sampai diputuskan" KEPUTUSAN-3862; ADR-004, ADR-005, ADR-015
//! butir 6). Modul kritis T1 (kewajiban rekanan).
//!
//! - Pembalikan langsung ([`reverse_open`], Keuangan): hanya kewajiban "Terbuka" (perilaku lama). Kewajiban "Selesai"
//!   ditolak `3233` dan harus diajukan. Kiriman ulang atas kewajiban yang sudah dibalik = jawaban sama tanpa efek.
//! - Pengajuan pembalikan kewajiban "Selesai" ([`request_reversal`], Keuangan): alasan 1-1.000 karakter disegel DEK
//!   wadah `status_note` satu pengajuan sebelum transaksi (alasan tidak pernah masuk log atau audit; ADR-005). Satu
//!   pengajuan menunggu per kewajiban (`3234`). Status kewajiban belum berubah.
//! - Keputusan ([`decide`], Super Admin): pengaju tidak boleh memutuskan pengajuannya sendiri (`3235`, security log);
//!   sudah diputuskan = `3204`. Setuju = keputusan + baris pembalik yang merujuk pengajuan di transaksi yang sama.
//! - Kewajiban pengganti ([`reissue`], Keuangan): satu kali per refund dan rekanan, atas kewajiban terbitan pertama yang
//!   sudah dibalik (pengganti yang dibalik tidak dapat diganti lagi), merujuk kewajiban lama,
//!   lahir "Terbuka" dengan nominal yang dimasukkan Keuangan (dibatasi penjaga DB: nominal refund dan harga rekanan
//!   terkunci). Kiriman ulang dengan nominal sama = tanpa efek; lainnya `3236`.
//!
//! Setiap aksi tulis mengunci proyeksi kewajiban lebih dulu (`lock_obligation`, TD-2780 butir 3), lalu memeriksa, lalu
//! menulis; penjaga DB menolak hal yang sama sebagai lapis kedua. Setiap aksi mencatat E-08 di transaksinya, bertenant
//! rekanan. Jurnal pembalik belum diposting: posting jurnal kewajiban rekanan masih tertutup (gerbang `ledger-store`,
//! TD-2660); jurnal pembalik dan pengganti ikut job susulan TD-2660 sebagai INSERT baru. Batas waktu persetujuan dan
//! pemberitahuan ke rekanan `[TIDAK DIKETAHUI]`: pengajuan menunggu tanpa batas waktu, tanpa pemberitahuan otomatis.

use super::error::RefundFinanceError as E;
use super::obligation_correction_repo::{self as repo, NewRequest, RequestRow};
use super::refund_finance::{
    self as finance, Flow, Page, Position, Step, actor, audit_action, code_value, context, invalid,
    replayable, split_page,
};
use super::refund_finance_repo::{self as finance_repo, ObligationRow, ObligationStatus};
use crate::modules::ordering::api::FinanceOrderRef;
use audit::{
    AuditEvent, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef, Outcome, Value,
    in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use crypto::{
    Container, ContainerType, DataKeyring, EncryptionContext, insert_data_key, load_data_keys,
};
use foundation::{Clock, Idr, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::sync::Arc;
use time::OffsetDateTime;

/// Pola rute untuk security log.
pub(super) const ROUTE_REVERSAL: &str =
    "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal";
pub(super) const ROUTE_REQUEST: &str =
    "/backoffice/v1/partner-obligations/{partner_obligation_id}/reversal-requests";
pub(super) const ROUTE_REQUESTS: &str = "/backoffice/v1/partner-obligation-reversal-requests";
pub(super) const ROUTE_DECISION: &str =
    "/backoffice/v1/partner-obligation-reversal-requests/{reversal_request_id}/decision";
pub(super) const ROUTE_REISSUE: &str =
    "/backoffice/v1/partner-obligations/{partner_obligation_id}/reissue";

/// Panjang alasan pengajuan (pola alasan penutupan manual US-1925: 1-1.000 karakter).
pub(super) const REASON_MAX_CHARS: usize = 1_000;
/// Nominal kewajiban terbesar (CHECK `ck_partner_obligation_amount_idr`).
const MAX_AMOUNT_IDR: i64 = 999_999_999_999;

/// Kebijakan audit kewajiban rekanan yang dibalik atau diterbitkan ulang.
static OBLIGATION_CORRECTION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_obligation",
    &[
        FieldRule::value("status"),
        FieldRule::value("refund_id"),
        FieldRule::value("amount_idr"),
        FieldRule::value("reversal_partner_obligation_id"),
        FieldRule::value("partner_obligation_reversal_request_id"),
        FieldRule::value("reissues_partner_obligation_id"),
    ],
);

/// Kebijakan audit pengajuan pembalikan. Alasan hanya nama field (teks bebas, dapat memuat nama orang).
static REVERSAL_REQUEST_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_obligation_reversal_request",
    &[
        FieldRule::value("status"),
        FieldRule::value("partner_obligation_id"),
        FieldRule::value("amount_idr"),
        FieldRule::name_only("reason"),
    ],
);

/// Status pengajuan, turunan dari keputusannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RequestStatus {
    PendingApproval,
    Approved,
    Rejected,
}

impl RequestStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }

    fn from_decision(d: Option<&str>) -> Result<Self, E> {
        match d {
            None => Ok(Self::PendingApproval),
            Some("approved") => Ok(Self::Approved),
            Some("rejected") => Ok(Self::Rejected),
            Some(_) => Err(E::Internal("reversal_decision_invalid")),
        }
    }
}

/// Saringan daftar pengajuan: kosong = menunggu keputusan; kode lain `422`.
pub(super) fn request_status(raw: Option<&str>) -> Result<RequestStatus, E> {
    match raw {
        None | Some("pending_approval") => Ok(RequestStatus::PendingApproval),
        Some("approved") => Ok(RequestStatus::Approved),
        Some("rejected") => Ok(RequestStatus::Rejected),
        Some(_) => Err(invalid(
            "status",
            "invalid_format",
            "Status harus pending_approval, approved, atau rejected",
        )),
    }
}

/// Keputusan Super Admin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Approve,
    Reject,
}

impl Decision {
    /// Kode keputusan di API: `approve` atau `reject`; lainnya `422`.
    pub(super) fn parse(raw: &str) -> Result<Self, E> {
        match raw {
            "approve" => Ok(Self::Approve),
            "reject" => Ok(Self::Reject),
            _ => Err(invalid(
                "decision",
                "invalid_format",
                "Keputusan harus approve atau reject",
            )),
        }
    }

    const fn stored(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
        }
    }

    const fn status(self) -> RequestStatus {
        match self {
            Self::Approve => RequestStatus::Approved,
            Self::Reject => RequestStatus::Rejected,
        }
    }
}

/// Alasan pengajuan: wajib 1..=[`REASON_MAX_CHARS`] karakter sesudah dipangkas; selain itu `422` pada `reason`.
pub(super) fn reason(raw: &Sensitive<String>) -> Result<Sensitive<String>, E> {
    let t = raw.expose().trim();
    if t.is_empty() {
        return Err(invalid("reason", "required", "Alasan wajib diisi"));
    }
    if t.chars().count() > REASON_MAX_CHARS {
        return Err(invalid(
            "reason",
            "too_long",
            "Alasan paling banyak 1.000 karakter",
        ));
    }
    Ok(Sensitive::new(t.to_owned()))
}

/// Nominal kewajiban pengganti: 1..=999.999.999.999; selain itu `422` pada `amount_idr`.
pub(super) fn amount(raw: i64) -> Result<i64, E> {
    if (1..=MAX_AMOUNT_IDR).contains(&raw) {
        Ok(raw)
    } else {
        Err(invalid(
            "amount_idr",
            "out_of_range",
            "Nominal harus 1 sampai 999.999.999.999",
        ))
    }
}

/// Hasil pembalikan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReversalOutcome {
    pub(super) partner_obligation_id: Uuid,
    pub(super) reversal_partner_obligation_id: Uuid,
    pub(super) replayed: bool,
}

/// Hasil pengajuan atau keputusan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RequestOutcome {
    pub(super) id: Uuid,
    pub(super) partner_obligation_id: Uuid,
    pub(super) status: RequestStatus,
    /// Baris pembalik yang ditulis bersama persetujuan.
    pub(super) reversal_partner_obligation_id: Option<Uuid>,
}

/// Satu pengajuan di daftar.
#[derive(Debug, Clone)]
pub(super) struct RequestItem {
    pub(super) id: Uuid,
    pub(super) status: RequestStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) requested_by: Uuid,
    pub(super) partner_obligation_id: Uuid,
    pub(super) refund_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) liability_group: String,
    pub(super) amount_idr: i64,
    pub(super) decided_by: Option<Uuid>,
    pub(super) decided_at: Option<OffsetDateTime>,
    /// `None` bila DEK sudah dimusnahkan.
    pub(super) reason: Option<Sensitive<String>>,
    pub(super) order: FinanceOrderRef,
}

/// Hasil penerbitan kewajiban pengganti.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ReissueOutcome {
    pub(super) partner_obligation_id: Uuid,
    pub(super) reissues_partner_obligation_id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) status: ObligationStatus,
    pub(super) replayed: bool,
}

// ------------------------------------------------------------------------------------------------ pembantu

fn require(principal: &Principal, roles: &[AdminSubRole], route: &'static str) -> Result<(), E> {
    if roles.iter().any(|r| principal.has_sub_role(*r)) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(E::Forbidden)
    }
}

fn keyring(k: Option<&Arc<dyn DataKeyring>>) -> Result<&Arc<dyn DataKeyring>, E> {
    k.ok_or_else(|| {
        tracing::error!("obligation_correction_keyring_missing");
        E::Database
    })
}

fn status_of(row: &ObligationRow) -> Result<ObligationStatus, E> {
    ObligationStatus::parse(&row.status).ok_or(E::Internal("obligation_status"))
}

/// Peta constraint database ke kode respons (lapis kedua).
fn constraint_error(e: &sqlx::Error) -> E {
    match repo::constraint_of(e).as_deref() {
        Some("ck_partner_obligation_reversal_approved") => E::ReversalNeedsApproval,
        Some(
            "uqp_partner_obligation_reverses_partner_obligation_id"
            | "ck_partner_obligation_reversal_open"
            | "ck_po_rev_req_current_settled"
            | "ck_po_rev_req_none_approved"
            | "ck_po_rev_dec_obligation_settled"
            | "fk_po_rev_req_obligation_version_status",
        ) => E::StatusConflict,
        Some("ck_po_rev_req_one_pending") => E::ReversalPending,
        Some("uq_po_rev_dec_request_id") => E::AlreadyDecided,
        Some("ck_po_rev_dec_four_eyes" | "fk_po_rev_dec_request_requested_by") => {
            E::ReversalSelfDecision
        }
        Some("ck_po_rev_req_requester_finance" | "ck_po_rev_dec_decider_super_admin") => {
            E::Forbidden
        }
        Some(
            "uqp_partner_obligation_reissues_partner_obligation_id"
            | "ck_partner_obligation_reissue_reversed"
            | "ck_partner_obligation_reissue_once"
            | "ck_partner_obligation_reissue_after_reversal",
        ) => E::ReissueNotAllowed,
        Some("ck_partner_obligation_matches_refund" | "ck_partner_obligation_partner_price") => {
            invalid(
                "amount_idr",
                "exceeds_limit",
                "Nominal melebihi nominal refund atau harga rekanan yang terkunci",
            )
        }
        _ => E::Database,
    }
}

fn reversed_event(
    tx_actor: audit::Actor,
    ctx: &audit::AuditContext,
    row: &ObligationRow,
    reversal_id: Uuid,
    request_id: Option<Uuid>,
) -> Result<AuditEvent, E> {
    let mut e = AuditEvent::new(
        EventCode::E08,
        audit_action("partner_obligation_reversed")?,
        tx_actor,
        ObjectRef::with_uuid(&OBLIGATION_CORRECTION_POLICY, row.id),
    )
    .tenant(row.partner_id)
    .outcome(Outcome::success())
    .context(ctx)
    .change(FieldChange::new(
        "reversal_partner_obligation_id",
        None,
        Some(Value::Uuid(reversal_id)),
    ))
    .change(FieldChange::new(
        "refund_id",
        None,
        Some(Value::Uuid(row.refund_id)),
    ))
    .change(FieldChange::new(
        "amount_idr",
        None,
        Some(Value::Idr(Idr::new(row.amount_idr))),
    ));
    if let Some(r) = request_id {
        e = e.change(FieldChange::new(
            "partner_obligation_reversal_request_id",
            None,
            Some(Value::Uuid(r)),
        ));
    }
    Ok(e)
}

// ------------------------------------------------------------------------------------------------ use case

/// Keuangan membalik kewajiban "Terbuka" (perilaku lama, tanpa persetujuan). Tidak ada (atau baris pembalik) = `404`;
/// "Selesai" = `3233`; sudah dibalik = jawaban sama tanpa efek.
pub(super) async fn reverse_open(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    obligation_id: Uuid,
) -> Result<ReversalOutcome, E> {
    require(principal, &[AdminSubRole::Finance], ROUTE_REVERSAL)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let flow: Result<Flow<ReversalOutcome>, E> = async {
                let current = finance_repo::lock_obligation(&mut *conn, obligation_id)
                    .await?
                    .ok_or(E::NotFound)?;
                if current.reversed {
                    let (reversal, _) = repo::reversal_of(&mut *conn, obligation_id)
                        .await?
                        .ok_or(E::Internal("reversal_missing"))?;
                    return Ok(Flow::Replay(ReversalOutcome {
                        partner_obligation_id: obligation_id,
                        reversal_partner_obligation_id: reversal,
                        replayed: true,
                    }));
                }
                if status_of(&current.row)? != ObligationStatus::Open {
                    return Err(E::ReversalNeedsApproval);
                }
                let reversal = new_id();
                repo::insert_reversal(&mut *conn, reversal, &current.row, finance, None)
                    .await
                    .map_err(|e| constraint_error(&e))?;
                let event = reversed_event(tx_actor, &ctx, &current.row, reversal, None)?;
                Ok(Flow::Write(
                    ReversalOutcome {
                        partner_obligation_id: obligation_id,
                        reversal_partner_obligation_id: reversal,
                        replayed: false,
                    },
                    vec![event],
                ))
            }
            .await;
            flow.map_err(Step::Fail).and_then(Flow::into_work)
        })
    })
    .await;
    replayable(result)
}

/// Keuangan mengajukan pembalikan kewajiban "Selesai" dengan alasan (owner P1). Tidak ada = `404`; masih "Terbuka" atau
/// sudah dibalik = `3005`; ada pengajuan menunggu = `3234`; keyring tidak terpasang = `503`.
pub(super) async fn request_reversal(
    pool: &PgPool,
    clock: &dyn Clock,
    keys: Option<&Arc<dyn DataKeyring>>,
    principal: &Principal,
    obligation_id: Uuid,
    reason_text: Sensitive<String>,
) -> Result<RequestOutcome, E> {
    require(principal, &[AdminSubRole::Finance], ROUTE_REQUEST)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let keyring = keyring(keys)?;
    let id = new_id();
    let (key_row, key) = keyring
        .create_data_key(Container::new(ContainerType::StatusNote, id))
        .await
        .map_err(|_| E::Database)?;
    let reason_enc = key
        .seal(
            EncryptionContext::PARTNER_OBLIGATION_REVERSAL_REQUEST_REASON,
            id,
            reason_text.expose().as_bytes(),
        )
        .map_err(|_| E::Internal("seal_reason"))?;
    drop(reason_text);
    let data_key_id = key.id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let current = finance_repo::lock_obligation(&mut *conn, obligation_id)
                .await?
                .ok_or(E::NotFound)?;
            if current.reversed || status_of(&current.row)? != ObligationStatus::Settled {
                return Err(E::StatusConflict);
            }
            if repo::pending_request(&mut *conn, obligation_id)
                .await?
                .is_some()
            {
                return Err(E::ReversalPending);
            }
            insert_data_key(&mut *conn, &key_row)
                .await
                .map_err(|_| E::Database)?;
            repo::insert_request(
                &mut *conn,
                &NewRequest {
                    id,
                    requested_by: finance,
                    partner_obligation_id: obligation_id,
                    from_version: current.row.version,
                    reason_enc: &reason_enc,
                    data_key_id,
                },
            )
            .await
            .map_err(|e| constraint_error(&e))?;
            let event = AuditEvent::new(
                EventCode::E08,
                audit_action("partner_obligation_reversal_requested")?,
                tx_actor,
                ObjectRef::with_uuid(&REVERSAL_REQUEST_POLICY, id),
            )
            .tenant(current.row.partner_id)
            .outcome(Outcome::success())
            .context(&ctx)
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value(RequestStatus::PendingApproval.as_str())?),
            ))
            .change(FieldChange::new(
                "partner_obligation_id",
                None,
                Some(Value::Uuid(obligation_id)),
            ))
            .change(FieldChange::new(
                "amount_idr",
                None,
                Some(Value::Idr(Idr::new(current.row.amount_idr))),
            ))
            .change(FieldChange::changed("reason"));
            Ok((
                RequestOutcome {
                    id,
                    partner_obligation_id: obligation_id,
                    status: RequestStatus::PendingApproval,
                    reversal_partner_obligation_id: None,
                },
                vec![event],
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(audit::AuditedTxError::Work(e)) => Err(e),
        Err(audit::AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(audit::AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

/// Satu halaman pengajuan berstatus `status`, paling lama dulu, beserta alasan terdekripsi (Keuangan dan Super Admin;
/// alasan tidak dicatat di log).
pub(super) async fn requests(
    pool: &PgPool,
    keys: Option<&Arc<dyn DataKeyring>>,
    principal: &Principal,
    status: RequestStatus,
    after: Option<Position>,
    limit: i64,
) -> Result<Page<RequestItem>, E> {
    require(
        principal,
        &[AdminSubRole::Finance, AdminSubRole::SuperAdmin],
        ROUTE_REQUESTS,
    )?;
    let keyring = keyring(keys)?;
    let mut conn = pool.acquire().await?;
    let rows = repo::request_page(&mut conn, status.as_str(), after, limit + 1).await?;
    let (rows, next) = split_page(rows, limit, |r| (r.created_at, r.id))?;
    let key_ids: Vec<Uuid> = rows.iter().map(|r| r.data_key_id).collect();
    let records = load_data_keys(&mut conn, &key_ids)
        .await
        .map_err(|_| E::Database)?;
    drop(conn);
    let orders =
        finance::order_refs(pool, rows.iter().map(|r| r.patient_order_id).collect()).await?;
    let mut items = Vec::with_capacity(rows.len());
    for r in rows {
        let record = records
            .iter()
            .find(|k| k.id == r.data_key_id)
            .ok_or(E::Internal("data_key_missing"))?;
        let reason = if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
            None
        } else {
            let key = keyring
                .open_data_key(record, Container::new(ContainerType::StatusNote, r.id))
                .await
                .map_err(|_| E::Database)?;
            let plain = key
                .open(
                    EncryptionContext::PARTNER_OBLIGATION_REVERSAL_REQUEST_REASON,
                    r.id,
                    &r.reason_enc,
                )
                .map_err(|_| E::Internal("open_reason"))?;
            Some(Sensitive::new(
                String::from_utf8(plain.expose().to_vec()).map_err(|_| E::Internal("utf8"))?,
            ))
        };
        items.push(item(r, reason, &orders)?);
    }
    Ok(Page { items, next })
}

fn item(
    r: RequestRow,
    reason: Option<Sensitive<String>>,
    orders: &[FinanceOrderRef],
) -> Result<RequestItem, E> {
    Ok(RequestItem {
        id: r.id,
        status: RequestStatus::from_decision(r.decision.as_deref())?,
        created_at: r.created_at,
        requested_by: r.requested_by,
        partner_obligation_id: r.partner_obligation_id,
        refund_id: r.refund_id,
        partner_id: r.partner_id,
        liability_group: r.liability_group,
        amount_idr: r.amount_idr,
        decided_by: r.decided_by,
        decided_at: r.decided_at,
        reason,
        order: finance::order_of(orders, r.patient_order_id)?,
    })
}

/// Super Admin memutuskan pengajuan pembalikan (owner P1). Tidak ada = `404`; pengaju sendiri = `3235` (security log);
/// sudah diputuskan = `3204`; menyetujui kewajiban yang sudah dibalik lewat jalur lain = `3005`.
pub(super) async fn decide(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    request_id: Uuid,
    decision: Decision,
) -> Result<RequestOutcome, E> {
    require(principal, &[AdminSubRole::SuperAdmin], ROUTE_DECISION)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let me = principal.account_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let request = repo::request(&mut *conn, request_id)
                .await?
                .ok_or(E::NotFound)?;
            if request.requested_by == me {
                security::access_denied(Some(me), ROUTE_DECISION, AccessDenial::RoleNotAllowed);
                return Err(E::ReversalSelfDecision);
            }
            // TD-2780 butir 3: kunci proyeksi kewajiban dulu; keputusan dan pelunasan atas kewajiban ini berurutan.
            let current = finance_repo::lock_obligation(&mut *conn, request.partner_obligation_id)
                .await?
                .ok_or(E::Internal("obligation_missing"))?;
            let fresh = repo::request(&mut *conn, request_id)
                .await?
                .ok_or(E::NotFound)?;
            if fresh.decision.is_some() {
                return Err(E::AlreadyDecided);
            }
            if decision == Decision::Approve
                && (current.reversed || status_of(&current.row)? != ObligationStatus::Settled)
            {
                return Err(E::StatusConflict);
            }
            repo::insert_decision(
                &mut *conn,
                request_id,
                decision.stored(),
                request.requested_by,
                me,
            )
            .await
            .map_err(|e| constraint_error(&e))?;
            let to = decision.status();
            let name = match decision {
                Decision::Approve => "partner_obligation_reversal_approved",
                Decision::Reject => "partner_obligation_reversal_rejected",
            };
            let mut events = vec![
                AuditEvent::new(
                    EventCode::E08,
                    audit_action(name)?,
                    tx_actor.clone(),
                    ObjectRef::with_uuid(&REVERSAL_REQUEST_POLICY, request_id),
                )
                .tenant(current.row.partner_id)
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "status",
                    Some(code_value(RequestStatus::PendingApproval.as_str())?),
                    Some(code_value(to.as_str())?),
                ))
                .change(FieldChange::new(
                    "partner_obligation_id",
                    None,
                    Some(Value::Uuid(request.partner_obligation_id)),
                )),
            ];
            let reversal = if decision == Decision::Approve {
                let reversal = new_id();
                repo::insert_reversal(&mut *conn, reversal, &current.row, me, Some(request_id))
                    .await
                    .map_err(|e| constraint_error(&e))?;
                events.push(reversed_event(
                    tx_actor,
                    &ctx,
                    &current.row,
                    reversal,
                    Some(request_id),
                )?);
                Some(reversal)
            } else {
                None
            };
            Ok((
                RequestOutcome {
                    id: request_id,
                    partner_obligation_id: request.partner_obligation_id,
                    status: to,
                    reversal_partner_obligation_id: reversal,
                },
                events,
            ))
        })
    })
    .await;
    match result {
        Ok(v) => Ok(v),
        Err(audit::AuditedTxError::Work(e)) => Err(e),
        Err(audit::AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(audit::AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

/// Keuangan menerbitkan kewajiban pengganti atas kewajiban yang sudah dibalik (owner P2). Tidak ada = `404`; belum
/// dibalik, kewajiban itu sendiri pengganti (penerbitan ulang hanya sekali), atau sudah punya pengganti dengan nominal
/// lain = `3236`; pengganti dengan nominal sama = jawaban sama tanpa
/// efek; nominal melebihi refund atau harga rekanan terkunci = `422`.
pub(super) async fn reissue(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    obligation_id: Uuid,
    amount_idr: i64,
) -> Result<ReissueOutcome, E> {
    require(principal, &[AdminSubRole::Finance], ROUTE_REISSUE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let correlation_id = principal.correlation_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let flow: Result<Flow<ReissueOutcome>, E> = async {
                let current = finance_repo::lock_obligation(&mut *conn, obligation_id)
                    .await?
                    .ok_or(E::NotFound)?;
                if !current.reversed {
                    return Err(E::ReissueNotAllowed);
                }
                // Penerbitan ulang tepat satu kali per refund dan rekanan (keputusan owner 2026-12-28): pengganti
                // yang dibalik tidak dapat diganti lagi (lapis DB `ck_partner_obligation_reissue_once`).
                if current.row.reissues_partner_obligation_id.is_some() {
                    return Err(E::ReissueNotAllowed);
                }
                if let Some((existing, existing_amount)) =
                    repo::replacement_of(&mut *conn, obligation_id).await?
                {
                    if existing_amount != amount_idr {
                        return Err(E::ReissueNotAllowed);
                    }
                    let now = finance_repo::lock_obligation(&mut *conn, existing)
                        .await?
                        .ok_or(E::Internal("replacement_missing"))?;
                    return Ok(Flow::Replay(ReissueOutcome {
                        partner_obligation_id: existing,
                        reissues_partner_obligation_id: obligation_id,
                        amount_idr,
                        status: status_of(&now.row)?,
                        replayed: true,
                    }));
                }
                let id = new_id();
                repo::insert_replacement(
                    &mut *conn,
                    id,
                    &current.row,
                    amount_idr,
                    finance,
                    correlation_id,
                )
                .await
                .map_err(|e| constraint_error(&e))?;
                let event = AuditEvent::new(
                    EventCode::E08,
                    audit_action("partner_obligation_reissued")?,
                    tx_actor,
                    ObjectRef::with_uuid(&OBLIGATION_CORRECTION_POLICY, id).version(1),
                )
                .tenant(current.row.partner_id)
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "status",
                    None,
                    Some(code_value(ObligationStatus::Open.as_str())?),
                ))
                .change(FieldChange::new(
                    "reissues_partner_obligation_id",
                    None,
                    Some(Value::Uuid(obligation_id)),
                ))
                .change(FieldChange::new(
                    "refund_id",
                    None,
                    Some(Value::Uuid(current.row.refund_id)),
                ))
                .change(FieldChange::new(
                    "amount_idr",
                    None,
                    Some(Value::Idr(Idr::new(amount_idr))),
                ));
                Ok(Flow::Write(
                    ReissueOutcome {
                        partner_obligation_id: id,
                        reissues_partner_obligation_id: obligation_id,
                        amount_idr,
                        status: ObligationStatus::Open,
                        replayed: false,
                    },
                    vec![event],
                ))
            }
            .await;
            flow.map_err(Step::Fail).and_then(Flow::into_work)
        })
    })
    .await;
    replayable(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(e: E) -> Vec<(String, String)> {
        match e {
            E::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other}"),
        }
    }

    // trace: TD-2740 (alasan pengajuan wajib, 1-1.000 karakter; saringan dan keputusan ditolak 422, bukan ditebak)
    #[test]
    fn inputs_are_validated_before_any_write() {
        assert_eq!(
            reason(&Sensitive::new("  Salah nominal  ".into()))
                .unwrap()
                .expose(),
            "Salah nominal"
        );
        assert_eq!(
            codes(reason(&Sensitive::new("   ".into())).unwrap_err()),
            [("reason".into(), "required".into())]
        );
        assert!(reason(&Sensitive::new("a".repeat(1_000))).is_ok());
        assert_eq!(
            codes(reason(&Sensitive::new("a".repeat(1_001))).unwrap_err()),
            [("reason".into(), "too_long".into())]
        );
        assert_eq!(amount(1).unwrap(), 1);
        assert_eq!(amount(MAX_AMOUNT_IDR).unwrap(), MAX_AMOUNT_IDR);
        for bad in [0, -1, MAX_AMOUNT_IDR + 1] {
            assert_eq!(
                codes(amount(bad).unwrap_err()),
                [("amount_idr".into(), "out_of_range".into())]
            );
        }
        assert_eq!(
            request_status(None).unwrap(),
            RequestStatus::PendingApproval
        );
        assert_eq!(
            request_status(Some("approved")).unwrap(),
            RequestStatus::Approved
        );
        for bad in ["", "pending", "APPROVED"] {
            assert_eq!(
                codes(request_status(Some(bad)).unwrap_err()),
                [("status".into(), "invalid_format".into())]
            );
        }
        assert_eq!(Decision::parse("approve").unwrap(), Decision::Approve);
        assert_eq!(Decision::parse("reject").unwrap(), Decision::Reject);
        for bad in ["approved", "", "APPROVE"] {
            assert_eq!(
                codes(Decision::parse(bad).unwrap_err()),
                [("decision".into(), "invalid_format".into())]
            );
        }
    }

    // trace: TD-2780 butir 1 dan TD-2740 (penjaga DB dipetakan ke kode respons yang jelas, bukan 500)
    #[test]
    fn decision_status_follows_the_stored_decision() {
        assert_eq!(
            RequestStatus::from_decision(None).unwrap(),
            RequestStatus::PendingApproval
        );
        assert_eq!(
            RequestStatus::from_decision(Some("rejected")).unwrap(),
            RequestStatus::Rejected
        );
        assert!(matches!(
            RequestStatus::from_decision(Some("x")),
            Err(E::Internal(_))
        ));
        assert_eq!(Decision::Approve.status(), RequestStatus::Approved);
        assert_eq!(Decision::Reject.stored(), "rejected");
    }
}
