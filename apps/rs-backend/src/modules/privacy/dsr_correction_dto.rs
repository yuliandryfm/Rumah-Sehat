//! DTO perbaikan data subjek oleh Petugas PDP (`/backoffice/v1/data-subject-requests/{request_id}/subject-profile`,
//! US-1603 AC5). Field JSON snake_case bahasa Inggris (coding-standards §2.5); tanggal `YYYY-MM-DD`, waktu ISO 8601
//! dengan offset (ADR-017 butir 1); permintaan menolak field yang tidak dikenal. Nama dan tanggal lahir adalah data
//! pribadi: `Debug` manual tanpa isi (ADR-005).

use super::dsr_correction_service::{CorrectInput, CorrectionView, SubjectProfileView};
use super::dsr_dto::{DtoError, ts};
use crate::modules::profile::api::CorrectionSubject;
use crate::openapi::envelope_schema;
use foundation::Uuid;
use serde::{Deserialize, Serialize};
use std::fmt;
use utoipa::ToSchema;

/// Jenis kelamin subjek.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrSubjectSexDto {
    /// Laki-laki.
    Male,
    /// Perempuan.
    Female,
}

impl DsrSubjectSexDto {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Male => "male",
            Self::Female => "female",
        }
    }

    fn parse(code: &str) -> Option<Self> {
        match code {
            "male" => Some(Self::Male),
            "female" => Some(Self::Female),
            _ => None,
        }
    }
}

/// Status identitas subjek (AB-05).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrSubjectIdentityStatusDto {
    /// Belum diunggah.
    NotUploaded,
    /// Menunggu verifikasi.
    Pending,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl DsrSubjectIdentityStatusDto {
    fn parse(code: &str) -> Option<Self> {
        match code {
            "not_uploaded" => Some(Self::NotUploaded),
            "pending" => Some(Self::Pending),
            "approved" => Some(Self::Approved),
            "rejected" => Some(Self::Rejected),
            _ => None,
        }
    }
}

/// Field data diri yang dapat diperbaiki.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum DsrCorrectableFieldDto {
    /// Nama lengkap.
    FullName,
    /// Tanggal lahir.
    BirthDate,
    /// Jenis kelamin.
    Sex,
}

impl DsrCorrectableFieldDto {
    fn parse(name: &str) -> Option<Self> {
        match name {
            "full_name" => Some(Self::FullName),
            "birth_date" => Some(Self::BirthDate),
            "sex" => Some(Self::Sex),
            _ => None,
        }
    }
}

/// Data diri subjek permintaan perbaikan (US-1603 AC5).
#[derive(Serialize, ToSchema)]
pub(super) struct DsrSubjectProfileDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) request_id: String,
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) care_recipient_id: String,
    /// Subjek adalah pemilik akun (`true`) atau anggota keluarganya (`false`).
    pub(super) is_account_owner: bool,
    #[schema(example = "Sari Sintetis")]
    pub(super) full_name: String,
    #[schema(example = "1990-01-31", format = Date)]
    pub(super) birth_date: String,
    pub(super) sex: DsrSubjectSexDto,
    /// Status identitas sekarang. Perbaikan nama atau tanggal lahir saat `approved` mengubahnya ke `pending`.
    pub(super) identity_status: DsrSubjectIdentityStatusDto,
}

impl fmt::Debug for DsrSubjectProfileDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrSubjectProfileDto")
            .field("identity_status", &self.identity_status)
            .finish_non_exhaustive()
    }
}

fn date(d: time::Date) -> Result<String, DtoError> {
    d.format(time::macros::format_description!("[year]-[month]-[day]"))
        .map_err(|_| DtoError)
}

impl DsrSubjectProfileDto {
    fn build(request_id: Uuid, s: CorrectionSubject) -> Result<Self, DtoError> {
        Ok(Self {
            request_id: request_id.hyphenated().to_string(),
            care_recipient_id: s.care_recipient_id.hyphenated().to_string(),
            is_account_owner: s.is_account_owner,
            birth_date: date(s.birth_date)?,
            sex: DsrSubjectSexDto::parse(&s.sex).ok_or(DtoError)?,
            identity_status: DsrSubjectIdentityStatusDto::parse(s.identity_status)
                .ok_or(DtoError)?,
            full_name: s.full_name,
        })
    }

    pub(super) fn from_view(v: SubjectProfileView) -> Result<Self, DtoError> {
        Self::build(v.request_id, v.subject)
    }
}

/// Perbaikan data diri subjek (US-1603 AC5): penggantian penuh nama, tanggal lahir, dan jenis kelamin. Aturan isian sama
/// dengan perubahan oleh pasien (pemilik akun: usia minimum; anggota keluarga: tanpa perpindahan kelompok usia).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DsrCorrectionRequest {
    /// 1-100 karakter setelah dipangkas; huruf, spasi, titik, koma, apostrof, tanda hubung.
    #[schema(example = "Sari Sintetis")]
    pub(super) full_name: String,
    /// Tanggal sah `TTTT-BB-HH`.
    #[schema(example = "1990-01-31", format = Date)]
    pub(super) birth_date: String,
    pub(super) sex: DsrSubjectSexDto,
}

impl fmt::Debug for DsrCorrectionRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrCorrectionRequest")
            .finish_non_exhaustive()
    }
}

impl DsrCorrectionRequest {
    pub(super) fn into_input(self) -> CorrectInput {
        CorrectInput {
            full_name: self.full_name,
            birth_date: self.birth_date,
            sex: self.sex.as_str(),
        }
    }
}

/// Hasil perbaikan data diri subjek.
#[derive(Serialize, ToSchema)]
pub(super) struct DsrCorrectionDto {
    /// Data diri sesudah perbaikan.
    pub(super) subject: DsrSubjectProfileDto,
    /// Field yang berubah; kosong = isian sama dengan data tersimpan (tanpa perubahan dan tanpa catatan audit).
    pub(super) changed_fields: Vec<DsrCorrectableFieldDto>,
    /// `true` bila status identitas kembali "Menunggu verifikasi" karena nama atau tanggal lahir yang sudah
    /// disetujui berubah (US-105 AC3).
    pub(super) reverification_requested: bool,
    #[schema(format = DateTime)]
    pub(super) corrected_at: String,
}

impl fmt::Debug for DsrCorrectionDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DsrCorrectionDto")
            .field("changed_fields", &self.changed_fields)
            .field("reverification_requested", &self.reverification_requested)
            .finish_non_exhaustive()
    }
}

impl DsrCorrectionDto {
    pub(super) fn from_view(v: CorrectionView) -> Result<Self, DtoError> {
        Ok(Self {
            subject: DsrSubjectProfileDto::build(v.request_id, v.subject)?,
            changed_fields: v
                .changed_fields
                .iter()
                .map(|f| DsrCorrectableFieldDto::parse(f).ok_or(DtoError))
                .collect::<Result<_, _>>()?,
            reverification_requested: v.reverification_requested,
            corrected_at: ts(v.corrected_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons data diri subjek permintaan perbaikan.
    DsrSubjectProfileEnvelope {
        data: DsrSubjectProfileDto
    }
);
envelope_schema!(
    /// Bentuk dokumentasi respons perbaikan data diri subjek.
    DsrCorrectionEnvelope {
        data: DsrCorrectionDto
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_never_prints_personal_data() {
        let req: DsrCorrectionRequest = serde_json::from_value(serde_json::json!({
            "full_name": "Nama Rahasia", "birth_date": "1990-01-01", "sex": "male"
        }))
        .unwrap();
        let first = format!("{req:?}");
        let out = format!("{first} {:?}", req.into_input());
        assert!(!out.contains("Rahasia") && !out.contains("1990"), "{out}");
    }

    #[test]
    fn unknown_fields_and_sex_values_are_refused() {
        for body in [
            serde_json::json!({ "full_name": "A", "birth_date": "1990-01-01", "sex": "male", "nik": "1" }),
            serde_json::json!({ "full_name": "A", "birth_date": "1990-01-01", "sex": "other" }),
        ] {
            assert!(serde_json::from_value::<DsrCorrectionRequest>(body).is_err());
        }
    }
}
