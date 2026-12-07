//! Query ubah email pasien (F1-T57; migrasi `20261207900000_identity_email_change.sql`, DD A1.10–A1.13). Semua tabel
//! kelas O tanpa UPDATE; `created_at` pengajuan dan konfirmasi diisi trigger jam server.
//!
//! "Pengajuan terakhir" akun = tidak ada pengajuan lain akun itu dengan (`created_at`, `id`) lebih besar. Pengajuan dan
//! penukaran mengunci baris akun (`FOR NO KEY UPDATE`) supaya urutan keduanya per akun berurutan.

use super::idp_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{Connection, PgConnection};
use time::OffsetDateTime;

/// Masa berlaku tautan sejak pengajuan (KEPUTUSAN-187). Literal SQL `interval '24 hours'` di query berkas ini wajib
/// sama (diuji `link_validity_matches_sql`).
pub(super) const LINK_VALIDITY: time::Duration = time::Duration::hours(24);

/// Cara pengiriman pengajuan (`email_change_request.delivery`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Delivery {
    /// Tautan ke alamat baru.
    Link,
    /// Alamat dipakai akun lain: hanya pemberitahuan ke pemegang alamat (US-105 AC4e).
    AddressTaken,
}

impl Delivery {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::AddressTaken => "address_taken",
        }
    }
}

/// Mengunci baris akun pasien hidup dan membaca emailnya; `None` bila akun bukan pasien aktif.
pub(super) async fn lock_active_patient(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'pasien' AND account_type = 'patient' AND status = 'active' \
            AND deleted_at IS NULL AND anonymized_at IS NULL \
          FOR NO KEY UPDATE",
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Menyisipkan pengajuan; `created_at` dari trigger jam server. `new_email` hanya untuk [`Delivery::Link`]; alamat
/// milik akun lain tidak disimpan (CHECK `ck_email_change_request_delivery_new_email`).
pub(super) async fn insert_request(
    conn: &mut PgConnection,
    id: Uuid,
    account_id: Uuid,
    new_email: Option<&str>,
    delivery: Delivery,
    correlation_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.email_change_request (id, account_id, new_email, delivery, correlation_id) \
         VALUES ($1, $2, $3, $4, $5)",
        id,
        account_id,
        new_email,
        delivery.as_str(),
        correlation_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Keadaan token untuk penukaran (dibaca di transaksi berkunci akun).
#[derive(Debug, Clone)]
pub(super) struct TokenTarget {
    pub request_id: Uuid,
    pub account_id: Uuid,
    pub delivery: String,
    pub fresh: bool,
    pub latest: bool,
    pub used: bool,
}

/// Pengajuan milik token ber-hash `hash`; `fresh` = belum lewat 24 jam terhadap `now`.
pub(super) async fn token_target(
    conn: &mut PgConnection,
    hash: &[u8],
    now: OffsetDateTime,
) -> Result<Option<TokenTarget>, RepoError> {
    sqlx::query_as!(
        TokenTarget,
        r#"SELECT r.id AS request_id, r.account_id, r.delivery,
                  (r.created_at + interval '24 hours' > $2) AS "fresh!",
                  NOT EXISTS (SELECT 1 FROM app.email_change_request n
                               WHERE n.account_id = r.account_id
                                 AND (n.created_at, n.id) > (r.created_at, r.id)) AS "latest!",
                  EXISTS (SELECT 1 FROM app.email_change_confirmation c WHERE c.request_id = r.id) AS "used!"
             FROM app.email_change_token t
             JOIN app.email_change_request r ON r.id = t.request_id
            WHERE t.token_hash = $1"#,
        hash,
        now,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Konfirmasi penukaran; `UNIQUE (request_id)` menolak penukaran kedua (`23505`).
pub(super) async fn insert_confirmation(
    conn: &mut PgConnection,
    id: Uuid,
    request_id: Uuid,
    account_id: Uuid,
    intent_id: Uuid,
    keep_session_id: Option<&str>,
    correlation_id: Uuid,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.email_change_confirmation \
           (id, request_id, account_id, intent_id, keep_session_id, correlation_id) \
         VALUES ($1, $2, $3, $4, $5, $6)",
        id,
        request_id,
        account_id,
        intent_id,
        keep_session_id,
        correlation_id,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Konteks niat `update_email` untuk worker IdP (lapis database, tidak cukup sendiri: ADR-030 amandemen A1).
#[derive(Debug, Clone)]
pub(super) struct ConfirmedChange {
    pub confirmation_id: Uuid,
    pub confirmed_at: OffsetDateTime,
    pub requested_at: OffsetDateTime,
    pub new_email: Option<String>,
    pub delivery: String,
    pub latest: bool,
}

/// Konfirmasi yang mengikat niat `intent_id` milik akun `account_id`, beserta pengajuannya.
pub(super) async fn confirmed_change(
    conn: &mut PgConnection,
    intent_id: Uuid,
    account_id: Uuid,
) -> Result<Option<ConfirmedChange>, RepoError> {
    sqlx::query_as!(
        ConfirmedChange,
        r#"SELECT c.id AS confirmation_id, c.created_at AS confirmed_at,
                  r.created_at AS requested_at, r.new_email AS "new_email?", r.delivery,
                  NOT EXISTS (SELECT 1 FROM app.email_change_request n
                               WHERE n.account_id = r.account_id
                                 AND (n.created_at, n.id) > (r.created_at, r.id)) AS "latest!"
             FROM app.email_change_confirmation c
             JOIN app.email_change_request r ON r.id = c.request_id AND r.account_id = c.account_id
            WHERE c.intent_id = $1 AND c.account_id = $2"#,
        intent_id,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Akun hidup lain di realm `pasien` yang memakai `email` (pagar sebelum PUT; pendaftaran yang belum sampai Keycloak).
pub(super) async fn other_live_account_with_email(
    conn: &mut PgConnection,
    account_id: Uuid,
    email: &str,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
                           WHERE idp_realm = 'pasien' AND lower(email) = $2 AND id <> $1
                             AND deleted_at IS NULL) AS "taken!""#,
        account_id,
        email,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Mengunci baris akun pasien hidup (`FOR UPDATE`) di transaksi hasil worker dan membaca email salinannya; `None`
/// bila akun tidak hidup lagi (review keamanan US-105 catatan 4: hasil niat yang bertumpuk diurutkan per akun).
pub(super) async fn lock_account_email(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT email FROM app.account \
          WHERE id = $1 AND idp_realm = 'pasien' AND deleted_at IS NULL \
          FOR UPDATE",
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)
}

/// Pengajuan milik konfirmasi `confirmation_id` masih pengajuan terakhir akunnya (dibaca ulang di transaksi hasil
/// sesudah baris akun dikunci).
pub(super) async fn confirmation_is_latest(
    conn: &mut PgConnection,
    confirmation_id: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.email_change_confirmation c
               JOIN app.email_change_request r ON r.id = c.request_id
              WHERE c.id = $1
                AND NOT EXISTS (SELECT 1 FROM app.email_change_request n
                                 WHERE n.account_id = r.account_id
                                   AND (n.created_at, n.id) > (r.created_at, r.id))) AS "latest!""#,
        confirmation_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}

/// Hasil penggantian salinan email akun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AccountEmailSet {
    /// Diganti.
    Set,
    /// Akun tidak hidup lagi.
    NotLive,
    /// Alamat sudah tercatat pada akun pasien hidup lain (salinan aplikasi menyimpang dari Keycloak).
    Taken,
}

/// Mengganti salinan email akun sesudah Keycloak berganti (transaksi hasil worker).
///
/// `app.account` **tidak** punya indeks unik email: keunikan email ada di Keycloak per realm (KEPUTUSAN-46);
/// `ix_account_idp_realm_lower_email` (migrasi `20261125100000`) hanya indeks biasa untuk pemeriksaan. Karena itu
/// akun pasien hidup lain dengan alamat yang sama diperiksa eksplisit lewat indeks itu dan dijawab
/// [`AccountEmailSet::Taken`]. `23505` tetap ditangkap lewat savepoint sebagai lapis bertahan bila kelak ada
/// constraint unik, sehingga transaksi hasil tetap dapat mencatat hasil rekonsiliasi.
pub(super) async fn set_account_email(
    conn: &mut PgConnection,
    account_id: Uuid,
    email: &str,
) -> Result<AccountEmailSet, RepoError> {
    let held = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM app.account
                           WHERE idp_realm = 'pasien' AND lower(email) = lower($2)
                             AND deleted_at IS NULL AND id <> $1) AS "held!""#,
        account_id,
        email,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    if held {
        return Ok(AccountEmailSet::Taken);
    }
    let mut sp = conn.begin().await.map_err(map_db)?;
    let r = sqlx::query!(
        "UPDATE app.account SET email = $2, updated_at = now() \
          WHERE id = $1 AND idp_realm = 'pasien' AND deleted_at IS NULL",
        account_id,
        email,
    )
    .execute(&mut *sp)
    .await;
    match r {
        Ok(done) => {
            sp.commit().await.map_err(map_db)?;
            Ok(if done.rows_affected() == 1 {
                AccountEmailSet::Set
            } else {
                AccountEmailSet::NotLive
            })
        }
        Err(e) => {
            let err = map_db(e);
            sp.rollback().await.map_err(map_db)?;
            match err {
                RepoError::Database(Some(c)) if c == "23505" => Ok(AccountEmailSet::Taken),
                other => Err(other),
            }
        }
    }
}

/// `keep_session_id` konfirmasi yang mengikat niat `update_email` `intent_id` milik akun `account_id` (niat lanjutan
/// `end_other_sessions`). `None` = tidak ada konfirmasi; `Some(None)` = semua sesi lain diakhiri.
pub(super) async fn keep_session_for_intent(
    conn: &mut PgConnection,
    intent_id: Uuid,
    account_id: Uuid,
) -> Result<Option<Option<String>>, RepoError> {
    let row = sqlx::query!(
        "SELECT keep_session_id FROM app.email_change_confirmation WHERE intent_id = $1 AND account_id = $2",
        intent_id,
        account_id,
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(row.map(|r| r.keep_session_id))
}

/// Penyapu retensi (review DBA US-105 B1 b, pola A1.9): paling banyak `limit` pengajuan yang lebih tua dari `cutoff`,
/// beserta token, pemberitahuan, dan konfirmasinya, dihapus dalam satu transaksi (anak lebih dulu). Pengajuan yang
/// konfirmasinya masih punya niat `pending` (niat `update_email` atau lanjutannya) tidak disapu. Jumlah pengajuan.
pub(super) async fn sweep_email_change(
    pool: &sqlx::PgPool,
    cutoff: OffsetDateTime,
    limit: i64,
) -> Result<u64, RepoError> {
    let mut tx = pool.begin().await.map_err(map_db)?;
    let ids: Vec<Uuid> = sqlx::query_scalar!(
        r#"SELECT r.id FROM app.email_change_request r
            WHERE r.created_at < $1
              AND NOT EXISTS (
                SELECT 1 FROM app.email_change_confirmation c
                  JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = c.intent_id
                 WHERE c.request_id = r.id AND s.status = 'pending')
              AND NOT EXISTS (
                SELECT 1 FROM app.email_change_confirmation c
                  JOIN app.idp_provisioning_intent i
                    ON i.origin_intent_id = c.intent_id AND i.operation = 'end_other_sessions'
                  JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = i.id
                 WHERE c.request_id = r.id AND s.status = 'pending')
            ORDER BY r.created_at
            LIMIT $2"#,
        cutoff,
        limit,
    )
    .fetch_all(&mut *tx)
    .await
    .map_err(map_db)?;
    if ids.is_empty() {
        return Ok(0);
    }
    sqlx::query!(
        "DELETE FROM app.email_change_token WHERE request_id = ANY($1)",
        &ids,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?;
    sqlx::query!(
        "DELETE FROM app.email_change_notice WHERE confirmation_id IN \
           (SELECT id FROM app.email_change_confirmation WHERE request_id = ANY($1))",
        &ids,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?;
    sqlx::query!(
        "DELETE FROM app.email_change_confirmation WHERE request_id = ANY($1)",
        &ids,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?;
    let n = sqlx::query!(
        "DELETE FROM app.email_change_request WHERE id = ANY($1)",
        &ids,
    )
    .execute(&mut *tx)
    .await
    .map_err(map_db)?
    .rows_affected();
    tx.commit().await.map_err(map_db)?;
    Ok(n)
}

/// Menghapus alamat lama sesudah job pemberitahuannya selesai (terkirim, ditolak permanen, atau percobaan terakhir):
/// alamat itu tidak diperlukan lagi (review DBA US-105 B1 b). Sisa yang gagal dihapus disapu umur pakai 96 jam.
pub(super) async fn delete_notice(
    pool: &sqlx::PgPool,
    confirmation_id: Uuid,
) -> Result<u64, RepoError> {
    Ok(sqlx::query!(
        "DELETE FROM app.email_change_notice WHERE confirmation_id = $1",
        confirmation_id,
    )
    .execute(pool)
    .await
    .map_err(map_db)?
    .rows_affected())
}

/// Menyimpan alamat lama untuk pemberitahuan AC4d (satu per konfirmasi).
pub(super) async fn insert_notice(
    conn: &mut PgConnection,
    id: Uuid,
    confirmation_id: Uuid,
    previous_email: &str,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.email_change_notice (id, confirmation_id, previous_email) VALUES ($1, $2, $3) \
         ON CONFLICT (confirmation_id) DO NOTHING",
        id,
        confirmation_id,
        previous_email,
    )
    .execute(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Waktu perubahan email terakhir yang diterapkan ke Keycloak untuk akun `account_id` (status niat `update_email`
/// `succeeded`, atau `failed` rekonsiliasi sesudah Keycloak mungkin berganti) dan `now()` database. Keduanya jam server
/// database: `created_at` riwayat status diisi `DEFAULT now()` dan riwayat itu append-only.
pub(super) async fn email_change_applied_at(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<(Option<OffsetDateTime>, OffsetDateTime), RepoError> {
    let row = sqlx::query!(
        r#"SELECT (SELECT max(e.created_at)
                     FROM app.idp_provisioning_intent i
                     JOIN app.idp_provisioning_intent_status_event e ON e.idp_provisioning_intent_id = i.id
                    WHERE i.account_id = $1 AND i.operation = 'update_email'
                      AND (e.to_status = 'succeeded'
                           OR (e.to_status = 'failed'
                               AND e.reason_code IN ('email_change_lost_update', 'email_change_account_conflict'))))
                  AS "applied_at?",
                  now() AS "db_now!""#,
        account_id,
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)?;
    Ok((row.applied_at, row.db_now))
}

/// Penerima dan alamat baru pemberitahuan "akan diganti" (konfirmasi `confirmation_id`): email akun pasien hidup
/// sekarang dan alamat baru pengajuannya. `None` = akun tidak hidup lagi atau konfirmasi tidak ada.
#[derive(Debug, Clone)]
pub(super) struct PendingNoticeTarget {
    pub account_email: String,
    pub new_email: Option<String>,
}

/// Lihat [`PendingNoticeTarget`].
pub(super) async fn pending_notice_target(
    pool: &sqlx::PgPool,
    confirmation_id: Uuid,
) -> Result<Option<PendingNoticeTarget>, RepoError> {
    sqlx::query_as!(
        PendingNoticeTarget,
        r#"SELECT a.email AS account_email, r.new_email AS "new_email?"
             FROM app.email_change_confirmation c
             JOIN app.email_change_request r ON r.id = c.request_id
             JOIN app.account a ON a.id = c.account_id
            WHERE c.id = $1 AND a.idp_realm = 'pasien' AND a.deleted_at IS NULL"#,
        confirmation_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Alamat lama milik konfirmasi `confirmation_id` (job pemberitahuan).
pub(super) async fn notice_address(
    pool: &sqlx::PgPool,
    confirmation_id: Uuid,
) -> Result<Option<String>, RepoError> {
    sqlx::query_scalar!(
        "SELECT previous_email FROM app.email_change_notice WHERE confirmation_id = $1",
        confirmation_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Pengajuan untuk job tautan: hanya dikirim bila `link`, terakhir, belum ditukar, belum kedaluwarsa, akun aktif.
#[derive(Debug, Clone)]
pub(super) struct LinkTarget {
    pub new_email: Option<String>,
    pub sendable: bool,
}

/// Keadaan pengajuan `request_id` untuk job tautan terhadap `now`.
pub(super) async fn link_target(
    pool: &sqlx::PgPool,
    request_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<LinkTarget>, RepoError> {
    sqlx::query_as!(
        LinkTarget,
        r#"SELECT r.new_email AS "new_email?",
                  (r.delivery = 'link'
                   AND r.created_at + interval '24 hours' > $2
                   AND a.status = 'active' AND a.deleted_at IS NULL
                   AND NOT EXISTS (SELECT 1 FROM app.email_change_request n
                                    WHERE n.account_id = r.account_id
                                      AND (n.created_at, n.id) > (r.created_at, r.id))
                   AND NOT EXISTS (SELECT 1 FROM app.email_change_confirmation c WHERE c.request_id = r.id))
                  AS "sendable!"
             FROM app.email_change_request r
             JOIN app.account a ON a.id = r.account_id
            WHERE r.id = $1"#,
        request_id,
        now,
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
        "INSERT INTO app.email_change_token (id, request_id, token_hash) VALUES ($1, $2, $3)",
        id,
        request_id,
        hash,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Pengajuan terakhir akun beserta konfirmasi dan status niatnya (layar status ubah email).
#[derive(Debug, Clone)]
pub(super) struct LatestChange {
    pub requested_at: OffsetDateTime,
    pub fresh: bool,
    pub confirmed: bool,
    pub intent_status: Option<String>,
}

/// Pengajuan terakhir akun `account_id` terhadap `now`.
pub(super) async fn latest_change(
    pool: &sqlx::PgPool,
    account_id: Uuid,
    now: OffsetDateTime,
) -> Result<Option<LatestChange>, RepoError> {
    sqlx::query_as!(
        LatestChange,
        r#"SELECT r.created_at AS requested_at,
                  (r.created_at + interval '24 hours' > $2) AS "fresh!",
                  (c.id IS NOT NULL) AS "confirmed!",
                  s.status AS "intent_status?"
             FROM app.email_change_request r
             LEFT JOIN app.email_change_confirmation c ON c.request_id = r.id
             LEFT JOIN app.idp_provisioning_intent_state s ON s.idp_provisioning_intent_id = c.intent_id
            WHERE r.account_id = $1
            ORDER BY r.created_at DESC, r.id DESC
            LIMIT 1"#,
        account_id,
        now,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

#[cfg(test)]
mod tests {
    // trace: US-105 AC4b (KEPUTUSAN-187): 24 jam di konstanta dan di SQL sama.
    #[test]
    fn link_validity_matches_sql() {
        assert_eq!(super::LINK_VALIDITY, time::Duration::hours(24));
        let src = include_str!("email_change_repo.rs");
        // Tiga query (penukaran, job tautan, status) + dokumentasi konstanta + baris ini; tidak ada jangka lain.
        assert_eq!(src.matches("interval '24 hours'").count(), 5);
    }
}
