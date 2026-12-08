//! Submodul kerangka dan Beranda member area HR (hanya baca): `GET /v1/corporate/me` (kartu perusahaan dan identitas
//! HR, TD-500) dan `GET /v1/corporate/home-summary` (ringkasan Beranda perusahaan Aktif, KEPUTUSAN-1439). Tanpa tabel
//! baru; membaca tabel modul Korporat dengan filter perusahaan sesi, dan nama/status akun HR lewat `identity::api`.
//! Hanya [`router`] yang terlihat di luar submodul.

/// DTO status perusahaan dipakai ulang submodul `company_profile` (CR-054) supaya skema OpenAPI-nya satu.
pub(super) mod dto;
mod http;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute HR kerangka dan Beranda.
pub(super) fn router() -> PolicyRouter<AppState> {
    http::router()
}
