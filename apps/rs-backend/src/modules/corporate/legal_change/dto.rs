//! DTO pengajuan perubahan data legal dan penetapan Super Admin (`openapi/korporat.json`, `openapi/backoffice.json`;
//! CR-054 P2 Bagian B). NPWP baru untuk HR selalu tersamar; NPWP lengkap hanya di detail Verifikator.

use super::assign::{AssignedView, CompanyRefView, MemberView, MembersView};
use super::domain::{RawRequest, RequestStatus};
use super::hr::HrRequestView;
use super::staff::{DecisionView, DetailView, QueueItemView};
use crate::modules::corporate::documents_http::DocumentKindDto;
use crate::modules::corporate::domain::DocumentKind;
use crate::modules::corporate::dto::{CorporateStatusDto, DocumentKindDto as StaffDocumentKindDto};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use authz::{CorporateClientStatus, CorporateMemberRole};
use foundation::Sensitive;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

fn kind_dto(k: DocumentKind) -> DocumentKindDto {
    match k {
        DocumentKind::Nib => DocumentKindDto::Nib,
        DocumentKind::Npwp => DocumentKindDto::Npwp,
        DocumentKind::AuthorityProof => DocumentKindDto::AuthorityProof,
    }
}

fn staff_kind_dto(k: DocumentKind) -> StaffDocumentKindDto {
    match k {
        DocumentKind::Nib => StaffDocumentKindDto::Nib,
        DocumentKind::Npwp => StaffDocumentKindDto::Npwp,
        DocumentKind::AuthorityProof => StaffDocumentKindDto::AuthorityProof,
    }
}

fn kind_code(k: DocumentKindDto) -> &'static str {
    match k {
        DocumentKindDto::Nib => DocumentKind::Nib.as_str(),
        DocumentKindDto::Npwp => DocumentKind::Npwp.as_str(),
        DocumentKindDto::AuthorityProof => DocumentKind::AuthorityProof.as_str(),
    }
}

fn status_dto(s: CorporateClientStatus) -> CorporateStatusDto {
    match s {
        CorporateClientStatus::PendingVerification => CorporateStatusDto::PendingVerification,
        CorporateClientStatus::Active => CorporateStatusDto::Active,
        CorporateClientStatus::Rejected => CorporateStatusDto::Rejected,
        CorporateClientStatus::Inactive => CorporateStatusDto::Inactive,
    }
}

/// Field data legal yang diajukan berubah.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateLegalFieldDto {
    /// Nama badan usaha.
    LegalName,
    /// NIB.
    Nib,
    /// NPWP badan.
    Npwp,
}

fn field_dto(f: &str) -> Result<CorporateLegalFieldDto, CorporateError> {
    match f {
        "legal_name" => Ok(CorporateLegalFieldDto::LegalName),
        "nib" => Ok(CorporateLegalFieldDto::Nib),
        "npwp" => Ok(CorporateLegalFieldDto::Npwp),
        _ => Err(CorporateError::Internal("legal_field")),
    }
}

/// Status pengajuan perubahan data legal.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateLegalChangeStatusDto {
    /// Menunggu pemeriksaan Verifikator; data lama tetap berlaku.
    Pending,
    /// Disetujui; data baru berlaku.
    Approved,
    /// Ditolak; data perusahaan tidak berubah.
    Rejected,
}

fn request_status(s: RequestStatus) -> CorporateLegalChangeStatusDto {
    match s {
        RequestStatus::Pending => CorporateLegalChangeStatusDto::Pending,
        RequestStatus::Approved => CorporateLegalChangeStatusDto::Approved,
        RequestStatus::Rejected => CorporateLegalChangeStatusDto::Rejected,
    }
}

/// Satu dokumen pendukung yang sudah diunggah lewat slot.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateLegalChangeDocumentInput {
    document_kind: DocumentKindDto,
    /// ID slot dari `POST /v1/corporate/company-profile/legal-change-upload-slots` yang berkasnya sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    upload_slot_id: String,
}

/// Pengajuan perubahan nama badan usaha, NIB, dan/atau NPWP. Field yang tidak dikirim tidak diubah; minimal satu field
/// dan satu dokumen.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateLegalChangeRequestBody {
    /// Nama badan usaha baru (1-200 karakter setelah dipangkas).
    #[schema(
        example = "PT Sinar Contoh Sejahtera",
        min_length = 1,
        max_length = 200
    )]
    legal_name: Option<String>,
    /// NIB baru: tepat 13 angka.
    #[schema(example = "9120000000099", pattern = "^[0-9]{13}$")]
    nib: Option<String>,
    /// NPWP badan baru: tepat 16 angka. Tidak pernah dikembalikan utuh.
    #[schema(example = "0000000000000099", pattern = "^[0-9]{16}$")]
    npwp: Option<String>,
    /// Dokumen pendukung baru: 1-3, satu per jenis.
    #[schema(min_items = 1, max_items = 3)]
    documents: Vec<CorporateLegalChangeDocumentInput>,
}

impl fmt::Debug for CorporateLegalChangeRequestBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CorporateLegalChangeRequestBody")
            .finish_non_exhaustive()
    }
}

impl CorporateLegalChangeRequestBody {
    pub(super) fn into_raw(self) -> RawRequest {
        RawRequest {
            legal_name: self.legal_name,
            nib: self.nib,
            npwp: self.npwp.map(Sensitive::new),
            documents: self
                .documents
                .into_iter()
                .map(|d| (kind_code(d.document_kind).to_owned(), d.upload_slot_id))
                .collect(),
        }
    }
}

/// Pengajuan perubahan data legal untuk HR (NPWP baru tersamar).
#[derive(Debug, Serialize, ToSchema)]
pub(in crate::modules::corporate) struct CorporateLegalChangeDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    legal_change_request_id: String,
    status: CorporateLegalChangeStatusDto,
    /// Waktu diajukan.
    #[schema(format = DateTime)]
    submitted_at: String,
    /// Waktu diputuskan Verifikator; kosong selama menunggu.
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    /// Kode alasan penolakan (daftar alasan penolakan perusahaan); kosong bila tidak ditolak.
    #[schema(example = "company_data_mismatch")]
    rejection_reason: Option<String>,
    /// Nama badan usaha yang diajukan; kosong bila tidak diubah.
    new_legal_name: Option<String>,
    /// NIB yang diajukan; kosong bila tidak diubah.
    new_nib: Option<String>,
    /// NPWP yang diajukan, tersamar `************` + 4 karakter terakhir; kosong bila tidak diubah.
    #[schema(example = "************0099")]
    new_npwp_masked: Option<String>,
    /// Jenis dokumen pendukung yang dilampirkan.
    documents: Vec<DocumentKindDto>,
}

impl CorporateLegalChangeDto {
    pub(in crate::modules::corporate) fn from_view(
        v: HrRequestView,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            legal_change_request_id: v.id.hyphenated().to_string(),
            status: request_status(v.status),
            submitted_at: ts(v.submitted_at)?,
            decided_at: v.decided_at.map(ts).transpose()?,
            rejection_reason: v.reason_code,
            new_legal_name: v.new_legal_name,
            new_nib: v.new_nib,
            new_npwp_masked: v.new_npwp_masked,
            documents: v.document_kinds.into_iter().map(kind_dto).collect(),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan perubahan data legal.
    CorporateLegalChangeEnvelope {
        data: CorporateLegalChangeDto,
        created
    }
);

// ===== Backoffice: antrean dan keputusan =====

/// Halaman antrean.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct LegalChangeQueueParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    #[param(
        pattern = "^[0-9]{1,19}\\.[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu pengajuan di antrean (tanpa NIB/NPWP).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LegalChangeQueueItemDto {
    legal_change_request_id: String,
    corporate_client_id: String,
    /// Nama badan usaha yang berlaku saat ini.
    legal_name: String,
    /// Field yang diajukan berubah.
    changed_fields: Vec<CorporateLegalFieldDto>,
    #[schema(format = DateTime)]
    submitted_at: String,
}

impl LegalChangeQueueItemDto {
    pub(super) fn from_view(v: QueueItemView) -> Result<Self, CorporateError> {
        Ok(Self {
            legal_change_request_id: v.request_id.hyphenated().to_string(),
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            legal_name: v.legal_name,
            changed_fields: v
                .changed_fields
                .into_iter()
                .map(field_dto)
                .collect::<Result<_, _>>()?,
            submitted_at: ts(v.submitted_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons antrean pengajuan perubahan data legal.
    LegalChangeQueueEnvelope {
        page: LegalChangeQueueItemDto,
        LegalChangeQueueData
    }
);

/// Detail pengajuan untuk Verifikator: data lama dan baru (NIB dan NPWP lengkap). `Debug` manual tanpa NPWP.
#[derive(Serialize, ToSchema)]
pub(super) struct LegalChangeDetailDto {
    legal_change_request_id: String,
    corporate_client_id: String,
    company_status: CorporateStatusDto,
    status: CorporateLegalChangeStatusDto,
    /// Nama badan usaha yang berlaku.
    current_legal_name: String,
    /// NIB yang berlaku.
    current_nib: String,
    /// NPWP yang berlaku (lengkap, Terbatas).
    current_npwp: String,
    /// Nama yang diajukan; kosong bila tidak diubah.
    new_legal_name: Option<String>,
    /// NIB yang diajukan; kosong bila tidak diubah.
    new_nib: Option<String>,
    /// NPWP yang diajukan (lengkap, Terbatas); kosong bila tidak diubah.
    new_npwp: Option<String>,
    /// Jenis dokumen pendukung.
    documents: Vec<StaffDocumentKindDto>,
    #[schema(format = DateTime)]
    submitted_at: String,
    /// Pengaju: nama akun HR, atau email tersamar bila nama kosong.
    submitted_by: String,
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    /// Kode alasan penolakan; kosong bila tidak ditolak.
    rejection_reason: Option<String>,
    /// NIB yang diajukan sudah dipakai perusahaan Aktif lain (persetujuan akan ditolak `3116`).
    nib_in_use_by_active_company: bool,
    /// Pemanggil boleh memutuskan sekarang: menunggu, perusahaan Aktif, dan bukan orang yang sama dengan pengaju.
    can_decide: bool,
    /// Email akun pemanggil sama dengan email akun pengaju (pemisahan tugas, `3117`).
    submitted_by_related_staff: bool,
}

impl fmt::Debug for LegalChangeDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LegalChangeDetailDto")
            .field("legal_change_request_id", &self.legal_change_request_id)
            .finish_non_exhaustive()
    }
}

impl LegalChangeDetailDto {
    pub(super) fn from_view(v: DetailView) -> Result<Self, CorporateError> {
        Ok(Self {
            legal_change_request_id: v.request_id.hyphenated().to_string(),
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            company_status: status_dto(v.company_status),
            status: request_status(v.status),
            current_legal_name: v.current_legal_name,
            current_nib: v.current_nib,
            current_npwp: v.current_npwp.into_inner(),
            new_legal_name: v.new_legal_name,
            new_nib: v.new_nib,
            new_npwp: v.new_npwp.map(Sensitive::into_inner),
            documents: v.documents.into_iter().map(staff_kind_dto).collect(),
            submitted_at: ts(v.submitted_at)?,
            submitted_by: v.submitted_by,
            decided_at: v.decided_at.map(ts).transpose()?,
            rejection_reason: v.reason_code,
            nib_in_use_by_active_company: v.nib_in_use_by_active,
            can_decide: v.can_decide,
            submitted_by_related_staff: v.submitted_by_related_staff,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail pengajuan perubahan data legal.
    LegalChangeDetailEnvelope {
        data: LegalChangeDetailDto
    }
);

/// Penolakan pengajuan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LegalChangeRejectRequest {
    /// Kode alasan dari `GET /backoffice/v1/corporate-verification-reasons`.
    #[schema(example = "company_data_mismatch", max_length = 64)]
    pub(super) reason_code: String,
}

/// Hasil keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LegalChangeDecisionDto {
    legal_change_request_id: String,
    status: CorporateLegalChangeStatusDto,
    #[schema(format = DateTime)]
    decided_at: String,
}

impl LegalChangeDecisionDto {
    pub(super) fn from_view(v: DecisionView) -> Result<Self, CorporateError> {
        Ok(Self {
            legal_change_request_id: v.request_id.hyphenated().to_string(),
            status: request_status(v.status),
            decided_at: ts(v.decided_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons keputusan pengajuan perubahan data legal.
    LegalChangeDecisionEnvelope {
        data: LegalChangeDecisionDto
    }
);

// ===== Backoffice: penetapan Super Admin =====

/// Pencarian perusahaan berdasarkan NIB (persis).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct CompanyLookupParams {
    /// NIB tepat 13 angka.
    #[param(pattern = "^[0-9]{13}$", example = "9120000000001")]
    pub(super) nib: String,
}

/// Perusahaan hasil pencarian.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateClientRefDto {
    corporate_client_id: String,
    legal_name: String,
    status: CorporateStatusDto,
}

impl CorporateClientRefDto {
    pub(super) fn from_view(v: CompanyRefView) -> Self {
        Self {
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            legal_name: v.legal_name,
            status: status_dto(v.status),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pencarian perusahaan.
    CorporateClientRefListEnvelope {
        items: CorporateClientRefDto,
        CorporateClientRefList
    }
);

/// Peran HR di dalam perusahaan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateHrRoleDto {
    /// HR biasa.
    Hr,
    /// Super Admin HR.
    SuperAdmin,
}

/// Satu HR perusahaan untuk Verifikator (email tersamar).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHrMemberDto {
    corporate_member_id: String,
    /// Nama akun, atau email tersamar bila nama kosong.
    display_name: String,
    /// Email tersamar.
    #[schema(example = "s***@contoh.co.id")]
    email_masked: String,
    role: CorporateHrRoleDto,
    /// Akun HR aktif (sudah aktivasi, tidak nonaktif).
    account_active: bool,
}

impl CorporateHrMemberDto {
    fn from_view(v: MemberView) -> Self {
        Self {
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            display_name: v.display_name,
            email_masked: v.email_masked,
            role: match v.role {
                CorporateMemberRole::Hr => CorporateHrRoleDto::Hr,
                CorporateMemberRole::SuperAdmin => CorporateHrRoleDto::SuperAdmin,
            },
            account_active: v.account_active,
        }
    }
}

/// Perusahaan beserta HR-nya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHrMembersDto {
    company: CorporateClientRefDto,
    /// Jumlah Super Admin HR dengan akun aktif.
    active_super_admins: i64,
    members: Vec<CorporateHrMemberDto>,
}

impl CorporateHrMembersDto {
    pub(super) fn from_view(v: MembersView) -> Self {
        Self {
            company: CorporateClientRefDto::from_view(v.company),
            active_super_admins: v.active_super_admins,
            members: v
                .members
                .into_iter()
                .map(CorporateHrMemberDto::from_view)
                .collect(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar HR perusahaan.
    CorporateHrMembersEnvelope {
        data: CorporateHrMembersDto
    }
);

/// Alasan penetapan Super Admin oleh Verifikator.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum SuperAdminAssignmentReasonDto {
    /// Super Admin HR tidak dapat dihubungi.
    SuperAdminUnreachable,
    /// Super Admin HR sudah tidak bekerja di perusahaan.
    SuperAdminLeftCompany,
    /// Perusahaan tidak punya Super Admin HR aktif.
    NoActiveSuperAdmin,
}

impl SuperAdminAssignmentReasonDto {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::SuperAdminUnreachable => "super_admin_unreachable",
            Self::SuperAdminLeftCompany => "super_admin_left_company",
            Self::NoActiveSuperAdmin => "no_active_super_admin",
        }
    }
}

/// Penetapan Super Admin HR.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SuperAdminAssignmentRequest {
    /// Keanggotaan HR perusahaan ini yang ditetapkan.
    pub(super) corporate_member_id: String,
    pub(super) reason_code: SuperAdminAssignmentReasonDto,
    /// ID slot dari `POST /backoffice/v1/corporate-super-admin-evidence-upload-slots` berisi bukti kewenangan.
    pub(super) upload_slot_id: String,
}

/// Hasil penetapan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SuperAdminAssignmentDto {
    assignment_id: String,
    corporate_member_id: String,
    #[schema(format = DateTime)]
    assigned_at: String,
}

impl SuperAdminAssignmentDto {
    pub(super) fn from_view(v: AssignedView) -> Result<Self, CorporateError> {
        Ok(Self {
            assignment_id: v.assignment_id.hyphenated().to_string(),
            corporate_member_id: v.corporate_member_id.hyphenated().to_string(),
            assigned_at: ts(v.assigned_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons penetapan Super Admin.
    SuperAdminAssignmentEnvelope {
        data: SuperAdminAssignmentDto,
        created
    }
);
