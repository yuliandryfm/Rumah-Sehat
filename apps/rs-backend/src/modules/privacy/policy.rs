//! Kebijakan endpoint modul `privacy` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{Policy, PublicReason};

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
