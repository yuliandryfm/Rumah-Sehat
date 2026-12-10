//! Batas laju dalam proses untuk endpoint publik (F1-T94/F1-T93; ADR-012 butir 3 "batas laju per sumber dan
//! batas laju global", ADR-027 butir 5, M-47 "anggaran batas laju publik terpisah dari API pasien").
//!
//! Jendela tetap 60 detik dengan dua anggaran: global (seluruh sumber) dan per sumber (alamat IP klien,
//! `http_support::ClientAddr`). Penghitung hanya di memori satu proses `api`; batas laju terdistribusi di
//! Valkey (ADR-007, ADR-025) dan batas per IP di Caddy belum terpasang, sehingga batas efektif = batas ini
//! dikali jumlah instans. Alamat klien = peer TCP, atau alamat dari `X-Forwarded-For` bila peer termasuk
//! `TRUSTED_PROXY_CIDRS` (KEPUTUSAN-400). Tanpa daftar itu di balik reverse proxy, "sumber" adalah proxy dan
//! anggaran per sumber praktis menjadi anggaran per proxy/BFF. Kunci IPv6 diagregasi per /64 ([`RateKey`],
//! KEPUTUSAN-402, TD-56): satu klien IPv6 biasanya memegang satu /64, sehingga berganti alamat di dalamnya tidak
//! memberi anggaran baru. Hanya kunci batas laju; `source_ip` audit tetap alamat penuh.
//!
//! Kunci sumber bawaan adalah alamat IP; pembatas yang sama dipakai dengan kunci ID akun untuk batas laju per
//! pengguna terautentikasi (F1-T109, KEPUTUSAN-389: pengajuan ulang verifikasi perusahaan per akun HR).
//!
//! Durasi diukur dengan `Instant` (monotonik), bukan jam dinding (coding-standards §5.7 membolehkan
//! `Instant::now` untuk durasi).

use std::collections::HashMap;
use std::hash::Hash;
use std::net::{IpAddr, Ipv6Addr};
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
struct Window<K> {
    started: Instant,
    global: u32,
    sources: HashMap<K, u32>,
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

/// Panjang prefiks agregasi kunci batas laju IPv6 (KEPUTUSAN-402).
pub const IPV6_RATE_KEY_PREFIX: u8 = 64;

/// Kunci sumber batas laju. [`RateKey::rate_key`] dipanggil sebelum menghitung, sehingga semua sumber yang
/// dianggap satu pemilik berbagi satu penghitung.
pub trait RateKey: Eq + Hash {
    /// Kunci yang dihitung.
    fn rate_key(self) -> Self;
}

/// Alamat IP klien: IPv4 apa adanya, IPv6 dinolkan di luar /64 ([`IPV6_RATE_KEY_PREFIX`]).
impl RateKey for Option<IpAddr> {
    fn rate_key(self) -> Self {
        self.map(|ip| match ip.to_canonical() {
            IpAddr::V6(a) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(IPV6_RATE_KEY_PREFIX))
                    .unwrap_or(0);
                IpAddr::V6(Ipv6Addr::from(u128::from(a) & mask))
            }
            v4 => v4,
        })
    }
}

/// ID akun (KEPUTUSAN-389): apa adanya.
impl RateKey for foundation::Uuid {
    fn rate_key(self) -> Self {
        self
    }
}

/// Kunci numerik (test): apa adanya.
impl RateKey for u128 {
    fn rate_key(self) -> Self {
        self
    }
}

/// Pembatas jendela tetap; aman dibagi antar-thread. `K` = kunci sumber (bawaan: alamat IP klien).
#[derive(Debug)]
pub struct RateLimiter<K = Option<IpAddr>> {
    budget: RateBudget,
    length: Duration,
    window: Mutex<Window<K>>,
}

impl<K: RateKey> RateLimiter<K> {
    /// Pembatas baru. Anggaran 0 menolak semua permintaan (gagal-tertutup).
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
    pub fn check(&self, source: K) -> Verdict {
        self.check_at(source, Instant::now())
    }

    /// Mencatat satu permintaan pada instan `now` (untuk test).
    pub fn check_at(&self, source: K, now: Instant) -> Verdict {
        let source = source.rate_key();
        // Mutex yang teracuni tetap dipakai: isinya hanya penghitung, tidak ada invarian yang rusak.
        let mut w = self.window.lock().unwrap_or_else(|e| e.into_inner());
        if now.saturating_duration_since(w.started) >= self.length {
            w.started = now;
            w.global = 0;
            w.sources.clear();
            w.overflow = 0;
        }
        let tracked = w.sources.len() < MAX_TRACKED_SOURCES || w.sources.contains_key(&source);
        let per_source = if tracked {
            let c = w.sources.entry(source).or_insert(0);
            *c = c.saturating_add(1);
            *c
        } else {
            w.overflow = w.overflow.saturating_add(1);
            w.overflow
        };
        // Per sumber dulu: permintaan yang sudah ditolak per sumber tidak ikut menghabiskan anggaran global, jadi
        // satu sumber yang membanjiri tidak dapat membuat sumber lain ikut ditolak (review keamanan CR-057 Paket 2,
        // ADR-033 butir 4).
        if per_source > self.budget.per_source {
            return Verdict::Limited {
                first: per_source == self.budget.per_source.saturating_add(1),
            };
        }
        w.global = w.global.saturating_add(1);
        if w.global > self.budget.global {
            Verdict::Limited {
                first: w.global == self.budget.global.saturating_add(1),
            }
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

    // trace: ADR-033 butir 4 (review keamanan CR-057 Paket 2: banjir satu sumber tidak menghabiskan anggaran global)
    #[test]
    fn requests_refused_per_source_do_not_consume_the_global_budget() {
        let l = RateLimiter::new(RateBudget {
            per_source: 120,
            global: 1_200,
        });
        let t = Instant::now();
        for _ in 0..5_000 {
            let _ = l.check_at(ip(1), t);
        }
        assert_eq!(l.check_at(ip(1), t), Verdict::Limited { first: false });
        for _ in 0..120 {
            assert_eq!(l.check_at(ip(2), t), Verdict::Allowed);
        }
        assert_eq!(l.check_at(ip(2), t), Verdict::Limited { first: true });
        // Sumber ketiga masih dilayani: global baru terpakai 120 + 1 dari 1.200.
        assert_eq!(l.check_at(ip(3), t), Verdict::Allowed);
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
        let l: RateLimiter = RateLimiter::new(RateBudget {
            per_source: 0,
            global: 0,
        });
        assert!(matches!(l.check(None), Verdict::Limited { .. }));
    }

    // trace: KEPUTUSAN-402, TD-56: alamat IPv6 dalam /64 yang sama berbagi anggaran; /64 lain dan IPv4 terpisah
    #[test]
    fn ipv6_sources_share_budget_per_slash_64() {
        let l = RateLimiter::new(RateBudget {
            per_source: 2,
            global: 100,
        });
        let t = Instant::now();
        let v6 = |s: &str| Some(s.parse::<IpAddr>().unwrap());
        assert_eq!(l.check_at(v6("2001:db8:1:2::1"), t), Verdict::Allowed);
        assert_eq!(l.check_at(v6("2001:db8:1:2:ffff::9"), t), Verdict::Allowed);
        assert_eq!(
            l.check_at(v6("2001:db8:1:2:abcd:1234:5678:9abc"), t),
            Verdict::Limited { first: true }
        );
        assert_eq!(l.check_at(v6("2001:db8:1:3::1"), t), Verdict::Allowed);
        // IPv4 tidak diagregasi; IPv4 yang dipetakan IPv6 sama dengan IPv4-nya.
        assert_eq!(l.check_at(v6("198.51.100.1"), t), Verdict::Allowed);
        assert_eq!(l.check_at(v6("198.51.100.2"), t), Verdict::Allowed);
        assert_eq!(l.check_at(v6("::ffff:198.51.100.1"), t), Verdict::Allowed);
        assert_eq!(
            l.check_at(v6("198.51.100.1"), t),
            Verdict::Limited { first: true }
        );
        assert_eq!(v6("2001:db8:1:2:abcd::1").rate_key(), v6("2001:db8:1:2::"));
        assert_eq!(None::<IpAddr>.rate_key(), None);
    }

    // trace: F1-T109 KEPUTUSAN-389: kunci ID akun (batas per pengguna terautentikasi) memakai anggaran yang sama.
    #[test]
    fn account_keyed_budget_is_per_account() {
        let l: RateLimiter<u128> = RateLimiter::new(RateBudget {
            per_source: 1,
            global: 100,
        });
        let t = Instant::now();
        assert_eq!(l.check_at(1, t), Verdict::Allowed);
        assert_eq!(l.check_at(1, t), Verdict::Limited { first: true });
        assert_eq!(l.check_at(2, t), Verdict::Allowed);
    }
}
