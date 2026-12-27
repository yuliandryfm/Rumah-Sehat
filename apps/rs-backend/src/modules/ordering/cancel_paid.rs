//! Pasien membatalkan pendaftaran klinik/lab yang sudah dibayar (PRD §3.6 transisi "Terkonfirmasi → Dibatalkan pasien",
//! pemicu US-805, aktor Pasien; RF-01/RF-02, PB-01; US-806 AC1/AC3). Modul kritis T1 (pesanan dan pembayaran, ADR-015).
//! Pembatalan sebelum bayar tetap di `cancel.rs` (KEPUTUSAN-2240).
//!
//! Dua langkah (US-805 AC1 "melihat nominal refund dan harus mengonfirmasi"):
//! 1. [`terms`] (`GET .../cancellation-terms`): hanya membaca. Pesanan "Terkonfirmasi" yang jadwalnya belum mulai dapat
//!    dibatalkan; nominal refund = harga layanan tanpa biaya transaksi bila sisa waktu minimal PB-01 (RF-01), selain itu
//!    Rp0 (RF-02). PB-01 yang dipakai adalah nilai saat harga dikunci, yaitu saat pembayaran dibuat (AB-17, US-812 AC2),
//!    dibaca dari riwayat parameter (`business_parameter_at`), bukan nilai sekarang.
//! 2. [`cancel_paid`] (`POST .../cancel-paid`): pasien mengirim nominal yang ia konfirmasi (`accepted_refund_idr`; 0 =
//!    menyetujui pembatalan tanpa refund, AC3). Satu transaksi `audit::in_audited_tx`:
//!    - proyeksi status pesanan dikunci (`FOR UPDATE`, pesanan dulu); pesanan pasien lain atau tidak ada = `3001`
//!      (percobaan atas pesanan akun lain dicatat E-05 hasil gagal sesudah transaksi, TD-1782 `foreign_order`);
//!    - sudah "Dibatalkan pasien" = kiriman ulang tanpa efek dan tanpa event (KU-05); status selain "Terkonfirmasi"
//!      (Check-in, selesai, dibatalkan pihak lain, belum bayar) = `3005` (AC4); jadwal sudah mulai = `3231`;
//!    - nominal dihitung ulang di bawah kunci; berbeda dari yang dikonfirmasi = `3230` tanpa efek;
//!    - "Dibatalkan pasien" (E-09), penahanan slot di sisi Ruang Sehat dilepas, dan bila ada refund: refund RF-01 dibuat
//!      otomatis di transaksi yang sama (`payment::api`, E-08; US-806 AC1) dengan kewajiban rekanan "Terbuka".
//!
//! Sistem rekanan belum diberi tahu otomatis: kontrak Partner Integration API belum punya tipe pesan pembatalan
//! (TD-750(c), ADR-014); rekanan yang belum terintegrasi ditangani manual tim Ruang Sehat (peringatan log).
//! Pembatalan konsultasi sesudah bayar (TD-1604) ada di `consultation_cancel_paid.rs` dan memakai aturan, dasar refund
//! ([`basis`] dengan [`Pb01Source::LockSnapshot`]), dan event yang sama dari berkas ini. Home visit menunggu fasenya.

use super::consultation_repo as crepo;
use super::domain::OrderStatus;
use super::error::OrderingError;
use super::foreign_order::{OrderFamily, reported_if_foreign};
use super::payment_repo as prepo;
use super::repo::{OrderStatusStore, RepoError};
use super::service::{
    Ctx, OrderView, PATIENT_ORDER_POLICY, actor, audit_value, own_order, parameter_duration,
    patient_id, repo_err,
};
use crate::modules::payment::api::{
    self as payment, LockedPriceFacts, PatientCancellationRefund, RefundError,
};
use crate::modules::platform::api::{self as platform, ParameterKey};
use audit::{
    AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef, Outcome,
    Source, SourceComponent, Subject, in_audited_tx,
};
use authz::Principal;
use foundation::{Uuid, new_id};
use sqlx::PgConnection;
use status_flow::{TransitionError, TransitionRules};
use time::OffsetDateTime;

/// Pola rute (log dan catatan penolakan; bukan URL berisi ID).
const ROUTE_CANCEL_PAID: &str = "/patient/v1/clinic-lab-registrations/{order_id}/cancel-paid";
const ROUTE_TERMS: &str = "/patient/v1/clinic-lab-registrations/{order_id}/cancellation-terms";

/// Pelaku pasien membatalkan pesanan yang sudah dibayar (PRD §3.6: "Terkonfirmasi → Dibatalkan pasien"). Sama untuk
/// pendaftaran klinik/lab dan sesi konsultasi (tabel transisi seed konsultasi `confirmed → cancelled_by_patient`).
pub(super) struct PatientCancelsPaid;

impl TransitionRules<OrderStatus> for PatientCancelsPaid {
    fn allows(&self, from: Option<OrderStatus>, to: OrderStatus) -> bool {
        matches!(
            (from, to),
            (
                Some(OrderStatus::Confirmed),
                OrderStatus::CancelledByPatient
            )
        )
    }
}

/// Pesanan yang dapat dibatalkan pasien sesudah bayar: "Terkonfirmasi" dan jadwal belum mulai (AC4: Check-in dan status
/// akhir tidak dapat; jadwal yang sudah mulai ditutup supaya hak RF-04/RF-05/RF-18 tidak hilang). Dipakai penanda
/// `can_cancel_paid` tampilan pesanan dan [`cancel_paid`] dengan aturan yang sama.
pub(super) fn patient_may_cancel_paid(
    status: OrderStatus,
    now: OffsetDateTime,
    scheduled_start_at: OffsetDateTime,
) -> bool {
    PatientCancelsPaid.allows(Some(status), OrderStatus::CancelledByPatient)
        && now < scheduled_start_at
}

/// Dasar nominal refund pesanan yang sudah dibayar.
pub(super) struct Basis {
    pub(super) funds: payment::CapturedFunds,
    pub(super) plan: Option<payment::RefundPlan>,
    eligible: bool,
    window_hours: i64,
    cutoff_at: OffsetDateTime,
}

impl Basis {
    /// Nominal yang dikembalikan ke pasien bila membatalkan sekarang (RF-01), selain itu 0 (RF-02).
    pub(super) fn refund_amount_idr(&self) -> i64 {
        match (&self.plan, self.eligible) {
            (Some(p), true) => p.amount_idr,
            _ => 0,
        }
    }
}

fn plan_error(e: payment::PlanError) -> OrderingError {
    tracing::error!(
        reason = match e {
            payment::PlanError::InconsistentLock => "inconsistent_lock",
            payment::PlanError::NotAScheduledService => "not_a_scheduled_service",
        },
        "refund_plan_refused"
    );
    OrderingError::Internal("refund_plan")
}

pub(super) fn refund_error(e: RefundError) -> OrderingError {
    match e {
        // Pesanan atau penerimaan dana ini sudah punya refund (dibuat pihak lain): bukan pembatalan yang sah (AB-36).
        RefundError::AlreadyRefunded => OrderingError::StatusConflict,
        RefundError::NoCapturedFunds => OrderingError::Internal("confirmed_without_capture"),
        RefundError::Database => OrderingError::Database,
        RefundError::Internal(what) => OrderingError::Internal(what),
    }
}

/// Sumber nilai PB-01 yang berlaku saat harga dikunci (AB-17). Keduanya gagal-tertutup tanpa angka bawaan.
#[derive(Debug, Clone, Copy)]
pub(super) enum Pb01Source {
    /// Riwayat parameter `pb_01` lingkup `scope` pada waktu harga dikunci (pendaftaran klinik/lab).
    ParameterAtLock(&'static str),
    /// Salinan `pb_01` yang ditulis bersama harga terkunci (`order_parameter_snapshot`, DD A8.8; ADR-038 butir 4):
    /// sesi konsultasi (KEPUTUSAN-2860).
    LockSnapshot,
}

/// PB-01 dari snapshot harga terkunci `lock_id`. Tidak ada atau rusak = `9003` tanpa efek.
async fn pb_01_from_snapshot(
    conn: &mut PgConnection,
    lock_id: Uuid,
) -> Result<time::Duration, OrderingError> {
    let rows = crepo::snapshot_of_lock(conn, lock_id)
        .await
        .map_err(repo_err)?;
    let row = rows
        .iter()
        .find(|r| r.param_code == "pb_01")
        .ok_or_else(|| {
            tracing::error!("pb_01_missing_in_lock_snapshot");
            OrderingError::Unavailable
        })?;
    platform::ParameterUnit::parse(&row.unit)
        .and_then(|u| parameter_duration(row.value_number, u))
        .ok_or_else(|| {
            tracing::error!(unit = row.unit.as_str(), "pb_01_snapshot_invalid");
            OrderingError::Unavailable
        })
}

/// Menghitung dasar refund pesanan `order_id` ("Terkonfirmasi") pada `now` di koneksi pemanggil.
pub(super) async fn basis(
    conn: &mut PgConnection,
    order_id: Uuid,
    pb_01: Pb01Source,
    scheduled_start_at: OffsetDateTime,
    now: OffsetDateTime,
) -> Result<Basis, OrderingError> {
    let funds = payment::captured_funds_in_tx(conn, order_id)
        .await
        .map_err(refund_error)?
        .ok_or(OrderingError::Internal("confirmed_without_capture"))?;
    let lock = prepo::lock_refund_facts(conn, order_id, funds.order_price_lock_id)
        .await
        .map_err(repo_err)?
        .ok_or(OrderingError::Internal("capture_without_price_lock"))?;
    let plan = payment::plan_patient_cancellation(LockedPriceFacts {
        service_partner_total_idr: lock.service_partner_total_idr,
        service_margin_total_idr: lock.service_margin_total_idr,
        service_price_total_idr: lock.service_price_total_idr,
        shipping_fee_idr: lock.shipping_fee_idr,
        transaction_fee_idr: lock.transaction_fee_idr,
        total_idr: lock.total_idr,
    })
    .map_err(plan_error)?;
    // PB-01 yang berlaku saat harga dikunci (AB-17). Tanpa nilai atau nilai rusak: gagal-tertutup, tanpa angka bawaan.
    let window = match pb_01 {
        Pb01Source::ParameterAtLock(scope) => {
            let key =
                ParameterKey::new("pb_01", scope).ok_or(OrderingError::Internal("pb_01_key"))?;
            let value = platform::business_parameter_at(&mut *conn, key, lock.created_at)
                .await
                .map_err(|_| OrderingError::Database)?
                .ok_or_else(|| {
                    tracing::error!("pb_01_missing_at_lock_time");
                    OrderingError::Unavailable
                })?;
            parameter_duration(value.value, value.unit).ok_or_else(|| {
                tracing::error!(unit = value.unit.as_str(), "pb_01_invalid");
                OrderingError::Unavailable
            })?
        }
        Pb01Source::LockSnapshot => pb_01_from_snapshot(conn, funds.order_price_lock_id).await?,
    };
    let cutoff_at = scheduled_start_at
        .checked_sub(window)
        .ok_or(OrderingError::Unavailable)?;
    Ok(Basis {
        funds,
        plan,
        eligible: payment::refund_eligible(now, scheduled_start_at, window),
        window_hours: window.whole_hours(),
        cutoff_at,
    })
}

/// Syarat pembatalan pesanan yang sudah dibayar untuk tampilan pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct PaidTerms {
    /// Pesanan dapat dibatalkan sekarang ([`patient_may_cancel_paid`]).
    pub(super) can_cancel: bool,
    /// Awal jadwal (UTC).
    pub(super) schedule_start_at: OffsetDateTime,
    /// Rincian refund; hanya bila `can_cancel`.
    pub(super) refund: Option<RefundTerms>,
}

/// Rincian refund bila pasien membatalkan sekarang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct RefundTerms {
    /// RF-01 (`true`) atau RF-02 (`false`).
    pub(super) eligible: bool,
    /// Nominal yang dikembalikan; 0 bila tidak ada refund.
    pub(super) amount_idr: i64,
    /// PB-01 (jam) yang berlaku saat harga dikunci.
    pub(super) window_hours: i64,
    /// Batas pembatalan berbayar-kembali = awal jadwal - PB-01.
    pub(super) cutoff_at: OffsetDateTime,
}

/// Syarat pembatalan pesanan `order_id` milik pemanggil (hanya membaca). Pesanan pasien lain atau tidak ada = `3001`.
pub(super) async fn terms(
    ctx: &Ctx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<PaidTerms, OrderingError> {
    let patient_id = patient_id(ctx, principal).await?;
    // Pesanan akun lain: `3001` identik dengan "tidak ada", percobaannya dicatat E-05 hasil gagal (TD-1782).
    let view = reported_if_foreign(
        own_order(ctx, patient_id, order_id).await,
        ctx.pool,
        principal,
        ROUTE_TERMS,
        patient_id,
        order_id,
        OrderFamily::Registration,
    )
    .await?;
    let now = ctx.clock.now();
    if !patient_may_cancel_paid(view.status, now, view.scheduled_start_at) {
        return Ok(PaidTerms {
            can_cancel: false,
            schedule_start_at: view.scheduled_start_at,
            refund: None,
        });
    }
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|_| OrderingError::Database)?;
    let b = basis(
        &mut conn,
        order_id,
        Pb01Source::ParameterAtLock(view.kind.as_str()),
        view.scheduled_start_at,
        now,
    )
    .await?;
    Ok(b.terms(view.scheduled_start_at))
}

impl Basis {
    /// Syarat pembatalan untuk tampilan pasien dari dasar refund pesanan yang dapat dibatalkan sekarang.
    pub(super) fn terms(&self, schedule_start_at: OffsetDateTime) -> PaidTerms {
        PaidTerms {
            can_cancel: true,
            schedule_start_at,
            refund: Some(RefundTerms {
                eligible: self.eligible && self.refund_amount_idr() > 0,
                amount_idr: self.refund_amount_idr(),
                window_hours: self.window_hours,
                cutoff_at: self.cutoff_at,
            }),
        }
    }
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

pub(super) fn transition_error(e: TransitionError<OrderStatus, RepoError>) -> OrderingError {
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

/// Event E-09 pembatalan pesanan yang sudah dibayar oleh pasien.
pub(super) fn cancelled_event(
    principal: &Principal,
    context: &AuditContext,
    order_id: Uuid,
    care_recipient_id: Option<Uuid>,
    partner_id: Uuid,
    version: i32,
) -> Result<AuditEvent, OrderingError> {
    let mut e = AuditEvent::new(
        EventCode::E09,
        Code::new("patient_order_cancelled_paid")
            .map_err(|_| OrderingError::Internal("audit_action"))?,
        actor(principal)?,
        ObjectRef::with_uuid(&PATIENT_ORDER_POLICY, order_id).version(version),
    )
    .tenant(partner_id)
    .outcome(Outcome::success())
    .context(context)
    .change(FieldChange::new(
        "status",
        Some(audit_value(OrderStatus::Confirmed.as_str())?),
        Some(audit_value(OrderStatus::CancelledByPatient.as_str())?),
    ));
    if let Some(cr) = care_recipient_id {
        e = e.subject(Subject::care_recipient(cr));
    }
    Ok(e)
}

/// Membatalkan pesanan `order_id` milik pemanggil yang sudah dibayar (lihat dokumentasi modul). `accepted_refund_idr`
/// = nominal yang dikonfirmasi pasien. `Ok((pesanan, true))` = baru dibatalkan; `Ok((pesanan, false))` = sudah dibatalkan
/// pasien sebelumnya (tanpa efek).
pub(super) async fn cancel_paid(
    ctx: &Ctx<'_>,
    principal: &Principal,
    order_id: Uuid,
    accepted_refund_idr: i64,
) -> Result<(OrderView, bool), OrderingError> {
    let patient_id = patient_id(ctx, principal).await?;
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
            // Pesanan pasien lain diperlakukan sama dengan pesanan yang tidak ada (KU-03). Pemilik ada di kueri kunci,
            // sehingga baris pesanan akun lain tidak pernah dikunci (TD-1940, pola TD-1309).
            let locked = prepo::lock_own_for_payment(&mut *conn, patient_id, order_id)
                .await
                .map_err(repo_err)?
                .ok_or(OrderingError::NotFound)?;
            let status = OrderStatus::parse(&locked.status)
                .ok_or(OrderingError::Internal("order_status"))?;
            match status {
                OrderStatus::CancelledByPatient => return Err(Fail::AlreadyCancelled),
                OrderStatus::Confirmed => {}
                _ => return Err(OrderingError::StatusConflict.into()),
            }
            if !patient_may_cancel_paid(status, now, locked.scheduled_start_at) {
                return Err(OrderingError::ScheduleStarted.into());
            }
            let kind = super::domain::RegistrationKind::parse(&locked.order_kind)
                .ok_or(OrderingError::Internal("order_kind"))?;
            let b = basis(
                &mut *conn,
                order_id,
                Pb01Source::ParameterAtLock(kind.as_str()),
                locked.scheduled_start_at,
                now,
            )
            .await?;
            let refund_idr = b.refund_amount_idr();
            if accepted_refund_idr != refund_idr {
                return Err(OrderingError::RefundAmountChanged.into());
            }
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
                &PatientCancelsPaid,
                OrderStatus::CancelledByPatient,
            )
            .await
            .map_err(transition_error)?;
            // Penahanan slot milik pesanan terkonfirmasi tidak pernah dihapus (TD-750(e)); dilepas saat pembatalan.
            prepo::delete_hold(&mut *conn, order_id)
                .await
                .map_err(repo_err)?;
            let mut events = vec![cancelled_event(
                &principal_c,
                &context,
                order_id,
                locked.care_recipient_id,
                locked.partner_id,
                step.version,
            )?];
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
                "patient_order_cancelled_after_payment"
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
    use time::macros::datetime;

    // trace: PRD §3.6 transisi "Terkonfirmasi → Dibatalkan pasien" (US-805), AC4 (status lain tidak dapat dibatalkan)
    #[test]
    fn only_confirmed_orders_can_be_cancelled_after_payment() {
        for from in OrderStatus::ALL {
            assert_eq!(
                PatientCancelsPaid.allows(Some(from), OrderStatus::CancelledByPatient),
                from == OrderStatus::Confirmed,
                "{from:?}"
            );
        }
        assert!(!PatientCancelsPaid.allows(None, OrderStatus::CancelledByPatient));
        for to in OrderStatus::ALL {
            if to != OrderStatus::CancelledByPatient {
                assert!(
                    !PatientCancelsPaid.allows(Some(OrderStatus::Confirmed), to),
                    "{to:?}"
                );
            }
        }
    }

    // trace: US-805 AC4, 3231 (jadwal yang sudah mulai tidak dapat dibatalkan)
    #[test]
    fn cancellation_closes_when_the_schedule_starts() {
        let start = datetime!(2027-01-10 09:00 UTC);
        assert!(patient_may_cancel_paid(
            OrderStatus::Confirmed,
            start - time::Duration::seconds(1),
            start
        ));
        assert!(!patient_may_cancel_paid(
            OrderStatus::Confirmed,
            start,
            start
        ));
        assert!(!patient_may_cancel_paid(
            OrderStatus::CheckedIn,
            start - time::Duration::days(1),
            start
        ));
        assert!(!patient_may_cancel_paid(
            OrderStatus::AwaitingPayment,
            start - time::Duration::days(1),
            start
        ));
    }
}
