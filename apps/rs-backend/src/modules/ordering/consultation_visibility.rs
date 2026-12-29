//! Syarat slot konsultasi yang boleh ditawarkan ke pasien, diturunkan dari aturan pemesanan (US-303 AC1 "punya slot
//! di masa depan" diselaraskan dengan US-304 AC1; TD-1002, TD-1204/TD-1304, KEPUTUSAN-2282). Dibaca modul
//! `practitioner` lewat `ordering::api` saat menyusun pencarian, kartu, dan daftar slot, supaya slot yang tampil sama
//! dengan slot yang dapat dipesan dan pasien tidak memilih slot lalu mendapat `3208`.
//!
//! - Batas waktu: pemesanan diterima bila `min(now + PB-07, B) − now ≥ M` dengan `B = min(start + PB-02, end − PB-03)`
//!   dan `M` = [`CONSULTATION_MIN_PAYMENT_WINDOW`] ([`cdomain::hold_window`]). Setara dengan `PB-07 ≥ M` **dan**
//!   `B ≥ now + M`; bagian pertama diputus di sini ([`consultation_slot_cutoff`] = `None`: tidak ada slot yang dapat
//!   dipesan), bagian kedua diberikan sebagai [`ConsultationSlotCutoff`] untuk dibandingkan di SQL pemanggil.
//!   Parameter dibaca dengan fungsi yang sama dengan pemesanan (PB-01/02/03/07 wajib; kosong = `9003`).
//! - Durasi slot: pemesanan menolak slot yang durasinya bukan kelipatan menit penuh atau lebih dari
//!   [`cdomain::SLOT_MAX_MINUTES`] (`cdomain::slot_minutes` = `None`, `3208`); slot itu juga tidak ditawarkan
//!   ([`ConsultationSlotCutoff::admits`], dan `max_slot_duration` untuk SQL pemanggil).
//! - Penahanan: slot yang penahanannya masih menghalangi (`consultation_repo::blocking_consultation_holds`) tidak
//!   ditawarkan, termasuk penahanan milik pasien pemanggil sendiri (pesanannya sudah ada di riwayat dan dapat dibayar
//!   dari sana; pola sama dengan jadwal klinik/lab, KEPUTUSAN-2560).
//!
//! Hanya baca, tanpa aksi sensitif dan tanpa data pasien (hanya ID slot), sehingga tanpa audit trail.

use super::consultation_domain::{self as cdomain, CONSULTATION_MIN_PAYMENT_WINDOW};
use super::consultation_repo as crepo;
use super::consultation_service::windows_at;
use super::error::OrderingError;
use super::repo::RepoError;
use foundation::Uuid;
use sqlx::PgPool;
use time::{Duration, OffsetDateTime};

/// Batas waktu slot yang masih dapat dipesan pada satu saat `now`: slot tampil bila
/// `min(start + PB-02, end − PB-03) ≥ min_deadline` (KEPUTUSAN-2282, "now < B − M" dengan batas inklusif yang sama
/// dengan pemesanan).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConsultationSlotCutoff {
    /// PB-02 (toleransi keterlambatan pasien) yang berlaku.
    pub patient_late: Duration,
    /// PB-03 (toleransi keterlambatan tenaga kesehatan) yang berlaku.
    pub practitioner_late: Duration,
    /// `now + M`: batas konfirmasi `B` slot paling awal yang masih dapat dipesan.
    pub min_deadline: OffsetDateTime,
    /// Durasi slot terpanjang yang dapat dipesan; durasi juga wajib kelipatan menit penuh (`cdomain::slot_minutes`).
    pub max_slot_duration: Duration,
}

impl ConsultationSlotCutoff {
    /// Slot `start_at`..`end_at` masih dapat dipesan menurut batas waktu ini (rujukan untuk SQL pemanggil dan test).
    pub fn admits(&self, start_at: OffsetDateTime, end_at: OffsetDateTime) -> bool {
        cdomain::slot_minutes(start_at, end_at).is_some()
            && cdomain::confirmation_deadline(
                start_at,
                end_at,
                self.patient_late,
                self.practitioner_late,
            ) >= self.min_deadline
    }

    /// Batas bawah `start_at` yang dapat dipakai indeks: `B ≤ start + PB-02`, jadi `B ≥ min_deadline` mensyaratkan
    /// `start_at ≥ min_deadline − PB-02`.
    pub fn earliest_start(&self) -> OffsetDateTime {
        self.min_deadline - self.patient_late
    }
}

fn cutoff_from(w: &cdomain::BookingWindows, now: OffsetDateTime) -> Option<ConsultationSlotCutoff> {
    // PB-07 < M: semua pemesanan `3208` (`HoldWindow::Pb07BelowMinimum`), jadi tidak ada slot yang ditawarkan.
    (w.pb_07 >= CONSULTATION_MIN_PAYMENT_WINDOW).then_some(ConsultationSlotCutoff {
        patient_late: w.pb_02,
        practitioner_late: w.pb_03,
        min_deadline: now + CONSULTATION_MIN_PAYMENT_WINDOW,
        max_slot_duration: Duration::minutes(cdomain::SLOT_MAX_MINUTES),
    })
}

/// Batas waktu slot yang dapat dipesan pada `now`; `None` = tidak ada slot yang dapat dipesan (PB-07 < M). Parameter
/// yang belum ada = [`OrderingError::Unavailable`] (sama dengan pemesanan).
pub async fn consultation_slot_cutoff(
    pool: &PgPool,
    now: OffsetDateTime,
) -> Result<Option<ConsultationSlotCutoff>, OrderingError> {
    let mut conn = pool.acquire().await.map_err(|_| OrderingError::Database)?;
    let w = windows_at(&mut conn, now).await?;
    Ok(cutoff_from(&w, now))
}

/// ID slot konsultasi yang sedang ditahan pesanan "Menunggu pembayaran" yang penahanannya belum habis pada `now`
/// (pasien mana pun). Slot ini tidak ditawarkan sampai penahanan habis atau pesanan itu keluar dari status menunggu.
pub async fn blocked_consultation_slots(
    pool: &PgPool,
    now: OffsetDateTime,
) -> Result<Vec<Uuid>, OrderingError> {
    crepo::blocking_consultation_holds(pool, now)
        .await
        .map_err(|e| match e {
            RepoError::Unavailable => OrderingError::Database,
            RepoError::RequestTaken | RepoError::Corrupt | RepoError::Other => {
                OrderingError::Internal("blocked_consultation_slots")
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cdomain::{BookingWindows, HoldWindow, hold_window};
    use time::macros::datetime;

    /// PB-02 ≠ PB-03 supaya tertukarnya kedua parameter tertangkap test.
    fn windows(pb_07_minutes: i64) -> BookingWindows {
        BookingWindows {
            pb_02: Duration::minutes(15),
            pb_03: Duration::minutes(10),
            pb_07: Duration::minutes(pb_07_minutes),
            pb_01: Duration::hours(24),
        }
    }

    // trace: US-303 AC1, KEPUTUSAN-2282, TD-1204 (slot tampil tepat bila pemesanan menerima batas bayarnya)
    #[test]
    fn cutoff_admits_exactly_the_slots_booking_accepts() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let w = windows(30);
        // Termasuk durasi bukan kelipatan menit penuh (30 detik lebih) yang ditolak pemesanan (`slot_minutes`).
        for (end_minutes, extra_seconds) in [(20_i64, 0_i64), (30, 0), (30, 30), (45, 0), (120, 0)]
        {
            let end = start + Duration::minutes(end_minutes) + Duration::seconds(extra_seconds);
            // Setiap 30 detik dari 3 jam sebelum mulai sampai sesudah akhir sesi.
            for step in 0..=(2 * (180 + end_minutes + 5)) {
                let now = start - Duration::hours(3) + Duration::seconds(30 * step);
                let cutoff = cutoff_from(&w, now).unwrap();
                let booking = matches!(hold_window(now, start, end, &w), HoldWindow::Until(_))
                    && cdomain::slot_minutes(start, end).is_some();
                assert_eq!(
                    cutoff.admits(start, end),
                    booking,
                    "end +{end_minutes} menit {extra_seconds} detik, now {now}"
                );
                if cutoff.admits(start, end) {
                    assert!(start >= cutoff.earliest_start(), "batas indeks {now}");
                }
            }
        }
    }

    // trace: US-303 AC1, KEPUTUSAN-2282 (batas inklusif: tepat M sebelum B masih tampil; sesi pendek B = end − PB-03).
    // PB-02 = 15 menit ≠ PB-03 = 10 menit: bila keduanya tertukar, setiap batas di bawah bergeser 5 menit dan gagal.
    #[test]
    fn cutoff_boundaries() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let end = datetime!(2027-03-10 09:30 +07:00);
        let w = windows(30);
        let at = |now| cutoff_from(&w, now).unwrap();
        let c = at(datetime!(2027-03-10 08:00 +07:00));
        assert_eq!(
            (c.patient_late, c.practitioner_late),
            (Duration::minutes(15), Duration::minutes(10))
        );
        // B = min(09:00 + 15, 09:30 − 10) = 09:15; tampil sampai now = 09:10 tepat (tertukar: B = 09:10, tutup 09:05).
        assert!(at(datetime!(2027-03-10 09:10 +07:00)).admits(start, end));
        assert!(!at(datetime!(2027-03-10 09:10:01 +07:00)).admits(start, end));
        // Sesi 20 menit: B = min(09:15, 09:20 − 10) = 09:10, tertutup sesudah 09:05 (tertukar: B = 09:05, tutup 09:00).
        let short_end = datetime!(2027-03-10 09:20 +07:00);
        assert!(at(datetime!(2027-03-10 09:05 +07:00)).admits(start, short_end));
        assert!(!at(datetime!(2027-03-10 09:05:01 +07:00)).admits(start, short_end));
    }

    // trace: US-303 AC1, TD-1002 (slot yang durasinya bukan kelipatan menit penuh atau lebih dari 1440 menit ditolak
    // pemesanan `slot_minutes`, jadi tidak ditawarkan)
    #[test]
    fn slots_booking_rejects_by_duration_are_not_offered() {
        let start = datetime!(2027-03-10 09:00 +07:00);
        let c = cutoff_from(&windows(30), datetime!(2027-03-09 09:00 +07:00)).unwrap();
        assert!(c.admits(start, start + Duration::minutes(30)));
        assert!(!c.admits(start, start + Duration::minutes(30) + Duration::seconds(1)));
        assert!(!c.admits(
            start,
            start + Duration::minutes(30) + Duration::microseconds(1)
        ));
        assert!(c.admits(start, start + Duration::minutes(1_440)));
        assert!(!c.admits(start, start + Duration::minutes(1_441)));
        assert_eq!(c.max_slot_duration, Duration::minutes(1_440));
    }

    // trace: US-303 AC1, ADR-038 3.1 (PB-07 < M: pemesanan selalu ditolak, jadi tidak ada slot yang ditawarkan)
    #[test]
    fn pb_07_below_minimum_offers_nothing() {
        let now = datetime!(2027-03-10 07:00 +07:00);
        assert_eq!(cutoff_from(&windows(4), now), None);
        assert!(cutoff_from(&windows(5), now).is_some());
    }
}
