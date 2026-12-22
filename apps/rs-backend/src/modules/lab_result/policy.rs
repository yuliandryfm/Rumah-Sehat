//! Kebijakan endpoint modul `lab_result` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::Policy;

/// Hasil lab sisi pasien (`/patient/v1/lab-results`, US-902): hanya akun berjenis pasien. Kepemilikan pesanan dan
/// penerima layanan diperiksa per objek di service (KU-03: milik akun lain = 404).
pub(super) fn patient() -> Policy {
    Policy::patient()
}
