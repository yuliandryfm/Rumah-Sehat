//! DTO endpoint anggota keluarga (`/patient/v1`, US-108, US-109). Field JSON snake_case bahasa Inggris
//! (coding-standards §2.5); permintaan menolak field yang tidak dikenal. DTO berisi data pribadi memakai `Debug`
//! manual tanpa nilai (KEPUTUSAN-122, ADR-005). NIK tidak pernah ada di respons, hanya 4 digit terakhir.

use super::api::{
    FamilyMemberInput, FamilyMemberView, FamilyRequirementsView, HistoryRecipientView,
};
use super::dto::{DtoError, IdentityStatusDto};
use super::profile_dto::SexDto;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::format_description::well_known::{Iso8601, Rfc3339};
use utoipa::{IntoParams, ToSchema};

/// Kelompok usia anggota keluarga, ditentukan sistem dari tanggal lahir (US-108 AC6).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum FamilyAgeGroupDto {
    /// Dewasa: foto KTP dan pernyataan pemilik akun.
    Adult,
    /// Anak: foto Kartu Keluarga dan persetujuan orang tua/wali.
    Child,
}

impl FamilyAgeGroupDto {
    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "adult" => Ok(Self::Adult),
            "child" => Ok(Self::Child),
            _ => Err(DtoError),
        }
    }
}

/// Jenis dokumen identitas yang diminta (AB-03).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum FamilyDocumentTypeDto {
    /// Foto KTP.
    Ktp,
    /// Foto Kartu Keluarga.
    Kk,
}

impl FamilyDocumentTypeDto {
    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "ktp" => Ok(Self::Ktp),
            "kk" => Ok(Self::Kk),
            _ => Err(DtoError),
        }
    }
}

/// Hubungan dengan pemilik akun: Anak, Suami/Istri, Orang tua, Lainnya (daftar final KEPUTUSAN-2806).
#[derive(Debug, Clone, Copy, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum RelationshipDto {
    /// Anak.
    Child,
    /// Suami/istri.
    Spouse,
    /// Orang tua.
    Parent,
    /// Lainnya.
    Other,
}

impl RelationshipDto {
    fn as_str(self) -> &'static str {
        match self {
            Self::Child => "child",
            Self::Spouse => "spouse",
            Self::Parent => "parent",
            Self::Other => "other",
        }
    }

    fn parse(code: &str) -> Result<Self, DtoError> {
        match code {
            "child" => Ok(Self::Child),
            "spouse" => Ok(Self::Spouse),
            "parent" => Ok(Self::Parent),
            "other" => Ok(Self::Other),
            _ => Err(DtoError),
        }
    }
}

/// Saringan persyaratan tambah anggota keluarga.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct FamilyRequirementsParams {
    /// Tanggal lahir anggota keluarga `TTTT-BB-HH` (tidak di masa depan, tidak lebih dari 120 tahun lalu).
    #[param(example = "2018-05-20", format = Date)]
    pub(super) birth_date: String,
}

/// Satu bagian teks persetujuan anggota keluarga.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FamilyConsentSectionDto {
    /// Kode tetap bagian Pasal 21 ayat (1) UU PDP.
    #[schema(example = "purpose")]
    code: String,
    title: String,
    /// Isi bagian, teks biasa (bukan HTML).
    body: String,
}

/// Kontak Ruang Sehat.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FamilyConsentContactDto {
    title: String,
    body: String,
}

/// Butir persetujuan anggota keluarga: satu kotak centang yang tidak tercentang otomatis.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FamilyConsentItemDto {
    #[schema(example = "01a2008d-7400-7000-8000-000000000c02")]
    consent_item_id: String,
    #[schema(example = "guardian_consent")]
    item_code: String,
    label: String,
    /// Wajib dipilih untuk menambah anggota keluarga (US-108 AC3).
    is_required: bool,
    sort_order: i16,
}

/// Teks pernyataan dewasa (`family_adult_statement`) atau persetujuan orang tua/wali (`guardian_consent`) yang
/// berlaku (AB-04).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FamilyConsentTextDto {
    #[schema(example = "01a2008d-7400-7000-8000-000000000c01")]
    consent_text_version_id: String,
    #[schema(example = "guardian_consent")]
    consent_type: String,
    #[schema(example = "0.1-draf")]
    version_label: String,
    #[schema(format = DateTime)]
    effective_from: String,
    /// Penanda teks draf yang belum final (`null` untuk teks final).
    draft_notice: Option<String>,
    sections: Vec<FamilyConsentSectionDto>,
    contact: FamilyConsentContactDto,
    items: Vec<FamilyConsentItemDto>,
}

/// Persyaratan tambah anggota keluarga untuk satu tanggal lahir (US-108 AC6).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FamilyRequirementsDto {
    pub(super) age_group: FamilyAgeGroupDto,
    /// Dokumen yang diunggah lewat `POST /patient/v1/ktp-photos/upload-slots` (slot yang sama berlaku untuk foto
    /// Kartu Keluarga).
    pub(super) document_type: FamilyDocumentTypeDto,
    /// Teks yang ditampilkan; versi dan butir yang dipilih dikirim saat menambah.
    pub(super) consent: FamilyConsentTextDto,
}

impl FamilyRequirementsDto {
    pub(super) fn from_view(v: FamilyRequirementsView) -> Result<Self, DtoError> {
        let t = v.consent;
        Ok(Self {
            age_group: FamilyAgeGroupDto::parse(v.age_group)?,
            document_type: FamilyDocumentTypeDto::parse(v.document_type)?,
            consent: FamilyConsentTextDto {
                consent_text_version_id: t.version_id.hyphenated().to_string(),
                consent_type: t.consent_type,
                version_label: t.version_label,
                effective_from: t.effective_from.format(&Rfc3339)?,
                draft_notice: t.content.draft_notice,
                sections: t
                    .content
                    .sections
                    .into_iter()
                    .map(|s| FamilyConsentSectionDto {
                        code: s.code,
                        title: s.title,
                        body: s.body,
                    })
                    .collect(),
                contact: FamilyConsentContactDto {
                    title: t.content.contact.title,
                    body: t.content.contact.body,
                },
                items: t
                    .items
                    .into_iter()
                    .map(|i| FamilyConsentItemDto {
                        consent_item_id: i.id.hyphenated().to_string(),
                        item_code: i.item_code,
                        label: i.label,
                        is_required: i.is_required,
                        sort_order: i.sort_order,
                    })
                    .collect(),
            },
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons persyaratan anggota keluarga.
    FamilyRequirementsEnvelope {
        data: FamilyRequirementsDto
    }
);

/// Tambah anggota keluarga (US-108 AC1, AC2). `Debug` manual tanpa nilai (NIK dan data pribadi).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct AddFamilyMemberRequest {
    /// 1-100 karakter setelah dipangkas; huruf, spasi, titik, koma, apostrof, tanda hubung.
    #[schema(example = "Ani Santoso", max_length = 100)]
    pub(super) full_name: String,
    pub(super) relationship: RelationshipDto,
    /// Tanggal sah `TTTT-BB-HH`; menentukan alur dewasa atau anak (US-108 AC6).
    #[schema(example = "2018-05-20", format = Date)]
    pub(super) birth_date: String,
    pub(super) sex: SexDto,
    /// NIK anggota keluarga, tepat 16 digit angka. Tidak pernah dikembalikan di respons atau dicatat di log.
    #[schema(
        example = "9900000000000002",
        min_length = 16,
        max_length = 16,
        pattern = "^[0-9]{16}$"
    )]
    pub(super) nik: String,
    /// ID slot dari `POST /patient/v1/ktp-photos/upload-slots` yang berkasnya (foto KTP untuk dewasa, foto Kartu
    /// Keluarga untuk anak) sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
    /// `consent.consent_text_version_id` dari `GET /patient/v1/family-member-requirements`.
    #[schema(example = "01a2008d-7400-7000-8000-000000000c03")]
    pub(super) consent_text_version_id: String,
    /// Butir yang dipilih; semua butir wajib harus ada (US-108 AC3). Paling banyak 20.
    #[schema(max_items = 20)]
    pub(super) accepted_consent_item_ids: Vec<String>,
}

impl fmt::Debug for AddFamilyMemberRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AddFamilyMemberRequest")
            .field("nik", &"[REDACTED]")
            .field("upload_slot_id", &self.upload_slot_id)
            .finish_non_exhaustive()
    }
}

impl AddFamilyMemberRequest {
    pub(super) fn relationship(&self) -> &'static str {
        self.relationship.as_str()
    }
}

/// Ubah anggota keluarga (US-109 AC1). Penggantian penuh. NIK dan foto dokumen diganti lewat
/// `POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions`.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct UpdateFamilyMemberRequest {
    #[schema(example = "Ani Santoso", max_length = 100)]
    pub(super) full_name: String,
    pub(super) relationship: RelationshipDto,
    /// Tanggal sah `TTTT-BB-HH`. Perubahan yang memindahkan kelompok usia (dewasa/anak) ditolak `3217`.
    #[schema(example = "2018-05-20", format = Date)]
    pub(super) birth_date: String,
    pub(super) sex: SexDto,
}

impl fmt::Debug for UpdateFamilyMemberRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UpdateFamilyMemberRequest")
            .finish_non_exhaustive()
    }
}

impl UpdateFamilyMemberRequest {
    pub(super) fn input(&self) -> FamilyMemberInput<'_> {
        FamilyMemberInput {
            full_name: &self.full_name,
            relationship: self.relationship.as_str(),
            birth_date: &self.birth_date,
            sex: self.sex.as_str(),
        }
    }
}

/// Satu anggota keluarga.
#[derive(Serialize, ToSchema)]
pub(super) struct FamilyMemberDto {
    /// ID penerima layanan (dipakai juga untuk status identitas, pengajuan ulang, dan pemesanan).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) care_recipient_id: String,
    pub(super) relationship: RelationshipDto,
    #[schema(example = "Ani Santoso")]
    pub(super) full_name: String,
    #[schema(example = "2018-05-20", format = Date)]
    pub(super) birth_date: String,
    pub(super) sex: SexDto,
    /// Kelompok usia hari ini.
    pub(super) age_group: FamilyAgeGroupDto,
    /// Dokumen untuk pengajuan identitas berikutnya.
    pub(super) document_type: FamilyDocumentTypeDto,
    /// `true` bila anggota keluarga kini dewasa (genap 17 tahun, tanggal WIB) tetapi dokumen identitas terakhir
    /// yang diajukan adalah Kartu Keluarga: aplikasi menampilkan ajakan mengajukan KTP lewat
    /// `POST /patient/v1/care-recipients/{care_recipient_id}/identity-submissions`. Hanya penanda: status identitas
    /// dan pemesanan tidak berubah.
    pub(super) ktp_required: bool,
    /// Status identitas (AB-05).
    pub(super) identity_status: IdentityStatusDto,
    /// Empat digit terakhir NIK yang terakhir diajukan.
    #[schema(example = "0002", nullable)]
    pub(super) nik_last4: Option<String>,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
}

impl fmt::Debug for FamilyMemberDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FamilyMemberDto")
            .field("care_recipient_id", &self.care_recipient_id)
            .finish_non_exhaustive()
    }
}

impl FamilyMemberDto {
    pub(super) fn from_view(v: FamilyMemberView) -> Result<Self, DtoError> {
        Ok(Self {
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            relationship: RelationshipDto::parse(&v.relationship)?,
            full_name: v.full_name,
            birth_date: v.birth_date.format(&Iso8601::DATE)?,
            sex: SexDto::parse(&v.sex).ok_or(DtoError)?,
            age_group: FamilyAgeGroupDto::parse(v.age_group)?,
            document_type: FamilyDocumentTypeDto::parse(v.document_type)?,
            ktp_required: v.ktp_required,
            identity_status: IdentityStatusDto::parse(v.identity_status).ok_or(DtoError)?,
            nik_last4: v.nik_last4,
            created_at: v.created_at.format(&Rfc3339)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons satu anggota keluarga (200).
    FamilyMemberEnvelope {
        data: FamilyMemberDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons anggota keluarga yang baru ditambahkan (201).
    FamilyMemberCreatedEnvelope {
        data: FamilyMemberDto,
        created
    }
);

/// Daftar anggota keluarga aktif, urut ditambahkan.
#[derive(Serialize, ToSchema)]
pub(super) struct FamilyMemberListDto {
    pub(super) items: Vec<FamilyMemberDto>,
}

impl fmt::Debug for FamilyMemberListDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FamilyMemberListDto")
            .field("count", &self.items.len())
            .finish()
    }
}

impl FamilyMemberListDto {
    pub(super) fn from_views(v: Vec<FamilyMemberView>) -> Result<Self, DtoError> {
        Ok(Self {
            items: v
                .into_iter()
                .map(FamilyMemberDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar anggota keluarga.
    FamilyMemberListEnvelope {
        data: FamilyMemberListDto
    }
);

/// Satu penerima layanan untuk pilihan "Tampilkan untuk" di riwayat konsultasi dan hasil lab (TD-1641).
#[derive(Serialize, ToSchema)]
pub(super) struct HistoryRecipientDto {
    /// ID penerima layanan; kirim sebagai `care_recipient_id` di `GET /patient/v1/consultation-bookings` atau
    /// `GET /patient/v1/lab-results`.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) care_recipient_id: String,
    #[schema(example = "Ani Santoso")]
    pub(super) full_name: String,
    /// `true` untuk pemilik akun sendiri.
    pub(super) is_account_owner: bool,
    /// Hubungan dengan pemilik akun; `null` untuk pemilik akun.
    #[schema(nullable)]
    pub(super) relationship: Option<RelationshipDto>,
    /// `true` bila anggota keluarga sudah dihapus: hanya untuk membuka riwayat (US-310 AC3), tidak dapat dipesan.
    pub(super) is_deleted: bool,
}

impl fmt::Debug for HistoryRecipientDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryRecipientDto")
            .field("care_recipient_id", &self.care_recipient_id)
            .finish_non_exhaustive()
    }
}

impl HistoryRecipientDto {
    fn from_view(v: HistoryRecipientView) -> Result<Self, DtoError> {
        Ok(Self {
            care_recipient_id: v.care_recipient_id.hyphenated().to_string(),
            full_name: v.full_name,
            is_account_owner: v.is_account_owner,
            relationship: v
                .relationship
                .as_deref()
                .map(RelationshipDto::parse)
                .transpose()?,
            is_deleted: v.deleted,
        })
    }
}

/// Penerima layanan untuk saringan riwayat: pemilik akun, anggota keluarga aktif (urut ditambahkan), lalu anggota
/// keluarga yang sudah dihapus dan punya riwayat layanan.
#[derive(Serialize, ToSchema)]
pub(super) struct HistoryRecipientListDto {
    pub(super) items: Vec<HistoryRecipientDto>,
}

impl fmt::Debug for HistoryRecipientListDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HistoryRecipientListDto")
            .field("count", &self.items.len())
            .finish()
    }
}

impl HistoryRecipientListDto {
    pub(super) fn from_views(v: Vec<HistoryRecipientView>) -> Result<Self, DtoError> {
        Ok(Self {
            items: v
                .into_iter()
                .map(HistoryRecipientDto::from_view)
                .collect::<Result<_, _>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar penerima layanan untuk saringan riwayat.
    HistoryRecipientListEnvelope {
        data: HistoryRecipientListDto
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relationship_codes_match_rules() {
        for code in ["child", "spouse", "parent", "other"] {
            assert_eq!(RelationshipDto::parse(code).unwrap().as_str(), code);
        }
        assert!(RelationshipDto::parse("Suami").is_err());
    }

    #[test]
    fn add_request_debug_hides_nik_and_name() {
        let req: AddFamilyMemberRequest = serde_json::from_value(serde_json::json!({
            "full_name": "Ani Santoso",
            "relationship": "child",
            "birth_date": "2018-05-20",
            "sex": "female",
            "nik": "9900000000000002",
            "upload_slot_id": "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b",
            "consent_text_version_id": "01a2008d-7400-7000-8000-000000000c03",
            "accepted_consent_item_ids": []
        }))
        .unwrap();
        let shown = format!("{req:?}");
        assert!(!shown.contains("9900000000000002"));
        assert!(!shown.contains("Ani"));
    }
}
