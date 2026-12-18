//! DTO kerangka dan Beranda member area HR (`openapi/korporat.json`). Tanpa ID perusahaan, tanpa email, tanpa data
//! pribadi peserta, dan tanpa hasil pemeriksaan apa pun (BR-143, ADR-027).

use super::service::{ShellCompanyStatus, ShellView, SummaryView, UnpaidInvoiceView};
use crate::modules::catalog::api::PackageKind;
use crate::modules::corporate::billing::dto::{CorporateInvoiceStatusDto, date};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::dto::CorporateOrderLocationDto;
use crate::modules::corporate::order::service::UpcomingScheduleView;
use crate::openapi::envelope_schema;
use serde::Serialize;
use std::fmt;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

/// Status perusahaan pemanggil. Perusahaan Nonaktif tidak pernah mendapat jawaban `200` (`401` `2004`).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateCompanyStatusDto {
    /// Menunggu verifikasi.
    PendingVerification,
    /// Aktif.
    Active,
    /// Ditolak (dapat diperbaiki dan diajukan ulang).
    Rejected,
}

impl From<ShellCompanyStatus> for CorporateCompanyStatusDto {
    fn from(s: ShellCompanyStatus) -> Self {
        match s {
            ShellCompanyStatus::PendingVerification => Self::PendingVerification,
            ShellCompanyStatus::Active => Self::Active,
            ShellCompanyStatus::Rejected => Self::Rejected,
        }
    }
}

/// Perusahaan pemanggil untuk kartu perusahaan di navigasi samping.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateMeCompanyDto {
    /// Nama badan usaha.
    #[schema(example = "PT Sinar Contoh Nusantara")]
    legal_name: String,
    status: CorporateCompanyStatusDto,
}

/// Peran HR pemanggil di perusahaan (CR-054 P2, adendum ADR-028 2026-12-08).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateMeRoleDto {
    /// HR biasa.
    Hr,
    /// Super Admin HR (kelola tim HR, ubah alamat/telepon kantor).
    SuperAdmin,
}

impl From<authz::CorporateMemberRole> for CorporateMeRoleDto {
    fn from(r: authz::CorporateMemberRole) -> Self {
        match r {
            authz::CorporateMemberRole::Hr => Self::Hr,
            authz::CorporateMemberRole::SuperAdmin => Self::SuperAdmin,
        }
    }
}

/// HR pemanggil untuk identitas di kepala halaman.
#[derive(Serialize, ToSchema)]
pub(super) struct CorporateMeHrDto {
    /// Nama HR; kosong bila belum diisi (HR undangan).
    #[schema(example = "Rina Kartika")]
    full_name: Option<String>,
    /// Peran HR pemanggil (menentukan aksi yang ditampilkan; server tetap menegakkan kebijakan).
    member_role: CorporateMeRoleDto,
}

impl fmt::Debug for CorporateMeHrDto {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Nama tidak dicetak ke log.
        f.debug_struct("CorporateMeHrDto").finish_non_exhaustive()
    }
}

/// Kerangka member area HR: perusahaan dan HR pemanggil.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateMeDto {
    company: CorporateMeCompanyDto,
    hr: CorporateMeHrDto,
}

impl From<ShellView> for CorporateMeDto {
    fn from(v: ShellView) -> Self {
        Self {
            company: CorporateMeCompanyDto {
                legal_name: v.legal_name,
                status: v.status.into(),
            },
            hr: CorporateMeHrDto {
                full_name: v.hr_full_name.map(foundation::Sensitive::into_inner),
                member_role: v.member_role.into(),
            },
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons kerangka member area HR.
    CorporateMeEnvelope {
        data: CorporateMeDto
    }
);

/// Satu invoice belum lunas (kartu "Invoice perlu dibayar").
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeInvoiceDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    corporate_order_id: String,
    /// Nama paket di baris pertama invoice.
    #[schema(example = "MCU Dasar Karyawan")]
    service_name: String,
    /// Jatuh tempo (WIB), berlaku sampai akhir hari itu.
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
    /// `issued` atau `overdue` (diturunkan dari jam server).
    status: CorporateInvoiceStatusDto,
}

impl CorporateHomeInvoiceDto {
    fn from_view(v: UnpaidInvoiceView) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            service_name: v.service_name,
            due_date: date(v.due_date)?,
            total_idr: v.total_idr,
            status: v.status.into(),
        })
    }
}

/// Invoice yang belum lunas (Terbit dan Lewat jatuh tempo).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeUnpaidInvoicesDto {
    /// Jumlah invoice belum lunas.
    #[schema(minimum = 0, example = 3)]
    count: i64,
    /// Jumlah total invoice belum lunas dalam Rupiah (total tiap invoice; pembayaran sebagian belum dikurangkan).
    #[schema(minimum = 0, example = 49950000)]
    total_idr: i64,
    /// Banyaknya yang sudah lewat jatuh tempo.
    #[schema(minimum = 0, example = 1)]
    overdue_count: i64,
    /// Jatuh tempo paling awal di antara invoice belum lunas; kosong bila tidak ada.
    #[schema(format = Date, example = "2026-12-04")]
    nearest_due_date: Option<String>,
    /// Paling banyak 5 invoice, jatuh tempo terdekat dulu.
    items: Vec<CorporateHomeInvoiceDto>,
}

/// Jumlah pesanan per status UP-80.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeOrderCountsDto {
    #[schema(minimum = 0, example = 3)]
    awaiting_payment: i64,
    #[schema(minimum = 0, example = 2)]
    paid_awaiting_schedule: i64,
    #[schema(minimum = 0, example = 4)]
    scheduled: i64,
    #[schema(minimum = 0, example = 0)]
    completed: i64,
    #[schema(minimum = 0, example = 0)]
    cancelled: i64,
    /// Ditutup manual (US-1925 AC9).
    #[schema(minimum = 0, example = 0)]
    closed_manually: i64,
}

/// Nilai pesanan tahun kalender berjalan (WIB).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeOrderValueDto {
    #[schema(example = 2026)]
    year: i32,
    /// Jumlah total harga terkunci (termasuk PPN) pesanan yang dibuat tahun ini dan tidak dibatalkan.
    #[schema(minimum = 0, example = 126500000)]
    total_idr: i64,
}

/// Peserta perusahaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeParticipantsDto {
    /// Peserta yang belum dihapus.
    #[schema(minimum = 0, example = 142)]
    active_count: i64,
    /// Grup peserta yang belum dihapus.
    #[schema(minimum = 0, example = 8)]
    group_count: i64,
}

/// Tim HR perusahaan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeHrTeamDto {
    /// HR dengan keanggotaan dan akun aktif (tidak termasuk undangan yang belum diaktivasi).
    #[schema(minimum = 0, example = 3)]
    active_count: i64,
}

/// Satu jadwal terdekat (kartu "Jadwal terdekat", TD-572). Tanpa alamat, peserta, atau kehadiran.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeScheduleDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    /// Nama paket (salinan saat konfirmasi).
    #[schema(example = "MCU Dasar Karyawan")]
    service_name: String,
    /// Jenis paket korporat; kosong bila jenis layanan itu kemudian dikeluarkan dari katalog korporat.
    package_kind: Option<PackageKind>,
    /// Nama rekanan pelaksana (salinan saat konfirmasi).
    #[schema(example = "Klinik Sehat Sentosa")]
    partner_name: String,
    location_kind: CorporateOrderLocationDto,
    /// Jumlah peserta yang dipesan.
    #[schema(minimum = 1, example = 25)]
    participant_count: i32,
    /// Saat mulai pelaksanaan menurut jadwal berlaku (RFC 3339).
    #[schema(format = DateTime, example = "2027-01-20T01:00:00Z")]
    starts_at: String,
    /// Zona waktu lokasi (nama IANA: `Asia/Jakarta` WIB, `Asia/Makassar` WITA, `Asia/Jayapura` WIT); jam ditampilkan
    /// di zona ini (AB-40).
    #[schema(example = "Asia/Jakarta")]
    time_zone: String,
}

impl CorporateHomeScheduleDto {
    fn from_view(v: UpcomingScheduleView) -> Result<Self, CorporateError> {
        Ok(Self {
            corporate_order_id: v.order_id.hyphenated().to_string(),
            service_name: v.service_name,
            package_kind: v.package_kind,
            partner_name: v.partner_name,
            location_kind: v.location_kind.into(),
            participant_count: v.participant_count,
            starts_at: ts(v.schedule.starts_at)?,
            time_zone: v.schedule.time_zone,
        })
    }
}

/// Pesanan Terjadwal yang hari pelaksanaannya hari ini atau sesudahnya (zona lokasi).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeUpcomingSchedulesDto {
    /// Banyaknya pesanan Terjadwal yang belum lewat hari pelaksanaannya.
    #[schema(minimum = 0, example = 4)]
    count: i64,
    /// Paling banyak 3, mulai paling awal dulu.
    items: Vec<CorporateHomeScheduleDto>,
}

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

/// Ringkasan Beranda perusahaan Aktif.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateHomeSummaryDto {
    /// Tanggal WIB saat ringkasan dihitung (dasar "lewat jatuh tempo" dan "tahun ini").
    #[schema(format = Date, example = "2026-12-07")]
    as_of_date: String,
    unpaid_invoices: CorporateHomeUnpaidInvoicesDto,
    orders: CorporateHomeOrderCountsDto,
    order_value_this_year: CorporateHomeOrderValueDto,
    participants: CorporateHomeParticipantsDto,
    hr_team: CorporateHomeHrTeamDto,
    /// Jadwal terdekat pesanan Terjadwal (TD-572).
    upcoming_schedules: CorporateHomeUpcomingSchedulesDto,
}

impl CorporateHomeSummaryDto {
    pub(super) fn from_view(v: SummaryView) -> Result<Self, CorporateError> {
        Ok(Self {
            as_of_date: date(v.as_of_date)?,
            unpaid_invoices: CorporateHomeUnpaidInvoicesDto {
                count: v.unpaid_count,
                total_idr: v.unpaid_total_idr,
                overdue_count: v.overdue_count,
                nearest_due_date: v.nearest_due_date.map(date).transpose()?,
                items: v
                    .unpaid_items
                    .into_iter()
                    .map(CorporateHomeInvoiceDto::from_view)
                    .collect::<Result<Vec<_>, _>>()?,
            },
            orders: CorporateHomeOrderCountsDto {
                awaiting_payment: v.orders.awaiting_payment,
                paid_awaiting_schedule: v.orders.paid_awaiting_schedule,
                scheduled: v.orders.scheduled,
                completed: v.orders.completed,
                cancelled: v.orders.cancelled,
                closed_manually: v.orders.closed_manually,
            },
            order_value_this_year: CorporateHomeOrderValueDto {
                year: v.order_value_year,
                total_idr: v.order_value_total_idr,
            },
            participants: CorporateHomeParticipantsDto {
                active_count: v.participant_count,
                group_count: v.group_count,
            },
            hr_team: CorporateHomeHrTeamDto {
                active_count: v.hr_active_count,
            },
            upcoming_schedules: CorporateHomeUpcomingSchedulesDto {
                count: v.upcoming_count,
                items: v
                    .upcoming_items
                    .into_iter()
                    .map(CorporateHomeScheduleDto::from_view)
                    .collect::<Result<Vec<_>, _>>()?,
            },
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan Beranda.
    CorporateHomeSummaryEnvelope {
        data: CorporateHomeSummaryDto
    }
);
