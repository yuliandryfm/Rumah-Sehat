//! DTO pesanan korporat untuk HR (`/v1/corporate/orders*`, `/v1/corporate/order-quotes`, `openapi/korporat.json`;
//! CR-047 Paket 2 dan 3). Harga yang keluar hanya harga per peserta, jumlah, PPN, dan total; margin, harga rekanan,
//! dan pembagian PPN tidak pernah ada di respons (AB-13). Tanpa data pribadi.

use super::backoffice::{
    BackofficeOrderDetailView, BackofficeOrderView, PartnerForwarding, PartnerIntegrationStatus,
};
use super::confirm::QuoteView;
use super::domain::{CorporateOrderStatus, LocationKind};
use super::participants::{
    InvitationCounts, OrderParticipantItem, OrderParticipantPage, PreviewItem, PreviewView,
};
use super::patient_services::PatientServiceView;
use super::schedule::ScheduleView;
use super::schedule_change::{RescheduleReason, ScheduleChangeView};
use super::selection::{CountStatus, Selection};
use super::service::{
    HistoryView, LockedPriceView, OrderDetailView, OrderListItem, OrderListPage, OrderStatusCounts,
};
use crate::modules::catalog::api::{PackageKind, PartyTax, TaxTreatment};
use crate::modules::corporate::billing::dto::CorporateOrderInvoiceDto;
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::invitation::domain::{HrInvitationFilter, HrInvitationStatus};
use crate::modules::corporate::invitation::dto::CorporateInvitationDto;
use crate::modules::integration_gateway::api::PartnerDeliveryIssue;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::{IntoParams, ToSchema};

/// Status pesanan korporat (UP-80).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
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
    /// Ditutup manual (US-1925 AC9): pesanan sesudah bayar yang diselesaikan di luar aplikasi; tidak dapat dijadwalkan
    /// atau dibatalkan. Alasan internal Keuangan tidak ditampilkan ke HR.
    ClosedManually,
}

impl From<CorporateOrderStatus> for CorporateOrderStatusDto {
    fn from(s: CorporateOrderStatus) -> Self {
        match s {
            CorporateOrderStatus::AwaitingPayment => Self::AwaitingPayment,
            CorporateOrderStatus::PaidAwaitingSchedule => Self::PaidAwaitingSchedule,
            CorporateOrderStatus::Scheduled => Self::Scheduled,
            CorporateOrderStatus::Completed => Self::Completed,
            CorporateOrderStatus::Cancelled => Self::Cancelled,
            CorporateOrderStatus::ClosedManually => Self::ClosedManually,
        }
    }
}

impl From<CorporateOrderStatusDto> for CorporateOrderStatus {
    fn from(s: CorporateOrderStatusDto) -> Self {
        match s {
            CorporateOrderStatusDto::AwaitingPayment => Self::AwaitingPayment,
            CorporateOrderStatusDto::PaidAwaitingSchedule => Self::PaidAwaitingSchedule,
            CorporateOrderStatusDto::Scheduled => Self::Scheduled,
            CorporateOrderStatusDto::Completed => Self::Completed,
            CorporateOrderStatusDto::Cancelled => Self::Cancelled,
            CorporateOrderStatusDto::ClosedManually => Self::ClosedManually,
        }
    }
}

/// Lokasi pelaksanaan.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateOrderLocationDto {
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

/// Parameter daftar peserta beku pesanan (TD-1360): halaman kursor ditambah saringan status undangan.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderParticipantListParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque, hanya berlaku untuk pesanan yang sama; TD-2240).
    /// Pakai saringan `invitation_status` yang sama di setiap halaman.
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
    /// Hanya peserta dengan status undangan ini; `needs_action` = Perlu tindakan (gagal kirim dan kedaluwarsa).
    /// Kosong = semua peserta.
    #[param(inline)]
    pub(super) invitation_status: Option<CorporateInvitationStatusFilter>,
}

/// Saringan status undangan daftar peserta pesanan (TD-1360): satu status undangan HR, atau `needs_action`.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateInvitationStatusFilter {
    /// Perlu tindakan: gagal kirim atau kedaluwarsa tanpa jawaban.
    NeedsAction,
    NotSent,
    NoEmail,
    Queued,
    Sent,
    Expired,
    SendFailed,
    Accepted,
    Declined,
    Cancelled,
}

impl From<CorporateInvitationStatusFilter> for HrInvitationFilter {
    fn from(f: CorporateInvitationStatusFilter) -> Self {
        use CorporateInvitationStatusFilter as F;
        use HrInvitationStatus as H;
        match f {
            F::NeedsAction => Self::NeedsAction,
            F::NotSent => Self::Status(H::NotSent),
            F::NoEmail => Self::Status(H::NoEmail),
            F::Queued => Self::Status(H::Queued),
            F::Sent => Self::Status(H::Sent),
            F::Expired => Self::Status(H::Expired),
            F::SendFailed => Self::Status(H::SendFailed),
            F::Accepted => Self::Status(H::Accepted),
            F::Declined => Self::Status(H::Declined),
            F::Cancelled => Self::Status(H::Cancelled),
        }
    }
}

/// Parameter daftar pesanan HR (TD-910, TD-854): halaman kursor ditambah saringan status dan pencarian nomor pesanan.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderSearchParams {
    /// Saring menurut status terkini (tab status, TD-854); kosong = semua status. Dapat digabung dengan `q`.
    pub(super) status: Option<CorporateOrderStatusDto>,
    /// Cari nomor pesanan, penuh atau sebagian (mis. `PK-261220-7K3QXP` atau `7K3QXP`), tanpa membedakan huruf besar
    /// dan kecil; 1-16 karakter huruf, angka, atau tanda hubung setelah spasi di tepi dibuang. Kosong = semua pesanan.
    /// Pesanan tanpa nomor tidak pernah cocok.
    #[param(max_length = 16, example = "7K3QXP")]
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu pesanan di daftar pesanan satu perusahaan (HR untuk perusahaannya; Verifikator di panel Daftar perusahaan,
/// US-1916 AC1). Tanpa harga, alamat on-site, dan data peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    /// Nomor pesanan yang dibaca manusia (`PK-YYMMDD-XXXXXX`, TD-573). Kosong hanya untuk pesanan lama tanpa nomor.
    #[schema(
        example = "PK-261220-7K3QXP",
        pattern = "^PK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$"
    )]
    order_number: Option<String>,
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
    /// Saat mulai pelaksanaan menurut jadwal berlaku (RFC 3339) bila pesanan sudah dijadwalkan; kosong bila belum.
    /// Ditampilkan dalam zona `schedule_time_zone` (AB-40).
    #[schema(format = DateTime, example = "2027-01-20T01:00:00Z")]
    schedule_starts_at: Option<String>,
    /// Zona waktu lokasi jadwal (nama IANA, mis. `Asia/Makassar`) bila pesanan sudah dijadwalkan.
    #[schema(example = "Asia/Makassar")]
    schedule_time_zone: Option<String>,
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
    /// Nomor pesanan yang dibaca manusia (`PK-YYMMDD-XXXXXX`, TD-573). Kosong hanya untuk pesanan lama tanpa nomor.
    #[schema(
        example = "PK-261220-7K3QXP",
        pattern = "^PK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$"
    )]
    order_number: Option<String>,
    /// `catalog_item_id` paket yang dipesan; dipakai wizard untuk mengisi ulang pesanan pengganti (US-1920 AC2). Paket
    /// itu bisa saja tidak lagi tersedia di katalog perusahaan.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    catalog_item_id: String,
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
    /// Pilihan peserta saat konfirmasi (CR-051 P4, US-1906 AC2). Kosong untuk pesanan sebelum CR-051 yang tidak punya
    /// daftar peserta beku (KEPUTUSAN-1427).
    participant_selection: Option<CorporateOrderParticipantSelectionDto>,
    /// Jadwal pelaksanaan berlaku (US-1911 AC1); kosong selama pesanan belum Terjadwal.
    schedule: Option<CorporateOrderScheduleDto>,
    /// Perubahan jadwal oleh Ruang Sehat, terlama dulu (KEPUTUSAN-1791): tampil sebagai "Jadwal diubah" di linimasa.
    /// Tanpa sebab perubahan (catatan internal).
    schedule_changes: Vec<CorporateOrderScheduleChangeDto>,
    /// Linimasa status, terlama dulu.
    status_history: Vec<CorporateOrderStatusChangeDto>,
}

/// Satu perubahan jadwal pesanan korporat (KEPUTUSAN-1791), tanpa sebab.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderScheduleChangeDto {
    /// Revisi jadwal sesudah perubahan ini (1, 2, ...).
    #[schema(minimum = 1, example = 1)]
    revision: i32,
    /// Saat jadwal diubah.
    #[schema(format = DateTime)]
    changed_at: String,
    /// Waktu mulai baru (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-27T01:00:00Z")]
    starts_at: String,
    /// Waktu mulai sebelum perubahan (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-20T01:00:00Z")]
    previous_starts_at: String,
    /// Zona waktu lokasi rekanan saat perubahan (nama IANA, AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
}

impl CorporateOrderScheduleChangeDto {
    fn from_view(v: &ScheduleChangeView) -> Result<Self, CorporateError> {
        Ok(Self {
            revision: v.revision,
            changed_at: ts(v.changed_at)?,
            starts_at: ts(v.starts_at)?,
            previous_starts_at: ts(v.previous_starts_at)?,
            time_zone: v.time_zone.clone(),
        })
    }
}

/// Sebab perubahan jadwal (KEPUTUSAN-1791).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderRescheduleReasonDto {
    /// Klinik pelaksana menolak atau tidak dapat melaksanakan pada jadwal itu.
    ClinicDeclined,
    /// Perusahaan (HR) meminta jadwal ulang.
    CompanyRequest,
}

impl From<CorporateOrderRescheduleReasonDto> for RescheduleReason {
    fn from(r: CorporateOrderRescheduleReasonDto) -> Self {
        match r {
            CorporateOrderRescheduleReasonDto::ClinicDeclined => Self::ClinicDeclined,
            CorporateOrderRescheduleReasonDto::CompanyRequest => Self::CompanyRequest,
        }
    }
}

impl From<RescheduleReason> for CorporateOrderRescheduleReasonDto {
    fn from(r: RescheduleReason) -> Self {
        match r {
            RescheduleReason::ClinicDeclined => Self::ClinicDeclined,
            RescheduleReason::CompanyRequest => Self::CompanyRequest,
        }
    }
}

/// Permintaan perubahan jadwal pesanan Terjadwal oleh Layanan Pelanggan (KEPUTUSAN-1791).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderRescheduleRequest {
    /// Waktu mulai baru (RFC 3339 dengan offset, mis. `2027-01-27T09:00:00+08:00`), wajib setelah saat ini dan berbeda
    /// dari jadwal berlaku.
    #[schema(format = DateTime, example = "2027-01-27T09:00:00+08:00")]
    pub(super) starts_at: String,
    pub(super) reason_code: CorporateOrderRescheduleReasonDto,
    /// `schedule.revision` yang sedang dilihat (0 = jadwal awal). Jadwal yang sudah diubah orang lain = `409` `3005`;
    /// permintaan yang sama persis dikirim ulang = `200` tanpa perubahan baru.
    #[schema(minimum = 0, example = 0)]
    pub(super) expected_revision: i32,
}

/// Satu perubahan jadwal di backoffice, termasuk sebabnya (catatan internal Layanan Pelanggan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeCorporateOrderScheduleChangeDto {
    /// Revisi jadwal sesudah perubahan ini (1, 2, ...).
    #[schema(minimum = 1, example = 1)]
    revision: i32,
    /// Saat jadwal diubah.
    #[schema(format = DateTime)]
    changed_at: String,
    /// Waktu mulai baru (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-27T01:00:00Z")]
    starts_at: String,
    /// Waktu mulai sebelum perubahan (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-20T01:00:00Z")]
    previous_starts_at: String,
    /// Zona waktu lokasi rekanan saat perubahan (nama IANA, AB-40).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    reason_code: CorporateOrderRescheduleReasonDto,
}

impl BackofficeCorporateOrderScheduleChangeDto {
    fn from_view(v: &ScheduleChangeView) -> Result<Self, CorporateError> {
        let c = CorporateOrderScheduleChangeDto::from_view(v)?;
        Ok(Self {
            revision: c.revision,
            changed_at: c.changed_at,
            starts_at: c.starts_at,
            previous_starts_at: c.previous_starts_at,
            time_zone: c.time_zone,
            reason_code: v.reason.into(),
        })
    }
}

/// Jadwal pelaksanaan pesanan korporat (US-1911 AC1, AB-40). Jam ditampilkan dalam zona waktu `time_zone` dengan label
/// zonanya (mis. "10.00 WITA").
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderScheduleDto {
    /// Saat mulai pelaksanaan (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-20T01:00:00Z")]
    starts_at: String,
    /// Zona waktu lokasi rekanan pelaksana (nama IANA: `Asia/Jakarta` WIB, `Asia/Makassar` WITA, `Asia/Jayapura` WIT).
    #[schema(example = "Asia/Makassar")]
    time_zone: String,
    /// Alamat pelaksanaan: alamat on-site pesanan, atau alamat rekanan untuk lokasi di rekanan.
    #[schema(example = "Jl. Contoh Raya No. 10, Denpasar, Bali")]
    location_address: String,
    /// Saat jadwal pertama kali ditetapkan.
    #[schema(format = DateTime)]
    scheduled_at: String,
    /// Revisi jadwal berlaku: 0 = jadwal awal, 1, 2, ... = sesudah diubah Ruang Sehat (KEPUTUSAN-1791).
    #[schema(minimum = 0, example = 0)]
    revision: i32,
    /// Saat jadwal terakhir diubah; kosong bila belum pernah diubah.
    #[schema(format = DateTime)]
    changed_at: Option<String>,
}

impl CorporateOrderScheduleDto {
    pub(super) fn from_view(v: ScheduleView) -> Result<Self, CorporateError> {
        Ok(Self {
            starts_at: ts(v.starts_at)?,
            time_zone: v.time_zone,
            location_address: v.location_address,
            scheduled_at: ts(v.scheduled_at)?,
            revision: v.revision,
            changed_at: v.changed_at.map(ts).transpose()?,
        })
    }
}

/// Permintaan penetapan jadwal pesanan korporat oleh admin Ruang Sehat (US-1911 AC1).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderScheduleRequest {
    /// Saat mulai pelaksanaan (RFC 3339 dengan offset, mis. `2027-01-20T09:00:00+08:00`), wajib setelah saat ini. Jadwal
    /// ditampilkan dalam zona waktu rekanan pelaksana (AB-40).
    #[schema(format = DateTime, example = "2027-01-20T09:00:00+08:00")]
    pub(super) starts_at: String,
}

/// Hasil penetapan jadwal.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderScheduledDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    status: CorporateOrderStatusDto,
    schedule: CorporateOrderScheduleDto,
}

impl CorporateOrderScheduledDto {
    pub(super) fn new(order_id: foundation::Uuid, v: ScheduleView) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_order_id: order_id.hyphenated().to_string(),
            status: CorporateOrderStatus::Scheduled.into(),
            schedule: CorporateOrderScheduleDto::from_view(v)?,
        })
    }
}

/// Status integrasi klinik pelaksana (DD A5.1, US-1405).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PartnerIntegrationStatusDto {
    /// Belum.
    NotStarted,
    /// Uji.
    Testing,
    /// Aktif.
    Active,
    /// Terganggu.
    Disrupted,
    /// Nonaktif.
    Inactive,
}

impl From<PartnerIntegrationStatus> for PartnerIntegrationStatusDto {
    fn from(s: PartnerIntegrationStatus) -> Self {
        match s {
            PartnerIntegrationStatus::NotStarted => Self::NotStarted,
            PartnerIntegrationStatus::Testing => Self::Testing,
            PartnerIntegrationStatus::Active => Self::Active,
            PartnerIntegrationStatus::Disrupted => Self::Disrupted,
            PartnerIntegrationStatus::Inactive => Self::Inactive,
        }
    }
}

/// Integrasi klinik pelaksana saat dibaca (TD-740(f)).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderPartnerIntegrationDto {
    status: PartnerIntegrationStatusDto,
    /// Klinik punya URL webhook aktif dan klien integrasi aktif (syarat pesanan ditulis ke antrean kirim).
    outbound_configured: bool,
    /// `true` hanya bila integrasi klinik Aktif DAN `outbound_configured`: pesanan diteruskan otomatis ke sistem klinik.
    /// `false`: pesanan TIDAK diteruskan otomatis ke sistem klinik.
    forwarded_automatically: bool,
}

impl From<PartnerForwarding> for CorporateOrderPartnerIntegrationDto {
    fn from(f: PartnerForwarding) -> Self {
        Self {
            status: f.status.into(),
            outbound_configured: f.configured,
            forwarded_automatically: f.forwards_automatically(),
        }
    }
}

/// Parameter daftar pesanan korporat backoffice.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeCorporateOrderListParams {
    /// Saring menurut status terkini (mis. `paid_awaiting_schedule` untuk pesanan yang menunggu jadwal); kosong = semua.
    pub(super) status: Option<CorporateOrderStatusDto>,
    /// Cari nomor pesanan, penuh atau sebagian (mis. `PK-261220-7K3QXP` atau `7K3QXP`), tanpa membedakan huruf besar
    /// dan kecil; 1-16 karakter huruf, angka, atau tanda hubung setelah spasi di tepi dibuang. Kosong = semua pesanan.
    /// Pesanan tanpa nomor tidak pernah cocok (TD-850, sama dengan TD-910 di sisi HR).
    #[param(max_length = 16, example = "7K3QXP")]
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu pesanan korporat di backoffice (semua perusahaan). Tanpa harga, invoice, dan data peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeCorporateOrderSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    /// Nomor pesanan yang dibaca manusia (`PK-YYMMDD-XXXXXX`, TD-573). Kosong hanya untuk pesanan lama tanpa nomor.
    #[schema(
        example = "PK-261220-7K3QXP",
        pattern = "^PK-[0-9]{6}-[0-9A-HJKMNP-TV-Z]{6}$"
    )]
    order_number: Option<String>,
    #[schema(format = DateTime)]
    created_at: String,
    status: CorporateOrderStatusDto,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    corporate_client_id: String,
    /// Nama legal perusahaan pemesan saat ini.
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    /// Nama paket (salinan saat konfirmasi).
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    package_kind: Option<PackageKind>,
    /// Nama klinik pelaksana (salinan saat konfirmasi).
    #[schema(example = "Klinik Sehat Sentosa")]
    partner_name: String,
    location_kind: CorporateOrderLocationDto,
    /// Alamat pelaksanaan; hanya untuk lokasi `onsite`.
    #[schema(example = "Jl. Contoh Raya No. 10, Jakarta Pusat")]
    onsite_address: Option<String>,
    /// Jumlah peserta yang dipesan.
    #[schema(minimum = 1, example = 25)]
    participant_count: i32,
    partner_integration: CorporateOrderPartnerIntegrationDto,
    /// Saat mulai pelaksanaan bila sudah dijadwalkan (RFC 3339).
    #[schema(format = DateTime)]
    schedule_starts_at: Option<String>,
    /// Zona waktu jadwal (nama IANA) bila sudah dijadwalkan.
    #[schema(example = "Asia/Makassar")]
    schedule_time_zone: Option<String>,
    /// Pesan terakhir pesanan ini ke sistem klinik bermasalah: perlu tindak lanjut manual Layanan Pelanggan (hubungi
    /// klinik dan HR, ubah jadwal, atau minta Keuangan menutup pesanan). Kosong = tidak ada masalah penerusan.
    forwarding_issue: Option<CorporateOrderForwardingIssueDto>,
}

/// Masalah penerusan pesanan ke sistem klinik (ADR-014 butir 4; US-1917 AC2, TD-740(a)).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderForwardingIssueDto {
    /// Masih dicoba ulang, tetapi sudah gagal terus sedikitnya 30 menit (termasuk klinik menolak pesan).
    DeliveryFailing,
    /// Dihentikan tanpa diterima klinik (mis. tidak diterima sampai jadwal mulai).
    DeliveryAbandoned,
}

impl From<PartnerDeliveryIssue> for CorporateOrderForwardingIssueDto {
    fn from(i: PartnerDeliveryIssue) -> Self {
        match i {
            PartnerDeliveryIssue::Failing => Self::DeliveryFailing,
            PartnerDeliveryIssue::Abandoned => Self::DeliveryAbandoned,
        }
    }
}

impl BackofficeCorporateOrderSummaryDto {
    pub(super) fn from_view(v: BackofficeOrderView) -> Result<Self, CorporateError> {
        let o = v.order;
        let (schedule_starts_at, schedule_time_zone) = match v.schedule {
            Some(s) => (Some(ts(s.starts_at)?), Some(s.time_zone)),
            None => (None, None),
        };
        Ok(Self {
            corporate_order_id: o.id.hyphenated().to_string(),
            order_number: o.order_number,
            created_at: ts(o.created_at)?,
            status: o.status.into(),
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            company_legal_name: v.company_legal_name,
            service_name: o.service_name,
            package_kind: o.package_kind,
            partner_name: o.partner_name,
            location_kind: o.location_kind.into(),
            onsite_address: o.onsite_address,
            participant_count: o.participant_count,
            partner_integration: v.integration.into(),
            schedule_starts_at,
            schedule_time_zone,
            forwarding_issue: v.delivery_issue.map(Into::into),
        })
    }
}

/// Detail pesanan korporat di backoffice: ringkasan, zona waktu klinik untuk isian jadwal, jadwal, dan linimasa.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeCorporateOrderDetailDto {
    order: BackofficeCorporateOrderSummaryDto,
    /// Zona waktu klinik pelaksana saat ini (nama IANA, AB-40); jadwal baru ditetapkan dan ditampilkan di zona ini.
    #[schema(example = "Asia/Makassar")]
    partner_time_zone: String,
    /// Jadwal pelaksanaan berlaku; kosong selama pesanan belum Terjadwal.
    schedule: Option<CorporateOrderScheduleDto>,
    /// Perubahan jadwal beserta sebabnya, terlama dulu (KEPUTUSAN-1791).
    schedule_changes: Vec<BackofficeCorporateOrderScheduleChangeDto>,
    /// Linimasa status, terlama dulu.
    status_history: Vec<CorporateOrderStatusChangeDto>,
}

impl BackofficeCorporateOrderDetailDto {
    pub(super) fn from_view(v: BackofficeOrderDetailView) -> Result<Self, CorporateError> {
        Ok(Self {
            schedule_changes: v
                .schedule_changes
                .iter()
                .map(BackofficeCorporateOrderScheduleChangeDto::from_view)
                .collect::<Result<_, CorporateError>>()?,
            order: BackofficeCorporateOrderSummaryDto::from_view(v.summary)?,
            partner_time_zone: v.partner_time_zone,
            schedule: v
                .schedule
                .map(CorporateOrderScheduleDto::from_view)
                .transpose()?,
            status_history: v
                .history
                .into_iter()
                .map(|h| {
                    Ok(CorporateOrderStatusChangeDto {
                        status: h.status.into(),
                        changed_at: ts(h.changed_at)?,
                    })
                })
                .collect::<Result<_, CorporateError>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar pesanan korporat backoffice.
    BackofficeCorporateOrderListEnvelope {
        page: BackofficeCorporateOrderSummaryDto,
        BackofficeCorporateOrderPageData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons detail pesanan korporat backoffice.
    BackofficeCorporateOrderDetailEnvelope {
        data: BackofficeCorporateOrderDetailDto
    }
);

/// Parameter daftar layanan korporat peserta.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct PatientCorporateServiceListParams {
    /// Kursor halaman berikutnya dari `meta.next_cursor`.
    pub(super) cursor: Option<String>,
    /// Jumlah item per halaman (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu layanan korporat yang ditautkan peserta (US-1911 AC3): perusahaan, paket, rekanan, status, dan jadwal.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PatientCorporateServiceDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    /// Saat peserta menautkan undangan.
    #[schema(format = DateTime)]
    linked_at: String,
    /// Nama perusahaan pemesan.
    #[schema(example = "PT Contoh Sejahtera")]
    company_name: String,
    /// Nama paket saat pesanan dikonfirmasi.
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    /// Nama rekanan pelaksana saat pesanan dikonfirmasi.
    #[schema(example = "Klinik Contoh Sehat")]
    partner_name: String,
    status: CorporateOrderStatusDto,
    location_kind: CorporateOrderLocationDto,
    /// Jadwal pelaksanaan; kosong selama belum dijadwalkan.
    schedule: Option<CorporateOrderScheduleDto>,
}

impl PatientCorporateServiceDto {
    pub(super) fn from_view(v: PatientServiceView) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_order_id: v.order_id.hyphenated().to_string(),
            linked_at: ts(v.linked_at)?,
            company_name: v.company_name,
            service_name: v.service_name,
            partner_name: v.partner_name,
            status: v.status.into(),
            location_kind: v.location_kind.into(),
            schedule: v
                .schedule
                .map(CorporateOrderScheduleDto::from_view)
                .transpose()?,
        })
    }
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

/// Pilihan peserta pesanan saat konfirmasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderParticipantSelectionDto {
    /// `all_participants` = semua peserta aktif perusahaan saat konfirmasi; `groups` = gabungan anggota grup terpilih.
    kind: CorporateOrderParticipantSelectionKind,
    /// Grup terpilih dengan nama saat konfirmasi (kosong untuk `all_participants`), urut nama.
    groups: Vec<CorporateOrderGroupRefDto>,
}

/// Jenis pilihan peserta pesanan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderParticipantSelectionKind {
    /// Semua peserta aktif perusahaan.
    AllParticipants,
    /// Gabungan anggota grup terpilih.
    Groups,
}

/// Grup yang dipilih untuk pesanan, dengan nama saat konfirmasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderGroupRefDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_group_id: String,
    #[schema(example = "Divisi Operasional")]
    name: String,
}

/// Isian ringkasan pesanan (US-1906 AC1, CR-051 P4). Perusahaan selalu dari sesi; isian lain ditolak, termasuk jumlah
/// peserta (dihitung server dari pilihan peserta, AC1d).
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
    /// Grup peserta terpilih (1-50 ID). Tepat salah satu dari ini atau `all_participants: true`.
    pub(super) participant_group_ids: Option<Vec<String>>,
    /// `true` = semua peserta aktif perusahaan (pilihan bawaan "Semua peserta").
    pub(super) all_participants: Option<bool>,
    /// `participant_set_version` dari pratinjau. Daftar peserta berubah sejak pratinjau = `3131`.
    pub(super) participant_set_version: String,
}

/// Isian pratinjau peserta pesanan (US-1906 AC1b, AC1c, AC1e).
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct CorporateOrderParticipantPreviewRequest {
    /// `catalog_item_id` paket dari katalog; minimal dan maksimal peserta diambil dari paket ini.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) catalog_item_id: String,
    /// Grup peserta terpilih (1-50 ID). Tepat salah satu dari ini atau `all_participants: true`.
    pub(super) participant_group_ids: Option<Vec<String>>,
    /// `true` = semua peserta aktif perusahaan.
    pub(super) all_participants: Option<bool>,
    /// Cursor dari `next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah peserta per halaman (1-100, bawaan 20).
    #[schema(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Penanda jumlah peserta terhadap kapasitas paket.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateOrderCountStatusDto {
    /// Kurang dari minimal: tetap dapat dipesan, ditagih sebanyak minimal.
    BelowMinimum,
    /// Di antara minimal dan maksimal.
    WithinRange,
    /// Lebih dari maksimal: ringkasan ditolak `3121`.
    AboveMaximum,
}

impl From<CountStatus> for CorporateOrderCountStatusDto {
    fn from(s: CountStatus) -> Self {
        match s {
            CountStatus::BelowMinimum => Self::BelowMinimum,
            CountStatus::WithinRange => Self::WithinRange,
            CountStatus::AboveMaximum => Self::AboveMaximum,
        }
    }
}

/// Grup terpilih di pratinjau.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderPreviewGroupDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_group_id: String,
    #[schema(example = "Divisi Operasional")]
    name: String,
    /// Anggota aktif grup.
    #[schema(minimum = 0, example = 12)]
    member_count: i64,
}

/// Satu peserta di pratinjau; kontak tersamar.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderPreviewParticipantDto {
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
    /// Grup asal: grup terpilih yang memuat orang ini (untuk "Semua peserta": semua grup aktifnya), urut nama.
    group_names: Vec<String>,
}

/// Pratinjau gabungan peserta (US-1906 AC1b): total orang unik, penanda minimal/maksimal, sidik himpunan, dan satu
/// halaman daftar urut nama.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderParticipantPreviewDto {
    /// Sidik himpunan peserta (opaque), dikirim kembali di ringkasan dan konfirmasi.
    participant_set_version: String,
    /// Jumlah orang unik (orang di dua grup dihitung sekali).
    #[schema(minimum = 1, example = 25)]
    participant_count: i64,
    #[schema(minimum = 1, example = 10)]
    min_participants: i32,
    #[schema(minimum = 1, example = 50)]
    max_participants: i32,
    count_status: CorporateOrderCountStatusDto,
    /// Grup terpilih (kosong untuk semua peserta), urut nama.
    groups: Vec<CorporateOrderPreviewGroupDto>,
    /// Satu halaman peserta, urut nama.
    items: Vec<CorporateOrderPreviewParticipantDto>,
    /// Cursor halaman berikutnya; kosong bila tidak ada.
    next_cursor: Option<String>,
    has_more: bool,
}

/// Satu peserta di daftar beku pesanan; kontak tersamar.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderParticipantDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_participant_id: String,
    /// Nama peserta saat konfirmasi; `null` bila peserta tidak lagi terdaftar (`registered: false`).
    #[schema(required, example = "Budi Santoso")]
    full_name: Option<String>,
    #[schema(example = "b***@contoh.co.id")]
    email_masked: Option<String>,
    #[schema(example = "****7788")]
    phone_masked: Option<String>,
    #[schema(example = "KRY-001")]
    employee_number: Option<String>,
    /// `false` = data peserta sudah dihapus atau dianonimkan: tampilkan "Peserta tidak lagi terdaftar" tanpa nama,
    /// kontak, nomor induk, maupun aksi undangan (KEPUTUSAN-3106). Nama, kontak tersamar, dan nomor induk `null`;
    /// `invitation.resend_available` selalu `false`.
    #[schema(example = true)]
    registered: bool,
    /// Status undangan peserta (US-1908). Tanpa data akun pasien.
    invitation: CorporateInvitationDto,
}

/// Jumlah peserta seluruh pesanan per status undangan (TD-1360). Tidak dipengaruhi saringan maupun halaman; jumlah
/// semua status = `total`.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvitationCountsDto {
    /// Semua peserta beku pesanan.
    #[schema(minimum = 0, example = 25)]
    total: i64,
    /// Perlu tindakan: `send_failed` + `expired`.
    #[schema(minimum = 0, example = 3)]
    needs_action: i64,
    #[schema(minimum = 0, example = 0)]
    not_sent: i64,
    #[schema(minimum = 0, example = 1)]
    no_email: i64,
    #[schema(minimum = 0, example = 0)]
    queued: i64,
    #[schema(minimum = 0, example = 8)]
    sent: i64,
    #[schema(minimum = 0, example = 1)]
    expired: i64,
    #[schema(minimum = 0, example = 2)]
    send_failed: i64,
    #[schema(minimum = 0, example = 12)]
    accepted: i64,
    #[schema(minimum = 0, example = 1)]
    declined: i64,
    #[schema(minimum = 0, example = 0)]
    cancelled: i64,
}

impl From<&InvitationCounts> for CorporateInvitationCountsDto {
    fn from(c: &InvitationCounts) -> Self {
        use HrInvitationStatus as H;
        Self {
            total: c.total,
            needs_action: c.needs_action(),
            not_sent: c.get(H::NotSent),
            no_email: c.get(H::NoEmail),
            queued: c.get(H::Queued),
            sent: c.get(H::Sent),
            expired: c.get(H::Expired),
            send_failed: c.get(H::SendFailed),
            accepted: c.get(H::Accepted),
            declined: c.get(H::Declined),
            cancelled: c.get(H::Cancelled),
        }
    }
}

/// Satu halaman peserta beku pesanan (urut nama, sesudah saringan) dan ringkasan jumlah status undangan seluruh
/// pesanan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderParticipantPageDto {
    items: Vec<CorporateOrderParticipantDto>,
    /// Cursor halaman berikutnya; `null` bila tidak ada.
    #[schema(required)]
    next_cursor: Option<String>,
    /// Apakah masih ada data setelah halaman ini.
    has_more: bool,
    /// Jumlah peserta seluruh pesanan per status undangan. Hanya ada di halaman pertama (tanpa `cursor`); halaman
    /// lanjutan tidak memuat field ini dan klien memakai jumlah dari halaman pertama (TD-2762).
    #[serde(skip_serializing_if = "Option::is_none")]
    invitation_counts: Option<CorporateInvitationCountsDto>,
}

impl CorporateOrderParticipantPageDto {
    pub(super) fn from_page(p: OrderParticipantPage) -> Result<Self, CorporateError> {
        let invitation_counts = p.counts.as_ref().map(CorporateInvitationCountsDto::from);
        Ok(Self {
            items: p
                .items
                .into_iter()
                .map(CorporateOrderParticipantDto::from_item)
                .collect::<Result<_, _>>()?,
            next_cursor: p.meta.next_cursor,
            has_more: p.meta.has_more,
            invitation_counts,
        })
    }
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
    /// Pilihan peserta yang sama dengan ringkasan.
    pub(super) participant_group_ids: Option<Vec<String>>,
    pub(super) all_participants: Option<bool>,
    /// `participant_set_version` yang sama dengan ringkasan; daftar peserta berubah = `3131`.
    pub(super) participant_set_version: String,
}

/// Ringkasan pesanan sebelum konfirmasi (US-1906 AC1): harga per peserta, jumlah, PPN sebagai baris terpisah, total;
/// sejak CR-057 juga rincian harga klinik, biaya platform, PPN per pihak, dan penerbit (sama dengan invoice).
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
    /// Jumlah peserta (orang unik dari pilihan peserta, dihitung server).
    #[schema(minimum = 1, example = 8)]
    participant_count: i32,
    /// Sidik himpunan peserta yang dipakai ringkasan.
    participant_set_version: String,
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
    /// Nama badan klinik pelaksana, penerbit invoice (CR-057, KEPUTUSAN-1624).
    #[schema(example = "PT Klinik Sehat Sentosa")]
    issuer_name: String,
    /// Harga klinik per peserta (rincian sama dengan invoice; pengecualian korporat AB-13, KEPUTUSAN-1624).
    #[schema(example = 100000)]
    partner_unit_price_idr: i64,
    /// Biaya platform Ruang Sehat per peserta (= harga per peserta - harga klinik).
    #[schema(example = 10000)]
    platform_fee_unit_idr: i64,
    /// PPN bagian klinik (atas harga klinik × jumlah ditagih).
    partner_tax: CorporateQuoteTaxLineDto,
    /// PPN bagian Ruang Sehat (atas biaya platform × jumlah ditagih).
    platform_tax: CorporateQuoteTaxLineDto,
}

/// Status satu baris PPN per pihak di ringkasan HR (CR-057, US-1906 AC1, ADR-036 butir 3). Netral: HR tidak melihat
/// alasan PPN tidak dikenakan (status PKP pihak atau pembebasan adalah data internal; review B-1 CR-057 Paket 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateQuoteTaxStatus {
    /// Dikenakan (nominal boleh 0 bila tarif 0).
    Charged,
    /// Tidak dikenakan, apa pun alasannya.
    NotCharged,
}

/// Satu baris PPN per pihak. Tanpa NPWP dan ID profil (data internal).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateQuoteTaxLineDto {
    status: CorporateQuoteTaxStatus,
    /// Dasar PPN pihak ini (0 bila tidak dipungut).
    #[schema(example = 1000000)]
    tax_base_idr: i64,
    #[schema(example = 110000)]
    tax_idr: i64,
}

impl CorporateQuoteTaxLineDto {
    fn from_party(p: &PartyTax) -> Self {
        // Bukan PKP dan dibebaskan sengaja dipetakan sama (B-1): status PKP tidak boleh dapat disimpulkan HR.
        let status = if p.applies() {
            CorporateQuoteTaxStatus::Charged
        } else {
            CorporateQuoteTaxStatus::NotCharged
        };
        Self {
            status,
            tax_base_idr: p.tax_base_idr,
            tax_idr: p.tax_idr,
        }
    }
}

/// Jumlah pesanan seluruh perusahaan per status UP-80 (tab status daftar pesanan HR, TD-854). Tidak dipengaruhi
/// saringan status, pencarian nomor, maupun halaman; jumlah semua status = `total`.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderStatusCountsDto {
    /// Semua pesanan perusahaan.
    #[schema(minimum = 0, example = 24)]
    total: i64,
    #[schema(minimum = 0, example = 3)]
    awaiting_payment: i64,
    #[schema(minimum = 0, example = 2)]
    paid_awaiting_schedule: i64,
    #[schema(minimum = 0, example = 4)]
    scheduled: i64,
    #[schema(minimum = 0, example = 14)]
    completed: i64,
    #[schema(minimum = 0, example = 1)]
    cancelled: i64,
    /// Ditutup manual (US-1925 AC9).
    #[schema(minimum = 0, example = 0)]
    closed_manually: i64,
}

impl From<OrderStatusCounts> for CorporateOrderStatusCountsDto {
    fn from(c: OrderStatusCounts) -> Self {
        Self {
            total: c.total(),
            awaiting_payment: c.awaiting_payment,
            paid_awaiting_schedule: c.paid_awaiting_schedule,
            scheduled: c.scheduled,
            completed: c.completed,
            cancelled: c.cancelled,
            closed_manually: c.closed_manually,
        }
    }
}

/// Satu halaman pesanan perusahaan Anda (terbaru dulu, sesudah saringan) dan jumlah per status seluruh pesanan
/// perusahaan (TD-854).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateOrderPageDto {
    items: Vec<CorporateOrderSummaryDto>,
    /// Cursor halaman berikutnya; `null` bila tidak ada.
    #[schema(required)]
    next_cursor: Option<String>,
    /// Apakah masih ada data setelah halaman ini.
    has_more: bool,
    status_counts: CorporateOrderStatusCountsDto,
}

impl CorporateOrderPageDto {
    pub(super) fn from_page(p: OrderListPage) -> Result<Self, CorporateError> {
        Ok(Self {
            items: p
                .items
                .into_iter()
                .map(CorporateOrderSummaryDto::from_view)
                .collect::<Result<_, _>>()?,
            next_cursor: p.meta.next_cursor,
            has_more: p.meta.has_more,
            status_counts: p.counts.into(),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar pesanan korporat HR dengan jumlah per status (TD-854).
    CorporateOrderPageEnvelope {
        data: CorporateOrderPageDto
    }
);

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
    /// Bentuk dokumentasi respons pratinjau peserta pesanan korporat.
    CorporateOrderParticipantPreviewEnvelope {
        data: CorporateOrderParticipantPreviewDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar peserta beku pesanan korporat dengan ringkasan status undangan (TD-1360).
    CorporateOrderParticipantListEnvelope {
        data: CorporateOrderParticipantPageDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons penetapan jadwal pesanan korporat.
    CorporateOrderScheduledEnvelope {
        data: CorporateOrderScheduledDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar layanan korporat peserta.
    PatientCorporateServiceListEnvelope {
        page: PatientCorporateServiceDto,
        PatientCorporateServicePageData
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
    pub(super) fn from_view(item: OrderListItem) -> Result<Self, CorporateError> {
        let v = item.order;
        let (schedule_starts_at, schedule_time_zone) = match item.schedule {
            Some(s) => (Some(ts(s.starts_at)?), Some(s.time_zone)),
            None => (None, None),
        };
        Ok(Self {
            corporate_order_id: v.id.hyphenated().to_string(),
            order_number: v.order_number,
            created_at: ts(v.created_at)?,
            status: v.status.into(),
            service_name: v.service_name,
            package_kind: v.package_kind,
            partner_name: v.partner_name,
            location_kind: v.location_kind.into(),
            participant_count: v.participant_count,
            schedule_starts_at,
            schedule_time_zone,
        })
    }
}

impl CorporateOrderDetailDto {
    pub(super) fn from_view(v: OrderDetailView) -> Result<Self, CorporateError> {
        let o = v.order;
        Ok(Self {
            corporate_order_id: o.id.hyphenated().to_string(),
            order_number: o.order_number,
            catalog_item_id: o.offer_id.hyphenated().to_string(),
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
            participant_selection: v.selection.map(|s| CorporateOrderParticipantSelectionDto {
                kind: match s {
                    Selection::All => CorporateOrderParticipantSelectionKind::AllParticipants,
                    Selection::Groups(_) => CorporateOrderParticipantSelectionKind::Groups,
                },
                groups: v
                    .groups
                    .into_iter()
                    .map(|(id, name)| CorporateOrderGroupRefDto {
                        corporate_participant_group_id: id.hyphenated().to_string(),
                        name,
                    })
                    .collect(),
            }),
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
            schedule: v
                .schedule
                .map(CorporateOrderScheduleDto::from_view)
                .transpose()?,
            schedule_changes: v
                .schedule_changes
                .iter()
                .map(CorporateOrderScheduleChangeDto::from_view)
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
            participant_count: v.participants,
            participant_set_version: v.request.set_version,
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
            partner_tax: CorporateQuoteTaxLineDto::from_party(&q.partner_tax),
            platform_tax: CorporateQuoteTaxLineDto::from_party(&q.platform_tax),
            issuer_name: q.issuer_name,
            partner_unit_price_idr: q.partner_unit_price_idr,
            platform_fee_unit_idr: q.unit_margin_idr,
        })
    }
}

impl CorporateOrderParticipantPreviewDto {
    pub(super) fn from_view(v: PreviewView) -> Self {
        Self {
            participant_set_version: v.set_version,
            participant_count: v.count,
            min_participants: v.min_participants,
            max_participants: v.max_participants,
            count_status: v.status.into(),
            groups: v
                .groups
                .into_iter()
                .map(|g| CorporateOrderPreviewGroupDto {
                    corporate_participant_group_id: g.id.hyphenated().to_string(),
                    name: g.name,
                    member_count: g.member_count,
                })
                .collect(),
            items: v
                .items
                .into_iter()
                .map(|i: PreviewItem| CorporateOrderPreviewParticipantDto {
                    corporate_participant_id: i.id.hyphenated().to_string(),
                    full_name: i.full_name,
                    email_masked: i.email_masked,
                    phone_masked: i.phone_masked,
                    group_names: i.group_names,
                })
                .collect(),
            next_cursor: v.meta.next_cursor,
            has_more: v.meta.has_more,
        }
    }
}

impl CorporateOrderParticipantDto {
    fn from_item(i: OrderParticipantItem) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_participant_id: i.participant_id.hyphenated().to_string(),
            registered: i.identity.registered(),
            full_name: i.identity.full_name,
            email_masked: i.email_masked,
            phone_masked: i.phone_masked,
            employee_number: i.identity.employee_number,
            invitation: CorporateInvitationDto::from_view(i.invitation)?,
        })
    }
}
