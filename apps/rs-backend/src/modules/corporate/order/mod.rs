//! Submodul pesanan korporat (CR-047 Paket 2, D4 KEPUTUSAN-1161): tabel `corporate_order` (T),
//! `corporate_order_status_event` (R), `corporate_order_state` (P); status UP-80 lewat `status_flow`; daftar dan detail
//! untuk HR (`/v1/corporate/orders*`). Paket 3: ringkasan (`POST /v1/corporate/order-quotes`) dan konfirmasi
//! (`POST /v1/corporate/orders`) dengan harga terkunci `corporate_order_price_lock` (`confirm.rs`, `quote.rs`); invoice
//! milik Paket 5. CR-051 P4: pratinjau peserta pilihan grup dan snapshot peserta saat konfirmasi (`participants.rs`,
//! `selection.rs`, `participant_repo.rs`). CR-051 P6 (US-1920): pembatalan pesanan oleh HR sebelum dibayar
//! (`cancel.rs`, bersama `billing::order_cancel`). Hanya [`router`] dan item yang diekspor ulang `corporate::api` yang terlihat di
//! luar submodul.

mod cancel;
mod confirm;
pub(super) mod domain;
mod dto;
mod http;
mod participant_repo;
mod participants;
mod quote;
pub(super) mod repo;
mod selection;
pub(super) mod service;

pub(super) use confirm::ORDER_POLICY;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR pesanan korporat.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}
