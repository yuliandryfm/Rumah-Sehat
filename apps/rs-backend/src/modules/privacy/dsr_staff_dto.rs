//! DTO endpoint Petugas PDP atas permintaan hak subjek data (`/backoffice/v1/data-subject-requests`, US-1603). Field
//! JSON snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1); permintaan
//! menolak field yang tidak dikenal. DTO yang memuat keterangan atau tanggapan memakai `Debug` manual tanpa isi (PII,
//! ADR-005).

use super::dsr_domain::{DataSubjectRequestType, RejectionReason, RestrictionLiftReason, Urgency};
use super::dsr_dto::{DsrResponseDto, DsrStatusDto, DtoError, ts};
use super::dsr_staff_service::{
    QueueCountsView, RestrictionLifted, StaffStage, StaffSummary, StaffView, StatusChanged,
};
use super::withdraw_http::ProcessingStatusDto;
use crate::modules::platform::api::{DownloadTicket, UploadInstruction, UploadTicket};
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use utoipa::{IntoParams, ToSchema};

/// Kelompok status antrean.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrQueueStatusDto {
    /// Diterima dan Diproses (bawaan).
    Open,
    /// Diterima.
    Received,
    /// Diproses.
    InProgress,
    /// Selesai.
    Completed,
    /// Ditolak.
    Rejected,
}

/// Tanda batas waktu (US-1603 AC1, AC2).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrUrgencyDto {
    /// Sisa waktu lebih dari 12 jam.
    OnTrack,
    /// Sisa waktu 12 jam atau kurang (mendesak).
    Urgent,
    /// Batas waktu sudah lewat.
    Overdue,
    /// Sudah Selesai atau Ditolak (hanya di respons).
    Closed,
}

impl From<Urgency> for DsrUrgencyDto {
    fn from(u: Urgency) -> Self {
        match u {
            Urgency::OnTrack => Self::OnTrack,
            Urgency::Urgent => Self::Urgent,
            Urgency::Overdue => Self::Overdue,
            Urgency::Closed => Self::Closed,
        }
    }
}

/// Saringan dan halaman antrean.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct DsrQueueParams {
    /// Kelompok status; bawaan `open` (Diterima dan Diproses, batas waktu terdekat dulu). `completed` dan `rejected`
    /// diurutkan dari yang terakhir diputuskan.
    #[param(inline)]
    pub(super) status: Option<DsrQueueStatusDto>,
    /// Tanda batas waktu (`on_track`, `urgent`, `overdue`); hanya untuk permintaan yang belum selesai.
    pub(super) urgency: Option<DsrUrgencyDto>,
    /// Jenis permintaan.
    pub(super) request_type: Option<DataSubjectRequestType>,
    /// Nomor permintaan persis (`DS-YYMMDD-XXXXXX`, huruf besar atau kecil).
    #[param(
        pattern = "^[Dd][Ss]-[0-9]{6}-[0-9A-Za-z]{6}$",
        example = "DS-270301-B7R1KC"
    )]
    pub(super) request_number: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Hasil keputusan.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrOutcomeDto {
    /// Selesai dipenuhi.
    Completed,
    /// Ditolak (wajib `reason_code`).
    Rejected,
}

/// Keputusan Petugas PDP atas permintaan yang sedang diproses (US-1603 AC3, AC7).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DsrDecisionRequest {
    pub(super) outcome: DsrOutcomeDto,
    /// Kode alasan; wajib untuk `rejected`, tidak boleh diisi untuk `completed`.
    pub(super) reason_code: Option<RejectionReason>,
    /// Tanggapan tertulis yang dikirim ke pasien (wajib, paling banyak 4000 karakter). Untuk penolakan, tulis alasannya.
    /// Disimpan terenkripsi.
    #[schema(
        max_length = 4000,
        example = "Data alamat domisili Anda sudah kami perbaiki sesuai permintaan."
    )]
    pub(super) response: String,
    /// Opsional: ID slot dari `POST /backoffice/v1/data-subject-request-evidence-upload-slots` yang berkas bukti
    /// pengerjaannya sudah diunggah (US-1603 AC7). Bukti hanya untuk catatan internal Petugas PDP, tidak tampil ke pasien.
    #[schema(
        example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) evidence_upload_slot_id: Option<String>,
}

impl fmt::Debug for DsrDecisionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrDecisionRequest")
            .field("outcome", &self.outcome)
            .field("reason_code", &self.reason_code)
            .field("evidence", &self.evidence_upload_slot_id.is_some())
            .finish_non_exhaustive()
    }
}

/// Satu baris antrean Petugas PDP (tanpa keterangan pemohon).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrStaffSummaryDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) request_id: String,
    #[schema(example = "DS-270301-B7R1KC")]
    pub(super) request_number: String,
    pub(super) request_type: DataSubjectRequestType,
    /// Pasien pemohon (pemilik akun).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) patient_id: String,
    /// Penerima layanan yang menjadi subjek data.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) care_recipient_id: String,
    pub(super) status: DsrStatusDto,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    /// Batas waktu 3 x 24 jam sejak pengajuan (US-1603 AC1, AC4).
    #[schema(format = DateTime)]
    pub(super) due_at: String,
    #[schema(format = DateTime)]
    pub(super) status_changed_at: String,
    pub(super) urgency: DsrUrgencyDto,
    /// Detik menuju batas waktu menurut jam server saat respons dibuat (negatif = sudah lewat); `null` untuk Selesai
    /// dan Ditolak.
    #[schema(required, example = 172_800)]
    pub(super) seconds_remaining: Option<i64>,
}

impl DsrStaffSummaryDto {
    pub(super) fn from_view(v: StaffSummary) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: v.id.hyphenated().to_string(),
            request_number: v.request_number,
            request_type: v.request_type,
            patient_id: v.patient_id.hyphenated().to_string(),
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            due_at: ts(v.due_at)?,
            status_changed_at: ts(v.status_since)?,
            urgency: v.urgency.into(),
            seconds_remaining: v.seconds_remaining,
        })
    }
}

/// Angka antrean yang belum selesai (US-1603 AC1, AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrQueueCountsDto {
    /// Berstatus Diterima.
    pub(super) received: i64,
    /// Berstatus Diproses.
    pub(super) in_progress: i64,
    /// Belum selesai dengan sisa waktu 12 jam atau kurang.
    pub(super) urgent: i64,
    /// Belum selesai dan sudah lewat batas waktu.
    pub(super) overdue: i64,
    /// Waktu server saat angka dihitung.
    #[schema(format = DateTime)]
    pub(super) as_of: String,
}

impl DsrQueueCountsDto {
    pub(super) fn from_view(v: QueueCountsView) -> Result<Self, DtoError> {
        Ok(Self {
            received: v.received,
            in_progress: v.in_progress,
            urgent: v.urgent,
            overdue: v.overdue,
            as_of: ts(v.as_of)?,
        })
    }
}

/// Satu tahap riwayat untuk staf.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrStaffStageDto {
    pub(super) status: DsrStatusDto,
    /// Kode alasan (untuk `rejected`); `null` bila tidak ada.
    #[schema(required)]
    pub(super) reason_code: Option<String>,
    /// Jenis pelaku: `patient` atau `rs_admin`.
    #[schema(example = "rs_admin")]
    pub(super) actor_type: String,
    #[schema(format = DateTime)]
    pub(super) changed_at: String,
}

impl DsrStaffStageDto {
    fn from_view(v: StaffStage) -> Result<Self, DtoError> {
        Ok(Self {
            status: v.status.into(),
            reason_code: v.reason_code,
            actor_type: v.actor_type,
            changed_at: ts(v.at)?,
        })
    }
}

/// Detail permintaan untuk Petugas PDP. Pembukaannya tercatat di audit trail (E-05).
#[derive(Serialize, ToSchema)]
pub(super) struct DsrStaffDetailDto {
    #[serde(flatten)]
    pub(super) summary: DsrStaffSummaryDto,
    /// Waktu pemohon mengautentikasi ulang dengan password saat mengajukan (verifikasi identitas, US-1602 AC1).
    #[schema(format = DateTime)]
    pub(super) reauthenticated_at: String,
    /// `true` = subjek adalah pemilik akun; `false` = anggota keluarganya; `null` bila data penerima layanan sudah
    /// terhapus.
    #[schema(required)]
    pub(super) subject_is_account_owner: Option<bool>,
    /// Keterangan pemohon; `null` bila tidak diisi atau datanya sudah dimusnahkan sesuai retensi.
    #[schema(required)]
    pub(super) detail: Option<String>,
    /// Riwayat status, urut dari yang pertama.
    pub(super) stages: Vec<DsrStaffStageDto>,
    /// Tanggapan tertulis; `null` selama belum diputuskan.
    #[schema(required)]
    pub(super) response: Option<DsrResponseDto>,
    /// `true` bila tanggapan melampirkan berkas bukti pengerjaan (US-1603 AC7); buka lewat
    /// `POST /backoffice/v1/data-subject-requests/{request_id}/evidence-download-url`.
    pub(super) evidence_attached: bool,
    /// Status pemrosesan akun pasien pemohon saat ini (US-1603 AC6: `restricted` = "Pemrosesan dibatasi"); `null` bila
    /// data pasien sudah terhapus.
    #[schema(required)]
    pub(super) processing_status: Option<ProcessingStatusDto>,
}

impl fmt::Debug for DsrStaffDetailDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrStaffDetailDto")
            .field("summary", &self.summary)
            .field("stages", &self.stages)
            .field("response", &self.response)
            .field("evidence_attached", &self.evidence_attached)
            .field("processing_status", &self.processing_status)
            .finish_non_exhaustive()
    }
}

impl DsrStaffDetailDto {
    pub(super) fn from_view(v: StaffView) -> Result<Self, DtoError> {
        Ok(Self {
            summary: DsrStaffSummaryDto::from_view(v.summary)?,
            reauthenticated_at: ts(v.reauthenticated_at)?,
            subject_is_account_owner: v.subject_is_account_owner,
            detail: v.detail,
            stages: v
                .stages
                .into_iter()
                .map(DsrStaffStageDto::from_view)
                .collect::<Result<Vec<_>, _>>()?,
            response: v.response.map(DsrResponseDto::from_view).transpose()?,
            evidence_attached: v.evidence_attached,
            processing_status: v.processing_status.map(Into::into),
        })
    }
}

/// Status setelah tindakan Petugas PDP.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrStatusChangedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) request_id: String,
    pub(super) status: DsrStatusDto,
    #[schema(format = DateTime)]
    pub(super) changed_at: String,
}

impl DsrStatusChangedDto {
    pub(super) fn from_view(v: StatusChanged) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: v.id.hyphenated().to_string(),
            status: v.status.into(),
            changed_at: ts(v.changed_at)?,
        })
    }
}

/// Pencabutan "Pemrosesan dibatasi" oleh Petugas PDP (US-1603 AC6).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DsrRestrictionLiftRequest {
    /// Alasan pencabutan: atas permintaan pasien, atau keberatan sudah diputuskan (hanya untuk permintaan keberatan).
    pub(super) reason: RestrictionLiftReason,
}

/// Hasil pencabutan pembatasan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct DsrRestrictionLiftedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) request_id: String,
    /// Status pemrosesan akun sesudah pencabutan: `normal`, atau `consent_withdrawn` bila persetujuan utama pasien
    /// sedang ditarik.
    pub(super) processing_status: ProcessingStatusDto,
    #[schema(format = DateTime)]
    pub(super) changed_at: String,
}

impl DsrRestrictionLiftedDto {
    pub(super) fn from_view(v: RestrictionLifted) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: v.request_id.hyphenated().to_string(),
            processing_status: v.processing_status.into(),
            changed_at: ts(v.changed_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pencabutan pembatasan pemrosesan.
    DsrRestrictionLiftedEnvelope {
        data: DsrRestrictionLiftedDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons antrean permintaan hak subjek data.
    DsrStaffListEnvelope {
        page: DsrStaffSummaryDto,
        DsrStaffListData
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons angka antrean permintaan hak subjek data.
    DsrQueueCountsEnvelope {
        data: DsrQueueCountsDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail permintaan hak subjek data untuk Petugas PDP.
    DsrStaffDetailEnvelope {
        data: DsrStaffDetailDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons perubahan status permintaan hak subjek data.
    DsrStatusChangedEnvelope {
        data: DsrStatusChangedDto
    }
);

/// Permintaan slot unggah berkas bukti pengerjaan (US-1603 AC7).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DsrEvidenceSlotRequest {
    /// Jenis yang dinyatakan: `image/jpeg`, `image/png`, atau `application/pdf` (isi tetap diperiksa saat keputusan
    /// dikirim; ekstensi dan header tidak dipercaya).
    #[schema(example = "application/pdf")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte): maksimal 5.242.880 untuk foto dan 10.485.760 untuk PDF (NFR-SEC-08).
    #[schema(example = 204800, minimum = 1, maximum = 10485760)]
    pub(super) size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian dari tanda tangan URL unggah (rahasia berumur
/// pendek, tanpa `Debug`, KEPUTUSAN-122).
#[derive(Serialize, ToSchema)]
pub(super) struct DsrEvidenceNameValueDto {
    pub(super) name: String,
    pub(super) value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrEvidenceUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah bukti yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek: `Debug` manual
/// menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct DsrEvidenceUploadSlotDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    pub(super) method: DsrEvidenceUploadMethodDto,
    pub(super) url: String,
    /// Field formulir (POST); kosong untuk PUT.
    pub(super) fields: Vec<DsrEvidenceNameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    pub(super) headers: Vec<DsrEvidenceNameValueDto>,
}

impl fmt::Debug for DsrEvidenceUploadSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrEvidenceUploadSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("method", &self.method)
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<DsrEvidenceNameValueDto> {
    v.into_iter()
        .map(|(name, value)| DsrEvidenceNameValueDto { name, value })
        .collect()
}

impl DsrEvidenceUploadSlotDto {
    pub(super) fn from_ticket(t: UploadTicket) -> Result<Self, DtoError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => (
                DsrEvidenceUploadMethodDto::Post,
                url,
                pairs(fields),
                Vec::new(),
            ),
            UploadInstruction::Put { url, headers } => (
                DsrEvidenceUploadMethodDto::Put,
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

/// URL unduh berkas bukti berumur pendek (ADR-018 butir 3). URL rahasia: `Debug` menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct DsrEvidenceUrlDto {
    pub(super) url: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    #[schema(example = "application/pdf")]
    pub(super) mime_type: String,
    #[schema(example = 204_800)]
    pub(super) size_bytes: i32,
}

impl fmt::Debug for DsrEvidenceUrlDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrEvidenceUrlDto")
            .field("url", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl DsrEvidenceUrlDto {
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
    /// Bentuk dokumentasi respons slot unggah bukti pengerjaan.
    DsrEvidenceUploadSlotEnvelope {
        data: DsrEvidenceUploadSlotDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons URL unduh bukti pengerjaan.
    DsrEvidenceUrlEnvelope {
        data: DsrEvidenceUrlDto
    }
);
