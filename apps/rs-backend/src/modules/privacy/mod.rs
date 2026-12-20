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
//! US-1603 (bagian backend): pemrosesan permintaan oleh Petugas PDP (`/backoffice/v1/data-subject-requests`; tabel DD
//! A17.4 tanggapan), berkas `dsr_staff_*`; berkas bukti pengerjaan (AC7) di `dsr_evidence`.
//!
//! US-1603 AC5: perbaikan data diri subjek permintaan perbaikan oleh Petugas PDP
//! (`/backoffice/v1/data-subject-requests/{request_id}/subject-profile`; tulisan lewat `profile::api`), berkas
//! `dsr_correction_*`.
//!
//! US-1601 AC1 (bagian backend, baca saja): daftar persetujuan milik pasien `GET /patient/v1/consents`, berkas
//! `records_*`.
//!
//! US-1601 AC2, AC4 (bagian backend): penarikan persetujuan `POST /patient/v1/consents/withdrawals`, berkas
//! `withdraw_*`; status "Persetujuan ditarik" lewat `profile::api`. AC3 (pesanan terdampak): berkas `impact_*`.
//!
//! US-104 AC4 (bagian pemberitahuan versi baru) dan TD-709: keadaan persetujuan pasien
//! `GET /patient/v1/consent-status` dan teks versi terjadwal `GET /patient/v1/consent-texts/upcoming`, berkas
//! `status_*`.
//!
//! US-104 AC5 (TD-736) dan US-1601 AC2 / US-1603 AC6 (TD-708): gerbang persetujuan untuk pemesanan baru di
//! `privacy::api` (`booking_consent_gate`, `booking_consent_gate_in_tx`), berkas `gate_service`. US-1601 AC3
//! (TD-709): pesanan terdampak sebelum penarikan `GET /patient/v1/consents/withdrawal-impact`, berkas `impact_*`.
//!
//! US-104 AC4 (bagian pemberitahuan versi baru) dan TD-709: keadaan persetujuan pasien
//! `GET /patient/v1/consent-status` dan teks versi terjadwal `GET /patient/v1/consent-texts/upcoming`, berkas
//! `status_*`.
//!
//! US-1604 (bagian backend): salinan data pribadi (`/patient/v1/data-subject-requests/{request_id}/data-export`; tabel
//! DD A17.5), berkas `export_*`.

pub mod api;
mod domain;
mod dsr_correction_dto;
mod dsr_correction_http;
mod dsr_correction_repo;
mod dsr_correction_service;
mod dsr_domain;
mod dsr_dto;
mod dsr_evidence;
mod dsr_http;
mod dsr_repo;
mod dsr_service;
mod dsr_staff_dto;
mod dsr_staff_http;
mod dsr_staff_repo;
mod dsr_staff_service;
mod error;
mod export_domain;
mod export_dto;
mod export_http;
mod export_repo;
mod export_service;
mod gate_service;
mod grant_http;
mod grant_repo;
mod grant_service;
mod http;
mod impact_http;
mod impact_service;
mod policy;
mod records_http;
mod records_service;
mod repo;
mod service;
mod status_http;
mod status_service;
mod withdraw_http;
mod withdraw_repo;
mod withdraw_service;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute API pasien modul ini (`openapi/pasien.json`), masing-masing dengan kebijakannya (KEPUTUSAN-127).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(dsr_http::router())
        .merge(records_http::router())
        .merge(grant_http::router())
        .merge(withdraw_http::router())
        .merge(export_http::router())
        .merge(status_http::router())
        .merge(impact_http::router())
}

/// Rute API backoffice modul ini (`openapi/backoffice.json`): pemrosesan permintaan hak subjek data oleh Petugas PDP
/// (US-1603).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    dsr_staff_http::router().merge(dsr_correction_http::router())
}
