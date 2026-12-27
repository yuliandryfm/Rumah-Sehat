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
//! Kursor tertahan (TD-2200): pesanan pertama yang belum selesai menahan kursor. Menahan karena sesinya belum berakhir
//! atau belum mengendap adalah wajar; menahan padahal sesinya sudah berakhir (dilewati atau gagal di setiap putaran,
//! misalnya "Kedaluwarsa" dengan tangkapan dana atau sesi hilang) berarti pesanan itu mungkin tidak pernah selesai.
//! Putaran melaporkan pesanan penahan seperti itu di [`UnpaidAnchorReport::stalled`], dan pekerja mencatat peringatan
//! `consultation_unpaid_anchor_cursor_stalled` bila sesinya sudah berakhir lebih lama dari
//! [`UnpaidAnchorSettings::stall_alert`] ([`warn_if_cursor_stalled`]). Kontrak aturan peringatan: TD-2220.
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
use std::collections::{HashMap, HashSet};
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
    /// Ambang peringatan kursor tertahan (TD-2200): pesanan penahan yang sesinya sudah berakhir lebih lama dari ini.
    pub stall_alert: Duration,
}

impl UnpaidAnchorSettings {
    /// Satu putaran per 15 menit, 200 pesanan per halaman, jeda mengendap 1 jam, ambang kursor tertahan 24 jam
    /// (kira-kira 96 putaran berturut-turut tanpa selesai; jauh di atas penahanan sesaat oleh kunci transaksi lain).
    pub const DEFAULT: Self = Self {
        interval: Duration::from_secs(900),
        page: 200,
        settle: Duration::from_secs(3600),
        stall_alert: Duration::from_secs(86_400),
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
    /// Pesanan pertama yang menahan kursor padahal sesinya sudah berakhir (TD-2200); `None` = kursor maju sampai
    /// habis, atau tertahan secara wajar (sesi belum berakhir, belum mengendap).
    pub stalled: Option<CursorStall>,
}

/// Pesanan yang menahan kursor job acuan padahal sesinya sudah berakhir (TD-2200).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorStall {
    /// ID pesanan penahan (hanya ID teknis; tanpa data pasien).
    pub patient_order_id: Uuid,
    /// Lama sejak akhir jadwal sesi pesanan itu, menurut jam putaran.
    pub ended_for: Duration,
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
    /// Pesanan penahan dan akhir sesinya, bila penahan sudah mengendap dan sesinya sudah berakhir (TD-2200).
    stuck: Option<(Uuid, OffsetDateTime)>,
}

impl Frontier {
    fn new(start: Option<SweepKey>) -> Self {
        Self {
            start,
            position: start,
            pinned: false,
            stuck: None,
        }
    }

    /// Satu pesanan berikutnya menurut urutan kunci. `ended_at` = akhir sesi bila sudah berakhir (calon acuan).
    fn observe(
        &mut self,
        key: SweepKey,
        settled: bool,
        done: bool,
        ended_at: Option<OffsetDateTime>,
    ) {
        if self.pinned {
            return;
        }
        if settled && done {
            self.position = Some(key);
        } else {
            self.pinned = true;
            if settled {
                self.stuck = ended_at.map(|end| (key.1, end));
            }
        }
    }

    /// Penahan kursor yang sesinya sudah berakhir, dengan lama sejak akhir sesi pada `now` (TD-2200).
    fn stall(&self, now: OffsetDateTime) -> Option<CursorStall> {
        self.stuck.map(|(patient_order_id, end)| CursorStall {
            patient_order_id,
            ended_for: Duration::try_from(now - end).unwrap_or(Duration::ZERO),
        })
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
        let ended: HashMap<Uuid, OffsetDateTime> = candidates
            .iter()
            .map(|c| (c.patient_order_id, c.scheduled_end_at))
            .collect();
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
                ended.get(&r.order_id).copied(),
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
    report.stalled = frontier.stall(now);
    Ok(report)
}

/// Peringatan kursor tertahan (TD-2200): bila pesanan penahan di `report` sesinya sudah berakhir lebih lama dari
/// `threshold`, satu log `warn` `consultation_unpaid_anchor_cursor_stalled` (ID pesanan teknis dan durasi dalam detik;
/// tanpa ID pasien, isi keluhan, atau nominal). Mengembalikan `true` bila peringatan dicatat.
pub fn warn_if_cursor_stalled(report: &UnpaidAnchorReport, threshold: Duration) -> bool {
    match report.stalled {
        Some(s) if s.ended_for > threshold => {
            tracing::warn!(
                patient_order_id = %s.patient_order_id,
                stalled_secs = s.ended_for.as_secs(),
                threshold_secs = threshold.as_secs(),
                "consultation_unpaid_anchor_cursor_stalled"
            );
            true
        }
        _ => false,
    }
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
            Ok(r) => {
                if r.anchored > 0 || r.skipped > 0 || r.failed > 0 {
                    tracing::info!(
                        anchored = r.anchored,
                        skipped = r.skipped,
                        failed = r.failed,
                        scanned = r.scanned,
                        "consultation_unpaid_anchor_round"
                    );
                }
                warn_if_cursor_stalled(&r, settings.stall_alert);
            }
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
        f.observe(key(1, 1), true, true, None);
        f.observe(key(2, 2), true, true, None);
        // Sesi belum berakhir, dilewati, atau gagal.
        f.observe(key(3, 3), true, false, None);
        // Selesai, tetapi di belakang pesanan yang belum selesai: kursor tidak melompat.
        f.observe(key(4, 4), true, true, None);
        assert_eq!(f.advanced(), Some(key(2, 2)));

        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, true, None);
        // Selesai tetapi belum mengendap (transaksi lain mungkin belum selesai menulis pesanan sebelum kunci ini).
        f.observe(key(2, 2), false, true, None);
        f.observe(key(3, 3), true, true, None);
        assert_eq!(f.advanced(), Some(key(1, 1)));
    }

    // trace: TD-2200 (penahan yang sesinya sudah berakhir dilaporkan; penahan wajar tidak; hanya penahan pertama)
    #[test]
    fn frontier_reports_only_a_settled_blocker_whose_session_has_ended() {
        let end = datetime!(2027-03-01 09:00 UTC);
        let now = end + time::Duration::hours(30);
        // Sesi sudah berakhir tetapi tidak selesai (dilewati atau gagal): penahan tertahan.
        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, true, Some(end));
        f.observe(key(2, 2), true, false, Some(end));
        f.observe(key(3, 3), true, false, Some(end - time::Duration::hours(5)));
        assert_eq!(
            f.stall(now),
            Some(CursorStall {
                patient_order_id: Uuid::from_u128(2),
                ended_for: Duration::from_secs(30 * 3600),
            })
        );
        // Penahan pertama sesinya belum berakhir (wajar): pesanan tertahan di belakangnya tidak dilaporkan.
        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, false, None);
        f.observe(key(2, 2), true, false, Some(end));
        assert_eq!(f.stall(now), None);
        // Penahan belum mengendap (wajar).
        let mut f = Frontier::new(None);
        f.observe(key(1, 1), false, false, Some(end));
        assert_eq!(f.stall(now), None);
        // Semua selesai: tidak ada penahan.
        let mut f = Frontier::new(None);
        f.observe(key(1, 1), true, true, Some(end));
        assert_eq!(f.stall(now), None);
    }

    fn capture(f: impl FnOnce() -> bool) -> (bool, String) {
        use observability::LogLevel;
        use observability::log::{Component, JsonLogLayer, LogSink, MemorySink};
        let app = MemorySink::default();
        let sec = MemorySink::default();
        let layer = JsonLogLayer::new(
            Component::Worker,
            LogLevel::Info,
            Arc::new(foundation::FixedClock::new(datetime!(2027-03-02 15:00 UTC))),
        )
        .with_sinks(
            Arc::new(app.clone()) as Arc<dyn LogSink>,
            Arc::new(sec.clone()) as Arc<dyn LogSink>,
        );
        let logged = observability::log::with_default_for_test(layer, f);
        (logged, format!("{}\n{}", app.text(), sec.text()))
    }

    // trace: TD-2200 (peringatan hanya di atas ambang; berisi ID pesanan dan durasi, tanpa data lain)
    #[test]
    fn stalled_cursor_warns_only_above_the_threshold() {
        let order = Uuid::from_u128(0x0193_0000_0000_7000_8000_0000_0000_0042);
        let report = UnpaidAnchorReport {
            skipped: 1,
            scanned: 3,
            stalled: Some(CursorStall {
                patient_order_id: order,
                ended_for: Duration::from_secs(30 * 3600),
            }),
            ..UnpaidAnchorReport::default()
        };
        let day = UnpaidAnchorSettings::DEFAULT.stall_alert;
        let (logged, text) = capture(|| warn_if_cursor_stalled(&report, day));
        assert!(logged);
        assert!(
            text.contains("consultation_unpaid_anchor_cursor_stalled"),
            "{text}"
        );
        assert!(text.contains(&order.to_string()), "{text}");
        assert!(text.contains("\"stalled_secs\":108000"), "{text}");
        assert!(text.contains("\"threshold_secs\":86400"), "{text}");
        // Di bawah ambang, tepat di ambang, atau tanpa penahan: tanpa log.
        let above = Duration::from_secs(31 * 3600);
        let (logged, text) = capture(|| warn_if_cursor_stalled(&report, above));
        assert!(!logged && text.trim().is_empty(), "{text}");
        let exact = Duration::from_secs(30 * 3600);
        assert!(!capture(|| warn_if_cursor_stalled(&report, exact)).0);
        let none = UnpaidAnchorReport::default();
        assert!(!capture(|| warn_if_cursor_stalled(&none, Duration::ZERO)).0);
    }

    // trace: TD-1380 (tanpa kemajuan = kursor tidak ditulis; pindaian kosong tidak memundurkan kursor)
    #[test]
    fn frontier_without_progress_keeps_the_cursor() {
        let start = key(5, 5);
        let mut f = Frontier::new(Some(start));
        f.observe(key(6, 6), true, false, None);
        f.observe(key(7, 7), true, true, None);
        assert_eq!(f.advanced(), None);
        assert_eq!(Frontier::new(Some(start)).advanced(), None);
        assert_eq!(Frontier::new(None).advanced(), None);

        let mut f = Frontier::new(Some(start));
        f.observe(key(6, 6), true, true, None);
        assert_eq!(f.advanced(), Some(key(6, 6)));
    }
}
