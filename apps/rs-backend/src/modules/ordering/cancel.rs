//! Pasien membatalkan pendaftaran klinik/lab sebelum membayar (PRD §3.6 transisi bersama "Menunggu pembayaran →
//! Dibatalkan pasien", pemicu "Pasien membatalkan sebelum membayar", aktor Pasien, tanpa refund; US-402;
//! KEPUTUSAN-2240). Modul kritis T1 (pesanan dan pembayaran, ADR-015). Pembatalan setelah membayar (US-805, RF-01/RF-02)
//! belum dibangun dan tetap ditolak.
//!
//! Satu transaksi `audit::in_audited_tx`:
//! 1. proyeksi status pesanan dikunci (`FOR UPDATE`, urutan kunci sama dengan pembuatan percobaan pembayaran, penerima
//!    notifikasi pembayaran, dan job kedaluwarsa PB-07: pesanan dulu); pesanan pasien lain atau tidak ada = `3001`
//!    (KU-03), tanpa efek; percobaan atas pesanan akun lain dicatat E-05 hasil gagal sesudah transaksi
//!    (`foreign_order`, TD-2101);
//! 2. sudah "Dibatalkan pasien" = kiriman ulang: tanpa efek dan tanpa event, dijawab pesanan yang sama (KU-05);
//!    status lain selain "Menunggu pembayaran" = `3005` tanpa efek;
//! 3. instruksi pembayaran (`payment::api`): masih berlaku = `3227` tanpa efek (dana masih dapat masuk; pola US-1920
//!    AC10); sudah lewat masa berlaku = ditutup `expired` oleh sistem (E-08);
//! 4. "Dibatalkan pasien" lewat `status_flow` dengan pelaku pasien (E-09), penahanan slot dilepas (DD A8.9).
//!
//! Tanpa panggilan ke rekanan atau penyedia pembayaran: pesanan belum pernah dikirim ke rekanan (pesan "pesanan
//! terbayar" baru sesudah pembayaran), dan penahanan di sistem rekanan berakhir sendiri pada masa berlakunya karena
//! port lepas tahan belum ada (TD-733 butir 1). Dana yang tetap masuk sesudahnya dicatat penerima notifikasi sebagai
//! `late_unavailable` (pesanan tidak lagi menunggu pembayaran; antrean Keuangan RF-13, TD-749).

use super::domain::{OrderStatus, RegistrationKind};
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::payment_repo as prepo;
use super::repo::{OrderStatusStore, RepoError};
use super::service::{
    Ctx, OrderView, PATIENT_ORDER_POLICY, actor, audit_value, own_order, patient_id, repo_err,
};
use crate::modules::payment::api::{self as payment, InstructionOnCancel};
use audit::{
    AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Subject, in_audited_tx,
};
use authz::Principal;
use foundation::{Uuid, new_id};
use status_flow::{TransitionError, TransitionRules};

/// Pola rute (log; bukan URL berisi ID).
const ROUTE_CANCEL: &str = "/patient/v1/clinic-lab-registrations/{order_id}/cancel";

/// Pelaku pasien membatalkan pesanan yang belum dibayar (PRD §3.6 transisi bersama). "Terkonfirmasi → Dibatalkan
/// pasien" (US-805, dengan refund) sengaja tidak ada di sini.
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

/// Aturan tunggal pembatalan pasien (KEPUTUSAN-2030/2240): status mengizinkan "Dibatalkan pasien" lewat
/// [`PatientCancelsUnpaid`] dan tidak ada instruksi pembayaran yang masih berlaku (`instruction_active`, aturan
/// `payment::api`). Dipakai penanda `can_cancel` tampilan pesanan; [`cancel_unpaid`] menerapkan kedua bagian yang sama
/// di transaksinya dengan kode galat per sebab.
pub(super) fn patient_may_cancel(status: OrderStatus, instruction_active: bool) -> bool {
    PatientCancelsUnpaid.allows(Some(status), OrderStatus::CancelledByPatient)
        && !instruction_active
}

/// Galat di dalam transaksi.
enum Fail {
    /// Sudah "Dibatalkan pasien": kiriman ulang, transaksi dibatalkan tanpa efek.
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

/// Event E-09 pembatalan oleh pasien.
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
        "status",
        Some(audit_value(OrderStatus::AwaitingPayment.as_str())?),
        Some(audit_value(OrderStatus::CancelledByPatient.as_str())?),
    ));
    if let Some(cr) = care_recipient_id {
        e = e.subject(Subject::care_recipient(cr));
    }
    Ok(e)
}

/// Membatalkan pesanan `order_id` milik pemanggil yang masih "Menunggu pembayaran" (lihat dokumentasi modul).
/// `Ok((pesanan, true))` = baru dibatalkan; `Ok((pesanan, false))` = sudah dibatalkan pasien sebelumnya (tanpa efek).
pub(super) async fn cancel_unpaid(
    ctx: &Ctx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<(OrderView, bool), OrderingError> {
    let patient_id = patient_id(ctx, principal).await?;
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
            // Pesanan pasien lain diperlakukan sama dengan pesanan yang tidak ada (KU-03). Pemilik ada di kueri kunci,
            // sehingga baris pesanan akun lain tidak pernah dikunci (TD-2100, pola TD-1309).
            let locked = prepo::lock_own_for_payment(&mut *conn, patient_id, order_id)
                .await
                .map_err(repo_err)?
                .ok_or(OrderingError::NotFound)?;
            let status = OrderStatus::parse(&locked.status)
                .ok_or(OrderingError::Internal("order_status"))?;
            match status {
                OrderStatus::CancelledByPatient => return Err(Fail::AlreadyCancelled),
                s if !patient_may_cancel(s, false) => {
                    return Err(OrderingError::StatusConflict.into());
                }
                _ => {}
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
            let kind = RegistrationKind::parse(&locked.order_kind)
                .ok_or(OrderingError::Internal("order_kind"))?;
            let mut store = OrderStatusStore {
                conn: &mut *conn,
                order_id,
                order_kind: kind.as_str(),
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
            // Penahanan dibuat bersama pesanan dan hanya dilepas job kedaluwarsa (yang juga mengubah status), jadi
            // pesanan "Menunggu pembayaran" selalu punya satu; nol hanya dicatat.
            if prepo::delete_hold(&mut *conn, order_id)
                .await
                .map_err(repo_err)?
                == 0
            {
                tracing::warn!(patient_order_id = %order_id, "patient_order_cancel_without_hold");
            }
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
            tracing::info!(patient_order_id = %order_id, "patient_order_cancelled_before_payment");
            true
        }
        Err(AuditedTxError::Work(Fail::AlreadyCancelled)) => false,
        // Pesanan akun lain: `3001` identik dengan "tidak ada", percobaannya dicatat E-05 hasil gagal (TD-2101, pola
        // `foreign_order` KEPUTUSAN-2862). Pemilik dibaca hanya di jalur "tidak ditemukan".
        Err(AuditedTxError::Work(Fail::Order(e))) => {
            return reported_if_foreign(
                Err(e),
                ctx.pool,
                principal,
                ROUTE_CANCEL,
                patient_id,
                order_id,
                OrderFamily::Registration,
            )
            .await;
        }
        Err(AuditedTxError::Database { sqlstate }) => {
            return Err(match sqlstate.as_deref() {
                Some("40001" | "40P01") => OrderingError::StatusConflict,
                _ => OrderingError::Database,
            });
        }
        Err(AuditedTxError::Audit(_)) => return Err(OrderingError::Internal("audit")),
    };
    Ok((own_order(ctx, patient_id, order_id).await?, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: PRD §3.6 transisi bersama (pasien hanya membatalkan pesanan "Menunggu pembayaran"; setelah bayar = US-805)
    #[test]
    fn patient_cancels_only_unpaid_orders() {
        for from in OrderStatus::ALL {
            assert_eq!(
                PatientCancelsUnpaid.allows(Some(from), OrderStatus::CancelledByPatient),
                from == OrderStatus::AwaitingPayment,
                "{from:?}"
            );
        }
        assert!(!PatientCancelsUnpaid.allows(None, OrderStatus::CancelledByPatient));
    }

    // trace: KEPUTUSAN-2030/2240, TD-1162 (`can_cancel`: hanya "Menunggu pembayaran" tanpa instruksi bayar yang masih
    // berlaku)
    #[test]
    fn can_cancel_only_awaiting_payment_without_an_active_instruction() {
        for status in OrderStatus::ALL {
            assert_eq!(
                patient_may_cancel(status, false),
                status == OrderStatus::AwaitingPayment,
                "{status:?}"
            );
            assert!(!patient_may_cancel(status, true), "{status:?}");
        }
        for to in OrderStatus::ALL {
            if to != OrderStatus::CancelledByPatient {
                assert!(!PatientCancelsUnpaid.allows(Some(OrderStatus::AwaitingPayment), to));
            }
        }
    }
}
