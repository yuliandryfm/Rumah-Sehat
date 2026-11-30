//! Batas laju terdistribusi pendaftaran pasien dan kirim ulang verifikasi (F1-T50/F1-T51; US-101 AC2b "lebih dari 30
//! permintaan per 60 menit dari satu alamat IP dijawab `4290001`"; review keamanan S2, KEPUTUSAN-497).
//!
//! Penghitung jendela tetap di Valkey (`incr_with_ttl`, pola kuota email `quota.rs`), sehingga batas berlaku untuk
//! semua instans `api`. Tiga lapis per rute:
//! 1. per sumber: alamat IPv4, atau IPv6 dinolkan di luar /64 (satu klien biasanya memegang satu /64);
//! 2. per awalan IPv6 /48 (satu situs biasanya memegang satu /48, sehingga satu pemilik /48 tidak dapat berganti
//!    /64 untuk mendapat anggaran baru tanpa batas);
//! 3. global seluruh sumber.
//!
//! Penghitung global hanya dinaikkan bila lapis 1 dan 2 lolos, sehingga satu sumber atau satu /48 yang ditolak tidak
//! menghabiskan anggaran global dan mengunci pendaftaran untuk semua orang. Saat anggaran global terlampaui,
//! peringatan keamanan dicatat sekali per jendela ([`Scope::Global`]).
//!
//! Valkey tidak tersedia: jatuh ke pembatas dalam proses (per sumber saja, anggaran global tidak berlaku), dan
//! kejadiannya dicatat; endpoint tetap melayani. Semua anggaran dan panjang jendela dapat diatur lewat konfigurasi
//! ([`RateLimitSettings`]).

use crate::rate_limit::{RateBudget, RateLimiter, Verdict};
use std::net::{IpAddr, Ipv6Addr};
use std::time::Duration;
use valkey::Valkey;

/// Panjang awalan IPv6 lapis kedua.
pub const IPV6_AGGREGATE_PREFIX: u8 = 48;

/// Anggaran per jendela (bawaan 60 menit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimitSettings {
    /// Permintaan per sumber (IPv4 atau IPv6 /64) per jendela.
    pub per_source: u32,
    /// Permintaan per awalan IPv6 /48 per jendela.
    pub per_prefix48: u32,
    /// Permintaan seluruh sumber per jendela (seluruh instans).
    pub global: u32,
    /// Panjang jendela.
    pub window: Duration,
}

impl RateLimitSettings {
    /// Bawaan: 30 per sumber per 60 menit (angka PRD AC2b untuk kirim ulang; untuk pendaftaran angka teknis),
    /// 300 per /48, 3.000 global.
    pub const DEFAULT: Self = Self {
        per_source: 30,
        per_prefix48: 300,
        global: 3_000,
        window: Duration::from_secs(3600),
    };
}

impl RateLimitSettings {
    /// Memuat dari sumber (`PATIENT_REGISTRATION_RATE_PER_SOURCE`, `_PER_PREFIX48`, `_GLOBAL`, `_WINDOW_SECS`);
    /// bawaan [`Self::DEFAULT`]. Anggaran 0, urutan per sumber <= per /48 <= global yang dilanggar, atau jendela di
    /// luar 60..=86400 detik menggagalkan start.
    pub fn load(env: &observability::EnvSource) -> Result<Self, observability::ConfigError> {
        let d = Self::DEFAULT;
        let s = Self {
            per_source: env.optional_or("PATIENT_REGISTRATION_RATE_PER_SOURCE", d.per_source)?,
            per_prefix48: env
                .optional_or("PATIENT_REGISTRATION_RATE_PER_PREFIX48", d.per_prefix48)?,
            global: env.optional_or("PATIENT_REGISTRATION_RATE_GLOBAL", d.global)?,
            window: Duration::from_secs(
                env.optional_or("PATIENT_REGISTRATION_RATE_WINDOW_SECS", d.window.as_secs())?,
            ),
        };
        let ok = s.per_source > 0
            && s.per_prefix48 >= s.per_source
            && s.global >= s.per_prefix48
            && (60..=86_400).contains(&s.window.as_secs());
        if ok {
            Ok(s)
        } else {
            Err(observability::ConfigError::invalid(
                "PATIENT_REGISTRATION_RATE_*",
            ))
        }
    }
}

/// Lapis yang menolak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Sumber (IPv4 atau IPv6 /64).
    Source,
    /// Awalan IPv6 /48.
    Prefix48,
    /// Seluruh sumber.
    Global,
}

/// Hasil pemeriksaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Diteruskan.
    Allowed,
    /// Ditolak (429). `first` = penolakan pertama lapis itu di jendela berjalan.
    Limited {
        /// Lapis yang menolak.
        scope: Scope,
        /// Penolakan pertama di jendela ini.
        first: bool,
    },
}

/// Pembatas laju satu rute.
pub struct DistributedLimiter {
    route: &'static str,
    settings: RateLimitSettings,
    valkey: Option<Valkey>,
    fallback: RateLimiter,
}

impl std::fmt::Debug for DistributedLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DistributedLimiter")
            .field("route", &self.route)
            .field("settings", &self.settings)
            .field("distributed", &self.valkey.is_some())
            .finish_non_exhaustive()
    }
}

/// IPv6 dinolkan di luar `prefix` bit; IPv4 apa adanya.
fn mask(ip: IpAddr, prefix: u8) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(a) => {
            let m = u128::MAX.checked_shl(128 - u32::from(prefix)).unwrap_or(0);
            IpAddr::V6(Ipv6Addr::from(u128::from(a) & m))
        }
        v4 => v4,
    }
}

impl DistributedLimiter {
    /// Pembatas untuk `route`. `valkey` `None` = hanya pembatas dalam proses (test, lokal).
    pub fn new(route: &'static str, settings: RateLimitSettings, valkey: Option<Valkey>) -> Self {
        Self {
            route,
            settings,
            valkey,
            fallback: RateLimiter::with_window(
                RateBudget {
                    per_source: settings.per_source,
                    global: u32::MAX,
                },
                settings.window,
            ),
        }
    }

    fn key(&self, part: &str) -> String {
        format!("rs:rl:patient:{}:{}", self.route, part)
    }

    async fn count(
        valkey: &Valkey,
        key: &str,
        window: Duration,
        limit: u32,
    ) -> Option<(bool, bool)> {
        let n = valkey.incr_with_ttl(key, window).await.ok()?;
        let limit = i64::from(limit);
        Some((n > limit, n == limit + 1))
    }

    /// Memeriksa dan menghitung satu permintaan dari `ip` (`None` = alamat tidak diketahui, satu ember).
    pub async fn check(&self, ip: Option<IpAddr>) -> Decision {
        let Some(valkey) = &self.valkey else {
            return self.fallback_decision(ip);
        };
        let w = self.settings.window;
        let source = ip.map_or_else(
            || "none".to_string(),
            |a| mask(a, crate::rate_limit::IPV6_RATE_KEY_PREFIX).to_string(),
        );
        let Some((limited, first)) = Self::count(
            valkey,
            &self.key(&format!("src:{source}")),
            w,
            self.settings.per_source,
        )
        .await
        else {
            return self.valkey_down(ip);
        };
        if limited {
            return Decision::Limited {
                scope: Scope::Source,
                first,
            };
        }
        if let Some(a) = ip.map(|a| a.to_canonical()).filter(IpAddr::is_ipv6) {
            let p48 = mask(a, IPV6_AGGREGATE_PREFIX);
            let Some((limited, first)) = Self::count(
                valkey,
                &self.key(&format!("p48:{p48}")),
                w,
                self.settings.per_prefix48,
            )
            .await
            else {
                return self.valkey_down(ip);
            };
            if limited {
                return Decision::Limited {
                    scope: Scope::Prefix48,
                    first,
                };
            }
        }
        let Some((limited, first)) =
            Self::count(valkey, &self.key("global"), w, self.settings.global).await
        else {
            return self.valkey_down(ip);
        };
        if limited {
            if first {
                observability::security::rate_limit_global_exceeded(self.route);
            }
            return Decision::Limited {
                scope: Scope::Global,
                first,
            };
        }
        Decision::Allowed
    }

    fn valkey_down(&self, ip: Option<IpAddr>) -> Decision {
        tracing::warn!(route = self.route, "patient_rate_limit_valkey_unavailable");
        self.fallback_decision(ip)
    }

    fn fallback_decision(&self, ip: Option<IpAddr>) -> Decision {
        match self.fallback.check(ip) {
            Verdict::Allowed => Decision::Allowed,
            Verdict::Limited { first } => Decision::Limited {
                scope: Scope::Source,
                first,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-101 AC2b (agregasi IPv6 /48 dan /64)
    #[test]
    fn ipv6_is_masked_by_prefix_and_ipv4_is_kept() {
        let a: IpAddr = "2001:db8:1:2:abcd::1".parse().unwrap();
        assert_eq!(mask(a, 64).to_string(), "2001:db8:1:2::");
        assert_eq!(mask(a, 48).to_string(), "2001:db8:1::");
        let v4: IpAddr = "203.0.113.7".parse().unwrap();
        assert_eq!(mask(v4, 48), v4);
        // IPv4-mapped IPv6 dihitung sebagai IPv4.
        let mapped: IpAddr = "::ffff:203.0.113.7".parse().unwrap();
        assert_eq!(mask(mapped, 48), v4);
    }

    #[test]
    fn settings_load_defaults_overrides_and_reject_inconsistent_values() {
        use observability::EnvSource;
        assert_eq!(
            RateLimitSettings::load(&EnvSource::from_pairs([])).unwrap(),
            RateLimitSettings::DEFAULT
        );
        let s = RateLimitSettings::load(&EnvSource::from_pairs([
            ("PATIENT_REGISTRATION_RATE_PER_SOURCE", "5"),
            ("PATIENT_REGISTRATION_RATE_PER_PREFIX48", "50"),
            ("PATIENT_REGISTRATION_RATE_GLOBAL", "500"),
            ("PATIENT_REGISTRATION_RATE_WINDOW_SECS", "600"),
        ]))
        .unwrap();
        assert_eq!((s.per_source, s.per_prefix48, s.global), (5, 50, 500));
        assert_eq!(s.window, Duration::from_secs(600));
        for bad in [
            [("PATIENT_REGISTRATION_RATE_PER_SOURCE", "0")],
            [("PATIENT_REGISTRATION_RATE_GLOBAL", "10")],
            [("PATIENT_REGISTRATION_RATE_WINDOW_SECS", "5")],
            [("PATIENT_REGISTRATION_RATE_PER_SOURCE", "abc")],
        ] {
            assert!(RateLimitSettings::load(&EnvSource::from_pairs(bad)).is_err());
        }
    }

    #[test]
    fn defaults_follow_the_prd_figure_for_resend() {
        assert_eq!(RateLimitSettings::DEFAULT.per_source, 30);
        assert_eq!(RateLimitSettings::DEFAULT.window, Duration::from_secs(3600));
    }
}
