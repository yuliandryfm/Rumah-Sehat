//! DTO pesanan korporat untuk HR (`/v1/corporate/orders*`, `/v1/corporate/order-quotes`, `openapi/korporat.json`;
//! CR-047 Paket 2 dan 3). Harga yang keluar hanya harga per peserta, jumlah, PPN, dan total; margin, harga rekanan,
//! dan pembagian PPN tidak pernah ada di respons (AB-13). Tanpa data pribadi.

use super::confirm::QuoteView;
use super::domain::{CorporateOrderStatus, LocationKind};
use super::service::{HistoryView, LockedPriceView, OrderDetailView, OrderView};
use crate::modules::catalog::api::{PackageKind, TaxTreatment};
use crate::modules::corporate::billing::dto::CorporateOrderInvoiceDto;
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Status pesanan korporat (UP-80).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderStatusDto {
    /// Menunggu pembayaran.
    AwaitingPayment,
    /// Lunas, menunggu jadwal.
    PaidAwaitingSchedule,
    /// Terjadwal.
    Scheduled,
    /// Selesai.
    Completed,
    /// Dibatalkan.
    Cancelled,
}

impl From<CorporateOrderStatus> for CorporateOrderStatusDto {
    fn from(s: CorporateOrderStatus) -> Self {
        match s {
            CorporateOrderStatus::AwaitingPayment => Self::AwaitingPayment,
            CorporateOrderStatus::PaidAwaitingSchedule => Self::PaidAwaitingSchedule,
            CorporateOrderStatus::Scheduled => Self::Scheduled,
            CorporateOrderStatus::Completed => Self::Completed,
            CorporateOrderStatus::Cancelled => Self::Cancelled,
        }
    }
}

/// Lokasi pelaksanaan.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderLocationDto {
    /// Di kantor perusahaan (on-site).
    Onsite,
    /// Di klinik/lab rekanan.
    PartnerSite,
}

impl From<CorporateOrderLocationDto> for LocationKind {
    fn from(l: CorporateOrderLocationDto) -> Self {
        match l {
            CorporateOrderLocationDto::Onsite => Self::Onsite,
            CorporateOrderLocationDto::PartnerSite => Self::PartnerSite,
        }
    }
}

impl From<LocationKind> for CorporateOrderLocationDto {
    fn from(l: LocationKind) -> Self {
        match l {
            LocationKind::Onsite => Self::Onsite,
            LocationKind::PartnerSite => Self::PartnerSite,
        }
    }
}

/// Parameter daftar pesanan.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderListParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu pesanan di daftar pesanan perusahaan Anda.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    #[schema(format = DateTime)]
    created_at: String,
    status: CorporateOrderStatusDto,
    /// Nama paket saat ini (jenis layanan di master Ruang Sehat, dibaca langsung; salinan nama saat
    /// konfirmasi menyusul bersama harga terkunci, TD-353).
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    /// Jenis paket korporat; kosong bila jenis layanan itu kemudian dikeluarkan dari katalog korporat.
    package_kind: Option<PackageKind>,
    /// Nama rekanan pelaksana.
    #[schema(example = "Klinik Sehat Sentosa")]
    partner_name: String,
    location_kind: CorporateOrderLocationDto,
    /// Jumlah peserta yang dipesan.
    #[schema(minimum = 1, example = 25)]
    participant_count: i32,
}

/// Satu langkah linimasa status pesanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderStatusChangeDto {
    status: CorporateOrderStatusDto,
    #[schema(format = DateTime)]
    changed_at: String,
}

/// Detail pesanan: ringkasan, alamat on-site, dan linimasa status (versi terlama dulu).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderDetailDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    #[schema(format = DateTime)]
    created_at: String,
    status: CorporateOrderStatusDto,
    /// Nama paket saat ini (jenis layanan di master Ruang Sehat, dibaca langsung; salinan nama saat
    /// konfirmasi menyusul bersama harga terkunci, TD-353).
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    /// Jenis paket korporat; kosong bila jenis layanan itu kemudian dikeluarkan dari katalog korporat.
    package_kind: Option<PackageKind>,
    /// Nama rekanan pelaksana.
    #[schema(example = "Klinik Sehat Sentosa")]
    partner_name: String,
    location_kind: CorporateOrderLocationDto,
    /// Alamat pelaksanaan; hanya untuk lokasi `onsite`.
    #[schema(example = "Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat")]
    onsite_address: Option<String>,
    /// Jumlah peserta yang dipesan.
    #[schema(minimum = 1, example = 25)]
    participant_count: i32,
    /// Harga yang dikunci saat HR mengonfirmasi (AB-81). Selalu ada untuk pesanan yang dibuat lewat konfirmasi.
    price: Option<CorporateOrderLockedPriceDto>,
    /// Invoice berlaku pesanan (terbit saat konfirmasi; setelah koreksi, invoice pengganti). Kosong hanya untuk pesanan
    /// lama sebelum penagihan aktif (US-1906 AC2, US-1909 AC1).
    invoice: Option<CorporateOrderInvoiceDto>,
    /// Linimasa status, terlama dulu.
    status_history: Vec<CorporateOrderStatusChangeDto>,
}

/// Rincian harga yang dikunci saat konfirmasi (US-1906 AC1-AC2, AB-81). PPN sebagai baris terpisah (AB-10a).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderLockedPriceDto {
    /// Waktu harga dihitung (jam server, saat konfirmasi).
    #[schema(format = DateTime)]
    priced_at: String,
    /// Harga per peserta dalam Rupiah (KEPUTUSAN-736).
    #[schema(example = 110000)]
    unit_price_idr: i64,
    /// Peserta minimum paket saat dikunci.
    #[schema(minimum = 1, example = 10)]
    min_participants: i32,
    /// Jumlah peserta yang ditagih = maks(jumlah dipesan, minimum) (KEPUTUSAN-737).
    #[schema(minimum = 1, example = 25)]
    billed_participants: i32,
    /// Jumlah ditagih × harga per peserta.
    #[schema(example = 2750000)]
    subtotal_idr: i64,
    tax_treatment: TaxTreatment,
    /// Tarif PPN dalam basis poin (100 = 1%), dari pengaturan Keuangan.
    #[schema(minimum = 0, maximum = 10000, example = 1100)]
    tax_rate_bp: i32,
    /// Dasar PPN (0 bila bebas PPN).
    #[schema(example = 2750000)]
    tax_base_idr: i64,
    /// Baris "Pajak PPN" dalam Rupiah.
    #[schema(example = 302500)]
    tax_idr: i64,
    /// Subtotal + PPN.
    #[schema(example = 3052500)]
    total_idr: i64,
}

/// Isian ringkasan pesanan (US-1906 AC1). Perusahaan selalu dari sesi; isian lain ditolak.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderQuoteRequest {
    /// `catalog_item_id` paket dari katalog (`GET /v1/corporate/catalog`).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) catalog_item_id: String,
    pub(super) location_kind: CorporateOrderLocationDto,
    /// Alamat pelaksanaan, wajib untuk `onsite` (1-500 karakter) dan tidak diisi untuk `partner_site`.
    #[schema(example = "Jl. Jenderal Sudirman Kav. 1, Jakarta Pusat")]
    pub(super) onsite_address: Option<String>,
    /// Jumlah peserta (1-100.000; di atas maksimal paket ditolak `3121`).
    #[schema(minimum = 1, maximum = 100000, example = 25)]
    pub(super) participant_count: i32,
}

/// Isian konfirmasi pesanan (US-1906 AC2-AC4): isian ringkasan yang sama ditambah rujukan dan versi ringkasan yang
/// disetujui HR.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderConfirmRequest {
    /// `quote_id` dari ringkasan. Konfirmasi ulang dengan `quote_id` dan isian yang sama tidak membuat pesanan kedua
    /// (KU-05); isian berbeda ditolak `3006`.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    pub(super) quote_id: String,
    /// `quote_version` dari ringkasan. Berbeda dari ringkasan terkini = `3123` (harga/ketersediaan berubah).
    pub(super) quote_version: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) catalog_item_id: String,
    pub(super) location_kind: CorporateOrderLocationDto,
    /// Alamat pelaksanaan, wajib untuk `onsite` dan tidak diisi untuk `partner_site`.
    pub(super) onsite_address: Option<String>,
    #[schema(minimum = 1, maximum = 100000, example = 25)]
    pub(super) participant_count: i32,
}

/// Ringkasan pesanan sebelum konfirmasi (US-1906 AC1): harga per peserta, jumlah, PPN sebagai baris terpisah, total.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderQuoteDto {
    /// Rujukan ringkasan, dikirim kembali saat konfirmasi.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    quote_id: String,
    /// Sidik ringkasan (opaque), dikirim kembali saat konfirmasi.
    quote_version: String,
    #[schema(format = DateTime)]
    priced_at: String,
    catalog_item_id: String,
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    package_kind: PackageKind,
    #[schema(example = "Klinik Sehat Sentosa")]
    partner_name: String,
    location_kind: CorporateOrderLocationDto,
    onsite_address: Option<String>,
    /// Jumlah peserta yang dipesan.
    #[schema(minimum = 1, example = 8)]
    participant_count: i32,
    /// Peserta minimum dan maksimum paket.
    #[schema(minimum = 1, example = 10)]
    min_participants: i32,
    #[schema(minimum = 1, example = 50)]
    max_participants: i32,
    /// Jumlah yang ditagih = maks(dipesan, minimum) (KEPUTUSAN-737).
    #[schema(minimum = 1, example = 10)]
    billed_participants: i32,
    /// Tagihan memakai peserta minimum karena jumlah dipesan kurang dari minimum (peringatan sebelum konfirmasi).
    billed_at_minimum: bool,
    #[schema(example = 110000)]
    unit_price_idr: i64,
    #[schema(example = 1100000)]
    subtotal_idr: i64,
    tax_treatment: TaxTreatment,
    #[schema(minimum = 0, maximum = 10000, example = 1100)]
    tax_rate_bp: i32,
    #[schema(example = 1100000)]
    tax_base_idr: i64,
    /// Baris "Pajak PPN".
    #[schema(example = 121000)]
    tax_idr: i64,
    #[schema(example = 1221000)]
    total_idr: i64,
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail pesanan korporat.
    CorporateOrderEnvelope {
        data: CorporateOrderDetailDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan pesanan korporat.
    CorporateOrderQuoteEnvelope {
        data: CorporateOrderQuoteDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons konfirmasi pesanan korporat (pesanan baru).
    CorporateOrderCreatedEnvelope {
        data: CorporateOrderDetailDto,
        created
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar pesanan korporat.
    CorporateOrderListEnvelope {
        page: CorporateOrderSummaryDto,
        CorporateOrderPageData
    }
);

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

impl CorporateOrderSummaryDto {
    pub(super) fn from_view(v: OrderView) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_order_id: v.id.hyphenated().to_string(),
            created_at: ts(v.created_at)?,
            status: v.status.into(),
            service_name: v.service_name,
            package_kind: v.package_kind,
            partner_name: v.partner_name,
            location_kind: v.location_kind.into(),
            participant_count: v.participant_count,
        })
    }
}

impl CorporateOrderDetailDto {
    pub(super) fn from_view(v: OrderDetailView) -> Result<Self, CorporateError> {
        let o = v.order;
        Ok(Self {
            corporate_order_id: o.id.hyphenated().to_string(),
            created_at: ts(o.created_at)?,
            status: o.status.into(),
            service_name: o.service_name,
            package_kind: o.package_kind,
            partner_name: o.partner_name,
            location_kind: o.location_kind.into(),
            onsite_address: o.onsite_address,
            participant_count: o.participant_count,
            price: v
                .price
                .map(CorporateOrderLockedPriceDto::from_view)
                .transpose()?,
            invoice: v
                .invoice
                .map(CorporateOrderInvoiceDto::from_view)
                .transpose()?,
            status_history: v
                .history
                .into_iter()
                .map(|h: HistoryView| {
                    Ok(CorporateOrderStatusChangeDto {
                        status: h.status.into(),
                        changed_at: ts(h.changed_at)?,
                    })
                })
                .collect::<Result<_, CorporateError>>()?,
        })
    }
}

impl CorporateOrderLockedPriceDto {
    fn from_view(p: LockedPriceView) -> Result<Self, CorporateError> {
        Ok(Self {
            priced_at: ts(p.priced_at)?,
            unit_price_idr: p.unit_price_idr,
            min_participants: p.min_participants,
            billed_participants: p.billed_participants,
            subtotal_idr: p.subtotal_idr,
            tax_treatment: p.tax_treatment,
            tax_rate_bp: p.tax_rate_bp,
            tax_base_idr: p.tax_base_idr,
            tax_idr: p.tax_idr,
            total_idr: p.total_idr,
        })
    }
}

impl CorporateOrderQuoteDto {
    pub(super) fn from_view(v: QuoteView) -> Result<Self, CorporateError> {
        let q = v.quote;
        Ok(Self {
            quote_id: v.quote_id.hyphenated().to_string(),
            quote_version: v.quote_version,
            priced_at: ts(q.at)?,
            catalog_item_id: q.offer_id.hyphenated().to_string(),
            billed_at_minimum: q.requested_participants < q.min_participants,
            service_name: q.service_name,
            package_kind: q.package_kind,
            partner_name: q.partner_name,
            location_kind: v.request.location.into(),
            onsite_address: v.request.onsite_address,
            participant_count: v.request.participants,
            min_participants: q.min_participants,
            max_participants: q.max_participants,
            billed_participants: q.billed_participants,
            unit_price_idr: q.unit_price_idr,
            subtotal_idr: q.subtotal_idr,
            tax_treatment: q.tax_treatment,
            tax_rate_bp: q.tax_rate_bp,
            tax_base_idr: q.tax_base_idr,
            tax_idr: q.ppn.tax_idr,
            total_idr: q.total_idr,
        })
    }
}
