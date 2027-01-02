//! Refund dana pasien yang tidak menjadi pembayaran pesanan: RF-12 pembayaran ganda, RF-13 dana sesudah pesanan
//! kedaluwarsa tanpa slot/stok, RF-14 nominal berbeda (US-806 AC1/AC2, US-802 AC3/AC5/AC6; PRD §3.5, AB-34, AB-36;
//! ADR-015 butir 6, ADR-004). Modul kritis T1 (refund).
//!
//! - RF-12 dan RF-13 dibuat **otomatis** oleh penerima notifikasi pasien (`patient_payment_sink`) di transaksi yang sama
//!   dengan pencatatan dananya, sehingga notifikasi berulang tidak pernah membuat refund kedua (satu penerimaan per
//!   percobaan dan satu refund per penerimaan, keduanya UQ DB).
//! - RF-14 dibuat Keuangan dari antrean dana pasien (`refund_queue::create_refund`) dalam PB-16, atau **otomatis** oleh
//!   pekerja refund sesudah PB-16 habis ([`refund_overdue_amount_mismatch`]). Keuangan juga dapat membuat refund RF-12
//!   dan RF-13 atas dana yang tercatat sebelum pembuatan otomatis ada (kasus selalu diturunkan dari hasil penilaian dana,
//!   bukan dari masukan klien).
//!
//! Setiap pembuatan mengunci proyeksi status pesanan lebih dulu (urutan kunci sama dengan penerima notifikasi), lalu
//! memeriksa refund penerimaan itu di bawah kunci; Keuangan dan pekerja yang berjalan bersamaan menghasilkan tepat satu
//! refund. Nominal = seluruh dana diterima, kelompok penyebab platform, tanpa kewajiban rekanan
//! (`refund_domain::plan_unconfirmed_receipt`); penjaga DB `fn_refund_guard` menegakkan kasus per hasil penilaian dan
//! nominal penuh (migrasi 20270102420000).
//!
//! Pemberitahuan Super Admin saat PB-16 habis (US-802 AC3) belum punya kanal: dicatat di application log tanpa nominal
//! atau data pasien sampai kejadian email admin dibangun (`TD-2908`).

use super::claim_domain::{WIB, WORKDAY_LOOKAHEAD_DAYS, decision_due_at};
use super::refund::{
    RefundCreated, RefundError, UnconfirmedReceiptRefund, create_unconfirmed_receipt_refund_in_tx,
};
use super::refund_domain::{RefundCase, plan_unconfirmed_receipt};
use super::refund_repo::{self as repo, UnconfirmedReceiptRow};
use crate::modules::ordering::api as ordering;
use crate::modules::platform::api::{self as platform, ParameterKey, ParameterUnit};
use audit::{Actor, AuditContext, AuditedTxError, Source, SourceComponent, in_audited_tx};
use foundation::{Clock, CorrelationId, Uuid};
use sqlx::{PgConnection, PgPool};
use time::{Duration, OffsetDateTime};

/// Mengunci proyeksi status pesanan `order_id` (`FOR UPDATE`, lewat modul `ordering`; kunci yang sama dengan penerima
/// notifikasi) dan mengembalikan rekanan pesanan. `None` = pesanan tidak ada.
pub(super) async fn lock_order_partner(
    conn: &mut PgConnection,
    order_id: Uuid,
) -> Result<Option<Uuid>, RefundError> {
    ordering::lock_order_partner_in_tx(conn, order_id)
        .await
        .map_err(|e| match e {
            ordering::OrderingError::Database => RefundError::Database,
            _ => RefundError::Internal("order_lock"),
        })
}

/// Hasil pembuatan refund atas satu penerimaan dana.
#[derive(Debug)]
pub(super) enum ReceiptRefund {
    /// Refund baru beserta event E-08 untuk ditulis di transaksi pemanggil.
    Created(RefundCreated),
    /// Penerimaan sudah punya refund; tanpa efek.
    Exists,
}

/// Membuat refund RF-12/RF-13/RF-14 untuk penerimaan `receipt` di transaksi pemanggil, yang **sudah** mengunci
/// proyeksi status pesanannya. Refund yang sudah ada (dibaca ulang di bawah kunci) = [`ReceiptRefund::Exists`].
/// `created_by` `None` = sistem.
#[allow(clippy::too_many_arguments)] // satu refund lengkap: penerimaan, rekanan, pembuat, pelaku, konteks, jam
pub(super) async fn refund_receipt_in_tx(
    conn: &mut PgConnection,
    receipt_id: Uuid,
    partner_id: Uuid,
    created_by: Option<Uuid>,
    audit_actor: Actor,
    correlation_id: CorrelationId,
    context: &AuditContext,
    now: OffsetDateTime,
) -> Result<ReceiptRefund, RefundError> {
    let Some(row) = repo::unconfirmed_receipt(&mut *conn, receipt_id)
        .await
        .map_err(|_| RefundError::Database)?
    else {
        return Err(RefundError::Internal("receipt_missing"));
    };
    if row.refund_id.is_some() {
        return Ok(ReceiptRefund::Exists);
    }
    let case = RefundCase::for_unconfirmed_outcome(&row.outcome)
        .ok_or(RefundError::Internal("receipt_outcome"))?;
    let Some(plan) = plan_unconfirmed_receipt(row.amount_received_idr)
        .map_err(|_| RefundError::Internal("receipt_amount"))?
    else {
        return Err(RefundError::Internal("receipt_amount"));
    };
    match create_unconfirmed_receipt_refund_in_tx(
        conn,
        UnconfirmedReceiptRefund {
            case,
            order_id: row.patient_order_id,
            partner_id,
            receipt_id: row.receipt_id,
            attempt_id: row.attempt_id,
            plan,
            created_by,
            audit_actor,
        },
        correlation_id,
        context,
        now,
    )
    .await
    {
        Ok(created) => Ok(ReceiptRefund::Created(created)),
        Err(RefundError::AlreadyRefunded) => Ok(ReceiptRefund::Exists),
        Err(e) => Err(e),
    }
}

/// Penerimaan dana selain `captured` beserta refund-nya (tanpa kunci); `None` bila tidak ada atau `captured`.
pub(super) async fn unconfirmed_receipt(
    pool: &PgPool,
    receipt_id: Uuid,
) -> Result<Option<UnconfirmedReceiptRow>, RefundError> {
    let mut conn = pool.acquire().await.map_err(|_| RefundError::Database)?;
    repo::unconfirmed_receipt(&mut conn, receipt_id)
        .await
        .map_err(|_| RefundError::Database)
}

/// Batas pemeriksaan Keuangan PB-16 untuk dana yang diterima pada `received_at` (US-802 AC3; PRD §3.7: 23.59.59 WIB
/// pada hari kerja ke-N sesudah hari kejadian, hari libur tidak dihitung). `None` = PB-16 tanpa nilai berlaku, satuan
/// lain, atau kalender hari kerja yang belum mencakup jendelanya (gagal-tertutup: tidak ada refund otomatis, dicatat di
/// log; Keuangan tetap dapat membuat refund dari antrean).
pub(super) async fn pb_16_due(
    conn: &mut PgConnection,
    received_at: OffsetDateTime,
) -> Result<Option<OffsetDateTime>, RefundError> {
    let key = ParameterKey::new("pb_16", "").ok_or(RefundError::Internal("pb_16_key"))?;
    let workdays = match platform::business_parameter_at(&mut *conn, key, received_at)
        .await
        .map_err(|_| RefundError::Database)?
    {
        Some(v) if v.unit == ParameterUnit::Workday => v.value,
        Some(_) => {
            tracing::error!("pb_16_unit_invalid");
            return Ok(None);
        }
        None => {
            tracing::error!("pb_16_missing");
            return Ok(None);
        }
    };
    let day0 = received_at.to_offset(WIB).date();
    let (Some(first), Some(last)) = (
        day0.next_day(),
        day0.checked_add(Duration::days(WORKDAY_LOOKAHEAD_DAYS)),
    ) else {
        return Err(RefundError::Internal("workday_range"));
    };
    let entries = platform::workday_entries_between(&mut *conn, first, last)
        .await
        .map_err(|_| RefundError::Database)?;
    let due = decision_due_at(received_at, workdays, &entries);
    if due.is_none() {
        tracing::error!("pb_16_workday_calendar_incomplete");
    }
    Ok(due)
}

/// Refund RF-14 otomatis untuk dana bernominal berbeda yang melewati PB-16 tanpa tindakan Keuangan (US-802 AC3, PRD §3.5
/// RF-14), paling banyak `batch` per putaran. Batas dihitung dari PB-16 yang berlaku saat dana diterima; dana yang
/// batasnya belum lewat atau tidak dapat dihitung dilewati. Dibuat oleh sistem di transaksinya sendiri (kunci pesanan,
/// periksa ulang refund, E-08, pasien diberi tahu); Keuangan yang membuat refund bersamaan menang tanpa refund kedua.
/// Mengembalikan jumlah refund yang dibuat.
pub async fn refund_overdue_amount_mismatch(
    pool: &PgPool,
    clock: &dyn Clock,
    batch: i64,
) -> Result<usize, RefundError> {
    let candidates = repo::amount_mismatch_without_refund(pool, batch)
        .await
        .map_err(|_| RefundError::Database)?;
    let now = clock.now();
    let mut created = 0;
    for (receipt_id, received_at) in candidates {
        let due = {
            let mut conn = pool.acquire().await.map_err(|_| RefundError::Database)?;
            pb_16_due(&mut conn, received_at).await?
        };
        let Some(due) = due else { continue };
        if now <= due {
            continue;
        }
        match refund_overdue_one(pool, clock, receipt_id).await {
            Ok(true) => {
                created += 1;
                // US-802 AC3 "Super Admin diberi tahu": kanal email admin untuk kejadian ini belum ada (TD-2908).
                tracing::warn!(
                    payment_receipt_id = %receipt_id,
                    "rf_14_refunded_after_pb_16_super_admin_notice_pending"
                );
            }
            Ok(false) => {}
            Err(e) => tracing::warn!(
                payment_receipt_id = %receipt_id,
                error = %e,
                "rf_14_overdue_refund_failed"
            ),
        }
    }
    Ok(created)
}

/// Satu refund RF-14 otomatis; `false` bila penerimaan sudah punya refund atau pesanannya tidak dikenal.
async fn refund_overdue_one(
    pool: &PgPool,
    clock: &dyn Clock,
    receipt_id: Uuid,
) -> Result<bool, RefundError> {
    let Some(row) = unconfirmed_receipt(pool, receipt_id).await? else {
        return Ok(false);
    };
    if row.refund_id.is_some() || row.outcome != "amount_mismatch" {
        return Ok(false);
    }
    let order_id = row.patient_order_id;
    let now = clock.now();
    let correlation_id = CorrelationId::new();
    let context = AuditContext::new(correlation_id, Source::component(SourceComponent::Worker));
    let result = in_audited_tx(pool, clock, move |conn| {
        Box::pin(async move {
            let partner_id = lock_order_partner(&mut *conn, order_id)
                .await?
                .ok_or(RefundError::Internal("order_missing"))?;
            match refund_receipt_in_tx(
                &mut *conn,
                receipt_id,
                partner_id,
                None,
                Actor::system(),
                correlation_id,
                &context,
                now,
            )
            .await?
            {
                ReceiptRefund::Created(c) => Ok(((), c.events)),
                ReceiptRefund::Exists => Err(RefundError::AlreadyRefunded),
            }
        })
    })
    .await;
    match result {
        Ok(()) => Ok(true),
        Err(AuditedTxError::Work(RefundError::AlreadyRefunded)) => Ok(false),
        Err(AuditedTxError::Work(e)) => Err(e),
        Err(AuditedTxError::Audit(_)) => Err(RefundError::Internal("audit")),
        Err(AuditedTxError::Database { .. }) => Err(RefundError::Database),
    }
}
