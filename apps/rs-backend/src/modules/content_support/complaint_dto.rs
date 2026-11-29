//! DTO endpoint tiket keluhan (`/patient/v1/complaints`, US-1103; `/backoffice/v1/complaints`, US-1104).
//! Field JSON snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601 dengan offset (ADR-017 butir 1);
//! permintaan menolak field yang tidak dikenal. DTO yang memuat teks pesan memakai `Debug` manual tanpa isi
//! (teks dapat memuat data kesehatan, ADR-005).

use super::complaint_domain::{Category, TicketStatus};
use super::complaint_service::{
    ForwardView, HistoryView, MessageView, PatientTicketView, ReplyAccepted, StaffTicketView,
    TicketCreated, TicketSummary,
};
use crate::openapi::MetaSchema;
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

/// Envelope sukses untuk dokumentasi OpenAPI (isi sebenarnya dibangun `envelope::Success`).
macro_rules! envelope {
    ($(#[$m:meta])* $name:ident, $data:ty, $code:literal, $desc:literal) => {
        $(#[$m])*
        #[derive(ToSchema)]
        #[allow(dead_code)] // hanya untuk pembangkitan skema
        pub(super) struct $name {
            #[schema(example = $code)]
            response_code: String,
            #[schema(example = $desc)]
            response_description: String,
            data: $data,
            #[schema(nullable = false)]
            correlation_id: Option<String>,
        }
    };
}

/// Envelope daftar dengan `meta` cursor.
macro_rules! list_envelope {
    ($(#[$m:meta])* $name:ident, $item:ty) => {
        $(#[$m])*
        #[derive(ToSchema)]
        #[allow(dead_code)] // hanya untuk pembangkitan skema
        pub(super) struct $name {
            #[schema(example = "2000000")]
            response_code: String,
            #[schema(example = "Berhasil")]
            response_description: String,
            data: Vec<$item>,
            meta: MetaSchema,
            #[schema(nullable = false)]
            correlation_id: Option<String>,
        }
    };
}

/// Halaman daftar.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PageParams {
    /// Cursor dari `meta.next_cursor` halaman sebelumnya (UUID).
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
    /// Cursor dari `meta.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

// ----- permintaan -----

/// Pengajuan tiket (US-1103 AC1). Pesanan terkait dan lampiran foto belum didukung (AC bertahap).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateComplaintRequest {
    /// Kategori: layanan, pembayaran, akun, atau lainnya.
    pub(super) category: Category,
    /// Deskripsi keluhan (1-2000 karakter). Dapat memuat data kesehatan; tidak pernah diteruskan ke rekanan.
    #[schema(max_length = 2000, example = "Pembayaran saya terpotong dua kali.")]
    pub(super) body: String,
}

impl fmt::Debug for CreateComplaintRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CreateComplaintRequest")
            .field("category", &self.category)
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
}

impl TicketCreatedDto {
    pub(super) fn from_view(v: TicketCreated) -> Result<Self, DtoError> {
        Ok(Self {
            ticket_id: v.id.hyphenated().to_string(),
            ticket_number: v.ticket_number,
            status: v.status.into(),
            created_at: ts(v.created_at)?,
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
}

impl ReplyDto {
    pub(super) fn from_view(v: ReplyAccepted) -> Self {
        Self {
            message_id: v.message_id.hyphenated().to_string(),
            ticket_status: v.status.into(),
            reopened: v.reopened,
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

envelope!(
    /// Bentuk dokumentasi respons pembuatan tiket.
    TicketCreatedEnvelope,
    TicketCreatedDto,
    "2010000",
    "Berhasil dibuat"
);
envelope!(
    /// Bentuk dokumentasi respons detail tiket pasien.
    PatientTicketEnvelope,
    PatientTicketDto,
    "2000000",
    "Berhasil"
);
envelope!(
    /// Bentuk dokumentasi respons balasan pasien.
    ReplyEnvelope,
    ReplyDto,
    "2010000",
    "Berhasil dibuat"
);
envelope!(
    /// Bentuk dokumentasi respons detail tiket untuk Layanan Pelanggan.
    StaffTicketEnvelope,
    StaffTicketDto,
    "2000000",
    "Berhasil"
);
envelope!(
    /// Bentuk dokumentasi respons perubahan status.
    StatusChangedEnvelope,
    StatusChangedDto,
    "2000000",
    "Berhasil"
);
envelope!(
    /// Bentuk dokumentasi respons pencatatan pesan staf.
    MessageCreatedEnvelope,
    MessageCreatedDto,
    "2010000",
    "Berhasil dibuat"
);
list_envelope!(
    /// Bentuk dokumentasi respons daftar ringkasan tiket.
    TicketListEnvelope,
    TicketSummaryDto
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
            created_at: "t".into(),
        };
        assert!(!format!("{dto:?}").contains("RAHASIA"));
        let req = BodyRequest {
            body: "RAHASIA-KESEHATAN".into(),
        };
        assert!(!format!("{req:?}").contains("RAHASIA"));
    }
}
