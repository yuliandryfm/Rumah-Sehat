//! Query sqlx kesehatan integrasi per rekanan (US-1405; DD A18.6 `partner_integration_health` kelas O) dan bacaan log
//! galat A18.4 `integration_error_log` untuk pemantauan. Tabel milik modul `integration_gateway`
//! (`apps/rs-backend/module-tables.toml`).
//!
//! Satu baris per rekanan, dibuat saat pesan pertama rekanan itu berhasil atau gagal. Aturan (KEPUTUSAN-2040, T-32):
//! - berhasil pada `t`: `last_success_at = max(lama, t)`; rentetan gagal yang dimulai paling lambat `t` selesai
//!   (`failing_since = NULL`);
//! - gagal pada `t`: `last_failure_at = max(lama, t)`; rentetan gagal dimulai pada `t` bila belum ada rentetan dan tidak
//!   ada keberhasilan setelah `t` (pesan dapat tercatat tidak urut waktu).
//!
//! Keberhasilan beruntun tanpa rentetan gagal tidak ditulis ulang dalam [`SUCCESS_WRITE_GRANULARITY_SECS`], supaya
//! rekanan yang sering sinkron tidak memperbarui baris yang sama di setiap pesan ("sinkron terakhir berhasil" berpresisi
//! satu menit).

use super::repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Presisi "sinkron terakhir berhasil" (detik).
pub(super) const SUCCESS_WRITE_GRANULARITY_SECS: f64 = 60.0;

/// Mencatat keberhasilan pesan rekanan `partner_id` pada `at`.
pub(super) async fn record_success(
    conn: &mut PgConnection,
    partner_id: Uuid,
    at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.partner_integration_health AS h \
           (id, created_at, updated_at, partner_id, last_success_at, last_failure_at, failing_since) \
         VALUES ($1, $3, $3, $2, $3, NULL, NULL) \
         ON CONFLICT (partner_id) DO UPDATE \
            SET last_success_at = GREATEST(h.last_success_at, EXCLUDED.last_success_at), \
                failing_since = CASE WHEN h.failing_since <= EXCLUDED.last_success_at THEN NULL \
                                     ELSE h.failing_since END, \
                updated_at = EXCLUDED.updated_at \
          WHERE h.last_success_at IS NULL OR h.failing_since IS NOT NULL \
             OR h.last_success_at < EXCLUDED.last_success_at - make_interval(secs => $4)",
        foundation::new_id(),
        partner_id,
        at,
        SUCCESS_WRITE_GRANULARITY_SECS,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Mencatat kegagalan pesan rekanan `partner_id` pada `at`.
pub(super) async fn record_failure(
    conn: &mut PgConnection,
    partner_id: Uuid,
    at: OffsetDateTime,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.partner_integration_health AS h \
           (id, created_at, updated_at, partner_id, last_success_at, last_failure_at, failing_since) \
         VALUES ($1, $3, $3, $2, NULL, $3, $3) \
         ON CONFLICT (partner_id) DO UPDATE \
            SET last_failure_at = GREATEST(h.last_failure_at, EXCLUDED.last_failure_at), \
                failing_since = CASE \
                  WHEN h.failing_since IS NOT NULL THEN h.failing_since \
                  WHEN h.last_success_at IS NULL OR h.last_success_at < EXCLUDED.failing_since \
                    THEN EXCLUDED.failing_since \
                  ELSE NULL END, \
                updated_at = EXCLUDED.updated_at",
        foundation::new_id(),
        partner_id,
        at,
    )
    .execute(conn)
    .await
    .map(|_| ())
    .map_err(map_db)
}

/// Ringkasan kesehatan satu rekanan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HealthRow {
    pub(super) partner_id: Uuid,
    pub(super) last_success_at: Option<OffsetDateTime>,
    pub(super) last_failure_at: Option<OffsetDateTime>,
    pub(super) failing_since: Option<OffsetDateTime>,
}

/// Ringkasan kesehatan rekanan `ids` (rekanan tanpa baris tidak ada di hasil).
pub(super) async fn health_of(
    conn: &mut PgConnection,
    ids: &[Uuid],
) -> Result<Vec<HealthRow>, RepoError> {
    sqlx::query_as!(
        HealthRow,
        "SELECT partner_id, last_success_at, last_failure_at, failing_since \
           FROM app.partner_integration_health WHERE partner_id = ANY($1)",
        ids,
    )
    .fetch_all(conn)
    .await
    .map_err(map_db)
}

/// Di antara rekanan `ids` (rekanan berintegrasi Aktif), yang rentetan gagalnya dimulai paling lambat `cutoff`
/// (kandidat Terganggu), terlama dulu. Rekanan Uji atau Nonaktif yang gagal terus tidak pernah menjadi kandidat, jadi
/// tidak menyingkirkan rekanan Aktif dari batas `limit`.
pub(super) async fn failing_since_before(
    pool: &PgPool,
    ids: &[Uuid],
    cutoff: OffsetDateTime,
    limit: i64,
) -> Result<Vec<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT partner_id FROM app.partner_integration_health \
          WHERE partner_id = ANY($1) AND failing_since IS NOT NULL AND failing_since <= $2 \
          ORDER BY failing_since, partner_id LIMIT $3",
        ids,
        cutoff,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Jumlah galat per rekanan `ids` sejak `since` (US-1405 AC1 "jumlah galat 24 jam terakhir"), dari log galat A18.4
/// (masuk dan keluar). Rekanan tanpa galat tidak ada di hasil.
pub(super) async fn error_counts_since(
    pool: &PgPool,
    ids: &[Uuid],
    since: OffsetDateTime,
) -> Result<Vec<(Uuid, i64)>, RepoError> {
    sqlx::query!(
        r#"SELECT partner_id AS "partner_id!", count(*) AS "n!"
             FROM app.integration_error_log
            WHERE partner_id = ANY($1) AND created_at >= $2
            GROUP BY partner_id"#,
        ids,
        since,
    )
    .fetch_all(pool)
    .await
    .map(|rows| rows.into_iter().map(|r| (r.partner_id, r.n)).collect())
    .map_err(map_db)
}

/// Satu galat terbaru untuk detail pemantauan (tanpa isi pesan dan tanpa `detail`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ErrorRow {
    pub(super) created_at: OffsetDateTime,
    pub(super) direction: String,
    pub(super) message_type: String,
    pub(super) error_code: String,
    pub(super) http_status: Option<i16>,
}

/// Paling banyak `limit` galat terbaru rekanan `partner_id`, terbaru dulu.
pub(super) async fn recent_errors(
    pool: &PgPool,
    partner_id: Uuid,
    limit: i64,
) -> Result<Vec<ErrorRow>, RepoError> {
    sqlx::query_as!(
        ErrorRow,
        "SELECT created_at, direction, message_type, error_code, http_status \
           FROM app.integration_error_log WHERE partner_id = $1 \
          ORDER BY created_at DESC, id DESC LIMIT $2",
        partner_id,
        limit,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}
