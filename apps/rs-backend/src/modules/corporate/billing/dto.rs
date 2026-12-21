//! DTO invoice B2B (CR-047 Paket 5a): ringkasan invoice berlaku di detail pesanan HR (`openapi/korporat.json`) dan
//! pembatalan + pengganti oleh Keuangan (`openapi/backoffice.json`). Tanpa NPWP, tanpa nomor rekening, tanpa data
//! peserta.

use super::domain::{CancelReason, InvoiceStatus};
use super::read::{
    InvoiceBreakdownView, InvoiceDetailView, InvoiceLinkView, InvoiceSummaryView,
    OverdueSummaryView, PartyTaxView,
};
use super::service::{CurrentInvoiceView, IssuedInvoice};
use super::tax_invoice_ref::{ActiveTaxInvoiceRef, TaxInvoiceRefView};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use foundation::Uuid;
use serde::{Deserialize, Serialize};
use time::Date;
use time::macros::format_description;
use utoipa::{IntoParams, ToSchema};

/// Status invoice B2B (UP-80).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum CorporateInvoiceStatusDto {
    /// Terbit.
    Issued,
    /// Lunas.
    Paid,
    /// Lewat jatuh tempo.
    Overdue,
    /// Dibatalkan.
    Cancelled,
}

impl From<InvoiceStatus> for CorporateInvoiceStatusDto {
    fn from(s: InvoiceStatus) -> Self {
        match s {
            InvoiceStatus::Issued => Self::Issued,
            InvoiceStatus::Paid => Self::Paid,
            InvoiceStatus::Overdue => Self::Overdue,
            InvoiceStatus::Cancelled => Self::Cancelled,
        }
    }
}

pub(in crate::modules::corporate) fn date(d: Date) -> Result<String, CorporateError> {
    d.format(format_description!("[year]-[month]-[day]"))
        .map_err(|_| CorporateError::Internal("date"))
}

/// Invoice berlaku pesanan (US-1909 AC1 sebagian; rincian, rekening, dan unduhan di halaman Tagihan, Paket 5b).
#[derive(Debug, Serialize, ToSchema)]
pub(in crate::modules::corporate) struct CorporateOrderInvoiceDto {
    /// ID invoice (UUID).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    /// Nomor invoice; dipakai sebagai berita transfer.
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    status: CorporateInvoiceStatusDto,
    /// Tanggal terbit (WIB).
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    /// Jatuh tempo (WIB), berlaku sampai akhir hari itu.
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    /// Total tagihan dalam Rupiah (sama dengan total harga terkunci).
    #[schema(example = 3052500)]
    total_idr: i64,
}

impl CorporateOrderInvoiceDto {
    pub(in crate::modules::corporate) fn from_view(
        v: CurrentInvoiceView,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
            status: v.status.into(),
            issue_date: date(v.issue_date)?,
            due_date: date(v.due_date)?,
            total_idr: v.total_idr,
        })
    }
}

/// Alasan pembatalan invoice (KEPUTUSAN-1326).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum InvoiceCancelReasonDto {
    /// Koreksi data perusahaan.
    CompanyDataCorrection,
    /// Rekening tujuan berubah.
    BankAccountChange,
    /// Lainnya.
    Other,
}

impl From<InvoiceCancelReasonDto> for CancelReason {
    fn from(r: InvoiceCancelReasonDto) -> Self {
        match r {
            InvoiceCancelReasonDto::CompanyDataCorrection => Self::CompanyDataCorrection,
            InvoiceCancelReasonDto::BankAccountChange => Self::BankAccountChange,
            InvoiceCancelReasonDto::Other => Self::Other,
        }
    }
}

/// Permintaan pembatalan invoice dan penerbitan pengganti.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct InvoiceReplacementRequest {
    pub(super) reason_code: InvoiceCancelReasonDto,
}

/// Invoice pengganti yang terbit.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct InvoiceReplacementDto {
    /// ID invoice yang dibatalkan.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    cancelled_invoice_id: String,
    /// ID invoice pengganti.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    status: CorporateInvoiceStatusDto,
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
}

impl InvoiceReplacementDto {
    pub(super) fn new(
        cancelled: foundation::Uuid,
        i: IssuedInvoice,
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            cancelled_invoice_id: cancelled.hyphenated().to_string(),
            b2b_invoice_id: i.id.hyphenated().to_string(),
            invoice_number: i.number,
            status: CorporateInvoiceStatusDto::Issued,
            issue_date: date(i.issue_date)?,
            due_date: date(i.due_date)?,
            total_idr: i.total_idr,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons invoice pengganti.
    InvoiceReplacementEnvelope {
        data: InvoiceReplacementDto,
        created
    }
);

// ===== CR-047 Paket 5b: daftar, detail, dan unduhan invoice (HR) serta daftar invoice Keuangan =====

/// Parameter daftar invoice.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct InvoiceListParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Parameter daftar invoice Keuangan (`GET /backoffice/v1/corporate-invoices`): cursor, limit, dan saringan status
/// (CR-055, tautan "lihat semua" dari kartu invoice lewat jatuh tempo Beranda staf).
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
pub(super) struct BackofficeInvoiceListParams {
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque). Pakai saringan `status` yang sama di setiap halaman.
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
    /// Hanya invoice berstatus ini menurut tampilan (Terbit yang melewati jatuh tempo dihitung `overdue`). Kosong =
    /// semua status.
    #[param(inline)]
    pub(super) status: Option<InvoiceStatusFilter>,
}

/// Saringan status daftar invoice Keuangan (status yang dilihat pengguna, UP-80).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum InvoiceStatusFilter {
    /// Terbit dan belum lewat jatuh tempo.
    Issued,
    /// Lunas.
    Paid,
    /// Lewat jatuh tempo (jatuh tempo sebelum hari ini WIB, belum lunas).
    Overdue,
    /// Dibatalkan.
    Cancelled,
}

impl From<InvoiceStatusFilter> for InvoiceStatus {
    fn from(f: InvoiceStatusFilter) -> Self {
        match f {
            InvoiceStatusFilter::Issued => Self::Issued,
            InvoiceStatusFilter::Paid => Self::Paid,
            InvoiceStatusFilter::Overdue => Self::Overdue,
            InvoiceStatusFilter::Cancelled => Self::Cancelled,
        }
    }
}

/// Satu invoice lewat jatuh tempo di kartu Beranda staf (CR-055). Tanpa NPWP, alamat, rekening, dan peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct OverdueInvoiceItemDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261120-7K3QXP")]
    invoice_number: String,
    /// Nama badan usaha (salinan saat invoice terbit).
    #[schema(example = "PT Sinar Contoh Nusantara")]
    company_legal_name: String,
    /// Jatuh tempo (WIB), berlaku sampai akhir hari itu.
    #[schema(format = Date, example = "2026-12-04")]
    due_date: String,
    #[schema(minimum = 0, example = 1221000)]
    total_idr: i64,
    /// Hari kalender WIB sejak jatuh tempo (minimal 1; jatuh tempo hari ini belum lewat).
    #[schema(minimum = 1, example = 4)]
    days_overdue: i64,
}

/// Ringkasan invoice lewat jatuh tempo lintas perusahaan (Beranda staf Keuangan dan Super Admin, CR-055).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct OverdueInvoiceSummaryDto {
    /// Tanggal WIB saat ringkasan dihitung (dasar "lewat jatuh tempo").
    #[schema(format = Date, example = "2026-12-08")]
    as_of_date: String,
    /// Jumlah invoice lewat jatuh tempo.
    #[schema(minimum = 0, example = 3)]
    overdue_count: i64,
    /// Jumlah total invoice lewat jatuh tempo dalam Rupiah (total tiap invoice; pembayaran sebagian belum dikurangkan,
    /// KEPUTUSAN-1561).
    #[schema(minimum = 0, example = 3663000)]
    overdue_total_idr: i64,
    /// Paling banyak 5 invoice, paling lama lewat jatuh tempo dulu.
    items: Vec<OverdueInvoiceItemDto>,
}

impl OverdueInvoiceSummaryDto {
    pub(super) fn from_view(v: OverdueSummaryView) -> Result<Self, CorporateError> {
        Ok(Self {
            as_of_date: date(v.as_of_date)?,
            overdue_count: v.count,
            overdue_total_idr: v.total_idr,
            items: v
                .items
                .into_iter()
                .map(|i| {
                    Ok(OverdueInvoiceItemDto {
                        b2b_invoice_id: i.id.hyphenated().to_string(),
                        invoice_number: i.number,
                        company_legal_name: i.company_legal_name,
                        due_date: date(i.due_date)?,
                        total_idr: i.total_idr,
                        days_overdue: i.days_overdue,
                    })
                })
                .collect::<Result<Vec<_>, CorporateError>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan invoice lewat jatuh tempo.
    OverdueInvoiceSummaryEnvelope {
        data: OverdueInvoiceSummaryDto
    }
);

/// Satu invoice di daftar invoice satu perusahaan (HR untuk perusahaannya, KR-27; Verifikator di panel Daftar
/// perusahaan, US-1916 AC1). Tanpa NPWP, alamat, rekening, dan peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8056")]
    corporate_order_id: String,
    /// Nama paket (uraian baris invoice, salinan saat konfirmasi).
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    /// Status yang dilihat HR: Terbit yang melewati jatuh tempo tampil `overdue` (US-1909 AC5).
    status: CorporateInvoiceStatusDto,
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
    /// Nomor invoice yang digantikan bila ini invoice pengganti (US-1909 AC2).
    #[schema(example = "IV-261205-AAAAAA")]
    replaces_invoice_number: Option<String>,
}

impl CorporateInvoiceSummaryDto {
    pub(super) fn from_view(v: InvoiceSummaryView) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            service_name: v.service_name,
            status: v.status.into(),
            issue_date: date(v.issue_date)?,
            due_date: date(v.due_date)?,
            total_idr: v.total_idr,
            replaces_invoice_number: v.replaces_number,
        })
    }
}

/// Satu invoice di daftar Keuangan (lintas perusahaan). Tanpa NPWP, alamat, rekening, dan peserta.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BackofficeInvoiceSummaryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    corporate_client_id: String,
    /// Nama badan usaha perusahaan (salinan saat invoice terbit).
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8056")]
    corporate_order_id: String,
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    /// Status: Terbit yang melewati jatuh tempo tampil `overdue` (US-1909 AC5).
    status: CorporateInvoiceStatusDto,
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
    /// Nomor invoice yang digantikan bila ini invoice pengganti.
    #[schema(example = "IV-261205-AAAAAA")]
    replaces_invoice_number: Option<String>,
    /// Jumlah alokasi pembayaran Berlaku (termasuk yang pembaliknya menunggu persetujuan), US-1910 AC4.
    #[schema(example = 1000000)]
    paid_idr: i64,
    /// Jumlah alokasi pembayaran yang menunggu persetujuan orang kedua.
    #[schema(example = 0)]
    pending_idr: i64,
}

impl BackofficeInvoiceSummaryDto {
    /// `paid_idr` dan `pending_idr` dari jumlah alokasi invoice (`(0, 0)` bila belum ada alokasi).
    pub(super) fn from_view(
        v: InvoiceSummaryView,
        (paid_idr, pending_idr): (i64, i64),
    ) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
            corporate_client_id: v.corporate_client_id.hyphenated().to_string(),
            company_legal_name: v.company_legal_name,
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            service_name: v.service_name,
            status: v.status.into(),
            issue_date: date(v.issue_date)?,
            due_date: date(v.due_date)?,
            total_idr: v.total_idr,
            replaces_invoice_number: v.replaces_number,
            paid_idr,
            pending_idr,
        })
    }
}

/// Data perusahaan pada invoice (salinan saat terbit, KEPUTUSAN-1323).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceCompanyDto {
    #[schema(example = "PT Contoh Sejahtera")]
    legal_name: String,
    /// NPWP perusahaan Anda sendiri (salinan saat terbit).
    #[schema(example = "0123456789012345")]
    npwp: String,
    #[schema(example = "Jl. Contoh No. 1, Jakarta")]
    office_address: String,
}

/// Klinik pelaksana sebagai penyedia jasa dan penerbit invoice (US-1909 AC1, ADR-036 butir 3), disalin saat terbit.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceIssuerDto {
    /// Nama badan klinik.
    #[schema(example = "PT Klinik Contoh Sehat")]
    legal_name: String,
    #[schema(example = "Jl. Contoh No. 2, Jakarta Selatan, DKI Jakarta 12345")]
    address: String,
    /// NPWP klinik bila ada.
    #[schema(example = "0123456789012345")]
    npwp: Option<String>,
}

/// Status PPN satu pihak di invoice. Netral: alasan PPN tidak dikenakan (status PKP atau pembebasan) tidak ditampilkan
/// (sama dengan ringkasan pesanan, review B-1 CR-057 Paket 1).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateInvoicePartyTaxStatusDto {
    /// Dikenakan (nominal boleh 0 bila tarif 0).
    Charged,
    /// Tidak dikenakan.
    NotCharged,
}

/// PPN satu pihak (klinik atau Ruang Sehat).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoicePartyTaxDto {
    status: CorporateInvoicePartyTaxStatusDto,
    #[schema(example = 110000)]
    tax_idr: i64,
}

/// Rincian harga klinik dan biaya platform Ruang Sehat (US-1909 AC1, pengecualian korporat AB-13), dari harga dan pajak
/// yang dikunci saat konfirmasi (AB-81); sama dengan ringkasan pesanan (US-1906 AC1).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceBreakdownDto {
    /// Harga layanan klinik per peserta.
    #[schema(example = 100000)]
    partner_unit_price_idr: i64,
    /// Jumlah peserta yang ditagih.
    #[schema(example = 10)]
    billed_participants: i32,
    /// Harga layanan klinik x jumlah ditagih.
    #[schema(example = 1000000)]
    partner_amount_idr: i64,
    /// Biaya platform Ruang Sehat per peserta.
    #[schema(example = 10000)]
    platform_fee_unit_idr: i64,
    /// Biaya platform Ruang Sehat x jumlah ditagih.
    #[schema(example = 100000)]
    platform_fee_amount_idr: i64,
    /// PPN bagian klinik.
    partner_tax: CorporateInvoicePartyTaxDto,
    /// PPN bagian Ruang Sehat.
    platform_tax: CorporateInvoicePartyTaxDto,
}

impl From<&PartyTaxView> for CorporateInvoicePartyTaxDto {
    fn from(p: &PartyTaxView) -> Self {
        Self {
            status: if p.charged {
                CorporateInvoicePartyTaxStatusDto::Charged
            } else {
                CorporateInvoicePartyTaxStatusDto::NotCharged
            },
            tax_idr: p.tax_idr,
        }
    }
}

impl From<&InvoiceBreakdownView> for CorporateInvoiceBreakdownDto {
    fn from(b: &InvoiceBreakdownView) -> Self {
        Self {
            partner_unit_price_idr: b.partner_unit_price_idr,
            billed_participants: b.billed_participants,
            partner_amount_idr: b.partner_amount_idr(),
            platform_fee_unit_idr: b.platform_fee_unit_idr,
            platform_fee_amount_idr: b.platform_fee_amount_idr(),
            partner_tax: (&b.partner_tax).into(),
            platform_tax: (&b.platform_tax).into(),
        }
    }
}

/// Satu baris invoice: paket, jumlah, harga per peserta, jumlah harga. Tidak pernah menyebut peserta (AB-87).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceLineDto {
    #[schema(example = 1)]
    line_no: i32,
    #[schema(example = "Paket MCU dasar")]
    description: String,
    /// Jumlah peserta yang ditagih.
    #[schema(example = 25)]
    quantity: i32,
    #[schema(example = 111000)]
    unit_price_idr: i64,
    #[schema(example = 2775000)]
    amount_idr: i64,
}

/// Rujukan invoice lain di rantai pengganti (perusahaan Anda).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceLinkDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-AAAAAA")]
    invoice_number: String,
}

impl From<InvoiceLinkView> for CorporateInvoiceLinkDto {
    fn from(v: InvoiceLinkView) -> Self {
        Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
        }
    }
}

/// Perlakuan PPN baris pajak (sama dengan harga terkunci).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum CorporateInvoiceTaxTreatmentDto {
    /// Kena PPN.
    Taxable,
    /// Bebas PPN.
    Exempt,
}

/// Detail invoice perusahaan Anda (US-1909 AC1, KR-28).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceDetailDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8056")]
    corporate_order_id: String,
    /// Status yang dilihat HR: Terbit yang melewati jatuh tempo tampil `overdue` (US-1909 AC5).
    status: CorporateInvoiceStatusDto,
    #[schema(format = DateTime)]
    issued_at: String,
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    /// Jangka jatuh tempo dalam hari kalender (PB-25).
    #[schema(example = 14)]
    payment_term_days: i32,
    /// Jatuh tempo (WIB), berlaku sampai akhir hari itu.
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    company: CorporateInvoiceCompanyDto,
    lines: Vec<CorporateInvoiceLineDto>,
    #[schema(example = 2775000)]
    subtotal_idr: i64,
    tax_treatment: CorporateInvoiceTaxTreatmentDto,
    /// Tarif PPN dalam basis poin (1100 = 11%).
    #[schema(example = 1100)]
    tax_rate_bp: i32,
    #[schema(example = 305250)]
    tax_idr: i64,
    #[schema(example = 3080250)]
    total_idr: i64,
    /// Klinik penerbit invoice (US-1909 AC1). `null` untuk invoice lama yang terbit sebelum invoice atas nama klinik
    /// (CR-057). Invoice tidak memuat rekening tujuan; pembayaran hanya lewat menu Tagihan (US-1909 AC7).
    issuer: Option<CorporateInvoiceIssuerDto>,
    /// Rincian harga klinik, biaya platform Ruang Sehat, dan PPN per pihak; ada bila `issuer` ada.
    breakdown: Option<CorporateInvoiceBreakdownDto>,
    /// Invoice yang digantikan invoice ini.
    replaces: Option<CorporateInvoiceLinkDto>,
    /// Invoice pengganti bila invoice ini Dibatalkan dan diganti.
    replaced_by: Option<CorporateInvoiceLinkDto>,
    /// Faktur pajak yang diterbitkan klinik pelaksana di luar aplikasi, bila nomornya sudah dicatat Keuangan Ruang Sehat
    /// (US-1926 AC4). Invoice ini sendiri bukan faktur pajak.
    tax_invoice: Option<CorporateInvoiceTaxInvoiceDto>,
}

/// Nomor dan tanggal faktur pajak klinik yang berlaku (US-1926 AC4).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceTaxInvoiceDto {
    #[schema(example = "010.000-26.12345678", max_length = 64)]
    tax_invoice_number: String,
    #[schema(format = Date, example = "2026-12-15")]
    tax_invoice_date: String,
}

impl CorporateInvoiceTaxInvoiceDto {
    fn new(t: ActiveTaxInvoiceRef) -> Result<Self, CorporateError> {
        Ok(Self {
            tax_invoice_number: t.number,
            tax_invoice_date: date(t.date)?,
        })
    }
}

impl CorporateInvoiceDetailDto {
    pub(super) fn from_view(v: InvoiceDetailView) -> Result<Self, CorporateError> {
        let tax_treatment = match v.tax_treatment.as_str() {
            "taxable" => CorporateInvoiceTaxTreatmentDto::Taxable,
            "exempt" => CorporateInvoiceTaxTreatmentDto::Exempt,
            _ => return Err(CorporateError::Internal("b2b_invoice_tax_treatment")),
        };
        let issued_at = v
            .issued_at
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(|_| CorporateError::Internal("issued_at"))?;
        Ok(Self {
            b2b_invoice_id: v.id.hyphenated().to_string(),
            invoice_number: v.number,
            corporate_order_id: v.corporate_order_id.hyphenated().to_string(),
            status: v.status.into(),
            issued_at,
            issue_date: date(v.issue_date)?,
            payment_term_days: v.payment_term_days,
            due_date: date(v.due_date)?,
            company: CorporateInvoiceCompanyDto {
                legal_name: v.company_legal_name,
                npwp: v.company_npwp,
                office_address: v.company_office_address,
            },
            lines: v
                .lines
                .into_iter()
                .map(|l| CorporateInvoiceLineDto {
                    line_no: l.line_no,
                    description: l.description,
                    quantity: l.quantity,
                    unit_price_idr: l.unit_price_idr,
                    amount_idr: l.amount_idr,
                })
                .collect(),
            subtotal_idr: v.subtotal_idr,
            tax_treatment,
            tax_rate_bp: v.tax_rate_bp,
            tax_idr: v.tax_idr,
            total_idr: v.total_idr,
            breakdown: v.breakdown.as_ref().map(Into::into),
            issuer: v.issuer.map(|i| CorporateInvoiceIssuerDto {
                legal_name: i.legal_name,
                address: i.address,
                npwp: i.npwp,
            }),
            replaces: v.replaces.map(Into::into),
            replaced_by: v.replaced_by.map(Into::into),
            tax_invoice: v
                .tax_invoice
                .map(CorporateInvoiceTaxInvoiceDto::new)
                .transpose()?,
        })
    }
}

// ===== CR-057 Paket 4A (US-1926 AC4-AC5): nomor faktur pajak klinik oleh Keuangan =====

/// Permintaan mencatat nomor faktur pajak klinik atas invoice Lunas.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct TaxInvoiceRefCreateRequest {
    /// Nomor faktur pajak dari klinik (spasi tepi dipangkas): 1-64 karakter huruf, angka, titik, tanda hubung, atau
    /// garis miring. Format resmi menunggu konsultan pajak (PT-73).
    #[schema(example = "010.000-26.12345678", max_length = 64)]
    pub(super) tax_invoice_number: String,
    /// Tanggal faktur pajak (WIB), tidak setelah hari ini.
    #[schema(format = Date, example = "2026-12-15")]
    pub(super) tax_invoice_date: String,
}

/// Status nomor faktur pajak.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(in crate::modules::corporate) enum TaxInvoiceRefStatusDto {
    /// Berlaku (tampil di invoice HR dan unduhannya).
    Active,
    /// Dibalik (koreksi); tidak tampil ke HR.
    Reversed,
}

/// Satu nomor faktur pajak klinik beserta pembaliknya, untuk Keuangan.
#[derive(Debug, Serialize, ToSchema)]
pub(in crate::modules::corporate) struct TaxInvoiceRefDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    tax_invoice_ref_id: String,
    #[schema(example = "010.000-26.12345678", max_length = 64)]
    tax_invoice_number: String,
    #[schema(format = Date, example = "2026-12-15")]
    tax_invoice_date: String,
    status: TaxInvoiceRefStatusDto,
    #[schema(format = DateTime)]
    recorded_at: String,
    /// Dicatat oleh akun pemanggil (tanpa nama admin, KEPUTUSAN-1657).
    recorded_by_me: bool,
    #[schema(format = DateTime)]
    reversed_at: Option<String>,
    /// Dibalik oleh akun pemanggil; `null` bila belum dibalik.
    reversed_by_me: Option<bool>,
}

impl TaxInvoiceRefDto {
    pub(super) fn new(v: TaxInvoiceRefView, me: Uuid) -> Result<Self, CorporateError> {
        let ts = |t: time::OffsetDateTime| {
            t.format(&time::format_description::well_known::Rfc3339)
                .map_err(|_| CorporateError::Internal("timestamp"))
        };
        Ok(Self {
            tax_invoice_ref_id: v.id.hyphenated().to_string(),
            tax_invoice_number: v.number,
            tax_invoice_date: date(v.date)?,
            status: if v.reversed_at.is_some() {
                TaxInvoiceRefStatusDto::Reversed
            } else {
                TaxInvoiceRefStatusDto::Active
            },
            recorded_at: ts(v.recorded_at)?,
            recorded_by_me: v.recorded_by == me,
            reversed_at: v.reversed_at.map(ts).transpose()?,
            reversed_by_me: v.reversed_by.map(|by| by == me),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons nomor faktur pajak yang dicatat.
    TaxInvoiceRefCreatedEnvelope {
        data: TaxInvoiceRefDto,
        created
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons nomor faktur pajak yang dibalik.
    TaxInvoiceRefReversedEnvelope {
        data: TaxInvoiceRefDto,
        created
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar invoice perusahaan Anda.
    CorporateInvoiceListEnvelope {
        page: CorporateInvoiceSummaryDto,
        CorporateInvoicePageData
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons detail invoice.
    CorporateInvoiceEnvelope {
        data: CorporateInvoiceDetailDto
    }
);

envelope_schema!(
    /// Bentuk dokumentasi respons daftar invoice Keuangan.
    BackofficeInvoiceListEnvelope {
        page: BackofficeInvoiceSummaryDto,
        BackofficeInvoicePageData
    }
);
