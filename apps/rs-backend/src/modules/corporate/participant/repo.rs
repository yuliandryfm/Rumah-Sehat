//! Satu-satunya tempat SQL peserta perusahaan (CR-051 US-1918): `corporate_participant` (M), migrasi
//! `20261207100000`. Semua pembacaan dan penulisan HR memfilter `corporate_client_id` perusahaan sesi (ADR-028 butir 1)
//! dan peserta yang belum dihapus lunak (ADR-003, KU-04); [`participant_owner`] dan [`by_id_any_company`] hanya untuk
//! pemeriksaan kepemilikan kedua (`authz::corporate_object`) dan keputusan kiriman ulang KU-05. Tanpa DELETE.

use super::domain::ParticipantData;
use foundation::Uuid;
use sqlx::{PgConnection, PgPool};
use time::{Date, OffsetDateTime};

/// Nama constraint unik yang dipetakan ke galat per field (KEPUTUSAN-1420) atau ke kiriman ulang (PK, KU-05).
pub(super) const PK: &str = "pk_corporate_participant";
pub(super) const UNIQUE_EMAIL: &str = "uqp_corporate_participant_corporate_client_id_email";
pub(super) const UNIQUE_PHONE: &str = "uqp_corporate_participant_corporate_client_id_phone";
pub(super) const UNIQUE_EMPLOYEE_NUMBER: &str =
    "uqp_corp_participant_corporate_client_id_employee_number";

/// Satu baris daftar (kontak lengkap hanya untuk disamarkan service; tidak pernah dikirim apa adanya di daftar).
pub(super) struct ListRow {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) email: Option<String>,
    pub(super) phone: Option<String>,
    pub(super) employee_number: Option<String>,
}

/// Satu peserta lengkap milik perusahaan pemanggil.
pub(super) struct ParticipantRow {
    pub(super) id: Uuid,
    pub(super) full_name: String,
    pub(super) email: Option<String>,
    pub(super) phone: Option<String>,
    pub(super) birth_date: Date,
    pub(super) employee_number: Option<String>,
    pub(super) nik_last4: Option<String>,
    pub(super) version: i32,
    pub(super) created_at: OffsetDateTime,
    pub(super) updated_at: OffsetDateTime,
}

impl ParticipantRow {
    pub(super) fn data(&self) -> ParticipantData {
        ParticipantData {
            full_name: self.full_name.clone(),
            email: self.email.clone(),
            phone: self.phone.clone(),
            birth_date: self.birth_date,
            employee_number: self.employee_number.clone(),
        }
    }
}

/// Baris dengan ID tertentu di perusahaan mana pun (keputusan kiriman ulang KU-05; isinya tidak pernah dikirim ke
/// pemanggil perusahaan lain).
pub(super) struct AnyRow {
    pub(super) corporate_client_id: Uuid,
    pub(super) deleted: bool,
    pub(super) row: ParticipantRow,
}

/// Field yang bentrok dengan peserta lain yang belum dihapus di perusahaan yang sama (KEPUTUSAN-1420).
pub(super) struct Conflicts {
    pub(super) email: bool,
    pub(super) phone: bool,
    pub(super) employee_number: bool,
}

/// Saringan daftar.
pub(super) struct ListQuery<'a> {
    pub(super) client_id: Uuid,
    pub(super) text_pattern: Option<&'a str>,
    pub(super) phone_pattern: Option<&'a str>,
    /// Posisi `(lower(full_name), id)` peserta terakhir halaman sebelumnya.
    pub(super) after: Option<(String, Uuid)>,
    pub(super) limit: i64,
    /// Hanya anggota aktif grup ini (grup sudah diperiksa milik perusahaan dan belum dihapus).
    pub(super) group: Option<Uuid>,
    /// Hanya peserta tanpa keanggotaan aktif di grup yang belum dihapus.
    pub(super) ungrouped: bool,
}

/// Satu grup aktif tempat seorang peserta menjadi anggota (kolom grup di daftar dan detail, US-1918 AC1).
pub(super) struct GroupRef {
    pub(super) participant_id: Uuid,
    pub(super) group_id: Uuid,
    pub(super) name: String,
}

/// Peserta aktif perusahaan, urut nama (tanpa beda huruf) lalu ID, sesudah kursor.
pub(super) async fn list(pool: &PgPool, q: &ListQuery<'_>) -> Result<Vec<ListRow>, sqlx::Error> {
    let (after_name, after_id) = match &q.after {
        Some((n, i)) => (Some(n.as_str()), Some(*i)),
        None => (None, None),
    };
    sqlx::query_as!(
        ListRow,
        r#"SELECT p.id, p.full_name, p.email, p.phone, p.employee_number
           FROM app.corporate_participant p
           WHERE p.corporate_client_id = $1 AND p.deleted_at IS NULL
             AND ($2::text IS NULL
                  OR p.full_name ILIKE $2 ESCAPE '\'
                  OR p.email ILIKE $2 ESCAPE '\'
                  OR p.employee_number ILIKE $2 ESCAPE '\'
                  OR ($3::text IS NOT NULL AND replace(p.phone, '+', '') LIKE $3))
             AND ($4::text IS NULL OR $5::uuid IS NULL OR (lower(p.full_name), p.id) > ($4, $5))
             AND ($7::uuid IS NULL OR EXISTS (
                   SELECT 1 FROM app.corporate_participant_group_member m
                    WHERE m.corporate_participant_id = p.id AND m.corporate_participant_group_id = $7
                      AND m.corporate_client_id = $1 AND m.deleted_at IS NULL))
             AND (NOT $8 OR NOT EXISTS (
                   SELECT 1 FROM app.corporate_participant_group_member m
                     JOIN app.corporate_participant_group g
                       ON g.id = m.corporate_participant_group_id AND g.deleted_at IS NULL
                    WHERE m.corporate_participant_id = p.id AND m.corporate_client_id = $1
                      AND m.deleted_at IS NULL))
           ORDER BY lower(p.full_name), p.id
           LIMIT $6"#,
        q.client_id,
        q.text_pattern,
        q.phone_pattern,
        after_name,
        after_id,
        q.limit,
        q.group,
        q.ungrouped,
    )
    .fetch_all(pool)
    .await
}

/// Grup aktif peserta `ids` milik `client_id`, urut peserta lalu nama grup (tanpa beda huruf) dan ID.
pub(super) async fn groups_of<'e, E>(
    executor: E,
    client_id: Uuid,
    ids: &[Uuid],
) -> Result<Vec<GroupRef>, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_as!(
        GroupRef,
        r#"SELECT m.corporate_participant_id AS participant_id, g.id AS group_id, g.name
           FROM app.corporate_participant_group_member m
           JOIN app.corporate_participant_group g
             ON g.id = m.corporate_participant_group_id AND g.corporate_client_id = m.corporate_client_id
                AND g.deleted_at IS NULL
           WHERE m.corporate_client_id = $1 AND m.corporate_participant_id = ANY($2) AND m.deleted_at IS NULL
           ORDER BY m.corporate_participant_id, lower(g.name), g.id"#,
        client_id,
        ids,
    )
    .fetch_all(executor)
    .await
}

/// Jumlah pesanan aktif perusahaan `client_id` yang memuat peserta `id` lewat snapshot (US-1918 AC10, KEPUTUSAN-1611):
/// status Menunggu pembayaran, Lunas-menunggu jadwal, atau Terjadwal; Selesai dan Dibatalkan tidak dihitung. Hanya
/// dibaca; snapshot pesanan tidak pernah diubah (ADR-004).
pub(super) async fn active_order_count<'e, E>(
    executor: E,
    client_id: Uuid,
    id: Uuid,
) -> Result<i64, sqlx::Error>
where
    E: sqlx::PgExecutor<'e>,
{
    sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!"
           FROM app.corporate_order_participant cp
           JOIN app.corporate_order_state s
             ON s.corporate_order_id = cp.corporate_order_id AND s.corporate_client_id = cp.corporate_client_id
           WHERE cp.corporate_client_id = $1 AND cp.corporate_participant_id = $2
             AND s.status IN ('awaiting_payment', 'paid_awaiting_schedule', 'scheduled')"#,
        client_id,
        id,
    )
    .fetch_one(executor)
    .await
}

/// Mengakhiri semua keanggotaan aktif peserta `id` (hapus peserta, US-1918 AC10, KEPUTUSAN-1426); jumlah yang berakhir.
pub(super) async fn end_memberships_of_participant(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    by: Uuid,
) -> Result<u64, sqlx::Error> {
    let r = sqlx::query!(
        r#"UPDATE app.corporate_participant_group_member
           SET deleted_at = now(), deleted_by = $3, delete_reason = 'participant_deleted', updated_at = now(),
               updated_by = $3
           WHERE corporate_client_id = $1 AND corporate_participant_id = $2 AND deleted_at IS NULL"#,
        client_id,
        id,
        by,
    )
    .execute(conn)
    .await?;
    Ok(r.rows_affected())
}

/// Kunci urut `lower(full_name)` peserta kursor `id` milik perusahaan `client_id` (termasuk yang sudah dihapus, supaya
/// halaman berikutnya tetap dapat dibaca); `None` bila bukan miliknya.
pub(super) async fn cursor_key(
    pool: &PgPool,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"SELECT lower(full_name) AS "k!" FROM app.corporate_participant
           WHERE id = $1 AND corporate_client_id = $2"#,
        id,
        client_id,
    )
    .fetch_optional(pool)
    .await
}

/// Perusahaan pemilik peserta `id` (tanpa filter tenant; hanya untuk `authz::corporate_object`).
pub(super) async fn participant_owner(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<Uuid>, sqlx::Error> {
    sqlx::query_scalar!(
        "SELECT corporate_client_id FROM app.corporate_participant WHERE id = $1",
        id,
    )
    .fetch_optional(pool)
    .await
}

/// Peserta `id` di perusahaan mana pun, termasuk yang sudah dihapus (KU-05).
pub(super) async fn by_id_any_company(
    pool: &PgPool,
    id: Uuid,
) -> Result<Option<AnyRow>, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT id, corporate_client_id, deleted_at IS NOT NULL AS "deleted!", full_name, email, phone, birth_date,
                  employee_number, nik_last4, version, created_at, updated_at
           FROM app.corporate_participant WHERE id = $1"#,
        id,
    )
    .fetch_optional(pool)
    .await?;
    Ok(r.map(|r| AnyRow {
        corporate_client_id: r.corporate_client_id,
        deleted: r.deleted,
        row: ParticipantRow {
            id: r.id,
            full_name: r.full_name,
            email: r.email,
            phone: r.phone,
            birth_date: r.birth_date,
            employee_number: r.employee_number,
            nik_last4: r.nik_last4,
            version: r.version,
            created_at: r.created_at,
            updated_at: r.updated_at,
        },
    }))
}

/// Peserta aktif `id` milik `client_id`.
pub(super) async fn find(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<ParticipantRow>, sqlx::Error> {
    sqlx::query_as!(
        ParticipantRow,
        r#"SELECT id, full_name, email, phone, birth_date, employee_number, nik_last4, version, created_at, updated_at
           FROM app.corporate_participant
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL"#,
        id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Seperti [`find`] dengan kunci baris (`FOR UPDATE`) untuk ubah dan hapus.
pub(super) async fn lock(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
) -> Result<Option<ParticipantRow>, sqlx::Error> {
    sqlx::query_as!(
        ParticipantRow,
        r#"SELECT id, full_name, email, phone, birth_date, employee_number, nik_last4, version, created_at, updated_at
           FROM app.corporate_participant
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL
           FOR UPDATE"#,
        id,
        client_id,
    )
    .fetch_optional(conn)
    .await
}

/// Field mana yang sudah dipakai peserta aktif lain (bukan `exclude_id`) di perusahaan `client_id`.
pub(super) async fn conflicts(
    conn: &mut PgConnection,
    client_id: Uuid,
    exclude_id: Uuid,
    d: &ParticipantData,
) -> Result<Conflicts, sqlx::Error> {
    let r = sqlx::query!(
        r#"SELECT coalesce(bool_or(email = $3), false) AS "email!",
                  coalesce(bool_or(phone = $4), false) AS "phone!",
                  coalesce(bool_or(lower(employee_number) = lower($5)), false) AS "employee_number!"
           FROM app.corporate_participant
           WHERE corporate_client_id = $1 AND deleted_at IS NULL AND id <> $2
             AND (email = $3 OR phone = $4 OR lower(employee_number) = lower($5))"#,
        client_id,
        exclude_id,
        d.email.as_deref(),
        d.phone.as_deref(),
        d.employee_number.as_deref(),
    )
    .fetch_one(conn)
    .await?;
    Ok(Conflicts {
        email: r.email,
        phone: r.phone,
        employee_number: r.employee_number,
    })
}

/// Peserta baru (versi 1) milik `client_id`, dibuat oleh `by`.
pub(super) async fn insert(
    conn: &mut PgConnection,
    id: Uuid,
    client_id: Uuid,
    by: Uuid,
    d: &ParticipantData,
) -> Result<ParticipantRow, sqlx::Error> {
    sqlx::query_as!(
        ParticipantRow,
        r#"INSERT INTO app.corporate_participant
             (id, created_by, updated_by, corporate_client_id, full_name, email, phone, birth_date, employee_number)
           VALUES ($1, $2, $2, $3, $4, $5, $6, $7, $8)
           RETURNING id, full_name, email, phone, birth_date, employee_number, nik_last4, version, created_at,
                     updated_at"#,
        id,
        by,
        client_id,
        d.full_name,
        d.email.as_deref(),
        d.phone.as_deref(),
        d.birth_date,
        d.employee_number.as_deref(),
    )
    .fetch_one(conn)
    .await
}

/// Menimpa data peserta yang sudah dikunci dan menaikkan versinya tepat satu.
pub(super) async fn update(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    expected_version: i32,
    by: Uuid,
    d: &ParticipantData,
) -> Result<Option<ParticipantRow>, sqlx::Error> {
    sqlx::query_as!(
        ParticipantRow,
        r#"UPDATE app.corporate_participant
           SET full_name = $5, email = $6, phone = $7, birth_date = $8, employee_number = $9,
               version = version + 1, updated_at = now(), updated_by = $4
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL AND version = $3
           RETURNING id, full_name, email, phone, birth_date, employee_number, nik_last4, version, created_at,
                     updated_at"#,
        id,
        client_id,
        expected_version,
        by,
        d.full_name,
        d.email.as_deref(),
        d.phone.as_deref(),
        d.birth_date,
        d.employee_number.as_deref(),
    )
    .fetch_optional(conn)
    .await
}

/// Hapus lunak peserta yang sudah dikunci (ADR-003); mengembalikan waktu hapus (jam database).
pub(super) async fn soft_delete(
    conn: &mut PgConnection,
    client_id: Uuid,
    id: Uuid,
    by: Uuid,
    reason: &str,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"UPDATE app.corporate_participant
           SET deleted_at = now(), deleted_by = $3, delete_reason = $4, version = version + 1, updated_at = now(),
               updated_by = $3
           WHERE id = $1 AND corporate_client_id = $2 AND deleted_at IS NULL
           RETURNING deleted_at AS "deleted_at!""#,
        id,
        client_id,
        by,
        reason,
    )
    .fetch_optional(conn)
    .await
}
