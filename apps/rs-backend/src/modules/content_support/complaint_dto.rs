//! DTO endpoint tiket keluhan (`/patient/v1/complaints`, US-1103; `/backoffice/v1/complaints`, US-1104).
//! Field JSON snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1);
//! permintaan menolak field yang tidak dikenal. DTO yang memuat teks pesan memakai `Debug` manual tanpa isi
//! (teks dapat memuat data kesehatan, ADR-005).

use super::complaint_domain::{Category, TicketStatus};
use super::complaint_service::{
    ForwardView, HistoryView, MessageView, PatientTicketView, ReplyAccepted, StaffTicketView,
    TicketCreated, TicketSummary,
};
use crate::modules::ordering::api::PatientOrderRef;
use crate::modules::platform::api::{DownloadTicket, UploadInstruction, UploadTicket};
use crate::openapi::envelope_schema;
use foundation::Uuid;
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

fn ids(v: Vec<Uuid>) -> Vec<String> {
    v.into_iter()
        .map(|id| id.hyphenated().to_string())
        .collect()
}

/// Status tiket di kontrak: Baru, Diproses, Menunggu pasien, Selesai (US-1104 AC1).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum TicketStatusDto {
    /// Baru.
    New,
    /// Diproses.
    InProgress,
    /// Menunggu pasien.
    AwaitingPatient,
    /// Selesai.
    Closed,
}

impl From<TicketStatus> for TicketStatusDto {
    fn from(s: TicketStatus) -> Self {
        match s {
            TicketStatus::New => Self::New,
            TicketStatus::InProgress => Self::InProgress,
            TicketStatus::AwaitingPatient => Self::AwaitingPatient,
            TicketStatus::Closed => Self::Closed,
        }
    }
}

impl From<TicketStatusDto> for TicketStatus {
    fn from(s: TicketStatusDto) -> Self {
        match s {
            TicketStatusDto::New => Self::New,
            TicketStatusDto::InProgress => Self::InProgress,
            TicketStatusDto::AwaitingPatient => Self::AwaitingPatient,
            TicketStatusDto::Closed => Self::Closed,
        }
    }
}

/// Halaman daftar.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PageParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Halaman antrean Layanan Pelanggan dengan filter status.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct QueueParams {
    /// Filter status; tanpa filter = semua tiket yang belum Selesai.
    pub(super) status: Option<TicketStatusDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque; berisi nilai baris terakhir halaman itu).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

// ----- permintaan -----

/// Pengajuan tiket (US-1103 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateComplaintRequest {
    /// Kategori: layanan, pembayaran, akun, atau lainnya.
    pub(super) category: Category,
    /// Deskripsi keluhan (1-2000 karakter). Dapat memuat data kesehatan; tidak pernah diteruskan ke rekanan.
    #[schema(max_length = 2000, example = "Pembayaran saya terpotong dua kali.")]
    pub(super) body: String,
    /// Pesanan terkait (opsional, UUID): pesanan milik akun pemanggil dari riwayat pesanan. Pesanan yang tidak ada atau
    /// milik akun lain = `404`.
    #[serde(default)]
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) patient_order_id: Option<String>,
    /// Lampiran foto opsional: ID slot dari `POST /patient/v1/complaint-photo-upload-slots` yang berkasnya sudah
    /// diunggah (paling banyak 3, tanpa duplikat).
    #[serde(default)]
    #[schema(max_items = 3)]
    pub(super) photo_upload_slot_ids: Vec<String>,
}

impl fmt::Debug for CreateComplaintRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateComplaintRequest")
            .field("category", &self.category)
            .field("patient_order_id", &self.patient_order_id)
            .finish_non_exhaustive()
    }
}

/// Teks balasan (pasien, Layanan Pelanggan, atau catatan tanggapan rekanan).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BodyRequest {
    /// Teks (1-2000 karakter).
    #[schema(max_length = 2000)]
    pub(super) body: String,
}

impl fmt::Debug for BodyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BodyRequest").finish_non_exhaustive()
    }
}

/// Balasan pasien (US-1103 AC2) dengan lampiran foto opsional (US-1103 AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ComplaintPatientReplyRequest {
    /// Teks (1-2000 karakter).
    #[schema(max_length = 2000)]
    pub(super) body: String,
    /// Lampiran foto opsional: ID slot dari `POST /patient/v1/complaint-photo-upload-slots` yang berkasnya sudah
    /// diunggah (paling banyak 3, tanpa duplikat).
    #[serde(default)]
    #[schema(max_items = 3)]
    pub(super) photo_upload_slot_ids: Vec<String>,
}

impl fmt::Debug for ComplaintPatientReplyRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComplaintPatientReplyRequest")
            .field("photos", &self.photo_upload_slot_ids.len())
            .finish_non_exhaustive()
    }
}

/// Permintaan slot unggah foto lampiran keluhan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ComplaintPhotoSlotRequest {
    /// Jenis yang dinyatakan: `image/jpeg` atau `image/png` (isi tetap diperiksa setelah unggah).
    #[schema(example = "image/jpeg")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte), maksimal 5.242.880 (KEPUTUSAN-08).
    #[schema(example = 204800, minimum = 1, maximum = 5242880)]
    pub(super) size_bytes: u64,
}

/// Pasangan nama-nilai (field formulir POST atau header PUT); bagian dari tanda tangan URL unggah (rahasia
/// berumur pendek, tanpa `Debug`).
#[derive(Serialize, ToSchema)]
pub(super) struct ComplaintPhotoNameValueDto {
    pub(super) name: String,
    pub(super) value: String,
}

/// Cara unggah langsung ke object storage.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ComplaintPhotoUploadMethodDto {
    /// `multipart/form-data` POST ke `url` dengan semua `fields`, berkas sebagai field `file` terakhir.
    Post,
    /// `PUT` ke `url` dengan `headers` persis.
    Put,
}

/// Slot unggah foto yang diterbitkan. `url`, `fields`, dan `headers` rahasia berumur pendek: `Debug` manual
/// menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct ComplaintPhotoSlotDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    pub(super) method: ComplaintPhotoUploadMethodDto,
    pub(super) url: String,
    /// Field formulir (POST); kosong untuk PUT.
    pub(super) fields: Vec<ComplaintPhotoNameValueDto>,
    /// Header wajib (PUT); kosong untuk POST.
    pub(super) headers: Vec<ComplaintPhotoNameValueDto>,
}

impl fmt::Debug for ComplaintPhotoSlotDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComplaintPhotoSlotDto")
            .field("upload_slot_id", &self.upload_slot_id)
            .field("expires_at", &self.expires_at)
            .field("url", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

fn pairs(v: Vec<(String, String)>) -> Vec<ComplaintPhotoNameValueDto> {
    v.into_iter()
        .map(|(name, value)| ComplaintPhotoNameValueDto { name, value })
        .collect()
}

impl ComplaintPhotoSlotDto {
    pub(super) fn from_ticket(t: UploadTicket) -> Result<Self, DtoError> {
        let (method, url, fields, headers) = match t.instruction {
            UploadInstruction::Post { url, fields } => (
                ComplaintPhotoUploadMethodDto::Post,
                url,
                pairs(fields),
                Vec::new(),
            ),
            UploadInstruction::Put { url, headers } => (
                ComplaintPhotoUploadMethodDto::Put,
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

/// URL unduh foto lampiran berumur pendek (ADR-018 butir 3). URL rahasia: `Debug` menyamarkannya.
#[derive(Serialize, ToSchema)]
pub(super) struct ComplaintPhotoUrlDto {
    pub(super) url: String,
    #[schema(format = DateTime)]
    pub(super) expires_at: String,
    #[schema(example = "image/jpeg")]
    pub(super) mime_type: String,
    #[schema(example = 204_800)]
    pub(super) size_bytes: i32,
}

impl fmt::Debug for ComplaintPhotoUrlDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ComplaintPhotoUrlDto")
            .field("url", &"[REDACTED]")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

impl ComplaintPhotoUrlDto {
    pub(super) fn from_ticket(t: DownloadTicket) -> Result<Self, DtoError> {
        Ok(Self {
            url: t.url,
            expires_at: ts(t.expires_at)?,
            mime_type: t.mime_type,
            size_bytes: t.size_bytes,
        })
    }
}

/// Perubahan status oleh Layanan Pelanggan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ChangeStatusRequest {
    /// Status tujuan: `in_progress`, `awaiting_patient`, atau `closed`.
    pub(super) to_status: TicketStatusDto,
}

/// Penerusan tiket ke rekanan (US-1104 AC2).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ForwardRequest {
    /// ID rekanan tujuan (UUID).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) partner_id: String,
    /// Catatan untuk rekanan, ditulis Layanan Pelanggan tanpa data klinis pasien (1-2000 karakter). Satu-satunya
    /// teks yang menyertai penerusan; pesan pasien tidak ikut.
    #[schema(max_length = 2000)]
    pub(super) partner_note: String,
}

impl fmt::Debug for ForwardRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ForwardRequest").finish_non_exhaustive()
    }
}

// ----- respons -----

/// Tiket yang baru dibuat (US-1103 AC1).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TicketCreatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) ticket_id: String,
    /// Nomor tiket yang dibacakan pasien: `TK-YYMMDD-XXXXXX`.
    #[schema(example = "TK-270301-2HQ8WN")]
    pub(super) ticket_number: String,
    /// Selalu `new`.
    pub(super) status: TicketStatusDto,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    /// ID lampiran foto pesan pertama (urut masukan; kosong bila tanpa foto).
    pub(super) photo_ids: Vec<String>,
}

impl TicketCreatedDto {
    pub(super) fn from_view(v: TicketCreated) -> Result<Self, DtoError> {
        Ok(Self {
            ticket_id: v.id.hyphenated().to_string(),
            ticket_number: v.ticket_number,
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            photo_ids: ids(v.photo_ids),
        })
    }
}

/// Ringkasan tiket (daftar pasien dan antrean). Tanpa teks pesan dan tanpa data pasien.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct TicketSummaryDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) ticket_id: String,
    #[schema(example = "TK-270301-2HQ8WN")]
    pub(super) ticket_number: String,
    pub(super) category: Category,
    pub(super) status: TicketStatusDto,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    /// Waktu masuk ke status terkini (untuk `closed`: waktu penutupan).
    #[schema(format = DateTime)]
    pub(super) status_changed_at: String,
}

impl TicketSummaryDto {
    pub(super) fn from_view(v: TicketSummary) -> Result<Self, DtoError> {
        Ok(Self {
            ticket_id: v.id.hyphenated().to_string(),
            ticket_number: v.ticket_number,
            category: v.category,
            status: v.status.into(),
            created_at: ts(v.created_at)?,
            status_changed_at: ts(v.status_since)?,
        })
    }
}

/// Pesanan terkait tiket (US-1103 AC1): hanya identitas pesanan, tanpa harga, jadwal, atau data penerima layanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RelatedOrderDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) order_id: String,
    /// Nomor pesanan yang dibaca manusia.
    #[schema(example = "RS-270301-2HQ8WN")]
    pub(super) order_number: String,
    /// Jenis pesanan: `consultation`, `clinic_registration`, `lab_registration`, `home_visit`, atau `product`.
    #[schema(example = "clinic_registration")]
    pub(super) order_kind: String,
}

impl RelatedOrderDto {
    fn from_ref(r: PatientOrderRef) -> Self {
        Self {
            order_id: r.order_id.hyphenated().to_string(),
            order_number: r.order_number,
            order_kind: r.order_kind,
        }
    }
}

/// Pengirim pesan menurut pasien.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientAuthorDto {
    /// Pasien sendiri.
    Patient,
    /// Layanan Pelanggan.
    Support,
}

/// Satu pesan di tiket menurut pasien.
#[derive(Serialize, ToSchema)]
pub(super) struct PatientMessageDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) message_id: String,
    pub(super) author: PatientAuthorDto,
    /// Teks pesan; `null` bila datanya sudah dimusnahkan sesuai retensi.
    pub(super) body: Option<String>,
    /// ID lampiran foto pesan ini; URL unduh lewat `POST .../photos/{photo_id}/download-url`.
    pub(super) photo_ids: Vec<String>,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

impl fmt::Debug for PatientMessageDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientMessageDto")
            .field("message_id", &self.message_id)
            .finish_non_exhaustive()
    }
}

impl PatientMessageDto {
    fn from_view(v: MessageView) -> Result<Self, DtoError> {
        let author = match v.author_type {
            "patient" => PatientAuthorDto::Patient,
            "rs_admin" => PatientAuthorDto::Support,
            // Catatan tanggapan rekanan tidak pernah dikirim ke pasien (query dan pemetaan ini sama-sama menolak).
            _ => return Err(DtoError),
        };
        Ok(Self {
            message_id: v.id.hyphenated().to_string(),
            author,
            body: v.body,
            photo_ids: ids(v.attachments),
            created_at: ts(v.created_at)?,
        })
    }
}

/// Detail tiket untuk pasien (US-1103 AC2).
#[derive(Serialize, ToSchema)]
pub(super) struct PatientTicketDto {
    #[serde(flatten)]
    pub(super) ticket: TicketSummaryDto,
    /// Pasien masih dapat membalas: tiket belum Selesai atau baru Selesai kurang dari 7 hari (US-1104 AC3).
    pub(super) can_reply: bool,
    /// Pesanan terkait yang dipilih saat mengajukan tiket; `null` bila tanpa pesanan terkait.
    #[schema(required)]
    pub(super) related_order: Option<RelatedOrderDto>,
    pub(super) messages: Vec<PatientMessageDto>,
}

impl fmt::Debug for PatientTicketDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PatientTicketDto")
            .field("ticket", &self.ticket)
            .finish_non_exhaustive()
    }
}

impl PatientTicketDto {
    pub(super) fn from_view(v: PatientTicketView) -> Result<Self, DtoError> {
        Ok(Self {
            ticket: TicketSummaryDto::from_view(v.summary)?,
            can_reply: v.can_reply,
            related_order: v.related_order.map(RelatedOrderDto::from_ref),
            messages: v
                .messages
                .into_iter()
                .map(PatientMessageDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Hasil balasan pasien.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ReplyDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) message_id: String,
    /// Status tiket sesudah balasan.
    pub(super) ticket_status: TicketStatusDto,
    /// Balasan membuka kembali tiket yang sudah Selesai (US-1104 AC3).
    pub(super) reopened: bool,
    /// ID lampiran foto balasan (urut masukan; kosong bila tanpa foto).
    pub(super) photo_ids: Vec<String>,
}

impl ReplyDto {
    pub(super) fn from_view(v: ReplyAccepted) -> Self {
        Self {
            message_id: v.message_id.hyphenated().to_string(),
            ticket_status: v.status.into(),
            reopened: v.reopened,
            photo_ids: ids(v.photo_ids),
        }
    }
}

/// Pengirim pesan menurut Layanan Pelanggan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum StaffAuthorDto {
    /// Pasien.
    Patient,
    /// Layanan Pelanggan (balasan ke pasien atau catatan untuk rekanan).
    RsAdmin,
    /// Tanggapan rekanan yang dicatat Layanan Pelanggan.
    PartnerResponseRecord,
}

/// Satu pesan di tiket menurut Layanan Pelanggan.
#[derive(Serialize, ToSchema)]
pub(super) struct StaffMessageDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) message_id: String,
    pub(super) author_type: StaffAuthorDto,
    /// Pesan ini terlihat admin rekanan di portal (US-1203). Pesan pasien tidak pernah `true`.
    pub(super) visible_to_partner: bool,
    /// Teks pesan; `null` bila datanya sudah dimusnahkan sesuai retensi.
    pub(super) body: Option<String>,
    /// ID lampiran foto pesan pasien; URL unduh lewat `POST .../photos/{photo_id}/download-url` (dicatat E-05).
    pub(super) photo_ids: Vec<String>,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

impl fmt::Debug for StaffMessageDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaffMessageDto")
            .field("message_id", &self.message_id)
            .finish_non_exhaustive()
    }
}

impl StaffMessageDto {
    fn from_view(v: MessageView) -> Result<Self, DtoError> {
        let author_type = match v.author_type {
            "patient" => StaffAuthorDto::Patient,
            "rs_admin" => StaffAuthorDto::RsAdmin,
            "partner_response_record" => StaffAuthorDto::PartnerResponseRecord,
            _ => return Err(DtoError),
        };
        Ok(Self {
            message_id: v.id.hyphenated().to_string(),
            author_type,
            visible_to_partner: v.visible_to_partner,
            body: v.body,
            photo_ids: ids(v.attachments),
            created_at: ts(v.created_at)?,
        })
    }
}

/// Satu penerusan ke rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ForwardDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) partner_id: String,
    #[schema(format = DateTime)]
    pub(super) forwarded_at: String,
}

impl ForwardDto {
    fn from_view(v: ForwardView) -> Result<Self, DtoError> {
        Ok(Self {
            partner_id: v.partner_id.hyphenated().to_string(),
            forwarded_at: ts(v.forwarded_at)?,
        })
    }
}

/// Satu baris riwayat status.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct HistoryDto {
    pub(super) version: i32,
    /// `null` pada pembuatan tiket.
    pub(super) from_status: Option<TicketStatusDto>,
    pub(super) to_status: TicketStatusDto,
    /// `patient` atau `rs_admin`.
    #[schema(example = "rs_admin")]
    pub(super) actor_type: String,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

impl HistoryDto {
    fn from_view(v: HistoryView) -> Result<Self, DtoError> {
        Ok(Self {
            version: v.version,
            from_status: v.from_status.map(Into::into),
            to_status: v.to_status.into(),
            actor_type: v.actor_type,
            created_at: ts(v.created_at)?,
        })
    }
}

/// Detail tiket untuk Layanan Pelanggan (US-1104).
#[derive(Serialize, ToSchema)]
pub(super) struct StaffTicketDto {
    #[serde(flatten)]
    pub(super) ticket: TicketSummaryDto,
    /// ID pasien pengaju (tanpa nama atau kontak).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) patient_id: String,
    /// Pesanan terkait yang dipilih pasien (US-1103 AC1); `null` bila tanpa pesanan terkait.
    #[schema(required)]
    pub(super) related_order: Option<RelatedOrderDto>,
    pub(super) messages: Vec<StaffMessageDto>,
    pub(super) forwards: Vec<ForwardDto>,
    pub(super) status_history: Vec<HistoryDto>,
}

impl fmt::Debug for StaffTicketDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StaffTicketDto")
            .field("ticket", &self.ticket)
            .finish_non_exhaustive()
    }
}

impl StaffTicketDto {
    pub(super) fn from_view(v: StaffTicketView) -> Result<Self, DtoError> {
        Ok(Self {
            ticket: TicketSummaryDto::from_view(v.summary)?,
            patient_id: v.patient_id.hyphenated().to_string(),
            related_order: v.related_order.map(RelatedOrderDto::from_ref),
            messages: v
                .messages
                .into_iter()
                .map(StaffMessageDto::from_view)
                .collect::<Result<_, _>>()?,
            forwards: v
                .forwards
                .into_iter()
                .map(ForwardDto::from_view)
                .collect::<Result<_, _>>()?,
            status_history: v
                .history
                .into_iter()
                .map(HistoryDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

/// Hasil perubahan status.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct StatusChangedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) ticket_id: String,
    pub(super) status: TicketStatusDto,
}

/// Pesan yang baru dicatat (balasan staf, catatan penerusan, atau catatan tanggapan rekanan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct MessageCreatedDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) message_id: String,
}

envelope_schema!(
    /// Bentuk dokumentasi respons pembuatan tiket.
    TicketCreatedEnvelope {
        data: TicketCreatedDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail tiket pasien.
    PatientTicketEnvelope {
        data: PatientTicketDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons balasan pasien.
    ReplyEnvelope {
        data: ReplyDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons detail tiket untuk Layanan Pelanggan.
    StaffTicketEnvelope {
        data: StaffTicketDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons perubahan status.
    StatusChangedEnvelope {
        data: StatusChangedDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons pencatatan pesan staf.
    MessageCreatedEnvelope {
        data: MessageCreatedDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons slot unggah foto keluhan.
    ComplaintPhotoSlotEnvelope {
        data: ComplaintPhotoSlotDto,
        created
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons URL unduh foto keluhan.
    ComplaintPhotoUrlEnvelope {
        data: ComplaintPhotoUrlDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons daftar ringkasan tiket.
    TicketListEnvelope {
        page: TicketSummaryDto,
        TicketListData
    }
);

#[cfg(test)]
mod tests {
    use super::super::complaint_domain::MAX_BODY_CHARS;
    use super::*;

    #[test]
    fn documented_limit_matches_domain_limit() {
        assert_eq!(MAX_BODY_CHARS, 2000);
    }

    // trace: KEPUTUSAN-53 (catatan rekanan tidak pernah sampai ke pasien)
    #[test]
    fn partner_response_record_is_never_mapped_for_the_patient() {
        let v = MessageView {
            id: foundation::new_id(),
            created_at: time::macros::datetime!(2027-01-10 03:00:00 UTC),
            author_type: "partner_response_record",
            visible_to_partner: true,
            body: Some("x".into()),
            attachments: vec![],
        };
        assert!(PatientMessageDto::from_view(v).is_err());
    }

    #[test]
    fn debug_of_message_dtos_omits_the_text() {
        let dto = StaffMessageDto {
            message_id: "id".into(),
            author_type: StaffAuthorDto::Patient,
            visible_to_partner: false,
            body: Some("RAHASIA-KESEHATAN".into()),
            photo_ids: vec![],
            created_at: "t".into(),
        };
        assert!(!format!("{dto:?}").contains("RAHASIA"));
        let req = BodyRequest {
            body: "RAHASIA-KESEHATAN".into(),
        };
        assert!(!format!("{req:?}").contains("RAHASIA"));
    }
}
