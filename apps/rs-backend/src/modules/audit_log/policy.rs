//! Kebijakan endpoint modul `audit_log` (coding-standards §1.3, KEPUTUSAN-127, ADR-012 butir 1).

use authz::{AdminSubRole, Policy};

/// Halaman Audit Log (`/backoffice/v1/audit-*`): hanya admin Ruang Sehat bersub-peran Auditor atau Super Admin
/// (PRD §7.5 `[UP-18]`, US-1502 AC3, ADR-009 butir 8). Selain keduanya dijawab `403`, token realm lain `401`, dan
/// rute tanpa kebijakan tidak dapat dirakit (default deny, KU-03). Super Admin hanya membaca; ekspor (US-1503)
/// khusus Auditor ([`exporter`]).
pub(super) fn reader() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Auditor, AdminSubRole::SuperAdmin])
}

/// Ekspor CSV Audit Log (`/backoffice/v1/audit-export*`): hanya Auditor. Super Admin ditolak `403` (PRD §3.1,
/// US-1503 AC2), sub-peran lain juga, token realm lain `401`, rute tanpa kebijakan tidak dapat dirakit.
pub(super) fn exporter() -> Policy {
    Policy::rs_admin(&[AdminSubRole::Auditor])
}
