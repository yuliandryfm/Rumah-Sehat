//! Submodul invoice B2B (CR-047 Paket 5a, D4 KEPUTUSAN-1161; US-1906 AC2, US-1909 AC1-AC2, ADR-029 butir 1-2): tabel
//! `b2b_invoice` (T), `b2b_invoice_line` (T), `b2b_invoice_status_event` (R), `b2b_invoice_state` (P); status UP-80
//! lewat `status_flow`. Invoice terbit di transaksi konfirmasi pesanan (`order/confirm.rs` memanggil
//! [`service::issue_in_tx`]); pembatalan + pengganti oleh Keuangan di backoffice (`replace.rs`). Paket 5b: daftar dan
//! detail HR (`read.rs`, `hr_http.rs`), unduhan PDF dengan E-12 (`document.rs`), daftar Keuangan (`http.rs`); status
//! Lewat jatuh tempo diturunkan saat dibaca (KEPUTUSAN-1371, tanpa job). Jurnal tidak diposting (TD-130, TD-131,
//! KEPUTUSAN-707; TD-442). CR-055: ringkasan invoice lewat jatuh tempo (`http.rs`, `read.rs`) dan angka antrean/keputusan
//! persetujuan Keuangan untuk Beranda staf (`staff_home.rs`). CR-051 P6 (US-1920): sisi invoice pembatalan pesanan oleh HR
//! (`order_cancel.rs`, dipanggil `order::cancel`). CR-057 Paket 3 (US-1921, US-1922): pembayaran HR lewat payment
//! gateway (`gateway_payment*.rs`), pelunasan otomatis oleh penerima kanal korporat (`gateway_payment_sink.rs`), dan
//! halaman bayar DOKU tiruan untuk demo (`gateway_payment_sim.rs`, KEPUTUSAN-1773). CR-057 Paket 4A (US-1926 AC4-AC5):
//! nomor faktur pajak klinik dicatat Keuangan atas invoice Lunas, koreksi lewat pembalik (`tax_invoice_ref.rs`).
//! CR-057 Paket 5 (US-1924): rekonsiliasi harian pembayaran gateway (`reconciliation*.rs`; job harian di `rs-backend
//! worker`, laporan Keuangan di backoffice).

pub(super) mod config;
mod document;
pub(super) mod domain;
pub(super) mod dto;
mod gateway_payment;
pub(super) mod gateway_payment_config;
pub(super) mod gateway_payment_domain;
mod gateway_payment_http;
pub(super) mod gateway_payment_repo;
mod gateway_payment_sim;
pub(super) mod gateway_payment_sink;
mod hr_http;
mod http;
pub(super) mod order_cancel;
mod payment;
pub(super) mod payment_domain;
mod payment_dto;
mod payment_http;
mod payment_repo;
mod read;
pub(super) mod reconciliation;
mod reconciliation_domain;
mod reconciliation_dto;
mod reconciliation_http;
mod reconciliation_repo;
mod replace;
pub(super) mod repo;
pub(super) mod service;
pub(super) mod staff_home;
mod tax_invoice_ref;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice invoice B2B dan mutasi bank/pelunasan (Keuangan; US-1909, US-1910).
pub(super) fn backoffice_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(payment_http::router())
        .merge(reconciliation_http::router())
}

/// Rute HR invoice B2B (`/v1/corporate/invoices*`), termasuk pembayaran lewat payment gateway (CR-057 Paket 3).
pub(super) fn corporate_router() -> PolicyRouter<AppState> {
    hr_http::router().merge(gateway_payment_http::router())
}
