//! Job acuan retensi `consultation_unpaid` untuk pesanan konsultasi yang kedaluwarsa tanpa pernah dibayar (ADR-038
//! butir 5, KEPUTUSAN-2286; TD-1301, TD-1315). Modul kritis T1 (kunci data, retensi).
//!
//! Pesanan yang dibatalkan pasien sebelum bayar sudah mendapat acuan di transaksi pembatalannya (`consultation_cancel`).
//! Pesanan "Kedaluwarsa" tidak, karena `expired → confirmed` masih mungkin sampai batas konfirmasi `B` (dana terlambat,
//! US-802 AC5, ADR-038 butir 3.4); acuan sekali-isi yang ditulis lebih awal akan menolak konfirmasi itu. Karena
//! `B ≤ scheduled_end_at` (butir 3.1), sejak `scheduled_end_at ≤ now` konfirmasi terlambat mustahil dan acuan aman ditulis.
//!
//! Pekerja (`rs-backend worker`) menyapu pesanan konsultasi "Kedaluwarsa" per halaman (kunci `(updated_at, id)` proyeksi
//! status) **mulai dari kursor** `order_sweep_cursor` (TD-1380), menyaring yang sesinya sudah berakhir dan DEK-nya belum
//! beracuan (`consultation::api`), lalu per pesanan satu transaksi:
//! 1. proyeksi status dikunci `FOR UPDATE SKIP LOCKED` (urutan kunci butir 3.2: pesanan dulu, sama dengan penerima
//!    pembayaran); sedang dipegang transaksi lain (misalnya penerima notifikasi) atau bukan lagi "Kedaluwarsa" = dilewati
//!    tanpa tulis, diambil putaran berikutnya;
//! 2. jam dibaca **sesudah** kunci; di bawah kunci diperiksa ulang: tidak ada tangkapan dana (`payment::api`), sesi sudah
//!    berakhir (`scheduled_end_at ≤ now`);
//! 3. acuan `consultation_unpaid` ditulis untuk DEK sesi yang belum beracuan (biasanya keduanya) dengan waktu event
//!    "Kedaluwarsa" sebagai acuan (butir 5: "acuan = waktu event status akhir itu").
//!
//! Kursor (TD-1380): sesudah putaran, kursor maju melewati awalan pesanan yang **selesai** (sesi berakhir dan kedua DEK
//! beracuan), berhenti di pesanan pertama yang belum selesai (sesi belum berakhir, dilewati, atau gagal). Pesanan di
//! belakang kursor tidak dibaca lagi, sehingga satu putaran hanya membaca pesanan kedaluwarsa sejak pesanan tertua yang
//! belum selesai (kira-kira sejauh jadwal sesi terjauh yang dapat dipesan), bukan seluruh riwayat. Selesai tidak pernah
//! kembali menjadi belum selesai: acuan sekali-isi dan append-only, dan pesanan "Kedaluwarsa" yang dibayar terlambat
//! keluar dari pindaian. Satu-satunya cara pesanan muncul di belakang kursor adalah transaksi kedaluwarsa yang
//! `updated_at`-nya (`now()` = awal transaksi) lebih awal tetapi baru selesai sesudah pindaian; karena itu kursor hanya
//! melewati pesanan yang sudah mengendap (`updated_at` lebih lama dari [`UnpaidAnchorSettings::settle`], jam database).
//! Kursor tidak pernah mundur sehingga aman untuk beberapa instans worker.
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
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use std::collections::HashSet;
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
    /// Jeda mengendap: kursor hanya melewati pesanan yang `updated_at`-nya lebih lama dari jeda ini (jam database), jauh
    /// di atas lama transaksi kedaluwarsa mana pun (TD-1380).
    pub settle: Duration,
}

impl UnpaidAnchorSettings {
    /// Satu putaran per 15 menit, 200 pesanan per halaman, jeda mengendap 1 jam.
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(900),
        page: 200,
        settle: Duration::from_secs(3600),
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
    /// Pesanan "Kedaluwarsa" yang dibaca putaran ini (mulai dari kursor; TD-1380).
    pub scanned: usize,
}

/// Kunci halaman dan posisi kursor: `(order_state.updated_at, patient_order_id)`.
type SweepKey = (OffsetDateTime, Uuid);

/// Perhitungan posisi kursor sepanjang satu putaran (TD-1380): maju selama pesanan yang dibaca, berurutan menurut kunci,
/// selesai dan sudah mengendap; berhenti permanen di pesanan pertama yang tidak memenuhi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Frontier {
    start: Option<SweepKey>,
    position: Option<SweepKey>,
    pinned: bool,
}

impl Frontier {
    fn new(start: Option<SweepKey>) -> Self {
        Self {
            start,
            position: start,
            pinned: false,
        }
    }

    /// Satu pesanan berikutnya menurut urutan kunci.
    fn observe(&mut self, key: SweepKey, settled: bool, done: bool) {
        if self.pinned {
            return;
        }
        if settled && done {
            self.position = Some(key);
        } else {
            self.pinned = true;
        }
    }

    /// Posisi baru bila kursor maju dari posisi awalnya.
    fn advanced(&self) -> Option<SweepKey> {
        match (self.start, self.position) {
            (_, None) => None,
            (Some(a), Some(b)) if b <= a => None,
            (_, b) => b,
        }
    }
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

/// Satu putaran pada jam `clock`: pesanan konsultasi "Kedaluwarsa" sesudah kursor dipindai per `page`, lalu kursor
/// dimajukan (lihat dokumentasi modul; `settle` = [`UnpaidAnchorSettings::settle`]). Galat hanya untuk kegagalan
/// pemindaian atau kursor (database tidak tersedia); kegagalan satu pesanan dicatat di [`UnpaidAnchorReport::failed`].
pub async fn sweep_consultation_unpaid_anchors(
    pool: &PgPool,
    clock: &dyn Clock,
    page: i64,
    settle: Duration,
) -> Result<UnpaidAnchorReport, OrderingError> {
    let page = page.max(1);
    let settle_secs = settle.as_secs_f64();
    let now = clock.now();
    let mut report = UnpaidAnchorReport::default();
    let start = crepo::unpaid_anchor_cursor(pool).await.map_err(repo_err)?;
    let mut frontier = Frontier::new(start);
    let mut after = start;
    loop {
        let rows = crepo::expired_consultation_orders(pool, after, page, settle_secs)
            .await
            .map_err(repo_err)?;
        let Some(last) = rows.last() else { break };
        after = Some((last.updated_at, last.order_id));
        report.scanned += rows.len();
        let full = i64::try_from(rows.len()).unwrap_or(i64::MAX) >= page;
        let ids: Vec<Uuid> = rows.iter().map(|r| r.order_id).collect();
        let candidates = {
            let mut conn = pool.acquire().await.map_err(db_err("scan_acquire"))?;
            consultation::unpaid_anchor_candidates(&mut conn, &ids, now)
                .await
                .map_err(consultation_err)?
        };
        // Selesai = sesi berakhir dan kedua DEK sudah beracuan (sebelumnya atau di putaran ini).
        let mut done: HashSet<Uuid> = HashSet::with_capacity(candidates.len());
        for c in candidates {
            if !c.needs_anchor {
                done.insert(c.patient_order_id);
                continue;
            }
            match anchor_order(pool, clock, c.patient_order_id).await {
                Ok(Decision::Anchored) => {
                    report.anchored += 1;
                    done.insert(c.patient_order_id);
                }
                Ok(Decision::Skipped) => report.skipped += 1,
                Err(e) => {
                    tracing::warn!(patient_order_id = %c.patient_order_id, error = %e, "consultation_unpaid_anchor_failed");
                    report.failed += 1;
                }
            }
        }
        for r in &rows {
            frontier.observe(
                (r.updated_at, r.order_id),
                r.settled,
                done.contains(&r.order_id),
            );
        }
        if !full {
            break;
        }
    }
    if let Some(position) = frontier.advanced() {
        crepo::advance_unpaid_anchor_cursor(pool, new_id(), position)
            .await
            .map_err(repo_err)?;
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
        match sweep_consultation_unpaid_anchors(
            &pool,
            clock.as_ref(),
            settings.page,
            settings.settle,
        )
        .await
        {
            Ok(r) if r.anchored > 0 || r.skipped > 0 || r.failed > 0 => {
                tracing::info!(
                    anchored = r.anchored,
                    skipped = r.skipped,
                    failed = r.failed,
                    scanned = r.scanned,
                    "consultation_unpaid_anchor_round"
                );
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "consultation_unpaid_anchor_round_failed"),
        }
        tokio::time::sleep(settings.interval).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn key(minute: u8, id: u128) -> SweepKey {
        (
            datetime!(2027-03-01 08:00 UTC) + time::Duration::minutes(i64::from(minute)),
            Uuid::from_u128(id),
        )
    }

    // trace: TD-1380 (kursor maju selama pesanan selesai dan mengendap; berhenti permanen di pesanan pertama yang belum)
    #[test]
    fn frontier_advances_over_the_done_and_settled_prefix_only() {
        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, true);
        f.observe(key(2, 2), true, true);
        // Sesi belum berakhir, dilewati, atau gagal.
        f.observe(key(3, 3), true, false);
        // Selesai, tetapi di belakang pesanan yang belum selesai: kursor tidak melompat.
        f.observe(key(4, 4), true, true);
        assert_eq!(f.advanced(), Some(key(2, 2)));

        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, true);
        // Selesai tetapi belum mengendap (transaksi lain mungkin belum selesai menulis pesanan sebelum kunci ini).
        f.observe(key(2, 2), false, true);
        f.observe(key(3, 3), true, true);
        assert_eq!(f.advanced(), Some(key(1, 1)));
    }

    // trace: TD-1380 (tanpa kemajuan = kursor tidak ditulis; pindaian kosong tidak memundurkan kursor)
    #[test]
    fn frontier_without_progress_keeps_the_cursor() {
        let start = key(5, 5);
        let mut f = Frontier::new(Some(start));
        f.observe(key(6, 6), true, false);
        f.observe(key(7, 7), true, true);
        assert_eq!(f.advanced(), None);
        assert_eq!(Frontier::new(Some(start)).advanced(), None);
        assert_eq!(Frontier::new(None).advanced(), None);

        let mut f = Frontier::new(Some(start));
        f.observe(key(6, 6), true, true);
        assert_eq!(f.advanced(), Some(key(6, 6)));
    }
}
