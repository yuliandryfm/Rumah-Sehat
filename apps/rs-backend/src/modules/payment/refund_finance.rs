//! Tindak lanjut Keuangan atas refund pasien dan kewajiban rekanan di Back Office (TD-1942, sisa TD-1602 dan TD-1400;
//! US-808 AC2, AC4, AC5; PRD §3.5 AB-32, AB-35; ADR-004, ADR-005, ADR-015 butir 6). Modul kritis T1 (refund dan
//! kewajiban rekanan). Hanya Keuangan (`policy::refund_finance`, pola laporan transaksi US-811 / KEPUTUSAN-2701 untuk
//! sub-peran); sub-peran lain `403` (tercatat security log), realm lain `401`.
//!
//! - Antrean butuh tindakan ([`action_queue`]): refund "Gagal" (AB-32) dan "Perlu dicek" (AB-35), paling lama dulu.
//!   Setiap baris menyebut aksi yang sah: proses ulang (hanya "Gagal") atau catat transfer manual (hanya "Perlu dicek"
//!   yang belum pernah dikirim ke payment gateway).
//! - Proses ulang ([`requeue`]): memakai `refund::requeue_failed_refund` ("Gagal" → "Diproses", alasan
//!   `finance_requeue`, kunci idempotensi refund tetap). Kiriman ulang atas refund yang baru saja diproses ulang
//!   Keuangan = jawaban sama tanpa efek (idempoten).
//! - Transfer manual ([`record_manual_transfer`]): sebelum adaptor refund DOKU ada, refund menjadi "Perlu dicek"
//!   sesudah PB-19 dan Keuangan mentransfer dana di luar aplikasi (KEPUTUSAN-2029, KEPUTUSAN-2682). Keuangan mencatat
//!   "Perlu dicek" → "Berhasil" dengan rujukan bukti transfer (kode pendek, bukan nomor rekening; ADR-005) dan nominal
//!   yang ditransfer (harus sama dengan nominal refund). Refund yang pernah dikirim ke penyedia ditolak (AB-35: status
//!   penyedia harus diketahui lebih dulu; mencegah dana kembali dua kali), juga oleh penjaga DB. Pasien diberi tahu
//!   "refund berhasil" di transaksi yang sama (TD-1603). Kiriman ulang dengan rujukan sama = tanpa efek.
//! - Kewajiban rekanan ([`obligations`], [`settle_obligation`]): daftar kewajiban "Terbuka"/"Selesai" dan penandaan
//!   "Selesai" dengan rujukan bukti (US-808 AC5; tanpa rujukan ditolak). Kiriman ulang dengan rujukan sama = tanpa efek.
//!
//! Setiap aksi tulis mencatat E-08 di transaksinya; rujukan bukti hanya dicatat nama field-nya (bisa memuat data bank).
//! Tidak ada `UPDATE` atas data transaksi (ADR-004): status baru = baris riwayat baru, proyeksi lewat `status_flow`.

use super::error::RefundFinanceError as E;
use super::refund::{self, RefundError};
use super::refund_domain::{RefundRules, RefundStatus};
use super::refund_finance_repo::{
    self as repo, ActionRow, ManualStoreError, ManualTransferStore, ObligationRow, ObligationRules,
    ObligationStatus, ObligationStatusStore, ObligationStoreError,
};
use super::refund_repo::{self as refund_repo, RefundStatusStore, StatusActor};
use crate::modules::notification::api::{NotificationEvent, notify_patient};
use crate::modules::ordering::api::{self as ordering, FinanceOrderRef, OrderingError};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use envelope::FieldError;
use foundation::{Clock, FixedClock, Idr, Uuid};
use observability::security::{self, AccessDenial};
use sqlx::PgPool;
use time::OffsetDateTime;

/// Pola rute untuk security log (bukan URL berisi ID).
pub(super) const ROUTE_REFUNDS: &str = "/backoffice/v1/refunds";
pub(super) const ROUTE_REQUEUE: &str = "/backoffice/v1/refunds/{refund_id}/requeue";
pub(super) const ROUTE_MANUAL: &str = "/backoffice/v1/refunds/{refund_id}/manual-transfer";
pub(super) const ROUTE_OBLIGATIONS: &str = "/backoffice/v1/partner-obligations";
pub(super) const ROUTE_SETTLE: &str =
    "/backoffice/v1/partner-obligations/{partner_obligation_id}/settlement";
/// Ukuran halaman bawaan.
pub(super) const DEFAULT_PAGE: i64 = 20;
/// Ukuran halaman terbesar.
pub(super) const MAX_PAGE: i64 = 100;

/// Alasan transisi transfer manual (DD A14.2 `reason_code`; CHECK migrasi 20261225800000).
pub(super) const FINANCE_MANUAL_TRANSFER: &str = "finance_manual_transfer";
/// Alasan proses ulang Keuangan (sama dengan `refund::requeue_failed_refund`).
const FINANCE_REQUEUE: &str = "finance_requeue";
/// Deretan angka terpanjang yang diterima di rujukan bukti: 10 angka atau lebih berturut-turut menyerupai nomor
/// rekening lengkap (ADR-005), sehingga ditolak.
const MAX_DIGIT_RUN: usize = 9;

/// Kebijakan audit transfer manual refund (ADR-009 butir 7): rujukan bukti hanya nama field.
static REFUND_FINANCE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "refund",
    &[
        FieldRule::value("status"),
        FieldRule::value("reason_code"),
        FieldRule::value("amount_idr"),
        FieldRule::name_only("evidence_reference"),
    ],
);

/// Kebijakan audit penandaan kewajiban rekanan Selesai: rujukan bukti hanya nama field.
static OBLIGATION_FINANCE_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_obligation",
    &[
        FieldRule::value("status"),
        FieldRule::value("refund_id"),
        FieldRule::value("amount_idr"),
        FieldRule::name_only("evidence_reference"),
    ],
);

/// Saringan status antrean refund.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionStatus {
    /// Gagal (AB-32).
    Failed,
    /// Perlu dicek (AB-35).
    NeedsReview,
}

impl ActionStatus {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::NeedsReview => "needs_review",
        }
    }
}

/// Posisi halaman: `(created_at, id)` baris terakhir.
pub(super) type Position = (OffsetDateTime, Uuid);

/// Kewajiban rekanan yang melekat pada refund (bila ada).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ObligationBrief {
    pub(super) id: Uuid,
    pub(super) amount_idr: i64,
    pub(super) status: ObligationStatus,
}

/// Satu refund di antrean tindak lanjut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ActionItem {
    pub(super) refund_id: Uuid,
    pub(super) refund_case: String,
    pub(super) status: ActionStatus,
    pub(super) amount_idr: i64,
    pub(super) created_at: OffsetDateTime,
    pub(super) status_changed_at: OffsetDateTime,
    pub(super) reason_code: Option<String>,
    pub(super) sent_to_provider: bool,
    pub(super) gateway_provider: String,
    pub(super) gateway_order_ref: String,
    pub(super) gateway_transaction_ref: Option<String>,
    pub(super) payment_method_code: String,
    pub(super) order: FinanceOrderRef,
    pub(super) obligation: Option<ObligationBrief>,
}

impl ActionItem {
    /// Proses ulang sah: hanya "Gagal" (AB-32).
    pub(super) fn requeue_allowed(&self) -> bool {
        self.status == ActionStatus::Failed
    }

    /// Transfer manual sah: hanya "Perlu dicek" yang belum pernah dikirim ke penyedia.
    pub(super) fn manual_transfer_allowed(&self) -> bool {
        self.status == ActionStatus::NeedsReview && !self.sent_to_provider
    }
}

/// Satu halaman.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Page<T> {
    pub(super) items: Vec<T>,
    pub(super) next: Option<Position>,
}

/// Status refund sesudah aksi Keuangan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RefundOutcome {
    pub(super) refund_id: Uuid,
    pub(super) status: RefundStatus,
    pub(super) status_changed_at: OffsetDateTime,
    /// `true` = kiriman ulang yang sudah berlaku sebelumnya (tanpa efek).
    pub(super) replayed: bool,
}

/// Satu kewajiban rekanan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ObligationItem {
    pub(super) id: Uuid,
    pub(super) refund_id: Uuid,
    pub(super) refund_status: String,
    pub(super) partner_id: Uuid,
    pub(super) liability_group: String,
    pub(super) amount_idr: i64,
    pub(super) status: ObligationStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) status_changed_at: OffsetDateTime,
    pub(super) evidence_reference: Option<String>,
    pub(super) order: FinanceOrderRef,
    /// Kewajiban yang digantikan bila kewajiban ini pengganti (owner P2 2026-12-28).
    pub(super) reissues_partner_obligation_id: Option<Uuid>,
    /// Sudah dibalik.
    pub(super) reversed: bool,
    /// Pengganti yang sudah diterbitkan bila sudah dibalik.
    pub(super) replacement_partner_obligation_id: Option<Uuid>,
}

/// Status kewajiban sesudah penandaan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ObligationOutcome {
    pub(super) partner_obligation_id: Uuid,
    pub(super) status: ObligationStatus,
    pub(super) status_changed_at: OffsetDateTime,
    pub(super) replayed: bool,
}

// ------------------------------------------------------------------------------------------------ validasi

pub(super) fn invalid(field: &str, code: &str, message: &str) -> E {
    E::Validation(vec![FieldError::new(field, code, message)])
}

/// Cursor halaman berikutnya: `<mikrodetik unix>.<uuid>`.
pub(super) fn cursor(p: Position) -> String {
    format!("{}.{}", p.0.unix_timestamp_nanos() / 1000, p.1.hyphenated())
}

/// Membaca cursor; bentuk lain `422` pada `cursor`.
pub(super) fn parse_cursor(raw: &str) -> Result<Position, E> {
    let bad = || invalid("cursor", "invalid_format", "Cursor tidak valid");
    let (micros, id) = raw.split_once('.').ok_or_else(bad)?;
    let micros: i128 = micros.parse().map_err(|_| bad())?;
    let nanos = micros.checked_mul(1000).ok_or_else(bad)?;
    let at = OffsetDateTime::from_unix_timestamp_nanos(nanos).map_err(|_| bad())?;
    let id = Uuid::parse_str(id).map_err(|_| bad())?;
    Ok((at, id))
}

/// Ukuran halaman: kosong = [`DEFAULT_PAGE`]; di luar 1..=[`MAX_PAGE`] = `422` pada `limit`.
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, E> {
    match limit {
        None => Ok(DEFAULT_PAGE),
        Some(n) if (1..=MAX_PAGE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "invalid_format",
            "Jumlah item 1 sampai 100",
        )),
    }
}

/// Saringan status antrean: kosong = "Gagal" dan "Perlu dicek"; kode lain = `422` pada `status`.
pub(super) fn action_status(raw: Option<&str>) -> Result<Option<ActionStatus>, E> {
    match raw {
        None => Ok(None),
        Some("failed") => Ok(Some(ActionStatus::Failed)),
        Some("needs_review") => Ok(Some(ActionStatus::NeedsReview)),
        Some(_) => Err(invalid(
            "status",
            "invalid_format",
            "Status harus failed atau needs_review",
        )),
    }
}

/// Saringan daftar kewajiban rekanan: "Terbuka", "Selesai" (keduanya belum dibalik), atau "Dibalik" (TD-2740).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ObligationFilter {
    /// Terbuka dan belum dibalik.
    Open,
    /// Selesai dan belum dibalik.
    Settled,
    /// Sudah punya baris pembalik (calon kewajiban pengganti, owner P2 2026-12-28).
    Reversed,
}

impl ObligationFilter {
    pub(super) const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Settled => "settled",
            Self::Reversed => "reversed",
        }
    }
}

/// Saringan status kewajiban: kosong = "Terbuka"; kode lain = `422` pada `status`.
pub(super) fn obligation_status(raw: Option<&str>) -> Result<ObligationFilter, E> {
    match raw {
        None | Some("open") => Ok(ObligationFilter::Open),
        Some("settled") => Ok(ObligationFilter::Settled),
        Some("reversed") => Ok(ObligationFilter::Reversed),
        Some(_) => Err(invalid(
            "status",
            "invalid_format",
            "Status harus open, settled, atau reversed",
        )),
    }
}

/// Rujukan bukti (transfer atau pelunasan): kode ASCII tercetak tanpa spasi, 1-128 karakter (pola CHECK TD-1613), dan
/// tanpa deretan 10 angka atau lebih (menyerupai nomor rekening lengkap, ADR-005). Spasi di tepi dibuang.
pub(super) fn evidence_reference(field: &str, raw: &str) -> Result<String, E> {
    let v = raw.trim();
    if v.is_empty() {
        return Err(invalid(field, "required", "Rujukan bukti wajib diisi"));
    }
    if v.len() > 128 || !v.bytes().all(|b| (b'!'..=b'~').contains(&b)) {
        return Err(invalid(
            field,
            "invalid_format",
            "Rujukan bukti berupa kode tanpa spasi, paling banyak 128 karakter",
        ));
    }
    let mut run = 0usize;
    for b in v.bytes() {
        run = if b.is_ascii_digit() { run + 1 } else { 0 };
        if run > MAX_DIGIT_RUN {
            return Err(invalid(
                field,
                "account_number_like",
                "Tulis nomor referensi transfer, bukan nomor rekening. Rujukan tidak boleh memuat 10 angka atau lebih berturut-turut",
            ));
        }
    }
    Ok(v.to_owned())
}

// ------------------------------------------------------------------------------------------------ pembantu

pub(super) fn gate(principal: &Principal, route: &'static str) -> Result<(), E> {
    if principal.has_sub_role(AdminSubRole::Finance) {
        Ok(())
    } else {
        security::access_denied(
            Some(principal.account_id()),
            route,
            AccessDenial::RoleNotAllowed,
        );
        Err(E::Forbidden)
    }
}

pub(super) fn context(principal: &Principal) -> Result<AuditContext, E> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        E::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

pub(super) fn actor(principal: &Principal) -> Result<Actor, E> {
    let code = |v: &str| Code::new(v).map_err(|_| E::Internal("actor"));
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

pub(super) fn code_value(v: &str) -> Result<Value, E> {
    Value::code(v).map_err(|_| E::Internal("audit_value"))
}

pub(super) fn audit_action(v: &str) -> Result<Code, E> {
    Code::new(v).map_err(|_| E::Internal("audit_action"))
}

/// Hasil kerja transaksi beraudit yang bisa berupa kiriman ulang tanpa efek. `in_audited_tx` menolak kerja tanpa event
/// (setiap commit wajib beraudit), jadi kiriman ulang keluar lewat jalur galat [`Step::Replay`] (transaksi di-rollback,
/// tidak ada yang ditulis) lalu dikembalikan sebagai sukses oleh [`replayable`].
pub(super) enum Flow<T> {
    /// Perubahan ditulis bersama event audit-nya.
    Write(T, Vec<AuditEvent>),
    /// Keadaan yang diminta sudah tercatat dengan masukan yang sama; tanpa efek.
    Replay(T),
}

impl<T> Flow<T> {
    pub(super) fn into_work(self) -> Result<(T, Vec<AuditEvent>), Step<T>> {
        match self {
            Self::Write(value, events) => Ok((value, events)),
            Self::Replay(value) => Err(Step::Replay(value)),
        }
    }
}

/// Galat kerja transaksi beraudit: galat sungguhan atau kiriman ulang tanpa efek (lihat [`Flow`]).
pub(super) enum Step<T> {
    Fail(E),
    Replay(T),
}

pub(super) fn replayable<T>(r: Result<T, AuditedTxError<Step<T>>>) -> Result<T, E> {
    match r {
        Ok(value) | Err(AuditedTxError::Work(Step::Replay(value))) => Ok(value),
        Err(AuditedTxError::Work(Step::Fail(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(E::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(E::Database),
    }
}

fn ordering_err(e: OrderingError) -> E {
    match e {
        OrderingError::Database => E::Database,
        _ => E::Internal("ordering"),
    }
}

fn refund_err(e: RefundError) -> E {
    match e {
        RefundError::Database => E::Database,
        RefundError::AlreadyRefunded | RefundError::NoCapturedFunds => {
            E::Internal("refund_requeue")
        }
        RefundError::Internal(what) => E::Internal(what),
    }
}

fn status_of(raw: &str) -> Result<RefundStatus, E> {
    RefundStatus::parse(raw).ok_or(E::Internal("refund_status"))
}

pub(super) async fn order_refs(
    pool: &PgPool,
    mut ids: Vec<Uuid>,
) -> Result<Vec<FinanceOrderRef>, E> {
    ids.sort_unstable();
    ids.dedup();
    ordering::finance_order_refs(pool, &ids)
        .await
        .map_err(ordering_err)
}

pub(super) fn order_of(orders: &[FinanceOrderRef], id: Uuid) -> Result<FinanceOrderRef, E> {
    orders
        .iter()
        .find(|o| o.order_id == id)
        .cloned()
        .ok_or(E::Internal("order_missing"))
}

pub(super) fn split_page<T>(
    mut rows: Vec<T>,
    limit: i64,
    key: impl Fn(&T) -> Position,
) -> Result<(Vec<T>, Option<Position>), E> {
    let more = i64::try_from(rows.len()).map_err(|_| E::Internal("page_len"))? > limit;
    if more {
        rows.truncate(usize::try_from(limit).map_err(|_| E::Internal("page_len"))?);
    }
    let next = if more { rows.last().map(key) } else { None };
    Ok((rows, next))
}

/// Menggabungkan baris antrean dengan rujukan pesanannya. Status di luar saringan, kewajiban berstatus di luar CHECK,
/// dan pesanan yang tidak ditemukan = data tidak konsisten (500): antrean uang tidak boleh diam-diam melewatkan baris.
fn assemble_actions(
    rows: Vec<ActionRow>,
    orders: &[FinanceOrderRef],
) -> Result<Vec<ActionItem>, E> {
    rows.into_iter()
        .map(|r| {
            let status = match r.status.as_str() {
                "failed" => ActionStatus::Failed,
                "needs_review" => ActionStatus::NeedsReview,
                _ => return Err(E::Internal("refund_status")),
            };
            let obligation = match (
                r.obligation_id,
                r.obligation_amount_idr,
                r.obligation_status,
            ) {
                (Some(id), Some(amount_idr), Some(s)) => Some(ObligationBrief {
                    id,
                    amount_idr,
                    status: ObligationStatus::parse(&s).ok_or(E::Internal("obligation_status"))?,
                }),
                (None, None, None) => None,
                _ => return Err(E::Internal("obligation_state")),
            };
            Ok(ActionItem {
                refund_id: r.refund_id,
                refund_case: r.refund_case,
                status,
                amount_idr: r.amount_idr,
                created_at: r.created_at,
                status_changed_at: r.status_changed_at,
                reason_code: r.reason_code,
                sent_to_provider: r.dispatched,
                gateway_provider: r.gateway_provider,
                gateway_order_ref: r.gateway_order_ref,
                gateway_transaction_ref: r.gateway_transaction_ref,
                payment_method_code: r.payment_method_code,
                order: order_of(orders, r.patient_order_id)?,
                obligation,
            })
        })
        .collect()
}

pub(super) fn obligation_item(
    r: ObligationRow,
    orders: &[FinanceOrderRef],
) -> Result<ObligationItem, E> {
    Ok(ObligationItem {
        id: r.id,
        refund_id: r.refund_id,
        refund_status: r.refund_status,
        partner_id: r.partner_id,
        liability_group: r.liability_group,
        amount_idr: r.amount_idr,
        status: ObligationStatus::parse(&r.status).ok_or(E::Internal("obligation_status"))?,
        created_at: r.created_at,
        status_changed_at: r.status_changed_at,
        evidence_reference: r.evidence_reference,
        order: order_of(orders, r.patient_order_id)?,
        reissues_partner_obligation_id: r.reissues_partner_obligation_id,
        reversed: r.reversed,
        replacement_partner_obligation_id: r.replacement_partner_obligation_id,
    })
}

// ------------------------------------------------------------------------------------------------ use case

/// Satu halaman antrean refund butuh tindakan, paling lama dulu (hanya Keuangan).
pub(super) async fn action_queue(
    pool: &PgPool,
    principal: &Principal,
    status: Option<ActionStatus>,
    after: Option<Position>,
    limit: i64,
) -> Result<Page<ActionItem>, E> {
    gate(principal, ROUTE_REFUNDS)?;
    let mut conn = pool.acquire().await?;
    let rows = repo::action_page(
        &mut conn,
        status.map(ActionStatus::as_str),
        after,
        limit + 1,
    )
    .await?;
    drop(conn);
    let (rows, next) = split_page(rows, limit, |r| (r.created_at, r.refund_id))?;
    let orders = order_refs(pool, rows.iter().map(|r| r.patient_order_id).collect()).await?;
    Ok(Page {
        items: assemble_actions(rows, &orders)?,
        next,
    })
}

/// Keuangan memproses ulang refund "Gagal" (AB-32, US-808 AC2). Refund tidak ada = `404`; refund yang baru saja
/// diproses ulang Keuangan dan masih "Diproses" = jawaban sama tanpa efek; status lain (termasuk "Perlu dicek",
/// AB-35) = `409` `3005`.
pub(super) async fn requeue(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    refund_id: Uuid,
) -> Result<RefundOutcome, E> {
    gate(principal, ROUTE_REQUEUE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let mut conn = pool.acquire().await?;
    if repo::refund_now(&mut conn, refund_id, false)
        .await?
        .is_none()
    {
        return Err(E::NotFound);
    }
    drop(conn);
    let done = refund::requeue_failed_refund(
        pool,
        clock,
        refund_id,
        principal.account_id(),
        tx_actor,
        ctx,
        principal.correlation_id(),
    )
    .await
    .map_err(refund_err)?;
    let mut conn = pool.acquire().await?;
    let now = repo::refund_now(&mut conn, refund_id, false)
        .await?
        .ok_or(E::NotFound)?;
    let status = status_of(&now.status)?;
    let replayed = !done;
    if replayed
        && !(status == RefundStatus::Processing
            && now.reason_code.as_deref() == Some(FINANCE_REQUEUE))
    {
        return Err(E::StatusConflict);
    }
    Ok(RefundOutcome {
        refund_id,
        status,
        status_changed_at: now.updated_at,
        replayed,
    })
}

/// Masukan transfer manual.
#[derive(Debug, Clone)]
pub(super) struct ManualTransfer {
    /// Rujukan bukti transfer (sudah lolos [`evidence_reference`]).
    pub(super) evidence_reference: String,
    /// Nominal yang ditransfer Keuangan; harus sama dengan nominal refund.
    pub(super) transferred_amount_idr: i64,
}

/// Keuangan mencatat refund "Perlu dicek" yang sudah ditransfer manual: "Perlu dicek" → "Berhasil" dengan rujukan
/// bukti (lihat dokumentasi modul). Refund tidak ada = `404`; nominal berbeda = `422`; pernah dikirim ke penyedia =
/// `409` khusus; status lain = `409` `3005`, kecuali kiriman ulang dengan rujukan yang sama (tanpa efek).
pub(super) async fn record_manual_transfer(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    refund_id: Uuid,
    input: ManualTransfer,
) -> Result<RefundOutcome, E> {
    gate(principal, ROUTE_MANUAL)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let correlation_id = principal.correlation_id();
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let flow: Result<Flow<RefundOutcome>, E> = async {
                let current = repo::refund_now(&mut *conn, refund_id, true)
                    .await?
                    .ok_or(E::NotFound)?;
                let status = status_of(&current.status)?;
                if status == RefundStatus::Succeeded
                    && current.reason_code.as_deref() == Some(FINANCE_MANUAL_TRANSFER)
                    && current.evidence_reference.as_deref()
                        == Some(input.evidence_reference.as_str())
                {
                    let replay = RefundOutcome {
                        refund_id,
                        status,
                        status_changed_at: current.updated_at,
                        replayed: true,
                    };
                    return Ok(Flow::Replay(replay));
                }
                if status != RefundStatus::NeedsReview {
                    return Err(E::StatusConflict);
                }
                if current.dispatched {
                    return Err(E::SentToProvider);
                }
                if input.transferred_amount_idr != current.amount_idr {
                    return Err(invalid(
                        "transferred_amount_idr",
                        "amount_mismatch",
                        "Nominal transfer harus sama dengan nominal refund",
                    ));
                }
                let mut store = ManualTransferStore {
                    inner: RefundStatusStore {
                        conn: &mut *conn,
                        refund_id,
                        actor: StatusActor::Finance(finance),
                        reason_code: Some(FINANCE_MANUAL_TRANSFER),
                        correlation_id,
                    },
                    finance_account_id: finance,
                    evidence_reference: &input.evidence_reference,
                };
                let step = match status_flow::transition(
                    &mut store,
                    &RefundRules,
                    RefundStatus::Succeeded,
                )
                .await
                {
                    Ok(step) => step,
                    Err(
                        status_flow::TransitionError::NotAllowed { .. }
                        | status_flow::TransitionError::Contended,
                    ) => return Err(E::StatusConflict),
                    Err(status_flow::TransitionError::Store(ManualStoreError::SentToProvider)) => {
                        return Err(E::SentToProvider);
                    }
                    Err(status_flow::TransitionError::Store(ManualStoreError::Repo(_))) => {
                        return Err(E::Database);
                    }
                    Err(_) => return Err(E::Internal("refund_transition")),
                };
                // Pasien pemilik pesanan diberi tahu refund berhasil (TD-1603); pemilik tanpa akun = tanpa penerima.
                if let Some(account_id) =
                    ordering::order_owner_account_in_tx(&mut *conn, current.patient_order_id)
                        .await
                        .map_err(|_| E::Database)?
                {
                    notify_patient(
                        &mut *conn,
                        NotificationEvent::RefundSucceeded,
                        account_id,
                        current.patient_order_id,
                        &FixedClock::new(now),
                    )
                    .await
                    .map_err(|_| E::Database)?;
                }
                let facts = refund_repo::refund_facts(&mut *conn, refund_id)
                    .await?
                    .ok_or(E::Internal("refund_facts"))?;
                let mut event = AuditEvent::new(
                    EventCode::E08,
                    audit_action("refund_manual_transfer_recorded")?,
                    tx_actor,
                    ObjectRef::with_uuid(&REFUND_FINANCE_POLICY, refund_id).version(step.version),
                )
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "status",
                    step.from.map(|f| code_value(f.as_str())).transpose()?,
                    Some(code_value(RefundStatus::Succeeded.as_str())?),
                ))
                .change(FieldChange::new(
                    "reason_code",
                    None,
                    Some(code_value(FINANCE_MANUAL_TRANSFER)?),
                ))
                .change(FieldChange::new(
                    "amount_idr",
                    None,
                    Some(Value::Idr(Idr::new(current.amount_idr))),
                ))
                .change(FieldChange::changed("evidence_reference"));
                if let Some(p) = facts.partner_id {
                    event = event.tenant(p);
                }
                let changed_at = repo::refund_now(&mut *conn, refund_id, false)
                    .await?
                    .map_or(now, |n| n.updated_at);
                Ok(Flow::Write(
                    RefundOutcome {
                        refund_id,
                        status: RefundStatus::Succeeded,
                        status_changed_at: changed_at,
                        replayed: false,
                    },
                    vec![event],
                ))
            }
            .await;
            flow.map_err(Step::Fail).and_then(Flow::into_work)
        })
    })
    .await;
    replayable(result)
}

/// Satu halaman kewajiban rekanan pada saringan `filter`, paling lama dulu (hanya Keuangan).
pub(super) async fn obligations(
    pool: &PgPool,
    principal: &Principal,
    filter: ObligationFilter,
    after: Option<Position>,
    limit: i64,
) -> Result<Page<ObligationItem>, E> {
    gate(principal, ROUTE_OBLIGATIONS)?;
    let mut conn = pool.acquire().await?;
    let rows = repo::obligation_page(&mut conn, filter.as_str(), after, limit + 1).await?;
    drop(conn);
    let (rows, next) = split_page(rows, limit, |r| (r.created_at, r.id))?;
    let orders = order_refs(pool, rows.iter().map(|r| r.patient_order_id).collect()).await?;
    let items = rows
        .into_iter()
        .map(|r| obligation_item(r, &orders))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Page { items, next })
}

/// Keuangan menandai kewajiban rekanan "Selesai" dengan rujukan bukti (US-808 AC5). Tidak ada (atau pembalik) =
/// `404`; sudah dibalik atau sudah "Selesai" dengan rujukan lain = `409` `3005`; kiriman ulang dengan rujukan yang sama
/// = tanpa efek.
pub(super) async fn settle_obligation(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    obligation_id: Uuid,
    evidence: String,
) -> Result<ObligationOutcome, E> {
    gate(principal, ROUTE_SETTLE)?;
    let ctx = context(principal)?;
    let tx_actor = actor(principal)?;
    let finance = principal.account_id();
    let correlation_id = principal.correlation_id();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let flow: Result<Flow<ObligationOutcome>, E> = async {
                let current = repo::lock_obligation(&mut *conn, obligation_id)
                    .await?
                    .ok_or(E::NotFound)?;
                let status = ObligationStatus::parse(&current.row.status)
                    .ok_or(E::Internal("obligation_status"))?;
                if status == ObligationStatus::Settled
                    && current.row.evidence_reference.as_deref() == Some(evidence.as_str())
                {
                    let replay = ObligationOutcome {
                        partner_obligation_id: obligation_id,
                        status,
                        status_changed_at: current.row.status_changed_at,
                        replayed: true,
                    };
                    return Ok(Flow::Replay(replay));
                }
                if current.reversed || status != ObligationStatus::Open {
                    return Err(E::StatusConflict);
                }
                let mut store = ObligationStatusStore {
                    conn: &mut *conn,
                    obligation_id,
                    finance_account_id: finance,
                    evidence_reference: &evidence,
                    correlation_id,
                };
                let step = match status_flow::transition(
                    &mut store,
                    &ObligationRules,
                    ObligationStatus::Settled,
                )
                .await
                {
                    Ok(step) => step,
                    Err(
                        status_flow::TransitionError::NotAllowed { .. }
                        | status_flow::TransitionError::Contended,
                    ) => return Err(E::StatusConflict),
                    // TD-2780 butir 1: pembalik dari jalur lain di-commit lebih dulu = konflik status, bukan 500.
                    Err(status_flow::TransitionError::Store(ObligationStoreError::Reversed)) => {
                        return Err(E::StatusConflict);
                    }
                    Err(status_flow::TransitionError::Store(_)) => return Err(E::Database),
                    Err(_) => return Err(E::Internal("obligation_transition")),
                };
                let event = AuditEvent::new(
                    EventCode::E08,
                    audit_action("partner_obligation_settled")?,
                    tx_actor,
                    ObjectRef::with_uuid(&OBLIGATION_FINANCE_POLICY, obligation_id)
                        .version(step.version),
                )
                .tenant(current.row.partner_id)
                .outcome(Outcome::success())
                .context(&ctx)
                .change(FieldChange::new(
                    "status",
                    step.from.map(|f| code_value(f.as_str())).transpose()?,
                    Some(code_value(ObligationStatus::Settled.as_str())?),
                ))
                .change(FieldChange::new(
                    "refund_id",
                    None,
                    Some(Value::Uuid(current.row.refund_id)),
                ))
                .change(FieldChange::new(
                    "amount_idr",
                    None,
                    Some(Value::Idr(Idr::new(current.row.amount_idr))),
                ))
                .change(FieldChange::changed("evidence_reference"));
                let changed_at = repo::lock_obligation(&mut *conn, obligation_id)
                    .await?
                    .map(|n| n.row.status_changed_at)
                    .ok_or(E::Internal("obligation_missing"))?;
                Ok(Flow::Write(
                    ObligationOutcome {
                        partner_obligation_id: obligation_id,
                        status: ObligationStatus::Settled,
                        status_changed_at: changed_at,
                        replayed: false,
                    },
                    vec![event],
                ))
            }
            .await;
            flow.map_err(Step::Fail).and_then(Flow::into_work)
        })
    })
    .await;
    replayable(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use foundation::new_id;
    use status_flow::TransitionRules;

    fn codes(e: E) -> Vec<(String, String)> {
        match e {
            E::Validation(v) => v.into_iter().map(|f| (f.field, f.code)).collect(),
            other => panic!("bukan validasi: {other}"),
        }
    }

    // trace: TD-1942 (saringan status antrean dan kewajiban ditolak 422, bukan ditebak)
    #[test]
    fn filters_reject_unknown_values() {
        assert_eq!(action_status(None).unwrap(), None);
        assert_eq!(
            action_status(Some("failed")).unwrap(),
            Some(ActionStatus::Failed)
        );
        assert_eq!(
            action_status(Some("needs_review")).unwrap(),
            Some(ActionStatus::NeedsReview)
        );
        for bad in ["", "processing", "succeeded", "FAILED", "failed "] {
            assert_eq!(
                codes(action_status(Some(bad)).unwrap_err()),
                [("status".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(obligation_status(None).unwrap(), ObligationFilter::Open);
        assert_eq!(
            obligation_status(Some("settled")).unwrap(),
            ObligationFilter::Settled
        );
        assert_eq!(
            obligation_status(Some("reversed")).unwrap(),
            ObligationFilter::Reversed
        );
        for bad in ["", "closed", "OPEN", "reissued"] {
            assert_eq!(
                codes(obligation_status(Some(bad)).unwrap_err()),
                [("status".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        assert_eq!(page_size(None).unwrap(), DEFAULT_PAGE);
        for n in [0, -1, MAX_PAGE + 1] {
            assert_eq!(
                codes(page_size(Some(n)).unwrap_err()),
                [("limit".into(), "invalid_format".into())]
            );
        }
    }

    // trace: TD-1942, US-808 AC5 ("penandaan tanpa rujukan bukti ditolak"), ADR-005 (tanpa nomor rekening lengkap),
    // TD-1613 (pola kode ASCII tanpa spasi)
    #[test]
    fn evidence_reference_is_a_short_code_and_never_an_account_number() {
        assert_eq!(
            evidence_reference("f", " TRF-2027-0301-A ").unwrap(),
            "TRF-2027-0301-A"
        );
        assert_eq!(
            evidence_reference("f", "REF123456789").unwrap(),
            "REF123456789"
        );
        let at_limit = "A".repeat(128);
        assert_eq!(evidence_reference("f", &at_limit).unwrap(), at_limit);
        assert_eq!(
            codes(evidence_reference("f", "  ").unwrap_err()),
            [("f".into(), "required".into())]
        );
        for bad in ["TRF 01", "TRF\t01", "TRF-é", &"A".repeat(129)] {
            assert_eq!(
                codes(evidence_reference("f", bad).unwrap_err()),
                [("f".into(), "invalid_format".into())],
                "{bad}"
            );
        }
        for bad in ["1234567890", "REK-0123456789", "X12345678901234Y"] {
            assert_eq!(
                codes(evidence_reference("f", bad).unwrap_err()),
                [("f".into(), "account_number_like".into())],
                "{bad}"
            );
        }
    }

    #[test]
    fn cursor_round_trips_and_rejects_garbage() {
        let p = (
            time::macros::datetime!(2027-03-01 01:02:03.456789 UTC),
            new_id(),
        );
        assert_eq!(parse_cursor(&cursor(p)).unwrap(), p);
        for bad in ["", "x", "1.x", "1.2.3"] {
            assert_eq!(
                codes(parse_cursor(bad).unwrap_err()),
                [("cursor".into(), "invalid_format".into())],
                "{bad}"
            );
        }
    }

    fn row(status: &str) -> ActionRow {
        ActionRow {
            refund_id: new_id(),
            created_at: time::macros::datetime!(2027-03-01 01:00 UTC),
            refund_case: "rf_01".into(),
            amount_idr: 110_000,
            patient_order_id: new_id(),
            status: status.into(),
            status_changed_at: time::macros::datetime!(2027-03-03 01:00 UTC),
            reason_code: Some("pb_19_elapsed".into()),
            gateway_provider: "doku_simulation".into(),
            gateway_order_ref: "PP-270301-ABCDEF".into(),
            gateway_transaction_ref: None,
            payment_method_code: "QRIS".into(),
            dispatched: false,
            obligation_id: None,
            obligation_amount_idr: None,
            obligation_status: None,
        }
    }

    fn order_ref(id: Uuid) -> FinanceOrderRef {
        FinanceOrderRef {
            order_id: id,
            order_number: "RS-270301-ABCDEF".into(),
            order_kind: "clinic_registration".into(),
            status: "cancelled_by_patient".into(),
            partner_name: "Klinik Sintetis".into(),
        }
    }

    // trace: TD-1942 (aksi sah per baris: proses ulang hanya Gagal, transfer manual hanya Perlu dicek yang belum
    // dikirim; data tidak konsisten = 500)
    #[test]
    fn allowed_actions_follow_status_and_dispatch_and_bad_rows_fail_closed() {
        let failed = row("failed");
        let review = row("needs_review");
        let mut sent = row("needs_review");
        sent.dispatched = true;
        let orders: Vec<_> = [&failed, &review, &sent]
            .iter()
            .map(|r| order_ref(r.patient_order_id))
            .collect();
        let items = assemble_actions(vec![failed, review, sent], &orders).unwrap();
        assert_eq!(
            items
                .iter()
                .map(|i| (i.requeue_allowed(), i.manual_transfer_allowed()))
                .collect::<Vec<_>>(),
            [(true, false), (false, true), (false, false)]
        );
        let r = row("processing");
        let o = [order_ref(r.patient_order_id)];
        assert!(matches!(
            assemble_actions(vec![r], &o),
            Err(E::Internal("refund_status"))
        ));
        assert!(matches!(
            assemble_actions(vec![row("failed")], &[]),
            Err(E::Internal("order_missing"))
        ));
        let mut half = row("failed");
        half.obligation_id = Some(new_id());
        let o = [order_ref(half.patient_order_id)];
        assert!(matches!(
            assemble_actions(vec![half], &o),
            Err(E::Internal("obligation_state"))
        ));
    }

    // trace: US-808 AC5 (Terbuka → Selesai saja; DB fn_partner_obligation_status_chain)
    #[test]
    fn obligation_transitions_follow_the_table() {
        use ObligationStatus::{Open, Settled};
        assert!(ObligationRules.allows(None, Open));
        assert!(ObligationRules.allows(Some(Open), Settled));
        for (from, to) in [
            (None, Settled),
            (Some(Open), Open),
            (Some(Settled), Open),
            (Some(Settled), Settled),
        ] {
            assert!(!ObligationRules.allows(from, to), "{from:?} -> {to:?}");
        }
    }
}
