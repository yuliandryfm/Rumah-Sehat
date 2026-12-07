//! DTO grup peserta perusahaan untuk HR (`/v1/corporate/participant-groups*`, `openapi/korporat.json`; CR-051 P3,
//! US-1919). Respons grup tanpa data peserta; daftar anggota memakai bentuk daftar peserta (kontak tersamar,
//! KEPUTUSAN-1422). Semua respons `no-store`.

use super::dto::ts;
use super::group_repo::GroupRow;
use super::group_service::MembersChanged;
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

/// Parameter daftar grup.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupListParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Parameter daftar anggota grup (US-1919 AC8: sama dengan daftar peserta, tanpa saringan grup).
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupMemberListParams {
    /// Cari nama, email, nomor HP, atau nomor induk karyawan (tanpa beda huruf besar/kecil; maks. 100 karakter).
    #[param(max_length = 100)]
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Isian pembuatan grup (US-1919 AC2, AC3).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupCreateRequest {
    /// ID grup baru (UUIDv7) yang dibuat klien. Kiriman ulang dengan ID dan nama sama mengembalikan grup yang sama
    /// (`200`, KU-05); ID yang sudah dipakai dengan isian berbeda = `3006`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    pub(super) corporate_participant_group_id: String,
    /// Nama grup (1-100 karakter setelah spasi tepi dipangkas; unik di perusahaan Anda tanpa beda huruf besar/kecil).
    /// Jangan memakai informasi kesehatan sebagai nama grup.
    #[schema(example = "Divisi Operasional", max_length = 100)]
    pub(super) name: String,
}

/// Isian ganti nama grup (US-1919 AC4).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupRenameRequest {
    /// `version` dari detail atau daftar grup. Berbeda dari versi tersimpan = `3129`.
    #[schema(minimum = 1, example = 1)]
    pub(super) version: i32,
    /// Nama grup baru (aturan sama dengan pembuatan).
    #[schema(example = "Divisi Operasional Jakarta", max_length = 100)]
    pub(super) name: String,
}

/// Isian hapus grup.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupDeleteRequest {
    /// Alasan penghapusan (1-500 karakter).
    #[schema(example = "Divisi digabung", max_length = 500)]
    pub(super) delete_reason: String,
}

/// Isian tambah atau keluarkan anggota (US-1919 AC5, AC6).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantGroupMembersRequest {
    /// ID peserta perusahaan Anda (1-500; gandaan dihitung sekali). Satu saja yang tidak ada, sudah dihapus, atau
    /// milik perusahaan lain = `404` tanpa perubahan apa pun.
    #[schema(min_items = 1, max_items = 500)]
    pub(super) corporate_participant_ids: Vec<String>,
}

macro_rules! redacted_debug {
    ($($t:ty),+) => {
        $(impl fmt::Debug for $t {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($t)).finish_non_exhaustive()
            }
        })+
    };
}
redacted_debug!(
    CorporateParticipantGroupCreateRequest,
    CorporateParticipantGroupRenameRequest,
    CorporateParticipantGroupDeleteRequest,
    CorporateParticipantGroupMembersRequest
);

/// Satu grup peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantGroupDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    corporate_participant_group_id: String,
    #[schema(example = "Divisi Operasional")]
    name: String,
    /// Jumlah anggota aktif (peserta belum dihapus).
    #[schema(minimum = 0, example = 12)]
    member_count: i64,
    /// Versi untuk ganti nama berikutnya.
    #[schema(minimum = 1, example = 1)]
    version: i32,
    #[schema(format = DateTime)]
    created_at: String,
    #[schema(format = DateTime)]
    updated_at: String,
}

impl CorporateParticipantGroupDto {
    pub(super) fn from_row(r: GroupRow) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_participant_group_id: r.id.hyphenated().to_string(),
            name: r.name,
            member_count: r.member_count,
            version: r.version,
            created_at: ts(r.created_at)?,
            updated_at: ts(r.updated_at)?,
        })
    }
}

/// Hasil hapus grup.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantGroupDeletedDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    corporate_participant_group_id: String,
    #[schema(format = DateTime)]
    deleted_at: String,
}

impl CorporateParticipantGroupDeletedDto {
    pub(super) fn new(
        id: foundation::Uuid,
        deleted_at: OffsetDateTime,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_participant_group_id: id.hyphenated().to_string(),
            deleted_at: ts(deleted_at)?,
        })
    }
}

/// Hasil tambah atau keluarkan anggota.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantGroupMembersChangedDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    corporate_participant_group_id: String,
    /// Jumlah peserta yang benar-benar masuk (tambah) atau keluar (keluarkan) oleh kiriman ini; yang sudah anggota
    /// (tambah) atau bukan anggota (keluarkan) tidak dihitung.
    #[schema(minimum = 0, example = 3)]
    changed_count: i64,
    /// Jumlah anggota aktif sesudahnya.
    #[schema(minimum = 0, example = 15)]
    member_count: i64,
}

impl CorporateParticipantGroupMembersChangedDto {
    pub(super) fn new(id: foundation::Uuid, c: &MembersChanged) -> Self {
        Self {
            corporate_participant_group_id: id.hyphenated().to_string(),
            changed_count: c.changed,
            member_count: c.member_count,
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons satu grup peserta.
    CorporateParticipantGroupEnvelope {
        data: CorporateParticipantGroupDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons pembuatan grup peserta.
    CorporateParticipantGroupCreatedEnvelope {
        data: CorporateParticipantGroupDto,
        created
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons hapus grup peserta.
    CorporateParticipantGroupDeletedEnvelope {
        data: CorporateParticipantGroupDeletedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons tambah atau keluarkan anggota grup.
    CorporateParticipantGroupMembersChangedEnvelope {
        data: CorporateParticipantGroupMembersChangedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar grup peserta.
    CorporateParticipantGroupListEnvelope {
        page: CorporateParticipantGroupDto,
        CorporateParticipantGroupPageData
    }
);
