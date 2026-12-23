//! SQL verifikasi tenaga kesehatan oleh Verifikator (US-203). Hanya tabel milik modul `practitioner`
//! (`health_worker`, `health_worker_license`, `health_worker_affiliation_confirmation`,
//! `health_worker_verification_decision`; migrasi 20261215200000 dan 20261215510000). Klinik penaung dibaca lewat
//! `catalog::api`, kode alasan lewat `platform::api`.
//!
//! "Dokumen terbuka" = baris izin belum terhapus dan bukan `superseded`. "Konfirmasi berlaku" = konfirmasi hidup yang
//! dicatat atau diperbarui SETELAH keputusan terakhir atas tenaga kesehatan itu (US-203 AC2; konfirmasi putaran yang
//! ditolak tidak terbawa).

use super::review_domain::OpenLicense;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// Satu baris antrean.
pub(super) struct QueueRow {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) profession: String,
    pub(super) partner_id: Uuid,
    pub(super) verification_status: String,
    pub(super) created_at: OffsetDateTime,
    pub(super) documents_complete: bool,
    pub(super) sip_expires_on: Option<Date>,
    pub(super) affiliation_recorded: bool,
}

/// Antrean per status (dan profesi bila diisi), terlama lebih dulu, setelah posisi `(after_at, after_id)`.
pub(super) async fn queue(
    pool: &PgPool,
    status: &str,
    profession: Option<&str>,
    after_at: Option<OffsetDateTime>,
    after_id: Option<Uuid>,
    fetch: i64,
) -> Result<Vec<QueueRow>, sqlx::Error> {
    sqlx::query_as!(
        QueueRow,
        r#"SELECT h.id, h.full_name, h.profession, h.partner_id, h.verification_status, h.created_at,
                  (EXISTS (SELECT 1 FROM app.health_worker_license l
                            WHERE l.health_worker_id = h.id AND l.deleted_at IS NULL
                              AND l.review_status <> 'superseded' AND l.document_type_code = 'str'
                              AND l.file_id IS NOT NULL)
                   AND EXISTS (SELECT 1 FROM app.health_worker_license l
                                WHERE l.health_worker_id = h.id AND l.deleted_at IS NULL
                                  AND l.review_status <> 'superseded' AND l.document_type_code = 'sip'
                                  AND l.file_id IS NOT NULL)
                   AND NOT EXISTS (SELECT 1 FROM app.health_worker_license l
                                    WHERE l.health_worker_id = h.id AND l.deleted_at IS NULL
                                      AND l.review_status <> 'superseded' AND l.file_id IS NULL))
                    AS "documents_complete!",
                  (SELECT min(l.expires_on) FROM app.health_worker_license l
                    WHERE l.health_worker_id = h.id AND l.deleted_at IS NULL
                      AND l.review_status <> 'superseded' AND l.document_type_code = 'sip') AS sip_expires_on,
                  EXISTS (SELECT 1 FROM app.health_worker_affiliation_confirmation c
                           WHERE c.health_worker_id = h.id AND c.deleted_at IS NULL
                             AND c.updated_at > coalesce((SELECT max(d.created_at)
                                                            FROM app.health_worker_verification_decision d
                                                           WHERE d.health_worker_id = h.id), '-infinity'))
                    AS "affiliation_recorded!"
           FROM app.health_worker h
           WHERE h.deleted_at IS NULL AND h.verification_status = $1
             AND ($2::text IS NULL OR h.profession = $2)
             AND ($3::timestamptz IS NULL OR (h.created_at, h.id) > ($3, $4::uuid))
           ORDER BY h.created_at, h.id
           LIMIT $5"#,
        status,
        profession,
        after_at,
        after_id,
        fetch,
    )
    .fetch_all(pool)
    .await
}

/// Profil tenaga kesehatan hidup.
pub(super) struct HealthWorkerRow {
    pub(super) id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) full_name: String,
    pub(super) profession: String,
    pub(super) verification_status: String,
    pub(super) approved_at: Option<OffsetDateTime>,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn health_worker(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<HealthWorkerRow>, sqlx::Error> {
    sqlx::query_as!(
        HealthWorkerRow,
        "SELECT id, partner_id, full_name, profession, verification_status, approved_at, created_at \
           FROM app.health_worker WHERE id = $1 AND deleted_at IS NULL",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Status, klinik, dan akun profil hidup, dengan kunci baris `FOR UPDATE` (keputusan pertama menang, TC-US-203-5).
/// Akun = penerima pemberitahuan keputusan (US-203 AC3, TD-1003).
pub(super) struct LockedHealthWorker {
    pub(super) account_id: Uuid,
    pub(super) partner_id: Uuid,
    pub(super) verification_status: String,
}

pub(super) async fn lock_health_worker(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<LockedHealthWorker>, sqlx::Error> {
    sqlx::query_as!(
        LockedHealthWorker,
        "SELECT account_id, partner_id, verification_status FROM app.health_worker \
          WHERE id = $1 AND deleted_at IS NULL FOR UPDATE",
        id,
    )
    .fetch_optional(conn)
    .await
}

/// Satu dokumen izin untuk detail (tanpa `superseded`, tanpa yang terhapus).
pub(super) struct LicenseRow {
    pub(super) id: Uuid,
    pub(super) document_type_code: String,
    pub(super) document_number: Option<String>,
    pub(super) expires_on: Option<Date>,
    pub(super) file_id: Option<Uuid>,
    pub(super) review_status: String,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn open_licenses(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
) -> Result<Vec<LicenseRow>, sqlx::Error> {
    sqlx::query_as!(
        LicenseRow,
        "SELECT id, document_type_code, document_number, expires_on, file_id, review_status, created_at \
           FROM app.health_worker_license \
          WHERE health_worker_id = $1 AND deleted_at IS NULL AND review_status <> 'superseded' \
          ORDER BY document_type_code, created_at, id",
        health_worker_id,
    )
    .fetch_all(conn)
    .await
}

impl LicenseRow {
    pub(super) fn open(&self) -> OpenLicense {
        OpenLicense {
            id: self.id,
            document_type_code: self.document_type_code.clone(),
            file_id: self.file_id,
            expires_on: self.expires_on,
        }
    }
}

/// Konfirmasi afiliasi hidup beserta penanda berlaku (dicatat setelah keputusan terakhir).
pub(super) struct ConfirmationRow {
    pub(super) id: Uuid,
    pub(super) confirmed_on: Date,
    pub(super) confirmation_method: String,
    pub(super) clinic_officer_name: String,
    pub(super) updated_at: OffsetDateTime,
    pub(super) current: bool,
}

pub(super) async fn live_confirmation(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
) -> Result<Option<ConfirmationRow>, sqlx::Error> {
    sqlx::query_as!(
        ConfirmationRow,
        r#"SELECT c.id, c.confirmed_on, c.confirmation_method, c.clinic_officer_name, c.updated_at,
                  c.updated_at > coalesce((SELECT max(d.created_at) FROM app.health_worker_verification_decision d
                                            WHERE d.health_worker_id = c.health_worker_id), '-infinity')
                    AS "current!"
             FROM app.health_worker_affiliation_confirmation c
            WHERE c.health_worker_id = $1 AND c.deleted_at IS NULL"#,
        health_worker_id,
    )
    .fetch_optional(conn)
    .await
}

/// Keputusan terakhir.
pub(super) struct DecisionRow {
    pub(super) decision: String,
    pub(super) reason_code: Option<String>,
    pub(super) created_at: OffsetDateTime,
}

pub(super) async fn last_decision(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
) -> Result<Option<DecisionRow>, sqlx::Error> {
    sqlx::query_as!(
        DecisionRow,
        "SELECT decision, reason_code, created_at FROM app.health_worker_verification_decision \
          WHERE health_worker_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
        health_worker_id,
    )
    .fetch_optional(conn)
    .await
}

/// Berkas dokumen izin yang dapat diunduh: dokumen dan profil belum terhapus, berkas ada. Mengembalikan
/// `(file_id, health_worker_id, partner_id)`.
pub(super) async fn license_file(
    pool: &PgPool,
    license_id: Uuid,
) -> Result<Option<(Uuid, Uuid, Uuid)>, sqlx::Error> {
    let row = sqlx::query!(
        r#"SELECT l.file_id AS "file_id!", h.id AS health_worker_id, h.partner_id
             FROM app.health_worker_license l
             JOIN app.health_worker h ON h.id = l.health_worker_id
            WHERE l.id = $1 AND l.deleted_at IS NULL AND h.deleted_at IS NULL AND l.file_id IS NOT NULL"#,
        license_id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(row.map(|r| (r.file_id, r.health_worker_id, r.partner_id)))
}

/// Konfirmasi baru.
pub(super) struct NewConfirmation<'a> {
    pub(super) id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) confirmed_on: Date,
    pub(super) confirmation_method: &'a str,
    pub(super) clinic_officer_name: &'a str,
    pub(super) actor: Uuid,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_confirmation(
    conn: &mut PgConnection,
    c: &NewConfirmation<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.health_worker_affiliation_confirmation \
                (id, created_at, created_by, updated_at, updated_by, health_worker_id, confirmed_on, \
                 confirmation_method, clinic_officer_name) \
         VALUES ($1, $2, $3, $2, $3, $4, $5, $6, $7)",
        c.id,
        c.now,
        c.actor,
        c.health_worker_id,
        c.confirmed_on,
        c.confirmation_method,
        c.clinic_officer_name,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Memperbarui konfirmasi hidup `id` (pencatatan ulang selama pengajuan menunggu). Mengembalikan jumlah baris.
pub(super) async fn update_confirmation(
    conn: &mut PgConnection,
    c: &NewConfirmation<'_>,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE app.health_worker_affiliation_confirmation \
            SET confirmed_on = $3, confirmation_method = $4, clinic_officer_name = $5, updated_at = $6, \
                updated_by = $7 \
          WHERE id = $1 AND health_worker_id = $2 AND deleted_at IS NULL",
        c.id,
        c.health_worker_id,
        c.confirmed_on,
        c.confirmation_method,
        c.clinic_officer_name,
        c.now,
        c.actor,
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Keputusan baru (T).
pub(super) struct NewDecision<'a> {
    pub(super) id: Uuid,
    pub(super) health_worker_id: Uuid,
    pub(super) decision: &'a str,
    pub(super) affiliation_confirmation_id: Option<Uuid>,
    pub(super) reason_code: Option<&'a str>,
    pub(super) actor: Uuid,
    pub(super) now: OffsetDateTime,
}

pub(super) async fn insert_decision(
    conn: &mut PgConnection,
    d: &NewDecision<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO app.health_worker_verification_decision \
                (id, created_at, created_by, health_worker_id, decision, affiliation_confirmation_id, reason_code) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        d.id,
        d.now,
        d.actor,
        d.health_worker_id,
        d.decision,
        d.affiliation_confirmation_id,
        d.reason_code,
    )
    .execute(conn)
    .await?;
    Ok(())
}

/// Memindahkan status dari `pending`; `approved_at` diisi saat disetujui. Mengembalikan jumlah baris (harus 1).
pub(super) async fn set_decided_status(
    conn: &mut PgConnection,
    id: Uuid,
    status: &str,
    actor: Uuid,
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE app.health_worker \
            SET verification_status = $2, \
                approved_at = CASE WHEN $2 = 'approved' THEN $4 ELSE approved_at END, \
                updated_at = $4, updated_by = $3 \
          WHERE id = $1 AND deleted_at IS NULL AND verification_status = 'pending'",
        id,
        status,
        actor,
        now,
    )
    .execute(conn)
    .await?
    .rows_affected())
}

/// Persetujuan: dokumen terbuka yang masih Menunggu (semuanya berberkas, diperiksa pemanggil) menjadi Disetujui dengan
/// pemutus dan waktunya (CHECK `ck_health_worker_license_review_decision`). Mengembalikan jumlah baris.
pub(super) async fn approve_open_licenses(
    conn: &mut PgConnection,
    health_worker_id: Uuid,
    actor: Uuid,
    now: OffsetDateTime,
) -> Result<u64, sqlx::Error> {
    Ok(sqlx::query!(
        "UPDATE app.health_worker_license \
            SET review_status = 'approved', reviewed_at = $3, reviewed_by = $2, updated_at = $3, updated_by = $2 \
          WHERE health_worker_id = $1 AND deleted_at IS NULL AND review_status = 'pending' AND file_id IS NOT NULL",
        health_worker_id,
        actor,
        now,
    )
    .execute(conn)
    .await?
    .rows_affected())
}
