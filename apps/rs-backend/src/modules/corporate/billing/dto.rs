//! DTO invoice B2B (CR-047 Paket 5a): ringkasan invoice berlaku di detail pesanan HR (`openapi/korporat.json`) dan
//! pembatalan + pengganti oleh Keuangan (`openapi/backoffice.json`). Tanpa NPWP, tanpa nomor rekening, tanpa data
//! peserta.

use super::domain::{CancelReason, InvoiceStatus};
use super::read::{InvoiceDetailView, InvoiceLinkView, InvoiceSummaryView};
use super::service::{CurrentInvoiceView, IssuedInvoice};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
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

/// Satu invoice di daftar invoice perusahaan Anda (KR-27). Tanpa NPWP, alamat, rekening, dan peserta.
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

/// Rekening tujuan pembayaran (salinan saat terbit, KEPUTUSAN-1323; arah dana menunggu PT-59/L-21).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct CorporateInvoiceBankAccountDto {
    #[schema(example = "Bank Contoh")]
    bank_name: String,
    #[schema(example = "PT Contoh Penerima")]
    account_holder: String,
    #[schema(example = "0000012345")]
    account_number: String,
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
    bank_account: CorporateInvoiceBankAccountDto,
    /// Invoice yang digantikan invoice ini.
    replaces: Option<CorporateInvoiceLinkDto>,
    /// Invoice pengganti bila invoice ini Dibatalkan dan diganti.
    replaced_by: Option<CorporateInvoiceLinkDto>,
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
            bank_account: CorporateInvoiceBankAccountDto {
                bank_name: v.bank_name,
                account_holder: v.bank_account_holder,
                account_number: v.bank_account_number,
            },
            replaces: v.replaces.map(Into::into),
            replaced_by: v.replaced_by.map(Into::into),
        })
    }
}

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
