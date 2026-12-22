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
    /// Sisa kuota menurut salinan; `None` = tidak dikirim rekanan.
    pub(super) available_count: Option<i32>,
}

/// Masukan daftar slot dari query string (belum divalidasi).
pub(super) struct SlotListInput<'a> {
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Slot tersedia pilihan layanan `offer_id`, urut waktu mulai. Pilihan layanan yang tidak tampil ke pasien =
/// [`CatalogError::NotFound`]; daftar kosong bukan galat.
pub(super) async fn offer_slots(
    pool: &PgPool,
    offer_id: Uuid,
    input: &SlotListInput<'_>,
) -> Result<(Vec<PatientSlot>, Meta), CatalogError> {
    let limit = patient_catalog::page_size(input.limit)?;
    let after = input.cursor.map(parse_history_cursor).transpose()?;
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let offer = patient_booking::registration_offer(pool, offer_id)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let mut rows = patient_repo::open_partner_slots(
        pool,
        offer.partner_id,
        &offer.offer_id.hyphenated().to_string(),
        after,
        limit.saturating_add(1),
    )
    .await?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| history_cursor(r.start_at, r.id))
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| PatientSlot {
            slot_id: r.external_id,
            start_at: r.start_at,
            end_at: r.end_at,
            time_zone: r.time_zone,
            available_count: r.available_count,
        })
        .collect();
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}
