//! DTO pencarian klinik dan lab (US-401) dan informasi biaya (US-601) untuk aplikasi pasien. Field JSON snake_case
//! bahasa Inggris (coding-standards §2.5). Tanpa harga rekanan, margin, dan data kontak; harga bayar US-601 dihitung
//! server (lihat `patient_price`).

use super::patient_catalog::{PatientPartner, PatientPartnerType, PatientService};
use super::patient_price::{OfferSort, PriceOffer};
use super::patient_slots::PatientSlot;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Jenis rekanan yang dapat dicari pasien.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PatientPartnerTypeDto {
    /// Klinik.
    Clinic,
    /// Laboratorium.
    Lab,
}

impl From<PatientPartnerTypeDto> for PatientPartnerType {
    fn from(v: PatientPartnerTypeDto) -> Self {
        match v {
            PatientPartnerTypeDto::Clinic => Self::Clinic,
            PatientPartnerTypeDto::Lab => Self::Lab,
        }
    }
}

impl From<PatientPartnerType> for PatientPartnerTypeDto {
    fn from(v: PatientPartnerType) -> Self {
        match v {
            PatientPartnerType::Clinic => Self::Clinic,
            PatientPartnerType::Lab => Self::Lab,
        }
    }
}

/// Filter dan halaman pencarian klinik dan lab (US-401 AC1, AC3). Semua filter opsional; teks kosong = tanpa filter.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct PartnerSearchParams {
    /// Jenis rekanan; kosong = klinik dan lab.
    pub(super) partner_type: Option<PatientPartnerTypeDto>,
    /// Bagian nama kota rekanan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) city: Option<String>,
    /// Bagian nama layanan atau pemeriksaan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu layanan rekanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientServiceDto {
    /// ID pilihan layanan rekanan (dipakai saat memesan).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// ID jenis layanan di master Ruang Sehat (sama untuk rekanan yang berbeda).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    service_type_id: String,
    /// Nama layanan atau pemeriksaan.
    #[schema(example = "Pemeriksaan darah lengkap")]
    name: String,
    /// Deskripsi atau isi layanan; `null` bila tidak ada.
    #[schema(required)]
    description: Option<String>,
    /// Harga bayar di aplikasi untuk satu orang dalam Rupiah (AB-10, AB-14), sama dengan `patient_price_idr` layanan
    /// ini di `GET /patient/v1/service-offers` dan dengan harga yang diminta saat memesan (`quoted_price_idr`): harga
    /// layanan rekanan + margin, belum termasuk PPN dan biaya transaksi yang tampil terpisah saat memesan. `null` =
    /// harga sementara tidak tersedia (KU-08); aplikasi tidak menampilkan angka lama atau perkiraan.
    #[schema(required, example = 250000)]
    patient_price_idr: Option<i64>,
    /// Layanan dapat dipesan sekarang: harga bayar tersedia **dan** perlakuan PPN layanan sudah ditetapkan Keuangan
    /// sebagai "Bebas PPN" (KEPUTUSAN-2062). `false` = aplikasi menonaktifkan tombol pesan/daftar; pemesanan layanan
    /// ini ditolak `3213` tanpa menahan slot.
    #[schema(example = true)]
    bookable: bool,
}

impl From<PatientService> for PatientServiceDto {
    fn from(s: PatientService) -> Self {
        Self {
            id: s.offer_id.hyphenated().to_string(),
            service_type_id: s.service_type_id.hyphenated().to_string(),
            name: s.name,
            description: s.description,
            patient_price_idr: s.patient_price_idr,
            bookable: s.bookable,
        }
    }
}

/// Satu klinik atau lab beserta layanannya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientPartnerDto {
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    id: String,
    /// Nama tampilan rekanan.
    #[schema(example = "Lab Rekanan Z")]
    display_name: String,
    partner_type: PatientPartnerTypeDto,
    #[schema(example = "Jl. Contoh No. 1")]
    address_line: String,
    #[schema(example = "Kota Makassar")]
    city_name: String,
    #[schema(example = "Sulawesi Selatan")]
    province_name: String,
    /// Zona waktu lokasi rekanan (nama IANA) untuk label jadwal, misalnya "WITA" (AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    /// Lintang lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    latitude: Option<f64>,
    /// Bujur lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    longitude: Option<f64>,
    /// Layanan rekanan. Pada hasil pencarian dengan `q`, hanya layanan yang namanya cocok.
    services: Vec<PatientServiceDto>,
}

impl From<PatientPartner> for PatientPartnerDto {
    fn from(p: PatientPartner) -> Self {
        Self {
            id: p.id.hyphenated().to_string(),
            display_name: p.display_name,
            partner_type: p.partner_type.into(),
            address_line: p.address_line,
            city_name: p.city_name,
            province_name: p.province_name,
            time_zone: p.time_zone,
            latitude: p.latitude,
            longitude: p.longitude,
            services: p.services.into_iter().map(Into::into).collect(),
        }
    }
}

/// Filter dan halaman informasi biaya MCU dan pemeriksaan lab (US-601 AC1). Semua filter opsional; teks kosong =
/// tanpa filter.
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct OfferSearchParams {
    /// Bagian nama pemeriksaan atau paket (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) q: Option<String>,
    /// Bagian nama kota rekanan (tanpa membedakan huruf besar/kecil, paling banyak 100 karakter).
    #[param(max_length = 100)]
    pub(super) city: Option<String>,
    /// Jenis rekanan; kosong = klinik dan lab.
    pub(super) partner_type: Option<PatientPartnerTypeDto>,
    /// Hanya satu jenis layanan (`service_type_id` dari hasil), untuk membandingkan layanan yang sama antar-rekanan.
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) service_type_id: Option<String>,
    /// Urutan hasil; kosong = `name`. Cursor berlaku untuk urutan yang sama.
    #[param(inline)]
    pub(super) sort: Option<PriceOfferSortDto>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (UUID).
    #[param(
        pattern = "^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$"
    )]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Urutan informasi biaya (US-601 AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PriceOfferSortDto {
    /// Nama layanan, nama rekanan, lalu ID (bawaan).
    Name,
    /// Harga bayar terendah dahulu; harga tidak tersedia (`patient_price_idr` `null`) di akhir.
    PriceAsc,
}

impl From<PriceOfferSortDto> for OfferSort {
    fn from(v: PriceOfferSortDto) -> Self {
        match v {
            PriceOfferSortDto::Name => Self::Name,
            PriceOfferSortDto::PriceAsc => Self::PriceAsc,
        }
    }
}

/// Rekanan penyedia satu layanan di informasi biaya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PriceOfferPartnerDto {
    /// ID rekanan (sama dengan `GET /patient/v1/partners/{partner_id}`).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2d")]
    id: String,
    #[schema(example = "Lab Rekanan Z")]
    display_name: String,
    partner_type: PatientPartnerTypeDto,
    #[schema(example = "Jl. Contoh No. 1")]
    address_line: String,
    #[schema(example = "Kota Makassar")]
    city_name: String,
    #[schema(example = "Sulawesi Selatan")]
    province_name: String,
    /// Zona waktu lokasi rekanan (nama IANA, AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    /// Lintang lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    latitude: Option<f64>,
    /// Bujur lokasi rekanan; `null` bila tidak diisi.
    #[schema(required)]
    longitude: Option<f64>,
}

/// Satu layanan di satu rekanan beserta harga bayar di aplikasi (US-601). `id`, `service_type_id`, dan `partner.id`
/// adalah pengenal tetap yang diteruskan ke pendaftaran (US-602).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PriceOfferDto {
    /// ID pilihan layanan rekanan (sama dengan `services[].id` di `GET /patient/v1/partners/{partner_id}`).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    id: String,
    /// ID jenis layanan master (sama untuk rekanan berbeda; dipakai sebagai filter perbandingan).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2c")]
    service_type_id: String,
    /// Nama pemeriksaan atau paket.
    #[schema(example = "Pemeriksaan darah lengkap")]
    service_name: String,
    /// Deskripsi atau isi paket; `null` bila tidak ada.
    #[schema(required)]
    description: Option<String>,
    partner: PriceOfferPartnerDto,
    /// Harga bayar di aplikasi untuk satu orang dalam Rupiah (AB-14): satu angka = harga layanan rekanan + margin
    /// (AB-13, KEPUTUSAN-1766), belum termasuk PPN, ongkos kirim, dan biaya transaksi yang tampil sebagai baris
    /// terpisah saat memesan (AB-10a, AB-13). `null` = harga sementara tidak tersedia (KU-08); aplikasi tidak
    /// menampilkan angka lama atau perkiraan.
    #[schema(required)]
    patient_price_idr: Option<i64>,
    /// Layanan dapat dipesan sekarang: harga bayar tersedia **dan** perlakuan PPN layanan sudah ditetapkan Keuangan
    /// sebagai "Bebas PPN" (KEPUTUSAN-2062). `false` = aplikasi menonaktifkan tombol pesan/daftar; pemesanan layanan
    /// ini ditolak `3213` tanpa menahan slot.
    #[schema(example = true)]
    bookable: bool,
}

impl From<PriceOffer> for PriceOfferDto {
    fn from(o: PriceOffer) -> Self {
        let p = o.partner;
        Self {
            id: o.offer_id.hyphenated().to_string(),
            service_type_id: o.service_type_id.hyphenated().to_string(),
            service_name: o.service_name,
            description: o.description,
            partner: PriceOfferPartnerDto {
                id: p.id.hyphenated().to_string(),
                display_name: p.display_name,
                partner_type: p.partner_type.into(),
                address_line: p.address_line,
                city_name: p.city_name,
                province_name: p.province_name,
                time_zone: p.time_zone,
                latitude: p.latitude,
                longitude: p.longitude,
            },
            patient_price_idr: o.patient_price_idr,
            bookable: o.bookable,
        }
    }
}

envelope_schema!(
    /// Respons satu halaman informasi biaya.
    PriceOfferPageEnvelope {
        page: PriceOfferDto,
        PriceOfferPageData
    }
);
envelope_schema!(
    /// Respons rincian satu layanan di satu rekanan.
    PriceOfferEnvelope {
        data: PriceOfferDto
    }
);

envelope_schema!(
    /// Respons satu halaman hasil pencarian klinik dan lab.
    PatientPartnerPageEnvelope {
        page: PatientPartnerDto,
        PatientPartnerPageData
    }
);
envelope_schema!(
    /// Respons detail satu klinik atau lab.
    PatientPartnerEnvelope {
        data: PatientPartnerDto
    }
);

/// Halaman jadwal tersedia satu layanan (US-401 AC1, US-402 AC1).
#[derive(Debug, Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub(super) struct OfferSlotParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (kirim kembali apa adanya).
    #[param(max_length = 80)]
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu jadwal tersedia di sistem rekanan untuk satu layanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientSlotDto {
    /// ID jadwal di sistem rekanan; dikirim sebagai `slot_id` saat memesan (`POST /patient/v1/clinic-lab-registrations`).
    #[schema(example = "slot-20270301-0900")]
    slot_id: String,
    /// Waktu mulai (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:00:00Z")]
    start_at: String,
    /// Waktu selesai (RFC 3339, UTC).
    #[schema(example = "2027-03-01T02:30:00Z")]
    end_at: String,
    /// Zona waktu lokasi rekanan (nama IANA) untuk menampilkan jam dan labelnya, misalnya "WITA" (AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    /// Sisa kuota menurut salinan jadwal terakhir dari rekanan, dikurangi slot yang sedang ditahan pesanan lain yang
    /// belum dibayar (slot yang habis tidak tampil); `null` = rekanan tidak mengirim kuota. Ketersediaan akhir
    /// diperiksa ke sistem rekanan saat memesan (KU-09).
    #[schema(required, example = 3)]
    available_count: Option<i32>,
}

/// Instan sebagai RFC 3339 UTC; `None` bila tidak dapat diformat (tidak terjadi untuk `timestamptz`).
fn rfc3339(t: OffsetDateTime) -> Option<String> {
    t.format(&Rfc3339).ok()
}

impl PatientSlotDto {
    /// `None` bila waktu tidak dapat diformat (pemanggil menjawab galat internal).
    pub(super) fn try_from_slot(s: PatientSlot) -> Option<Self> {
        Some(Self {
            slot_id: s.slot_id,
            start_at: rfc3339(s.start_at)?,
            end_at: rfc3339(s.end_at)?,
            time_zone: s.time_zone,
            available_count: s.available_count,
        })
    }
}

envelope_schema!(
    /// Respons satu halaman jadwal tersedia satu layanan.
    PatientSlotPageEnvelope {
        page: PatientSlotDto,
        PatientSlotPageData
    }
);
