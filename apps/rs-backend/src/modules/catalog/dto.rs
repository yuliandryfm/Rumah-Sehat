//! DTO endpoint modul `catalog`. Field JSON snake_case bahasa Inggris (coding-standards §2.5); waktu ISO 8601
//! dengan offset (ADR-017 butir 1); permintaan menolak field yang tidak dikenal (`deny_unknown_fields`).
//! Respons korporat tidak memuat margin dan harga rekanan (AB-13).

use super::domain::{PackageKind, TaxTreatment};
use super::repo::{OfferRow, PartnerRow, ServiceTypeRow};
use super::service::CatalogItem;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, time::error::Format> {
    t.format(&Rfc3339)
}

fn kind(code: Option<&str>) -> Option<PackageKind> {
    code.and_then(PackageKind::parse)
}

// ---------------------------------------------------------------- master jenis layanan

/// Tambah jenis layanan ke master (hanya Super Admin, KEPUTUSAN-577).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceTypeCreateRequest {
    /// Kode unik, huruf kecil, angka, dan garis bawah, diawali huruf (paling banyak 64 karakter dan 4 angka).
    #[schema(example = "mcu_dasar", max_length = 64)]
    pub(super) code: String,
    /// Nama jenis layanan (1-200 karakter).
    #[schema(example = "Paket MCU dasar", max_length = 200)]
    pub(super) name: String,
    /// Deskripsi atau isi paket (paling banyak 2000 karakter).
    #[serde(default)]
    #[schema(max_length = 2000)]
    pub(super) description: Option<String>,
    /// Jenis paket korporat; kosong berarti bukan paket korporat (tidak tampil di katalog korporat).
    #[serde(default)]
    pub(super) package_kind: Option<PackageKind>,
}

/// Ubah jenis layanan; kode tidak dapat diubah.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceTypeUpdateRequest {
    /// Nama jenis layanan (1-200 karakter).
    #[schema(max_length = 200)]
    pub(super) name: String,
    /// Deskripsi atau isi paket (paling banyak 2000 karakter).
    #[serde(default)]
    #[schema(max_length = 2000)]
    pub(super) description: Option<String>,
    /// Jenis paket korporat; kosong berarti bukan paket korporat.
    #[serde(default)]
    pub(super) package_kind: Option<PackageKind>,
}

/// Tanda kena atau bebas PPN satu jenis layanan (hanya Keuangan, KEPUTUSAN-674). Kembali ke "belum ditandai" tidak
/// disediakan.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TaxTreatmentRequest {
    /// `taxable` = kena PPN; `exempt` = bebas PPN (berbeda dari tarif 0%).
    pub(super) tax_treatment: TaxTreatment,
}

/// Hapus lunak dengan alasan wajib (ADR-003).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct DeleteRequest {
    /// Alasan (1-500 karakter).
    #[schema(example = "Jenis layanan tidak lagi dipakai", max_length = 500)]
    pub(super) delete_reason: String,
}

/// Satu jenis layanan di master.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ServiceTypeDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) service_type_id: String,
    pub(super) code: String,
    pub(super) name: String,
    pub(super) description: Option<String>,
    /// Kosong = bukan paket korporat.
    pub(super) package_kind: Option<PackageKind>,
    /// Tanda PPN yang diatur Keuangan; kosong = belum ditandai, layanan tidak dapat dipesan (KEPUTUSAN-674).
    pub(super) tax_treatment: Option<TaxTreatment>,
    /// ID gambar paket yang sedang dipakai (KEPUTUSAN-1471); kosong = belum ada gambar. Isi gambar dibaca lewat
    /// `GET /backoffice/v1/service-types/{service_type_id}/image`; ID berubah setiap gambar diganti.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    pub(super) image_id: Option<String>,
    #[schema(format = DateTime)]
    pub(super) created_at: String,
    #[schema(format = DateTime)]
    pub(super) updated_at: String,
}

impl ServiceTypeDto {
    pub(super) fn from_row(r: ServiceTypeRow) -> Result<Self, time::error::Format> {
        Ok(Self {
            service_type_id: r.id.hyphenated().to_string(),
            code: r.code,
            name: r.name,
            description: r.description,
            package_kind: kind(r.package_kind.as_deref()),
            tax_treatment: r.tax_treatment.as_deref().and_then(TaxTreatment::parse),
            image_id: r.image_file_id.map(|id| id.hyphenated().to_string()),
            created_at: ts(r.created_at)?,
            updated_at: ts(r.updated_at)?,
        })
    }
}

/// Slot unggah gambar paket satu jenis layanan (KEPUTUSAN-1471).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceTypeImageSlotRequest {
    /// `image/jpeg` atau `image/png` (isi diperiksa saat gambar dipasang).
    #[schema(example = "image/jpeg")]
    pub(super) content_type: String,
    /// Ukuran berkas (byte), maksimal 5.242.880 (NFR-SEC-08).
    #[schema(example = 204800, minimum = 1, maximum = 5242880)]
    pub(super) size_bytes: u64,
}

/// Memasang gambar yang sudah diunggah lewat slot.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ServiceTypeImageRequest {
    /// ID slot unggah dari `POST .../image-upload-slots` yang berkasnya sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    pub(super) upload_slot_id: String,
}

// ---------------------------------------------------------------- rekanan memilih layanan

/// Pilih jenis layanan untuk rekanan dan isi harga rekanan per peserta (KEPUTUSAN-736).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PartnerServiceRequest {
    /// Harga rekanan per peserta (KEPUTUSAN-736, mengganti KEPUTUSAN-575), bilangan bulat Rupiah 0 sampai
    /// 999.999.999.999. Harga ke HR dihitung server dari harga ini ditambah margin.
    #[schema(example = 250000, minimum = 0, maximum = 999_999_999_999_i64)]
    pub(super) price_idr: i64,
    /// Peserta minimum per paket (>= 1), `[KEPUTUSAN-576]`.
    #[schema(example = 10, minimum = 1, maximum = 100_000)]
    pub(super) min_participants: i32,
    /// Peserta maksimum per paket (>= peserta minimum, paling banyak 100.000).
    #[schema(example = 50, minimum = 1, maximum = 100_000)]
    pub(super) max_participants: i32,
    /// Apakah rekanan dapat melayani di lokasi perusahaan (on-site).
    pub(super) onsite_available: bool,
}

/// Satu layanan yang dipilih rekanan beserta harga rekanan yang berlaku (hanya untuk staf).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerServiceDto {
    pub(super) offer_id: String,
    pub(super) service_type_id: String,
    pub(super) code: String,
    pub(super) name: String,
    pub(super) package_kind: Option<PackageKind>,
    pub(super) onsite_available: bool,
    /// Harga rekanan per peserta yang berlaku; kosong bila belum ada harga berlaku.
    pub(super) price_idr: Option<i64>,
    /// Peserta minimum per paket yang berlaku; kosong bila belum ada harga berlaku.
    pub(super) min_participants: Option<i32>,
    /// Peserta maksimum per paket yang berlaku; kosong bila belum ada harga berlaku.
    pub(super) max_participants: Option<i32>,
    #[schema(format = DateTime)]
    pub(super) price_effective_from: Option<String>,
}

impl PartnerServiceDto {
    pub(super) fn from_row(r: OfferRow) -> Result<Self, time::error::Format> {
        Ok(Self {
            offer_id: r.offer_id.hyphenated().to_string(),
            service_type_id: r.service_type_id.hyphenated().to_string(),
            code: r.code,
            name: r.name,
            package_kind: kind(r.package_kind.as_deref()),
            onsite_available: r.onsite_available,
            price_idr: r.price_idr,
            min_participants: r.min_participants,
            max_participants: r.max_participants,
            price_effective_from: r.price_effective_from.map(ts).transpose()?,
        })
    }
}

/// Rekanan di daftar pilihan staf. Besaran margin tidak ditampilkan (milik Keuangan, US-809).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PartnerDto {
    pub(super) partner_id: String,
    pub(super) display_name: String,
    pub(super) partner_type: String,
    pub(super) city_name: String,
    pub(super) lifecycle_status: String,
    /// Apakah rekanan sudah punya margin berlaku. Tanpa margin rekanan tidak tampil di katalog korporat.
    pub(super) margin_configured: bool,
}

impl From<PartnerRow> for PartnerDto {
    fn from(r: PartnerRow) -> Self {
        Self {
            partner_id: r.id.hyphenated().to_string(),
            display_name: r.display_name,
            partner_type: r.partner_type,
            city_name: r.city_name,
            lifecycle_status: r.lifecycle_status,
            margin_configured: r.margin_configured,
        }
    }
}

/// Hasil hapus lunak.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct RemovedDto {
    pub(super) removed: bool,
}

// ---------------------------------------------------------------- katalog korporat

/// Satu paket di katalog korporat. Harga satu angka per peserta (KEPUTUSAN-736), dihitung server (AB-80); margin dan harga
/// rekanan tidak pernah ada di respons (AB-13). Pajak tampil terpisah di ringkasan pesanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CatalogItemDto {
    /// ID butir katalog (dipakai saat memesan, US-1906).
    pub(super) catalog_item_id: String,
    pub(super) package_kind: PackageKind,
    pub(super) service_name: String,
    /// Isi paket.
    pub(super) service_description: Option<String>,
    pub(super) partner_name: String,
    pub(super) partner_city: String,
    pub(super) partner_province: String,
    /// Apakah rekanan dapat melayani di lokasi perusahaan (on-site); lokasi lain adalah tempat rekanan.
    pub(super) onsite_available: bool,
    /// Harga per peserta dalam Rupiah (satu angka, KEPUTUSAN-736). Pesanan ditagih maks(jumlah peserta, peserta minimum)
    /// × harga ini (KEPUTUSAN-737); PPN tampil terpisah di ringkasan pesanan.
    #[schema(example = 275000)]
    pub(super) unit_price_idr: i64,
    /// Peserta minimum per paket.
    pub(super) min_participants: i32,
    /// Peserta maksimum per paket.
    pub(super) max_participants: i32,
    /// Path gambar paket jenis layanan yang diunggah Super Admin (KEPUTUSAN-1471), dibaca lewat sesi HR yang sama;
    /// kosong = belum ada gambar (kartu memakai ilustrasi bawaan). Gambar dekoratif.
    #[schema(example = "/v1/corporate/service-type-images/0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) image_url: Option<String>,
}

/// Path gambar paket untuk HR (`GET /v1/corporate/service-type-images/{image_id}`).
pub(super) fn corporate_image_url(image_file_id: foundation::Uuid) -> String {
    format!(
        "/v1/corporate/service-type-images/{}",
        image_file_id.hyphenated()
    )
}

impl From<CatalogItem> for CatalogItemDto {
    fn from(i: CatalogItem) -> Self {
        Self {
            catalog_item_id: i.offer_id.hyphenated().to_string(),
            package_kind: i.package_kind,
            service_name: i.service_name,
            service_description: i.service_description,
            partner_name: i.partner_name,
            partner_city: i.partner_city,
            partner_province: i.partner_province,
            onsite_available: i.onsite_available,
            unit_price_idr: i.unit_price_idr,
            min_participants: i.min_participants,
            max_participants: i.max_participants,
            image_url: i.image_file_id.map(corporate_image_url),
        }
    }
}

// ---------------------------------------------------------------- bentuk dokumentasi respons (ADR-034)

envelope_schema!(
    /// Respons satu jenis layanan.
    ServiceTypeEnvelope {
        data: ServiceTypeDto
    }
);
envelope_schema!(
    /// Respons daftar jenis layanan.
    ServiceTypeListEnvelope {
        items: ServiceTypeDto,
        ServiceTypeListData
    }
);
envelope_schema!(
    /// Respons daftar rekanan.
    PartnerListEnvelope {
        items: PartnerDto,
        PartnerListData
    }
);
envelope_schema!(
    /// Respons satu layanan rekanan.
    PartnerServiceEnvelope {
        data: PartnerServiceDto
    }
);
envelope_schema!(
    /// Respons daftar layanan rekanan.
    PartnerServiceListEnvelope {
        items: PartnerServiceDto,
        PartnerServiceListData
    }
);
envelope_schema!(
    /// Respons hapus lunak.
    RemovedEnvelope { data: RemovedDto }
);
envelope_schema!(
    /// Respons katalog korporat.
    CatalogEnvelope {
        items: CatalogItemDto,
        CatalogData
    }
);
