//! Kebijakan endpoint modul `identity` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{Policy, PublicReason};

/// Pendaftaran pasien dan kirim ulang verifikasi email: tanpa login karena akun belum ada atau belum dapat
/// masuk (ADR-011 butir 6, US-101 AC2b), dengan batas laju per alamat IP.
pub(super) fn registration() -> Policy {
    Policy::Public(PublicReason::AccountRegistration)
}
