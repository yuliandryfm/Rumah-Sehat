//! Query sqlx anggota keluarga (US-108, US-109) atas tabel milik modul `profile`: `care_recipient` (A2.2, M) dengan
//! `is_account_owner = false`, proyeksi status `identity_verification_request_state` (A2.7), dan `patient` (A2.1).
//! Query Master memfilter baris terhapus (ADR-003); hapus anggota keluarga = soft delete (US-109 AC3).

use super::repo::RepoError;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

fn map_db(e: sqlx::Error) -> RepoError {
    match e
        .as_database_error()
        .and_then(|d| d.constraint().map(str::to_owned))
        .as_deref()
    {
        Some("uqp_care_recipient_patient_id_nik_bidx") => RepoError::DuplicateNikInAccount,
        _ => RepoError::Database,
    }
}

/// Jumlah anggota keluarga aktif pasien (di transaksi yang sudah mengunci baris `patient`).
pub(super) async fn count_family_members(
    conn: &mut PgConnection,
    patient_id: Uuid,
) -> Result<i64, RepoError> {
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM app.care_recipient
           WHERE patient_id = $1 AND NOT is_account_owner AND deleted_at IS NULL"#,
        patient_id,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Apakah salah satu blind index kandidat NIK (semua versi kunci aktif, TD-10) sudah tercatat di penerima layanan
/// aktif lain milik pasien `patient_id`, pemilik akun maupun anggota keluarga (US-108 AC4, AC5). `excluding` =
/// penerima layanan yang sedang diajukan ulang.
pub(super) async fn nik_in_account(
    conn: &mut PgConnection,
    patient_id: Uuid,
    candidates: &[(Vec<u8>, i16)],
    excluding: Option<Uuid>,
) -> Result<bool, RepoError> {
    let (values, versions): (Vec<Vec<u8>>, Vec<i16>) = candidates.iter().cloned().unzip();
    sqlx::query_scalar!(
        r#"SELECT EXISTS (
             SELECT 1 FROM app.care_recipient
              WHERE patient_id = $1 AND deleted_at IS NULL
                AND ($4::uuid IS NULL OR id <> $4)
                AND (nik_bidx, nik_bidx_key_version) IN
                    (SELECT v, k FROM UNNEST($2::bytea[], $3::smallint[]) AS c(v, k))
           ) AS "taken!""#,
        patient_id,
        &values,
        &versions,
        excluding,
    )
    .fetch_one(conn)
    .await
    .map_err(map_db)
}

/// Baris anggota keluarga baru (US-108 AC1, AC2).
pub(super) struct NewFamilyMember<'a> {
    pub(super) id: Uuid,
    pub(super) patient_id: Uuid,
    pub(super) created_by: Uuid,
    pub(super) relationship: &'a str,
    pub(super) full_name: &'a str,
    pub(super) birth_date: Date,
    pub(super) sex: &'a str,
}

pub(super) async fn insert_family_member(
    conn: &mut PgConnection,
    m: &NewFamilyMember<'_>,
) -> Result<(), RepoError> {
    sqlx::query!(
        "INSERT INTO app.care_recipient (id, created_by, updated_by, patient_id, is_account_owner, relationship, \
                                         full_name, birth_date, sex) \
         VALUES ($1, $2, $2, $3, false, $4, $5, $6, $7)",
        m.id,
        m.created_by,
        m.patient_id,
        m.relationship,
        m.full_name,
        m.birth_date,
        m.sex,
    )
    .execute(conn)
    .await
    .map_err(map_db)?;
    Ok(())
}

/// Satu anggota keluarga aktif beserta status identitas efektifnya.
pub(super) struct FamilyRow {
    pub(super) id: Uuid,
    pub(super) relationship: Option<String>,
    pub(super) full_name: String,
    pub(super) birth_date: Date,
    pub(super) sex: String,
    pub(super) nik_last4: Option<String>,
    /// Status permintaan efektif (`None` = "Belum diunggah").
    pub(super) identity_status: Option<String>,
    /// Jenis dokumen (`ktp` | `kk`) permintaan efektif; `None` = belum pernah mengajukan (KEPUTUSAN-2808).
    pub(super) submitted_document_type: Option<String>,
    pub(super) created_at: OffsetDateTime,
}

/// Anggota keluarga aktif milik akun pasien `account_id`, urut dibuat (KU-04: baris terhapus tidak tampil).
pub(super) async fn list_family_members(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<FamilyRow>, RepoError> {
    sqlx::query_as!(
        FamilyRow,
        r#"SELECT cr.id, cr.relationship, cr.full_name, cr.birth_date, cr.sex, cr.nik_last4::text AS nik_last4,
                  s.status AS "identity_status?", d.document_type AS "submitted_document_type?", cr.created_at
           FROM app.patient p
           JOIN app.care_recipient cr ON cr.patient_id = p.id AND NOT cr.is_account_owner
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           LEFT JOIN app.identity_verification_request r ON r.id = cr.latest_verification_request_id
           LEFT JOIN app.identity_document d ON d.id = r.identity_document_id
           WHERE p.account_id = $1 AND p.deleted_at IS NULL AND cr.deleted_at IS NULL
           ORDER BY cr.created_at, cr.id"#,
        account_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Satu penerima layanan untuk saringan riwayat (TD-1641).
pub(super) struct HistoryRecipientRow {
    pub(super) id: Uuid,
    pub(super) is_account_owner: bool,
    pub(super) relationship: Option<String>,
    pub(super) full_name: String,
    pub(super) deleted: bool,
}

/// Penerima layanan akun pasien `account_id` untuk saringan riwayat layanan (TD-1641; US-310 AC3, US-109 AC3,
/// KEPUTUSAN-2722, KEPUTUSAN-2801): pemilik akun, anggota keluarga aktif, lalu anggota keluarga yang sudah dihapus
/// lunak (penyaringan "punya riwayat layanan" di use case). Pengecualian baca riwayat atas filter ADR-003 yang sama dengan `care_recipient_owner_for_history`; baris
/// yang sudah dianonimkan tidak ikut (datanya tidak lagi disimpan, PT-24). Pasien terhapus = daftar kosong.
pub(super) async fn history_recipients(
    pool: &PgPool,
    account_id: Uuid,
) -> Result<Vec<HistoryRecipientRow>, RepoError> {
    sqlx::query_as!(
        HistoryRecipientRow,
        r#"SELECT cr.id, cr.is_account_owner, cr.relationship, cr.full_name,
                  cr.deleted_at IS NOT NULL AS "deleted!"
           FROM app.patient p
           JOIN app.care_recipient cr ON cr.patient_id = p.id
           WHERE p.account_id = $1 AND p.deleted_at IS NULL AND cr.anonymized_at IS NULL
           ORDER BY cr.is_account_owner DESC, cr.deleted_at IS NOT NULL, cr.created_at, cr.id"#,
        account_id,
    )
    .fetch_all(pool)
    .await
    .map_err(map_db)
}

/// Satu anggota keluarga aktif `care_recipient_id` (bukan pemilik akun). Pemanggil lebih dulu memeriksa relasi
/// kepemilikan (`authz::care_recipient_access`).
pub(super) async fn family_member(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<FamilyRow>, RepoError> {
    sqlx::query_as!(
        FamilyRow,
        r#"SELECT cr.id, cr.relationship, cr.full_name, cr.birth_date, cr.sex, cr.nik_last4::text AS nik_last4,
                  s.status AS "identity_status?", d.document_type AS "submitted_document_type?", cr.created_at
           FROM app.care_recipient cr
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           LEFT JOIN app.identity_verification_request r ON r.id = cr.latest_verification_request_id
           LEFT JOIN app.identity_document d ON d.id = r.identity_document_id
           WHERE cr.id = $1 AND NOT cr.is_account_owner AND cr.deleted_at IS NULL"#,
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}

/// Anggota keluarga yang dikunci (`FOR UPDATE`) untuk ubah atau hapus: ubah, hapus, pengajuan identitas, dan
/// keputusan Verifikator atas penerima layanan yang sama berjalan berurutan.
pub(super) struct LockedFamilyMember {
    pub(super) relationship: Option<String>,
    pub(super) full_name: String,
    pub(super) birth_date: Date,
    pub(super) sex: String,
    pub(super) latest_verification_request_id: Option<Uuid>,
    pub(super) identity_status: Option<String>,
}

pub(super) async fn lock_family_member(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
) -> Result<Option<LockedFamilyMember>, RepoError> {
    sqlx::query_as!(
        LockedFamilyMember,
        r#"SELECT cr.relationship, cr.full_name, cr.birth_date, cr.sex,
                  cr.latest_verification_request_id, s.status AS "identity_status?"
           FROM app.care_recipient cr
           LEFT JOIN app.identity_verification_request_state s
                  ON s.identity_verification_request_id = cr.latest_verification_request_id
           WHERE cr.id = $1 AND NOT cr.is_account_owner AND cr.deleted_at IS NULL
           FOR UPDATE OF cr"#,
        care_recipient_id,
    )
    .fetch_optional(conn)
    .await
    .map_err(map_db)
}

/// Data diri anggota keluarga yang diubah pasien (US-109 AC1).
pub(super) struct FamilyUpdate<'a> {
    pub(super) relationship: &'a str,
    pub(super) full_name: &'a str,
    pub(super) birth_date: Date,
    pub(super) sex: &'a str,
}

pub(super) async fn update_family_member(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    u: &FamilyUpdate<'_>,
    updated_by: Uuid,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.care_recipient \
            SET relationship = $2, full_name = $3, birth_date = $4, sex = $5, updated_at = now(), updated_by = $6 \
          WHERE id = $1 AND NOT is_account_owner AND deleted_at IS NULL",
        care_recipient_id,
        u.relationship,
        u.full_name,
        u.birth_date,
        u.sex,
        updated_by,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Soft delete anggota keluarga (US-109 AC3, ADR-003). Riwayat transaksi dan dokumen yang menunjuknya tetap ada.
pub(super) async fn soft_delete_family_member(
    conn: &mut PgConnection,
    care_recipient_id: Uuid,
    deleted_by: Uuid,
    reason: &str,
) -> Result<(), RepoError> {
    let n = sqlx::query!(
        "UPDATE app.care_recipient \
            SET deleted_at = now(), deleted_by = $2, delete_reason = $3, updated_at = now(), updated_by = $2 \
          WHERE id = $1 AND NOT is_account_owner AND deleted_at IS NULL",
        care_recipient_id,
        deleted_by,
        reason,
    )
    .execute(conn)
    .await
    .map_err(map_db)?
    .rows_affected();
    if n == 1 {
        Ok(())
    } else {
        Err(RepoError::Database)
    }
}

/// Fakta penerima layanan untuk pengajuan identitas: pasien pemilik dan tanggal lahir (jenis dokumen anggota
/// keluarga ditentukan dari tanggal lahir, US-108 AC6).
pub(super) struct RecipientFacts {
    pub(super) patient_id: Uuid,
    pub(super) birth_date: Date,
}

pub(super) async fn recipient_facts(
    pool: &PgPool,
    care_recipient_id: Uuid,
) -> Result<Option<RecipientFacts>, RepoError> {
    sqlx::query_as!(
        RecipientFacts,
        "SELECT patient_id, birth_date FROM app.care_recipient WHERE id = $1 AND deleted_at IS NULL",
        care_recipient_id,
    )
    .fetch_optional(pool)
    .await
    .map_err(map_db)
}
