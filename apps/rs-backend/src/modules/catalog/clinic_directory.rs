//! Use case daftar klinik penaung untuk layar pendaftaran aplikasi tenaga kesehatan (US-202 AC1, AC4; bagian B1).
//! Tanpa login (calon tenaga kesehatan belum punya akun), hanya baca, tanpa aksi sensitif sehingga tanpa audit trail.
//! Respons hanya ID, nama tampilan, dan kota: tanpa alamat, kontak, koordinat, status, atau harga.
//!
//! Teks pencarian wajib, minimal [`MIN_SEARCH_CHARS`] karakter, dan halaman paling banyak [`MAX_PAGE_SIZE`]: daftar
//! klinik tidak dapat diunduh sekaligus tanpa kata kunci (endpoint publik, batas laju konten publik).

use super::clinic_directory_repo::{self as repo, ClinicRow};
use super::error::CatalogError;
use envelope::{FieldError, Meta};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};

/// Ukuran halaman bawaan dan maksimum.
const DEFAULT_PAGE_SIZE: i64 = 20;
const MAX_PAGE_SIZE: i64 = 50;
/// Panjang teks pencarian (karakter, sesudah dipangkas).
pub(super) const MIN_SEARCH_CHARS: usize = 3;
const MAX_SEARCH_CHARS: usize = 100;

/// Masukan dari query string (belum divalidasi).
pub(super) struct ClinicSearchInput<'a> {
    pub(super) q: Option<&'a str>,
    pub(super) cursor: Option<&'a str>,
    pub(super) limit: Option<i64>,
}

/// Satu klinik yang dapat dipilih.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Clinic {
    pub(super) id: Uuid,
    pub(super) display_name: String,
    pub(super) city_name: String,
}

impl From<ClinicRow> for Clinic {
    fn from(r: ClinicRow) -> Self {
        Self {
            id: r.id,
            display_name: r.display_name,
            city_name: r.city_name,
        }
    }
}

fn invalid(field: &str, code: &str, message: &str) -> CatalogError {
    CatalogError::Validation(vec![FieldError::new(field, code, message)])
}

/// Pola `ILIKE` "mengandung" dengan `%`, `_`, `\` di-escape (teks biasa, tanpa wildcard dari pengguna).
fn pattern(raw: Option<&str>) -> Result<String, CatalogError> {
    let text = raw.map(str::trim).unwrap_or("");
    let n = text.chars().count();
    if n < MIN_SEARCH_CHARS {
        return Err(invalid(
            "q",
            "too_short",
            "Ketik minimal 3 karakter nama klinik atau kota",
        ));
    }
    if n > MAX_SEARCH_CHARS {
        return Err(invalid(
            "q",
            "too_long",
            "Teks pencarian paling banyak 100 karakter",
        ));
    }
    let mut p = String::with_capacity(text.len() + 2);
    p.push('%');
    for c in text.chars() {
        if matches!(c, '%' | '_' | '\\') {
            p.push('\\');
        }
        p.push(c);
    }
    p.push('%');
    Ok(p)
}

fn page_size(limit: Option<i64>) -> Result<i64, CatalogError> {
    match limit {
        None => Ok(DEFAULT_PAGE_SIZE),
        Some(n) if (1..=MAX_PAGE_SIZE).contains(&n) => Ok(n),
        Some(_) => Err(invalid(
            "limit",
            "out_of_range",
            "Jumlah item harus 1 sampai 50",
        )),
    }
}

/// Cari klinik aktif berdasarkan bagian nama atau kota (US-202 AC4: klinik tidak aktif tidak tampil). Urut nama;
/// cursor = ID klinik terakhir halaman sebelumnya.
pub(super) async fn search_clinics(
    pool: &PgPool,
    input: &ClinicSearchInput<'_>,
) -> Result<(Vec<Clinic>, Meta), CatalogError> {
    let pattern = pattern(input.q)?;
    let limit = page_size(input.limit)?;
    let after = input
        .cursor
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| invalid("cursor", "invalid_format", "Cursor tidak valid"))?;
    let mut rows = repo::search_clinics(pool, &pattern, after, limit.saturating_add(1)).await?;
    let keep = usize::try_from(limit).map_err(|_| CatalogError::Internal("limit"))?;
    let has_more = rows.len() > keep;
    rows.truncate(keep);
    let next_cursor = if has_more {
        rows.last().map(|r| r.id.hyphenated().to_string())
    } else {
        None
    };
    Ok((
        rows.into_iter().map(Clinic::from).collect(),
        Meta {
            next_cursor,
            has_more,
        },
    ))
}

/// Klinik dapat dipilih sebagai klinik penaung (dipakai `api::selectable_clinic`).
pub(super) async fn selectable_clinic(
    conn: &mut PgConnection,
    partner_id: Uuid,
) -> Result<bool, CatalogError> {
    Ok(repo::is_selectable_clinic(conn, partner_id).await?)
}

/// Label klinik penaung `ids` (dipakai `api::clinic_labels`).
pub(super) async fn clinic_labels(
    pool: &PgPool,
    ids: &[Uuid],
) -> Result<Vec<super::api::ClinicLabel>, CatalogError> {
    Ok(repo::clinic_labels(pool, ids)
        .await?
        .into_iter()
        .map(|r| super::api::ClinicLabel {
            id: r.id,
            display_name: r.display_name,
            city_name: r.city_name,
            selectable: r.selectable,
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rejected(r: Result<impl std::fmt::Debug, CatalogError>) -> (String, String) {
        match r {
            Err(CatalogError::Validation(f)) => (f[0].field.clone(), f[0].code.clone()),
            other => panic!("bukan galat isian: {other:?}"),
        }
    }

    // trace: US-202 AC4 (endpoint publik tidak membuka seluruh daftar tanpa kata kunci)
    #[test]
    fn search_text_is_required_bounded_and_escaped() {
        for short in [None, Some(""), Some("  ab  ")] {
            assert_eq!(rejected(pattern(short)), ("q".into(), "too_short".into()));
        }
        assert_eq!(
            rejected(pattern(Some(&"a".repeat(101)))),
            ("q".into(), "too_long".into())
        );
        assert_eq!(pattern(Some(" 50%_a\\ ")).unwrap(), r"%50\%\_a\\%");
    }

    #[test]
    fn page_size_is_one_to_fifty() {
        assert_eq!(page_size(None).unwrap(), 20);
        assert_eq!(page_size(Some(50)).unwrap(), 50);
        for bad in [0, 51, -1] {
            assert_eq!(
                rejected(page_size(Some(bad))),
                ("limit".into(), "out_of_range".into())
            );
        }
    }
}
