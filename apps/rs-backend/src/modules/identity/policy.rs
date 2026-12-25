//! Kebijakan endpoint modul `identity` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AdminSubRole, Policy, PublicReason};

/// Pendaftaran pasien dan kirim ulang verifikasi email, serta pendaftaran tenaga kesehatan (US-202 B1, ADR-011 butir 6
/// "pola yang sama"): tanpa login karena akun belum ada atau belum dapat masuk (US-101 AC2b), dengan batas laju per
/// alamat IP.
pub(super) fn registration() -> Policy {
    Policy::Public(PublicReason::AccountRegistration)
}

/// Ubah email pasien (F1-T57, US-105 AC4): akun pasien aktif yang sedang masuk (realm `pasien`).
pub(super) fn patient() -> Policy {
    Policy::patient()
}

/// Perangkat dan sesi aktif akun admin pemanggil sendiri (`/backoffice/v1/me/session-lists`,
/// `/backoffice/v1/me/sessions/*`, US-110 bagian Back Office): setiap admin Ruang Sehat yang memegang minimal satu
/// sub-peran, tanpa syarat aplikasi Back Office (yang dikelola hanya sesi akunnya sendiri; pola profil sesi
/// `GET /backoffice/v1/me`, KEPUTUSAN-620). Token realm lain `401`, admin tanpa sub-peran `403`.
pub(super) fn own_sessions_admin() -> Policy {
    Policy::rs_admin(&AdminSubRole::ALL)
}

/// Kelola akun admin dan sub-peran (`/backoffice/v1/admin-accounts`, US-208): hanya Super Admin (PRD §7.5
/// `[UP-18]`). Sub-peran lain dijawab `403`, token realm lain `401`. Use case membaca ulang hak Super Admin
/// dari database (M-13), jadi cache yang basi tidak cukup untuk lolos.
pub(super) fn manage_admins() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}

/// Kelola akun pasien (`/backoffice/v1/patient-account*`, US-207 AC1/AC4): Super Admin dan Layanan Pelanggan (PRD
/// US-207 AC1). Sub-peran lain `403`; use case membaca ulang sub-peran dari database (M-13).
pub(super) fn manage_patient_accounts() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin, AdminSubRole::CustomerService])
}

/// Memulai atur ulang faktor kedua pasien (`/backoffice/v1/patient-accounts/{account_id}/factor-resets`, US-207 AC5):
/// hanya Layanan Pelanggan. Super Admin dan sub-peran lain `403` (KU-03; review keamanan Checkpoint 2 B-01); use case
/// membaca ulang sub-peran dari database (M-13).
pub(super) fn reset_patient_factor() -> Policy {
    Policy::rs_admin(&[AdminSubRole::CustomerService])
}

/// Membuka tautan konfirmasi atur ulang faktor kedua pasien (`POST /patient/v1/factor-reset-confirmations`, US-207
/// AC5): tanpa login karena pasien yang kehilangan nomor WhatsApp tidak dapat masuk; token sekali pakai 60 menit.
pub(super) fn factor_reset_confirmation() -> Policy {
    Policy::Public(PublicReason::PatientFactorReset)
}

/// Angka antrean kerja Beranda staf (`GET /backoffice/v1/work-queue-summary`, CR-055): gabungan sub-peran yang
/// memegang minimal satu antrean (Verifikator: verifikasi identitas, verifikasi perusahaan, pemulihan akses HR;
/// Layanan Pelanggan: pemulihan akses HR; Keuangan dan Super Admin: persetujuan Keuangan). Sub-peran lain `403`.
/// Isi respons tetap disaring per antrean oleh modul pemilik antrean dengan sub-peran kebijakan rute antreannya.
pub(super) fn staff_work_queues() -> Policy {
    Policy::rs_admin(&[
        AdminSubRole::Verifier,
        AdminSubRole::CustomerService,
        AdminSubRole::Finance,
        AdminSubRole::SuperAdmin,
    ])
}

/// Keputusan pemanggil 7 hari (`GET /backoffice/v1/me/decision-summary`, CR-055): gabungan sub-peran yang dapat
/// memutuskan (Verifikator: verifikasi identitas, verifikasi perusahaan, pemulihan akses HR; Keuangan dan Super Admin:
/// persetujuan orang kedua). Layanan Pelanggan dan sub-peran lain `403`. Jenis keputusan disaring per sub-peran oleh
/// modul pemiliknya.
pub(super) fn staff_decisions() -> Policy {
    Policy::rs_admin(&[
        AdminSubRole::Verifier,
        AdminSubRole::Finance,
        AdminSubRole::SuperAdmin,
    ])
}
