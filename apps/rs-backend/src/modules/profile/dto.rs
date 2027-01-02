//! DTO endpoint identitas pasien (`/patient/v1`, F1-T61). Field JSON snake_case bahasa Inggris
//! (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1); permintaan menolak field yang
//! tidak dikenal (`deny_unknown_fields`). Nilai NIK tidak pernah ada di respons, hanya 4 digit terakhir.

use super::api::{IdentityStatusView, ServiceEligibility, ServiceNextStep, SubmissionAccepted};
use crate::modules::platform::api::{UploadInstruction, UploadTicket};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, time::error::Format> {
    t.format(&Rfc3339)
}

/// Permintaan slot unggah foto KTP (US-106 AC3).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct KtpUploadSlotRequest {
    /// Jenis yang dinyatakan: `image/jpeg` atau `image/png` (isi tetap diperiksa saat pengajuan).
    #[schema(example = "image/jpeg")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte), maksimal 5.242.880 (KEPUTUSAN-191).
    #[schema(example = 204800, minimum = 1, maximum = 5242880)]
    pub(super) size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT). Nilainya bagian dari tanda tangan URL unggah
/// (rahasia berumur pendek): tanpa `Debug` (KEPUTUSAN-122).
#[derive(Serialize, ToSchema)]
pub(super) struct NameValueDto {
    pub(super) name: String,
    pub(super) value: String,
}

/// Cara unggah langsung ke object storage (rahasia berumur pendek; tidak boleh dicatat di log).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum UploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek: `Debug` manual
/// menyamarkannya (KEPUTUSAN-122).
#[derive(Serialize, ToSchema)]
pub(super) struct UploadSlotDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    pub(super) method: UploadMethodDto,
    pub(super) url: String,
    /// Field formulir (POST); kosong untuk PUT.
    pub(super) fields: Vec<NameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    pub(super) headers: Vec<NameValueDto>,
}

impl fmt::Debug for UploadSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UploadSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("method", &self.method)
            .field("url", &"[REDACTED]")
            .field("fields", &"[REDACTED]")
            .field("headers", &"[REDACTED]")
            .finish()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<NameValueDto> {
    v.into_iter()
        .map(|(name, value)| NameValueDto { name, value })
        .collect()
}

impl UploadSlotDto {
    pub(super) fn from_ticket(t: UploadTicket) -> Result<Self, time::error::Format> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => {
                (UploadMethodDto::Post, url, pairs(fields), Vec::new())
            }
            UploadInstruction::Put { url, headers } => {
                (UploadMethodDto::Put, url, Vec::new(), pairs(headers))
            }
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

envelope_schema!(
    /// Bentuk dokumentasi respons slot unggah.
    UploadSlotEnvelope {
        data: UploadSlotDto,
        created
    }
);

/// Pengajuan NIK dan foto KTP (US-106 AC1, AC2). `Debug` manual tanpa NIK (KEPUTUSAN-122, ADR-005).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct IdentitySubmissionRequest {
    /// NIK tepat 16 digit angka (US-106 AC2). Tidak pernah dikembalikan di respons atau dicatat di log.
    #[schema(
        example = "9900000000000001",
        min_length = 16,
        max_length = 16,
        pattern = "^[0-9]{16}$"
    )]
    pub(super) nik: String,
    /// ID slot dari `POST /patient/v1/ktp-photos/upload-slots` yang berkasnya sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    /// Swafoto pemilik akun memegang KTP-nya (KEPUTUSAN-4007): ID slot kedua dari endpoint slot foto KTP yang sama,
    /// berbeda dari `upload_slot_id`. Hanya untuk pemilik akun (anggota keluarga = `422`). Wajib bagi akun yang
    /// terhubung ke perusahaan: tanpa swafoto, hasil lab lengkap program perusahaan tidak dirilis ke akun ini walau
    /// identitas disetujui. Boleh dikosongkan oleh akun lain.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    #[serde(default)]
    pub(super) selfie_upload_slot_id: Option<String>,
}

impl fmt::Debug for IdentitySubmissionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IdentitySubmissionRequest")
            .field("nik", &"[REDACTED]")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("selfie_upload_slot_id", &self.selfie_upload_slot_id)
            .finish()
    }
}

/// Status tampilan identitas (AB-05).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum IdentityStatusDto {
    /// Belum diunggah.
    NotUploaded,
    /// Menunggu verifikasi.
    Pending,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl IdentityStatusDto {
    pub(super) fn parse(code: &str) -> Option<Self> {
        match code {
            "not_uploaded" => Some(Self::NotUploaded),
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Galat pemetaan DTO (selalu galat internal).
#[derive(Debug)]
pub(super) struct DtoError;

impl From<time::error::Format> for DtoError {
    fn from(_: time::error::Format) -> Self {
        Self
    }
}

/// Pengajuan yang diterima.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct SubmissionDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) identity_verification_request_id: String,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) identity_document_id: String,
    /// Selalu `pending` ("Menunggu verifikasi"; verifikasi dilakukan manual oleh admin, US-106 AC1).
    pub(super) status: IdentityStatusDto,
}

impl SubmissionDto {
    pub(super) fn from_accepted(a: SubmissionAccepted) -> Result<Self, DtoError> {
        Ok(Self {
            identity_verification_request_id: a
                .identity_verification_request_id
                .hyphenated()
                .to_string(),
            identity_document_id: a.identity_document_id.hyphenated().to_string(),
            status: IdentityStatusDto::parse(a.status).ok_or(DtoError)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan.
    SubmissionEnvelope {
        data: SubmissionDto,
        created
    }
);

/// Status identitas penerima layanan (AB-05, US-106 AC1, AC5).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct IdentityDto {
    pub(super) status: IdentityStatusDto,
    /// Permintaan efektif; `null` bila "Belum diunggah".
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) identity_verification_request_id: Option<String>,
    /// Kode alasan penolakan (hanya bila `rejected`, US-201 AC3).
    #[schema(example = "photo_unreadable")]
    pub(super) rejection_reason: Option<String>,
    /// Keterangan penolakan dari Verifikator, tampil apa adanya (hanya bila `rejected` dan diisi; paling
    /// panjang 500 karakter, US-201 AC3a).
    #[schema(example = "Sudut kanan foto terpotong")]
    pub(super) rejection_note: Option<String>,
    /// Empat digit terakhir NIK permintaan efektif.
    #[schema(example = "0001")]
    pub(super) nik_last4: Option<String>,
    /// Waktu pengajuan efektif.
    #[schema(format = DateTime)]
    pub(super) submitted_at: Option<String>,
    /// Pengajuan baru diizinkan (US-106 AC1, AC5).
    pub(super) can_submit: bool,
    /// Pengajuan yang menunggu dapat dibatalkan (US-106 AC5).
    pub(super) can_cancel: bool,
    /// Pengajuan efektif memuat swafoto memegang KTP (KEPUTUSAN-4007). Bila akun terhubung ke perusahaan dan nilainya
    /// `false`, aplikasi meminta pengajuan ulang NIK + foto KTP + swafoto: hasil lab lengkap program perusahaan
    /// ditahan sampai pengajuan dengan swafoto disetujui.
    pub(super) selfie_included: bool,
}

impl IdentityDto {
    pub(super) fn from_view(v: IdentityStatusView) -> Result<Self, DtoError> {
        Ok(Self {
            status: IdentityStatusDto::parse(v.status).ok_or(DtoError)?,
            identity_verification_request_id: v
                .identity_verification_request_id
                .map(|id| id.hyphenated().to_string()),
            rejection_reason: v.rejection_reason,
            rejection_note: v.rejection_note,
            nik_last4: v.nik_last4,
            submitted_at: v.submitted_at.map(ts).transpose()?,
            can_submit: v.can_submit,
            can_cancel: v.can_cancel,
            selfie_included: v.selfie_included,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons status identitas.
    IdentityEnvelope { data: IdentityDto }
);

/// Langkah berikutnya sebelum layanan berverifikasi dapat dipesan (US-107 AC1, AC3). Aplikasi memetakan kode ke
/// pesan dan tautan layarnya sendiri.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ServiceNextStepDto {
    /// Identitas disetujui: lanjut ke pemilihan jadwal (US-107 AC3).
    ChooseSchedule,
    /// Konfirmasi data diri pendaftaran lebih dulu (`POST /patient/v1/profile/confirmation`, US-101 AC1d).
    ConfirmProfile,
    /// Belum diunggah: unggah NIK dan foto dokumen identitas (`identity-submissions`, US-106).
    UploadIdentity,
    /// Menunggu verifikasi: tunggu keputusan Verifikator (US-201).
    WaitForReview,
    /// Ditolak: ajukan ulang dokumen identitas; alasan ada di `GET .../identity` (US-201 AC3).
    ResubmitIdentity,
}

impl From<ServiceNextStep> for ServiceNextStepDto {
    fn from(s: ServiceNextStep) -> Self {
        match s {
            ServiceNextStep::ChooseSchedule => Self::ChooseSchedule,
            ServiceNextStep::ConfirmProfile => Self::ConfirmProfile,
            ServiceNextStep::UploadIdentity => Self::UploadIdentity,
            ServiceNextStep::WaitForReview => Self::WaitForReview,
            ServiceNextStep::ResubmitIdentity => Self::ResubmitIdentity,
        }
    }
}

/// Kelayakan pemesanan layanan berverifikasi untuk satu penerima layanan (US-107, AB-01).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ServiceEligibilityDto {
    /// Penerima layanan yang diperiksa.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) care_recipient_id: String,
    /// Status identitas penerima layanan (AB-05).
    pub(super) identity_status: IdentityStatusDto,
    /// Konsultasi online, home visit, dan pendaftaran klinik/lab boleh dipesan (hanya bila `approved`).
    pub(super) can_book: bool,
    /// Langkah berikutnya; `choose_schedule` bila dan hanya bila `can_book`.
    pub(super) next_step: ServiceNextStepDto,
}

impl ServiceEligibilityDto {
    pub(super) fn from_view(v: ServiceEligibility) -> Result<Self, DtoError> {
        Ok(Self {
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            identity_status: IdentityStatusDto::parse(v.identity_status).ok_or(DtoError)?,
            can_book: v.can_book,
            next_step: v.next_step.into(),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons kelayakan layanan berverifikasi.
    ServiceEligibilityEnvelope {
        data: ServiceEligibilityDto
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    // trace: KEPUTUSAN-122, ADR-005 (NIK dan tanda tangan URL unggah tidak pernah ada di Debug)
    #[test]
    fn debug_redacts_nik_and_upload_secrets() {
        let req = IdentitySubmissionRequest {
            nik: "9900000000000001".to_string(),
            upload_slot_id: "slot".to_string(),
            selfie_upload_slot_id: None,
        };
        let d = format!("{req:?}");
        assert!(!d.contains("9900000000000001"), "{d}");
        let dto = UploadSlotDto {
            upload_slot_id: "slot".to_string(),
            expires_at: "2030-01-01T00:00:00Z".to_string(),
            method: UploadMethodDto::Post,
            url: "https://rahasia.example/bucket".to_string(),
            fields: vec![NameValueDto {
                name: "x-amz-signature".to_string(),
                value: "tanda-tangan-rahasia".to_string(),
            }],
            headers: Vec::new(),
        };
        let d = format!("{dto:?}");
        assert!(!d.contains("rahasia"), "{d}");
    }
}
