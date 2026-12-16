//! Kebijakan endpoint modul `privacy` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AdminSubRole, Policy, PublicReason};

/// Teks persetujuan yang berlaku: tanpa login karena dibaca calon pasien sebelum akun ada (US-104 AC1,
/// ADR-011 butir 6). Isinya teks yang memang publik (ADR-012 butir 3, UP-21); hanya baca, dengan batas laju.
pub(super) fn consent_text() -> Policy {
    Policy::Public(PublicReason::PublicContent)
}

/// Permintaan hak subjek data (US-1602): hanya akun pasien; kepemilikan penerima layanan dan permintaan diperiksa
/// per objek di service (ADR-012 butir 1, KU-03).
pub(super) fn data_subject_request() -> Policy {
    Policy::patient()
}

/// Pemrosesan permintaan hak subjek data di backoffice (US-1603): hanya admin Ruang Sehat bersub-peran Petugas PDP
/// (PRD US-1603 "Sebagai Petugas PDP"; UP-18). Sub-peran lain, termasuk Super Admin, tidak otomatis berhak; penolakan
/// dijawab `403` dan dicatat di security log oleh middleware kebijakan (default deny).
pub(super) fn privacy_officer() -> Policy {
    Policy::rs_admin(&[AdminSubRole::PrivacyOfficer])
}

/// Daftar persetujuan milik sendiri (US-1601 AC1): hanya akun pasien; subjek selalu akun pemanggil, tanpa ID di path
/// (ADR-012 butir 1, KU-03).
pub(super) fn own_consents() -> Policy {
    Policy::patient()
}

/// Persetujuan ulang atas versi teks yang berlaku (US-104 AC4): hanya akun pasien, untuk dirinya sendiri (tanpa ID
/// objek di path; pasien diambil dari akun pemanggil).
pub(super) fn consent_grant() -> Policy {
    Policy::patient()
}

/// Penarikan persetujuan milik sendiri (US-1601 AC2, AC4): hanya akun pasien; subjek selalu pasien akun pemanggil,
/// tanpa ID pasien di path; butir diperiksa milik pasien itu di service (ADR-012 butir 1, KU-03).
pub(super) fn consent_withdrawal() -> Policy {
    Policy::patient()
}

/// Salinan data pribadi (US-1604): hanya akun pasien; kepemilikan permintaan diperiksa per objek di service, dan URL
/// unduh menuntut autentikasi ulang (ADR-012 butir 1, ADR-011 butir 9, KU-03).
pub(super) fn data_export() -> Policy {
    Policy::patient()
}

/// Keadaan persetujuan milik sendiri (US-104 AC4, TD-709): hanya akun pasien; subjek selalu pasien akun pemanggil,
/// tanpa ID di path (ADR-012 butir 1, KU-03).
pub(super) fn own_consent_status() -> Policy {
    Policy::patient()
}

/// Teks versi terjadwal berikutnya (US-104 AC4): dibaca pasien yang sudah punya akun sebelum tanggal berlakunya,
/// jadi hanya akun pasien (berbeda dengan teks berlaku yang dibaca calon pasien tanpa login).
pub(super) fn upcoming_consent_text() -> Policy {
    Policy::patient()
}

/// Pesanan terdampak penarikan persetujuan milik sendiri (US-1601 AC3): hanya akun pasien; subjek selalu pasien akun
/// pemanggil, tanpa ID di path (ADR-012 butir 1, KU-03).
pub(super) fn withdrawal_impact() -> Policy {
    Policy::patient()
}
