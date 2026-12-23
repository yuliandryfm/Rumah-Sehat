//! Kebijakan endpoint modul `notification` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::Policy;

/// Kotak notifikasi milik sendiri (US-1001 AC4): hanya akun pasien; penerima selalu akun pemanggil (tanpa ID akun di
/// path), notifikasi per ID diperiksa kepemilikannya di query (KU-03).
pub(super) fn own_inbox() -> Policy {
    Policy::patient()
}

/// Kotak notifikasi tenaga kesehatan sendiri (US-1003, TD-1003): hanya akun tenaga kesehatan realm `nakes`; penerima
/// selalu akun pemanggil, sama dengan [`own_inbox`].
pub(super) fn own_practitioner_inbox() -> Policy {
    Policy::health_worker()
}
