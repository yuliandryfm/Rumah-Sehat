//! Modul `catalog` (kode modul 05 "Katalog", docs/04-arsitektur.md §3; docs/05-response-codes.md modul `05`).
//! CR-047 C8 (CR-023, KEPUTUSAN-547/548): master jenis layanan Ruang Sehat, pilihan layanan oleh rekanan, dan harga
//! rekanan per layanan yang diisi staf Ruang Sehat lewat Backoffice saat onboarding. US-1905: katalog paket
//! korporat untuk HR perusahaan Aktif, harga dihitung server (AB-80).
//!
//! Tabel milik modul: `partner` (A5.1), `margin_rule` (A6.1), `service_type`, `partner_service_offer`,
//! `partner_service_price` (A7.8-A7.10), `tax_rate` (A6.8, EN-24: tarif pajak PB-21, dibaca `pricing`;
//! endpoint tulis milik US-812 AC4). Pendaftaran rekanan oleh Verifikator (US-205 AC1, `onboarding`) menulis `partner`,
//! `partner_capability` (A5.2), dan `partner_license_document` (A5.3); pengaturan margin (US-809) menulis
//! `margin_rule` di task-nya.
//! Rancangan: master hanya ditulis Super Admin (KEPUTUSAN-577); besaran margin masih belum diputuskan (gagal-tertutup):
//! `docs/cr/CR-047-bo-korporat-fase-1.md` §18. US-401 (bagian backend): pencarian klinik dan lab aktif dan terintegrasi
//! beserta layanannya untuk aplikasi pasien (`patient_catalog`) dengan harga bayar yang sama dengan US-601
//! (KEPUTUSAN-2060), penanda dapat dipesan (KEPUTUSAN-2062), dan jadwal tersedia satu layanan dari salinan slot
//! rekanan yang dipetakan ke ID pilihan layanan (`patient_slots`, KEPUTUSAN-2061). US-601/US-602 (bagian backend): informasi biaya per layanan per rekanan tanpa login (`patient_price`), harga bayar = harga
//! rekanan + margin berlaku untuk satu orang (KEPUTUSAN-1766). US-202 bagian B1:
//! daftar klinik penaung aktif untuk pendaftaran tenaga kesehatan (`clinic_directory`). US-1402: slot dan kuota dari
//! sistem rekanan (`partner_slot`, A7.4), ditulis modul `integration_gateway` lewat `api` dengan `authz::PartnerScope`.
//! US-402: pilihan layanan, harga satu orang, slot, dan kartu rekanan untuk pemesanan pendaftaran klinik/lab oleh modul
//! `ordering` (`patient_booking`). KEPUTUSAN-1471 (TD-580): gambar paket per jenis layanan diunggah Super Admin dan disajikan
//! ke kartu katalog HR (`service_type_image`). Submodul privat; hanya `api` yang terlihat dari luar.

pub mod api;
mod clinic_directory;
mod clinic_directory_http;
mod clinic_directory_repo;
mod consultation_clinic;
mod consultation_price;
mod domain;
mod dto;
mod error;
mod finance;
mod finance_dto;
mod finance_http;
mod finance_repo;
mod http;
mod integration_status;
mod onboarding;
mod onboarding_dto;
mod onboarding_edit;
mod onboarding_http;
mod onboarding_repo;
mod partner_slot;
mod patient_booking;
mod patient_catalog;
mod patient_dto;
mod patient_http;
mod patient_price;
mod patient_repo;
mod patient_slots;
mod payment_target;
mod policy;
mod pricing;
mod repo;
mod service;
mod service_type_image;
mod service_type_image_http;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute backoffice master jenis layanan, pilihan layanan, dan harga rekanan (`openapi/backoffice.json`).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(http::backoffice_router())
        .merge(finance_http::router())
        .merge(onboarding_http::router())
        .merge(service_type_image_http::backoffice_router())
}

/// Rute pencarian klinik dan lab untuk aplikasi pasien (`/patient/v1/partners`, `openapi/pasien.json`, US-401), jadwal
/// tersedia satu layanan (`/patient/v1/service-offers/{offer_id}/slots`, US-401/US-402, login pasien), dan
/// informasi biaya MCU dan lab tanpa login (`/patient/v1/service-offers`, US-601, US-602).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    patient_http::router()
}

/// Rute katalog paket korporat untuk HR (`/v1/corporate/catalog`, `openapi/korporat.json`) dan gambar paket per jenis
/// layanan (`/v1/corporate/service-type-images/{image_id}`, KEPUTUSAN-1471).
pub(crate) fn corporate_router() -> PolicyRouter<AppState> {
    PolicyRouter::new()
        .merge(http::corporate_router())
        .merge(service_type_image_http::corporate_router())
}

/// Rute daftar klinik penaung untuk pendaftaran tenaga kesehatan (`/practitioner/v1/clinics`, `openapi/nakes.json`,
/// US-202 AC4).
pub(crate) fn practitioner_router() -> PolicyRouter<AppState> {
    clinic_directory_http::router()
}
