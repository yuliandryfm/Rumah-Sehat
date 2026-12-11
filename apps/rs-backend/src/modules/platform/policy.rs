//! Kebijakan endpoint modul `platform` (coding-standards §1.3, KEPUTUSAN-127).

use authz::{AdminSubRole, Policy, PublicReason};

/// Endpoint kesehatan: tanpa login, dibaca pemeriksa luar dan load balancer; respons tanpa data
/// pribadi (F1-T11, ADR-012 butir 3).
pub(super) fn health() -> Policy {
    Policy::Public(PublicReason::Operational)
}

/// Parameter bisnis PB-01-PB-10 dan PB-15-PB-20: baca dan tulis hanya Super Admin (PRD §3.7 kolom "Diatur oleh",
/// US-812 "Sebagai Super Admin"). Sub-peran lain `403` (tercatat middleware), realm lain `401`.
pub(super) fn business_parameters() -> Policy {
    Policy::rs_admin(&[AdminSubRole::SuperAdmin])
}
