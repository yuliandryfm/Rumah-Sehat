//! DTO pesanan korporat untuk HR (`/v1/corporate/orders*`, `openapi/korporat.json`, CR-047 Paket 2). Tanpa harga:
//! harga terkunci pesanan dibuat Paket 3 (menunggu D1). Tanpa data pribadi.

use super::domain::{CorporateOrderStatus, LocationKind};
use super::service::{HistoryView, OrderDetailView, OrderView};
use crate::modules::catalog::api::PackageKind;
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
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderLocationDto {
    /// Di kantor perusahaan (on-site).
    Onsite,
    /// Di klinik/lab rekanan.
    PartnerSite,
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
    /// Linimasa status, terlama dulu.
    status_history: Vec<CorporateOrderStatusChangeDto>,
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail pesanan korporat.
    CorporateOrderEnvelope {
        data: CorporateOrderDetailDto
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
