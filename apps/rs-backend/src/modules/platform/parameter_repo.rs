//! Akses data parameter bisnis (`business_parameter`, DD A6.3; US-812). Satu-satunya tempat SQL tabel ini. Query
//! default memfilter baris terhapus lunak (ADR-003); waktu "sekarang" selalu dari jam database.

use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Jumlah baris riwayat (sudah tergantikan) per parameter dan lingkup yang ditampilkan di Back Office. Riwayat lengkap
/// tetap di tabel dan di audit trail E-14; batas ini hanya menjaga ukuran respons.
pub(super) const HISTORY_ROWS: i64 = 10;

/// Satu baris parameter.
pub(super) struct ParameterRow {
    pub(super) id: Uuid,
    pub(super) param_code: String,
    pub(super) scope_key: String,
    pub(super) value_number: i64,
    pub(super) unit: String,
    pub(super) effective_from: OffsetDateTime,
}

/// Baris tampilan Back Office beserta kedudukannya menurut jam database.
pub(super) struct ListedRow {
    pub(super) id: Uuid,
    pub(super) param_code: String,
    pub(super) scope_key: String,
    pub(super) value_number: i64,
    pub(super) unit: String,
    pub(super) effective_from: OffsetDateTime,
    /// `current`, `scheduled`, atau `superseded`.
    pub(super) state: String,
}

/// Nilai berlaku, nilai mendatang, dan riwayat terbaru ([`HISTORY_ROWS`]) setiap parameter dan lingkup, urut kode,
/// lingkup, lalu waktu berlaku terbaru dulu.
pub(super) async fn list(conn: &mut PgConnection) -> Result<Vec<ListedRow>, sqlx::Error> {
    sqlx::query_as!(
        ListedRow,
        r#"WITH r AS (
             SELECT b.id, b.param_code, b.scope_key, b.value_number, b.unit, b.effective_from,
                    b.effective_from > now() AS scheduled,
                    row_number() OVER (PARTITION BY b.param_code, b.scope_key, b.effective_from > now()
                                       ORDER BY b.effective_from DESC) AS rn
             FROM app.business_parameter b
             WHERE b.deleted_at IS NULL)
           SELECT r.id, r.param_code, r.scope_key, r.value_number, r.unit, r.effective_from,
                  CASE WHEN r.scheduled THEN 'scheduled' WHEN r.rn = 1 THEN 'current' ELSE 'superseded' END
                    AS "state!"
           FROM r
           WHERE r.scheduled OR r.rn <= $1::bigint + 1
           ORDER BY r.param_code, r.scope_key, r.effective_from DESC"#,
        HISTORY_ROWS,
    )
    .fetch_all(conn)
    .await
}

/// Baris yang berlaku pada instan `at` untuk satu parameter dan lingkup (DD §0.8 butir 1). `None` bila belum ada.
pub(super) async fn effective_at(
    conn: &mut PgConnection,
    param_code: &str,
    scope_key: &str,
    at: OffsetDateTime,
) -> Result<Option<ParameterRow>, sqlx::Error> {
    sqlx::query_as!(
        ParameterRow,
        r#"SELECT id, param_code, scope_key, value_number, unit, effective_from
           FROM app.business_parameter
           WHERE param_code = $1 AND scope_key = $2 AND deleted_at IS NULL AND effective_from <= $3
           ORDER BY effective_from DESC LIMIT 1"#,
        param_code,
        scope_key,
        at,
    )
    .fetch_optional(conn)
    .await
}

/// Baris yang berlaku sekarang menurut jam database (nilai sebelum di audit E-14).
pub(super) async fn current(
    conn: &mut PgConnection,
    param_code: &str,
    scope_key: &str,
) -> Result<Option<ParameterRow>, sqlx::Error> {
    sqlx::query_as!(
        ParameterRow,
        r#"SELECT id, param_code, scope_key, value_number, unit, effective_from
           FROM app.business_parameter
           WHERE param_code = $1 AND scope_key = $2 AND deleted_at IS NULL AND effective_from <= clock_timestamp()
           ORDER BY effective_from DESC LIMIT 1"#,
        param_code,
        scope_key,
    )
    .fetch_optional(conn)
    .await
}

/// Isian baris parameter baru.
pub(super) struct NewParameter<'a> {
    pub(super) id: Uuid,
    pub(super) actor: Uuid,
    pub(super) param_code: &'a str,
    pub(super) scope_key: &'a str,
    pub(super) value_number: i64,
    pub(super) unit: &'a str,
    /// `None` = sekarang (`clock_timestamp()`); selain itu sudah diperiksa tidak lampau oleh handler (trigger
    /// `fn_effective_row_no_backdate` lapis kedua).
    pub(super) effective_from: Option<OffsetDateTime>,
}

pub(super) async fn insert(
    conn: &mut PgConnection,
    p: NewParameter<'_>,
) -> Result<OffsetDateTime, sqlx::Error> {
    sqlx::query_scalar!(
        "INSERT INTO app.business_parameter (id, created_by, updated_by, param_code, scope_key, value_number, unit, \
            effective_from) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, coalesce($7, clock_timestamp())) RETURNING effective_from",
        p.id,
        p.actor,
        p.param_code,
        p.scope_key,
        p.value_number,
        p.unit,
        p.effective_from,
    )
    .fetch_one(conn)
    .await
}

/// Baris yang akan dibatalkan, dikunci sampai akhir transaksi, dengan tanda apakah masih mendatang menurut jam database.
pub(super) struct LockedRow {
    pub(super) row: ParameterRow,
    pub(super) pending: bool,
}

/// Mengunci baris belum terhapus (`FOR UPDATE`); `None` bila tidak ada atau sudah dibatalkan.
pub(super) async fn lock_for_cancel(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedRow>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT id, param_code, scope_key, value_number, unit, effective_from,
                  effective_from > clock_timestamp() AS "pending!"
           FROM app.business_parameter
           WHERE id = $1 AND deleted_at IS NULL
           FOR UPDATE"#,
        id,
    )
    .fetch_optional(conn)
    .await?;
    Ok(r.map(|r| LockedRow {
        row: ParameterRow {
            id: r.id,
            param_code: r.param_code,
            scope_key: r.scope_key,
            value_number: r.value_number,
            unit: r.unit,
            effective_from: r.effective_from,
        },
        pending: r.pending,
    }))
}

/// Hapus lunak baris mendatang (pembatalan, DD §0.8 butir 2); mengembalikan waktu hapus. Trigger
/// `fn_effective_row_lock` menolak baris berlaku.
pub(super) async fn soft_delete(
    conn: &mut PgConnection,
    id: Uuid,
    actor: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.business_parameter
           SET deleted_at = clock_timestamp(), deleted_by = $2, delete_reason = $3, updated_at = clock_timestamp(),
               updated_by = $2
           WHERE id = $1 AND deleted_at IS NULL
           RETURNING deleted_at AS "deleted_at!""#,
        id,
        actor,
        reason,
    )
    .fetch_optional(conn)
    .await
}
