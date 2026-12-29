//! Use case Beranda staf backoffice (CR-055, keputusan pemilik "B" Telegram 2026-12-08), hanya baca:
//!
//! - [`work_queues`] (`GET /backoffice/v1/work-queue-summary`): jumlah persis item menunggu dan waktu tunggu terlama
//!   per antrean yang boleh dilihat pemanggil.
//! - [`decisions`] (`GET /backoffice/v1/me/decision-summary`): keputusan pemanggil sendiri per hari kalender WIB,
//!   7 hari terakhir termasuk hari ini.
//!
//! Modul ini hanya merakit: angka dibaca modul pemilik tabel lewat `api` (`profile::api` untuk verifikasi identitas,
//! `corporate::api` untuk verifikasi perusahaan, pemulihan akses HR, dan persetujuan Keuangan, `integration_gateway::api`
//! untuk rekanan berintegrasi Terganggu, US-1405 AC2). Modul pemilik juga
//! yang memutuskan visibilitas per sub-peran dengan sub-peran kebijakan rute antrean/keputusannya (`None` = tidak
//! dikirim), dan akun keputusan selalu `Principal::account_id`, sehingga keputusan staf lain tidak dapat dihitung.
//!
//! Aplikasi Back Office (CR-063, KEPUTUSAN-1850): kedua rute tanpa syarat aplikasi di kebijakan (`AdminAppScope::Session`),
//! karena Beranda merangkum beberapa aplikasi. Karena itu modul ini menyaring sendiri: antrean dan keputusan hanya dibaca
//! untuk aplikasi yang dipegang pemanggil ([`QueueKind::app`], [`DecisionKind::app`]), sama dengan aplikasi rute
//! antreannya di tabel `backoffice_apps`.
//!
//! Tidak dicatat di audit trail: hanya hitungan dan waktu, tanpa data pribadi dan tanpa perubahan data (pola bacaan
//! daftar antrean dan Beranda HR, KEPUTUSAN-1439). Penolakan kebijakan dicatat security log oleh middleware.
//!
//! Hari kalender WIB (KEPUTUSAN-1371, sama dengan jatuh tempo invoice): WIB = UTC+7 tanpa musim panas, jadi setiap
//! hari tepat 86.400 detik dan modul pemilik mengelompokkan per 24 jam sejak tengah malam WIB hari pertama.

use crate::modules::corporate::api::{self as corporate, CorporateError, StaffDecisionDayCount};
use crate::modules::integration_gateway::api::{self as gateway, MonitoringError};
use crate::modules::profile::api::{self as profile, DecisionDayCount, ProfileError};
use authz::{AdminApp, Principal};
use foundation::Clock;
use sqlx::PgPool;
use std::fmt;
use time::{Date, Duration, OffsetDateTime, UtcOffset};

/// Panjang jendela "Keputusan Anda" dalam hari kalender WIB, termasuk hari ini.
pub(super) const DECISION_WINDOW_DAYS: usize = 7;

const WIB: UtcOffset = match UtcOffset::from_hms(7, 0, 0) {
    Ok(o) => o,
    Err(_) => UtcOffset::UTC,
};

/// Galat Beranda staf (kode umum modul `00`, tanpa kode baru).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HomeError {
    /// PostgreSQL tidak tersedia (503; detail hanya di log).
    Database,
    /// Galat tak terduga (500); sumbernya hanya untuk log.
    Internal(&'static str),
}

impl fmt::Display for HomeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Database => "database tidak tersedia",
            Self::Internal(_) => "galat internal",
        })
    }
}

impl std::error::Error for HomeError {}

fn from_profile(e: ProfileError) -> HomeError {
    match e {
        ProfileError::Database => HomeError::Database,
        _ => HomeError::Internal("profile_stats"),
    }
}

fn from_gateway(e: MonitoringError) -> HomeError {
    match e {
        MonitoringError::Database => HomeError::Database,
        _ => HomeError::Internal("integration_stats"),
    }
}

fn from_corporate(e: CorporateError) -> HomeError {
    match e {
        CorporateError::Database => HomeError::Database,
        _ => HomeError::Internal("corporate_stats"),
    }
}

/// Antrean kerja di Beranda staf.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QueueKind {
    /// Verifikasi identitas pasien menunggu (US-201).
    IdentityVerification,
    /// Verifikasi perusahaan siap diverifikasi (US-1902, dokumen lengkap).
    CorporateVerification,
    /// Pemulihan akses HR baru atau sudah diambil, menunggu Layanan Pelanggan.
    AccessRecoveryIntake,
    /// Pemulihan akses HR baru (`new` saja, belum diambil): isi tab "Baru" (TD-596), bagian dari
    /// [`Self::AccessRecoveryIntake`].
    AccessRecoveryNew,
    /// Pemulihan akses HR terverifikasi, menunggu keputusan Verifikator.
    AccessRecoveryApproval,
    /// Persetujuan orang kedua Keuangan (US-1910 AC6).
    FinanceApproval,
    /// Rekanan berintegrasi Terganggu (US-1405 AC2: peringatan untuk admin Ruang Sehat).
    PartnerIntegrationDisrupted,
}

impl QueueKind {
    /// Aplikasi Back Office antrean ini (sama dengan aplikasi rute antreannya, CR-063).
    pub(super) const fn app(self) -> AdminApp {
        match self {
            Self::IdentityVerification => AdminApp::PatientApp,
            Self::CorporateVerification
            | Self::AccessRecoveryIntake
            | Self::AccessRecoveryNew
            | Self::AccessRecoveryApproval => AdminApp::CorporateWeb,
            Self::FinanceApproval => AdminApp::General,
            Self::PartnerIntegrationDisrupted => AdminApp::PartnerPortal,
        }
    }
}

/// Satu antrean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct QueueView {
    pub(super) kind: QueueKind,
    pub(super) waiting: i64,
    pub(super) oldest_since: Option<OffsetDateTime>,
}

/// Antrean yang boleh dilihat pemanggil.
pub(super) struct QueuesView {
    pub(super) as_of: OffsetDateTime,
    pub(super) queues: Vec<QueueView>,
}

/// Jenis keputusan di "Keputusan Anda".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DecisionKind {
    /// Setujui/tolak verifikasi identitas (US-201).
    IdentityVerification,
    /// Setujui/tolak verifikasi perusahaan (US-1902).
    CorporateVerification,
    /// Setujui, tolak, atau tutup sebagai penyalahgunaan permintaan pemulihan akses HR.
    AccessRecovery,
    /// Setujui/tolak mutasi, alokasi, dan pembalik sebagai orang kedua (US-1910 AC6).
    FinanceApproval,
}

impl DecisionKind {
    /// Aplikasi Back Office jenis keputusan ini (sama dengan aplikasi rute keputusannya, CR-063).
    pub(super) const fn app(self) -> AdminApp {
        match self {
            Self::IdentityVerification => AdminApp::PatientApp,
            Self::CorporateVerification | Self::AccessRecovery => AdminApp::CorporateWeb,
            Self::FinanceApproval => AdminApp::General,
        }
    }
}

/// Jendela 7 hari kalender WIB: `[from, to)` sebagai waktu absolut dan tanggal-tanggalnya (terlama dulu).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DecisionWindow {
    pub(super) from: OffsetDateTime,
    pub(super) to: OffsetDateTime,
    pub(super) dates: [Date; DECISION_WINDOW_DAYS],
}

/// Satu jenis keputusan per hari (urutan sama dengan [`DecisionWindow::dates`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DecisionSeries {
    pub(super) kind: DecisionKind,
    pub(super) daily: [i64; DECISION_WINDOW_DAYS],
}

/// Keputusan pemanggil 7 hari.
pub(super) struct DecisionsView {
    pub(super) window: DecisionWindow,
    pub(super) series: Vec<DecisionSeries>,
}

/// Jendela 7 hari kalender WIB yang berakhir pada hari WIB `now` (termasuk hari ini): mulai tengah malam WIB enam
/// hari sebelumnya, berakhir tengah malam WIB berikutnya (eksklusif). Offset `now` tidak berpengaruh.
pub(super) fn decision_window(now: OffsetDateTime) -> Result<DecisionWindow, HomeError> {
    let today = now.to_offset(WIB).date();
    let span = i64::try_from(DECISION_WINDOW_DAYS).map_err(|_| HomeError::Internal("window"))?;
    let first = today
        .checked_sub(Duration::days(span - 1))
        .ok_or(HomeError::Internal("window"))?;
    let end = today
        .checked_add(Duration::days(1))
        .ok_or(HomeError::Internal("window"))?;
    let mut dates = [first; DECISION_WINDOW_DAYS];
    let mut d = first;
    for slot in &mut dates {
        *slot = d;
        d = d.next_day().unwrap_or(d);
    }
    Ok(DecisionWindow {
        from: first.midnight().assume_offset(WIB),
        to: end.midnight().assume_offset(WIB),
        dates,
    })
}

/// Menempatkan `(indeks hari, jumlah)` dari modul pemilik ke deret 7 hari. Indeks di luar jendela = data tidak sesuai
/// (query sudah membatasi `[from, to)`), jadi galat, bukan dibuang diam-diam.
pub(super) fn place(
    rows: impl IntoIterator<Item = (i32, i64)>,
) -> Result<[i64; DECISION_WINDOW_DAYS], HomeError> {
    let mut daily = [0_i64; DECISION_WINDOW_DAYS];
    for (day, n) in rows {
        let slot = usize::try_from(day)
            .ok()
            .and_then(|i| daily.get_mut(i))
            .ok_or(HomeError::Internal("decision_day_out_of_window"))?;
        *slot = slot
            .checked_add(n)
            .ok_or(HomeError::Internal("decision_count_overflow"))?;
    }
    Ok(daily)
}

fn profile_days(rows: Vec<DecisionDayCount>) -> impl Iterator<Item = (i32, i64)> {
    rows.into_iter().map(|r| (r.day, r.count))
}

fn corporate_days(rows: Vec<StaffDecisionDayCount>) -> impl Iterator<Item = (i32, i64)> {
    rows.into_iter().map(|r| (r.day, r.count))
}

/// Antrean yang boleh dilihat pemanggil, urutan tetap: verifikasi identitas, verifikasi perusahaan, pemulihan akses
/// (tahap Layanan Pelanggan, bagian `new` saja, tahap Verifikator), persetujuan Keuangan, integrasi rekanan Terganggu.
pub(super) async fn work_queues(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
) -> Result<QueuesView, HomeError> {
    let as_of = clock.now();
    let mut queues = Vec::new();
    let has = |k: QueueKind| principal.has_admin_app(k.app());
    if has(QueueKind::IdentityVerification)
        && let Some(s) = profile::verification_queue_stats(pool, principal)
            .await
            .map_err(from_profile)?
    {
        queues.push(QueueView {
            kind: QueueKind::IdentityVerification,
            waiting: s.waiting,
            oldest_since: s.oldest_since,
        });
    }
    if has(QueueKind::CorporateVerification)
        && let Some(s) = corporate::corporate_verification_queue_stats(pool, principal)
            .await
            .map_err(from_corporate)?
    {
        queues.push(QueueView {
            kind: QueueKind::CorporateVerification,
            waiting: s.waiting,
            oldest_since: s.oldest_since,
        });
    }
    if has(QueueKind::AccessRecoveryIntake)
        && let Some(s) = corporate::access_recovery_queue_stats(pool, principal)
            .await
            .map_err(from_corporate)?
    {
        queues.push(QueueView {
            kind: QueueKind::AccessRecoveryIntake,
            waiting: s.intake.waiting,
            oldest_since: s.intake.oldest_since,
        });
        queues.push(QueueView {
            kind: QueueKind::AccessRecoveryNew,
            waiting: s.fresh.waiting,
            oldest_since: s.fresh.oldest_since,
        });
        queues.push(QueueView {
            kind: QueueKind::AccessRecoveryApproval,
            waiting: s.approval.waiting,
            oldest_since: s.approval.oldest_since,
        });
    }
    if has(QueueKind::FinanceApproval)
        && let Some(s) = corporate::finance_approval_queue_stats(pool, principal)
            .await
            .map_err(from_corporate)?
    {
        queues.push(QueueView {
            kind: QueueKind::FinanceApproval,
            waiting: s.waiting,
            oldest_since: s.oldest_since,
        });
    }
    if has(QueueKind::PartnerIntegrationDisrupted)
        && let Some(s) = gateway::disrupted_partner_stats(pool, principal)
            .await
            .map_err(from_gateway)?
    {
        queues.push(QueueView {
            kind: QueueKind::PartnerIntegrationDisrupted,
            waiting: s.waiting,
            oldest_since: s.oldest_since,
        });
    }
    Ok(QueuesView { as_of, queues })
}

/// Keputusan pemanggil sendiri per hari kalender WIB, 7 hari terakhir termasuk hari ini, untuk jenis keputusan yang
/// dapat diambil sub-peran pemanggil (urutan tetap seperti [`DecisionKind`]).
pub(super) async fn decisions(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
) -> Result<DecisionsView, HomeError> {
    let window = decision_window(clock.now())?;
    let (from, to) = (window.from, window.to);
    let mut series = Vec::new();
    let has = |k: DecisionKind| principal.has_admin_app(k.app());
    if has(DecisionKind::IdentityVerification)
        && let Some(rows) = profile::verifier_decisions_per_day(pool, principal, from, to)
            .await
            .map_err(from_profile)?
    {
        series.push(DecisionSeries {
            kind: DecisionKind::IdentityVerification,
            daily: place(profile_days(rows))?,
        });
    }
    if has(DecisionKind::CorporateVerification)
        && let Some(rows) =
            corporate::corporate_verification_decisions_per_day(pool, principal, from, to)
                .await
                .map_err(from_corporate)?
    {
        series.push(DecisionSeries {
            kind: DecisionKind::CorporateVerification,
            daily: place(corporate_days(rows))?,
        });
    }
    if has(DecisionKind::AccessRecovery)
        && let Some(rows) = corporate::access_recovery_decisions_per_day(pool, principal, from, to)
            .await
            .map_err(from_corporate)?
    {
        series.push(DecisionSeries {
            kind: DecisionKind::AccessRecovery,
            daily: place(corporate_days(rows))?,
        });
    }
    if has(DecisionKind::FinanceApproval)
        && let Some(rows) = corporate::finance_approval_decisions_per_day(pool, principal, from, to)
            .await
            .map_err(from_corporate)?
    {
        series.push(DecisionSeries {
            kind: DecisionKind::FinanceApproval,
            daily: place(corporate_days(rows))?,
        });
    }
    Ok(DecisionsView { window, series })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::{date, datetime};

    // trace: CR-063 (Beranda menyaring antrean dan keputusan menurut aplikasi rute antreannya)
    #[test]
    fn queue_and_decision_kinds_follow_their_route_apps() {
        use crate::backoffice_apps::backoffice_app_scope;
        use authz::AdminAppScope;
        let route = |p: &str| backoffice_app_scope("GET", p);
        assert_eq!(
            route("/backoffice/v1/identity-verifications"),
            Some(AdminAppScope::app(QueueKind::IdentityVerification.app()))
        );
        assert_eq!(
            route("/backoffice/v1/corporate-verifications"),
            Some(AdminAppScope::app(QueueKind::CorporateVerification.app()))
        );
        for k in [
            QueueKind::AccessRecoveryIntake,
            QueueKind::AccessRecoveryNew,
            QueueKind::AccessRecoveryApproval,
        ] {
            assert_eq!(
                route("/backoffice/v1/corporate-access-recovery-requests"),
                Some(AdminAppScope::app(k.app()))
            );
        }
        assert_eq!(
            route("/backoffice/v1/finance-approvals"),
            Some(AdminAppScope::app(QueueKind::FinanceApproval.app()))
        );
        assert_eq!(
            route("/backoffice/v1/partner-integrations"),
            Some(AdminAppScope::app(
                QueueKind::PartnerIntegrationDisrupted.app()
            ))
        );
        assert_eq!(
            DecisionKind::IdentityVerification.app(),
            QueueKind::IdentityVerification.app()
        );
        assert_eq!(
            DecisionKind::CorporateVerification.app(),
            QueueKind::CorporateVerification.app()
        );
        assert_eq!(
            DecisionKind::AccessRecovery.app(),
            QueueKind::AccessRecoveryApproval.app()
        );
        assert_eq!(
            DecisionKind::FinanceApproval.app(),
            QueueKind::FinanceApproval.app()
        );
    }

    // trace: CR-055 (Keputusan Anda 7 hari kalender WIB, termasuk hari ini)
    #[test]
    fn window_covers_seven_wib_days_ending_today() {
        // 23:59:59 WIB 8 Desember.
        let w = decision_window(datetime!(2026-12-08 16:59:59 UTC)).unwrap();
        assert_eq!(w.from, datetime!(2026-12-01 17:00 UTC));
        assert_eq!(w.to, datetime!(2026-12-08 17:00 UTC));
        assert_eq!(w.dates.first(), Some(&date!(2026 - 12 - 02)));
        assert_eq!(w.dates.last(), Some(&date!(2026 - 12 - 08)));
        // 00:00 WIB 9 Desember: jendela bergeser satu hari.
        let w = decision_window(datetime!(2026-12-08 17:00 UTC)).unwrap();
        assert_eq!(w.from, datetime!(2026-12-02 17:00 UTC));
        assert_eq!(w.dates.last(), Some(&date!(2026 - 12 - 09)));
        // Tanggal berurutan tanpa celah, melintasi akhir bulan dan tahun.
        let w = decision_window(datetime!(2027-01-02 01:00 UTC)).unwrap();
        assert_eq!(
            w.dates,
            [
                date!(2026 - 12 - 27),
                date!(2026 - 12 - 28),
                date!(2026 - 12 - 29),
                date!(2026 - 12 - 30),
                date!(2026 - 12 - 31),
                date!(2027 - 01 - 01),
                date!(2027 - 01 - 02),
            ]
        );
        assert_eq!(w.to - w.from, Duration::days(7));
    }

    // trace: CR-055; coding-standards §5.7 (dua zona waktu Indonesia): hari tetap hari WIB apa pun offset masukan
    #[test]
    fn window_ignores_the_offset_of_the_given_instant() {
        let utc = datetime!(2026-12-08 16:30 UTC);
        let wita = utc.to_offset(time::macros::offset!(+8));
        let wit = utc.to_offset(time::macros::offset!(+9));
        // Di WITA dan WIT sudah 9 Desember, tetapi hari WIB masih 8 Desember.
        assert_eq!(wita.date(), date!(2026 - 12 - 09));
        assert_eq!(
            decision_window(wita).unwrap(),
            decision_window(utc).unwrap()
        );
        assert_eq!(decision_window(wit).unwrap(), decision_window(utc).unwrap());
    }

    // trace: CR-055 (indeks hari di luar jendela = galat, bukan dibuang)
    #[test]
    fn place_fills_days_and_rejects_out_of_window_indexes() {
        assert_eq!(
            place([(0, 2), (6, 5), (3, 1)]).unwrap(),
            [2, 0, 0, 1, 0, 0, 5]
        );
        assert_eq!(place([]).unwrap(), [0; DECISION_WINDOW_DAYS]);
        assert!(place([(7, 1)]).is_err());
        assert!(place([(-1, 1)]).is_err());
        assert!(place([(0, i64::MAX), (0, 1)]).is_err());
    }
}
