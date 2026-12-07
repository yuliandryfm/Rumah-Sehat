//! Query sqlx pemberitahuan pemulihan akses HR (A32-T14 B8a; rancangan §2.3, §4.3; migrasi `20261206500000`): fakta
//! permintaan untuk satu `kind`, baris pengiriman per penerima (`corporate_access_recovery_notice_delivery`, kelas O),
//! dan prasyarat "email pemilik terkirim" (KEPUTUSAN-1025). Tabel milik modul `corporate`. Alamat email tidak pernah
//! disimpan atau dibaca di sini (review keamanan S-6). Waktu terkirim dari jam server (`now()`).

use super::recovery_repo::{RepoError, map_db};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::OffsetDateTime;

/// Jenis pemberitahuan pemilik yang wajib terkirim sebelum eksekusi dan reset (rancangan §3.2, KEPUTUSAN-1025).
pub(super) const OWNER_REQUIRED_KINDS: [&str; 2] = ["request_created", "request_approved"];

/// Fakta permintaan untuk handler pemberitahuan, dibaca tanpa transaksi terbuka.
pub(super) struct NoticeFacts {
    pub(super) hr_account_id: Uuid,
    pub(super) corporate_client_id: Uuid,
    pub(super) request_created_at: OffsetDateTime,
    /// `approval.created_at` (jam server, KEPUTUSAN-931); `None` bila belum disetujui.
    pub(super) approval_created_at: Option<OffsetDateTime>,
    /// Riwayat status append-only memuat transisi ke status yang sesuai `kind` (rancangan §4.3 butir 2).
    pub(super) has_transition: bool,
}

pub(super) async fn notice_facts(
    pool: &PgPool,
    request_id: Uuid,
    to_status: &str,
) -> Result<Option<NoticeFacts>, RepoError> {
    sqlx::query_as!(
        NoticeFacts,
        r#"SELECT r.hr_account_id, r.corporate_client_id, r.created_at AS request_created_at,
                  a.created_at AS "approval_created_at?",
                  EXISTS (SELECT 1 FROM app.corporate_access_recovery_request_status_event e
                           WHERE e.request_id = r.id AND e.to_status = $2) AS "has_transition!"
             FROM app.corporate_access_recovery_request r
             LEFT JOIN app.corporate_access_recovery_approval a ON a.request_id = r.id
            WHERE r.id = $1"#,
        request_id,
        to_status,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Mencatat baris penerima (belum terkirim); penerima yang sudah tercatat untuk `kind` yang sama dilewati
/// (`ON CONFLICT DO NOTHING`, UQ `(request_id, kind, recipient_account_id)`).
pub(super) async fn insert_recipients(
    pool: &PgPool,
    request_id: Uuid,
    kind: &str,
    recipients: &[Uuid],
) -> Result<(), RepoError> {
    let ids: Vec<Uuid> = recipients.iter().map(|_| foundation::new_id()).collect();
    sqlx::query!(
        "INSERT INTO app.corporate_access_recovery_notice_delivery (id, request_id, kind, recipient_account_id) \
         SELECT v.id, $2, $3, v.recipient FROM unnest($1::uuid[], $4::uuid[]) AS v(id, recipient) \
         ON CONFLICT (request_id, kind, recipient_account_id) DO NOTHING",
        &ids,
        request_id,
        kind,
        recipients,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Baris penerima `kind` yang belum terkirim: `(id baris, akun penerima)`.
pub(super) struct PendingDelivery {
    pub(super) id: Uuid,
    pub(super) recipient_account_id: Uuid,
}

pub(super) async fn pending_deliveries(
    pool: &PgPool,
    request_id: Uuid,
    kind: &str,
) -> Result<Vec<PendingDelivery>, RepoError> {
    sqlx::query_as!(
        PendingDelivery,
        "SELECT id, recipient_account_id FROM app.corporate_access_recovery_notice_delivery \
          WHERE request_id = $1 AND kind = $2 AND sent_at IS NULL ORDER BY recipient_account_id",
        request_id,
        kind,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Menandai satu baris terkirim (jam server). Baris yang sudah terkirim tidak diubah.
pub(super) async fn mark_sent(pool: &PgPool, delivery_id: Uuid) -> Result<(), RepoError> {
    sqlx::query!(
        "UPDATE app.corporate_access_recovery_notice_delivery SET sent_at = now() \
          WHERE id = $1 AND sent_at IS NULL",
        delivery_id,
    )
    .execute(pool)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Email pemilik `request_created` dan `request_approved` permintaan `request_id` tercatat terkirim (rancangan §3.2,
/// §4.1; KEPUTUSAN-1025). Dipakai worker eksekusi pemulihan di transaksi eksekusinya.
pub(super) async fn owner_notices_sent(
    conn: &mut PgConnection,
    request_id: Uuid,
    owner: Uuid,
) -> Result<bool, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(DISTINCT kind) = 2 AS "sent!" FROM app.corporate_access_recovery_notice_delivery
            WHERE request_id = $1 AND recipient_account_id = $2 AND kind = ANY($3::text[]) AND sent_at IS NOT NULL"#,
        request_id,
        owner,
        &OWNER_REQUIRED_KINDS[..] as &[&str],
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_db)
}
