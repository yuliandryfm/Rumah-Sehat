//! Penahanan slot rekanan yang sedang dipegang Ruang Sehat untuk pesanan yang belum dibayar (TD-1080 butir 1). Dibaca
//! modul katalog lewat `ordering::api` saat menyusun daftar jadwal pasien, supaya slot yang kuotanya sudah habis
//! ditahan pasien lain tidak ditawarkan (pasien tidak lagi mendapat `3208` untuk slot yang tampak tersedia).
//!
//! Hanya baca, tanpa aksi sensitif (tanpa audit trail). Tidak membuka data pasien: hanya jumlah unit per ID slot.

use super::error::OrderingError;
use super::repo::{self, RepoError};
use foundation::Uuid;
use sqlx::PgPool;
use std::collections::HashMap;

/// Jumlah unit yang ditahan per ID slot rekanan (`partner_slot.external_id`) milik rekanan `partner_id`, untuk
/// pesanan "Menunggu pembayaran" yang penahanannya belum habis. ID slot tanpa penahanan berlaku tidak ada di peta.
/// Daftar kosong = peta kosong tanpa query.
pub async fn active_slot_holds(
    pool: &PgPool,
    partner_id: Uuid,
    slot_external_ids: &[String],
) -> Result<HashMap<String, i64>, OrderingError> {
    if slot_external_ids.is_empty() {
        return Ok(HashMap::new());
    }
    repo::active_partner_slot_holds(pool, partner_id, slot_external_ids)
        .await
        .map(|rows| rows.into_iter().collect())
        .map_err(|e| match e {
            RepoError::Unavailable => OrderingError::Database,
            RepoError::RequestTaken | RepoError::Corrupt | RepoError::Other => {
                OrderingError::Internal("active_slot_holds")
            }
        })
}
