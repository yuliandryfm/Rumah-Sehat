//! DTO undangan peserta (US-1908): status untuk HR (`openapi/korporat.json`) dan jawaban peserta
//! (`openapi/pasien.json`). Respons HR tanpa data akun pasien (AC8); token hanya di badan permintaan peserta.

use super::domain::HrInvitationStatus;
use super::patient::PreviewView;
use super::service::HrInvitationView;
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

/// Status undangan peserta untuk HR (US-1908 AC6-AC8).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateInvitationStatusDto {
    /// Belum dikirim (pesanan belum memenuhi syarat pengiriman, atau sedang disiapkan).
    NotSent,
    /// Peserta tanpa email: undangan email tidak dapat dikirim.
    NoEmail,
    /// Menunggu dikirim.
    Queued,
    /// Terkirim.
    Sent,
    /// Kedaluwarsa tanpa jawaban.
    Expired,
    /// Gagal kirim.
    SendFailed,
    /// Diterima peserta.
    Accepted,
    /// Ditolak peserta.
    Declined,
    /// Dibatalkan karena pesanan tidak lagi memenuhi syarat.
    Cancelled,
}

impl From<HrInvitationStatus> for CorporateInvitationStatusDto {
    fn from(s: HrInvitationStatus) -> Self {
        match s {
            HrInvitationStatus::NotSent => Self::NotSent,
            HrInvitationStatus::NoEmail => Self::NoEmail,
            HrInvitationStatus::Queued => Self::Queued,
            HrInvitationStatus::Sent => Self::Sent,
            HrInvitationStatus::Expired => Self::Expired,
            HrInvitationStatus::SendFailed => Self::SendFailed,
            HrInvitationStatus::Accepted => Self::Accepted,
            HrInvitationStatus::Declined => Self::Declined,
            HrInvitationStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Undangan satu peserta pesanan untuk HR. Tanpa akun pasien, email akun, atau penerima layanan (AC8).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub(in crate::modules::corporate) struct CorporateInvitationDto {
    status: CorporateInvitationStatusDto,
    /// Waktu undangan terbaru dibuat (RFC 3339); `null` bila belum ada undangan.
    #[schema(example = "2026-12-09T03:00:00Z")]
    invited_at: Option<String>,
    /// Batas berlaku undangan terbaru (RFC 3339).
    #[schema(example = "2026-12-12T03:00:00Z")]
    expires_at: Option<String>,
    /// Kirim ulang dapat diminta (batas laju diperiksa saat diminta).
    resend_available: bool,
}

impl CorporateInvitationDto {
    pub(in crate::modules::corporate) fn from_view(
        v: HrInvitationView,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            status: v.status.into(),
            invited_at: v.invited_at.map(ts).transpose()?,
            expires_at: v.expires_at.map(ts).transpose()?,
            resend_available: v.resend_available,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons kirim ulang undangan.
    CorporateInvitationEnvelope {
        data: CorporateInvitationDto
    }
);

/// Token undangan dari tautan email (fragmen `#t=`), dikirim aplikasi pasien sesudah login.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateInvitationTokenRequest {
    /// Token undangan dari fragmen tautan email (base64url, 43 karakter). Tidak pernah dicatat.
    #[schema(min_length = 43, max_length = 43, pattern = "^[A-Za-z0-9_-]{43}$")]
    pub(super) token: String,
}

impl std::fmt::Debug for CorporateInvitationTokenRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CorporateInvitationTokenRequest(..)")
    }
}

/// Pratinjau undangan yang sah untuk peserta (AC2).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvitationPreviewDto {
    /// Nama perusahaan pengundang.
    #[schema(example = "PT Sehat Sentosa")]
    company_name: String,
    /// Nama layanan yang dipesan perusahaan.
    #[schema(example = "MCU Karyawan Dasar")]
    service_name: Option<String>,
    /// Batas berlaku undangan (RFC 3339).
    #[schema(example = "2026-12-12T03:00:00Z")]
    expires_at: String,
}

impl CorporateInvitationPreviewDto {
    pub(super) fn from_view(v: PreviewView) -> Result<Self, CorporateError> {
        Ok(Self {
            company_name: v.company_name,
            service_name: v.service_name,
            expires_at: ts(v.expires_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pratinjau undangan.
    CorporateInvitationPreviewEnvelope {
        data: CorporateInvitationPreviewDto
    }
);

/// Hasil jawaban peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvitationAnswerDto {
    /// `accepted` atau `declined`.
    #[schema(example = "accepted")]
    decision: &'static str,
}

impl CorporateInvitationAnswerDto {
    pub(super) fn new(decision: &'static str) -> Self {
        Self { decision }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons jawaban undangan.
    CorporateInvitationAnswerEnvelope {
        data: CorporateInvitationAnswerDto
    }
);
