//! Use case klaim refund sisi Back Office (US-807 bagian 2: AC3 setuju, AC4 tolak, AC5 eskalasi; AB-33, AB-34, AB-36;
//! T1 klaim dan refund ADR-015, enkripsi ADR-013, audit ADR-009).
//!
//! - Antrean ([`list_claims`]) dan detail ([`claim_detail`]) untuk Layanan Pelanggan dan Super Admin. Detail membuka
//!   alasan klaim (data pribadi spesifik): E-05 berhasil di-commit ke outbox SEBELUM alasan didekripsi (pola
//!   KEPUTUSAN-580); gagal mencatat = tanpa data.
//! - Keputusan ([`decide`]): satu transaksi teraudit dengan proyeksi klaim dikunci `FOR UPDATE`. Wewenang: sebelum
//!   eskalasi Layanan Pelanggan, sesudahnya hanya Super Admin (`3242`; [`may_decide`]). Klaim yang sudah
//!   diputuskan = `3204` tanpa efek.
//!   - Setuju (AC3): proyeksi status pesanan dikunci `FOR SHARE` (transisi pesanan yang membuat refund otomatis
//!     menunggu), lalu refund lain atas pesanan diperiksa ULANG di bawah kunci itu (TD-2853): ada = `3241` tanpa efek,
//!     bukan 500 dari UQ `uqp_refund_patient_order_id` (UQ tetap jaring pengaman, dipetakan ke kode yang sama). Refund
//!     RF-07 penyebab platform (seluruh pembayaran; kewajiban rekanan = bagiannya, AB-34) lahir di transaksi yang sama
//!     dengan `refund.claim_id`, dan pasien diberi tahu "refund dibuat".
//!   - Tolak (AC4): kode alasan aktif konteks `claim_rejection` dan keterangan wajib; keterangan dienkripsi DEK wadah
//!     klaim (panggilan Transit di luar transaksi, KEPUTUSAN-125) dan dibaca pasien di detail klaim; pasien diberi tahu
//!     lewat notifikasi `refund_claim_rejected` (tanpa alasan di email).
//! - Eskalasi ([`escalate_overdue_claims`], dipanggil pekerja refund tiap putaran): klaim Diajukan yang melewati batas
//!   keputusan PB-05 ditandai (`claim_escalation`) dan E-08 dicatat; tidak pernah disetujui atau ditolak otomatis (AC5).
//!   Email pemberitahuan ke semua Super Admin aktif diantre di transaksi yang sama (kanal email admin US-1003, TD-2894);
//!   gagal mengantre = eskalasi batal dan dicoba putaran berikutnya.
//! - Retensi (TD-2893, ADR-013 §3 dan §5, PT-24): keputusan (status akhir klaim) menulis acuan retensi sekali-isi
//!   kategori [`RETENTION_CLAIM`] untuk DEK wadah klaim di transaksi keputusan (acuan = waktu keputusan, pola acuan
//!   konsultasi ADR-038 butir 5). Lama retensi `[TIDAK DIKETAHUI]` (PT-24): kebijakan retensi kosong = tidak ada yang
//!   dimusnahkan; pemusnahan (DEK, lalu foto bukti berwadah klaim) hanya oleh pekerja privasi umum (EN-23, US-1606).
//!
//! Tidak pernah mencatat alasan klaim, keterangan penolakan, nomor pesanan, atau ID subjek di application log.

use super::claim::{
    Ctx, REFUND_CLAIM_OBJECT, audit_code, audit_value, audited_error, crypto_error, open_key,
    ordering_error, transition_error,
};
use super::claim_domain::{
    Actor, ClaimCase, ClaimRules, ClaimStatus, Decision, is_escalated, may_decide,
    normalize_rejection_note,
};
use super::claim_repo::{self as repo, ClaimStatusStore, DecisionRow, EventDetails};
use super::error::ClaimError;
use super::refund::{self, ClaimRefund, RefundError};
use super::refund_domain::{PlatformCauseFacts, plan_platform_cause};
use crate::modules::identity::api as identity;
use crate::modules::notification::api::{
    AdminNotificationEvent, NotificationEvent, enqueue_admin, notify_patient,
};
use crate::modules::ordering::api as ordering;
use crate::modules::platform::api as platform;
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, EventCode, FieldChange,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value, in_audited_tx,
};
use authz::{AdminSubRole, Principal};
use crypto::{EncryptionContext, insert_retention_anchor};
use envelope::{FieldError, Meta};
use foundation::{Clock, CorrelationId, FixedClock, Uuid, new_id};
use sqlx::PgPool;
use std::convert::Infallible;
use std::fmt;
use time::OffsetDateTime;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
/// Konteks A6.7 `reason_code` untuk penolakan klaim (CHECK `ck_reason_code_context`).
const REJECTION_CONTEXT: &str = "claim_rejection";
/// Kategori retensi wadah `claim` (DD §0.7 baris claim, A6.6 `data_category`); lama retensinya `[TIDAK DIKETAHUI]`
/// (PT-24, TD-2893).
pub(super) const RETENTION_CLAIM: &str = "claim";

/// Objek E-05 membuka detail klaim (alasan klaim = data pribadi spesifik). Hanya akses yang dicatat.
static REFUND_CLAIM_ACCESS: ObjectPolicy = ObjectPolicy::non_clinical("refund_claim", &[]);

fn audit_actor(principal: &Principal) -> Result<AuditActor, ClaimError> {
    let roles = principal
        .sub_roles()
        .iter()
        .map(|r| audit_code(r.as_str()))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(AuditActor::account(
        principal.account_id(),
        audit_code(principal.account_type().as_str())?,
        roles,
    ))
}

fn backoffice_context(principal: &Principal) -> Result<AuditContext, ClaimError> {
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!("client_ip_missing");
        ClaimError::Internal("client_ip_missing")
    })?;
    Ok(AuditContext::new(
        principal.correlation_id(),
        Source::component(SourceComponent::Backoffice).ip(ip),
    ))
}

/// Status klaim dari kode tersimpan.
fn status_of(row: &DecisionRow) -> Result<ClaimStatus, ClaimError> {
    ClaimStatus::parse(&row.status).ok_or(ClaimError::Internal("corrupt_row"))
}

/// Filter antrean Back Office.
#[derive(Debug, Clone, Copy)]
pub(super) struct QueueFilter {
    /// Status klaim (bawaan Diajukan).
    pub(super) status: ClaimStatus,
    /// `Some(true)` hanya tereskalasi, `Some(false)` hanya belum; `None` semua.
    pub(super) escalated: Option<bool>,
}

/// Satu klaim di antrean Back Office (tanpa alasan klaim).
#[derive(Debug, Clone)]
pub(super) struct QueueItem {
    pub(super) id: Uuid,
    pub(super) order: ordering::FinanceOrderRef,
    pub(super) claim_case: ClaimCase,
    pub(super) status: ClaimStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) status_since: OffsetDateTime,
    pub(super) decision_due_at: OffsetDateTime,
    /// Tereskalasi pada jam server (AB-33): ditandai job atau batas keputusan sudah lewat.
    pub(super) escalated: bool,
    /// Waktu job eskalasi menandai klaim, bila sudah.
    pub(super) escalated_at: Option<OffsetDateTime>,
}

fn page_size(limit: Option<i64>) -> Result<i64, ClaimError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(ClaimError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

fn queue_item(
    row: &DecisionRow,
    order: ordering::FinanceOrderRef,
    now: OffsetDateTime,
) -> Result<QueueItem, ClaimError> {
    let status = status_of(row)?;
    Ok(QueueItem {
        id: row.id,
        order,
        claim_case: ClaimCase::parse(&row.claim_case).ok_or(ClaimError::Internal("corrupt_row"))?,
        status,
        created_at: row.created_at,
        status_since: row.status_since,
        decision_due_at: row.decision_due_at,
        escalated: status == ClaimStatus::Submitted
            && is_escalated(now, row.decision_due_at, row.escalated_at.is_some()),
        escalated_at: row.escalated_at,
    })
}

async fn order_refs(
    ctx: &Ctx<'_>,
    rows: &[DecisionRow],
) -> Result<Vec<ordering::FinanceOrderRef>, ClaimError> {
    let ids: Vec<Uuid> = rows.iter().map(|r| r.patient_order_id).collect();
    ordering::finance_order_refs(ctx.pool, &ids)
        .await
        .map_err(ordering_error)
}

/// Antrean klaim Back Office (US-807 AC3-AC5): batas keputusan terdekat lebih dulu.
pub(super) async fn list_claims(
    ctx: &Ctx<'_>,
    filter: QueueFilter,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<QueueItem>, Meta), ClaimError> {
    let now = ctx.clock.now();
    let limit = page_size(limit)?;
    let mut rows = repo::admin_claims(
        ctx.pool,
        filter.status.as_str(),
        filter.escalated,
        now,
        cursor,
        limit.saturating_add(1),
    )
    .await?;
    let keep = usize::try_from(limit).map_err(|_| ClaimError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let refs = order_refs(ctx, &rows).await?;
    let mut items = Vec::with_capacity(rows.len());
    for r in &rows {
        let order = refs
            .iter()
            .find(|o| o.order_id == r.patient_order_id)
            .cloned()
            .ok_or(ClaimError::Internal("claim_order_missing"))?;
        items.push(queue_item(r, order, now)?);
    }
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Keputusan yang sudah tersimpan.
#[derive(Clone)]
pub(super) struct DecisionView {
    /// Admin pemutus.
    pub(super) decided_by: Option<Uuid>,
    pub(super) decided_at: OffsetDateTime,
    /// Kode alasan penolakan (hanya Ditolak).
    pub(super) reason_code: Option<String>,
    /// Keterangan penolakan; `None` selain Ditolak atau bila DEK sudah dimusnahkan.
    pub(super) note: Option<String>,
}

impl fmt::Debug for DecisionView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecisionView")
            .field("decided_by", &self.decided_by)
            .field("decided_at", &self.decided_at)
            .field("reason_code", &self.reason_code)
            .finish_non_exhaustive()
    }
}

/// Pratinjau refund bila klaim disetujui (wireframe C03: nominal tampil sebelum disimpan). Dihitung dari harga terkunci.
#[derive(Debug, Clone, Copy)]
pub(super) struct RefundPreview {
    /// Nominal ke pasien (seluruh pembayaran).
    pub(super) amount_idr: i64,
    /// Kelompok penanggung (AB-34).
    pub(super) liability_group: &'static str,
    /// Kewajiban rekanan yang akan dicatat.
    pub(super) partner_obligation_idr: i64,
}

/// Detail klaim untuk Back Office. `Debug` manual: alasan (PII) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct ClaimDetail {
    pub(super) item: QueueItem,
    /// Alasan klaim pasien; `None` bila DEK sudah dimusnahkan sesuai retensi.
    pub(super) description: Option<String>,
    /// Pratinjau refund (hanya klaim Diajukan yang pesanannya belum punya refund lain).
    pub(super) refund_preview: Option<RefundPreview>,
    /// Pesanan sudah punya refund lain (klaim tidak dapat disetujui, `3241`).
    pub(super) order_refunded: bool,
    /// Keputusan, bila sudah.
    pub(super) decision: Option<DecisionView>,
    /// Foto bukti klaim (TD-2892); URL unduh diminta per foto dan dicatat E-05.
    pub(super) evidence: Vec<super::claim_evidence::EvidenceRef>,
}

impl fmt::Debug for ClaimDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimDetail")
            .field("item", &self.item)
            .field("refund_preview", &self.refund_preview)
            .field("order_refunded", &self.order_refunded)
            .field("decision", &self.decision)
            .finish_non_exhaustive()
    }
}

/// E-05 berhasil "staf membuka detail klaim" di-commit sebelum alasan didekripsi (KEPUTUSAN-580): gagal = tanpa data.
async fn audit_open(
    ctx: &Ctx<'_>,
    principal: &Principal,
    row: &DecisionRow,
) -> Result<(), ClaimError> {
    let subject = ordering::order_care_recipient_for_denial(ctx.pool, row.patient_order_id)
        .await
        .map_err(ordering_error)?
        .ok_or(ClaimError::Internal("audit_subject_missing"))?;
    let event = AuditEvent::new(
        EventCode::E05,
        audit_code("refund_claim_opened")?,
        audit_actor(principal)?,
        ObjectRef::with_uuid(&REFUND_CLAIM_ACCESS, row.id),
    )
    .subject(Subject::care_recipient(subject))
    .outcome(Outcome::success())
    .context(&backoffice_context(principal)?);
    in_audited_tx(ctx.pool, ctx.clock, move |_conn| {
        Box::pin(async move { Ok::<_, Infallible>(((), vec![event])) })
    })
    .await
    .map_err(|e| match e {
        AuditedTxError::Work(never) => match never {},
        AuditedTxError::Audit(_) => ClaimError::Internal("audit"),
        AuditedTxError::Database { .. } => ClaimError::Unavailable,
    })
}

/// Pratinjau refund RF-07 dan tanda "sudah punya refund lain" pesanan klaim (tanpa kunci; keputusan memeriksa ulang).
async fn refund_outlook(
    ctx: &Ctx<'_>,
    order_id: Uuid,
) -> Result<(Option<RefundPreview>, bool), ClaimError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| super::claim::repo_error(repo::map_db(e)))?;
    if repo::order_refunded(&mut conn, order_id).await? {
        return Ok((None, true));
    }
    let plan = platform_plan(&mut conn, order_id).await?;
    Ok((
        Some(RefundPreview {
            amount_idr: plan.1.amount_idr,
            liability_group: super::refund_domain::RefundCase::PlatformFailureClaim
                .liability_group(),
            partner_obligation_idr: plan.1.partner_obligation_idr,
        }),
        false,
    ))
}

/// Dana pesanan dan rencana refund penyebab platform dari harga terkunci yang dibayar (AB-34). Dana yang ditangkap wajib
/// sama dengan total harga terkunci; selain itu galat data (gagal-tertutup).
async fn platform_plan(
    conn: &mut sqlx::PgConnection,
    order_id: Uuid,
) -> Result<(refund::CapturedFunds, super::refund_domain::RefundPlan), ClaimError> {
    let funds = refund::captured_funds_in_tx(&mut *conn, order_id)
        .await
        .map_err(|e| match e {
            RefundError::Database => ClaimError::Unavailable,
            _ => ClaimError::Internal("captured_funds"),
        })?
        .ok_or(ClaimError::Internal("claim_without_capture"))?;
    let share =
        ordering::locked_partner_share_in_tx(&mut *conn, order_id, funds.order_price_lock_id)
            .await
            .map_err(ordering_error)?
            .ok_or(ClaimError::Internal("capture_without_price_lock"))?;
    if share.total_idr != funds.amount_idr {
        return Err(ClaimError::Internal("captured_total_mismatch"));
    }
    let plan = plan_platform_cause(PlatformCauseFacts {
        service_partner_total_idr: share.service_partner_total_idr,
        expected_mdr_idr: share.expected_mdr_idr,
        expected_partner_share_idr: share.expected_partner_share_idr,
        total_idr: share.total_idr,
    })
    .map_err(|_| ClaimError::Internal("price_lock_inconsistent"))?
    .ok_or(ClaimError::Internal("nothing_to_refund"))?;
    Ok((funds, plan))
}

fn open_text(
    key: &crypto::DataKey,
    context: EncryptionContext,
    claim_id: Uuid,
    enc: &[u8],
) -> Result<String, ClaimError> {
    let plain = key.open(context, claim_id, enc).map_err(crypto_error)?;
    String::from_utf8(plain.expose().to_vec()).map_err(|_| ClaimError::Internal("text_utf8"))
}

/// Keputusan tersimpan klaim `row` beserta keterangan penolakan terdekripsi (`key` = DEK wadah klaim bila masih ada).
pub(super) async fn decision_view(
    pool: &PgPool,
    claim_id: Uuid,
    key: Option<&crypto::DataKey>,
) -> Result<Option<DecisionView>, ClaimError> {
    let Some(event) = repo::decision_event(pool, claim_id).await? else {
        return Ok(None);
    };
    let rejection = repo::rejection(pool, claim_id).await?;
    let (reason_code, note) = match (rejection, key) {
        (None, _) => (None, None),
        (Some(r), None) => (r.reason_code, None),
        (Some(r), Some(k)) => {
            let note = r
                .note_enc
                .as_deref()
                .map(|enc| open_text(k, EncryptionContext::CLAIM_STATUS_EVENT_NOTE, claim_id, enc))
                .transpose()?;
            (r.reason_code, note)
        }
    };
    Ok(Some(DecisionView {
        decided_by: event.actor_account_id,
        decided_at: event.created_at,
        reason_code,
        note,
    }))
}

/// Detail klaim untuk Back Office beserta alasan pasien (E-05 dicatat lebih dulu).
pub(super) async fn claim_detail(
    ctx: &Ctx<'_>,
    principal: &Principal,
    claim_id: Uuid,
) -> Result<ClaimDetail, ClaimError> {
    let now = ctx.clock.now();
    let row = repo::claim_for_decision(ctx.pool, claim_id)
        .await?
        .ok_or(ClaimError::NotFound)?;
    let order = order_refs(ctx, std::slice::from_ref(&row))
        .await?
        .into_iter()
        .next()
        .ok_or(ClaimError::Internal("claim_order_missing"))?;
    let item = queue_item(&row, order, now)?;
    let (refund_preview, order_refunded) = if item.status == ClaimStatus::Submitted {
        refund_outlook(ctx, row.patient_order_id).await?
    } else {
        (None, false)
    };
    audit_open(ctx, principal, &row).await?;
    let key = open_key(ctx, claim_id, row.data_key_id).await?;
    let description = match &key {
        None => None,
        Some(k) => {
            let enc = repo::description(ctx.pool, claim_id).await?;
            Some(open_text(
                k,
                EncryptionContext::CLAIM_DESCRIPTION,
                claim_id,
                &enc,
            )?)
        }
    };
    let decision = decision_view(ctx.pool, claim_id, key.as_ref()).await?;
    let evidence = super::claim_evidence::evidence_of(ctx, claim_id).await?;
    Ok(ClaimDetail {
        item,
        description,
        refund_preview,
        order_refunded,
        decision,
        evidence,
    })
}

/// Masukan keputusan. `Debug` manual: keterangan (PII) tidak pernah tercetak.
pub(super) struct DecideInput<'a> {
    pub(super) decision: Decision,
    pub(super) reason_code: Option<&'a str>,
    pub(super) note: Option<&'a str>,
}

impl fmt::Debug for DecideInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DecideInput")
            .field("decision", &self.decision)
            .field("reason_code", &self.reason_code)
            .finish_non_exhaustive()
    }
}

/// Hasil keputusan.
#[derive(Debug, Clone, Copy)]
pub(super) struct DecisionOutcome {
    pub(super) claim_id: Uuid,
    pub(super) status: ClaimStatus,
    /// Refund yang dibuat (hanya Disetujui).
    pub(super) refund_id: Option<Uuid>,
    /// Nominal refund (hanya Disetujui).
    pub(super) refund_amount_idr: Option<i64>,
}

/// Penolakan yang sudah disiapkan di luar transaksi: kode alasan dan keterangan terenkripsi.
struct PreparedRejection {
    reason_code: String,
    note_enc: Vec<u8>,
    data_key_id: Uuid,
}

fn reason_code_error() -> ClaimError {
    ClaimError::Validation(vec![FieldError::new(
        "reason_code",
        "invalid_value",
        "Kode alasan penolakan tidak dikenal",
    )])
}

/// Validasi isian dan enkripsi keterangan penolakan sebelum transaksi (panggilan Transit di luar transaksi).
async fn prepare_rejection(
    ctx: &Ctx<'_>,
    row: &DecisionRow,
    input: &DecideInput<'_>,
) -> Result<Option<PreparedRejection>, ClaimError> {
    match input.decision {
        Decision::Approve => {
            if input.reason_code.is_some() || input.note.is_some() {
                return Err(ClaimError::Validation(vec![FieldError::new(
                    "$",
                    "not_allowed",
                    "Kode alasan dan keterangan hanya untuk penolakan",
                )]));
            }
            Ok(None)
        }
        Decision::Reject => {
            let mut errors = Vec::new();
            let code = match input.reason_code.map(str::trim) {
                Some(c) if !c.is_empty() => Some(c.to_string()),
                _ => {
                    errors.push(FieldError::new(
                        "reason_code",
                        "required",
                        "Kode alasan penolakan wajib diisi",
                    ));
                    None
                }
            };
            let note = match normalize_rejection_note(input.note.unwrap_or_default()) {
                Ok(n) => Some(n),
                Err(e) => {
                    errors.push(e);
                    None
                }
            };
            let (Some(code), Some(note)) = (code, note) else {
                return Err(ClaimError::Validation(errors));
            };
            let key = open_key(ctx, row.id, row.data_key_id)
                .await?
                .ok_or(ClaimError::Internal("claim_key_shredded"))?;
            let note_enc = key
                .seal(
                    EncryptionContext::CLAIM_STATUS_EVENT_NOTE,
                    row.id,
                    note.as_bytes(),
                )
                .map_err(crypto_error)?;
            let data_key_id = key.id();
            drop((key, note));
            Ok(Some(PreparedRejection {
                reason_code: code,
                note_enc,
                data_key_id,
            }))
        }
    }
}

/// US-807 AC3/AC4: Layanan Pelanggan (atau Super Admin untuk klaim tereskalasi) menyetujui atau menolak klaim.
pub(super) async fn decide(
    ctx: &Ctx<'_>,
    principal: &Principal,
    claim_id: Uuid,
    input: DecideInput<'_>,
) -> Result<DecisionOutcome, ClaimError> {
    let now = ctx.clock.now();
    let row = repo::claim_for_decision(ctx.pool, claim_id)
        .await?
        .ok_or(ClaimError::NotFound)?;
    // Pemeriksaan murah sebelum Transit: sudah diputuskan. Diperiksa ulang di bawah kunci.
    if status_of(&row)? != ClaimStatus::Submitted {
        return Err(ClaimError::AlreadyDecided);
    }
    let rejection = prepare_rejection(ctx, &row, &input).await?;
    let audit_ctx = backoffice_context(principal)?;
    let actor = audit_actor(principal)?;
    let account_id = principal.account_id();
    let correlation_id = principal.correlation_id();
    let customer_service = principal.has_sub_role(AdminSubRole::CustomerService);
    let super_admin = principal.has_sub_role(AdminSubRole::SuperAdmin);
    let decision = input.decision;
    in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            let locked = repo::lock_claim_for_decision(&mut *conn, claim_id)
                .await?
                .ok_or(ClaimError::NotFound)?;
            if status_of(&locked)? != ClaimStatus::Submitted {
                return Err(ClaimError::AlreadyDecided);
            }
            let escalated =
                is_escalated(now, locked.decision_due_at, locked.escalated_at.is_some());
            if !may_decide(escalated, customer_service, super_admin) {
                return Err(ClaimError::DeciderNotPermitted);
            }
            let subject = ordering::lock_claim_target_in_tx(
                &mut *conn,
                locked.patient_id,
                locked.patient_order_id,
            )
            .await
            .map_err(ordering_error)?
            .ok_or(ClaimError::Internal("claim_order_missing"))?;
            let (reason_code, note) = match &rejection {
                Some(r) => {
                    let active = platform::active_reason_codes(&mut *conn, REJECTION_CONTEXT)
                        .await
                        .map_err(|_| ClaimError::Unavailable)?;
                    if !active.iter().any(|c| c.code == r.reason_code) {
                        return Err(reason_code_error());
                    }
                    (
                        Some(r.reason_code.clone()),
                        Some((r.note_enc.clone(), r.data_key_id)),
                    )
                }
                None => (None, None),
            };
            // TD-2853: refund lain atas pesanan diperiksa ulang di bawah kunci proyeksi pesanan (transisi pesanan yang
            // membuat refund otomatis menunggu transaksi ini).
            let approve = if decision == Decision::Approve {
                if repo::order_refunded(&mut *conn, locked.patient_order_id).await? {
                    return Err(ClaimError::OrderRefunded);
                }
                Some(platform_plan(&mut *conn, locked.patient_order_id).await?)
            } else {
                None
            };
            let mut store = ClaimStatusStore {
                conn: &mut *conn,
                claim_id,
                details: EventDetails {
                    event_id: new_id(),
                    actor: Actor::Admin,
                    actor_account_id: account_id,
                    correlation_id,
                    at: now,
                    reason_code: reason_code.clone(),
                    note,
                },
            };
            let step = match status_flow::transition(
                &mut store,
                &ClaimRules::new(Actor::Admin),
                decision.status(),
            )
            .await
            {
                Ok(step) => step,
                Err(status_flow::TransitionError::NotAllowed { .. }) => {
                    return Err(ClaimError::AlreadyDecided);
                }
                Err(e) => return Err(transition_error(e)),
            };
            // TD-2893: status akhir klaim = acuan retensi wadah `claim` (sekali-isi; pemusnahan menunggu PT-24).
            insert_retention_anchor(
                &mut *conn,
                locked.data_key_id,
                RETENTION_CLAIM,
                now,
                Some(account_id),
            )
            .await
            .map_err(crypto_error)?;
            let mut event = AuditEvent::new(
                EventCode::E08,
                audit_code(match decision {
                    Decision::Approve => "refund_claim_approved",
                    Decision::Reject => "refund_claim_rejected",
                })?,
                actor.clone(),
                ObjectRef::with_uuid(&REFUND_CLAIM_OBJECT, claim_id).version(step.version),
            )
            .tenant(subject.partner_id)
            .change(FieldChange::new(
                "status",
                Some(audit_value(ClaimStatus::Submitted.as_str())?),
                Some(audit_value(decision.status().as_str())?),
            ))
            .change(FieldChange::new(
                "escalated",
                None,
                Some(Value::Bool(escalated)),
            ))
            .outcome(Outcome::success())
            .context(&audit_ctx);
            if let Some(cr) = subject.care_recipient_id {
                event = event.subject(Subject::care_recipient(cr));
            }
            let mut events = Vec::new();
            let mut refund_out = None;
            if let Some((funds, plan)) = approve {
                let created = refund::create_claim_refund_in_tx(
                    &mut *conn,
                    ClaimRefund {
                        claim_id,
                        order_id: locked.patient_order_id,
                        partner_id: subject.partner_id,
                        funds,
                        plan,
                        decided_by: account_id,
                        audit_actor: actor.clone(),
                    },
                    correlation_id,
                    &audit_ctx,
                    now,
                )
                .await
                .map_err(|e| match e {
                    // Jaring pengaman UQ (TD-2853): jawaban sama dengan pemeriksaan di bawah kunci, transaksi dibatalkan.
                    RefundError::AlreadyRefunded => ClaimError::OrderRefunded,
                    RefundError::Database => ClaimError::Unavailable,
                    RefundError::NoCapturedFunds => ClaimError::Internal("claim_without_capture"),
                    RefundError::Internal(what) => ClaimError::Internal(what),
                })?;
                event = event.change(FieldChange::new(
                    "refund_id",
                    None,
                    Some(Value::Uuid(created.refund_id)),
                ));
                refund_out = Some((created.refund_id, created.amount_idr));
                events.push(event);
                events.extend(created.events);
            } else {
                event = event.change(FieldChange::new(
                    "reason_code",
                    None,
                    reason_code.as_deref().map(audit_value).transpose()?,
                ));
                let delivered =
                    notify_rejected(&mut *conn, locked.patient_order_id, claim_id, now).await?;
                event = event.change(FieldChange::new(
                    "notification",
                    None,
                    Some(audit_value(if delivered {
                        "sent"
                    } else {
                        "no_recipient"
                    })?),
                ));
                events.push(event);
            }
            Ok((refund_out, events))
        })
    })
    .await
    .map_err(audited_error)
    .map(|refund_out| DecisionOutcome {
        claim_id,
        status: decision.status(),
        refund_id: refund_out.map(|(id, _)| id),
        refund_amount_idr: refund_out.map(|(_, amount)| amount),
    })
}

/// Pasien pemilik pesanan diberi tahu klaimnya ditolak (US-807 AC4), di transaksi keputusan: gagal menulis = keputusan
/// batal utuh (admin dapat mengulang). `false` = pemilik tanpa akun (dihapus/dianonimkan).
async fn notify_rejected(
    conn: &mut sqlx::PgConnection,
    order_id: Uuid,
    claim_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, ClaimError> {
    let Some(account_id) = ordering::order_owner_account_in_tx(&mut *conn, order_id)
        .await
        .map_err(ordering_error)?
    else {
        return Ok(false);
    };
    notify_patient(
        conn,
        NotificationEvent::RefundClaimRejected,
        account_id,
        claim_id,
        &FixedClock::new(now),
    )
    .await
    .map_err(|_| ClaimError::Unavailable)?;
    Ok(true)
}

/// US-807 AC5, AB-33: menandai tereskalasi klaim Diajukan yang melewati batas keputusan PB-05 (paling banyak `batch`),
/// masing-masing di transaksi teraudit sendiri dengan proyeksi klaim dikunci. Klaim tidak disetujui atau ditolak. Hasil =
/// jumlah klaim yang baru ditandai; kegagalan satu klaim hanya dicatat di log.
pub(super) async fn escalate_overdue_claims(
    pool: &PgPool,
    clock: &dyn Clock,
    batch: i64,
) -> Result<usize, ClaimError> {
    let now = clock.now();
    let mut escalated = 0;
    for claim_id in repo::overdue_unescalated(pool, now, batch).await? {
        match escalate_one(pool, clock, claim_id, now).await {
            Ok(true) => escalated += 1,
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(claim_id = %claim_id, error = %e, "refund_claim_escalation_failed")
            }
        }
    }
    Ok(escalated)
}

async fn escalate_one(
    pool: &PgPool,
    clock: &dyn Clock,
    claim_id: Uuid,
    now: OffsetDateTime,
) -> Result<bool, ClaimError> {
    let correlation_id = CorrelationId::new();
    let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
    in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let Some(locked) = repo::lock_claim_for_decision(&mut *conn, claim_id).await? else {
                return Ok((false, Vec::new()));
            };
            // Sudah diputuskan, sudah ditandai, atau belum lewat batas (jam bergeser) = lewati tanpa efek.
            if status_of(&locked)? != ClaimStatus::Submitted
                || locked.escalated_at.is_some()
                || now <= locked.decision_due_at
            {
                return Ok((false, Vec::new()));
            }
            if !repo::insert_escalation(&mut *conn, new_id(), claim_id, now).await? {
                return Ok((false, Vec::new()));
            }
            // TD-2894: email ke semua Super Admin aktif, di transaksi eskalasi (gagal = eskalasi batal, diulang).
            let recipients = identity::active_super_admin_accounts(&mut *conn)
                .await
                .map_err(|_| ClaimError::Unavailable)?;
            enqueue_admin(
                &mut *conn,
                AdminNotificationEvent::RefundClaimEscalated,
                &recipients,
                claim_id,
                &FixedClock::new(now),
            )
            .await
            .map_err(|_| {
                tracing::error!("refund_claim_escalation_notice_enqueue_failed");
                ClaimError::Unavailable
            })?;
            let event = AuditEvent::new(
                EventCode::E08,
                audit_code("refund_claim_escalated")?,
                AuditActor::system(),
                ObjectRef::with_uuid(&REFUND_CLAIM_OBJECT, claim_id).version(locked.version),
            )
            .change(FieldChange::new(
                "escalated",
                Some(Value::Bool(false)),
                Some(Value::Bool(true)),
            ))
            .change(FieldChange::new(
                "notification",
                None,
                Some(audit_value(if recipients.is_empty() {
                    "no_recipient"
                } else {
                    "queued"
                })?),
            ))
            .outcome(Outcome::success())
            .context(&context);
            Ok((true, vec![event]))
        })
    })
    .await
    .map_err(audited_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn access_policy_is_valid() {
        assert!(REFUND_CLAIM_ACCESS.validate().is_ok());
        assert!(REFUND_CLAIM_OBJECT.validate().is_ok());
    }

    // trace: coding-standards §5.1 (batas halaman)
    #[test]
    fn queue_page_size_defaults_and_bounds() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(1)).unwrap(), 1);
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }

    // trace: US-807 AC4 (kode alasan dan keterangan hanya untuk penolakan)
    #[test]
    fn decide_input_debug_hides_the_note() {
        let i = DecideInput {
            decision: Decision::Reject,
            reason_code: Some("other"),
            note: Some("RAHASIA-PASIEN"),
        };
        assert!(!format!("{i:?}").contains("RAHASIA"));
        assert_eq!(super::super::claim_domain::MAX_REJECTION_NOTE_CHARS, 2000);
    }
}
