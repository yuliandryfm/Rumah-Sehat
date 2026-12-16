//! DTO catatan penyelesaian dan penutupan manual untuk backoffice Keuangan (US-1925; `openapi/backoffice.json`). Nama
//! staf tidak ditampilkan (batas modul, TD-562): pelaku ditandai `*_by_me`. Ringkasan dan alasan hanya ada di detail
//! (bukan di daftar); bukti hanya lewat URL unduh berumur pendek.

use super::closure::{ClosureDetail, ClosureOutcome, ClosureStatus};
use super::note::{CaseKind, Counterparty, NoteDetail, NoteOutcome, NoteStatus};
use super::repo::{CaseRow, ClosureRow, NoteRow};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::openapi::envelope_schema;
use foundation::Uuid;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use utoipa::ToSchema;

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

fn id(u: Uuid) -> String {
    u.hyphenated().to_string()
}

// ===== Enum =====

/// Jenis kasus penyelesaian (US-1925 AC1).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualSettlementCaseKindDto {
    /// Dana ganda.
    DuplicatePayment,
    /// Nominal berbeda dari tagihan.
    AmountMismatch,
    /// Dana masuk sesudah invoice atau pesanan dibatalkan.
    AfterCancellation,
    /// Split ke klinik gagal.
    SplitFailed,
    /// Penyelesaian sesudah bayar (mis. pesanan yang tidak dapat dilaksanakan).
    PostPaymentSettlement,
}

impl From<ManualSettlementCaseKindDto> for CaseKind {
    fn from(k: ManualSettlementCaseKindDto) -> Self {
        match k {
            ManualSettlementCaseKindDto::DuplicatePayment => Self::DuplicatePayment,
            ManualSettlementCaseKindDto::AmountMismatch => Self::AmountMismatch,
            ManualSettlementCaseKindDto::AfterCancellation => Self::AfterCancellation,
            ManualSettlementCaseKindDto::SplitFailed => Self::SplitFailed,
            ManualSettlementCaseKindDto::PostPaymentSettlement => Self::PostPaymentSettlement,
        }
    }
}

impl From<CaseKind> for ManualSettlementCaseKindDto {
    fn from(k: CaseKind) -> Self {
        match k {
            CaseKind::DuplicatePayment => Self::DuplicatePayment,
            CaseKind::AmountMismatch => Self::AmountMismatch,
            CaseKind::AfterCancellation => Self::AfterCancellation,
            CaseKind::SplitFailed => Self::SplitFailed,
            CaseKind::PostPaymentSettlement => Self::PostPaymentSettlement,
        }
    }
}

/// Pihak terkait kasus (US-1925 AC1).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualSettlementCounterpartyDto {
    /// Perusahaan pemesan.
    Company,
    /// Klinik pelaksana.
    Partner,
    /// Payment gateway.
    Gateway,
}

impl From<ManualSettlementCounterpartyDto> for Counterparty {
    fn from(k: ManualSettlementCounterpartyDto) -> Self {
        match k {
            ManualSettlementCounterpartyDto::Company => Self::Company,
            ManualSettlementCounterpartyDto::Partner => Self::Partner,
            ManualSettlementCounterpartyDto::Gateway => Self::Gateway,
        }
    }
}

impl From<Counterparty> for ManualSettlementCounterpartyDto {
    fn from(k: Counterparty) -> Self {
        match k {
            Counterparty::Company => Self::Company,
            Counterparty::Partner => Self::Partner,
            Counterparty::Gateway => Self::Gateway,
        }
    }
}

/// Status catatan atau pengajuan penutupan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualSettlementApprovalStatusDto {
    /// Menunggu persetujuan orang kedua.
    PendingApproval,
    /// Disetujui.
    Approved,
    /// Ditolak.
    Rejected,
}

impl From<NoteStatus> for ManualSettlementApprovalStatusDto {
    fn from(s: NoteStatus) -> Self {
        match s {
            NoteStatus::PendingApproval => Self::PendingApproval,
            NoteStatus::Approved => Self::Approved,
            NoteStatus::Rejected => Self::Rejected,
        }
    }
}

impl From<ClosureStatus> for ManualSettlementApprovalStatusDto {
    fn from(s: ClosureStatus) -> Self {
        match s {
            ClosureStatus::PendingApproval => Self::PendingApproval,
            ClosureStatus::Approved => Self::Approved,
            ClosureStatus::Rejected => Self::Rejected,
        }
    }
}

/// Keputusan orang kedua.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualSettlementDecisionDto {
    Approve,
    Reject,
}

impl From<ManualSettlementDecisionDto> for super::note::Decision {
    fn from(d: ManualSettlementDecisionDto) -> Self {
        match d {
            ManualSettlementDecisionDto::Approve => Self::Approve,
            ManualSettlementDecisionDto::Reject => Self::Reject,
        }
    }
}

/// Status pesanan korporat (UP-80) pada penutupan manual.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualClosureOrderStatusDto {
    AwaitingPayment,
    PaidAwaitingSchedule,
    Scheduled,
    Completed,
    Cancelled,
    ClosedManually,
}

impl From<CorporateOrderStatus> for ManualClosureOrderStatusDto {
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

fn order_status(s: &str) -> Result<ManualClosureOrderStatusDto, CorporateError> {
    CorporateOrderStatus::parse(s)
        .map(Into::into)
        .ok_or(CorporateError::Internal("order_status_invalid"))
}

/// Penilaian penerimaan dana dari payment gateway (US-1922 AC4).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum ManualSettlementAssessmentDto {
    /// Nominal berbeda dari percobaan.
    AmountMismatch,
    /// Dana kedua untuk invoice yang sudah Lunas.
    DuplicateAfterCapture,
    /// Dana untuk invoice atau pesanan Dibatalkan.
    AfterCancellation,
    /// Invoice sudah punya pembayaran transfer manual.
    ManualTransferPresent,
}

fn assessment(s: &str) -> Result<ManualSettlementAssessmentDto, CorporateError> {
    match s {
        "amount_mismatch" => Ok(ManualSettlementAssessmentDto::AmountMismatch),
        "duplicate_after_capture" => Ok(ManualSettlementAssessmentDto::DuplicateAfterCapture),
        "after_cancellation" => Ok(ManualSettlementAssessmentDto::AfterCancellation),
        "manual_transfer_present" => Ok(ManualSettlementAssessmentDto::ManualTransferPresent),
        _ => Err(CorporateError::Internal("receipt_assessment_invalid")),
    }
}

// ===== Antrean kasus =====

/// Satu kasus antrean Keuangan: penerimaan dana yang tidak melunasi invoice otomatis.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualSettlementCaseDto {
    /// ID penerimaan dana (dipakai `b2b_payment_receipt_id` saat mencatat).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    #[schema(format = DateTime)]
    received_at: String,
    #[schema(minimum = 1, example = 1110000)]
    amount_idr: i64,
    assessment: ManualSettlementAssessmentDto,
    #[schema(example = "INV/2026/12/000123")]
    invoice_number: String,
    #[schema(example = "PT Contoh Sehat Sejahtera")]
    company_legal_name: String,
    /// Sudah ada catatan penyelesaian yang tidak ditolak untuk kasus ini.
    noted: bool,
}

impl ManualSettlementCaseDto {
    pub(super) fn new(r: CaseRow) -> Result<Self, CorporateError> {
        Ok(Self {
            id: id(r.id),
            received_at: ts(r.created_at)?,
            amount_idr: r.amount_idr,
            assessment: assessment(&r.assessment)?,
            invoice_number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            noted: r.noted,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons antrean kasus.
    ManualSettlementCaseListEnvelope {
        items: ManualSettlementCaseDto,
        ManualSettlementCaseListData
    }
);

// ===== Catatan =====

/// Pembalik hidup (menunggu atau disetujui) atas catatan asal.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualSettlementReversalRefDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    status: ManualSettlementApprovalStatusDto,
}

/// Satu catatan penyelesaian (tanpa ringkasan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualSettlementNoteDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    #[schema(format = DateTime)]
    created_at: String,
    /// Pemanggil adalah pencatat (tidak boleh memutuskan).
    created_by_me: bool,
    case_kind: ManualSettlementCaseKindDto,
    #[schema(example = "INV/2026/12/000123")]
    invoice_number: Option<String>,
    #[schema(example = "PT Contoh Sehat Sejahtera")]
    company_legal_name: Option<String>,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    b2b_payment_receipt_id: Option<String>,
    #[schema(minimum = 1, example = 1100000)]
    amount_idr: i64,
    counterparty_kind: ManualSettlementCounterpartyDto,
    status: ManualSettlementApprovalStatusDto,
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    /// Pemanggil adalah penyetuju atau penolak.
    decided_by_me: bool,
    /// Catatan asal yang dibalik oleh catatan ini (AC4); kosong untuk catatan asal.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    reverses_id: Option<String>,
    /// Pembalik hidup atas catatan ini; kosong bila tidak ada.
    reversal: Option<ManualSettlementReversalRefDto>,
}

impl ManualSettlementNoteDto {
    pub(super) fn new(r: NoteRow, me: Uuid) -> Result<Self, CorporateError> {
        let case_kind = CaseKind::parse(&r.case_kind)
            .ok_or(CorporateError::Internal("case_kind_invalid"))?
            .into();
        let counterparty_kind = Counterparty::parse(&r.counterparty_kind)
            .ok_or(CorporateError::Internal("counterparty_invalid"))?
            .into();
        let reversal = match r.reversal_id {
            None => None,
            Some(rid) => Some(ManualSettlementReversalRefDto {
                id: id(rid),
                status: NoteStatus::from_decision(r.reversal_decision.as_deref())?.into(),
            }),
        };
        Ok(Self {
            id: id(r.id),
            created_at: ts(r.created_at)?,
            created_by_me: r.created_by == me,
            case_kind,
            invoice_number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            b2b_payment_receipt_id: r.b2b_payment_receipt_id.map(id),
            amount_idr: r.amount_idr,
            counterparty_kind,
            status: NoteStatus::from_decision(r.decision.as_deref())?.into(),
            decided_at: r.decided_at.map(ts).transpose()?,
            decided_by_me: r.decided_by == Some(me),
            reverses_id: r.reverses_id.map(id),
            reversal,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar catatan.
    ManualSettlementNoteListEnvelope {
        items: ManualSettlementNoteDto,
        ManualSettlementNoteListData
    }
);

/// Detail catatan: data catatan dan ringkasan penyelesaian.
#[derive(Serialize, ToSchema)]
pub(super) struct ManualSettlementNoteDetailDto {
    note: ManualSettlementNoteDto,
    /// Ringkasan penyelesaian di luar aplikasi; `null` bila kunci datanya sudah dimusnahkan (retensi).
    summary: Option<String>,
}

impl ManualSettlementNoteDetailDto {
    pub(super) fn new(d: NoteDetail, me: Uuid) -> Result<Self, CorporateError> {
        Ok(Self {
            note: ManualSettlementNoteDto::new(d.row, me)?,
            summary: d.summary.map(foundation::Sensitive::into_inner),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail catatan.
    ManualSettlementNoteDetailEnvelope {
        data: ManualSettlementNoteDetailDto
    }
);

/// Permintaan mencatat penyelesaian kasus (AC1).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ManualSettlementNoteCreateRequest {
    pub(super) case_kind: ManualSettlementCaseKindDto,
    /// Nomor invoice terkait; kosong untuk dana tanpa invoice. Bila `b2b_payment_receipt_id` diisi, harus sama dengan
    /// invoice kasus antrean.
    #[schema(example = "INV/2026/12/000123")]
    pub(super) invoice_number: Option<String>,
    /// ID kasus antrean (penerimaan dana) yang diselesaikan; opsional.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) b2b_payment_receipt_id: Option<String>,
    #[schema(minimum = 1, maximum = 999_999_999_999_i64, example = 1100000)]
    pub(super) amount_idr: i64,
    pub(super) counterparty_kind: ManualSettlementCounterpartyDto,
    /// Ringkasan penyelesaian di luar aplikasi, 1–1.000 karakter. Disimpan terenkripsi; tidak masuk log maupun audit.
    #[schema(min_length = 1, max_length = 1000)]
    pub(super) summary: String,
    /// Slot unggah bukti (`POST /backoffice/v1/bank-transfer-proof-upload-slots`).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) upload_slot_id: String,
}

/// Permintaan catatan pembalik (AC4).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ManualSettlementReversalRequest {
    /// Alasan koreksi, 1–1.000 karakter. Disimpan terenkripsi.
    #[schema(min_length = 1, max_length = 1000)]
    pub(super) summary: String,
    /// Slot unggah bukti koreksi.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) upload_slot_id: String,
}

/// Permintaan keputusan orang kedua.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ManualSettlementDecisionRequest {
    pub(super) decision: ManualSettlementDecisionDto,
}

/// Hasil pencatatan atau keputusan catatan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualSettlementNoteResultDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    status: ManualSettlementApprovalStatusDto,
}

impl From<NoteOutcome> for ManualSettlementNoteResultDto {
    fn from(o: NoteOutcome) -> Self {
        Self {
            id: id(o.id),
            status: o.status.into(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pencatatan atau keputusan catatan.
    ManualSettlementNoteResultEnvelope {
        data: ManualSettlementNoteResultDto
    }
);

// ===== Penutupan manual =====

/// Satu pengajuan penutupan manual (tanpa alasan).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualClosureDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    #[schema(format = DateTime)]
    created_at: String,
    /// Pemanggil adalah pengaju (tidak boleh memutuskan).
    requested_by_me: bool,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    corporate_order_id: String,
    /// Nomor invoice berlaku pesanan.
    #[schema(example = "INV/2026/12/000123")]
    invoice_number: Option<String>,
    #[schema(example = "PT Contoh Sehat Sejahtera")]
    company_legal_name: Option<String>,
    /// Status pesanan saat diajukan.
    from_status: ManualClosureOrderStatusDto,
    /// Status pesanan terkini.
    order_status: ManualClosureOrderStatusDto,
    status: ManualSettlementApprovalStatusDto,
    #[schema(format = DateTime)]
    decided_at: Option<String>,
    decided_by_me: bool,
    /// Catatan penyelesaian yang dirujuk (AC5); opsional.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    manual_settlement_note_id: Option<String>,
}

impl ManualClosureDto {
    pub(super) fn new(r: ClosureRow, me: Uuid) -> Result<Self, CorporateError> {
        Ok(Self {
            id: id(r.id),
            created_at: ts(r.created_at)?,
            requested_by_me: r.requested_by == me,
            corporate_order_id: id(r.corporate_order_id),
            invoice_number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            from_status: order_status(&r.from_status)?,
            order_status: order_status(&r.order_status)?,
            status: ClosureStatus::from_decision(r.decision.as_deref())?.into(),
            decided_at: r.decided_at.map(ts).transpose()?,
            decided_by_me: r.decided_by == Some(me),
            manual_settlement_note_id: r.note_id.map(id),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar pengajuan penutupan.
    ManualClosureListEnvelope {
        items: ManualClosureDto,
        ManualClosureListData
    }
);

/// Detail pengajuan penutupan: data pengajuan dan alasannya (hanya Keuangan; HR tidak pernah melihat alasan, AC9).
#[derive(Serialize, ToSchema)]
pub(super) struct ManualClosureDetailDto {
    closure: ManualClosureDto,
    /// Alasan penutupan; `null` bila kunci datanya sudah dimusnahkan (retensi).
    reason: Option<String>,
}

impl ManualClosureDetailDto {
    pub(super) fn new(d: ClosureDetail, me: Uuid) -> Result<Self, CorporateError> {
        Ok(Self {
            closure: ManualClosureDto::new(d.row, me)?,
            reason: d.reason.map(foundation::Sensitive::into_inner),
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail pengajuan penutupan.
    ManualClosureDetailEnvelope {
        data: ManualClosureDetailDto
    }
);

/// Permintaan pengajuan penutupan manual (AC5).
#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct ManualClosureCreateRequest {
    /// Nomor invoice pesanan yang akan ditutup.
    #[schema(example = "INV/2026/12/000123")]
    pub(super) invoice_number: String,
    /// Alasan penutupan, 1–1.000 karakter (AC7). Disimpan terenkripsi; tidak tampil ke HR.
    #[schema(min_length = 1, max_length = 1000)]
    pub(super) reason: String,
    /// Catatan penyelesaian yang dirujuk; opsional.
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    pub(super) manual_settlement_note_id: Option<String>,
}

/// Hasil pengajuan atau keputusan penutupan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct ManualClosureResultDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    status: ManualSettlementApprovalStatusDto,
    order_status: ManualClosureOrderStatusDto,
}

impl From<ClosureOutcome> for ManualClosureResultDto {
    fn from(o: ClosureOutcome) -> Self {
        Self {
            id: id(o.id),
            status: o.status.into(),
            order_status: o.order_status.into(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pengajuan atau keputusan penutupan.
    ManualClosureResultEnvelope {
        data: ManualClosureResultDto
    }
);
