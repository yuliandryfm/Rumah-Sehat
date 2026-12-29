//! Modul `identity` (kode modul 01, "Identitas dan akses" docs/04-arsitektur.md §3; tabel DD A1). Hanya
//! `api` yang terlihat dari luar modul (coding-standards §1.3).
//!
//! - F1-T34: pengambil event Keycloak E-01–E-04 ke `audit_outbox` (ADR-009 butir 2, ADR-011 butir 10)
//!   untuk `rs-backend worker`, dengan posisi baca `idp_event_cursor` dan tanda terima
//!   `idp_event_receipt`.
//! - F1-T33: resolver akun untuk `authz::PrincipalResolver` dan penolakan sesi seketika untuk
//!   `authz::SessionGuard`, dengan cache Valkey dan cadangan PostgreSQL (ADR-011 butir 8, KU-10,
//!   US-103 AC5, RT-18).
//!
//! - F1-T50/F1-T51: pendaftaran pasien `POST /patient/v1/registrations` dan kirim ulang verifikasi `POST
//!   /patient/v1/email-verifications` (`registration`, `http`): niat dan job ke worker IdP (ADR-030), tanpa
//!   klien Admin REST di `api`; kuota email per alamat `quota`; email "sudah punya akun" `notice`.
//! - F1-T65: akun dan sub-peran admin Ruang Sehat (US-208): aturan murni `admin_domain`, query
//!   `admin_repo`, use case `admin_service` (bootstrap Super Admin pertama dengan persetujuan orang kedua,
//!   buat akun + undangan, ubah sub-peran, nonaktifkan), dan aktivasi pertama di pengambil event.
//!
//! - F1-T107: kelola anggota HR perusahaan (US-1904 AC2, AC5): aturan murni `corporate_hr_domain`, query
//!   akun `corporate_hr_repo` (keanggotaan lewat `corporate::api`), use case `corporate_hr_service`, dan
//!   endpoint `/v1/corporate/members` (`corporate_hr_http`).
//!
//! - ADR-030 langkah 1-4 (CR-026, KEPUTUSAN-302/305): penyediaan identitas lewat worker. Aturan murni
//!   `idp_domain`, query niat `idp_repo`, API internal pencatatan niat `idp_service` (dipanggil use case di
//!   transaksinya), klien pengguna Keycloak `idp_worker_client` (hanya worker), dan worker `idp_worker`.
//!
//! - F1-T105/F1-T107 (ADR-030, KEPUTUSAN-303/306): undangan HR lewat `corporate_hr_invite` (akun
//!   `pending_provisioning` + niat `create_user`; email aktivasi dicatat worker) dipakai pembuatan perusahaan
//!   oleh Verifikator (modul `corporate`) dan endpoint undang HR (`corporate_hr_service`).
//!
//! - TD-89(a) (KEPUTUSAN-620): profil sesi admin `GET /backoffice/v1/me` (`admin_profile_http`): email dan
//!   sub-peran pemanggil untuk menu backoffice, dibaca ulang dari PostgreSQL tanpa cache (M-13).
//!
//! - CR-055: Beranda staf backoffice (`admin_home`, `admin_home_http`): `GET /backoffice/v1/work-queue-summary` dan
//!   `GET /backoffice/v1/me/decision-summary`; merakit angka dari `profile::api` dan `corporate::api` yang menyaring
//!   per sub-peran dengan sub-peran kebijakan rute antrean/keputusannya.
//!
//! - US-110 bagian pasien (ADR-030 amandemen 2026-12-13): perangkat dan sesi aktif (`session_list`, `session_http`,
//!   `session_repo`): daftar sesi dibuat worker IdP sebagai potret berumur pendek; satu sesi atau semua sesi lain
//!   diakhiri dengan pencabutan seketika di `session_revocation` lalu niat worker. Tanpa peran admin Keycloak di `api`.
//!   `session_watch` (TD-700): pengawas umur entri potret di proses `worker`, terpisah dari putaran worker IdP.
//!
//! - US-207 AC1, AC4: nonaktifkan dan aktifkan kembali akun pasien oleh Super Admin atau Layanan Pelanggan
//!   (`patient_account`, `patient_account_repo`, `patient_account_http`): status akun + E-10 + niat worker IdP
//!   (`disable_user` mencabut sesi lalu menonaktifkan pengguna Keycloak; `enable_user` baru, usulan amandemen ADR-030).
//!
//! - US-207 AC5: atur ulang faktor kedua pasien yang dimulai Layanan Pelanggan (`patient_factor_reset`,
//!   `patient_factor_reset_repo`, `patient_factor_reset_http`): pengajuan + E-04 + job tautan konfirmasi 60 menit ke
//!   email akun; pembukaan tautan tanpa login mencatat niat `reset_wa_factor` tujuan `patient_factor_reset` (worker
//!   IdP lalu `send_wa_reenroll`, tautan `rs-wa-enroll` mode pemulihan yang mewajibkan password saat ini).
//!
//! - KEPUTUSAN-752 satu nomor (TD-460; usulan amandemen ADR-030 2026-12-28): event `UPDATE_CREDENTIAL`
//!   `credential_type=rs-wa-phone` pasien (pengambil event, `jobs`) mencatat niat `sync_wa_phone`; worker IdP membaca
//!   `rs_wa_phone` terverifikasi (satu GET) dan menyalinnya ke nomor HP profil lewat `profile::api`.
//!
//! Endpoint HTTP lain modul ini (registrasi, keluar, kelola akun admin) menyusul di task masing-masing.

mod admin_domain;
mod admin_home;
mod admin_home_http;
mod admin_http;
mod admin_profile_http;
mod admin_repo;
mod admin_service;
mod admin_session_http;
pub mod api;
mod cache;
mod corporate_hr_domain;
mod corporate_hr_http;
mod corporate_hr_invite;
mod corporate_hr_repo;
mod corporate_hr_service;
mod domain;
mod email;
mod email_change;
mod email_change_http;
mod email_change_repo;
mod error;
mod health_worker_activation;
mod health_worker_http;
mod health_worker_registration;
mod http;
mod idp_config;
mod idp_domain;
mod idp_repo;
mod idp_service;
mod idp_worker;
mod idp_worker_client;
mod jobs;
mod keycloak;
mod notice;
mod patient_account;
mod patient_account_http;
mod patient_account_repo;
mod patient_factor_reset;
mod patient_factor_reset_http;
mod patient_factor_reset_repo;
mod phone_pending;
mod policy;
mod quota;
mod rate;
mod recovery_support;
mod registration;
mod registration_expiry;
mod repo;
mod service;
mod session_http;
mod session_list;
mod session_repo;
mod session_watch;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute API korporat modul ini (`openapi/korporat.json`, `/v1/corporate/members`, F1-T107), masing-masing
/// dengan kebijakannya (KEPUTUSAN-127).
pub(crate) fn corporate_router() -> PolicyRouter<AppState> {
    corporate_hr_http::router()
}

/// Rute backoffice kelola akun admin modul ini (`openapi/backoffice.json`, `/backoffice/v1/admin-accounts`,
/// US-208, hanya Super Admin) dan akun pasien (`/backoffice/v1/patient-account*`, US-207 AC1/AC4, Super Admin dan
/// Layanan Pelanggan).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    admin_http::router()
        .merge(patient_account_http::router())
        .merge(patient_factor_reset_http::backoffice_router())
}

/// Rute backoffice profil sesi admin (`openapi/backoffice.json`, `GET /backoffice/v1/me`, TD-89(a),
/// KEPUTUSAN-620): email dan sub-peran pemanggil untuk menu, dibaca ulang dari database. CR-055: Beranda staf
/// (`/backoffice/v1/work-queue-summary`, `/backoffice/v1/me/decision-summary`). US-110 bagian Back Office: perangkat
/// dan sesi aktif akun pemanggil (`/backoffice/v1/me/session-lists`, `/backoffice/v1/me/sessions/*`).
pub(crate) fn backoffice_profile_router() -> PolicyRouter<AppState> {
    admin_profile_http::router()
        .merge(admin_home_http::router())
        .merge(admin_session_http::router())
}

/// Rute API pasien modul ini (`openapi/pasien.json`): pendaftaran dan kirim ulang verifikasi tanpa login, ubah email,
/// dan perangkat dan sesi aktif (US-110), masing-masing dengan kebijakannya (KEPUTUSAN-127).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(email_change_http::router())
        .merge(session_http::router())
        .merge(patient_factor_reset_http::patient_router())
}

/// Rute API aplikasi tenaga kesehatan modul ini (`openapi/nakes.json`, `/practitioner/v1`): pendaftaran mandiri tanpa
/// login (US-202 bagian B1).
pub(crate) fn practitioner_router() -> PolicyRouter<AppState> {
    health_worker_http::router()
}
