//! Modul `integration_gateway` (kode modul 13, "Gateway integrasi" docs/04-arsitektur.md §3; ADR-014). Modul kritis T1
//! (autentikasi klien, idempotensi). Hanya `api` yang terlihat dari luar modul (coding-standards §1.3).
//!
//! US-1401 dan US-1402 (bagian masuk): Partner Integration API v1 di `/partner/v1` (`openapi/partner-v1.json`,
//! KEPUTUSAN-120). Klien integrasi realm `integrasi` (OAuth 2.0 client credentials) dipetakan ke rekanan lewat
//! `integration_client` (A18.1) oleh [`api::IntegrationClientDirectory`] di penegak `authz`. Pesan masuk: kunci
//! idempotensi 7 hari (A18.3), validasi seluruh pesan dalam satu transaksi, log galat tanpa nilai pesan (A18.4), batas
//! laju per rekanan, dan batas ukuran pesan. Data slot milik modul `catalog` (A7.4) ditulis lewat `catalog::api`.
//!
//! US-1403 (bagian keluar, `outbound*`): port keluar [`api::PartnerOutboundPort`] (pemeriksaan harga/ketersediaan dan
//! penahanan sinkron 5 detik, kirim pesanan, kirim pembatalan) dengan adaptor HTTPS bertanda tangan HMAC dan
//! pencegahan SSRF, outbox `integration_outbox` (lewat modul platform) dengan pekerja percobaan ulang, log percobaan
//! (A18.5), dan URL endpoint rekanan (A18.2).
//!
//! Belum di sini (task lain): penyusun isi pesanan dan pemanggilan dari alur pemesanan (US-402), pemasangan pekerja
//! outbox dan adaptor di proses `worker`/`api`, status integrasi dan pemantauan (US-1405, A18.6), pengelolaan klien
//! integrasi dan URL endpoint di Backoffice, serta pembersihan kunci dan outbox selesai.

pub mod api;
mod domain;
mod error;
mod http;
mod outbound;
mod outbound_http;
mod outbound_repo;
mod outbound_service;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute Partner Integration API v1 (`openapi/partner-v1.json`), masing-masing dengan kebijakan klien integrasi.
pub(crate) fn partner_router() -> PolicyRouter<AppState> {
    http::router()
}
