//! Perakitan pembayaran invoice korporat lewat payment gateway (CR-057 Paket 3): adaptor penyedia di balik port
//! `payment::api::PaymentGateway`, batas masa berlaku instruksi, pemroses notifikasi dengan penerima kanal korporat, dan
//! (hanya mode simulasi, KEPUTUSAN-1773) DOKU tiruan untuk halaman bayar demo.
//!
//! Tarif biaya layanan pembayaran dibaca dari modul Pembayaran (`payment::api::corporate_method_fees_at`, Paket 1C);
//! metode tanpa tarif berlaku tidak ditawarkan (US-1927 AC3, tanpa angka tarif di kode).

use super::gateway_payment_sink::CorporatePaymentSink;
use super::reconciliation::{ActualFeeSource, SimulatedFeeSource, UnknownFeeSource};
use crate::modules::payment::api::{
    DokuSimulation, NotificationProcessor, PaymentConfirmationSink, PaymentGateway,
};
use foundation::Clock;
use sqlx::PgPool;
use std::fmt;
use std::sync::Arc;

/// Batas atas konfigurasi masa berlaku instruksi (isian `payment_due_date` 6 digit `[SRC-1947]`).
pub const MAX_INSTRUCTION_MINUTES: u32 = 999_999;

/// Konfigurasi tidak valid (pesan statis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CorporatePaymentsConfigError {
    /// Masa berlaku maksimum di luar 1..=999999 menit.
    MaxInstructionMinutes,
}

impl fmt::Display for CorporatePaymentsConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("masa berlaku maksimum instruksi pembayaran korporat tidak valid")
    }
}

/// Layanan pembayaran invoice korporat lewat payment gateway (ADR-036). Tanpa layanan ini HR tidak ditawari metode dan
/// endpoint pembayaran menjawab `409` `3151` (gagal-tertutup). Sampai transport HTTPS DOKU tersedia (TD-636) dan
/// gerbang G-25 terpenuhi, layanan hanya dipasang dalam mode simulasi ([`CorporatePayments::simulated`]).
pub struct CorporatePayments {
    gateway: Arc<dyn PaymentGateway>,
    max_instruction_minutes: u32,
    processor: Arc<NotificationProcessor>,
    sink: Arc<CorporatePaymentSink>,
    fee_source: Arc<dyn ActualFeeSource>,
    simulation: Option<Arc<DokuSimulation>>,
}

impl fmt::Debug for CorporatePayments {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporatePayments")
            .field("provider", &self.gateway.provider())
            .field("max_instruction_minutes", &self.max_instruction_minutes)
            .field("simulation", &self.simulation.is_some())
            .finish_non_exhaustive()
    }
}

fn check_minutes(max_instruction_minutes: u32) -> Result<(), CorporatePaymentsConfigError> {
    if (1..=MAX_INSTRUCTION_MINUTES).contains(&max_instruction_minutes) {
        Ok(())
    } else {
        Err(CorporatePaymentsConfigError::MaxInstructionMinutes)
    }
}

impl CorporatePayments {
    /// Layanan dengan adaptor penyedia `gateway` (DOKU Checkout atau tiruan test). `max_instruction_minutes` = batas
    /// masa berlaku instruksi yang boleh dikirim (batas DOKU per metode `[TIDAK DIKETAHUI]`, PT-36, TD-125).
    pub fn new(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        gateway: Arc<dyn PaymentGateway>,
        max_instruction_minutes: u32,
    ) -> Result<Self, CorporatePaymentsConfigError> {
        check_minutes(max_instruction_minutes)?;
        let sink = Arc::new(CorporatePaymentSink::new(pool.clone(), clock));
        let processor = NotificationProcessor::new(pool, Arc::clone(&gateway))
            .with_corporate_sink(Arc::clone(&sink) as Arc<dyn PaymentConfirmationSink>);
        Ok(Self {
            gateway,
            max_instruction_minutes,
            processor: Arc::new(processor),
            sink,
            fee_source: Arc::new(UnknownFeeSource),
            simulation: None,
        })
    }

    /// Sumber biaya aktual penyedia untuk rekonsiliasi (US-1924 AC4). Bawaan: belum diketahui (PT-36); mode simulasi:
    /// biaya = tarif terkunci.
    #[must_use]
    pub fn with_fee_source(mut self, fee_source: Arc<dyn ActualFeeSource>) -> Self {
        self.fee_source = fee_source;
        self
    }

    /// Mode simulasi (KEPUTUSAN-1773): DOKU tiruan sebagai adaptor penyedia, dan halaman bayar demo diaktifkan. Pemanggil
    /// (konfigurasi proses) wajib menolak mode ini di production.
    pub fn simulated(
        pool: PgPool,
        clock: Arc<dyn Clock>,
        simulation: Arc<DokuSimulation>,
        max_instruction_minutes: u32,
    ) -> Result<Self, CorporatePaymentsConfigError> {
        let gateway: Arc<dyn PaymentGateway> = simulation.clone();
        let mut payments = Self::new(pool, clock, gateway, max_instruction_minutes)?
            .with_fee_source(Arc::new(SimulatedFeeSource));
        payments.simulation = Some(simulation);
        Ok(payments)
    }

    pub(super) fn sink(&self) -> &CorporatePaymentSink {
        self.sink.as_ref()
    }

    pub(super) fn fee_source(&self) -> &dyn ActualFeeSource {
        self.fee_source.as_ref()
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
