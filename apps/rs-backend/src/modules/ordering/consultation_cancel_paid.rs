//! Pasien membatalkan pesanan sesi konsultasi yang sudah dibayar (TD-1604; PRD §3.6 transisi konsultasi "Terkonfirmasi →
//! Dibatalkan pasien", pemicu US-805, aktor Pasien; RF-01/RF-02, PB-01; US-806 AC1). Modul kritis T1 (pesanan,
//! pembayaran, refund, kunci data). Pola dan aturan sama dengan pendaftaran klinik/lab (`cancel_paid.rs`,
//! KEPUTUSAN-2681); pembatalan sebelum bayar tetap di `consultation_cancel.rs`.
//!
//! Dua langkah (US-805 AC1 "melihat nominal refund dan harus mengonfirmasi"):
//! 1. [`terms`] (`GET .../cancellation-terms`): hanya membaca. Pesanan "Terkonfirmasi" yang sesinya belum mulai dapat
//!    dibatalkan; nominal = harga layanan tanpa biaya transaksi bila sisa waktu minimal PB-01 (RF-01), selain itu Rp0
//!    (RF-02). PB-01 = salinan yang ditulis bersama harga terkunci (`order_parameter_snapshot`, ADR-038 butir 4;
//!    KEPUTUSAN-2860), bukan nilai sekarang (AB-17).
//! 2. [`cancel_paid`] (`POST .../cancel-paid`) dengan nominal yang dikonfirmasi pasien, satu transaksi
//!    `audit::in_audited_tx`:
//!    - proyeksi status pesanan konsultasi milik pemanggil dikunci (`FOR UPDATE`, urutan ADR-038 butir 3.2: pesanan
//!      dulu; pemilik dan jenis di kueri kunci, TD-1309); pesanan pasien lain, jenis lain, atau tidak ada = `3001`
//!      (percobaan atas pesanan konsultasi akun lain dicatat E-05 hasil gagal sesudah transaksi, TD-1782);
//!    - sudah "Dibatalkan pasien" = kiriman ulang tanpa efek dan tanpa event (KU-05); "Berlangsung" atau status lain
//!      selain "Terkonfirmasi" = `3005` (AC4); sesi sudah mulai = `3231`;
//!    - nominal dihitung ulang di bawah kunci; berbeda dari yang dikonfirmasi = `3230` tanpa efek;
//!    - "Dibatalkan pasien" lewat `status_flow` (E-09), slot sesi dilepas (`booked_order_id` dikosongkan lewat
//!      `practitioner::api`, tepat satu baris; trigger butir 3.7 hanya mengizinkannya untuk pesanan batal), acuan retensi
//!      `consultation_chat`/`consultation_clinical` kedua DEK sesi ditulis (ADR-038 butir 5: sesi yang pernah
//!      dikonfirmasi berpindah ke status akhir), dan bila ada refund: RF-01 dibuat otomatis di transaksi yang sama
//!      (`payment::api`, E-08) dengan kewajiban klinik penaung "Terbuka" (AB-34).
//!
//! Klinik penaung dan tenaga kesehatan belum diberi tahu otomatis (KEPUTUSAN-2861): kontrak Partner Integration API belum
//! punya pesan pembatalan (TD-750(c)) dan kejadian notifikasi tenaga kesehatan untuk pembatalan belum ada (TD-1780);
//! slot sesi kembali bebas untuk dipesan. Pemberitahuan ditangani manual tim Ruang Sehat (peringatan log, pola
//! `cancel_paid.rs`).

use super::cancel_paid::{
    Basis, PaidTerms, PatientCancelsPaid, Pb01Source, basis, cancelled_event,
    patient_may_cancel_paid, refund_error, transition_error,
};
use super::consultation_domain::{CONSULTATION_KIND, ConsultationStatus};
use super::consultation_repo as crepo;
use super::consultation_service::{ConsultationCtx, ConsultationView, detail_of, patient_of};
use super::domain::OrderStatus;
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::repo::OrderStatusStore;
use super::service::{audit_value, repo_err};
use crate::modules::consultation::api as consultation;
use crate::modules::payment::api::{self as payment, PatientCancellationRefund};
use crate::modules::practitioner::api as practitioner;
use audit::{AuditContext, AuditedTxError, FieldChange, Source, SourceComponent, in_audited_tx};
use authz::Principal;
use foundation::{Uuid, new_id};
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Pola rute (log dan catatan penolakan; bukan URL berisi ID).
const ROUTE_CANCEL_PAID: &str = "/patient/v1/consultation-bookings/{order_id}/cancel-paid";
const ROUTE_TERMS: &str = "/patient/v1/consultation-bookings/{order_id}/cancellation-terms";

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

/// Status pesanan konsultasi sebagai [`OrderStatus`] bagi aturan pembatalan pasien. "Berlangsung" dan "Tenaga kesehatan
/// tidak hadir" tidak punya padanan klinik/lab: bagi pembatalan pasien keduanya "bukan Terkonfirmasi" (`Ok(None)`).
/// Kode yang bukan status konsultasi = data rusak (`Internal`, TD-1781).
fn status_of(raw: &str) -> Result<Option<OrderStatus>, OrderingError> {
    ConsultationStatus::parse(raw)
        .map(ConsultationStatus::shared)
        .ok_or(OrderingError::Internal("order_status"))
}

/// Dasar refund sesi konsultasi `order_id` di koneksi pemanggil (PB-01 dari snapshot harga terkunci).
async fn consultation_basis(
    conn: &mut PgConnection,
    order_id: Uuid,
    scheduled_start_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<Basis, OrderingError> {
    basis(
        conn,
        order_id,
        Pb01Source::LockSnapshot,
        scheduled_start_at,
        now,
    )
    .await
}

/// Syarat pembatalan pesanan konsultasi `order_id` milik pemanggil (hanya membaca). Pesanan pasien lain, jenis lain,
/// atau tidak ada = `3001`; percobaan atas pesanan akun lain dicatat E-05 hasil gagal (TD-1782, `foreign_order`).
pub(super) async fn terms(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<PaidTerms, OrderingError> {
    let patient_id = patient_of(ctx, principal).await?;
    reported_if_foreign(
        terms_of(ctx, patient_id, order_id).await,
        ctx.pool,
        principal,
        ROUTE_TERMS,
        patient_id,
        order_id,
        OrderFamily::Consultation,
    )
    .await
}

async fn terms_of(
    ctx: &ConsultationCtx<'_>,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<PaidTerms, OrderingError> {
    let mut conn = ctx.pool.acquire().await.map_err(db)?;
    let row = crepo::own_order(&mut conn, patient_id, order_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::NotFound)?;
    let session = consultation::session_of_order(&mut conn, order_id)
        .await
        .map_err(db)?
        .ok_or(OrderingError::Internal("session_missing"))?;
    let now = ctx.clock.now();
    let start = session.scheduled_start_at;
    let cancellable =
        status_of(&row.status)?.is_some_and(|s| patient_may_cancel_paid(s, now, start));
    if !cancellable {
        return Ok(PaidTerms {
            can_cancel: false,
            schedule_start_at: start,
            refund: None,
        });
    }
    let b = consultation_basis(&mut conn, order_id, start, now).await?;
    Ok(b.terms(start))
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

/// Membatalkan pesanan konsultasi `order_id` milik pemanggil yang sudah dibayar (lihat dokumentasi modul).
/// `accepted_refund_idr` = nominal yang dikonfirmasi pasien. `Ok((pesanan, true))` = baru dibatalkan;
/// `Ok((pesanan, false))` = sudah dibatalkan pasien sebelumnya (tanpa efek).
pub(super) async fn cancel_paid(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    order_id: Uuid,
    accepted_refund_idr: i64,
) -> Result<(ConsultationView, bool), OrderingError> {
    let patient_id = patient_of(ctx, principal).await?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_CANCEL_PAID, "client_ip_missing");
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
            let status = match status_of(&locked.status)? {
                Some(OrderStatus::CancelledByPatient) => return Err(Fail::AlreadyCancelled),
                Some(OrderStatus::Confirmed) => OrderStatus::Confirmed,
                _ => return Err(OrderingError::StatusConflict.into()),
            };
            let session = consultation::session_of_order(&mut *conn, order_id)
                .await
                .map_err(db)?
                .ok_or(OrderingError::Internal("session_missing"))?;
            if !patient_may_cancel_paid(status, now, session.scheduled_start_at) {
                return Err(OrderingError::ScheduleStarted.into());
            }
            let b =
                consultation_basis(&mut *conn, order_id, session.scheduled_start_at, now).await?;
            let refund_idr = b.refund_amount_idr();
            if accepted_refund_idr != refund_idr {
                return Err(OrderingError::RefundAmountChanged.into());
            }
            let mut store = OrderStatusStore {
                conn: &mut *conn,
                order_id,
                order_kind: CONSULTATION_KIND,
                event_id: new_id(),
                actor_account_id: Some(account_id),
                actor_partner_id: None,
                reason_code: None,
                correlation_id,
                at: now,
            };
            let step = status_flow::transition(
                &mut store,
                &PatientCancelsPaid,
                OrderStatus::CancelledByPatient,
            )
            .await
            .map_err(transition_error)?;
            // Pesanan "Terkonfirmasi" selalu memesan slotnya (ADR-038 butir 3.4 langkah 6); nol baris = rusak.
            if practitioner::release_slot_in_tx(&mut *conn, session.consultation_slot_id, order_id)
                .await
                .map_err(db)?
                != 1
            {
                tracing::error!(patient_order_id = %order_id, "consultation_slot_release_failed");
                return Err(OrderingError::Internal("consultation_slot_not_booked").into());
            }
            // Penahanan sudah dihapus saat konfirmasi (0 baris biasa); dihapus di sini bila tertinggal.
            crepo::delete_slot_hold(&mut *conn, order_id, session.consultation_slot_id)
                .await
                .map_err(repo_err)?;
            consultation::write_session_retention_anchors_in_tx(
                &mut *conn,
                &session,
                now,
                Some(account_id),
            )
            .await
            .map_err(db)?;
            let mut events = vec![
                cancelled_event(
                    &principal_c,
                    &context,
                    order_id,
                    locked.care_recipient_id,
                    locked.partner_id,
                    step.version,
                )?
                .change(FieldChange::new(
                    "order_kind",
                    None,
                    Some(audit_value(CONSULTATION_KIND)?),
                )),
            ];
            if let (true, Some(plan)) = (refund_idr > 0, b.plan) {
                let created = payment::create_patient_cancellation_refund_in_tx(
                    &mut *conn,
                    PatientCancellationRefund {
                        order_id,
                        partner_id: locked.partner_id,
                        funds: b.funds,
                        plan,
                    },
                    correlation_id,
                    &context,
                    now,
                )
                .await
                .map_err(refund_error)?;
                events.extend(created.events);
            }
            Ok(((), events))
        })
    })
    .await;
    let changed = match result {
        Ok(()) => {
            tracing::info!(
                patient_order_id = %order_id,
                refund = accepted_refund_idr > 0,
                partner_notice = "manual",
                "consultation_order_cancelled_after_payment"
            );
            true
        }
        Err(AuditedTxError::Work(Fail::AlreadyCancelled)) => false,
        // Pesanan akun lain: `3001` identik dengan "tidak ada", percobaannya dicatat E-05 hasil gagal (TD-1782).
        Err(AuditedTxError::Work(Fail::Order(e))) => {
            return reported_if_foreign(
                Err(e),
                ctx.pool,
                principal,
                ROUTE_CANCEL_PAID,
                patient_id,
                order_id,
                OrderFamily::Consultation,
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
    Ok((detail_of(ctx, patient_id, order_id).await?, changed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    // trace: US-805 AC4 (konsultasi "Berlangsung" dan status selain Terkonfirmasi tidak dapat dibatalkan), TD-1604
    #[test]
    fn only_confirmed_sessions_that_have_not_started_can_be_cancelled() {
        let start = datetime!(2027-01-10 09:00 UTC);
        let before = start - time::Duration::minutes(1);
        let may = |raw: &str, now| {
            status_of(raw)
                .unwrap()
                .is_some_and(|s| patient_may_cancel_paid(s, now, start))
        };
        assert!(may("confirmed", before));
        assert!(!may("confirmed", start), "3231 sejak jam mulai");
        for raw in [
            "in_progress",
            "health_worker_no_show",
            "awaiting_payment",
            "expired",
            "cancelled_by_partner",
            "completed",
            "patient_no_show",
        ] {
            assert!(!may(raw, before), "{raw}");
        }
        // TD-1781: kode yang bukan status konsultasi = data rusak, bukan "tidak dapat dibatalkan".
        for raw in ["checked_in", "cancelled_by_system", "bogus"] {
            assert!(
                matches!(status_of(raw), Err(OrderingError::Internal(_))),
                "{raw}"
            );
        }
    }
}
