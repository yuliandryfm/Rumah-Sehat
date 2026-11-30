//! Use case Audit Log (US-1502): daftar berfilter berhalaman keyset, detail satu event, dan waktu sinkronisasi
//! terakhir. Hanya membaca; tidak ada event audit untuk pembukaan halaman (PRD US-1502: "Audit: tidak ada aksi
//! sensitif"). Otorisasi (Auditor atau Super Admin) ditegakkan middleware kebijakan sebelum handler (`policy.rs`).

use super::api::AuditLogReader;
use super::api::EXPORT_PAGE_ROWS;
use super::domain::{
    DEFAULT_LIMIT, MAX_LIMIT, RawFilter, encode_cursor, parse_cursor, parse_filter,
};
use super::error::AuditLogError;
use super::repo;
use audit_store::ChainEvent;
use audit_store::query::{DescCursor, EventFilter, EventListItem};
use envelope::{FieldError, Meta};
use foundation::Uuid;
use time::OffsetDateTime;

fn invalid(field: &str, message: &str) -> AuditLogError {
    AuditLogError::Validation(vec![FieldError::new(field, "invalid_format", message)])
}

/// Satu halaman event terbaru lebih dulu (US-1502 AC1). Mengambil `limit + 1` baris untuk menentukan `has_more`
/// tanpa menghitung total.
pub(super) async fn list(
    reader: &AuditLogReader,
    raw: &RawFilter,
    cursor: Option<&str>,
    limit: Option<i64>,
) -> Result<(Vec<EventListItem>, Meta), AuditLogError> {
    let filter = parse_filter(raw).map_err(AuditLogError::Validation)?;
    let after = match cursor {
        None => None,
        Some(text) => {
            Some(parse_cursor(text).ok_or_else(|| invalid("cursor", "Cursor tidak valid"))?)
        }
    };
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if !(1..=MAX_LIMIT).contains(&limit) {
        return Err(AuditLogError::Validation(vec![FieldError::new(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )]));
    }
    let mut rows = repo::list(reader.pool(), &filter, after, limit + 1).await?;
    let has_more = i64::try_from(rows.len()).is_ok_and(|n| n > limit);
    if has_more {
        rows.truncate(usize::try_from(limit).map_err(|_| AuditLogError::Internal("limit"))?);
    }
    let next_cursor = if has_more {
        rows.last().map(|r| {
            encode_cursor(&DescCursor {
                seq: r.seq,
                event_id: r.event_id,
            })
        })
    } else {
        None
    };
    Ok((
        rows,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Satu event menurut ID; tidak ada atau ID bukan UUID = `404` (KU-03).
pub(super) async fn detail(
    reader: &AuditLogReader,
    raw_id: &str,
) -> Result<ChainEvent, AuditLogError> {
    let id = Uuid::parse_str(raw_id)
        .ok()
        .filter(|_| raw_id.len() == 36)
        .ok_or(AuditLogError::NotFound)?;
    repo::find(reader.pool(), id)
        .await?
        .ok_or(AuditLogError::NotFound)
}

/// Waktu tersimpan event terakhir di database audit.
pub(super) async fn last_recorded_at(
    reader: &AuditLogReader,
) -> Result<Option<OffsetDateTime>, AuditLogError> {
    repo::last_recorded_at(reader.pool()).await
}

/// Seluruh baris yang cocok dengan `filter` untuk ekspor (US-1503), terbaru lebih dulu, dibaca per halaman lewat
/// jalur daftar yang sama (batas waktu pernyataan, pool baca-saja). Lebih dari `export_max_rows` baris = `422`:
/// berkas tidak pernah dipotong diam-diam.
pub(super) async fn export_rows(
    reader: &AuditLogReader,
    filter: &EventFilter,
) -> Result<Vec<EventListItem>, AuditLogError> {
    let cap = reader.export_max_rows();
    let mut rows: Vec<EventListItem> = Vec::new();
    let mut after: Option<DescCursor> = None;
    while rows.len() <= cap {
        let want = (cap + 1 - rows.len()).min(EXPORT_PAGE_ROWS);
        let page = repo::list(
            reader.pool(),
            filter,
            after,
            i64::try_from(want).map_err(|_| AuditLogError::Internal("export_page"))?,
        )
        .await?;
        let got = page.len();
        after = page.last().map(|r| DescCursor {
            seq: r.seq,
            event_id: r.event_id,
        });
        rows.extend(page);
        if got < want {
            break;
        }
    }
    if rows.len() > cap {
        return Err(AuditLogError::Validation(vec![FieldError::new(
            "$query",
            "out_of_range",
            format!("Hasil melebihi {cap} baris; persempit filter lalu ekspor lagi"),
        )]));
    }
    Ok(rows)
}
