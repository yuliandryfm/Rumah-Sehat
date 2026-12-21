//! DTO mutasi bank dan pelunasan invoice B2B untuk backoffice Keuangan (US-1910; `openapi/backoffice.json`). Nomor
//! rekening hanya 4 digit terakhir (ADR-029 butir 3, PRD §7.3); isi bukti transfer tidak pernah ada di respons selain
//! URL unduh berumur pendek (AC8). Nama staf tidak ditampilkan (batas modul, TD-562): pelaku ditandai `*_by_me`.

use super::domain::{InvoiceStatus, effective_status};
use super::dto::{CorporateInvoiceStatusDto, TaxInvoiceRefDto, date};
use super::payment::{
    AllocationDecisionOutcome, AllocationLine, AllocationResult, DestinationView, EntryDetail,
    FinanceInvoiceDetail, RecordOutcome,
};
use super::payment_domain::{
    Decision, EntryAllocation, PaymentProgress, RecordStatus, RejectReason, ReversalReason,
    ReviewedStep, entry_allocation, payment_progress,
};
use super::payment_repo::{
    AllocationRow, EntryRow, EntryStats, EventRow, OpenInvoiceRow, PendingRow,
};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::openapi::envelope_schema;
use foundation::Uuid;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::macros::format_description;
use time::{Date, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};

fn ts(t: OffsetDateTime) -> Result<String, CorporateError> {
    t.format(&Rfc3339)
        .map_err(|_| CorporateError::Internal("timestamp"))
}

fn id(u: Uuid) -> String {
    u.hyphenated().to_string()
}

fn last4(number: &str) -> String {
    let n = number.len();
    number.get(n.saturating_sub(4)..).unwrap_or("").to_string()
}

fn record_status(s: &str) -> Result<PaymentRecordStatusDto, CorporateError> {
    RecordStatus::parse(s)
        .map(PaymentRecordStatusDto::from)
        .ok_or(CorporateError::Internal("payment_status_invalid"))
}

/// Mengurai tanggal `YYYY-MM-DD`.
pub(super) fn parse_date(s: &str) -> Option<Date> {
    Date::parse(s, format_description!("[year]-[month]-[day]")).ok()
}

/// Status mutasi dan alokasi (KEPUTUSAN-1540, -1545).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, ToSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentRecordStatusDto {
    /// Menunggu persetujuan orang kedua.
    PendingApproval,
    /// Berlaku.
    Effective,
    /// Ditolak penyetuju (final).
    Rejected,
    /// Pembalik menunggu persetujuan orang kedua.
    ReversalPending,
    /// Dibalik (final).
    Reversed,
}

impl From<RecordStatus> for PaymentRecordStatusDto {
    fn from(s: RecordStatus) -> Self {
        match s {
            RecordStatus::PendingApproval => Self::PendingApproval,
            RecordStatus::Effective => Self::Effective,
            RecordStatus::Rejected => Self::Rejected,
            RecordStatus::ReversalPending => Self::ReversalPending,
            RecordStatus::Reversed => Self::Reversed,
        }
    }
}

impl From<PaymentRecordStatusDto> for RecordStatus {
    fn from(s: PaymentRecordStatusDto) -> Self {
        match s {
            PaymentRecordStatusDto::PendingApproval => Self::PendingApproval,
            PaymentRecordStatusDto::Effective => Self::Effective,
            PaymentRecordStatusDto::Rejected => Self::Rejected,
            PaymentRecordStatusDto::ReversalPending => Self::ReversalPending,
            PaymentRecordStatusDto::Reversed => Self::Reversed,
        }
    }
}

/// Penanda alokasi mutasi Berlaku (US-1910 AC3; Q2 = b: sisa mutasi perlu tindak lanjut).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum EntryAllocationStateDto {
    /// Belum dialokasikan.
    Unallocated,
    /// Sebagian dialokasikan; sisanya perlu tindak lanjut.
    NeedsFollowUp,
    /// Habis dialokasikan.
    FullyAllocated,
}

impl From<EntryAllocation> for EntryAllocationStateDto {
    fn from(s: EntryAllocation) -> Self {
        match s {
            EntryAllocation::Unallocated => Self::Unallocated,
            EntryAllocation::NeedsFollowUp => Self::NeedsFollowUp,
            EntryAllocation::FullyAllocated => Self::FullyAllocated,
        }
    }
}

/// Keadaan pembayaran invoice (US-1910 AC2, AC3).
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentProgressDto {
    /// Belum ada pembayaran Berlaku.
    Unpaid,
    /// Dibayar sebagian; ditandai untuk tindak lanjut, tidak Lunas.
    PartiallyPaid,
    /// Dibayar penuh.
    Settled,
}

impl From<PaymentProgress> for PaymentProgressDto {
    fn from(p: PaymentProgress) -> Self {
        match p {
            PaymentProgress::Unpaid => Self::Unpaid,
            PaymentProgress::PartiallyPaid => Self::PartiallyPaid,
            PaymentProgress::Settled => Self::Settled,
        }
    }
}

/// Status pesanan korporat (UP-80) pada detail invoice Keuangan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum FinanceOrderStatusDto {
    AwaitingPayment,
    PaidAwaitingSchedule,
    Scheduled,
    Completed,
    Cancelled,
    /// Ditutup manual (US-1925 AC6).
    ClosedManually,
}

impl From<CorporateOrderStatus> for FinanceOrderStatusDto {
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

// ===== Rekening tujuan dan ringkasan =====

/// Rekening tujuan aktif untuk formulir catat mutasi (KEPUTUSAN-1544).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BankStatementSettingsDto {
    /// `false` = penagihan korporat belum aktif (`CORPORATE_BILLING_*` kosong); mutasi belum dapat dicatat.
    active: bool,
    #[schema(example = "Bank Contoh")]
    bank_name: Option<String>,
    #[schema(example = "PT Contoh Penerima")]
    account_holder: Option<String>,
    /// 4 digit terakhir rekening tujuan.
    #[schema(example = "2345")]
    account_last4: Option<String>,
}

impl BankStatementSettingsDto {
    pub(super) fn new(v: Option<DestinationView>) -> Self {
        match v {
            Some(v) => Self {
                active: true,
                bank_name: Some(v.bank_name),
                account_holder: Some(v.account_holder),
                account_last4: Some(v.account_last4),
            },
            None => Self {
                active: false,
                bank_name: None,
                account_holder: None,
                account_last4: None,
            },
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons rekening tujuan.
    BankStatementSettingsEnvelope {
        data: BankStatementSettingsDto
    }
);

/// Kartu ringkasan daftar mutasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BankStatementSummaryDto {
    /// Mutasi menunggu keputusan (pencatatan atau pembalik).
    #[schema(example = 3)]
    pending_count: i64,
    /// Total sisa mutasi Berlaku yang belum dialokasikan (Rupiah).
    #[schema(example = 500000)]
    unallocated_idr: i64,
    /// Mutasi Berlaku yang sebagian dialokasikan (perlu tindak lanjut).
    #[schema(example = 1)]
    follow_up_count: i64,
}

impl From<EntryStats> for BankStatementSummaryDto {
    fn from(s: EntryStats) -> Self {
        Self {
            pending_count: s.pending,
            unallocated_idr: s.remaining_idr,
            follow_up_count: s.follow_up,
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons ringkasan mutasi.
    BankStatementSummaryEnvelope {
        data: BankStatementSummaryDto
    }
);

// ===== Mutasi =====

/// Parameter daftar mutasi.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct BankStatementListParams {
    /// Saring status.
    pub(super) status: Option<PaymentRecordStatusDto>,
    /// Cari referensi bank atau nama pengirim (tanpa beda huruf besar/kecil).
    pub(super) q: Option<String>,
    /// Cursor dari `data.next_cursor` halaman sebelumnya (opaque).
    pub(super) cursor: Option<String>,
    /// Jumlah item (1-100, bawaan 20).
    #[param(minimum = 1, maximum = 100)]
    pub(super) limit: Option<i64>,
}

/// Satu mutasi bank (transfer masuk dari rekening koran).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BankStatementEntryDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    bank_statement_entry_id: String,
    status: PaymentRecordStatusDto,
    #[schema(example = 1)]
    version: i32,
    #[schema(format = Date, example = "2026-12-07")]
    value_date: String,
    /// Referensi bank (huruf besar).
    #[schema(example = "MLN0612-90417")]
    bank_reference: String,
    #[schema(example = 3090000)]
    amount_idr: i64,
    #[schema(example = "PT CONTOH SEJAHTERA")]
    payer_name: String,
    /// 4 digit terakhir rekening pengirim.
    #[schema(example = "0918")]
    payer_account_last4: String,
    transfer_note: Option<String>,
    #[schema(example = "Bank Contoh")]
    destination_bank_name: String,
    /// 4 digit terakhir rekening tujuan.
    #[schema(example = "2345")]
    destination_account_last4: String,
    /// Jumlah alokasi hidup (menunggu, Berlaku, pembalik menunggu).
    #[schema(example = 2590000)]
    allocated_idr: i64,
    /// Jumlah alokasi Berlaku (termasuk yang pembaliknya menunggu).
    #[schema(example = 2590000)]
    effective_allocated_idr: i64,
    /// Sisa yang belum dialokasikan.
    #[schema(example = 500000)]
    unallocated_idr: i64,
    allocation_state: EntryAllocationStateDto,
    #[schema(format = DateTime)]
    recorded_at: String,
    /// Mutasi ini dicatat oleh pemanggil (pemanggil tidak dapat menyetujuinya).
    recorded_by_me: bool,
}

impl BankStatementEntryDto {
    pub(super) fn new(r: EntryRow, me: Uuid) -> Result<Self, CorporateError> {
        let remaining = r.amount_idr - r.allocated_idr;
        Ok(Self {
            bank_statement_entry_id: id(r.id),
            status: record_status(&r.status)?,
            version: r.version,
            value_date: date(r.value_date)?,
            bank_reference: r.bank_reference,
            amount_idr: r.amount_idr,
            payer_name: r.payer_name,
            payer_account_last4: r.payer_account_last4,
            transfer_note: r.transfer_note,
            destination_bank_name: r.destination_bank_name,
            destination_account_last4: last4(&r.destination_account_number),
            allocated_idr: r.allocated_idr,
            effective_allocated_idr: r.effective_allocated_idr,
            unallocated_idr: remaining,
            allocation_state: entry_allocation(r.amount_idr, r.allocated_idr).into(),
            recorded_at: ts(r.created_at)?,
            recorded_by_me: r.created_by == me,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons daftar mutasi.
    BankStatementEntryListEnvelope {
        page: BankStatementEntryDto,
        BankStatementEntryPageData
    }
);

/// Satu langkah riwayat status mutasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentHistoryDto {
    #[schema(example = 2)]
    version: i32,
    from_status: Option<PaymentRecordStatusDto>,
    to_status: PaymentRecordStatusDto,
    #[schema(example = "not_on_statement")]
    reason_code: Option<String>,
    /// Langkah ini oleh pemanggil.
    by_me: bool,
    #[schema(format = DateTime)]
    at: String,
}

impl PaymentHistoryDto {
    fn new(e: EventRow, me: Uuid) -> Result<Self, CorporateError> {
        Ok(Self {
            version: e.version,
            from_status: e.from_status.as_deref().map(record_status).transpose()?,
            to_status: record_status(&e.to_status)?,
            reason_code: e.reason_code,
            by_me: e.actor_account_id == me,
            at: ts(e.created_at)?,
        })
    }
}

/// Satu alokasi mutasi ke invoice.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentAllocationDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    b2b_payment_allocation_id: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    bank_statement_entry_id: String,
    #[schema(example = "MLN0612-90417")]
    bank_reference: String,
    #[schema(format = Date, example = "2026-12-07")]
    value_date: String,
    #[schema(example = "PT CONTOH SEJAHTERA")]
    payer_name: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    corporate_client_id: String,
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    #[schema(example = 2590000)]
    amount_idr: i64,
    status: PaymentRecordStatusDto,
    #[schema(example = 1)]
    version: i32,
    /// Admin mengonfirmasi peringatan lintas perusahaan saat mengalokasikan (Q5 = A).
    cross_company_acknowledged: bool,
    /// Pengalokasi adalah pemanggil.
    recorded_by_me: bool,
    /// Langkah terakhir (pengajuan atau keputusan) oleh pemanggil (pemanggil tidak dapat memutuskan langkah yang
    /// menunggu).
    last_step_by_me: bool,
    #[schema(example = "wrong_invoice")]
    last_reason_code: Option<String>,
    invoice_status: CorporateInvoiceStatusDto,
    #[schema(format = DateTime)]
    recorded_at: String,
}

impl PaymentAllocationDto {
    pub(super) fn new(a: AllocationRow, me: Uuid) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_payment_allocation_id: id(a.id),
            bank_statement_entry_id: id(a.bank_statement_entry_id),
            bank_reference: a.bank_reference,
            value_date: date(a.value_date)?,
            payer_name: a.payer_name,
            b2b_invoice_id: id(a.b2b_invoice_id),
            invoice_number: a.invoice_number,
            corporate_client_id: id(a.corporate_client_id),
            company_legal_name: a.company_legal_name,
            amount_idr: a.amount_idr,
            status: record_status(&a.status)?,
            version: a.version,
            cross_company_acknowledged: a.cross_company_acknowledged,
            recorded_by_me: a.created_by == me,
            last_step_by_me: a.last_actor == me,
            last_reason_code: a.last_reason_code,
            invoice_status: InvoiceStatus::parse(&a.invoice_status)
                .ok_or(CorporateError::Internal("b2b_invoice_row_invalid"))?
                .into(),
            recorded_at: ts(a.created_at)?,
        })
    }
}

/// Detail mutasi: data, riwayat status, dan alokasinya.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct BankStatementEntryDetailDto {
    entry: BankStatementEntryDto,
    /// Pelaku langkah terakhir adalah pemanggil (pemanggil tidak dapat memutuskan langkah yang menunggu).
    last_step_by_me: bool,
    history: Vec<PaymentHistoryDto>,
    allocations: Vec<PaymentAllocationDto>,
}

impl BankStatementEntryDetailDto {
    pub(super) fn new(d: EntryDetail, me: Uuid) -> Result<Self, CorporateError> {
        let last_step_by_me = d.events.last().is_some_and(|e| e.actor_account_id == me);
        Ok(Self {
            entry: BankStatementEntryDto::new(d.entry, me)?,
            last_step_by_me,
            history: d
                .events
                .into_iter()
                .map(|e| PaymentHistoryDto::new(e, me))
                .collect::<Result<_, _>>()?,
            allocations: d
                .allocations
                .into_iter()
                .map(|a| PaymentAllocationDto::new(a, me))
                .collect::<Result<_, _>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail mutasi.
    BankStatementEntryDetailEnvelope {
        data: BankStatementEntryDetailDto
    }
);

/// Permintaan mencatat mutasi.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct BankStatementEntryCreateRequest {
    /// Tanggal valuta di rekening koran (WIB), tidak setelah hari ini.
    #[schema(format = Date, example = "2026-12-07")]
    pub(super) value_date: String,
    /// Referensi bank seperti di rekening koran (dinormalkan huruf besar).
    #[schema(example = "MLN0612-90417", max_length = 100)]
    pub(super) bank_reference: String,
    /// Nominal masuk (Rupiah, bilangan bulat).
    #[schema(example = 3090000, minimum = 1, maximum = 999999999999_i64)]
    pub(super) amount_idr: i64,
    /// Nama pengirim seperti di rekening koran.
    #[schema(example = "PT CONTOH SEJAHTERA", max_length = 200)]
    pub(super) payer_name: String,
    /// Tepat 4 digit terakhir rekening pengirim (nomor lengkap tidak disimpan).
    #[schema(example = "0918", pattern = "^[0-9]{4}$")]
    pub(super) payer_account_last4: String,
    /// Berita transfer (opsional, maksimal 140 karakter).
    #[schema(example = "IV-261206-7K3QXP", max_length = 140)]
    pub(super) transfer_note: Option<String>,
    /// ID slot dari `POST /backoffice/v1/bank-transfer-proof-upload-slots` yang berkas buktinya sudah diunggah.
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) upload_slot_id: String,
}

/// Hasil pencatatan atau keputusan.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentRecordResultDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    id: String,
    status: PaymentRecordStatusDto,
    #[schema(example = 1)]
    version: i32,
}

impl From<RecordOutcome> for PaymentRecordResultDto {
    fn from(o: RecordOutcome) -> Self {
        Self {
            id: id(o.id),
            status: o.status.into(),
            version: o.version,
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons pencatatan atau keputusan.
    PaymentRecordResultEnvelope {
        data: PaymentRecordResultDto
    }
);

/// Keputusan orang kedua.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentDecisionDto {
    /// Setujui.
    Approve,
    /// Tolak (wajib `reason_code`).
    Reject,
}

impl From<PaymentDecisionDto> for Decision {
    fn from(d: PaymentDecisionDto) -> Self {
        match d {
            PaymentDecisionDto::Approve => Self::Approve,
            PaymentDecisionDto::Reject => Self::Reject,
        }
    }
}

/// Alasan penolakan (label DRAF, TD-561).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentRejectReasonDto {
    /// Tidak ada di rekening koran.
    NotOnStatement,
    /// Data tidak cocok dengan rekening koran atau invoice.
    DataMismatch,
    /// Lainnya.
    Other,
}

impl From<PaymentRejectReasonDto> for RejectReason {
    fn from(r: PaymentRejectReasonDto) -> Self {
        match r {
            PaymentRejectReasonDto::NotOnStatement => Self::NotOnStatement,
            PaymentRejectReasonDto::DataMismatch => Self::DataMismatch,
            PaymentRejectReasonDto::Other => Self::Other,
        }
    }
}

/// Permintaan keputusan orang kedua atas mutasi atau alokasi yang menunggu.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PaymentDecisionRequest {
    pub(super) decision: PaymentDecisionDto,
    /// Menyetujui pencatatan mutasi wajib `true`: mutasi sudah dicocokkan dengan rekening koran (AC6, KEPUTUSAN-1541).
    /// Diabaikan untuk keputusan lain.
    #[serde(default)]
    pub(super) statement_checked: bool,
    /// Wajib bila `decision = reject`.
    pub(super) reason_code: Option<PaymentRejectReasonDto>,
    /// Versi catatan yang ditinjau penyetuju (dari antrean atau detail). Berbeda dengan versi terkini = `409 3005`
    /// tanpa efek dan tanpa event (BLOKIR-1 review keamanan US-1910).
    #[schema(minimum = 1, example = 1)]
    pub(super) expected_version: i32,
    /// Status menunggu yang ditinjau penyetuju. Berbeda dengan status terkini (mis. pembalik diminta sesudah layar
    /// dibuka) = `409 3005` tanpa efek dan tanpa event.
    pub(super) expected_status: PaymentAwaitingStatusDto,
}

/// Status menunggu keputusan yang ditinjau penyetuju.
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentAwaitingStatusDto {
    /// Pencatatan menunggu persetujuan.
    PendingApproval,
    /// Pembalik menunggu persetujuan.
    ReversalPending,
}

impl PaymentDecisionRequest {
    /// Langkah yang ditinjau penyetuju.
    pub(super) fn reviewed(&self) -> ReviewedStep {
        ReviewedStep {
            status: match self.expected_status {
                PaymentAwaitingStatusDto::PendingApproval => RecordStatus::PendingApproval,
                PaymentAwaitingStatusDto::ReversalPending => RecordStatus::ReversalPending,
            },
            version: self.expected_version,
        }
    }
}

/// Alasan pembalik (label DRAF, TD-561).
#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum PaymentReversalReasonDto {
    /// Dialokasikan ke invoice yang salah.
    WrongInvoice,
    /// Nominal salah.
    WrongAmount,
    /// Data mutasi salah dicatat.
    WrongEntryData,
    /// Lainnya.
    Other,
}

impl From<PaymentReversalReasonDto> for ReversalReason {
    fn from(r: PaymentReversalReasonDto) -> Self {
        match r {
            PaymentReversalReasonDto::WrongInvoice => Self::WrongInvoice,
            PaymentReversalReasonDto::WrongAmount => Self::WrongAmount,
            PaymentReversalReasonDto::WrongEntryData => Self::WrongEntryData,
            PaymentReversalReasonDto::Other => Self::Other,
        }
    }
}

/// Permintaan pembalik.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PaymentReversalRequest {
    pub(super) reason_code: PaymentReversalReasonDto,
}

// ===== Alokasi =====

/// Satu baris alokasi yang diminta.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PaymentAllocationLineRequest {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    pub(super) b2b_invoice_id: String,
    /// Nominal untuk invoice ini: tidak melebihi sisa tagihannya (Q2 = b).
    #[schema(example = 2590000, minimum = 1)]
    pub(super) amount_idr: i64,
}

/// Permintaan alokasi mutasi ke satu atau beberapa invoice.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(super) struct PaymentAllocationCreateRequest {
    /// Kunci idempotensi buatan klien (UUID baru per percobaan alokasi; kiriman ulang memakai yang sama).
    #[schema(example = "0193a1b2-c3d4-7e5f-8a6b-7c8d9e0f1a2b")]
    pub(super) client_request_id: String,
    /// 1-20 invoice berbeda.
    pub(super) allocations: Vec<PaymentAllocationLineRequest>,
    /// Konfirmasi peringatan lintas perusahaan (Q5 = A); wajib `true` bila server menjawab `3146`.
    #[serde(default)]
    pub(super) cross_company_acknowledged: bool,
}

impl PaymentAllocationCreateRequest {
    /// Baris alokasi; ID invoice tidak sah = `None` (dijawab galat per field).
    pub(super) fn lines(&self) -> Result<Vec<AllocationLine>, Vec<envelope::FieldError>> {
        let mut out = Vec::with_capacity(self.allocations.len());
        let mut errors = Vec::new();
        for (i, l) in self.allocations.iter().enumerate() {
            match Uuid::parse_str(&l.b2b_invoice_id) {
                Ok(u) => out.push(AllocationLine {
                    b2b_invoice_id: u,
                    amount_idr: l.amount_idr,
                }),
                Err(_) => errors.push(envelope::FieldError::new(
                    format!("allocations[{i}].b2b_invoice_id"),
                    "invalid_format",
                    "Invoice tidak valid",
                )),
            }
        }
        if errors.is_empty() {
            Ok(out)
        } else {
            Err(errors)
        }
    }
}

/// Hasil permintaan alokasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentAllocationCreatedDto {
    /// Alokasi yang tercatat (menunggu persetujuan orang kedua).
    b2b_payment_allocation_ids: Vec<String>,
    /// `true` = kiriman ulang dengan kunci yang sama; tidak ada alokasi baru.
    replayed: bool,
}

impl From<AllocationResult> for PaymentAllocationCreatedDto {
    fn from(r: AllocationResult) -> Self {
        Self {
            b2b_payment_allocation_ids: r.allocation_ids.into_iter().map(id).collect(),
            replayed: r.replayed,
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons alokasi.
    PaymentAllocationCreatedEnvelope {
        data: PaymentAllocationCreatedDto,
        created
    }
);

/// Hasil keputusan alokasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct PaymentAllocationDecisionDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    b2b_payment_allocation_id: String,
    status: PaymentRecordStatusDto,
    #[schema(example = 2)]
    version: i32,
    /// Status invoice sesudah keputusan (`paid` bila alokasi ini melunasi invoice).
    invoice_status: CorporateInvoiceStatusDto,
}

impl From<AllocationDecisionOutcome> for PaymentAllocationDecisionDto {
    fn from(o: AllocationDecisionOutcome) -> Self {
        Self {
            b2b_payment_allocation_id: id(o.record.id),
            status: o.record.status.into(),
            version: o.record.version,
            invoice_status: o.invoice_status.into(),
        }
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons keputusan alokasi.
    PaymentAllocationDecisionEnvelope {
        data: PaymentAllocationDecisionDto
    }
);

// ===== Antrean persetujuan =====

/// Jenis catatan di antrean persetujuan.
#[derive(Debug, Clone, Copy, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub(super) enum FinanceApprovalKindDto {
    /// Mutasi bank.
    BankStatementEntry,
    /// Alokasi pembayaran.
    PaymentAllocation,
}

/// Satu catatan yang menunggu keputusan orang kedua.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FinanceApprovalDto {
    kind: FinanceApprovalKindDto,
    /// ID mutasi atau alokasi (sesuai `kind`).
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8059")]
    id: String,
    /// `pending_approval` = pencatatan baru; `reversal_pending` = pembalik.
    status: PaymentRecordStatusDto,
    #[schema(example = 1)]
    version: i32,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8057")]
    bank_statement_entry_id: String,
    #[schema(example = "MLN0612-90417")]
    bank_reference: String,
    #[schema(format = Date, example = "2026-12-07")]
    value_date: String,
    #[schema(example = "PT CONTOH SEJAHTERA")]
    payer_name: String,
    /// Nominal mutasi.
    #[schema(example = 3090000)]
    entry_amount_idr: i64,
    /// Nominal catatan (mutasi atau alokasi).
    #[schema(example = 2590000)]
    amount_idr: i64,
    b2b_invoice_id: Option<String>,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: Option<String>,
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: Option<String>,
    /// Alokasi lintas perusahaan yang dikonfirmasi pengalokasi (Q5 = A); `null` untuk mutasi.
    cross_company_acknowledged: Option<bool>,
    /// Alasan pembalik.
    #[schema(example = "wrong_invoice")]
    reason_code: Option<String>,
    /// Pengaju adalah pemanggil: pemanggil tidak dapat memutuskan (AC7).
    requested_by_me: bool,
    #[schema(format = DateTime)]
    requested_at: String,
}

impl FinanceApprovalDto {
    pub(super) fn new(r: PendingRow, me: Uuid) -> Result<Self, CorporateError> {
        let kind = match r.kind.as_str() {
            "entry" => FinanceApprovalKindDto::BankStatementEntry,
            "allocation" => FinanceApprovalKindDto::PaymentAllocation,
            _ => return Err(CorporateError::Internal("pending_kind")),
        };
        Ok(Self {
            kind,
            id: id(r.id),
            status: record_status(&r.status)?,
            version: r.version,
            bank_statement_entry_id: id(r.bank_statement_entry_id),
            bank_reference: r.bank_reference,
            value_date: date(r.value_date)?,
            payer_name: r.payer_name,
            entry_amount_idr: r.entry_amount_idr,
            amount_idr: r.amount_idr,
            b2b_invoice_id: r.b2b_invoice_id.map(id),
            invoice_number: r.invoice_number,
            company_legal_name: r.company_legal_name,
            cross_company_acknowledged: r.cross_company_acknowledged,
            reason_code: r.reason_code,
            requested_by_me: r.requested_by == me,
            requested_at: ts(r.requested_at)?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons antrean persetujuan.
    FinanceApprovalListEnvelope {
        items: FinanceApprovalDto,
        FinanceApprovalListData
    }
);

// ===== Invoice untuk Keuangan =====

/// Parameter pencarian invoice terbuka.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(super) struct AllocatableInvoiceParams {
    /// Cari nomor invoice atau nama perusahaan.
    pub(super) q: Option<String>,
}

/// Invoice Terbit yang dapat menerima alokasi.
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct AllocatableInvoiceDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    corporate_client_id: String,
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
    /// Alokasi Berlaku.
    #[schema(example = 0)]
    paid_idr: i64,
    /// Alokasi menunggu persetujuan.
    #[schema(example = 0)]
    pending_idr: i64,
    /// Sisa yang masih dapat dialokasikan (total dikurangi Berlaku dan menunggu).
    #[schema(example = 3052500)]
    remaining_idr: i64,
}

impl AllocatableInvoiceDto {
    pub(super) fn new(r: OpenInvoiceRow) -> Result<Self, CorporateError> {
        Ok(Self {
            b2b_invoice_id: id(r.id),
            invoice_number: r.invoice_number,
            corporate_client_id: id(r.corporate_client_id),
            company_legal_name: r.company_legal_name,
            service_name: r.service_name,
            due_date: date(r.due_date)?,
            total_idr: r.total_idr,
            paid_idr: r.effective_idr,
            pending_idr: r.pending_idr,
            remaining_idr: r.total_idr - r.effective_idr - r.pending_idr,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons invoice terbuka.
    AllocatableInvoiceListEnvelope {
        items: AllocatableInvoiceDto,
        AllocatableInvoiceListData
    }
);

/// Detail invoice untuk Keuangan: pembayaran dan alokasi (tanpa NPWP dan alamat).
#[derive(Debug, Serialize, ToSchema)]
pub(super) struct FinanceInvoiceDetailDto {
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8058")]
    b2b_invoice_id: String,
    #[schema(example = "IV-261206-7K3QXP")]
    invoice_number: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8055")]
    corporate_client_id: String,
    #[schema(example = "PT Contoh Sejahtera")]
    company_legal_name: String,
    #[schema(example = "01890a5d-ac96-774b-bcce-b302099a8056")]
    corporate_order_id: String,
    #[schema(example = "Paket MCU dasar")]
    service_name: String,
    #[schema(format = Date, example = "2026-12-06")]
    issue_date: String,
    #[schema(format = Date, example = "2026-12-20")]
    due_date: String,
    #[schema(example = 3052500)]
    total_idr: i64,
    /// Nama badan klinik penerbit invoice (salinan saat terbit, US-1909 AC1, KEPUTUSAN-1950). `null` untuk invoice lama
    /// yang terbit sebelum invoice atas nama klinik.
    #[schema(example = "PT Klinik Contoh Sehat")]
    issuer_legal_name: Option<String>,
    /// Rekening tujuan pada invoice lama (transfer manual). `null` untuk invoice atas nama klinik yang dibayar lewat
    /// payment gateway (US-1909 AC7, CR-057).
    #[schema(example = "Bank Contoh")]
    destination_bank_name: Option<String>,
    /// 4 digit terakhir rekening tujuan pada invoice lama; `null` untuk invoice tanpa rekening.
    #[schema(example = "2345")]
    destination_account_last4: Option<String>,
    /// Terbit yang melewati jatuh tempo tampil `overdue`.
    status: CorporateInvoiceStatusDto,
    order_status: Option<FinanceOrderStatusDto>,
    /// Alokasi Berlaku (termasuk yang pembaliknya menunggu).
    #[schema(example = 2590000)]
    paid_idr: i64,
    /// Alokasi menunggu persetujuan.
    #[schema(example = 0)]
    pending_idr: i64,
    /// Total dikurangi Berlaku.
    #[schema(example = 462500)]
    outstanding_idr: i64,
    /// Dibayar sebagian = ditandai untuk tindak lanjut (AC3).
    payment_progress: PaymentProgressDto,
    allocations: Vec<PaymentAllocationDto>,
    /// Nomor faktur pajak klinik yang dicatat Keuangan beserta yang sudah dibalik, terbaru dulu (US-1926 AC4). Paling
    /// banyak satu berstatus `active`.
    tax_invoice_refs: Vec<TaxInvoiceRefDto>,
}

impl FinanceInvoiceDetailDto {
    pub(super) fn new(
        d: FinanceInvoiceDetail,
        me: Uuid,
        today: Date,
    ) -> Result<Self, CorporateError> {
        let i = d.invoice;
        let status = InvoiceStatus::parse(&i.status)
            .ok_or(CorporateError::Internal("b2b_invoice_row_invalid"))?;
        let order_status = i
            .order_status
            .as_deref()
            .map(|s| {
                CorporateOrderStatus::parse(s)
                    .map(FinanceOrderStatusDto::from)
                    .ok_or(CorporateError::Internal("order_status_invalid"))
            })
            .transpose()?;
        let mut paid = 0_i64;
        let mut pending = 0_i64;
        for a in &d.allocations {
            match RecordStatus::parse(&a.status) {
                Some(RecordStatus::Effective | RecordStatus::ReversalPending) => {
                    paid += a.amount_idr
                }
                Some(RecordStatus::PendingApproval) => pending += a.amount_idr,
                Some(RecordStatus::Rejected | RecordStatus::Reversed) => {}
                None => return Err(CorporateError::Internal("payment_status_invalid")),
            }
        }
        Ok(Self {
            b2b_invoice_id: id(i.id),
            invoice_number: i.invoice_number,
            corporate_client_id: id(i.corporate_client_id),
            company_legal_name: i.company_legal_name,
            corporate_order_id: id(i.corporate_order_id),
            service_name: i.service_name,
            issue_date: date(i.issue_date)?,
            due_date: date(i.due_date)?,
            total_idr: i.total_idr,
            issuer_legal_name: i.issuer_legal_name,
            destination_bank_name: i.bank_name,
            destination_account_last4: i.bank_account_number.as_deref().map(last4),
            status: effective_status(status, i.due_date, today).into(),
            order_status,
            paid_idr: paid,
            pending_idr: pending,
            outstanding_idr: i.total_idr - paid,
            payment_progress: payment_progress(paid, i.total_idr).into(),
            allocations: d
                .allocations
                .into_iter()
                .map(|a| PaymentAllocationDto::new(a, me))
                .collect::<Result<_, _>>()?,
            tax_invoice_refs: d
                .tax_invoice_refs
                .into_iter()
                .map(|t| TaxInvoiceRefDto::new(t, me))
                .collect::<Result<_, _>>()?,
        })
    }
}

envelope_schema!(
    /// Bentuk dokumentasi respons detail invoice Keuangan.
    FinanceInvoiceDetailEnvelope {
        data: FinanceInvoiceDetailDto
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    // trace: ADR-029 butir 3 (rekening hanya 4 digit terakhir)
    #[test]
    fn account_numbers_leave_only_last4() {
        assert_eq!(last4("0000012345"), "2345");
        assert_eq!(last4("123"), "123");
    }

    // trace: KEPUTUSAN-1540 (kode status API sama dengan kode database)
    #[test]
    fn record_status_dto_round_trips() {
        for s in RecordStatus::ALL {
            let dto = PaymentRecordStatusDto::from(s);
            assert_eq!(RecordStatus::from(dto), s);
            let json = serde_json::to_value(dto).unwrap_or_default();
            assert_eq!(json.as_str(), Some(s.as_str()));
        }
    }

    #[test]
    fn dates_parse_iso_only() {
        assert!(parse_date("2026-12-07").is_some());
        assert!(parse_date("07-12-2026").is_none());
        assert!(parse_date("2026-02-30").is_none());
    }
}
