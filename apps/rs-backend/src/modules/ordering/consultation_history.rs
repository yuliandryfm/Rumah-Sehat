//! Riwayat konsultasi pasien (US-310 AC1, AC3; TD-1306): daftar sesi milik pasien akun pemanggil, terbaru dulu, dengan
//! tanggal, tenaga kesehatan, jenis, dan status. Modul kritis T1 (isolasi data, ADR-012).
//!
//! - Daftar ringkas tanpa isi klinis (tanpa keluhan, catatan, resep, atau chat), sehingga tanpa event E-05 berhasil
//!   (PRD §3.1, KEPUTUSAN-07: E-05 saat detail dibuka, bukan saat daftar ringkas tampil; pola riwayat US-406 dan daftar
//!   hasil lab US-902).
//! - Filter `care_recipient_id` (AC1 "memilih dirinya atau anggota keluarga") menerima penerima layanan milik akun
//!   pemanggil termasuk anggota keluarga yang sudah dihapus lunak (AC3, PT-24) lewat
//!   `profile::care_recipient_owner_for_history`. Penerima layanan akun lain dijawab `404` `3001` yang sama dengan
//!   "tidak ada", dan percobaannya dicatat E-05 hasil gagal (riwayat konsultasi termasuk data kesehatan, AB-70; KU-03).
//! - Tanpa filter: semua sesi pasien, termasuk untuk anggota keluarga yang sudah dihapus (baris pesanan tidak terhapus).
//! - Tanpa saringan `status`, pesanan yang tidak jadi dibayar disembunyikan: "Kedaluwarsa" dan "Dibatalkan pasien"
//!   sebelum bayar ([USER] KEPUTUSAN-2810, TD-1907). Dengan saringan `status`, status itu tetap dapat diminta.
//! - Nama dan profesi tenaga kesehatan dibaca juga untuk profil yang sudah dihapus (riwayat tetap menyebut siapa yang
//!   melayani). Klinik penaung dari `catalog::partner_cards`; `null` bila tidak lagi tersedia.
//!
//! Detail sesi selesai berisi chat baca-saja, catatan final, dan resep (AC2) menunggu US-305, US-308, dan US-309.

use super::consultation_domain::ConsultationStatus;
use super::consultation_repo::{self as crepo, ConsultationListFilter};
use super::consultation_service::{ConsultationCtx, patient_of};
use super::error::OrderingError;
use super::service::{catalog_err, profile_err, repo_err};
use crate::modules::catalog::api::{self as catalog, PartnerCard};
use crate::modules::consultation::api as consultation;
use crate::modules::practitioner::api::{self as practitioner, Profession};
use crate::modules::profile::api as profile;
use authz::{Principal, Sensitivity, care_recipient_access};
use envelope::{FieldError, Meta};
use foundation::Uuid;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Pola rute untuk catatan penolakan (security log dan E-05 gagal, tanpa ID).
pub(super) const ROUTE_HISTORY: &str = "/patient/v1/consultation-bookings";

/// Ukuran halaman bawaan dan maksimum (sama dengan daftar lain, coding-standards §2.5).
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;

/// Filter riwayat dari query.
pub(super) struct HistoryQuery {
    pub(super) care_recipient_id: Option<Uuid>,
    pub(super) status: Option<ConsultationStatus>,
    pub(super) after: Option<Uuid>,
    pub(super) limit: Option<i64>,
}

/// Tenaga kesehatan sesi.
#[derive(Debug, Clone)]
pub(super) struct HistoryHealthWorker {
    pub(super) id: Uuid,
    /// `None` bila profil tidak lagi tersedia.
    pub(super) full_name: Option<String>,
    pub(super) profession: Option<Profession>,
}

/// Satu sesi di riwayat konsultasi pasien.
#[derive(Debug, Clone)]
pub(super) struct HistoryItem {
    pub(super) order_id: Uuid,
    pub(super) order_number: String,
    /// Termasuk "Berlangsung" dan "Tenaga kesehatan tidak hadir" (TD-1781).
    pub(super) status: ConsultationStatus,
    pub(super) care_recipient_id: Option<Uuid>,
    /// Termasuk anggota keluarga yang sudah dihapus (AC3).
    pub(super) care_recipient_name: Option<String>,
    pub(super) created_at: OffsetDateTime,
    pub(super) consultation_mode: String,
    pub(super) scheduled_start_at: OffsetDateTime,
    pub(super) scheduled_end_at: OffsetDateTime,
    pub(super) duration_minutes: i32,
    pub(super) health_worker: HistoryHealthWorker,
    pub(super) clinic: Option<PartnerCard>,
    pub(super) unit_price_idr: i64,
}

fn db<E>(_: E) -> OrderingError {
    OrderingError::Database
}

/// `limit` 1-100 (bawaan 20); di luar itu `1001`.
fn page_size(limit: Option<i64>) -> Result<i64, OrderingError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(OrderingError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

fn sorted_unique(mut ids: Vec<Uuid>) -> Vec<Uuid> {
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// US-310 AC1, AC3: riwayat sesi konsultasi milik pemanggil, terbaru dulu (lihat dokumentasi modul).
pub(super) async fn list(
    ctx: &ConsultationCtx<'_>,
    principal: &Principal,
    q: HistoryQuery,
) -> Result<(Vec<HistoryItem>, Meta), OrderingError> {
    let limit = page_size(q.limit)?;
    if let Some(id) = q.care_recipient_id {
        let owner = profile::care_recipient_owner_for_history(ctx.pool, id)
            .await
            .map_err(profile_err)?;
        care_recipient_access(principal, ROUTE_HISTORY, id, owner, Sensitivity::Sensitive)
            .map_err(|_| OrderingError::NotFound)?;
    }
    let patient_id = patient_of(ctx, principal).await?;
    let mut rows = crepo::list_own(
        ctx.pool,
        &ConsultationListFilter {
            patient_id,
            care_recipient_id: q.care_recipient_id,
            status: q.status.map(ConsultationStatus::as_str),
            hide_unpaid: q.status.is_none(),
            after: q.after,
            fetch: limit.saturating_add(1),
        },
    )
    .await
    .map_err(repo_err)?;
    let keep = usize::try_from(limit).map_err(|_| OrderingError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = has_more
        .then(|| rows.last().map(|r| r.order_id.hyphenated().to_string()))
        .flatten();
    if rows.is_empty() {
        return Ok((
            Vec::new(),
            Meta {
                next_cursor,
                has_more,
            },
        ));
    }
    let order_ids: Vec<Uuid> = rows.iter().map(|r| r.order_id).collect();
    let (sessions, labels) = {
        let mut conn = ctx.pool.acquire().await.map_err(db)?;
        let sessions: HashMap<Uuid, consultation::Session> =
            consultation::sessions_of_orders(&mut conn, &order_ids)
                .await
                .map_err(db)?
                .into_iter()
                .map(|s| (s.order_id, s))
                .collect();
        let worker_ids = sorted_unique(sessions.values().map(|s| s.health_worker_id).collect());
        let labels: HashMap<Uuid, practitioner::HealthWorkerLabel> =
            practitioner::health_worker_labels(&mut conn, &worker_ids)
                .await
                .map_err(db)?
                .into_iter()
                .map(|l| (l.id, l))
                .collect();
        (sessions, labels)
    };
    let partner_ids = sorted_unique(rows.iter().map(|r| r.partner_id).collect());
    let partners: HashMap<Uuid, PartnerCard> = catalog::partner_cards(ctx.pool, &partner_ids)
        .await
        .map_err(catalog_err)?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    let recipient_ids = sorted_unique(rows.iter().filter_map(|r| r.care_recipient_id).collect());
    let names = profile::care_recipient_names(ctx.pool, patient_id, &recipient_ids)
        .await
        .map_err(profile_err)?;
    let items = rows
        .into_iter()
        .map(|r| {
            let status = ConsultationStatus::parse(&r.status)
                .ok_or(OrderingError::Internal("order_status"))?;
            let s = sessions
                .get(&r.order_id)
                .ok_or(OrderingError::Internal("session_missing"))?;
            let label = labels.get(&s.health_worker_id);
            Ok(HistoryItem {
                order_id: r.order_id,
                order_number: r.order_number,
                status,
                care_recipient_id: r.care_recipient_id,
                care_recipient_name: r.care_recipient_id.and_then(|id| names.get(&id).cloned()),
                created_at: r.created_at,
                consultation_mode: s.consultation_mode.clone(),
                scheduled_start_at: s.scheduled_start_at,
                scheduled_end_at: s.scheduled_end_at,
                duration_minutes: s.duration_minutes,
                health_worker: HistoryHealthWorker {
                    id: s.health_worker_id,
                    full_name: label.map(|l| l.full_name.clone()),
                    profession: label.and_then(|l| l.profession),
                },
                clinic: partners.get(&r.partner_id).cloned(),
                unit_price_idr: r.unit_price_idr,
            })
        })
        .collect::<Result<Vec<_>, OrderingError>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// TD-1641: penerima layanan pasien `patient_id` yang punya riwayat konsultasi (pesanan konsultasi status apa pun).
/// Pemanggil wajib sudah memastikan `patient_id` adalah pasien akun pemanggil. Tidak menulis apa pun.
pub async fn consultation_care_recipients(
    pool: &sqlx::PgPool,
    patient_id: Uuid,
) -> Result<Vec<Uuid>, OrderingError> {
    crepo::consultation_care_recipients(pool, patient_id)
        .await
        .map_err(repo_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-310 AC1 (ukuran halaman riwayat 1-100, bawaan 20)
    #[test]
    fn page_size_defaults_and_rejects_out_of_range() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(1)).unwrap(), 1);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        for bad in [0, -1, 101] {
            assert!(matches!(
                page_size(Some(bad)),
                Err(OrderingError::Validation(_))
            ));
        }
    }
}
