//! Modul `profile` (kode modul 02): pasien, penerima layanan, alamat, dan identitas (DD A2). Hanya `api`
//! yang terlihat dari luar modul (coding-standards §1.3).
//!
//! F1-T38: pemilik penerima layanan untuk relasi kepemilikan `authz::care_recipient_access`.
//! F1-T60/F1-T61 (reference implementation US-106): use case dan endpoint identitas pasien
//! (`/patient/v1`, `openapi/pasien.json`). Endpoint profil lain dibuat task masing-masing.
//! F1-T62 (reference implementation US-201): use case dan endpoint Verifikator (`/backoffice/v1`,
//! `openapi/backoffice.json`): antrean, detail, URL foto dokumen, setujui/tolak.
//! F1-T56 (US-105): profil data diri dan alamat jamak pasien (`/patient/v1/profile`, `/patient/v1/addresses`);
//! perubahan nama atau tanggal lahir pada identitas disetujui membuat permintaan verifikasi `profile_changed`.
//! US-107: gerbang layanan berverifikasi (konsultasi, home visit, pendaftaran klinik/lab) berdasarkan status
//! identitas penerima layanan (`eligibility.rs`, `GET /patient/v1/care-recipients/{id}/service-eligibility`).
//! US-108/US-109: anggota keluarga (`family*.rs`, `/patient/v1/family-members`, `/patient/v1/family-member-requirements`).

pub mod api;
mod correction;
mod correction_repo;
mod domain;
mod dto;
mod eligibility;
mod error;
mod export;
mod family;
mod family_dto;
mod family_http;
mod family_repo;
mod family_rules;
mod http;
mod policy;
mod processing;
mod processing_repo;
mod profile_dto;
mod profile_http;
mod profile_rules;
mod profile_service;
mod repo;
mod self_decision;
mod service;
mod verification;
mod verifier_dto;
mod verifier_http;

use crate::app::AppState;
use authz::PolicyRouter;

/// Rute aplikasi pasien modul ini (`/patient/v1`, realm `pasien`).
pub(crate) fn patient_router() -> PolicyRouter<AppState> {
    http::router()
        .merge(profile_http::router())
        .merge(family_http::router())
}

/// Rute backoffice Verifikator modul ini (`/backoffice/v1`, realm `admin`, sub-peran Verifikator).
pub(crate) fn backoffice_router() -> PolicyRouter<AppState> {
    verifier_http::router()
}
