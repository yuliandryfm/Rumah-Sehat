//! Sakelar dan batas penyalahgunaan penahanan slot konsultasi (US-304; ADR-038 butir 9 dan 13, KEPUTUSAN-2288/2293).
//! Modul kritis T1.
//!
//! - Sakelar `CONSULTATION_BOOKING_ENABLED` (bawaan mati): diperiksa pertama, sebelum batas laju dan I/O apa pun; mati =
//!   `3213` tanpa efek. Production menolak start bila menyala (KEPUTUSAN-2293: baru boleh menyala bila mesin refund ada
//!   dan nilai Q6 dikonfirmasi pemilik).
//! - Nilai batas `[TIDAK DIKETAHUI]` (Q6): dibaca dari konfigurasi WAJIB tanpa nilai bawaan bila sakelar menyala
//!   (proses tidak mulai bila kosong; pola KEPUTUSAN-568). Nilai usulan demo hanya di `.env.example`.
//! - Batas laju per akun di Valkey (`incr_with_ttl`, jendela tetap) sesudah sakelar dan sebelum validasi, database,
//!   dan OpenBao; Valkey tidak tersedia = pembatas dalam proses per replika (dicatat sekali per jendela).

use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use foundation::Uuid;
use observability::{ConfigError, EnvSource};
use std::fmt;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use valkey::Valkey;

/// Rute untuk log keamanan.
pub(super) const ROUTE_BOOKING: &str = "/patient/v1/consultation-bookings";

/// Nilai batas (semua wajib bila sakelar menyala).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsultationBookingLimits {
    /// Pesanan konsultasi menunggu bayar dengan penahanan aktif per akun pasien.
    pub unpaid_per_account: i64,
    /// Pesanan konsultasi menunggu bayar dengan penahanan aktif per akun + tenaga kesehatan.
    pub unpaid_per_health_worker: i64,
    /// Percobaan memesan per akun per jendela.
    pub attempts_per_window: u32,
    /// Panjang jendela batas laju.
    pub window: Duration,
    /// Jumlah pesanan berturut-turut tidak dibayar karena pasien yang memicu jeda.
    pub cooldown_after: u32,
    /// Lama jeda sejak kejadian terakhir.
    pub cooldown: Duration,
}

impl ConsultationBookingLimits {
    /// Memuat nilai wajib `CONSULTATION_BOOKING_*` (tanpa nilai bawaan, Q6). Kosong atau di luar rentang teknis =
    /// start gagal.
    pub fn load(env: &EnvSource) -> Result<Self, ConfigError> {
        fn ranged<T: PartialOrd + Copy>(name: &str, v: T, lo: T, hi: T) -> Result<T, ConfigError> {
            if v >= lo && v <= hi {
                Ok(v)
            } else {
                Err(ConfigError::invalid(name))
            }
        }
        const U: &str = "CONSULTATION_BOOKING_UNPAID_PER_ACCOUNT";
        const H: &str = "CONSULTATION_BOOKING_UNPAID_PER_HEALTH_WORKER";
        const A: &str = "CONSULTATION_BOOKING_ATTEMPTS_PER_WINDOW";
        const W: &str = "CONSULTATION_BOOKING_ATTEMPT_WINDOW_SECONDS";
        const N: &str = "CONSULTATION_BOOKING_COOLDOWN_AFTER";
        const C: &str = "CONSULTATION_BOOKING_COOLDOWN_SECONDS";
        let unpaid_per_account = ranged(U, env.required::<i64>(U)?, 1, 100)?;
        let unpaid_per_health_worker = ranged(H, env.required::<i64>(H)?, 1, unpaid_per_account)?;
        Ok(Self {
            unpaid_per_account,
            unpaid_per_health_worker,
            attempts_per_window: ranged(A, env.required::<u32>(A)?, 1, 10_000)?,
            window: Duration::from_secs(ranged(W, env.required::<u64>(W)?, 60, 86_400)?),
            cooldown_after: ranged(N, env.required::<u32>(N)?, 1, 100)?,
            cooldown: Duration::from_secs(ranged(C, env.required::<u64>(C)?, 60, 30 * 86_400)?),
        })
    }
}

/// Keputusan batas laju.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RateDecision {
    Allowed,
    Limited,
}

/// Batas laju per akun (Valkey; cadangan dalam proses).
pub(super) struct BookingRateLimiter {
    valkey: Option<Valkey>,
    budget: u32,
    window: Duration,
    fallback: RateLimiter<Uuid>,
    fallback_logged: Mutex<Option<Instant>>,
}

impl fmt::Debug for BookingRateLimiter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BookingRateLimiter")
            .field("distributed", &self.valkey.is_some())
            .field("budget", &self.budget)
            .finish_non_exhaustive()
    }
}

impl BookingRateLimiter {
    pub(super) fn new(valkey: Option<Valkey>, budget: u32, window: Duration) -> Self {
        Self {
            valkey,
            budget,
            window,
            fallback: RateLimiter::with_window(
                RateBudget {
                    per_source: budget,
                    global: u32::MAX,
                },
                window,
            ),
            fallback_logged: Mutex::new(None),
        }
    }

    fn fallback_decision(&self, account_id: Uuid) -> RateDecision {
        {
            let mut last = self
                .fallback_logged
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            if last.is_none_or(|t| now.saturating_duration_since(t) >= self.window) {
                *last = Some(now);
                // Batas cadangan per replika: batas efektif = nilai × jumlah replika selama Valkey mati.
                tracing::warn!(
                    route = ROUTE_BOOKING,
                    "consultation_booking_rate_limit_valkey_unavailable"
                );
            }
        }
        match self.fallback.check(account_id) {
            Verdict::Allowed => RateDecision::Allowed,
            Verdict::Limited { .. } => RateDecision::Limited,
        }
    }

    /// Menghitung satu percobaan memesan akun `account_id`.
    pub(super) async fn check(&self, account_id: Uuid) -> RateDecision {
        let Some(valkey) = &self.valkey else {
            return self.fallback_decision(account_id);
        };
        let key = format!("rs:rl:patient:consultation-booking:{account_id}");
        match valkey.incr_with_ttl(&key, self.window).await {
            Ok(n) if n > i64::from(self.budget) => RateDecision::Limited,
            Ok(_) => RateDecision::Allowed,
            Err(_) => self.fallback_decision(account_id),
        }
    }
}

/// Dependensi pemesanan konsultasi yang dirakit saat start.
pub struct ConsultationBooking {
    pub(super) enabled: bool,
    pub(super) keyring: Option<std::sync::Arc<dyn crypto::DataKeyring>>,
    pub(super) limits: Option<ConsultationBookingLimits>,
    pub(super) rate: Option<BookingRateLimiter>,
}

impl fmt::Debug for ConsultationBooking {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConsultationBooking")
            .field("enabled", &self.enabled)
            .field("limits", &self.limits)
            .finish_non_exhaustive()
    }
}

impl ConsultationBooking {
    /// Sakelar mati: semua pemesanan konsultasi `3213` tanpa efek (bawaan).
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            keyring: None,
            limits: None,
            rate: None,
        }
    }

    /// Sakelar menyala dengan keyring DEK (OpenBao Transit), penghitung batas laju Valkey (`None` = hanya pembatas
    /// dalam proses), dan nilai batas wajib.
    pub fn enabled(
        keyring: std::sync::Arc<dyn crypto::DataKeyring>,
        valkey: Option<Valkey>,
        limits: ConsultationBookingLimits,
    ) -> Self {
        Self {
            enabled: true,
            keyring: Some(keyring),
            rate: Some(BookingRateLimiter::new(
                valkey,
                limits.attempts_per_window,
                limits.window,
            )),
            limits: Some(limits),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo() -> Vec<(&'static str, &'static str)> {
        vec![
            ("CONSULTATION_BOOKING_UNPAID_PER_ACCOUNT", "2"),
            ("CONSULTATION_BOOKING_UNPAID_PER_HEALTH_WORKER", "1"),
            ("CONSULTATION_BOOKING_ATTEMPTS_PER_WINDOW", "20"),
            ("CONSULTATION_BOOKING_ATTEMPT_WINDOW_SECONDS", "3600"),
            ("CONSULTATION_BOOKING_COOLDOWN_AFTER", "3"),
            ("CONSULTATION_BOOKING_COOLDOWN_SECONDS", "7200"),
        ]
    }

    // trace: ADR-038 butir 13 (nilai wajib tanpa bawaan; Q6)
    #[test]
    fn limits_are_required_and_bounded() {
        let l = ConsultationBookingLimits::load(&EnvSource::from_pairs(demo())).unwrap();
        assert_eq!(l.unpaid_per_account, 2);
        assert_eq!(l.unpaid_per_health_worker, 1);
        assert_eq!(l.window, Duration::from_secs(3600));
        for missing in 0..6 {
            let mut v = demo();
            v.remove(missing);
            assert!(ConsultationBookingLimits::load(&EnvSource::from_pairs(v)).is_err());
        }
        let mut bad = demo();
        bad[1] = ("CONSULTATION_BOOKING_UNPAID_PER_HEALTH_WORKER", "3");
        assert!(ConsultationBookingLimits::load(&EnvSource::from_pairs(bad)).is_err());
        let mut bad = demo();
        bad[3] = ("CONSULTATION_BOOKING_ATTEMPT_WINDOW_SECONDS", "5");
        assert!(ConsultationBookingLimits::load(&EnvSource::from_pairs(bad)).is_err());
    }

    // trace: ADR-038 butir 13 (cadangan dalam proses saat Valkey tidak dipasang)
    #[tokio::test]
    async fn in_process_fallback_limits_per_account() {
        let l = BookingRateLimiter::new(None, 2, Duration::from_secs(3600));
        let a = Uuid::from_u128(1);
        assert_eq!(l.check(a).await, RateDecision::Allowed);
        assert_eq!(l.check(a).await, RateDecision::Allowed);
        assert_eq!(l.check(a).await, RateDecision::Limited);
        assert_eq!(l.check(Uuid::from_u128(2)).await, RateDecision::Allowed);
    }
}
