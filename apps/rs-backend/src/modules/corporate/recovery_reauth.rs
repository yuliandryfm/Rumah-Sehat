//! Autentikasi ulang untuk aksi berisiko di modul korporat (A32-T13b, KEPUTUSAN-910; ADR-011 butir 9: "backend memeriksa waktu
//! autentikasi terakhir di token"). Pemakaian pertama: jawaban rekan HR atas permintaan pemulihan akses.
//!
//! Aturan (rancangan A32-T13 R2.11 F14): klaim `auth_time` wajib ada, tidak lebih tua dari [`REAUTH_WINDOW`], dan
//! tidak lebih dari [`REAUTH_CLOCK_SKEW`] di masa depan. Pelanggaran apa pun = [`ReauthRequired`] (`401` `2008`),
//! sehingga BFF memicu login ulang `max_age=0`. Toleransi jam 60 detik: batas atas toleransi validasi token
//! `authn` (bawaan 30 detik, maksimum 2 menit dikonfigurasi) dipersempit agar `auth_time` masa depan yang jauh
//! tidak lolos.

use authz::Principal;
use time::{Duration, OffsetDateTime};

/// Jendela autentikasi ulang: 5 menit (jendela KEPUTUSAN-195, rancangan §3.4).
pub const REAUTH_WINDOW: Duration = Duration::minutes(5);

/// Toleransi jam untuk `auth_time` di masa depan (rancangan R2.11 F14).
pub const REAUTH_CLOCK_SKEW: Duration = Duration::seconds(60);

/// Autentikasi terakhir tidak cukup baru (`401` `2008`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReauthRequired;

/// Aturan murni atas nilai `auth_time` (dipisah supaya dapat diuji tanpa token).
pub fn check_auth_time(
    auth_time: Option<OffsetDateTime>,
    now: OffsetDateTime,
) -> Result<(), ReauthRequired> {
    let Some(at) = auth_time else {
        return Err(ReauthRequired);
    };
    if at > now + REAUTH_CLOCK_SKEW || at < now - REAUTH_WINDOW {
        return Err(ReauthRequired);
    }
    Ok(())
}

/// Pemanggil terautentikasi ulang dalam [`REAUTH_WINDOW`] terhadap jam `now` (dari `Clock` aplikasi).
pub fn require_recent_authentication(
    principal: &Principal,
    now: OffsetDateTime,
) -> Result<(), ReauthRequired> {
    check_auth_time(principal.auth().auth_time(), now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const NOW: OffsetDateTime = datetime!(2027-01-10 03:00:00 UTC);

    // trace: rancangan A32-T13 R2.10 butir 5, R2.11 F14 (KEPUTUSAN-910)
    #[test]
    fn missing_old_or_future_auth_time_requires_reauthentication() {
        assert_eq!(check_auth_time(None, NOW), Err(ReauthRequired));
        assert_eq!(check_auth_time(Some(NOW), NOW), Ok(()));
        assert_eq!(check_auth_time(Some(NOW - REAUTH_WINDOW), NOW), Ok(()));
        assert_eq!(
            check_auth_time(Some(NOW - REAUTH_WINDOW - Duration::seconds(1)), NOW),
            Err(ReauthRequired)
        );
        assert_eq!(check_auth_time(Some(NOW + REAUTH_CLOCK_SKEW), NOW), Ok(()));
        assert_eq!(
            check_auth_time(Some(NOW + REAUTH_CLOCK_SKEW + Duration::seconds(1)), NOW),
            Err(ReauthRequired)
        );
        assert_eq!(
            check_auth_time(Some(NOW - Duration::days(365)), NOW),
            Err(ReauthRequired)
        );
    }
}
