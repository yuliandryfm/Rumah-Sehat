//! DTO daftar perusahaan Verifikator (`openapi/backoffice.json`, US-1916 K1). Data badan usaha saja: tanpa NPWP, NIB
//! penuh, alamat, telepon, atau data HR.

use super::service::{MAX_QUERY_CHARS, Origin, SummaryView};
use crate::modules::corporate::dto::{CorporateStatusDto, OriginDto};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use authz::CorporateClientStatus;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

// `maxLength` kontrak `q` harus sama dengan batas validasi.
const _: () = assert!(MAX_QUERY_CHARS == 100);

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

/// Parameter daftar perusahaan (`GET /backoffice/v1/corporate-client-summaries`).
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateClientSummaryParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque). Pakai saringan yang sama di setiap halaman.
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
    /// Hanya perusahaan berstatus ini. Kosong = semua status.
    #[param(inline)]
    pub(super) status: Option<CorporateClientStatusFilter>,
    /// Cari nama badan usaha (memuat teks ini, tanpa membedakan huruf besar/kecil) atau NIB persis. Spasi tepi
    /// diabaikan; kosong = tanpa pencarian.
    #[param(max_length = 100, example = "Sinar")]
    pub(super) q: Option<String>,
}

/// Saringan status perusahaan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateClientStatusFilter {
    /// Menunggu verifikasi.
    PendingVerification,
    /// Aktif.
    Active,
    /// Ditolak.
    Rejected,
    /// Dinonaktifkan.
    Inactive,
}

impl From<CorporateClientStatusFilter> for CorporateClientStatus {
    fn from(f: CorporateClientStatusFilter) -> Self {
        match f {
            CorporateClientStatusFilter::PendingVerification => Self::PendingVerification,
            CorporateClientStatusFilter::Active => Self::Active,
            CorporateClientStatusFilter::Rejected => Self::Rejected,
            CorporateClientStatusFilter::Inactive => Self::Inactive,
        }
    }
}

/// Satu perusahaan di daftar Verifikator.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateClientSummaryDto {
    /// ID perusahaan (UUID); dipakai untuk membuka daftar HR
    /// (`/backoffice/v1/corporate-clients/{corporate_client_id}/hr-members`).
    corporate_client_id: String,
    /// Nama badan usaha.
    #[schema(example = "PT Sinar Contoh Nusantara")]
    legal_name: String,
    /// NIB tersamar: `************` + 4 karakter terakhir.
    #[schema(example = "************0001")]
    nib_masked: String,
    status: CorporateStatusDto,
    origin: OriginDto,
    /// Waktu pengajuan verifikasi terakhir (berubah saat diajukan ulang).
    #[schema(format = DateTime, example = "2026-11-18T03:00:00Z")]
    submitted_at: String,
    /// Waktu perusahaan tercatat (mendaftar atau dibuatkan); urutan daftar terbaru dulu menurut nilai ini.
    #[schema(format = DateTime, example = "2026-11-18T03:00:00Z")]
    created_at: String,
    /// Jumlah keanggotaan HR yang belum dicabut, termasuk akun yang belum aktivasi.
    #[schema(minimum = 0, example = 2)]
    hr_member_count: i64,
}

impl CorporateClientSummaryDto {
    pub(super) fn from_view(v: SummaryView) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            legal_name: v.legal_name,
            nib_masked: v.nib_masked,
            status: match v.status {
                CorporateClientStatus::PendingVerification => {
                    CorporateStatusDto::PendingVerification
                }
                CorporateClientStatus::Active => CorporateStatusDto::Active,
                CorporateClientStatus::Rejected => CorporateStatusDto::Rejected,
                CorporateClientStatus::Inactive => CorporateStatusDto::Inactive,
            },
            origin: match v.origin {
                Origin::SelfRegistered => OriginDto::SelfRegistered,
                Origin::CreatedByAdmin => OriginDto::CreatedByAdmin,
            },
            submitted_at: ts(v.submitted_at)?,
            created_at: ts(v.created_at)?,
            hr_member_count: v.hr_member_count,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar perusahaan Verifikator.
    CorporateClientSummaryListEnvelope {
        page: CorporateClientSummaryDto,
        CorporateClientSummaryPageData
    }
);
