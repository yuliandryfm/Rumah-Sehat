//! DTO invoice B2B (CR-047 Paket 5a): ringkasan invoice berlaku di detail pesanan HR (`openapi/korporat.json`) dan
//! pembatalan + pengganti oleh Keuangan (`openapi/backoffice.json`). Tanpa NPWP, tanpa nomor rekening, tanpa data
//! peserta.

use super::domain::{CancelReason, InvoiceStatus};
use super::service::{CurrentInvoiceView, IssuedInvoice};
use crate::modules::corporate::error::CorporateError;
use crate::openapi::envelope_schema;
use serde::{Deserialize, Serialize};
use time::Date;
use time::macros::format_description;
use utoipa::ToSchema;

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
