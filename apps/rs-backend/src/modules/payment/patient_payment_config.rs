//! Perakitan pembayaran pesanan pasien lewat payment gateway (US-802 slice 2): adaptor penyedia di balik port
//! [`PaymentGateway`], batas masa berlaku instruksi, pemroses notifikasi dengan penerima kanal pasien, dan (hanya mode
//! simulasi, KEPUTUSAN-1773/1797) DOKU tiruan untuk halaman bayar demo.
//!
//! Tarif biaya metode dibaca dari `payment_method_fee` segmen `patient`; metode tanpa tarif berlaku tidak ditawarkan
//! (tanpa angka tarif di kode, AB-12).

use super::doku_simulation::DokuSimulation;
use super::gateway::PaymentGateway;
use super::notification_job::NotificationProcessor;
use super::patient_payment_sink::PatientPaymentSink;
use foundation::Clock;
use sqlx::PgPool;
use std::fmt;
use std::sync::Arc;

/// Batas atas konfigurasi masa berlaku instruksi (isian `payment_due_date` 6 digit `[SRC-1947]`).
pub const MAX_PATIENT_INSTRUCTION_MINUTES: u32 = 999_999;

/// Konfigurasi tidak valid (pesan statis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatientPaymentsConfigError {
    /// Masa berlaku maksimum di luar 1..=999999 menit.
    MaxInstructionMinutes,
}

impl fmt::Display for PatientPaymentsConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("masa berlaku maksimum instruksi pembayaran pasien tidak valid")
    }
}

/// Layanan pembayaran pesanan pasien. Tanpa layanan ini pasien tidak ditawari metode dan pembuatan pembayaran menjawab
/// `409` `3213` (gagal-tertutup). Sampai transport HTTPS DOKU tersedia (TD-636) dan keputusan DOKU tertulis
/// (KEPUTUSAN-1797), layanan hanya dipasang dalam mode simulasi ([`PatientPayments::simulated`]).
pub struct PatientPayments {
    gateway: Arc<dyn PaymentGateway>,
    max_instruction_minutes: u32,
    processor: Arc<NotificationProcessor>,
    simulation: Option<Arc<DokuSimulation>>,
}

impl fmt::Debug for PatientPayments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientPayments")
            .field("provider", &self.gateway.provider())
            .field("max_instruction_minutes", &self.max_instruction_minutes)
            .field("simulation", &self.simulation.is_some())
            .finish_non_exhaustive()
    }
}

impl PatientPayments {
    /// Layanan dengan adaptor penyedia `gateway` (DOKU Checkout atau tiruan test). `max_instruction_minutes` = batas
    /// masa berlaku instruksi (tetap dipotong batas penahanan slot PB-07; batas DOKU per metode `[TIDAK DIKETAHUI]`,
    /// PT-36).
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        gateway: Arc<dyn PaymentGateway>,
        max_instruction_minutes: u32,
    ) -> Result<Self, PatientPaymentsConfigError> {
        if !(1..=MAX_PATIENT_INSTRUCTION_MINUTES).contains(&max_instruction_minutes) {
            return Err(PatientPaymentsConfigError::MaxInstructionMinutes);
        }
        let sink = Arc::new(PatientPaymentSink::new(pool.clone(), clock));
        let processor =
            NotificationProcessor::new(pool, Arc::clone(&gateway)).with_patient_sink(sink);
        Ok(Self {
            gateway,
            max_instruction_minutes,
            processor: Arc::new(processor),
            simulation: None,
        })
    }

    /// Mode simulasi (KEPUTUSAN-1773): DOKU tiruan sebagai adaptor penyedia, dan halaman bayar demo diaktifkan. Pemanggil
    /// (konfigurasi proses) wajib menolak mode ini di production.
    pub fn simulated(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        simulation: Arc<DokuSimulation>,
        max_instruction_minutes: u32,
    ) -> Result<Self, PatientPaymentsConfigError> {
        let gateway: Arc<dyn PaymentGateway> = simulation.clone();
        let mut payments = Self::new(pool, clock, gateway, max_instruction_minutes)?;
        payments.simulation = Some(simulation);
        Ok(payments)
    }

    pub(super) fn gateway(&self) -> &dyn PaymentGateway {
        self.gateway.as_ref()
    }

    pub(super) const fn max_instruction_minutes(&self) -> u32 {
        self.max_instruction_minutes
    }

    pub(super) fn processor(&self) -> &NotificationProcessor {
        self.processor.as_ref()
    }

    pub(super) fn simulation(&self) -> Option<&DokuSimulation> {
        self.simulation.as_deref()
    }
}
