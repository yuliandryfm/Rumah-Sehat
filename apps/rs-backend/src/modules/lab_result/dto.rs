//! DTO hasil lab sisi pasien (`/patient/v1/lab-results`, US-902). Field JSON snake_case bahasa Inggris
//! (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1). URL unduh rahasia berumur pendek: `Debug`
//! tanpa URL (ADR-018 butir 3). Daftar tanpa nilai hasil; nilai terstruktur hanya di detail satu versi (TD-1100) yang
//! `Debug`-nya tanpa nilai.

use super::domain::LabTest;
use super::service::{
    CorporateResultView, DownloadView, ResultView, VersionDetailView, VersionView,
};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Halaman daftar hasil lab.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (posisi hasil terakhir; jangan disusun sendiri).
    #[param(
        pattern = "^[0-9]{1,20}\\.[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah hasil per halaman (1-100, bawaan 20). Satu hasil selalu dikirim utuh dengan semua versinya.
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Satu versi hasil lab.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LabResultVersionDto {
    /// ID versi; dipakai untuk meminta URL unduh PDF.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// Nomor versi (1 = hasil pertama, lebih besar = koreksi dari lab).
    #[schema(example = 1, minimum = 1)]
    version: i32,
    /// Waktu versi ini diterima Ruang Sehat.
    #[schema(format = DateTime, example = "2027-03-01T02:00:00Z")]
    received_at: String,
    /// `true` bila sudah ada versi lebih baru (hasil ini sudah dikoreksi lab).
    corrected: bool,
    /// Versi ini punya dokumen PDF yang dapat diunduh.
    has_pdf: bool,
    /// Versi ini punya nilai per pemeriksaan (dibuka lewat `GET /patient/v1/lab-result-versions/{version_id}`).
    has_values: bool,
}

impl LabResultVersionDto {
    fn from_view(v: VersionView) -> Result<Self, DtoError> {
        Ok(Self {
            id: v.id.hyphenated().to_string(),
            version: v.version,
            received_at: ts(v.received_at)?,
            corrected: v.corrected,
            has_pdf: v.has_pdf,
            has_values: v.has_values,
        })
    }
}

/// Satu pemeriksaan dalam hasil lab, apa adanya dari lab rekanan (Ruang Sehat tidak menafsirkan nilai).
#[derive(Serialize, ToSchema)]
pub(super) struct LabTestDto {
    /// Sistem kode pemeriksaan (mis. `http://loinc.org`); `null` bila lab tidak mengirim kode.
    #[schema(required, example = "http://loinc.org")]
    code_system: Option<String>,
    /// Kode pemeriksaan dalam `code_system`; `null` bila lab tidak mengirim kode.
    #[schema(required, example = "718-7")]
    code: Option<String>,
    /// Nama pemeriksaan.
    #[schema(example = "Hemoglobin")]
    display: String,
    /// Nilai hasil (teks persis dari lab, dapat berupa angka atau kata).
    #[schema(example = "13,5")]
    value: String,
    /// Satuan; `null` bila tidak ada.
    #[schema(required, example = "g/dL")]
    unit: Option<String>,
    /// Nilai rujukan dari lab; `null` bila tidak ada.
    #[schema(required, example = "12-16")]
    reference_range: Option<String>,
}

impl fmt::Debug for LabTestDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabTestDto").finish_non_exhaustive()
    }
}

impl From<LabTest> for LabTestDto {
    fn from(t: LabTest) -> Self {
        Self {
            code_system: t.code_system,
            code: t.code,
            display: t.display,
            value: t.value,
            unit: t.unit,
            reference_range: t.reference_range,
        }
    }
}

/// Satu versi hasil lab beserta nilai per pemeriksaan.
#[derive(Serialize, ToSchema)]
pub(super) struct LabResultVersionDetailDto {
    /// ID hasil.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    lab_result_id: String,
    #[serde(flatten)]
    version: LabResultVersionDto,
    /// Nilai per pemeriksaan sesuai urutan dari lab; kosong bila versi ini hanya PDF.
    tests: Vec<LabTestDto>,
}

impl fmt::Debug for LabResultVersionDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabResultVersionDetailDto")
            .field("version", &self.version)
            .field("tests", &self.tests.len())
            .finish()
    }
}

impl LabResultVersionDetailDto {
    pub(super) fn from_view(v: VersionDetailView) -> Result<Self, DtoError> {
        Ok(Self {
            lab_result_id: v.lab_result_id.hyphenated().to_string(),
            version: LabResultVersionDto::from_view(v.version)?,
            tests: v.tests.into_iter().map(LabTestDto::from).collect(),
        })
    }
}

/// Satu hasil lab pendaftaran lab milik akun pemanggil (pemilik akun atau anggota keluarganya).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LabResultDto {
    /// ID hasil.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    id: String,
    /// ID pesanan pendaftaran lab.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    patient_order_id: String,
    /// Nomor pesanan Ruang Sehat.
    #[schema(example = "RS-270301-7KQ2MX")]
    order_number: String,
    /// Penerima layanan (pemilik akun atau anggota keluarga).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2e")]
    care_recipient_id: String,
    /// Nama penerima layanan; `null` bila tidak tersedia.
    #[schema(required, example = "Budi Santoso")]
    care_recipient_name: Option<String>,
    /// Semua versi, terbaru lebih dulu. Versi pertama di daftar adalah hasil yang berlaku.
    versions: Vec<LabResultVersionDto>,
}

impl LabResultDto {
    pub(super) fn from_view(v: ResultView) -> Result<Self, DtoError> {
        Ok(Self {
            id: v.id.hyphenated().to_string(),
            patient_order_id: v.patient_order_id.hyphenated().to_string(),
            order_number: v.order_number,
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            care_recipient_name: v.care_recipient_name,
            versions: v
                .versions
                .into_iter()
                .map(LabResultVersionDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Satu hasil lab pemeriksaan korporat (MCU dari perusahaan) milik akun pemanggil sebagai peserta (US-1915). Nilai per
/// pemeriksaan dan PDF dibuka lewat rute versi yang sama dengan hasil pendaftaran lab.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateLabResultDto {
    /// ID hasil.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    id: String,
    /// ID pesanan korporat (sama dengan `GET /patient/v1/corporate-services`).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    corporate_order_id: String,
    /// Nomor pesanan korporat; `null` bila tidak tersedia.
    #[schema(required, example = "PK-270301-7KQ2MX")]
    order_number: Option<String>,
    /// Nama perusahaan pemesan.
    #[schema(example = "PT Contoh Sejahtera")]
    company_name: String,
    /// Nama layanan/paket; `null` bila tidak tersedia.
    #[schema(required, example = "Paket MCU Karyawan")]
    service_name: Option<String>,
    /// Semua versi, terbaru lebih dulu. Versi pertama di daftar adalah hasil yang berlaku.
    versions: Vec<LabResultVersionDto>,
}

impl CorporateLabResultDto {
    pub(super) fn from_view(v: CorporateResultView) -> Result<Self, DtoError> {
        Ok(Self {
            id: v.id.hyphenated().to_string(),
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            order_number: v.order_number,
            company_name: v.company_name,
            service_name: v.service_name,
            versions: v
                .versions
                .into_iter()
                .map(LabResultVersionDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// URL unduh PDF berumur pendek (lampiran). Untuk mengunduh lagi minta URL baru.
#[derive(Serialize, ToSchema)]
pub(super) struct LabResultDownloadDto {
    /// URL GET bertanda tangan. Rahasia: jangan disimpan atau dicatat.
    url: String,
    /// Kedaluwarsa URL (sekitar 5 menit).
    #[schema(format = DateTime, example = "2027-03-01T02:05:00Z")]
    url_expires_at: String,
    /// Tipe isi berkas (`application/pdf`).
    #[schema(example = "application/pdf")]
    mime_type: String,
    /// Ukuran berkas (byte).
    #[schema(example = 204800)]
    size_bytes: i32,
}

impl fmt::Debug for LabResultDownloadDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabResultDownloadDto")
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl LabResultDownloadDto {
    pub(super) fn from_view(v: DownloadView) -> Result<Self, DtoError> {
        Ok(Self {
            url_expires_at: ts(v.expires_at)?,
            url: v.url,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar hasil lab.
    LabResultListEnvelope {
        page: LabResultDto,
        LabResultList
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar hasil lab pemeriksaan korporat peserta.
    CorporateLabResultListEnvelope {
        page: CorporateLabResultDto,
        CorporateLabResultList
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons satu versi hasil lab beserta nilainya.
    LabResultVersionDetailEnvelope {
        data: LabResultVersionDetailDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons URL unduh PDF hasil lab.
    LabResultDownloadEnvelope {
        data: LabResultDownloadDto
    }
);
