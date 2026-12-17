//! Job kedaluwarsa batas bayar PB-07 pesanan pendaftaran klinik/lab (TD-749 butir d; US-402 AC1, US-802 AC4, PRD §3.6
//! "Menunggu pembayaran → Kedaluwarsa: PB-07 habis", aktor Sistem). Modul kritis T1 (pembayaran, ADR-015).
//!
//! Pekerja (`rs-backend worker`) menyapu secara berkala pesanan "Menunggu pembayaran" yang penahanan slotnya
//! (`inventory_hold.expires_at` = PB-07 sejak pemeriksaan sinkron) sudah habis. Per pesanan satu transaksi
//! `audit::in_audited_tx` dengan pelaku sistem:
//! 1. `ordering::api::expire_elapsed_hold_in_tx`: proyeksi status pesanan dikunci (`FOR UPDATE SKIP LOCKED`, urutan
//!    kunci sama dengan pembuatan percobaan dan penerima notifikasi: pesanan dulu), syarat diperiksa ulang, pesanan
//!    "Kedaluwarsa" alasan `pb_07_elapsed` (E-09), penahanan slot dilepas;
//! 2. percobaan pembayaran `pending` pesanan itu ditutup `expired` alasan `pb_07_elapsed` (E-08), sehingga instruksi
//!    tidak lagi tampil menunggu pembayaran.
//!
//! Sesudah commit, instruksi yang ditutup dibatalkan di penyedia bila didukung (best-effort, sama dengan berganti
//! metode, US-802 AC4). Masa berlaku instruksi di penyedia sejak awal tidak melewati PB-07
//! (`ck_payment_attempt_within_hold`), jadi pembatalan ini hanya jaring pengaman.
//!
//! Idempoten: pesanan yang sudah berubah status, penahanannya belum habis, atau sedang dipegang transaksi lain dilewati
//! tanpa efek; aman dijalankan berulang dan di beberapa instans worker. Dana yang datang sesudah PB-07 tidak pernah
//! mengonfirmasi pesanan: penerima kanal pasien mencatatnya `late_unavailable` (antrean Keuangan RF-13; pemeriksaan
//! ulang slot ke rekanan belum dibangun, TD-749 butir i). Waktu dari `Clock` (KEPUTUSAN-131); batas absolut (AB-43).

use super::domain::{AttemptRules, AttemptStatus};
use super::error::PatientPaymentError as E;
use super::gateway::PaymentGateway;
use super::patient_payment::{attempt_event, cancel_at_gateway};
use super::patient_payment_repo::{self as repo, AttemptStatusStore};
use crate::modules::ordering::api::{self as ordering, SystemTransitionError};
use audit::{AuditContext, AuditedTxError, Source, SourceComponent, in_audited_tx};
use foundation::{Clock, CorrelationId, Uuid};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;

/// Alasan transisi pesanan dan percobaan (DD A8.2 `reason_code`).
pub(super) const PB_07_ELAPSED: &str = "pb_07_elapsed";

/// Pengaturan pekerja kedaluwarsa (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnpaidExpirySettings {
    /// Jeda antar-putaran. Status "Kedaluwarsa" dapat terlambat tampil paling lama selama jeda ini; dana yang datang
    /// sesudah PB-07 tetap tidak mengonfirmasi pesanan berapa pun jedanya.
    pub interval: Duration,
    /// Pesanan paling banyak per putaran; sisanya diambil putaran berikutnya (yang paling lama habis lebih dulu).
    pub batch: i64,
}

impl UnpaidExpirySettings {
    /// Satu putaran per 30 detik, 200 pesanan per putaran.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(30),
        batch: 200,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UnpaidExpiryReport {
    /// Pesanan yang dijadikan "Kedaluwarsa".
    pub expired: usize,
    /// Pesanan yang dilewati tanpa efek (sudah berubah atau sedang dipegang transaksi lain).
    pub skipped: usize,
    /// Pesanan yang gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

/// Hasil keputusan satu pesanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnpaidExpiry {
    /// Pesanan "Kedaluwarsa"; `closed_ref` = referensi penyedia instruksi `pending` yang ikut ditutup, bila ada.
    Expired {
        /// Referensi `PP-` instruksi yang ditutup.
        closed_ref: Option<String>,
    },
    /// Tanpa efek.
    Skipped,
}

enum Fail {
    Skip,
    Payment(E),
}

impl From<E> for Fail {
    fn from(e: E) -> Self {
        Self::Payment(e)
    }
}

fn order_error(e: SystemTransitionError) -> Fail {
    match e {
        // Status berubah di antara kunci dan transisi (tidak terjadi di bawah kunci, tetapi aman): tanpa efek.
        SystemTransitionError::NotAllowed => Fail::Skip,
        SystemTransitionError::Unavailable => E::Database.into(),
        SystemTransitionError::Corrupt => E::Internal("order_corrupt").into(),
    }
}

/// Memutuskan satu pesanan `order_id` pada jam `clock` (lihat dokumentasi modul). Tanpa pembatalan di penyedia; dipakai
/// [`sweep_unpaid_registrations`].
pub async fn expire_unpaid_registration(
    pool: &PgPool,
    clock: &dyn Clock,
    order_id: Uuid,
) -> Result<UnpaidExpiry, E> {
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let expired = ordering::expire_elapsed_hold_in_tx(
                &mut *conn,
                order_id,
                now,
                correlation_id,
                &context,
            )
            .await
            .map_err(order_error)?
            .ok_or(Fail::Skip)?;
            let mut events = vec![expired.event];
            let mut closed_ref = None;
            if let Some(open) = repo::pending_attempt(&mut *conn, order_id)
                .await
                .map_err(|_| Fail::Payment(E::Database))?
            {
                let mut store = AttemptStatusStore {
                    conn: &mut *conn,
                    attempt_id: open.id,
                    order_id,
                    actor_account_id: None,
                    reason_code: Some(PB_07_ELAPSED),
                    correlation_id,
                };
                let step =
                    status_flow::transition(&mut store, &AttemptRules, AttemptStatus::Expired)
                        .await
                        .map_err(|_| Fail::Payment(E::Database))?;
                events.push(attempt_event(
                    audit::Actor::system(),
                    &context,
                    Some(expired.partner_id),
                    open.id,
                    step.version,
                    step.from,
                    AttemptStatus::Expired,
                    Some(PB_07_ELAPSED),
                )?);
                closed_ref = Some(open.gateway_order_ref);
            }
            Ok((closed_ref, events))
        })
    })
    .await;
    match result {
        Ok(closed_ref) => {
            tracing::info!(
                patient_order_id = %order_id,
                instruction_closed = closed_ref.is_some(),
                "patient_order_payment_window_elapsed"
            );
            Ok(UnpaidExpiry::Expired { closed_ref })
        }
        Err(AuditedTxError::Work(Fail::Skip)) => Ok(UnpaidExpiry::Skipped),
        Err(AuditedTxError::Work(Fail::Payment(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

/// Satu putaran kedaluwarsa PB-07 pada jam `clock`, paling banyak `batch` pesanan. Instruksi yang ditutup dibatalkan di
/// `gateway` bila dipasang dan didukung (best-effort). Galat hanya untuk kegagalan sebelum pesanan diproses (database
/// tidak tersedia); kegagalan satu pesanan dicatat di [`UnpaidExpiryReport::failed`] dan dicoba lagi putaran berikutnya.
pub async fn sweep_unpaid_registrations(
    pool: &PgPool,
    clock: &dyn Clock,
    gateway: Option<&dyn PaymentGateway>,
    batch: i64,
) -> Result<UnpaidExpiryReport, E> {
    let candidates = ordering::elapsed_hold_orders(pool, clock.now(), batch)
        .await
        .map_err(|_| E::Database)?;
    let mut report = UnpaidExpiryReport::default();
    for order_id in candidates {
        match expire_unpaid_registration(pool, clock, order_id).await {
            Ok(UnpaidExpiry::Expired { closed_ref }) => {
                report.expired += 1;
                if let (Some(g), Some(r)) = (gateway, closed_ref) {
                    cancel_at_gateway(g, &r).await;
                }
            }
            Ok(UnpaidExpiry::Skipped) => report.skipped += 1,
            Err(e) => {
                tracing::warn!(patient_order_id = %order_id, error = %e, "patient_order_expiry_failed");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// Perulangan pekerja kedaluwarsa PB-07 sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_unpaid_registration_expiry(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    gateway: Option<Arc<dyn PaymentGateway>>,
    settings: UnpaidExpirySettings,
) {
    loop {
        match sweep_unpaid_registrations(&pool, clock.as_ref(), gateway.as_deref(), settings.batch)
            .await
        {
            Ok(r) if r.expired > 0 || r.skipped > 0 || r.failed > 0 => {
                tracing::info!(
                    expired = r.expired,
                    skipped = r.skipped,
                    failed = r.failed,
                    "patient_order_expiry_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "patient_order_expiry_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}
