//! Modul `catalog` (kode modul 05 "Katalog", docs/04-arsitektur.md §3; docs/05-response-codes.md modul `05`).
//! CR-047 C8 (CR-023, KEPUTUSAN-547/548): master jenis layanan Ruang Sehat, pilihan layanan oleh rekanan, dan harga
//! rekanan per layanan yang diisi staf Ruang Sehat lewat Backoffice saat onboarding. US-1905: katalog paket
//! korporat untuk HR perusahaan Aktif, harga dihitung server (AB-80).
//!
//! Tabel milik modul: `partner` (A5.1), `margin_rule` (A6.1), `service_type`, `partner_service_offer`,
//! `partner_service_price` (A7.8-A7.10), `tax_rate` (A6.8, EN-24: tarif pajak PB-21, dibaca `pricing`;
//! endpoint tulis milik US-812 AC4). Pendaftaran rekanan (US-205) dan pengaturan margin (US-809) menulis `partner`
//! dan `margin_rule` di task masing-masing; modul ini hanya membacanya.
//! Rancangan: master hanya ditulis Super Admin (KEPUTUSAN-577); besaran margin masih belum diputuskan (gagal-tertutup):
//! `docs/cr/CR-047-bo-korporat-fase-1.md` §18. Submodul privat; hanya `api` yang terlihat dari luar.

pub mod api;
mod domain;
mod dto;
mod error;
mod finance;
mod finance_dto;
mod finance_http;
mod finance_repo;
mod http;
mod policy;
mod pricing;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice master jenis layanan, pilihan layanan, dan harga rekanan (`openapi/backoffice.json`).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(http::backoffice_router())
        .merge(finance_http::router())
}

/// Rute katalog paket korporat untuk HR (`/v1/corporate/catalog`, `openapi/korporat.json`).
pub(crate) fn corporate_router() -> PolicyRouter<AppState> {
    http::corporate_router()
}
