//! Use case jadwal tersedia satu layanan klinik/lab untuk aplikasi pasien (US-401 AC1 "jadwal tersedia dalam zona
//! waktu rekanan berlabel", AB-40; dasar pilih slot US-402 AC1; TD-980(a)). Hanya baca, tanpa aksi sensitif (PRD
//! US-401 "Audit: tidak ada aksi sensitif"), sehingga tanpa audit trail.
//!
//! - Pilihan layanan harus tampil ke pasien dengan syarat yang SAMA dengan pemesanan
//!   ([`patient_booking::registration_offer`]: rekanan klinik/lab aktif dan terintegrasi, layanan non-paket, tidak
//!   terhapus). Selain itu `404` `3001` seragam (tidak ada, terhapus, rekanan tidak tampil, ID bukan UUID; KU-03).
//! - Slot = salinan jadwal rekanan (A7.4, ADR-014 butir 6) milik rekanan pilihan layanan itu dengan
//!   `service_external_id` = ID pilihan layanan Ruang Sehat (KEPUTUSAN-2061; slot yang dipetakan ke ID lain tidak
//!   pernah tampil), belum terhapus, mulai setelah sekarang, dan kuota salinan tidak habis (`available_count` NULL =
//!   tidak dikirim rekanan; keputusan akhirnya di pemeriksaan sinkron saat memesan, KU-09 `3208`).
//! - Penahanan Ruang Sehat sendiri (TD-1080 butir 1): unit yang sedang ditahan pesanan "Menunggu pembayaran" yang
//!   penahanannya belum habis (`ordering::api::active_slot_holds`, pasien mana pun) dikurangkan dari kuota salinan;
//!   sisa 0 atau kurang = slot tidak tampil. Apakah `available_count` kiriman rekanan sudah memotong penahanan kita
//!   `[TIDAK DIKETAHUI]` (kontrak partner-v1 hanya menyebut "sisa kuota"), sehingga dipilih arah aman: selalu
//!   dikurangkan (paling buruk slot yang sebenarnya masih ada tersembunyi sampai penahanan habis atau dibayar, bukan
//!   pasien memilih slot lalu mendapat `3208`). Kuota `NULL` tidak dapat dikurangi dan tetap tampil `null`. Penahanan
//!   pesanan yang sudah terbayar, kedaluwarsa, atau dibatalkan tidak dikurangkan.
//! - Batas pindai (TD-1482): satu permintaan membaca paling banyak [`MAX_SCAN_BATCHES`] kelompok salinan, masing-masing
//!   paling sedikit [`MIN_SCAN_BATCH`] slot (atau `limit` + 1 bila lebih besar), sehingga layanan yang hampir semua
//!   slotnya ditahan tidak membuat satu permintaan memindai seluruh jadwal. Batas tercapai sebelum halaman penuh =
//!   halaman boleh lebih pendek dari `limit` (bahkan kosong) dengan `has_more` = `true` dan cursor = posisi slot
//!   terakhir yang **dipindai**, sehingga halaman berikutnya melanjutkan dari sana (KEPUTUSAN-2740).
//! - Urutan waktu mulai lalu ID; cursor membawa posisi utuh `(start_at, id)` (bentuk sama dengan riwayat keuangan,
//!   opaque bagi klien), sehingga slot yang dihapus atau diubah rekanan di antara dua halaman tidak menggeser halaman.
//! - Penanda `bookable` tidak menyaring jadwal: layanan yang belum dapat dipesan tetap menampilkan jadwalnya, dan
//!   pemesanan menolaknya `3213` (KEPUTUSAN-2062).
//!
//! Respons tanpa harga rekanan, margin, maupun ID internal slot; `slot_id` = ID slot di sistem rekanan yang dikirim
//! kembali saat memesan.

use super::error::CatalogError;
use super::finance::{history_cursor, parse_history_cursor};
use super::patient_booking;
use super::patient_catalog;
use super::patient_repo;
use crate::modules::ordering::api::{self as ordering, OrderingError};
use envelope::Meta;
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu slot yang dapat dipilih pasien.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PatientSlot {
    /// ID slot di sistem rekanan (dikirim kembali sebagai `slot_id` saat memesan).
    pub(super) slot_id: String,
    pub(super) start_at: OffsetDateTime,
    pub(super) end_at: OffsetDateTime,
    /// Zona waktu rekanan (IANA, AB-40).
    pub(super) time_zone: String,
    /// Sisa kuota menurut salinan dikurangi penahanan Ruang Sehat yang berlaku; `None` = tidak dikirim rekanan.
    pub(super) available_count: Option<i32>,
}

/// Ukuran minimum satu kelompok slot yang dipindai (TD-1482): halaman kecil tidak memecah pindaian menjadi banyak
/// query kecil.
const MIN_SCAN_BATCH: i64 = 50;

/// Kelompok pindaian maksimum per permintaan (TD-1482): paling banyak 4 x 101 slot dan 8 query per halaman.
const MAX_SCAN_BATCHES: usize = 4;

/// Masukan daftar slot dari query string (belum divalidasi).
pub(super) struct SlotListInput<'a> {
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Sisa kuota setelah dikurangi `held` unit yang ditahan Ruang Sehat. `None` = slot tidak ditampilkan (habis);
/// `Some(None)` = kuota tidak dikirim rekanan (tidak dapat dikurangi, tetap tampil).
fn remaining(available: Option<i32>, held: i64) -> Option<Option<i32>> {
    match available {
        None => Some(None),
        Some(n) => {
            let left = i64::from(n).saturating_sub(held.max(0));
            if left <= 0 {
                None
            } else {
                i32::try_from(left).ok().map(Some)
            }
        }
    }
}

/// Slot tersedia pilihan layanan `offer_id`, urut waktu mulai. Pilihan layanan yang tidak tampil ke pasien =
/// [`CatalogError::NotFound`]; daftar kosong bukan galat.
///
/// Slot yang habis karena penahanan disaring sesudah SQL (tabel penahanan milik modul `ordering`), sehingga halaman
/// diisi dengan membaca kelompok berikutnya sampai `limit` slot tampil, slot habis, atau batas pindai tercapai. Halaman
/// penuh: cursor = posisi slot terakhir yang dikembalikan (slot di belakangnya dinilai ulang di halaman berikutnya).
/// Batas pindai tercapai: cursor = posisi slot terakhir yang dipindai (TD-1482, KEPUTUSAN-2740).
pub(super) async fn offer_slots(
    pool: &PgPool,
    offer_id: Uuid,
    input: &SlotListInput<'_>,
) -> Result<(Vec<PatientSlot>, Meta), CatalogError> {
    let limit = patient_catalog::page_size(input.limit)?;
    let mut after = input.cursor.map(parse_history_cursor).transpose()?;
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let fetch = limit.saturating_add(1).max(MIN_SCAN_BATCH);
    let batch = usize::try_from(fetch).map_err(|_| CatalogError::Internal("limit"))?;
    let offer = patient_booking::registration_offer(pool, offer_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let service_external_id = offer.offer_id.hyphenated().to_string();
    let mut items: Vec<(PatientSlot, Uuid)> = Vec::with_capacity(keep);
    let mut has_more = false;
    // Posisi slot terakhir yang dipindai bila batas pindai tercapai sebelum halaman penuh.
    let mut scan_stop: Option<(OffsetDateTime, Uuid)> = None;
    let mut scanned_batches = 0usize;
    'pages: loop {
        let rows = patient_repo::open_partner_slots(
            pool,
            offer.partner_id,
            &service_external_id,
            after,
            fetch,
        )
        .await?;
        let exhausted = rows.len() < batch;
        let Some(last) = rows.last() else {
            break;
        };
        after = Some((last.start_at, last.id));
        let ids: Vec<String> = rows.iter().map(|r| r.external_id.clone()).collect();
        let held = ordering::active_slot_holds(pool, offer.partner_id, &ids)
            .await
            .map_err(|e| match e {
                OrderingError::Database => CatalogError::Database,
                _ => CatalogError::Internal("active_slot_holds"),
            })?;
        for r in rows {
            let held_units = held.get(&r.external_id).copied().unwrap_or(0);
            let Some(available_count) = remaining(r.available_count, held_units) else {
                continue;
            };
            if items.len() == keep {
                has_more = true;
                break 'pages;
            }
            items.push((
                PatientSlot {
                    slot_id: r.external_id,
                    start_at: r.start_at,
                    end_at: r.end_at,
                    time_zone: r.time_zone,
                    available_count,
                },
                r.id,
            ));
        }
        if exhausted {
            break;
        }
        scanned_batches += 1;
        if scanned_batches == MAX_SCAN_BATCHES {
            has_more = true;
            scan_stop = after;
            break;
        }
    }
    let next_cursor = match (has_more, scan_stop) {
        (false, _) => None,
        (true, Some((start_at, id))) => Some(history_cursor(start_at, id)),
        (true, None) => items.last().map(|(s, id)| history_cursor(s.start_at, *id)),
    };
    Ok((
        items.into_iter().map(|(s, _)| s).collect(),
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::remaining;

    // trace: TD-1080 butir 1 (penahanan Ruang Sehat dikurangkan dari kuota salinan; habis = tidak tampil)
    #[test]
    fn held_units_reduce_the_quota_and_a_used_up_slot_is_hidden() {
        assert_eq!(remaining(Some(3), 0), Some(Some(3)));
        assert_eq!(remaining(Some(3), 1), Some(Some(2)));
        assert_eq!(remaining(Some(3), 3), None);
        assert_eq!(remaining(Some(1), 5), None, "tidak pernah di bawah 0");
        assert_eq!(remaining(Some(0), 0), None);
        assert_eq!(remaining(Some(i32::MAX), 1), Some(Some(i32::MAX - 1)));
        // Nilai negatif tidak pernah menambah kuota.
        assert_eq!(remaining(Some(2), -4), Some(Some(2)));
        // Kuota tidak dikirim rekanan: tidak dapat dikurangi, tetap tampil null.
        assert_eq!(remaining(None, 0), Some(None));
        assert_eq!(remaining(None, 7), Some(None));
    }
}
