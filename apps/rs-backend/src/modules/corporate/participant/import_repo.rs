//! SQL impor peserta (CR-051 P5, US-1907 slice 2): pencarian peserta tersimpan yang cocok, keanggotaan grup tujuan,
//! penyisipan peserta baru sekaligus, dan `participant_import_batch` (L, migrasi `20261208200000`). Semua pembacaan dan
//! penulisan memfilter `corporate_client_id` perusahaan sesi (ADR-028 butir 1) dan peserta belum dihapus (KU-04);
//! [`batch_by_id_any_company`] hanya untuk keputusan kiriman ulang KU-05 (isinya tidak pernah dikirim ke perusahaan lain).

use super::domain::ParticipantData;
use super::import_domain::{ImportCounts, Keys, Stored};
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// PK batch (kiriman bersamaan dengan ID yang sama = keputusan kiriman ulang).
pub(super) const BATCH_PK: &str = "pk_participant_import_batch";

struct StoredRow {
    id: Uuid,
    version: i32,
    full_name: String,
    email: Option<String>,
    phone: Option<String>,
    birth_date: Date,
    employee_number: Option<String>,
}

impl From<StoredRow> for Stored {
    fn from(r: StoredRow) -> Self {
        Self {
            id: r.id,
            version: r.version,
            data: ParticipantData {
                full_name: r.full_name,
                email: r.email,
                phone: r.phone,
                birth_date: r.birth_date,
                employee_number: r.employee_number,
            },
        }
    }
}

/// Peserta aktif `client_id` yang email, nomor HP, atau nomor induk karyawannya (huruf kecil) ada di `keys`.
pub(super) async fn matching(
    pool: &PgPool,
    client_id: Uuid,
    keys: &Keys,
) -> Result<Vec<Stored>, sqlx::Error> {
    let rows = sqlx::query_as!(
        StoredRow,
        r#"SELECT id, version, full_name, email, phone, birth_date, employee_number
           FROM app.corporate_participant
           WHERE corporate_client_id = $1 AND deleted_at IS NULL
             AND (email = ANY($2) OR phone = ANY($3) OR lower(employee_number) = ANY($4))
           ORDER BY id"#,
        client_id,
        &keys.emails,
        &keys.phones,
        &keys.employee_numbers,
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(Stored::from).collect())
}

/// Seperti [`matching`] di transaksi konfirmasi, dengan kunci bersama (`FOR SHARE`, urut ID) supaya peserta yang
/// cocok tidak diubah atau dihapus sebelum transaksi selesai (urutan kunci sama dengan tambah anggota grup).
pub(super) async fn lock_matching(
    conn: &mut PgConnection,
    client_id: Uuid,
    keys: &Keys,
) -> Result<Vec<Stored>, sqlx::Error> {
    let rows = sqlx::query_as!(
        StoredRow,
        r#"SELECT id, version, full_name, email, phone, birth_date, employee_number
           FROM app.corporate_participant
           WHERE corporate_client_id = $1 AND deleted_at IS NULL
             AND (email = ANY($2) OR phone = ANY($3) OR lower(employee_number) = ANY($4))
           ORDER BY id
           FOR SHARE"#,
        client_id,
        &keys.emails,
        &keys.phones,
        &keys.employee_numbers,
    )
    .fetch_all(conn)
    .await?;
    Ok(rows.into_iter().map(Stored::from).collect())
}

/// ID peserta `ids` yang sudah anggota aktif grup `group_id` milik `client_id`.
pub(super) async fn group_members<'e, E>(
    executor: E,
    client_id: Uuid,
    group_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<Uuid>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_scalar!(
        r#"SELECT corporate_participant_id FROM app.corporate_participant_group_member
           WHERE corporate_client_id = $1 AND corporate_participant_group_id = $2
             AND corporate_participant_id = ANY($3) AND deleted_at IS NULL"#,
        client_id,
        group_id,
        ids,
    )
    .fetch_all(executor)
    .await
}

/// Peserta baru (versi 1) milik `client_id`, dibuat oleh `by`, sekaligus. `ids` dan `data` sejajar.
pub(super) async fn insert_participants(
    conn: &mut PgConnection,
    client_id: Uuid,
    by: Uuid,
    ids: &[Uuid],
    data: &[ParticipantData],
) -> Result<u64, sqlx::Error> {
    let names: Vec<String> = data.iter().map(|d| d.full_name.clone()).collect();
    let emails: Vec<Option<String>> = data.iter().map(|d| d.email.clone()).collect();
    let phones: Vec<Option<String>> = data.iter().map(|d| d.phone.clone()).collect();
    let births: Vec<Date> = data.iter().map(|d| d.birth_date).collect();
    let employees: Vec<Option<String>> = data.iter().map(|d| d.employee_number.clone()).collect();
    let r = sqlx::query!(
        r#"INSERT INTO app.corporate_participant
             (id, created_by, updated_by, corporate_client_id, full_name, email, phone, birth_date, employee_number)
           SELECT u.id, $1, $1, $2, u.full_name, u.email, u.phone, u.birth_date, u.employee_number
           FROM unnest($3::uuid[], $4::text[], $5::text[], $6::text[], $7::date[], $8::text[])
             AS u(id, full_name, email, phone, birth_date, employee_number)"#,
        by,
        client_id,
        ids,
        &names,
        &emails as &[Option<String>],
        &phones as &[Option<String>],
        &births,
        &employees as &[Option<String>],
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Batch tersimpan (keputusan kiriman ulang KU-05).
pub(super) struct BatchRow {
    pub(super) corporate_client_id: Uuid,
    pub(super) corporate_participant_group_id: Option<Uuid>,
    pub(super) request_sha256: Vec<u8>,
    pub(super) row_count: i32,
    pub(super) created_count: i32,
    pub(super) matched_count: i32,
    pub(super) added_to_group_count: i32,
    pub(super) invalid_count: i32,
    pub(super) duplicate_count: i32,
    pub(super) created_at: OffsetDateTime,
}

/// Batch `id` di perusahaan mana pun.
pub(super) async fn batch_by_id_any_company(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<BatchRow>, sqlx::Error> {
    sqlx::query_as!(
        BatchRow,
        r#"SELECT corporate_client_id, corporate_participant_group_id, request_sha256, row_count, created_count,
                  matched_count, added_to_group_count, invalid_count, duplicate_count, created_at
           FROM app.participant_import_batch WHERE id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Batch baru; jumlah sudah diperiksa (`i32` dari batas PB-23). Mengembalikan waktu konfirmasi (jam database).
pub(super) async fn insert_batch(
    conn: &mut PgConnection,
    id: Uuid,
    client_id: Uuid,
    by: Uuid,
    group_id: Option<Uuid>,
    request_sha256: &[u8],
    c: &ImportCounts,
) -> Result<OffsetDateTime, sqlx::Error> {
    let n = |v: usize| i32::try_from(v).unwrap_or(i32::MAX);
    sqlx::query_scalar!(
        r#"INSERT INTO app.participant_import_batch
             (id, created_by, corporate_client_id, corporate_participant_group_id, request_sha256, row_count,
              created_count, matched_count, added_to_group_count, invalid_count, duplicate_count)
           VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)
           RETURNING created_at"#,
        id,
        by,
        client_id,
        group_id,
        request_sha256,
        n(c.rows),
        n(c.new),
        n(c.matched),
        n(c.added_to_group),
        n(c.invalid),
        n(c.duplicate),
    )
    .fetch_one(conn)
    .await
}
