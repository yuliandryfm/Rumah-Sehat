//! Modul `payment` (kode modul 08 "Pembayaran", docs/04-arsitektur.md §3; coding-standards §1.3). T1
//! (ADR-015; verifikasi notifikasi penyedia ADR-014/NFR-INT-04).
//!
//! US-802 slice 1 (CR-047 gelombang 1): port adaptor payment gateway, aturan status percobaan pembayaran dan
//! penilaian dana masuk, verifikasi notifikasi HTTP DOKU non-SNAP, dan penyimpanan notifikasi terverifikasi
//! yang idempoten (`payment_gateway_notification`, DD A12.4).
//!
//! CR-057 Paket 2 "saluran DOKU bersama" (ADR-033, ADR-036 butir 6–7; TD-126, TD-127): rute notifikasi
//! `POST /webhook/doku/payment-notifications` (`http.rs`), adaptor DOKU Checkout pembuatan pembayaran dan cek status
//! (`doku_checkout.rs`), dan job pemroses notifikasi dengan pemilahan pasien/korporat dan cek status wajib
//! (`notification_job.rs`). Tabel percobaan pembayaran (A12 pasien, `b2b_payment_*` korporat) menyusul di paket
//! masing-masing. Submodul privat; hanya `api` yang terlihat dari luar.
//!
//! CR-057 Paket 1C (US-1927, ADR-036 butir 5): tarif biaya layanan pembayaran per segmen dan metode
//! (`payment_method_fee`, DD A6.4), diatur Keuangan di Back Office, dan perhitungan biaya metode untuk invoice
//! korporat (`fee`).

use crate::app::AppState;
use authz::PolicyRouter;

pub mod api;
mod doku;
mod doku_checkout;
mod doku_simulation;
mod domain;
mod error;
mod fee;
mod fee_http;
mod fee_repo;
mod fee_service;
mod gateway;
mod http;
mod json_text;
mod notification_job;
mod policy;
mod reference;
mod repo;
mod service;

/// Rute notifikasi payment gateway (`openapi/webhook.json`, namespace `/webhook/<penyedia>`, KEPUTUSAN-120).
pub(crate) fn webhook_router() -> PolicyRouter<AppState> {
    http::router()
}

/// Rute Back Office tarif biaya layanan pembayaran korporat (`openapi/backoffice.json`).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    fee_http::router()
}
