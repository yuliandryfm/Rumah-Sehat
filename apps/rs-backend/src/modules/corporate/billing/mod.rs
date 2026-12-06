//! Submodul invoice B2B (CR-047 Paket 5a, D4 KEPUTUSAN-1161; US-1906 AC2, US-1909 AC1-AC2, ADR-029 butir 1-2): tabel
//! `b2b_invoice` (T), `b2b_invoice_line` (T), `b2b_invoice_status_event` (R), `b2b_invoice_state` (P); status UP-80
//! lewat `status_flow`. Invoice terbit di transaksi konfirmasi pesanan (`order/confirm.rs` memanggil
//! [`service::issue_in_tx`]); pembatalan + pengganti oleh Keuangan di backoffice (`replace.rs`). Daftar, detail, unduhan
//! HR, dan job lewat jatuh tempo milik Paket 5b. Jurnal tidak diposting (TD-130, TD-131, KEPUTUSAN-707; TD-442).

pub(super) mod config;
pub(super) mod domain;
pub(super) mod dto;
mod http;
mod replace;
pub(super) mod repo;
pub(super) mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice invoice B2B (Keuangan).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
}
