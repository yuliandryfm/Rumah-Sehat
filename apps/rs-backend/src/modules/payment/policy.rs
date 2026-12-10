//! Kebijakan endpoint modul `payment` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1; default deny).

use authz::{AdminSubRole, Policy};

/// Membaca dan mengisi tarif biaya layanan pembayaran segmen korporat: hanya Keuangan (US-1927, ADR-036 butir 5 "diatur
/// Keuangan", DD A6.4). Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn corporate_payment_fees() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Finance])
}
