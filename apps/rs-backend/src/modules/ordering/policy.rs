//! Kebijakan endpoint modul `ordering` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::Policy;

/// Pendaftaran klinik/lab sisi pasien (`/patient/v1/clinic-lab-registrations`, US-402): hanya akun berjenis pasien.
/// Relasi ke penerima layanan dan kepemilikan pesanan diperiksa per objek di service (KU-03: milik akun lain = 404).
pub(super) fn patient() -> Policy {
    Policy::patient()
}
