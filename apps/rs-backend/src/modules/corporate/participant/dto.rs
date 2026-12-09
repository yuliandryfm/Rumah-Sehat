//! DTO peserta perusahaan untuk HR (`/v1/corporate/participants*`, `openapi/korporat.json`; CR-051 US-1918). Daftar
//! memuat kontak tersamar (KEPUTUSAN-1422); detail memuat kontak lengkap dan `no-store`. Permintaan berisi data pribadi
//! dengan `Debug` tersamar (ADR-005: tidak pernah ke log).

use super::domain::RawParticipant;
use super::service::{GroupTag, ListItem, ParticipantView};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::{Iso8601, Rfc3339};
use utoipa::{IntoParams, ToSchema};

/// Parameter daftar peserta.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantListParams {
    /// Cari nama, email, nomor HP, atau nomor induk karyawan (tanpa beda huruf besar/kecil; maks. 100 karakter).
    #[param(max_length = 100)]
    pub(super) q: Option<String>,
    /// Hanya anggota grup ini (UUID). Grup perusahaan lain, tidak ada, atau sudah dihapus = `404`.
    pub(super) group_id: Option<String>,
    /// `true` = hanya peserta tanpa grup. Tidak boleh bersama `group_id`.
    pub(super) ungrouped: Option<bool>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Isian pembuatan peserta (US-1918 AC3, AC4).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantCreateRequest {
    /// ID peserta baru (UUIDv7) yang dibuat klien. Kiriman ulang dengan ID dan isian sama mengembalikan peserta yang
    /// sama (`200`, KU-05); ID yang sudah dipakai dengan isian berbeda = `3006`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) corporate_participant_id: String,
    /// Nama lengkap (1-100 karakter: huruf, spasi, titik, koma, apostrof, tanda hubung).
    #[schema(example = "Budi Santoso", max_length = 100)]
    pub(super) full_name: String,
    /// Email; disimpan huruf kecil. Email atau nomor HP wajib salah satu.
    #[schema(example = "budi.santoso@contoh.co.id")]
    pub(super) email: Option<String>,
    /// Nomor HP `+62...` atau `0...` (8-13 digit sesudah awalan); disimpan `+62...`.
    #[schema(example = "081234567788")]
    pub(super) phone: Option<String>,
    /// Tanggal lahir `YYYY-MM-DD` (tidak di masa depan, tidak lebih dari 120 tahun lalu).
    #[schema(example = "1990-05-17", format = Date)]
    pub(super) birth_date: String,
    /// Nomor induk karyawan (opsional, 1-50 karakter: huruf, angka, `-`, `.`, `/`, `_`).
    #[schema(example = "KRY-001", max_length = 50)]
    pub(super) employee_number: Option<String>,
    /// NIK belum dapat diisi (menunggu PT-66); diisi = `422`.
    pub(super) nik: Option<String>,
    /// Grup peserta (opsional, paling banyak 50 ID grup milik perusahaan Anda). Satu grup saja yang tidak ada, sudah
    /// dihapus, atau milik perusahaan lain = `404` tanpa peserta dibuat. Tidak dibandingkan pada kiriman ulang.
    #[schema(max_items = 50)]
    pub(super) group_ids: Option<Vec<String>>,
}

/// Isian ubah peserta: seluruh data (bukan sebagian) ditambah versi yang dilihat.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantUpdateRequest {
    /// `version` dari detail peserta. Berbeda dari versi tersimpan = `3127`.
    #[schema(minimum = 1, example = 1)]
    pub(super) version: i32,
    /// Nama lengkap (1-100 karakter: huruf, spasi, titik, koma, apostrof, tanda hubung).
    #[schema(example = "Budi Santoso", max_length = 100)]
    pub(super) full_name: String,
    /// Email; disimpan huruf kecil. Email atau nomor HP wajib salah satu.
    #[schema(example = "budi.santoso@contoh.co.id")]
    pub(super) email: Option<String>,
    /// Nomor HP `+62...` atau `0...` (8-13 digit sesudah awalan); disimpan `+62...`.
    #[schema(example = "081234567788")]
    pub(super) phone: Option<String>,
    /// Tanggal lahir `YYYY-MM-DD` (tidak di masa depan, tidak lebih dari 120 tahun lalu).
    #[schema(example = "1990-05-17", format = Date)]
    pub(super) birth_date: String,
    /// Nomor induk karyawan (opsional, 1-50 karakter: huruf, angka, `-`, `.`, `/`, `_`).
    #[schema(example = "KRY-001", max_length = 50)]
    pub(super) employee_number: Option<String>,
    /// NIK belum dapat diisi (menunggu PT-66); diisi = `422`.
    pub(super) nik: Option<String>,
}

macro_rules! raw_participant {
    ($($t:ty),+) => {
        $(impl $t {
            pub(super) fn raw(&self) -> RawParticipant<'_> {
                RawParticipant {
                    full_name: &self.full_name,
                    email: self.email.as_deref(),
                    phone: self.phone.as_deref(),
                    birth_date: &self.birth_date,
                    employee_number: self.employee_number.as_deref(),
                    nik: self.nik.as_deref(),
                }
            }
        })+
    };
}
raw_participant!(
    CorporateParticipantCreateRequest,
    CorporateParticipantUpdateRequest
);

/// Isian hapus peserta.
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateParticipantDeleteRequest {
    /// Alasan penghapusan (1-500 karakter).
    #[schema(
        example = "Karyawan sudah tidak bekerja di perusahaan",
        max_length = 500
    )]
    pub(super) delete_reason: String,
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
    CorporateParticipantCreateRequest,
    CorporateParticipantUpdateRequest,
    CorporateParticipantDeleteRequest
);

/// Grup aktif tempat peserta menjadi anggota.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantGroupRefDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    corporate_participant_group_id: String,
    #[schema(example = "Divisi Operasional")]
    name: String,
}

impl CorporateParticipantGroupRefDto {
    pub(super) fn from_tag(t: GroupTag) -> Self {
        Self {
            corporate_participant_group_id: t.id.hyphenated().to_string(),
            name: t.name,
        }
    }
}

fn group_refs(v: Vec<GroupTag>) -> Vec<CorporateParticipantGroupRefDto> {
    v.into_iter()
        .map(CorporateParticipantGroupRefDto::from_tag)
        .collect()
}

/// Satu peserta di daftar; kontak tersamar.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_id: String,
    #[schema(example = "Budi Santoso")]
    full_name: String,
    /// Email tersamar (huruf pertama + `***` + domain).
    #[schema(example = "b***@contoh.co.id")]
    email_masked: Option<String>,
    /// Nomor HP tersamar (4 digit terakhir).
    #[schema(example = "****7788")]
    phone_masked: Option<String>,
    #[schema(example = "KRY-001")]
    employee_number: Option<String>,
    /// Grup aktif peserta, urut nama.
    groups: Vec<CorporateParticipantGroupRefDto>,
}

/// Detail peserta (kontak lengkap).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_id: String,
    #[schema(example = "Budi Santoso")]
    full_name: String,
    #[schema(example = "budi.santoso@contoh.co.id")]
    email: Option<String>,
    /// Bentuk `+62...`.
    #[schema(example = "+6281234567788")]
    phone: Option<String>,
    #[schema(example = "1990-05-17", format = Date)]
    birth_date: String,
    #[schema(example = "KRY-001")]
    employee_number: Option<String>,
    /// 4 digit terakhir NIK; selalu kosong sampai NIK dapat diisi (PT-66).
    nik_last4: Option<String>,
    /// Grup aktif peserta, urut nama.
    groups: Vec<CorporateParticipantGroupRefDto>,
    /// Jumlah pesanan aktif (Menunggu pembayaran, Lunas-menunggu jadwal, Terjadwal) yang memuat peserta ini di
    /// snapshotnya; untuk dialog hapus (US-1918 AC10).
    #[schema(minimum = 0, example = 2)]
    active_order_count: i64,
    /// Versi untuk ubah berikutnya.
    #[schema(minimum = 1, example = 1)]
    version: i32,
    #[schema(format = DateTime)]
    created_at: String,
    #[schema(format = DateTime)]
    updated_at: String,
}

/// Hasil hapus peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateParticipantDeletedDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_id: String,
    #[schema(format = DateTime)]
    deleted_at: String,
}

pub(super) fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

impl CorporateParticipantSummaryDto {
    pub(super) fn from_item(v: ListItem) -> Self {
        Self {
            corporate_participant_id: v.id.hyphenated().to_string(),
            full_name: v.full_name,
            email_masked: v.email_masked,
            phone_masked: v.phone_masked,
            employee_number: v.employee_number,
            groups: group_refs(v.groups),
        }
    }
}

impl CorporateParticipantDto {
    pub(super) fn from_view(v: ParticipantView) -> Result<Self, CorporateError> {
        let r = v.row;
        Ok(Self {
            corporate_participant_id: r.id.hyphenated().to_string(),
            full_name: r.full_name,
            email: r.email,
            phone: r.phone,
            birth_date: r
                .birth_date
                .format(&Iso8601::DATE)
                .map_err(|_| CorporateError::Internal("birth_date"))?,
            employee_number: r.employee_number,
            nik_last4: r.nik_last4,
            groups: group_refs(v.groups),
            active_order_count: v.active_order_count,
            version: r.version,
            created_at: ts(r.created_at)?,
            updated_at: ts(r.updated_at)?,
        })
    }
}

impl CorporateParticipantDeletedDto {
    pub(super) fn new(
        id: foundation::Uuid,
        deleted_at: OffsetDateTime,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_participant_id: id.hyphenated().to_string(),
            deleted_at: ts(deleted_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail peserta perusahaan.
    CorporateParticipantEnvelope {
        data: CorporateParticipantDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons pembuatan peserta perusahaan.
    CorporateParticipantCreatedEnvelope {
        data: CorporateParticipantDto,
        created
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons hapus peserta perusahaan.
    CorporateParticipantDeletedEnvelope {
        data: CorporateParticipantDeletedDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar peserta perusahaan.
    CorporateParticipantListEnvelope {
        page: CorporateParticipantSummaryDto,
        CorporateParticipantPageData
    }
);
