//! Modul `platform` (kode modul 17): endpoint kesehatan (F1-T11), berkas unggahan (F1-T29: slot unggah,
//! URL bertanda tangan, validasi isi, `stored_file`; TD-17: tombstone, pembersih, rekonsiliasi), dan URL
//! unduh berumur pendek setelah otorisasi dan E-05 (F1-T30). Hanya `api` yang terlihat dari luar modul
//! (coding-standards §1.3); submodul lain privat. Endpoint HTTP berkas dibuat modul pemakai (misalnya
//! pengajuan identitas F1-T60) setelah validasi token tersedia. Parameter bisnis US-812 (PB-01-PB-10, PB-15-PB-20,
//! DD A6.3): Back Office Super Admin dan pembacaan nilai berlaku per instan untuk modul pemakai (`api`).

pub mod api;
mod domain;
mod dto;
mod error;
mod generated;
mod http;
mod integration_outbox;
mod parameter;
mod parameter_http;
mod parameter_repo;
mod parameter_service;
mod pdf;
mod policy;
mod repo;
mod service;
mod workday;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute modul ini beserta metadata OpenAPI-nya (rute dan spesifikasi dibangun dari anotasi yang
/// sama, sehingga tidak dapat berbeda: ADR-022 butir 3), masing-masing dengan kebijakannya
/// (`policy.rs`, KEPUTUSAN-127).
pub(crate) fn router() -> PolicyRouter<AppState> {
    http::router()
}

/// Rute Back Office modul ini (`openapi/backoffice.json`): parameter bisnis US-812, hanya Super Admin.
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    parameter_http::router()
}
