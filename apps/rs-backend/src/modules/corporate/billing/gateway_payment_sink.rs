//! Penerima kanal korporat job notifikasi payment gateway (CR-057 Paket 3; US-1922 AC1, AC2, AC4, AC5; ADR-036 butir 6,
//! 7). Modul kritis T1 (pembayaran).
//!
//! Dipanggil `payment::NotificationProcessor` hanya untuk [`ConfirmedPayment`]: notifikasi ber-HMAC sah yang dibenarkan
//! cek status DOKU (status dibayar, referensi dan nominal sama). Notifikasi palsu atau tanpa cek status yang cocok tidak
//! pernah sampai ke sini (TD-127 G1: tanpa konstruktor publik). Rekonsiliasi harian (US-1924 AC2, `reconciliation.rs`)
//! memakai jalur yang sama lewat `CorporatePaymentSink::apply_detailed` untuk dana yang ditemukan cek status tanpa
//! notifikasi: penerimaan bersumber `status_check` tanpa notifikasi, idempoten per percobaan seperti notifikasi ganda.
//!
//! Satu transaksi `audit::in_audited_tx`:
//! 1. percobaan menurut referensi `KP-`; tidak dikenal = ditolak permanen (`attempt_unknown`);
//! 2. proyeksi invoice lalu pesanan dikunci (`FOR UPDATE`, urutan sama dengan pembuatan percobaan, pembatalan, dan
//!    pelunasan manual);
//! 3. penerimaan yang sudah tercatat untuk percobaan ini = notifikasi ganda untuk dana yang sama (`AlreadyApplied`, tanpa
//!    efek; lapis DB satu penerimaan per percobaan);
//! 4. penilaian [`assess`]: hanya dana bernominal persis untuk invoice Terbit dengan pesanan Menunggu pembayaran yang
//!    melunasi (dana untuk percobaan `failed` tidak pernah melunasi: tanpa halaman pembayaran); dana kedua, nominal
//!    berbeda, atau sesudah pembatalan dicatat sebagai penerimaan untuk antrean Keuangan tanpa mengubah status invoice
//!    dan pesanan (US-1922 AC4; US-1925). Dana untuk instruksi yang diganti HR (`cancelled` alasan `method_switched`)
//!    dinilai sama dengan instruksi aktif: melunasi invoice yang belum dibayar (owner 2026-12-18 jawaban B, TD-756(d));
//!    bila invoice sudah Lunas lewat instruksi lain, dana itu `duplicate_after_capture` untuk Keuangan;
//! 5. tangkapan → percobaan `captured`, percobaan aktif lain invoice ini (instruksi pengganti) `cancelled` alasan
//!    `invoice_paid` (pelaku sistem) supaya tidak dibayar lagi, invoice Lunas (pelaku sistem), pesanan "Lunas, menunggu
//!    jadwal" (pelaku sistem),
//!    pesan "pesanan terbayar" untuk klinik pelaksana di outbox integrasi (US-1911 AC4, ADR-014 butir 2; klinik tanpa
//!    integrasi aktif = tanpa baris outbox dan peringatan log, lihat `order::partner_message`), email
//!    `corporate_invoice_paid` ke HR aktif, event E-08 dan E-09 bertenant.
//!
//! Jurnal pelunasan belum diposting (gerbang TD-131 dan akun TD-130; usulan TD baru).

use super::domain::InvoiceStatus;
use super::gateway_payment::{ATTEMPT_POLICY, attempt_event, code_value};
use super::gateway_payment_domain::{
    Assessment, AttemptRules, AttemptStatus, ReceiptFacts, assess,
};
use super::gateway_payment_repo::{
    self as repo, AttemptActor, AttemptStatusStore, CAPTURE_INVOICE_UNIQUE, NewReceipt,
    RECEIPT_ATTEMPT_UNIQUE,
};
use super::payment_repo::{is_lock_conflict, lock_conflict_code};
use super::repo::InvoiceActor;
use super::service::{self as invoice_service, INVOICE_POLICY, InvoiceTransitionError};
use crate::modules::corporate::order::ORDER_POLICY;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::modules::corporate::order::partner_message::{
    PaidMessage, PaidMessageError, enqueue_order_paid,
};
use crate::modules::corporate::order::repo::OrderActor;
use crate::modules::corporate::order::service::{self as order_service, OrderTransitionError};
use crate::modules::notification::api::{CorporateNotificationEvent, enqueue_corporate};
use crate::modules::payment::api::{
    ConfirmedPayment, PaymentConfirmationSink, SinkFuture, SinkOutcome, SinkUnavailable,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, in_audited_tx,
};
use foundation::{Clock, CorrelationId, Idr, Uuid, new_id};
use sqlx::{Connection, PgPool};
use std::fmt;
use std::sync::Arc;

/// Kegagalan di dalam transaksi penerima.
enum Fail {
    /// Sementara (database, konflik kunci): job mencoba lagi.
    Unavailable,
    /// Permanen dengan kode tetap.
    Refused(&'static str),
    /// Penerimaan untuk dana ini sudah tercatat.
    AlreadyApplied,
}

fn db(e: sqlx::Error) -> Fail {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some(RECEIPT_ATTEMPT_UNIQUE | CAPTURE_INVOICE_UNIQUE) => Fail::AlreadyApplied,
        _ if is_lock_conflict(&e) => Fail::Unavailable,
        _ => Fail::Unavailable,
    }
}

fn invoice_error(e: InvoiceTransitionError) -> Fail {
    match e {
        InvoiceTransitionError::Contended | InvoiceTransitionError::Storage => Fail::Unavailable,
        InvoiceTransitionError::NotAllowed => Fail::Refused("invoice_not_payable"),
        InvoiceTransitionError::InvoiceNotFound => Fail::Refused("invoice_missing"),
        InvoiceTransitionError::ActorNotAllowed => Fail::Refused("invoice_actor_not_allowed"),
        InvoiceTransitionError::ProjectionMismatch => {
            observability::security::status_projection_mismatch("b2b_invoice", Uuid::nil());
            Fail::Refused("status_projection_mismatch")
        }
    }
}

fn order_error(e: OrderTransitionError) -> Fail {
    match e {
        OrderTransitionError::Contended | OrderTransitionError::Storage => Fail::Unavailable,
        OrderTransitionError::NotAllowed => Fail::Refused("order_not_payable"),
        OrderTransitionError::OrderNotFound => Fail::Refused("order_missing"),
        OrderTransitionError::ActorNotAllowed => Fail::Refused("order_actor_not_allowed"),
        OrderTransitionError::ProjectionMismatch => Fail::Refused("status_projection_mismatch"),
    }
}

fn audit_code(v: &str) -> Result<Code, Fail> {
    Code::new(v).map_err(|_| Fail::Refused("audit_action"))
}

/// Penerima kanal korporat.
pub struct CorporatePaymentSink {
    pool: PgPool,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for CorporatePaymentSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporatePaymentSink")
            .finish_non_exhaustive()
    }
}

impl CorporatePaymentSink {
    /// Penerima dengan pool `rs_app` dan jam server.
    pub fn new(pool: PgPool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    async fn apply(&self, payment: &ConfirmedPayment) -> Result<SinkOutcome, SinkUnavailable> {
        Ok(match self.apply_detailed(payment).await? {
            Applied::Recorded(_) => SinkOutcome::Applied,
            Applied::Duplicate => SinkOutcome::AlreadyApplied,
            Applied::Refused(code) => SinkOutcome::Refused(code),
        })
    }

    /// Seperti [`PaymentConfirmationSink::confirm`], dengan penilaian dana yang tercatat (rekonsiliasi US-1924 AC2
    /// memakainya untuk membedakan pelunasan dari penerimaan untuk antrean Keuangan).
    pub(super) async fn apply_detailed(
        &self,
        payment: &ConfirmedPayment,
    ) -> Result<Applied, SinkUnavailable> {
        let reference = payment.payment_ref().as_str().to_owned();
        let notification_id = payment.notification_id();
        // US-1924 AC2: dana yang ditemukan cek status rekonsiliasi tanpa notifikasi.
        let source = if notification_id.is_some() {
            SOURCE_NOTIFICATION
        } else {
            SOURCE_STATUS_CHECK
        };
        let received = payment.amount();
        let transaction_ref = payment.transaction_ref().map(str::to_owned);
        let now = self.clock.now();
        let clock = Arc::clone(&self.clock);
        let correlation_id = CorrelationId::new();
        let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
        let result = in_audited_tx(&self.pool, self.clock.as_ref(), move |conn| {
            Box::pin(async move {
                let first = repo::attempt_by_ref(&mut *conn, &reference)
                    .await
                    .map_err(db)?
                    .ok_or(Fail::Refused("attempt_unknown"))?;
                let (invoice_id, client_id) = (first.b2b_invoice_id, first.corporate_client_id);
                let inv = repo::lock_payable_invoice(&mut *conn, client_id, invoice_id)
                    .await
                    .map_err(db)?
                    .ok_or(Fail::Refused("invoice_missing"))?;
                // Dibaca ulang sesudah kunci invoice: status percobaan terkini.
                let attempt = repo::attempt_by_ref(&mut *conn, &reference)
                    .await
                    .map_err(db)?
                    .ok_or(Fail::Refused("attempt_unknown"))?;
                if repo::receipt_for_attempt(&mut *conn, attempt.id)
                    .await
                    .map_err(db)?
                    .is_some()
                {
                    return Err(Fail::AlreadyApplied);
                }
                let attempt_status = AttemptStatus::parse(&attempt.status)
                    .ok_or(Fail::Refused("attempt_corrupt"))?;
                let invoice_status =
                    InvoiceStatus::parse(&inv.status).ok_or(Fail::Refused("invoice_corrupt"))?;
                let order_status = CorporateOrderStatus::parse(&inv.order_status)
                    .ok_or(Fail::Refused("order_corrupt"))?;
                let mut assessment = assess(ReceiptFacts {
                    expected: Idr::new(attempt.amount_idr),
                    received,
                    invoice_captured: inv.captured,
                    invoice_issued: invoice_status == InvoiceStatus::Issued && !inv.replaced,
                    order_awaiting_payment: order_status == CorporateOrderStatus::AwaitingPayment,
                    // Dibaca di bawah kunci invoice; alokasi baru dan keputusan alokasi mengunci invoice yang sama.
                    manual_allocation: inv.manual_allocation,
                });
                // Percobaan yang ditolak DOKU tidak punya halaman pembayaran: dana untuknya tidak melunasi otomatis,
                // tetapi dicatat untuk antrean Keuangan (US-1922 AC4, US-1925). Percobaan yang diganti HR (`cancelled`)
                // tidak dikecualikan: dananya melunasi invoice yang belum dibayar (owner 2026-12-18 jawaban B). Satu
                // tangkapan per invoice di bawah kunci invoice: dari dua instruksi yang sama-sama dibayar, yang diproses
                // lebih dulu melunasi dan yang lain `duplicate_after_capture`.
                if assessment == Assessment::Capturable && attempt_status == AttemptStatus::Failed {
                    assessment = Assessment::AfterCancellation;
                }
                let receipt_id = new_id();
                repo::insert_receipt(
                    &mut *conn,
                    &NewReceipt {
                        id: receipt_id,
                        attempt_id: attempt.id,
                        invoice_id,
                        client_id,
                        notification_id,
                        confirmation_source: source,
                        transaction_ref: transaction_ref.as_deref(),
                        amount_idr: received.get(),
                        confirmed_at: now,
                        assessment: assessment.as_str(),
                    },
                )
                .await
                .map_err(db)?;
                let actor = Actor::system();
                let mut events: Vec<AuditEvent> = Vec::new();
                // US-1924 AC2: jejak audit membedakan dana yang ditemukan cek status rekonsiliasi tanpa notifikasi.
                let source_change = FieldChange::new(
                    "confirmation_source",
                    None,
                    Some(code_value(source).map_err(|_| Fail::Refused("audit_value"))?),
                );
                if assessment != Assessment::Capturable {
                    events.push(
                        AuditEvent::new(
                            EventCode::E08,
                            audit_code("b2b_payment_receipt_recorded")?,
                            actor,
                            ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt.id),
                        )
                        .tenant(client_id)
                        .outcome(Outcome::success())
                        .context(&context)
                        .change(FieldChange::new(
                            "assessment",
                            None,
                            Some(
                                code_value(assessment.as_str())
                                    .map_err(|_| Fail::Refused("audit_value"))?,
                            ),
                        ))
                        .change(source_change),
                    );
                    return Ok(((assessment, invoice_id, None), events));
                }
                let mut superseded = None;
                repo::insert_capture(
                    &mut *conn,
                    receipt_id,
                    attempt.id,
                    invoice_id,
                    client_id,
                    attempt.invoice_amount_idr,
                )
                .await
                .map_err(db)?;
                let mut store = AttemptStatusStore {
                    conn: &mut *conn,
                    attempt_id: attempt.id,
                    invoice_id,
                    client_id,
                    actor: AttemptActor::System,
                    reason_code: None,
                    correlation_id,
                };
                let step =
                    status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Captured)
                        .await
                        .map_err(|_| Fail::Unavailable)?;
                events.push(
                    attempt_event(
                        actor.clone(),
                        &context,
                        client_id,
                        attempt.id,
                        step.version,
                        step.from,
                        AttemptStatus::Captured,
                        None,
                    )
                    .map_err(|_| Fail::Refused("audit_event"))?
                    .change(source_change),
                );
                // Dana masuk lewat instruksi lain (instruksi lama yang diganti HR, atau yang kedaluwarsa): instruksi aktif
                // invoice ini ditutup supaya tidak dibayar lagi (pola `order_paid` penerima kanal pasien). Proyeksinya
                // dikunci sesudah invoice, urutan yang sama dengan pembuatan percobaan dan ganti metode.
                if let Some(open) = repo::open_attempt(&mut *conn, invoice_id)
                    .await
                    .map_err(db)?
                    .filter(|o| o.id != attempt.id)
                {
                    let mut store = AttemptStatusStore {
                        conn: &mut *conn,
                        attempt_id: open.id,
                        invoice_id,
                        client_id,
                        actor: AttemptActor::System,
                        reason_code: Some(REASON_INVOICE_PAID),
                        correlation_id,
                    };
                    let step = status_flow::transition(
                        &mut store,
                        &AttemptRules,
                        AttemptStatus::Cancelled,
                    )
                    .await
                    .map_err(|_| Fail::Unavailable)?;
                    events.push(
                        attempt_event(
                            actor.clone(),
                            &context,
                            client_id,
                            open.id,
                            step.version,
                            step.from,
                            AttemptStatus::Cancelled,
                            Some(REASON_INVOICE_PAID),
                        )
                        .map_err(|_| Fail::Refused("audit_event"))?,
                    );
                    superseded = Some(open.id);
                }
                let mut sp = conn.begin().await.map_err(db)?;
                let inv_step = invoice_service::transition(
                    &mut sp,
                    invoice_id,
                    client_id,
                    InvoiceStatus::Paid,
                    InvoiceActor::System,
                    None,
                    correlation_id,
                )
                .await
                .map_err(invoice_error)?;
                if inv_step.version != inv.version + 1 {
                    return Err(Fail::Unavailable);
                }
                let ord_step = order_service::transition(
                    &mut sp,
                    inv.corporate_order_id,
                    client_id,
                    CorporateOrderStatus::PaidAwaitingSchedule,
                    OrderActor::System,
                    None,
                    correlation_id,
                )
                .await
                .map_err(order_error)?;
                sp.commit().await.map_err(db)?;
                let value = |v: &str| code_value(v).map_err(|_| Fail::Refused("audit_value"));
                events.push(
                    AuditEvent::new(
                        EventCode::E08,
                        audit_code("b2b_invoice_paid")?,
                        actor.clone(),
                        ObjectRef::with_uuid(&INVOICE_POLICY, invoice_id).version(inv_step.version),
                    )
                    .tenant(client_id)
                    .outcome(Outcome::success())
                    .context(&context)
                    .change(FieldChange::new(
                        "status",
                        Some(value(InvoiceStatus::Issued.as_str())?),
                        Some(value(InvoiceStatus::Paid.as_str())?),
                    )),
                );
                events.push(
                    AuditEvent::new(
                        EventCode::E09,
                        audit_code("corporate_order_paid")?,
                        actor,
                        ObjectRef::with_uuid(&ORDER_POLICY, inv.corporate_order_id)
                            .version(ord_step.version),
                    )
                    .tenant(client_id)
                    .outcome(Outcome::success())
                    .context(&context)
                    .change(FieldChange::new(
                        "status",
                        Some(value(CorporateOrderStatus::AwaitingPayment.as_str())?),
                        Some(value(CorporateOrderStatus::PaidAwaitingSchedule.as_str())?),
                    )),
                );
                // US-1911 AC4: "pesanan terbayar" ke klinik pelaksana di transaksi pelunasan yang sama.
                let partner_message = enqueue_order_paid(
                    &mut *conn,
                    client_id,
                    inv.corporate_order_id,
                    correlation_id,
                    now,
                )
                .await
                .map_err(|e| match e {
                    PaidMessageError::Unavailable => Fail::Unavailable,
                    PaidMessageError::Invalid => Fail::Refused("partner_message_invalid"),
                })?;
                if partner_message == PaidMessage::PartnerNotIntegrated {
                    tracing::warn!(
                        corporate_order_id = %inv.corporate_order_id,
                        "corporate_order_paid_partner_not_integrated"
                    );
                }
                let report = enqueue_corporate(
                    &mut *conn,
                    CorporateNotificationEvent::InvoicePaid,
                    client_id,
                    invoice_id,
                    clock.as_ref(),
                )
                .await
                .map_err(|_| Fail::Unavailable)?;
                if report.enqueued == 0 {
                    tracing::warn!(
                        b2b_invoice_id = %invoice_id,
                        corporate_client_id = %client_id,
                        "corporate_invoice_paid_without_email_recipients"
                    );
                }
                Ok(((assessment, invoice_id, superseded), events))
            })
        })
        .await;
        match result {
            Ok((assessment, invoice_id, superseded)) => {
                if assessment == Assessment::Capturable {
                    tracing::info!(
                        b2b_invoice_id = %invoice_id,
                        superseded_b2b_payment_attempt_id = superseded.map(tracing::field::display),
                        notification_id = notification_id.map(tracing::field::display),
                        confirmation_source = source,
                        "corporate_invoice_paid_by_gateway"
                    );
                } else {
                    // Antrean Keuangan (US-1922 AC4, US-1925): tanpa nominal dan referensi.
                    tracing::warn!(
                        b2b_invoice_id = %invoice_id,
                        notification_id = notification_id.map(tracing::field::display),
                        confirmation_source = source,
                        assessment = assessment.as_str(),
                        "corporate_payment_receipt_needs_finance"
                    );
                }
                Ok(Applied::Recorded(assessment))
            }
            Err(AuditedTxError::Work(Fail::AlreadyApplied)) => Ok(Applied::Duplicate),
            Err(AuditedTxError::Work(Fail::Refused(code))) => {
                tracing::error!(
                    notification_id = notification_id.map(tracing::field::display),
                    reason = code,
                    "corporate_payment_refused"
                );
                Ok(Applied::Refused(code))
            }
            Err(AuditedTxError::Work(Fail::Unavailable)) => Err(SinkUnavailable),
            Err(AuditedTxError::Database { sqlstate }) => {
                if lock_conflict_code(sqlstate.as_deref()) {
                    tracing::info!(
                        notification_id = notification_id.map(tracing::field::display),
                        "corporate_payment_lock_conflict"
                    );
                }
                Err(SinkUnavailable)
            }
            Err(AuditedTxError::Audit(_)) => Err(SinkUnavailable),
        }
    }
}

/// Alasan penutupan instruksi aktif lain saat invoice dilunasi (`ck_b2b_pay_attempt_status_event_cancelled`, pelaku
/// sistem).
const REASON_INVOICE_PAID: &str = "invoice_paid";

/// Sumber konfirmasi penerimaan (`b2b_payment_receipt.confirmation_source`, CHECK
/// `ck_b2b_pay_receipt_confirmation_source`).
const SOURCE_NOTIFICATION: &str = "notification";
const SOURCE_STATUS_CHECK: &str = "status_check";

/// Hasil penerima dengan penilaian dana.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Applied {
    /// Penerimaan baru tercatat; [`Assessment::Capturable`] = invoice Lunas.
    Recorded(Assessment),
    /// Penerimaan untuk percobaan ini sudah ada (notifikasi atau rekonsiliasi lain lebih dulu).
    Duplicate,
    /// Ditolak permanen (kode tetap).
    Refused(&'static str),
}

impl PaymentConfirmationSink for CorporatePaymentSink {
    fn confirm<'a>(&'a self, payment: &'a ConfirmedPayment) -> SinkFuture<'a> {
        Box::pin(self.apply(payment))
    }
}
