//! Rekonsiliasi harian pembayaran korporat (CR-057 Paket 5; US-1924 AC1, AC2, AC4; ADR-015 butir 8 dan 9, ADR-036
//! butir 8). Modul kritis T1 (pembayaran).
//!
//! Satu putaran ([`run`]):
//! 1. kandidat cek status: percobaan penyedia yang terpasang yang belum final (`created`, `instruction_issued`, atau
//!    `expired`/`cancelled` dalam [`EXPIRED_LOOKBACK`]) dan belum punya penerimaan;
//! 2. cek status ke penyedia per kandidat lewat `payment::api::check_payment_status`, tanpa transaksi database terbuka
//!    (KEPUTUSAN-125). Dana yang dinyatakan dibayar diserahkan ke penerima kanal korporat yang sama dengan notifikasi
//!    (`gateway_payment_sink`, US-1922): satu penerimaan per percobaan, sehingga notifikasi yang datang sesudahnya, atau
//!    putaran lain yang berjalan bersamaan, tidak melunasi dua kali (AC2). Dana tanpa notifikasi selalu peringatan tinggi
//!    (ADR-036 butir 8);
//! 3. tangkapan pada periode putaran: biaya aktual penyedia ([`ActualFeeSource`]) dibandingkan dengan biaya terkunci
//!    percobaan; selisih hanya ditandai, tagihan HR dan bagian klinik tidak berubah (AC4);
//! 4. satu transaksi beraudit menulis putaran dan semua item (kelas T) bersama E-08.
//!
//! Peringatan untuk temuan `warning`/`high` = baris laporan yang dibaca Keuangan di Back Office ditambah log aplikasi
//! tingkat `error` untuk pemantauan. Saluran peringatan ke Super Admin di luar laporan `[TIDAK DIKETAHUI]` (usulan TD).
//!
//! Belum dibangun (seam): perbandingan laporan split (AC3; sumber laporan `[TIDAK DIKETAHUI]`, PT-36) dan pencocokan
//! tangkapan dengan jurnal (jurnal pelunasan korporat belum diposting, TD-130/TD-131); keduanya dinyatakan di laporan
//! (`SPLIT_REPORT_AVAILABLE`, `JOURNAL_MATCHING_AVAILABLE`).
//!
//! Tidak ada kunci tunggal: dua putaran bersamaan aman karena penerima kanal idempoten per percobaan, dan putaran
//! terjadwal ganda untuk tanggal yang sama ditolak UQ parsial (yang kalah tidak tercatat).

use super::gateway_payment_config::CorporatePayments;
use super::gateway_payment_sink::Applied;
use super::reconciliation_domain::{
    CheckKind, EXPIRED_LOOKBACK, Finding, MAX_CAPTURE_CHECKS, MAX_STATUS_CHECKS, Severity,
    TriggerKind, fee_finding, locked_fee, period, settlement_finding,
};
use super::reconciliation_repo::{self as repo, NewItem, NewRun, SCHEDULED_RUN_UNIQUE};
use crate::modules::corporate::error::CorporateError;
use crate::modules::payment::api::{
    self as payment_api, GatewayFuture, GatewayOrderRef, QRIS_METHOD_CODE, StatusCheck,
    check_payment_status,
};
use audit::{
    Actor, AuditContext, AuditEvent, AuditedTxError, Code, EventCode, FieldChange, FieldRule,
    ObjectPolicy, ObjectRef, Outcome, Source, SourceComponent, Value, in_audited_tx,
};
use authz::Principal;
use foundation::{Clock, CorrelationId, Idr, Uuid, new_id};
use sqlx::PgPool;
use std::fmt;
use std::sync::Arc;
use time::Date;

/// Pola rute (security log; bukan URL berisi ID).
pub(super) const RUN_ROUTE: &str = "/backoffice/v1/corporate-payment-reconciliations";

/// Kebijakan objek audit putaran rekonsiliasi (lintas perusahaan; tanpa data pribadi dan tanpa referensi DOKU).
pub(in crate::modules::corporate) static RUN_POLICY: ObjectPolicy = ObjectPolicy::non_clinical(
    "b2b_payment_reconciliation_run",
    &[
        FieldRule::value("trigger_kind"),
        FieldRule::value("gateway_provider"),
        FieldRule::value("checked_attempt_count"),
        FieldRule::value("checked_capture_count"),
        FieldRule::value("warning_count"),
        FieldRule::value("high_count"),
        FieldRule::value("truncated"),
    ],
);

// ---------------------------------------------------------------------------------------------------------- biaya

/// Tangkapan yang biayanya dibandingkan (AC4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureFee {
    /// Referensi percobaan di penyedia (`KP-`).
    pub payment_ref: GatewayOrderRef,
    /// Kode metode.
    pub method_code: String,
    /// Biaya terkunci: biaya metode yang dibayar HR (non-QRIS) atau potongan MDR QRIS dari bagian klinik.
    pub locked_fee: Idr,
}

/// Sumber biaya aktual penyedia per transaksi (ADR-015 butir 8: dicatat terpisah dari tarif). `Ok(None)` = belum
/// tersedia. Sumber laporan DOKU `[TIDAK DIKETAHUI]` (PT-36).
pub trait ActualFeeSource: Send + Sync {
    /// Biaya aktual untuk tangkapan `capture`.
    fn actual_fee<'a>(&'a self, capture: &'a CaptureFee) -> GatewayFuture<'a, Option<Idr>>;
}

/// Sumber laporan biaya DOKU belum diketahui (PT-36): selalu `None` (`fee_unavailable`), tanpa menebak.
#[derive(Debug, Clone, Copy, Default)]
pub struct UnknownFeeSource;

impl ActualFeeSource for UnknownFeeSource {
    fn actual_fee<'a>(&'a self, _capture: &'a CaptureFee) -> GatewayFuture<'a, Option<Idr>> {
        Box::pin(async { Ok(None) })
    }
}

/// DOKU tiruan (KEPUTUSAN-1773): memotong biaya persis sebesar tarif terkunci, sehingga laporan demo menampilkan
/// pembandingan tanpa angka karangan. Bukan biaya DOKU sungguhan.
#[derive(Debug, Clone, Copy, Default)]
pub struct SimulatedFeeSource;

impl ActualFeeSource for SimulatedFeeSource {
    fn actual_fee<'a>(&'a self, capture: &'a CaptureFee) -> GatewayFuture<'a, Option<Idr>> {
        let fee = capture.locked_fee;
        Box::pin(async move { Ok(Some(fee)) })
    }
}

// ---------------------------------------------------------------------------------------------------------- putaran

/// Galat putaran (pesan statis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconciliationError {
    /// Database tidak tersedia; putaran tidak tercatat (dicoba lagi pada putaran berikutnya).
    Unavailable,
    /// Data tidak sah atau event audit ditolak.
    Invalid(&'static str),
}

impl fmt::Display for ReconciliationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable => f.write_str("rekonsiliasi tidak dapat dicatat"),
            Self::Invalid(what) => write!(f, "rekonsiliasi tidak sah: {what}"),
        }
    }
}

/// Ringkasan putaran yang tercatat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunSummary {
    /// ID putaran.
    pub id: Uuid,
    /// Tanggal bisnis (WIB).
    pub business_date: Date,
    /// Percobaan yang dicek status.
    pub checked_attempt_count: i32,
    /// Tangkapan yang dibandingkan biayanya.
    pub checked_capture_count: i32,
    /// Temuan tingkat `warning`.
    pub warning_count: i32,
    /// Temuan tingkat `high`.
    pub high_count: i32,
}

/// Pelaku putaran.
pub(super) enum RunBy {
    /// Job harian.
    System,
    /// Keuangan dari Back Office.
    Admin {
        account_id: Uuid,
        actor: Actor,
        context: AuditContext,
    },
}

/// Satu item hasil pemeriksaan sebelum ditulis.
struct Checked {
    attempt_id: Uuid,
    b2b_invoice_id: Uuid,
    corporate_client_id: Uuid,
    check_kind: CheckKind,
    attempt_status: String,
    gateway_status: Option<&'static str>,
    gateway_amount_idr: Option<i64>,
    finding: Finding,
    locked_fee_idr: Option<i64>,
    actual_fee_idr: Option<i64>,
}

/// Hasil penulisan.
enum Fail {
    Db,
    AlreadyRecorded,
    Invalid(&'static str),
}

fn i32_count(n: usize) -> Result<i32, ReconciliationError> {
    i32::try_from(n).map_err(|_| ReconciliationError::Invalid("count_overflow"))
}

/// Cek status satu kandidat (tanpa transaksi terbuka) dan, bila dibayar, serahkan ke penerima kanal korporat.
async fn check_one(payments: &CorporatePayments, c: &repo::Candidate) -> Checked {
    let base = |finding: Finding, status: Option<&'static str>, amount: Option<i64>| Checked {
        attempt_id: c.id,
        b2b_invoice_id: c.b2b_invoice_id,
        corporate_client_id: c.corporate_client_id,
        check_kind: CheckKind::StatusCheck,
        attempt_status: c.status.clone(),
        gateway_status: status,
        gateway_amount_idr: amount,
        finding,
        locked_fee_idr: None,
        actual_fee_idr: None,
    };
    let Ok(payment_ref) = GatewayOrderRef::parse(&c.gateway_order_ref) else {
        tracing::error!(b2b_payment_attempt_id = %c.id, "corporate_reconciliation_reference_invalid");
        return base(Finding::StatusCheckFailed, None, None);
    };
    match check_payment_status(payments.gateway(), &payment_ref).await {
        StatusCheck::Paid(confirmed) => {
            let amount = Some(confirmed.amount().get());
            let outcome = match payments.sink().apply_detailed(&confirmed).await {
                Ok(Applied::Recorded(a)) => Some(Some(a)),
                Ok(Applied::Duplicate) => Some(None),
                Ok(Applied::Refused(_)) | Err(_) => None,
            };
            base(settlement_finding(outcome), Some("paid"), amount)
        }
        StatusCheck::NotFinal(s) => base(Finding::GatewayPending, Some(s.as_str()), None),
        StatusCheck::NotPaid(s) => base(Finding::GatewayNotPaid, Some(s.as_str()), None),
        StatusCheck::Refunded => base(Finding::GatewayRefunded, Some("refunded"), None),
        StatusCheck::PaidWithoutAmount => {
            tracing::error!(b2b_payment_attempt_id = %c.id, "corporate_reconciliation_paid_without_amount");
            base(Finding::StatusCheckFailed, None, None)
        }
        StatusCheck::Failed(e) => {
            tracing::warn!(
                b2b_payment_attempt_id = %c.id,
                error = e.as_str(),
                "corporate_reconciliation_status_check_failed"
            );
            base(Finding::StatusCheckFailed, None, None)
        }
    }
}

/// Biaya aktual satu tangkapan (AC4).
async fn check_capture(payments: &CorporatePayments, c: repo::CaptureRow) -> Checked {
    let locked = locked_fee(c.method_code == QRIS_METHOD_CODE, c.fee_idr, c.qris_mdr_idr);
    let actual = match GatewayOrderRef::parse(&c.gateway_order_ref) {
        Ok(payment_ref) => {
            let capture = CaptureFee {
                payment_ref,
                method_code: c.method_code.clone(),
                locked_fee: Idr::new(locked),
            };
            match payments.fee_source().actual_fee(&capture).await {
                Ok(Some(fee)) if fee.get() >= 0 => Some(fee.get()),
                Ok(_) => None,
                Err(e) => {
                    tracing::warn!(
                        b2b_payment_attempt_id = %c.attempt_id,
                        error = e.as_str(),
                        "corporate_reconciliation_fee_report_failed"
                    );
                    None
                }
            }
        }
        Err(_) => None,
    };
    Checked {
        attempt_id: c.attempt_id,
        b2b_invoice_id: c.b2b_invoice_id,
        corporate_client_id: c.corporate_client_id,
        check_kind: CheckKind::Capture,
        attempt_status: c.status,
        gateway_status: None,
        gateway_amount_idr: None,
        finding: fee_finding(locked, actual),
        locked_fee_idr: Some(locked),
        actual_fee_idr: actual,
    }
}

fn code(v: &str) -> Result<Value, Fail> {
    Value::code(v).map_err(|_| Fail::Invalid("audit_value"))
}

/// Menjalankan satu putaran. `Ok(None)` = putaran terjadwal untuk tanggal itu sudah tercatat (tanpa efek).
pub(super) async fn run(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &CorporatePayments,
    kind: TriggerKind,
    by: RunBy,
) -> Result<Option<RunSummary>, ReconciliationError> {
    let started_at = clock.now();
    let (business_date, period_start, period_end) =
        period(kind, started_at).ok_or(ReconciliationError::Invalid("period"))?;
    if kind == TriggerKind::Scheduled
        && repo::scheduled_run_exists(pool, business_date)
            .await
            .map_err(|_| ReconciliationError::Unavailable)?
    {
        return Ok(None);
    }
    let provider = payments.gateway().provider();
    let candidates = repo::candidates(
        pool,
        provider,
        started_at - EXPIRED_LOOKBACK,
        MAX_STATUS_CHECKS + 1,
    )
    .await
    .map_err(|_| ReconciliationError::Unavailable)?;
    let mut truncated = false;
    let mut checked = Vec::new();
    for c in &candidates {
        if i64::try_from(checked.len()).unwrap_or(i64::MAX) >= MAX_STATUS_CHECKS {
            truncated = true;
            break;
        }
        checked.push(check_one(payments, c).await);
    }
    let attempts = checked.len();
    let captures = repo::captures(
        pool,
        provider,
        period_start,
        period_end,
        MAX_CAPTURE_CHECKS + 1,
    )
    .await
    .map_err(|_| ReconciliationError::Unavailable)?;
    for (n, c) in captures.into_iter().enumerate() {
        if i64::try_from(n).unwrap_or(i64::MAX) >= MAX_CAPTURE_CHECKS {
            truncated = true;
            break;
        }
        checked.push(check_capture(payments, c).await);
    }
    let finished_at = clock.now();
    let count = |s: Severity| checked.iter().filter(|c| c.finding.severity() == s).count();
    let warning_count = i32_count(count(Severity::Warning))?;
    let high_count = i32_count(count(Severity::High))?;
    let checked_attempt_count = i32_count(attempts)?;
    let checked_capture_count = i32_count(checked.len() - attempts)?;
    if truncated {
        tracing::warn!("corporate_reconciliation_truncated");
    }
    let id = new_id();
    let (actor, context, created_by) = match by {
        RunBy::System => (
            Actor::system(),
            AuditContext::new(
                CorrelationId::new(),
                Source::component(SourceComponent::Worker),
            ),
            None,
        ),
        RunBy::Admin {
            account_id,
            actor,
            context,
        } => (actor, context, Some(account_id)),
    };
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let insert = repo::insert_run(
                &mut *conn,
                &NewRun {
                    id,
                    created_by,
                    trigger_kind: kind.as_str(),
                    business_date,
                    period_start,
                    period_end,
                    started_at,
                    finished_at,
                    gateway_provider: provider,
                    checked_attempt_count,
                    checked_capture_count,
                    warning_count,
                    high_count,
                    truncated,
                },
            )
            .await;
            if let Err(e) = insert {
                let taken = e
                    .as_database_error()
                    .and_then(|d| d.constraint())
                    .is_some_and(|c| c == SCHEDULED_RUN_UNIQUE);
                return Err(if taken {
                    Fail::AlreadyRecorded
                } else {
                    Fail::Db
                });
            }
            for c in &checked {
                let severity = c.finding.severity();
                repo::insert_item(
                    &mut *conn,
                    id,
                    &NewItem {
                        attempt_id: c.attempt_id,
                        b2b_invoice_id: c.b2b_invoice_id,
                        corporate_client_id: c.corporate_client_id,
                        check_kind: c.check_kind.as_str(),
                        attempt_status: &c.attempt_status,
                        gateway_status: c.gateway_status,
                        gateway_amount_idr: c.gateway_amount_idr,
                        finding: c.finding.as_str(),
                        severity: severity.as_str(),
                        locked_fee_idr: c.locked_fee_idr,
                        actual_fee_idr: c.actual_fee_idr,
                    },
                )
                .await
                .map_err(|_| Fail::Db)?;
            }
            let event = AuditEvent::new(
                EventCode::E08,
                Code::new("b2b_payment_reconciliation_recorded")
                    .map_err(|_| Fail::Invalid("audit_action"))?,
                actor,
                ObjectRef::with_uuid(&RUN_POLICY, id),
            )
            .outcome(Outcome::success())
            .context(&context)
            .change(FieldChange::new(
                "trigger_kind",
                None,
                Some(code(kind.as_str())?),
            ))
            .change(FieldChange::new(
                "gateway_provider",
                None,
                Some(code(provider)?),
            ))
            .change(FieldChange::new(
                "checked_attempt_count",
                None,
                Some(Value::Int(i64::from(checked_attempt_count))),
            ))
            .change(FieldChange::new(
                "checked_capture_count",
                None,
                Some(Value::Int(i64::from(checked_capture_count))),
            ))
            .change(FieldChange::new(
                "warning_count",
                None,
                Some(Value::Int(i64::from(warning_count))),
            ))
            .change(FieldChange::new(
                "high_count",
                None,
                Some(Value::Int(i64::from(high_count))),
            ))
            .change(FieldChange::new(
                "truncated",
                None,
                Some(Value::Bool(truncated)),
            ));
            Ok(((), vec![event]))
        })
    })
    .await;
    match result {
        Ok(()) => {}
        Err(AuditedTxError::Work(Fail::AlreadyRecorded)) => {
            tracing::info!("corporate_reconciliation_scheduled_already_recorded");
            return Ok(None);
        }
        Err(AuditedTxError::Work(Fail::Invalid(what))) => {
            return Err(ReconciliationError::Invalid(what));
        }
        Err(AuditedTxError::Work(Fail::Db) | AuditedTxError::Database { .. }) => {
            return Err(ReconciliationError::Unavailable);
        }
        Err(AuditedTxError::Audit(_)) => return Err(ReconciliationError::Invalid("audit")),
    }
    // Peringatan untuk pemantauan (tanpa nominal, referensi, atau data perusahaan).
    if high_count > 0 {
        tracing::error!(
            reconciliation_run_id = %id,
            high_count,
            warning_count,
            "corporate_reconciliation_high_findings"
        );
    } else if warning_count > 0 {
        tracing::warn!(
            reconciliation_run_id = %id,
            warning_count,
            "corporate_reconciliation_warnings"
        );
    } else {
        tracing::info!(reconciliation_run_id = %id, "corporate_reconciliation_clean");
    }
    Ok(Some(RunSummary {
        id,
        business_date,
        checked_attempt_count,
        checked_capture_count,
        warning_count,
        high_count,
    }))
}

/// Putaran terjadwal untuk kemarin WIB (job harian di `rs-backend worker`). `Ok(None)` = sudah tercatat.
pub async fn scheduled_reconciliation(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: &CorporatePayments,
) -> Result<Option<RunSummary>, ReconciliationError> {
    run(pool, clock, payments, TriggerKind::Scheduled, RunBy::System).await
}

/// Pekerja rekonsiliasi harian: setiap `poll` memeriksa apakah putaran kemarin WIB sudah tercatat, lalu menjalankannya
/// bila belum. Galat dicatat dan dicoba lagi pada putaran berikutnya (gagal-tertutup: tidak ada yang lunas tanpa cek
/// status penyedia).
pub async fn run_reconciliation_scheduler(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    payments: Arc<CorporatePayments>,
    poll: std::time::Duration,
) {
    tracing::info!("corporate_reconciliation_scheduler_starting");
    loop {
        match scheduled_reconciliation(&pool, clock.as_ref(), &payments).await {
            Ok(Some(s)) => tracing::info!(
                reconciliation_run_id = %s.id,
                "corporate_reconciliation_scheduled_recorded"
            ),
            Ok(None) => {}
            Err(e) => tracing::error!(error = %e, "corporate_reconciliation_scheduled_failed"),
        }
        tokio::time::sleep(poll).await;
    }
}

/// Putaran yang dijalankan Keuangan dari Back Office (tanggal bisnis = hari ini WIB sampai saat ini). Tanpa layanan
/// pembayaran korporat terpasang = `409` `3151` tanpa efek.
pub(super) async fn manual(
    pool: &PgPool,
    clock: &dyn Clock,
    payments: Option<&CorporatePayments>,
    principal: &Principal,
) -> Result<RunSummary, CorporateError> {
    let Some(payments) = payments else {
        return Err(CorporateError::PaymentNotReady);
    };
    let by = RunBy::Admin {
        account_id: principal.account_id(),
        actor: super::payment::actor(principal)?,
        context: super::payment::context(principal, RUN_ROUTE)?,
    };
    match run(pool, clock, payments, TriggerKind::Manual, by).await {
        Ok(Some(s)) => Ok(s),
        Ok(None) => Err(CorporateError::Internal("manual_run_not_recorded")),
        Err(ReconciliationError::Unavailable) => Err(CorporateError::Database),
        Err(ReconciliationError::Invalid(what)) => {
            tracing::error!(error = what, "corporate_reconciliation_manual_failed");
            Err(CorporateError::Internal("reconciliation_invalid"))
        }
    }
}

/// Banyak putaran di daftar Keuangan (terbaru dulu; ±satu bulan putaran harian ditambah putaran manual).
pub(super) const LIST_LIMIT: i64 = 60;

/// Putaran terbaru dulu.
pub(super) async fn list(pool: &PgPool) -> Result<Vec<repo::RunRow>, CorporateError> {
    repo::latest_runs(pool, LIST_LIMIT)
        .await
        .map_err(|_| CorporateError::Database)
}

/// Temuan satu putaran beserta nama metode dari tarif terkunci percobaannya (TD-2502).
pub(super) struct DetailItem {
    pub(super) row: repo::ItemRow,
    pub(super) method_name: String,
}

/// Putaran dan temuannya; `404` bila tidak ada. Nama metode = `display_name` tarif terkunci percobaan (nama yang dilihat
/// HR saat memilih, sama dengan tampilan percobaan pembayaran korporat dan bukti bayar; TD-1741, KEPUTUSAN-3541), dibaca
/// sekaligus lewat api modul pembayaran. FK menjamin tarifnya ada; tarif yang tidak ditemukan = data tidak konsisten,
/// galat internal (tidak menebak dari kode metode).
pub(super) async fn detail(
    pool: &PgPool,
    id: Uuid,
) -> Result<(repo::RunRow, Vec<DetailItem>), CorporateError> {
    let run = repo::run_by_id(pool, id)
        .await
        .map_err(|_| CorporateError::Database)?
        .ok_or(CorporateError::NotFound)?;
    let items = repo::items(pool, id)
        .await
        .map_err(|_| CorporateError::Database)?;
    let mut fee_ids: Vec<Uuid> = items.iter().map(|i| i.payment_method_fee_id).collect();
    fee_ids.sort_unstable();
    fee_ids.dedup();
    let names = payment_api::locked_method_display_names(pool, &fee_ids)
        .await
        .map_err(|_| CorporateError::Database)?;
    let items = items
        .into_iter()
        .map(|row| {
            let method_name = names
                .get(&row.payment_method_fee_id)
                .cloned()
                .ok_or(CorporateError::Internal("locked_fee_missing"))?;
            Ok(DetailItem { row, method_name })
        })
        .collect::<Result<_, CorporateError>>()?;
    Ok((run, items))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1924 AC4 (DOKU tiruan memotong biaya persis tarif; sumber DOKU sungguhan belum diketahui, PT-36)
    #[tokio::test]
    async fn fee_sources_never_guess() {
        let capture = CaptureFee {
            payment_ref: GatewayOrderRef::parse("KP-270301-5M8RTQ").unwrap(),
            method_code: "QRIS".into(),
            locked_fee: Idr::new(8_547),
        };
        assert_eq!(UnknownFeeSource.actual_fee(&capture).await, Ok(None));
        assert_eq!(
            SimulatedFeeSource.actual_fee(&capture).await,
            Ok(Some(Idr::new(8_547)))
        );
    }

    #[test]
    fn audit_policy_is_valid_and_has_no_gateway_references() {
        assert!(RUN_POLICY.validate().is_ok());
        let names: Vec<&str> = RUN_POLICY.fields().iter().map(|f| f.name()).collect();
        for banned in ["gateway_order_ref", "gateway_transaction_ref", "amount_idr"] {
            assert!(!names.contains(&banned), "{banned}");
        }
    }
}
