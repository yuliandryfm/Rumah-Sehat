//! Akses data tarif biaya layanan pembayaran (`payment_method_fee`, DD A6.4; CR-057 Paket 1C, US-1927). Query default
//! memfilter baris terhapus lunak (ADR-003).

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Satu baris tarif.
pub(super) struct FeeRow {
    pub(super) id: Uuid,
    pub(super) method_code: String,
    pub(super) display_name: String,
    pub(super) fee_type: String,
    pub(super) fixed_idr: Option<i64>,
    pub(super) percent_bp: Option<i32>,
    pub(super) charged_to: String,
    pub(super) effective_from: OffsetDateTime,
}

/// Baris yang berlaku sekarang dan yang mendatang per metode untuk satu segmen (tampilan Back Office), urut kode lalu
/// waktu berlaku terbaru dulu.
pub(super) async fn current_and_future(
    conn: &mut PgConnection,
    segment: &str,
) -> Result<Vec<FeeRow>, sqlx::Error> {
    sqlx::query_as!(
        FeeRow,
        r#"SELECT f.id, f.method_code, f.display_name, f.fee_type, f.fixed_idr, f.percent_bp, f.charged_to,
                  f.effective_from
           FROM app.payment_method_fee f
           WHERE f.segment = $1 AND f.deleted_at IS NULL
             AND f.effective_from >= coalesce((SELECT max(x.effective_from) FROM app.payment_method_fee x
                                                WHERE x.segment = f.segment AND x.method_code = f.method_code
                                                  AND x.deleted_at IS NULL AND x.effective_from <= now()),
                                              '-infinity')
           ORDER BY f.method_code, f.effective_from DESC"#,
        segment,
    )
    .fetch_all(conn)
    .await
}

/// Tarif yang berlaku pada instan `at` untuk setiap metode satu segmen (satu baris per metode). Metode tanpa baris
/// berlaku tidak muncul, sehingga tidak ditawarkan (US-1927 AC3).
pub(super) async fn effective_at(
    conn: &mut PgConnection,
    segment: &str,
    at: OffsetDateTime,
) -> Result<Vec<FeeRow>, sqlx::Error> {
    sqlx::query_as!(
        FeeRow,
        r#"SELECT DISTINCT ON (f.method_code)
                  f.id, f.method_code, f.display_name, f.fee_type, f.fixed_idr, f.percent_bp, f.charged_to,
                  f.effective_from
           FROM app.payment_method_fee f
           WHERE f.segment = $1 AND f.deleted_at IS NULL AND f.effective_from <= $2
           ORDER BY f.method_code, f.effective_from DESC"#,
        segment,
        at,
    )
    .fetch_all(conn)
    .await
}

/// Nama tampilan tarif `id`, termasuk tarif terhapus lunak: rujukan historis tarif yang terkunci pada percobaan
/// pembayaran (TD-1741). Tarif hanya disisipkan, tidak pernah diubah (`fee_service::set_fee`), jadi nama ini sama dengan
/// yang dilihat pembayar saat memilih metode.
pub(super) async fn display_name_of(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT display_name FROM app.payment_method_fee WHERE id = $1",
        id
    )
    .fetch_optional(conn)
    .await
}

/// Tarif yang berlaku sekarang untuk satu metode (nilai sebelum di audit E-14).
pub(super) async fn current_for_method(
    conn: &mut PgConnection,
    segment: &str,
    method_code: &str,
) -> Result<Option<FeeRow>, sqlx::Error> {
    sqlx::query_as!(
        FeeRow,
        r#"SELECT id, method_code, display_name, fee_type, fixed_idr, percent_bp, charged_to, effective_from
           FROM app.payment_method_fee
           WHERE segment = $1 AND method_code = $2 AND deleted_at IS NULL AND effective_from <= now()
           ORDER BY effective_from DESC LIMIT 1"#,
        segment,
        method_code,
    )
    .fetch_optional(conn)
    .await
}

/// Isian baris tarif baru.
pub(super) struct NewFee<'a> {
    pub(super) id: Uuid,
    pub(super) actor: Uuid,
    pub(super) segment: &'a str,
    pub(super) method_code: &'a str,
    pub(super) display_name: &'a str,
    pub(super) fee_type: &'a str,
    pub(super) fixed_idr: Option<i64>,
    pub(super) percent_bp: Option<i32>,
    pub(super) charged_to: &'a str,
    /// `None` = sekarang (`clock_timestamp()`, pola pengaturan pajak); selain itu sudah diperiksa tidak lampau oleh
    /// service (trigger `fn_effective_row_no_backdate` lapis kedua).
    pub(super) effective_from: Option<OffsetDateTime>,
}

pub(super) async fn insert(
    conn: &mut PgConnection,
    f: NewFee<'_>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.payment_method_fee (id, created_by, updated_by, segment, method_code, display_name, fee_type, \
            fixed_idr, percent_bp, charged_to, effective_from) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8, $9, coalesce($10, clock_timestamp())) RETURNING effective_from",
        f.id,
        f.actor,
        f.segment,
        f.method_code,
        f.display_name,
        f.fee_type,
        f.fixed_idr,
        f.percent_bp,
        f.charged_to,
        f.effective_from,
    )
    .fetch_one(conn)
    .await
}
