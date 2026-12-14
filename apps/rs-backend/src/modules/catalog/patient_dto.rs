//! DTO pencarian klinik dan lab untuk aplikasi pasien (US-401). Field JSON snake_case bahasa Inggris (coding-standards
//! §2.5). Tanpa harga, margin, dan data kontak (lihat `patient_catalog`).

use super::patient_catalog::{PatientPartner, PatientPartnerType, PatientService};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

/// Jenis rekanan yang dapat dicari pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientPartnerTypeDto {
    /// Klinik.
    Clinic,
    /// Laboratorium.
    Lab,
}

impl From<PatientPartnerTypeDto> for PatientPartnerType {
    fn from(v: PatientPartnerTypeDto) -> Self {
        match v {
            PatientPartnerTypeDto::Clinic => Self::Clinic,
            PatientPartnerTypeDto::Lab => Self::Lab,
        }
    }
}

impl From<PatientPartnerType> for PatientPartnerTypeDto {
    fn from(v: PatientPartnerType) -> Self {
        match v {
            PatientPartnerType::Clinic => Self::Clinic,
            PatientPartnerType::Lab => Self::Lab,
        }
    }
}

/// Filter dan halaman pencarian klinik dan lab (US-401 AC1, AC3). Semua filter opsional; teks kosong = tanpa filter.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PartnerSearchParams {
    /// Jenis rekanan; kosong = klinik dan lab.
    pub(super) partner_type: Option<PatientPartnerTypeDto>,
    /// Bagian nama kota rekanan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) city: Option<String>,
    /// Bagian nama layanan atau pemeriksaan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu layanan rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientServiceDto {
    /// ID pilihan layanan rekanan (dipakai saat memesan).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// ID jenis layanan di master Ruang Sehat (sama untuk rekanan yang berbeda).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    service_type_id: String,
    /// Nama layanan atau pemeriksaan.
    #[schema(example = "Pemeriksaan darah lengkap")]
    name: String,
    /// Deskripsi atau isi layanan; `null` bila tidak ada.
    #[schema(required)]
    description: Option<String>,
}

impl From<PatientService> for PatientServiceDto {
    fn from(s: PatientService) -> Self {
        Self {
            id: s.offer_id.hyphenated().to_string(),
            service_type_id: s.service_type_id.hyphenated().to_string(),
            name: s.name,
            description: s.description,
        }
    }
}

/// Satu klinik atau lab beserta layanannya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPartnerDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    id: String,
    /// Nama tampilan rekanan.
    #[schema(example = "Lab Rekanan Z")]
    display_name: String,
    partner_type: PatientPartnerTypeDto,
    #[schema(example = "Jl. Contoh No. 1")]
    address_line: String,
    #[schema(example = "Kota Makassar")]
    city_name: String,
    #[schema(example = "Sulawesi Selatan")]
    province_name: String,
    /// Zona waktu lokasi rekanan (nama IANA) untuk label jadwal, misalnya "WITA" (AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    /// Lintang lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    latitude: Option<f64>,
    /// Bujur lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    longitude: Option<f64>,
    /// Layanan rekanan. Pada hasil pencarian dengan `q`, hanya layanan yang namanya cocok.
    services: Vec<PatientServiceDto>,
}

impl From<PatientPartner> for PatientPartnerDto {
    fn from(p: PatientPartner) -> Self {
        Self {
            id: p.id.hyphenated().to_string(),
            display_name: p.display_name,
            partner_type: p.partner_type.into(),
            address_line: p.address_line,
            city_name: p.city_name,
            province_name: p.province_name,
            time_zone: p.time_zone,
            latitude: p.latitude,
            longitude: p.longitude,
            services: p.services.into_iter().map(Into::into).collect(),
        }
    }
}

envelope_schema!(
    /// Respons satu halaman hasil pencarian klinik dan lab.
    PatientPartnerPageEnvelope {
        page: PatientPartnerDto,
        PatientPartnerPageData
    }
);
envelope_schema!(
    /// Respons detail satu klinik atau lab.
    PatientPartnerEnvelope {
        data: PatientPartnerDto
    }
);
