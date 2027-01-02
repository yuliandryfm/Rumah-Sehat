//! DTO persetujuan berbagi ringkasan hasil (US-1913).

use super::service::{Decision, IdentityStatus, ShareConsentView};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

/// Keputusan peserta.
#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ResultSharingDecisionDto {
    /// Memberi persetujuan: ringkasan hasil boleh dibagikan ke perusahaan.
    Granted,
    /// Menarik persetujuan: berlaku ke depan.
    Withdrawn,
}

impl From<ResultSharingDecisionDto> for Decision {
    fn from(d: ResultSharingDecisionDto) -> Self {
        match d {
            ResultSharingDecisionDto::Granted => Self::Granted,
            ResultSharingDecisionDto::Withdrawn => Self::Withdrawn,
        }
    }
}

impl From<Decision> for ResultSharingDecisionDto {
    fn from(d: Decision) -> Self {
        match d {
            Decision::Granted => Self::Granted,
            Decision::Withdrawn => Self::Withdrawn,
        }
    }
}

/// Status identitas akun untuk persetujuan berbagi (TD-2872, KEPUTUSAN-4003). Tidak membedakan identitas yang belum
/// terverifikasi dari yang tidak cocok dengan data peserta.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ResultSharingIdentityStatusDto {
    /// Identitas siap: persetujuan dapat diberikan.
    Ready,
    /// Verifikasi identitas diperlukan sebelum persetujuan dapat diberikan atau berlaku; arahkan ke verifikasi
    /// identitas (US-106). Bila identitas sudah "Disetujui", hubungi Layanan Pelanggan.
    IdentityVerificationRequired,
}

impl From<IdentityStatus> for ResultSharingIdentityStatusDto {
    fn from(s: IdentityStatus) -> Self {
        match s {
            IdentityStatus::Ready => Self::Ready,
            IdentityStatus::VerificationRequired => Self::IdentityVerificationRequired,
        }
    }
}

/// Memberi atau menarik persetujuan berbagi ringkasan hasil (AC2). Kirim versi teks yang ditampilkan dari
/// `GET .../result-sharing-consent`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ResultSharingConsentRequest {
    /// `text.consent_text_version_id` yang ditampilkan kepada peserta.
    #[schema(
        example = "01a2008d-7400-7000-8000-000000000d01",
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) consent_text_version_id: String,
    pub(super) decision: ResultSharingDecisionDto,
}

/// Satu bagian teks persetujuan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ResultSharingTextSectionDto {
    /// Kode tetap bagian Pasal 21 ayat (1) UU PDP (`legal_basis`, `purpose`, `data_types`, `document_retention`,
    /// `collected_information`, `processing_period`, `subject_rights`).
    #[schema(example = "purpose")]
    code: String,
    #[schema(example = "(b) Tujuan pemrosesan")]
    title: String,
    /// Teks biasa (bukan HTML).
    body: String,
}

/// Teks persetujuan berbagi ringkasan yang berlaku.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ResultSharingTextDto {
    #[schema(example = "01a2008d-7400-7000-8000-000000000d01")]
    consent_text_version_id: String,
    #[schema(example = "0.1-draf")]
    version_label: String,
    /// Penanda teks draf yang belum final (`null` untuk teks final; teks final menunggu L-18).
    draft_notice: Option<String>,
    /// Tujuh bagian, urut (a)-(g); jenis ringkasan dan tujuan ada di bagian `data_types` dan `purpose`.
    sections: Vec<ResultSharingTextSectionDto>,
    #[schema(example = "Kontak Ruang Sehat")]
    contact_title: String,
    contact_body: String,
    /// Label kotak centang persetujuan. Kotak tidak tercentang otomatis (AC1).
    checkbox_label: String,
}

/// Keadaan persetujuan berbagi ringkasan hasil untuk satu layanan korporat peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ResultSharingConsentDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    corporate_order_id: String,
    /// Perusahaan penerima ringkasan (AC1).
    #[schema(example = "PT Contoh Sintetis")]
    company_name: String,
    /// `true` hanya bila keputusan terakhir memberi persetujuan DAN persetujuan itu berlaku saat ini (identitas akun
    /// siap dan akun ini satu-satunya akun tertaut peserta); bawaan `false` (AC1). Persetujuan tersimpan yang belum
    /// berlaku tetap tampil di `decision` dengan `sharing: false`.
    sharing: bool,
    /// Status identitas akun untuk persetujuan ini (TD-2872).
    identity_status: ResultSharingIdentityStatusDto,
    /// Keputusan terakhir; `null` = belum pernah memutuskan.
    #[schema(required)]
    decision: Option<ResultSharingDecisionDto>,
    /// Waktu keputusan terakhir.
    #[schema(format = DateTime, required)]
    decided_at: Option<String>,
    /// Versi teks yang menjadi dasar keputusan terakhir (dapat berbeda dari `text` bila versi baru sudah terbit).
    #[schema(required)]
    decided_text_version_id: Option<String>,
    text: ResultSharingTextDto,
}

impl ResultSharingConsentDto {
    pub(super) fn from_view(v: ShareConsentView) -> Result<Self, CorporateError> {
        let sharing = v.sharing();
        let identity_status = v.identity_status.into();
        let (decision, decided_at, decided_text_version_id) = match v.last {
            Some(d) => (
                Some(d.decision.into()),
                Some(
                    d.at.format(&Rfc3339)
                        .map_err(|_| CorporateError::Internal("share_consent_time"))?,
                ),
                Some(d.text_version_id.hyphenated().to_string()),
            ),
            None => (None, None, None),
        };
        let t = v.text;
        let checkbox_label = t
            .items
            .iter()
            .find(|i| i.is_required)
            .map(|i| i.label.clone())
            .ok_or(CorporateError::Internal("share_consent_item"))?;
        Ok(Self {
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            company_name: v.company_name,
            sharing,
            identity_status,
            decision,
            decided_at,
            decided_text_version_id,
            text: ResultSharingTextDto {
                consent_text_version_id: t.version_id.hyphenated().to_string(),
                version_label: t.version_label,
                draft_notice: t.content.draft_notice,
                sections: t
                    .content
                    .sections
                    .into_iter()
                    .map(|s| ResultSharingTextSectionDto {
                        code: s.code,
                        title: s.title,
                        body: s.body,
                    })
                    .collect(),
                contact_title: t.content.contact.title,
                contact_body: t.content.contact.body,
                checkbox_label,
            },
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons persetujuan berbagi ringkasan hasil (ADR-034 butir 1).
    ResultSharingConsentEnvelope {
        data: ResultSharingConsentDto
    }
);
