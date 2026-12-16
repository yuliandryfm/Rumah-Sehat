//! Use case mutasi bank dan pelunasan invoice B2B oleh Keuangan (US-1910, BR-141, AB-82, ADR-015 butir 4, ADR-029
//! butir 3; KEPUTUSAN-1540..1551). Modul kritis T1 (pembayaran).
//!
//! Alur harian (keputusan user Q1 = A): Keuangan mencatat mutasi dari rekening koran beserta bukti transfer
//! (menunggu persetujuan), orang kedua memeriksanya terhadap rekening koran lalu menyetujui atau menolak; mutasi
//! Berlaku dialokasikan ke satu atau beberapa invoice (menunggu persetujuan); alokasi yang disetujui orang kedua dan
//! membuat alokasi Berlaku sama dengan total invoice menjadikan invoice Lunas dan pesanan "Lunas, menunggu jadwal"
//! (AC2). Koreksi = pembalik yang juga disetujui orang kedua (AC5). Jurnal belum diposting (TD-560).
//!
//! Setiap perubahan satu transaksi `audit::in_audited_tx` dengan event E-08 (mutasi, alokasi, invoice) dan E-09
//! (pesanan) di transaksi yang sama. Proyeksi dikunci (`FOR UPDATE`) sebelum diperiksa; database menegakkan ulang
//! batas, empat mata, dan kunci unik (trigger dan indeks; pelanggarannya dipetakan ke kode yang sama). Nomor
//! rekening di audit hanya 4 digit terakhir; isi bukti transfer tidak pernah masuk log maupun audit (AC8).

use super::config::CorporateBilling;
use super::domain::{InvoiceStatus, wib_date};
use super::payment_domain::{
    AllocationCheck, CROSS_COMPANY, CrossCompanyCheck, Decision, MAX_AMOUNT_IDR, PAID_REVERSAL,
    RecordRules, RecordStatus, RejectReason, ReversalReason, ReviewedStep, check_allocations,
    cross_company, decision_target, is_last4, may_decide, may_reverse_allocation, normalize_note,
    normalize_payer_name, normalize_reference, payer_matches_company, reviewed_step_is_current,
    value_date_ok,
};
use super::payment_repo::{
    self as repo, ALLOC_ENTRY_AMOUNT, ALLOC_ENTRY_EFFECTIVE, ALLOC_INVOICE_AMOUNT,
    ALLOC_INVOICE_OPEN, ALLOC_INVOICE_PAID, ALLOC_REQUEST_UNIQUE, AllocationStatusStore,
    ENTRY_KEY_UNIQUE, ENTRY_LIVE_ALLOCATIONS, EntryStatusStore, InvoiceBalance, NewAllocation,
    NewEntry, PaymentRepoError,
};
use super::repo::InvoiceActor;
use super::service::{self as invoice_service, INVOICE_POLICY, transition_error};
use crate::modules::corporate::error::CorporateError;
use crate::modules::corporate::order::ORDER_POLICY;
use crate::modules::corporate::order::domain::CorporateOrderStatus;
use crate::modules::corporate::order::repo::OrderActor;
use crate::modules::corporate::order::service::{self as order_service, OrderTransitionError};
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, FileStorage,
    UploadPurpose, UploadSlotRequest, UploadTicket, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use foundation::{Clock, CorrelationId, FixedClock, Idr, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::{Connection, PgConnection, PgPool};
use status_flow::{Step, TransitionError};
use std::collections::BTreeSet;
use std::sync::Arc;
use time::Date;

/// Pola rute untuk security log (bukan URL berisi ID).
pub(super) const ENTRY_ROUTE: &str = "/backoffice/v1/bank-statement-entries";
pub(super) const ENTRY_DECISION_ROUTE: &str =
    "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/decision";
pub(super) const ENTRY_REVERSAL_ROUTE: &str =
    "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/reversal";
pub(super) const ALLOCATE_ROUTE: &str =
    "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/allocations";
pub(super) const ALLOCATION_DECISION_ROUTE: &str =
    "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/decision";
pub(super) const ALLOCATION_REVERSAL_ROUTE: &str =
    "/backoffice/v1/payment-allocations/{b2b_payment_allocation_id}/reversal";
pub(super) const PROOF_SLOT_ROUTE: &str = "/backoffice/v1/bank-transfer-proof-upload-slots";
pub(super) const PROOF_DOWNLOAD_ROUTE: &str =
    "/backoffice/v1/bank-statement-entries/{bank_statement_entry_id}/proof-download-url";

/// Slot unggah bukti transfer per akun per jam (pola dokumen perusahaan; NFR-SEC-08).
const PROOF_SLOTS_PER_WINDOW: i64 = 30;
const PROOF_SLOT_WINDOW: std::time::Duration = std::time::Duration::from_secs(3600);
/// Paling banyak invoice per permintaan alokasi.
pub(super) const MAX_ALLOCATION_LINES: usize = 20;
/// Batas antrean persetujuan yang ditampilkan.
const PENDING_LIMIT: i64 = 200;
/// Hasil pencarian invoice terbuka.
const OPEN_INVOICE_LIMIT: i64 = 20;
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Kebijakan audit mutasi bank (ADR-009 butir 7). Rekening tujuan hanya 4 digit terakhir; referensi bank, nama
/// pengirim, dan berita transfer tidak dicatat (dapat memuat deret digit panjang atau nama orang).
static ENTRY_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "bank_statement_entry",
    &[
        FieldRule::value("status"),
        FieldRule::value("amount_idr"),
        FieldRule::value("reason_code"),
        FieldRule::value("statement_checked"),
        FieldRule::last4("destination_account_number"),
    ],
);

/// Kebijakan audit alokasi pembayaran. Konfirmasi lintas perusahaan dicatat (Q5 = A, KEPUTUSAN-1550).
static ALLOCATION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_payment_allocation",
    &[
        FieldRule::value("status"),
        FieldRule::value("amount_idr"),
        FieldRule::value("b2b_invoice_id"),
        FieldRule::value("bank_statement_entry_id"),
        FieldRule::value("reason_code"),
        FieldRule::value("cross_company_acknowledged"),
    ],
);

/// Dependensi use case.
pub(super) struct PaymentDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: &'a FileStorage,
    pub(super) billing: &'a CorporateBilling,
}

/// Isian mutasi baru (sudah diurai dari JSON, belum dinormalkan).
pub(super) struct NewEntryInput {
    pub(super) value_date: Option<Date>,
    pub(super) bank_reference: String,
    pub(super) amount_idr: i64,
    pub(super) payer_name: String,
    pub(super) payer_account_last4: String,
    pub(super) transfer_note: Option<String>,
    pub(super) upload_slot_id: Option<Uuid>,
}

/// Satu baris permintaan alokasi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct AllocationLine {
    pub(super) b2b_invoice_id: Uuid,
    pub(super) amount_idr: i64,
}

/// Rekening tujuan aktif (konfigurasi penagihan, KEPUTUSAN-1544); hanya 4 digit terakhir yang keluar.
pub(super) struct DestinationView {
    pub(super) bank_name: String,
    pub(super) account_holder: String,
    pub(super) account_last4: String,
}

/// Hasil pencatatan atau keputusan atas satu catatan.
#[derive(Debug, Clone, Copy)]
pub(super) struct RecordOutcome {
    pub(super) id: Uuid,
    pub(super) status: RecordStatus,
    pub(super) version: i32,
}

/// Hasil keputusan alokasi: termasuk apakah invoice menjadi Lunas atau kembali Terbit.
#[derive(Debug, Clone, Copy)]
pub(super) struct AllocationDecisionOutcome {
    pub(super) record: RecordOutcome,
    pub(super) invoice_status: InvoiceStatus,
}

fn db(e: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03). Deadlock (`40P01`) dan kegagalan
    // serialisasi (`40001`) berarti transaksi lain sedang mengubah catatan yang sama: transaksi dibatalkan utuh, jadi
    // aman diulang; dijawab `3005` (muat ulang lalu ulangi), bukan `500` (review US-1910).
    if repo::is_lock_conflict(&e) {
        return lock_conflict();
    }
    CorporateError::Database
}

/// Konflik kunci yang dapat diulang: `3005` (muat ulang lalu ulangi), dicatat sebagai peringatan tanpa isi baris.
fn lock_conflict() -> CorporateError {
    tracing::warn!("payment_lock_conflict");
    CorporateError::StatusConflict
}

fn last4(number: &str) -> String {
    let n = number.len();
    number.get(n.saturating_sub(4)..).unwrap_or("").to_string()
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, CorporateError> {
    let code = |v: &str| Code::new(v).map_err(|_| CorporateError::Internal("actor"));
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Actor::account(
        principal.account_id(),
        code(principal.account_type().as_str())?,
        roles,
    ))
}

pub(super) fn context(
    principal: &Principal,
    route: &'static str,
) -> Result<AuditContext, CorporateError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = route, "client_ip_missing");
        CorporateError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

/// Pertahanan berlapis di belakang kebijakan rute: mencatat, mengalokasikan, meminta pembalik, dan membuka bukti
/// hanya Keuangan; memutuskan Keuangan atau Super Admin (AC6, AC7, KEPUTUSAN-1543).
fn require_finance(principal: &Principal, route: &'static str) -> Result<(), CorporateError> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(CorporateError::Forbidden)
    }
}

fn require_approver(principal: &Principal, route: &'static str) -> Result<(), CorporateError> {
    if principal.has_sub_role(AdminSubRole::Finance)
        || principal.has_sub_role(AdminSubRole::SuperAdmin)
    {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(CorporateError::Forbidden)
    }
}

fn audited(e: AuditedTxError<CorporateError>) -> CorporateError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    }
}

/// Peta constraint database ke kode respons (lapis kedua; aplikasi memeriksa lebih dulu).
fn constraint_error(constraint: Option<&str>) -> CorporateError {
    match constraint {
        Some(ENTRY_KEY_UNIQUE) => CorporateError::PaymentEntryDuplicate,
        Some(ALLOC_ENTRY_AMOUNT) => CorporateError::AllocationExceedsEntry,
        Some(ALLOC_INVOICE_AMOUNT) => CorporateError::AllocationExceedsInvoice,
        Some(ALLOC_INVOICE_OPEN) => CorporateError::InvoiceNotAllocatable,
        Some(ALLOC_INVOICE_PAID) => CorporateError::PaymentReversalRefused,
        Some(ENTRY_LIVE_ALLOCATIONS | "ck_b2b_inv_state_cancel_allocations") => {
            CorporateError::PaymentLiveAllocations
        }
        Some("ck_bank_stmt_status_event_four_eyes" | "ck_b2b_pay_alloc_status_event_four_eyes") => {
            CorporateError::PaymentSeparationOfDuties
        }
        Some(ALLOC_ENTRY_EFFECTIVE | ALLOC_REQUEST_UNIQUE) => CorporateError::StatusConflict,
        _ => CorporateError::Database,
    }
}

fn sql_error(e: &sqlx::Error) -> CorporateError {
    if repo::is_lock_conflict(e) {
        return lock_conflict();
    }
    constraint_error(repo::constraint_of(e).as_deref())
}

fn record_transition_error(
    e: TransitionError<RecordStatus, PaymentRepoError>,
    entity: &'static str,
    id: Uuid,
) -> CorporateError {
    match e {
        TransitionError::NotAllowed { .. } | TransitionError::Contended => {
            CorporateError::StatusConflict
        }
        TransitionError::ProjectionMismatch => {
            security::status_projection_mismatch(entity, id);
            CorporateError::Internal("status_projection_mismatch")
        }
        TransitionError::VersionOverflow => CorporateError::Internal("version_overflow"),
        TransitionError::Store(PaymentRepoError::NotFound) => CorporateError::NotFound,
        TransitionError::Store(PaymentRepoError::Corrupt) => {
            CorporateError::Internal("payment_row_invalid")
        }
        TransitionError::Store(PaymentRepoError::Database(c)) => constraint_error(c.as_deref()),
        TransitionError::Store(PaymentRepoError::LockConflict) => lock_conflict(),
    }
}

fn parse_status(s: &str) -> Result<RecordStatus, CorporateError> {
    RecordStatus::parse(s).ok_or(CorporateError::Internal("payment_status_invalid"))
}

fn parse_invoice_status(s: &str) -> Result<InvoiceStatus, CorporateError> {
    InvoiceStatus::parse(s).ok_or(CorporateError::Internal("b2b_invoice_row_invalid"))
}

fn parse_order_status(s: Option<&str>) -> Result<Option<CorporateOrderStatus>, CorporateError> {
    s.map(|s| {
        CorporateOrderStatus::parse(s).ok_or(CorporateError::Internal("order_status_invalid"))
    })
    .transpose()
}

fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

fn action(name: &str) -> Result<Code, CorporateError> {
    Code::new(name).map_err(|_| CorporateError::Internal("audit_action"))
}

fn self_decision(account_id: Uuid, route: &'static str) -> CorporateError {
    security::access_denied(Some(account_id), route, AccessDenial::RoleNotAllowed);
    CorporateError::PaymentSeparationOfDuties
}

fn reason_value(reason: Option<&'static str>) -> Result<Option<Value>, CorporateError> {
    reason.map(code_value).transpose()
}

// ===== Rekening tujuan dan slot bukti =====

/// Rekening tujuan aktif; `None` = penagihan korporat belum aktif.
pub(super) fn destination(billing: &CorporateBilling) -> Option<DestinationView> {
    billing.account().map(|a| DestinationView {
        bank_name: a.bank_name().to_string(),
        account_holder: a.holder().to_string(),
        account_last4: last4(a.number()),
    })
}

/// Slot unggah bukti transfer untuk Keuangan pemanggil (JPG/PNG ≤ 5 MiB atau PDF ≤ 10 MiB, NFR-SEC-08).
pub(super) async fn create_proof_slot(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    content_type: String,
    size_bytes: u64,
) -> Result<UploadTicket, CorporateError> {
    require_finance(principal, PROOF_SLOT_ROUTE)?;
    let account_id = principal.account_id();
    let recent = files::count_recent_upload_slots(
        d.pool,
        d.clock.as_ref(),
        account_id,
        UploadPurpose::BankTransferProof,
        PROOF_SLOT_WINDOW,
    )
    .await
    .map_err(CorporateError::File)?;
    if recent >= PROOF_SLOTS_PER_WINDOW {
        security::rate_limited(Some(account_id), PROOF_SLOT_ROUTE);
        return Err(CorporateError::RateLimited);
    }
    files::create_upload_slot(
        d.pool,
        d.clock.as_ref(),
        d.files,
        UploadSlotRequest {
            owner_account_id: account_id,
            purpose: UploadPurpose::BankTransferProof,
            content_type,
            size_bytes,
        },
    )
    .await
    .map_err(CorporateError::File)
}

async fn discard(d: &PaymentDeps<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(d.clock.as_ref(), d.files, u)
                .await
                .is_err()
            {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("bank_transfer_proof_discard_failed");
            }
        }
        Err(_) => tracing::error!("bank_transfer_proof_upload_still_shared"),
    }
}

// ===== Mencatat mutasi =====

/// Isian mutasi yang sudah dinormalkan.
struct CleanEntry {
    value_date: Date,
    bank_reference: String,
    amount_idr: i64,
    payer_name: String,
    payer_account_last4: String,
    transfer_note: Option<String>,
    upload_slot_id: Uuid,
}

fn clean_entry(input: NewEntryInput, today: Date) -> Result<CleanEntry, CorporateError> {
    use envelope::FieldError;
    let mut errors = Vec::new();
    let value_date = match input.value_date {
        Some(d) if value_date_ok(d, today) => Some(d),
        Some(_) => {
            errors.push(FieldError::new(
                "value_date",
                "out_of_range",
                "Tanggal valuta tidak boleh setelah hari ini atau lebih dari setahun lalu",
            ));
            None
        }
        None => {
            errors.push(FieldError::new(
                "value_date",
                "required",
                "Isi tanggal valuta",
            ));
            None
        }
    };
    let bank_reference = normalize_reference(&input.bank_reference);
    if bank_reference.is_none() {
        errors.push(FieldError::new(
            "bank_reference",
            "invalid_format",
            "Isi referensi bank seperti di rekening koran (huruf, angka, tanda baca; maksimal 100 karakter)",
        ));
    }
    if !(1..=MAX_AMOUNT_IDR).contains(&input.amount_idr) {
        errors.push(FieldError::new(
            "amount_idr",
            "out_of_range",
            "Nominal harus lebih dari 0",
        ));
    }
    let payer_name = normalize_payer_name(&input.payer_name);
    if payer_name.is_none() {
        errors.push(FieldError::new(
            "payer_name",
            "required",
            "Isi nama pengirim seperti di rekening koran",
        ));
    }
    let last4_ok = is_last4(input.payer_account_last4.trim());
    if !last4_ok {
        errors.push(FieldError::new(
            "payer_account_last4",
            "invalid_format",
            "Isi tepat 4 digit terakhir rekening pengirim",
        ));
    }
    let note = normalize_note(input.transfer_note.as_deref());
    if note.is_none() {
        errors.push(FieldError::new(
            "transfer_note",
            "too_long",
            "Berita transfer maksimal 140 karakter",
        ));
    }
    if input.upload_slot_id.is_none() {
        errors.push(FieldError::new(
            "upload_slot_id",
            "required",
            "Unggah bukti transfer",
        ));
    }
    match (
        value_date,
        bank_reference,
        payer_name,
        note,
        input.upload_slot_id,
    ) {
        (
            Some(value_date),
            Some(bank_reference),
            Some(payer_name),
            Some(transfer_note),
            Some(slot),
        ) if errors.is_empty() => Ok(CleanEntry {
            value_date,
            bank_reference,
            amount_idr: input.amount_idr,
            payer_name,
            payer_account_last4: input.payer_account_last4.trim().to_string(),
            transfer_note,
            upload_slot_id: slot,
        }),
        _ => Err(CorporateError::Validation(errors)),
    }
}

async fn entry_step(
    conn: &mut PgConnection,
    entry_id: Uuid,
    to: RecordStatus,
    actor_account_id: Uuid,
    reason_code: Option<&'static str>,
    statement_checked: bool,
    correlation_id: CorrelationId,
) -> Result<Step<RecordStatus>, CorporateError> {
    let mut store = EntryStatusStore {
        conn,
        entry_id,
        event_id: new_id(),
        actor_account_id,
        reason_code,
        statement_checked,
        correlation_id,
    };
    status_flow::transition(&mut store, &RecordRules, to)
        .await
        .map_err(|e| record_transition_error(e, "bank_statement_entry", entry_id))
}

async fn allocation_step(
    conn: &mut PgConnection,
    allocation_id: Uuid,
    to: RecordStatus,
    actor_account_id: Uuid,
    reason_code: Option<&'static str>,
    correlation_id: CorrelationId,
) -> Result<Step<RecordStatus>, CorporateError> {
    let mut store = AllocationStatusStore {
        conn,
        allocation_id,
        event_id: new_id(),
        actor_account_id,
        reason_code,
        correlation_id,
    };
    status_flow::transition(&mut store, &RecordRules, to)
        .await
        .map_err(|e| record_transition_error(e, "b2b_payment_allocation", allocation_id))
}

/// Mencatat satu mutasi masuk (AC1): menunggu persetujuan orang kedua. Kunci (rekening tujuan, tanggal valuta,
/// referensi) yang masih hidup = `3140` (AC4, KEPUTUSAN-1542). Bukti transfer divalidasi isinya lalu dicatat sebagai
/// `stored_file` di transaksi yang sama; transaksi gagal = berkas dibuang.
pub(super) async fn record_entry(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    input: NewEntryInput,
) -> Result<RecordOutcome, CorporateError> {
    require_finance(principal, ENTRY_ROUTE)?;
    let account = d.billing.account().ok_or(CorporateError::BillingInactive)?;
    let destination_bank_name = account.bank_name().to_string();
    let destination_account_number = account.number().to_string();
    let now = d.clock.now();
    let entry = clean_entry(input, wib_date(now))?;
    let context = context(principal, ENTRY_ROUTE)?;
    let account_id = principal.account_id();
    // Pemeriksaan awal tanpa kunci supaya berkas tidak divalidasi untuk mutasi yang jelas ganda; keputusan akhir di
    // indeks unik parsial di dalam transaksi.
    let mut conn = d.pool.acquire().await.map_err(db)?;
    if repo::live_entry_exists(
        &mut conn,
        &destination_account_number,
        entry.value_date,
        &entry.bank_reference,
    )
    .await
    .map_err(db)?
    {
        return Err(CorporateError::PaymentEntryDuplicate);
    }
    drop(conn);
    let upload = Arc::new(
        files::validate_upload(
            d.pool,
            d.clock.as_ref(),
            d.files,
            account_id,
            entry.upload_slot_id,
            UploadPurpose::BankTransferProof,
        )
        .await
        .map_err(|e| {
            CorporateError::File(match e {
                // Slot milik akun lain atau tidak ada: jawaban sama (KU-03).
                FileError::NotFound => FileError::NotFound,
                other => other,
            })
        })?,
    );
    let tx_upload = Arc::clone(&upload);
    let tx_actor = actor(principal)?;
    let correlation_id = principal.correlation_id();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let stored_file_id = files::record_stored_file(conn, clock, &tx_upload, None)
                .await
                .map_err(CorporateError::File)?;
            let id = new_id();
            repo::insert_entry(
                conn,
                &NewEntry {
                    id,
                    created_by: account_id,
                    destination_bank_name: &destination_bank_name,
                    destination_account_number: &destination_account_number,
                    value_date: entry.value_date,
                    bank_reference: &entry.bank_reference,
                    amount_idr: entry.amount_idr,
                    payer_name: &entry.payer_name,
                    payer_account_last4: &entry.payer_account_last4,
                    transfer_note: entry.transfer_note.as_deref(),
                    proof_stored_file_id: stored_file_id,
                },
            )
            .await
            .map_err(|e| sql_error(&e))?;
            let step = entry_step(
                conn,
                id,
                RecordStatus::PendingApproval,
                account_id,
                None,
                false,
                correlation_id,
            )
            .await?;
            let event = AuditEvent::new(
                EventCode::E08,
                action("bank_statement_entry_recorded")?,
                tx_actor,
                ObjectRef::with_uuid(&ENTRY_POLICY, id).version(step.version),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value(RecordStatus::PendingApproval.as_str())?),
            ))
            .change(FieldChange::new(
                "amount_idr",
                None,
                Some(Value::Idr(Idr::new(entry.amount_idr))),
            ))
            .change(FieldChange::new(
                "destination_account_number",
                None,
                Some(Value::digits(Sensitive::new(destination_account_number))),
            ));
            Ok((
                RecordOutcome {
                    id,
                    status: step.to,
                    version: step.version,
                },
                vec![event],
            ))
        })
    })
    .await;
    match result {
        Ok(out) => {
            tracing::info!(bank_statement_entry_id = %out.id, "bank_statement_entry_recorded");
            Ok(out)
        }
        Err(e) => {
            discard(d, upload).await;
            Err(audited(e))
        }
    }
}

// ===== Keputusan dan pembalik mutasi =====

/// Keputusan orang kedua atas mutasi yang menunggu (AC6, AC7; KEPUTUSAN-1540, -1541, -1545). Menyetujui pencatatan
/// wajib `statement_checked` (diperiksa terhadap rekening koran). Menolak (pencatatan atau pembalik) wajib alasan.
pub(super) async fn decide_entry(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    entry_id: Uuid,
    decision: Decision,
    statement_checked: bool,
    reason: Option<RejectReason>,
    reviewed: ReviewedStep,
) -> Result<RecordOutcome, CorporateError> {
    use envelope::FieldError;
    require_approver(principal, ENTRY_DECISION_ROUTE)?;
    if decision == Decision::Reject && reason.is_none() {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "reason_code",
            "required",
            "Pilih alasan penolakan",
        )]));
    }
    let context = context(principal, ENTRY_DECISION_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let reason_code = match decision {
        Decision::Reject => reason.map(RejectReason::as_str),
        Decision::Approve => None,
    };
    in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_entry(conn, entry_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            let from = parse_status(&locked.status)?;
            // BLOKIR-1: keputusan hanya untuk langkah yang ditinjau; selain itu 3005 tanpa efek dan tanpa event.
            if !reviewed_step_is_current(reviewed, from, locked.version) {
                return Err(CorporateError::StatusConflict);
            }
            let to = decision_target(from, decision).ok_or(CorporateError::StatusConflict)?;
            if !may_decide(account_id, locked.last_actor) {
                return Err(self_decision(account_id, ENTRY_DECISION_ROUTE));
            }
            let checked = from == RecordStatus::PendingApproval && to == RecordStatus::Effective;
            if checked && !statement_checked {
                return Err(CorporateError::Validation(vec![FieldError::new(
                    "statement_checked",
                    "required",
                    "Centang bahwa mutasi sudah dicocokkan dengan rekening koran",
                )]));
            }
            if to == RecordStatus::Reversed && locked.allocated_idr > 0 {
                return Err(CorporateError::PaymentLiveAllocations);
            }
            let step = entry_step(
                conn,
                entry_id,
                to,
                account_id,
                reason_code,
                checked,
                correlation_id,
            )
            .await?;
            if step.version != locked.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            let name = match to {
                RecordStatus::Effective if checked => "bank_statement_entry_approved",
                RecordStatus::Effective => "bank_statement_entry_reversal_rejected",
                RecordStatus::Rejected => "bank_statement_entry_rejected",
                RecordStatus::Reversed => "bank_statement_entry_reversed",
                RecordStatus::PendingApproval | RecordStatus::ReversalPending => {
                    return Err(CorporateError::Internal("entry_decision_target"));
                }
            };
            let mut event = AuditEvent::new(
                EventCode::E08,
                action(name)?,
                tx_actor,
                ObjectRef::with_uuid(&ENTRY_POLICY, entry_id).version(step.version),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(from.as_str())?),
                Some(code_value(to.as_str())?),
            ));
            if checked {
                event = event.change(FieldChange::new(
                    "statement_checked",
                    None,
                    Some(Value::Bool(true)),
                ));
            }
            if let Some(r) = reason_value(reason_code)? {
                event = event.change(FieldChange::new("reason_code", None, Some(r)));
            }
            Ok((
                RecordOutcome {
                    id: entry_id,
                    status: step.to,
                    version: step.version,
                },
                vec![event],
            ))
        })
    })
    .await
    .map_err(audited)
}

/// Meminta pembalik mutasi Berlaku (AC5): hanya bila tidak ada alokasi hidup (`3145`); menunggu persetujuan orang
/// kedua.
pub(super) async fn request_entry_reversal(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    entry_id: Uuid,
    reason: ReversalReason,
) -> Result<RecordOutcome, CorporateError> {
    require_finance(principal, ENTRY_REVERSAL_ROUTE)?;
    let context = context(principal, ENTRY_REVERSAL_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_entry(conn, entry_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if parse_status(&locked.status)? != RecordStatus::Effective {
                return Err(CorporateError::StatusConflict);
            }
            if locked.allocated_idr > 0 {
                return Err(CorporateError::PaymentLiveAllocations);
            }
            let step = entry_step(
                conn,
                entry_id,
                RecordStatus::ReversalPending,
                account_id,
                Some(reason.as_str()),
                false,
                correlation_id,
            )
            .await?;
            if step.version != locked.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            let event = AuditEvent::new(
                EventCode::E08,
                action("bank_statement_entry_reversal_requested")?,
                tx_actor,
                ObjectRef::with_uuid(&ENTRY_POLICY, entry_id).version(step.version),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(RecordStatus::Effective.as_str())?),
                Some(code_value(RecordStatus::ReversalPending.as_str())?),
            ))
            .change(FieldChange::new(
                "reason_code",
                None,
                Some(code_value(reason.as_str())?),
            ));
            Ok((
                RecordOutcome {
                    id: entry_id,
                    status: step.to,
                    version: step.version,
                },
                vec![event],
            ))
        })
    })
    .await
    .map_err(audited)
}

// ===== Alokasi =====

/// Hasil permintaan alokasi (baris baru, atau baris yang sudah ada untuk kiriman ulang yang sama).
pub(super) struct AllocationResult {
    pub(super) allocation_ids: Vec<Uuid>,
    pub(super) replayed: bool,
}

fn validate_lines(lines: &[AllocationLine]) -> Result<(), CorporateError> {
    use envelope::FieldError;
    if lines.is_empty() || lines.len() > MAX_ALLOCATION_LINES {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "allocations",
            "out_of_range",
            "Pilih 1 sampai 20 invoice",
        )]));
    }
    let mut seen = BTreeSet::new();
    let mut errors = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if !seen.insert(l.b2b_invoice_id) {
            errors.push(FieldError::new(
                format!("allocations[{i}].b2b_invoice_id"),
                "duplicate",
                "Invoice yang sama dipilih dua kali",
            ));
        }
        if !(1..=MAX_AMOUNT_IDR).contains(&l.amount_idr) {
            errors.push(FieldError::new(
                format!("allocations[{i}].amount_idr"),
                "out_of_range",
                "Nominal alokasi harus lebih dari 0",
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(CorporateError::Validation(errors))
    }
}

/// Mengalokasikan mutasi Berlaku ke satu atau beberapa invoice Terbit (AC1a, AC3; Q2 = b, Q5 = A). Kiriman ulang
/// dengan `client_request_id` dan isi yang sama dijawab alokasi yang sudah ada tanpa efek baru; isi berbeda = `3006`.
pub(super) async fn allocate(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    entry_id: Uuid,
    client_request_id: Uuid,
    lines: Vec<AllocationLine>,
    cross_company_acknowledged: bool,
) -> Result<AllocationResult, CorporateError> {
    require_finance(principal, ALLOCATE_ROUTE)?;
    validate_lines(&lines)?;
    let context = context(principal, ALLOCATE_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    if let Some(r) = replay(d.pool, account_id, entry_id, client_request_id, &lines).await? {
        return Ok(r);
    }
    let replay_lines = lines.clone();
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_entry(conn, entry_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            // Idempotensi (KU-05): kunci permintaan sudah dipakai (termasuk kiriman bersamaan yang menang lebih dulu).
            // Transaksi ini tidak punya event audit untuk dicatat, jadi dihentikan; jawaban ulang atau `3006` diputuskan
            // di luar transaksi oleh [`replay`].
            if !repo::allocations_by_request(conn, client_request_id)
                .await
                .map_err(db)?
                .is_empty()
            {
                return Err(CorporateError::IdempotencyConflict);
            }
            if parse_status(&locked.status)? != RecordStatus::Effective {
                return Err(CorporateError::StatusConflict);
            }
            // Invoice dikunci urut ID supaya dua alokasi bersamaan tidak saling menunggu (deadlock).
            let mut ordered = lines.clone();
            ordered.sort_unstable_by_key(|l| l.b2b_invoice_id);
            let mut balances: Vec<(AllocationLine, InvoiceBalance)> =
                Vec::with_capacity(ordered.len());
            for l in ordered {
                let b = repo::lock_invoice_balance(conn, l.b2b_invoice_id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::NotFound)?;
                if parse_invoice_status(&b.status)? != InvoiceStatus::Issued {
                    return Err(CorporateError::InvoiceNotAllocatable);
                }
                balances.push((l, b));
            }
            let check_lines: Vec<(i64, i64)> = balances
                .iter()
                .map(|(l, b)| (l.amount_idr, b.total_idr - b.live_idr))
                .collect();
            match check_allocations(locked.amount_idr - locked.allocated_idr, &check_lines) {
                AllocationCheck::Ok => {}
                AllocationCheck::ExceedsInvoice => {
                    return Err(CorporateError::AllocationExceedsInvoice);
                }
                AllocationCheck::ExceedsEntry => {
                    return Err(CorporateError::AllocationExceedsEntry);
                }
                AllocationCheck::InvalidAmount => {
                    return Err(CorporateError::Internal("allocation_amount"));
                }
            }
            // Q5 = A: tanda lintas perusahaan dan konfirmasi admin.
            let mut companies: BTreeSet<Uuid> = repo::entry_companies(conn, entry_id)
                .await
                .map_err(db)?
                .into_iter()
                .collect();
            companies.extend(balances.iter().map(|(_, b)| b.corporate_client_id));
            let payer_mismatch = balances
                .iter()
                .any(|(_, b)| !payer_matches_company(&locked.payer_name, &b.company_legal_name));
            let acknowledged = match cross_company(
                CROSS_COMPANY,
                companies.len(),
                payer_mismatch,
                cross_company_acknowledged,
            ) {
                CrossCompanyCheck::Clear => false,
                CrossCompanyCheck::Acknowledged => true,
                CrossCompanyCheck::NeedsAcknowledgement => {
                    return Err(CorporateError::CrossCompanyUnacknowledged);
                }
            };
            let mut ids = Vec::with_capacity(balances.len());
            let mut events = Vec::with_capacity(balances.len());
            for (l, b) in &balances {
                let id = new_id();
                repo::insert_allocation(
                    conn,
                    &NewAllocation {
                        id,
                        created_by: account_id,
                        client_request_id,
                        bank_statement_entry_id: entry_id,
                        b2b_invoice_id: l.b2b_invoice_id,
                        corporate_client_id: b.corporate_client_id,
                        amount_idr: l.amount_idr,
                        cross_company_acknowledged: acknowledged,
                    },
                )
                .await
                .map_err(|e| sql_error(&e))?;
                let step = allocation_step(
                    conn,
                    id,
                    RecordStatus::PendingApproval,
                    account_id,
                    None,
                    correlation_id,
                )
                .await?;
                events.push(
                    AuditEvent::new(
                        EventCode::E08,
                        action("b2b_payment_allocation_recorded")?,
                        tx_actor.clone(),
                        ObjectRef::with_uuid(&ALLOCATION_POLICY, id).version(step.version),
                    )
                    .tenant(b.corporate_client_id)
                    .outcome(Outcome::success())
                    .context(&context)
                    .change(FieldChange::new(
                        "status",
                        None,
                        Some(code_value(RecordStatus::PendingApproval.as_str())?),
                    ))
                    .change(FieldChange::new(
                        "amount_idr",
                        None,
                        Some(Value::Idr(Idr::new(l.amount_idr))),
                    ))
                    .change(FieldChange::new(
                        "b2b_invoice_id",
                        None,
                        Some(Value::Uuid(l.b2b_invoice_id)),
                    ))
                    .change(FieldChange::new(
                        "bank_statement_entry_id",
                        None,
                        Some(Value::Uuid(entry_id)),
                    ))
                    .change(FieldChange::new(
                        "cross_company_acknowledged",
                        None,
                        Some(Value::Bool(acknowledged)),
                    )),
                );
                ids.push(id);
            }
            Ok((
                AllocationResult {
                    allocation_ids: ids,
                    replayed: false,
                },
                events,
            ))
        })
    })
    .await
    .map_err(audited);
    match result {
        Err(CorporateError::IdempotencyConflict) => replay(
            d.pool,
            account_id,
            entry_id,
            client_request_id,
            &replay_lines,
        )
        .await?
        .ok_or(CorporateError::IdempotencyConflict),
        other => other,
    }
}

/// Kiriman ulang alokasi (KU-05): `client_request_id` yang sudah dipakai dengan isi, mutasi, dan pengirim yang sama
/// dijawab alokasi yang sudah ada (`Some`, tanpa efek dan tanpa event baru); isi lain `3006`; belum dipakai `None`.
async fn replay(
    pool: &PgPool,
    account_id: Uuid,
    entry_id: Uuid,
    client_request_id: Uuid,
    lines: &[AllocationLine],
) -> Result<Option<AllocationResult>, CorporateError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    let previous = repo::allocations_by_request(&mut conn, client_request_id)
        .await
        .map_err(db)?;
    if previous.is_empty() {
        return Ok(None);
    }
    let mut asked: Vec<(Uuid, i64)> = lines
        .iter()
        .map(|l| (l.b2b_invoice_id, l.amount_idr))
        .collect();
    asked.sort_unstable();
    let mut stored: Vec<(Uuid, i64)> = previous
        .iter()
        .map(|r| (r.b2b_invoice_id, r.amount_idr))
        .collect();
    stored.sort_unstable();
    let same = asked == stored
        && previous
            .iter()
            .all(|r| r.created_by == account_id && r.bank_statement_entry_id == entry_id);
    if !same {
        return Err(CorporateError::IdempotencyConflict);
    }
    Ok(Some(AllocationResult {
        allocation_ids: previous.into_iter().map(|r| r.id).collect(),
        replayed: true,
    }))
}

fn order_error(
    e: OrderTransitionError,
    order_id: Uuid,
    account_id: Uuid,
    route: &str,
) -> CorporateError {
    match e {
        OrderTransitionError::OrderNotFound => CorporateError::Internal("order_missing"),
        OrderTransitionError::ActorNotAllowed => {
            security::access_denied(Some(account_id), route, AccessDenial::RoleNotAllowed);
            CorporateError::Forbidden
        }
        OrderTransitionError::ProjectionMismatch => {
            security::status_projection_mismatch("corporate_order", order_id);
            CorporateError::Internal("status_projection_mismatch")
        }
        OrderTransitionError::Contended | OrderTransitionError::NotAllowed => {
            CorporateError::StatusConflict
        }
        OrderTransitionError::Storage => CorporateError::Database,
    }
}

/// Bagian tetap event status invoice dan pesanan.
struct StatusEventParts<'a> {
    actor: Actor,
    context: &'a AuditContext,
    client_id: Uuid,
    account_id: Uuid,
    correlation_id: CorrelationId,
}

/// Invoice dan pesanan berpindah status bersama (Lunas, atau kembali Terbit saat pembalik; KEPUTUSAN-1549) di
/// savepoint, dengan event E-08 dan E-09.
async fn move_invoice_and_order(
    conn: &mut PgConnection,
    balance: &InvoiceBalance,
    invoice_to: InvoiceStatus,
    order_from: CorporateOrderStatus,
    order_to: CorporateOrderStatus,
    parts: &StatusEventParts<'_>,
) -> Result<Vec<AuditEvent>, CorporateError> {
    let (account_id, correlation_id) = (parts.account_id, parts.correlation_id);
    let invoice_from = parse_invoice_status(&balance.status)?;
    let mut sp = conn.begin().await.map_err(db)?;
    let inv = invoice_service::transition(
        &mut sp,
        balance.id,
        balance.corporate_client_id,
        invoice_to,
        InvoiceActor::RsAdmin(account_id),
        None,
        correlation_id,
    )
    .await
    .map_err(|e| transition_error(e, balance.id, account_id, ALLOCATION_DECISION_ROUTE))?;
    if inv.version != balance.version + 1 {
        return Err(CorporateError::StatusConflict);
    }
    let ord = order_service::transition(
        &mut sp,
        balance.corporate_order_id,
        balance.corporate_client_id,
        order_to,
        OrderActor::RsAdmin(account_id),
        None,
        correlation_id,
    )
    .await
    .map_err(|e| {
        order_error(
            e,
            balance.corporate_order_id,
            account_id,
            ALLOCATION_DECISION_ROUTE,
        )
    })?;
    sp.commit().await.map_err(db)?;
    let (invoice_action, order_action) = if invoice_to == InvoiceStatus::Paid {
        ("b2b_invoice_paid", "corporate_order_paid")
    } else {
        (
            "b2b_invoice_payment_reversed",
            "corporate_order_payment_reversed",
        )
    };
    Ok(vec![
        AuditEvent::new(
            EventCode::E08,
            action(invoice_action)?,
            parts.actor.clone(),
            ObjectRef::with_uuid(&INVOICE_POLICY, balance.id).version(inv.version),
        )
        .tenant(parts.client_id)
        .outcome(Outcome::success())
        .context(parts.context)
        .change(FieldChange::new(
            "status",
            Some(code_value(invoice_from.as_str())?),
            Some(code_value(invoice_to.as_str())?),
        )),
        AuditEvent::new(
            EventCode::E09,
            action(order_action)?,
            parts.actor.clone(),
            ObjectRef::with_uuid(&ORDER_POLICY, balance.corporate_order_id).version(ord.version),
        )
        .tenant(parts.client_id)
        .outcome(Outcome::success())
        .context(parts.context)
        .change(FieldChange::new(
            "status",
            Some(code_value(order_from.as_str())?),
            Some(code_value(order_to.as_str())?),
        )),
    ])
}

/// Keputusan orang kedua atas alokasi yang menunggu (AC2, AC6, AC7; KEPUTUSAN-1540, -1545, -1549):
/// - setuju alokasi: Berlaku; bila alokasi Berlaku invoice = total, invoice Lunas dan pesanan "Lunas, menunggu
///   jadwal" di transaksi yang sama;
/// - setuju pembalik: Dibalik; bila invoice Lunas, hanya selama pesanan "Lunas, menunggu jadwal" (`3144`), lalu
///   invoice kembali Terbit dan pesanan kembali Menunggu pembayaran;
/// - tolak: wajib alasan.
pub(super) async fn decide_allocation(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    allocation_id: Uuid,
    decision: Decision,
    reason: Option<RejectReason>,
    reviewed: ReviewedStep,
) -> Result<AllocationDecisionOutcome, CorporateError> {
    use envelope::FieldError;
    require_approver(principal, ALLOCATION_DECISION_ROUTE)?;
    if decision == Decision::Reject && reason.is_none() {
        return Err(CorporateError::Validation(vec![FieldError::new(
            "reason_code",
            "required",
            "Pilih alasan penolakan",
        )]));
    }
    let context = context(principal, ALLOCATION_DECISION_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let reason_code = match decision {
        Decision::Reject => reason.map(RejectReason::as_str),
        Decision::Approve => None,
    };
    in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_allocation(conn, allocation_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            let from = parse_status(&locked.status)?;
            // BLOKIR-1: keputusan hanya untuk langkah yang ditinjau; selain itu 3005 tanpa efek dan tanpa event.
            if !reviewed_step_is_current(reviewed, from, locked.version) {
                return Err(CorporateError::StatusConflict);
            }
            let to = decision_target(from, decision).ok_or(CorporateError::StatusConflict)?;
            if !may_decide(account_id, locked.last_actor) {
                return Err(self_decision(account_id, ALLOCATION_DECISION_ROUTE));
            }
            let balance = repo::lock_invoice_balance(conn, locked.b2b_invoice_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::Internal("allocation_invoice_missing"))?;
            let parts = StatusEventParts {
                actor: tx_actor.clone(),
                context: &context,
                client_id: locked.corporate_client_id,
                account_id,
                correlation_id,
            };
            let mut events = Vec::new();
            // Pembalik atas invoice Lunas: invoice dan pesanan dimundurkan lebih dulu (trigger menolak alokasi Berlaku
            // invoice Lunas dibalik).
            if to == RecordStatus::Reversed
                && parse_invoice_status(&balance.status)? == InvoiceStatus::Paid
            {
                let order_status = parse_order_status(balance.order_status.as_deref())?;
                if !may_reverse_allocation(PAID_REVERSAL, true, order_status) {
                    return Err(CorporateError::PaymentReversalRefused);
                }
                events.extend(
                    move_invoice_and_order(
                        conn,
                        &balance,
                        InvoiceStatus::Issued,
                        CorporateOrderStatus::PaidAwaitingSchedule,
                        CorporateOrderStatus::AwaitingPayment,
                        &parts,
                    )
                    .await?,
                );
            }
            let step = allocation_step(
                conn,
                allocation_id,
                to,
                account_id,
                reason_code,
                correlation_id,
            )
            .await?;
            if step.version != locked.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            let name = match (from, to) {
                (RecordStatus::PendingApproval, RecordStatus::Effective) => {
                    "b2b_payment_allocation_approved"
                }
                (_, RecordStatus::Rejected) => "b2b_payment_allocation_rejected",
                (_, RecordStatus::Reversed) => "b2b_payment_allocation_reversed",
                (_, RecordStatus::Effective) => "b2b_payment_allocation_reversal_rejected",
                _ => return Err(CorporateError::Internal("allocation_decision_target")),
            };
            let mut event = AuditEvent::new(
                EventCode::E08,
                action(name)?,
                tx_actor,
                ObjectRef::with_uuid(&ALLOCATION_POLICY, allocation_id).version(step.version),
            )
            .tenant(locked.corporate_client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(from.as_str())?),
                Some(code_value(to.as_str())?),
            ));
            if let Some(r) = reason_value(reason_code)? {
                event = event.change(FieldChange::new("reason_code", None, Some(r)));
            }
            // Event alokasi lebih dulu, lalu invoice dan pesanan.
            events.insert(0, event);
            let mut invoice_status = parse_invoice_status(&balance.status)?;
            // Lunas diperiksa setiap kali alokasi menjadi Berlaku: disetujui, atau pembaliknya ditolak (alokasi yang
            // pembaliknya menunggu tidak dihitung Berlaku oleh pemicu `ck_b2b_inv_state_paid_allocations`).
            if to == RecordStatus::Effective {
                let after = repo::lock_invoice_balance(conn, locked.b2b_invoice_id)
                    .await
                    .map_err(db)?
                    .ok_or(CorporateError::Internal("allocation_invoice_missing"))?;
                if after.effective_idr == after.total_idr
                    && parse_invoice_status(&after.status)? == InvoiceStatus::Issued
                {
                    let order_status = parse_order_status(after.order_status.as_deref())?;
                    if order_status != Some(CorporateOrderStatus::AwaitingPayment) {
                        return Err(CorporateError::StatusConflict);
                    }
                    events.extend(
                        move_invoice_and_order(
                            conn,
                            &after,
                            InvoiceStatus::Paid,
                            CorporateOrderStatus::AwaitingPayment,
                            CorporateOrderStatus::PaidAwaitingSchedule,
                            &parts,
                        )
                        .await?,
                    );
                    invoice_status = InvoiceStatus::Paid;
                }
            } else if to == RecordStatus::Reversed && invoice_status == InvoiceStatus::Paid {
                invoice_status = InvoiceStatus::Issued;
            }
            Ok((
                AllocationDecisionOutcome {
                    record: RecordOutcome {
                        id: allocation_id,
                        status: step.to,
                        version: step.version,
                    },
                    invoice_status,
                },
                events,
            ))
        })
    })
    .await
    .map_err(audited)
}

/// Meminta pembalik alokasi Berlaku (AC5). Invoice Lunas hanya selama pesanan "Lunas, menunggu jadwal" (Q3 = A,
/// `3144`); diperiksa ulang saat disetujui.
pub(super) async fn request_allocation_reversal(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    allocation_id: Uuid,
    reason: ReversalReason,
) -> Result<RecordOutcome, CorporateError> {
    require_finance(principal, ALLOCATION_REVERSAL_ROUTE)?;
    let context = context(principal, ALLOCATION_REVERSAL_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let locked = repo::lock_allocation(conn, allocation_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if parse_status(&locked.status)? != RecordStatus::Effective {
                return Err(CorporateError::StatusConflict);
            }
            let balance = repo::lock_invoice_balance(conn, locked.b2b_invoice_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::Internal("allocation_invoice_missing"))?;
            let paid = parse_invoice_status(&balance.status)? == InvoiceStatus::Paid;
            let order_status = parse_order_status(balance.order_status.as_deref())?;
            if !may_reverse_allocation(PAID_REVERSAL, paid, order_status) {
                return Err(CorporateError::PaymentReversalRefused);
            }
            let step = allocation_step(
                conn,
                allocation_id,
                RecordStatus::ReversalPending,
                account_id,
                Some(reason.as_str()),
                correlation_id,
            )
            .await?;
            if step.version != locked.version + 1 {
                return Err(CorporateError::StatusConflict);
            }
            let event = AuditEvent::new(
                EventCode::E08,
                action("b2b_payment_allocation_reversal_requested")?,
                tx_actor,
                ObjectRef::with_uuid(&ALLOCATION_POLICY, allocation_id).version(step.version),
            )
            .tenant(locked.corporate_client_id)
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(RecordStatus::Effective.as_str())?),
                Some(code_value(RecordStatus::ReversalPending.as_str())?),
            ))
            .change(FieldChange::new(
                "reason_code",
                None,
                Some(code_value(reason.as_str())?),
            ));
            Ok((
                RecordOutcome {
                    id: allocation_id,
                    status: step.to,
                    version: step.version,
                },
                vec![event],
            ))
        })
    })
    .await
    .map_err(audited)
}

// ===== Bacaan =====

/// Ukuran halaman.
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(CorporateError::Validation(vec![envelope::FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Satu halaman daftar mutasi (terbaru dulu) dan ringkasan kartu atas.
pub(super) async fn list_entries(
    pool: &PgPool,
    status: Option<RecordStatus>,
    q: Option<&str>,
    cursor: Option<crate::modules::corporate::domain::QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<repo::EntryRow>, envelope::Meta, repo::EntryStats), CorporateError> {
    let limit = page_size(limit)?;
    let q = q.map(str::trim).filter(|s| !s.is_empty());
    let mut rows = repo::list_entries(
        pool,
        status.map(RecordStatus::as_str),
        q,
        cursor.map(|c| c.submitted_at),
        cursor.map(|c| c.id),
        limit.saturating_add(1),
    )
    .await
    .map_err(db)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last().map(|r| {
            crate::modules::corporate::domain::QueueCursor::after(r.created_at, r.id).encode()
        })
    } else {
        None
    };
    let stats = repo::entry_stats(pool).await.map_err(db)?;
    Ok((
        rows,
        envelope::Meta {
            next_cursor,
            has_more,
        },
        stats,
    ))
}

/// Detail mutasi: baris, riwayat status, dan alokasinya.
pub(super) struct EntryDetail {
    pub(super) entry: repo::EntryRow,
    pub(super) events: Vec<repo::EventRow>,
    pub(super) allocations: Vec<repo::AllocationRow>,
}

pub(super) async fn entry_detail(pool: &PgPool, id: Uuid) -> Result<EntryDetail, CorporateError> {
    let entry = repo::find_entry(pool, id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let events = repo::entry_events(pool, id).await.map_err(db)?;
    let allocations = repo::allocations(pool, Some(id), None).await.map_err(db)?;
    Ok(EntryDetail {
        entry,
        events,
        allocations,
    })
}

/// Antrean persetujuan orang kedua (mutasi, alokasi, pembalik), terlama dulu.
pub(super) async fn pending(pool: &PgPool) -> Result<Vec<repo::PendingRow>, CorporateError> {
    repo::pending(pool, PENDING_LIMIT).await.map_err(db)
}

/// Invoice Terbit yang dapat menerima alokasi.
pub(super) async fn open_invoices(
    pool: &PgPool,
    q: Option<&str>,
) -> Result<Vec<repo::OpenInvoiceRow>, CorporateError> {
    let q = q.map(str::trim).filter(|s| !s.is_empty());
    repo::open_invoices(pool, q, OPEN_INVOICE_LIMIT)
        .await
        .map_err(db)
}

/// Detail invoice untuk Keuangan: header dan alokasinya.
pub(super) struct FinanceInvoiceDetail {
    pub(super) invoice: repo::FinanceInvoiceRow,
    pub(super) allocations: Vec<repo::AllocationRow>,
    /// Nomor faktur pajak klinik beserta pembaliknya, terbaru dulu (US-1926 AC4).
    pub(super) tax_invoice_refs: Vec<super::tax_invoice_ref::TaxInvoiceRefView>,
}

pub(super) async fn finance_invoice(
    pool: &PgPool,
    id: Uuid,
) -> Result<FinanceInvoiceDetail, CorporateError> {
    let invoice = repo::finance_invoice(pool, id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    let allocations = repo::allocations(pool, None, Some(id)).await.map_err(db)?;
    let tax_invoice_refs = super::tax_invoice_ref::history(pool, id).await?;
    Ok(FinanceInvoiceDetail {
        invoice,
        allocations,
        tax_invoice_refs,
    })
}

/// Jumlah Berlaku dan menunggu per invoice untuk daftar invoice Keuangan.
pub(super) async fn invoice_payments(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<repo::InvoicePaymentRow>, CorporateError> {
    repo::invoice_payments(pool, ids).await.map_err(db)
}

/// URL unduh bukti transfer mutasi `entry_id` untuk Keuangan (AC8): E-05 di-commit sebelum URL terbit; isi berkas
/// tidak pernah dicatat.
pub(super) async fn proof_download_url(
    d: &PaymentDeps<'_>,
    principal: &Principal,
    entry_id: Uuid,
) -> Result<DownloadTicket, CorporateError> {
    require_finance(principal, PROOF_DOWNLOAD_ROUTE)?;
    let context = context(principal, PROOF_DOWNLOAD_ROUTE)?;
    let file_id = repo::entry_proof_file(d.pool, entry_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    files::issue_download_url(
        d.pool,
        d.clock.as_ref(),
        d.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: file_id,
            purpose: UploadPurpose::BankTransferProof,
            route: PROOF_DOWNLOAD_ROUTE,
            access: FileAccess::StaffFinance {
                roles: &[AdminSubRole::Finance],
            },
        },
    )
    .await
    .map_err(CorporateError::File)
}

#[cfg(test)]
mod tests {
    use super::*;
    use envelope::ApiError;

    // trace: review US-1910 (deadlock dan kegagalan serialisasi dijawab 3005 yang dapat diulang, bukan 500)
    #[test]
    fn lock_conflicts_are_retryable_status_conflicts() {
        for code in ["40P01", "40001"] {
            assert!(repo::lock_conflict_code(Some(code)), "{code}");
        }
        for code in [
            None,
            Some("23505"),
            Some("23514"),
            Some("40000"),
            Some("57014"),
        ] {
            assert!(!repo::lock_conflict_code(code), "{code:?}");
        }
        assert_eq!(
            record_transition_error(
                TransitionError::Store(PaymentRepoError::LockConflict),
                "b2b_payment_allocation",
                Uuid::nil()
            )
            .response_code()
            .as_str(),
            "3005"
        );
    }

    // trace: ADR-009 butir 7, ADR-005 (rekening hanya 4 digit terakhir), US-1910 AC8 (bukti tidak ke audit)
    #[test]
    fn payment_audit_policies_are_valid_and_never_list_payer_identity() {
        for p in [&ENTRY_POLICY, &ALLOCATION_POLICY] {
            assert!(p.validate().is_ok(), "{}", p.object_type());
            let names: Vec<&str> = p.fields().iter().map(|f| f.name()).collect();
            for banned in [
                "payer_name",
                "bank_reference",
                "transfer_note",
                "proof_stored_file_id",
                "company_legal_name",
            ] {
                assert!(!names.contains(&banned), "{banned}");
            }
        }
    }

    // trace: US-1910 AC1a, AC4, AC7, Q2 = b, Q3 = A, Q5 = A (lapis database dipetakan ke kode yang sama)
    #[test]
    fn database_constraints_map_to_registered_codes() {
        for (c, code) in [
            (ENTRY_KEY_UNIQUE, "3140"),
            (ALLOC_ENTRY_AMOUNT, "3141"),
            (ALLOC_INVOICE_AMOUNT, "3142"),
            (ALLOC_INVOICE_OPEN, "3143"),
            (ALLOC_INVOICE_PAID, "3144"),
            (ENTRY_LIVE_ALLOCATIONS, "3145"),
            ("ck_b2b_inv_state_cancel_allocations", "3145"),
            ("ck_bank_stmt_status_event_four_eyes", "3147"),
            ("ck_b2b_pay_alloc_status_event_four_eyes", "3147"),
            (ALLOC_ENTRY_EFFECTIVE, "3005"),
            (ALLOC_REQUEST_UNIQUE, "3005"),
            ("ck_lain", "9003"),
        ] {
            assert_eq!(
                constraint_error(Some(c)).response_code().as_str(),
                code,
                "{c}"
            );
        }
        assert_eq!(constraint_error(None).response_code().as_str(), "9003");
    }

    // trace: US-1910 AC1 (isian mutasi dinormalkan; galat per field)
    #[test]
    fn entry_input_is_cleaned_or_rejected_per_field() {
        let today = time::macros::date!(2026 - 12 - 07);
        let ok = clean_entry(
            NewEntryInput {
                value_date: Some(today),
                bank_reference: " mln-1 ".into(),
                amount_idr: 3_090_000,
                payer_name: " PT MITRA ".into(),
                payer_account_last4: "0918".into(),
                transfer_note: Some(" ".into()),
                upload_slot_id: Some(new_id()),
            },
            today,
        )
        .ok()
        .unwrap_or_else(|| panic!("isian sah ditolak"));
        assert_eq!(ok.bank_reference, "MLN-1");
        assert_eq!(ok.payer_name, "PT MITRA");
        assert_eq!(ok.transfer_note, None);
        let bad = clean_entry(
            NewEntryInput {
                value_date: None,
                bank_reference: String::new(),
                amount_idr: 0,
                payer_name: " ".into(),
                payer_account_last4: "1234567890".into(),
                transfer_note: Some("x".repeat(141)),
                upload_slot_id: None,
            },
            today,
        );
        let Err(CorporateError::Validation(errors)) = bad else {
            panic!("isian tidak sah diterima");
        };
        let fields: Vec<&str> = errors.iter().map(|e| e.field.as_str()).collect();
        assert_eq!(
            fields,
            [
                "value_date",
                "bank_reference",
                "amount_idr",
                "payer_name",
                "payer_account_last4",
                "transfer_note",
                "upload_slot_id"
            ]
        );
    }

    // trace: US-1910 AC1a (1-20 invoice per permintaan, tanpa invoice ganda)
    #[test]
    fn allocation_lines_are_validated() {
        let a = new_id();
        let line = |id, amount| AllocationLine {
            b2b_invoice_id: id,
            amount_idr: amount,
        };
        assert!(validate_lines(&[line(a, 10)]).is_ok());
        assert!(validate_lines(&[]).is_err());
        assert!(validate_lines(&[line(a, 10), line(a, 5)]).is_err());
        assert!(validate_lines(&[line(a, 0)]).is_err());
        let many: Vec<_> = (0..21).map(|_| line(new_id(), 1)).collect();
        assert!(validate_lines(&many).is_err());
    }

    #[test]
    fn last4_keeps_only_the_tail() {
        assert_eq!(last4("0000012345"), "2345");
        assert_eq!(last4("12"), "12");
    }
}
