//! DTO verifikasi tenaga kesehatan oleh Verifikator (US-203). Permintaan menolak field tidak dikenal. Respons berisi
//! data pribadi tenaga kesehatan (nama, nomor STR/SIP, nama petugas klinik) dan dikirim `no-store`.

use super::review::{
    ApplicationDetail, ClinicView, DecisionOutcome, QueueItem, ReasonView, RecordedAffiliation,
};
use super::review_domain::{RejectionReason, VerificationStatus};
use crate::modules::platform::api::DownloadTicket;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};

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

fn day(d: Date) -> Result<String, DtoError> {
    Ok(d.format(format_description!("[year]-[month]-[day]"))?)
}

fn id(u: foundation::Uuid) -> String {
    u.hyphenated().to_string()
}

fn known<T>(v: Option<T>) -> Result<T, DtoError> {
    v.ok_or(DtoError)
}

// ---------------------------------------------------------------- permintaan

/// Status verifikasi (DD A4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HwVerificationStatusDto {
    /// Menunggu verifikasi.
    Pending,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl From<HwVerificationStatusDto> for VerificationStatus {
    fn from(v: HwVerificationStatusDto) -> Self {
        match v {
            HwVerificationStatusDto::Pending => Self::Pending,
            HwVerificationStatusDto::Approved => Self::Approved,
            HwVerificationStatusDto::Rejected => Self::Rejected,
        }
    }
}

impl From<VerificationStatus> for HwVerificationStatusDto {
    fn from(v: VerificationStatus) -> Self {
        match v {
            VerificationStatus::Pending => Self::Pending,
            VerificationStatus::Approved => Self::Approved,
            VerificationStatus::Rejected => Self::Rejected,
        }
    }
}

/// Jenis tenaga kesehatan (CHECK `ck_health_worker_profession`, US-202 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HwProfessionDto {
    /// Dokter.
    Doctor,
    /// Psikolog.
    Psychologist,
    /// Fisioterapis.
    Physiotherapist,
    /// Tenaga medis.
    MedicalStaff,
}

impl HwProfessionDto {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Doctor => "doctor",
            Self::Psychologist => "psychologist",
            Self::Physiotherapist => "physiotherapist",
            Self::MedicalStaff => "medical_staff",
        }
    }

    fn parse(v: &str) -> Option<Self> {
        [
            Self::Doctor,
            Self::Psychologist,
            Self::Physiotherapist,
            Self::MedicalStaff,
        ]
        .into_iter()
        .find(|p| p.as_str() == v)
    }
}

/// Parameter antrean.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct QueueParams {
    /// Status pengajuan (bawaan `pending`).
    #[param(inline)]
    pub(super) status: Option<HwVerificationStatusDto>,
    /// Hanya profesi ini.
    #[param(inline)]
    pub(super) profession: Option<HwProfessionDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya, dikirim apa adanya (opaque).
    #[param(
        pattern = "^[0-9]{1,19}\\.[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Konfirmasi afiliasi dari klinik penaung (US-203 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HwAffiliationRequest {
    /// Tanggal klinik mengonfirmasi (`YYYY-MM-DD`, tidak setelah hari ini menurut WIB).
    #[schema(format = Date, example = "2026-12-14")]
    pub(super) confirmed_on: String,
    /// Cara konfirmasi (1-200 karakter), misalnya telepon atau email ke klinik.
    #[schema(
        example = "Telepon ke nomor resmi klinik",
        min_length = 1,
        max_length = 200
    )]
    pub(super) confirmation_method: String,
    /// Nama petugas klinik yang mengonfirmasi (1-100 karakter).
    #[schema(example = "Petugas Sintetis", min_length = 1, max_length = 100)]
    pub(super) clinic_officer_name: String,
}

impl fmt::Debug for HwAffiliationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HwAffiliationRequest")
            .finish_non_exhaustive()
    }
}

/// Persetujuan pengajuan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HwApproveRequest {
    /// `documents_version` dari detail yang dilihat Verifikator (dikirim apa adanya).
    #[schema(
        example = "9f2c0e7d5b1a3c4e6f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f",
        max_length = 64
    )]
    pub(super) documents_version: String,
}

/// Penolakan pengajuan dengan kode alasan dari daftar (US-203 AC3).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct HwRejectRequest {
    /// Kode alasan dari `GET /backoffice/v1/health-worker-verification-reasons`.
    #[schema(example = "str_document_invalid", max_length = 64)]
    pub(super) reason_code: String,
    /// `documents_version` dari detail yang dilihat Verifikator (dikirim apa adanya).
    #[schema(
        example = "9f2c0e7d5b1a3c4e6f8091a2b3c4d5e6f708192a3b4c5d6e7f8091a2b3c4d5e6f",
        max_length = 64
    )]
    pub(super) documents_version: String,
}

// ---------------------------------------------------------------- respons

/// Klinik penaung.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwClinicDto {
    partner_id: String,
    /// Nama tampilan; `null` bila rekanan tidak ditemukan.
    display_name: Option<String>,
    /// Kota; `null` bila rekanan tidak ditemukan.
    city_name: Option<String>,
    /// Klinik masih aktif (belum terhapus, berjenis klinik, Aktif).
    active: bool,
}

impl HwClinicDto {
    fn from_view(v: ClinicView) -> Self {
        Self {
            partner_id: id(v.partner_id),
            display_name: v.display_name,
            city_name: v.city_name,
            active: v.active,
        }
    }
}

/// Satu pengajuan di antrean. Tanpa nomor STR/SIP.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwQueueItemDto {
    health_worker_id: String,
    #[schema(example = "dr. Nakes Sintetis")]
    full_name: String,
    profession: HwProfessionDto,
    clinic: HwClinicDto,
    verification_status: HwVerificationStatusDto,
    /// Waktu pendaftaran.
    #[schema(format = DateTime)]
    registered_at: String,
    /// STR dan SIP sudah berberkas dan tidak ada dokumen terbuka tanpa berkas.
    documents_complete: bool,
    /// Konfirmasi afiliasi klinik sudah dicatat untuk pengajuan ini.
    affiliation_recorded: bool,
    /// Tanggal berakhir SIP terdekat; `null` bila belum ada SIP.
    #[schema(format = Date)]
    sip_expires_on: Option<String>,
}

impl HwQueueItemDto {
    pub(super) fn from_item(i: QueueItem) -> Result<Self, DtoError> {
        let r = i.row;
        Ok(Self {
            health_worker_id: id(r.id),
            full_name: r.full_name,
            profession: known(HwProfessionDto::parse(&r.profession))?,
            clinic: HwClinicDto::from_view(i.clinic),
            verification_status: known(VerificationStatus::parse(&r.verification_status))?.into(),
            registered_at: ts(r.created_at)?,
            documents_complete: r.documents_complete,
            affiliation_recorded: r.affiliation_recorded,
            sip_expires_on: r.sip_expires_on.map(day).transpose()?,
        })
    }
}

/// Jenis dokumen izin (DD A4.2; daftar final `[TIDAK DIKETAHUI]` L-07).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HwDocumentTypeDto {
    /// Surat Tanda Registrasi.
    Str,
    /// Surat Izin Praktik.
    Sip,
    /// Dokumen penugasan dari klinik (US-202 AC1).
    AssignmentLetter,
}

impl HwDocumentTypeDto {
    fn parse(v: &str) -> Option<Self> {
        match v {
            "str" => Some(Self::Str),
            "sip" => Some(Self::Sip),
            "assignment_letter" => Some(Self::AssignmentLetter),
            _ => None,
        }
    }
}

/// Status pemeriksaan dokumen (DD A4.2; `superseded` tidak ditampilkan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HwReviewStatusDto {
    /// Menunggu.
    Pending,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl HwReviewStatusDto {
    fn parse(v: &str) -> Option<Self> {
        match v {
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Satu dokumen izin.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwLicenseDto {
    license_id: String,
    document_type_code: HwDocumentTypeDto,
    /// Nomor dokumen sebagaimana diisi tenaga kesehatan.
    document_number: Option<String>,
    /// Tanggal berakhir (wajib untuk SIP).
    #[schema(format = Date)]
    expires_on: Option<String>,
    /// Tanggal berakhir sudah lewat menurut tanggal WIB.
    expired: bool,
    /// Berkas sudah diunggah; URL unduh hanya dapat diminta bila `true`.
    has_file: bool,
    review_status: HwReviewStatusDto,
    #[schema(format = DateTime)]
    added_at: String,
}

/// Konfirmasi afiliasi yang tercatat.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwAffiliationDto {
    #[schema(format = Date)]
    confirmed_on: String,
    confirmation_method: String,
    clinic_officer_name: String,
    /// Waktu dicatat atau terakhir diperbarui.
    #[schema(format = DateTime)]
    recorded_at: String,
    /// Dicatat setelah keputusan terakhir, sehingga berlaku untuk pengajuan ini (US-203 AC2).
    current: bool,
}

/// Keputusan terakhir.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwLastDecisionDto {
    decision: HwDecisionDto,
    /// Kode alasan penolakan; `null` bila disetujui.
    reason_code: Option<String>,
    #[schema(format = DateTime)]
    decided_at: String,
}

/// Jenis keputusan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum HwDecisionDto {
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

/// Syarat persetujuan (US-203 AC1, AC2; BR-102) untuk tampilan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwApprovalChecksDto {
    /// STR dan SIP berberkas.
    documents_complete: bool,
    /// Tidak ada dokumen terbuka yang sudah berakhir.
    licenses_valid: bool,
    /// Konfirmasi afiliasi berlaku untuk pengajuan ini.
    affiliation_recorded: bool,
}

/// Detail pengajuan tenaga kesehatan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwApplicationDetailDto {
    health_worker_id: String,
    full_name: String,
    profession: HwProfessionDto,
    verification_status: HwVerificationStatusDto,
    #[schema(format = DateTime)]
    registered_at: String,
    #[schema(format = DateTime)]
    approved_at: Option<String>,
    clinic: HwClinicDto,
    licenses: Vec<HwLicenseDto>,
    /// Konfirmasi afiliasi hidup; `null` bila belum pernah dicatat.
    affiliation: Option<HwAffiliationDto>,
    last_decision: Option<HwLastDecisionDto>,
    checks: HwApprovalChecksDto,
    /// Pengajuan masih Menunggu verifikasi sehingga dapat diputuskan.
    can_decide: bool,
    /// Token versi pengajuan; dikirim kembali saat menyetujui atau menolak.
    documents_version: String,
}

impl HwApplicationDetailDto {
    pub(super) fn from_view(v: ApplicationDetail) -> Result<Self, DtoError> {
        let hw = v.health_worker;
        let status = known(VerificationStatus::parse(&hw.verification_status))?;
        let today = v.today_wib;
        let licenses = v
            .licenses
            .into_iter()
            .map(|l| {
                Ok(HwLicenseDto {
                    license_id: id(l.id),
                    document_type_code: known(HwDocumentTypeDto::parse(&l.document_type_code))?,
                    document_number: l.document_number,
                    expired: l.expires_on.is_some_and(|d| d < today),
                    expires_on: l.expires_on.map(day).transpose()?,
                    has_file: l.file_id.is_some(),
                    review_status: known(HwReviewStatusDto::parse(&l.review_status))?,
                    added_at: ts(l.created_at)?,
                })
            })
            .collect::<Result<Vec<_>, DtoError>>()?;
        let affiliation_current = v.confirmation.as_ref().is_some_and(|c| c.current);
        let affiliation = v
            .confirmation
            .map(|c| {
                Ok::<_, DtoError>(HwAffiliationDto {
                    confirmed_on: day(c.confirmed_on)?,
                    confirmation_method: c.confirmation_method,
                    clinic_officer_name: c.clinic_officer_name,
                    recorded_at: ts(c.updated_at)?,
                    current: c.current,
                })
            })
            .transpose()?;
        let last_decision = v
            .last_decision
            .map(|d| {
                Ok::<_, DtoError>(HwLastDecisionDto {
                    decision: match d.decision.as_str() {
                        "approved" => HwDecisionDto::Approved,
                        "rejected" => HwDecisionDto::Rejected,
                        _ => return Err(DtoError),
                    },
                    reason_code: d.reason_code,
                    decided_at: ts(d.created_at)?,
                })
            })
            .transpose()?;
        Ok(Self {
            health_worker_id: id(hw.id),
            full_name: hw.full_name,
            profession: known(HwProfessionDto::parse(&hw.profession))?,
            verification_status: status.into(),
            registered_at: ts(hw.created_at)?,
            approved_at: hw.approved_at.map(ts).transpose()?,
            clinic: HwClinicDto::from_view(v.clinic),
            licenses,
            affiliation,
            last_decision,
            checks: HwApprovalChecksDto {
                documents_complete: v.documents_complete,
                licenses_valid: !v.license_expired,
                affiliation_recorded: affiliation_current,
            },
            can_decide: status == VerificationStatus::Pending,
            documents_version: v.documents_version,
        })
    }
}

/// Konfirmasi afiliasi tersimpan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwAffiliationRecordedDto {
    health_worker_id: String,
    #[schema(format = DateTime)]
    recorded_at: String,
}

impl HwAffiliationRecordedDto {
    pub(super) fn from_view(v: &RecordedAffiliation) -> Result<Self, DtoError> {
        Ok(Self {
            health_worker_id: id(v.health_worker_id),
            recorded_at: ts(v.recorded_at)?,
        })
    }
}

/// Hasil keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwDecisionResultDto {
    health_worker_id: String,
    verification_status: HwVerificationStatusDto,
    /// Kode alasan penolakan; `null` bila disetujui.
    reason_code: Option<String>,
    #[schema(format = DateTime)]
    decided_at: String,
}

impl HwDecisionResultDto {
    pub(super) fn from_view(v: &DecisionOutcome) -> Result<Self, DtoError> {
        Ok(Self {
            health_worker_id: id(v.health_worker_id),
            verification_status: v.status.into(),
            reason_code: v.reason.map(|r| RejectionReason::as_str(r).to_string()),
            decided_at: ts(v.decided_at)?,
        })
    }
}

/// Alasan penolakan aktif.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HwReasonDto {
    #[schema(example = "str_document_invalid")]
    code: String,
    label: String,
}

impl HwReasonDto {
    pub(super) fn from_view(v: ReasonView) -> Self {
        Self {
            code: v.code.to_string(),
            label: v.label,
        }
    }
}

/// URL unduh berkas dokumen izin berumur pendek (ADR-018 butir 3). URL adalah rahasia.
#[derive(Serialize, ToSchema)]
pub(super) struct HwLicenseDocumentUrlDto {
    url: String,
    #[schema(format = DateTime)]
    expires_at: String,
    mime_type: String,
    size_bytes: i32,
}

impl fmt::Debug for HwLicenseDocumentUrlDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HwLicenseDocumentUrlDto")
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl HwLicenseDocumentUrlDto {
    pub(super) fn from_ticket(t: DownloadTicket) -> Result<Self, DtoError> {
        Ok(Self {
            url: t.url,
            expires_at: ts(t.expires_at)?,
            mime_type: t.mime_type,
            size_bytes: t.size_bytes,
        })
    }
}

envelope_schema!(
    /// Respons antrean verifikasi tenaga kesehatan.
    HealthWorkerQueueEnvelope {
        page: HwQueueItemDto,
        HealthWorkerQueuePage
    }
);
envelope_schema!(
    /// Respons detail pengajuan tenaga kesehatan.
    HealthWorkerApplicationEnvelope {
        data: HwApplicationDetailDto
    }
);
envelope_schema!(
    /// Respons konfirmasi afiliasi tersimpan.
    HealthWorkerAffiliationEnvelope {
        data: HwAffiliationRecordedDto
    }
);
envelope_schema!(
    /// Respons keputusan verifikasi tenaga kesehatan.
    HealthWorkerDecisionEnvelope {
        data: HwDecisionResultDto
    }
);
envelope_schema!(
    /// Respons daftar alasan penolakan tenaga kesehatan.
    HealthWorkerReasonsEnvelope {
        items: HwReasonDto,
        HealthWorkerReasonList
    }
);
envelope_schema!(
    /// Respons URL unduh berkas dokumen izin.
    HealthWorkerLicenseUrlEnvelope {
        data: HwLicenseDocumentUrlDto
    }
);
