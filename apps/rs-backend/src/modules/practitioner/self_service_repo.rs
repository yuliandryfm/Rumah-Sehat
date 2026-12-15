//! Query layanan mandiri tenaga kesehatan (US-202 B2): profil milik akun pemanggil, dokumen izin berjalan, dan
//! pemasangan berkas STR/SIP. Hanya tabel modul `practitioner` (`health_worker`, `health_worker_license`); berkas
//! (`stored_file`) dicatat modul `platform`. Nomor STR/SIP tidak pernah ditulis ke log (baris tanpa `Debug`).

use foundation::Uuid;
use sqlx::PgConnection;
use time::{Date, OffsetDateTime};

/// Profil tenaga kesehatan hidup milik akun.
pub(super) struct ProfileRow {
    pub(super) id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) profession: String,
    pub(super) verification_status: String,
}

/// Profil hidup milik `account_id` (tanpa kunci).
pub(super) async fn profile_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<ProfileRow>, sqlx::Error> {
    sqlx::query_as!(
        ProfileRow,
        "SELECT id, partner_id, profession, verification_status FROM app.health_worker \
          WHERE account_id = $1 AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Profil hidup milik `account_id`, dikunci `FOR UPDATE`: unggahan berkas dan keputusan Verifikator atas profil yang
/// sama berurutan (urutan kunci: profil lalu dokumen).
pub(super) async fn lock_profile_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<ProfileRow>, sqlx::Error> {
    sqlx::query_as!(
        ProfileRow,
        "SELECT id, partner_id, profession, verification_status FROM app.health_worker \
          WHERE account_id = $1 AND deleted_at IS NULL FOR UPDATE",
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Klinik penaung profil hidup milik `account_id`.
pub(super) async fn clinic_of_account(
    conn: &mut PgConnection,
    account_id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT partner_id FROM app.health_worker WHERE account_id = $1 AND deleted_at IS NULL",
        account_id,
    )
    .fetch_optional(conn)
    .await
}

/// Baris dokumen izin yang berjalan (belum dihapus, belum digantikan). Nomor dokumen data pribadi: tanpa `Debug`.
pub(super) struct LicenseRow {
    pub(super) id: Uuid,
    pub(super) document_type_code: String,
    pub(super) document_number: Option<String>,
    pub(super) expires_on: Option<Date>,
    pub(super) file_id: Option<Uuid>,
    pub(super) review_status: String,
    pub(super) rejection_reason: Option<String>,
}

/// Dokumen izin berjalan milik profil, terbaru dulu per jenis (pemanggil memilih baris pertama per jenis).
pub(super) async fn current_licenses(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
) -> Result<Vec<LicenseRow>, sqlx::Error> {
    sqlx::query_as!(
        LicenseRow,
        "SELECT id, document_type_code, document_number, expires_on, file_id, review_status, rejection_reason \
           FROM app.health_worker_license \
          WHERE health_worker_id = $1 AND deleted_at IS NULL AND review_status <> 'superseded' \
          ORDER BY created_at DESC, id DESC",
        health_worker_id,
    )
    .fetch_all(conn)
    .await
}

/// Memasang berkas pertama pada baris izin pendaftaran yang belum berberkas (KEPUTUSAN-1742). `false` bila baris sudah
/// berberkas, tidak lagi menunggu, atau terhapus.
pub(super) async fn attach_file(
    conn: &mut PgConnection,
    license_id: Uuid,
    file_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.health_worker_license SET file_id = $2, updated_at = $4, updated_by = $3 \
          WHERE id = $1 AND file_id IS NULL AND review_status = 'pending' AND deleted_at IS NULL",
        license_id,
        file_id,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Menandai baris izin berberkas yang menunggu atau ditolak sebagai digantikan unggahan baru (DD A4.2 "setiap unggahan
/// baru menjadi baris baru"); keputusan dan alasan penolakan lama tetap tersimpan di baris itu. `false` bila baris
/// tidak lagi menunggu/ditolak atau terhapus.
pub(super) async fn supersede(
    conn: &mut PgConnection,
    license_id: Uuid,
    by: Uuid,
    now: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "UPDATE app.health_worker_license SET review_status = 'superseded', updated_at = $3, updated_by = $2 \
          WHERE id = $1 AND file_id IS NOT NULL AND review_status IN ('pending','rejected') AND deleted_at IS NULL",
        license_id,
        by,
        now,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Baris izin baru berberkas, berstatus `pending`; nomor dan tanggal berakhir disalin dari baris yang digantikan.
pub(super) struct NewLicenseWithFile<'a> {
    pub(super) id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) document_type_code: &'a str,
    pub(super) document_number: Option<&'a str>,
    pub(super) expires_on: Option<Date>,
    pub(super) file_id: Uuid,
    pub(super) by: Uuid,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_license_with_file(
    conn: &mut PgConnection,
    r: &NewLicenseWithFile<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.health_worker_license (id, created_at, created_by, updated_at, updated_by, health_worker_id, \
                                                document_type_code, document_number, expires_on, file_id, \
                                                review_status) \
         VALUES ($1, $2, $3, $2, $3, $4, $5, $6, $7, $8, 'pending')",
        r.id,
        r.now,
        r.by,
        r.health_worker_id,
        r.document_type_code,
        r.document_number,
        r.expires_on,
        r.file_id,
    )
    .execute(conn)
    .await?;
    Ok(())
}
