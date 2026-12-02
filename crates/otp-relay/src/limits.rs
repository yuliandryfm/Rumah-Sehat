//! Batas laju di memori per host (ADR-032 butir 5), jendela geser.
//!
//! Kunci akun dan nomor adalah HMAC-SHA256 dengan kunci acak per proses, sehingga peta tidak memuat nomor. Semua
//! batas diperiksa dulu baru dicatat: permintaan yang ditolak tidak menghabiskan kuota lain. Waktu monoton
//! (`tokio::time::Instant`).
//!
//! Anggaran per nomor dipisah per kelas (KEPUTUSAN-785, temuan S1 review keamanan d3ae443): `enroll` (nomor belum
//! terverifikasi) dan `login`/`reset` (nomor terverifikasi). Kiriman `enroll` dari akun mana pun tidak mengurangi
//! kuota login pemilik nomor.

use crate::mac::frame;
use crypto::{CryptoError, HmacSha256Key, SHA256_LEN, fill_random};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::Duration;
use tokio::time::Instant;

/// Jendela per akun.
pub const ACCOUNT_WINDOW: Duration = Duration::from_secs(15 * 60);
/// Jendela per nomor dan per nomor berbeda.
pub const NUMBER_WINDOW: Duration = Duration::from_secs(24 * 3600);
/// Jendela global.
pub const GLOBAL_WINDOW: Duration = Duration::from_secs(60);
/// Kunci paling banyak di memori per peta; penuh = ditolak sementara (gagal-tertutup).
pub const MAX_TRACKED: usize = 50_000;

/// Angka batas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitSettings {
    /// Kirim per akun per 15 menit.
    pub per_account: usize,
    /// Kirim per nomor per 24 jam, per kelas (`enroll` terpisah dari `login`/`reset`).
    pub per_number: usize,
    /// Nomor berbeda per akun per 24 jam (pendaftaran dan ubah nomor).
    pub numbers_per_account: usize,
    /// Anggaran global per menit.
    pub global_per_minute: usize,
}

/// Keputusan batas laju.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Boleh; sudah dicatat.
    Allow,
    /// Ditolak; coba lagi setelah sekian detik (minimal 1).
    Limited(u64),
    /// Pelacak penuh atau kunci rusak: gagal sementara.
    Busy,
}

type Key = [u8; SHA256_LEN];
type Log = VecDeque<Instant>;

#[derive(Default)]
struct State {
    global: Log,
    accounts: HashMap<Key, Log>,
    numbers: HashMap<Key, Log>,
    enrolled: HashMap<Key, VecDeque<(Key, Instant)>>,
}

/// Pembatas laju bersama semua permintaan.
pub struct RateLimiter {
    key: HmacSha256Key,
    settings: LimitSettings,
    state: Mutex<State>,
}

impl std::fmt::Debug for RateLimiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RateLimiter({:?})", self.settings)
    }
}

fn expire(log: &mut Log, now: Instant, window: Duration) {
    while log
        .front()
        .is_some_and(|t| now.duration_since(*t) >= window)
    {
        log.pop_front();
    }
}

/// Detik sampai catatan tertua keluar jendela, dibulatkan ke atas.
fn wait(oldest: Instant, now: Instant, window: Duration) -> u64 {
    let left = window.saturating_sub(now.duration_since(oldest));
    (left.as_secs() + u64::from(left.subsec_nanos() > 0)).max(1)
}

/// Detik tunggu bila log sudah memuat `max` catatan di dalam jendela.
fn over(log: Option<&mut Log>, now: Instant, window: Duration, max: usize) -> Option<u64> {
    let log = log?;
    expire(log, now, window);
    if log.len() < max {
        return None;
    }
    log.front().map(|t| wait(*t, now, window))
}

fn has_room<V>(
    map: &mut HashMap<Key, V>,
    key: &Key,
    keep: impl FnMut(&Key, &mut V) -> bool,
) -> bool {
    if map.contains_key(key) || map.len() < MAX_TRACKED {
        return true;
    }
    map.retain(keep);
    map.len() < MAX_TRACKED
}

impl RateLimiter {
    /// Membuat pembatas dengan kunci acak baru.
    pub fn new(settings: LimitSettings) -> Result<Self, CryptoError> {
        let mut seed = [0u8; 32];
        fill_random(&mut seed)?;
        let key = HmacSha256Key::new(&seed);
        seed.fill(0);
        Ok(Self {
            key: key?,
            settings,
            state: Mutex::new(State::default()),
        })
    }

    /// Memeriksa semua batas lalu mencatat bila lolos. `binds_number` = pendaftaran atau ubah nomor.
    pub fn check(&self, realm: &str, account: &str, number: &str, binds_number: bool) -> Decision {
        let now = Instant::now();
        let s = self.settings;
        let account = self
            .key
            .sign(&frame(&[b"account", realm.as_bytes(), account.as_bytes()]));
        // Kelas anggaran per nomor: pendaftaran terpisah dari login/reset (S1). `enrolled` memakai kunci kelas
        // pendaftaran, satu-satunya kelas yang mengisi peta itu.
        let class: &[u8] = if binds_number { b"enroll" } else { b"verified" };
        let number = self
            .key
            .sign(&frame(&[b"number", class, number.as_bytes()]));
        let Ok(mut guard) = self.state.lock() else {
            return Decision::Busy;
        };
        let st = &mut *guard;

        let mut blocked = [
            over(
                st.accounts.get_mut(&account),
                now,
                ACCOUNT_WINDOW,
                s.per_account,
            ),
            over(
                st.numbers.get_mut(&number),
                now,
                NUMBER_WINDOW,
                s.per_number,
            ),
            over(
                Some(&mut st.global),
                now,
                GLOBAL_WINDOW,
                s.global_per_minute,
            ),
        ]
        .into_iter()
        .flatten()
        .max();
        if binds_number && let Some(seen) = st.enrolled.get_mut(&account) {
            seen.retain(|(_, t)| now.duration_since(*t) < NUMBER_WINDOW);
            if !seen.iter().any(|(k, _)| *k == number)
                && seen.len() >= s.numbers_per_account
                && let Some((_, oldest)) = seen.front()
            {
                blocked = blocked.max(Some(wait(*oldest, now, NUMBER_WINDOW)));
            }
        }
        if let Some(retry) = blocked {
            return Decision::Limited(retry);
        }

        let fresh = |w: Duration| {
            move |_: &Key, l: &mut Log| l.back().is_some_and(|t| now.duration_since(*t) < w)
        };
        if !has_room(&mut st.accounts, &account, fresh(ACCOUNT_WINDOW))
            || !has_room(&mut st.numbers, &number, fresh(NUMBER_WINDOW))
            || (binds_number
                && !has_room(&mut st.enrolled, &account, |_, l| {
                    l.iter()
                        .any(|(_, t)| now.duration_since(*t) < NUMBER_WINDOW)
                }))
        {
            return Decision::Busy;
        }
        st.global.push_back(now);
        st.accounts.entry(account).or_default().push_back(now);
        st.numbers.entry(number).or_default().push_back(now);
        if binds_number {
            let seen = st.enrolled.entry(account).or_default();
            if !seen.iter().any(|(k, _)| *k == number) {
                seen.push_back((number, now));
            }
        }
        Decision::Allow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: &str = "+6281234567890";

    fn limiter(a: usize, n: usize, d: usize, g: usize) -> RateLimiter {
        RateLimiter::new(LimitSettings {
            per_account: a,
            per_number: n,
            numbers_per_account: d,
            global_per_minute: g,
        })
        .unwrap()
    }

    fn num(i: usize) -> String {
        format!("+6281234567{i:03}")
    }

    // trace: ADR-032 butir 5 (batas per akun, jendela geser)
    #[tokio::test(start_paused = true)]
    async fn account_limit_slides() {
        let l = limiter(5, 100, 100, 100);
        for i in 0..5 {
            assert_eq!(l.check("korporat", "a", N, false), Decision::Allow, "{i}");
            tokio::time::advance(Duration::from_secs(60)).await;
        }
        assert_eq!(l.check("korporat", "a", N, false), Decision::Limited(600));
        // Akun lain dan realm lain terpisah.
        assert_eq!(l.check("korporat", "b", N, false), Decision::Allow);
        assert_eq!(l.check("lain", "a", N, false), Decision::Allow);
        tokio::time::advance(Duration::from_secs(600)).await;
        assert_eq!(l.check("korporat", "a", N, false), Decision::Allow);
        // Hanya satu catatan keluar jendela: permintaan berikutnya tetap ditolak.
        assert!(matches!(
            l.check("korporat", "a", N, false),
            Decision::Limited(_)
        ));
    }

    // trace: ADR-032 butir 5 (batas per nomor lintas akun, 24 jam)
    #[tokio::test(start_paused = true)]
    async fn number_limit_spans_accounts() {
        let l = limiter(100, 10, 100, 1000);
        for i in 0..10 {
            assert_eq!(
                l.check("korporat", &format!("a{i}"), N, false),
                Decision::Allow
            );
        }
        assert_eq!(
            l.check("korporat", "lain", N, false),
            Decision::Limited(86_400)
        );
        tokio::time::advance(NUMBER_WINDOW).await;
        assert_eq!(l.check("korporat", "lain", N, false), Decision::Allow);
    }

    // trace: ADR-032 butir 5 (3 nomor berbeda per akun per 24 jam)
    #[tokio::test(start_paused = true)]
    async fn fourth_distinct_number_is_refused_without_consuming_quota() {
        let l = limiter(100, 100, 3, 1000);
        for i in 0..3 {
            assert_eq!(l.check("korporat", "a", &num(i), true), Decision::Allow);
        }
        assert!(matches!(
            l.check("korporat", "a", &num(3), true),
            Decision::Limited(_)
        ));
        // Nomor yang sudah tercatat tetap boleh; penolakan tidak mencatat nomor keempat.
        assert_eq!(l.check("korporat", "a", &num(1), true), Decision::Allow);
        assert_eq!(l.check("korporat", "b", &num(3), true), Decision::Allow);
        tokio::time::advance(NUMBER_WINDOW).await;
        assert_eq!(l.check("korporat", "a", &num(3), true), Decision::Allow);
    }

    #[tokio::test(start_paused = true)]
    async fn global_budget_refuses_and_refused_requests_consume_nothing() {
        let l = limiter(1, 100, 100, 1);
        assert_eq!(l.check("korporat", "a", N, false), Decision::Allow);
        for _ in 0..20 {
            assert_eq!(l.check("korporat", "b", N, false), Decision::Limited(60));
        }
        tokio::time::advance(GLOBAL_WINDOW).await;
        assert_eq!(l.check("korporat", "b", N, false), Decision::Allow);
    }

    // trace: KEPUTUSAN-785 (S1: anggaran per nomor dipisah enroll vs login/reset)
    #[tokio::test(start_paused = true)]
    async fn enroll_budget_is_separate_from_login_and_reset() {
        let l = limiter(100, 10, 100, 1000);
        for i in 0..10 {
            assert_eq!(
                l.check("korporat", &format!("p{i}"), N, true),
                Decision::Allow
            );
        }
        assert_eq!(
            l.check("korporat", "p10", N, true),
            Decision::Limited(86_400)
        );
        // Kuota login/reset pemilik nomor utuh: 10 kiriman.
        for i in 0..10 {
            assert_eq!(
                l.check("korporat", &format!("hr{i}"), N, false),
                Decision::Allow
            );
        }
        // login dan reset berbagi satu kelas.
        assert_eq!(
            l.check("korporat", "hr", N, false),
            Decision::Limited(86_400)
        );
    }

    #[test]
    fn debug_has_no_numbers() {
        let l = limiter(1, 1, 1, 1);
        assert_eq!(l.check("korporat", "akun-uji", N, true), Decision::Allow);
        let d = format!("{l:?}");
        assert!(!d.contains("8123") && !d.contains("akun-uji"));
    }
}
