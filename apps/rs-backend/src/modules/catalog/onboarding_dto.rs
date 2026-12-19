//! DTO pendaftaran rekanan oleh Verifikator (US-205 AC1). Permintaan menolak field tidak dikenal. Rekening settlement
//! hanya ringkasan 4 digit terakhir (CR-057 Paket 1).

use super::onboarding::{
    Decision, LicenseDocumentType, OnboardingDetail, PartnerType, RawLicenseDocument,
    RawPartnerFields, RawRegistration, Registered, SystemSource,
};
use super::onboarding_repo::{LicenseDocumentRow, OnboardingRow};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use utoipa::ToSchema;

/// Galat pembentukan DTO: format waktu, atau nilai kolom di luar daftar CHECK (data rusak).
#[derive(Debug)]
pub(super) struct DtoError;

impl From<time::error::Format> for DtoError {
    fn from(_: time::error::Format) -> Self {
        Self
    }
}

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    Ok(t.format(&Rfc3339)?)
}

fn day(d: Option<Date>) -> Result<Option<String>, DtoError> {
    Ok(
        d.map(|d| d.format(format_description!("[year]-[month]-[day]")))
            .transpose()?,
    )
}

fn id(u: foundation::Uuid) -> String {
    u.hyphenated().to_string()
}

fn known<T>(v: Option<T>) -> Result<T, DtoError> {
    v.ok_or(DtoError)
}

// ---------------------------------------------------------------- permintaan

/// Satu dokumen izin usaha yang berkasnya sudah diunggah lewat slot.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LicenseDocumentRequest {
    /// Jenis dokumen. Daftar dokumen wajib per jenis rekanan belum ditetapkan (US-205 AC4), sehingga hanya
    /// `business_license` (dokumen izin usaha).
    pub(super) document_type_code: LicenseDocumentType,
    /// Nomor dokumen (opsional, paling banyak 100 karakter).
    #[serde(default)]
    #[schema(example = "IZIN-SINTETIS-0001", max_length = 100)]
    pub(super) document_number: Option<String>,
    /// Tanggal terbit (opsional, `YYYY-MM-DD`).
    #[serde(default)]
    #[schema(format = Date, example = "2026-01-02")]
    pub(super) issued_on: Option<String>,
    /// Tanggal berakhir (opsional, `YYYY-MM-DD`, tidak sebelum tanggal terbit).
    #[serde(default)]
    #[schema(format = Date, example = "2031-01-02")]
    pub(super) expires_on: Option<String>,
    /// Slot unggah yang berkasnya sudah diunggah (`POST /backoffice/v1/partner-license-document-upload-slots`).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
}

/// Pendaftaran rekanan (US-205 AC1). Rekening penerima dimasukkan Keuangan di halaman Keuangan rekanan (US-1923).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerRegistrationRequest {
    /// Nama badan usaha (1-200 karakter).
    #[schema(example = "PT Klinik Sehat Sintetis", max_length = 200)]
    pub(super) legal_name: String,
    /// Nama yang tampil ke pengguna (1-200 karakter).
    #[schema(example = "Klinik Sehat Sintetis", max_length = 200)]
    pub(super) display_name: String,
    pub(super) partner_type: PartnerType,
    /// Hanya klinik: klinik juga menjual produk (outlet), AB-65.
    #[serde(default)]
    pub(super) also_outlet: bool,
    /// Alamat usaha (1-500 karakter).
    #[schema(example = "Jl. Contoh Sehat No. 1", max_length = 500)]
    pub(super) address_line: String,
    #[schema(example = "DKI Jakarta", max_length = 100)]
    pub(super) province_name: String,
    #[schema(example = "Jakarta Selatan", max_length = 100)]
    pub(super) city_name: String,
    /// Kode pos (opsional, angka).
    #[serde(default)]
    #[schema(example = "12345", max_length = 16)]
    pub(super) postal_code: Option<String>,
    /// `Asia/Jakarta` (WIB), `Asia/Makassar` (WITA), atau `Asia/Jayapura` (WIT).
    #[schema(example = "Asia/Jakarta")]
    pub(super) time_zone: String,
    pub(super) system_source: SystemSource,
    /// 1-5 dokumen izin usaha.
    pub(super) license_documents: Vec<LicenseDocumentRequest>,
}

impl PartnerRegistrationRequest {
    pub(super) fn raw(&self) -> RawRegistration<'_> {
        RawRegistration {
            legal_name: &self.legal_name,
            display_name: &self.display_name,
            partner_type: self.partner_type,
            also_outlet: self.also_outlet,
            address_line: &self.address_line,
            province_name: &self.province_name,
            city_name: &self.city_name,
            postal_code: self.postal_code.as_deref(),
            time_zone: &self.time_zone,
            system_source: self.system_source,
            documents: self
                .license_documents
                .iter()
                .map(|d| RawLicenseDocument {
                    document_type: d.document_type_code,
                    document_number: d.document_number.as_deref(),
                    issued_on: d.issued_on.as_deref(),
                    expires_on: d.expires_on.as_deref(),
                    upload_slot_id: &d.upload_slot_id,
                })
                .collect(),
        }
    }
}

/// Ubah data rekanan (TD-656, KEPUTUSAN-1823, KEPUTUSAN-1832). Semua field data rekanan dikirim ulang (pengganti utuh,
/// aturan sama dengan pendaftaran); field di luar `editable_fields` detail wajib sama dengan data tersimpan. Dokumen
/// izin dan rekening tidak diubah lewat permintaan ini.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerRegistrationUpdateRequest {
    /// Nama badan usaha (1-200 karakter).
    #[schema(example = "PT Klinik Sehat Sintetis", max_length = 200)]
    pub(super) legal_name: String,
    /// Nama yang tampil ke pengguna (1-200 karakter).
    #[schema(example = "Klinik Sehat Sintetis", max_length = 200)]
    pub(super) display_name: String,
    pub(super) partner_type: PartnerType,
    /// Hanya klinik: klinik juga menjual produk (outlet), AB-65.
    #[serde(default)]
    pub(super) also_outlet: bool,
    /// Alamat usaha (1-500 karakter).
    #[schema(example = "Jl. Contoh Sehat No. 1", max_length = 500)]
    pub(super) address_line: String,
    #[schema(example = "DKI Jakarta", max_length = 100)]
    pub(super) province_name: String,
    #[schema(example = "Jakarta Selatan", max_length = 100)]
    pub(super) city_name: String,
    /// Kode pos (opsional, angka).
    #[serde(default)]
    #[schema(example = "12345", max_length = 16)]
    pub(super) postal_code: Option<String>,
    /// `Asia/Jakarta` (WIB), `Asia/Makassar` (WITA), atau `Asia/Jayapura` (WIT).
    #[schema(example = "Asia/Jakarta")]
    pub(super) time_zone: String,
    pub(super) system_source: SystemSource,
    /// Token `data_version` dari detail yang dibuka; berbeda dari data tersimpan = `409` `3504`.
    #[schema(
        example = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        min_length = 64,
        max_length = 64
    )]
    pub(super) data_version: String,
    /// Wajib `true` bila nama badan usaha atau jenis rekanan Aktif (`reverification_fields` detail, termasuk
    /// "sekaligus outlet") diubah: Verifikator mengonfirmasi rekanan kembali ke Menunggu verifikasi (KEPUTUSAN-1832).
    /// Tanpa konfirmasi `422` `confirm_reverification` `required`. Diabaikan bila perubahan tidak menuntutnya.
    #[serde(default)]
    pub(super) confirm_reverification: bool,
}

impl PartnerRegistrationUpdateRequest {
    pub(super) fn raw(&self) -> RawPartnerFields<'_> {
        RawPartnerFields {
            legal_name: &self.legal_name,
            display_name: &self.display_name,
            partner_type: self.partner_type,
            also_outlet: self.also_outlet,
            address_line: &self.address_line,
            province_name: &self.province_name,
            city_name: &self.city_name,
            postal_code: self.postal_code.as_deref(),
            time_zone: &self.time_zone,
            system_source: self.system_source,
        }
    }
}

/// Keputusan pemeriksaan satu dokumen izin (US-205 AC2).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct LicenseDocumentReviewRequest {
    pub(super) decision: Decision,
    /// Wajib saat menolak (1-500 karakter); harus kosong saat menyetujui. Tampil ke Verifikator, tidak masuk audit.
    #[serde(default)]
    #[schema(example = "Dokumen tidak terbaca", max_length = 500)]
    pub(super) rejection_reason: Option<String>,
    /// Token `data_version` dari detail rekanan yang dibuka (TD-760); berbeda dari data tersimpan = `409` `3504`.
    #[schema(
        example = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        min_length = 64,
        max_length = 64
    )]
    pub(super) data_version: String,
}

/// Keputusan verifikasi rekanan (US-205 AC2).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerVerificationRequest {
    pub(super) decision: Decision,
    /// Wajib saat menolak (1-500 karakter); harus kosong saat menyetujui. Tampil ke Verifikator, tidak masuk audit.
    #[serde(default)]
    #[schema(
        example = "Izin usaha tidak sesuai dengan nama badan",
        max_length = 500
    )]
    pub(super) reason: Option<String>,
    /// Token `data_version` dari detail rekanan yang dibuka (TD-760); berbeda dari data tersimpan = `409` `3504`.
    #[schema(
        example = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        min_length = 64,
        max_length = 64
    )]
    pub(super) data_version: String,
}

// ---------------------------------------------------------------- respons

/// Status siklus hidup rekanan (DD A5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum LifecycleStatusDto {
    PendingVerification,
    Active,
    Inactive,
    Rejected,
}

impl LifecycleStatusDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "pending_verification" => Self::PendingVerification,
            "active" => Self::Active,
            "inactive" => Self::Inactive,
            "rejected" => Self::Rejected,
            _ => return None,
        })
    }
}

/// Status integrasi rekanan (DD A5.1, US-1405 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum IntegrationStatusDto {
    NotStarted,
    Testing,
    Active,
    Disrupted,
    Inactive,
}

impl IntegrationStatusDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "not_started" => Self::NotStarted,
            "testing" => Self::Testing,
            "active" => Self::Active,
            "disrupted" => Self::Disrupted,
            "inactive" => Self::Inactive,
            _ => return None,
        })
    }
}

/// Kemampuan rekanan (DD A5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CapabilityDto {
    Clinic,
    Lab,
    Outlet,
}

impl CapabilityDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "clinic" => Self::Clinic,
            "lab" => Self::Lab,
            "outlet" => Self::Outlet,
            _ => return None,
        })
    }
}

/// Data rekanan yang dapat diubah Verifikator lewat `PUT` (KEPUTUSAN-1821, KEPUTUSAN-1823). `partner_type` mencakup
/// pilihan "sekaligus outlet".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum EditableFieldDto {
    LegalName,
    DisplayName,
    PartnerType,
    AddressLine,
    ProvinceName,
    CityName,
    PostalCode,
    TimeZone,
    SystemSource,
}

impl EditableFieldDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "legal_name" => Self::LegalName,
            "display_name" => Self::DisplayName,
            "partner_type" => Self::PartnerType,
            "address_line" => Self::AddressLine,
            "province_name" => Self::ProvinceName,
            "city_name" => Self::CityName,
            "postal_code" => Self::PostalCode,
            "time_zone" => Self::TimeZone,
            "system_source" => Self::SystemSource,
            _ => return None,
        })
    }
}

/// Status pemeriksaan dokumen izin (DD A5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReviewStatusDto {
    Pending,
    Approved,
    Rejected,
    Superseded,
}

impl ReviewStatusDto {
    fn parse(v: &str) -> Option<Self> {
        Some(match v {
            "pending" => Self::Pending,
            "approved" => Self::Approved,
            "rejected" => Self::Rejected,
            "superseded" => Self::Superseded,
            _ => return None,
        })
    }
}

/// Tiga syarat rekanan tampil untuk pasien (US-205 AC2), hanya ditampilkan. `documents_approved`: ada dokumen izin
/// dan semuanya disetujui; `margin_configured`: margin rekanan atau margin default berlaku (KEPUTUSAN-1310);
/// `integration_active`: status integrasi Aktif (US-1405).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DisplayConditionsDto {
    documents_approved: bool,
    margin_configured: bool,
    integration_active: bool,
}

/// Satu rekanan di daftar pendaftaran.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerOnboardingSummaryDto {
    partner_id: String,
    legal_name: String,
    display_name: String,
    partner_type: PartnerType,
    also_outlet: bool,
    city_name: String,
    province_name: String,
    system_source: SystemSource,
    lifecycle_status: LifecycleStatusDto,
    integration_status: IntegrationStatusDto,
    #[schema(format = DateTime)]
    registered_at: String,
    /// Terakhir kali rekanan Aktif dikembalikan ke Menunggu verifikasi karena nama badan usaha atau jenis diubah
    /// (KEPUTUSAN-1832); `null` bila belum pernah.
    #[schema(format = DateTime)]
    reverification_requested_at: Option<String>,
    license_document_count: i64,
    conditions: DisplayConditionsDto,
}

fn system_source(v: &str) -> Option<SystemSource> {
    match v {
        "own_system" => Some(SystemSource::OwnSystem),
        "rme_minimal" => Some(SystemSource::RmeMinimal),
        _ => None,
    }
}

impl PartnerOnboardingSummaryDto {
    pub(super) fn from_row(r: OnboardingRow) -> Result<Self, DtoError> {
        let integration_status = known(IntegrationStatusDto::parse(&r.integration_status))?;
        Ok(Self {
            partner_id: id(r.id),
            legal_name: r.legal_name,
            display_name: r.display_name,
            partner_type: known(PartnerType::parse(&r.partner_type))?,
            also_outlet: r.also_outlet,
            city_name: r.city_name,
            province_name: r.province_name,
            system_source: known(system_source(&r.system_source))?,
            lifecycle_status: known(LifecycleStatusDto::parse(&r.lifecycle_status))?,
            integration_status,
            registered_at: ts(r.created_at)?,
            reverification_requested_at: r.reverification_requested_at.map(ts).transpose()?,
            license_document_count: r.document_count,
            conditions: DisplayConditionsDto {
                documents_approved: r.document_count > 0
                    && r.approved_document_count == r.document_count,
                margin_configured: r.margin_configured,
                integration_active: integration_status == IntegrationStatusDto::Active,
            },
        })
    }
}

/// Satu dokumen izin usaha rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LicenseDocumentDto {
    license_document_id: String,
    document_type_code: LicenseDocumentType,
    document_number: Option<String>,
    #[schema(format = Date)]
    issued_on: Option<String>,
    #[schema(format = Date)]
    expires_on: Option<String>,
    review_status: ReviewStatusDto,
    /// Waktu keputusan pemeriksaan; `null` bila masih Menunggu.
    #[schema(format = DateTime)]
    reviewed_at: Option<String>,
    /// Alasan penolakan dokumen; `null` bila tidak ditolak.
    rejection_reason: Option<String>,
    #[schema(format = DateTime)]
    added_at: String,
}

impl LicenseDocumentDto {
    fn from_row(r: LicenseDocumentRow) -> Result<Self, DtoError> {
        Ok(Self {
            license_document_id: id(r.id),
            document_type_code: known(LicenseDocumentType::parse(&r.document_type_code))?,
            document_number: r.document_number,
            issued_on: day(r.issued_on)?,
            expires_on: day(r.expires_on)?,
            review_status: known(ReviewStatusDto::parse(&r.review_status))?,
            reviewed_at: r.reviewed_at.map(ts).transpose()?,
            rejection_reason: r.rejection_reason,
            added_at: ts(r.created_at)?,
        })
    }
}

/// Ringkasan rekening settlement rekanan (diisi Keuangan, diputuskan Verifikator lain; US-1923). Tanpa nomor lengkap.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SettlementSummaryDto {
    /// 4 digit terakhir rekening Aktif; `null` bila belum ada.
    active_account_last4: Option<String>,
    /// Ada rekening Menunggu persetujuan.
    has_pending_account: bool,
}

/// Detail pendaftaran satu rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerOnboardingDetailDto {
    partner_id: String,
    legal_name: String,
    display_name: String,
    partner_type: PartnerType,
    capabilities: Vec<CapabilityDto>,
    address_line: String,
    province_name: String,
    city_name: String,
    postal_code: Option<String>,
    #[schema(example = "Asia/Jakarta")]
    time_zone: String,
    system_source: SystemSource,
    lifecycle_status: LifecycleStatusDto,
    /// Alasan penolakan pendaftaran atau penonaktifan; `null` bila tidak ada.
    status_reason: Option<String>,
    integration_status: IntegrationStatusDto,
    #[schema(format = DateTime)]
    registered_at: String,
    /// Terakhir kali rekanan Aktif dikembalikan ke Menunggu verifikasi karena nama badan usaha atau jenis diubah
    /// (KEPUTUSAN-1832); `null` bila belum pernah. Rekanan seperti ini tidak dapat dihapus lewat hapus pendaftaran.
    #[schema(format = DateTime)]
    reverification_requested_at: Option<String>,
    license_documents: Vec<LicenseDocumentDto>,
    settlement: SettlementSummaryDto,
    conditions: DisplayConditionsDto,
    /// Token versi data rekanan untuk ubah data (TD-656); dikirim balik apa adanya di `PUT`.
    #[schema(example = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef")]
    data_version: String,
    /// Data yang dapat diubah lewat `PUT` menurut status: semua data selama Menunggu verifikasi; semua kecuali sumber
    /// sistem saat Aktif atau saat Menunggu verifikasi ulang setelah Aktif; kosong saat Nonaktif atau Ditolak. Isian lain
    /// wajib dikirim sama dengan data ini.
    editable_fields: Vec<EditableFieldDto>,
    /// Data yang bila diubah mengembalikan rekanan Aktif ke Menunggu verifikasi (`confirm_reverification` wajib;
    /// KEPUTUSAN-1832): nama badan usaha dan jenis (termasuk "sekaligus outlet"); kosong untuk status lain.
    reverification_fields: Vec<EditableFieldDto>,
}

impl PartnerOnboardingDetailDto {
    pub(super) fn from_view(v: OnboardingDetail) -> Result<Self, DtoError> {
        let p = v.partner;
        let integration_status = known(IntegrationStatusDto::parse(&p.integration_status))?;
        let documents = v
            .documents
            .into_iter()
            .map(LicenseDocumentDto::from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let open: Vec<&LicenseDocumentDto> = documents
            .iter()
            .filter(|d| d.review_status != ReviewStatusDto::Superseded)
            .collect();
        let documents_approved = !open.is_empty()
            && open
                .iter()
                .all(|d| d.review_status == ReviewStatusDto::Approved);
        Ok(Self {
            partner_id: id(p.id),
            legal_name: p.legal_name,
            display_name: p.display_name,
            partner_type: known(PartnerType::parse(&p.partner_type))?,
            capabilities: v
                .capabilities
                .iter()
                .map(|c| known(CapabilityDto::parse(c)))
                .collect::<Result<Vec<_>, _>>()?,
            address_line: p.address_line,
            province_name: p.province_name,
            city_name: p.city_name,
            postal_code: p.postal_code,
            time_zone: p.time_zone,
            system_source: known(system_source(&p.system_source))?,
            lifecycle_status: known(LifecycleStatusDto::parse(&p.lifecycle_status))?,
            status_reason: p.status_reason,
            integration_status,
            registered_at: ts(p.created_at)?,
            reverification_requested_at: p.reverification_requested_at.map(ts).transpose()?,
            settlement: SettlementSummaryDto {
                active_account_last4: p.active_account_last4,
                has_pending_account: p.has_pending_account,
            },
            conditions: DisplayConditionsDto {
                documents_approved,
                margin_configured: p.margin_configured,
                integration_active: integration_status == IntegrationStatusDto::Active,
            },
            editable_fields: super::onboarding_edit::editable_fields(
                &p.lifecycle_status,
                p.reverification_requested_at.is_some(),
            )
            .iter()
            .map(|f| known(EditableFieldDto::parse(f)))
            .collect::<Result<Vec<_>, _>>()?,
            reverification_fields: super::onboarding_edit::reverification_fields(
                &p.lifecycle_status,
            )
            .iter()
            .map(|f| known(EditableFieldDto::parse(f)))
            .collect::<Result<Vec<_>, _>>()?,
            license_documents: documents,
            data_version: v.data_version,
        })
    }
}

/// Rekanan yang baru didaftarkan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerRegisteredDto {
    partner_id: String,
    lifecycle_status: LifecycleStatusDto,
    #[schema(format = DateTime)]
    registered_at: String,
}

impl PartnerRegisteredDto {
    pub(super) fn new(r: &Registered) -> Result<Self, DtoError> {
        Ok(Self {
            partner_id: id(r.id),
            lifecycle_status: LifecycleStatusDto::PendingVerification,
            registered_at: ts(r.created_at)?,
        })
    }
}

/// Hasil pemeriksaan satu dokumen izin.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct LicenseDocumentReviewedDto {
    license_document_id: String,
    review_status: ReviewStatusDto,
}

impl LicenseDocumentReviewedDto {
    pub(super) fn new(document_id: foundation::Uuid, status: &str) -> Result<Self, DtoError> {
        Ok(Self {
            license_document_id: id(document_id),
            review_status: known(ReviewStatusDto::parse(status))?,
        })
    }
}

/// Hasil keputusan verifikasi rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerVerificationDto {
    partner_id: String,
    lifecycle_status: LifecycleStatusDto,
}

impl PartnerVerificationDto {
    pub(super) fn new(partner_id: foundation::Uuid, status: &str) -> Result<Self, DtoError> {
        Ok(Self {
            partner_id: id(partner_id),
            lifecycle_status: known(LifecycleStatusDto::parse(status))?,
        })
    }
}

envelope_schema!(
    /// Respons hasil pemeriksaan dokumen izin.
    LicenseDocumentReviewedEnvelope {
        data: LicenseDocumentReviewedDto
    }
);
envelope_schema!(
    /// Respons hasil keputusan verifikasi rekanan.
    PartnerVerificationEnvelope {
        data: PartnerVerificationDto
    }
);
envelope_schema!(
    /// Respons daftar pendaftaran rekanan.
    PartnerOnboardingListEnvelope {
        items: PartnerOnboardingSummaryDto,
        PartnerOnboardingListData
    }
);
envelope_schema!(
    /// Respons detail pendaftaran rekanan.
    PartnerOnboardingDetailEnvelope {
        data: PartnerOnboardingDetailDto
    }
);
envelope_schema!(
    /// Respons rekanan yang baru didaftarkan.
    PartnerRegisteredEnvelope {
        data: PartnerRegisteredDto,
        created
    }
);
