//! DTO endpoint klaim refund pasien (`/patient/v1/refund-claims`, `/patient/v1/refund-claim-eligibility/{order_id}`,
//! US-807). Field JSON snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1);
//! permintaan menolak field yang tidak dikenal. DTO yang memuat alasan klaim memakai `Debug` manual tanpa isi (ADR-005).

use super::claim::{ClaimSummary, ClaimView, Eligibility, SubmittedClaim};
use super::claim_domain::{ClaimCase, ClaimStatus};
use super::claim_evidence::EvidenceRef;
use crate::modules::platform::api::{DownloadTicket, UploadInstruction, UploadTicket};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

fn ts(t: OffsetDateTime) -> Result<String, DtoError> {
    t.format(&Rfc3339).map_err(|_| DtoError)
}

/// Status klaim di kontrak (DD §3.6): Diajukan, Disetujui, Ditolak.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ClaimStatusDto {
    /// Diajukan: menunggu keputusan Layanan Pelanggan sampai batas PB-05.
    Submitted,
    /// Disetujui: refund diproses.
    Approved,
    /// Ditolak, dengan alasan.
    Rejected,
}

impl From<ClaimStatus> for ClaimStatusDto {
    fn from(s: ClaimStatus) -> Self {
        match s {
            ClaimStatus::Submitted => Self::Submitted,
            ClaimStatus::Approved => Self::Approved,
            ClaimStatus::Rejected => Self::Rejected,
        }
    }
}

/// Halaman daftar.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct ClaimPageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Pengajuan klaim (US-807 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct SubmitClaimRequest {
    /// Pesanan milik pemanggil yang diklaim.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) patient_order_id: String,
    /// Kasus klaim. Saat ini hanya `rf_07` (layanan gagal karena gangguan platform Ruang Sehat) untuk pendaftaran
    /// klinik/lab; kasus lain dijawab `3237`.
    pub(super) claim_case: ClaimCase,
    /// Alasan klaim (1-2000 karakter setelah dipangkas).
    #[schema(min_length = 1, max_length = 2000)]
    pub(super) description: String,
    /// ID slot foto bukti yang sudah diunggah lewat `POST /patient/v1/refund-claim-evidence-upload-slots` (opsional,
    /// paling banyak 5, tanpa duplikat; wajib minimal satu untuk `rf_10`).
    #[serde(default)]
    #[schema(max_items = 5)]
    pub(super) evidence_upload_slot_ids: Vec<String>,
}

impl fmt::Debug for SubmitClaimRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmitClaimRequest")
            .field("patient_order_id", &self.patient_order_id)
            .field("claim_case", &self.claim_case)
            .field("evidence_upload_slot_ids", &self.evidence_upload_slot_ids)
            .finish_non_exhaustive()
    }
}

/// Melampirkan foto bukti ke klaim yang masih Diajukan (US-807 AC1).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AddClaimEvidenceRequest {
    /// ID slot foto bukti yang sudah diunggah (1-5; total foto per klaim paling banyak 5, tanpa duplikat).
    #[schema(min_items = 1, max_items = 5)]
    pub(super) evidence_upload_slot_ids: Vec<String>,
}

/// Permintaan slot unggah foto bukti klaim.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ClaimEvidenceSlotRequest {
    /// Jenis yang dinyatakan: `image/jpeg` atau `image/png` (isi tetap diperiksa setelah unggah).
    #[schema(example = "image/jpeg")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte), maksimal 5.242.880 (KEPUTUSAN-08).
    #[schema(example = 204800, minimum = 1, maximum = 5242880)]
    pub(super) size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian dari tanda tangan URL unggah (rahasia berumur
/// pendek, tanpa `Debug`).
#[derive(Serialize, ToSchema)]
pub(super) struct ClaimEvidenceNameValueDto {
    pub(super) name: String,
    pub(super) value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ClaimEvidenceUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah foto bukti yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek: `Debug` manual
/// menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct ClaimEvidenceSlotDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    pub(super) method: ClaimEvidenceUploadMethodDto,
    pub(super) url: String,
    /// Field formulir (POST); kosong untuk PUT.
    pub(super) fields: Vec<ClaimEvidenceNameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    pub(super) headers: Vec<ClaimEvidenceNameValueDto>,
}

impl fmt::Debug for ClaimEvidenceSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimEvidenceSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<ClaimEvidenceNameValueDto> {
    v.into_iter()
        .map(|(name, value)| ClaimEvidenceNameValueDto { name, value })
        .collect()
}

impl ClaimEvidenceSlotDto {
    pub(super) fn from_ticket(t: UploadTicket) -> Result<Self, DtoError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => (
                ClaimEvidenceUploadMethodDto::Post,
                url,
                pairs(fields),
                Vec::new(),
            ),
            UploadInstruction::Put { url, headers } => (
                ClaimEvidenceUploadMethodDto::Put,
                url,
                Vec::new(),
                pairs(headers),
            ),
        };
        Ok(Self {
            upload_slot_id: t.upload_slot_id.hyphenated().to_string(),
            expires_at: ts(t.expires_at)?,
            method,
            url,
            fields,
            headers,
        })
    }
}

/// URL unduh foto bukti berumur pendek (ADR-018 butir 3). URL rahasia: `Debug` menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct ClaimEvidenceUrlDto {
    pub(super) url: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    #[schema(example = "image/jpeg")]
    pub(super) mime_type: String,
    #[schema(example = 204_800)]
    pub(super) size_bytes: i32,
}

impl fmt::Debug for ClaimEvidenceUrlDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimEvidenceUrlDto")
            .field("url", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl ClaimEvidenceUrlDto {
    pub(super) fn from_ticket(t: DownloadTicket) -> Result<Self, DtoError> {
        Ok(Self {
            url: t.url,
            expires_at: ts(t.expires_at)?,
            mime_type: t.mime_type,
            size_bytes: t.size_bytes,
        })
    }
}

/// Satu foto bukti klaim (URL unduh diminta terpisah per foto).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClaimEvidenceDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) id: String,
    /// Waktu foto dilampirkan.
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

impl ClaimEvidenceDto {
    pub(super) fn from_ref(e: EvidenceRef) -> Result<Self, DtoError> {
        Ok(Self {
            id: e.id.hyphenated().to_string(),
            created_at: ts(e.created_at)?,
        })
    }

    pub(super) fn list(v: Vec<EvidenceRef>) -> Result<Vec<Self>, DtoError> {
        v.into_iter().map(Self::from_ref).collect()
    }
}

/// Klaim yang baru diajukan beserta foto buktinya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClaimCreatedDto {
    #[serde(flatten)]
    pub(super) summary: ClaimSummaryDto,
    /// Foto bukti yang dilampirkan saat pengajuan (boleh kosong).
    pub(super) evidence: Vec<ClaimEvidenceDto>,
}

impl ClaimCreatedDto {
    pub(super) fn from_view(v: SubmittedClaim) -> Result<Self, DtoError> {
        Ok(Self {
            summary: ClaimSummaryDto::from_view(v.summary)?,
            evidence: ClaimEvidenceDto::list(v.evidence)?,
        })
    }
}

/// Ringkasan klaim (tanpa alasan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClaimSummaryDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) id: String,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) patient_order_id: String,
    /// Nomor pesanan untuk ditampilkan.
    pub(super) order_number: String,
    /// Jenis pesanan (`clinic_registration`, `lab_registration`).
    pub(super) order_kind: String,
    /// Penerima layanan pesanan (akun sendiri atau anggota keluarga).
    #[schema(required)]
    pub(super) care_recipient_id: Option<String>,
    pub(super) claim_case: ClaimCase,
    pub(super) status: ClaimStatusDto,
    /// Waktu pengajuan.
    pub(super) created_at: String,
    /// Waktu masuk status terkini.
    pub(super) status_since: String,
    /// Batas keputusan PB-05 hari kerja (pukul 23.59.59 WIB hari kerja ke-N setelah hari pengajuan), ditetapkan saat
    /// pengajuan.
    pub(super) decision_due_at: String,
}

impl ClaimSummaryDto {
    pub(super) fn from_view(v: ClaimSummary) -> Result<Self, DtoError> {
        Ok(Self {
            id: v.id.hyphenated().to_string(),
            patient_order_id: v.order_id.hyphenated().to_string(),
            order_number: v.order_number,
            order_kind: v.order_kind,
            care_recipient_id: v.care_recipient_id.map(|id| id.hyphenated().to_string()),
            claim_case: v.claim_case,
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            status_since: ts(v.status_since)?,
            decision_due_at: ts(v.decision_due_at)?,
        })
    }
}

/// Keputusan klaim bagi pasien (US-807 AC3, AC4).
#[derive(Serialize, ToSchema)]
pub(super) struct ClaimDecisionDto {
    /// Waktu keputusan.
    pub(super) decided_at: String,
    /// Kode alasan penolakan (konteks `claim_rejection`); `null` bila klaim disetujui.
    #[schema(required)]
    pub(super) reason_code: Option<String>,
    /// Label alasan penolakan; `null` bila disetujui atau kodenya sudah tidak aktif.
    #[schema(required)]
    pub(super) reason_label: Option<String>,
    /// Keterangan penolakan dari Layanan Pelanggan/Super Admin; `null` bila disetujui atau kunci datanya sudah dimusnahkan.
    #[schema(required)]
    pub(super) note: Option<String>,
}

impl fmt::Debug for ClaimDecisionDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimDecisionDto")
            .field("decided_at", &self.decided_at)
            .field("reason_code", &self.reason_code)
            .finish_non_exhaustive()
    }
}

/// Detail klaim milik pemanggil.
#[derive(Serialize, ToSchema)]
pub(super) struct ClaimDetailDto {
    #[serde(flatten)]
    pub(super) summary: ClaimSummaryDto,
    /// Alasan klaim; `null` bila kunci datanya sudah dimusnahkan sesuai retensi.
    #[schema(required)]
    pub(super) description: Option<String>,
    /// Keputusan Layanan Pelanggan/Super Admin; `null` selama klaim Diajukan.
    #[schema(required)]
    pub(super) decision: Option<ClaimDecisionDto>,
    /// Foto bukti klaim, urut waktu dilampirkan.
    pub(super) evidence: Vec<ClaimEvidenceDto>,
}

impl fmt::Debug for ClaimDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimDetailDto")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

impl ClaimDetailDto {
    pub(super) fn from_view(v: ClaimView) -> Result<Self, DtoError> {
        Ok(Self {
            summary: ClaimSummaryDto::from_view(v.summary)?,
            description: v.description,
            decision: v
                .decision
                .map(|d| {
                    let (reason_code, reason_label) = match d.reason {
                        Some((code, label)) => (Some(code), label),
                        None => (None, None),
                    };
                    Ok::<_, DtoError>(ClaimDecisionDto {
                        decided_at: ts(d.decided_at)?,
                        reason_code,
                        reason_label,
                        note: d.note,
                    })
                })
                .transpose()?,
            evidence: ClaimEvidenceDto::list(v.evidence)?,
        })
    }
}

/// Penanda klaim satu pesanan (US-807 AC1: di luar batas pengajuan, tombol klaim tidak tersedia).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ClaimEligibilityDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) patient_order_id: String,
    /// Tombol klaim ditampilkan.
    pub(super) available: bool,
    /// Kasus yang dapat diajukan bila `available`.
    #[schema(required)]
    pub(super) claim_case: Option<ClaimCase>,
    /// Batas akhir pengajuan (inklusif) bila `available`.
    #[schema(required)]
    pub(super) submission_deadline: Option<String>,
    /// Klaim yang sudah ada untuk pesanan ini (satu klaim per pesanan); `null` bila belum ada.
    #[schema(required)]
    pub(super) existing_claim_id: Option<String>,
}

impl ClaimEligibilityDto {
    pub(super) fn from_view(v: Eligibility) -> Result<Self, DtoError> {
        Ok(Self {
            patient_order_id: v.order_id.hyphenated().to_string(),
            available: v.claim_case.is_some(),
            claim_case: v.claim_case,
            submission_deadline: v.submission_deadline.map(ts).transpose()?,
            existing_claim_id: v.existing_claim_id.map(|id| id.hyphenated().to_string()),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan klaim.
    ClaimCreatedEnvelope {
        data: ClaimCreatedDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons slot unggah foto bukti klaim.
    ClaimEvidenceSlotEnvelope {
        data: ClaimEvidenceSlotDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons URL unduh foto bukti klaim.
    ClaimEvidenceUrlEnvelope {
        data: ClaimEvidenceUrlDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar foto bukti klaim sesudah dilampirkan.
    ClaimEvidenceListEnvelope {
        items: ClaimEvidenceDto,
        ClaimEvidenceList
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail klaim.
    ClaimDetailEnvelope {
        data: ClaimDetailDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons penanda klaim pesanan.
    ClaimEligibilityEnvelope {
        data: ClaimEligibilityDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar klaim.
    ClaimListEnvelope {
        page: ClaimSummaryDto,
        ClaimListPage
    }
);
