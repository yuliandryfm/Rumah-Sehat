//! Batas laju dalam proses untuk endpoint publik (F1-T94/F1-T93; ADR-012 butir 3 "batas laju per sumber dan
//! batas laju global", ADR-027 butir 5, M-47 "anggaran batas laju publik terpisah dari API pasien").
//!
//! Jendela tetap (bawaan 60 detik; pendaftaran 60 menit, F1-T50) dengan dua anggaran: global (seluruh sumber) dan per sumber (alamat IP peer TCP,
//! `http_support::ClientAddr`). Penghitung hanya di memori satu proses `api`; batas laju terdistribusi di
//! Valkey (ADR-007, ADR-025) dan batas per IP di Caddy belum terpasang, sehingga batas efektif = batas ini
//! dikali jumlah instans. Di balik reverse proxy, "sumber" adalah proxy (IP klien asli `[TIDAK DIKETAHUI]`,
//! PT-39), jadi anggaran per sumber praktis menjadi anggaran per proxy/BFF situs.
//!
//! Durasi diukur dengan `Instant` (monotonik), bukan jam dinding (coding-standards §5.7 membolehkan
//! `Instant::now` untuk durasi).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Panjang jendela.
pub const WINDOW: Duration = Duration::from_secs(60);
/// Batas jumlah sumber yang dilacak per jendela; sumber berikutnya berbagi satu ember luapan, sehingga
/// memori tetap terbatas walau banyak alamat berbeda.
pub const MAX_TRACKED_SOURCES: usize = 50_000;

/// Anggaran per jendela 60 detik.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateBudget {
    /// Permintaan per sumber per menit.
    pub per_source: u32,
    /// Permintaan seluruh sumber per menit.
    pub global: u32,
}

#[derive(Debug)]
struct Window {
    started: Instant,
    global: u32,
    sources: HashMap<Option<IpAddr>, u32>,
    overflow: u32,
}

/// Hasil pemeriksaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Diteruskan.
    Allowed,
    /// Ditolak (429). `first` = penolakan pertama sumber/global ini di jendela berjalan (untuk security log
    /// sekali per jendela, bukan per permintaan).
    Limited {
        /// Penolakan pertama di jendela ini.
        first: bool,
    },
}

/// Pembatas jendela tetap; aman dibagi antar-thread.
#[derive(Debug)]
pub struct RateLimiter {
    budget: RateBudget,
    length: Duration,
    window: Mutex<Window>,
}

impl RateLimiter {
    /// Pembatas baru berjendela [`WINDOW`] (60 detik). Anggaran 0 menolak semua permintaan (gagal-tertutup).
    pub fn new(budget: RateBudget) -> Self {
        Self::with_window(budget, WINDOW)
    }

    /// Pembatas dengan panjang jendela `length` (mis. 60 menit untuk pendaftaran dan kirim ulang verifikasi,
    /// US-101 AC2b). Anggaran berlaku per jendela.
    pub fn with_window(budget: RateBudget, length: Duration) -> Self {
        Self {
            budget,
            length,
            window: Mutex::new(Window {
                started: Instant::now(),
                global: 0,
                sources: HashMap::new(),
                overflow: 0,
            }),
        }
    }

    /// Anggaran.
    pub fn budget(&self) -> RateBudget {
        self.budget
    }

    /// Mencatat satu permintaan dari `source` sekarang.
    pub fn check(&self, source: Option<IpAddr>) -> Verdict {
        self.check_at(source, Instant::now())
    }

    /// Mencatat satu permintaan pada instan `now` (untuk test).
    pub fn check_at(&self, source: Option<IpAddr>, now: Instant) -> Verdict {
        // Mutex yang teracuni tetap dipakai: isinya hanya penghitung, tidak ada invarian yang rusak.
        let mut w = self.window.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_duration_since(w.started) >= self.length {
            w.started = now;
            w.global = 0;
            w.sources.clear();
            w.overflow = 0;
        }
        w.global = w.global.saturating_add(1);
        let tracked = w.sources.len() < MAX_TRACKED_SOURCES || w.sources.contains_key(&source);
        let per_source = if tracked {
            let c = w.sources.entry(source).or_insert(0);
            *c = c.saturating_add(1);
            *c
        } else {
            w.overflow = w.overflow.saturating_add(1);
            w.overflow
        };
        let over_global = w.global > self.budget.global;
        let over_source = per_source > self.budget.per_source;
        if over_global || over_source {
            let first = (over_global && w.global == self.budget.global.saturating_add(1))
                || (over_source && per_source == self.budget.per_source.saturating_add(1));
            Verdict::Limited { first }
        } else {
            Verdict::Allowed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn ip(n: u8) -> Option<IpAddr> {
        Some(IpAddr::V4(Ipv4Addr::new(10, 0, 0, n)))
    }

    #[test]
    fn per_source_budget_resets_after_window() {
        let l = RateLimiter::new(RateBudget {
            per_source: 2,
            global: 100,
        });
        let t = Instant::now();
        assert_eq!(l.check_at(ip(1), t), Verdict::Allowed);
        assert_eq!(l.check_at(ip(1), t), Verdict::Allowed);
        assert_eq!(l.check_at(ip(1), t), Verdict::Limited { first: true });
        assert_eq!(l.check_at(ip(1), t), Verdict::Limited { first: false });
        // Sumber lain tidak terpengaruh.
        assert_eq!(l.check_at(ip(2), t), Verdict::Allowed);
        assert_eq!(l.check_at(ip(1), t + WINDOW), Verdict::Allowed);
    }

    #[test]
    fn global_budget_limits_all_sources() {
        let l = RateLimiter::new(RateBudget {
            per_source: 100,
            global: 3,
        });
        let t = Instant::now();
        for n in 1..=3 {
            assert_eq!(l.check_at(ip(n), t), Verdict::Allowed);
        }
        assert_eq!(l.check_at(ip(4), t), Verdict::Limited { first: true });
        assert_eq!(l.check_at(None, t), Verdict::Limited { first: false });
    }

    #[test]
    fn custom_window_holds_budget_for_its_length() {
        let l = RateLimiter::with_window(
            RateBudget {
                per_source: 1,
                global: 100,
            },
            Duration::from_secs(3600),
        );
        let t = Instant::now();
        assert_eq!(l.check_at(ip(1), t), Verdict::Allowed);
        assert!(matches!(
            l.check_at(ip(1), t + WINDOW),
            Verdict::Limited { .. }
        ));
        assert_eq!(
            l.check_at(ip(1), t + Duration::from_secs(3600)),
            Verdict::Allowed
        );
    }

    #[test]
    fn zero_budget_denies_everything() {
        let l = RateLimiter::new(RateBudget {
            per_source: 0,
            global: 0,
        });
        assert!(matches!(l.check(None), Verdict::Limited { .. }));
    }
}
