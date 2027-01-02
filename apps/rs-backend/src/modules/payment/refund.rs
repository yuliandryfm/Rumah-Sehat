//! Mesin refund pasien (US-805, US-806, US-808; ADR-015 butir 6, ADR-004). Modul kritis T1 (pembayaran).
//!
//! Pembuatan ([`create_patient_cancellation_refund_in_tx`], [`create_health_worker_no_show_refund_in_tx`]): dipanggil
//! modul `ordering` di transaksi teraudit pembatalan pasien sesudah bayar (RF-01, US-805 AC2, US-806 AC1/AC3) atau
//! transisi "Tenaga kesehatan tidak hadir" oleh sistem (RF-04, US-307 AC1/AC3). Dalam transaksi yang sama: baris `refund` (T),
//! status "Diproses" (riwayat R + proyeksi P), kewajiban rekanan "Terbuka" (AB-34), dan event E-08. Refund tidak pernah
//! diubah atau dihapus (ADR-004): koreksi hanya lewat status baru (Gagal → Diproses oleh Keuangan, AB-32) atau, bila
//! kelak perlu, baris pembalik di jurnal. Jurnal refund belum diposting: gerbang keras TD-131.
//!
//! Eksekusi (US-808 AC1, AC2, AC4), sama sekali di luar transaksi pembuatan:
//! 1. [`execute_refund`]: transaksi klaim menulis catatan `dispatch` (satu per putaran `processing` = versi proyeksi
//!    `round_version`, DB menolak yang kedua; TD-1610), lalu penyedia dipanggil **di luar transaksi** dengan kunci idempotensi = ID refund (KEPUTUSAN-125, ADR-015
//!    butir 6), lalu transaksi hasil menulis catatan `result` dan memajukan status: berhasil → "Berhasil"; ditolak pasti
//!    → "Gagal" (antrean Keuangan, AB-32); diterima tetapi belum final atau galat transport → tetap "Diproses".
//! 2. [`confirm_with_provider`]: refund yang putarannya sudah punya hasil panggilan (atau `dispatch`-nya melewati masa
//!    tenggang tanpa hasil) atau "Perlu dicek" ditanyakan ke penyedia (AB-35); jawaban pasti memajukan status. Refund
//!    yang baru dikirim instans lain tidak ditanyakan, dan "kunci tidak dikenal penyedia" baru dianggap Gagal sesudah
//!    masa tenggang sejak `dispatch` terakhir (TD-1614). Refund tidak pernah dikirim ulang oleh job ini.
//! 3. [`flag_stale_refunds`]: "Diproses" lebih lama dari PB-19 tanpa konfirmasi → "Perlu dicek" (AB-35, US-808 AC4);
//!    sejak itu eksekusi baru ditolak DB sampai status penyedia diketahui.
//!
//! Pasien diberi tahu (email dan kotak notifikasi, tanpa nominal atau data kesehatan; TD-1603) saat refund menjadi
//! "Berhasil" atau "Gagal" (ditampilkan "sedang ditangani", AB-32), di transaksi transisinya. Notifikasi yang gagal
//! ditulis tidak menggagalkan transisi: diantrekan ulang dan dijalankan pekerja ini (TD-1905, `refund_notification`).
//!
//! Penyedia refund sungguhan belum ada (`[TIDAK DIKETAHUI]`, lihat `refund_gateway`); tanpa penyedia terpasang job
//! hanya menandai "Perlu dicek" dan Keuangan menangani manual (KEPUTUSAN-2029).

use super::gateway::GatewayError;
use super::reference::GatewayOrderRef;
use super::refund_domain::{RefundCase, RefundPlan, RefundRules, RefundStatus};
use super::refund_gateway::{RefundAnswer, RefundGateway, RefundRequest};
use super::refund_notification::{Delivery, notify_or_defer_in_tx, retry_refund_notifications};
use super::refund_repo::{
    self as repo, NewObligation, NewRefund, REFUND_ORDER_UNIQUE, REFUND_RECEIPT_UNIQUE,
    RefundRepoError, RefundStatusStore, StatusActor,
};
use crate::modules::platform::api::{self as platform, ParameterKey, ParameterUnit};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use foundation::{Clock, CorrelationId, Idr, Uuid, new_id};
use sqlx::{PgConnection, PgPool};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Kebijakan audit objek refund (ADR-009 butir 7): tanpa referensi penyedia dan data pasien.
static REFUND_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "refund",
    &[
        FieldRule::value("status"),
        FieldRule::value("refund_case"),
        FieldRule::value("amount_idr"),
        FieldRule::value("patient_order_id"),
        FieldRule::value("reason_code"),
        FieldRule::value("outcome"),
        FieldRule::value("notification"),
    ],
);

/// Kebijakan audit objek kewajiban rekanan.
static OBLIGATION_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "partner_obligation",
    &[
        FieldRule::value("status"),
        FieldRule::value("refund_id"),
        FieldRule::value("liability_group"),
        FieldRule::value("amount_idr"),
    ],
);

/// Alasan transisi (DD A14.2 `reason_code`).
const PB_19_ELAPSED: &str = "pb_19_elapsed";
const PROVIDER_CONFIRMED: &str = "provider_confirmed";
const FINANCE_REQUEUE: &str = "finance_requeue";
/// Penyedia tidak mengenal kunci idempotensi sesudah masa tenggang (TD-1614).
const PROVIDER_NOT_FOUND: &str = "refund_not_found";

/// Galat pembuatan refund.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundError {
    /// Penerimaan dana ini atau pesanan ini sudah punya refund (UQ DB; AB-36). Tanpa efek.
    AlreadyRefunded,
    /// Pesanan tidak punya tangkapan dana.
    NoCapturedFunds,
    /// Database tidak tersedia atau menolak (lapis DB). Sebabnya hanya di log.
    Database,
    /// Galat tak terduga.
    Internal(&'static str),
}

impl std::fmt::Display for RefundError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyRefunded => f.write_str("refund_already_exists"),
            Self::NoCapturedFunds => f.write_str("no_captured_funds"),
            Self::Database => f.write_str("database_unavailable"),
            Self::Internal(what) => write!(f, "internal: {what}"),
        }
    }
}

impl std::error::Error for RefundError {}

fn db_error(e: &sqlx::Error) -> RefundError {
    match e.as_database_error().and_then(|d| d.constraint()) {
        Some(REFUND_ORDER_UNIQUE | REFUND_RECEIPT_UNIQUE) => RefundError::AlreadyRefunded,
        _ => {
            tracing::warn!(
                sqlstate = e
                    .as_database_error()
                    .and_then(|d| d.code())
                    .as_deref()
                    .unwrap_or("none"),
                "refund_write_failed"
            );
            RefundError::Database
        }
    }
}

fn audit_value(v: &str) -> Result<Value, RefundError> {
    Value::code(v).map_err(|_| RefundError::Internal("audit_value"))
}

fn audit_action(v: &str) -> Result<Code, RefundError> {
    Code::new(v).map_err(|_| RefundError::Internal("audit_action"))
}

fn tx_error(e: RefundRepoError) -> RefundError {
    match e {
        RefundRepoError::Database | RefundRepoError::NotFound => RefundError::Database,
        RefundRepoError::Corrupt => RefundError::Internal("refund_state_corrupt"),
    }
}

/// Tangkapan dana pesanan (ID rujukan untuk refund dan penunjuk harga terkunci).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapturedFunds {
    /// `payment_receipt.id`.
    pub receipt_id: Uuid,
    /// `payment_attempt.id`.
    pub attempt_id: Uuid,
    /// `order_price_lock.id` percobaan yang dibayar (dibaca modul pemesanan).
    pub order_price_lock_id: Uuid,
    /// Nominal tangkapan dana.
    pub amount_idr: i64,
    /// Waktu dana diterima.
    pub received_at: OffsetDateTime,
}

/// Tangkapan dana pesanan `order_id` di transaksi pemanggil; `None` bila belum dibayar.
pub async fn captured_funds_in_tx(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<CapturedFunds>, RefundError> {
    Ok(repo::captured_of_order(conn, order_id)
        .await
        .map_err(|e| db_error(&e))?
        .map(|c| CapturedFunds {
            receipt_id: c.receipt_id,
            attempt_id: c.attempt_id,
            order_price_lock_id: c.order_price_lock_id,
            amount_idr: c.amount_idr,
            received_at: c.received_at,
        }))
}

/// Masukan pembuatan refund otomatis (RF-01, RF-04).
#[derive(Debug, Clone, Copy)]
pub struct AutomaticRefund {
    /// Pesanan yang baru berpindah status di transaksi yang sama ("Dibatalkan pasien" untuk RF-01, "Tenaga kesehatan
    /// tidak hadir" untuk RF-04; ditegakkan trigger `fn_refund_guard`).
    pub order_id: Uuid,
    /// Rekanan pelaksana (penanggung kewajiban).
    pub partner_id: Uuid,
    /// Tangkapan dana pesanan.
    pub funds: CapturedFunds,
    /// Rencana nominal dan kewajiban ([`super::refund_domain::plan_patient_cancellation`] untuk RF-01,
    /// [`super::refund_domain::plan_partner_cause_full_refund`] untuk RF-04).
    pub plan: RefundPlan,
}

/// Masukan refund RF-01 (nama lama, bentuk sama dengan [`AutomaticRefund`]).
pub type PatientCancellationRefund = AutomaticRefund;

/// Refund yang baru dibuat beserta event audit untuk ditulis pemanggil di transaksinya.
#[derive(Debug)]
pub struct RefundCreated {
    /// `refund.id`.
    pub refund_id: Uuid,
    /// Nominal ke pasien.
    pub amount_idr: i64,
    /// Event E-08 (refund dibuat, kewajiban rekanan dicatat).
    pub events: Vec<AuditEvent>,
}

#[allow(clippy::too_many_arguments)] // satu event lengkap: pelaku, konteks, rekanan, objek, transisi, alasan
fn refund_event(
    actor: Actor,
    context: &AuditContext,
    partner_id: Option<Uuid>,
    refund_id: Uuid,
    version: Option<i32>,
    action: &str,
    change: FieldChange,
    reason: Option<&'static str>,
) -> Result<AuditEvent, RefundError> {
    let mut object = ObjectRef::with_uuid(&REFUND_POLICY, refund_id);
    if let Some(v) = version {
        object = object.version(v);
    }
    let mut e = AuditEvent::new(EventCode::E08, audit_action(action)?, actor, object)
        .outcome(Outcome::success())
        .context(context)
        .change(change);
    if let Some(p) = partner_id {
        e = e.tenant(p);
    }
    if let Some(r) = reason {
        e = e.change(FieldChange::new("reason_code", None, Some(audit_value(r)?)));
    }
    Ok(e)
}

fn status_change(from: Option<RefundStatus>, to: RefundStatus) -> Result<FieldChange, RefundError> {
    Ok(FieldChange::new(
        "status",
        from.map(|f| audit_value(f.as_str())).transpose()?,
        Some(audit_value(to.as_str())?),
    ))
}

fn outcome_change(outcome: &str) -> Result<FieldChange, RefundError> {
    Ok(FieldChange::new(
        "outcome",
        None,
        Some(audit_value(outcome)?),
    ))
}

/// Membuat refund RF-01 untuk pesanan yang baru dibatalkan pasien, di transaksi pemanggil (`conn`). Pemanggil sudah
/// mengunci proyeksi pesanan dan memindahkannya ke "Dibatalkan pasien" (trigger DB menolak RF-01 untuk pesanan lain).
/// Refund lahir "Diproses" tanpa persetujuan manual (US-806 AC1); kewajiban rekanan "Terbuka" tercatat (AB-34, US-808
/// AC3). Penerimaan dana atau pesanan yang sudah punya refund = [`RefundError::AlreadyRefunded`] (AB-36, US-806 AC2).
/// Pasien pemilik pesanan diberi tahu "refund dibuat" (email dan kotak notifikasi pada jam `now` milik transaksi
/// pembatalan; US-806 AC1, matriks EP-10; TD-1801) di transaksi yang sama: gagal menulisnya = pembatalan dibatalkan
/// utuh (belum ada efek di luar database, pasien dapat mengulang).
pub async fn create_patient_cancellation_refund_in_tx(
    conn: &mut PgConnection,
    input: PatientCancellationRefund,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<RefundCreated, RefundError> {
    create_refund_in_tx(
        conn,
        RefundSpec {
            case: RefundCase::PatientCancellation,
            order_id: input.order_id,
            partner_id: input.partner_id,
            receipt_id: input.funds.receipt_id,
            attempt_id: input.funds.attempt_id,
            plan: input.plan,
            created_by: None,
            claim_id: None,
            status_actor: StatusActor::System,
            audit_actor: Actor::system(),
        },
        correlation_id,
        context,
        now,
    )
    .await
}

/// Membuat refund RF-04 (seluruh pembayaran, kelompok "Penyebab rekanan") untuk pesanan konsultasi yang baru berpindah
/// ke "Tenaga kesehatan tidak hadir" oleh sistem, di transaksi pemanggil (US-307 AC1/AC3; trigger DB menolak RF-04 untuk
/// status lain). Aturan, kewajiban rekanan "Terbuka", E-08, dan pemberitahuan "refund dibuat" sama dengan
/// [`create_patient_cancellation_refund_in_tx`]; penerimaan dana atau pesanan yang sudah punya refund =
/// [`RefundError::AlreadyRefunded`] (AB-36).
pub async fn create_health_worker_no_show_refund_in_tx(
    conn: &mut PgConnection,
    input: AutomaticRefund,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<RefundCreated, RefundError> {
    create_refund_in_tx(
        conn,
        RefundSpec {
            case: RefundCase::HealthWorkerNoShow,
            order_id: input.order_id,
            partner_id: input.partner_id,
            receipt_id: input.funds.receipt_id,
            attempt_id: input.funds.attempt_id,
            plan: input.plan,
            created_by: None,
            claim_id: None,
            status_actor: StatusActor::System,
            audit_actor: Actor::system(),
        },
        correlation_id,
        context,
        now,
    )
    .await
}

/// Masukan refund atas klaim yang baru disetujui (US-807 AC3).
#[derive(Debug, Clone)]
pub(super) struct ClaimRefund {
    /// Klaim yang disetujui di transaksi yang sama (trigger DB menolak refund atas klaim yang belum Disetujui).
    pub(super) claim_id: Uuid,
    /// Pesanan klaim.
    pub(super) order_id: Uuid,
    /// Rekanan pelaksana (penanggung kewajiban rekanan).
    pub(super) partner_id: Uuid,
    /// Tangkapan dana pesanan.
    pub(super) funds: CapturedFunds,
    /// Rencana nominal dan kewajiban ([`super::refund_domain::plan_platform_cause`]).
    pub(super) plan: RefundPlan,
    /// Admin pemutus klaim (pembuat refund, pelaku riwayat versi 1).
    pub(super) decided_by: Uuid,
    /// Pelaku audit (admin pemutus beserta sub-perannya).
    pub(super) audit_actor: Actor,
}

/// Membuat refund RF-07 (penyebab platform) atas klaim yang baru disetujui, di transaksi keputusan pemanggil (`conn`):
/// baris `refund` dengan `claim_id`, status "Diproses", kewajiban rekanan "Terbuka" (AB-34), pasien diberi tahu "refund
/// dibuat" (US-807 AC3). Pesanan yang sudah punya refund = [`RefundError::AlreadyRefunded`]; pemanggil sudah memeriksanya
/// di bawah kunci proyeksi pesanan, jadi galat ini hanya jaring pengaman UQ (transaksi pemanggil wajib dibatalkan).
pub(super) async fn create_claim_refund_in_tx(
    conn: &mut PgConnection,
    input: ClaimRefund,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<RefundCreated, RefundError> {
    create_refund_in_tx(
        conn,
        RefundSpec {
            case: RefundCase::PlatformFailureClaim,
            order_id: input.order_id,
            partner_id: input.partner_id,
            receipt_id: input.funds.receipt_id,
            attempt_id: input.funds.attempt_id,
            plan: input.plan,
            created_by: Some(input.decided_by),
            claim_id: Some(input.claim_id),
            status_actor: StatusActor::ClaimDecider(input.decided_by),
            audit_actor: input.audit_actor,
        },
        correlation_id,
        context,
        now,
    )
    .await
}

/// Dana yang tidak menjadi pembayaran pesanan (RF-12/RF-13/RF-14) yang akan dikembalikan.
#[derive(Debug, Clone)]
pub(super) struct UnconfirmedReceiptRefund {
    /// RF-12, RF-13, atau RF-14, diturunkan dari `payment_receipt.outcome` (trigger DB menolak kasus yang tidak cocok).
    pub(super) case: RefundCase,
    /// Pesanan dana itu.
    pub(super) order_id: Uuid,
    /// Rekanan pesanan (tenant event; tanpa kewajiban rekanan, lihat `refund_domain::plan_unconfirmed_receipt`).
    pub(super) partner_id: Uuid,
    /// `payment_receipt.id`.
    pub(super) receipt_id: Uuid,
    /// `payment_attempt.id`.
    pub(super) attempt_id: Uuid,
    /// Rencana ([`super::refund_domain::plan_unconfirmed_receipt`]).
    pub(super) plan: RefundPlan,
    /// Pembuat: `None` = sistem (RF-12/RF-13 saat dana dicatat, RF-14 sesudah PB-16 habis); `Some` = Keuangan.
    pub(super) created_by: Option<Uuid>,
    /// Pelaku audit (sistem atau Keuangan beserta sub-perannya).
    pub(super) audit_actor: Actor,
}

/// Membuat refund RF-12/RF-13/RF-14 (seluruh dana diterima, penyebab platform; PRD §3.5, AB-36) di transaksi pemanggil,
/// yang sudah mengunci proyeksi status pesanan. Aturan tulis, E-08, dan pemberitahuan "refund dibuat" sama dengan
/// refund lain; kewajiban rekanan tidak dicatat (Rp0). Penerimaan dana yang sudah punya refund =
/// [`RefundError::AlreadyRefunded`] tanpa efek (idempoten per `payment_receipt`, UQ DB). Batas satu refund per pesanan
/// tidak berlaku untuk ketiga kasus ini (AB-36, KEPUTUSAN-67).
pub(super) async fn create_unconfirmed_receipt_refund_in_tx(
    conn: &mut PgConnection,
    input: UnconfirmedReceiptRefund,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<RefundCreated, RefundError> {
    let status_actor = match input.created_by {
        Some(finance) => StatusActor::Finance(finance),
        None => StatusActor::System,
    };
    create_refund_in_tx(
        conn,
        RefundSpec {
            case: input.case,
            order_id: input.order_id,
            partner_id: input.partner_id,
            receipt_id: input.receipt_id,
            attempt_id: input.attempt_id,
            plan: input.plan,
            created_by: input.created_by,
            claim_id: None,
            status_actor,
            audit_actor: input.audit_actor,
        },
        correlation_id,
        context,
        now,
    )
    .await
}

/// Isi satu refund baru (kasus, nominal, pelaku).
struct RefundSpec {
    case: RefundCase,
    order_id: Uuid,
    partner_id: Uuid,
    /// `payment_receipt.id` dana yang dikembalikan.
    receipt_id: Uuid,
    /// `payment_attempt.id` dana itu.
    attempt_id: Uuid,
    plan: RefundPlan,
    created_by: Option<Uuid>,
    claim_id: Option<Uuid>,
    status_actor: StatusActor,
    audit_actor: Actor,
}

/// Jalur tulis bersama pembuatan refund: baris `refund`, status "Diproses", kewajiban rekanan "Terbuka" bila ada, event
/// E-08, dan notifikasi "refund dibuat" ke pemilik pesanan; semuanya di transaksi pemanggil.
async fn create_refund_in_tx(
    conn: &mut PgConnection,
    input: RefundSpec,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<RefundCreated, RefundError> {
    let refund_id = new_id();
    let case = input.case;
    if repo::receipt_refunded(conn, input.receipt_id)
        .await
        .map_err(|e| db_error(&e))?
    {
        return Err(RefundError::AlreadyRefunded);
    }
    repo::insert_refund(
        conn,
        &NewRefund {
            id: refund_id,
            order_id: input.order_id,
            receipt_id: input.receipt_id,
            attempt_id: input.attempt_id,
            refund_case: case.as_str(),
            liability_group: case.liability_group(),
            amount_idr: input.plan.amount_idr,
            created_by: input.created_by,
            claim_id: input.claim_id,
        },
    )
    .await
    .map_err(|e| db_error(&e))?;
    let mut store = RefundStatusStore {
        conn: &mut *conn,
        refund_id,
        actor: input.status_actor,
        reason_code: None,
        correlation_id,
    };
    let step = status_flow::transition(&mut store, &RefundRules, RefundStatus::Processing)
        .await
        .map_err(|e| match e {
            status_flow::TransitionError::Store(s) => tx_error(s),
            _ => RefundError::Internal("refund_transition"),
        })?;
    let idr = |v: i64| Value::Idr(Idr::new(v));
    let mut events = vec![
        refund_event(
            input.audit_actor.clone(),
            context,
            Some(input.partner_id),
            refund_id,
            Some(step.version),
            "refund_created",
            status_change(None, RefundStatus::Processing)?,
            None,
        )?
        .change(FieldChange::new(
            "refund_case",
            None,
            Some(audit_value(case.as_str())?),
        ))
        .change(FieldChange::new(
            "amount_idr",
            None,
            Some(idr(input.plan.amount_idr)),
        ))
        .change(FieldChange::new(
            "patient_order_id",
            None,
            Some(Value::Uuid(input.order_id)),
        )),
    ];
    if input.plan.partner_obligation_idr > 0 {
        let obligation_id = new_id();
        repo::insert_obligation_open(
            conn,
            &NewObligation {
                id: obligation_id,
                refund_id,
                partner_id: input.partner_id,
                liability_group: case.liability_group(),
                amount_idr: input.plan.partner_obligation_idr,
            },
            correlation_id,
        )
        .await
        .map_err(|e| db_error(&e))?;
        events.push(
            AuditEvent::new(
                EventCode::E08,
                audit_action("partner_obligation_recorded")?,
                Actor::system(),
                ObjectRef::with_uuid(&OBLIGATION_POLICY, obligation_id).version(1),
            )
            .tenant(input.partner_id)
            .outcome(Outcome::success())
            .context(context)
            .change(FieldChange::new("status", None, Some(audit_value("open")?)))
            .change(FieldChange::new(
                "refund_id",
                None,
                Some(Value::Uuid(refund_id)),
            ))
            .change(FieldChange::new(
                "liability_group",
                None,
                Some(audit_value(case.liability_group())?),
            ))
            .change(FieldChange::new(
                "amount_idr",
                None,
                Some(idr(input.plan.partner_obligation_idr)),
            )),
        );
    }
    super::refund_notification::notify_created(conn, input.order_id, now)
        .await
        .map_err(|()| RefundError::Database)?;
    Ok(RefundCreated {
        refund_id,
        amount_idr: input.plan.amount_idr,
        events,
    })
}

/// Status refund bagi pasien. "Gagal" dan "Perlu dicek" ditampilkan sebagai "sedang ditangani" (AB-32: pasien diberi
/// tahu bahwa refund sedang ditangani; antrean Keuangan tidak dibuka ke pasien).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatientRefundStatus {
    /// Diproses.
    Processing,
    /// Berhasil.
    Succeeded,
    /// Sedang ditangani Ruang Sehat (Gagal atau Perlu dicek).
    Handling,
}

impl PatientRefundStatus {
    /// Kode di API pasien.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Processing => "processing",
            Self::Succeeded => "succeeded",
            Self::Handling => "handling",
        }
    }

    pub(super) fn of(status: RefundStatus) -> Self {
        match status {
            RefundStatus::Processing => Self::Processing,
            RefundStatus::Succeeded => Self::Succeeded,
            RefundStatus::Failed | RefundStatus::NeedsReview => Self::Handling,
        }
    }
}

/// Refund terbaru satu pesanan untuk tampilan pasien (tanpa referensi penyedia dan rincian kewajiban).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatientRefundSummary {
    /// Status menurut sudut pandang pasien.
    pub status: PatientRefundStatus,
    /// Nominal yang dikembalikan.
    pub amount_idr: i64,
    /// Refund dibuat.
    pub created_at: OffsetDateTime,
    /// Status terakhir berubah.
    pub updated_at: OffsetDateTime,
}

/// Refund terbaru per pesanan di antara `order_ids` (pesanan tanpa refund tidak ada di hasil). Tanpa pemeriksaan
/// kepemilikan: pemanggil hanya mengirim ID pesanan milik pasien pemanggil. Hanya membaca.
pub async fn patient_order_refunds(
    pool: &PgPool,
    order_ids: &[Uuid],
) -> Result<HashMap<Uuid, PatientRefundSummary>, RefundError> {
    let rows = repo::refunds_of_orders(pool, order_ids)
        .await
        .map_err(|e| db_error(&e))?;
    let mut out = HashMap::new();
    for r in rows {
        // Terbaru dulu: baris pertama per pesanan menang.
        if out.contains_key(&r.patient_order_id) {
            continue;
        }
        let status =
            RefundStatus::parse(&r.status).ok_or(RefundError::Internal("refund_status"))?;
        out.insert(
            r.patient_order_id,
            PatientRefundSummary {
                status: PatientRefundStatus::of(status),
                amount_idr: r.amount_idr,
                created_at: r.created_at,
                updated_at: r.updated_at,
            },
        );
    }
    Ok(out)
}

// ------------------------------------------------------------------------------------------------ eksekusi

/// Pengaturan pekerja refund (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RefundSettings {
    /// Jeda antar-putaran.
    pub interval: Duration,
    /// Refund paling banyak per langkah per putaran.
    pub batch: i64,
    /// Masa tenggang sejak `dispatch` (TD-1614): sebelum lewat, refund tanpa hasil panggilan tidak ditanyakan dan
    /// "kunci tidak dikenal penyedia" tidak dianggap Gagal. Angka teknis (latensi pencatatan penyedia), bukan parameter
    /// bisnis; lebih pendek dari PB-19.
    pub unknown_grace: Duration,
}

impl RefundSettings {
    /// Satu putaran per 30 detik, 100 refund per langkah, masa tenggang 15 menit.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(30),
        batch: 100,
        unknown_grace: Duration::from_secs(15 * 60),
    };
}

/// Hasil memproses satu refund.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefundStep {
    /// Penyedia mengonfirmasi: "Berhasil".
    Succeeded,
    /// Penyedia menolak pasti: "Gagal" (antrean Keuangan).
    Failed,
    /// Penyedia menerima tetapi belum final; tetap "Diproses".
    Accepted,
    /// Hasil tidak diketahui (galat transport); tetap seperti semula.
    Unknown,
    /// Tanpa efek (sudah dikirim, sudah berubah, atau dipegang pekerja lain).
    Skipped,
}

/// Hasil satu putaran [`sweep_refunds`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RefundSweepReport {
    /// Refund yang ditandai "Perlu dicek" (PB-19).
    pub flagged: usize,
    /// Refund yang dikirim ke penyedia putaran ini.
    pub dispatched: usize,
    /// Refund yang menjadi "Berhasil" atau "Gagal" putaran ini.
    pub settled: usize,
    /// Refund yang gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
    /// Notifikasi refund tertunda yang berhasil dikirim ulang putaran ini (TD-1905).
    pub notified: usize,
    /// Klaim refund yang baru ditandai tereskalasi karena batas keputusan PB-05 lewat (US-807 AC5, AB-33).
    pub escalated: usize,
    /// Refund RF-14 yang dibuat otomatis karena PB-16 habis tanpa tindakan Keuangan (US-802 AC3).
    pub amount_mismatch_refunded: usize,
}

enum Fail {
    Skip,
    /// Jawaban penyedia belum boleh dipakai (masa tenggang TD-1614); tanpa efek.
    Pending,
    Refund(RefundError),
}

impl From<RefundError> for Fail {
    fn from(e: RefundError) -> Self {
        Self::Refund(e)
    }
}

fn worker_context(correlation_id: CorrelationId) -> AuditContext {
    AuditContext::new(correlation_id, Source::component(SourceComponent::Worker))
}

fn finish<T>(r: Result<T, AuditedTxError<Fail>>) -> Result<Option<T>, RefundError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(AuditedTxError::Work(Fail::Skip | Fail::Pending)) => Ok(None),
        Err(AuditedTxError::Work(Fail::Refund(e))) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(RefundError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(RefundError::Database),
    }
}

/// Memajukan status refund `refund_id` ke `to` di transaksi pemanggil. Transisi yang tidak sah dari status terkini
/// (sudah berubah oleh pihak lain) = `Fail::Skip` tanpa efek.
async fn advance(
    conn: &mut PgConnection,
    refund_id: Uuid,
    to: RefundStatus,
    reason: Option<&'static str>,
    correlation_id: CorrelationId,
) -> Result<status_flow::Step<RefundStatus>, Fail> {
    let mut store = RefundStatusStore {
        conn,
        refund_id,
        actor: StatusActor::System,
        reason_code: reason,
        correlation_id,
    };
    match status_flow::transition(&mut store, &RefundRules, to).await {
        Ok(step) => Ok(step),
        Err(
            status_flow::TransitionError::NotAllowed { .. }
            | status_flow::TransitionError::Contended,
        ) => Err(Fail::Skip),
        Err(status_flow::TransitionError::Store(s)) => Err(tx_error(s).into()),
        Err(_) => Err(RefundError::Internal("refund_transition").into()),
    }
}

/// Memberi tahu pasien hasil refund di transaksi transisi tanpa menggagalkannya (TD-1603, TD-1905; lihat
/// `refund_notification`) dan mengembalikan field audit `notification` bila status itu diberitahukan.
async fn notify_outcome(
    conn: &mut PgConnection,
    refund_id: Uuid,
    order_id: Uuid,
    step: &status_flow::Step<RefundStatus>,
    now: OffsetDateTime,
) -> Result<Option<FieldChange>, Fail> {
    let delivery = notify_or_defer_in_tx(conn, refund_id, order_id, step.to, step.version, now)
        .await
        .map_err(|_| Fail::from(RefundError::Database))?;
    let Some(d) = delivery else {
        return Ok(None);
    };
    Ok(Some(FieldChange::new(
        "notification",
        None,
        Some(audit_value(Delivery::as_str(d))?),
    )))
}

/// Mengirim refund `refund_id` ke `gateway` bila siap (lihat dokumentasi modul, langkah 1). Idempoten: refund yang sudah
/// dikirim pada putaran `processing` ini, atau yang dipegang pekerja lain, dilewati.
pub async fn execute_refund(
    pool: &PgPool,
    clock: &dyn Clock,
    gateway: &dyn RefundGateway,
    refund_id: Uuid,
) -> Result<RefundStep, RefundError> {
    let correlation_id = CorrelationId::new();
    let context = worker_context(correlation_id);
    let ctx = context.clone();
    let claimed = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let row = repo::lock_dispatchable(&mut *conn, refund_id)
                .await
                .map_err(|e| Fail::from(db_error(&e)))?
                .ok_or(Fail::Skip)?;
            let facts = repo::refund_facts(&mut *conn, refund_id)
                .await
                .map_err(|e| Fail::from(db_error(&e)))?
                .ok_or(Fail::Skip)?;
            // Dua bacaan di bawah kunci yang sama harus sepakat sebelum uang dikirim.
            if facts.amount_idr != row.amount_idr
                || facts.gateway_order_ref != row.gateway_order_ref
            {
                return Err(RefundError::Internal("refund_facts_mismatch").into());
            }
            repo::insert_attempt(
                &mut *conn,
                refund_id,
                row.round_version,
                "dispatch",
                "unknown",
                None,
                None,
            )
            .await
            .map_err(|e| Fail::from(db_error(&e)))?;
            let event = refund_event(
                Actor::system(),
                &ctx,
                facts.partner_id,
                refund_id,
                None,
                "refund_dispatched",
                outcome_change("dispatched")?,
                None,
            )?;
            Ok((
                (row.amount_idr, row.gateway_order_ref, row.round_version),
                vec![event],
            ))
        })
    })
    .await;
    let Some((amount_idr, order_ref, round_version)) = finish(claimed)? else {
        return Ok(RefundStep::Skipped);
    };
    let payment_ref = GatewayOrderRef::parse(&order_ref)
        .map_err(|_| RefundError::Internal("refund_payment_ref"))?;
    // Panggilan penyedia di luar transaksi (KEPUTUSAN-125).
    let answer = gateway
        .refund(&RefundRequest {
            idempotency_key: refund_id,
            payment_ref,
            amount_idr,
        })
        .await;
    record_answer(
        pool,
        clock,
        refund_id,
        round_version,
        answer,
        context,
        correlation_id,
    )
    .await
}

#[allow(clippy::too_many_arguments)] // satu hasil panggilan: putaran, jawaban, konteks audit
async fn record_answer(
    pool: &PgPool,
    clock: &dyn Clock,
    refund_id: Uuid,
    round_version: i32,
    answer: Result<RefundAnswer, GatewayError>,
    context: AuditContext,
    correlation_id: CorrelationId,
) -> Result<RefundStep, RefundError> {
    // (hasil catatan, status tujuan bila berubah, kode galat)
    let (outcome, to, reference, error_code, step_result): (
        &'static str,
        Option<RefundStatus>,
        Option<String>,
        Option<&'static str>,
        RefundStep,
    ) = match answer {
        Ok(RefundAnswer::Succeeded { gateway_refund_ref }) => (
            "succeeded",
            Some(RefundStatus::Succeeded),
            Some(gateway_refund_ref),
            None,
            RefundStep::Succeeded,
        ),
        Ok(RefundAnswer::Failed { error_code }) => (
            "failed",
            Some(RefundStatus::Failed),
            None,
            Some(error_code),
            RefundStep::Failed,
        ),
        Ok(RefundAnswer::Accepted { gateway_refund_ref }) => (
            "accepted",
            None,
            Some(gateway_refund_ref),
            None,
            RefundStep::Accepted,
        ),
        // Bukan jawaban sah atas permintaan refund: diperlakukan sebagai hasil tidak diketahui (AB-35).
        Ok(RefundAnswer::NotFound) => (
            "unknown",
            None,
            None,
            Some(PROVIDER_NOT_FOUND),
            RefundStep::Unknown,
        ),
        // Penyedia menolak atau tidak mendukung: pasti tidak ada refund di sana.
        Err(
            e @ (GatewayError::Rejected
            | GatewayError::InvalidRequest(_)
            | GatewayError::Unsupported),
        ) => (
            "failed",
            Some(RefundStatus::Failed),
            None,
            Some(e.as_str()),
            RefundStep::Failed,
        ),
        // Waktu habis, tidak terjangkau, atau jawaban tidak terbaca: hasil tidak diketahui (AB-35).
        Err(e) => ("unknown", None, None, Some(e.as_str()), RefundStep::Unknown),
    };
    let now = clock.now();
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let facts = repo::refund_facts(&mut *conn, refund_id)
                .await
                .map_err(|e| Fail::from(db_error(&e)))?
                .ok_or(Fail::Skip)?;
            let mut events = Vec::with_capacity(2);
            if let Some(to) = to {
                let step = advance(&mut *conn, refund_id, to, error_code, correlation_id).await?;
                let notice =
                    notify_outcome(&mut *conn, refund_id, facts.patient_order_id, &step, now)
                        .await?;
                let mut event = refund_event(
                    Actor::system(),
                    &context,
                    facts.partner_id,
                    refund_id,
                    Some(step.version),
                    match to {
                        RefundStatus::Succeeded => "refund_succeeded",
                        _ => "refund_failed",
                    },
                    status_change(step.from, to)?,
                    error_code,
                )?;
                if let Some(n) = notice {
                    event = event.change(n);
                }
                events.push(event);
            } else {
                events.push(refund_event(
                    Actor::system(),
                    &context,
                    facts.partner_id,
                    refund_id,
                    None,
                    match outcome {
                        "accepted" => "refund_provider_accepted",
                        _ => "refund_provider_unknown",
                    },
                    outcome_change(outcome)?,
                    error_code,
                )?);
            }
            repo::insert_attempt(
                &mut *conn,
                refund_id,
                round_version,
                "result",
                outcome,
                reference.as_deref(),
                error_code,
            )
            .await
            .map_err(|e| Fail::from(db_error(&e)))?;
            Ok(((), events))
        })
    })
    .await;
    Ok(match finish(result)? {
        Some(()) => step_result,
        None => RefundStep::Skipped,
    })
}

/// Menanyakan status refund `refund_id` ke penyedia (AB-35) dan memajukan status bila jawabannya pasti. Tidak pernah
/// mengirim refund ulang. "Kunci tidak dikenal penyedia" ([`RefundAnswer::NotFound`]) baru dianggap Gagal bila tidak
/// ada `dispatch` yang lebih muda dari `unknown_grace` (jam database); sebelum itu hasilnya [`RefundStep::Unknown`]
/// tanpa efek (TD-1614).
pub async fn confirm_with_provider(
    pool: &PgPool,
    clock: &dyn Clock,
    gateway: &dyn RefundGateway,
    refund_id: Uuid,
    unknown_grace: Duration,
) -> Result<RefundStep, RefundError> {
    let mut not_found = false;
    let (to, reason, step_result) = match gateway.refund_status(refund_id).await {
        Ok(RefundAnswer::Succeeded { .. }) => (
            RefundStatus::Succeeded,
            PROVIDER_CONFIRMED,
            RefundStep::Succeeded,
        ),
        Ok(RefundAnswer::Failed { error_code }) => {
            (RefundStatus::Failed, error_code, RefundStep::Failed)
        }
        Ok(RefundAnswer::NotFound) => {
            not_found = true;
            (RefundStatus::Failed, PROVIDER_NOT_FOUND, RefundStep::Failed)
        }
        Ok(RefundAnswer::Accepted { .. }) => return Ok(RefundStep::Accepted),
        Err(e) => {
            tracing::warn!(refund_id = %refund_id, error = %e, "refund_status_question_failed");
            return Ok(RefundStep::Unknown);
        }
    };
    let grace_secs = unknown_grace.as_secs_f64();
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let context = worker_context(correlation_id);
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            if not_found {
                // Proyeksi dikunci dulu: dispatch putaran baru menunggu sampai keputusan ini selesai.
                let recent = repo::lock_with_recent_dispatch(&mut *conn, refund_id, grace_secs)
                    .await
                    .map_err(|e| Fail::from(db_error(&e)))?
                    .ok_or(Fail::Skip)?;
                if recent {
                    return Err(Fail::Pending);
                }
            }
            let facts = repo::refund_facts(&mut *conn, refund_id)
                .await
                .map_err(|e| Fail::from(db_error(&e)))?
                .ok_or(Fail::Skip)?;
            let step = advance(&mut *conn, refund_id, to, Some(reason), correlation_id).await?;
            let notice =
                notify_outcome(&mut *conn, refund_id, facts.patient_order_id, &step, now).await?;
            let mut event = refund_event(
                Actor::system(),
                &context,
                facts.partner_id,
                refund_id,
                Some(step.version),
                if to == RefundStatus::Succeeded {
                    "refund_succeeded"
                } else {
                    "refund_failed"
                },
                status_change(step.from, to)?,
                Some(reason),
            )?;
            if let Some(n) = notice {
                event = event.change(n);
            }
            Ok(((), vec![event]))
        })
    })
    .await;
    if matches!(result, Err(AuditedTxError::Work(Fail::Pending))) {
        return Ok(RefundStep::Unknown);
    }
    Ok(match finish(result)? {
        Some(()) => step_result,
        None => RefundStep::Skipped,
    })
}

/// Keuangan memproses ulang refund "Gagal" (AB-32, US-808 AC2): "Gagal" → "Diproses" oleh pelaku `finance_account_id`
/// dengan alasan `finance_requeue`; eksekusi berikutnya memakai kunci idempotensi yang sama (ADR-015 butir 6). Refund
/// "Perlu dicek" tidak dapat diproses ulang (AB-35: status penyedia harus diketahui lebih dulu; transisi tidak ada).
/// `Ok(false)` = refund tidak ada atau tidak "Gagal" (tanpa efek). Pemanggil (endpoint Back Office) menegakkan peran
/// Keuangan dan menyusun `actor` serta `context` dari prinsipalnya.
pub async fn requeue_failed_refund(
    pool: &PgPool,
    clock: &dyn Clock,
    refund_id: Uuid,
    finance_account_id: Uuid,
    actor: Actor,
    context: AuditContext,
    correlation_id: CorrelationId,
) -> Result<bool, RefundError> {
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let facts = repo::refund_facts(&mut *conn, refund_id)
                .await
                .map_err(|e| Fail::from(db_error(&e)))?
                .ok_or(Fail::Skip)?;
            let mut store = RefundStatusStore {
                conn: &mut *conn,
                refund_id,
                actor: StatusActor::Finance(finance_account_id),
                reason_code: Some(FINANCE_REQUEUE),
                correlation_id,
            };
            // Hanya "Gagal" → "Diproses": status lain (termasuk "Perlu dicek") tidak diproses ulang.
            let current = status_flow::StatusStore::current(&mut store)
                .await
                .map_err(|e| Fail::from(tx_error(e)))?;
            if current.map(|c| c.status) != Some(RefundStatus::Failed) {
                return Err(Fail::Skip);
            }
            let step =
                match status_flow::transition(&mut store, &RefundRules, RefundStatus::Processing)
                    .await
                {
                    Ok(step) => step,
                    Err(
                        status_flow::TransitionError::NotAllowed { .. }
                        | status_flow::TransitionError::Contended,
                    ) => return Err(Fail::Skip),
                    Err(status_flow::TransitionError::Store(s)) => return Err(tx_error(s).into()),
                    Err(_) => return Err(RefundError::Internal("refund_transition").into()),
                };
            let event = refund_event(
                actor,
                &context,
                facts.partner_id,
                refund_id,
                Some(step.version),
                "refund_requeued",
                status_change(step.from, RefundStatus::Processing)?,
                Some(FINANCE_REQUEUE),
            )?;
            Ok(((), vec![event]))
        })
    })
    .await;
    Ok(finish(result)?.is_some())
}

/// PB-19 dari parameter bisnis pada `now` (jam atau hari; gagal-tertutup bila belum ada nilai atau satuannya lain).
async fn pb_19(pool: &PgPool, now: OffsetDateTime) -> Result<Option<time::Duration>, RefundError> {
    let key = ParameterKey::new("pb_19", "").ok_or(RefundError::Internal("pb_19_key"))?;
    let mut conn = pool.acquire().await.map_err(|_| RefundError::Database)?;
    let Some(v) = platform::business_parameter_at(&mut conn, key, now)
        .await
        .map_err(|_| RefundError::Database)?
    else {
        tracing::error!("pb_19_missing");
        return Ok(None);
    };
    let secs = match v.unit {
        ParameterUnit::Hour => 3_600,
        ParameterUnit::Day => 86_400,
        _ => {
            tracing::error!("pb_19_unit_invalid");
            return Ok(None);
        }
    };
    Ok((v.value > 0)
        .then(|| v.value.checked_mul(secs))
        .flatten()
        .map(time::Duration::seconds))
}

/// Menandai refund "Diproses" yang lebih tua dari PB-19 sebagai "Perlu dicek" (AB-35, US-808 AC4), paling banyak
/// `batch`. Mengembalikan jumlah yang ditandai.
pub async fn flag_stale_refunds(
    pool: &PgPool,
    clock: &dyn Clock,
    batch: i64,
) -> Result<usize, RefundError> {
    let now = clock.now();
    let Some(limit) = pb_19(pool, now).await? else {
        return Ok(0);
    };
    let Some(before) = now.checked_sub(limit) else {
        return Ok(0);
    };
    let ids = repo::stale_processing(pool, before, batch)
        .await
        .map_err(|e| db_error(&e))?;
    let mut flagged = 0;
    for refund_id in ids {
        let correlation_id = CorrelationId::new();
        let context = worker_context(correlation_id);
        let result = in_audited_tx(pool, clock, move |conn| {
            Box::pin(async move {
                let facts = repo::refund_facts(&mut *conn, refund_id)
                    .await
                    .map_err(|e| Fail::from(db_error(&e)))?
                    .ok_or(Fail::Skip)?;
                let step = advance(
                    &mut *conn,
                    refund_id,
                    RefundStatus::NeedsReview,
                    Some(PB_19_ELAPSED),
                    correlation_id,
                )
                .await?;
                let event = refund_event(
                    Actor::system(),
                    &context,
                    facts.partner_id,
                    refund_id,
                    Some(step.version),
                    "refund_needs_review",
                    status_change(step.from, RefundStatus::NeedsReview)?,
                    Some(PB_19_ELAPSED),
                )?;
                Ok(((), vec![event]))
            })
        })
        .await;
        match finish(result) {
            Ok(Some(())) => flagged += 1,
            Ok(None) => {}
            Err(e) => tracing::warn!(refund_id = %refund_id, error = %e, "refund_flag_failed"),
        }
    }
    Ok(flagged)
}

/// Satu putaran mesin refund pada jam `clock`: tandai yang melewati PB-19, kirim yang siap, lalu tanyakan status yang
/// sudah dikirim atau "Perlu dicek". Tanpa `gateway` hanya penandaan PB-19 yang berjalan (Keuangan menangani manual).
/// Galat hanya untuk kegagalan sebelum refund diproses; kegagalan satu refund masuk [`RefundSweepReport::failed`].
pub async fn sweep_refunds(
    pool: &PgPool,
    clock: &dyn Clock,
    gateway: Option<&dyn RefundGateway>,
    settings: RefundSettings,
) -> Result<RefundSweepReport, RefundError> {
    let batch = settings.batch;
    let mut report = RefundSweepReport {
        flagged: flag_stale_refunds(pool, clock, batch).await?,
        ..RefundSweepReport::default()
    };
    // Eskalasi klaim melewati PB-05 (US-807 AC5) berjalan dengan atau tanpa penyedia; galatnya tidak menghentikan putaran.
    match super::claim_decision::escalate_overdue_claims(pool, clock, batch).await {
        Ok(n) => report.escalated = n,
        Err(e) => tracing::warn!(error = %e, "refund_claim_escalation_round_failed"),
    }
    // RF-14 sesudah PB-16 habis (US-802 AC3) berjalan dengan atau tanpa penyedia; galatnya tidak menghentikan putaran.
    // Dibuat sebelum pengiriman agar refund baru ikut dikirim di putaran yang sama.
    match super::refund_unconfirmed::refund_overdue_amount_mismatch(pool, clock, batch).await {
        Ok(n) => report.amount_mismatch_refunded = n,
        Err(e) => tracing::warn!(error = %e, "refund_amount_mismatch_round_failed"),
    }
    // Notifikasi tertunda (TD-1905) berjalan dengan atau tanpa penyedia; galatnya tidak menghentikan putaran.
    match retry_refund_notifications(
        pool,
        clock,
        u16::try_from(batch).unwrap_or(platform_jobs::MAX_BATCH_SIZE),
    )
    .await
    {
        Ok(r) => report.notified = r.succeeded,
        Err(e) => tracing::warn!(error = %e, "refund_notification_round_failed"),
    }
    let Some(gateway) = gateway else {
        return Ok(report);
    };
    for refund_id in repo::pending_dispatch(pool, batch)
        .await
        .map_err(|e| db_error(&e))?
    {
        match execute_refund(pool, clock, gateway, refund_id).await {
            Ok(RefundStep::Skipped) => {}
            Ok(RefundStep::Succeeded | RefundStep::Failed) => {
                report.dispatched += 1;
                report.settled += 1;
            }
            Ok(_) => report.dispatched += 1,
            Err(e) => {
                tracing::warn!(refund_id = %refund_id, error = %e, "refund_execution_failed");
                report.failed += 1;
            }
        }
    }
    for refund_id in repo::awaiting_confirmation(pool, settings.unknown_grace.as_secs_f64(), batch)
        .await
        .map_err(|e| db_error(&e))?
    {
        match confirm_with_provider(pool, clock, gateway, refund_id, settings.unknown_grace).await {
            Ok(RefundStep::Succeeded | RefundStep::Failed) => report.settled += 1,
            Ok(_) => {}
            Err(e) => {
                tracing::warn!(refund_id = %refund_id, error = %e, "refund_confirmation_failed");
                report.failed += 1;
            }
        }
    }
    Ok(report)
}

/// Perulangan pekerja refund sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_refund_executor(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    gateway: Option<Arc<dyn RefundGateway>>,
    settings: RefundSettings,
) {
    loop {
        match sweep_refunds(&pool, clock.as_ref(), gateway.as_deref(), settings).await {
            Ok(r)
                if r.flagged > 0
                    || r.dispatched > 0
                    || r.settled > 0
                    || r.failed > 0
                    || r.notified > 0
                    || r.escalated > 0
                    || r.amount_mismatch_refunded > 0 =>
            {
                tracing::info!(
                    flagged = r.flagged,
                    dispatched = r.dispatched,
                    settled = r.settled,
                    failed = r.failed,
                    notified = r.notified,
                    escalated = r.escalated,
                    amount_mismatch_refunded = r.amount_mismatch_refunded,
                    "refund_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "refund_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}
