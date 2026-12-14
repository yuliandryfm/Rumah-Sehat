//! DTO salinan data pribadi (`/patient/v1/data-subject-requests/{request_id}/data-export`, US-1604). Field JSON
//! snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1); permintaan
//! menolak field yang tidak dikenal. URL unduh rahasia berumur pendek: `Debug` tanpa URL (ADR-018 butir 3).

use super::export_domain::ExportFormat;
use super::export_service::{DownloadView, ExportAvailability, ExportState};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Format berkas salinan. Kini hanya `machine_readable` (JSON); format dapat dibaca orang belum tersedia.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DataExportFormatDto {
    /// Dapat dibaca mesin (JSON).
    MachineReadable,
}

impl From<DataExportFormatDto> for ExportFormat {
    fn from(f: DataExportFormatDto) -> Self {
        match f {
            DataExportFormatDto::MachineReadable => Self::MachineReadable,
        }
    }
}

/// Keadaan salinan: `not_applicable` (jenis permintaan bukan akses/portabilitas), `not_ready` (belum Selesai atau
/// Ditolak), `available` (dapat diunduh sampai `available_until`), `expired` (masa unduh 7 hari lewat).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DataExportStateDto {
    /// Jenis permintaan tidak menghasilkan salinan.
    NotApplicable,
    /// Belum siap.
    NotReady,
    /// Dapat diunduh.
    Available,
    /// Masa unduh lewat.
    Expired,
}

impl From<ExportState> for DataExportStateDto {
    fn from(s: ExportState) -> Self {
        match s {
            ExportState::NotApplicable => Self::NotApplicable,
            ExportState::NotReady => Self::NotReady,
            ExportState::Available => Self::Available,
            ExportState::Expired => Self::Expired,
        }
    }
}

/// Ketersediaan salinan data pribadi satu permintaan (US-1604 AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DataExportAvailabilityDto {
    /// Keadaan salinan.
    pub(super) state: DataExportStateDto,
    /// Batas akhir unduh (permintaan Selesai + 7 hari); `null` bila belum Selesai atau bukan jenis salinan.
    pub(super) available_until: Option<String>,
    /// Format yang dapat diunduh.
    pub(super) formats: Vec<DataExportFormatDto>,
}

impl DataExportAvailabilityDto {
    pub(super) fn from_view(v: ExportAvailability) -> Result<Self, DtoError> {
        Ok(Self {
            state: v.state.into(),
            available_until: v.available_until.map(ts).transpose()?,
            formats: match v.state {
                ExportState::Available => vec![DataExportFormatDto::MachineReadable],
                _ => Vec::new(),
            },
        })
    }
}

/// Permintaan URL unduh salinan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DataExportDownloadRequest {
    /// Format berkas.
    pub(super) format: DataExportFormatDto,
}

/// URL unduh berumur pendek. Dipakai sekali; untuk mengunduh lagi minta URL baru (autentikasi ulang lagi).
#[derive(Serialize, ToSchema)]
pub(super) struct DataExportDownloadDto {
    /// URL GET bertanda tangan (lampiran). Rahasia: jangan disimpan atau dicatat.
    pub(super) url: String,
    /// Kedaluwarsa URL (sekitar 5 menit).
    pub(super) url_expires_at: String,
    /// Batas akhir masa unduh salinan.
    pub(super) available_until: String,
    /// Tipe isi berkas (`application/json`).
    pub(super) mime_type: String,
    /// Ukuran berkas (byte).
    pub(super) size_bytes: i32,
}

impl fmt::Debug for DataExportDownloadDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DataExportDownloadDto")
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl DataExportDownloadDto {
    pub(super) fn from_view(v: DownloadView) -> Result<Self, DtoError> {
        Ok(Self {
            url_expires_at: ts(v.url_expires_at)?,
            available_until: ts(v.available_until)?,
            url: v.url,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ketersediaan salinan data pribadi.
    DataExportAvailabilityEnvelope {
        data: DataExportAvailabilityDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons URL unduh salinan data pribadi.
    DataExportDownloadEnvelope {
        data: DataExportDownloadDto
    }
);
