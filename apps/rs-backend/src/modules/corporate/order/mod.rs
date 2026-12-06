//! Submodul pesanan korporat (CR-047 Paket 2, D4 KEPUTUSAN-1161): tabel `corporate_order` (T),
//! `corporate_order_status_event` (R), `corporate_order_state` (P); status UP-80 lewat `status_flow`; daftar dan detail
//! untuk HR (`/v1/corporate/orders*`). Pembuatan dan konfirmasi pesanan (ringkasan, harga terkunci, invoice) milik
//! Paket 3. Hanya [`router`] dan item yang diekspor ulang `corporate::api` yang terlihat di luar submodul.

pub(super) mod domain;
mod dto;
mod http;
pub(super) mod repo;
pub(super) mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR pesanan korporat.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}
