//! Kebijakan endpoint modul `content_support` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AdminSubRole, Policy, PublicReason};

/// Pengelolaan konten CMS: hanya admin Ruang Sehat bersub-peran Konten (UP-18, US-1101, US-1802 AC4).
/// Sub-peran lain, termasuk Super Admin, tidak otomatis memegang hak ini (crate `authz`, `AdminSubRole`);
/// penolakan dijawab `403` dan dicatat di security log oleh middleware kebijakan.
pub(super) fn manage_content() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Content])
}

/// Tiket keluhan sisi pasien (`/patient/v1/complaints`, US-1103): hanya akun berjenis pasien. Kepemilikan tiket
/// diperiksa per objek di service (KU-03: milik orang lain = 404), bukan di kebijakan ini.
pub(super) fn complaint_patient() -> Policy {
    Policy::patient()
}

/// Tiket keluhan sisi Layanan Pelanggan (`/backoffice/v1/complaints`, US-1104): hanya admin Ruang Sehat bersub-peran
/// Layanan Pelanggan. Sub-peran lain, termasuk Super Admin, tidak otomatis berhak; penolakan dijawab `403` dan
/// dicatat di security log oleh middleware kebijakan (default deny).
pub(super) fn complaint_staff() -> Policy {
    Policy::rs_admin(&[AdminSubRole::CustomerService])
}

/// Konten situs yang sedang tayang: tanpa login, alasan sah "konten yang memang publik" (ADR-012 butir 3,
/// UP-21); hanya baca, dengan batas laju (ADR-027 butir 5).
pub(super) fn public_content() -> Policy {
    Policy::Public(PublicReason::PublicContent)
}

/// Konten di aplikasi pasien (US-1102): tanpa login karena AC1 mengizinkan pengguna yang belum masuk; alasan sah
/// "konten yang memang publik" (ADR-012 butir 3, UP-21); hanya baca, dengan batas laju (ADR-027 butir 5).
pub(super) fn app_content() -> Policy {
    Policy::Public(PublicReason::PublicContent)
}
