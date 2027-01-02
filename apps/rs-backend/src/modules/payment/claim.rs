//! Use case klaim refund sisi pasien (US-807 bagian 1; DD A14.6-A14.8; T1 klaim dan refund ADR-015, enkripsi ADR-013).
//!
//! - Penanda kelayakan ([`eligibility`]): aplikasi menampilkan tombol klaim hanya bila pesanan milik pemanggil masih dalam
//!   batas pengajuan (US-807 AC1 "di luar batas pengajuan, tombol klaim tidak tersedia").
//! - Pengajuan ([`submit`]): kasus RF-07 untuk pendaftaran klinik/lab yang sudah dibayar, tanpa refund lain, berstatus
//!   Terkonfirmasi (sesudah jadwal mulai)/Check-in/Selesai/Pasien tidak hadir, sampai PB-15 setelah jadwal berakhir.
//!   Alasan dienkripsi DEK wadah `claim` (AAD = ID klaim); panggilan Transit sebelum transaksi (KEPUTUSAN-125). Klaim,
//!   riwayat versi 1 "Diajukan", proyeksi, dan E-08 ditulis di satu `audit::in_audited_tx` (ADR-009 butir 2) dengan
//!   proyeksi status pesanan dikunci `FOR SHARE` dan syarat diperiksa ulang di dalamnya. Satu klaim per pesanan (UQ,
//!   KEPUTUSAN-50): pengajuan kedua atau bersamaan = `3238` tanpa efek (US-807 AC2, KU-05).
//! - Batas keputusan PB-05 dihitung sekali saat pengajuan (nilai PB-05 yang berlaku + kalender hari kerja, KEPUTUSAN-58)
//!   lalu disimpan di `claim.decision_due_at` (KEPUTUSAN-3972); PB-05 atau kalender belum tersedia = `9003` tanpa
//!   efek (DEK belum dibuat).
//! - Daftar dan detail ([`list_own`], [`own_claim`]): hanya klaim milik pemanggil, dengan batas keputusan tersimpan;
//!   sesudah diputuskan (bagian 2, `claim_decision`) detail memuat waktu keputusan serta kode, label, dan keterangan
//!   penolakan (US-807 AC4).
//! - Pesanan atau klaim milik pasien lain = `404` identik dengan tidak ada; penolakannya dicatat E-05 hasil gagal lewat
//!   antrean penolakan `authz` (KU-03).
//!
//! Tidak pernah mencatat alasan klaim, nomor pesanan, atau ID subjek di application log.

use super::claim_domain::{
    self as domain, Actor, ClaimCase, ClaimRules, ClaimStatus, Unavailable, WORKDAY_LOOKAHEAD_DAYS,
    decision_due_at, normalize_description, rf07_deadline,
};
use super::claim_evidence::{self as evidence, EvidenceRef, MAX_EVIDENCE_PER_CLAIM};
use super::claim_repo::{
    self as repo, ClaimHeader, ClaimStatusStore, EventDetails, NewClaim, RepoError,
};
use super::error::ClaimError;
use crate::modules::ordering::api::{self as ordering, ClaimTarget, OrderingError};
use crate::modules::platform::api::ValidatedUpload;
use crate::modules::platform::api::{self as platform, FileStorage, ParameterKey, ParameterUnit};
use crate::modules::profile::api::{self as profile, ProfileError};
use audit::{
    Actor as AuditActor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange,
    FieldRule, ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Subject, Value,
    in_audited_tx,
};
use authz::{AccountType, Principal, SensitiveTarget, visible_sensitive_object};
use crypto::{
    Container, ContainerType, CryptoError, DataKey, DataKeyring, EncryptionContext,
    insert_data_key, load_data_key,
};
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use status_flow::TransitionError;
use std::fmt;
use std::sync::Arc;
use time::{Duration, OffsetDateTime};

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Pola rute untuk catatan penolakan (bukan URL berisi ID).
const ROUTE_ELIGIBILITY: &str = "/patient/v1/refund-claim-eligibility/{order_id}";
const ROUTE_SUBMIT: &str = "/patient/v1/refund-claims";
const ROUTE_DETAIL: &str = "/patient/v1/refund-claims/{claim_id}";

/// Objek audit E-08 klaim refund: kasus, status, kode alasan penolakan, tanda eskalasi, dan rujukan (kode/ID), tanpa
/// alasan klaim atau keterangan penolakan (PII).
pub(super) static REFUND_CLAIM_OBJECT: ObjectPolicy = ObjectPolicy::non_clinical(
    "refund_claim",
    &[
        FieldRule::value("claim_case"),
        FieldRule::value("status"),
        FieldRule::value("patient_order_id"),
        FieldRule::value("reason_code"),
        FieldRule::value("refund_id"),
        FieldRule::value("escalated"),
        FieldRule::value("notification"),
        FieldRule::value("evidence_count"),
    ],
);

/// Ketergantungan satu pemanggilan use case.
pub(super) struct Ctx<'a> {
    pub(super) pool: &'a PgPool,
    pub(super) clock: &'a dyn Clock,
    pub(super) keyring: &'a dyn DataKeyring,
    /// Object storage foto bukti klaim (TD-2892, ADR-018).
    pub(super) files: &'a FileStorage,
}

pub(super) fn repo_error(e: RepoError) -> ClaimError {
    match e {
        RepoError::Unavailable => ClaimError::Unavailable,
        RepoError::Corrupt => ClaimError::Internal("corrupt_row"),
        RepoError::Database => ClaimError::Internal("database"),
    }
}

impl From<RepoError> for ClaimError {
    fn from(e: RepoError) -> Self {
        repo_error(e)
    }
}

pub(super) fn crypto_error(e: CryptoError) -> ClaimError {
    match e {
        CryptoError::KmsUnavailable | CryptoError::KmsTimeout | CryptoError::Store => {
            ClaimError::Unavailable
        }
        _ => ClaimError::Internal("crypto"),
    }
}

pub(super) fn ordering_error(e: OrderingError) -> ClaimError {
    match e {
        OrderingError::Database => ClaimError::Unavailable,
        _ => ClaimError::Internal("ordering"),
    }
}

pub(super) fn audited_error(e: AuditedTxError<ClaimError>) -> ClaimError {
    match e {
        AuditedTxError::Work(e) => e,
        AuditedTxError::Audit(_) => ClaimError::Internal("audit"),
        AuditedTxError::Database { .. } => ClaimError::Unavailable,
    }
}

pub(super) fn transition_error(e: TransitionError<ClaimStatus, RepoError>) -> ClaimError {
    match e {
        TransitionError::Store(e) => repo_error(e),
        // Klaim baru tidak mungkin sudah berstatus; selain galat penyimpanan semuanya kesalahan program.
        _ => ClaimError::Internal("status_transition"),
    }
}

pub(super) fn audit_code(v: &str) -> Result<Code, ClaimError> {
    Code::new(v).map_err(|_| ClaimError::Internal("audit_code"))
}

pub(super) fn audit_value(v: &str) -> Result<Value, ClaimError> {
    Value::code(v).map_err(|_| ClaimError::Internal("audit_value"))
}

/// Akun pasien beserta ID pasiennya; akun tanpa data pasien = `404`.
pub(super) async fn require_patient(ctx: &Ctx<'_>, p: &Principal) -> Result<Uuid, ClaimError> {
    if p.account_type() != AccountType::Patient {
        return Err(ClaimError::NotFound);
    }
    profile::patient_id_of_account(ctx.pool, p.account_id())
        .await
        .map_err(|e| match e {
            ProfileError::Database => ClaimError::Unavailable,
            _ => ClaimError::Internal("profile_lookup"),
        })?
        .ok_or(ClaimError::NotFound)
}

/// Pesanan yang ada tetapi milik pasien lain: penolakan dicatat E-05 hasil gagal (pesanan memuat data kesehatan, AB-70;
/// TD-1642). Pesanan yang tidak ada tidak dicatat. Jawaban tetap `404` untuk keduanya.
async fn deny_foreign_order(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    order_id: Uuid,
) -> Result<(), ClaimError> {
    let subject = ordering::order_care_recipient_for_denial(ctx.pool, order_id)
        .await
        .map_err(ordering_error)?;
    let _ = visible_sensitive_object(
        principal,
        route,
        subject,
        |_| false,
        |care_recipient_id| SensitiveTarget {
            object_type: "patient_order",
            object_id: order_id,
            subject_care_recipient_id: *care_recipient_id,
        },
    );
    Ok(())
}

/// Pesanan sasaran klaim milik pemanggil; tidak ada atau milik pasien lain = `404` (yang terakhir dicatat E-05 gagal).
async fn owned_target(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    patient_id: Uuid,
    order_id: Uuid,
) -> Result<ClaimTarget, ClaimError> {
    match ordering::claim_target_of_patient(ctx.pool, patient_id, order_id)
        .await
        .map_err(ordering_error)?
    {
        Some(t) => Ok(t),
        None => {
            deny_foreign_order(ctx, principal, route, order_id).await?;
            Err(ClaimError::NotFound)
        }
    }
}

/// PB-15 (jam) yang berlaku pada `now`; tanpa nilai berlaku atau satuan lain = `503` (gagal tertutup, bukan angka bawaan).
async fn pb_15(ctx: &Ctx<'_>, now: OffsetDateTime) -> Result<Duration, ClaimError> {
    let key = ParameterKey::new("pb_15", "").ok_or(ClaimError::Internal("pb_15_key"))?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let value = platform::business_parameter_at(&mut conn, key, now)
        .await
        .map_err(|_| ClaimError::Unavailable)?;
    match value {
        Some(v) if v.unit == ParameterUnit::Hour && v.value > 0 => Ok(Duration::hours(v.value)),
        Some(_) => {
            tracing::error!("pb_15_unit_invalid");
            Err(ClaimError::Unavailable)
        }
        None => {
            tracing::error!("pb_15_missing");
            Err(ClaimError::Unavailable)
        }
    }
}

/// Batas pengajuan RF-07 pesanan `target` pada `now` beserta pemeriksaan dana: belum dibayar atau sudah punya refund =
/// tidak tersedia. Dibaca lewat koneksi pemanggil (di transaksi pengajuan: sesudah proyeksi pesanan dikunci).
async fn rf07_window(
    conn: &mut sqlx::PgConnection,
    target: &ClaimTarget,
    pb15: Duration,
    now: OffsetDateTime,
) -> Result<Result<OffsetDateTime, Unavailable>, ClaimError> {
    let scheduled = target.scheduled_start_at.zip(target.scheduled_end_at);
    let deadline = match rf07_deadline(&target.order_kind, &target.status, scheduled, pb15, now) {
        Ok(d) => d,
        Err(u) => return Ok(Err(u)),
    };
    if !repo::order_paid(&mut *conn, target.order_id).await?
        || repo::order_refunded(&mut *conn, target.order_id).await?
    {
        return Ok(Err(Unavailable::Status));
    }
    Ok(Ok(deadline))
}

/// Penanda klaim satu pesanan untuk aplikasi (US-807 AC1).
#[derive(Debug, Clone)]
pub(super) struct Eligibility {
    pub(super) order_id: Uuid,
    /// Kasus yang dapat diajukan sekarang; `None` = tombol klaim tidak tersedia.
    pub(super) claim_case: Option<ClaimCase>,
    /// Batas akhir pengajuan (inklusif) bila tersedia.
    pub(super) submission_deadline: Option<OffsetDateTime>,
    /// Klaim yang sudah ada untuk pesanan ini (satu klaim per pesanan, KEPUTUSAN-50).
    pub(super) existing_claim_id: Option<Uuid>,
}

/// US-807 AC1: apakah pesanan milik pemanggil dapat diklaim sekarang, dan sampai kapan.
pub(super) async fn eligibility(
    ctx: &Ctx<'_>,
    principal: &Principal,
    order_id: Uuid,
) -> Result<Eligibility, ClaimError> {
    let now = ctx.clock.now();
    let patient_id = require_patient(ctx, principal).await?;
    let target = owned_target(ctx, principal, ROUTE_ELIGIBILITY, patient_id, order_id).await?;
    let existing = repo::claim_of_order(ctx.pool, patient_id, order_id).await?;
    if existing.is_some() {
        return Ok(Eligibility {
            order_id,
            claim_case: None,
            submission_deadline: None,
            existing_claim_id: existing,
        });
    }
    let pb15 = pb_15(ctx, now).await?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let window = rf07_window(&mut conn, &target, pb15, now).await?;
    Ok(Eligibility {
        order_id,
        claim_case: window.is_ok().then_some(ClaimCase::Rf07),
        submission_deadline: window.ok(),
        existing_claim_id: None,
    })
}

/// Masukan pengajuan. `Debug` manual: alasan (PII) tidak pernah tercetak.
pub(super) struct SubmitInput<'a> {
    pub(super) order_id: Uuid,
    pub(super) claim_case: ClaimCase,
    pub(super) description: &'a str,
    /// ID slot foto bukti yang sudah diunggah (TD-2892; belum diurai).
    pub(super) evidence_slots: &'a [String],
}

impl fmt::Debug for SubmitInput<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SubmitInput")
            .field("order_id", &self.order_id)
            .field("claim_case", &self.claim_case)
            .field("evidence_slots", &self.evidence_slots.len())
            .finish_non_exhaustive()
    }
}

/// Ringkasan satu klaim (pengajuan, daftar, detail). Tanpa alasan.
#[derive(Debug, Clone)]
pub(super) struct ClaimSummary {
    pub(super) id: Uuid,
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    pub(super) order_kind: String,
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) claim_case: ClaimCase,
    pub(super) status: ClaimStatus,
    pub(super) created_at: OffsetDateTime,
    pub(super) status_since: OffsetDateTime,
    /// Batas keputusan PB-05 (US-807 AC1), disimpan saat pengajuan.
    pub(super) decision_due_at: OffsetDateTime,
}

/// Klaim yang baru diajukan beserta foto buktinya.
#[derive(Debug, Clone)]
pub(super) struct SubmittedClaim {
    pub(super) summary: ClaimSummary,
    pub(super) evidence: Vec<EvidenceRef>,
}

/// US-807 AC1-AC2: pasien mengajukan klaim RF-07 dengan alasan dan foto bukti opsional (wajib minimal satu untuk kasus
/// [`ClaimCase::requires_photo`]); klaim berstatus "Diajukan" dan batas keputusan PB-05 dikembalikan. Pesanan yang sudah
/// punya klaim = `3238`; di luar syarat atau batas pengajuan = `3237`; keduanya tanpa efek (foto tervalidasi dibuang).
pub(super) async fn submit(
    ctx: &Ctx<'_>,
    principal: &Principal,
    input: SubmitInput<'_>,
) -> Result<SubmittedClaim, ClaimError> {
    let now = ctx.clock.now();
    let patient_id = require_patient(ctx, principal).await?;
    let description =
        normalize_description(input.description).map_err(|e| ClaimError::Validation(vec![e]))?;
    let slots = evidence::parse_slots(input.evidence_slots, MAX_EVIDENCE_PER_CLAIM)?;
    let target = owned_target(ctx, principal, ROUTE_SUBMIT, patient_id, input.order_id).await?;
    // Pemeriksaan murah sebelum DEK dibuat (Transit): klaim ganda lalu syarat dan batas pengajuan.
    if repo::claim_of_order(ctx.pool, patient_id, target.order_id)
        .await?
        .is_some()
    {
        return Err(ClaimError::AlreadyClaimed);
    }
    if input.claim_case != ClaimCase::Rf07 {
        return Err(ClaimError::NotAvailable);
    }
    // Foto wajib diperiksa sesudah kasus didukung (kasus yang belum didukung tetap 3237).
    if input.claim_case.requires_photo() && slots.is_empty() {
        return Err(ClaimError::Validation(vec![FieldError::new(
            evidence::SLOT_FIELD,
            "required",
            "Kasus ini wajib melampirkan minimal satu foto bukti",
        )]));
    }
    let pb15 = pb_15(ctx, now).await?;
    {
        let mut conn = ctx
            .pool
            .acquire()
            .await
            .map_err(|e| repo_error(repo::map_db(e)))?;
        if rf07_window(&mut conn, &target, pb15, now).await?.is_err() {
            return Err(ClaimError::NotAvailable);
        }
    }
    // Batas keputusan dihitung sebelum DEK dibuat: PB-05 atau kalender belum tersedia = 9003 tanpa efek.
    let decision_due_at = decision_due(ctx, now).await?;
    let ip = principal.client_ip().ok_or_else(|| {
        tracing::error!(route = ROUTE_SUBMIT, "client_ip_missing");
        ClaimError::Internal("client_ip_missing")
    })?;

    // Foto divalidasi di luar transaksi (KEPUTUSAN-125) sesudah semua pemeriksaan murah; gagal sesudahnya = dibuang.
    let photos = Arc::new(evidence::validate(ctx, principal.account_id(), &slots).await?);
    let result = submit_validated(
        ctx,
        principal,
        &input,
        SubmitPlan {
            now,
            patient_id,
            description,
            target,
            pb15,
            decision_due_at,
            ip,
            photos: Arc::clone(&photos),
        },
    )
    .await;
    if result.is_err() {
        evidence::discard_shared(ctx, photos).await;
    }
    result
}

/// Pengajuan yang sudah lolos pemeriksaan awal dan validasi foto.
struct SubmitPlan {
    now: OffsetDateTime,
    patient_id: Uuid,
    description: String,
    target: ClaimTarget,
    pb15: Duration,
    decision_due_at: OffsetDateTime,
    ip: std::net::IpAddr,
    photos: Arc<Vec<ValidatedUpload>>,
}

async fn submit_validated(
    ctx: &Ctx<'_>,
    principal: &Principal,
    input: &SubmitInput<'_>,
    plan: SubmitPlan,
) -> Result<SubmittedClaim, ClaimError> {
    let SubmitPlan {
        now,
        patient_id,
        description,
        target,
        pb15,
        decision_due_at,
        ip,
        photos,
    } = plan;
    let claim_id = new_id();
    let (key_row, key) = ctx
        .keyring
        .create_data_key(Container::new(ContainerType::Claim, claim_id))
        .await
        .map_err(crypto_error)?;
    let description_enc = key
        .seal(
            EncryptionContext::CLAIM_DESCRIPTION,
            claim_id,
            description.as_bytes(),
        )
        .map_err(crypto_error)?;
    let data_key_id = key.id();
    drop((key, description));

    let account_id = principal.account_id();
    let order_id = target.order_id;
    let care_recipient_id = target.care_recipient_id;
    let partner_id = target.partner_id;
    let claim_case = input.claim_case;
    let correlation_id = principal.correlation_id();
    let audit_ctx = AuditContext::new(
        correlation_id,
        Source::component(SourceComponent::PatientApp).ip(ip),
    );
    let actor = AuditActor::account(account_id, audit_code("patient")?, Vec::new());
    let evidence_count =
        i64::try_from(photos.len()).map_err(|_| ClaimError::Internal("evidence_count"))?;
    let evidence = in_audited_tx(ctx.pool, ctx.clock, move |conn| {
        Box::pin(async move {
            // Syarat diperiksa ulang dengan status pesanan dikunci: transisi pesanan menunggu transaksi ini.
            let locked = ordering::lock_claim_target_in_tx(&mut *conn, patient_id, order_id)
                .await
                .map_err(ordering_error)?
                .ok_or(ClaimError::NotFound)?;
            if rf07_window(&mut *conn, &locked, pb15, now).await?.is_err() {
                return Err(ClaimError::NotAvailable);
            }
            insert_data_key(&mut *conn, &key_row)
                .await
                .map_err(crypto_error)?;
            let inserted = repo::insert_claim(
                &mut *conn,
                &NewClaim {
                    id: claim_id,
                    created_at: now,
                    created_by: account_id,
                    patient_id,
                    patient_order_id: order_id,
                    claim_case: claim_case.as_str(),
                    description_enc: &description_enc,
                    data_key_id,
                    decision_due_at,
                },
            )
            .await?;
            if !inserted {
                return Err(ClaimError::AlreadyClaimed);
            }
            let mut store = ClaimStatusStore {
                conn: &mut *conn,
                claim_id,
                details: EventDetails {
                    event_id: new_id(),
                    actor: Actor::Patient,
                    actor_account_id: account_id,
                    correlation_id,
                    at: now,
                    reason_code: None,
                    note: None,
                },
            };
            status_flow::transition(
                &mut store,
                &ClaimRules::new(Actor::Patient),
                ClaimStatus::Submitted,
            )
            .await
            .map_err(transition_error)?;
            // Bukti sesudah proyeksi "Diajukan" (penjaga tg_claim_evidence_guard memeriksanya).
            let evidence =
                evidence::record_in_tx(&mut *conn, account_id, claim_id, now, &photos).await?;
            let mut event = AuditEvent::new(
                EventCode::E08,
                audit_code("refund_claim_submitted")?,
                actor,
                ObjectRef::with_uuid(&REFUND_CLAIM_OBJECT, claim_id).version(1),
            )
            .tenant(partner_id)
            .change(FieldChange::new(
                "claim_case",
                None,
                Some(audit_value(claim_case.as_str())?),
            ))
            .change(FieldChange::new(
                "status",
                None,
                Some(audit_value(ClaimStatus::Submitted.as_str())?),
            ))
            .change(FieldChange::new(
                "patient_order_id",
                None,
                Some(Value::Uuid(order_id)),
            ))
            .change(FieldChange::new(
                "evidence_count",
                None,
                Some(Value::Int(evidence_count)),
            ))
            .outcome(Outcome::success())
            .context(&audit_ctx);
            if let Some(cr) = care_recipient_id {
                event = event.subject(Subject::care_recipient(cr));
            }
            Ok((evidence, vec![event]))
        })
    })
    .await
    .map_err(audited_error)?;
    let summary = ClaimSummary {
        id: claim_id,
        order_id,
        order_number: target.order_number,
        order_kind: target.order_kind,
        care_recipient_id,
        claim_case,
        status: ClaimStatus::Submitted,
        created_at: now,
        status_since: now,
        decision_due_at,
    };
    Ok(SubmittedClaim { summary, evidence })
}

/// Batas keputusan PB-05 klaim yang diajukan pada `submitted_at`: nilai PB-05 yang berlaku saat pengajuan dan kalender
/// hari kerja (DD A6.5). PB-05 tanpa nilai berlaku, satuan lain, atau kalender yang belum mencakup jendela
/// [`WORKDAY_LOOKAHEAD_DAYS`] = `9003` (dicatat di log tanpa data subjek).
async fn decision_due(
    ctx: &Ctx<'_>,
    submitted_at: OffsetDateTime,
) -> Result<OffsetDateTime, ClaimError> {
    let key = ParameterKey::new("pb_05", "").ok_or(ClaimError::Internal("pb_05_key"))?;
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let workdays = match platform::business_parameter_at(&mut conn, key, submitted_at)
        .await
        .map_err(|_| ClaimError::Unavailable)?
    {
        Some(v) if v.unit == ParameterUnit::Workday => v.value,
        Some(_) => {
            tracing::error!("pb_05_unit_invalid");
            return Err(ClaimError::Unavailable);
        }
        None => {
            tracing::error!("pb_05_missing");
            return Err(ClaimError::Unavailable);
        }
    };
    let day0 = submitted_at.to_offset(domain::WIB).date();
    let (Some(first), Some(last)) = (
        day0.next_day(),
        day0.checked_add(Duration::days(WORKDAY_LOOKAHEAD_DAYS)),
    ) else {
        return Err(ClaimError::Internal("workday_range"));
    };
    let entries = platform::workday_entries_between(&mut conn, first, last)
        .await
        .map_err(|_| ClaimError::Unavailable)?;
    decision_due_at(submitted_at, workdays, &entries).ok_or_else(|| {
        tracing::error!("workday_calendar_incomplete");
        ClaimError::Unavailable
    })
}

fn summary_of(
    h: &ClaimHeader,
    order: &ordering::OwnedOrderLabel,
) -> Result<ClaimSummary, ClaimError> {
    Ok(ClaimSummary {
        id: h.id,
        order_id: h.patient_order_id,
        order_number: order.order_number.clone(),
        order_kind: order.order_kind.clone(),
        care_recipient_id: order.care_recipient_id,
        claim_case: ClaimCase::parse(&h.claim_case).ok_or(ClaimError::Internal("corrupt_row"))?,
        status: ClaimStatus::parse(&h.status).ok_or(ClaimError::Internal("corrupt_row"))?,
        created_at: h.created_at,
        status_since: h.status_since,
        decision_due_at: h.decision_due_at,
    })
}

/// Ringkasan klaim `rows` milik pasien `patient_id` beserta rujukan pesanannya (satu query untuk semua baris).
async fn summaries(
    ctx: &Ctx<'_>,
    patient_id: Uuid,
    rows: &[ClaimHeader],
) -> Result<Vec<ClaimSummary>, ClaimError> {
    let ids: Vec<Uuid> = rows.iter().map(|h| h.patient_order_id).collect();
    let labels = ordering::owned_order_labels(ctx.pool, patient_id, &ids)
        .await
        .map_err(ordering_error)?;
    let mut out = Vec::with_capacity(rows.len());
    for h in rows {
        // Pesanan klaim selalu milik pemilik klaim (diperiksa saat diajukan; kedua baris immutable).
        let order = labels
            .iter()
            .find(|l| l.order_id == h.patient_order_id)
            .ok_or(ClaimError::Internal("claim_order_missing"))?;
        out.push(summary_of(h, order)?);
    }
    Ok(out)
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

/// Klaim milik pemanggil, terbaru lebih dulu.
pub(super) async fn list_own(
    ctx: &Ctx<'_>,
    principal: &Principal,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<ClaimSummary>, Meta), ClaimError> {
    let patient_id = require_patient(ctx, principal).await?;
    let limit = page_size(limit)?;
    let mut rows =
        repo::owned_claims(ctx.pool, patient_id, cursor, limit.saturating_add(1)).await?;
    let keep = usize::try_from(limit).map_err(|_| ClaimError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|h| h.id.hyphenated().to_string())
    } else {
        None
    };
    let items = summaries(ctx, patient_id, &rows).await?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Keputusan klaim yang dibaca pasien (US-807 AC3, AC4 "pasien diberi tahu alasannya").
#[derive(Clone)]
pub(super) struct PatientDecision {
    pub(super) decided_at: OffsetDateTime,
    /// Kode alasan penolakan beserta labelnya (label `None` bila kode sudah tidak aktif).
    pub(super) reason: Option<(String, Option<String>)>,
    /// Keterangan penolakan; `None` selain Ditolak atau bila DEK sudah dimusnahkan.
    pub(super) note: Option<String>,
}

/// Detail klaim untuk pasien. `Debug` manual: alasan (PII) tidak pernah tercetak.
#[derive(Clone)]
pub(super) struct ClaimView {
    pub(super) summary: ClaimSummary,
    /// Alasan klaim; `None` bila DEK sudah dimusnahkan sesuai retensi.
    pub(super) description: Option<String>,
    /// Keputusan, bila klaim sudah diputuskan.
    pub(super) decision: Option<PatientDecision>,
    /// Foto bukti klaim (TD-2892).
    pub(super) evidence: Vec<EvidenceRef>,
}

impl fmt::Debug for ClaimView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClaimView")
            .field("summary", &self.summary)
            .finish_non_exhaustive()
    }
}

/// Detail klaim milik pemanggil beserta alasannya.
pub(super) async fn own_claim(
    ctx: &Ctx<'_>,
    principal: &Principal,
    claim_id: Uuid,
) -> Result<ClaimView, ClaimError> {
    let patient_id = require_patient(ctx, principal).await?;
    let Some(header) = repo::owned_claim(ctx.pool, claim_id, patient_id).await? else {
        deny_foreign_claim(ctx, principal, ROUTE_DETAIL, claim_id).await?;
        return Err(ClaimError::NotFound);
    };
    let summary = summaries(ctx, patient_id, std::slice::from_ref(&header))
        .await?
        .into_iter()
        .next()
        .ok_or(ClaimError::Internal("claim_summary"))?;
    let key = open_key(ctx, claim_id, header.data_key_id).await?;
    let description = match &key {
        None => None,
        Some(key) => {
            let enc = repo::description(ctx.pool, claim_id).await?;
            let plain = key
                .open(EncryptionContext::CLAIM_DESCRIPTION, claim_id, &enc)
                .map_err(crypto_error)?;
            Some(
                String::from_utf8(plain.expose().to_vec())
                    .map_err(|_| ClaimError::Internal("description_utf8"))?,
            )
        }
    };
    let decision =
        match super::claim_decision::decision_view(ctx.pool, claim_id, key.as_ref()).await? {
            None => None,
            Some(d) => {
                let reason = match d.reason_code {
                    None => None,
                    Some(code) => {
                        let label = reason_label(ctx, &code).await?;
                        Some((code, label))
                    }
                };
                Some(PatientDecision {
                    decided_at: d.decided_at,
                    reason,
                    note: d.note,
                })
            }
        };
    let evidence = evidence::evidence_of(ctx, claim_id).await?;
    Ok(ClaimView {
        summary,
        description,
        decision,
        evidence,
    })
}

/// Label kode alasan penolakan klaim yang masih aktif (A6.7 konteks `claim_rejection`); `None` bila sudah tidak aktif.
pub(super) async fn reason_label(ctx: &Ctx<'_>, code: &str) -> Result<Option<String>, ClaimError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let active = platform::active_reason_codes(&mut conn, "claim_rejection")
        .await
        .map_err(|_| ClaimError::Unavailable)?;
    Ok(active.into_iter().find(|c| c.code == code).map(|c| c.label))
}

/// Klaim yang ada tetapi milik pasien lain: penolakan dicatat E-05 hasil gagal (alasan klaim = data pribadi spesifik).
/// Klaim yang tidak ada tidak dicatat. Jawaban tetap `404`.
pub(super) async fn deny_foreign_claim(
    ctx: &Ctx<'_>,
    principal: &Principal,
    route: &str,
    claim_id: Uuid,
) -> Result<(), ClaimError> {
    let Some(order_id) = repo::claim_order(ctx.pool, claim_id).await? else {
        return Ok(());
    };
    let subject = ordering::order_care_recipient_for_denial(ctx.pool, order_id)
        .await
        .map_err(ordering_error)?;
    let _ = visible_sensitive_object(
        principal,
        route,
        subject,
        |_| false,
        |care_recipient_id| SensitiveTarget {
            object_type: "refund_claim",
            object_id: claim_id,
            subject_care_recipient_id: *care_recipient_id,
        },
    );
    Ok(())
}

/// DEK wadah klaim (`None` bila sudah dimusnahkan). Panggilan Transit di luar transaksi (KEPUTUSAN-125).
pub(super) async fn open_key(
    ctx: &Ctx<'_>,
    claim_id: Uuid,
    data_key_id: Uuid,
) -> Result<Option<DataKey>, ClaimError> {
    let mut conn = ctx
        .pool
        .acquire()
        .await
        .map_err(|e| repo_error(repo::map_db(e)))?;
    let record = load_data_key(&mut conn, data_key_id)
        .await
        .map_err(crypto_error)?
        .ok_or(ClaimError::Internal("data_key_missing"))?;
    drop(conn);
    if record.shredded_at.is_some() || record.wrapped_dek.is_none() {
        return Ok(None);
    }
    let key = ctx
        .keyring
        .open_data_key(&record, Container::new(ContainerType::Claim, claim_id))
        .await
        .map_err(crypto_error)?;
    Ok(Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refund_claim_audit_policy_is_valid() {
        assert!(REFUND_CLAIM_OBJECT.validate().is_ok());
    }

    // trace: coding-standards §5.1 (batas halaman)
    #[test]
    fn page_size_defaults_and_bounds() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }
}
