//! Modul `audit_log` (kode modul 14, docs/coding-standards.md §1.3; ADR-009 butir 8): halaman Audit Log
//! backoffice (US-1502). Hanya `api` yang terlihat dari luar modul.
//!
//! Hanya membaca database audit lewat login `rs_audit_reader_login` (`SELECT` saja); SQL ada di crate
//! `audit-store`. Tidak ada rute ubah atau hapus audit log (US-1504 AC1). Ekspor (US-1503) bukan bagian
//! modul ini. Rute: `GET /backoffice/v1/audit-events`, `GET /backoffice/v1/audit-events/{event_id}`, dan
//! `GET /backoffice/v1/audit-sync-status` (`openapi/backoffice.json`), hanya untuk Auditor dan Super Admin.

pub mod api;
mod domain;
mod dto;
mod error;
mod http;
mod policy;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice Audit Log (`/backoffice/v1`, realm `admin`, sub-peran Auditor atau Super Admin).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
}
