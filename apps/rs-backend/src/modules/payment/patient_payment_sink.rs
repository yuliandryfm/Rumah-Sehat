//! Penerima kanal pasien job notifikasi payment gateway (US-802 slice 2: AC2, AC3, AC5, AC6; US-402 AC2). Modul kritis
//! T1 (pembayaran).
//!
//! Dipanggil [`super::notification_job::NotificationProcessor`] hanya untuk [`ConfirmedPayment`]: notifikasi ber-HMAC sah
//! yang dibenarkan cek status penyedia (status dibayar, referensi dan nominal sama). Notifikasi palsu atau tanpa cek
//! status yang cocok tidak pernah sampai ke sini.
//!
//! Satu transaksi `audit::in_audited_tx`:
//! 1. percobaan menurut referensi `PP-`; tidak dikenal = ditolak permanen (`attempt_unknown`);
//! 2. proyeksi status pesanan dikunci (`FOR UPDATE`, urutan sama dengan pembuatan percobaan);
//! 3. penerimaan yang sudah tercatat untuk percobaan ini = notifikasi berulang untuk dana yang sama (`AlreadyApplied`,
//!    tanpa efek; AC2 "dikonfirmasi satu kali saja", lapis DB satu penerimaan per percobaan);
//! 4. penilaian `domain::assess_receipt` (KEPUTUSAN-695): pesanan sudah tertangkap → `duplicate` (AC6, antrean RF-12);
//!    nominal berbeda → `amount_mismatch`, pesanan "Kedaluwarsa" oleh sistem (AC3, antrean RF-14); dana sesudah PB-07
//!    habis atau pesanan tidak lagi menunggu pembayaran → `late_unavailable` (AC5, antrean RF-13; gagal-tertutup karena
//!    pemeriksaan ulang slot ke rekanan belum dibangun); selain itu `captured`;
//! 5. `captured` → tangkapan (A12.6), percobaan `succeeded`, percobaan `pending` lain pesanan ini `cancelled`, pesanan
//!    "Terkonfirmasi" oleh sistem dan pesan "pesanan terbayar" ke rekanan di outbox integrasi (rekanan tanpa integrasi
//!    aktif: tanpa baris outbox, peringatan log, tindak lanjut manual tim RS), event E-08 dan E-09, dan pasien pemilik
//!    pesanan diberi tahu "Pembayaran berhasil dan bukti bayar" lewat email dan di dalam aplikasi (matriks EP-10, US-804
//!    AC1; `notification::api::notify_patient` di transaksi yang sama, sehingga notifikasi berulang untuk dana yang sama
//!    tidak memberi tahu dua kali).
//!
//! 6. `duplicate` (RF-12) dan `late_unavailable` (RF-13) → refund seluruh dana diterima dibuat otomatis oleh sistem di
//!    transaksi yang sama (`refund_unconfirmed`, US-806 AC1, AB-36), E-08, dan pasien diberi tahu "refund dibuat";
//!    `amount_mismatch` (RF-14) menunggu Keuangan dalam PB-16 atau pekerja refund sesudahnya.
//!
//! Jurnal belum dibangun (TD-131). Pendaftaran klinik/lab tidak melibatkan tenaga
//! kesehatan Ruang Sehat, sehingga tidak ada notifikasi tenaga kesehatan di jalur ini.
//!
//! Cabang konsultasi (ADR-038 butir 3.4, dipilih menurut `order_kind` pesanan yang dikunci): pesanan dibatalkan pasien
//! → `late_unavailable` tanpa kunci slot; pesanan "Menunggu pembayaran" atau "Kedaluwarsa" → slot sesi dikunci, **lalu**
//! jam dibaca ulang, lalu "dapat dilayani" dinilai (`ordering::api::assess_consultation_receipt_in_tx`); penerimaan
//! baru ditulis sesudah keputusan itu. `captured` → pesanan "Terkonfirmasi", slot dipesan (tepat satu baris, selain itu
//! ditolak permanen `order_corrupt`), penahanan dihapus. `amount_mismatch` atau `late_unavailable` saat masih menunggu
//! → "Kedaluwarsa" (`amount_mismatch`, `slot_unavailable`, `health_worker_unavailable`) dan penahanan dihapus (3.5).
//! `captured` juga memberi tahu tenaga kesehatan sesi lewat `notification::api::notify_practitioner` di transaksi yang
//! sama (US-304 AC2, ADR-038 butir 11): "sesi baru", atau "sesi sudah dimulai, pasien menunggu" bila dikonfirmasi pada
//! atau sesudah jam mulai (`[USER]` KEPUTUSAN-2026). Pemberitahuan pasien atas kedaluwarsa karena tidak dapat dilayani
//! belum ada (TD-1302).

use super::domain::ReceiptOutcome;
use super::domain::{AttemptRules, AttemptStatus, Lateness, ReceiptFacts, assess_receipt};
use super::notification_job::{
    ConfirmedPayment, PaymentConfirmationSink, SinkFuture, SinkOutcome, SinkUnavailable,
};
use super::patient_payment::{ATTEMPT_POLICY, attempt_event, code_value};
use super::patient_payment_repo::{
    self as repo, AttemptStatusStore, CAPTURE_ORDER_UNIQUE, NewReceipt, RECEIPT_ATTEMPT_UNIQUE,
    RECEIPT_NOTIFICATION_UNIQUE,
};
use super::refund::RefundError;
use super::refund_unconfirmed::{ReceiptRefund, refund_receipt_in_tx};
use crate::modules::notification::api::{
    NotificationEvent, PractitionerNotificationEvent, PractitionerNotifyError, notify_patient,
    notify_practitioner,
};
use crate::modules::ordering::api::{
    self as ordering, ConsultationServiceability, LockedConsultation, LockedRegistration,
    SystemTransitionError,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, ObjectRef,
    Outcome, Source, SourceComponent, in_audited_tx,
};
use foundation::{Clock, CorrelationId, FixedClock, Idr, Uuid, new_id};
use sqlx::PgPool;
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

fn db(e: &sqlx::Error) -> Fail {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some(RECEIPT_ATTEMPT_UNIQUE | RECEIPT_NOTIFICATION_UNIQUE | CAPTURE_ORDER_UNIQUE) => {
            Fail::AlreadyApplied
        }
        _ => Fail::Unavailable,
    }
}

fn dbe(e: sqlx::Error) -> Fail {
    db(&e)
}

fn order_error(e: SystemTransitionError) -> Fail {
    match e {
        SystemTransitionError::Unavailable => Fail::Unavailable,
        SystemTransitionError::NotAllowed => Fail::Refused("order_not_payable"),
        SystemTransitionError::Corrupt => Fail::Refused("order_corrupt"),
    }
}

fn audit_fail<T>(_: T) -> Fail {
    Fail::Refused("audit_event")
}

/// Penerima kanal pasien.
pub struct PatientPaymentSink {
    pool: PgPool,
    clock: Arc<dyn Clock>,
}

impl fmt::Debug for PatientPaymentSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientPaymentSink").finish_non_exhaustive()
    }
}

/// Pesanan yang dikunci penerima, menurut jenisnya.
enum LockedOrder {
    Registration(LockedRegistration),
    Consultation(LockedConsultation),
}

impl LockedOrder {
    fn awaiting_payment(&self) -> bool {
        match self {
            Self::Registration(l) => l.awaiting_payment,
            Self::Consultation(l) => l.awaiting_payment,
        }
    }

    fn partner_id(&self) -> Uuid {
        match self {
            Self::Registration(l) => l.partner_id,
            Self::Consultation(l) => l.partner_id,
        }
    }
}

/// Hasil satu penerapan untuk log.
struct Applied {
    order_id: Uuid,
    outcome: ReceiptOutcome,
}

impl PatientPaymentSink {
    /// Penerima dengan pool `rs_app` dan jam server.
    pub fn new(pool: PgPool, clock: Arc<dyn Clock>) -> Self {
        Self { pool, clock }
    }

    #[allow(clippy::too_many_lines)] // satu transaksi penerimaan yang dibaca berurutan (lihat dokumentasi modul)
    async fn apply(&self, payment: &ConfirmedPayment) -> Result<SinkOutcome, SinkUnavailable> {
        let reference = payment.payment_ref().as_str().to_owned();
        let notification_id = payment.notification_id();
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
                    .map_err(dbe)?
                    .ok_or(Fail::Refused("attempt_unknown"))?;
                let order_id = first.patient_order_id;
                let locked = match ordering::lock_registration_in_tx(&mut *conn, order_id)
                    .await
                    .map_err(|_| Fail::Unavailable)?
                {
                    Some(l) => LockedOrder::Registration(l),
                    None => LockedOrder::Consultation(
                        ordering::lock_consultation_receipt_in_tx(&mut *conn, order_id)
                            .await
                            .map_err(order_error)?
                            .ok_or(Fail::Refused("order_missing"))?,
                    ),
                };
                // Dibaca ulang sesudah kunci pesanan: status percobaan terkini.
                let attempt = repo::attempt_by_ref(&mut *conn, &reference)
                    .await
                    .map_err(dbe)?
                    .ok_or(Fail::Refused("attempt_unknown"))?;
                if repo::receipt_for_attempt(&mut *conn, attempt.id)
                    .await
                    .map_err(dbe)?
                    .is_some()
                {
                    return Err(Fail::AlreadyApplied);
                }
                let captured = repo::order_captured(&mut *conn, order_id)
                    .await
                    .map_err(dbe)?;
                let mut now = now;
                let mut unavailable: Option<&'static str> = None;
                let on_time = match &locked {
                    LockedOrder::Registration(l) => {
                        l.awaiting_payment && l.hold_expires_at.is_some_and(|h| now < h)
                    }
                    // ADR-038 butir 3.4 langkah 2-5: "dapat dilayani" hanya dinilai bila dana belum tertangkap, nominal
                    // sama, dan pesanan menunggu atau sudah kedaluwarsa (dibatalkan pasien = late_unavailable tanpa
                    // kunci slot). Jam dibaca ulang sesudah kunci pesanan dan slot.
                    LockedOrder::Consultation(l) => {
                        now = clock.now();
                        if captured
                            || attempt.amount_idr != received.get()
                            || l.cancelled_by_patient
                            || !(l.awaiting_payment || l.status == "expired")
                        {
                            false
                        } else {
                            let (verdict, at) = ordering::assess_consultation_receipt_in_tx(
                                &mut *conn,
                                order_id,
                                l.partner_id,
                                attempt.order_price_lock_id,
                                clock.as_ref(),
                            )
                            .await
                            .map_err(order_error)?;
                            now = at;
                            unavailable = verdict.expiry_reason();
                            verdict == ConsultationServiceability::Serviceable
                        }
                    }
                };
                let outcome = assess_receipt(ReceiptFacts {
                    expected: Idr::new(attempt.amount_idr),
                    received,
                    order_already_captured: captured,
                    lateness: if on_time {
                        Lateness::OnTime
                    } else {
                        Lateness::LateUnavailable
                    },
                })
                .map_err(|_| Fail::Refused("receipt_amount_invalid"))?;
                let receipt_id = new_id();
                repo::insert_receipt(
                    &mut *conn,
                    &NewReceipt {
                        id: receipt_id,
                        attempt_id: attempt.id,
                        order_id,
                        notification_id,
                        transaction_ref: transaction_ref.as_deref(),
                        amount_idr: received.get(),
                        received_at: now,
                        outcome: outcome.as_str(),
                    },
                )
                .await
                .map_err(dbe)?;
                let actor = Actor::system();
                let mut events: Vec<AuditEvent> = Vec::new();
                if outcome != ReceiptOutcome::Captured {
                    events.push(
                        AuditEvent::new(
                            EventCode::E08,
                            Code::new("payment_receipt_recorded").map_err(audit_fail)?,
                            actor,
                            ObjectRef::with_uuid(&ATTEMPT_POLICY, attempt.id),
                        )
                        .outcome(Outcome::success())
                        .context(&context)
                        .change(FieldChange::new(
                            "outcome",
                            None,
                            Some(code_value(outcome.as_str()).map_err(audit_fail)?),
                        )),
                    );
                    // US-802 AC3: nominal berbeda tidak pernah mengonfirmasi; pesanan yang masih menunggu menjadi
                    // "Kedaluwarsa" (antrean Keuangan RF-14). Konsultasi yang tidak dapat dilayani dan masih menunggu
                    // juga "Kedaluwarsa" supaya tidak dibayar dua kali (ADR-038 butir 3.4 langkah 7, antrean RF-13).
                    let reason = match outcome {
                        ReceiptOutcome::AmountMismatch => Some("amount_mismatch"),
                        ReceiptOutcome::LateUnavailable => unavailable,
                        _ => None,
                    };
                    if let Some(reason) = reason
                        && locked.awaiting_payment()
                    {
                        match &locked {
                            LockedOrder::Registration(_) if reason == "amount_mismatch" => {
                                events.push(
                                    ordering::expire_unpaid_in_tx(
                                        &mut *conn,
                                        order_id,
                                        reason,
                                        correlation_id,
                                        &context,
                                        now,
                                    )
                                    .await
                                    .map_err(order_error)?,
                                );
                            }
                            LockedOrder::Registration(_) => {}
                            LockedOrder::Consultation(_) => {
                                let (event, _) = ordering::expire_unpaid_consultation_in_tx(
                                    &mut *conn,
                                    order_id,
                                    reason,
                                    correlation_id,
                                    &context,
                                    now,
                                )
                                .await
                                .map_err(order_error)?;
                                events.push(event);
                            }
                        }
                    }
                    // US-806 AC1, US-802 AC5/AC6: RF-12 dan RF-13 dibuat otomatis di transaksi yang sama (notifikasi
                    // berulang = AlreadyApplied di atas, tanpa refund kedua). RF-14 menunggu Keuangan dalam PB-16.
                    if matches!(
                        outcome,
                        ReceiptOutcome::Duplicate | ReceiptOutcome::LateUnavailable
                    ) {
                        match refund_receipt_in_tx(
                            &mut *conn,
                            receipt_id,
                            locked.partner_id(),
                            None,
                            Actor::system(),
                            correlation_id,
                            &context,
                            now,
                        )
                        .await
                        {
                            Ok(ReceiptRefund::Created(created)) => events.extend(created.events),
                            // Penerimaan baru di transaksi ini tidak mungkin sudah punya refund: data rusak.
                            Ok(ReceiptRefund::Exists) => {
                                return Err(Fail::Refused("refund_exists"));
                            }
                            Err(RefundError::Database) => return Err(Fail::Unavailable),
                            Err(_) => return Err(Fail::Refused("refund_failed")),
                        }
                    }
                    return Ok((Applied { order_id, outcome }, events));
                }
                repo::insert_capture(
                    &mut *conn,
                    receipt_id,
                    attempt.id,
                    order_id,
                    attempt.amount_idr,
                )
                .await
                .map_err(dbe)?;
                let mut store = AttemptStatusStore {
                    conn: &mut *conn,
                    attempt_id: attempt.id,
                    order_id,
                    actor_account_id: None,
                    reason_code: None,
                    correlation_id,
                };
                let step =
                    status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Succeeded)
                        .await
                        .map_err(|_| Fail::Unavailable)?;
                events.push(
                    attempt_event(
                        actor.clone(),
                        &context,
                        None,
                        attempt.id,
                        step.version,
                        step.from,
                        AttemptStatus::Succeeded,
                        None,
                    )
                    .map_err(audit_fail)?,
                );
                // Dana masuk untuk percobaan lain (mis. instruksi lama yang tidak dapat dibatalkan di penyedia): percobaan
                // pending pesanan ini ditutup supaya tidak dibayar lagi.
                if let Some(open) = repo::pending_attempt(&mut *conn, order_id)
                    .await
                    .map_err(dbe)?
                    .filter(|o| o.id != attempt.id)
                {
                    let mut store = AttemptStatusStore {
                        conn: &mut *conn,
                        attempt_id: open.id,
                        order_id,
                        actor_account_id: None,
                        reason_code: Some("order_paid"),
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
                            None,
                            open.id,
                            step.version,
                            step.from,
                            AttemptStatus::Cancelled,
                            Some("order_paid"),
                        )
                        .map_err(audit_fail)?,
                    );
                }
                let paid = match &locked {
                    LockedOrder::Registration(_) => ordering::confirm_paid_in_tx(
                        &mut *conn,
                        order_id,
                        correlation_id,
                        &context,
                        now,
                    )
                    .await
                    .map_err(order_error)?,
                    LockedOrder::Consultation(_) => ordering::confirm_consultation_paid_in_tx(
                        &mut *conn,
                        order_id,
                        correlation_id,
                        &context,
                        now,
                    )
                    .await
                    .map_err(order_error)?,
                };
                events.push(paid.event);
                // Pemilik pesanan tanpa akun (dihapus/dianonimkan): tidak ada penerima, pesanan tetap terkonfirmasi.
                if let Some(account_id) = paid.patient_account_id {
                    notify_patient(
                        &mut *conn,
                        NotificationEvent::PaymentSucceeded,
                        account_id,
                        order_id,
                        &FixedClock::new(now),
                    )
                    .await
                    .map_err(|_| Fail::Unavailable)?;
                }
                // US-304 AC2: tenaga kesehatan sesi konsultasi diberi tahu di transaksi yang sama (ADR-038 butir 11),
                // sehingga notifikasi berulang untuk dana yang sama (AlreadyApplied) tidak memberi tahu dua kali.
                if let Some(notice) = paid.practitioner {
                    let event = if notice.session_started {
                        PractitionerNotificationEvent::ConsultationBookedStarted
                    } else {
                        PractitionerNotificationEvent::ConsultationBooked
                    };
                    notify_practitioner(
                        &mut *conn,
                        event,
                        notice.account_id,
                        order_id,
                        &FixedClock::new(now),
                    )
                    .await
                    .map_err(|e| match e {
                        // health_worker.account_id menunjuk akun bukan tenaga kesehatan = data rusak.
                        PractitionerNotifyError::NotPractitioner => Fail::Refused("order_corrupt"),
                        _ => Fail::Unavailable,
                    })?;
                }
                Ok((Applied { order_id, outcome }, events))
            })
        })
        .await;
        match result {
            Ok(a) => {
                if a.outcome == ReceiptOutcome::Captured {
                    tracing::info!(
                        patient_order_id = %a.order_id,
                        notification_id = notification_id.map(tracing::field::display),
                        "patient_order_paid_by_gateway"
                    );
                } else {
                    // Antrean Keuangan (US-802 AC3, AC5, AC6): tanpa nominal dan referensi.
                    tracing::warn!(
                        patient_order_id = %a.order_id,
                        notification_id = notification_id.map(tracing::field::display),
                        outcome = a.outcome.as_str(),
                        "patient_payment_receipt_needs_finance"
                    );
                }
                Ok(SinkOutcome::Applied)
            }
            Err(AuditedTxError::Work(Fail::AlreadyApplied)) => Ok(SinkOutcome::AlreadyApplied),
            Err(AuditedTxError::Work(Fail::Refused(code))) => {
                tracing::error!(
                    notification_id = notification_id.map(tracing::field::display),
                    reason = code,
                    "patient_payment_refused"
                );
                Ok(SinkOutcome::Refused(code))
            }
            Err(
                AuditedTxError::Work(Fail::Unavailable)
                | AuditedTxError::Database { .. }
                | AuditedTxError::Audit(_),
            ) => Err(SinkUnavailable),
        }
    }
}

impl PaymentConfirmationSink for PatientPaymentSink {
    fn confirm<'a>(&'a self, payment: &'a ConfirmedPayment) -> SinkFuture<'a> {
        Box::pin(self.apply(payment))
    }
}
