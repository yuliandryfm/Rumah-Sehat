//! DTO Profil perusahaan (`openapi/korporat.json`, CR-054 paket 1). Tanpa ID perusahaan/akun, tanpa email, tanpa
//! NPWP penuh (Terbatas, DD A20), tanpa berkas atau URL dokumen.

use super::contact::ContactView;
use super::service::{DocumentView, Origin, ProfileView};
use crate::modules::corporate::documents_http::DocumentKindDto;
use crate::modules::corporate::domain::DocumentKind;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::home::dto::CorporateCompanyStatusDto;
use crate::modules::corporate::legal_change::dto::CorporateLegalChangeDto;
use crate::openapi::envelope_schema;
use authz::CorporateClientStatus;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

/// Asal pendaftaran perusahaan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateCompanyOriginDto {
    /// Didaftarkan sendiri oleh HR lewat formulir pendaftaran.
    SelfRegistered,
    /// Dibuatkan tim Ruang Sehat (Verifikator).
    CreatedByAdmin,
}

/// Satu jenis dokumen verifikasi perusahaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateCompanyProfileDocumentDto {
    kind: DocumentKindDto,
    /// Waktu dokumen aktif jenis ini dicatat; kosong bila tidak ada dokumen aktif (mis. perusahaan dibuatkan tim
    /// Ruang Sehat tanpa unggahan).
    #[schema(format = DateTime, example = "2026-11-18T03:12:00Z")]
    uploaded_at: Option<String>,
}

impl CorporateCompanyProfileDocumentDto {
    fn from_view(v: DocumentView) -> Result<Self, CorporateError> {
        Ok(Self {
            kind: match v.kind {
                DocumentKind::Nib => DocumentKindDto::Nib,
                DocumentKind::Npwp => DocumentKindDto::Npwp,
                DocumentKind::AuthorityProof => DocumentKindDto::AuthorityProof,
            },
            uploaded_at: v.uploaded_at.map(ts).transpose()?,
        })
    }
}

/// Profil perusahaan pemanggil (hanya baca).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateCompanyProfileDto {
    /// Nama badan usaha.
    #[schema(example = "PT Sinar Contoh Nusantara")]
    legal_name: String,
    /// NIB.
    #[schema(example = "9120000000001")]
    nib: String,
    /// NPWP badan tersamar: `************` + 4 karakter terakhir.
    #[schema(example = "************0002")]
    npwp_masked: String,
    /// Alamat kantor.
    #[schema(example = "Jl. Contoh Raya No. 1, Jakarta Selatan")]
    office_address: String,
    /// Telepon kantor.
    #[schema(example = "0215550100")]
    office_phone: String,
    status: CorporateCompanyStatusDto,
    registration_origin: CorporateCompanyOriginDto,
    /// Waktu pengajuan verifikasi terakhir (berubah saat diajukan ulang).
    #[schema(format = DateTime, example = "2026-11-18T03:00:00Z")]
    submitted_at: String,
    /// Sejak kapan perusahaan Aktif: waktu disetujui Verifikator, atau waktu dibuat bila dibuatkan tim Ruang Sehat.
    /// Kosong bila belum Aktif atau waktunya tidak tercatat.
    #[schema(format = DateTime, example = "2026-11-20T03:00:00Z")]
    active_since: Option<String>,
    /// Ketiga jenis dokumen verifikasi, urut `nib`, `npwp`, `authority_proof`.
    documents: Vec<CorporateCompanyProfileDocumentDto>,
    /// HR dengan keanggotaan dan akun aktif (tidak termasuk undangan yang belum diaktivasi).
    #[schema(minimum = 0, example = 3)]
    hr_active_count: i64,
    /// Pengajuan perubahan nama badan usaha, NIB, atau NPWP terakhir (CR-054 P2 Bagian B); `null` bila belum pernah.
    /// Selama `pending` data di atas tetap berlaku.
    #[schema(required)]
    legal_change_request: Option<CorporateLegalChangeDto>,
}

impl CorporateCompanyProfileDto {
    pub(super) fn from_view(v: ProfileView) -> Result<Self, CorporateError> {
        let status = match v.status {
            CorporateClientStatus::PendingVerification => {
                CorporateCompanyStatusDto::PendingVerification
            }
            CorporateClientStatus::Active => CorporateCompanyStatusDto::Active,
            CorporateClientStatus::Rejected => CorporateCompanyStatusDto::Rejected,
            CorporateClientStatus::Inactive => {
                return Err(CorporateError::Internal("inactive_company_reached_profile"));
            }
        };
        Ok(Self {
            legal_name: v.legal_name,
            nib: v.nib,
            npwp_masked: v.npwp_masked,
            office_address: v.office_address,
            office_phone: v.office_phone,
            status,
            registration_origin: match v.origin {
                Origin::SelfRegistered => CorporateCompanyOriginDto::SelfRegistered,
                Origin::CreatedByAdmin => CorporateCompanyOriginDto::CreatedByAdmin,
            },
            submitted_at: ts(v.submitted_at)?,
            active_since: v.active_since.map(ts).transpose()?,
            documents: v
                .documents
                .into_iter()
                .map(CorporateCompanyProfileDocumentDto::from_view)
                .collect::<Result<Vec<_>, _>>()?,
            hr_active_count: v.hr_active_count,
            legal_change_request: v
                .legal_change
                .map(CorporateLegalChangeDto::from_view)
                .transpose()?,
        })
    }
}

/// Ubah alamat dan/atau telepon kantor (CR-054 paket 2). Minimal satu field; field yang tidak dikirim tidak diubah.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateCompanyContactRequest {
    /// Alamat kantor baru (1-500 karakter setelah dipangkas).
    #[schema(
        example = "Jl. Contoh Raya No. 2, Jakarta Selatan",
        min_length = 1,
        max_length = 500
    )]
    pub(super) office_address: Option<String>,
    /// Telepon kantor baru (1-32 karakter setelah dipangkas).
    #[schema(example = "0215550199", min_length = 1, max_length = 32)]
    pub(super) office_phone: Option<String>,
}

impl fmt::Debug for CorporateCompanyContactRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateCompanyContactRequest")
            .finish_non_exhaustive()
    }
}

/// Kontak kantor setelah perubahan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateCompanyContactDto {
    /// Alamat kantor.
    #[schema(example = "Jl. Contoh Raya No. 2, Jakarta Selatan")]
    office_address: String,
    /// Telepon kantor.
    #[schema(example = "0215550199")]
    office_phone: String,
}

impl CorporateCompanyContactDto {
    pub(super) fn from_view(v: ContactView) -> Self {
        Self {
            office_address: v.office_address,
            office_phone: v.office_phone,
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ubah kontak kantor.
    CorporateCompanyContactEnvelope {
        data: CorporateCompanyContactDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons Profil perusahaan.
    CorporateCompanyProfileEnvelope {
        data: CorporateCompanyProfileDto
    }
);
