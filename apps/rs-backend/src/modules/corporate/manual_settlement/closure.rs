//! Penutupan manual pesanan korporat (US-1925 AC5–AC9, `[USER]` Q5 = A, KEPUTUSAN-1638, KEPUTUSAN-1639).
//!
//! **Mengajukan** (`POST /backoffice/v1/corporate-order-manual-closures`, Keuangan): pesanan dicari dari nomor
//! invoicenya; alasan 1–1.000 karakter (selain itu `1001`) disegel dengan DEK wadah `order_manual_closure` sebelum
//! transaksi. Di dalam satu transaksi beraudit: proyeksi invoice berlaku dikunci lalu proyeksi pesanan (`FOR UPDATE`,
//! urutan yang sama dengan pelunasan, penjadwalan, dan pembatalan); status selain "Lunas, menunggu jadwal" atau
//! "Terjadwal" = `3156`; pengajuan lain yang menunggu = `3157`; catatan penyelesaian yang dirujuk wajib ada dan tidak
//! milik perusahaan lain. Baris pengajuan menyimpan status dan versi asal; E-08 `corporate_order_manual_closure_requested`
//! bertenant. Status pesanan belum berubah (AC5).
//!
//! **Memutuskan** (`POST .../{id}/decision`, Keuangan lain): pengaju = `3147` + security log; sudah diputuskan = `3005`.
//! Menyetujui: proyeksi dikunci dengan urutan yang sama; status atau versi berbeda dari saat diajukan = `3156` (AC8);
//! keputusan disimpan, pesanan → "Ditutup manual" dengan pelaku penyetuju lewat `status_flow` (trigger
//! `tg_co_status_event_closed_manually` memeriksa keputusan yang cocok), pesan `order_cancelled` (`reason_code`
//! `closed_manually`) ke outbox klinik pelaksana, email `corporate_order_closed_manually` ke HR aktif tanpa nominal, E-08
//! dan E-09. Invoice tetap Lunas: tidak ada refund, pembalik, atau jurnal (AC6). Menolak: hanya keputusan + E-08.

use super::note::{
    Decision, action, actor, audited, clean_text, code_value, context, db, open_key, open_text,
    require_finance, self_decision,
};
use super::repo::{self, ClosureRow, NewClosure};
use crate::modules::corporate::billing::order_cancel;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::ORDER_POLICY;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::modules::corporate::order::partner_message::{self, PaidMessage, PaidMessageError};
use crate::modules::corporate::order::repo::OrderActor;
use crate::modules::corporate::order::service::{self as order_service, OrderTransitionError};
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use audit::{
    AuditEvent, EventCode, FieldChange, FieldRule, ObjectPolicy, ObjectRef, Outcome, Value,
    in_audited_tx,
};
use authz::Principal;
use crypto::{Container, ContainerType, DataKeyring, EncryptionContext, insert_data_key};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{Connection, PgPool};
use std::sync::Arc;

pub(super) const CLOSURES_ROUTE: &str = "/backoffice/v1/corporate-order-manual-closures";
pub(super) const CLOSURE_ROUTE: &str =
    "/backoffice/v1/corporate-order-manual-closures/{closure_id}";
pub(super) const CLOSURE_DECISION_ROUTE: &str =
    "/backoffice/v1/corporate-order-manual-closures/{closure_id}/decision";

/// Panjang alasan penutupan (AC7: kosong atau lebih dari 1.000 karakter = `1001`).
pub(super) const REASON_MAX_CHARS: usize = 1_000;

/// Kebijakan audit pengajuan penutupan. Alasan tidak pernah dicatat (teks bebas Keuangan, AC9 "alasan internal").
static CLOSURE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "corporate_order_manual_closure",
    &[
        FieldRule::value("status"),
        FieldRule::value("corporate_order_id"),
        FieldRule::value("from_status"),
        FieldRule::value("b2b_manual_settlement_note_id"),
    ],
);

/// Dependensi use case.
pub(super) struct ClosureDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) keyring: Option<Arc<dyn DataKeyring>>,
}

/// Isian pengajuan.
pub(super) struct NewClosureInput {
    pub(super) invoice_number: String,
    pub(super) reason: Sensitive<String>,
    pub(super) manual_settlement_note_id: Option<String>,
}

/// Status pengajuan turunan dari keputusannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ClosureStatus {
    PendingApproval,
    Approved,
    Rejected,
}

impl ClosureStatus {
    pub(super) fn from_decision(d: Option<&str>) -> Result<Self, CorporateError> {
        match d {
            None => Ok(Self::PendingApproval),
            Some("approved") => Ok(Self::Approved),
            Some("rejected") => Ok(Self::Rejected),
            Some(_) => Err(CorporateError::Internal("closure_decision_invalid")),
        }
    }

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }
}

/// Hasil pengajuan atau keputusan.
#[derive(Debug, Clone, Copy)]
pub(super) struct ClosureOutcome {
    pub(super) id: Uuid,
    pub(super) status: ClosureStatus,
    pub(super) order_status: CorporateOrderStatus,
}

/// Pengajuan beserta alasan terdekripsi (detail).
pub(super) struct ClosureDetail {
    pub(super) row: ClosureRow,
    /// `None` bila DEK sudah dimusnahkan.
    pub(super) reason: Option<Sensitive<String>>,
}

/// Status pesanan yang boleh ditutup manual (AC5, AC8).
pub(super) fn closable(status: CorporateOrderStatus) -> bool {
    matches!(
        status,
        CorporateOrderStatus::PaidAwaitingSchedule | CorporateOrderStatus::Scheduled
    )
}

fn parse_status(s: &str) -> Result<CorporateOrderStatus, CorporateError> {
    CorporateOrderStatus::parse(s).ok_or(CorporateError::Internal("order_status_invalid"))
}

/// Peta constraint database ke kode respons (lapis kedua; aplikasi memeriksa lebih dulu).
fn constraint_error(constraint: Option<&str>) -> CorporateError {
    match constraint {
        Some(
            "ck_co_manual_closure_current_status"
            | "ck_co_manual_closure_from_status"
            | "fk_co_manual_closure_order_version_status"
            | "ck_co_status_event_closed_manually"
            | "ck_co_status_event_after_closed_manually",
        ) => CorporateError::OrderClosureNotAllowed,
        Some("ck_co_manual_closure_one_pending") => CorporateError::OrderClosurePending,
        Some(
            "ck_co_manual_closure_decision_four_eyes"
            | "fk_co_manual_closure_dec_closure_requested_by",
        ) => CorporateError::PaymentSeparationOfDuties,
        Some("uq_co_manual_closure_dec_closure_id") => CorporateError::StatusConflict,
        _ => CorporateError::Database,
    }
}

fn sql_error(e: &sqlx::Error) -> CorporateError {
    if repo::is_lock_conflict(e) {
        tracing::warn!("manual_settlement_lock_conflict");
        return CorporateError::StatusConflict;
    }
    constraint_error(repo::constraint_of(e).as_deref())
}

fn keyring(d: &ClosureDeps<'_>) -> Result<Arc<dyn DataKeyring>, CorporateError> {
    d.keyring.clone().ok_or_else(|| {
        tracing::error!("manual_settlement_keyring_missing");
        CorporateError::Database
    })
}

/// Peta galat jalur tulis status pesanan.
fn transition_error(e: OrderTransitionError, order_id: Uuid, account_id: Uuid) -> CorporateError {
    match e {
        OrderTransitionError::OrderNotFound => CorporateError::NotFound,
        OrderTransitionError::ActorNotAllowed => {
            security::access_denied(
                Some(account_id),
                CLOSURE_DECISION_ROUTE,
                AccessDenial::RoleNotAllowed,
            );
            CorporateError::Forbidden
        }
        OrderTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("corporate_order", order_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        OrderTransitionError::Contended | OrderTransitionError::NotAllowed => {
            CorporateError::OrderClosureNotAllowed
        }
        OrderTransitionError::Storage => CorporateError::Database,
    }
}

// ===== Daftar dan detail =====

/// Daftar pengajuan terbaru dulu.
pub(super) async fn list(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<ClosureRow>, CorporateError> {
    require_finance(principal, CLOSURES_ROUTE)?;
    repo::closures(pool, super::note::LIST_LIMIT)
        .await
        .map_err(db)
}

/// Detail pengajuan beserta alasan terdekripsi (hanya Keuangan; tidak dicatat di log).
pub(super) async fn detail(
    d: &ClosureDeps<'_>,
    principal: &Principal,
    closure_id: Uuid,
) -> Result<ClosureDetail, CorporateError> {
    require_finance(principal, CLOSURE_ROUTE)?;
    let keyring = keyring(d)?;
    let mut conn = d.pool.acquire().await.map_err(db)?;
    let (row, secret) = repo::closure(&mut conn, closure_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    drop(conn);
    let key = open_key(
        d.pool,
        keyring.as_ref(),
        secret.data_key_id,
        Container::new(ContainerType::OrderManualClosure, closure_id),
    )
    .await?;
    let reason = open_text(
        key.as_ref(),
        EncryptionContext::ORDER_MANUAL_CLOSURE_REASON,
        closure_id,
        &secret.reason_enc,
    )?;
    Ok(ClosureDetail { row, reason })
}

// ===== Mengajukan =====

/// Mengajukan penutupan manual (AC5, AC7, AC8). Lihat dokumentasi modul.
pub(super) async fn request(
    d: &ClosureDeps<'_>,
    principal: &Principal,
    input: NewClosureInput,
) -> Result<ClosureOutcome, CorporateError> {
    require_finance(principal, CLOSURES_ROUTE)?;
    let mut errors = Vec::new();
    let invoice_number = input.invoice_number.trim().to_owned();
    if invoice_number.is_empty() {
        errors.push(FieldError::new(
            "invoice_number",
            "required",
            "Isi nomor invoice pesanan",
        ));
    } else if invoice_number.chars().count() > 64 {
        errors.push(FieldError::new(
            "invoice_number",
            "too_long",
            "Maksimal 64 karakter",
        ));
    }
    let reason = clean_text("reason", &input.reason, REASON_MAX_CHARS, &mut errors);
    let note_id = match input
        .manual_settlement_note_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(id) => Some(id),
            Err(_) => {
                errors.push(FieldError::new(
                    "manual_settlement_note_id",
                    "invalid_format",
                    "Catatan penyelesaian tidak valid",
                ));
                None
            }
        },
    };
    let Some(reason) = reason.filter(|_| errors.is_empty()) else {
        return Err(CorporateError::Validation(errors));
    };
    let keyring = keyring(d)?;
    let context = context(principal, CLOSURES_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let id = new_id();
    let (key_row, key) = keyring
        .create_data_key(Container::new(ContainerType::OrderManualClosure, id))
        .await
        .map_err(|_| CorporateError::Database)?;
    let reason_enc = key
        .seal(
            EncryptionContext::ORDER_MANUAL_CLOSURE_REASON,
            id,
            reason.as_bytes(),
        )
        .map_err(|_| CorporateError::Internal("seal_reason"))?;
    drop(reason);
    let data_key_id = key.id();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let invoice = repo::invoice_by_number(conn, &invoice_number)
                .await
                .map_err(db)?
                .ok_or_else(|| {
                    CorporateError::Validation(vec![FieldError::new(
                        "invoice_number",
                        "not_found",
                        "Nomor invoice tidak ditemukan",
                    )])
                })?;
            let client_id = invoice.corporate_client_id;
            let order_id = invoice.corporate_order_id;
            order_cancel::lock_current(&mut *conn, client_id, order_id).await?;
            let state = repo::lock_order_state(conn, client_id, order_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            let status = parse_status(&state.status)?;
            if !closable(status) {
                return Err(CorporateError::OrderClosureNotAllowed);
            }
            if repo::pending_closure_exists(conn, order_id)
                .await
                .map_err(db)?
            {
                return Err(CorporateError::OrderClosurePending);
            }
            if let Some(note) = note_id {
                let owner = repo::note_client(conn, note).await.map_err(db)?;
                // Catatan tidak ada atau milik perusahaan lain: jawaban sama.
                if !matches!(owner, Some(None)) && owner != Some(Some(client_id)) {
                    return Err(CorporateError::Validation(vec![FieldError::new(
                        "manual_settlement_note_id",
                        "not_found",
                        "Catatan penyelesaian tidak ditemukan untuk perusahaan ini",
                    )]));
                }
            }
            insert_data_key(conn, &key_row)
                .await
                .map_err(|_| CorporateError::Database)?;
            repo::insert_closure(
                conn,
                &NewClosure {
                    id,
                    requested_by: account_id,
                    corporate_order_id: order_id,
                    corporate_client_id: client_id,
                    from_status: status.as_str(),
                    from_version: state.version,
                    reason_enc: &reason_enc,
                    data_key_id,
                    note_id,
                },
            )
            .await
            .map_err(|e| sql_error(&e))?;
            let mut event = AuditEvent::new(
                EventCode::E08,
                action("corporate_order_manual_closure_requested")?,
                tx_actor,
                ObjectRef::with_uuid(&CLOSURE_POLICY, id),
            )
            .tenant(client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value(ClosureStatus::PendingApproval.as_str())?),
            ))
            .change(FieldChange::new(
                "corporate_order_id",
                None,
                Some(Value::Uuid(order_id)),
            ))
            .change(FieldChange::new(
                "from_status",
                None,
                Some(code_value(status.as_str())?),
            ));
            if let Some(n) = note_id {
                event = event.change(FieldChange::new(
                    "b2b_manual_settlement_note_id",
                    None,
                    Some(Value::Uuid(n)),
                ));
            }
            Ok((
                ClosureOutcome {
                    id,
                    status: ClosureStatus::PendingApproval,
                    order_status: status,
                },
                vec![event],
            ))
        })
    })
    .await
    .map_err(audited)?;
    tracing::info!(corporate_order_manual_closure_id = %result.id, "corporate_order_manual_closure_requested");
    Ok(result)
}

// ===== Memutuskan =====

/// Keputusan orang kedua atas pengajuan penutupan (AC6, AC7, AC8). Lihat dokumentasi modul.
pub(super) async fn decide(
    d: &ClosureDeps<'_>,
    principal: &Principal,
    closure_id: Uuid,
    decision: Decision,
) -> Result<ClosureOutcome, CorporateError> {
    require_finance(principal, CLOSURE_DECISION_ROUTE)?;
    let context = context(principal, CLOSURE_DECISION_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let now = d.clock.now();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let (row, _) = repo::closure(conn, closure_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            let client_id = row.corporate_client_id;
            let order_id = row.corporate_order_id;
            if row.requested_by == account_id {
                return Err(self_decision(account_id, CLOSURE_DECISION_ROUTE));
            }
            // Urutan kunci sama dengan pelunasan, penjadwalan, dan pembatalan: invoice berlaku, lalu pesanan. Semua
            // keputusan atas pesanan ini berurutan di kunci proyeksi pesanan.
            order_cancel::lock_current(&mut *conn, client_id, order_id).await?;
            let state = repo::lock_order_state(conn, client_id, order_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if repo::closure_decided(conn, closure_id).await.map_err(db)? {
                return Err(CorporateError::StatusConflict);
            }
            let current = parse_status(&state.status)?;
            let from = parse_status(&row.from_status)?;
            if decision == Decision::Approve
                && (current != from || state.version != row.from_version || !closable(current))
            {
                return Err(CorporateError::OrderClosureNotAllowed);
            }
            repo::insert_closure_decision(
                conn,
                closure_id,
                decision.stored(),
                row.requested_by,
                account_id,
            )
            .await
            .map_err(|e| sql_error(&e))?;
            let to = match decision {
                Decision::Approve => ClosureStatus::Approved,
                Decision::Reject => ClosureStatus::Rejected,
            };
            let name = match decision {
                Decision::Approve => "corporate_order_manual_closure_approved",
                Decision::Reject => "corporate_order_manual_closure_rejected",
            };
            let mut events = vec![
                AuditEvent::new(
                    EventCode::E08,
                    action(name)?,
                    tx_actor.clone(),
                    ObjectRef::with_uuid(&CLOSURE_POLICY, closure_id),
                )
                .tenant(client_id)
                .outcome(Outcome::success())
                .context(&context)
                .change(FieldChange::new(
                    "status",
                    Some(code_value(ClosureStatus::PendingApproval.as_str())?),
                    Some(code_value(to.as_str())?),
                ))
                .change(FieldChange::new(
                    "corporate_order_id",
                    None,
                    Some(Value::Uuid(order_id)),
                )),
            ];
            if decision == Decision::Reject {
                return Ok((
                    ClosureOutcome {
                        id: closure_id,
                        status: to,
                        order_status: current,
                    },
                    events,
                ));
            }
            let mut sp = conn.begin().await.map_err(db)?;
            let step = order_service::transition(
                &mut sp,
                order_id,
                client_id,
                CorporateOrderStatus::ClosedManually,
                OrderActor::RsAdmin(account_id),
                None,
                correlation_id,
            )
            .await
            .map_err(|e| transition_error(e, order_id, account_id))?;
            sp.commit().await.map_err(db)?;
            if step.version != row.from_version + 1 {
                return Err(CorporateError::OrderClosureNotAllowed);
            }
            // AC6: klinik pelaksana diberi tahu lewat saluran penerusan pesanan (US-1917).
            match partner_message::enqueue_order_closed(
                &mut *conn,
                client_id,
                order_id,
                correlation_id,
                now,
            )
            .await
            {
                Ok(PaidMessage::Queued) => {}
                // Klinik tanpa integrasi aktif ditindaklanjuti manual oleh tim Ruang Sehat (aturan pemilik).
                Ok(PaidMessage::PartnerNotIntegrated) => {
                    tracing::warn!(
                        corporate_order_id = %order_id,
                        "corporate_order_closed_partner_not_integrated"
                    );
                }
                Err(PaidMessageError::Unavailable) => return Err(CorporateError::Database),
                Err(PaidMessageError::Invalid) => {
                    return Err(CorporateError::Internal("partner_message_invalid"));
                }
            }
            // AC6: email ke HR aktif tanpa nominal (job per penerima, dikirim pekerja email korporat).
            let clock = FixedClock::new(now);
            enqueue_corporate(
                &mut *conn,
                CorporateNotificationEvent::OrderClosedManually,
                client_id,
                order_id,
                &clock,
            )
            .await
            .map_err(|_| CorporateError::Internal("order_closed_notification"))?;
            events.push(
                AuditEvent::new(
                    EventCode::E09,
                    action("corporate_order_closed_manually")?,
                    tx_actor,
                    ObjectRef::with_uuid(&ORDER_POLICY, order_id).version(step.version),
                )
                .tenant(client_id)
                .outcome(Outcome::success())
                .context(&context)
                .change(FieldChange::new(
                    "status",
                    Some(code_value(from.as_str())?),
                    Some(code_value(CorporateOrderStatus::ClosedManually.as_str())?),
                )),
            );
            Ok((
                ClosureOutcome {
                    id: closure_id,
                    status: to,
                    order_status: CorporateOrderStatus::ClosedManually,
                },
                events,
            ))
        })
    })
    .await
    .map_err(audited)?;
    tracing::info!(corporate_order_manual_closure_id = %closure_id, "corporate_order_manual_closure_decided");
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use envelope::ApiError;

    // trace: US-1925 AC5, AC8 (hanya Lunas, menunggu jadwal atau Terjadwal)
    #[test]
    fn only_paid_or_scheduled_orders_can_be_closed_manually() {
        use CorporateOrderStatus as S;
        for s in S::ALL {
            assert_eq!(
                closable(s),
                matches!(s, S::PaidAwaitingSchedule | S::Scheduled),
                "{s:?}"
            );
        }
    }

    // trace: US-1925 AC7, AC8 (penjaga database dipetakan ke 3156, 3157, 3147, 3005)
    #[test]
    fn database_guards_map_to_the_registered_codes() {
        for (c, code) in [
            ("ck_co_manual_closure_current_status", "3156"),
            ("ck_co_manual_closure_from_status", "3156"),
            ("fk_co_manual_closure_order_version_status", "3156"),
            ("ck_co_status_event_closed_manually", "3156"),
            ("ck_co_status_event_after_closed_manually", "3156"),
            ("ck_co_manual_closure_one_pending", "3157"),
            ("ck_co_manual_closure_decision_four_eyes", "3147"),
            ("fk_co_manual_closure_dec_closure_requested_by", "3147"),
            ("uq_co_manual_closure_dec_closure_id", "3005"),
            ("ck_lain", "9003"),
        ] {
            assert_eq!(
                constraint_error(Some(c)).response_code().as_str(),
                code,
                "{c}"
            );
        }
    }
}
