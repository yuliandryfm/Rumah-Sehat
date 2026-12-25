//! Pengawas umur potret daftar sesi aktif (US-110, TD-700; DD A1.15 `idp_session_list_entry`).
//!
//! Entri potret memuat alamat IP dan umur pakainya 10 menit ([`super::session_repo::OWNERSHIP_PROOF_SECONDS`]); yang
//! menghapusnya hanya penyapu di putaran worker IdP ([`super::idp_worker`]). Bila putaran itu berhenti (worker IdP
//! macet atau mati, kredensial Keycloak salah sehingga worker tidak menyala) atau penyapu gagal terus, entri tertahan
//! tanpa ada yang tahu. Pengawas ini perulangan terpisah di proses `worker`, tidak bergantung pada putaran worker IdP:
//! tiap [`WATCH_INTERVAL`] ia membaca umur entri tertua (jam database) dan memancarkan security log
//! `idp_session_list_stale` bila melewati [`STALE_ENTRY_ALERT_SECONDS`] (30 menit), sekali per pemeriksaan selama
//! kondisi itu bertahan (pola `idp_event_pull_delayed` dan `audit_relay_delayed`). Peringatan Alertmanager dibangun dari
//! security log itu (docs/05-stack.md §4.3).
//!
//! Matinya seluruh proses `worker` tidak terdeteksi di sini (perulangan ini ikut mati); itu ranah pemeriksa kesehatan
//! proses. Tanpa ID akun, ID sesi, atau alamat di log.

use super::session_repo;
use observability::security;
use sqlx::PgPool;
use std::time::Duration;

/// Ambang umur entri potret tertua sebelum peringatan (detik): 30 menit (TD-700), tiga kali umur pakai 10 menit, cukup
/// longgar untuk worker yang sedang mundur (backoff) tetapi jauh di bawah retensi permintaan 24 jam.
pub const STALE_ENTRY_ALERT_SECONDS: i64 = 1_800;
/// Jeda antarpemeriksaan.
pub const WATCH_INTERVAL: Duration = Duration::from_secs(60);

/// Hasil satu pemeriksaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionListAge {
    /// Tidak ada entri potret.
    Empty,
    /// Entri tertua masih dalam ambang (umur dalam detik).
    Fresh(u64),
    /// Entri tertua melewati ambang (umur dalam detik); security log sudah dipancarkan.
    Stale(u64),
}

/// Galat baca umur entri (tanpa isi; teks galat database tidak diteruskan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionListWatchFailed;

/// Penggolongan umur (detik) terhadap ambang. Umur negatif (jam mundur) dianggap nol.
#[must_use]
pub fn classify_age(age_seconds: Option<i64>) -> SessionListAge {
    match age_seconds {
        None => SessionListAge::Empty,
        Some(age) => {
            let secs = u64::try_from(age.max(0)).unwrap_or(0);
            if age > STALE_ENTRY_ALERT_SECONDS {
                SessionListAge::Stale(secs)
            } else {
                SessionListAge::Fresh(secs)
            }
        }
    }
}

/// Satu pemeriksaan: baca umur entri tertua, golongkan, dan pancarkan `idp_session_list_stale` bila lewat ambang.
///
/// # Errors
/// [`SessionListWatchFailed`] bila database gagal dibaca.
pub async fn check_session_list_age(
    pool: &PgPool,
) -> Result<SessionListAge, SessionListWatchFailed> {
    let age = session_repo::oldest_entry_age_seconds(pool)
        .await
        .map_err(|_| SessionListWatchFailed)?;
    let verdict = classify_age(age);
    if let SessionListAge::Stale(secs) = verdict {
        security::idp_session_list_stale(secs);
    }
    Ok(verdict)
}

/// Perulangan pengawas sampai proses berhenti; galat baca hanya dicatat dan dicoba lagi pemeriksaan berikutnya.
pub async fn run_session_list_watch(pool: PgPool, interval: Duration) {
    loop {
        if check_session_list_age(&pool).await.is_err() {
            tracing::warn!("idp_session_list_watch_failed");
        }
        tokio::time::sleep(interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn age_is_classified_against_the_thirty_minute_threshold() {
        assert_eq!(classify_age(None), SessionListAge::Empty);
        assert_eq!(classify_age(Some(0)), SessionListAge::Fresh(0));
        assert_eq!(classify_age(Some(600)), SessionListAge::Fresh(600));
        assert_eq!(
            classify_age(Some(STALE_ENTRY_ALERT_SECONDS)),
            SessionListAge::Fresh(1_800),
            "tepat di ambang belum memicu peringatan"
        );
        assert_eq!(
            classify_age(Some(STALE_ENTRY_ALERT_SECONDS + 1)),
            SessionListAge::Stale(1_801)
        );
        assert_eq!(
            classify_age(Some(-5)),
            SessionListAge::Fresh(0),
            "jam mundur"
        );
    }
}
