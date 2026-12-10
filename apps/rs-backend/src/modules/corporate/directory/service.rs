//! Use case daftar perusahaan untuk Verifikator (US-1916 AC1 bagian K1). Kebijakan rute `policy::verifier()` ditegakkan
//! middleware sebelum fungsi ini (sub-peran lain `403`, realm lain termasuk HR `401`).
//!
//! - Saringan `status` (empat status verifikasi) dan pencarian `q`: dipangkas spasi tepinya; kosong = tanpa pencarian;
//!   cocok bila nama badan usaha memuat teks itu (tanpa membedakan huruf besar/kecil; `%`, `_`, dan `\` dicari apa
//!   adanya) atau NIB sama persis. Panjang mentah lebih dari [`MAX_QUERY_CHARS`] karakter = `422`.
//! - Urutan terbaru dibuat dulu; kursor [`QueueCursor`] membawa posisi `(created_at, id)` item terakhir.
//! - NIB hanya tersamar (`************` + 4 karakter terakhir, pola antrean C13); tanpa NPWP, alamat, telepon, dan data HR.

use super::repo::{self, SummaryFilter};
use crate::modules::corporate::correction::masked_last4;
use crate::modules::corporate::domain::QueueCursor;
use crate::modules::corporate::error::CorporateError;
use authz::CorporateClientStatus;
use envelope::{FieldError, Meta};
use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 100;
/// Batas panjang teks pencarian (karakter Unicode, sama dengan `maxLength` kontrak).
pub(super) const MAX_QUERY_CHARS: usize = 100;

/// Asal perusahaan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Origin {
    SelfRegistered,
    CreatedByAdmin,
}

impl Origin {
    fn parse(code: &str) -> Option<Self> {
        match code {
            "self_registered" => Some(Self::SelfRegistered),
            "created_by_admin" => Some(Self::CreatedByAdmin),
            _ => None,
        }
    }
}

/// Satu perusahaan di daftar.
#[derive(Debug)]
pub(super) struct SummaryView {
    pub(super) corporate_client_id: Uuid,
    pub(super) legal_name: String,
    pub(super) nib_masked: String,
    pub(super) status: CorporateClientStatus,
    pub(super) origin: Origin,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
    pub(super) hr_member_count: i64,
}

/// Teks pencarian yang sudah divalidasi.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Search {
    /// Pola `ILIKE` "memuat" dengan wildcard di-escape.
    name_pattern: String,
    /// Teks terpangkas untuk NIB persis.
    exact: String,
}

fn invalid(field: &str, code: &str, message: &str) -> CorporateError {
    CorporateError::Validation(vec![FieldError::new(field, code, message)])
}

/// Memvalidasi `q`: lebih dari [`MAX_QUERY_CHARS`] karakter = `422`; kosong setelah dipangkas = tanpa pencarian.
pub(super) fn search(q: Option<&str>) -> Result<Option<Search>, CorporateError> {
    let Some(raw) = q else { return Ok(None) };
    if raw.chars().count() > MAX_QUERY_CHARS {
        return Err(invalid(
            "q",
            "too_long",
            "Teks pencarian paling banyak 100 karakter",
        ));
    }
    let t = raw.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let mut escaped = String::with_capacity(t.len() + 2);
    escaped.push('%');
    for ch in t.chars() {
        if matches!(ch, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(ch);
    }
    escaped.push('%');
    Ok(Some(Search {
        name_pattern: escaped,
        exact: t.to_string(),
    }))
}

fn page_size(limit: Option<i64>) -> Result<i64, CorporateError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 100",
        )),
    }
}

/// US-1916 AC1: satu halaman daftar perusahaan.
pub(super) async fn list(
    pool: &PgPool,
    status: Option<CorporateClientStatus>,
    search: Option<Search>,
    cursor: Option<QueueCursor>,
    limit: Option<i64>,
) -> Result<(Vec<SummaryView>, Meta), CorporateError> {
    let limit = page_size(limit)?;
    let filter = SummaryFilter {
        status: status.map(CorporateClientStatus::as_str),
        name_pattern: search.as_ref().map(|s| s.name_pattern.as_str()),
        nib_exact: search.as_ref().map(|s| s.exact.as_str()),
    };
    let mut rows = repo::list(
        pool,
        &filter,
        cursor.map(|c| (c.submitted_at, c.id)),
        limit.saturating_add(1),
    )
    .await
    .map_err(|_| CorporateError::Database)?;
    let has_more = i64::try_from(rows.len()).map_or(true, |n| n > limit);
    rows.truncate(usize::try_from(limit).map_err(|_| CorporateError::Internal("limit"))?);
    let next_cursor = if has_more {
        rows.last()
            .map(|r| QueueCursor::after(r.created_at, r.id).encode())
    } else {
        None
    };
    let items = rows
        .into_iter()
        .map(|r| {
            Ok(SummaryView {
                corporate_client_id: r.id,
                nib_masked: masked_last4(&r.nib),
                status: CorporateClientStatus::parse(&r.status)
                    .ok_or(CorporateError::Internal("corporate_client_status"))?,
                origin: Origin::parse(&r.origin)
                    .ok_or(CorporateError::Internal("corporate_client_origin"))?,
                legal_name: r.legal_name,
                submitted_at: r.submitted_at,
                created_at: r.created_at,
                hr_member_count: r.hr_member_count,
            })
        })
        .collect::<Result<Vec<_>, CorporateError>>()?;
    Ok((
        items,
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // trace: US-1916 AC1 (pencarian nama: wildcard dicari apa adanya, kosong = tanpa pencarian)
    #[test]
    fn search_escapes_wildcards_and_treats_blank_as_absent() {
        assert_eq!(search(None).unwrap(), None);
        assert_eq!(search(Some("   ")).unwrap(), None);
        let s = search(Some("  PT 50%_a\\b ")).unwrap().unwrap();
        assert_eq!(s.name_pattern, "%PT 50\\%\\_a\\\\b%");
        assert_eq!(s.exact, "PT 50%_a\\b");
    }

    // trace: US-1916 AC1 (batas kontrak `maxLength` dihitung per karakter, sebelum dipangkas)
    #[test]
    fn search_longer_than_limit_is_rejected_before_trimming() {
        let ok = "é".repeat(MAX_QUERY_CHARS);
        assert!(search(Some(&ok)).unwrap().is_some());
        let padded = format!("{} ", "a".repeat(MAX_QUERY_CHARS));
        assert!(matches!(
            search(Some(&padded)),
            Err(CorporateError::Validation(_))
        ));
    }

    #[test]
    fn page_size_bounds() {
        assert_eq!(page_size(None).unwrap(), DEFAULT_PAGE_SIZE);
        assert_eq!(page_size(Some(100)).unwrap(), 100);
        assert!(page_size(Some(0)).is_err());
        assert!(page_size(Some(101)).is_err());
    }
}
