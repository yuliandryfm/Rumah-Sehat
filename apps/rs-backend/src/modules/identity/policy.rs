//! Kebijakan endpoint modul `identity` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AdminSubRole, Policy, PublicReason};

/// Pendaftaran pasien dan kirim ulang verifikasi email: tanpa login karena akun belum ada atau belum dapat
/// masuk (ADR-011 butir 6, US-101 AC2b), dengan batas laju per alamat IP.
pub(super) fn registration() -> Policy {
    Policy::Public(PublicReason::AccountRegistration)
}

/// Ubah email pasien (F1-T57, US-105 AC4): akun pasien aktif yang sedang masuk (realm `pasien`).
pub(super) fn patient() -> Policy {
    Policy::patient()
}

/// Kelola akun admin dan sub-peran (`/backoffice/v1/admin-accounts`, US-208): hanya Super Admin (PRD §7.5
/// `[UP-18]`). Sub-peran lain dijawab `403`, token realm lain `401`. Use case membaca ulang hak Super Admin
/// dari database (M-13), jadi cache yang basi tidak cukup untuk lolos.
pub(super) fn manage_admins() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}
