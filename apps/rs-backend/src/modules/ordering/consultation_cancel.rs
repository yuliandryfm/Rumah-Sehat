//! Pasien membatalkan pesanan sesi konsultasi sebelum membayar (PRD §3.6 transisi bersama "Menunggu pembayaran →
//! Dibatalkan pasien", tanpa refund; US-304; ADR-038 butir 3.5 dan 5). Modul kritis T1 (pesanan, pembayaran, kunci
//! data). Pola sama dengan pembatalan pendaftaran klinik/lab (`cancel.rs`, KEPUTUSAN-2240); pembatalan sesudah
//! membayar (US-805) belum dibangun dan tetap ditolak `3005`.
//!
//! Satu transaksi `audit::in_audited_tx`:
//! 1. proyeksi status pesanan konsultasi milik pemanggil dikunci (`FOR UPDATE`, urutan ADR-038 butir 3.2: pesanan
//!    dulu; pemilik dan jenis di kueri kunci, TD-1309); pesanan pasien lain, jenis lain, atau tidak ada = `3001` (KU-03)
//!    tanpa mengunci pesanan itu;
//! 2. sudah "Dibatalkan pasien" = kiriman ulang tanpa efek dan tanpa event (KU-05); status lain = `3005`;
//! 3. instruksi pembayaran masih berlaku = `3227` tanpa efek; sudah lewat = ditutup `expired` (E-08);
//! 4. "Dibatalkan pasien" lewat `status_flow` (E-09), penahanan slot dihapus (tepat satu; nol = galat internal karena
//!    pesanan "Menunggu pembayaran" selalu punya penahanan, butir 3.5), dan acuan retensi `consultation_unpaid` untuk
//!    kedua DEK sesi ditulis (butir 5: pesanan ini tidak dapat dikonfirmasi lagi; dana yang tetap masuk sesudahnya
//!    dicatat `late_unavailable` tanpa membuka DEK).

use super::consultation_domain::ConsultationStatus;
use super::consultation_repo as crepo;
use super::consultation_service::{ConsultationCtx, ConsultationView, detail_of, patient_of};
use super::domain::OrderStatus;
use super::error::OrderingError;
use super::repo::{OrderStatusStore, RepoError};
use super::service::{PATIENT_ORDER_POLICY, actor, audit_value, repo_err};
use crate::modules::consultation::api as consultation;
use crate::modules::payment::api::{self as payment, InstructionOnCancel};
use audit::{
    AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Subject, in_audited_tx,
};
use authz::Principal;
use foundation::{Uuid, new_id};
use status_flow::{TransitionError, TransitionRules};

/// Pola rute (log; bukan URL berisi ID).
const ROUTE_CANCEL: &str = "/patient/v1/consultation-bookings/{order_id}/cancel";

/// Pelaku pasien membatalkan pesanan konsultasi yang belum dibayar.
struct PatientCancelsUnpaid;

impl TransitionRules<OrderStatus> for PatientCancelsUnpaid {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(OrderStatus::AwaitingPayment),
                OrderStatus::CancelledByPatient
            )
        )
    }
}

enum Fail {
    AlreadyCancelled,
    Order(OrderingError),
}

impl From<OrderingError> for Fail {
    fn from(e: OrderingError) -> Self {
        Self::Order(e)
    }
}

fn transition_error(e: TransitionError<OrderStatus, RepoError>) -> OrderingError {
    match e {
        TransitionError::NotAllowed { .. } | TransitionError::Contended => {
            OrderingError::StatusConflict
        }
        TransitionError::Store(RepoError::Unavailable) => OrderingError::Database,
        TransitionError::ProjectionMismatch => {
            tracing::error!("patient_order_projection_mismatch");
            OrderingError::Internal("status_projection_mismatch")
        }
        _ => OrderingError::Internal("order_transition"),
    }
}

fn cancelled_event(
    principal: &Principal,
    context: &AuditContext,
    order_id: Uuid,
    care_recipient_id: Option<Uuid>,
    partner_id: Uuid,
    version: i32,
) -> Result<AuditEvent, OrderingError> {
    let mut e = AuditEvent::new(
        EventCode::E09,
        Code::new("patient_order_cancelled")
            .map_err(|_| OrderingError::Internal("audit_action"))?,
        actor(principal)?,
        ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, order_id).version(version),
    )
    .tenant(partner_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "order_kind",
        None,
        Some(audit_value("consultation")?),
    ))
    .change(FieldChange::new(
        "status",
        Some(audit_value(OrderStatus::AwaitingPayment.as_str())?),
        Some(audit_value(OrderStatus::CancelledByPatient.as_str())?),
    ));
    if let Some(cr) = care_recipient_id {
        e = e.subject(Subject::care_recipient(cr));
    }
    Ok(e)
}

/// Membatalkan pesanan konsultasi `order_id` milik pemanggil yang masih "Menunggu pembayaran". `Ok((pesanan, true))` =
/// baru dibatalkan; `Ok((pesanan, false))` = sudah dibatalkan pasien sebelumnya (tanpa efek).
pub(super) async fn cancel_unpaid(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<(ConsultationView, bool), OrderingError> {
    let patient_id = patient_of(ctx, principal).await?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_CANCEL, "client_ip_missing");
        OrderingError::Internal("client_ip_missing")
    })?;
    let context = AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let now = ctx.clock.now();
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let principal_c = principal.clone();
    let result = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            // Kepemilikan di kueri kunci (TD-1309): pesanan akun lain tidak dikunci.
            let locked = crepo::lock_own_consultation(&mut *conn, patient_id, order_id)
                .await
                .map_err(repo_err)?
                .ok_or(OrderingError::NotFound)?;
            // Status konsultasi (TD-1781): "Berlangsung" dan "Tenaga kesehatan tidak hadir" = `3005`, bukan galat.
            let status = ConsultationStatus::parse(&locked.status)
                .ok_or(OrderingError::Internal("order_status"))?;
            match status {
                ConsultationStatus::AwaitingPayment => {}
                ConsultationStatus::CancelledByPatient => return Err(Fail::AlreadyCancelled),
                _ => return Err(OrderingError::StatusConflict.into()),
            }
            let mut events = Vec::with_capacity(2);
            match payment::patient_order_instruction_on_cancel_in_tx(
                &mut *conn,
                order_id,
                locked.partner_id,
                now,
                correlation_id,
                &context,
            )
            .await
            .map_err(|_| OrderingError::Database)?
            {
                InstructionOnCancel::Absent => {}
                InstructionOnCancel::Active => return Err(OrderingError::PaymentInProgress.into()),
                InstructionOnCancel::LapsedClosed(event) => events.push(*event),
            }
            let mut store = OrderStatusStore {
                conn: &mut *conn,
                order_id,
                order_kind: "consultation",
                event_id: new_id(),
                actor_account_id: Some(account_id),
                actor_partner_id: None,
                reason_code: None,
                correlation_id,
                at: now,
            };
            let step = status_flow::transition(
                &mut store,
                &PatientCancelsUnpaid,
                OrderStatus::CancelledByPatient,
            )
            .await
            .map_err(transition_error)?;
            let session = consultation::session_of_order(&mut *conn, order_id)
                .await
                .map_err(|_| OrderingError::Database)?
                .ok_or(OrderingError::Internal("session_missing"))?;
            if crepo::delete_slot_hold(&mut *conn, order_id, session.consultation_slot_id)
                .await
                .map_err(repo_err)?
                != 1
            {
                return Err(OrderingError::Internal("consultation_hold_missing").into());
            }
            consultation::write_unpaid_retention_anchors_in_tx(
                &mut *conn,
                &session,
                now,
                Some(account_id),
            )
            .await
            .map_err(|_| OrderingError::Database)?;
            events.push(cancelled_event(
                &principal_c,
                &context,
                order_id,
                locked.care_recipient_id,
                locked.partner_id,
                step.version,
            )?);
            Ok(((), events))
        })
    })
    .await;
    let changed = match result {
        Ok(()) => {
            tracing::info!(patient_order_id = %order_id, "consultation_order_cancelled_before_payment");
            true
        }
        Err(AuditedTxError::Work(Fail::AlreadyCancelled)) => false,
        Err(AuditedTxError::Work(Fail::Order(e))) => return Err(e),
        Err(AuditedTxError::Database { sqlstate }) => {
            return Err(match sqlstate.as_deref() {
                Some("40001" | "40P01") => OrderingError::StatusConflict,
                _ => OrderingError::Database,
            });
        }
        Err(AuditedTxError::Audit(_)) => return Err(OrderingError::Internal("audit")),
    };
    Ok((detail_of(ctx, patient_id, order_id).await?, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: PRD §3.6 transisi bersama (pasien hanya membatalkan pesanan "Menunggu pembayaran"; setelah bayar = US-805)
    #[test]
    fn patient_cancels_only_unpaid_consultations() {
        for from in OrderStatus::ALL {
            assert_eq!(
                PatientCancelsUnpaid.allows(Some(from), OrderStatus::CancelledByPatient),
                from == OrderStatus::AwaitingPayment,
                "{from:?}"
            );
        }
        assert!(!PatientCancelsUnpaid.allows(None, OrderStatus::CancelledByPatient));
    }
}
