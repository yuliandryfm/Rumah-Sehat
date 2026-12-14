//! Query tabel milik modul `practitioner` saja (`health_worker` A4.1, `health_worker_license` A4.2; migrasi
//! 20261215200000). Klinik penaung (`partner`) diperiksa modul pemiliknya (`catalog::api`) sebelum baris ini ditulis.

use foundation::Uuid;
use sqlx::PgConnection;
use time::{Date, OffsetDateTime};

/// Profil tenaga kesehatan baru berstatus `pending`.
pub(super) struct NewHealthWorkerRow<'a> {
    pub(super) id: Uuid,
    pub(super) account_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) full_name: &'a str,
    pub(super) profession: &'a str,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_health_worker(
    conn: &mut PgConnection,
    r: &NewHealthWorkerRow<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.health_worker (id, created_at, updated_at, account_id, partner_id, full_name, profession, \
                                        verification_status) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, 'pending')",
        r.id,
        r.now,
        r.account_id,
        r.partner_id,
        r.full_name,
        r.profession,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Nomor izin baru tanpa berkas, berstatus `pending` (berkas menyusul setelah login pertama, KEPUTUSAN-1742).
pub(super) struct NewLicenseRow<'a> {
    pub(super) id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) document_type_code: &'a str,
    pub(super) document_number: &'a str,
    pub(super) expires_on: Option<Date>,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_license(
    conn: &mut PgConnection,
    r: &NewLicenseRow<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.health_worker_license (id, created_at, updated_at, health_worker_id, document_type_code, \
                                                document_number, expires_on, file_id, review_status) \
         VALUES ($1, $2, $2, $3, $4, $5, $6, NULL, 'pending')",
        r.id,
        r.now,
        r.health_worker_id,
        r.document_type_code,
        r.document_number,
        r.expires_on,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Menghapus lunak profil tenaga kesehatan hidup milik akun beserta baris izinnya (pelaku sistem, `updated_by`
/// NULL). Mengembalikan ID profil yang dihapus, bila ada.
pub(super) async fn soft_delete_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
    reason: &str,
) -> Result<Option<Uuid>, sqlx::Error> {
    let id = sqlx::query_scalar!(
        "UPDATE app.health_worker SET deleted_at = now(), delete_reason = $2, updated_at = now(), updated_by = NULL \
          WHERE account_id = $1 AND deleted_at IS NULL RETURNING id",
        account_id,
        reason,
    )
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = id {
        sqlx::query!(
            "UPDATE app.health_worker_license SET deleted_at = now(), delete_reason = $2, updated_at = now(), \
                    updated_by = NULL \
              WHERE health_worker_id = $1 AND deleted_at IS NULL",
            id,
            reason,
        )
        .execute(conn)
        .await?;
    }
    Ok(id)
}
