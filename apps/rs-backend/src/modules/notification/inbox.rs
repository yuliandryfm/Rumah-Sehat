//! Use case kotak notifikasi pasien (US-1001 AC4, CR-007; wireframe A02 bagian 3): daftar urut terbaru dengan tanda
//! belum dibaca, jumlah belum dibaca, tandai satu dibaca, dan tandai semua dibaca.
//!
//! Penerima selalu akun pemanggil dari token (tanpa ID akun di path atau query), dan setiap query dibatasi akun itu:
//! notifikasi akun lain tidak dapat dibaca atau ditandai (KU-03); ID milik akun lain dijawab sama dengan ID yang tidak
//! ada (`404`). Tidak mencatat audit: membaca atau menandai notifikasi sendiri bukan aksi sensitif (PRD US-1001
//! "Audit: tidak ada aksi sensitif"; isi notifikasi tanpa data kesehatan, AB-73). Tidak pernah mencatat ID akun atau ID
//! notifikasi di application log.

use super::error::InboxError;
use super::repo::{self, InboxRow, RepoError};
use crate::modules::ordering::api as ordering;
use authz::Principal;
use envelope::{FieldError, Meta};
use foundation::{Clock, Uuid, new_id};
use sqlx::PgPool;
use std::collections::HashMap;
use time::OffsetDateTime;

/// Ukuran halaman bawaan dan maksimum (pola daftar pasien lain, ADR-034 butir 3).
pub(super) const DEFAULT_PAGE_SIZE: i64 = 20;
pub(super) const MAX_PAGE_SIZE: i64 = 100;
/// Batas satu permintaan "tandai semua dibaca"; sisanya ditandai permintaan berikutnya (`has_more`).
pub(super) const MAX_MARK_ALL: i64 = 1000;
/// Jenis tujuan pesanan pasien; ID-nya `patient_order.id`, dilengkapi jenis pesanan ([`InboxItem::order_kind`]).
pub(super) const TARGET_PATIENT_ORDER: &str = "patient_order";

/// Satu notifikasi untuk tampilan. Teks ditampilkan aplikasi dari `template_code` (KEPUTUSAN-42).
#[derive(Debug, Clone)]
pub(super) struct InboxItem {
    pub(super) id: Uuid,
    pub(super) created_at: OffsetDateTime,
    pub(super) event_type: String,
    pub(super) template_code: String,
    pub(super) target_type: Option<String>,
    pub(super) target_id: Option<Uuid>,
    /// Jenis pesanan tujuan (`consultation`, `clinic_registration`, ...) bila tujuan `patient_order` dan pesanan milik
    /// akun pemanggil masih terbaca; selain itu `None` (TD-2282).
    pub(super) order_kind: Option<String>,
    pub(super) read_at: Option<OffsetDateTime>,
}

impl From<InboxRow> for InboxItem {
    fn from(r: InboxRow) -> Self {
        Self {
            id: r.id,
            created_at: r.created_at,
            event_type: r.event_type,
            template_code: r.template_code,
            target_type: r.target_type,
            target_id: r.target_id,
            order_kind: None,
            read_at: r.read_at,
        }
    }
}

/// Hasil "tandai semua dibaca".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct MarkAllResult {
    /// Penanda baru yang dibuat permintaan ini.
    pub(super) marked_count: u64,
    /// Masih ada notifikasi belum dibaca melebihi batas satu permintaan.
    pub(super) has_more: bool,
}

fn repo_error(e: RepoError) -> InboxError {
    match e {
        RepoError::Unavailable => InboxError::Unavailable,
        RepoError::Database => InboxError::Internal("database"),
    }
}

/// Ukuran halaman: bawaan 20, 1-100.
pub(super) fn page_size(limit: Option<i64>) -> Result<i64, InboxError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(InboxError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )])),
    }
}

/// Satu halaman kotak notifikasi akun pemanggil, terbaru lebih dulu. `cursor` = `next_cursor` halaman sebelumnya.
pub(super) async fn list(
    pool: &PgPool,
    principal: &Principal,
    cursor: Option<Uuid>,
    limit: Option<i64>,
) -> Result<(Vec<InboxItem>, Meta), InboxError> {
    let limit = page_size(limit)?;
    let keep = usize::try_from(limit).map_err(|_| InboxError::Internal("limit"))?;
    let mut rows = repo::page(
        pool,
        principal.account_id(),
        cursor,
        limit.saturating_add(1),
    )
    .await
    .map_err(repo_error)?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    let mut items: Vec<InboxItem> = rows.into_iter().map(InboxItem::from).collect();
    attach_order_kinds(pool, principal.account_id(), &mut items).await?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// ID pesanan tujuan notifikasi `items` (tujuan [`TARGET_PATIENT_ORDER`]), tanpa duplikat.
fn order_targets(items: &[InboxItem]) -> Vec<Uuid> {
    let mut ids: Vec<Uuid> = items
        .iter()
        .filter(|i| i.target_type.as_deref() == Some(TARGET_PATIENT_ORDER))
        .filter_map(|i| i.target_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Melengkapi notifikasi bertujuan pesanan dengan jenis pesanannya (TD-2282), supaya aplikasi tahu layar detail mana
/// yang dibuka (detail pesanan konsultasi atau detail pendaftaran klinik/lab). Jenis dibaca lewat `ordering::api`
/// dibatasi pesanan milik akun pemanggil; pesanan yang tidak lagi terbaca dibiarkan tanpa jenis. Satu query per
/// halaman.
async fn attach_order_kinds(
    pool: &PgPool,
    account_id: Uuid,
    items: &mut [InboxItem],
) -> Result<(), InboxError> {
    let ids = order_targets(items);
    if ids.is_empty() {
        return Ok(());
    }
    let kinds: HashMap<Uuid, String> = ordering::owned_order_kinds(pool, account_id, &ids)
        .await
        .map_err(|e| match e {
            ordering::OrderingError::Database => InboxError::Unavailable,
            _ => InboxError::Internal("order_kind"),
        })?
        .into_iter()
        .collect();
    for item in items.iter_mut() {
        if item.target_type.as_deref() == Some(TARGET_PATIENT_ORDER) {
            item.order_kind = item.target_id.and_then(|id| kinds.get(&id).cloned());
        }
    }
    Ok(())
}

/// Jumlah notifikasi akun pemanggil yang belum dibaca (penanda di beranda).
pub(super) async fn unread_count(pool: &PgPool, principal: &Principal) -> Result<i64, InboxError> {
    repo::unread_count(pool, principal.account_id())
        .await
        .map_err(repo_error)
}

/// Menandai satu notifikasi milik pemanggil sudah dibaca dan mengembalikan waktu dibacanya. Idempoten: penandaan
/// ulang mengembalikan waktu penandaan pertama. Tidak ada atau milik akun lain = `404`.
pub(super) async fn mark_read(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
    notification_id: Uuid,
) -> Result<OffsetDateTime, InboxError> {
    repo::mark_read(
        pool,
        new_id(),
        clock.now(),
        notification_id,
        principal.account_id(),
    )
    .await
    .map_err(repo_error)?
    .ok_or(InboxError::NotFound)
}

/// Menandai semua notifikasi pemanggil yang belum dibaca (paling banyak [`MAX_MARK_ALL`] per permintaan, terlama
/// dulu) sudah dibaca. Tanpa notifikasi belum dibaca = 0, bukan galat.
pub(super) async fn mark_all_read(
    pool: &PgPool,
    clock: &dyn Clock,
    principal: &Principal,
) -> Result<MarkAllResult, InboxError> {
    let account_id = principal.account_id();
    let keep = usize::try_from(MAX_MARK_ALL).map_err(|_| InboxError::Internal("limit"))?;
    let mut ids = repo::unread_ids(pool, account_id, MAX_MARK_ALL.saturating_add(1))
        .await
        .map_err(repo_error)?;
    let has_more = ids.len() > keep;
    ids.truncate(keep);
    if ids.is_empty() {
        return Ok(MarkAllResult {
            marked_count: 0,
            has_more: false,
        });
    }
    let read_ids: Vec<Uuid> = ids.iter().map(|_| new_id()).collect();
    let marked_count = repo::mark_many_read(pool, &read_ids, &ids, clock.now(), account_id)
        .await
        .map_err(repo_error)?;
    Ok(MarkAllResult {
        marked_count,
        has_more,
    })
}

/// Ukuran satu putaran baca kotak notifikasi untuk salinan data pribadi.
const EXPORT_BATCH: i64 = 1000;

/// Satu notifikasi di salinan data pribadi (US-1604 AC1, TD-1420): sama dengan isi daftar kotak notifikasi (kode
/// kejadian dan templat, tujuan ketuk beserta jenis pesanan tujuan, waktu dibuat, waktu dibaca), tanpa ID baris
/// notifikasi.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxExportEntry {
    /// Waktu notifikasi dibuat.
    pub created_at: OffsetDateTime,
    /// Kode kejadian (matriks EP-10).
    pub event_type: String,
    /// Kode templat teks.
    pub template_code: String,
    /// Jenis tujuan saat diketuk.
    pub target_type: Option<String>,
    /// ID tujuan saat diketuk.
    pub target_id: Option<Uuid>,
    /// Jenis pesanan tujuan bila tujuan `patient_order` dan pesanan milik akun ini (TD-2460, sama dengan daftar kotak
    /// notifikasi TD-2282); selain itu `None`.
    pub order_kind: Option<String>,
    /// Waktu dibaca; `None` bila belum dibaca.
    pub read_at: Option<OffsetDateTime>,
}

/// Kotak notifikasi tidak dapat dibaca untuk salinan (database tidak tersedia atau galat lain); sebabnya hanya di log
/// modul.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboxExportError;

/// US-1604 AC1 (TD-1420): seluruh isi kotak notifikasi akun `account_id`, terbaru dulu, dibaca per putaran
/// [`EXPORT_BATCH`] baris sampai habis (tidak dipotong), dengan jenis pesanan tujuan per putaran (TD-2460: satu query
/// per putaran, hanya pesanan milik akun ini). Penerima = akun pemohon salinan yang sudah dipastikan
/// pemanggil (modul `privacy`); notifikasi akun lain tidak pernah ikut (query dibatasi `recipient_account_id`). Hanya
/// membaca, tanpa audit.
pub async fn inbox_for_data_export(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<InboxExportEntry>, InboxExportError> {
    let mut out = Vec::new();
    let mut after = None;
    loop {
        let rows = repo::page(pool, account_id, after, EXPORT_BATCH)
            .await
            .map_err(|_| InboxExportError)?;
        let full = i64::try_from(rows.len()).map_err(|_| InboxExportError)? == EXPORT_BATCH;
        after = rows.last().map(|r| r.id);
        let mut items: Vec<InboxItem> = rows.into_iter().map(InboxItem::from).collect();
        attach_order_kinds(pool, account_id, &mut items)
            .await
            .map_err(|_| InboxExportError)?;
        out.extend(items.into_iter().map(|i| InboxExportEntry {
            created_at: i.created_at,
            event_type: i.event_type,
            template_code: i.template_code,
            target_type: i.target_type,
            target_id: i.target_id,
            order_kind: i.order_kind,
            read_at: i.read_at,
        }));
        if !full {
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_size_bounds() {
        assert_eq!(page_size(None).ok(), Some(DEFAULT_PAGE_SIZE));
        assert_eq!(page_size(Some(1)).ok(), Some(1));
        assert_eq!(page_size(Some(100)).ok(), Some(100));
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
        assert!(page_size(Some(-1)).is_err());
    }

    fn item(target_type: Option<&str>, target_id: Option<Uuid>) -> InboxItem {
        InboxItem {
            id: new_id(),
            created_at: OffsetDateTime::UNIX_EPOCH,
            event_type: "payment_succeeded".into(),
            template_code: "payment_succeeded".into(),
            target_type: target_type.map(str::to_owned),
            target_id,
            order_kind: None,
            read_at: None,
        }
    }

    // trace: TD-2282 (hanya tujuan pesanan pasien yang dicari jenis pesanannya, tanpa duplikat)
    #[test]
    fn only_patient_order_targets_are_looked_up_once() {
        let (order, other) = (new_id(), new_id());
        let items = [
            item(Some(TARGET_PATIENT_ORDER), Some(order)),
            item(Some(TARGET_PATIENT_ORDER), Some(order)),
            item(Some("lab_result"), Some(other)),
            item(Some("corporate_service"), Some(new_id())),
            item(None, None),
        ];
        assert_eq!(order_targets(&items), vec![order]);
        assert!(order_targets(&[item(Some("complaint_ticket"), Some(other))]).is_empty());
    }
}
