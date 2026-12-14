//! DTO endpoint permintaan hak subjek data (`/patient/v1/data-subject-requests`, US-1602; tanggapan Petugas PDP
//! US-1603 AC3). Field JSON snake_case
//! bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1); permintaan menolak field
//! yang tidak dikenal. DTO yang memuat keterangan memakai `Debug` manual tanpa isi (PII, ADR-005).

use super::dsr_domain::{DataSubjectRequestType, RequestStatus};
use super::dsr_service::{RequestSubmitted, RequestSummary, RequestView, ResponseView, StageView};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

pub(super) fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Status permintaan di kontrak: Diterima, Diproses, Selesai, Ditolak (DD A17.2).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrStatusDto {
    /// Diterima.
    Received,
    /// Diproses.
    InProgress,
    /// Selesai.
    Completed,
    /// Ditolak.
    Rejected,
}

impl From<RequestStatus> for DsrStatusDto {
    fn from(s: RequestStatus) -> Self {
        match s {
            RequestStatus::Received => Self::Received,
            RequestStatus::InProgress => Self::InProgress,
            RequestStatus::Completed => Self::Completed,
            RequestStatus::Rejected => Self::Rejected,
        }
    }
}

/// Halaman daftar.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct DsrPageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

// ----- permintaan -----

/// Pengajuan permintaan hak subjek data (US-1602 AC1). Wajib didahului autentikasi ulang dengan password (token
/// dengan `auth_time` tidak lebih dari 5 menit; selain itu `401` `2008`).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DsrSubmitRequest {
    /// Jenis: informasi, akses dan salinan, perbaikan, penghapusan, penundaan atau pembatasan, keberatan,
    /// portabilitas.
    pub(super) request_type: DataSubjectRequestType,
    /// Penerima layanan yang menjadi subjek: pemilik akun sendiri atau anggota keluarganya (UUID).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) care_recipient_id: String,
    /// Keterangan opsional (paling banyak 2000 karakter), misalnya data yang perlu diperbaiki. Disimpan terenkripsi.
    #[schema(max_length = 2000, example = "Mohon perbaiki alamat domisili saya.")]
    pub(super) detail: Option<String>,
}

impl fmt::Debug for DsrSubmitRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrSubmitRequest")
            .field("request_type", &self.request_type)
            .finish_non_exhaustive()
    }
}

// ----- respons -----

/// Ringkasan permintaan (daftar dan pengajuan). Tanpa keterangan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrSummaryDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) request_id: String,
    /// Nomor permintaan yang dibacakan pasien: `DS-YYMMDD-XXXXXX`.
    #[schema(example = "DS-270301-B7R1KC")]
    pub(super) request_number: String,
    pub(super) request_type: DataSubjectRequestType,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) care_recipient_id: String,
    pub(super) status: DsrStatusDto,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    /// Batas waktu penanganan: 3 x 24 jam sejak pengajuan (US-1603 AC1, AC4).
    #[schema(format = DateTime)]
    pub(super) due_at: String,
    /// Waktu masuk ke status terkini.
    #[schema(format = DateTime)]
    pub(super) status_changed_at: String,
}

impl DsrSummaryDto {
    pub(super) fn from_view(v: RequestSummary) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: v.id.hyphenated().to_string(),
            request_number: v.request_number,
            request_type: v.request_type,
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            due_at: ts(v.due_at)?,
            status_changed_at: ts(v.status_since)?,
        })
    }

    pub(super) fn from_submitted(v: RequestSubmitted) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: v.id.hyphenated().to_string(),
            request_number: v.request_number,
            request_type: v.request_type,
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            due_at: ts(v.due_at)?,
            status_changed_at: ts(v.created_at)?,
        })
    }
}

/// Satu tahap penanganan (US-1602 AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrStageDto {
    pub(super) status: DsrStatusDto,
    /// Kode alasan (wajib untuk `rejected`); `null` bila tidak ada.
    #[schema(required)]
    pub(super) reason_code: Option<String>,
    #[schema(format = DateTime)]
    pub(super) changed_at: String,
}

impl DsrStageDto {
    fn from_view(v: StageView) -> Result<Self, DtoError> {
        Ok(Self {
            status: v.status.into(),
            reason_code: v.reason_code,
            changed_at: ts(v.at)?,
        })
    }
}

/// Tanggapan tertulis Petugas PDP atas permintaan yang sudah diputuskan (US-1603 AC3, AC7).
#[derive(Serialize, ToSchema)]
pub(super) struct DsrResponseDto {
    /// Isi tanggapan; `null` bila datanya sudah dimusnahkan sesuai retensi.
    #[schema(required, example = "Data alamat domisili Anda sudah kami perbaiki.")]
    pub(super) text: Option<String>,
    #[schema(format = DateTime)]
    pub(super) responded_at: String,
}

impl fmt::Debug for DsrResponseDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrResponseDto")
            .field("responded_at", &self.responded_at)
            .finish_non_exhaustive()
    }
}

impl DsrResponseDto {
    pub(super) fn from_view(v: ResponseView) -> Result<Self, DtoError> {
        Ok(Self {
            text: v.text,
            responded_at: ts(v.responded_at)?,
        })
    }
}

/// Detail permintaan untuk pasien (US-1602 AC2).
#[derive(Serialize, ToSchema)]
pub(super) struct DsrDetailDto {
    #[serde(flatten)]
    pub(super) summary: DsrSummaryDto,
    /// Keterangan pemohon; `null` bila tidak diisi atau datanya sudah dimusnahkan sesuai retensi.
    #[schema(required)]
    pub(super) detail: Option<String>,
    /// Tahap penanganan, urut dari yang pertama.
    pub(super) stages: Vec<DsrStageDto>,
    /// Tanggapan Petugas PDP setelah permintaan Selesai atau Ditolak (US-1603 AC3); `null` selama belum diputuskan.
    #[schema(required)]
    pub(super) response: Option<DsrResponseDto>,
}

impl fmt::Debug for DsrDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrDetailDto")
            .field("summary", &self.summary)
            .field("stages", &self.stages)
            .field("response", &self.response)
            .finish_non_exhaustive()
    }
}

impl DsrDetailDto {
    pub(super) fn from_view(v: RequestView) -> Result<Self, DtoError> {
        Ok(Self {
            summary: DsrSummaryDto::from_view(v.summary)?,
            detail: v.detail,
            stages: v
                .stages
                .into_iter()
                .map(DsrStageDto::from_view)
                .collect::<Result<Vec<_>, _>>()?,
            response: v.response.map(DsrResponseDto::from_view).transpose()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan permintaan hak subjek data.
    DsrSubmittedEnvelope {
        data: DsrSummaryDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail permintaan hak subjek data.
    DsrDetailEnvelope { data: DsrDetailDto }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar permintaan hak subjek data.
    DsrListEnvelope {
        page: DsrSummaryDto,
        DsrListData
    }
);
