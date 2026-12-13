//! Modul `privacy` (kode modul 15, "Privasi" docs/04-arsitektur.md §3; tabel DD A3). Hanya `api` yang
//! terlihat dari luar modul (coding-standards §1.3).
//!
//! F1-T49: versi teks dan butir persetujuan (US-104 AC1, AC3): seed versi draf lewat migrasi data
//! (UP-75 a, KEPUTUSAN-289) dan endpoint teks yang berlaku `GET /patient/v1/consent-texts/current`.
//!
//! US-104 AC4 (TD-689): persetujuan ulang pasien atas versi teks yang berlaku `POST /patient/v1/consents`, berkas
//! `grant_*`.
//!
//! US-1602 (bagian backend): permintaan hak subjek data pasien (`/patient/v1/data-subject-requests`; tabel DD
//! A17.1-A17.3), berkas `dsr_*`.
//!
//! US-1601 AC1 (bagian backend, baca saja): daftar persetujuan milik pasien `GET /patient/v1/consents`, berkas
//! `records_*`. Penarikan (AC2-AC4) belum ada.

pub mod api;
mod domain;
mod dsr_domain;
mod dsr_dto;
mod dsr_http;
mod dsr_repo;
mod dsr_service;
mod error;
mod grant_http;
mod grant_repo;
mod grant_service;
mod http;
mod policy;
mod records_http;
mod records_service;
mod repo;
mod service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute API pasien modul ini (`openapi/pasien.json`), masing-masing dengan kebijakannya (KEPUTUSAN-127).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(dsr_http::router())
        .merge(records_http::router())
        .merge(grant_http::router())
}
