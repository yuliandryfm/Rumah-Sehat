//! Query atur ulang faktor kedua pasien oleh Layanan Pelanggan (US-207 AC5; migrasi
//! `20261215300000_identity_patient_factor_reset.sql`). Semua tabel kelas O tanpa UPDATE; `created_at` pengajuan dan
//! konfirmasi diisi trigger jam server.
//!
//! "Pengajuan terakhir" akun = tidak ada pengajuan lain akun itu dengan (`created_at`, `id`) lebih besar. Pengajuan
//! (oleh petugas) dan pembukaan tautan (oleh pemegang tautan) mengunci baris akun (`FOR NO KEY UPDATE`) supaya
//! berurutan per akun.

use super::idp_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::PgConnection;
use time::OffsetDateTime;

/// Akun pasien sasaran, dikunci sampai akhir transaksi.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct ResetTarget {
    /// `account.status` apa adanya.
    pub status: String,
    /// Data pribadi akun sudah dianonimkan.
    pub anonymized: bool,
    /// `account.idp_subject` ada (pengguna Keycloak sudah terikat).
    pub bound: bool,
}

impl std::fmt::Debug for ResetTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ResetTarget")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// Mengunci akun pasien `account_id` (belum dihapus lunak) untuk pengajuan atau pembukaan tautan.
pub(super) async fn lock_patient(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<ResetTarget>, RepoError> {
    sqlx::query_as!(
        ResetTarget,
        r#"SELECT status, anonymized_at IS NOT NULL AS "anonymized!", idp_subject IS NOT NULL AS "bound!"
             FROM app.account
            WHERE id = $1 AND account_type = 'patient' AND idp_realm = 'pasien' AND deleted_at IS NULL
            FOR NO KEY UPDATE"#,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Jumlah pengajuan akun `account_id` dalam 24 jam terakhir (jam server database).
pub(super) async fn requests_last_day(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.patient_factor_reset_request
            WHERE account_id = $1 AND created_at > now() - interval '24 hours'"#,
        account_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Pengajuan terakhir akun sudah dikonfirmasi dan niat reset atau daftar ulangnya masih `pending` (worker sedang
/// memproses): pengajuan baru ditolak supaya dua reset tidak bertumpuk.
pub(super) async fn reset_in_progress(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.patient_factor_reset_confirmation c
               JOIN app.idp_provisioning_intent i ON i.id = c.intent_id OR i.origin_intent_id = c.intent_id
               JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
              WHERE c.account_id = $1 AND s.status = 'pending') AS "busy!""#,
        account_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Menyisipkan pengajuan; `created_at` dari trigger jam server. Mengembalikan `created_at` itu.
pub(super) async fn insert_request(
    conn: &mut PgConnection,
    id: Uuid,
    account_id: Uuid,
    requested_by: Uuid,
    reason: &str,
    correlation_id: Uuid,
) -> Result<OffsetDateTime, RepoError> {
    sqlx::query_scalar!(
        "INSERT INTO app.patient_factor_reset_request (id, account_id, requested_by, reason, correlation_id) \
         VALUES ($1, $2, $3, $4, $5) RETURNING created_at",
        id,
        account_id,
        requested_by,
        reason,
        correlation_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Keadaan token untuk pembukaan tautan (dibaca sebelum dan di dalam transaksi berkunci akun).
#[derive(Debug, Clone)]
pub(super) struct TokenTarget {
    pub request_id: Uuid,
    pub account_id: Uuid,
    pub requested_at: OffsetDateTime,
    pub latest: bool,
    pub used: bool,
}

/// Pengajuan milik token ber-hash `hash`.
pub(super) async fn token_target(
    conn: &mut PgConnection,
    hash: &[u8],
) -> Result<Option<TokenTarget>, RepoError> {
    sqlx::query_as!(
        TokenTarget,
        r#"SELECT r.id AS request_id, r.account_id, r.created_at AS requested_at,
                  NOT EXISTS (SELECT 1 FROM app.patient_factor_reset_request n
                               WHERE n.account_id = r.account_id
                                 AND (n.created_at, n.id) > (r.created_at, r.id)) AS "latest!",
                  EXISTS (SELECT 1 FROM app.patient_factor_reset_confirmation c WHERE c.request_id = r.id)
                    AS "used!"
             FROM app.patient_factor_reset_token t
             JOIN app.patient_factor_reset_request r ON r.id = t.request_id
            WHERE t.token_hash = $1"#,
        hash,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Konfirmasi pembukaan tautan; `UNIQUE (request_id)` menolak pembukaan kedua (`23505`).
pub(super) async fn insert_confirmation(
    conn: &mut PgConnection,
    id: Uuid,
    request_id: Uuid,
    account_id: Uuid,
    intent_id: Uuid,
    correlation_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.patient_factor_reset_confirmation \
           (id, request_id, account_id, intent_id, correlation_id) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        request_id,
        account_id,
        intent_id,
        correlation_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Keadaan pengajuan `request_id` untuk job tautan.
#[derive(Clone)]
pub(super) struct LinkTarget {
    /// Email akun saat ini (salinan `account.email`).
    pub email: String,
    /// Waktu pengajuan (jam server).
    pub requested_at: OffsetDateTime,
    /// Pengajuan terakhir akun, belum dikonfirmasi, akun pasien aktif.
    pub sendable: bool,
}

impl std::fmt::Debug for LinkTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkTarget")
            .field("sendable", &self.sendable)
            .finish_non_exhaustive()
    }
}

/// Alamat dan keadaan pengajuan `request_id` (alamat selalu dari baris akun, tidak pernah dari muatan job).
pub(super) async fn link_target(
    pool: &sqlx::PgPool,
    request_id: Uuid,
) -> Result<Option<LinkTarget>, RepoError> {
    sqlx::query_as!(
        LinkTarget,
        r#"SELECT a.email, r.created_at AS requested_at,
                  (a.status = 'active' AND a.deleted_at IS NULL AND a.anonymized_at IS NULL
                   AND a.account_type = 'patient'
                   AND NOT EXISTS (SELECT 1 FROM app.patient_factor_reset_request n
                                    WHERE n.account_id = r.account_id
                                      AND (n.created_at, n.id) > (r.created_at, r.id))
                   AND NOT EXISTS (SELECT 1 FROM app.patient_factor_reset_confirmation c
                                    WHERE c.request_id = r.id)) AS "sendable!"
             FROM app.patient_factor_reset_request r
             JOIN app.account a ON a.id = r.account_id
            WHERE r.id = $1"#,
        request_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Menyimpan hash token tautan (token terbuka tidak pernah disimpan).
pub(super) async fn insert_token(
    pool: &sqlx::PgPool,
    id: Uuid,
    request_id: Uuid,
    hash: &[u8],
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.patient_factor_reset_token (id, request_id, token_hash) VALUES ($1, $2, $3)",
        id,
        request_id,
        hash,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Konteks niat `reset_wa_factor` tujuan `patient_factor_reset` untuk worker IdP (lapis database, tidak cukup
/// sendiri; kontrol utama di Keycloak, ADR-032 butir 7.3).
#[derive(Debug, Clone, Copy)]
pub(super) struct ExecutionContext {
    pub account_id: Uuid,
    pub confirmed_at: OffsetDateTime,
    pub db_now: OffsetDateTime,
}

/// Konfirmasi yang mengikat niat `intent_id`; `None` bila tidak ada.
pub(super) async fn execution_context(
    conn: &mut PgConnection,
    intent_id: Uuid,
) -> Result<Option<ExecutionContext>, RepoError> {
    sqlx::query_as!(
        ExecutionContext,
        r#"SELECT account_id, created_at AS confirmed_at, now() AS "db_now!"
             FROM app.patient_factor_reset_confirmation
            WHERE intent_id = $1"#,
        intent_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Konfirmasi milik niat reset `intent_id` (untuk menjadwalkan pemberitahuan di transaksi hasil worker).
pub(super) async fn confirmation_for_intent(
    conn: &mut PgConnection,
    intent_id: Uuid,
) -> Result<Option<Uuid>, RepoError> {
    sqlx::query_scalar!(
        "SELECT id FROM app.patient_factor_reset_confirmation WHERE intent_id = $1",
        intent_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Email akun pasien hidup pemilik konfirmasi `confirmation_id` (pemberitahuan sesudah reset).
pub(super) async fn notice_address(
    pool: &sqlx::PgPool,
    confirmation_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT a.email FROM app.patient_factor_reset_confirmation c \
           JOIN app.account a ON a.id = c.account_id \
          WHERE c.id = $1 AND a.account_type = 'patient' AND a.deleted_at IS NULL AND a.anonymized_at IS NULL",
        confirmation_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Pengajuan terakhir akun beserta status niat reset dan daftar ulangnya (layar Akun pasien).
#[derive(Debug, Clone)]
pub(super) struct LatestReset {
    pub requested_at: OffsetDateTime,
    pub confirmed: bool,
    pub reset_status: Option<String>,
    pub reenroll_status: Option<String>,
}

/// Pengajuan terakhir akun `account_id`.
pub(super) async fn latest_reset(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<LatestReset>, RepoError> {
    sqlx::query_as!(
        LatestReset,
        r#"SELECT r.created_at AS requested_at,
                  (c.id IS NOT NULL) AS "confirmed!",
                  s.status AS "reset_status?",
                  (SELECT ns.status FROM app.idp_provisioning_intent n
                     JOIN app.idp_provisioning_intent_state ns ON ns.idp_provisioning_intent_id = n.id
                    WHERE n.origin_intent_id = c.intent_id AND n.operation = 'send_wa_reenroll'
                    LIMIT 1) AS "reenroll_status?"
             FROM app.patient_factor_reset_request r
             LEFT JOIN app.patient_factor_reset_confirmation c ON c.request_id = r.id
             LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = c.intent_id
            WHERE r.account_id = $1
            ORDER BY r.created_at DESC, r.id DESC
            LIMIT 1"#,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}
