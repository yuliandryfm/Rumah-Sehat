//! Modul `practitioner` (kode modul 03 "Tenaga kesehatan", docs/04-arsitektur.md §3; DD A4). Hanya `api` yang
//! terlihat dari luar modul (coding-standards §1.3).
//!
//! US-202 bagian B1 (KEPUTUSAN-1742): profil tenaga kesehatan (`health_worker`, A4.1) dan nomor izinnya
//! (`health_worker_license`, A4.2) yang dibuat saat pendaftaran mandiri di transaksi milik modul `identity`
//! (pola pendaftaran pasien yang memanggil `profile::api`). Berkas STR/SIP/surat penugasan diunggah setelah login
//! pertama (bagian B2), sehingga baris izin saat pendaftaran belum berberkas.
//!
//! US-202 bagian B2: layanan mandiri tenaga kesehatan yang sudah login (`self_service*`): status verifikasi dan unggah
//! berkas STR/SIP (`/practitioner/v1`, realm `nakes`).
//! US-203 (verifikasi tenaga kesehatan oleh Verifikator di Back Office): `review*` (antrean, detail, berkas, konfirmasi
//! afiliasi `health_worker_affiliation_confirmation` A4.3, keputusan `health_worker_verification_decision` A4.4).
//! US-303 (aplikasi pasien): `patient_search*` membaca tarif `consultation_rate` (A4.5) dan slot `consultation_slot`
//! (A4.8) untuk mencari tenaga kesehatan yang siap melayani; penulis tarif (US-301) dan jadwal (US-302) belum ada.
//! US-304 (ADR-038): `consultation_booking` membaca slot, tarif berlaku, dan syarat siap melayani di transaksi pemesanan
//! dan pembayaran milik modul `ordering`, serta memesan slot saat pesanan dikonfirmasi.

use crate::app::AppState;
use authz::PolicyRouter;

pub mod api;
mod consultation_booking;
mod domain;
mod repo;
mod self_service;
mod self_service_error;
mod self_service_http;
mod self_service_repo;

/// Rute API aplikasi tenaga kesehatan modul ini (`openapi/nakes.json`, `/practitioner/v1`): status verifikasi dan
/// unggah berkas dokumen izin oleh tenaga kesehatan sendiri (US-202 B2).
pub(crate) fn practitioner_router() -> PolicyRouter<AppState> {
    self_service_http::router()
}

mod patient_search;
mod patient_search_http;
mod patient_search_repo;

/// Rute aplikasi pasien modul ini (`openapi/pasien.json`, `/patient/v1`): cari dan pilih tenaga kesehatan yang siap
/// melayani beserta slot kosongnya (US-303), hanya akun pasien.
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    patient_search_http::router()
}

mod review;
mod review_domain;
mod review_dto;
mod review_http;
mod review_repo;

/// Rute Back Office verifikasi tenaga kesehatan (US-203, `/backoffice/v1`), hanya Verifikator.
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    review_http::router()
}
