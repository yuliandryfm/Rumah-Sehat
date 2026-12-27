//! Batas laju dan konkurensi ekspor CSV laporan transaksi pasien (US-811 AC3, TD-1622; T1 ADR-015). Pola sama dengan
//! ekspor Audit Log (`audit_log::api::AuditLogReader::acquire_export`): anggaran per akun per menit, lalu slot ekspor
//! global per proses yang diambil tanpa menunggu. Satu ekspor membaca sampai 5.000 transaksi berhalaman ditambah harga
//! terkunci dan tangkapan dana, jadi ekspor beruntun atau bersamaan tidak boleh menguras pool database bersama.
//! Penuh = `429` `1006` sebelum database disentuh dan tanpa event E-12 (tidak ada berkas). Penghitung hanya di memori
//! satu proses `api` (batas efektif = batas ini dikali jumlah instans, sama dengan `rate_limit`).

use super::error::TransactionReportError as E;
use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use authz::Principal;
use foundation::Uuid;
use observability::security;
use std::fmt;
use std::sync::Arc;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Anggaran ekspor per menit: 10 per akun Keuangan dan 60 seluruh akun. Alur wajar (saring, ekspor, ubah saringan,
/// ekspor lagi) jauh di bawahnya. Angka teknis keputusan implementasi, bukan angka PRD.
pub const EXPORT_BUDGET: RateBudget = RateBudget {
    per_source: 10,
    global: 60,
};

/// Ekspor yang boleh berjalan bersamaan per proses (sama dengan ekspor Audit Log).
pub const MAX_CONCURRENT_EXPORTS: usize = 2;

/// Penjaga ekspor laporan transaksi pasien. Murah di-clone lewat `Arc` di `AppState`.
pub struct PatientTransactionExportLimits {
    limit: RateLimiter<Uuid>,
    slots: Arc<Semaphore>,
}

impl PatientTransactionExportLimits {
    /// Anggaran bawaan [`EXPORT_BUDGET`] dan [`MAX_CONCURRENT_EXPORTS`] slot.
    pub fn standard() -> Self {
        Self::new(EXPORT_BUDGET, MAX_CONCURRENT_EXPORTS)
    }

    /// Anggaran dan jumlah slot sendiri (test; `slots = 0` = semua ekspor ditolak).
    pub fn new(budget: RateBudget, slots: usize) -> Self {
        Self {
            limit: RateLimiter::new(budget),
            slots: Arc::new(Semaphore::new(slots)),
        }
    }

    /// Izin satu ekspor untuk `principal`: anggaran akun dulu (security log sekali per jendela), lalu slot global.
    /// Izin dilepas saat dijatuhkan (handler selesai). Ditolak = [`E::RateLimited`].
    pub(super) fn admit(
        &self,
        principal: &Principal,
        route: &str,
    ) -> Result<OwnedSemaphorePermit, E> {
        if let Verdict::Limited { first } = self.limit.check(principal.account_id()) {
            if first {
                security::rate_limited(Some(principal.account_id()), route);
            }
            return Err(E::RateLimited);
        }
        self.acquire_slot().ok_or(E::RateLimited)
    }

    fn acquire_slot(&self) -> Option<OwnedSemaphorePermit> {
        Arc::clone(&self.slots).try_acquire_owned().ok()
    }
}

impl fmt::Debug for PatientTransactionExportLimits {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientTransactionExportLimits")
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-811 AC3, TD-1622 (paling banyak 2 ekspor bersamaan lintas akun; izin kembali setelah dilepas)
    #[test]
    fn at_most_two_exports_run_at_once() {
        let l = PatientTransactionExportLimits::standard();
        let (a, b) = (l.acquire_slot(), l.acquire_slot());
        assert!(a.is_some() && b.is_some());
        assert!(l.acquire_slot().is_none(), "slot ketiga ditolak");
        drop(a);
        assert!(l.acquire_slot().is_some(), "slot kembali setelah dilepas");
    }

    // trace: TD-1622 (tanpa slot = semua ekspor ditolak, bukan menunggu)
    #[test]
    fn zero_slots_reject_without_waiting() {
        let l = PatientTransactionExportLimits::new(EXPORT_BUDGET, 0);
        assert!(l.acquire_slot().is_none());
    }
}
