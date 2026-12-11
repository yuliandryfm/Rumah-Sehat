//! Submodul penonaktifan dan pengaktifan kembali perusahaan oleh Verifikator (US-1916 AC2, TD-642; reaktivasi TD-51,
//! `[USER]` Q22 = A). Rute backoffice berkebijakan `policy::verifier()`:
//!
//! - `POST /backoffice/v1/corporate-clients/{corporate_client_id}/deactivate`: Aktif → Nonaktif. Semua akun HR
//!   perusahaan itu ditolak `401` `2004` pada permintaan berikutnya (KU-10).
//! - `POST /backoffice/v1/corporate-clients/{corporate_client_id}/reactivate`: Nonaktif → Aktif, ditolak `3116` bila NIB
//!   dipakai perusahaan Aktif lain.
//! - `GET /backoffice/v1/corporate-clients/{corporate_client_id}/status-changes`: status saat ini dan riwayat.
//!
//! Tabel (migrasi `20261211200000`): `corporate_client_status_change` (Transaksi). Hanya [`backoffice_router`] yang
//! terlihat di luar submodul.

mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice perubahan status perusahaan (Verifikator).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
}
