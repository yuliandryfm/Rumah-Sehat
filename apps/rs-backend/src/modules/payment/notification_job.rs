//! Job pemroses notifikasi payment gateway (CR-057 Paket 2C; ADR-015 butir 5, ADR-033 butir 7 dan 10, ADR-036
//! butir 7; TD-127).
//!
//! Rute notifikasi hanya menyimpan log notifikasi; untuk notifikasi pembayaran berhasil, job jenis [`JOB_TYPE`]
//! diantrekan di transaksi yang sama (deduplikasi per ID notifikasi) dan dijadwalkan 60 detik sesudah diterima,
//! karena DOKU meminta cek status paling cepat 60 detik sesudah pembayaran selesai `[SRC-1129]`.
//!
//! Urutan per notifikasi:
//! 1. baca notifikasi; hanya `payment_succeeded` yang dinilai ([`notification_effect`], `FAILED` Checkout diabaikan
//!    `[SRC-1120]`);
//! 2. pilah referensi ([`classify`]): `KP-` ke kanal korporat, referensi sah lain ke kanal pasien, selain itu bukti
//!    saja tanpa memanggil DOKU;
//! 3. **cek status ke DOKU** (ADR-033 butir 10). Pembayaran hanya dianggap terkonfirmasi bila status `SUCCESS` dan
//!    nominal jawaban sama dengan nominal notifikasi; [`ConfirmedPayment`] hanya dapat dibentuk di modul ini dari
//!    kedua syarat itu (TD-127 G1);
//! 4. serahkan ke penerima kanal ([`PaymentConfirmationSink`]). Penerima korporat (Paket 3, tabel `b2b_payment_*`)
//!    yang mencocokkan percobaan, nominal = `amount_idr` percobaan, dan menandai Lunas dalam satu transaksi beraudit.
//!    Sampai Paket 3 (korporat) dan A12 (pasien) dibangun, penerima bawaan [`NotBuiltSink`] tidak mengubah apa pun.
//!
//! Gagal-tertutup: DOKU tidak terjangkau, status belum final (`PENDING`, tidak dikenal), atau jawaban tidak terbaca
//! = dicoba ulang dengan backoff sampai batas percobaan, lalu job `failed` (antrean pemeriksaan, rekonsiliasi
//! US-1924). Status DOKU yang membantah notifikasi (`FAILED`, `EXPIRED`, `REFUNDED`, nominal berbeda) = job `failed`
//! dengan kode dan peringatan keamanan, tanpa efek. Dalam keadaan apa pun tidak ada yang lunas tanpa cek status.

use super::domain::{NotificationEffect, notification_effect};
use super::gateway::{
    GatewayError, GatewayPaymentStatus, GatewayStatusReport, NotificationKind, PaymentGateway,
};
use super::reference::{GatewayOrderRef, PaymentChannel, classify};
use super::repo;
use foundation::{Clock, Idr, Uuid};
use observability::security::{WebhookAnomaly, webhook_anomaly};
use platform_jobs::{
    BatchReport, ClaimedJob, DedupeKey, ErrorCode, JobError, JobOutcome, JobPayload, JobType,
    MaxAttempts, NewJob, WorkerConfig, run_batch,
};
use sqlx::PgPool;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

/// Jenis job pemroses notifikasi.
pub const JOB_TYPE: &str = "payment_notification_process";
/// Kunci payload ID notifikasi.
const PAYLOAD_NOTIFICATION_ID: &str = "notification_id";
/// Tujuan kunci deduplikasi.
const DEDUPE_PURPOSE: &str = "payment_notification";
/// Jeda sebelum cek status pertama `[SRC-1129]` ("after 60 seconds after payment completion").
pub const STATUS_CHECK_DELAY: Duration = Duration::seconds(60);
/// Batas percobaan job (cek status yang belum final dicoba ulang dengan backoff). Angka teknis, dapat diubah.
pub const MAX_ATTEMPTS: i16 = 12;
/// Rute untuk catatan keamanan job (bukan rute HTTP).
const SECURITY_ROUTE: &str = "job:payment_notification_process";

/// Job pemroses untuk satu notifikasi, diantrekan di transaksi penyimpanan notifikasi.
pub(super) fn new_job(
    notification_id: Uuid,
    received_at: OffsetDateTime,
) -> Result<NewJob, JobError> {
    Ok(NewJob::new(
        JobType::new(JOB_TYPE)?,
        JobPayload::new().with_id(PAYLOAD_NOTIFICATION_ID, notification_id)?,
        received_at + STATUS_CHECK_DELAY,
        MaxAttempts::new(MAX_ATTEMPTS)?,
    )
    .dedupe_key(DedupeKey::for_entity(DEDUPE_PURPOSE, notification_id)?))
}

/// Jenis job yang diambil pekerja pemroses notifikasi.
pub fn job_types() -> Result<Vec<JobType>, JobError> {
    Ok(vec![JobType::new(JOB_TYPE)?])
}

/// Pembayaran yang terkonfirmasi: notifikasi sah ber-HMAC + cek status DOKU `SUCCESS` dengan referensi dan nominal
/// yang sama, atau (rekonsiliasi US-1924 AC2) cek status DOKU `SUCCESS` bernominal yang dipanggil modul ini sendiri
/// lewat [`check_payment_status`] untuk dana yang tidak pernah dikabarkan notifikasi. Tanpa konstruktor publik
/// (TD-127 G1): satu-satunya jalan lahir adalah jawaban adaptor penyedia atas panggilan cek status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedPayment {
    notification_id: Option<Uuid>,
    provider: &'static str,
    payment_ref: GatewayOrderRef,
    amount: Idr,
    transaction_ref: Option<String>,
}

impl ConfirmedPayment {
    /// ID baris `payment_gateway_notification`; `None` = dana ditemukan lewat cek status rekonsiliasi tanpa notifikasi
    /// (US-1924 AC2).
    pub fn notification_id(&self) -> Option<Uuid> {
        self.notification_id
    }

    /// Kode penyedia.
    pub fn provider(&self) -> &'static str {
        self.provider
    }

    /// Referensi pembayaran (`order.invoice_number`).
    pub fn payment_ref(&self) -> &GatewayOrderRef {
        &self.payment_ref
    }

    /// Nominal yang dibenarkan notifikasi dan cek status. Penerima wajib membandingkannya dengan `amount_idr`
    /// percobaan (ADR-036 butir 7).
    pub fn amount(&self) -> Idr {
        self.amount
    }

    /// Kandidat ID transaksi penyedia (TD-125d belum terjawab; bukan kunci keunikan).
    pub fn transaction_ref(&self) -> Option<&str> {
        self.transaction_ref.as_deref()
    }
}

/// Nominal atau status cek status tidak membenarkan notifikasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contradiction {
    /// Status final selain dibayar (gagal, kedaluwarsa, dibatalkan, dikembalikan).
    StatusNotPaid(GatewayPaymentStatus),
    /// Nominal cek status berbeda dari nominal notifikasi, atau tidak ada.
    AmountMismatch,
}

impl Contradiction {
    /// Kode `job.last_error`.
    pub const fn code(self) -> &'static str {
        match self {
            Self::StatusNotPaid(_) => "status_check_not_paid",
            Self::AmountMismatch => "status_check_amount_mismatch",
        }
    }
}

/// Hasil penilaian cek status untuk satu notifikasi berhasil.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusVerdict {
    /// Terkonfirmasi.
    Confirmed(ConfirmedPayment),
    /// Belum final (`PENDING` atau status tidak dikenal): cek lagi nanti.
    NotFinal(GatewayPaymentStatus),
    /// Dibantah.
    Contradicted(Contradiction),
}

/// Menilai jawaban cek status terhadap notifikasi (murni).
pub(super) fn assess_status(
    notification_id: Uuid,
    provider: &'static str,
    notified_ref: &GatewayOrderRef,
    notified_amount: Idr,
    report: GatewayStatusReport,
) -> StatusVerdict {
    // Adaptor sudah memastikan referensi jawaban sama dengan yang ditanyakan; diperiksa lagi di sini.
    if &report.payment_ref != notified_ref {
        return StatusVerdict::Contradicted(Contradiction::StatusNotPaid(
            GatewayPaymentStatus::Unknown,
        ));
    }
    match report.status {
        GatewayPaymentStatus::Pending | GatewayPaymentStatus::Unknown => {
            StatusVerdict::NotFinal(report.status)
        }
        GatewayPaymentStatus::Failed
        | GatewayPaymentStatus::Expired
        | GatewayPaymentStatus::Cancelled
        | GatewayPaymentStatus::Refunded => {
            StatusVerdict::Contradicted(Contradiction::StatusNotPaid(report.status))
        }
        GatewayPaymentStatus::Paid => {
            if notified_amount.get() <= 0 || report.amount != Some(notified_amount) {
                return StatusVerdict::Contradicted(Contradiction::AmountMismatch);
            }
            StatusVerdict::Confirmed(ConfirmedPayment {
                notification_id: Some(notification_id),
                provider,
                payment_ref: report.payment_ref,
                amount: notified_amount,
                transaction_ref: report.transaction_ref,
            })
        }
    }
}

/// Hasil cek status rekonsiliasi untuk satu referensi (US-1924 AC1, AC2; ADR-036 butir 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusCheck {
    /// Dibayar menurut penyedia dengan nominal terbaca: siap diserahkan ke penerima kanal (idempoten per percobaan).
    Paid(ConfirmedPayment),
    /// Belum final (`PENDING` atau tidak dikenal).
    NotFinal(GatewayPaymentStatus),
    /// Final tanpa dana: gagal, kedaluwarsa, atau dibatalkan.
    NotPaid(GatewayPaymentStatus),
    /// Dana dikembalikan di penyedia.
    Refunded,
    /// Dibayar tetapi nominal tidak ada atau tidak sah (gagal-tertutup: tidak pernah dianggap dibayar).
    PaidWithoutAmount,
    /// Panggilan gagal (tidak terjangkau, habis waktu, ditolak, jawaban tidak terbaca).
    Failed(GatewayError),
}

/// Cek status ke penyedia tanpa notifikasi (rekonsiliasi harian, US-1924 AC1, AC2). Satu-satunya jalan lahir
/// [`ConfirmedPayment`] tanpa notifikasi: jawaban `Paid` bernominal dari adaptor penyedia untuk referensi yang sama.
/// Pemanggil wajib memanggilnya tanpa transaksi database terbuka (KEPUTUSAN-125).
pub async fn check_payment_status(
    gateway: &dyn PaymentGateway,
    payment_ref: &GatewayOrderRef,
) -> StatusCheck {
    match gateway.payment_status(payment_ref).await {
        Ok(report) => assess_reconciliation(gateway.provider(), payment_ref, report),
        Err(e) => StatusCheck::Failed(e),
    }
}

/// Menilai jawaban cek status rekonsiliasi (murni).
fn assess_reconciliation(
    provider: &'static str,
    asked: &GatewayOrderRef,
    report: GatewayStatusReport,
) -> StatusCheck {
    // Adaptor sudah memastikan referensi jawaban sama; diperiksa lagi (gagal-tertutup).
    if &report.payment_ref != asked {
        return StatusCheck::Failed(GatewayError::InvalidResponse);
    }
    match report.status {
        GatewayPaymentStatus::Pending | GatewayPaymentStatus::Unknown => {
            StatusCheck::NotFinal(report.status)
        }
        GatewayPaymentStatus::Failed
        | GatewayPaymentStatus::Expired
        | GatewayPaymentStatus::Cancelled => StatusCheck::NotPaid(report.status),
        GatewayPaymentStatus::Refunded => StatusCheck::Refunded,
        GatewayPaymentStatus::Paid => match report.amount.filter(|a| a.get() > 0) {
            None => StatusCheck::PaidWithoutAmount,
            Some(amount) => StatusCheck::Paid(ConfirmedPayment {
                notification_id: None,
                provider,
                payment_ref: report.payment_ref,
                amount,
                transaction_ref: report.transaction_ref,
            }),
        },
    }
}

/// Hasil penerima kanal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SinkOutcome {
    /// Diterapkan (misalnya invoice Lunas atau penerimaan dicatat untuk antrean Keuangan).
    Applied,
    /// Sudah diterapkan oleh notifikasi lain untuk dana yang sama (notifikasi ganda dengan `Request-Id` berbeda).
    AlreadyApplied,
    /// Penerima kanal ini belum dibangun (Paket 3 korporat, A12 pasien): tidak ada efek.
    NotAvailable,
    /// Penerima menolak secara permanen (kode tetap, tanpa nilai).
    Refused(&'static str),
}

/// Galat sementara penerima (database), dicoba ulang.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkUnavailable;

/// Future penerima.
pub type SinkFuture<'a> =
    Pin<Box<dyn Future<Output = Result<SinkOutcome, SinkUnavailable>> + Send + 'a>>;

/// Penerima pembayaran terkonfirmasi satu kanal. Wajib idempoten per dana (UQ `gateway_transaction_ref` dan satu
/// tangkapan per invoice, ADR-036 butir 6), karena satu pembayaran dapat dikabarkan lebih dari sekali `[SRC-1120]`.
pub trait PaymentConfirmationSink: Send + Sync {
    /// Menerapkan satu pembayaran terkonfirmasi.
    fn confirm<'a>(&'a self, payment: &'a ConfirmedPayment) -> SinkFuture<'a>;
}

/// Penerima bawaan untuk kanal yang belum dibangun: tidak mengubah apa pun.
#[derive(Debug, Clone, Copy, Default)]
pub struct NotBuiltSink;

impl PaymentConfirmationSink for NotBuiltSink {
    fn confirm<'a>(&'a self, _payment: &'a ConfirmedPayment) -> SinkFuture<'a> {
        Box::pin(async { Ok(SinkOutcome::NotAvailable) })
    }
}

/// Hasil pemrosesan satu notifikasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessOutcome {
    /// Bukan pembayaran berhasil (`FAILED`, tidak dikenal): bukti saja.
    EvidenceOnly,
    /// Referensi tidak dikenal: bukti saja, DOKU tidak ditanya.
    UnknownReference,
    /// Terkonfirmasi dan diserahkan ke penerima kanal.
    Delivered {
        /// Kanal (`corporate` atau `patient`).
        channel: &'static str,
        /// Hasil penerima.
        outcome: SinkOutcome,
    },
    /// Belum dapat diputuskan (DOKU tidak terjangkau, status belum final, atau galat sementara): coba lagi.
    RetryLater(&'static str),
    /// Gagal permanen tanpa efek (status dibantah, data rusak, atau ditolak penerima).
    Rejected(&'static str),
}

impl ProcessOutcome {
    /// Hasil job.
    fn job_outcome(&self) -> JobOutcome {
        let code = |c: &str| ErrorCode::new(c).unwrap_or_else(|_| fallback_code());
        match self {
            Self::EvidenceOnly | Self::UnknownReference | Self::Delivered { .. } => {
                if let Self::Delivered {
                    outcome: SinkOutcome::Refused(c),
                    ..
                } = self
                {
                    return JobOutcome::Fail(code(c));
                }
                JobOutcome::Succeeded
            }
            Self::RetryLater(c) => JobOutcome::Retry(code(c)),
            Self::Rejected(c) => JobOutcome::Fail(code(c)),
        }
    }
}

fn fallback_code() -> ErrorCode {
    ErrorCode::or_invalid(ErrorCode::INVALID_PAYLOAD)
}

/// Pemroses notifikasi: database, adaptor penyedia, dan penerima per kanal.
pub struct NotificationProcessor {
    pool: PgPool,
    gateway: Arc<dyn PaymentGateway>,
    corporate: Arc<dyn PaymentConfirmationSink>,
    patient: Arc<dyn PaymentConfirmationSink>,
}

impl fmt::Debug for NotificationProcessor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NotificationProcessor")
            .field("provider", &self.gateway.provider())
            .finish_non_exhaustive()
    }
}

impl NotificationProcessor {
    /// Pemroses dengan penerima bawaan [`NotBuiltSink`] untuk kedua kanal.
    pub fn new(pool: PgPool, gateway: Arc<dyn PaymentGateway>) -> Self {
        Self {
            pool,
            gateway,
            corporate: Arc::new(NotBuiltSink),
            patient: Arc::new(NotBuiltSink),
        }
    }

    /// Memasang penerima kanal korporat (Paket 3).
    #[must_use]
    pub fn with_corporate_sink(mut self, sink: Arc<dyn PaymentConfirmationSink>) -> Self {
        self.corporate = sink;
        self
    }

    /// Memasang penerima kanal pasien (A12).
    #[must_use]
    pub fn with_patient_sink(mut self, sink: Arc<dyn PaymentConfirmationSink>) -> Self {
        self.patient = sink;
        self
    }

    /// Memproses satu notifikasi menurut ID barisnya. Tidak ada transaksi database yang terbuka saat DOKU dipanggil
    /// (KEPUTUSAN-125).
    pub async fn process(&self, notification_id: Uuid) -> ProcessOutcome {
        let row = match self.pool.acquire().await {
            Ok(mut conn) => repo::notification_by_id(&mut conn, notification_id).await,
            Err(e) => Err(e),
        };
        let row = match row {
            Ok(Some(r)) => r,
            Ok(None) => return ProcessOutcome::Rejected("notification_missing"),
            Err(_) => return ProcessOutcome::RetryLater("database_unavailable"),
        };
        let Some(kind) = NotificationKind::parse(&row.event_type) else {
            return ProcessOutcome::Rejected("notification_kind_invalid");
        };
        if notification_effect(kind) == NotificationEffect::EvidenceOnly {
            return ProcessOutcome::EvidenceOnly;
        }
        let channel = classify(row.gateway_payment_ref.as_deref());
        let (label, payment_ref, sink) = match channel {
            PaymentChannel::Corporate(r) => ("corporate", r, &self.corporate),
            PaymentChannel::Patient(r) => ("patient", r, &self.patient),
            PaymentChannel::Unknown => {
                tracing::warn!(
                    notification_id = %notification_id,
                    "payment_notification_unknown_reference"
                );
                return ProcessOutcome::UnknownReference;
            }
        };
        let Some(amount) = row.amount_idr.filter(|a| *a > 0).map(Idr::new) else {
            return ProcessOutcome::Rejected("notification_amount_invalid");
        };
        let report = match self.gateway.payment_status(&payment_ref).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(
                    notification_id = %notification_id,
                    channel = label,
                    error = e.as_str(),
                    "payment_status_check_failed"
                );
                return ProcessOutcome::RetryLater(retry_code(e));
            }
        };
        let confirmed = match assess_status(
            notification_id,
            self.gateway.provider(),
            &payment_ref,
            amount,
            report,
        ) {
            StatusVerdict::Confirmed(c) => c,
            StatusVerdict::NotFinal(s) => {
                tracing::info!(
                    notification_id = %notification_id,
                    channel = label,
                    status = s.as_str(),
                    "payment_status_not_final"
                );
                return ProcessOutcome::RetryLater("status_check_not_final");
            }
            StatusVerdict::Contradicted(c) => {
                webhook_anomaly(SECURITY_ROUTE, WebhookAnomaly::StatusCheckMismatch);
                tracing::error!(
                    notification_id = %notification_id,
                    channel = label,
                    reason = c.code(),
                    "payment_status_contradicts_notification"
                );
                return ProcessOutcome::Rejected(c.code());
            }
        };
        match sink.confirm(&confirmed).await {
            Ok(outcome) => {
                if outcome == SinkOutcome::NotAvailable {
                    tracing::warn!(
                        notification_id = %notification_id,
                        channel = label,
                        "payment_confirmation_sink_not_built"
                    );
                }
                ProcessOutcome::Delivered {
                    channel: label,
                    outcome,
                }
            }
            Err(SinkUnavailable) => ProcessOutcome::RetryLater("sink_unavailable"),
        }
    }

    /// Memproses satu job yang diambil.
    pub async fn handle(&self, job: ClaimedJob) -> JobOutcome {
        let Some(id) = job
            .payload()
            .ok()
            .and_then(|p| p.id(PAYLOAD_NOTIFICATION_ID))
        else {
            return JobOutcome::Fail(fallback_code());
        };
        self.process(id).await.job_outcome()
    }

    /// Satu putaran pekerja: ambil sampai `batch_size` job lalu proses berurutan.
    pub async fn run_batch(
        &self,
        cfg: &WorkerConfig,
        clock: &dyn Clock,
    ) -> Result<BatchReport, JobError> {
        run_batch(&self.pool, cfg, clock, |job| self.handle(job)).await
    }
}

const fn retry_code(e: GatewayError) -> &'static str {
    e.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kp() -> GatewayOrderRef {
        GatewayOrderRef::parse("KP-270301-5M8RTQ").unwrap_or_else(|_| unreachable!())
    }

    fn report(status: GatewayPaymentStatus, amount: Option<i64>) -> GatewayStatusReport {
        GatewayStatusReport {
            payment_ref: kp(),
            status,
            amount: amount.map(Idr::new),
            transaction_ref: Some("tx-1".into()),
        }
    }

    fn assess(r: GatewayStatusReport) -> StatusVerdict {
        assess_status(Uuid::nil(), "doku", &kp(), Idr::new(1_050_000), r)
    }

    // trace: ADR-033 butir 10, ADR-036 butir 7 (lunas hanya bila cek status cocok)
    #[test]
    fn only_paid_with_same_amount_is_confirmed() {
        let StatusVerdict::Confirmed(c) =
            assess(report(GatewayPaymentStatus::Paid, Some(1_050_000)))
        else {
            panic!("harus terkonfirmasi");
        };
        assert_eq!(c.amount(), Idr::new(1_050_000));
        assert_eq!(c.payment_ref(), &kp());
        assert_eq!(c.transaction_ref(), Some("tx-1"));
        assert_eq!(c.provider(), "doku");
    }

    #[test]
    fn different_or_missing_amount_is_contradiction() {
        for amount in [Some(1_049_999), Some(1_050_001), Some(0), None] {
            assert_eq!(
                assess(report(GatewayPaymentStatus::Paid, amount)),
                StatusVerdict::Contradicted(Contradiction::AmountMismatch),
                "{amount:?}"
            );
        }
    }

    #[test]
    fn final_non_paid_statuses_contradict_and_pending_or_unknown_wait() {
        for s in [
            GatewayPaymentStatus::Failed,
            GatewayPaymentStatus::Expired,
            GatewayPaymentStatus::Cancelled,
            GatewayPaymentStatus::Refunded,
        ] {
            assert_eq!(
                assess(report(s, Some(1_050_000))),
                StatusVerdict::Contradicted(Contradiction::StatusNotPaid(s)),
                "{s:?}"
            );
        }
        for s in [GatewayPaymentStatus::Pending, GatewayPaymentStatus::Unknown] {
            assert_eq!(
                assess(report(s, Some(1_050_000))),
                StatusVerdict::NotFinal(s)
            );
        }
    }

    #[test]
    fn report_for_another_reference_is_never_confirmed() {
        let mut r = report(GatewayPaymentStatus::Paid, Some(1_050_000));
        r.payment_ref =
            GatewayOrderRef::parse("KP-270301-AAAAAA").unwrap_or_else(|_| unreachable!());
        assert!(matches!(assess(r), StatusVerdict::Contradicted(_)));
    }

    #[test]
    fn outcomes_map_to_job_results() {
        assert_eq!(
            ProcessOutcome::EvidenceOnly.job_outcome(),
            JobOutcome::Succeeded
        );
        assert_eq!(
            ProcessOutcome::UnknownReference.job_outcome(),
            JobOutcome::Succeeded
        );
        for o in [
            SinkOutcome::Applied,
            SinkOutcome::AlreadyApplied,
            SinkOutcome::NotAvailable,
        ] {
            assert_eq!(
                ProcessOutcome::Delivered {
                    channel: "corporate",
                    outcome: o
                }
                .job_outcome(),
                JobOutcome::Succeeded
            );
        }
        assert!(matches!(
            ProcessOutcome::Delivered {
                channel: "corporate",
                outcome: SinkOutcome::Refused("x")
            }
            .job_outcome(),
            JobOutcome::Fail(_)
        ));
        assert!(matches!(
            ProcessOutcome::RetryLater("gateway_timeout").job_outcome(),
            JobOutcome::Retry(_)
        ));
        assert!(matches!(
            ProcessOutcome::Rejected("status_check_not_paid").job_outcome(),
            JobOutcome::Fail(_)
        ));
    }

    // trace: US-1924 AC2 (dana tanpa notifikasi hanya terkonfirmasi dari jawaban Paid bernominal untuk referensi sama)
    #[test]
    fn reconciliation_status_check_confirms_only_paid_with_amount() {
        let StatusCheck::Paid(c) = assess_reconciliation(
            "doku",
            &kp(),
            report(GatewayPaymentStatus::Paid, Some(1_050_000)),
        ) else {
            panic!("harus dibayar");
        };
        assert_eq!(c.notification_id(), None);
        assert_eq!(c.amount(), Idr::new(1_050_000));
        for amount in [None, Some(0), Some(-1)] {
            assert_eq!(
                assess_reconciliation("doku", &kp(), report(GatewayPaymentStatus::Paid, amount)),
                StatusCheck::PaidWithoutAmount,
                "{amount:?}"
            );
        }
        assert_eq!(
            assess_reconciliation(
                "doku",
                &kp(),
                report(GatewayPaymentStatus::Refunded, Some(1))
            ),
            StatusCheck::Refunded
        );
        for s in [
            GatewayPaymentStatus::Failed,
            GatewayPaymentStatus::Expired,
            GatewayPaymentStatus::Cancelled,
        ] {
            assert_eq!(
                assess_reconciliation("doku", &kp(), report(s, Some(1_050_000))),
                StatusCheck::NotPaid(s)
            );
        }
        for s in [GatewayPaymentStatus::Pending, GatewayPaymentStatus::Unknown] {
            assert_eq!(
                assess_reconciliation("doku", &kp(), report(s, Some(1_050_000))),
                StatusCheck::NotFinal(s)
            );
        }
        let mut other = report(GatewayPaymentStatus::Paid, Some(1_050_000));
        other.payment_ref =
            GatewayOrderRef::parse("KP-270301-AAAAAA").unwrap_or_else(|_| unreachable!());
        assert_eq!(
            assess_reconciliation("doku", &kp(), other),
            StatusCheck::Failed(GatewayError::InvalidResponse)
        );
    }

    #[test]
    fn job_is_delayed_sixty_seconds_and_deduplicated_per_notification() {
        let at = OffsetDateTime::UNIX_EPOCH;
        assert!(new_job(Uuid::nil(), at).is_ok());
        assert_eq!(STATUS_CHECK_DELAY, Duration::seconds(60));
        assert_eq!(job_types().map(|t| t.len()).ok(), Some(1));
    }
}
