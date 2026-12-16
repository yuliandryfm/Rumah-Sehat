//! Catatan penyelesaian kasus khusus (US-1925 AC1–AC4). Lihat dokumentasi modul.
//!
//! - Mencatat (`POST /backoffice/v1/manual-settlement-notes`): Keuangan; ringkasan 1–1.000 karakter disegel dengan DEK
//!   wadah `manual_settlement_note` SEBELUM bukti divalidasi (bila OpenBao gagal, slot unggah belum dikonsumsi); satu
//!   transaksi beraudit menulis berkas, DEK, dan catatan beserta E-08 `manual_settlement_note_recorded`. Status
//!   invoice dan pesanan tidak disentuh.
//! - Memutuskan (`POST .../{id}/decision`): Keuangan lain; pencatat = `3147` tanpa efek + security log; keputusan
//!   kedua = `3005` (indeks unik keputusan).
//! - Pembalik (`POST .../{id}/reversal`, AC4, ADR-004): catatan baru yang menyalin kasus asal dan merujuknya; hanya atas
//!   catatan asal yang disetujui, paling banyak satu pembalik hidup (selain itu `3005`); juga menunggu orang kedua.
//! - Bukti (`POST .../{id}/evidence-download-url`, AC3): URL berumur pendek, hanya Keuangan, E-05 sebelum URL terbit.

use super::repo::{self, CaseRow, NewNote, NoteRow};
use crate::modules::corporate::error::CorporateError;
use crate::modules::platform::api::{
    self as files, DownloadRequest, DownloadTicket, FileAccess, FileError, FileStorage,
    UploadPurpose, ValidatedUpload,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use crypto::{
    Container, ContainerType, DataKey, DataKeyring, EncryptionContext, insert_data_key,
    load_data_key,
};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Idr, Sensitive, Uuid, new_id};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use std::sync::Arc;

pub(super) const NOTES_ROUTE: &str = "/backoffice/v1/manual-settlement-notes";
pub(super) const NOTE_ROUTE: &str = "/backoffice/v1/manual-settlement-notes/{note_id}";
pub(super) const NOTE_DECISION_ROUTE: &str =
    "/backoffice/v1/manual-settlement-notes/{note_id}/decision";
pub(super) const NOTE_REVERSAL_ROUTE: &str =
    "/backoffice/v1/manual-settlement-notes/{note_id}/reversal";
pub(super) const NOTE_EVIDENCE_ROUTE: &str =
    "/backoffice/v1/manual-settlement-notes/{note_id}/evidence-download-url";
pub(super) const CASES_ROUTE: &str = "/backoffice/v1/manual-settlement-cases";

/// Panjang ringkasan penyelesaian (karakter). Batas atas mengikuti alasan penutupan AC7 (1.000); PRD tidak menetapkan
/// batas khusus ringkasan (usulan teknis, dicatat di laporan).
pub(super) const SUMMARY_MAX_CHARS: usize = 1_000;
/// Nominal maksimum (sama dengan CHECK `ck_b2b_manual_note_amount_idr`).
const AMOUNT_MAX_IDR: i64 = 999_999_999_999;
/// Batas daftar (tanpa paginasi; TD diusulkan).
pub(super) const LIST_LIMIT: i64 = 100;

/// Kebijakan audit catatan (ADR-009 butir 7). Ringkasan dan isi bukti tidak pernah dicatat (AC3).
static NOTE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_manual_settlement_note",
    &[
        FieldRule::value("status"),
        FieldRule::value("case_kind"),
        FieldRule::value("amount_idr"),
        FieldRule::value("counterparty_kind"),
        FieldRule::value("b2b_invoice_id"),
        FieldRule::value("b2b_payment_receipt_id"),
        FieldRule::value("reverses_id"),
    ],
);

/// Jenis kasus (AC1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CaseKind {
    DuplicatePayment,
    AmountMismatch,
    AfterCancellation,
    SplitFailed,
    PostPaymentSettlement,
}

impl CaseKind {
    pub(super) const ALL: [Self; 5] = [
        Self::DuplicatePayment,
        Self::AmountMismatch,
        Self::AfterCancellation,
        Self::SplitFailed,
        Self::PostPaymentSettlement,
    ];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::DuplicatePayment => "duplicate_payment",
            Self::AmountMismatch => "amount_mismatch",
            Self::AfterCancellation => "after_cancellation",
            Self::SplitFailed => "split_failed",
            Self::PostPaymentSettlement => "post_payment_settlement",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Pihak terkait (AC1): perusahaan, klinik pelaksana, atau payment gateway.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Counterparty {
    Company,
    Partner,
    Gateway,
}

impl Counterparty {
    pub(super) const ALL: [Self; 3] = [Self::Company, Self::Partner, Self::Gateway];

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Company => "company",
            Self::Partner => "partner",
            Self::Gateway => "gateway",
        }
    }

    pub(super) fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Keputusan orang kedua.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Decision {
    Approve,
    Reject,
}

impl Decision {
    pub(super) const fn stored(self) -> &'static str {
        match self {
            Self::Approve => "approved",
            Self::Reject => "rejected",
        }
    }
}

/// Status catatan turunan dari keputusannya.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum NoteStatus {
    PendingApproval,
    Approved,
    Rejected,
}

impl NoteStatus {
    pub(super) fn from_decision(d: Option<&str>) -> Result<Self, CorporateError> {
        match d {
            None => Ok(Self::PendingApproval),
            Some("approved") => Ok(Self::Approved),
            Some("rejected") => Ok(Self::Rejected),
            Some(_) => Err(CorporateError::Internal("note_decision_invalid")),
        }
    }

    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::PendingApproval => "pending_approval",
            Self::Approved => "approved",
            Self::Rejected => "rejected",
        }
    }
}

/// Dependensi use case.
pub(super) struct NoteDeps<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) files: &'a FileStorage,
    pub(super) keyring: Option<Arc<dyn DataKeyring>>,
}

/// Isian catatan baru (sudah diurai dari JSON, belum divalidasi).
pub(super) struct NewNoteInput {
    pub(super) case_kind: String,
    pub(super) invoice_number: Option<String>,
    pub(super) b2b_payment_receipt_id: Option<String>,
    pub(super) amount_idr: i64,
    pub(super) counterparty_kind: String,
    pub(super) summary: Sensitive<String>,
    pub(super) upload_slot_id: String,
}

/// Isian pembalik.
pub(super) struct ReversalInput {
    pub(super) summary: Sensitive<String>,
    pub(super) upload_slot_id: String,
}

/// Catatan beserta ringkasan terdekripsi (detail).
pub(super) struct NoteDetail {
    pub(super) row: NoteRow,
    /// `None` bila DEK sudah dimusnahkan.
    pub(super) summary: Option<Sensitive<String>>,
}

/// Hasil pencatatan atau keputusan.
#[derive(Debug, Clone, Copy)]
pub(super) struct NoteOutcome {
    pub(super) id: Uuid,
    pub(super) status: NoteStatus,
}

// ===== Bantuan bersama =====

pub(super) fn db(e: sqlx::Error) -> CorporateError {
    // Pesan sqlx dapat memuat isi baris (DETAIL); tidak diteruskan (TD-03).
    if repo::is_lock_conflict(&e) {
        tracing::warn!("manual_settlement_lock_conflict");
        return CorporateError::StatusConflict;
    }
    CorporateError::Database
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

/// Pertahanan berlapis di belakang kebijakan rute: semua aksi hanya Keuangan (AC2, AC3, AC7).
pub(super) fn require_finance(
    principal: &Principal,
    route: &'static str,
) -> Result<(), CorporateError> {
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

/// Penyetuju = pengaju: `3147` dan security log (AC2, AC7).
pub(super) fn self_decision(account_id: Uuid, route: &'static str) -> CorporateError {
    security::access_denied(Some(account_id), route, AccessDenial::RoleNotAllowed);
    CorporateError::PaymentSeparationOfDuties
}

pub(super) fn audited(e: AuditedTxError<CorporateError>) -> CorporateError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => CorporateError::Internal("audit"),
        AuditedTxError::Database { .. } => CorporateError::Database,
    }
}

pub(super) fn code_value(v: &str) -> Result<Value, CorporateError> {
    Value::code(v).map_err(|_| CorporateError::Internal("audit_value"))
}

pub(super) fn action(name: &str) -> Result<Code, CorporateError> {
    Code::new(name).map_err(|_| CorporateError::Internal("audit_action"))
}

fn field(name: &str, code: &str, message: &str) -> FieldError {
    FieldError::new(name, code, message)
}

/// Teks bebas wajib 1..=`max` karakter setelah dipangkas (AC7 "kosong atau lebih dari 1.000 karakter" = `1001`).
pub(super) fn clean_text(
    name: &str,
    raw: &Sensitive<String>,
    max: usize,
    errors: &mut Vec<FieldError>,
) -> Option<String> {
    let t = raw.expose().trim();
    if t.is_empty() {
        errors.push(field(name, "required", "Wajib diisi"));
        None
    } else if t.chars().count() > max {
        errors.push(field(name, "too_long", &format!("Maksimal {max} karakter")));
        None
    } else {
        Some(t.to_owned())
    }
}

fn file_error(e: FileError) -> CorporateError {
    CorporateError::File(match e {
        // Slot milik akun lain atau tidak ada: jawaban sama (KU-03).
        FileError::NotFound => FileError::NotFound,
        other => other,
    })
}

async fn discard(d: &NoteDeps<'_>, upload: Arc<ValidatedUpload>) {
    match Arc::try_unwrap(upload) {
        Ok(u) => {
            if files::discard_validated(d.clock.as_ref(), d.files, u)
                .await
                .is_err()
            {
                // Objek tetap diklaim slot dan dibersihkan job pembersih (TD-17).
                tracing::warn!("manual_settlement_evidence_discard_failed");
            }
        }
        Err(_) => tracing::error!("manual_settlement_evidence_upload_still_shared"),
    }
}

/// Peta constraint database ke kode respons (lapis kedua; aplikasi memeriksa lebih dulu).
fn constraint_error(constraint: Option<&str>) -> CorporateError {
    match constraint {
        Some("ck_b2b_manual_note_dec_four_eyes" | "fk_b2b_manual_note_dec_note_entered_by") => {
            CorporateError::PaymentSeparationOfDuties
        }
        Some(
            "uq_b2b_manual_note_dec_b2b_manual_settlement_note_id"
            | "ck_b2b_manual_note_reverses_approved"
            | "ck_b2b_manual_note_reverses_same_case"
            | "ck_b2b_manual_note_reverses_once",
        ) => CorporateError::StatusConflict,
        _ => CorporateError::Database,
    }
}

fn sql_error(e: &sqlx::Error) -> CorporateError {
    if repo::is_lock_conflict(e) {
        tracing::warn!("manual_settlement_lock_conflict");
        return CorporateError::StatusConflict;
    }
    constraint_error(repo::constraint_of(e).as_deref())
}

fn keyring(d: &NoteDeps<'_>) -> Result<Arc<dyn DataKeyring>, CorporateError> {
    d.keyring.clone().ok_or_else(|| {
        tracing::error!("manual_settlement_keyring_missing");
        CorporateError::Database
    })
}

/// DEK wadah `container` dibuka (sebelum transaksi, KEPUTUSAN-125). `None` bila DEK sudah dimusnahkan.
pub(super) async fn open_key(
    pool: &PgPool,
    keyring: &dyn DataKeyring,
    data_key_id: Uuid,
    container: Container,
) -> Result<Option<DataKey>, CorporateError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(|_| CorporateError::Database)?
        .ok_or(CorporateError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    keyring
        .open_data_key(&record, container)
        .await
        .map(Some)
        .map_err(|_| CorporateError::Database)
}

pub(super) fn open_text(
    key: Option<&DataKey>,
    context: EncryptionContext,
    row_id: Uuid,
    enc: &[u8],
) -> Result<Option<Sensitive<String>>, CorporateError> {
    let Some(key) = key else { return Ok(None) };
    let plain = key
        .open(context, row_id, enc)
        .map_err(|_| CorporateError::Internal("open_text"))?;
    String::from_utf8(plain.expose().to_vec())
        .map(|s| Some(Sensitive::new(s)))
        .map_err(|_| CorporateError::Internal("utf8"))
}

// ===== Antrean kasus dan daftar =====

/// Antrean kasus Keuangan (penerimaan dana selain `capturable`), terbaru dulu.
pub(super) async fn cases(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<CaseRow>, CorporateError> {
    require_finance(principal, CASES_ROUTE)?;
    repo::cases(pool, LIST_LIMIT).await.map_err(db)
}

/// Daftar catatan terbaru dulu.
pub(super) async fn list(
    pool: &PgPool,
    principal: &Principal,
) -> Result<Vec<NoteRow>, CorporateError> {
    require_finance(principal, NOTES_ROUTE)?;
    repo::notes(pool, LIST_LIMIT).await.map_err(db)
}

/// Detail catatan beserta ringkasan terdekripsi (hanya Keuangan; tidak dicatat di log).
pub(super) async fn detail(
    d: &NoteDeps<'_>,
    principal: &Principal,
    note_id: Uuid,
) -> Result<NoteDetail, CorporateError> {
    require_finance(principal, NOTE_ROUTE)?;
    let keyring = keyring(d)?;
    let mut conn = d.pool.acquire().await.map_err(db)?;
    let (row, secret) = repo::note(&mut conn, note_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    drop(conn);
    let key = open_key(
        d.pool,
        keyring.as_ref(),
        secret.data_key_id,
        Container::new(ContainerType::ManualSettlementNote, note_id),
    )
    .await?;
    let summary = open_text(
        key.as_ref(),
        EncryptionContext::MANUAL_SETTLEMENT_NOTE_SUMMARY,
        note_id,
        &secret.summary_enc,
    )?;
    Ok(NoteDetail { row, summary })
}

// ===== Mencatat =====

/// Isian yang sudah divalidasi.
struct CleanNote {
    case_kind: CaseKind,
    counterparty: Counterparty,
    amount_idr: i64,
    summary: String,
    invoice_number: Option<String>,
    receipt_id: Option<Uuid>,
    upload_slot_id: Uuid,
}

fn clean_note(input: NewNoteInput) -> Result<CleanNote, CorporateError> {
    let mut errors = Vec::new();
    let case_kind = CaseKind::parse(input.case_kind.trim());
    if case_kind.is_none() {
        errors.push(field("case_kind", "invalid", "Pilih jenis kasus"));
    }
    let counterparty = Counterparty::parse(input.counterparty_kind.trim());
    if counterparty.is_none() {
        errors.push(field("counterparty_kind", "invalid", "Pilih pihak terkait"));
    }
    if !(1..=AMOUNT_MAX_IDR).contains(&input.amount_idr) {
        errors.push(field(
            "amount_idr",
            "out_of_range",
            "Nominal harus lebih dari Rp0",
        ));
    }
    let summary = clean_text("summary", &input.summary, SUMMARY_MAX_CHARS, &mut errors);
    let invoice_number = input
        .invoice_number
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if invoice_number
        .as_ref()
        .is_some_and(|s| s.chars().count() > 64)
    {
        errors.push(field("invoice_number", "too_long", "Maksimal 64 karakter"));
    }
    let receipt_id = match input
        .b2b_payment_receipt_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => None,
        Some(raw) => match Uuid::parse_str(raw) {
            Ok(id) => Some(id),
            Err(_) => {
                errors.push(field(
                    "b2b_payment_receipt_id",
                    "invalid_format",
                    "Kasus antrean tidak valid",
                ));
                None
            }
        },
    };
    let upload_slot_id = Uuid::parse_str(input.upload_slot_id.trim()).ok();
    if upload_slot_id.is_none() {
        errors.push(field(
            "upload_slot_id",
            "required",
            "Unggah bukti penyelesaian",
        ));
    }
    match (case_kind, counterparty, summary, upload_slot_id) {
        (Some(case_kind), Some(counterparty), Some(summary), Some(upload_slot_id))
            if errors.is_empty() =>
        {
            Ok(CleanNote {
                case_kind,
                counterparty,
                amount_idr: input.amount_idr,
                summary,
                invoice_number,
                receipt_id,
                upload_slot_id,
            })
        }
        _ => Err(CorporateError::Validation(errors)),
    }
}

/// Rujukan invoice dan penerimaan yang sudah diperiksa.
#[derive(Debug, Clone, Copy, Default)]
struct CaseLink {
    invoice_id: Option<Uuid>,
    client_id: Option<Uuid>,
    receipt_id: Option<Uuid>,
}

async fn resolve_link(pool: &PgPool, n: &CleanNote) -> Result<CaseLink, CorporateError> {
    let mut conn = pool.acquire().await.map_err(db)?;
    let invoice = match n.invoice_number.as_deref() {
        None => None,
        Some(number) => Some(
            repo::invoice_by_number(&mut conn, number)
                .await
                .map_err(db)?
                .ok_or_else(|| {
                    CorporateError::Validation(vec![field(
                        "invoice_number",
                        "not_found",
                        "Nomor invoice tidak ditemukan",
                    )])
                })?,
        ),
    };
    let Some(receipt_id) = n.receipt_id else {
        return Ok(CaseLink {
            invoice_id: invoice.as_ref().map(|i| i.id),
            client_id: invoice.as_ref().map(|i| i.corporate_client_id),
            receipt_id: None,
        });
    };
    let receipt = repo::receipt(&mut conn, receipt_id)
        .await
        .map_err(db)?
        .ok_or_else(|| {
            CorporateError::Validation(vec![field(
                "b2b_payment_receipt_id",
                "not_found",
                "Kasus antrean tidak ditemukan",
            )])
        })?;
    if invoice
        .as_ref()
        .is_some_and(|i| i.id != receipt.b2b_invoice_id)
    {
        return Err(CorporateError::Validation(vec![field(
            "invoice_number",
            "mismatch",
            "Nomor invoice berbeda dari invoice kasus antrean",
        )]));
    }
    Ok(CaseLink {
        invoice_id: Some(receipt.b2b_invoice_id),
        client_id: Some(receipt.corporate_client_id),
        receipt_id: Some(receipt_id),
    })
}

/// Bagian bersama mencatat catatan asal dan pembalik: segel ringkasan, validasi bukti, tulis dalam satu transaksi
/// beraudit.
#[allow(clippy::too_many_arguments)] // rincian kasus disalin apa adanya ke baris catatan dan event audit
async fn write_note(
    d: &NoteDeps<'_>,
    principal: &Principal,
    route: &'static str,
    case_kind: CaseKind,
    counterparty: Counterparty,
    amount_idr: i64,
    link: CaseLink,
    reverses_id: Option<Uuid>,
    summary: String,
    upload_slot_id: Uuid,
) -> Result<NoteOutcome, CorporateError> {
    let keyring = keyring(d)?;
    let context = context(principal, route)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    let now = d.clock.now();
    // DEK dibuat dan ringkasan disegel SEBELUM bukti divalidasi (pola CR-057 Paket 1): bila OpenBao gagal, slot unggah
    // belum dikonsumsi. Kunci baru tersimpan di transaksi.
    let id = new_id();
    let (key_row, key) = keyring
        .create_data_key(Container::new(ContainerType::ManualSettlementNote, id))
        .await
        .map_err(|_| CorporateError::Database)?;
    let summary_enc = key
        .seal(
            EncryptionContext::MANUAL_SETTLEMENT_NOTE_SUMMARY,
            id,
            summary.as_bytes(),
        )
        .map_err(|_| CorporateError::Internal("seal_summary"))?;
    drop(summary);
    let data_key_id = key.id();
    let upload = Arc::new(
        files::validate_upload(
            d.pool,
            d.clock.as_ref(),
            d.files,
            account_id,
            upload_slot_id,
            UploadPurpose::BankTransferProof,
        )
        .await
        .map_err(file_error)?,
    );
    let tx_upload = Arc::clone(&upload);
    let result = in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let clock = &FixedClock::new(now);
            let stored_file_id = files::record_stored_file(conn, clock, &tx_upload, None)
                .await
                .map_err(CorporateError::File)?;
            insert_data_key(conn, &key_row)
                .await
                .map_err(|_| CorporateError::Database)?;
            repo::insert_note(
                conn,
                &NewNote {
                    id,
                    created_by: account_id,
                    case_kind: case_kind.as_str(),
                    b2b_invoice_id: link.invoice_id,
                    corporate_client_id: link.client_id,
                    b2b_payment_receipt_id: link.receipt_id,
                    amount_idr,
                    counterparty_kind: counterparty.as_str(),
                    summary_enc: &summary_enc,
                    data_key_id,
                    evidence_stored_file_id: stored_file_id,
                    reverses_id,
                },
            )
            .await
            .map_err(|e| sql_error(&e))?;
            let name = if reverses_id.is_some() {
                "manual_settlement_note_reversal_recorded"
            } else {
                "manual_settlement_note_recorded"
            };
            let mut event = AuditEvent::new(
                EventCode::E08,
                action(name)?,
                tx_actor,
                ObjectRef::with_uuid(&NOTE_POLICY, id),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                None,
                Some(code_value(NoteStatus::PendingApproval.as_str())?),
            ))
            .change(FieldChange::new(
                "case_kind",
                None,
                Some(code_value(case_kind.as_str())?),
            ))
            .change(FieldChange::new(
                "amount_idr",
                None,
                Some(Value::Idr(Idr::new(amount_idr))),
            ))
            .change(FieldChange::new(
                "counterparty_kind",
                None,
                Some(code_value(counterparty.as_str())?),
            ));
            if let Some(client) = link.client_id {
                event = event.tenant(client);
            }
            if let Some(inv) = link.invoice_id {
                event = event.change(FieldChange::new(
                    "b2b_invoice_id",
                    None,
                    Some(Value::Uuid(inv)),
                ));
            }
            if let Some(r) = link.receipt_id {
                event = event.change(FieldChange::new(
                    "b2b_payment_receipt_id",
                    None,
                    Some(Value::Uuid(r)),
                ));
            }
            if let Some(o) = reverses_id {
                event = event.change(FieldChange::new("reverses_id", None, Some(Value::Uuid(o))));
            }
            Ok((
                NoteOutcome {
                    id,
                    status: NoteStatus::PendingApproval,
                },
                vec![event],
            ))
        })
    })
    .await;
    match result {
        Ok(out) => {
            tracing::info!(manual_settlement_note_id = %out.id, "manual_settlement_note_recorded");
            Ok(out)
        }
        Err(e) => {
            discard(d, upload).await;
            Err(audited(e))
        }
    }
}

/// Mencatat penyelesaian kasus (AC1): menunggu persetujuan orang kedua; invoice dan pesanan tidak berubah.
pub(super) async fn record(
    d: &NoteDeps<'_>,
    principal: &Principal,
    input: NewNoteInput,
) -> Result<NoteOutcome, CorporateError> {
    require_finance(principal, NOTES_ROUTE)?;
    let n = clean_note(input)?;
    let link = resolve_link(d.pool, &n).await?;
    write_note(
        d,
        principal,
        NOTES_ROUTE,
        n.case_kind,
        n.counterparty,
        n.amount_idr,
        link,
        None,
        n.summary,
        n.upload_slot_id,
    )
    .await
}

/// Pembalik catatan asal yang disetujui (AC4, ADR-004): menyalin kasus asal; menunggu orang kedua.
pub(super) async fn reverse(
    d: &NoteDeps<'_>,
    principal: &Principal,
    note_id: Uuid,
    input: ReversalInput,
) -> Result<NoteOutcome, CorporateError> {
    require_finance(principal, NOTE_REVERSAL_ROUTE)?;
    let mut errors = Vec::new();
    let summary = clean_text("summary", &input.summary, SUMMARY_MAX_CHARS, &mut errors);
    let slot = Uuid::parse_str(input.upload_slot_id.trim()).ok();
    if slot.is_none() {
        errors.push(field("upload_slot_id", "required", "Unggah bukti koreksi"));
    }
    let (Some(summary), Some(slot)) = (summary, slot) else {
        return Err(CorporateError::Validation(errors));
    };
    let mut conn = d.pool.acquire().await.map_err(db)?;
    let (orig, _) = repo::note(&mut conn, note_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    drop(conn);
    // Pemeriksaan awal; penjaga database `tg_b2b_manual_note_reversal_guard` menegakkan ulang di bawah kunci.
    if orig.reverses_id.is_some()
        || NoteStatus::from_decision(orig.decision.as_deref())? != NoteStatus::Approved
        || orig.reversal_id.is_some()
    {
        return Err(CorporateError::StatusConflict);
    }
    let case_kind =
        CaseKind::parse(&orig.case_kind).ok_or(CorporateError::Internal("case_kind"))?;
    let counterparty = Counterparty::parse(&orig.counterparty_kind)
        .ok_or(CorporateError::Internal("counterparty_kind"))?;
    write_note(
        d,
        principal,
        NOTE_REVERSAL_ROUTE,
        case_kind,
        counterparty,
        orig.amount_idr,
        CaseLink {
            invoice_id: orig.b2b_invoice_id,
            client_id: orig.corporate_client_id,
            receipt_id: orig.b2b_payment_receipt_id,
        },
        Some(note_id),
        summary,
        slot,
    )
    .await
}

// ===== Keputusan =====

/// Keputusan orang kedua atas catatan yang menunggu (AC2). Pencatat = `3147`; sudah diputuskan = `3005`.
pub(super) async fn decide(
    d: &NoteDeps<'_>,
    principal: &Principal,
    note_id: Uuid,
    decision: Decision,
) -> Result<NoteOutcome, CorporateError> {
    require_finance(principal, NOTE_DECISION_ROUTE)?;
    let context = context(principal, NOTE_DECISION_ROUTE)?;
    let tx_actor = actor(principal)?;
    let account_id = principal.account_id();
    in_audited_tx(d.pool, d.clock.as_ref(), move |conn| {
        Box::pin(async move {
            let (row, _) = repo::note(conn, note_id)
                .await
                .map_err(db)?
                .ok_or(CorporateError::NotFound)?;
            if row.decision.is_some() {
                return Err(CorporateError::StatusConflict);
            }
            if row.created_by == account_id {
                return Err(self_decision(account_id, NOTE_DECISION_ROUTE));
            }
            repo::insert_note_decision(
                conn,
                new_id(),
                account_id,
                note_id,
                decision.stored(),
                row.created_by,
            )
            .await
            .map_err(|e| sql_error(&e))?;
            let to = match decision {
                Decision::Approve => NoteStatus::Approved,
                Decision::Reject => NoteStatus::Rejected,
            };
            let name = match (decision, row.reverses_id.is_some()) {
                (Decision::Approve, false) => "manual_settlement_note_approved",
                (Decision::Reject, false) => "manual_settlement_note_rejected",
                (Decision::Approve, true) => "manual_settlement_note_reversal_approved",
                (Decision::Reject, true) => "manual_settlement_note_reversal_rejected",
            };
            let mut event = AuditEvent::new(
                EventCode::E08,
                action(name)?,
                tx_actor,
                ObjectRef::with_uuid(&NOTE_POLICY, note_id),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "status",
                Some(code_value(NoteStatus::PendingApproval.as_str())?),
                Some(code_value(to.as_str())?),
            ));
            if let Some(client) = row.corporate_client_id {
                event = event.tenant(client);
            }
            Ok((
                NoteOutcome {
                    id: note_id,
                    status: to,
                },
                vec![event],
            ))
        })
    })
    .await
    .map_err(audited)
}

// ===== Bukti =====

/// URL unduh bukti berumur pendek, hanya Keuangan (AC3). E-05 dicatat sebelum URL terbit.
pub(super) async fn evidence_url(
    d: &NoteDeps<'_>,
    principal: &Principal,
    note_id: Uuid,
) -> Result<DownloadTicket, CorporateError> {
    require_finance(principal, NOTE_EVIDENCE_ROUTE)?;
    let context = context(principal, NOTE_EVIDENCE_ROUTE)?;
    let mut conn = d.pool.acquire().await.map_err(db)?;
    let (_, secret) = repo::note(&mut conn, note_id)
        .await
        .map_err(db)?
        .ok_or(CorporateError::NotFound)?;
    drop(conn);
    files::issue_download_url(
        d.pool,
        d.clock.as_ref(),
        d.files,
        principal,
        &context,
        DownloadRequest {
            stored_file_id: secret.evidence_stored_file_id,
            purpose: UploadPurpose::BankTransferProof,
            route: NOTE_EVIDENCE_ROUTE,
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

    fn input() -> NewNoteInput {
        NewNoteInput {
            case_kind: "split_failed".into(),
            invoice_number: None,
            b2b_payment_receipt_id: None,
            amount_idr: 1_100_000,
            counterparty_kind: "partner".into(),
            summary: Sensitive::new("Bagian klinik ditransfer manual dari rekening PT.".into()),
            upload_slot_id: new_id().hyphenated().to_string(),
        }
    }

    // trace: US-1925 AC1 (jenis kasus, nominal, pihak terkait, ringkasan, bukti wajib)
    #[test]
    fn a_complete_note_is_accepted_and_every_missing_part_is_a_field_error() {
        assert!(clean_note(input()).is_ok());
        let bad = NewNoteInput {
            case_kind: "other".into(),
            amount_idr: 0,
            counterparty_kind: "bank".into(),
            summary: Sensitive::new("   ".into()),
            upload_slot_id: "x".into(),
            b2b_payment_receipt_id: Some("bukan-uuid".into()),
            ..input()
        };
        let Err(CorporateError::Validation(errors)) = clean_note(bad) else {
            panic!("harus galat validasi");
        };
        let mut fields: Vec<_> = errors.iter().map(|e| e.field.clone()).collect();
        fields.sort();
        assert_eq!(
            fields,
            [
                "amount_idr",
                "b2b_payment_receipt_id",
                "case_kind",
                "counterparty_kind",
                "summary",
                "upload_slot_id"
            ]
        );
    }

    // trace: US-1925 AC7 (lebih dari 1.000 karakter = 1001)
    #[test]
    fn text_longer_than_the_limit_is_rejected_and_exact_limit_is_accepted() {
        let mut errors = Vec::new();
        let ok = Sensitive::new("a".repeat(SUMMARY_MAX_CHARS));
        assert!(clean_text("summary", &ok, SUMMARY_MAX_CHARS, &mut errors).is_some());
        let long = Sensitive::new("a".repeat(SUMMARY_MAX_CHARS + 1));
        assert!(clean_text("summary", &long, SUMMARY_MAX_CHARS, &mut errors).is_none());
        assert_eq!(errors.len(), 1);
        assert_eq!(
            CorporateError::Validation(errors).response_code().as_str(),
            "1001"
        );
    }

    // trace: US-1925 AC2, AC4 (empat mata = 3147; keputusan kedua dan pembalik ganda = 3005)
    #[test]
    fn database_guards_map_to_the_same_codes_as_the_application_checks() {
        for (c, code) in [
            ("ck_b2b_manual_note_dec_four_eyes", "3147"),
            ("fk_b2b_manual_note_dec_note_entered_by", "3147"),
            (
                "uq_b2b_manual_note_dec_b2b_manual_settlement_note_id",
                "3005",
            ),
            ("ck_b2b_manual_note_reverses_approved", "3005"),
            ("ck_b2b_manual_note_reverses_same_case", "3005"),
            ("ck_b2b_manual_note_reverses_once", "3005"),
            ("ck_lain", "9003"),
        ] {
            assert_eq!(
                constraint_error(Some(c)).response_code().as_str(),
                code,
                "{c}"
            );
        }
    }

    #[test]
    fn case_kinds_and_counterparties_round_trip_the_database_values() {
        for k in CaseKind::ALL {
            assert_eq!(CaseKind::parse(k.as_str()), Some(k));
        }
        for c in Counterparty::ALL {
            assert_eq!(Counterparty::parse(c.as_str()), Some(c));
        }
        assert_eq!(CaseKind::parse("other"), None);
    }
}
