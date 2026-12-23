//! Job acuan retensi `consultation_unpaid` untuk pesanan konsultasi yang kedaluwarsa tanpa pernah dibayar (ADR-038
//! butir 5, KEPUTUSAN-2286; TD-1301, TD-1315). Modul kritis T1 (kunci data, retensi).
//!
//! Pesanan yang dibatalkan pasien sebelum bayar sudah mendapat acuan di transaksi pembatalannya (`consultation_cancel`).
//! Pesanan "Kedaluwarsa" tidak, karena `expired → confirmed` masih mungkin sampai batas konfirmasi `B` (dana terlambat,
//! US-802 AC5, ADR-038 butir 3.4); acuan sekali-isi yang ditulis lebih awal akan menolak konfirmasi itu. Karena
//! `B ≤ scheduled_end_at` (butir 3.1), sejak `scheduled_end_at ≤ now` konfirmasi terlambat mustahil dan acuan aman ditulis.
//!
//! Pekerja (`rs-backend worker`) menyapu pesanan konsultasi "Kedaluwarsa" per halaman (kunci `(updated_at, id)` proyeksi
//! status), menyaring yang sesinya sudah berakhir dan DEK-nya belum beracuan (`consultation::api`), lalu per pesanan satu
//! transaksi:
//! 1. proyeksi status dikunci `FOR UPDATE SKIP LOCKED` (urutan kunci butir 3.2: pesanan dulu, sama dengan penerima
//!    pembayaran); sedang dipegang transaksi lain (misalnya penerima notifikasi) atau bukan lagi "Kedaluwarsa" = dilewati
//!    tanpa tulis, diambil putaran berikutnya;
//! 2. jam dibaca **sesudah** kunci; di bawah kunci diperiksa ulang: tidak ada tangkapan dana (`payment::api`), sesi sudah
//!    berakhir (`scheduled_end_at ≤ now`);
//! 3. acuan `consultation_unpaid` ditulis untuk DEK sesi yang belum beracuan (biasanya keduanya) dengan waktu event
//!    "Kedaluwarsa" sebagai acuan (butir 5: "acuan = waktu event status akhir itu").
//!
//! Tidak ada pemusnahan di sini: lama retensi `consultation_unpaid` `[TIDAK DIKETAHUI]` (KEPUTUSAN-2027, TD-1202), dan
//! pemusnahan hanya oleh `rs_privacy_worker` (ADR-013 butir 5). Bukan aksi sensitif yang diaudit tersendiri (acuan
//! pembatalan juga ditulis tanpa event terpisah): transaksi biasa. Tanpa ID pasien, isi keluhan, atau nominal di log.
//!
//! Keselarasan dengan dana terlambat (TD-1315): dana yang masuk sebelum acuan ditulis memegang kunci pesanan lebih dulu
//! (job melewatinya) atau menunggu kunci job lalu menilai ulang di bawah kunci; karena acuan hanya ditulis sesudah
//! `scheduled_end_at ≥ B`, dana itu sudah `late_unavailable` menurut pemeriksaan waktu butir 3.4 langkah 5 dengan atau
//! tanpa acuan. Dana sebelum `B` tidak pernah bertemu acuan buatan job ini, sehingga US-802 AC5 tetap berlaku.

use super::consultation_repo as crepo;
use super::error::OrderingError;
use super::repo::{self, RepoError};
use crate::modules::consultation::api as consultation;
use crate::modules::payment::api as payment;
use foundation::{Clock, Uuid};
use sqlx::PgPool;
use std::sync::Arc;
use std::time::Duration;
use time::OffsetDateTime;

/// Pengaturan pekerja acuan (angka teknis, bukan parameter bisnis).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnpaidAnchorSettings {
    /// Jeda antar-putaran. Acuan dapat terlambat paling lama selama jeda ini; tidak ada pemusnahan yang menunggu.
    pub interval: Duration,
    /// Pesanan per halaman pemindaian.
    pub page: i64,
}

impl UnpaidAnchorSettings {
    /// Satu putaran per 15 menit, 200 pesanan per halaman.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(900),
        page: 200,
    };
}

/// Hasil satu putaran.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UnpaidAnchorReport {
    /// Pesanan yang acuannya ditulis.
    pub anchored: usize,
    /// Pesanan yang dilewati di bawah kunci (sedang dipegang, status berubah, ada tangkapan, sesi belum berakhir).
    pub skipped: usize,
    /// Pesanan yang gagal diproses (dicoba lagi putaran berikutnya).
    pub failed: usize,
}

fn db_err(stage: &'static str) -> impl FnOnce(sqlx::Error) -> OrderingError {
    move |e| {
        tracing::warn!(
            stage,
            kind = repo::db_error_kind(&e),
            sqlstate = %repo::db_sqlstate(&e),
            "consultation_unpaid_anchor_db_failed"
        );
        OrderingError::Database
    }
}

fn repo_err(e: RepoError) -> OrderingError {
    match e {
        RepoError::Unavailable => OrderingError::Database,
        _ => OrderingError::Internal("consultation_unpaid_anchor_row"),
    }
}

fn consultation_err(e: consultation::ConsultationError) -> OrderingError {
    match e {
        consultation::ConsultationError::Database => OrderingError::Database,
        consultation::ConsultationError::Internal(w) => OrderingError::Internal(w),
    }
}

/// Keputusan satu pesanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Decision {
    Anchored,
    Skipped,
}

/// Satu pesanan `order_id` di bawah kunci (lihat dokumentasi modul).
async fn anchor_order(
    pool: &PgPool,
    clock: &dyn Clock,
    order_id: Uuid,
) -> Result<Decision, OrderingError> {
    let mut tx = pool.begin().await.map_err(db_err("anchor_begin"))?;
    let Some(expired_at) = crepo::lock_expired_consultation_skip_locked(&mut tx, order_id)
        .await
        .map_err(repo_err)?
    else {
        return Ok(Decision::Skipped);
    };
    // Jam sesudah kunci pesanan didapat.
    let now = clock.now();
    if payment::patient_order_has_capture_in_tx(&mut tx, order_id)
        .await
        .map_err(|_| OrderingError::Database)?
    {
        // "Kedaluwarsa" dengan tangkapan melanggar penjaga Terkonfirmasi-butuh-tangkapan; tidak pernah diberi acuan.
        tracing::error!(patient_order_id = %order_id, "consultation_expired_with_capture");
        return Ok(Decision::Skipped);
    }
    let session = consultation::session_of_order(&mut tx, order_id)
        .await
        .map_err(consultation_err)?
        .ok_or(OrderingError::Internal("session_missing"))?;
    if session.scheduled_end_at > now {
        return Ok(Decision::Skipped);
    }
    let written =
        consultation::write_missing_unpaid_retention_anchors_in_tx(&mut tx, &session, expired_at)
            .await
            .map_err(consultation_err)?;
    if written == 0 {
        return Ok(Decision::Skipped);
    }
    tx.commit().await.map_err(db_err("anchor_commit"))?;
    Ok(Decision::Anchored)
}

/// Satu putaran pada jam `clock`: semua pesanan konsultasi "Kedaluwarsa" dipindai per `page`. Galat hanya untuk
/// kegagalan pemindaian (database tidak tersedia); kegagalan satu pesanan dicatat di [`UnpaidAnchorReport::failed`].
pub async fn sweep_consultation_unpaid_anchors(
    pool: &PgPool,
    clock: &dyn Clock,
    page: i64,
) -> Result<UnpaidAnchorReport, OrderingError> {
    let page = page.max(1);
    let now = clock.now();
    let mut report = UnpaidAnchorReport::default();
    let mut after: Option<(OffsetDateTime, Uuid)> = None;
    loop {
        let rows = crepo::expired_consultation_orders(pool, after, page)
            .await
            .map_err(repo_err)?;
        let Some(last) = rows.last() else { break };
        after = Some((last.updated_at, last.order_id));
        let full = i64::try_from(rows.len()).unwrap_or(i64::MAX) >= page;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.order_id).collect();
        let due = {
            let mut conn = pool.acquire().await.map_err(db_err("scan_acquire"))?;
            consultation::unpaid_anchor_due(&mut conn, &ids, now)
                .await
                .map_err(consultation_err)?
        };
        for order_id in due {
            match anchor_order(pool, clock, order_id).await {
                Ok(Decision::Anchored) => report.anchored += 1,
                Ok(Decision::Skipped) => report.skipped += 1,
                Err(e) => {
                    tracing::warn!(patient_order_id = %order_id, error = %e, "consultation_unpaid_anchor_failed");
                    report.failed += 1;
                }
            }
        }
        if !full {
            break;
        }
    }
    Ok(report)
}

/// Perulangan pekerja acuan sampai proses berhenti; galat putaran hanya dicatat.
pub async fn run_consultation_unpaid_anchors(
    pool: PgPool,
    clock: Arc<dyn Clock>,
    settings: UnpaidAnchorSettings,
) {
    loop {
        match sweep_consultation_unpaid_anchors(&pool, clock.as_ref(), settings.page).await {
            Ok(r) if r.anchored > 0 || r.skipped > 0 || r.failed > 0 => {
                tracing::info!(
                    anchored = r.anchored,
                    skipped = r.skipped,
                    failed = r.failed,
                    "consultation_unpaid_anchor_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "consultation_unpaid_anchor_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}
