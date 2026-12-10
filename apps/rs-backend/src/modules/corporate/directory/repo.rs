//! Query daftar perusahaan (US-1916 K1). Hanya membaca tabel modul Korporat (`corporate_client`, `corporate_member`).

use foundation::Uuid;
use sqlx::PgPool;
use time::OffsetDateTime;

/// Satu baris daftar.
pub(super) struct SummaryRow {
    pub(super) id: Uuid,
    pub(super) legal_name: String,
    pub(super) nib: String,
    pub(super) status: String,
    pub(super) origin: String,
    pub(super) submitted_at: OffsetDateTime,
    pub(super) created_at: OffsetDateTime,
    pub(super) hr_member_count: i64,
}

/// Saringan daftar yang sudah divalidasi.
pub(super) struct SummaryFilter<'a> {
    /// Kode status database; `None` = semua status.
    pub(super) status: Option<&'a str>,
    /// Pola `ILIKE` nama badan usaha (wildcard sudah di-escape dengan `\`); `None` = tanpa pencarian.
    pub(super) name_pattern: Option<&'a str>,
    /// Teks pencarian apa adanya untuk pencocokan NIB persis; `None` = tanpa pencarian.
    pub(super) nib_exact: Option<&'a str>,
}

/// Perusahaan hidup (tidak terhapus lunak), terbaru dibuat dulu; kursor = posisi `(created_at, id)` item terakhir halaman
/// sebelumnya. `hr_member_count` = keanggotaan HR hidup (termasuk akun yang belum aktivasi atau dinonaktifkan tetapi
/// keanggotaannya belum dicabut).
pub(super) async fn list(
    pool: &PgPool,
    filter: &SummaryFilter<'_>,
    after: Option<(OffsetDateTime, Uuid)>,
    limit: i64,
) -> Result<Vec<SummaryRow>, sqlx::Error> {
    sqlx::query_as!(
        SummaryRow,
        r#"SELECT c.id, c.legal_name, c.nib, c.status, c.origin, c.submitted_at, c.created_at,
                  (SELECT count(*) FROM app.corporate_member m
                    WHERE m.corporate_client_id = c.id AND m.deleted_at IS NULL) AS "hr_member_count!"
           FROM app.corporate_client c
           WHERE c.deleted_at IS NULL
             AND ($1::text IS NULL OR c.status = $1)
             AND ($2::text IS NULL OR c.legal_name ILIKE $2 ESCAPE '\' OR c.nib = $3)
             AND ($4::timestamptz IS NULL OR $5::uuid IS NULL OR (c.created_at, c.id) < ($4, $5))
           ORDER BY c.created_at DESC, c.id DESC
           LIMIT $6"#,
        filter.status,
        filter.name_pattern,
        filter.nib_exact,
        after.map(|a| a.0),
        after.map(|a| a.1),
        limit,
    )
    .fetch_all(pool)
    .await
}
