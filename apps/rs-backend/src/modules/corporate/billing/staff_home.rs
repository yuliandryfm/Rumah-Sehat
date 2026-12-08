//! Angka antrean persetujuan Keuangan dan keputusan orang kedua untuk Beranda staf (CR-055). Hanya baca, tanpa data
//! pribadi; visibilitas per sub-peran diputuskan pemanggil (`corporate::staff_home`) dengan konstanta kebijakan rute
//! yang sama.

use super::payment_repo;
use crate::modules::corporate::error::CorporateError;
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Jumlah persis catatan menunggu keputusan orang kedua dan waktu permintaan terlamanya.
pub(in crate::modules::corporate) async fn approval_queue_stats(
    pool: &PgPool,
) -> Result<(i64, Option<OffsetDateTime>), CorporateError> {
    let r = payment_repo::pending_stats(pool)
        .await
        .map_err(|_| CorporateError::Database)?;
    Ok((r.waiting, r.oldest))
}

/// Keputusan orang kedua oleh `actor` pada `[from, to)`: `(indeks hari, jumlah)`.
pub(in crate::modules::corporate) async fn approver_decisions_per_day(
    pool: &PgPool,
    actor: Uuid,
    from: OffsetDateTime,
    to: OffsetDateTime,
) -> Result<Vec<(i32, i64)>, CorporateError> {
    Ok(
        payment_repo::approver_decisions_per_day(pool, actor, from, to)
            .await
            .map_err(|_| CorporateError::Database)?
            .into_iter()
            .map(|r| (r.day, r.n))
            .collect(),
    )
}
